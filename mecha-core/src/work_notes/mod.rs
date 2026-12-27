//! Checked work notes for the owner, the isolated writer and web chat recall.
//! A pass owns its ledger line and all its entries. Removing a pass therefore
//! undoes what it closed without a write to another session.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod writer;
pub use writer::{eligible, Writer};
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Clean,
    #[default]
    #[serde(other)]
    Quarantined,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Decided,
    Learned,
    Done,
    Open,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Topic {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub board: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    /// Zero-based in Session::messages_ever, even inside a rewrite.
    pub message: usize,
    pub call: Option<String>,
    pub quote: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub topic_id: String,
    pub kind: Kind,
    pub text: String,
    pub session: String,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub origin: Origin,
    pub source: Source,
    pub supersedes: Option<String>,
    pub closes: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
}

const MAX_ALSO: usize = 8;

impl Entry {
    fn targets(&self) -> impl Iterator<Item = &str> {
        self.supersedes
            .as_ref()
            .or(self.closes.as_ref())
            .into_iter()
            .flat_map(|first| {
                std::iter::once(first)
                    .chain(self.also.iter().take(MAX_ALSO))
                    .map(String::as_str)
            })
    }

    fn link(&mut self, id: String, close: bool) {
        if self.closes.is_some() || self.supersedes.is_some() {
            self.also.push(id);
        } else if close {
            self.closes = Some(id);
        } else {
            self.supersedes = Some(id);
        }
    }

    fn can_replace(&self, earlier: &Entry, open_only: bool) -> bool {
        self.topic_id == earlier.topic_id
            && (self.origin == Origin::Clean || earlier.origin == Origin::Quarantined)
            && (earlier.kind != Kind::Decided || self.kind == Kind::Decided)
            && (!open_only || earlier.kind == Kind::Open)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub topic: Topic,
    pub entry: Entry,
}

pub type Counts = BTreeMap<String, usize>;

// Earlier writers missed the middle of chats or lost sight of old decisions.
// Keep their evidence of outside content and reread from the beginning.
const VERSION: u32 = 2;

/// A failed attempt carries no entries. The next attempt at this same
/// endpoint replaces it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pass {
    #[serde(default)]
    pub version: u32,
    /// Number of first-seen messages processed. A single rewrite line
    /// can span several windows, all at the same byte boundary.
    #[serde(default)]
    pub through: usize,
    pub session: String,
    pub end: usize,
    #[serde(default)]
    pub origin: Origin,
    pub failures: usize,
    pub records: Vec<Record>,
    pub dropped: Counts,
}

#[derive(Debug, Default, Serialize)]
pub struct Stats {
    pub sessions_read: usize,
    pub quarantined: usize,
    pub nothing: usize,
    pub operations: Counts,
    pub kinds: Counts,
    pub dropped: Counts,
}

#[derive(Debug, Clone, Serialize)]
pub struct Note {
    pub topic: Topic,
    /// Kept apart from the clean label for the owner and quarantined writers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outside_name: Option<String>,
    #[serde(skip)]
    outside_summary: String,
    pub entries: Vec<Entry>,
}

impl Note {
    /// Even in a mixed topic, a clean entry has only the clean label.
    pub(crate) fn label(&self, origin: Origin) -> (&str, &str) {
        if origin == Origin::Quarantined {
            if let Some(name) = &self.outside_name {
                return (name, &self.outside_summary);
            }
        }
        (&self.topic.name, &self.topic.summary)
    }
}

#[derive(Default)]
pub struct Kept {
    pub passes: Vec<Pass>,
}

impl Kept {
    pub fn offset(&self, session: &str) -> usize {
        self.finished()
            .filter(|p| p.session == session)
            .map(|p| p.end)
            .max()
            .unwrap_or_default()
    }

    // An exhausted window advances the walk without claiming a read.
    // Otherwise one bad window could strand the rest of a long chat.
    fn resume(&self, session: &str) -> (usize, usize) {
        self.passes
            .iter()
            .filter(|p| {
                p.version == VERSION && p.session == session && (p.failures == 0 || p.failures >= 3)
            })
            .map(|p| (p.end, p.through))
            .max()
            .unwrap_or_default()
    }

    fn failures(&self, session: &str, end: usize, through: usize) -> usize {
        self.passes
            .iter()
            .rev()
            .find(|p| {
                p.version == VERSION && p.session == session && p.end == end && p.through == through
            })
            .map_or(0, |p| p.failures)
    }

    fn finished(&self) -> impl Iterator<Item = &Pass> {
        self.passes
            .iter()
            .filter(|p| p.version == VERSION && p.failures == 0)
    }

    fn quarantined(&self) -> BTreeSet<&str> {
        self.passes
            .iter()
            .filter(|p| {
                p.origin != Origin::Clean
                    || p.records.iter().any(|r| r.entry.origin != Origin::Clean)
            })
            .map(|p| p.session.as_str())
            .collect()
    }

    pub fn stats(&self) -> Stats {
        let mut stats = Stats::default();
        let mut sessions = BTreeSet::new();
        let mut wrote = BTreeSet::new();
        for pass in self.finished() {
            sessions.insert(&pass.session);
            for (why, n) in &pass.dropped {
                *stats.dropped.entry(why.clone()).or_default() += n;
            }
            for Record { entry, .. } in &pass.records {
                wrote.insert(&pass.session);
                let op = if entry.closes.is_some() {
                    "close"
                } else if entry.supersedes.is_some() {
                    "supersede"
                } else {
                    "add"
                };
                *stats.operations.entry(op.into()).or_default() += 1;
                *stats
                    .kinds
                    .entry(format!("{:?}", entry.kind).to_lowercase())
                    .or_default() += 1;
            }
        }
        stats.sessions_read = sessions.len();
        let outside = self.quarantined();
        stats.quarantined = sessions
            .iter()
            .filter(|s| outside.contains(s.as_str()))
            .count();
        stats.nothing = sessions.len() - wrote.len();
        stats
    }

    /// Store order decides which entry was later. A clock adjustment cannot
    /// make an entry reach forward. Recheck origin here because a session can
    /// grow, and a newer build may write an origin we cannot read.
    pub fn current(&self) -> Vec<Note> {
        let outside = self.quarantined();
        let mut notes = BTreeMap::<String, Note>::new();
        for pass in self.finished() {
            for Record { topic, entry } in &pass.records {
                let mut entry = entry.clone();
                if outside.contains(pass.session.as_str()) {
                    entry.origin = Origin::Quarantined;
                }
                let note = notes.entry(entry.topic_id.clone()).or_insert_with(|| Note {
                    topic: Topic::unlabelled(entry.topic_id.clone(), topic.board.clone()),
                    outside_name: None,
                    outside_summary: String::new(),
                    entries: Vec::new(),
                });
                for (i, id) in entry.targets().enumerate() {
                    // Older writers let a progress report erase several decisions.
                    let open_only = entry.closes.is_some() || i > 0;
                    note.entries
                        .retain(|old| old.id != id || !entry.can_replace(old, open_only));
                }
                if entry.origin == Origin::Clean && !topic.name.is_empty() {
                    note.topic = topic.clone();
                }
                // An entry added by topic id carries the placeholder it was shown.
                if entry.origin != Origin::Clean && topic.name != UNLABELLED {
                    note.outside_name = Some(topic.name.clone());
                    note.outside_summary.clone_from(&topic.summary);
                }
                note.entries.push(entry);
            }
        }
        notes.into_values().collect()
    }
}

const UNLABELLED: &str = "Quarantined work";

/// What [`Topic::board`] holds for a goal on the board. The writer files by
/// it and a task's run looks its own notes up by it. They spelled it apart
/// once, and no task could find a note while every test passed.
pub fn board_key(goal: &crate::goal::GoalRef) -> Option<String> {
    use crate::goal::GoalRef;
    matches!(goal, GoalRef::Task(_) | GoalRef::Project(_)).then(|| goal.to_string())
}

impl Topic {
    fn unlabelled(id: String, board: Option<String>) -> Self {
        Self {
            id,
            name: UNLABELLED.into(),
            summary: String::new(),
            board,
        }
    }
}

#[cfg(feature = "memory-prototype")]
mod run;
#[cfg(feature = "memory-prototype")]
pub use run::{write, Report};

/// The same local binding the provider checks for a local-only request.
pub fn local(entry: &crate::config::ProviderConfig) -> bool {
    entry.kind == "local"
        && entry
            .base_url
            .as_deref()
            .is_some_and(crate::provider::router::is_loopback)
}
