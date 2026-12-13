//! The real binary: the service started as its unit would start it, and
//! the owner's command against it. What needs a person at a terminal
//! (typing a value, typing yes) is not here; the reader behind both has
//! its own test, and nothing in this file can wait on a keyboard.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const VAULT: &str = env!("CARGO_BIN_EXE_mecha-vault");

/// A running service, stopped when the test ends however it ends.
struct Running {
    child: Child,
    socket: PathBuf,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn me(dir: &Path) -> u32 {
    let probe = dir.join("probe");
    std::fs::write(&probe, b"").unwrap();
    std::fs::metadata(&probe).unwrap().uid()
}

/// A user the service will take as its owner: this one, or any other when
/// the tests run as root, whom the service refuses as an owner.
fn owner(dir: &Path) -> u32 {
    match me(dir) {
        0 => 4242,
        uid => uid,
    }
}

fn key(dir: &Path) -> PathBuf {
    let path = dir.join("vault.key");
    std::fs::write(&path, [7u8; 32]).unwrap();
    path
}

fn serve(dir: &Path) -> Running {
    let socket = dir.join("v.sock");
    let child = Command::new(VAULT)
        .arg("--socket")
        .arg(&socket)
        .arg("serve")
        .arg("--dir")
        .arg(dir.join("store"))
        .arg("--key-file")
        .arg(key(dir))
        .arg("--owner-uid")
        .arg(owner(dir).to_string())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the service did not start answering"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    Running { child, socket }
}

fn run(socket: &Path, args: &[&str]) -> Output {
    Command::new(VAULT)
        .arg("--socket")
        .arg(socket)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn said(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn the_service_answers_its_owners_command() {
    let tmp = tempfile::tempdir().unwrap();
    let running = serve(tmp.path());

    let list = run(&running.socket, &["list"]);
    assert!(list.status.success(), "{}", said(&list));
    assert!(said(&list).contains("holds no entries"), "{}", said(&list));

    let check = run(&running.socket, &["check", "acme-cloud/api_token"]);
    assert!(!check.status.success());
    assert!(
        said(&check).contains("no entry acme-cloud/api_token"),
        "{}",
        said(&check)
    );

    // The socket is for its user and group; the store is the service's alone.
    let mode = |p: &Path| std::fs::metadata(p).unwrap().mode() & 0o777;
    assert_eq!(mode(&running.socket), 0o660);
    assert_eq!(mode(&tmp.path().join("store")), 0o700);
}

/// Approving and removing are refused without the owner's password, and
/// the refusal comes before any question is asked.
#[test]
fn approve_and_remove_say_to_use_sudo() {
    let tmp = tempfile::tempdir().unwrap();
    let running = serve(tmp.path());
    let root = me(tmp.path()) == 0;
    for verb in ["approve", "remove"] {
        let out = run(&running.socket, &[verb, "acme-cloud/api_token"]);
        assert!(!out.status.success(), "{verb}");
        // As root the command goes on to look for the entry, which is not
        // there; as anyone else it stops at the password.
        let want = if root { "no entry" } else { "sudo mecha-vault" };
        assert!(said(&out).contains(want), "{verb}: {}", said(&out));
    }
}

#[test]
fn a_service_that_cannot_keep_its_promises_does_not_start() {
    let tmp = tempfile::tempdir().unwrap();
    let key = key(tmp.path());
    let serve_with = |socket: &Path, dir: &Path, key: &Path, owner: &str| {
        Command::new(VAULT)
            .arg("--socket")
            .arg(socket)
            .arg("serve")
            .arg("--dir")
            .arg(dir)
            .arg("--key-file")
            .arg(key)
            .arg("--owner-uid")
            .arg(owner)
            // Neither of the unit's variables, so nothing is found by luck.
            .env_remove("STATE_DIRECTORY")
            .env_remove("CREDENTIALS_DIRECTORY")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let socket = tmp.path().join("v.sock");
    let store = tmp.path().join("store");

    // An owner who is root: approval would prove nothing.
    let out = serve_with(&socket, &store, &key, "0");
    assert!(!out.status.success());
    assert!(said(&out).contains("user 0"), "{}", said(&out));

    // A key of the wrong length, named by its file and not its bytes.
    let short = tmp.path().join("short.key");
    std::fs::write(&short, b"canary-short-key").unwrap();
    let out = serve_with(&socket, &store, &short, "4242");
    assert!(!out.status.success());
    assert!(
        said(&out).contains("short.key") && !said(&out).contains("canary"),
        "{}",
        said(&out)
    );

    // No key at all.
    let out = serve_with(&socket, &store, &tmp.path().join("absent.key"), "4242");
    assert!(!out.status.success());
    assert!(said(&out).contains("absent.key"), "{}", said(&out));

    // A directory other users can enter.
    let open = tmp.path().join("open");
    std::fs::create_dir(&open).unwrap();
    std::fs::set_permissions(&open, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let out = serve_with(&socket, &open, &key, "4242");
    assert!(!out.status.success());
    assert!(said(&out).contains("0700"), "{}", said(&out));

    // None of those left a socket behind for a client to wait on.
    assert!(!socket.exists());
}

#[test]
fn a_second_service_on_one_socket_is_refused_and_a_dead_ones_socket_is_cleared() {
    let tmp = tempfile::tempdir().unwrap();
    let running = serve(tmp.path());
    let second = Command::new(VAULT)
        .arg("--socket")
        .arg(&running.socket)
        .arg("serve")
        .arg("--dir")
        .arg(tmp.path().join("store2"))
        .arg("--key-file")
        .arg(tmp.path().join("vault.key"))
        .arg("--owner-uid")
        .arg(owner(tmp.path()).to_string())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!second.status.success());
    assert!(
        said(&second).contains("already answering"),
        "{}",
        said(&second)
    );
    // The first is still the one answering.
    assert!(run(&running.socket, &["list"]).status.success());

    // Killed, it leaves its socket file. The next start clears it.
    let socket = running.socket.clone();
    drop(running);
    assert!(socket.exists(), "a killed service has no chance to tidy up");
    let again = serve(tmp.path());
    assert!(run(&again.socket, &["list"]).status.success());
}
