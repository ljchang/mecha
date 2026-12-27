//! One encrypted capture per read, including its byte offset. A crash can
//! leave neither or both. Links between entries live only in the JSON so
//! forgetting the earlier session cannot erase the later one's work.
use super::SessionMemory;
use crate::memory::{Capture, SourceKey, HIDDEN_FROM_RECALL};
use crate::memory_home;
use crate::session::{Marks, Session};
use crate::work_notes::{Kept, Note, Pass};
use anyhow::{ensure, Result};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

fn connector() -> String {
    format!("{HIDDEN_FROM_RECALL}work-notes-v1")
}

// Old reads keep their original keys and share the same forget marker.
// Two windows in a rewrite may have the same byte offset.
fn endpoint(pass: &Pass) -> String {
    if pass.version == 0 {
        pass.end.to_string()
    } else {
        format!("{}:{}", pass.end, pass.through)
    }
}

impl SessionMemory {
    fn notes_key(&self, session: &str, suffix: &str) -> SourceKey {
        SourceKey {
            connector: connector(),
            account: self.request.account.clone(),
            id: format!("{session}:notes:{suffix}"),
        }
    }

    pub(super) fn suppress_notes(&self, session: &str) -> Result<()> {
        self.memory()?
            .suppress(&[self.notes_key(session, "marker")])
    }

    pub(crate) fn notes_forgotten(&self, session: &str) -> Result<bool> {
        // An older build suppressed the session's appraisal before there
        // was a notes marker. Honour that forget on the first walk too.
        Ok(self
            .memory()?
            .is_suppressed(&self.notes_key(session, "marker"))?
            || self.appraisals_forgotten(session)?.0)
    }

    pub fn retain_notes(&self, pass: &Pass) -> Result<()> {
        let session = &pass.session;
        ensure!(
            !session.trim().is_empty()
                && !session.contains(':')
                && pass
                    .records
                    .iter()
                    .all(|r| &r.entry.session == session && r.entry.origin == pass.origin),
            "work notes require one session and one origin"
        );
        let capture = |suffix: &str, text: String| Capture {
            source: self.notes_key(session, suffix),
            text,
            occurred_at: None,
            scopes: self.request.scopes.clone(),
            transcript: None,
        };
        self.memory()?.capture_marked(
            capture("marker", "work notes".into()),
            capture(&endpoint(pass), serde_json::to_string(pass)?),
        )
    }

    /// The owner's mark withdraws the whole pass, ledger included, from
    /// every reader. Unmarking brings it back without another model call.
    pub fn notes_kept(&self) -> Result<Kept> {
        let marks = Marks::load(&Session::default_dir()?)?;
        let records = self.memory()?.kept(&connector(), &self.access())?;
        ensure!(records.unreadable == 0, "unreadable work note records");
        let mut kept = Kept::default();
        for (_, capture) in records.records {
            if capture.source.id.ends_with(":notes:marker") {
                continue;
            }
            let pass: Pass = serde_json::from_str(&capture.text)?;
            ensure!(
                self.notes_key(&pass.session, &endpoint(&pass)).id == capture.source.id,
                "work note ledger does not match its session"
            );
            if !marks.withdrawn(&pass.session) {
                kept.passes.push(pass);
            }
        }
        Ok(kept)
    }
}

/// What the current notes were read from. Every commit writes the one
/// database file, whose journal exists only while a write is under way or
/// was cut short. The owner's marks withdraw notes with no write to it.
type Stamp = Vec<Option<(u64, u64, u64, i64, i64, i64, i64)>>;

fn stamp(home: &Path) -> Option<Stamp> {
    let db = memory_home::db(home);
    let mut journal = db.clone().into_os_string();
    journal.push("-journal");
    if Path::new(&journal).try_exists().ok()? {
        return None;
    }
    [
        db,
        memory_home::key_file(home),
        memory_home::authority(home).join("identity"),
        Marks::ledger(&Session::default_dir().ok()?),
    ]
    .iter()
    .map(|path| match std::fs::symlink_metadata(path) {
        Ok(m) => Some(Some((
            m.dev(),
            m.ino(),
            m.size(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(None),
        Err(_) => None,
    })
    .collect()
}

/// The current notes for a host that searches many times a turn. Opening
/// and scanning the store took 0.65 s on the owner's home (2026-12-27) and
/// one turn can make five searches. A read is used again only while every
/// file it came from is untouched, so forgetting, a mark and a replacement
/// still reach the next search. A failed read is never kept.
pub fn current_notes(home: PathBuf) -> impl Fn() -> Result<Vec<Note>> + Send + Sync {
    let from = home.clone();
    while_untouched(home, move || {
        let memory = SessionMemory::open_for_recovery(&memory_home::request(&from)?)?;
        Ok(memory.notes_kept()?.current())
    })
}

fn while_untouched(
    home: PathBuf,
    read: impl Fn() -> Result<Vec<Note>> + Send + Sync,
) -> impl Fn() -> Result<Vec<Note>> + Send + Sync {
    let last: Mutex<Option<(Stamp, Vec<Note>)>> = Mutex::new(None);
    move || {
        // Taken before the read: a write during it leaves an older stamp
        // behind, and the next search reads again.
        let now = stamp(&home);
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(now), Some((then, notes))) = (&now, &*last) {
            if now == then {
                return Ok(notes.clone());
            }
        }
        *last = None;
        let notes = read()?;
        *last = now.map(|now| (now, notes.clone()));
        Ok(notes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Query;
    use crate::session::{Mark, MarkAction, Record, SessionKind, SessionMeta};
    use crate::work_notes::Writer;
    use chrono::Utc;
    use serde_json::json;

    fn read(session: &str, kept: &Kept, target: Option<String>) -> Pass {
        let text = [
            Record::Message(crate::message::Message::user("Build wheels")),
            Record::Taint(Default::default()),
        ]
        .map(|r| serde_json::to_string(&r).unwrap())
        .join("\n");
        let op = if target.is_some() { "supersede" } else { "add" };
        Writer::new(session,&text,kept).unwrap().finish(&json!({"operations":[
            {"op":op,"name":"Wheels","kind":"open","text":"axletree","target":target,"source":{"message":0}}
        ]}).to_string(),Utc::now())
    }

    #[test]
    fn work_notes_need_one_session_and_an_unsuppressed_marker() -> Result<()> {
        let home = crate::work::tests::HomeGuard::new();
        let memory =
            SessionMemory::open_for_recovery(&crate::memory_home::initialize(home.dir())?)?;
        let pass = read("early", &Kept::default(), None);
        let mut mixed = pass.clone();
        mixed.records[0].entry.session = "another".into();
        assert!(memory.retain_notes(&mixed).is_err());
        let mut mixed = pass.clone();
        mixed.records[0].entry.origin = crate::work_notes::Origin::Quarantined;
        assert!(memory.retain_notes(&mixed).is_err());
        memory.forget_session("early")?;
        assert!(memory.retain_notes(&pass).is_err());
        assert!(memory.notes_kept()?.passes.is_empty());
        Ok(())
    }

    /// Reuse is counted, or a reader that opened the store every time would
    /// pass; and each way a note can go must bring the next read.
    #[test]
    fn current_notes_are_read_again_only_when_something_changed() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let guard = crate::work::tests::HomeGuard::new();
        let home = guard.dir().to_path_buf();
        let request = memory_home::initialize(&home)?;
        let memory = SessionMemory::open_for_recovery(&request)?;
        memory.retain_notes(&read("early", &Kept::default(), None))?;
        let reads = std::sync::Arc::new(AtomicUsize::new(0));
        let (count, fail) = (reads.clone(), std::sync::Arc::new(AtomicUsize::new(0)));
        let failing = fail.clone();
        let notes = while_untouched(home.clone(), move || {
            count.fetch_add(1, SeqCst);
            ensure!(failing.load(SeqCst) == 0, "unreadable");
            let memory = SessionMemory::open_for_recovery(&request)?;
            Ok(memory.notes_kept()?.current())
        });
        let ask = |entries: usize, so_far: usize| -> Result<()> {
            let found: usize = notes()?.iter().map(|n| n.entries.len()).sum();
            assert_eq!((found, reads.load(SeqCst)), (entries, so_far));
            Ok(())
        };
        ask(1, 1)?;
        ask(1, 1)?;
        let sessions = Session::default_dir()?;
        for (action, entries, so_far) in
            [(MarkAction::Experiment, 0, 2), (MarkAction::Unmark, 1, 3)]
        {
            Marks::append(
                &sessions,
                &Mark {
                    session_id: "early".into(),
                    action,
                    at: Utc::now(),
                    reason: None,
                },
            )?;
            ask(entries, so_far)?;
            ask(entries, so_far)?;
        }
        memory.retain_notes(&read("later", &Kept::default(), None))?;
        ask(2, 4)?;
        memory.forget_session("early")?;
        ask(1, 5)?;
        ask(1, 5)?;
        // A write under way, or one cut short, is never answered from memory.
        let mut journal = memory_home::db(&home).into_os_string();
        journal.push("-journal");
        fail.store(1, SeqCst);
        std::fs::write(&journal, "")?;
        assert!(notes().is_err());
        std::fs::remove_file(&journal)?;
        // And a failed read is not kept, nor the read before it.
        assert!(notes().is_err());
        fail.store(0, SeqCst);
        ask(1, 8)
    }

    #[test]
    fn work_notes_follow_forget_marks_and_replay_but_never_recall() -> Result<()> {
        let guard = crate::work::tests::HomeGuard::new();
        let home = guard.dir().canonicalize()?.join(".mecha");
        std::fs::create_dir(&home)?;
        std::env::set_var("MECHA_HOME", &home);
        let request = crate::memory_home::initialize(&home)?;
        let memory = SessionMemory::open_for_recovery(&request)?;
        memory.memory()?.capture(Capture {
            source: SourceKey {
                connector: "fixture".into(),
                account: request.account.clone(),
                id: "check".into(),
            },
            text: "axletree".into(),
            scopes: request.scopes.clone(),
            occurred_at: None,
            transcript: None,
        })?;
        let search = || -> Result<(usize, String)> {
            let db = memory.memory()?;
            let hits = db.recall(
                &crate::memory::RecallQuery {
                    text: "axletree".into(),
                    known_at: db.snapshot()?,
                    account: None,
                    session_id: None,
                    occurred_after: None,
                    occurred_before: None,
                    limit: 10,
                    neighbors: 1,
                    max_bytes: 20000,
                },
                &memory.access(),
            )?;
            ensure!(hits.len() == 1);
            Ok((
                db.search(
                    &Query {
                        text: "axletree".into(),
                        known_at: db.snapshot()?,
                        valid_at: None,
                        include_possible: true,
                        limit: 10,
                    },
                    &memory.access(),
                )?
                .len(),
                serde_json::to_string(&hits)?,
            ))
        };
        let before = search()?;
        let earlier = read("early", &Kept::default(), None);
        let id = earlier.records[0].entry.id.clone();
        memory.retain_notes(&earlier)?;
        memory.retain_notes(&earlier)?;
        let kept = memory.notes_kept()?;
        assert_eq!(kept.current()[0].entries.len(), 1);
        assert_eq!(kept.offset("early"), earlier.end);
        assert_eq!(search()?, before);
        let later = "20261207T120000-12345678";
        let next = read(later, &kept, Some(id.clone()));
        memory.retain_notes(&next)?;
        let current = || -> Result<String> {
            let notes = memory.notes_kept()?.current();
            assert_eq!(notes[0].entries.len(), 1);
            Ok(notes[0].entries[0].session.clone())
        };
        assert_eq!(current()?, later);
        let roots = crate::forget::Roots::under(&home);
        Session::create(
            &roots.sessions,
            SessionMeta {
                id: later.into(),
                created_at: Utc::now(),
                provider: "scripted".into(),
                model: "fixture".into(),
                workspace: home.join("work"),
                title: None,
                kind: Some(SessionKind::Web),
            },
        )?;
        for action in [MarkAction::Experiment, MarkAction::Unmark] {
            Marks::append(
                &roots.sessions,
                &Mark {
                    session_id: later.into(),
                    action,
                    at: Utc::now(),
                    reason: None,
                },
            )?;
            assert_eq!(
                current()?,
                if action == MarkAction::Experiment {
                    "early"
                } else {
                    later
                }
            );
        }
        struct NoGraph;
        impl crate::forget::GraphRedactor for NoGraph {
            fn redact_session(&self, _: &str) -> Result<crate::forget::GraphOutcome> {
                Ok(crate::forget::GraphOutcome::Absent)
            }
        }
        crate::forget::forget(&roots, later, &NoGraph)?;
        assert_eq!(current()?, "early");
        assert_eq!(memory.notes_kept()?.offset(later), 0);
        let mut replay = next.clone();
        replay.end += 1;
        assert!(memory.retain_notes(&replay).is_err());
        memory.forget_session("never")?;
        assert!(memory.retain_notes(&read("never", &kept, None)).is_err());
        memory.retain_notes(&read("other", &kept, Some(id)))?;
        memory.forget_session("early")?;
        assert_eq!(current()?, "other");
        Ok(())
    }

    #[test]
    fn work_notes_forget_covers_all_versions_at_the_same_offset() -> Result<()> {
        let home = crate::work::tests::HomeGuard::new();
        let memory =
            SessionMemory::open_for_recovery(&crate::memory_home::initialize(home.dir())?)?;
        let mut old = read("early", &Kept::default(), None);
        let mut previous = old.clone();
        previous.version = 1;
        previous.origin = crate::work_notes::Origin::Quarantined;
        previous.records[0].entry.origin = previous.origin;
        old.version = 0;
        old.through = 0;
        memory.retain_notes(&previous)?;
        memory.retain_notes(&old)?;
        let kept = memory.notes_kept()?;
        assert!(kept.current().is_empty());
        let current = read("early", &kept, None);
        assert_eq!(current.origin, previous.origin);
        assert_eq!(current.through, previous.through);
        memory.retain_notes(&current)?;
        let kept = memory.notes_kept()?;
        assert_eq!(kept.passes.len(), 2);
        assert_eq!(kept.current()[0].entries.len(), 1);
        memory.forget_session("early")?;
        assert!(memory.notes_kept()?.passes.is_empty());
        assert!(memory.retain_notes(&old).is_err());
        assert!(memory.retain_notes(&previous).is_err());
        assert!(memory.retain_notes(&current).is_err());
        Ok(())
    }
}
