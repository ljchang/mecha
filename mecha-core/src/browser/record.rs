//! What one browse did, step by step, for the owner to look at
//! (`docs/BROWSER-DESIGN.md` §7): the action, the address, and a picture of
//! the page after it.
//!
//! **Files, one directory a browse** (`~/.mecha/browser-runs/<id>/`),
//! because a browse runs in whichever process was asked: the web app's, a
//! schedule's, a released proposal's. The web app reads them all.
//!
//! **Nothing is kept unless the run says where it belongs**
//! ([`crate::tool::ToolCtx::browse_session`]). An incognito chat, an eval
//! case and a run with no transcript name none, and leave nothing here.
//!
//! **A record is never why a browse fails.** Each write that goes wrong is
//! a warning, and the browse goes on.
//!
//! **No model reads one.** A page's words and pictures reach a model through
//! the browser tool, marked as from outside, and not through here: no tool
//! names this directory, and a file tool's jail does not hold it.
//!
//! The pictures are the open browser's, which is signed in nowhere, so they
//! are ordinary private files. A site session's are the vault's to hold
//! (V16), and must never be written here.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// How long an ended browse's record is kept: the window Autopilot shows.
pub const KEEP: chrono::Duration = chrono::Duration::days(7);
/// The most pictures one browse keeps; a driver has 40 turns.
const MAX_SHOTS: u32 = 200;
/// The largest picture kept.
const MAX_SHOT_BYTES: usize = 4 * 1024 * 1024;
/// How much of any one piece of text a record holds.
const MAX_TEXT: usize = 300;

const RUN: &str = "run.json";
const STEPS: &str = "steps.jsonl";
const LOCK: &str = "lock";

/// One browse.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowseRun {
    pub id: String,
    /// The transcript of the run that asked. Forgetting it removes this.
    pub session_id: String,
    /// The `browse` call in that transcript, where one is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    pub task: String,
    /// The owner's site it reads, in the vault's browser. There is no live
    /// view of one here, and no picture (V16).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting: bool,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
}

/// One action of the browser's, and the page it left.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Step {
    pub n: u32,
    pub at: DateTime<Utc>,
    pub action: String,
    /// What it acted on: an address, or a line of the page's outline.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub on: String,
    /// What was typed or chosen.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub with: String,
    /// The page afterwards.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Why it did not work. Absent for a step that did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Whether `shot(n)` has a picture.
    #[serde(default)]
    pub shot: bool,
}

/// `s` in one line, cut to [`MAX_TEXT`], with nothing in it that would show
/// as other than itself.
fn short(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.trim().chars().enumerate() {
        if i == MAX_TEXT {
            out.push('…');
            break;
        }
        match c {
            c if c.is_whitespace() => out.push(' '),
            c if c.is_control() || crate::title::is_format_char(c) => {}
            c => out.push(c),
        }
    }
    out
}

/// Where the records are.
pub fn root_under(home: &Path) -> PathBuf {
    home.join("browser-runs")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Take `path`'s lock if nobody holds it.
fn try_lock(path: &Path, create: bool) -> std::io::Result<Option<std::fs::File>> {
    let file = std::fs::OpenOptions::new()
        .create(create)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// The writer of one browse's record, held for as long as it runs.
#[derive(Debug)]
pub struct Recorder {
    dir: PathBuf,
    state: Mutex<State>,
    /// Held to say the browse is running. The kernel lets go of it however
    /// the process ends, so a killed run never reads as live.
    _lock: std::fs::File,
}

#[derive(Debug)]
struct State {
    run: BrowseRun,
    steps: u32,
}

pub struct Waiting<'a>(&'a Recorder);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.0.set_waiting(false) {
            tracing::warn!("could not clear the browser wait: {e}");
        }
    }
}

impl Recorder {
    fn set_waiting(&self, waiting: bool) -> Result<()> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.run.waiting = waiting;
        write_private(&self.dir.join(RUN), &serde_json::to_vec_pretty(&state.run)?)?;
        Ok(())
    }

    pub fn waiting(&self) -> Result<Waiting<'_>> {
        self.set_waiting(true)?;
        Ok(Waiting(self))
    }

    /// Begin a record, and clear out the ones past [`KEEP`].
    pub fn start(
        root: &Path,
        session_id: &str,
        call_id: Option<&str>,
        task: &str,
        now: DateTime<Utc>,
    ) -> Result<Recorder> {
        Recorder::start_on(root, session_id, call_id, None, task, now)
    }

    /// [`Recorder::start`], for a browse of `site`.
    pub fn start_on(
        root: &Path,
        session_id: &str,
        call_id: Option<&str>,
        site: Option<&str>,
        task: &str,
        now: DateTime<Utc>,
    ) -> Result<Recorder> {
        ensure!(!session_id.is_empty(), "a browse record names its session");
        crate::create_private_dir(root).with_context(|| format!("creating {}", root.display()))?;
        sweep(root, now);
        let run = BrowseRun {
            id: crate::session::Session::new_id(),
            session_id: session_id.into(),
            call_id: call_id.map(String::from),
            task: short(task),
            site: site.map(String::from),
            waiting: false,
            started_at: now,
            ended_at: None,
        };
        // Built under a name no reader lists, and named once the lock is
        // held: a reader never sees a running browse as one that died.
        let (building, dir) = (root.join(format!(".{}", run.id)), root.join(&run.id));
        crate::create_private_dir(&building)?;
        let made = (|| -> Result<std::fs::File> {
            let lock = try_lock(&building.join(LOCK), true)?.context("a new record is locked")?;
            write_private(&building.join(RUN), &serde_json::to_vec_pretty(&run)?)?;
            std::fs::rename(&building, &dir)?;
            Ok(lock)
        })();
        if made.is_err() {
            let _ = std::fs::remove_dir_all(&building);
        }
        Ok(Recorder {
            dir,
            state: Mutex::new(State { run, steps: 0 }),
            _lock: made?,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Record one step. `step.n`, `step.at` and `step.shot` are filled here.
    pub fn step(&self, mut step: Step, picture: Option<&[u8]>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.steps += 1;
        step.n = state.steps;
        step.at = Utc::now();
        for text in [
            &mut step.action,
            &mut step.on,
            &mut step.with,
            &mut step.address,
            &mut step.title,
        ] {
            *text = short(text);
        }
        step.error = step.error.as_deref().map(short);
        let wrote = (|| -> Result<()> {
            step.shot = match picture {
                Some(jpeg) if step.n <= MAX_SHOTS && jpeg.len() <= MAX_SHOT_BYTES => {
                    write_private(&self.dir.join(shot_name(step.n)), jpeg)?;
                    true
                }
                _ => false,
            };
            let mut line = serde_json::to_vec(&step)?;
            line.push(b'\n');
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(self.dir.join(STEPS))?
                .write_all(&line)?;
            Ok(())
        })();
        if let Err(e) = wrote {
            tracing::warn!("a browser step was not recorded: {e:#}");
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap_or_else(|e| e.into_inner());
        state.run.waiting = false;
        state.run.ended_at = Some(Utc::now());
        // A forgotten session's record is gone, and is not written back.
        if !self.dir.is_dir() {
            return;
        }
        let wrote = serde_json::to_vec_pretty(&state.run)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| write_private(&self.dir.join(RUN), &bytes));
        if let Err(e) = wrote {
            tracing::warn!("a browse's end was not recorded: {e:#}");
        }
    }
}

fn shot_name(n: u32) -> String {
    format!("{n:03}.jpg")
}

/// Whether the browse in `dir` is running: its lock is held.
fn running(dir: &Path) -> bool {
    matches!(try_lock(&dir.join(LOCK), false), Ok(None))
}

/// Remove what ended before [`KEEP`] ago. A record whose own words cannot be
/// read is aged by its directory.
fn sweep(root: &Path, now: DateTime<Utc>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for dir in entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
        let written = || {
            let at = std::fs::metadata(&dir).ok()?.modified().ok()?;
            Some(DateTime::<Utc>::from(at))
        };
        let at = read_run(&dir)
            .ok()
            .map(|r| r.ended_at.unwrap_or(r.started_at))
            .or_else(written);
        if at.is_some_and(|at| now - at > KEEP) && !running(&dir) {
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                tracing::warn!("an old browse record was not removed: {e}");
            }
        }
    }
}

fn read_run(dir: &Path) -> Result<BrowseRun> {
    let text = std::fs::read_to_string(dir.join(RUN))?;
    let mut run: BrowseRun = serde_json::from_str(&text)?;
    run.waiting &= run.ended_at.is_none() && run.site.is_some() && running(dir);
    Ok(run)
}

/// Whose state a reader is told.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Listed {
    #[serde(flatten)]
    pub run: BrowseRun,
    pub running: bool,
    pub steps: usize,
    pub failed: usize,
}

/// Every browse on record, newest first, and how many could not be read.
/// A home with none is no rows. Writes nothing.
pub fn list(root: &Path) -> Result<(Vec<Listed>, usize)> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((vec![], 0)),
        Err(e) => return Err(e).with_context(|| format!("reading {}", root.display())),
    };
    let (mut out, mut unreadable) = (vec![], 0);
    for entry in entries {
        let dir = entry?.path();
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !valid_id(name) {
            continue;
        }
        match read_run(&dir).and_then(|run| Ok((run, steps_in(&dir)?))) {
            Ok((run, steps)) => out.push(Listed {
                running: run.ended_at.is_none() && running(&dir),
                run,
                steps: steps.len(),
                failed: steps.iter().filter(|s| s.error.is_some()).count(),
            }),
            Err(_) => unreadable += 1,
        }
    }
    out.sort_by(|a, b| (b.run.started_at, &b.run.id).cmp(&(a.run.started_at, &a.run.id)));
    Ok((out, unreadable))
}

/// The steps in `dir`. A line that cannot be read is a step that is known to
/// have happened, so it is shown as one and never dropped.
fn steps_in(dir: &Path) -> Result<Vec<Step>> {
    let text = match std::fs::read_to_string(dir.join(STEPS)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    Ok(text
        .lines()
        .enumerate()
        .map(|(i, line)| {
            serde_json::from_str(line).unwrap_or_else(|_| Step {
                n: i as u32 + 1,
                action: "unknown".into(),
                error: Some("this step's record cannot be read".into()),
                ..Step::default()
            })
        })
        .collect())
}

/// One browse with its steps. `None`: no such record.
pub fn read(root: &Path, id: &str) -> Result<Option<(Listed, Vec<Step>)>> {
    let dir = root.join(id);
    if !valid_id(id) || !dir.is_dir() {
        return Ok(None);
    }
    let run = read_run(&dir).with_context(|| format!("reading browse record {id}"))?;
    let steps = steps_in(&dir)?;
    let listed = Listed {
        running: run.ended_at.is_none() && running(&dir),
        run,
        steps: steps.len(),
        failed: steps.iter().filter(|s| s.error.is_some()).count(),
    };
    Ok(Some((listed, steps)))
}

/// Where `id`'s record is, if there is one.
pub fn dir_of(root: &Path, id: &str) -> Option<PathBuf> {
    let dir = root.join(id);
    (valid_id(id) && dir.is_dir()).then_some(dir)
}

/// A step's picture, a JPEG.
pub fn shot(root: &Path, id: &str, n: u32) -> Option<Vec<u8>> {
    if !valid_id(id) {
        return None;
    }
    std::fs::read(root.join(id).join(shot_name(n))).ok()
}

/// Remove every record of `session_id`'s browses, a running one's too.
/// Fails when any record cannot be read, since it may be that session's.
pub fn forget(root: &Path, session_id: &str) -> Result<usize> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e).with_context(|| format!("reading {}", root.display())),
    };
    let (mut removed, mut unreadable) = (0, 0);
    for entry in entries {
        let dir = entry?.path();
        if !dir.is_dir() {
            continue;
        }
        match read_run(&dir) {
            Ok(run) if run.session_id == session_id => {
                std::fs::remove_dir_all(&dir)
                    .with_context(|| format!("removing {}", dir.display()))?;
                removed += 1;
            }
            Ok(_) => {}
            // A start cut off before its record was whole: it says nobody's
            // session, and must not hold up forgetting another (review of
            // #1207). One that got as far as naming its own is read above.
            Err(_)
                if !dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(valid_id) => {}
            Err(_) => unreadable += 1,
        }
    }
    ensure!(
        unreadable == 0,
        "{unreadable} browse record(s) under {} could not be read, so whose they are is unknown",
        root.display()
    );
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    fn start(root: &Path, session: &str) -> Recorder {
        Recorder::start(root, session, Some("call-1"), "look it up", Utc::now()).unwrap()
    }

    fn click(error: Option<&str>) -> Step {
        Step {
            action: "click".into(),
            on: "button \"Go\"".into(),
            address: "https://example.com/".into(),
            error: error.map(String::from),
            ..Step::default()
        }
    }

    #[test]
    fn a_browse_is_running_until_its_recorder_goes_and_keeps_its_steps() {
        let dir = TestDir::new("browse-record");
        let root = root_under(&dir);
        let recorder = start(&root, "s-1");
        recorder.step(click(None), Some(b"one"));
        recorder.step(click(Some("no such element")), Some(b"two"));
        recorder.step(click(None), None);
        let (listed, skipped) = list(&root).unwrap();
        assert_eq!((listed.len(), skipped), (1, 0));
        assert!(listed[0].running);
        assert_eq!((listed[0].steps, listed[0].failed), (3, 1));
        let id = listed[0].run.id.clone();
        drop(recorder);
        let (after, steps) = read(&root, &id).unwrap().unwrap();
        assert!(!after.running && after.run.ended_at.is_some());
        assert_eq!(after.run.call_id.as_deref(), Some("call-1"));
        assert_eq!(steps.iter().map(|s| s.n).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(steps[1].error.as_deref(), Some("no such element"));
        assert_eq!(shot(&root, &id, 2).unwrap(), b"two");
        assert!(steps[1].shot && !steps[2].shot);
        assert!(shot(&root, &id, 3).is_none());
    }

    /// A process that dies writes no end. The lock is what says so.
    #[test]
    fn a_record_with_no_end_and_no_lock_holder_is_not_running() {
        let dir = TestDir::new("browse-record");
        let root = root_under(&dir);
        let recorder = start(&root, "s-1");
        let copy = root.join("died");
        crate::create_private_dir(&copy).unwrap();
        for name in [RUN, LOCK] {
            std::fs::copy(recorder.dir().join(name), copy.join(name)).unwrap();
        }
        assert!(!read(&root, "died").unwrap().unwrap().0.running);
        assert!(list(&root).unwrap().0.iter().any(|l| l.running));
    }

    #[test]
    fn an_old_record_goes_at_the_next_start_and_a_running_one_stays() {
        let dir = TestDir::new("browse-record");
        let root = root_under(&dir);
        let long_ago = Utc::now() - KEEP - chrono::Duration::hours(1);
        let running = Recorder::start(&root, "s-1", None, "t", long_ago).unwrap();
        let died = root.join("died");
        crate::create_private_dir(&died).unwrap();
        std::fs::copy(running.dir().join(RUN), died.join(RUN)).unwrap();
        let _next = start(&root, "s-2");
        assert!(running.dir().is_dir() && !died.exists());
    }

    #[test]
    fn forgetting_a_session_takes_its_browses_and_no_others() {
        let dir = TestDir::new("browse-record");
        let root = root_under(&dir);
        assert_eq!(forget(&root, "s-1").unwrap(), 0);
        let mine = start(&root, "s-1");
        let theirs = start(&root, "s-2");
        assert_eq!(forget(&root, "s-1").unwrap(), 1);
        let gone = mine.dir().to_path_buf();
        // One still running writes nothing back.
        mine.step(click(None), Some(b"x"));
        drop(mine);
        assert!(!gone.exists() && theirs.dir().is_dir());
        // Starts cut off: one before it said whose, one after.
        crate::create_private_dir(&root.join(".empty")).unwrap();
        let named = root.join(".named");
        crate::create_private_dir(&named).unwrap();
        let run = std::fs::read_to_string(theirs.dir().join(RUN)).unwrap();
        std::fs::write(named.join(RUN), run.replace("s-2", "s-1")).unwrap();
        assert_eq!(forget(&root, "s-1").unwrap(), 1);
        assert!(!named.exists() && theirs.dir().is_dir());
        std::fs::write(theirs.dir().join(RUN), "{").unwrap();
        assert!(forget(&root, "s-1").is_err(), "unknown is not clean");
    }

    #[test]
    fn a_name_that_is_not_an_id_reads_nothing() {
        let dir = TestDir::new("browse-record");
        let root = root_under(&dir);
        let r = start(&root, "s-1");
        std::fs::copy(r.dir().join(RUN), dir.join(RUN)).unwrap();
        for id in ["..", "", ".", "a/b", "../browser-runs"] {
            assert!(read(&root, id).unwrap().is_none(), "{id}");
            assert!(shot(&root, id, 1).is_none(), "{id}");
        }
    }

    #[test]
    fn waiting_lasts_only_as_long_as_the_question_and_its_run() {
        let old = r#"{"id":"a","session_id":"s","task":"t","started_at":"2026-12-28T00:00:00Z"}"#;
        let run: BrowseRun = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&run).unwrap(), old);
        let dir = TestDir::new("waiting");
        let root = root_under(&dir);
        let recorder = Recorder::start_on(&root, "s", None, Some("acme"), "t", Utc::now()).unwrap();
        let waiting = recorder.waiting().unwrap();
        assert!(list(&root).unwrap().0[0].run.waiting);
        let copy = root.join("died");
        crate::create_private_dir(&copy).unwrap();
        std::fs::copy(recorder.dir().join(RUN), copy.join(RUN)).unwrap();
        assert!(!read_run(&copy).unwrap().waiting);
        drop(waiting);
        assert!(!read_run(recorder.dir()).unwrap().waiting);
    }

    #[test]
    fn a_pages_words_are_kept_short_and_plain() {
        assert_eq!(short(" a\u{202e}b\u{1b}[2J\nc "), "ab[2J c");
        assert_eq!(short(&"x".repeat(900)).chars().count(), MAX_TEXT + 1);
    }
}
