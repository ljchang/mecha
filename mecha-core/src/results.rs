//! What the owner made of an unattended run's result
//! (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Jobs from the web, step 1).
//!
//! A scheduled trigger or a woken follow-up ends and its answer is shown as a
//! card in Review; the owner judges it **useful**, **not useful**, or
//! **dismisses** it. This is the store of those judgements: one append-only
//! JSONL file, `~/.mecha/results/verdicts.jsonl`, keyed by the run, latest
//! line per run wins. A trigger run is its session id; a woken follow-up is
//! `followup:<workflow id>`, because follow-ups wake inside the chat they
//! came from and several can share one session (review of #937).
//!
//! **Sensor first.** Nothing reads a verdict yet except the card that asks
//! for one (a judged run is no longer a card). The per-job readout belongs to
//! the Jobs tab.
//!
//! **A wire format.** [`Verdict`] is a closed enum written to an append-only
//! store: a word a newer build wrote loads as [`Verdict::Unknown`] rather
//! than failing the line, and an unknown verdict still counts as *judged* —
//! the owner did something to that run, so it must not come back as a card.
//!
//! `Superseded` is never the owner's word for a run. It is what a verdict on
//! a trigger's newest run does to that trigger's earlier, unjudged runs:
//! yesterday's briefing was replaced, not judged, and the readout keeps the
//! two apart.

use std::collections::HashMap;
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
    Dismissed,
    /// A later run of the same job was judged while this one was not.
    Superseded,
    /// A word this build cannot name. Judged, never unjudged.
    #[serde(other)]
    Unknown,
}

impl Verdict {
    /// The verdicts a person may give. `Superseded` and `Unknown` are the
    /// store's, never a request's.
    pub fn from_owner(word: &str) -> Option<Verdict> {
        match word {
            "useful" => Some(Verdict::Useful),
            "not_useful" => Some(Verdict::NotUseful),
            "dismissed" => Some(Verdict::Dismissed),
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
    FollowUp,
    #[serde(other)]
    Unknown,
}

/// One line of the store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// The run: a trigger run's session id, or `followup:<workflow id>`.
    pub run: String,
    pub kind: Kind,
    /// The trigger's name or the follow-up's workflow id: the job this run
    /// belongs to, for the per-job readout.
    pub job: String,
    pub verdict: Verdict,
    pub at: DateTime<Utc>,
}

/// The append-only verdict store.
pub struct VerdictStore {
    root: PathBuf,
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

    /// Append every record in one write, under the store's lock, synced: a
    /// verdict and the superseding it causes land together or not at all.
    pub fn append(&self, records: &[Record]) -> Result<()> {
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
        let path = self.ledger();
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
        let path = self.ledger();
        if !path.exists() {
            return Ok((Vec::new(), 0));
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let mut skipped = 0;
        let records = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| match serde_json::from_str::<Record>(l) {
                Ok(r) => Some(r),
                Err(e) => {
                    tracing::warn!("skipping unreadable verdict row: {e}");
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

    fn tempdir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mecha-results-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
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
    fn only_the_owners_three_words_are_accepted_from_a_request() {
        assert_eq!(Verdict::from_owner("useful"), Some(Verdict::Useful));
        assert_eq!(Verdict::from_owner("not_useful"), Some(Verdict::NotUseful));
        assert_eq!(Verdict::from_owner("dismissed"), Some(Verdict::Dismissed));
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
