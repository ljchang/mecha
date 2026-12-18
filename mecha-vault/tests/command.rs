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
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("vault.key");
    std::fs::write(&path, [7u8; 32]).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    // A Mac's service takes a key only as V21 holds it: this user's alone
    // and out of Time Machine, as its installer leaves it.
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("/usr/bin/tmutil")
            .arg("addexclusion")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "tmutil addexclusion {} failed, so no service test here can start: {}{}",
            path.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    path
}

fn serve(dir: &Path) -> Running {
    // No definitions: a directory that is not there.
    serve_with(dir, &dir.join("no-vendors"))
}

/// The service, reading vendors' definitions from a directory this
/// test's user owns.
fn serve_with(dir: &Path, vendors: &Path) -> Running {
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
        .arg("--vendors")
        .arg(vendors)
        .arg("--vendors-uid")
        .arg(me(dir).to_string())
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

    // The socket is for its user and group (on a Mac its user's alone,
    // every account's group being `staff`); the store is the service's.
    let mode = |p: &Path| std::fs::metadata(p).unwrap().mode() & 0o777;
    let want = if cfg!(target_os = "macos") {
        0o600
    } else {
        0o660
    };
    assert_eq!(mode(&running.socket), want);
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
    // Held as a good key is (on a Mac, V21), so it is the length that is
    // refused and not the mode or the backup.
    let short_dir = tmp.path().join("short");
    std::fs::create_dir(&short_dir).unwrap();
    let short = crate::key(&short_dir);
    std::fs::write(&short, b"canary-short-key").unwrap();
    let out = serve_with(&socket, &store, &short, "4242");
    assert!(!out.status.success());
    assert!(
        said(&out).contains("short/vault.key")
            && !said(&out).contains("canary")
            && !said(&out).contains("Time Machine")
            && !said(&out).contains("read by others"),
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

/// On a Mac a vault that binds its own socket for an owner who is not the
/// user running it would answer nobody, the socket being that user's at
/// `0600`: refused by name, not started.
#[cfg(target_os = "macos")]
#[test]
fn a_vault_binding_for_another_user_is_refused_on_a_mac() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let uid = me(dir);
    if uid == 0 {
        return;
    }
    let out = Command::new(VAULT)
        .arg("--socket")
        .arg(dir.join("s.sock"))
        .arg("serve")
        .arg("--dir")
        .arg(dir.join("store"))
        .arg("--key-file")
        .arg(key(dir))
        .arg("--owner-uid")
        .arg((uid + 1).to_string())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("could never connect"), "{said}");
    assert!(!dir.join("s.sock").exists(), "a socket was bound anyway");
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

// systemd's handover. A Mac's is launchd's, which only a daemon launchd
// started can ask for; the installer measures that one on the Mac
// (`VAULT-DESIGN.md` §12.4).
#[cfg(not(target_os = "macos"))]
/// The service as its unit starts it: the socket is made by someone else
/// and handed over as descriptor 3 with systemd's two variables.
fn handed_over(dir: &Path, at: &Path, claimed: &Path, pid: &str) -> Child {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let listener = std::os::unix::net::UnixListener::bind(at).unwrap();
    let fd = listener.as_raw_fd();
    // The shell sets the variables for its own process and then becomes
    // the service, so the process the variables name is the service.
    let script = format!("LISTEN_PID={pid} LISTEN_FDS=1 exec \"$0\" \"$@\"");
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(script)
        .arg(VAULT)
        .arg("--socket")
        .arg(claimed)
        .arg("serve")
        .arg("--dir")
        .arg(dir.join("store"))
        .arg("--key-file")
        .arg(key(dir))
        .arg("--owner-uid")
        .arg(owner(dir).to_string())
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    // SAFETY: between fork and exec only `dup2` and `fcntl` run, and both
    // are safe there.
    unsafe {
        command.pre_exec(move || {
            if fd == 3 {
                // Already in place; it only has to survive the exec.
                let flags = libc::fcntl(3, libc::F_GETFD);
                libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
            } else if libc::dup2(fd, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn().unwrap();
    // The child has its own copy. This one is closed so that the only
    // listener left is the service's.
    drop(listener);
    child
}

#[cfg(not(target_os = "macos"))]
/// Waits until something accepts at the service's socket, then lists.
fn until_answers(running: &Running) -> Output {
    let started = Instant::now();
    while std::os::unix::net::UnixStream::connect(&running.socket).is_err() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the service did not start answering"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    run(&running.socket, &["list"])
}

#[cfg(not(target_os = "macos"))]
fn stderr_of(mut child: Child) -> (bool, String) {
    use std::io::Read;
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "the service did not stop");
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut said = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut said)
        .unwrap();
    (status.success(), said)
}

#[cfg(not(target_os = "macos"))]
#[test]
fn the_service_answers_on_the_socket_its_unit_hands_over_and_leaves_it_there() {
    let tmp = tempfile::tempdir().unwrap();
    let socket = tmp.path().join("v.sock");
    let child = handed_over(tmp.path(), &socket, &socket, "$$");
    let running = Running {
        child,
        socket: socket.clone(),
    };
    let listed = until_answers(&running);
    assert!(listed.status.success(), "{listed:?}");
    assert!(String::from_utf8_lossy(&listed.stdout).contains("holds no entries"));

    // Stopped, it leaves the socket where its maker put it. A service
    // that removed it would leave the unit listening at a name nothing
    // can find.
    // SAFETY: `kill` with a child's pid and a signal number.
    unsafe { libc::kill(running.child.id() as i32, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut running = running;
    while running.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the service did not stop");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        socket.exists(),
        "the service removed a socket it did not make"
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn a_handed_over_socket_at_another_path_is_refused_and_one_for_another_process_is_not_taken() {
    // The unit listens somewhere no client looks: refused at the start.
    let tmp = tempfile::tempdir().unwrap();
    let elsewhere = tmp.path().join("elsewhere.sock");
    let claimed = tmp.path().join("v.sock");
    let (ok, said) = stderr_of(handed_over(tmp.path(), &elsewhere, &claimed, "$$"));
    assert!(!ok);
    assert!(said.contains("the unit's socket is at"), "{said}");
    assert!(!claimed.exists(), "it made a socket of its own instead");

    // The variables name another process: descriptor 3 is not this
    // one's, so the service makes its own socket as if they were unset.
    let tmp = tempfile::tempdir().unwrap();
    let elsewhere = tmp.path().join("elsewhere.sock");
    let claimed = tmp.path().join("v.sock");
    let child = handed_over(tmp.path(), &elsewhere, &claimed, "1");
    let running = Running {
        child,
        socket: claimed.clone(),
    };
    let listed = until_answers(&running);
    assert!(listed.status.success(), "{listed:?}");
    let mode = std::fs::metadata(&claimed).unwrap().mode() & 0o777;
    assert_eq!(mode, 0o660);
}

const ACME: &str = r#"{
    "version": 1,
    "vendor": "acme-cloud",
    "name": "Acme Cloud",
    "descriptors": ["ACME*CLOUD"],
    "origin": "https://api.example.com",
    "carried": "bearer",
    "charged": "next_month",
    "list": {
        "path": "/v2/invoices",
        "items": "/invoices",
        "id": "/invoice_uuid",
        "period": "/invoice_period"
    },
    "file": {"path": "/v2/invoices/{id}/pdf"}
}"#;

fn place(dir: &Path, file: &str, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.join(file), text).unwrap();
    std::fs::set_permissions(dir.join(file), std::fs::Permissions::from_mode(0o644)).unwrap();
}

/// What the vault fetches for a vendor is a file root placed. The owner
/// reads what the service reads, a file that is not a definition is a
/// finding with a failing exit, and a vendor that has one takes nothing
/// stated by hand.
#[test]
fn the_owner_reads_the_definitions_the_service_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let vendors = tmp.path().join("vendors");
    place(&vendors, "acme-cloud.json", ACME);
    place(&vendors, "broken.json", "{");
    let running = serve_with(tmp.path(), &vendors);

    let listed = run(&running.socket, &["vendors"]);
    let text = said(&listed);
    assert!(!listed.status.success(), "{text}");
    for part in [
        "acme-cloud\n",
        "invoices from \"Acme Cloud\"",
        "GET /v2/invoices/{id}/pdf",
        "broken.json cannot be read",
        "are not used",
    ] {
        assert!(text.contains(part), "{part:?} is not in:\n{text}");
    }
    // Read again for each request: the file taken away, the finding goes.
    std::fs::remove_file(vendors.join("broken.json")).unwrap();
    let listed = run(&running.socket, &["vendors"]);
    assert!(listed.status.success(), "{}", said(&listed));

    // Both refusals come before any value is asked for: there is no
    // terminal here to ask at.
    let by_hand = run(
        &running.socket,
        &[
            "add",
            "acme-cloud/api_token",
            "--origin",
            "https://api.example.com",
        ],
    );
    assert!(!by_hand.status.success());
    assert!(
        said(&by_hand).contains("has a definition"),
        "{}",
        said(&by_hand)
    );
    let bare = run(&running.socket, &["add", "other-co/api_token"]);
    assert!(!bare.status.success());
    assert!(said(&bare).contains("has no definition"), "{}", said(&bare));

    // A file is checked with no service at all, which is what the
    // installer does before it places one.
    let nowhere = tmp.path().join("no.sock");
    let file = vendors.join("acme-cloud.json");
    let checked = run(&nowhere, &["vendors", "--check", file.to_str().unwrap()]);
    assert!(checked.status.success(), "{}", said(&checked));
    assert!(
        said(&checked).contains("\"ACME*CLOUD\""),
        "{}",
        said(&checked)
    );
    place(&vendors, "misnamed.json", ACME);
    for bad in ["misnamed.json", "absent.json"] {
        let file = vendors.join(bad);
        let checked = run(&nowhere, &["vendors", "--check", file.to_str().unwrap()]);
        assert!(!checked.status.success(), "{bad}");
        assert!(
            said(&checked).contains("is not a definition"),
            "{}",
            said(&checked)
        );
    }
}
