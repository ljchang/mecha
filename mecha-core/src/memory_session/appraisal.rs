//! The session appraisal kept in the store: one record a session, under a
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
use crate::memory::{Capture, SourceKey, HIDDEN_APPRAISALS};
use anyhow::{ensure, Result};

/// The connector, a wire format: a store written under it is read under it.
fn connector() -> String {
    format!("{HIDDEN_APPRAISALS}v1")
}

/// Every appraisal the store holds, oldest first, and how many records
/// under the connector could not be read as one.
#[derive(Debug, Clone, Default)]
pub struct KeptAppraisals {
    pub appraisals: Vec<TextAppraisal>,
    pub unreadable: usize,
}

impl SessionMemory {
    /// Keep a sealed appraisal, one a session. Kept again unchanged, it is
    /// the same record; kept changed, it gains a revision. Refused for a
    /// record with no session, and for a session that was forgotten.
    pub fn retain_appraisal(&self, appraisal: &TextAppraisal) -> Result<()> {
        let session = appraisal.session_id.trim();
        ensure!(
            !session.is_empty(),
            "an appraisal with no session is not kept"
        );
        self.memory()?.capture(Capture {
            source: SourceKey {
                connector: connector(),
                account: self.request.account.clone(),
                id: format!("{session}:appraisal"),
            },
            text: serde_json::to_string(appraisal)?,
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
            match serde_json::from_str(&capture.text) {
                Ok(appraisal) => kept.appraisals.push(appraisal),
                Err(_) => kept.unreadable += 1,
            }
        }
        Ok(kept)
    }
}

#[cfg(test)]
mod tests {
    /// Recall leaves a connector out by its prefix, so the connector this
    /// module writes under must carry it: without this, a rename here
    /// would serve appraisal prose to any run that searched for its words.
    #[test]
    fn the_connector_is_one_recall_never_serves() {
        assert!(super::connector().starts_with(crate::memory::HIDDEN_APPRAISALS));
    }
}
