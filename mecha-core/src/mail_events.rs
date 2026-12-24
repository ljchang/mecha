//! What happened to a mail thread, as dated lines: when a thread was
//! classified and what it was read as, and when a reply to it went out
//! through mecha and who wrote it. A reply wait adds the request and
//! first matched answer, both with the account and message ids.
//!
//! **Why a log beside the triage store.** A triage record is one file per
//! thread, written whole: a re-classification starts it fresh, and what the
//! owner did about the thread goes with it. Arrival-to-reply is a
//! difference between two moments, and neither can be rebuilt afterwards,
//! so both are appended here as they happen (`WORK-MANAGER-DESIGN.md` §10).
//!
//! **What a line holds.** Ids, closed words, times and one boolean. No
//! subject, no address, no body, no model's prose: this file is read for
//! counts and times, and nothing in it is text to reason about.
//!
//! **What it does not know.** A reply the owner sent from their own mail
//! client never passed through here, so a thread with no `replied` line is
//! *not seen replying through mecha*, never *unanswered*. A reader that
//! reports a reply rate from this file alone says so.
//!
//! The words are written to an append-only file and so are a wire format:
//! they are kept as strings, and a word this build does not know is
//! counted as unknown and never fails the line.
//! A line must still carry `v`, `event`, `at` and `thread_id` to be read:
//! a later build may add fields and events, never drop those four.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// A thread was classified: the classifier (or the prefilter) wrote a
/// verdict for it.
pub const CLASSIFIED: &str = "classified";
/// A reply to the thread was sent by releasing an outbox draft.
pub const REPLIED: &str = "replied";
pub const REPLY_OWED: &str = "reply_owed";
pub const REPLY_RETURNED: &str = "reply_returned";
pub const REPLY_SENT: &str = "reply_sent";
pub const REPLY_DROPPED: &str = "reply_dropped";
pub const MESSAGE_SENT: &str = "message_sent";
pub const NUDGED: &str = "nudged";
pub const REQUEST_SENT: &str = "request_sent";
pub const ANSWER_ARRIVED: &str = "answer_arrived";

/// One line of the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// The line format's version.
    pub v: u32,
    /// Classification, outgoing reply, request or answer. Later builds may add words.
    pub event: String,
    /// When the line was written, RFC 3339.
    pub at: String,
    /// The mailbox. Absent on a reply whose draft named none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub thread_id: String,
    /// `classified`: when the thread's message arrived, as the provider
    /// reported it. Kept as given; a reader parses it and skips what it
    /// cannot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrived_at: Option<String>,
    /// `classified`: the bucket word (`mail_triage::Bucket::as_str`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
    /// `classified`: the deterministic rule that decided it with no model
    /// reading it (`mail_triage::PrefilterRule::as_str`). Absent when the
    /// classifier read the thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// `classified`: the standard request this was recognised as, from the
    /// closed list (`mail_triage::REQUEST_TYPES`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_type: Option<String>,
    /// `classified`: what the classifier proposed doing
    /// (`mail_triage::Proposed::as_str`); `spam` is how spam is told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed: Option<String>,
    /// `classified`: topic tags, from the closed vocabulary
    /// (`mail_triage::TAGS`). With the bucket, the rule and the request
    /// type this is what a thread was read as: enough to count the mix of
    /// mail later without a category of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// `replied`: who wrote the draft (`outbox::Author::as_str`): `model`,
    /// `harness`, `owner` or `unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// `replied`: the draft's arguments changed between staging and
    /// release. With `author` this tells mecha's reply sent as written
    /// from one that was edited first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
    /// `replied`: the outbox item that was released.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbox_item: Option<String>,
}

impl Line {
    /// A thread classified now. `rule`, `request_type` and `tags` are set
    /// on the line afterwards by the caller that knows them.
    pub fn classified(
        account: &str,
        thread_id: &str,
        arrived_at: &str,
        bucket: &str,
        at: &str,
    ) -> Line {
        Line {
            v: 1,
            task: None,
            reason: None,
            message_id: None,
            event: CLASSIFIED.to_string(),
            at: at.to_string(),
            account: Some(account.to_string()),
            thread_id: thread_id.to_string(),
            arrived_at: Some(arrived_at.trim().to_string()).filter(|s| !s.is_empty()),
            bucket: Some(bucket.to_string()),
            rule: None,
            request_type: None,
            proposed: None,
            tags: Vec::new(),
            author: None,
            edited: false,
            outbox_item: None,
        }
    }

    /// A reply released now.
    pub fn replied(
        account: Option<&str>,
        thread_id: &str,
        author: &str,
        edited: bool,
        outbox_item: &str,
        at: &str,
    ) -> Line {
        Line {
            v: 1,
            task: None,
            reason: None,
            message_id: None,
            event: REPLIED.to_string(),
            at: at.to_string(),
            account: account.map(str::to_string),
            thread_id: thread_id.to_string(),
            arrived_at: None,
            bucket: None,
            rule: None,
            request_type: None,
            proposed: None,
            tags: Vec::new(),
            author: Some(author.to_string()),
            edited,
            outbox_item: Some(outbox_item.to_string()),
        }
    }
}

/// Where the log lives under a mecha home.
pub fn dir_in(home: &Path) -> PathBuf {
    home.join("mail-events")
}

/// The home's mail events: one append-only file, the owner's alone.
pub struct Store {
    file: PathBuf,
}

/// Everything on file.
#[derive(Debug, Default)]
pub struct Kept {
    pub lines: Vec<Line>,
    /// Lines that did not parse. Never dropped silently: a count a reader
    /// shows beside whatever it reports.
    pub unreadable: usize,
    /// Subset of unreadable request and answer events missing their mailbox.
    pub missing_account: usize,
}

/// The log, counted. Counts only: no rate, because this file does not hold
/// a reply rate's denominator (the module doc).
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    /// `classified` lines by bucket word.
    pub classified: BTreeMap<String, usize>,
    /// Of those, the ones a deterministic rule decided, by rule.
    pub by_rule: BTreeMap<String, usize>,
    /// Of those, the ones recognised as a standard request, by type.
    pub by_request_type: BTreeMap<String, usize>,
    /// Classified threads by what was proposed.
    pub by_proposed: BTreeMap<String, usize>,
    /// Topic tags over classified threads; a thread counts once per tag.
    pub by_tag: BTreeMap<String, usize>,
    /// `replied` lines by who wrote the draft, then whether it was edited:
    /// `model`, `model-edited`, `owner`, …
    pub replied: BTreeMap<String, usize>,
    /// Lines whose event this build does not know.
    pub unknown_events: usize,
    pub reply_events: BTreeMap<String, usize>,
    pub message_sent: usize,
    pub request_sent: usize,
    pub nudged: usize,
    pub answer_arrived: usize,
    pub unreadable: usize,
    /// Subset of unreadable request and answer events missing their mailbox.
    pub missing_account: usize,
}

impl Kept {
    /// A thread is counted as it was **last** classified: a forced
    /// re-classification appends a second line for the same thread, and
    /// counting both would inflate the mix. Replies are counted each.
    pub fn counts(&self) -> Counts {
        let mut c = Counts {
            unreadable: self.unreadable,
            missing_account: self.missing_account,
            ..Counts::default()
        };
        let key = |l: &Line| (l.account.clone(), l.thread_id.clone());
        let mut last: BTreeMap<(Option<String>, String), usize> = BTreeMap::new();
        for (i, line) in self.lines.iter().enumerate() {
            if line.event == CLASSIFIED {
                last.insert(key(line), i);
            }
        }
        for (i, line) in self.lines.iter().enumerate() {
            match line.event.as_str() {
                CLASSIFIED if last.get(&key(line)) != Some(&i) => {}
                CLASSIFIED => {
                    let bucket = line.bucket.clone().unwrap_or_else(|| "unknown".into());
                    *c.classified.entry(bucket).or_default() += 1;
                    if let Some(rule) = &line.rule {
                        *c.by_rule.entry(rule.clone()).or_default() += 1;
                    }
                    if let Some(kind) = &line.request_type {
                        *c.by_request_type.entry(kind.clone()).or_default() += 1;
                    }
                    if let Some(proposed) = &line.proposed {
                        *c.by_proposed.entry(proposed.clone()).or_default() += 1;
                    }
                    for tag in &line.tags {
                        *c.by_tag.entry(tag.clone()).or_default() += 1;
                    }
                }
                REPLIED => {
                    let author = line.author.as_deref().unwrap_or("unknown");
                    let word = if line.edited {
                        format!("{author}-edited")
                    } else {
                        author.to_string()
                    };
                    *c.replied.entry(word).or_default() += 1;
                }
                REPLY_OWED | REPLY_RETURNED | REPLY_SENT | REPLY_DROPPED => {
                    *c.reply_events.entry(line.event.clone()).or_default() += 1;
                }
                MESSAGE_SENT => c.message_sent += 1,
                NUDGED => c.nudged += 1,
                REQUEST_SENT => c.request_sent += 1,
                ANSWER_ARRIVED => c.answer_arrived += 1,
                _ => c.unknown_events += 1,
            }
        }
        c
    }
}

impl Store {
    /// Under a mecha home.
    pub fn in_home(home: &Path) -> Store {
        Store::in_dir(&dir_in(home))
    }

    /// The log a writer appends to, given the store it works in. The
    /// writers hold a triage store or an outbox, not a home. Working in
    /// the home's own store (`default_root`) they write the home's log,
    /// which is the one every reader opens. Working in any other store (a
    /// test's, a scratch copy) they write inside that store's directory,
    /// so nothing done to a scratch store reaches the owner's log.
    pub fn for_writer(root: &Path, default_root: &Path, home: &Path) -> Store {
        if root == default_root {
            Store::in_home(home)
        } else {
            Store::in_dir(&root.join("mail-events"))
        }
    }

    /// In a directory of its own.
    pub fn in_dir(dir: &Path) -> Store {
        Store {
            file: dir.join("events.jsonl"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.file
    }

    /// Append lines, in one write. The directory and file are the owner's
    /// alone, like the triage store beside them.
    pub fn append(&self, lines: &[Line]) -> Result<()> {
        use std::io::{Read, Seek, SeekFrom, Write};
        if lines.is_empty() {
            return Ok(());
        }
        let dir = self
            .file
            .parent()
            .context("the mail events file has no directory")?;
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut options = std::fs::OpenOptions::new();
        options.create(true).read(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            options.mode(0o600);
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .with_context(|| format!("closing {}", dir.display()))?;
        }
        let mut text = String::new();
        for line in lines {
            if matches!(
                line.event.as_str(),
                REQUEST_SENT | ANSWER_ARRIVED | MESSAGE_SENT | NUDGED
            ) {
                anyhow::ensure!(
                    line.account
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty()),
                    "Missing account on mail event"
                );
            }
            text.push_str(&serde_json::to_string(line)?);
            text.push('\n');
        }
        let mut file = options.open(&self.file)?;
        // A killed append can leave a partial last line. Keep it for
        // diagnosis and make the retry independently readable.
        if file.metadata()?.len() != 0 {
            let mut last = [0];
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
            if last[0] != b'\n' {
                text.insert(0, '\n');
            }
        }
        file.write_all(text.as_bytes())
            .with_context(|| format!("writing {}", self.file.display()))
    }

    /// Everything on file. A file that is not there is an empty log; one
    /// that cannot be read is an error, never an empty one.
    pub fn load(&self) -> Result<Kept> {
        let text = match std::fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Kept::default()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", self.file.display())),
        };
        let mut kept = Kept::default();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str::<Line>(line) {
                Ok(line)
                    if matches!(
                        line.event.as_str(),
                        REQUEST_SENT | ANSWER_ARRIVED | MESSAGE_SENT | NUDGED
                    ) && line.account.as_deref().is_none_or(|s| s.trim().is_empty()) =>
                {
                    kept.missing_account += 1;
                    kept.unreadable += 1;
                }
                Ok(line) => kept.lines.push(line),
                Err(_) => kept.unreadable += 1,
            }
        }
        Ok(kept)
    }
}

/// The thread a released draft replied to, when the draft is a reply:
/// `(account, thread_id)` off a `mail_reply` call's arguments. `None` for
/// every other tool, and for a reply that names no thread.
pub fn reply_target<'a>(
    tool: &str,
    args: &'a serde_json::Value,
) -> Option<(Option<&'a str>, &'a str)> {
    if tool.rsplit("__").next() != Some("mail_reply") {
        return None;
    }
    let thread = args
        .get("thread_id")?
        .as_str()
        .filter(|t| !t.trim().is_empty())?;
    let account = args
        .get("account")
        .and_then(|a| a.as_str())
        .filter(|a| !a.trim().is_empty());
    Some((account, thread))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (crate::testdir::TestDir, Store) {
        let dir = crate::testdir::TestDir::new("mail-events");
        let store = Store::in_home(&dir);
        (dir, store)
    }

    /// Lines come back as written, in order, and the counts read them:
    /// buckets, the prefiltered share, and replies by author and edit.
    #[test]
    fn lines_round_trip_and_are_counted() {
        let (_dir, store) = store();
        assert!(
            store.load().unwrap().lines.is_empty(),
            "no file is an empty log"
        );
        let lines = vec![
            Line {
                request_type: Some("letter".into()),
                tags: vec!["rec-letter".into(), "advising".into()],
                ..Line::classified(
                    "campus",
                    "t1",
                    "2026-03-02T09:00:00Z",
                    "respond",
                    "2026-03-02T09:05:00Z",
                )
            },
            Line {
                rule: Some("automated-sender".into()),
                proposed: Some("spam".into()),
                ..Line::classified("campus", "t2", "", "ignore", "2026-03-02T09:05:01Z")
            },
            Line::replied(
                Some("campus"),
                "t1",
                "model",
                true,
                "ob-1",
                "2026-03-02T11:00:00Z",
            ),
            Line::replied(None, "t3", "owner", false, "ob-2", "2026-03-02T12:00:00Z"),
        ];
        store.append(&lines[..2]).unwrap();
        store.append(&lines[2..]).unwrap();
        let kept = store.load().unwrap();
        assert_eq!(kept.lines, lines);
        assert_eq!(kept.lines[1].arrived_at, None, "an empty date is absent");
        let c = kept.counts();
        assert_eq!(c.classified["respond"], 1);
        assert_eq!(c.classified["ignore"], 1);
        assert_eq!(c.by_rule["automated-sender"], 1);
        assert_eq!(c.by_request_type["letter"], 1);
        assert_eq!(c.by_proposed["spam"], 1);
        assert_eq!((c.by_tag["rec-letter"], c.by_tag["advising"]), (1, 1));
        assert_eq!(c.replied["model-edited"], 1);
        assert_eq!(c.replied["owner"], 1);
        assert_eq!((c.unknown_events, c.unreadable), (0, 0));
    }

    #[test]
    fn reply_wait_events_require_an_account_on_write_and_read() {
        let (_dir, store) = store();
        let mut line = Line::replied(None, "thread", "model", false, "item", "now");
        line.event = MESSAGE_SENT.into();
        assert!(store.append(std::slice::from_ref(&line)).is_err());
        line.event = NUDGED.into();
        assert!(store.append(std::slice::from_ref(&line)).is_err());
        line.event = REQUEST_SENT.into();
        assert!(store.append(&[line]).is_err());
        store
            .append(&[Line::replied(None, "thread", "model", false, "item", "now")])
            .unwrap();
        std::fs::write(
            store.path(),
            r#"{"v":1,"event":"answer_arrived","at":"now","thread_id":"thread"}"#,
        )
        .unwrap();
        let counts = store.load().unwrap().counts();
        assert_eq!((counts.unreadable, counts.missing_account), (1, 1));
    }
    /// A thread classified twice is counted once, as it was last read.
    #[test]
    fn a_thread_classified_again_is_counted_as_it_was_last_read() {
        let kept = Kept {
            lines: vec![
                Line::classified("campus", "t1", "", "notify", "a"),
                Line::classified("home", "t1", "", "notify", "b"),
                Line {
                    tags: vec!["admin".into()],
                    ..Line::classified("campus", "t1", "", "respond", "c")
                },
            ],
            ..Default::default()
        };
        let c = kept.counts();
        assert_eq!(c.classified["respond"], 1, "campus/t1, as last read");
        assert_eq!(c.classified["notify"], 1, "another account's t1 is its own");
        assert_eq!(c.by_tag["admin"], 1);
    }

    /// A line a later build wrote is kept and counted as unknown; a line
    /// that is not a line is counted, and neither hides the rest.
    #[test]
    fn a_later_build_s_line_and_a_torn_line_are_counted_not_dropped() {
        let (_dir, store) = store();
        store
            .append(&[Line::classified("campus", "t1", "", "respond", "now")])
            .unwrap();
        let mut text = std::fs::read_to_string(store.path()).unwrap();
        text.push_str(
            "{\"v\":2,\"event\":\"reply-owed\",\"at\":\"x\",\"thread_id\":\"t9\",\"waits_on\":\"y\"}\n",
        );
        text.push_str("{\"v\":1,\"event\":\"classi\n");
        std::fs::write(store.path(), text).unwrap();
        let kept = store.load().unwrap();
        assert_eq!(kept.lines.len(), 2);
        let c = kept.counts();
        assert_eq!(c.classified["respond"], 1);
        assert_eq!(c.unknown_events, 1);
        assert_eq!(c.unreadable, 1);
    }

    /// A file that is there and cannot be read is an error, not an empty
    /// log.
    #[test]
    fn an_unreadable_file_is_an_error() {
        let (_dir, store) = store();
        std::fs::create_dir_all(store.path()).unwrap();
        assert!(store.load().is_err());
    }

    /// A writer in the home's own store writes the home's log; in any
    /// other store it writes inside that store.
    #[test]
    fn a_scratch_store_s_writer_never_reaches_the_home_s_log() {
        let home = Path::new("/x/home");
        let own = home.join("outbox");
        assert_eq!(
            Store::for_writer(&own, &own, home).path(),
            Path::new("/x/home/mail-events/events.jsonl")
        );
        assert_eq!(
            Store::for_writer(Path::new("/tmp/scratch"), &own, home).path(),
            Path::new("/tmp/scratch/mail-events/events.jsonl")
        );
    }

    /// Only a reply names a thread to log against.
    #[test]
    fn only_a_reply_has_a_target() {
        let args = serde_json::json!({"thread_id": "t1", "account": "campus"});
        assert_eq!(
            reply_target("mail__mail_reply", &args),
            Some((Some("campus"), "t1"))
        );
        assert_eq!(
            reply_target("mail_reply", &serde_json::json!({"thread_id": "t1"})),
            Some((None, "t1"))
        );
        assert_eq!(reply_target("mail__mail_send", &args), None);
        assert_eq!(reply_target("mail__mail_forward", &args), None);
        assert_eq!(
            reply_target("mail_reply", &serde_json::json!({"thread_id": " "})),
            None
        );
    }

    /// The file and its directory are the owner's alone.
    #[cfg(unix)]
    #[test]
    fn the_file_is_the_owner_s_alone() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, store) = store();
        store
            .append(&[Line::classified("a", "t", "", "notify", "now")])
            .unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(store.path()), 0o600);
        assert_eq!(mode(store.path().parent().unwrap()), 0o700);
    }
}
