//! The Mac installer's two files, rendered as any user and checked against
//! the binary they are for, and its checks run on directories this user
//! owns. What needs root (the user, the key, the daemon in place) is not
//! run here; `scripts/vault/install-macos.sh` measures that on the Mac it
//! installs to and says what it found (`VAULT-DESIGN.md` §12.4).
#![cfg(target_os = "macos")]

use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Output};

const VAULT: &str = env!("CARGO_BIN_EXE_mecha-vault");
const INSTALL: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../scripts/vault/install-macos.sh"
);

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
        .env_remove("SUDO_USER")
        .env("VAULT_GID_FOR_RENDER", "451")
        .output()
        .unwrap()
}

/// One value of the daemon's property list, as `plutil` reads it.
fn plist(file: &Path, key: &str) -> String {
    stdout(
        "/usr/bin/plutil",
        &["-extract", key, "raw", "-o", "-", file.to_str().unwrap()],
    )
}

fn function(name: &str, args: &[&str]) -> String {
    let out = Command::new("bash")
        .arg("-c")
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

/// The daemon is for this owner, runs the vault as its own user with the
/// key and store V21 places, and its socket is where the binary looks, the
/// owner's alone, `0600` written as launchd reads it.
#[test]
fn the_daemon_is_for_this_owner_and_its_socket_is_where_the_binary_looks() {
    let tmp = tempfile::tempdir().unwrap();
    let owner = owner();
    let out = render(tmp.path(), &owner);
    assert!(out.status.success(), "{}", said(&out));
    let file = tmp.path().join("mecha.vault.plist");
    assert!(Command::new("/usr/bin/plutil")
        .args(["-lint", file.to_str().unwrap()])
        .status()
        .unwrap()
        .success());

    // The const, not its spelling: the service refuses to start at the
    // vault's path unless its account is this name's.
    assert_eq!(
        plist(&file, "UserName"),
        mecha_vault::client::MAC_VAULT_USER
    );
    assert_eq!(
        plist(&file, "GroupName"),
        mecha_vault::client::MAC_VAULT_USER
    );
    assert_eq!(plist(&file, "Umask"), "63", "0077");
    // launchd keeps nothing a daemon says unless told where: the vault's
    // own refusals at start land in its own directory.
    assert_eq!(
        plist(&file, "StandardErrorPath"),
        "/var/db/mecha-vault/serve.log"
    );
    let socket = "Sockets.Listener";
    assert_eq!(
        plist(&file, &format!("{socket}.SockPathName")),
        mecha_vault::relay::SOCKET
    );
    // The owner's alone: a Mac's group for every account is `staff`.
    assert_eq!(
        plist(&file, &format!("{socket}.SockPathMode")),
        "384",
        "0600 in decimal"
    );
    assert_eq!(
        plist(&file, &format!("{socket}.SockPathOwner")),
        stdout("id", &["-u", &owner])
    );
    assert_eq!(plist(&file, &format!("{socket}.SockPathGroup")), "451");

    let argv: Vec<String> = (0..11)
        .map(|i| plist(&file, &format!("ProgramArguments.{i}")))
        .collect();
    // Under its Seatbelt profile, the one `daemon_profile` writes for the
    // daemon's own paths as the kernel spells them, and with no grant to
    // bind: launchd's socket is handed over.
    let profile = function(
        "daemon_profile",
        &[
            "/usr/local/bin/mecha-vault",
            "/private/var/db/mecha-vault",
            "/private/etc/mecha-vault-vendors",
            "/private/var/run/mecha-vault.sock",
        ],
    );
    assert!(!profile.contains("network-bind"), "{profile}");
    assert!(profile.contains("(deny default)"), "{profile}");
    assert_eq!(argv[..3], ["/usr/bin/sandbox-exec", "-p", profile.as_str()]);
    assert_eq!(
        argv[3..],
        [
            "/usr/local/bin/mecha-vault",
            "serve",
            "--owner-uid",
            &stdout("id", &["-u", &owner]),
            "--dir",
            "/var/db/mecha-vault/entries",
            "--key-file",
            "/var/db/mecha-vault/vault.key",
        ]
    );
    // The binary takes every flag the daemon gives it, and names the
    // socket and the definitions the script expects.
    let help = stdout(VAULT, &["serve", "--help"]);
    for flag in ["--owner-uid", "--dir", "--key-file"] {
        assert!(help.contains(flag), "{flag}");
    }
    assert!(help.contains("/etc/mecha-vault-vendors"));
    assert!(stdout(VAULT, &["--help"]).contains(mecha_vault::relay::SOCKET));

    let sudoers = std::fs::read_to_string(tmp.path().join("mecha-vault.sudoers")).unwrap();
    assert!(sudoers.contains("Defaults!/usr/local/bin/mecha-vault timestamp_timeout=0"));
    let parsed = Command::new("/usr/sbin/visudo")
        .args([
            "-cf",
            tmp.path().join("mecha-vault.sudoers").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(parsed.status.success(), "{}", said(&parsed));
}

#[test]
fn an_owner_who_is_root_or_nobody_at_all_is_refused_and_nothing_is_written() {
    for who in ["root", "no-such-user-here"] {
        let tmp = tempfile::tempdir().unwrap();
        let out = render(tmp.path(), who);
        assert!(!out.status.success(), "{who}: {}", said(&out));
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0, "{who}");
    }
}

#[test]
fn a_sudo_that_refuses_for_another_reason_is_not_a_sudo_that_asked() {
    for (status, text, want) in [
        ("0", "", "no"),
        ("1", "sudo: a password is required", "yes"),
        ("1", "Sorry, user lab may not run sudo on host.", "unknown"),
        ("1", "", "unknown"),
        ("0", "sudo: a password is required", "no"),
    ] {
        assert_eq!(
            function("sudo_verdict", &[status, text]),
            want,
            "{status} {text:?}"
        );
    }
}

/// The key's path is in the vault user's home, not root's: a symlink
/// there, or anything but a plain file, is refused before root changes or
/// writes anything at it. A plain file and nothing at all both pass.
#[test]
fn a_link_where_the_key_goes_is_refused_before_root_touches_it() {
    let tmp = tempfile::tempdir().unwrap();
    let at = |name: &str| tmp.path().join(name).to_str().unwrap().to_string();
    let why = |name: &str| function("not_a_plain_key", &[&at(name)]);
    assert_eq!(why("absent"), "");
    std::fs::write(at("key"), [7u8; 32]).unwrap();
    assert_eq!(why("key"), "");
    std::os::unix::fs::symlink(at("key"), at("link")).unwrap();
    assert!(why("link").contains("is a symlink"), "{}", why("link"));
    std::os::unix::fs::symlink(at("nowhere"), at("dangling")).unwrap();
    assert!(
        why("dangling").contains("is a symlink"),
        "{}",
        why("dangling")
    );
    std::fs::create_dir(at("dir")).unwrap();
    assert!(why("dir").contains("not a plain file"), "{}", why("dir"));
}

/// V22: with FileVault off, or its state unreadable, the install is
/// refused and the refusal names the flag; only the flag lets it go on,
/// and "On" needs none.
#[test]
fn filevault_off_refuses_the_install_unless_the_flag_takes_the_risk() {
    let refusal = |said: &str, allow: &str| function("filevault_refusal", &[said, allow]);
    assert_eq!(refusal("FileVault is On.", ""), "");
    for said in ["FileVault is Off.", "unreadable: no fdesetup", ""] {
        let why = refusal(said, "");
        assert!(why.contains("--allow-no-filevault"), "{said:?}: {why:?}");
        assert_eq!(refusal(said, "yes"), "", "{said:?}");
    }
}

/// Where the binary goes must be its owner's alone: by mode, and by a
/// Mac access list, which `chmod +a` adds and `ls -led` shows.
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
    let me = std::fs::metadata(&dir).unwrap().uid().to_string();
    let why = || function("not_roots_alone", &[at, &me]);
    set(0o755);
    assert_eq!(why(), "");
    if me != "0" {
        assert!(function("not_roots_alone", &[at]).contains("is not root's"));
        assert_eq!(function("not_roots_alone", &["/usr/bin"]), "");
    }
    assert!(function("not_roots_alone", &["/private/tmp"]).contains("written by others"));
    assert!(function("not_roots_alone", &["/nonexistent-dir"]).contains("there is no"));
    set(0o775);
    assert!(why().contains("written by others"));
    set(0o755);

    let chmod = |args: &[&str]| {
        Command::new("/bin/chmod")
            .args(args)
            .arg(at)
            .status()
            .unwrap()
            .success()
    };
    assert!(chmod(&["+a", "everyone allow add_file"]));
    assert_eq!(
        std::fs::metadata(&dir).unwrap().mode() & 0o022,
        0,
        "the mode does not say it"
    );
    assert!(why().contains("access list"), "{}", why());
    assert!(chmod(&["-N"]));
    assert_eq!(why(), "");
    // A deny entry grants nobody anything, and a Mac ships them on its own
    // directories: it is not what this refuses.
    assert!(chmod(&["+a", "everyone deny delete"]));
    assert_eq!(why(), "");
    // Nor is one inherited, which `ls -e` prints with its flag first.
    assert!(chmod(&[
        "+a",
        "everyone deny delete,file_inherit,directory_inherit"
    ]));
    let child = dir.join("child");
    std::fs::create_dir(&child).unwrap();
    let listed = stdout("/bin/ls", &["-led", child.to_str().unwrap()]);
    assert!(listed.contains("inherited deny"), "{listed}");
    assert_eq!(
        function("not_roots_alone", &[child.to_str().unwrap(), &me]),
        ""
    );
    // The inherited deny holds: the child goes only once its list does.
    assert!(Command::new("/bin/chmod")
        .args(["-N", child.to_str().unwrap()])
        .status()
        .unwrap()
        .success());
    std::fs::remove_dir(&child).unwrap();
    assert!(chmod(&["-N"]));
    assert!(chmod(&["+a", "everyone allow add_file"]));
    assert!(why().contains("access list"), "{}", why());
    assert!(chmod(&["-N"]));
}

/// `/etc` is a link on a Mac; the walk to the top follows it to
/// `/private/etc`, root's, rather than refusing or skipping it.
#[test]
fn the_walk_to_the_top_follows_etc_to_what_it_names() {
    assert_eq!(function("not_roots_alone_to_the_top", &["/etc"]), "");
    assert_eq!(function("not_roots_alone_to_the_top", &["/usr/bin"]), "");
    assert_eq!(
        function("not_roots_alone_to_the_top", &["/Library/LaunchDaemons"]),
        ""
    );
    assert_eq!(
        function("not_roots_alone_to_the_top", &["/private/var/db"]),
        ""
    );
}

/// The daemon's Seatbelt profile, as the installer writes it, for paths
/// of this test's own. `bind` adds the one grant a service that binds its
/// own socket needs; the daemon's socket is launchd's.
fn profile(home: &Path, vendors: &Path, socket: &Path, extra: &str) -> String {
    let canon = |p: &Path| p.to_str().unwrap().to_string();
    let bin = std::fs::canonicalize(VAULT).unwrap();
    let text = function(
        "daemon_profile",
        &[
            bin.to_str().unwrap(),
            &canon(home),
            &canon(vendors),
            &canon(socket),
            "bind",
        ],
    );
    format!("{text}\n{extra}\n")
}

/// The vault serves under its daemon's profile, and the profile keeps
/// what the vault is not: another program run under it with the same
/// file rules (and leave to be run) reads no home and writes nowhere but
/// the vault's directory, where the same program unconfined does both, so
/// neither refusal is vacuous. What launchd adds (the socket handed over,
/// and its `network-inbound` check) needs a launchd job, and is measured
/// on the owner's Mac (`VAULT-DESIGN.md` §12.4).
#[test]
fn the_vault_serves_under_its_daemons_profile_and_the_profile_holds_the_rest() {
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let home = base.join("vault");
    let vendors = base.join("vendors");
    let store = home.join("entries");
    for dir in [&home, &store, &vendors] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    }
    let key = home.join("vault.key");
    std::fs::write(&key, [7u8; 32]).unwrap();
    std::fs::set_permissions(&key, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    stdout("/usr/bin/tmutil", &["addexclusion", key.to_str().unwrap()]);
    let socket = home.join("s");
    let me = stdout("id", &["-u"]);
    let owner = if me == "0" {
        "4242".to_string()
    } else {
        me.clone()
    };

    let text = profile(&home, &vendors, &socket, "");
    let mut child = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", &text, VAULT, "--socket", socket.to_str().unwrap()])
        .args(["serve", "--dir", store.to_str().unwrap()])
        .args(["--key-file", key.to_str().unwrap(), "--owner-uid", &owner])
        .args(["--vendors", vendors.to_str().unwrap(), "--vendors-uid", &me])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        if let Some(status) = child.try_wait().unwrap() {
            let out = child.wait_with_output().unwrap();
            panic!("the confined vault exited ({status}): {}", said(&out));
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let listed = Command::new(VAULT)
        .args(["--socket", socket.to_str().unwrap(), "list"])
        .output()
        .unwrap();
    child.kill().unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(listed.status.success(), "{}{}", said(&listed), said(&out));
    assert!(
        said(&listed).contains("holds no entries"),
        "{}",
        said(&listed)
    );

    // The same file rules, with leave to run two small programs.
    let tools = "(allow process-exec (literal \"/bin/ls\") (literal \"/usr/bin/touch\"))\n\
                 (allow file-read* (literal \"/bin/ls\") (literal \"/usr/bin/touch\"))";
    let confined = profile(&home, &vendors, &socket, tools);
    let user_home = std::env::var("HOME").unwrap();
    let outside = base.join("outside");
    let inside = home.join("inside");
    let ran = |sandboxed: bool, program: &str, arg: &Path| -> bool {
        let mut c = if sandboxed {
            let mut c = Command::new("/usr/bin/sandbox-exec");
            c.args(["-p", &confined, program]);
            c
        } else {
            Command::new(program)
        };
        c.arg(arg).output().unwrap().status.success()
    };
    let user_home = Path::new(&user_home);
    assert!(
        ran(false, "/bin/ls", user_home),
        "the home must be listable"
    );
    assert!(!ran(true, "/bin/ls", user_home), "the profile reads a home");
    // And `ls` itself runs confined, so the refusal above is the home's.
    assert!(
        ran(true, "/bin/ls", &home),
        "ls cannot run under the profile"
    );
    assert!(ran(false, "/usr/bin/touch", &outside));
    std::fs::remove_file(&outside).unwrap();
    assert!(
        !ran(true, "/usr/bin/touch", &outside),
        "the profile writes outside"
    );
    assert!(
        ran(true, "/usr/bin/touch", &inside),
        "the vault's own directory"
    );
}
