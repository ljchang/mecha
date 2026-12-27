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
    // The socket is what is enabled. A service that could be enabled by
    // itself would start outside the socket's hand-over.
    assert!(!service.contains("[Install]"), "{service}");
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

/// One of the installer's own functions, with the file sourced and not
/// run: sourced, it defines them and does nothing else.
fn function(name: &str, args: &[&str]) -> String {
    let out = Command::new("bash")
        .arg("-c")
        // Under another name than the script's own, which is how the
        // script tells being sourced from being run.
        .arg("source \"$1\"; shift; \"$@\"")
        .arg("a-test")
        .arg(INSTALL)
        .arg(name)
        .args(args)
        .env_remove("SUDO_USER")
        .output()
        .unwrap();
    assert!(out.status.success(), "{name} {args:?}: {}", said(&out));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// "sudo asks every time" is read off what sudo said, not off its exit
/// alone. A sudo that will not run the command at all exits the same way
/// as one that wants a password, and calling that "it asked" would be
/// the reassuring reading of a failure nobody looked at.
#[test]
fn a_sudo_that_refuses_for_another_reason_is_not_a_sudo_that_asked() {
    for (status, text, want) in [
        ("0", "", "no"),
        ("1", "sudo: a password is required", "yes"),
        (
            "1",
            "Sorry, user lab is not allowed to execute '/usr/local/bin/mecha-vault list' as root on host.",
            "unknown",
        ),
        ("1", "", "unknown"),
        ("1", "sudo: unable to resolve host", "unknown"),
        // It ran, whatever was printed: that is the finding.
        ("0", "sudo: a password is required", "no"),
    ] {
        assert_eq!(function("sudo_verdict", &[status, text]), want, "{status} {text:?}");
    }
}

/// Where the binary goes must be its owner's alone. An access list
/// entry that works shows in the mode, through the list's mask; one the
/// mask holds back does not, and is refused by name.
#[test]
fn a_directory_others_can_write_by_mode_or_by_access_list_is_not_roots_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("bin");
    std::fs::create_dir(&dir).unwrap();
    let at = dir.to_str().unwrap();
    let set = |mode: u32| {
        std::fs::set_permissions(
            &dir,
            <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(mode),
        )
        .unwrap()
    };
    // The check as the script makes it asks for root's. Asked here for
    // this user's, so the mode and the list can be measured by anyone.
    let me = std::fs::metadata(&dir).unwrap().uid().to_string();
    let why = || function("not_roots_alone", &[at, &me]);
    set(0o755);
    assert_eq!(why(), "");
    if me != "0" {
        // And with no second argument, it is root's or it is refused.
        assert!(function("not_roots_alone", &[at]).contains("is not root's"));
        assert_eq!(function("not_roots_alone", &["/usr"]), "");
    }
    assert!(function("not_roots_alone", &["/tmp"]).contains("written by others"));
    assert!(function("not_roots_alone", &["/nonexistent-dir"]).contains("there is no"));
    set(0o775);
    assert!(why().contains("written by others"));
    set(0o757);
    assert!(why().contains("written by others"));
    set(0o755);
    assert_eq!(why(), "");

    let setfacl = |args: &[&str]| {
        Command::new("setfacl")
            .args(args)
            .arg(at)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    // An entry the mask holds back: the mode does not change, and the
    // check refuses it by name.
    if !setfacl(&["-n", "-m", "u:nobody:rwx"]) {
        assert!(
            std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none(),
            "no setfacl, or no access lists on this filesystem"
        );
        return;
    }
    assert_eq!(std::fs::metadata(&dir).unwrap().mode() & 0o022, 0);
    assert!(why().contains("access list"), "{}", why());
    // An entry that works: the mask is the mode's group bits, so the
    // mode says it.
    assert!(setfacl(&["-m", "u:nobody:rwx"]));
    assert!(why().contains("written by others"), "{}", why());
    // With the list gone and the mode put back, it passes again.
    assert!(setfacl(&["-b"]));
    set(0o755);
    assert_eq!(why(), "");
}

/// A list that could not be read is not a list that is empty: with a
/// `getfacl` that fails, the directory is refused and the reason is its.
#[test]
fn access_lists_that_cannot_be_read_are_a_refusal() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("bin");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let tools = tmp.path().join("tools");
    std::fs::create_dir(&tools).unwrap();
    let fake = tools.join("getfacl");
    std::fs::write(
        &fake,
        "#!/bin/sh\necho 'Operation not supported' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let me = std::fs::metadata(&dir).unwrap().uid().to_string();
    let path = format!(
        "{}:{}",
        tools.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new("bash")
        .arg("-c")
        .arg("source \"$1\"; shift; \"$@\"")
        .arg("a-test")
        .arg(INSTALL)
        .arg("not_roots_alone")
        .arg(&dir)
        .arg(&me)
        .env("PATH", path)
        .output()
        .unwrap();
    let why = said(&out);
    assert!(why.contains("could not be read"), "{why}");
    assert!(why.contains("Operation not supported"), "{why}");

    // And the walk to the top stops at the first directory that fails,
    // which for a directory under /tmp is /tmp itself or sooner.
    let walked = function("not_roots_alone_to_the_top", &[dir.to_str().unwrap()]);
    assert!(!walked.is_empty());
    assert_eq!(function("not_roots_alone_to_the_top", &["/usr/bin"]), "");
}

/// The service reads definitions from one directory, compiled into the
/// binary, and the installer makes and guards that one.
#[test]
fn the_definitions_go_where_the_binary_reads_them_and_placing_one_needs_root() {
    let tmp = tempfile::tempdir().unwrap();
    let script = std::fs::read_to_string(INSTALL).unwrap();
    let at = script
        .lines()
        .find_map(|line| line.strip_prefix("VENDORS="))
        .expect("the installer names the directory");
    assert!(at.starts_with("/etc/"), "{at}");
    let help = stdout(VAULT, &["serve", "--help"]);
    assert!(help.contains(at), "the binary does not read {at}:\n{help}");
    // The unit leaves the directory and whose it must be to the binary:
    // root's, at the compiled-in path. The flags are for tests.
    let unit = render(tmp.path(), &owner());
    assert!(unit.status.success(), "{}", said(&unit));
    let service = std::fs::read_to_string(tmp.path().join("mecha-vault.service")).unwrap();
    assert!(!service.contains("--vendors"), "{service}");
    // It is among the directories proven root's alone, and it is made.
    assert!(script.contains(r#""$CRED_DIR" "$VENDORS"; do"#));
    assert!(script.contains(r#"install -d -o root -g root -m 0755 "$VENDORS""#));

    // Placing a definition is root's, and is refused before anything is
    // looked at.
    let file = tmp.path().join("acme-cloud.json");
    std::fs::write(&file, "{}").unwrap();
    let out = Command::new("bash")
        .arg(INSTALL)
        .arg("--vendor")
        .arg(&file)
        .output()
        .unwrap();
    // SAFETY: `geteuid` reads this process's user and cannot fail.
    if unsafe { libc::geteuid() } != 0 {
        assert!(!out.status.success());
        assert!(said(&out).contains("this needs root"), "{}", said(&out));
    }
}

/// The relay goes beside the vault, root's, under the one file name
/// mecha takes for the vault's own, and it is asked what it forwards to
/// before it is placed.
#[test]
fn the_relay_is_placed_by_root_under_the_name_mecha_starts() {
    const RELAY: &str = env!("CARGO_BIN_EXE_mecha-vault-relay");
    let script = std::fs::read_to_string(INSTALL).unwrap();
    let at = script
        .lines()
        .find_map(|line| line.strip_prefix("RELAY_BIN="))
        .expect("the installer names where the relay goes");
    assert_eq!(at, "/usr/local/bin/mecha-vault-relay");
    assert_eq!(
        Path::new(at).file_name(),
        Path::new(RELAY).file_name(),
        "the installed name is the built one"
    );
    let socket = script
        .lines()
        .find_map(|line| line.strip_prefix("SOCKET="))
        .unwrap();
    let help = stdout(RELAY, &["--help"]);
    assert!(
        help.contains(socket),
        "the relay does not say {socket}:\n{help}"
    );
    // The vault's own binary names the same socket in its help, and is
    // not taken for the relay: only the relay offers the tool.
    assert!(stdout(VAULT, &["--help"]).contains(socket));
    assert_eq!(function("not_the_relay", &[RELAY]), "");
    let why = function("not_the_relay", &[VAULT]);
    assert!(why.contains("does not offer invoice_fetch"), "{why}");
    let why = function("not_the_relay", &["/bin/true"]);
    assert!(why.contains("does not look for the vault"), "{why}");
    assert!(script.contains(r#"why=$(not_the_relay "$relay")"#));
    assert!(script.contains(r#"not_roots_alone_to_the_top "$(dirname "$RELAY_BIN")""#));

    let out = Command::new("bash")
        .arg(INSTALL)
        .arg("--relay")
        .arg(RELAY)
        .output()
        .unwrap();
    // SAFETY: `geteuid` reads this process's user and cannot fail.
    if unsafe { libc::geteuid() } != 0 {
        assert!(!out.status.success());
        assert!(said(&out).contains("this needs root"), "{}", said(&out));
    }

    // Beside --render, which places nothing, a relay is refused and
    // never dropped with nothing said.
    let tmp = tempfile::tempdir().unwrap();
    let out = Command::new("bash")
        .arg(INSTALL)
        .args(["--render"])
        .arg(tmp.path())
        .args(["--owner", &owner(), "--relay", RELAY])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(said(&out).contains("give them apart"), "{}", said(&out));
    assert!(!tmp.path().join("mecha-vault.service").exists());
}

/// What runs a site's browser is its own unit and its own user: only the
/// vault reaches it, it has no network, and it is given neither of the two
/// lines Chrome cannot run under.
#[test]
fn a_sites_browser_has_a_unit_of_its_own_that_only_the_vault_opens() {
    let tmp = tempfile::tempdir().unwrap();
    let out = render(tmp.path(), &owner());
    assert!(out.status.success(), "{}", said(&out));
    let read = |name: &str| std::fs::read_to_string(tmp.path().join(name)).unwrap();
    let socket = read("mecha-vault-site.socket");
    assert_eq!(
        value(&socket, "ListenStream"),
        mecha_vault::site::linux::SOCKET
    );
    assert_eq!(value(&socket, "SocketUser"), "mecha-vault");
    assert_eq!(value(&socket, "SocketMode"), "0600");
    assert_eq!(value(&socket, "Accept"), "yes");
    let service = read("mecha-vault-site@.service");
    assert_eq!(value(&service, "User"), "mecha-site");
    assert_eq!(
        value(&service, "ExecStart"),
        "/usr/local/bin/mecha-vault-site"
    );
    for (key, is) in [
        ("StandardInput", "socket"),
        ("StandardOutput", "socket"),
        ("PrivateNetwork", "yes"),
        ("StateDirectoryMode", "0700"),
        ("NoNewPrivileges", "yes"),
        ("CapabilityBoundingSet", ""),
        ("ProtectSystem", "strict"),
        ("ProtectHome", "yes"),
        ("PrivateTmp", "yes"),
    ] {
        assert_eq!(value(&service, key), is, "{key}");
    }
    assert!(value(&service, "InaccessiblePaths").contains("/var/lib/mecha-vault"));
    // The sign-in window's differ in where they listen and in the policy.
    let window = read("mecha-vault-site-window.socket");
    let listens = mecha_vault::site::linux::WINDOW_SOCKET;
    assert_eq!(value(&window, "ListenStream"), listens);
    assert_eq!(
        window.replace(listens, mecha_vault::site::linux::SOCKET),
        socket
    );
    let window = read("mecha-vault-site-window@.service");
    let folder = "=/etc/mecha-vault-site-window:";
    assert_eq!(window.matches(folder).count(), 4);
    assert_eq!(window.replace(folder, "=/etc/mecha-vault-site:"), service);
    // And the vault's own unit still has both.
    let vault = read("mecha-vault.service");
    for key in ["RestrictNamespaces", "MemoryDenyWriteExecute"] {
        assert_eq!(value(&vault, key), "yes");
        assert!(!service.contains(&format!("\n{key}=")), "{key}");
    }
}

/// `--site` alone needs root and an installed vault, like `--relay`; and
/// every function it uses is there by the time it is reached.
#[test]
fn placing_the_site_browser_alone_needs_root_and_its_functions_come_first() {
    let script = std::fs::read_to_string(INSTALL).unwrap();
    let at = |what: &str| script.find(what).unwrap_or_else(|| panic!("no {what}"));
    let used = at("if [ -n \"$site\" ] && [ -z \"$binary\" ]; then");
    for function in [
        "place_site() {",
        "site_socket_unit() {",
        "site_service_unit() {",
        "site_units() {",
    ] {
        assert!(at(function) < used, "{function}");
    }
    // SAFETY: `geteuid` reads this process's user and cannot fail.
    if unsafe { libc::geteuid() } != 0 {
        let out = Command::new("bash")
            .arg(INSTALL)
            .args(["--site", "/bin/true"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(said(&out).contains("this needs root"), "{}", said(&out));
    }
}

/// Neither is dropped with nothing said.
#[test]
fn a_definition_is_placed_by_itself() {
    for other in ["--relay", "--site", "--page"] {
        let out = Command::new("bash")
            .arg(INSTALL)
            .args(["--vendor", "/nonexistent", other, "/nonexistent"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(said(&out).contains("give them apart"), "{}", said(&out));
    }
}

#[test]
fn a_page_has_a_whole_name_and_a_port_of_its_own() {
    let good = "https://host.example.ts.net:8445";
    assert_eq!(function("not_a_page", &[good]), "");
    for bad in [
        "https://host.example.ts.net",
        "https://host.example.ts.net:443",
        "http://host.example.ts.net:8445",
        "https://host:8445",
        "https://host.example.ts.net:8445/",
        "https://Host.example.ts.net:8445",
        "https://host.example.ts.net:99999",
        "https://a.example:8445 --vendors-uid 1",
        "https://a.example:8445</string>",
    ] {
        assert_ne!(function("not_a_page", &[bad]), "", "{bad}");
    }
}

/// With a page the service runs from boot at that address, and an install
/// after it reads the address back.
#[test]
fn a_vault_with_a_page_runs_from_boot() {
    let tmp = tempfile::tempdir().unwrap();
    let without = render(tmp.path(), &owner());
    assert!(without.status.success(), "{}", said(&without));
    let unit = tmp.path().join("mecha-vault.service");
    let text = std::fs::read_to_string(&unit).unwrap();
    assert!(!text.contains("--page") && !text.contains("[Install]"));
    let unit_path = unit.to_str().unwrap();
    assert_eq!(function("page_of", &[unit_path]), "");
    let page = "https://host.example.ts.net:8445";
    let out = Command::new("bash")
        .arg(INSTALL)
        .args(["--render", tmp.path().to_str().unwrap()])
        .args(["--owner", &owner(), "--page", page])
        .env_remove("SUDO_USER")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", said(&out));
    let text = std::fs::read_to_string(&unit).unwrap();
    assert!(
        text.ends_with("\n[Install]\nWantedBy=multi-user.target\n"),
        "{text}"
    );
    assert_eq!(function("page_of", &[unit_path]).trim(), page);
}
