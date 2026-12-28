//! The real binary against a scratch mecha home: `memory-session init` with
//! no manifest makes the home store, a second one refuses, and `features`
//! reads the row from the files it left.
#![cfg(feature = "memory-prototype")]

use std::{path::Path, process::Command};

fn mecha(home: &Path, args: &[&str]) -> std::process::Output {
    mecha_in(home, home.parent().unwrap(), args)
}

fn mecha_in(home: &Path, cwd: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_mecha"))
        .args(args)
        .env("MECHA_HOME", home)
        .env("MECHA_SESSION_KIND", "test")
        .env_remove("MECHA_LOG")
        .current_dir(cwd)
        .output()
        .unwrap()
}

fn memory_row(home: &Path) -> serde_json::Value {
    let out = mecha(home, &["features", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rows: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    rows.as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "memory")
        .expect("a memory row")
        .clone()
}

#[test]
fn init_without_a_manifest_makes_the_home_store_once_and_features_reads_it() {
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::temp_dir().join(format!("mecha-memhome-cli-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let scratch = Scratch(root.canonicalize().unwrap());
    let root = scratch.0.clone();
    // Spelled as the real home is, so the store's own path rule is the one
    // under test.
    let home = root.join(".mecha");
    std::fs::create_dir_all(&home).unwrap();

    assert_eq!(memory_row(&home)["state"], "off");

    let out = mecha(&home, &["memory-session", "init"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["status"], "initialized");
    for file in [
        "memory/store/agent.memory-prototype.sqlite",
        "memory/key/agent.key",
        "memory/authority/identity",
    ] {
        assert!(home.join(file).is_file(), "{file}");
    }
    // Encrypted: the file does not open as plain SQLite.
    let head = std::fs::read(home.join("memory/store/agent.memory-prototype.sqlite")).unwrap();
    assert!(!head.starts_with(b"SQLite format 3"));

    let key = std::fs::read(home.join("memory/key/agent.key")).unwrap();
    let again = mecha(&home, &["memory-session", "init"]);
    assert!(!again.status.success());
    assert_eq!(
        std::fs::read(home.join("memory/key/agent.key")).unwrap(),
        key
    );

    // Off still — the store exists, the owner has not switched it on — and
    // on once they have.
    assert_eq!(memory_row(&home)["state"], "off");
    let enable = mecha(&home, &["features", "enable", "memory"]);
    assert!(
        enable.status.success(),
        "{}",
        String::from_utf8_lossy(&enable.stderr)
    );
    assert_eq!(memory_row(&home)["state"], "on");

    // Knowing both paths and holding the right key must never grant an
    // offline reader access to the live store (review of #862).
    let store = home.join("memory/store/agent.memory-prototype.sqlite");
    let before = std::fs::read(&store).unwrap();
    // Run from a directory that holds neither the key nor the store, so the
    // key-location rule has nothing to refuse and the store rule is the one
    // answering.
    let cwd = root.join("elsewhere");
    std::fs::create_dir_all(&cwd).unwrap();
    let fixture = mecha_in(
        &home,
        &cwd,
        &[
            "memory-session",
            "backup",
            "--experimental",
            "--db",
            store.to_str().unwrap(),
            "--key-file",
            home.join("memory/key/agent.key").to_str().unwrap(),
            "--destination",
            cwd.join("copy.memory-prototype.sqlite").to_str().unwrap(),
            "--destination-key",
            home.join("memory/key/agent.key").to_str().unwrap(),
        ],
    );
    assert!(!fixture.status.success());
    let why = String::from_utf8_lossy(&fixture.stderr);
    assert!(why.contains("live Mecha directories"), "{why}");
    assert_eq!(std::fs::read(&store).unwrap(), before);

    // The one command that may copy the home store, and the way back.
    let copied = mecha(&home, &["memory-session", "backup-home"]);
    let why = String::from_utf8_lossy(&copied.stderr);
    assert!(copied.status.success(), "{why}");
    let report: serde_json::Value = serde_json::from_slice(&copied.stdout).unwrap();
    assert_eq!(report["status"], "backed_up");
    let name = report["backup"]["name"].as_str().unwrap();
    let listed = mecha(&home, &["memory-session", "restore-home"]);
    let listed: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(listed["backups"][0]["name"], name);
    std::fs::rename(home.join("memory"), home.join("damaged")).unwrap();
    assert_eq!(memory_row(&home)["state"], "unready");
    let back = mecha(&home, &["memory-session", "restore-home", name]);
    let why = String::from_utf8_lossy(&back.stderr);
    assert!(back.status.success(), "{why}");
    assert_eq!(memory_row(&home)["state"], "on");
}
