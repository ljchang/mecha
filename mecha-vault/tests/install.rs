//! The installer's three files, rendered as any user and checked against
//! the binary they are for. What needs root (the user, the key, the units
//! in place) is not run here; `scripts/vault/install.sh` measures that on
//! the machine it installs to and says what it found.
#![cfg(target_os = "linux")]

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const VAULT: &str = env!("CARGO_BIN_EXE_mecha-vault");
const INSTALL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../scripts/vault/install.sh");

fn said(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn stdout(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).output().unwrap();
    assert!(out.status.success(), "{program} {args:?}: {}", said(&out));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// A user the installer will take as the owner: this one, or `nobody`
/// when the tests run as root, whom it refuses.
fn owner() -> String {
    match stdout("id", &["-u"]).as_str() {
        "0" => "nobody".into(),
        _ => stdout("id", &["-un"]),
    }
}

fn render(dir: &Path, owner: &str) -> Output {
    Command::new("bash")
        .arg(INSTALL)
        .arg("--render")
        .arg(dir)
        .arg("--owner")
        .arg(owner)
        // Not inherited from a test run under sudo.
        .env_remove("SUDO_USER")
        .output()
        .unwrap()
}

/// The value of `Key=` in a unit file. One per key in these units.
fn value(unit: &str, key: &str) -> String {
    let found: Vec<&str> = unit
        .lines()
        .filter_map(|line| line.strip_prefix(&format!("{key}=")))
        .collect();
    assert_eq!(found.len(), 1, "{key} in:\n{unit}");
    found[0].to_string()
}

#[test]
fn the_units_are_for_this_owner_and_the_socket_is_where_the_binary_looks() {
    let tmp = tempfile::tempdir().unwrap();
    let owner = owner();
    let out = render(tmp.path(), &owner);
    assert!(out.status.success(), "{}", said(&out));
    let read = |name: &str| std::fs::read_to_string(tmp.path().join(name)).unwrap();
    let socket = read("mecha-vault.socket");
    let service = read("mecha-vault.service");

    // Every client looks at the one path the binary was built with. The
    // unit listens there, or it starts a vault nothing reaches.
    let help = stdout(VAULT, &["--help"]);
    let at = value(&socket, "ListenStream");
    assert!(
        help.contains(&at),
        "the binary does not look at {at}:\n{help}"
    );

    // The socket is the vault user's and the owner's group's, and nobody
    // else's; the store is the vault user's alone.
    assert_eq!(value(&socket, "SocketUser"), "mecha-vault");
    assert_eq!(
        value(&socket, "SocketGroup"),
        stdout("id", &["-gn", &owner])
    );
    assert_eq!(value(&socket, "SocketMode"), "0660");
    assert_eq!(value(&service, "User"), "mecha-vault");
    assert_eq!(value(&service, "StateDirectoryMode"), "0700");
    assert_eq!(value(&service, "NoNewPrivileges"), "yes");
    assert_eq!(value(&service, "ProtectHome"), "yes");
    // A runtime directory of the service's would be removed, socket and
    // all, each time the service stopped.
    assert!(!service.contains("RuntimeDirectory"), "{service}");
    // The service answers this owner and no other.
    let uid = stdout("id", &["-u", &owner]);
    assert!(
        value(&service, "ExecStart").ends_with(&format!("serve --owner-uid {uid}")),
        "{service}"
    );
}

/// The unit's own words, run: the command line it starts the service
/// with, the directory it gives it, and the name it gives the key. The
/// real binary takes all three, on a socket handed over as the socket
/// unit hands it over.
#[test]
fn the_service_starts_from_what_its_unit_says() {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let tmp = tempfile::tempdir().unwrap();
    let owner = owner();
    let out = render(tmp.path(), &owner);
    assert!(out.status.success(), "{}", said(&out));
    let service = std::fs::read_to_string(tmp.path().join("mecha-vault.service")).unwrap();

    // ExecStart=<binary> <arguments…>: the arguments, for the binary
    // under test.
    let start = value(&service, "ExecStart");
    let arguments: Vec<&str> = start.split(' ').skip(1).collect();
    // LoadCredentialEncrypted=<name>:<path>: systemd puts the opened key
    // at $CREDENTIALS_DIRECTORY/<name>.
    let credential = value(&service, "LoadCredentialEncrypted");
    let (name, _) = credential.split_once(':').unwrap();
    let credentials = tmp.path().join("credentials");
    std::fs::create_dir(&credentials).unwrap();
    std::fs::write(credentials.join(name), [7u8; 32]).unwrap();
    // StateDirectory= is made by systemd with the mode the unit names.
    let state = tmp.path().join("state");
    let mode = u32::from_str_radix(&value(&service, "StateDirectoryMode"), 8).unwrap();
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(
        &state,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(mode),
    )
    .unwrap();

    let socket: PathBuf = tmp.path().join("v.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let fd = listener.as_raw_fd();
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg("LISTEN_PID=$$ LISTEN_FDS=1 exec \"$0\" \"$@\"")
        .arg(VAULT)
        .arg("--socket")
        .arg(&socket)
        .args(&arguments)
        .env("STATE_DIRECTORY", &state)
        .env("CREDENTIALS_DIRECTORY", &credentials)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: between fork and exec only `dup2` and `fcntl` run, and both
    // are safe there.
    unsafe {
        command.pre_exec(move || {
            if fd == 3 {
                let flags = libc::fcntl(3, libc::F_GETFD);
                libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
            } else if libc::dup2(fd, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    drop(listener);

    // As the owner the unit names, the service answers; as anyone else
    // it refuses, and that is an answer too.
    let started = Instant::now();
    let listed = loop {
        let out = Command::new(VAULT)
            .arg("--socket")
            .arg(&socket)
            .arg("list")
            .output()
            .unwrap();
        let text = said(&out);
        if text.contains("holds no entries") || text.contains("another user") {
            break text;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20) && child.try_wait().unwrap().is_none(),
            "the service did not start from its unit's words: {text}"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = child.kill();
    let _ = child.wait();
    let me = std::fs::metadata(tmp.path()).unwrap().uid();
    if me != 0 {
        assert!(listed.contains("holds no entries"), "{listed}");
    }
}

/// sudo asks every time for this one command. The rule is checked with
/// sudo's own parser where there is one.
#[test]
fn the_sudo_rule_names_the_installed_binary_and_parses() {
    let tmp = tempfile::tempdir().unwrap();
    let out = render(tmp.path(), &owner());
    assert!(out.status.success(), "{}", said(&out));
    let service = std::fs::read_to_string(tmp.path().join("mecha-vault.service")).unwrap();
    let start = value(&service, "ExecStart");
    let binary = start.split(' ').next().unwrap();
    let path = tmp.path().join("mecha-vault.sudoers");
    let rule = std::fs::read_to_string(&path).unwrap();
    let rules: Vec<&str> = rule.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(rules, [format!("Defaults!{binary} timestamp_timeout=0")]);
    // Nothing in it lets anyone run anything, with a password or without.
    assert!(
        !rule.contains("NOPASSWD") && !rule.contains("ALL"),
        "{rule}"
    );

    let visudo = ["/usr/sbin/visudo", "/usr/bin/visudo", "/sbin/visudo"]
        .into_iter()
        .find(|p| Path::new(p).exists());
    match visudo {
        Some(visudo) => {
            let checked = Command::new(visudo).arg("-cf").arg(&path).output().unwrap();
            assert!(checked.status.success(), "{}", said(&checked));
        }
        None => assert!(
            std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none(),
            "no visudo to check the rule with"
        ),
    }
}

#[test]
fn an_owner_who_is_root_or_nobody_at_all_is_refused_and_nothing_is_written() {
    for (owner, want) in [
        ("root", "the owner cannot be root"),
        ("no-such-user-here", "there is no user"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let out = render(tmp.path(), owner);
        assert!(!out.status.success(), "{owner}");
        assert!(said(&out).contains(want), "{owner}: {}", said(&out));
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0, "{owner}");
    }
    // Installing, as opposed to rendering, is refused without root, and
    // before anything is looked at.
    let me = stdout("id", &["-u"]);
    if me != "0" {
        let out = Command::new("bash")
            .arg(INSTALL)
            .args(["--binary", VAULT, "--owner", &owner()])
            .env_remove("SUDO_USER")
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(said(&out).contains("this needs root"), "{}", said(&out));
    }
}
