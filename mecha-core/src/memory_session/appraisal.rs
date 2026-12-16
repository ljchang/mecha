//! The session appraisal kept in the store: one record a session, and one
//! for each appraisal made while it ran, under a
//! connector general recall never serves (`memory::HIDDEN_APPRAISALS`), read
//! only by [`SessionMemory::appraisals_kept`].
//!
//! It is the record `appraisal_store` seals — grounded there, carrying the
//! origin and taint that door read off the transcript — as this build
//! reads it (`SITUATED-APPRAISAL-DESIGN.md` §8, ruling 1). The copy is a
//! re-serialization and not the file's bytes: a closed word a later build
//! wrote and this one cannot read is kept as `unknown`, and an origin it
//! cannot read as untrusted. The file keeps the word, and a backfill from
//! a build that reads it writes a new revision. Two things follow from
//! where it is kept:
//!
//! - **Forgetting the session forgets it.** The source id begins with the
//!   session's id, which is what `forget_session` selects on, and a
//!   forgotten record cannot be written back.
//! - **The store's own label says nothing about it.** A capture reads as
//!   untrusted whatever it holds, so whether an appraisal is clean is the
//!   record's own `origin` and `taint`, and a reader that serves anyone but
//!   the owner applies `TextAppraisal::is_clean` itself. This module has no
//!   such reader: what it returns is the owner's.
use super::SessionMemory;
use crate::appraisal_store::TextAppraisal;
use crate::memory::{Capture, Memory, SourceKey, HIDDEN_APPRAISALS};
use anyhow::{ensure, Result};

/// The last part of the source id of a session's in-run marker
/// ([`SessionMemory::retain_in_run_appraisal`]). A wire format.
pub const IN_RUN_MARKER: &str = "in-run";

/// The connector, a wire format: a store written under it is read under it.
fn connector() -> String {
    format!("{HIDDEN_APPRAISALS}v1")
}

/// The home's memory store, for the appraisals' copy: `Ok(None)` when the
/// home has none. One that is there and cannot be opened is an error for
/// the caller to say, never a home with none.
pub fn store_for_appraisals(home: &std::path::Path) -> Result<Option<SessionMemory>> {
    use crate::memory_home::{self, Store};
    match memory_home::store(home) {
        Store::Absent => Ok(None),
        Store::Whole => memory_home::request(home)
            .and_then(|request| SessionMemory::open_for_recovery(&request))
            .map(Some),
        Store::Partial | Store::Unreadable => Err(anyhow::anyhow!(
            "it is incomplete or unreadable: {}",
            memory_home::REPAIR
        )),
    }
}

/// Every appraisal the store holds, made after a session or during it (the
/// record's `point` says which), oldest first, and how many records
/// under the connector could not be read as one.
#[derive(Debug, Clone, Default)]
pub struct KeptAppraisals {
    pub appraisals: Vec<TextAppraisal>,
    /// How many of them were kept as made during a run: by the key they
    /// are under, not by a `point` this build may not have read.
    pub in_run: usize,
    pub unreadable: usize,
    /// For each of `appraisals`, in order, whether it is kept as made
    /// during a run: the key a changed copy of it is kept back under.
    pub during: Vec<bool>,
}

impl KeptAppraisals {
    /// The kept records that were read again under a changed charter line
    /// (`reappraisal.rs`), each by [`KeptAppraisals::key`]. What a copy of
    /// the appraisal file into the store must leave as kept.
    pub fn reappraised(&self) -> std::collections::BTreeSet<(bool, String, String)> {
        self.during
            .iter()
            .zip(&self.appraisals)
            .filter(|(_, a)| a.reappraised.is_some())
            .map(|(during, a)| Self::key(*during, &a.session_id, &a.id))
            .collect()
    }

    /// What a record is kept under, as far as two records can differ: one
    /// made during a run by its session and its id, a session's nightly
    /// one by its session alone, since the store holds one a session
    /// whatever its id. So a second nightly row for a session is the same
    /// record here as the first.
    pub fn key(during: bool, session: &str, id: &str) -> (bool, String, String) {
        let id = if during { id.trim() } else { "" };
        (during, session.trim().to_string(), id.to_string())
    }
}

/// The store as the place a reappraisal reads records from and keeps them
/// back to (`reappraisal.rs`). A forgotten session's record is not
/// served, and a write back to one is refused as any write is.
impl crate::reappraisal::Shelf for SessionMemory {
    fn kept(&self) -> Result<Vec<(bool, TextAppraisal)>> {
        let kept = self.appraisals_kept()?;
        Ok(kept.during.into_iter().zip(kept.appraisals).collect())
    }

    fn keep(&self, during: bool, row: &TextAppraisal) -> Result<()> {
        if during {
            self.retain_in_run_appraisal(row)
        } else {
            self.retain_appraisal(row)
        }
    }
}

impl SessionMemory {
    /// Keep the appraisal made after a session ended, one a session. Kept
    /// again unchanged, it is the same record; kept changed, it gains a
    /// revision. Refused for a record with no session, and for a session
    /// that was forgotten: the source id begins with the session's, which
    /// is what a forget selects on, and a forgotten source is not written
    /// back.
    pub fn retain_appraisal(&self, appraisal: &TextAppraisal) -> Result<()> {
        let session = appraisal.session_id.trim();
        ensure!(
            !session.is_empty(),
            "an appraisal with no session is not kept"
        );
        self.keep(
            format!("{session}:appraisal"),
            serde_json::to_string(appraisal)?,
        )
    }

    /// Keep an appraisal made while a session ran: one a record, under the
    /// record's own id, beside the session's. Which kind a record is, is
    /// the caller's to say from the ledger it came from, never read off the
    /// record (a `point` this build cannot read loads as none).
    ///
    /// **A forgotten session's stay gone, new ids included.** A forget
    /// suppresses the sources it found, and a record made later has a key
    /// it never saw. So each session's in-run records stand behind one
    /// marker with a fixed key, written first, and forgetting a session
    /// suppresses that key whether or not the marker was ever written
    /// ([`Self::suppress_appraisals`]): a marker that cannot be written
    /// refuses every record after it.
    pub fn retain_in_run_appraisal(&self, appraisal: &TextAppraisal) -> Result<()> {
        self.retain_in_run_appraisal_then(appraisal, || ())
    }

    /// [`Self::retain_in_run_appraisal`], with something run after the
    /// record is written and before the marker is written again: the seam
    /// a test forgets the session through.
    #[doc(hidden)]
    pub fn retain_in_run_appraisal_then(
        &self,
        appraisal: &TextAppraisal,
        between: impl FnOnce(),
    ) -> Result<()> {
        let (session, id) = (appraisal.session_id.trim(), appraisal.id.trim());
        ensure!(
            !session.is_empty(),
            "an appraisal with no session is not kept"
        );
        ensure!(
            !id.is_empty() && id != IN_RUN_MARKER && !id.contains(':'),
            "an appraisal made during a run is kept under its id, and this one has none"
        );
        // One handle for the three writes. The marker is written before
        // the record and again after it: a forget that lands between the
        // first two suppressed the marker without ever seeing the record's
        // key, so the second marker write is refused, and the record just
        // written is forgotten with it.
        let mut memory = self.memory()?;
        let source = |id: String| SourceKey {
            connector: connector(),
            account: self.request.account.clone(),
            id,
        };
        let capture = |memory: &mut Memory, id: String, text: String| {
            memory.capture(Capture {
                source: source(id),
                text,
                occurred_at: None,
                scopes: self.request.scopes.clone(),
                transcript: None,
            })
        };
        let marker = || {
            (
                format!("{session}:appraisal:{IN_RUN_MARKER}"),
                serde_json::json!({ "in_run_records_of": session }).to_string(),
            )
        };
        // A session whose own record was forgotten is forgotten: a forget
        // by a build older than the marker suppressed that key and no other.
        ensure!(
            !memory.is_suppressed(&source(format!("{session}:appraisal")))?,
            "source was forgotten"
        );
        let (key, text) = marker();
        capture(&mut memory, key, text)?;
        let record = format!("{session}:appraisal:{id}");
        capture(
            &mut memory,
            record.clone(),
            serde_json::to_string(appraisal)?,
        )?;
        between();
        let (key, text) = marker();
        if let Err(e) = capture(&mut memory, key, text) {
            // Only where the session was forgotten meanwhile. A write that
            // failed for another reason leaves the record, which stands
            // behind the marker written first, and its key unsuppressed.
            if memory.is_suppressed(&source(marker().0)).unwrap_or(true) {
                let _ = memory.forget(&source(record));
            }
            return Err(e);
        }
        Ok(())
    }

    /// The store's own forget of a session and nothing more, as a build
    /// older than the in-run marker ran it: for a test of what such a
    /// forget left behind.
    #[doc(hidden)]
    pub fn forget_session_store_only(&self, session: &str) -> Result<usize> {
        Ok(self.memory()?.forget_session(session)?.objects)
    }

    /// Whether this session's appraisals were forgotten: its own record,
    /// and those made while it ran. A forgotten one is never kept again,
    /// which a caller copying a ledger across counts apart from a failure.
    pub fn appraisals_forgotten(&self, session: &str) -> Result<(bool, bool)> {
        let memory = self.memory()?;
        let key = |id: String| SourceKey {
            connector: connector(),
            account: self.request.account.clone(),
            id,
        };
        Ok((
            memory.is_suppressed(&key(format!("{session}:appraisal")))?,
            memory.is_suppressed(&key(format!("{session}:appraisal:{IN_RUN_MARKER}")))?,
        ))
    }

    /// Suppress the two fixed sources a session's appraisals are kept
    /// under or behind, found or not: the session's own record, and the
    /// marker its in-run records stand behind. Part of forgetting a
    /// session, so a record appraised or backfilled afterwards is refused
    /// even where the store held none before.
    pub(super) fn suppress_appraisals(&self, session: &str) -> Result<()> {
        // The session's forget purges whatever is kept under these; only
        // the refusal of a later write is added here.
        let key = |id: String| SourceKey {
            connector: connector(),
            account: self.request.account.clone(),
            id,
        };
        self.memory()?.suppress(&[
            key(format!("{session}:appraisal")),
            key(format!("{session}:appraisal:{IN_RUN_MARKER}")),
        ])?;
        Ok(())
    }

    fn keep(&self, id: String, text: String) -> Result<()> {
        self.memory()?.capture(Capture {
            source: SourceKey {
                connector: connector(),
                account: self.request.account.clone(),
                id,
            },
            text,
            occurred_at: None,
            scopes: self.request.scopes.clone(),
            transcript: None,
        })?;
        Ok(())
    }

    /// Every kept appraisal, clean or not: **for the owner's surfaces
    /// only**. Not bounded by the store's size.
    pub fn appraisals_kept(&self) -> Result<KeptAppraisals> {
        let records = self.memory()?.kept(&connector(), &self.access())?;
        let mut kept = KeptAppraisals {
            unreadable: records.unreadable,
            ..KeptAppraisals::default()
        };
        for (_, capture) in records.records {
            // A session's in-run marker is not an appraisal.
            if capture
                .source
                .id
                .ends_with(&format!(":appraisal:{IN_RUN_MARKER}"))
            {
                continue;
            }
            match serde_json::from_str(&capture.text) {
                Ok(appraisal) => {
                    // `<session>:appraisal` is the session's own; anything
                    // longer is one made during it.
                    let during = !capture.source.id.ends_with(":appraisal");
                    kept.in_run += usize::from(during);
                    kept.during.push(during);
                    kept.appraisals.push(appraisal)
                }
                Err(_) => kept.unreadable += 1,
            }
        }
        // The two are read together by position: a record kept back under
        // the other kind's key is a wrong write, not a missing one.
        ensure!(
            kept.during.len() == kept.appraisals.len(),
            "the kept appraisals and their kinds fell out of step"
        );
        Ok(kept)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn legacy_capture_loads() {
        use crate::memory_session::{SessionMemory, SessionMemoryRequest};
        let root = std::env::temp_dir().join(crate::session::Session::new_id());
        for dir in ["db", "keys"] {
            crate::create_private_dir(&root.join(dir)).unwrap();
        }
        let request = SessionMemoryRequest {
            protocol: "ordinary-session-memory-v1".into(),
            db: root.join("db/test.memory-prototype.sqlite"),
            key_file: root.join("keys/key"),
            authority: root.join("authority"),
            domain: "fixture".into(),
            account: "fixture".into(),
            scopes: Default::default(),
        };
        SessionMemory::initialize(&request).unwrap();
        let memory = SessionMemory::open_for_recovery(&request).unwrap();
        let row = serde_json::json!({
            "id": "apr-old", "session_id": "s1", "at": "2026-10-01T00:00:00Z",
            "interpretation": "One check passed.", "lessons": ["retired"],
            "affect": "neutral", "valence": {"positive": 1.0}
        });
        memory.keep("s1:appraisal".into(), row.to_string()).unwrap();
        let kept = memory.appraisals_kept().unwrap();
        assert_eq!((kept.unreadable, kept.appraisals.len()), (0, 1));
        assert_eq!(kept.appraisals[0].interpretation, "One check passed.");
        assert!(serde_json::to_value(&kept.appraisals[0])
            .unwrap()
            .get("lessons")
            .is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Recall leaves a connector out by its prefix, so the connector this
    /// module writes under must carry it: without this, a rename here
    /// would serve appraisal prose to any run that searched for its words.
    #[test]
    fn the_connector_is_one_recall_never_serves() {
        assert!(super::connector().starts_with(crate::memory::HIDDEN_APPRAISALS));
    }
}
