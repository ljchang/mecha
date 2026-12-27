//! What the owner should hear about without going to look, as records.
//!
//! An unattended run that needs the owner used to wait to be found: a failed
//! trigger sent nothing, and a parked question sat in one tab of one page. A
//! [`Notification`] is the record that a run concluded in a way that
//! interrupts ([`StartedBy::rings`]). Any process that ends a run
//! appends one; the web app's bell and toast are the first reader.
//!
//! Three rules:
//!
//! - **A record, not a delivery.** It names what happened and which run. How
//!   it is shown, and on which surface, is the reader's business, so a second
//!   surface can read the same log later without a second sender.
//! - **Harness words only.** It carries the run's name, its
//!   [`Conclusion`] and pointers (a session, a question). Never the run's
//!   answer or a model's sentence: a notification is read at a glance, out
//!   of the context that marks prose as a model's, and a run that read
//!   outside content would otherwise choose the words on the owner's bell.
//! - **Append and fold.** Posting and reading are both lines in
//!   one log; a line this build cannot name is skipped and the rest still
//!   count. Forgetting a session removes its links in place so read markers
//!   still count the same posts. A cut keeps unread posts and the recent
//!   history, counting retired stretches so even a page open before the
//!   cut can clear exactly what it saw.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::clock::{Clock, SystemClock};
use crate::conclusion::Conclusion;
use crate::questions::QuestionStore;
use crate::trigger::RunRecord;
use crate::workflow::WorkflowRun;

const STORE_DIR: &str = "notifications";
/// A cut keeps at least the largest page the bell serves. Unread posts
/// are never evicted to meet a byte target. Doctor names a persistent excess.
pub const CUT_BYTES: u64 = 256 * 1024;
pub const HISTORY: usize = 200;
const LOG: &str = "log.jsonl";

/// Which kind of record the run belongs to. A task stays a task whether
/// its [starter](StartedBy) was the owner or the manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Schedule,
    Task,
    FollowUp,
    #[serde(other)]
    Unknown,
}

/// Who started this run. Missing and newer words keep the usual bell rule.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StartedBy {
    Owner,
    Manager,
    Schedule,
    FollowUp,
    #[default]
    #[serde(other)]
    Unknown,
}

impl StartedBy {
    /// Only a finished result or a request for the owner stays handed over.
    pub fn puts_back(self, conclusion: Conclusion) -> bool {
        self == Self::Manager && !matches!(conclusion, Conclusion::Done | Conclusion::NeedsYou)
    }

    /// A manager's unsuccessful attempt costs the owner nothing. Its asks
    /// still need an answer.
    pub fn rings(self, conclusion: Conclusion) -> bool {
        conclusion.interrupts() && (self != Self::Manager || conclusion == Conclusion::NeedsYou)
    }
}

/// One thing the owner should hear about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notification {
    /// Stable for the run it is about, so a run posted twice is one
    /// notification ([`NotificationStore::list`] keeps the first).
    pub id: String,
    pub at: DateTime<Utc>,
    pub source: Source,
    #[serde(default)]
    pub started_by: StartedBy,
    /// The schedule name, task key or short follow-up key.
    pub name: String,
    pub conclusion: Conclusion,
    /// The transcript, for opening the run as a chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The question it parked, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// The run also staged a draft, or whether it did is unknown. One alert
    /// stands for both, so closing the question does not silence it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub staged: bool,
}

impl Notification {
    /// A workflow run id changes on every delegation, even on a resume
    /// of the same transcript. The task key is the name safe to announce.
    pub fn of_task_run(
        task: &str,
        run: &WorkflowRun,
        session: &str,
        unattended: bool,
        conclusion: Conclusion,
        question: Option<String>,
        staged: bool,
    ) -> Option<Self> {
        let started_by = run.started_by();
        (unattended && started_by.rings(conclusion)).then(|| Self {
            id: format!("task:{}", run.run_id()),
            at: SystemClock.now(),
            source: Source::Task,
            started_by,
            name: task.into(),
            conclusion,
            session: Some(session.into()),
            question,
            staged,
        })
    }

    /// A follow-up wakes once. Its title and expectation both repeat the
    /// model's proposal, even on an auto-accept. Only its key belongs here.
    pub fn of_follow_up(
        workflow: &str,
        session: &str,
        conclusion: Conclusion,
        question: Option<String>,
        staged: bool,
    ) -> Option<Self> {
        let started_by = StartedBy::FollowUp;
        started_by.rings(conclusion).then(|| Self {
            id: format!("follow-up:{workflow}"),
            at: SystemClock.now(),
            source: Source::FollowUp,
            started_by,
            name: format!("Follow-up {}", crate::followup::short(workflow)),
            conclusion,
            session: Some(session.into()),
            question,
            staged,
        })
    }

    /// The run has ended. Failure to ring must never change its result.
    pub fn post_best_effort(&self) {
        if let Err(e) = NotificationStore::open_default().and_then(|store| store.post(self)) {
            tracing::warn!(source = ?self.source, conclusion = %self.conclusion,
                "could not post a run notification: {e:#}");
        }
    }

    /// Manual starts follow the owner's rule even in a terminal. A
    /// scheduled retry that fails again already rang for its slot.
    pub fn of_trigger_run(record: &RunRecord) -> Option<Self> {
        let conclusion = record.conclusion();
        let started_by = if record.manual {
            StartedBy::Owner
        } else {
            StartedBy::Schedule
        };
        if record.repeats_a_failure() || !started_by.rings(conclusion) {
            return None;
        }
        Some(Notification {
            id: format!(
                "schedule:{}:{}",
                record.trigger,
                record.started_at.timestamp_millis()
            ),
            at: record.finished_at.unwrap_or(record.started_at),
            source: Source::Schedule,
            started_by,
            name: record.trigger.clone(),
            conclusion,
            session: record.session_id.clone(),
            question: record.question_id.clone(),
            staged: record.staged > 0,
        })
    }
}

/// One line of the log.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "kebab-case")]
enum Entry {
    Posted(Notification),
    /// The owner saw this one.
    Read {
        id: String,
        at: DateTime<Utc>,
    },
    /// The owner cleared the bell: the first `posted` notifications in the
    /// log, which is how many the page that cleared it had been shown.
    /// Counted in log order and never by a time: a notification's `at` is
    /// when its run ended, which is before its line was written, so "up to
    /// now" would also read one the owner was never shown.
    ReadThrough {
        posted: usize,
    },
    /// The absolute post count after a stretch of retired, read posts.
    /// A build older than this line skips it, so its count of posts is
    /// short while a `ReadThrough` stays absolute: after a downgrade past a
    /// cut that build can show unread posts as read. Not safe to run an
    /// older `serve` over a log this build has cut.
    ///
    /// The same holds one build on: a cut keeps a line it cannot read byte
    /// for byte, but writes it after everything it can, so a newer build's
    /// line that counts by position (as this one and `ReadThrough` do)
    /// survives a cut by this build in the wrong place.
    Retired {
        through: usize,
    },
    /// A newer build's line.
    #[serde(other)]
    Unknown,
}

/// A notification and whether the owner has seen it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    #[serde(flatten)]
    pub notification: Notification,
    pub read: bool,
    /// Computed for the reader so a change of hours needs no log write.
    pub held: bool,
}

/// The folded log.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Listing {
    /// Newest first, at most the limit asked for.
    pub items: Vec<Item>,
    /// Unread and ready across the whole log, including items off the page.
    pub unread: usize,
    /// Unread posts held until quiet hours end.
    pub waiting: usize,
    /// Lines that did not parse. Said, because an unread count over a log
    /// with unreadable lines is a lower bound.
    pub unreadable: usize,
    /// Number of distinct posts including retired history. A page hands
    /// this back to clear only the posts it was shown.
    pub posted: usize,
}

/// Keep the original lines for a cut. Serialising parsed notifications
/// would replace a newer writer's words with "unknown" and lose new fields.
#[derive(Default)]
struct Fold<'a> {
    total: usize,
    posts: Vec<(usize, Notification, &'a [u8])>,
    read: HashMap<String, &'a [u8]>,
    cleared: usize,
    other: Vec<&'a [u8]>,
    unreadable: usize,
}

impl<'a> Fold<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self> {
        let mut log = Self::default();
        let mut seen = HashSet::new();
        for line in bytes.split(|b| *b == b'\n') {
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            match serde_json::from_slice::<Entry>(line) {
                Ok(Entry::Posted(n)) => {
                    if seen.insert(n.id.clone()) {
                        log.total = log
                            .total
                            .checked_add(1)
                            .context("notification count overflow")?;
                        log.posts.push((log.total, n, line));
                    }
                }
                Ok(Entry::Read { id, .. }) => {
                    log.read.insert(id, line);
                }
                Ok(Entry::ReadThrough { posted }) => {
                    log.cleared = log.cleared.max(posted.min(log.total))
                }
                Ok(Entry::Retired { through }) => log.total = log.total.max(through),
                Ok(Entry::Unknown) => log.other.push(line),
                Err(_) => {
                    log.other.push(line);
                    log.unreadable += 1;
                }
            }
        }
        Ok(log)
    }

    // The question can close before its run posts or while the bell is
    // closed. Join by exact id, never by shared session or by page position.
    // Missing or unreadable evidence cannot silence an alert.
    fn dismissed(n: &Notification) -> bool {
        !n.staged
            && n.question.as_deref().is_some_and(|id| {
                QuestionStore::open_existing_default()
                    .and_then(|s| s.get(id).ok())
                    .is_some_and(|q| {
                        q.id == id && (q.is_dismissed() || q.status == crate::questions::WITHDRAWN)
                    })
            })
    }

    fn cut(&self) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut written = 0;
        for (place, n, line) in &self.posts {
            let read = self.read.get(&n.id);
            if self.total - place >= HISTORY
                && (*place <= self.cleared || read.is_some() || Self::dismissed(n))
            {
                continue;
            }
            if *place > written + 1 {
                serde_json::to_writer(&mut bytes, &Entry::Retired { through: place - 1 })?;
                bytes.push(b'\n');
            }
            bytes.extend_from_slice(line);
            bytes.push(b'\n');
            written = *place;
            if let Some(marker) = read.filter(|_| *place > self.cleared) {
                bytes.extend_from_slice(marker);
                bytes.push(b'\n');
            }
        }
        if self.cleared > 0 {
            serde_json::to_writer(
                &mut bytes,
                &Entry::ReadThrough {
                    posted: self.cleared,
                },
            )?;
            bytes.push(b'\n');
        }
        for line in &self.other {
            bytes.extend_from_slice(line);
            bytes.push(b'\n');
        }
        Ok(bytes)
    }
}

pub struct NotificationStore {
    root: PathBuf,
}

impl NotificationStore {
    pub fn root_under(home: &Path) -> PathBuf {
        home.join(STORE_DIR)
    }

    pub fn default_root() -> Result<PathBuf> {
        Ok(Self::root_under(&crate::work::mecha_home()?))
    }

    /// Open for writing, creating the directory.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        crate::create_private_dir(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(NotificationStore { root })
    }

    pub fn open_default() -> Result<Self> {
        Self::open(Self::default_root()?)
    }

    /// A reader's handle: creates nothing, and a store that was never
    /// written lists as empty.
    pub fn at(root: impl Into<PathBuf>) -> Self {
        NotificationStore { root: root.into() }
    }

    pub fn log_path(&self) -> PathBuf {
        self.root.join(LOG)
    }

    fn append(&self, mut entry: Entry) -> Result<()> {
        crate::create_private_dir(&self.root)
            .with_context(|| format!("creating {}", self.root.display()))?;
        // Forget rewrites the log by rename. Take its lock before opening
        // the log or this append could land in the discarded file.
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.root.join(".lock"))?;
        lock.lock().context("locking the notification store")?;
        if let Entry::ReadThrough { posted } = &mut entry {
            *posted = (*posted).min(self.list(0)?.posted);
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .mode(0o600)
            .open(self.log_path())
            .context("opening the notification log")?;
        // A writer killed halfway through its line must not take the
        // next writer's post with it.
        let mut line = Vec::new();
        let len = file.metadata()?.len();
        if len != 0 {
            use std::os::unix::fs::FileExt;
            let mut last = [0];
            file.read_exact_at(&mut last, len - 1)?;
            if last[0] != b'\n' {
                line.push(b'\n');
            }
        }
        serde_json::to_writer(&mut line, &entry)?;
        line.push(b'\n');
        file.write_all(&line)
            .context("appending to the notification log")?;
        if len + line.len() as u64 >= CUT_BYTES {
            self.retire()?;
        }
        Ok(())
    }

    /// Under the same writer lock as append and forget. Readers always
    /// see a whole generation, even when a cut fails.
    fn retire(&self) -> Result<()> {
        let path = self.log_path();
        let bytes = std::fs::read(&path)?;
        let shorter = Fold::parse(&bytes)?.cut()?;
        if shorter.len() < bytes.len() {
            let tmp = path.with_extension("cut.tmp");
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            file.write_all(&shorter)?;
            file.sync_all()?;
            std::fs::rename(tmp, path)?;
        }
        Ok(())
    }

    pub fn post(&self, notification: &Notification) -> Result<()> {
        self.append(Entry::Posted(notification.clone()))
    }

    pub fn mark_read(&self, id: &str, at: DateTime<Utc>) -> Result<()> {
        self.append(Entry::Read {
            id: id.to_string(),
            at,
        })
    }

    /// Clear the bell for the first `posted` notifications in the log
    /// ([`Listing::posted`], as the page that asks was shown it).
    ///
    /// Never more than the log holds. A larger count would read every
    /// notification still to come, and nothing on a page could undo it.
    pub fn mark_all_read(&self, posted: usize) -> Result<()> {
        self.append(Entry::ReadThrough { posted })
    }

    /// The log folded: newest first, each with whether it was read. A
    /// missing log is an empty listing; an unreadable one is an error, which
    /// a surface must show as unknown and never as "nothing waiting".
    pub fn list(&self, limit: usize) -> Result<Listing> {
        self.list_for_bell(limit, false)
    }

    /// Apply quiet hours before paging so the badge counts the whole log.
    pub fn list_for_bell(&self, limit: usize, quiet: bool) -> Result<Listing> {
        let bytes = match std::fs::read(self.log_path()) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Listing::default()),
            Err(e) => return Err(e).context("reading the notification log"),
        };
        let log = Fold::parse(&bytes)?;
        let mut folded: Vec<Item> = log
            .posts
            .into_iter()
            .map(|(place, n, _)| {
                let read =
                    place <= log.cleared || log.read.contains_key(&n.id) || Fold::dismissed(&n);
                Item {
                    read,
                    held: quiet && !read,
                    notification: n,
                }
            })
            .collect();
        let unread = folded.iter().filter(|i| !i.read).count();
        folded.sort_by_key(|i| std::cmp::Reverse(i.notification.at));
        folded.truncate(limit);
        Ok(Listing {
            items: folded,
            unread: if quiet { 0 } else { unread },
            waiting: if quiet { unread } else { 0 },
            unreadable: log.unreadable,
            posted: log.total,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::StopCause;
    use crate::trigger::RunStatus;

    fn store() -> (crate::testdir::TestDir, NotificationStore) {
        let dir = crate::testdir::TestDir::new("notifications");
        let store = NotificationStore::at(NotificationStore::root_under(&dir));
        (dir, store)
    }

    fn at(minute: u32) -> DateTime<Utc> {
        format!("2026-03-02T07:{minute:02}:00Z").parse().unwrap()
    }

    /// One alert stands for a run's question and its staged draft, so the
    /// constructors carry the draft and a dismissal leaves the alert.
    #[test]
    fn an_alert_for_a_question_also_says_a_draft_was_staged() {
        let asked = Some("q1".to_string());
        let follow = |staged| {
            Notification::of_follow_up("w1", "s1", Conclusion::NeedsYou, asked.clone(), staged)
                .unwrap()
        };
        assert!(follow(true).staged && !follow(false).staged);
        assert!(!Fold::dismissed(&follow(true)));
        let mut row = crate::trigger::RunRecord::started("morning", None, false);
        row.status = crate::trigger::RunStatus::Waiting;
        row.question_id = asked.clone();
        assert!(!Notification::of_trigger_run(&row).unwrap().staged);
        row.staged = 1;
        assert!(Notification::of_trigger_run(&row).unwrap().staged);
    }

    fn note(id: &str, minute: u32) -> Notification {
        Notification {
            id: id.into(),
            at: at(minute),
            source: Source::Schedule,
            started_by: StartedBy::Schedule,
            name: "morning".into(),
            conclusion: Conclusion::Failed,
            session: None,
            question: None,
            staged: false,
        }
    }

    #[test]
    fn quiet_hours_hold_only_unread_posts_including_those_beyond_the_page() {
        let (_dir, store) = store();
        for (i, id) in ["first", "second", "read"].into_iter().enumerate() {
            store.post(&note(id, i as u32)).unwrap();
        }
        store.mark_read("read", at(4)).unwrap();
        let quiet = store.list_for_bell(2, true).unwrap();
        assert_eq!((quiet.posted, quiet.unread, quiet.waiting), (3, 0, 2));
        assert!(!quiet.items[0].held);
        assert!(quiet.items[1].held && !quiet.items[1].read);
        let active = store.list_for_bell(2, false).unwrap();
        assert_eq!((active.unread, active.waiting), (2, 0));
        assert!(active.items.iter().all(|i| !i.held));
    }

    #[test]
    fn only_the_managers_asks_ring() {
        for end in [
            Conclusion::NeedsYou,
            Conclusion::Blocked,
            Conclusion::Failed,
            Conclusion::DeliveryFailed,
            Conclusion::Incomplete,
            Conclusion::Done,
            Conclusion::Skipped,
            Conclusion::Waiting,
            Conclusion::Unchanged,
            Conclusion::Stopped,
            Conclusion::Unknown,
        ] {
            assert_eq!(
                StartedBy::Manager.rings(end),
                end == Conclusion::NeedsYou,
                "{end:?}"
            );
            assert_eq!(
                StartedBy::Manager.puts_back(end),
                !matches!(end, Conclusion::Done | Conclusion::NeedsYou)
            );
            for starter in [
                StartedBy::Owner,
                StartedBy::Schedule,
                StartedBy::FollowUp,
                StartedBy::Unknown,
            ] {
                assert!(!starter.puts_back(end));
                assert_eq!(starter.rings(end), end.interrupts(), "{starter:?} {end:?}");
            }
        }
    }

    #[test]
    fn old_and_future_starters_keep_the_post() {
        let (_dir, store) = store();
        let mut old = serde_json::to_value(Entry::Posted(note("old", 1))).unwrap();
        old.as_object_mut().unwrap().remove("started_by");
        let mut future = serde_json::to_value(Entry::Posted(note("future", 2))).unwrap();
        future["started_by"] = "other".into();
        crate::create_private_dir(&store.root).unwrap();
        std::fs::write(store.log_path(), format!("{old}\n{future}\n")).unwrap();
        let listing = store.list(10).unwrap();
        assert_eq!((listing.unread, listing.unreadable), (2, 0));
        assert!(listing
            .items
            .iter()
            .all(|item| item.notification.started_by == StartedBy::Unknown));
    }

    #[test]
    fn a_cut_keeps_unread_holes_and_the_clear_from_an_older_page() {
        let (_dir, store) = store();
        store.post(&note("first", 1)).unwrap();
        store.post(&note("second", 2)).unwrap();
        store.mark_all_read(1).unwrap();
        store.post(&note("third", 3)).unwrap();
        store.mark_read("third", at(4)).unwrap();
        for i in 0..200 {
            store.post(&note(&format!("later-{i}"), 5)).unwrap();
        }
        store.mark_read("later-7", at(6)).unwrap();
        let before = store.list(500).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(store.log_path())
            .unwrap();
        // History well past the cut, with a torn tail that must not
        // swallow the next arrival.
        for _ in 0..12000 {
            writeln!(file, "{{\"record\":\"read-through\",\"posted\":1}}").unwrap();
        }
        write!(file, "{{").unwrap();
        drop(file);
        store.post(&note("new", 0)).unwrap();
        assert!(store.log_path().metadata().unwrap().len() < 100_000);
        let after = store.list(500).unwrap();
        assert_eq!(after.unreadable, 1);
        assert_eq!(after.unread, before.unread + 1);
        assert_eq!(after.posted, before.posted + 1);
        assert_eq!(after.items.len(), before.items.len() - 1);
        assert!(after
            .items
            .iter()
            .all(|i| !matches!(i.notification.id.as_str(), "first" | "third")));
        store.mark_all_read(before.posted).unwrap();
        let listing = store.list(500).unwrap();
        assert_eq!(listing.unread, 1);
        assert_eq!(
            listing
                .items
                .iter()
                .find(|i| !i.read)
                .unwrap()
                .notification
                .id,
            "new"
        );
    }

    #[test]
    fn a_torn_tail_does_not_consume_the_next_post() {
        let (_dir, store) = store();
        store.post(&note("a", 1)).unwrap();
        let mut log = std::fs::OpenOptions::new()
            .append(true)
            .open(store.log_path())
            .unwrap();
        write!(log, "{{").unwrap();
        store.post(&note("b", 2)).unwrap();
        let listing = store.list(10).unwrap();
        assert_eq!((listing.unread, listing.unreadable), (2, 1));
    }

    #[test]
    fn a_store_never_written_lists_as_empty() {
        let (_dir, store) = store();
        assert_eq!(store.list(10).unwrap(), Listing::default());
    }

    #[test]
    fn opening_and_posting_both_create_a_private_store() {
        use std::os::unix::fs::PermissionsExt;

        let home = crate::testdir::TestDir::new("bell-private");
        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        let opened = NotificationStore::open(home.join("opened")).unwrap();
        assert_eq!(mode(&opened.root), 0o700);
        opened.post(&note("a", 1)).unwrap();
        assert_eq!(mode(&opened.log_path()), 0o600);
        // A reader can be the first writer when it marks an item read.
        let reader = NotificationStore::at(home.join("reader"));
        reader.mark_read("a", at(1)).unwrap();
        assert_eq!(mode(&reader.root), 0o700);
        assert_eq!(mode(&reader.log_path()), 0o600);
    }

    #[test]
    fn posts_list_newest_first_and_count_unread_past_the_limit() {
        let (_dir, store) = store();
        for (id, minute) in [("a", 1), ("b", 3), ("c", 2)] {
            store.post(&note(id, minute)).unwrap();
        }
        let listing = store.list(2).unwrap();
        let ids: Vec<_> = listing
            .items
            .iter()
            .map(|i| i.notification.id.as_str())
            .collect();
        assert_eq!(ids, ["b", "c"]);
        assert_eq!(listing.unread, 3, "unread is over the log, not the page");
    }

    #[test]
    fn a_run_posted_twice_is_one_notification() {
        let (_dir, store) = store();
        store.post(&note("a", 1)).unwrap();
        store.post(&note("a", 1)).unwrap();
        let listing = store.list(10).unwrap();
        assert_eq!(listing.items.len(), 1);
        assert_eq!(listing.unread, 1);
    }

    #[test]
    fn reading_one_and_clearing_the_bell_are_both_remembered() {
        let (_dir, store) = store();
        for (id, minute) in [("a", 1), ("b", 2), ("c", 5)] {
            store.post(&note(id, minute)).unwrap();
        }
        store.mark_read("c", at(6)).unwrap();
        assert_eq!(store.list(10).unwrap().unread, 2);
        // Clearing what the page was shown leaves a later arrival unread,
        // though its run ended before the clear: `d` ended at minute 4 and
        // its line lands after a clear the page made having seen three.
        let shown = store.list(10).unwrap().posted;
        assert_eq!(shown, 3);
        store.post(&note("d", 4)).unwrap();
        store.mark_all_read(shown).unwrap();
        let listing = store.list(10).unwrap();
        assert_eq!(listing.unread, 1);
        let unread: Vec<_> = listing
            .items
            .iter()
            .filter(|i| !i.read)
            .map(|i| i.notification.id.as_str())
            .collect();
        assert_eq!(unread, ["d"]);
    }

    /// A clear that names more than the log holds clears what it holds, and
    /// the next arrival still rings.
    #[test]
    fn a_clear_never_reaches_past_what_the_log_holds() {
        let (_dir, store) = store();
        store.post(&note("a", 1)).unwrap();
        store.mark_all_read(usize::MAX).unwrap();
        assert_eq!(store.list(10).unwrap().unread, 0);
        store.post(&note("b", 2)).unwrap();
        assert_eq!(store.list(10).unwrap().unread, 1);
    }

    /// The log is a wire format: a torn line and a newer build's record are
    /// both survived, and the torn one is counted.
    #[test]
    fn a_torn_line_is_counted_and_a_newer_record_is_skipped() {
        let (_dir, store) = store();
        store.post(&note("a", 1)).unwrap();
        let mut log = std::fs::OpenOptions::new()
            .append(true)
            .open(store.log_path())
            .unwrap();
        writeln!(log, "{{\"record\":\"snoozed\",\"id\":\"a\"}}").unwrap();
        writeln!(log, "{{\"record\":\"posted\",\"id\":").unwrap();
        // A notification whose source and conclusion a newer build named.
        writeln!(
            log,
            "{{\"record\":\"posted\",\"id\":\"z\",\"at\":\"2026-03-02T07:09:00Z\",\
             \"source\":\"webhook\",\"name\":\"deploys\",\"conclusion\":\"requeued\"}}"
        )
        .unwrap();
        let listing = store.list(10).unwrap();
        assert_eq!(listing.unreadable, 1);
        assert_eq!(listing.items.len(), 2);
        assert_eq!(listing.items[0].notification.source, Source::Unknown);
        assert_eq!(
            listing.items[0].notification.conclusion,
            Conclusion::Unknown
        );
    }

    #[test]
    fn a_finished_run_rings_when_its_answer_did_not_arrive() {
        let mut row = RunRecord::started("morning", None, false);
        row.status = RunStatus::Ok;
        row.notify_error = Some("private delivery diagnostic".into());
        let notice = Notification::of_trigger_run(&row).expect("delivery failed");
        let wire = serde_json::to_value(&notice).unwrap();
        assert_eq!(wire["conclusion"], "delivery-failed");
        assert_eq!(wire["started_by"], "schedule");
        assert!(!wire.to_string().contains("private delivery diagnostic"));

        row.question_id = Some("q-1".into());
        let waiting = Notification::of_trigger_run(&row).unwrap();
        assert_eq!(waiting.conclusion, Conclusion::NeedsYou);
        assert_eq!(waiting.question.as_deref(), Some("q-1"));
    }

    #[test]
    fn only_a_run_that_interrupts_is_a_notification() {
        let mut row = RunRecord::started("morning", None, false);
        row.status = RunStatus::Ok;
        assert!(Notification::of_trigger_run(&row).is_none(), "done");

        row.stop_cause = Some(StopCause::Shutdown);
        row.session_id = Some("s-1".into());
        let n = Notification::of_trigger_run(&row).expect("incomplete rings");
        assert_eq!(n.conclusion, Conclusion::Incomplete);
        assert_eq!(n.source, Source::Schedule);
        assert_eq!(n.name, "morning");
        assert_eq!(n.session.as_deref(), Some("s-1"));

        let mut failed = RunRecord::started("morning", None, false);
        failed.status = RunStatus::Error;
        assert_eq!(
            Notification::of_trigger_run(&failed).unwrap().conclusion,
            Conclusion::Failed
        );

        let mut skipped = RunRecord::started("morning", None, false);
        skipped.status = RunStatus::SkippedStale;
        assert!(Notification::of_trigger_run(&skipped).is_none());
    }

    #[test]
    fn manual_runs_use_the_owner_bell_rule() {
        let mut row = RunRecord::started("morning", None, true);
        assert_eq!(row.conclusion(), Conclusion::Done);
        assert!(Notification::of_trigger_run(&row).is_none());
        row.staged = 1;
        let draft = Notification::of_trigger_run(&row).expect("review a staged draft");
        assert_eq!(draft.started_by, StartedBy::Owner);
        assert_eq!(draft.conclusion, Conclusion::NeedsYou);
        row.staged = 0;
        row.status = RunStatus::Waiting;
        row.question_id = Some("q".into());
        let ask = Notification::of_trigger_run(&row).expect("answer a question");
        assert_eq!(ask.question.as_deref(), Some("q"));
        assert_eq!(ask.conclusion, Conclusion::NeedsYou);
    }

    /// The same row always names the same notification, which is what makes
    /// a second post harmless.
    #[test]
    fn a_rows_notification_id_is_stable() {
        let mut row = RunRecord::started("morning", None, false);
        row.status = RunStatus::Error;
        let a = Notification::of_trigger_run(&row).unwrap();
        row.finished_at = Some(Utc::now());
        let b = Notification::of_trigger_run(&row).unwrap();
        assert_eq!(a.id, b.id);
    }
}
