//! Records a host keeps under a connector of its own and reads back whole:
//! an episode, a concept's pattern, a library function.
//!
//! Three things the general surface does not give such a reader:
//!
//! - **A capture that depends on other records** ([`Memory::capture_derived`]),
//!   so that forgetting what a record was made from takes the record too.
//!   [`Memory::capture`] writes no dependency.
//! - **One connector's records, all of them** ([`Memory::kept`]).
//!   [`Memory::search_reporting`] returns the newest records of every kind
//!   up to a limit, so a reader that wants one kind is refused once the
//!   store as a whole outgrows the limit, by records it never wanted.
//! - **Connectors general recall never serves** ([`HIDDEN_FROM_RECALL`],
//!   [`HIDDEN_APPRAISALS`]).
//!   What is read back from memory is handed to a run as recalled evidence;
//!   a record that must reach a run only through its own reader and that
//!   reader's gate is left out of search and recall by its connector.
use super::{sql::*, store::capture_in_with, *};
use anyhow::{ensure, Result};
use rusqlite::{params, TransactionBehavior};

/// A connector that begins with this is left out of [`Memory::search_reporting`]
/// and of recall, and read only by [`Memory::kept`].
pub const HIDDEN_FROM_RECALL: &str = "host-library-";

/// The second such prefix, for session appraisals: a tainted appraisal is
/// prose about content that may carry an injection, and recall would hand
/// it to any run that searched for its words.
pub const HIDDEN_APPRAISALS: &str = "host-appraisal-";

/// The SQL test for a revision row `r` whose payload recall may see: true
/// for every record that is not evidence, which has no connector. The two
/// literals are [`HIDDEN_FROM_RECALL`] and [`HIDDEN_APPRAISALS`], with
/// their lengths (`the_recall_filter_names_the_hidden_prefixes`).
pub(super) const VISIBLE_TO_RECALL: &str =
    "(coalesce(substr(json_extract(r.payload,'$.data.source.connector'),1,13),'')<>'host-library-' \
     AND coalesce(substr(json_extract(r.payload,'$.data.source.connector'),1,15),'')<>'host-appraisal-')";

/// One connector's records, oldest first.
#[derive(Debug, Clone)]
pub struct Kept {
    pub records: Vec<(RevisionRef, Capture)>,
    /// Records under the connector that could not be read as evidence.
    pub unreadable: usize,
}

impl Memory {
    /// Capture evidence that depends on `inputs`: forgetting any of them
    /// forgets this record, and a reader that asks for fresh records passes
    /// over it once an input has been replaced or withdrawn. Each input
    /// must be a revision this store holds.
    pub fn capture_derived(
        &mut self,
        input: Capture,
        inputs: &[RevisionRef],
    ) -> Result<RevisionRef> {
        ensure!(
            input.transcript.is_none(),
            "transcript metadata is owned by the session adapter"
        );
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for reference in inputs {
            ensure!(
                lookup(&tx, reference)?.is_some(),
                "a derived capture names an input the store does not hold"
            );
        }
        let reference = capture_in_with(&tx, &self.instance, input, inputs)?;
        tx.commit()?;
        Ok(reference)
    }

    /// Check the fixed marker in the same write transaction as the read
    /// it guards. A forget suppresses that marker even before a session's
    /// first read, when none of the eventual source ids are known.
    pub(crate) fn capture_marked(&mut self, marker: Capture, read: Capture) -> Result<()> {
        ensure!(
            marker.transcript.is_none() && read.transcript.is_none(),
            "transcript metadata is owned by the session adapter"
        );
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        super::store::capture_in(&tx, &self.instance, marker)?;
        super::store::capture_in(&tx, &self.instance, read)?;
        tx.commit()?;
        Ok(())
    }

    /// Every active record under `connector` that `access` may read and
    /// whose inputs are all current, oldest first. Not bounded by the
    /// store's size: the connector is selected in the query, so records of
    /// other kinds cost nothing.
    pub fn kept(&self, connector: &str, access: &Access) -> Result<Kept> {
        self.check_access(access)?;
        let tx = self.conn.unchecked_transaction()?;
        let now = sequence(&tx)?;
        let mut statement = tx.prepare(
            "SELECT r.id,r.object_id,r.payload FROM revision r \
             JOIN object o ON o.id=r.object_id \
             WHERE o.kind='evidence' AND r.lifecycle='active' \
             AND json_extract(r.payload,'$.data.source.connector')=?1 \
             AND NOT EXISTS (SELECT 1 FROM revision newer \
                 WHERE newer.object_id=r.object_id AND newer.seq>r.seq) \
             ORDER BY r.seq,r.id",
        )?;
        let rows = statement.query_map(params![connector], |r| {
            Ok((
                RevisionRef {
                    revision: r.get(0)?,
                    object: r.get(1)?,
                },
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut kept = Kept {
            records: Vec::new(),
            unreadable: 0,
        };
        for row in rows {
            let (reference, payload) = row?;
            if !authorized_with_guard(&tx, &reference, access, self.source_guard.as_deref())?
                || !fresh(&tx, &reference, now)?
            {
                continue;
            }
            match serde_json::from_str::<Record>(&payload) {
                Ok(Record::Evidence(capture)) => kept.records.push((reference, capture)),
                _ => kept.unreadable += 1,
            }
        }
        Ok(kept)
    }
}
