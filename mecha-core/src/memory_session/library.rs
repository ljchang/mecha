//! The code library kept in the store (`tool::library`): six kinds of
//! record under connectors general recall never serves
//! (`memory::HIDDEN_FROM_RECALL`), read only by [`SessionMemory::library_kept`].
//!
//! What the store adds to the records themselves is what follows a forget.
//! A function is captured as depending on the support record that supplied
//! its text, and a name on the function record it was written for, so
//! forgetting a session takes the text it supplied and what was written
//! about that text, and leaves a support another session gave.
use super::SessionMemory;
use crate::learning::Origin;
use crate::memory::{Capture, RevisionRef, SourceKey, HIDDEN_FROM_RECALL};
use crate::tool::library::{function_id, Function, Kept, Name, Offer, Shown, Snapshot, Support};
use anyhow::{ensure, Context, Result};

const SUPPORT: &str = "support-v1";
const SHOWN: &str = "shown-v1";
const FUNCTION: &str = "function-v1";
const NAME: &str = "name-v1";
const OFFER: &str = "offer-v1";
const SNAPSHOT: &str = "snapshot-v1";

fn connector(kind: &str) -> String {
    format!("{HIDDEN_FROM_RECALL}{kind}")
}

impl SessionMemory {
    fn library_capture<T: serde::Serialize>(
        &self,
        kind: &str,
        id: String,
        record: &T,
    ) -> Result<Capture> {
        Ok(Capture {
            source: SourceKey {
                connector: connector(kind),
                account: self.request.account.clone(),
                id,
            },
            text: serde_json::to_string(record)?,
            occurred_at: None,
            scopes: self.request.scopes.clone(),
            transcript: None,
        })
    }

    /// The current record under a library connector with this source id.
    fn library_record(&self, kind: &str, id: &str) -> Result<Option<(RevisionRef, Capture)>> {
        Ok(self
            .memory()?
            .kept(&connector(kind), &self.access())?
            .records
            .into_iter()
            .find(|(_, capture)| capture.source.id == id))
    }

    /// Keep a program a function's rewrite was checked against.
    pub fn retain_support(&self, support: &Support) -> Result<()> {
        let capture = self.library_capture(SUPPORT, support.source_id(), support)?;
        self.memory()?.capture(capture)?;
        Ok(())
    }

    /// Keep that a proposer was shown a program.
    pub fn retain_shown(&self, shown: &Shown) -> Result<()> {
        let capture = self.library_capture(SHOWN, shown.source_id(), shown)?;
        self.memory()?.capture(capture)?;
        Ok(())
    }

    /// Keep a definition, depending on the support that supplied its text
    /// and on every program its proposer was shown. Refused unless each of
    /// those is kept and was written in a clean run, and unless the id is
    /// the hash of what the definition holds: text written after outside
    /// content arrived is never kept as a function.
    pub fn retain_function(&self, function: &Function) -> Result<()> {
        ensure!(
            function.id == function_id(&function.source, &function.calls),
            "a function's id is not the hash of its content"
        );
        let (reference, capture) = self
            .library_record(SUPPORT, &function.support_id())?
            .context("the support that supplied a function's text is not kept")?;
        let support: Support = serde_json::from_str(&capture.text)?;
        ensure!(
            support.origin == Origin::Clean,
            "a function's text must come from a program written in a clean run"
        );
        let mut inputs = vec![reference];
        let shown = self.memory()?.kept(&connector(SHOWN), &self.access())?;
        for key in &function.shown {
            let reference = shown
                .records
                .iter()
                .find_map(|(reference, capture)| {
                    let shown: Shown = serde_json::from_str(&capture.text).ok()?;
                    (shown.key() == *key && shown.origin == Origin::Clean)
                        .then(|| reference.clone())
                })
                .context("a program a function's proposer was shown is not kept as clean")?;
            inputs.push(reference);
        }
        let capture = self.library_capture(FUNCTION, function.source_id(), function)?;
        self.memory()?.capture_derived(capture, &inputs)?;
        Ok(())
    }

    /// Keep a name for a kept function, depending on the oldest record of
    /// that function. Kept again, the name gains a revision.
    pub fn retain_name(&self, name: &Name) -> Result<()> {
        let (reference, of) = self
            .memory()?
            .kept(&connector(FUNCTION), &self.access())?
            .records
            .into_iter()
            .find_map(|(reference, capture)| {
                let function: Function = serde_json::from_str(&capture.text).ok()?;
                (function.id == name.function).then_some((reference, function))
            })
            .context("a name is for a function the store does not hold")?;
        let capture = self.library_capture(NAME, name.source_id(&of), name)?;
        self.memory()?.capture_derived(capture, &[reference])?;
        Ok(())
    }

    /// Keep the record of a run that was offered functions.
    pub fn retain_library_offer(&self, offer: &Offer) -> Result<()> {
        let capture = self.library_capture(OFFER, offer.source_id(), offer)?;
        self.memory()?.capture(capture)?;
        Ok(())
    }

    /// Keep a new snapshot. Refused when its number is not above every
    /// kept one: a snapshot is written once and never edited.
    pub fn retain_snapshot(&self, snapshot: &Snapshot) -> Result<()> {
        let newest = self.library_kept()?.snapshots.iter().map(|s| s.n).max();
        ensure!(
            newest.is_none_or(|n| snapshot.n > n),
            "a snapshot's number must be above every kept snapshot's"
        );
        let capture = self.library_capture(SNAPSHOT, snapshot.source_id(), snapshot)?;
        self.memory()?.capture(capture)?;
        Ok(())
    }

    /// Record how the task run in `session` was judged on the offer it
    /// left, if it left one.
    pub(super) fn appraise_library_offer(&self, session: &str, passed: bool) -> Result<()> {
        let id = format!("{session}:library-offer");
        if let Some((_, capture)) = self.library_record(OFFER, &id)? {
            if let Ok(mut offer) = serde_json::from_str::<Offer>(&capture.text) {
                offer.judged = Some(passed);
                self.retain_library_offer(&offer)?;
            }
        }
        Ok(())
    }

    /// Everything the store holds for the library, each kind oldest first.
    /// Folded by the reader (`tool::library::fold`). Not bounded by the
    /// store's size.
    pub fn library_kept(&self) -> Result<Kept> {
        let memory = self.memory()?;
        let access = self.access();
        let mut kept = Kept::default();
        fn read<T: serde::de::DeserializeOwned>(
            memory: &crate::memory::Memory,
            access: &crate::memory::Access,
            kind: &str,
            into: &mut Vec<T>,
            unreadable: &mut usize,
        ) -> Result<()> {
            let records = memory.kept(&connector(kind), access)?;
            *unreadable += records.unreadable;
            for (_, capture) in records.records {
                match serde_json::from_str(&capture.text) {
                    Ok(record) => into.push(record),
                    Err(_) => *unreadable += 1,
                }
            }
            Ok(())
        }
        read(
            &memory,
            &access,
            SUPPORT,
            &mut kept.supports,
            &mut kept.unreadable,
        )?;
        read(
            &memory,
            &access,
            SHOWN,
            &mut kept.shown,
            &mut kept.unreadable,
        )?;
        read(
            &memory,
            &access,
            FUNCTION,
            &mut kept.functions,
            &mut kept.unreadable,
        )?;
        read(
            &memory,
            &access,
            NAME,
            &mut kept.names,
            &mut kept.unreadable,
        )?;
        read(
            &memory,
            &access,
            OFFER,
            &mut kept.offers,
            &mut kept.unreadable,
        )?;
        read(
            &memory,
            &access,
            SNAPSHOT,
            &mut kept.snapshots,
            &mut kept.unreadable,
        )?;
        Ok(kept)
    }
}
