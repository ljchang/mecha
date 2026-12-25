//! Black-box contract for the actual `mecha` binary; synthetic files only.
#![cfg(all(unix, feature = "memory-prototype"))]
use mecha_core::memory::{Access, Capture, KeyFilePolicy, Memory, Query, SourceKey, StorageAccess};
use std::{
    path::PathBuf,
    process::{Command, Output},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("mecha-memory-cli-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("work")).unwrap();
        // These commands must be independent of both config layers.
        std::fs::write(root.join("home/config.toml"), "not = [valid toml").unwrap();
        std::fs::write(root.join("work/mecha.toml"), "not = [valid toml").unwrap();
        Self(root)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_mecha"))
            .args(args)
            .current_dir(self.0.join("work"))
            .env("MECHA_HOME", self.0.join("home"))
            .env("MECHA_SESSION_KIND", "test")
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .env("ALL_PROXY", "http://127.0.0.1:1")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .output()
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn input(id: &str) -> Capture {
    Capture {
        source: SourceKey {
            connector: "fixture".into(),
            account: "synthetic".into(),
            id: id.into(),
        },
        text: format!("Synthetic zeolite {id}"),
        occurred_at: None,
        scopes: ["fixture-mail".into()].into(),
        transcript: None,
    }
}
fn matches(db: &Memory) -> usize {
    db.search_reporting(
        &Query {
            text: "zeolite".into(),
            known_at: db.snapshot().unwrap(),
            valid_at: None,
            include_possible: false,
            limit: 10,
        },
        &Access {
            domain: "synthetic-demo".into(),
            scopes: input("test").scopes,
        },
    )
    .unwrap()
    .0
    .len()
}
#[test]
fn key_generation_is_separate_from_database_creation() {
    use std::{fs, os::unix::fs::DirBuilderExt};

    let f = Fixture::new();
    let root = f.0.canonicalize().unwrap();
    let data = root.join("data");
    let owner = root.join("owner");
    fs::create_dir(&data).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&owner).unwrap();
    let key = owner.join("memory.key");
    let db = data.join("encrypted.memory-prototype.sqlite");
    let args = [
        "memory-session",
        "--experimental",
        "--db",
        db.to_str().unwrap(),
        "--key-file",
        key.to_str().unwrap(),
    ];
    let invoke = |suffix: &[&str]| {
        let mut combined = args.to_vec();
        combined.insert(1, "key-generate");
        combined.extend_from_slice(suffix);
        f.run(&combined)
    };

    let mut manifest = vec!["memory-session", "--request", "unused.json", "key-generate"];
    manifest.extend_from_slice(&args[1..]);
    let denied = f.run(&manifest);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("no --request"));
    assert!(!key.exists());
    let mut missing_ack = vec!["memory-session", "key-generate"];
    missing_ack.extend_from_slice(&args[2..]);
    assert!(!f.run(&missing_ack).status.success());
    assert!(!key.exists());
    let excluded = invoke(&[
        "--key-exclude-root",
        data.to_str().unwrap(),
        "--key-exclude-root",
        owner.to_str().unwrap(),
    ]);
    assert!(!excluded.status.success());
    assert!(!key.exists());
    let generated = invoke(&[]);
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let secret = fs::read_to_string(&key).unwrap();
    let secret = secret.trim_end();
    assert!(!secret.is_empty());
    assert!(!String::from_utf8_lossy(&generated.stdout).contains(secret));
    assert!(!db.exists());

    let policy = KeyFilePolicy::new(std::slice::from_ref(&data)).unwrap();
    let storage = StorageAccess::load_key_file(&key, &policy).unwrap();
    let mut memory =
        Memory::create_supported_situated_with_storage(&db, "synthetic-demo", storage.clone())
            .unwrap();
    let first = input("cli-evidence");
    memory.capture(first.clone()).unwrap();
    drop(memory);
    let bytes = fs::read(&db).unwrap();
    assert!(!bytes.starts_with(b"SQLite format 3\0"));
    assert!(Memory::open_read_only_with_storage(&db, StorageAccess::plaintext_fixture()).is_err());
    let mut reopened = Memory::open_with_storage(&db, storage).unwrap();
    assert_eq!(matches(&reopened), 1);
    assert_eq!(fs::read(&db).unwrap(), bytes);
    assert_eq!(reopened.forget(&first.source).unwrap().revisions, 1);
    assert_eq!(matches(&reopened), 0);
}

#[test]
fn encrypted_backup_is_explicit_no_clobber_and_reopens_in_another_process() {
    use std::{fs, os::unix::fs::DirBuilderExt};
    let f = Fixture::new();
    let root = f.0.canonicalize().unwrap();
    let data = root.join("snapshot-data");
    let owner = root.join("snapshot-owner");
    fs::create_dir(&data).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&owner).unwrap();
    let db = data.join("source.memory-prototype.sqlite");
    let destination = data.join("snapshot.memory-prototype.sqlite");
    let source_key = owner.join("source.key");
    let target_key = owner.join("target.key");
    let invoke = |database: &std::path::Path, key: &std::path::Path, suffix: &[&str]| {
        let mut args = vec![
            "memory-session",
            suffix[0],
            "--experimental",
            "--db",
            database.to_str().unwrap(),
            "--key-file",
            key.to_str().unwrap(),
        ];
        args.extend_from_slice(&suffix[1..]);
        f.run(&args)
    };
    for key in [&source_key, &target_key] {
        let result = invoke(&db, key, &["key-generate"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let policy = KeyFilePolicy::new(std::slice::from_ref(&data)).unwrap();
    let source = StorageAccess::load_key_file(&source_key, &policy).unwrap();
    let target = StorageAccess::load_key_file(&target_key, &policy).unwrap();
    let initial =
        Memory::create_supported_situated_with_storage(&db, "synthetic-demo", source.clone())
            .unwrap()
            .snapshot()
            .unwrap();
    let before = fs::read(&db).unwrap();
    let args = [
        "backup",
        "--destination",
        destination.to_str().unwrap(),
        "--destination-key",
        target_key.to_str().unwrap(),
    ];
    let backup = invoke(&db, &source_key, &args);
    assert!(
        backup.status.success(),
        "{}",
        String::from_utf8_lossy(&backup.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&backup.stdout).unwrap();
    assert_eq!(report["schema_version"], 8);
    assert!(report["scope"]
        .as_str()
        .unwrap()
        .contains("excludes keys, JSONL"));
    let inspect = Memory::open_read_only_with_storage(&destination, target)
        .unwrap()
        .snapshot()
        .unwrap();
    assert_eq!(initial.instance, inspect.instance);
    assert_eq!(initial.sequence, inspect.sequence);
    let snapshot_bytes = fs::read(&destination).unwrap();
    assert!(!snapshot_bytes.starts_with(b"SQLite format 3\0"));
    assert!(Memory::open_read_only_with_storage(&destination, source).is_err());
    assert!(!invoke(&db, &source_key, &args).status.success());
    assert_eq!(fs::read(&destination).unwrap(), snapshot_bytes);
    assert_eq!(fs::read(&db).unwrap(), before);
    let unsafe_key = data.join("unsafe.key");
    fs::copy(&target_key, &unsafe_key).unwrap();
    let unsafe_destination = data.join("unsafe.memory-prototype.sqlite");
    let denied = invoke(
        &db,
        &source_key,
        &[
            "backup",
            "--destination",
            unsafe_destination.to_str().unwrap(),
            "--destination-key",
            unsafe_key.to_str().unwrap(),
        ],
    );
    assert!(!denied.status.success());
    assert!(!unsafe_destination.exists());
    for output in [&backup, &denied] {
        for key in [&source_key, &target_key] {
            let secret = fs::read_to_string(key).unwrap();
            assert!(!String::from_utf8_lossy(&output.stdout).contains(secret.trim()));
            assert!(!String::from_utf8_lossy(&output.stderr).contains(secret.trim()));
        }
    }
}
#[test]
fn encrypted_restore_requires_current_authority_and_preserves_forgetting_across_processes() {
    use std::{fs, os::unix::fs::DirBuilderExt};
    let f = Fixture::new();
    let root = f.0.canonicalize().unwrap();
    let data = root.join("restore-data");
    let owner = root.join("restore-owner");
    fs::create_dir(&data).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&owner).unwrap();
    let current = data.join("current.memory-prototype.sqlite");
    let backup = data.join("backup.memory-prototype.sqlite");
    let destination = data.join("restored.memory-prototype.sqlite");
    let keys: Vec<_> = ["current", "backup", "output"]
        .iter()
        .map(|s| owner.join(format!("{s}.key")))
        .collect();
    let policy = KeyFilePolicy::new(std::slice::from_ref(&data)).unwrap();
    let caps: Vec<_> = keys
        .iter()
        .map(|k| StorageAccess::generate_key_file(k, &policy).unwrap())
        .collect();
    let mut db =
        Memory::create_supported_situated_with_storage(&current, "synthetic-demo", caps[0].clone())
            .unwrap();
    db.capture(input("old")).unwrap();
    let invoke = |database: &std::path::Path, key: &std::path::Path, suffix: &[&str]| {
        let mut args = vec![
            "memory-session",
            suffix[0],
            "--experimental",
            "--db",
            database.to_str().unwrap(),
            "--key-file",
            key.to_str().unwrap(),
        ];
        args.extend_from_slice(&suffix[1..]);
        f.run(&args)
    };
    assert!(invoke(
        &current,
        &keys[0],
        &[
            "backup",
            "--destination",
            backup.to_str().unwrap(),
            "--destination-key",
            keys[1].to_str().unwrap()
        ]
    )
    .status
    .success());
    db.capture(input("later")).unwrap();
    for id in ["old", "later"] {
        db.forget(&input(id).source).unwrap();
    }
    drop(db);
    let args = [
        "restore",
        "--current",
        current.to_str().unwrap(),
        "--current-key",
        keys[0].to_str().unwrap(),
        "--destination",
        destination.to_str().unwrap(),
        "--destination-key",
        keys[2].to_str().unwrap(),
    ];
    let result = invoke(&backup, &keys[1], &args);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["snapshot_sequence"], 1);
    assert_eq!(report["authority_sequence"], 2);
    assert_eq!(report["security_epoch"], 2);
    assert!(report["scope"]
        .as_str()
        .unwrap()
        .contains("offline historical"));
    let mut restored = Memory::open_with_storage(&destination, caps[2].clone()).unwrap();
    assert_eq!(matches(&restored), 0);
    for id in ["old", "later"] {
        assert!(restored.capture(input(id)).is_err());
    }
    let bytes = fs::read(&destination).unwrap();
    assert!(!invoke(&backup, &keys[1], &args).status.success());
    assert_eq!(fs::read(&destination).unwrap(), bytes);
    let unsafe_key = data.join("unsafe.key");
    fs::copy(&keys[0], &unsafe_key).unwrap();
    let denied = invoke(
        &backup,
        &keys[1],
        &[
            "restore",
            "--current",
            current.to_str().unwrap(),
            "--current-key",
            unsafe_key.to_str().unwrap(),
            "--destination",
            data.join("denied.memory-prototype.sqlite")
                .to_str()
                .unwrap(),
            "--destination-key",
            keys[2].to_str().unwrap(),
        ],
    );
    assert!(!denied.status.success());
    assert!(!data.join("denied.memory-prototype.sqlite").exists());
    for output in [&result, &denied] {
        for key in &keys {
            let secret = fs::read_to_string(key).unwrap();
            assert!(!String::from_utf8_lossy(&output.stdout).contains(secret.trim()));
            assert!(!String::from_utf8_lossy(&output.stderr).contains(secret.trim()));
        }
    }
}
