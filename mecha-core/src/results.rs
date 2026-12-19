//! Optional owner verdicts on unattended runs (AUTOPILOT-DESIGN.md §9, D2).
//!
//! The last line for each run in `~/.mecha/results/verdicts.jsonl` wins.
//! A session can hold several delegations and follow-ups. Only a schedule
//! gets a fresh session every time. The other runs have their own ids.
//!
//! Both enums are wire formats. Even an unknown word keeps a result out of
//! the unread queue. Reading without judging goes in a separate file so
//! neither a current nor an older verdict reader mistakes it for a vote.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// What the owner made of one run's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Useful,
    NotUseful,
    /// A dismissal recorded before D2.
    Dismissed,
    /// A later run of the same job was judged while this one was not.
    Superseded,
    /// A word this build cannot name. Judged, never unjudged.
    #[serde(other)]
    Unknown,
}

impl Verdict {
    /// The only two words a request can supply.
    pub fn from_owner(word: &str) -> Option<Verdict> {
        match word {
            "useful" => Some(Verdict::Useful),
            "not_useful" => Some(Verdict::NotUseful),
            _ => None,
        }
    }
}

/// Which kind of unattended run a result came from. A wire enum like
/// [`Verdict`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Trigger,
    Task,
    FollowUp,
    #[serde(other)]
    Unknown,
}

/// One line of the store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// Stable run id shared by all readers.
    pub run: String,
    pub kind: Kind,
    /// Schedule name, board task key or follow-up workflow id.
    pub job: String,
    pub verdict: Verdict,
    pub at: DateTime<Utc>,
}

/// The append-only verdict store.
pub struct VerdictStore {
    root: PathBuf,
}

/// One line of `read.jsonl`: the owner saw this run's result. A row with a
/// time, like every other store here, so it can be windowed or widened.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ReadMark {
    run: String,
    at: DateTime<Utc>,
}

impl VerdictStore {
    /// `~/.mecha/results`.
    pub fn default_root() -> Result<PathBuf> {
        Ok(crate::work::mecha_home()?.join("results"))
    }

    /// Open, creating the directory — the write path.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        crate::create_private_dir(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(VerdictStore { root })
    }

    /// Open only if it already exists — a read path must not create the store
    /// it reports on.
    pub fn existing_at(root: &Path) -> Option<Self> {
        root.is_dir().then(|| VerdictStore {
            root: root.to_path_buf(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn ledger(&self) -> PathBuf {
        self.root.join("verdicts.jsonl")
    }

    pub fn append(&self, records: &[Record]) -> Result<()> {
        self.append_lines(self.ledger(), records)
    }

    /// Clearing an unread result never changes the latest verdict.
    pub fn mark_read(&self, runs: &[String], at: DateTime<Utc>) -> Result<()> {
        let marks: Vec<ReadMark> = runs
            .iter()
            .map(|run| ReadMark {
                run: run.clone(),
                at,
            })
            .collect();
        self.append_lines(self.root.join("read.jsonl"), &marks)
    }

    pub fn read_ids(&self) -> Result<(HashSet<String>, usize)> {
        let (marks, skipped) = self.lines::<ReadMark>(self.root.join("read.jsonl"))?;
        Ok((marks.into_iter().map(|m| m.run).collect(), skipped))
    }

    /// Append in one synced write under the store lock.
    fn append_lines(&self, path: PathBuf, records: &[impl Serialize]) -> Result<()> {
        use std::io::Write;
        use std::os::unix::io::AsRawFd;
        if records.is_empty() {
            return Ok(());
        }
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(".lock"))?;
        // SAFETY: flock on an fd we own, held open until this function returns.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error()).context("locking the verdict store");
        }
        let mut text = String::new();
        for r in records {
            text.push_str(&serde_json::to_string(r)?);
            text.push('\n');
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        file.write_all(text.as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
        file.sync_data()
            .with_context(|| format!("syncing {}", path.display()))?;
        drop(lock);
        Ok(())
    }

    /// Every record, oldest first, and how many lines could not be read. A
    /// torn line is skipped and counted, never fatal.
    pub fn records(&self) -> Result<(Vec<Record>, usize)> {
        self.lines(self.ledger())
    }

    fn lines<T: serde::de::DeserializeOwned>(&self, path: PathBuf) -> Result<(Vec<T>, usize)> {
        if !path.try_exists()? {
            return Ok((Vec::new(), 0));
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let mut skipped = 0;
        let records = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| match serde_json::from_str::<T>(l) {
                Ok(r) => Some(r),
                Err(e) => {
                    tracing::warn!("skipping unreadable result row: {e}");
                    skipped += 1;
                    None
                }
            })
            .collect();
        Ok((records, skipped))
    }

    /// The latest verdict per run, and the skipped-line count.
    pub fn latest(&self) -> Result<(HashMap<String, Verdict>, usize)> {
        let (records, skipped) = self.records()?;
        Ok((latest_of(&records), skipped))
    }
}

/// The latest verdict per run, from records oldest first.
pub fn latest_of(records: &[Record]) -> HashMap<String, Verdict> {
    let mut out = HashMap::new();
    for r in records {
        out.insert(r.run.clone(), r.verdict);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir() -> crate::testdir::TestDir {
        crate::testdir::TestDir::new("results")
    }

    fn rec(run: &str, verdict: Verdict) -> Record {
        Record {
            run: run.into(),
            kind: Kind::Trigger,
            job: "morning".into(),
            verdict,
            at: Utc::now(),
        }
    }

    #[test]
    fn the_latest_line_per_run_wins_and_appends_land_together() {
        let dir = tempdir();
        let store = VerdictStore::open(dir.as_path().join("results")).unwrap();
        store
            .append(&[rec("a", Verdict::NotUseful), rec("b", Verdict::Superseded)])
            .unwrap();
        store.append(&[rec("a", Verdict::Useful)]).unwrap();
        let (latest, skipped) = store.latest().unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(latest["a"], Verdict::Useful);
        assert_eq!(latest["b"], Verdict::Superseded);
    }

    #[test]
    fn a_newer_word_loads_as_unknown_and_a_torn_line_is_counted() {
        let dir = tempdir();
        let store = VerdictStore::open(dir.as_path()).unwrap();
        std::fs::write(
            dir.as_path().join("verdicts.jsonl"),
            concat!(
                r#"{"run":"a","kind":"cron_job","job":"x","verdict":"loved_it","at":"2026-12-02T12:00:00Z"}"#,
                "\n{\"run\":\"b\",\n",
            ),
        )
        .unwrap();
        let (latest, skipped) = store.latest().unwrap();
        assert_eq!(latest["a"], Verdict::Unknown);
        assert_eq!(skipped, 1);
    }

    #[test]
    fn a_read_mark_is_a_timed_row_and_never_a_verdict() {
        let dir = tempdir();
        let root = dir.as_path().join("results");
        let store = VerdictStore::open(root.clone()).unwrap();
        let at: DateTime<Utc> = "2031-04-17T07:00:00Z".parse().unwrap();
        store.mark_read(&["a".into(), "b".into()], at).unwrap();
        store.mark_read(&["a".into()], at).unwrap();
        let (ids, skipped) = store.read_ids().unwrap();
        assert_eq!((ids.len(), skipped), (2, 0));
        assert!(store.records().unwrap().0.is_empty());
        let text = std::fs::read_to_string(root.join("read.jsonl")).unwrap();
        assert_eq!(
            text.lines().next().unwrap(),
            r#"{"run":"a","at":"2031-04-17T07:00:00Z"}"#
        );
    }

    #[test]
    fn only_the_owners_two_words_are_accepted_from_a_request() {
        assert_eq!(Verdict::from_owner("useful"), Some(Verdict::Useful));
        assert_eq!(Verdict::from_owner("not_useful"), Some(Verdict::NotUseful));
        assert_eq!(Verdict::from_owner("dismissed"), None);
        assert_eq!(Verdict::from_owner("superseded"), None);
        assert_eq!(Verdict::from_owner("unknown"), None);
    }

    #[test]
    fn a_read_path_does_not_create_the_store() {
        let dir = tempdir();
        let root = dir.as_path().join("results");
        assert!(VerdictStore::existing_at(&root).is_none());
        assert!(!root.exists());
    }
}
