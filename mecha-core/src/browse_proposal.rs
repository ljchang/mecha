//! Browses a conversation holding private data proposed, kept until the
//! owner releases or rejects them (`docs/BROWSER-DESIGN.md` §8 item 3, BR4).
//!
//! The interlock refuses `browse` in a conversation that holds private data,
//! because the task's words could carry it out. What the model may do there is
//! write the task down here (`propose_browse`). **The owner's read of the
//! whole task is the gate**: nothing runs until the owner releases it, and
//! what then runs is that text, in a fresh driver holding the browser alone.
//!
//! - **No auto path** (BR4). [`BrowseProposalStore::start`] is the one way
//!   out of [`PROPOSED`] that runs anything, and its one caller is the
//!   owner's `mecha browses accept`. Unlike a proposed job, no record says
//!   who accepted: there is one answer.
//! - **The conversation is required**: the answer returns to the call that
//!   asked, by its id.
//! - **A run holds a lock for its life** ([`RunLock`]), so a record left
//!   [`RUNNING`] by a process that died is told from one still at work
//!   ([`BrowseProposalStore::settle_interrupted`]) without trusting a pid.
//! - **The answer is from outside.** It is stored with that said, unknown
//!   reads as outside, and it is claimed once ([`BrowseProposalStore::claim`])
//!   by the host that lands it.
//!
//! The shape is `job_proposal`'s: one private JSON per item, written beside
//! and renamed, a lock for writers, unreadable records counted.

use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::agent::Taint;

/// `proposed` | `running` | `done` | `failed` | `rejected`.
pub const PROPOSED: &str = "proposed";
pub const RUNNING: &str = "running";
pub const DONE: &str = "done";
pub const FAILED: &str = "failed";
pub const REJECTED: &str = "rejected";

/// How long a task may be. The owner reads all of it before it goes out, so
/// it is held to what a person reads whole.
pub const TASK_MAX_CHARS: usize = 2000;

/// How many undecided proposals one conversation may hold, said to the model.
pub const MAX_OPEN_PER_SESSION: usize = 3;

/// What became of a released browse, or of one the owner declined.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub text: String,
    #[serde(default)]
    pub is_error: bool,
    /// The text came from pages. Absent is unknown, and unknown is outside.
    #[serde(default = "yes")]
    pub external: bool,
}

fn yes() -> bool {
    true
}

impl Answer {
    /// The harness's own words about a browse that has no answer.
    pub fn harness(text: impl Into<String>) -> Self {
        Answer {
            text: text.into(),
            is_error: true,
            external: false,
        }
    }
}

/// One proposed browse.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowseProposal {
    pub id: String,
    pub status: String,
    /// The whole of what would leave this machine, in the model's words.
    pub task: String,
    /// The owner's site to read, signed in as them. None is the open browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    /// The conversation that asked, and the call its answer returns to.
    pub session_id: String,
    pub call_id: String,
    /// The conversation's taint when it asked. A record without it is
    /// unknown, which [`BrowseProposal::read_outside`] reads as outside.
    #[serde(default, deserialize_with = "crate::agent::stored_taint_opt")]
    pub taint: Option<Taint>,
    pub proposed_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Answer>,
    /// When a host took the answer to land it in the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_at: Option<DateTime<Utc>>,
}

impl BrowseProposal {
    pub fn is_proposed(&self) -> bool {
        self.status == PROPOSED
    }

    /// Whether the conversation had read outside content when it wrote this
    /// task: a page or a mail may have written the words.
    pub fn read_outside(&self) -> bool {
        self.taint.is_none_or(|t| t.untrusted)
    }

    /// Settled, with something the conversation has not been told.
    pub fn owes_an_answer(&self) -> bool {
        matches!(self.status.as_str(), DONE | FAILED | REJECTED)
            && self.answer.is_some()
            && self.delivered_at.is_none()
    }
}

/// Check and normalise a task. The error is a sentence the model can act on.
///
/// Text that would not render as itself is refused, never cleaned: the owner
/// decides by reading it, and an escape sequence or a bidi override could
/// show them other words than the ones that go out.
pub fn admit(task: &str) -> std::result::Result<String, String> {
    let task = task.replace("\r\n", "\n");
    let task = task.trim();
    if task.is_empty() {
        return Err("say what to do in the browser in `task`".into());
    }
    if task
        .chars()
        .any(|c| crate::title::is_format_char(c) || (c.is_control() && !matches!(c, '\n' | '\t')))
    {
        return Err("keep `task` to printable text: no control or formatting characters".into());
    }
    if task.chars().count() > TASK_MAX_CHARS {
        return Err(format!(
            "keep `task` to {TASK_MAX_CHARS} characters: the user reads all of it before it runs"
        ));
    }
    Ok(task.to_string())
}

/// The distinguishing tail of an id, for display.
pub fn short(id: &str) -> &str {
    id.rsplit_once('-').map(|(_, tail)| tail).unwrap_or(id)
}

pub struct BrowseProposalStore {
    root: PathBuf,
}

/// Holds the store's writer lock for as long as it lives.
struct StoreLock {
    _file: std::fs::File,
}

/// Held by the process running one browse, for as long as it runs. The
/// kernel lets go of it however that process ends.
pub struct RunLock {
    id: String,
    path: PathBuf,
    _file: std::fs::File,
}

impl Drop for RunLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Lock `path`, waiting for it or not. `None`: held by another.
fn flock(path: &Path, wait: bool) -> Result<Option<std::fs::File>> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    let how = if wait {
        libc::LOCK_EX
    } else {
        libc::LOCK_EX | libc::LOCK_NB
    };
    // SAFETY: flock on an fd we own, held open by the returned file.
    if unsafe { libc::flock(file.as_raw_fd(), how) } == 0 {
        return Ok(Some(file));
    }
    let e = std::io::Error::last_os_error();
    if !wait && e.kind() == std::io::ErrorKind::WouldBlock {
        return Ok(None);
    }
    Err(e).with_context(|| format!("locking {}", path.display()))
}

impl BrowseProposalStore {
    pub fn default_root() -> Result<PathBuf> {
        if let Ok(dir) = std::env::var("MECHA_BROWSE_PROPOSALS_DIR") {
            return Ok(PathBuf::from(dir));
        }
        Ok(crate::work::mecha_home()?.join("browse-proposals"))
    }

    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        crate::create_private_dir(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(BrowseProposalStore { root })
    }

    /// A handle on `root` that creates nothing: for a registry that is never
    /// executed (`setup::surface_only_registry`) and for readers.
    pub fn open_unchecked(root: PathBuf) -> Self {
        BrowseProposalStore { root }
    }

    pub fn open_default() -> Result<Self> {
        Self::open(Self::default_root()?)
    }

    /// Open at the default location only if it already exists.
    pub fn open_existing_default() -> Option<Self> {
        let root = Self::default_root().ok()?;
        root.is_dir().then_some(BrowseProposalStore { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, id: &str) -> Result<PathBuf> {
        ensure!(
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "invalid proposed browse id"
        );
        Ok(self.root.join(format!("{id}.json")))
    }

    /// Held across a read-modify-write, never across a run.
    fn lock(&self) -> Result<StoreLock> {
        let file = flock(&self.root.join(".lock"), true)?
            .context("the proposed browse store is locked")?;
        Ok(StoreLock { _file: file })
    }

    /// Every record, newest first, and how many could not be read.
    pub fn items_counting(&self) -> Result<(Vec<BrowseProposal>, usize)> {
        let mut out = Vec::new();
        let mut skipped = 0usize;
        let dir = match std::fs::read_dir(&self.root) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((out, 0)),
            Err(e) => return Err(e).context("reading the proposed browse store"),
        };
        for entry in dir {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(e) => {
                    skipped += 1;
                    tracing::warn!("skipping an unreadable proposed browse entry: {e}");
                    continue;
                }
            };
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<BrowseProposal>(&t).ok())
            {
                Some(p) => out.push(p),
                None => {
                    skipped += 1;
                    tracing::warn!(path = %path.display(), "skipping an unreadable proposed browse");
                }
            }
        }
        out.sort_by(|a, b| b.proposed_at.cmp(&a.proposed_at).then(b.id.cmp(&a.id)));
        Ok((out, skipped))
    }

    pub fn get(&self, id: &str) -> Result<BrowseProposal> {
        let text = std::fs::read_to_string(self.path(id)?)
            .with_context(|| format!("no such proposed browse: {id}"))?;
        let p: BrowseProposal = serde_json::from_str(&text)
            .with_context(|| format!("unreadable proposed browse: {id}"))?;
        ensure!(
            p.id == id,
            "proposed browse id does not match its file name"
        );
        Ok(p)
    }

    /// Resolve an abbreviated id, head or tail, and refuse an ambiguous one.
    pub fn find(&self, needle: &str) -> Result<BrowseProposal> {
        match self.get(needle) {
            Ok(p) => return Ok(p),
            Err(e) if self.path(needle).is_ok_and(|p| p.exists()) => return Err(e),
            Err(_) => {}
        }
        let mut matches: Vec<BrowseProposal> = self
            .items_counting()?
            .0
            .into_iter()
            .filter(|p| p.id.starts_with(needle) || p.id.ends_with(needle))
            .collect();
        match matches.len() {
            0 => anyhow::bail!("no such proposed browse: {needle}"),
            1 => Ok(matches.remove(0)),
            n => anyhow::bail!("{needle} matches {n} proposed browses; use more of the id"),
        }
    }

    fn put(&self, p: &BrowseProposal) -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let path = self.path(&p.id)?;
        let tmp = path.with_extension("json.tmp");
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(serde_json::to_string_pretty(p)?.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Record a task, by [`admit`]'s rule: what is stored is what `show`
    /// prints and what goes out.
    pub fn propose(
        &self,
        task: String,
        site: Option<String>,
        session_id: &str,
        call_id: &str,
        taint: Taint,
        now: DateTime<Utc>,
    ) -> Result<BrowseProposal> {
        ensure!(
            !session_id.is_empty() && !call_id.is_empty(),
            "a proposed browse needs the conversation and the call its answer returns to"
        );
        let task = admit(&task).map_err(anyhow::Error::msg)?;
        let p = BrowseProposal {
            id: crate::session::Session::new_id(),
            status: PROPOSED.into(),
            task,
            site,
            session_id: session_id.into(),
            call_id: call_id.into(),
            taint: Some(taint),
            proposed_at: now,
            decided_at: None,
            finished_at: None,
            answer: None,
            delivered_at: None,
        };
        let _lock = self.lock()?;
        // Counted under the lock, so two calls in one batch cannot both
        // squeeze under the cap; unknown is never "fewer than the cap".
        let (items, skipped) = self.items_counting()?;
        ensure!(
            skipped == 0,
            "the proposed browse store could not be read whole ({skipped} unreadable record(s) \
             under {})",
            self.root.display()
        );
        let mine: Vec<&BrowseProposal> = items
            .iter()
            .filter(|o| o.is_proposed() && o.session_id == p.session_id)
            .collect();
        ensure!(
            !mine
                .iter()
                .any(|o| (&o.task, &o.site) == (&p.task, &p.site)),
            "that browse is already proposed and waiting on the user's answer; mention it \
             instead of proposing it again"
        );
        ensure!(
            mine.len() < MAX_OPEN_PER_SESSION,
            "this conversation already has {} proposed browses waiting on the user's answer (at \
             most {MAX_OPEN_PER_SESSION}); mention them instead of proposing another",
            mine.len()
        );
        ensure!(
            !self.path(&p.id)?.try_exists()?,
            "proposed browse id collision"
        );
        self.put(&p)?;
        Ok(p)
    }

    /// Change one record under the lock. `f` may refuse, and then nothing is
    /// written.
    fn update(
        &self,
        id: &str,
        f: impl FnOnce(&mut BrowseProposal) -> Result<()>,
    ) -> Result<BrowseProposal> {
        let _lock = self.lock()?;
        let mut p = self.get(id)?;
        f(&mut p)?;
        self.put(&p)?;
        Ok(p)
    }

    fn undecided(p: &BrowseProposal) -> Result<()> {
        ensure!(
            p.is_proposed(),
            "proposed browse {} was already decided ({})",
            short(&p.id),
            p.status
        );
        Ok(())
    }

    /// The owner's release: the record becomes [`RUNNING`], once, and the
    /// caller holds its run. The lock is taken first, so no reader can see a
    /// running record with nobody behind it.
    pub fn start(&self, id: &str, now: DateTime<Utc>) -> Result<(BrowseProposal, RunLock)> {
        let path = self.path(id)?.with_extension("run");
        let file = flock(&path, false)?
            .with_context(|| format!("proposed browse {} is already running", short(id)))?;
        let run = RunLock {
            id: id.into(),
            path,
            _file: file,
        };
        let p = self.update(id, |p| {
            Self::undecided(p)?;
            p.status = RUNNING.into();
            p.decided_at = Some(now);
            Ok(())
        })?;
        Ok((p, run))
    }

    /// What the run came to. Taking the [`RunLock`] by value is what makes
    /// this the running process's alone to say.
    pub fn finish(
        &self,
        run: RunLock,
        answer: Answer,
        now: DateTime<Utc>,
    ) -> Result<BrowseProposal> {
        self.update(&run.id, |p| {
            ensure!(p.status == RUNNING, "it is not running ({})", p.status);
            p.status = if answer.is_error { FAILED } else { DONE }.into();
            p.answer = Some(answer);
            p.finished_at = Some(now);
            Ok(())
        })
    }

    /// A decline is a harness result, with the owner’s words only if supplied.
    pub fn reject(&self, id: &str, reason: &str, now: DateTime<Utc>) -> Result<BrowseProposal> {
        let reason = reason.trim();
        self.update(id, |p| {
            Self::undecided(p)?;
            p.status = REJECTED.into();
            p.decided_at = Some(now);
            p.answer = Some(Answer::harness(if reason.is_empty() {
                "The user declined this browse.".to_string()
            } else {
                format!("The user declined this browse: {reason}")
            }));
            Ok(())
        })
    }

    /// Fail every record left running by a process that is gone.
    pub fn settle_interrupted(&self, now: DateTime<Utc>) -> Result<()> {
        for p in self.items_counting()?.0 {
            if p.status != RUNNING {
                continue;
            }
            let path = self.path(&p.id)?.with_extension("run");
            let Some(file) = flock(&path, false)? else {
                continue;
            };
            let run = RunLock {
                id: p.id,
                path,
                _file: file,
            };
            // It may have finished between the read and the lock.
            if self.get(&run.id).is_ok_and(|p| p.status == RUNNING) {
                self.finish(
                    run,
                    Answer::harness("The browse stopped before it had an answer."),
                    now,
                )?;
            }
        }
        Ok(())
    }

    /// Take an answer to land it, once: a second host, or a second look,
    /// loses here. Taken before it lands, so a crash between the two loses
    /// the landing and never the answer, which stays in the record.
    pub fn claim(&self, id: &str, now: DateTime<Utc>) -> Result<BrowseProposal> {
        self.update(id, |p| {
            ensure!(p.owes_an_answer(), "nothing to deliver");
            p.delivered_at = Some(now);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    const PRIVATE: Taint = Taint {
        private: true,
        untrusted: false,
    };

    fn store() -> (TestDir, BrowseProposalStore) {
        let dir = TestDir::new("browse-proposals");
        let s = BrowseProposalStore::open(dir.join("store")).unwrap();
        (dir, s)
    }

    fn propose(s: &BrowseProposalStore, task: &str) -> BrowseProposal {
        s.propose(
            admit(task).unwrap(),
            None,
            "chat-1",
            "call-1",
            PRIVATE,
            Utc::now(),
        )
        .unwrap()
    }

    fn answer(text: &str) -> Answer {
        Answer {
            text: text.into(),
            is_error: false,
            external: true,
        }
    }

    #[test]
    fn a_task_is_kept_whole_or_refused() {
        assert_eq!(admit("  one\r\n\ttwo \n").unwrap(), "one\n\ttwo");
        for bad in ["", " \n ", "a\u{1b}[2Jb", "a\u{202e}b"] {
            assert!(admit(bad).is_err(), "{bad:?}");
        }
        assert!(admit(&"é".repeat(TASK_MAX_CHARS)).is_ok());
        assert!(admit(&"x".repeat(TASK_MAX_CHARS + 1)).is_err());
    }

    #[test]
    fn a_browse_is_released_once_and_its_answer_is_claimed_once() {
        let (_d, s) = store();
        let p = propose(&s, "read the opening hours");
        assert!(p.is_proposed() && !p.owes_an_answer());
        assert!(s.claim(&p.id, Utc::now()).is_err());

        let (running, run) = s.start(&p.id, Utc::now()).unwrap();
        assert_eq!(running.status, RUNNING);
        assert!(s.start(&p.id, Utc::now()).is_err(), "released twice");
        assert!(s.reject(&p.id, "no", Utc::now()).is_err());

        let done = s.finish(run, answer("nine to five"), Utc::now()).unwrap();
        assert!(done.status == DONE && done.owes_an_answer());
        assert!(s.start(&p.id, Utc::now()).is_err(), "run again");
        assert_eq!(
            s.claim(&p.id, Utc::now()).unwrap().answer,
            Some(answer("nine to five"))
        );
        assert!(s.claim(&p.id, Utc::now()).is_err(), "delivered twice");
    }

    #[test]
    fn a_declined_browse_never_runs_and_keeps_an_optional_reason() {
        let (_d, s) = store();
        let p = propose(&s, "look it up");
        let p = s.reject(&p.id, "  ", Utc::now()).unwrap();
        assert_eq!(p.status, REJECTED);
        assert_eq!(
            s.get(&p.id).unwrap().answer,
            Some(Answer::harness("The user declined this browse."))
        );
        assert!(p.owes_an_answer());
        assert!(s.start(&p.id, Utc::now()).is_err());

        let p = propose(&s, "another task");
        let p = s.reject(&p.id, "too personal", Utc::now()).unwrap();
        let said = p.answer.clone().unwrap();
        assert!(said.text.contains("too personal") && !said.external && said.is_error);
        assert!(p.owes_an_answer());
        assert!(s.start(&p.id, Utc::now()).is_err());
    }

    #[test]
    fn only_a_run_whose_process_is_gone_is_settled() {
        let (_d, s) = store();
        let p = propose(&s, "a slow page");
        let (_, run) = s.start(&p.id, Utc::now()).unwrap();
        s.settle_interrupted(Utc::now()).unwrap();
        assert_eq!(s.get(&p.id).unwrap().status, RUNNING, "a live run is kept");
        drop(run);
        s.settle_interrupted(Utc::now()).unwrap();
        let p = s.get(&p.id).unwrap();
        assert_eq!(p.status, FAILED);
        assert!(!p.answer.unwrap().external);
    }

    #[test]
    fn a_conversation_holds_a_bounded_number_and_no_repeats() {
        let (_d, s) = store();
        for i in 0..MAX_OPEN_PER_SESSION {
            propose(&s, &format!("task {i}"));
        }
        let ask = |task: &str, session: &str| {
            s.propose(task.into(), None, session, "c", PRIVATE, Utc::now())
                .map_err(|e| e.to_string())
        };
        assert!(ask("one more", "chat-1")
            .unwrap_err()
            .contains("already has"));
        assert!(ask("task 0", "chat-1")
            .unwrap_err()
            .contains("already proposed"));
        assert!(ask("task 0", "chat-2").is_ok());
        std::fs::write(s.root().join("bad.json"), "{").unwrap();
        assert!(ask("task 1", "chat-2").unwrap_err().contains("read whole"));
    }

    #[test]
    fn what_a_record_does_not_say_is_outside() {
        let (_d, s) = store();
        let p = propose(&s, "read a page");
        assert!(!p.read_outside());
        let mut v = serde_json::to_value(&p).unwrap();
        v["taint"] = serde_json::Value::Null;
        v["answer"] = serde_json::json!({"text": "x"});
        let p: BrowseProposal = serde_json::from_value(v).unwrap();
        assert!(p.read_outside() && p.answer.unwrap().external);
    }

    /// The store holds the rule itself, whoever calls it.
    #[test]
    fn a_task_that_would_not_show_as_it_is_never_reaches_the_store() {
        let dir = crate::testdir::TestDir::new("browse-unshowable");
        let s = BrowseProposalStore::open(dir.join("p")).unwrap();
        let task = "read \u{202e}a page".to_string();
        assert!(s
            .propose(task, None, "s", "c", Taint::default(), Utc::now())
            .is_err());
        assert!(s.items_counting().unwrap().0.is_empty());
    }
}
