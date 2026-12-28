//! A file lock that ends when its holder lets go of it.
//!
//! `flock` belongs to the open file, not to one descriptor. A program being
//! started at that moment holds a copy of every descriptor until it runs, so
//! a lock released only by closing stays held, by nobody, until then. That
//! costs a caller who waits a moment, and one who does not wait is told the
//! lock is busy.
//!
//! Not for a lock handed to a child on purpose: this would take it back.

use std::fs::File;
use std::path::Path;
use std::time::{Duration, Instant};

/// A lock already taken on this file. Dropping it unlocks in words.
#[derive(Debug)]
#[must_use]
pub struct Held(File);

impl Held {
    /// `file` must already be locked by the caller.
    pub fn new(file: File) -> Self {
        Self(file)
    }
}

impl std::ops::Deref for Held {
    type Target = File;
    fn deref(&self) -> &File {
        &self.0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Write a script that is about to be run, replacing one already there, and
/// return once nothing can still be writing it.
///
/// The same copies make a script just written refuse to run ("Text file
/// busy") while one of them is open for writing. Here the copies are what is
/// waited for: the lock taken while writing is left for closing to release,
/// so taking it again succeeds only when the last copy has gone.
pub fn write_script(path: &Path, body: &str) -> std::io::Result<()> {
    write_script_with(path, body, |_| ())
}

/// `writing` sees the file while it is open for writing: a test's stand-in
/// for a program being started at that moment.
fn write_script_with(path: &Path, body: &str, writing: impl FnOnce(&File)) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut file = File::options()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o700)
        .open(path)?;
    // One already there keeps its own mode through the open.
    file.set_permissions(std::fs::Permissions::from_mode(0o700))?;
    file.write_all(body.as_bytes())?;
    // A filesystem with no locks has nothing to wait on, and the script is
    // as good as a plain write.
    let locks = !matches!(file.try_lock(), Err(std::fs::TryLockError::Error(_)));
    writing(&file);
    drop(file);
    if locks {
        let file = File::open(path)?;
        let started = Instant::now();
        // A program being started runs, or fails to, in far less than this.
        while matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
            if started.elapsed() > Duration::from_secs(2) {
                tracing::warn!(
                    "{} is still open for writing somewhere and may refuse to run",
                    path.display()
                );
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_runs_at_once_though_a_copy_of_its_writer_was_open() {
        let dir = crate::testdir::TestDir::new("write-script");
        let path = dir.join("script");
        for code in [3, 4] {
            let mut copy = None;
            write_script_with(&path, &format!("#!/bin/sh\nexit {code}\n"), |file| {
                let held = file.try_clone().unwrap();
                copy = Some(std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(200));
                    drop(held);
                }));
            })
            .unwrap();
            let ran = std::process::Command::new(&path).status();
            copy.unwrap().join().unwrap();
            assert_eq!(ran.unwrap().code(), Some(code));
        }
    }
}
