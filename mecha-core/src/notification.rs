//! What the owner should hear about without going to look, as records.
//!
//! An unattended run that needs the owner used to wait to be found: a failed
//! trigger sent nothing, and a parked question sat in one tab of one page. A
//! [`Notification`] is the record that a run concluded in a way that
//! interrupts ([`Conclusion::interrupts`]). Any process that ends a run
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
//! - **Append-only, folded on read.** Posting and reading are both lines in
//!   one log; a line this build cannot name is skipped and the rest still
//!   count. Forgetting a session removes its links in place so read markers
//!   still count the same posts.

use std::collections::HashSet;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::conclusion::Conclusion;
use crate::trigger::RunRecord;

const STORE_DIR: &str = "notifications";
const LOG: &str = "log.jsonl";

/// What started the run. A closed set written to an append-only log, so a
/// newer build's word loads as `Unknown` and the notification still shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Schedule,
    Task,
    FollowUp,
    #[serde(other)]
    Unknown,
}

/// One thing the owner should hear about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notification {
    /// Stable for the run it is about, so a run posted twice is one
    /// notification ([`NotificationStore::list`] keeps the first).
    pub id: String,
    pub at: DateTime<Utc>,
    pub source: Source,
    /// The owner's name for what ran: a schedule's name, a task's key.
    pub name: String,
    pub conclusion: Conclusion,
    /// The transcript, for opening the run as a chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The question it parked, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
}

impl Notification {
    /// The notification a scheduled run's ledger row calls for, if any. A
    /// run that is done, stopped by a person, skipped or unknown rings
    /// nobody. Neither does one the owner started by hand
    /// (`mecha trigger run`): they are watching it, and it is not a
    /// scheduled run to be labelled as one.
    pub fn of_trigger_run(record: &RunRecord) -> Option<Self> {
        let conclusion = record.conclusion();
        if record.manual || !conclusion.interrupts() {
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
            name: record.trigger.clone(),
            conclusion,
            session: record.session_id.clone(),
            question: record.question_id.clone(),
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
}

/// The folded log.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Listing {
    /// Newest first, at most the limit asked for.
    pub items: Vec<Item>,
    /// Unread across the whole log, not only the items returned.
    pub unread: usize,
    /// Lines that did not parse. Said, because an unread count over a log
    /// with unreadable lines is a lower bound.
    pub unreadable: usize,
    /// How many notifications the log holds, read or not. What a page hands
    /// back when it clears the bell, so the clear covers what it was shown
    /// and nothing that arrived since.
    pub posted: usize,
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

    fn append(&self, entry: &Entry) -> Result<()> {
        crate::create_private_dir(&self.root)
            .with_context(|| format!("creating {}", self.root.display()))?;
        let mut line = serde_json::to_string(entry)?;
        line.push('\n');
        // Forget rewrites the log by rename. Take its lock before opening
        // the log or this append could land in the discarded file.
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.root.join(".lock"))?;
        lock.lock().context("locking the notification store")?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(self.log_path())
            .context("opening the notification log")?;
        file.write_all(line.as_bytes())
            .context("appending to the notification log")
    }

    pub fn post(&self, notification: &Notification) -> Result<()> {
        self.append(&Entry::Posted(notification.clone()))
    }

    pub fn mark_read(&self, id: &str, at: DateTime<Utc>) -> Result<()> {
        self.append(&Entry::Read {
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
        let held = self.list(0)?.posted;
        self.append(&Entry::ReadThrough {
            posted: posted.min(held),
        })
    }

    /// The log folded: newest first, each with whether it was read. A
    /// missing log is an empty listing; an unreadable one is an error, which
    /// a surface must show as unknown and never as "nothing waiting".
    pub fn list(&self, limit: usize) -> Result<Listing> {
        let bytes = match std::fs::read(self.log_path()) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Listing::default()),
            Err(e) => return Err(e).context("reading the notification log"),
        };
        let mut posted: Vec<Notification> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut read: HashSet<String> = HashSet::new();
        let mut cleared: usize = 0;
        let mut unreadable = 0;
        for line in bytes.split(|b| *b == b'\n') {
            if line.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            match serde_json::from_slice::<Entry>(line) {
                Ok(Entry::Posted(n)) => {
                    if seen.insert(n.id.clone()) {
                        posted.push(n);
                    }
                }
                Ok(Entry::Read { id, .. }) => {
                    read.insert(id);
                }
                Ok(Entry::ReadThrough { posted: n }) => cleared = cleared.max(n),
                Ok(Entry::Unknown) => {}
                Err(_) => unreadable += 1,
            }
        }
        // `posted` is in log order, so a notification's place in it is the
        // order it was written in, which is what a cleared bell counts.
        let total = posted.len();
        let mut folded: Vec<Item> = posted
            .into_iter()
            .enumerate()
            .map(|(place, n)| Item {
                read: place < cleared || read.contains(&n.id),
                notification: n,
            })
            .collect();
        let unread = folded.iter().filter(|i| !i.read).count();
        folded.sort_by_key(|i| std::cmp::Reverse(i.notification.at));
        folded.truncate(limit);
        let items = folded;
        Ok(Listing {
            items,
            unread,
            unreadable,
            posted: total,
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

    fn note(id: &str, minute: u32) -> Notification {
        Notification {
            id: id.into(),
            at: at(minute),
            source: Source::Schedule,
            name: "morning".into(),
            conclusion: Conclusion::Failed,
            session: None,
            question: None,
        }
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

        // A run started by hand failed in front of the person who ran it.
        let mut by_hand = RunRecord::started("morning", None, true);
        by_hand.status = RunStatus::Error;
        assert!(Notification::of_trigger_run(&by_hand).is_none());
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
