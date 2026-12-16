//! Scratch space shared by core, CLI and integration tests. Keep the guard
//! alive as long as anything can still write through a copy of its path.

use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug)]
#[must_use = "dropping the guard removes the test directory"]
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn new(tag: &str) -> Self {
        assert_eq!(Path::new(tag).file_name(), Some(tag.as_ref()));
        static PARENT: OnceLock<(PathBuf, fs::File)> = OnceLock::new();
        let path = PARENT
            .get_or_init(process_dir)
            .0
            .join(format!("{tag}-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap_or_else(|e| panic!("creating {}: {e}", path.display()));
        Self(path)
    }

    pub fn as_path(&self) -> &Path {
        self
    }

    /// Leave the files for inspection until a later process sweeps this run.
    pub fn keep(mut self) -> PathBuf {
        std::mem::take(&mut self.0)
    }
}

impl Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        self
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn process_dir() -> (PathBuf, fs::File) {
    let root = std::env::temp_dir().join("mecha-tests");
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&root).unwrap();
    // Never sweep through a pre-existing link in a shared temp directory.
    let meta = root.symlink_metadata().unwrap();
    assert!(meta.is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        assert_eq!(
            meta.uid(),
            unsafe { libc::geteuid() },
            "{} belongs to another user; remove it and rerun",
            root.display()
        );
        assert_eq!(
            meta.mode() & 0o022,
            0,
            "{} is writable by group or others; remove it and rerun",
            root.display()
        );
    }
    // Serialize the first sweep and creation. A reused PID cannot start
    // writing between another sweeper's liveness check and removal.
    let lock = fs::File::open(&root).unwrap();
    lock.lock().unwrap();
    sweep(&root);
    let parent = root.join(std::process::id().to_string());
    builder.create(&parent).unwrap();
    assert!(parent.symlink_metadata().unwrap().is_dir());
    // A sandbox may share /tmp but have a separate PID namespace. Keep
    // a shared lock for this process's lifetime even if its PID is hidden.
    let lease = fs::File::open(&parent).unwrap();
    lease.lock_shared().unwrap();
    (parent, lease)
}

fn sweep(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<i32>().ok())
        else {
            continue;
        };
        if pid > 0
            && pid as u32 != std::process::id()
            && entry.file_type().is_ok_and(|t| t.is_dir())
            && gone(pid)
        {
            if let Ok(lease) = fs::File::open(entry.path()) {
                if lease.try_lock().is_ok() {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
    }
}

fn gone(pid: i32) -> bool {
    #[cfg(target_os = "linux")]
    {
        matches!(fs::metadata(format!("/proc/{pid}")), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        // SAFETY: a positive PID and signal zero only probe for existence.
        unsafe {
            libc::kill(pid, 0) == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn drop_removes_the_tree_and_sweep_spares_live_processes() {
        let dir = TestDir::new("sweep");
        let path = dir.to_path_buf();
        // Isolate this sweep from other tests and concurrent test binaries.
        let live = dir.join(std::process::id().to_string());
        let dead = dir.join(i32::MAX.to_string());
        fs::create_dir(&live).unwrap();
        fs::create_dir(&dead).unwrap();
        fs::write(live.join("marker"), "").unwrap();
        // A pid the sweeper calls gone, but whose folder a run still holds:
        // a reused pid, or one hidden by another pid namespace.
        let held = dir.join((i32::MAX - 1).to_string());
        fs::create_dir(&held).unwrap();
        let lease = fs::File::open(&held).unwrap();
        lease.lock_shared().unwrap();
        sweep(&dir);
        assert!(!dead.exists());
        assert!(live.join("marker").is_file());
        assert!(held.is_dir(), "a locked folder is a live run's");
        drop(lease);
        sweep(&dir);
        assert!(!held.exists(), "a released folder is swept");
        drop(dir);
        assert!(!path.exists());
    }

    #[test]
    fn direct_temp_dir_calls_in_tests_only_decrease() {
        const PIN: usize = 725;
        static CALL: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new(r"\btemp_dir\s*\(\s*\)").unwrap());

        fn count(dir: &Path, tests: bool) -> usize {
            let mut total = 0;
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    total += count(&path, tests || entry.file_name() == "tests");
                } else if path.extension().is_some_and(|e| e == "rs") {
                    // Integration tests, sibling test modules, and the test
                    // section of an ordinary source file (including helpers).
                    let stem = path.file_stem().unwrap().to_str().unwrap();
                    let mut section =
                        tests || matches!(stem, "tests" | "testenv") || stem.ends_with("_tests");
                    let src = fs::read_to_string(&path).unwrap();
                    let mut item = None;
                    for line in src.lines() {
                        let code = line.trim_start();
                        if code.starts_with("//") {
                            continue;
                        }
                        // A lone test-only helper can precede production code.
                        // Track its indentation until the end of that item.
                        let indent = line.len() - code.len();
                        // A line left of the opener ends it: a test-only
                        // field closes with its struct's brace.
                        if item.is_some_and(|i| !code.is_empty() && indent < i) {
                            item = None;
                        }
                        if code.starts_with("#[cfg(test)]")
                            || code.starts_with("#[cfg(all(test,")
                            || code.starts_with("#[test]")
                            || code.starts_with("#[tokio::test")
                        {
                            item.get_or_insert(indent);
                        }
                        if section || item.is_some() {
                            total += CALL.find_iter(code).count();
                            section |= code.starts_with("mod ") && code.ends_with('{');
                            if item == Some(indent)
                                && (code == "}" || code.ends_with(';') || code.ends_with(" }"))
                            {
                                item = None;
                            }
                        }
                    }
                }
            }
            total
        }

        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut total = 0;
        for entry in fs::read_dir(workspace).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name().to_string_lossy().starts_with("mecha-") {
                for tree in ["src", "tests"] {
                    let path = entry.path().join(tree);
                    if path.is_dir() {
                        total += count(&path, tree == "tests");
                    }
                }
            }
        }
        assert!(total <= PIN, "{total} direct temp_dir calls in tests (limit {PIN}). Use testdir::TestDir instead of raising the pin.");
    }
}
