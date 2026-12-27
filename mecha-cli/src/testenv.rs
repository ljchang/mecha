//! Test-only guard for moving `MECHA_HOME`, shared across every test module
//! in this binary that needs one.
//!
//! The variable is process-global and `cargo test` runs tests in parallel
//! threads of one process, so two modules each holding their *own* mutex
//! around it would serialise against themselves and still race each other —
//! the lock only means something if there is exactly one. `slack/show.rs`
//! carried the first copy of this guard; the serve settings tests needed a
//! second, which is the moment a private copy stops being private and
//! starts being a race.

use std::sync::{Mutex, MutexGuard};

static ENV: Mutex<()> = Mutex::new(());

/// The per-store overrides that would point a reader outside the moved
/// home, cleared for the guard's lifetime and put back after — the same
/// list `mecha_core::work::tests` keeps, for the same reason: a developer
/// with one exported would otherwise run a moved-home test against a real
/// store.
const STORE_OVERRIDES: [&str; 10] = [
    "MECHA_OUTBOX_DIR",
    "MECHA_QUESTIONS_DIR",
    // Tasks → Background's endpoint test reads the default trigger store
    // and transcripts (`serve::background`).
    "MECHA_TRIGGERS_DIR",
    "MECHA_SESSION_DIR",
    "MECHA_FOLLOWUPS_DIR",
    // The proposed jobs' store reads its own variable ahead of the home
    // too, and its tests accept into a trigger store that is cleared above:
    // exported, the two halves would land in different places (review of
    // #952).
    "MECHA_JOB_PROPOSALS_DIR",
    "MECHA_BROWSE_PROPOSALS_DIR",
    "MECHA_LEARNING_DIR",
    // The comparison store's (#357): exported, every test that
    // moves the home would share one real directory outside it.
    "MECHA_COMPARISONS_DIR",
    // Set by [`GraphBin`], and put back here because only this guard is
    // sure to still hold the lock.
    "MECHA_GRAPH_BIN",
];

/// The lock alone, for a test that moves some *other* process-global
/// variable (`$MECHA_MAIL_DIR`) and must not race a test moving the same one
/// — every such test in this binary takes this, or none of them is safe.
pub(crate) fn lock() -> MutexGuard<'static, ()> {
    ENV.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) struct HomeGuard {
    _lock: MutexGuard<'static, ()>,
    previous: Option<String>,
    overrides: Vec<(&'static str, Option<String>)>,
    pub(crate) dir: std::path::PathBuf,
}

impl HomeGuard {
    pub(crate) fn new(tag: &str) -> Self {
        let lock = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let previous = std::env::var("MECHA_HOME").ok();
        let overrides = STORE_OVERRIDES
            .iter()
            .map(|k| {
                let v = std::env::var(k).ok();
                std::env::remove_var(k);
                (*k, v)
            })
            .collect();
        let dir = std::env::temp_dir().join(format!("mecha-{tag}-{}", std::process::id()));
        // A fresh home every acquisition: a leftover from a killed run must
        // not leak state into this test.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("MECHA_HOME", &dir);
        HomeGuard {
            _lock: lock,
            previous,
            overrides,
            dir,
        }
    }
}

impl Drop for HomeGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(v) => std::env::set_var("MECHA_HOME", v),
            None => std::env::remove_var("MECHA_HOME"),
        }
        for (k, v) in &self.overrides {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A shell script standing in for `mecha-graph`, for as long as the
/// [`HomeGuard`] it was made under. It has no `Drop` of its own: a fixture
/// that returned the two together let go of the lock first, and then
/// cleared the variable under whichever test had taken it next.
#[cfg(unix)]
pub struct GraphBin;

#[cfg(unix)]
impl GraphBin {
    pub fn new(home: &HomeGuard, body: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let bin = home.dir.join("graph");
        std::fs::write(&bin, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("MECHA_GRAPH_BIN", &bin);
        Self
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::drop_non_drop)]
    fn a_stand_in_graph_outliving_its_home_leaves_the_next_tests_alone() {
        let home = HomeGuard::new("graph-first");
        let first = GraphBin::new(&home, "exit 0");
        drop(home);
        let home = HomeGuard::new("graph-second");
        let _second = GraphBin::new(&home, "exit 0");
        drop(first);
        assert_eq!(
            std::env::var_os("MECHA_GRAPH_BIN").map(std::path::PathBuf::from),
            Some(home.dir.join("graph"))
        );
    }
}
