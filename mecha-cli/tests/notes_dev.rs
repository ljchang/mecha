//! The development family is checked without running a lifetime.
use mecha_core::{experiment::Manifest, testdir::TestDir};
use std::{path::Path, process::Command};

#[test]
fn notes_dev_grades_saved_artifacts_without_leaking_answers() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let home = TestDir::new("notes-dev");
    let output = Command::new("python3")
        .args(["-B", "eval/fixtures/notes_dev_test.py"])
        .current_dir(base)
        .env("MECHA_HOME", &*home)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn notes_dev_requires_the_writer_at_creation() {
    let home = TestDir::new("notes-new");
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../eval/memory-notes-dev.toml");
    let output = Command::new(env!("CARGO_BIN_EXE_mecha"))
        .env_clear()
        .env("MECHA_HOME", &*home)
        .env("HOME", &*home)
        .current_dir(&*home)
        .args(["exp", "new"])
        .arg(&file)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&output.stderr);
    let stored = home.join("experiments/memory-notes-dev/manifest.toml");
    if !cfg!(feature = "memory-prototype") {
        assert!(
            !output.status.success() && err.contains("memory-prototype"),
            "{err}"
        );
        assert!(!stored.exists());
        return;
    }
    assert!(output.status.success(), "{err}");
    let manifest = Manifest::load(&stored).unwrap();
    let trials = manifest.trials(&manifest.tasks.ids, "local", "fixture");
    assert_eq!(trials.len(), 153);
    let hashes: std::collections::BTreeSet<_> = trials
        .iter()
        .filter(|t| t.seed == Some(1))
        .map(|t| &t.condition_hash)
        .collect();
    assert_eq!(hashes.len(), 3);
}
