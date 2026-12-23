//! Which runs are using a router's model, and whether a switch is waiting for
//! them — as files in a directory (REMOTE-SURFACE-DESIGN §14, D13).
//!
//! **The owner's rulings (2026-09-27):** a switch waits until no *run* holds
//! the model, so a run is answered by one model from start to finish; a run
//! that starts while a switch waits waits for the switch; and there is no time
//! limit — "switch now" is the way out. The router alone cannot give that: it
//! evicts only an idle model, which protects one request, and between a run's
//! requests the model is idle.
//!
//! **Files, because the contenders are separate processes** — `permit.rs`'s
//! reason and shape: a web chat inside `mecha serve`, a trigger fire, a
//! detached `tasks work`, and `mecha model use` share nothing but the
//! filesystem. [`crate::process_alive`] lets us sweep dead holders and
//! ignore dead switchers. [`Holds::pending`] never removes a switch file.
//!
//! **The handshake.** A run writes its hold, *then* looks for a pending
//! switch; a switch writes its file, *then* looks for holds. Each writes
//! before it reads, so at least one side sees the other — there is no moment
//! in which a run starts on the old model after the switch looked and found
//! nothing. And the run is the side that yields: seeing a switch, it drops its
//! hold and waits for the switch to clear.
//!
//! **Only the router lock owner may replace or remove the switch file.**
//! [`Switching`] holds the lock through cleanup. Cancel removes an orphan
//! or asks a live switch to withdraw at its next check. Past the last check,
//! the switch finishes with the file in place and runs still waiting.
//! On 2026-12-14 an exhaustive model of the file protocol found that
//! unlinking on cancel could admit a run or a second load mid-swap, or let
//! the finishing switch delete its successor's file.
//!
//! **Keyed by router, not by model.** A switch waits for every run on its
//! router, whatever model each resolved — a run holds before it resolves, so
//! at the moment it takes the hold it may not know yet.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A run holding a router's model: who, what, since when.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hold {
    pub pid: u32,
    /// The router, normalised with [`crate::provider::router::base`].
    pub base_url: String,
    /// What the run is, for a person reading what a switch waits on ("web
    /// chat", "trigger morning-brief", "mecha tasks"). Never matched on.
    #[serde(default)]
    pub what: String,
    pub taken_at: DateTime<Utc>,
}

/// A switch waiting for, or in the middle of, replacing a router's model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Switch {
    pub pid: u32,
    pub base_url: String,
    #[serde(default)]
    pub from: Option<String>,
    pub to: String,
    pub started_at: DateTime<Utc>,
}

/// What cancellation could do while the switch file was present.
#[derive(Debug)]
pub enum Withdrawal {
    /// No switcher held the lock. The orphan is gone.
    Removed(Switch),
    /// A live switch checks for withdrawal only while it waits.
    Asked(Switch),
    /// The switch was there and could not be reached: the lock could not be
    /// taken, the orphan could not be removed, or the marker could not be
    /// written. Said, never folded into "nothing was pending" — the runs on
    /// that router are still waiting.
    Failed(Switch, String),
}

/// [`Holds::census`]'s answer: live holds, and files that may be.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Census {
    pub live: usize,
    pub unreadable: usize,
}

/// The directory.
pub struct Holds {
    dir: PathBuf,
}

/// A held run. Released on drop — `permit::Held`'s reason: every early return
/// is a place a release call would be forgotten, and a leaked hold is a switch
/// that waits on nobody. Its cancel file, if a "switch now" wrote one, goes
/// with it, so it cannot cancel whatever takes the next hold.
pub struct Held {
    path: PathBuf,
    cancel: PathBuf,
}

/// Owns the router lock through the wait, load, rollback and cleanup.
/// The pid and start time distinguish this switch from earlier occupants
/// of the same path, including any markers a killed switcher left behind.
pub struct Switching {
    // Fields drop after Drop::drop runs. Keep the lock until our markers
    // and switch file have been removed.
    _lock: SwitchLock,
    path: PathBuf,
    pid: u32,
    started_at: DateTime<Utc>,
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(&self.cancel);
    }
}

const MARKERS: [&str; 3] = ["now", "past", "withdraw"];

/// A held switch lock. Dropping it unlocks in words and does not leave that
/// to closing the file: a child process being started at that moment has a
/// copy of the descriptor until it runs its own program, and a lock that is
/// only closed stays held, by nobody, until then.
struct SwitchLock(File);

impl Drop for SwitchLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        // SAFETY: the descriptor is ours and open until the File drops.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// Never unlink this lock file. A new opener could then lock a different
/// inode while the first owner still holds the old one.
fn try_switch_lock(path: &Path, attempts: usize) -> Result<Option<SwitchLock>> {
    use std::os::unix::{fs::OpenOptionsExt, io::AsRawFd};

    let lock = path.with_extension("lock");
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(&lock)
        .with_context(|| format!("opening {}", lock.display()))?;
    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(25));
        }
        // SAFETY: we own the fd and keep it open until the File drops.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(SwitchLock(file)));
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::WouldBlock {
            return Err(err).with_context(|| format!("locking {}", lock.display()));
        }
    }
    Ok(None)
}

/// Use the file's time so a waiter reports the same damaged file only once.
fn unreadable(path: &Path, base: &str) -> Switch {
    Switch {
        pid: 0,
        base_url: base.into(),
        from: None,
        to: "(unreadable switch file)".into(),
        started_at: std::fs::metadata(path)
            .and_then(|m| m.modified())
            .map(DateTime::<Utc>::from)
            .unwrap_or_default(),
    }
}

/// Only the lock owner may remove the file. A busy lock can also belong
/// to another cancel, so read the file after trying the lock. `None` means
/// no switch file was there; every failure to act on one is `Failed`.
fn withdraw_path(path: &Path, base: &str) -> Option<Withdrawal> {
    if !path.exists() {
        return None;
    }
    let lock = match try_switch_lock(path, 1) {
        Ok(lock) => lock,
        Err(e) => {
            let switch = read::<Switch>(path).unwrap_or_else(|| unreadable(path, base));
            return Some(Withdrawal::Failed(switch, format!("{e:#}")));
        }
    };
    let switch = match read::<Switch>(path) {
        Some(s) => s,
        None if path.exists() => unreadable(path, base),
        None => return None,
    };
    if let Some(_lock) = lock {
        if let Err(e) = std::fs::remove_file(path) {
            return Some(Withdrawal::Failed(
                switch,
                format!("removing {}: {e}", path.display()),
            ));
        }
        for ext in MARKERS {
            let _ = std::fs::remove_file(path.with_extension(ext));
        }
        return Some(Withdrawal::Removed(switch));
    }
    // A switcher that cannot read its own file stops at its next check.
    if switch.pid != 0 {
        if let Err(e) = write_marker(
            &path.with_extension("withdraw"),
            switch.pid,
            switch.started_at,
        ) {
            return Some(Withdrawal::Failed(switch, format!("{e:#}")));
        }
    }
    Some(Withdrawal::Asked(switch))
}

/// The identity behind a router's `.now`, `.past` or `.withdraw` marker.
/// A stale marker must never speak for the next switch on the same router.
#[derive(Serialize, Deserialize)]
struct NowFor {
    pid: u32,
    started_at: DateTime<Utc>,
}

/// Does the marker at `path` name the switch `(pid, started_at)`?
fn marks(path: &Path, pid: u32, started_at: DateTime<Utc>) -> bool {
    read::<NowFor>(path).is_some_and(|n| n.pid == pid && n.started_at == started_at)
}

fn write_marker(path: &Path, pid: u32, started_at: DateTime<Utc>) -> Result<()> {
    write_whole(path, &NowFor { pid, started_at })
}

/// Publish a complete file by rename. Each writer needs its own temp
/// sibling so concurrent "switch now" taps cannot race on one rename (#364).
fn write_whole(path: &Path, value: &impl Serialize) -> Result<()> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("marker");
    let tmp = path.with_extension(format!("{ext}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let written = std::fs::write(&tmp, serde_json::to_string_pretty(value)?)
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.with_context(|| format!("writing {}", path.display()))
}

impl Switching {
    /// Stop at the next check if the file changed or cancel asked us to
    /// withdraw. Runs still see our file until this guard drops.
    pub fn still_pending(&self) -> bool {
        self.is_mine()
            && !marks(
                &self.path.with_extension("withdraw"),
                self.pid,
                self.started_at,
            )
    }

    fn is_mine(&self) -> bool {
        read::<Switch>(&self.path)
            .is_some_and(|s| s.pid == self.pid && s.started_at == self.started_at)
    }

    /// Has the owner asked *this* waiting switch to go now
    /// ([`Holds::request_now`])? The chip's "switch now" reaches a switch
    /// another process is already making — `mecha model use` started without
    /// `--now`, from the page or a terminal.
    pub fn now_requested(&self) -> bool {
        marks(&self.path.with_extension("now"), self.pid, self.started_at)
    }

    /// Say that this switch has stopped waiting for runs: from here it is
    /// unloading and loading, which "switch now" cannot hurry and
    /// `cancel-switch` can no longer stop. Keep this hint separate from
    /// the switch file so its identity and lifetime stay unchanged.
    pub fn past_the_wait(&self) -> Result<()> {
        write_marker(&self.path.with_extension("past"), self.pid, self.started_at)
    }
}

impl Drop for Switching {
    /// Removes the file only while it is still this switch's.
    fn drop(&mut self) {
        for ext in MARKERS {
            let marker = self.path.with_extension(ext);
            if marks(&marker, self.pid, self.started_at) {
                let _ = std::fs::remove_file(marker);
            }
        }
        if self.is_mine() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Held {
    /// Has a "switch now" asked this run to stop? For tests: runs are reached
    /// through [`on_cancel`](Self::on_cancel).
    #[cfg(test)]
    pub fn cancel_requested(&self) -> bool {
        self.cancel.exists()
    }

    /// Call `stop` once if a "switch now" asks this run to stop. Polled — the
    /// cadence of `interrupt::run_interruptible_watching` — and ended when the
    /// hold is dropped, so a finished run's watcher does not outlive it.
    pub fn on_cancel(&self, stop: impl FnOnce() + Send + 'static) {
        let (path, cancel) = (self.path.clone(), self.cancel.clone());
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if cancel.exists() {
                    stop();
                    return;
                }
                if !path.exists() {
                    return;
                }
            }
        });
    }
}

impl Holds {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Holds { dir: dir.into() }
    }

    /// `~/.mecha/holds`.
    pub fn open_default() -> Result<Self> {
        Ok(Self::new(dir_under(&crate::work::mecha_home()?)))
    }

    /// The live holds on `base_url`, sweeping any whose process is gone or
    /// whose file cannot be read — a hold nothing can parse is holding the
    /// router for nobody, and a switch must not wait on it.
    pub fn live(&self, base_url: &str) -> Vec<Hold> {
        let base = crate::provider::router::base(base_url);
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("hold") {
                continue;
            }
            match read::<Hold>(&path) {
                Some(h) if crate::process_alive(h.pid) => {
                    if h.base_url == base {
                        out.push(h);
                    }
                }
                // **Unreadable, and its holder alive: held — on every
                // router, since which one is unknown.** The same damage
                // `pending` resolves toward waiting; deleted, a newer
                // binary's hold format (or a short write on a full disk) let
                // the switch go ahead under a live run (review of #350).
                // The pid is in the name; `--now`'s grace is the way past.
                None if pid_of(&path).is_some_and(crate::process_alive) => out.push(Hold {
                    pid: pid_of(&path).unwrap_or_default(),
                    base_url: base.clone(),
                    what: "(a hold this build cannot read)".into(),
                    taken_at: DateTime::<Utc>::MIN_UTC,
                }),
                _ => {
                    let _ = std::fs::remove_file(&path);
                    let _ = std::fs::remove_file(path.with_extension("cancel"));
                }
            }
        }
        out.sort_by_key(|h| h.taken_at);
        out
    }

    /// How many runs hold a model, on every router, **without sweeping**:
    /// [`live`](Self::live) removes what it finds dead, which a switch may
    /// do and a measurement may not (`SYSTEM-STATE-DESIGN.md` §4 rule 3).
    /// Counted as `live` counts: a file this build cannot read is a hold
    /// while the pid in its name is alive. One whose name carries no pid
    /// cannot be placed, and is counted in `unreadable` — it may be a hold.
    /// A directory that does not exist is no holds; one that cannot be read
    /// is an error.
    pub fn census(&self) -> Result<Census> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Census::default()),
            Err(e) => {
                return Err(anyhow::Error::new(e)
                    .context(format!("reading the holds in {}", self.dir.display())))
            }
        };
        let mut out = Census::default();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("hold") {
                continue;
            }
            match read::<Hold>(&path).map(|h| h.pid).or_else(|| pid_of(&path)) {
                Some(pid) if crate::process_alive(pid) => out.live += 1,
                Some(_) => {}
                None => out.unreadable += 1,
            }
        }
        Ok(out)
    }

    /// Ignore a dead switcher without sweeping it. Removing by path after a
    /// read could delete a newer switch that replaced it in between. Only
    /// `begin_switch` or cancel may clear the orphan under the router lock.
    pub fn pending(&self, base_url: &str) -> Option<Switch> {
        let path = self.switch_path(base_url);
        match read::<Switch>(&path) {
            Some(s) => crate::process_alive(s.pid).then_some(s),
            // If we cannot establish absence, keep runs waiting.
            None if path.try_exists().unwrap_or(true) => {
                Some(unreadable(&path, &crate::provider::router::base(base_url)))
            }
            None => None,
        }
    }

    /// A run's side of the handshake: write the hold, then look for a pending
    /// switch. `Err` carries the switch, with the hold already dropped.
    pub fn try_hold(
        &self,
        base_url: &str,
        what: &str,
    ) -> Result<std::result::Result<Held, Switch>> {
        let base = crate::provider::router::base(base_url);
        crate::create_private_dir(&self.dir)?;
        let hold = Hold {
            pid: std::process::id(),
            base_url: base.clone(),
            what: what.to_string(),
            taken_at: Utc::now(),
        };
        let path = self.dir.join(format!(
            "{}-{}.hold",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        // Named: bare, a missing directory read as "No such file or
        // directory" with nothing to say whose (#939's macOS CI failure).
        write_whole(&path, &hold)
            .with_context(|| format!("writing a hold in {}", self.dir.display()))?;
        let held = Held {
            cancel: path.with_extension("cancel"),
            path,
        };
        match self.pending(&base) {
            None => Ok(Ok(held)),
            Some(switch) => {
                drop(held);
                Ok(Err(switch))
            }
        }
    }

    /// A run's hold, waiting out any pending switch first. `on_wait` is told
    /// each switch the run waits for, once, so a surface can say "switching
    /// to X…". No time limit, by ruling: the switch is the owner's, and it
    /// ends — completed, failed or cancelled — or its switcher dies.
    pub async fn hold_when_clear(
        &self,
        base_url: &str,
        what: &str,
        mut on_wait: impl FnMut(&Switch),
    ) -> Result<Held> {
        let mut told: Option<(u32, DateTime<Utc>)> = None;
        loop {
            match self.try_hold(base_url, what)? {
                Ok(held) => return Ok(held),
                Err(switch) => {
                    if told != Some((switch.pid, switch.started_at)) {
                        on_wait(&switch);
                        told = Some((switch.pid, switch.started_at));
                    }
                    while self.pending(base_url).is_some() {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                }
            }
        }
    }

    /// A switch's side of the handshake: write the pending switch,
    /// exclusively. `Err` is the switch already pending — a second one is
    /// refused rather than queued, so the owner sees the first.
    pub fn begin_switch(
        &self,
        base_url: &str,
        from: Option<&str>,
        to: &str,
    ) -> Result<std::result::Result<Switching, Switch>> {
        let base = crate::provider::router::base(base_url);
        crate::create_private_dir(&self.dir)?;
        let path = self.switch_path(&base);
        let Some(lock) = try_switch_lock(&path, 20)? else {
            if let Some(existing) = self.pending(&base) {
                return Ok(Err(existing));
            }
            anyhow::bail!("a switch on {base} is starting or finishing; try again");
        };
        let switch = Switch {
            pid: std::process::id(),
            base_url: base,
            from: from.map(str::to_string),
            to: to.to_string(),
            started_at: Utc::now(),
        };
        // A live switcher would hold the lock. Replace any orphan in one
        // rename so waiting runs never see a gap between the two files.
        write_whole(&path, &switch)?;
        Ok(Ok(Switching {
            path,
            pid: switch.pid,
            started_at: switch.started_at,
            _lock: lock,
        }))
    }

    /// Ask a live switch to withdraw at its next check. Only an orphan can
    /// be removed here, including one with a reused pid or an unreadable file.
    pub fn withdraw_switch(&self, base_url: &str) -> Option<Withdrawal> {
        let path = self.switch_path(base_url);
        withdraw_path(&path, &crate::provider::router::base(base_url))
    }

    /// Reach every switch, including routers the config no longer follows.
    /// Sweep stray markers even if their JSON is gone, but leave a live
    /// switcher's markers and temporary files to it.
    ///
    /// A holds directory that does not exist holds no switch; one that cannot
    /// be read is an error, never "nothing pending".
    pub fn withdraw_all_switches(&self) -> Result<Vec<Withdrawal>> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => {
                return Err(anyhow::Error::new(e)
                    .context(format!("reading the switches in {}", self.dir.display())))
            }
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str().and_then(|s| s.strip_prefix("switch-")) else {
                continue;
            };
            let path = entry.path();
            if let Some(slug) = name.strip_suffix(".json") {
                out.extend(withdraw_path(&path, slug));
                continue;
            }
            // Slugs contain no dots. A temp name can have several suffixes
            // (e.g. .now.<uuid>.tmp), all belonging to the same router.
            let Some((slug, suffix)) = name.split_once('.') else {
                continue;
            };
            let old_temp = name.ends_with(".tmp")
                && entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(60));
            if MARKERS.contains(&suffix) || old_temp {
                let switch = self.dir.join(format!("switch-{slug}.json"));
                if let Ok(Some(_lock)) = try_switch_lock(&switch, 1) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        Ok(out)
    }

    /// Ask the switch waiting on `base_url` to load `to` to stop waiting — it
    /// then does what `--now` does (asks the runs to stop, gives them its
    /// grace) — and say which switch was asked. `None` when nothing is
    /// pending, when what is pending is a switch to another model (the one
    /// asked about was replaced — never hurried in its name), or when the
    /// pending file cannot be read: there is no identity to mark.
    pub fn request_now(&self, base_url: &str, to: &str) -> Result<Option<Switch>> {
        let Some(switch) = self
            .pending(base_url)
            .filter(|s| s.pid != 0 && s.to == to && !self.is_past_the_wait(base_url, s))
        else {
            return Ok(None);
        };
        write_marker(
            &self.switch_path(base_url).with_extension("now"),
            switch.pid,
            switch.started_at,
        )?;
        Ok(Some(switch))
    }

    /// Has `switch` (pending on `base_url`) stopped waiting for runs
    /// ([`Switching::past_the_wait`])? Then "switch now" has nothing left to
    /// hurry: the chip stops offering it, and `request_now` refuses.
    pub fn is_past_the_wait(&self, base_url: &str, switch: &Switch) -> bool {
        marks(
            &self.switch_path(base_url).with_extension("past"),
            switch.pid,
            switch.started_at,
        )
    }

    /// "Switch now": ask every run holding `base_url` to stop at its next safe
    /// point. Returns how many were asked.
    pub fn cancel_holders(&self, base_url: &str) -> usize {
        let base = crate::provider::router::base(base_url);
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return 0;
        };
        let mut n = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("hold") {
                continue;
            }
            // An unreadable hold is asked too, by the pid in its name: it is
            // one `live` counts as holding every router.
            let (pid, ours) = match read::<Hold>(&path) {
                Some(h) => (Some(h.pid), h.base_url == base),
                None => (pid_of(&path), true),
            };
            if ours
                && pid.is_some_and(crate::process_alive)
                && std::fs::write(path.with_extension("cancel"), b"switch now\n").is_ok()
            {
                n += 1;
            }
        }
        n
    }

    fn switch_path(&self, base_url: &str) -> PathBuf {
        let slug: String = crate::provider::router::base(base_url)
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        self.dir.join(format!("switch-{slug}.json"))
    }
}

/// The pid a hold's file name carries (`{pid}-{uuid}.hold`) — what is left to
/// go on when the file itself cannot be read.
fn pid_of(path: &Path) -> Option<u32> {
    path.file_stem()?.to_str()?.split('-').next()?.parse().ok()
}

/// Where a mecha home keeps its holds.
pub fn dir_under(home: &Path) -> PathBuf {
    home.join("holds")
}

fn read<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTER: &str = "http://127.0.0.1:8080";

    fn holds(name: &str) -> Holds {
        let dir = std::env::temp_dir().join(format!(
            "mecha-holds-{name}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        Holds::new(dir)
    }

    /// The run side yields: with a switch pending, a hold is not taken, and
    /// nothing is left behind for the switch to wait on.
    #[test]
    fn a_run_does_not_hold_while_a_switch_is_pending() {
        let h = holds("yield");
        let _switching = h.begin_switch(ROUTER, Some("a"), "b").unwrap().unwrap();
        let Err(switch) = h.try_hold(ROUTER, "web chat").unwrap() else {
            panic!("a run took a hold under a pending switch")
        };
        assert_eq!(switch.to, "b");
        assert!(
            h.live(ROUTER).is_empty(),
            "the yielded hold was left behind"
        );
    }

    /// The switch side sees a run that holds: this is what it waits on.
    #[test]
    fn a_switch_sees_the_runs_that_hold() {
        let h = holds("sees");
        let held = h.try_hold(ROUTER, "trigger morning").unwrap().unwrap();
        let _switching = h.begin_switch(ROUTER, Some("a"), "b").unwrap().unwrap();
        let live = h.live("http://127.0.0.1:8080/v1");
        assert_eq!(live.len(), 1, "keyed by router, whatever its spelling");
        assert_eq!(live[0].what, "trigger morning");
        drop(held);
        assert!(h.live(ROUTER).is_empty(), "a dropped hold is gone");
    }

    /// One switch at a time: the second is refused and told the first.
    #[test]
    fn a_second_switch_is_refused_naming_the_first() {
        let h = holds("second");
        let first = h.begin_switch(ROUTER, Some("a"), "b").unwrap().unwrap();
        let Err(pending) = h.begin_switch(ROUTER, Some("a"), "c").unwrap() else {
            panic!("two switches pending at once")
        };
        assert_eq!(pending.to, "b");
        drop(first);
        assert!(h.pending(ROUTER).is_none(), "a dropped switch is withdrawn");
        assert!(h.begin_switch(ROUTER, Some("a"), "c").unwrap().is_ok());
    }

    /// Sweep a crashed holder, whose path is unique to that run.
    #[test]
    fn a_dead_holder_is_swept() {
        let h = holds("dead");
        std::fs::create_dir_all(&h.dir).unwrap();
        // A pid no process has: `process_alive` rejects it.
        let dead = u32::MAX - 1;
        let hold = Hold {
            pid: dead,
            base_url: ROUTER.into(),
            what: "crashed".into(),
            taken_at: Utc::now(),
        };
        std::fs::write(
            h.dir.join("1-x.hold"),
            serde_json::to_string(&hold).unwrap(),
        )
        .unwrap();
        assert!(h.live(ROUTER).is_empty());
        assert!(!h.dir.join("1-x.hold").exists());
    }

    /// A reader must never unlink a path a new switcher could have
    /// replaced since the reader checked the old pid.
    #[test]
    fn pending_ignores_a_dead_switcher_without_removing_its_file() {
        let h = holds("dead-switch");
        std::fs::create_dir_all(&h.dir).unwrap();
        let switch = Switch {
            pid: u32::MAX - 1,
            base_url: ROUTER.into(),
            from: None,
            to: "b".into(),
            started_at: Utc::now(),
        };
        std::fs::write(
            h.switch_path(ROUTER),
            serde_json::to_string(&switch).unwrap(),
        )
        .unwrap();
        assert!(h.pending(ROUTER).is_none());
        assert!(
            h.switch_path(ROUTER).exists(),
            "pending removed the switch file"
        );
        assert!(h.try_hold(ROUTER, "next").unwrap().is_ok());
    }

    // A killed switcher whose pid has been reused. The file reads as live
    // but nobody holds the lock. Use a distinct time even on a coarse clock.
    fn orphan(h: &Holds, base: &str, to: &str) -> Switch {
        std::fs::create_dir_all(&h.dir).unwrap();
        let switch = Switch {
            pid: std::process::id(),
            base_url: base.into(),
            from: None,
            to: to.into(),
            started_at: Utc::now() - Duration::from_secs(60),
        };
        std::fs::write(h.switch_path(base), serde_json::to_vec(&switch).unwrap()).unwrap();
        switch
    }

    /// Cancel after the last check must leave a run waiting through the swap.
    #[test]
    fn cancel_keeps_runs_waiting_until_the_switch_drops() {
        let h = holds("cancel-run");
        let first = h.begin_switch(ROUTER, None, "b").unwrap().unwrap();
        assert!(first.still_pending());
        first.past_the_wait().unwrap();
        let outcomes = h.withdraw_all_switches().unwrap();
        assert!(matches!(outcomes.as_slice(), [Withdrawal::Asked(s)] if s.to == "b"));
        let pending = h.pending(ROUTER).unwrap();
        assert_eq!(pending.started_at, first.started_at);
        assert!(h.is_past_the_wait(ROUTER, &pending));
        assert!(h.try_hold(ROUTER, "next").unwrap().is_err());
        assert!(!first.still_pending());
        drop(first);
        assert!(h.pending(ROUTER).is_none());
        assert!(!h.switch_path(ROUTER).with_extension("withdraw").exists());
        assert!(h.try_hold(ROUTER, "next").unwrap().is_ok());
    }

    /// Cancel after the last check must not let a second load start beside the first.
    #[test]
    fn cancel_keeps_a_second_switch_out_until_the_first_drops() {
        let h = holds("cancel-switch");
        let first = h.begin_switch(ROUTER, None, "b").unwrap().unwrap();
        assert!(first.still_pending());
        h.withdraw_all_switches().unwrap();
        let Err(pending) = h.begin_switch(ROUTER, None, "c").unwrap() else {
            panic!("a second switch started during the first load");
        };
        assert_eq!(pending.to, "b");
        assert_eq!(pending.started_at, first.started_at);
        drop(first);
        assert!(h.begin_switch(ROUTER, None, "c").unwrap().is_ok());
    }

    /// A copy of the descriptor stands in for a child on its way to running
    /// its own program.
    #[test]
    fn a_finished_switch_lets_go_though_a_copy_of_its_lock_is_still_open() {
        let h = holds("copied-lock");
        let first = h.begin_switch(ROUTER, None, "b").unwrap().unwrap();
        let _copy = first._lock.0.try_clone().unwrap();
        assert!(try_switch_lock(&first.path, 1).unwrap().is_none());
        drop(first);
        assert!(try_switch_lock(&h.switch_path(ROUTER), 1)
            .unwrap()
            .is_some());
    }

    /// Cancel and replacement cannot slip between Drop's identity read and
    /// unlink. Even a hand-written replacement must survive the old guard.
    #[test]
    fn a_finishing_switch_keeps_the_lock_and_spares_a_replacement() {
        let h = holds("replace");
        let first = h.begin_switch(ROUTER, None, "b").unwrap().unwrap();
        let replacement = orphan(&h, ROUTER, "c");
        assert!(!first.still_pending());
        let locked = try_switch_lock(&first.path, 1).unwrap().is_none();
        drop(first);
        assert_eq!(
            h.pending(ROUTER).unwrap().started_at,
            replacement.started_at
        );
        assert!(
            locked,
            "another writer could replace the file during cleanup"
        );
        assert!(try_switch_lock(&h.switch_path(ROUTER), 1)
            .unwrap()
            .is_some());
    }

    /// Cancel can remove a killed switcher's file and all three markers,
    /// even when the pid has since been reused.
    #[test]
    fn cancel_removes_an_orphan_and_its_markers() {
        let h = holds("withdraw");
        let old = orphan(&h, ROUTER, "b");
        let path = h.switch_path(ROUTER);
        let markers = ["now", "past", "withdraw"];
        for ext in markers {
            write_marker(&path.with_extension(ext), old.pid, old.started_at).unwrap();
        }
        assert!(matches!(h.withdraw_switch(ROUTER), Some(Withdrawal::Removed(s)) if s.to == "b"));
        for ext in markers {
            assert!(!path.with_extension(ext).exists(), "cancel left .{ext}");
        }
        assert!(h.try_hold(ROUTER, "next").unwrap().is_ok());
        assert!(h.withdraw_switch(ROUTER).is_none());
    }

    /// A reused pid must not keep the next switch from replacing an orphan.
    #[test]
    fn a_new_switch_replaces_an_orphan_and_ignores_its_withdrawal() {
        let h = holds("take-over");
        let old = orphan(&h, ROUTER, "b");
        let marker = h.switch_path(ROUTER).with_extension("withdraw");
        write_marker(&marker, old.pid, old.started_at).unwrap();
        assert_eq!(h.pending(ROUTER).unwrap().to, "b");
        let next = h
            .begin_switch(ROUTER, None, "c")
            .unwrap()
            .expect("orphan blocked takeover");
        assert_eq!(h.pending(ROUTER).unwrap().to, "c");
        assert!(next.still_pending());
        drop(next);
        assert!(marker.exists());
        assert!(h.withdraw_all_switches().unwrap().is_empty());
        assert!(!marker.exists());
    }

    /// An unreadable live switch cannot be addressed. Only after the lock
    /// is released can cancel safely clear the damaged file.
    #[test]
    fn cancel_leaves_an_unreadable_live_switch_in_place() {
        let h = holds("unreadable-switch");
        let first = h.begin_switch(ROUTER, None, "b").unwrap().unwrap();
        let path = h.switch_path(ROUTER);
        std::fs::write(&path, b"not json").unwrap();
        assert!(matches!(h.withdraw_switch(ROUTER), Some(Withdrawal::Asked(s)) if s.pid == 0));
        assert!(!path.with_extension("withdraw").exists());
        assert!(!first.still_pending());
        assert!(h.pending(ROUTER).is_some());
        drop(first);
        assert!(matches!(h.withdraw_switch(ROUTER), Some(Withdrawal::Removed(s)) if s.pid == 0));
        assert!(h.pending(ROUTER).is_none());
    }

    /// Between locking and publication (or removal and unlock), a competing
    /// switch must retry later and a sweep must leave the router alone.
    #[test]
    fn a_locked_router_without_json_is_busy_and_its_markers_survive() {
        use std::os::unix::fs::PermissionsExt;

        let h = holds("starting");
        std::fs::create_dir_all(&h.dir).unwrap();
        let path = h.switch_path(ROUTER);
        let lock = try_switch_lock(&path, 1).unwrap().unwrap();
        assert_eq!(
            lock.0.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        let marker = path.with_extension("now");
        std::fs::write(&marker, b"").unwrap();
        let temp = path.with_extension("withdraw.old.tmp");
        old_temp(&temp);
        let Err(err) = h.begin_switch(ROUTER, None, "c") else {
            panic!("a switch started while another held the lock");
        };
        assert!(err.to_string().contains("starting or finishing"));
        h.withdraw_all_switches().unwrap();
        assert!(marker.exists());
        assert!(temp.exists());
        drop(lock);
        h.withdraw_all_switches().unwrap();
        assert!(!marker.exists());
        assert!(!temp.exists());
        assert!(path.with_extension("lock").exists());
    }

    fn old_temp(path: &Path) {
        File::create(path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(600))
            .unwrap();
    }

    /// "Switch now" reaches the switch that is waiting, and only that one: a
    /// marker left by a withdrawn switch does not hurry the next, a switch to
    /// another model is never hurried in the asked one's name, and nothing
    /// pending is nothing to ask.
    #[test]
    fn switch_now_reaches_the_waiting_switch_and_no_later_one() {
        let h = holds("now");
        let marker = h.switch_path(ROUTER).with_extension("now");
        assert!(
            h.request_now(ROUTER, "b").unwrap().is_none(),
            "nothing pending"
        );
        let first = h.begin_switch(ROUTER, Some("a"), "b").unwrap().unwrap();
        assert!(!first.now_requested());
        assert!(
            h.request_now(ROUTER, "c").unwrap().is_none(),
            "a switch to b was hurried in c's name"
        );
        assert!(!first.now_requested());
        assert_eq!(
            h.request_now(ROUTER, "b").unwrap().map(|s| s.to),
            Some("b".into())
        );
        assert!(first.now_requested());

        // Restore the marker after drop as a killed switcher would leave it.
        let stale = std::fs::read(&marker).unwrap();
        assert!(matches!(
            h.withdraw_switch(ROUTER),
            Some(Withdrawal::Asked(_))
        ));
        assert!(marker.exists(), "cancel swept a live switch's marker");
        drop(first);
        assert!(!marker.exists(), "the switch left its marker");
        std::fs::write(&marker, &stale).unwrap();
        let next = h.begin_switch(ROUTER, Some("a"), "c").unwrap().unwrap();
        assert!(
            !next.now_requested(),
            "a withdrawn switch's marker hurried the next"
        );
        drop(next);

        // A stray marker with no JSON is still swept.
        assert!(marker.exists());
        h.withdraw_all_switches().unwrap();
        assert!(!marker.exists(), "cancel-switch left a stale marker");

        // A finished switch takes its marker with it.
        let s = h.begin_switch(ROUTER, Some("a"), "d").unwrap().unwrap();
        h.request_now(ROUTER, "d").unwrap().unwrap();
        drop(s);
        assert!(!marker.exists());

        // An unreadable switch file gives us no identity to hurry.
        std::fs::write(h.switch_path(ROUTER), b"not json").unwrap();
        assert!(h
            .request_now(ROUTER, "(unreadable switch file)")
            .unwrap()
            .is_none());
    }

    /// Two "switch now" taps at once both land: each writes through its own
    /// temp file, where one fixed name let the second's rename fail on the
    /// first's and report a failure for a hurry that had worked.
    #[test]
    fn concurrent_hurries_all_land() {
        let h = std::sync::Arc::new(holds("now-race"));
        let s = h.begin_switch(ROUTER, Some("a"), "b").unwrap().unwrap();
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let h = std::sync::Arc::clone(&h);
                std::thread::spawn(move || {
                    (0..50)
                        .map(|_| h.request_now(ROUTER, "b"))
                        .filter(|r| !matches!(r, Ok(Some(_))))
                        .count()
                })
            })
            .collect();
        let failed: usize = threads.into_iter().map(|t| t.join().unwrap()).sum();
        assert_eq!(failed, 0, "a concurrent hurry reported failure");
        assert!(s.now_requested());
        let temps = std::fs::read_dir(&h.dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(temps, 0, "a hurry left its temp file behind");
    }

    /// Past its wait, a switch has nothing for "switch now" to hurry:
    /// `request_now` refuses it, and the marker is keyed like `.now` — one
    /// left by a withdrawn switch says nothing about the next, and every way
    /// a switch ends takes it.
    #[test]
    fn a_switch_past_its_wait_is_not_hurried() {
        let h = holds("past");
        let marker = h.switch_path(ROUTER).with_extension("past");
        let first = h.begin_switch(ROUTER, Some("a"), "b").unwrap().unwrap();
        let pending = h.pending(ROUTER).unwrap();
        assert!(!h.is_past_the_wait(ROUTER, &pending));
        first.past_the_wait().unwrap();
        assert!(h.is_past_the_wait(ROUTER, &pending));
        assert!(
            h.request_now(ROUTER, "b").unwrap().is_none(),
            "hurried a switch that had stopped waiting"
        );
        assert!(!first.now_requested());

        // A stale marker (put back as a killed switcher would leave it)
        // says nothing about the next switch.
        let stale = std::fs::read(&marker).unwrap();
        assert!(matches!(
            h.withdraw_switch(ROUTER),
            Some(Withdrawal::Asked(_))
        ));
        assert!(marker.exists(), "cancel swept a live switch's marker");
        drop(first);
        assert!(!marker.exists(), "the switch left its marker");
        std::fs::write(&marker, &stale).unwrap();
        let next = h.begin_switch(ROUTER, Some("a"), "c").unwrap().unwrap();
        assert!(!h.is_past_the_wait(ROUTER, &h.pending(ROUTER).unwrap()));
        assert!(h.request_now(ROUTER, "c").unwrap().is_some());
        drop(next);

        // `cancel-switch` sweeps what is left, old temp files included, and
        // leaves a young one — a write in progress.
        let old_tmp = h.dir.join("switch-x.now.old.tmp");
        let young_tmp = h.dir.join("switch-x.now.young.tmp");
        old_temp(&old_tmp);
        std::fs::write(&young_tmp, b"").unwrap();
        assert!(marker.exists());
        h.withdraw_all_switches().unwrap();
        assert!(!marker.exists(), "cancel-switch left a stale .past");
        assert!(!old_tmp.exists(), "cancel-switch left an old temp file");
        assert!(
            young_tmp.exists(),
            "cancel-switch swept a write in progress"
        );

        // A switch that ends normally takes its own marker.
        let s = h.begin_switch(ROUTER, Some("a"), "d").unwrap().unwrap();
        s.past_the_wait().unwrap();
        drop(s);
        assert!(!marker.exists());
    }

    /// A hold this build cannot read is held while its pid lives — on every
    /// router, since which is unknown — and `--now` still reaches it; once
    /// its pid is gone it is swept like any other.
    #[test]
    fn an_unreadable_hold_is_held_while_its_process_lives() {
        let h = holds("unreadable");
        std::fs::create_dir_all(&h.dir).unwrap();
        let alive = h.dir.join(format!("{}-x.hold", std::process::id()));
        std::fs::write(&alive, b"{ a newer format }").unwrap();
        let live = h.live(ROUTER);
        assert_eq!(
            live.len(),
            1,
            "an unreadable hold of a live process let a switch go"
        );
        assert_eq!(
            h.live("http://127.0.0.1:9090").len(),
            1,
            "held on every router"
        );
        assert_eq!(h.cancel_holders(ROUTER), 1, "--now could not reach it");
        assert!(alive.with_extension("cancel").exists());

        let dead = h.dir.join(format!("{}-y.hold", u32::MAX - 1));
        std::fs::write(&dead, b"garbage").unwrap();
        h.live(ROUTER);
        assert!(!dead.exists(), "a dead holder's unreadable file is swept");
    }

    /// `cancel-switch` reaches every switch file there is, whichever router it
    /// names and whether or not it can be read.
    #[test]
    fn every_switch_file_can_be_withdrawn() {
        let h = holds("withdraw-all");
        orphan(&h, ROUTER, "b");
        orphan(&h, "http://127.0.0.1:9090", "c");
        std::fs::write(h.dir.join("switch-elsewhere.json"), b"damaged").unwrap();
        let mut to: Vec<String> = h
            .withdraw_all_switches()
            .unwrap()
            .into_iter()
            .map(|outcome| match outcome {
                Withdrawal::Removed(s) => s.to,
                Withdrawal::Asked(_) | Withdrawal::Failed(..) => {
                    panic!("an orphan was treated as live, or not reached")
                }
            })
            .collect();
        to.sort();
        assert_eq!(to, ["(unreadable switch file)", "b", "c"]);
        assert!(h.pending(ROUTER).is_none());
        assert!(h.pending("http://127.0.0.1:9090").is_none());
    }

    /// "Switch now" reaches the holder, and only holders of that router.
    #[test]
    fn switch_now_asks_each_holder_on_that_router_to_stop() {
        let h = holds("now");
        let mine = h.try_hold(ROUTER, "web chat").unwrap().unwrap();
        let other = h
            .try_hold("http://127.0.0.1:9090", "elsewhere")
            .unwrap()
            .unwrap();
        assert_eq!(h.cancel_holders(ROUTER), 1);
        assert!(mine.cancel_requested());
        assert!(!other.cancel_requested());
        drop(mine);
        let next = h.try_hold(ROUTER, "next").unwrap().unwrap();
        assert!(
            !next.cancel_requested(),
            "a cancel must not outlive its hold"
        );
    }

    /// A run waiting for a switch starts once it clears, and is told once.
    #[tokio::test]
    async fn a_waiting_run_starts_when_the_switch_clears() {
        let h = std::sync::Arc::new(holds("clears"));
        let switching = h.begin_switch(ROUTER, Some("a"), "b").unwrap().unwrap();
        let told = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let waiter = {
            let (h, told) = (std::sync::Arc::clone(&h), std::sync::Arc::clone(&told));
            tokio::spawn(async move {
                h.hold_when_clear(ROUTER, "web chat", |_| {
                    told.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                })
                .await
                .unwrap()
            })
        };
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert!(
            !waiter.is_finished(),
            "a run started under a pending switch"
        );
        drop(switching);
        let held = tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .expect("the run never started after the switch cleared")
            .unwrap();
        assert_eq!(told.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(h.live(ROUTER).len(), 1);
        drop(held);
    }

    /// A cancel that cannot act says so: with a switch live and the holds
    /// directory read-only, the withdraw marker cannot be written, and the
    /// answer is `Failed`, never "no switch was pending" (review of #1099).
    /// An unreadable holds directory is an error the same way.
    #[test]
    fn a_cancel_that_cannot_act_says_so() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return; // root writes through a read-only directory
        }
        let h = holds("cancel-fails");
        let switching = h.begin_switch(ROUTER, Some("a"), "b").unwrap().unwrap();
        let open = std::fs::metadata(&h.dir).unwrap().permissions();
        std::fs::set_permissions(&h.dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let outcome = h.withdraw_switch(ROUTER);
        let all = h.withdraw_all_switches();
        std::fs::set_permissions(&h.dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = h.withdraw_all_switches();
        std::fs::set_permissions(&h.dir, open).unwrap();

        assert!(
            matches!(&outcome, Some(Withdrawal::Failed(s, _)) if s.to == "b"),
            "a cancel that could not write its marker was not reported: {outcome:?}"
        );
        assert!(
            matches!(all.unwrap().as_slice(), [Withdrawal::Failed(s, _)] if s.to == "b"),
            "withdraw_all folded the failure away"
        );
        assert!(
            unreadable.is_err(),
            "an unreadable holds directory read as no switches"
        );
        assert!(
            switching.still_pending(),
            "a failed cancel still withdrew the switch"
        );
        assert!(
            holds("cancel-missing")
                .withdraw_all_switches()
                .unwrap()
                .is_empty(),
            "a holds directory that does not exist is no switches"
        );
    }
}
