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
