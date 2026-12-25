//! Typed, sensor-free host observations. Authority is injected, never inferred.
use super::{
    ordinary_observation::{
        claims_ordinary_protocol, validate_ordinary, OrdinaryObservationCapture,
    },
    sql::*,
    store::capture_in,
    *,
};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::path::Path;
use std::{collections::BTreeSet, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalBinding {
    pub authority: String,
    pub locator: String,
    pub revision: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceStatus {
    Checked,
    Withheld,
    Unavailable,
}
pub trait ExternalSourceGuard: Send + Sync {
    fn check(&self, binding: &ExternalBinding) -> SourceStatus;
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureIdentity {
    pub domain: String,
    pub account: String,
    pub session_id: String,
    pub prefix_digest: String,
    pub check_id: String,
    pub check_version: String,
    pub evaluator_version: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureReceipt {
    pub id: String,
    #[serde(deserialize_with = "strict_reference")]
    pub projection: RevisionRef,
    #[serde(deserialize_with = "strict_references")]
    pub originals: Vec<RevisionRef>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PassageKind {
    UserRequest,
    AssistantText,
    ToolResult,
    /// Native requested input, not evidence of execution or factual truth.
    ActionInvocation,
    /// Independently read bytes, not evidence of their author's factual claims.
    ArtifactObservation,
}

#[cfg(test)]
pub const EVIDENCE_CHECK_VERSION: &str = "exact-json-string-rows-evidence-v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputStatus {
    Complete,
    Oversized,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionInvocation {
    pub call_id: String,
    pub tool_name: String,
    pub input_status: InputStatus,
    pub input: serde_json::Value,
    pub input_digest: String,
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContentStatus {
    Complete,
    Missing,
    Refused,
    NonUtf8,
    Oversized,
    Unavailable,
}
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactObservation {
    pub content_status: ContentStatus,
    pub artifact_text: Option<String>,
    pub artifact_digest: Option<String>,
    pub verdict: CheckVerdict,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OriginalPassage {
    #[serde(deserialize_with = "strict_source")]
    pub source: SourceKey,
    pub kind: PassageKind,
    pub line: u64,
    pub pointer: String,
    pub text: String,
    pub occurred_at: Option<String>,
    /// Whether this passage's bytes came from outside the harness, as the
    /// loop recorded it beside the result (`Message::tool_provenance`):
    /// `Some(true)` for third-party content, `Some(false)` for a result the
    /// harness or a local tool produced, `None` where the transcript says
    /// nothing — which every reader treats as untrusted, never as clean.
    /// Absent from the wire when `None`, so a capture sealed before this
    /// field existed keeps its digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<bool>,
    /// Set when `text` is only the head of the field at `pointer`: the
    /// field's whole length in bytes. A result longer than
    /// [`MAX_PASSAGE_BYTES`] is stored as an excerpt cut on a character
    /// boundary, and the transcript line keeps the rest. Absent from the
    /// wire when the passage is whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_bytes: Option<u64>,
}
/// The most passages one capture admits: one run or one chat turn.
pub const MAX_ORIGINALS: usize = 256;
/// The most tool receipts one capture admits.
pub const MAX_RECEIPTS: usize = 256;
/// The most records one ordinary capture may depend on: thirty-two recalls
/// (the most a session's authority tracks) of sixty-four records each. A
/// dependency is never dropped to fit, because forgetting a record purges
/// what was derived from it by following this list.
pub const MAX_CONSULTED: usize = 32 * 64;
/// The most bytes one passage holds; a longer field is stored as its head
/// ([`excerpt`]).
pub const MAX_PASSAGE_BYTES: usize = 4096;
/// The most bytes one capture's payload may serialize to.
pub const MAX_CAPTURE_BYTES: usize = 1 << 20;

/// The head of `text` that fits a passage, and the whole length when that
/// is less than all of it. Cut on a character boundary, never mid-scalar.
pub fn excerpt(text: String) -> (String, Option<u64>) {
    if text.len() <= MAX_PASSAGE_BYTES {
        return (text, None);
    }
    let whole = text.len() as u64;
    let mut end = MAX_PASSAGE_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut head = text;
    head.truncate(end);
    (head, Some(whole))
}
/// What a conversation has taken in so far, as a recorder walks its
/// transcript: the one place that decides [`OriginalPassage::external`], so
/// every recorder stamps a passage by the same rule.
///
/// A model's own words carry no provenance of their own. Once anything from
/// outside the harness, or of unknown origin, has entered the conversation,
/// what the model writes next may restate it — a paraphrase of an injection
/// is the injection rearranged — so it is recorded as outside too.
#[derive(Clone, Copy, Debug)]
pub struct Intake {
    outside: bool,
    ambient: bool,
    unplaced: bool,
}
impl Intake {
    /// A conversation that begins here. Pass what the earlier turns already
    /// took in when the transcript is a continuation.
    pub fn starting(outside: bool) -> Self {
        Self {
            outside,
            ambient: false,
            unplaced: false,
        }
    }
    /// The owner's own words.
    pub fn owner(&self) -> Option<bool> {
        Some(false)
    }
    /// A mail rule or model can write board fields. The whole opening
    /// instruction, including an embedded owner note, can influence every
    /// later model-authored passage.
    pub(crate) fn board_seed(&mut self) -> Option<bool> {
        self.outside = true;
        Some(true)
    }
    /// The earlier board seed remains outside even if the conversation's
    /// own interlock never saw an external tool. Recording cannot change
    /// that interlock. Unknown checkpoints are outside too.
    pub(crate) fn continuing_task(recorded: Option<bool>) -> Self {
        let mut intake = Self::starting(recorded != Some(false));
        intake.board_seed();
        intake
    }

    /// A seed (including its note) or a question echo is outside. Only
    /// the separately authenticated answer is local. Plan boilerplate
    /// has no passage at all.
    pub(crate) fn board_opening(&mut self, answer: bool, plan: bool) -> Option<bool> {
        if answer {
            self.owner()
        } else if plan {
            None
        } else {
            self.board_seed()
        }
    }

    /// Anything the model wrote, or the harness read back from what the
    /// model wrote: text, a tool call's input, an artifact it produced.
    pub fn authored(&self) -> Option<bool> {
        Some(self.outside)
    }
    /// A tool result, with what the loop recorded beside it
    /// (`Message::tool_provenance`). An unrecorded result is unknown, and
    /// taints what follows exactly as an outside one does.
    pub fn result(&mut self, recorded: Option<bool>) -> Option<bool> {
        self.outside |= recorded != Some(false);
        recorded
    }
    /// Something other than a tool result brought outside content in: a
    /// note or a user-role block the harness's own content rule
    /// (`Taint::arm_for_content`) reads as untrusted, or user-role content
    /// a recorder keeps out of the capture without refusing it — a
    /// delivered inter-agent message arms the taint from its sender, not
    /// from any stem that rule knows. A notes record has no
    /// position among the messages, so this cannot say when it arrived;
    /// [`Intake::settle`] therefore treats it as present from the start.
    pub fn ambient(&mut self) {
        self.ambient = true;
        self.outside = true;
    }
    /// The recorder met a record or block it does not place and cannot
    /// classify: a delivered inter-agent message, a notice it has no exact
    /// text for, an image, a record kind it has no reading for. (A late
    /// result is not one of these: its record carries its provenance, and
    /// it goes through [`Intake::result`].) Whether that was outside content is the
    /// recorded taint's to say, so this only remembers that it happened and
    /// [`Intake::settle`] decides: under a taint recorded clean, nothing
    /// outside entered by any route; otherwise it is read as
    /// [`Intake::ambient`] would have been.
    pub fn unplaced(&mut self) {
        self.unplaced = true;
    }
    /// Reconcile the walk with the transcript's own recorded taint, the
    /// harness's verdict on everything that entered the conversation.
    ///
    /// Outside content the walk could see but not place (`ambient`) may have
    /// been in front of the model from its first word, so everything the
    /// model wrote in this capture is recorded as outside, whatever a later
    /// tool result would have explained. And where the recorded taint says
    /// untrusted, or there is no taint record, while the walk saw nothing
    /// that accounts for it, something entered that this type cannot name:
    /// no passage is sealed as local, each becomes unknown, and unknown
    /// reads as outside.
    pub fn settle(&mut self, recorded_untrusted: Option<bool>, originals: &mut [OriginalPassage]) {
        if self.unplaced && recorded_untrusted != Some(false) {
            self.ambient();
        }
        if self.ambient {
            for passage in originals.iter_mut() {
                if matches!(
                    passage.kind,
                    PassageKind::AssistantText
                        | PassageKind::ActionInvocation
                        | PassageKind::ArtifactObservation
                ) {
                    passage.external = Some(true);
                }
            }
        }
        if recorded_untrusted != Some(false) && !self.outside {
            self.outside = true;
            for passage in originals {
                passage.external = None;
            }
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReceiptStatus {
    Succeeded,
    Failed,
    Refused,
    Pending,
    Unavailable,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolReceipt {
    pub call_id: String,
    pub tool_name: String,
    pub status: ReceiptStatus,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckVerdict {
    Passed,
    Failed,
    Refused,
    Pending,
    Unavailable,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactCheck {
    pub artifact_digest: Option<String>,
    pub verdict: CheckVerdict,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmedCriterion {
    pub goal: String,
    pub goal_text: String,
    pub criterion_text: String,
    pub criterion_revision: String,
    pub confirmation_digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostCapture {
    pub identity: CaptureIdentity,
    pub binding: ExternalBinding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub criterion: Option<ConfirmedCriterion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_context: Option<super::chat_observation::ChatObservationContext>,
    pub originals: Vec<OriginalPassage>,
    pub receipts: Vec<ToolReceipt>,
    pub artifact: ArtifactCheck,
    #[serde(deserialize_with = "strict_references")]
    pub consulted: Vec<RevisionRef>,
    pub scopes: BTreeSet<String>,
    pub occurred_at: Option<String>,
}

// V7 stores original passage bytes once. Descriptors retain every other
// admitted attribute and bind the exact independent Evidence revision.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OriginalDescriptor {
    #[serde(deserialize_with = "strict_reference")]
    pub(crate) reference: RevisionRef,
    pub(crate) kind: PassageKind,
    pub(crate) line: u64,
    pub(crate) pointer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    occurred_at: Option<String>,
    /// [`OriginalPassage::external`], kept with the descriptor because the
    /// evidence row stores the bytes and nothing about where they came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) external: Option<bool>,
    /// [`OriginalPassage::source_bytes`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source_bytes: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectionV2 {
    identity: CaptureIdentity,
    binding: ExternalBinding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    criterion: Option<ConfirmedCriterion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chat_context: Option<super::chat_observation::ChatObservationContext>,
    originals: Vec<OriginalDescriptor>,
    receipts: Vec<ToolReceipt>,
    artifact: ArtifactCheck,
    consulted: Vec<RevisionRef>,
    scopes: BTreeSet<String>,
    occurred_at: Option<String>,
}
fn projection_text(input: &HostCapture, originals: &[RevisionRef], version: i64) -> Result<String> {
    if version == 6 {
        return Ok(serde_json::to_string(input)?);
    }
    ensure!(
        matches!(version, 7..=11) && originals.len() == input.originals.len(),
        "invalid host projection version"
    );
    Ok(serde_json::to_string(&ProjectionV2 {
        identity: input.identity.clone(),
        binding: input.binding.clone(),
        criterion: input.criterion.clone(),
        chat_context: input.chat_context.clone(),
        originals: input
            .originals
            .iter()
            .zip(originals)
            .map(|(p, r)| OriginalDescriptor {
                reference: r.clone(),
                kind: p.kind.clone(),
                line: p.line,
                pointer: p.pointer.clone(),
                occurred_at: p.occurred_at.clone(),
                external: p.external,
                source_bytes: p.source_bytes,
            })
            .collect(),
        receipts: input.receipts.clone(),
        artifact: input.artifact.clone(),
        consulted: input.consulted.clone(),
        scopes: input.scopes.clone(),
        occurred_at: input.occurred_at.clone(),
    })?)
}
/// Reconstruct only from the canonical receipt and exact immutable originals.
/// The receipt's original HostCapture hash authenticates descriptor metadata too.
pub(super) fn projection_input(conn: &Connection, projection: &Capture) -> Result<HostCapture> {
    projection_input_for_receipt(conn, projection, None)
}

fn projection_input_for_receipt(
    conn: &Connection,
    projection: &Capture,
    receipt: Option<&CaptureReceipt>,
) -> Result<HostCapture> {
    let (object, revision, originals, payload_hash, receipt_id): (String,String,String,String,String) = conn.query_row(
        "SELECT projection_object,projection_revision,originals,payload_hash,receipt_id FROM host_capture_receipt WHERE identity_hash=?1 AND state='active'",
        [&projection.source.id], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)),
    ).optional()?.context("host projection has no active receipt")?;
    let reference = RevisionRef { object, revision };
    let Some(Record::Evidence(saved)) = lookup(conn, &reference)? else {
        anyhow::bail!("host projection missing")
    };
    ensure!(
        serde_json::to_vec(&saved)? == serde_json::to_vec(projection)?,
        "noncanonical host projection"
    );
    let originals: Vec<RevisionRef> = serde_json::from_str(&originals)?;
    ensure!(
        receipt.is_none_or(|r| {
            r.id == receipt_id && r.projection == reference && r.originals == originals
        }),
        "capture receipt is not canonical"
    );
    let closure = closure(conn, &reference)?;
    ensure!(
        originals.iter().all(|r| closure.contains(r)),
        "missing original dependency"
    );
    let input = match projection.source.connector.as_str() {
        "host-capture-projection-v1" => serde_json::from_str::<HostCapture>(&projection.text)?,
        "host-capture-projection-v2" => {
            ensure!(
                matches!(
                    conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
                    7..=11
                ),
                "unsupported host projection version"
            );
            let p: ProjectionV2 = serde_json::from_str(&projection.text)?;
            ensure!(
                p.originals
                    .iter()
                    .map(|d| &d.reference)
                    .eq(originals.iter()),
                "noncanonical original descriptors"
            );
            let mut passages = Vec::new();
            for d in p.originals {
                let Some(Record::Evidence(original)) = lookup(conn, &d.reference)? else {
                    anyhow::bail!("missing original evidence")
                };
                ensure!(
                    original
                        .occurred_at
                        .as_deref()
                        .map(normalize_time)
                        .transpose()?
                        == d.occurred_at.as_deref().map(normalize_time).transpose()?,
                    "original descriptor mismatch"
                );
                passages.push(OriginalPassage {
                    source: original.source,
                    kind: d.kind,
                    line: d.line,
                    pointer: d.pointer,
                    text: original.text,
                    occurred_at: d.occurred_at,
                    external: d.external,
                    source_bytes: d.source_bytes,
                });
            }
            HostCapture {
                identity: p.identity,
                binding: p.binding,
                criterion: p.criterion,
                chat_context: p.chat_context,
                originals: passages,
                receipts: p.receipts,
                artifact: p.artifact,
                consulted: p.consulted,
                scopes: p.scopes,
                occurred_at: p.occurred_at,
            }
        }
        _ => anyhow::bail!("unsupported host projection version"),
    };
    ensure!(
        hash(&input)? == payload_hash
            && hash(&input.identity)? == projection.source.id
            && input.identity.account == projection.source.account,
        "host projection payload mismatch"
    );
    super::ordinary_observation::validate_context(
        &input.identity,
        input.criterion.as_ref(),
        input.chat_context.as_ref(),
    )?;
    if claims_ordinary_protocol(&input.identity) {
        ensure!(
            projection.source.connector == "host-capture-projection-v2"
                && matches!(
                    conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
                    8..=11
                ),
            "ordinary observations require version 8"
        );
        validate_ordinary(&input)?;
        ensure!(
            input.consulted.iter().all(|r| closure.contains(r)),
            "missing ordinary consulted dependency"
        );
    }
    Ok(input)
}

/// Only active, exact v7/v8 projection receipts may acquire this presentation.
/// A source that merely uses the connector name remains ordinary evidence.
pub(super) fn native_reader(
    conn: &Connection,
    reference: &RevisionRef,
    projection: &Capture,
) -> Result<Option<super::interpretation_reader::NativeCaptureReaderV1>> {
    if projection.source.connector != "host-capture-projection-v2"
        || !matches!(
            conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            7..=11
        )
    {
        return Ok(None);
    }
    let authentic: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM host_capture_receipt WHERE state='active' AND projection_object=?1 AND projection_revision=?2 AND identity_hash=?3)",
        params![reference.object, reference.revision, projection.source.id], |r| r.get(0))?;
    if !authentic {
        return Ok(None);
    }
    let input = projection_input(conn, projection)?;
    let descriptors: ProjectionV2 = serde_json::from_str(&projection.text)?;
    Ok(Some(super::interpretation_reader::NativeCaptureReaderV1 {
        identity: input.identity,
        criterion: input.criterion,
        chat_context: input.chat_context,
        originals: descriptors.originals,
        receipts: input.receipts,
        artifact: input.artifact,
        consulted: input.consulted,
        occurred_at: input.occurred_at,
    }))
}

/// Where a recalled passage came from: the capture that admitted it, what
/// kind of passage it was there, where it sits in the session's transcript,
/// and whether its bytes came from outside the harness.
///
/// Read back from the capture's own descriptor at recall, never from the
/// passage: the evidence row holds bytes and nothing about their origin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub capture: RevisionRef,
    pub kind: PassageKind,
    pub line: u64,
    pub pointer: String,
    /// [`OriginalPassage::external`]. `None` is unknown, and unknown is
    /// read as outside by [`Origin::untrusted`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<bool>,
}
impl Origin {
    /// The one rule every recall path shares: a record is trusted only when
    /// a live capture says its bytes did not come from outside. No origin,
    /// an origin that does not say, and an origin that says outside all
    /// read as untrusted.
    pub fn untrusted(origin: Option<&Origin>) -> bool {
        origin.and_then(|o| o.external) != Some(false)
    }
}
/// The origin of one evidence revision, or `None` where no live capture
/// names it — an imported transcript line, a capture since forgotten, a
/// projection that no longer reconstructs, or two captures that disagree.
/// Every one of those is "unknown", which the caller treats as untrusted.
pub(super) fn origin(conn: &Connection, reference: &RevisionRef) -> Result<Option<Origin>> {
    // A store from before captures existed has no receipts, so nothing in
    // it has a recorded origin.
    let captures: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='host_capture_receipt')",
        [],
        |r| r.get(0),
    )?;
    if !captures {
        return Ok(None);
    }
    let mut statement = conn.prepare(
        "SELECT h.projection_object,h.projection_revision,h.originals FROM host_capture_receipt h
         WHERE h.state='active' AND EXISTS(SELECT 1 FROM json_each(h.originals) j
           WHERE json_extract(j.value,'$.revision')=?1 AND json_extract(j.value,'$.object')=?2)",
    )?;
    let rows = statement
        .query_map(params![reference.revision, reference.object], |r| {
            Ok((
                RevisionRef {
                    object: r.get(0)?,
                    revision: r.get(1)?,
                },
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut found: Option<Origin> = None;
    for (capture, originals) in rows {
        let Some(Record::Evidence(projection)) = lookup(conn, &capture)? else {
            return Ok(None);
        };
        // The same reconstruction every other reader uses, so a descriptor
        // is believed only where the capture still checks against its receipt.
        let Ok(input) = projection_input(conn, &projection) else {
            return Ok(None);
        };
        let Ok(originals) = serde_json::from_str::<Vec<RevisionRef>>(&originals) else {
            return Ok(None);
        };
        if originals.len() != input.originals.len() {
            return Ok(None);
        }
        for (original, passage) in originals.iter().zip(input.originals) {
            if original != reference {
                continue;
            }
            let next = Origin {
                capture: capture.clone(),
                kind: passage.kind,
                line: passage.line,
                pointer: passage.pointer,
                external: passage.external,
            };
            if found
                .as_ref()
                .is_some_and(|old| old.external != next.external)
            {
                return Ok(None);
            }
            found.get_or_insert(next);
        }
    }
    Ok(found)
}
/// Whether a capture's own record — its criterion, receipts and descriptors,
/// which hold no passage bytes but do hold names a model chose — may be read
/// as trusted: only when every passage it admitted was recorded as not from
/// outside, so nothing the model wrote there followed third-party content.
fn capture_untrusted(conn: &Connection, reference: &RevisionRef, projection: &Capture) -> bool {
    // The reader is what a packet delivers for a live capture, so the label
    // is decided over exactly the descriptors the reader will show. A
    // capture with no reader — an older projection, a forgotten one, one
    // that no longer reconstructs — is unknown.
    match native_reader(conn, reference, projection) {
        // An empty list vouches for nothing: "all of none" is not "all local".
        Ok(Some(reader)) => {
            reader.originals.is_empty()
                || reader.originals.iter().any(|d| d.external != Some(false))
        }
        _ => true,
    }
}
fn is_projection(capture: &Capture) -> bool {
    matches!(
        capture.source.connector.as_str(),
        "host-capture-projection-v1" | "host-capture-projection-v2"
    )
}
impl Hit {
    /// A candidate, before it is known to be delivered: private, and
    /// untrusted until [`Hit::label`] says otherwise. Recall builds one for
    /// every stored passage it may rank, so this must not read an origin —
    /// an unlabelled hit that escapes is merely over-tainted.
    pub(super) fn unlabelled(
        conn: &Connection,
        reference: RevisionRef,
        sequence: i64,
        record: Record,
        possible_time: bool,
    ) -> Result<Hit> {
        Ok(Hit {
            required_scopes: required_scopes(conn, &reference.revision)?,
            reference,
            sequence,
            record,
            possible_time,
            private_data: true,
            untrusted_input: true,
            external: None,
            origin: None,
        })
    }
    /// Derive the labels of a record that is being delivered. Everything in
    /// the store is private. Only a passage whose capture recorded it as
    /// not from outside is trusted; a derived record — a relation, a
    /// concept, an interpretation — is something a model wrote about
    /// evidence, and stays untrusted.
    pub(super) fn label(&mut self, conn: &Connection) -> Result<()> {
        let (origin, untrusted_input) = match &self.record {
            Record::Evidence(capture) if is_projection(capture) => {
                (None, capture_untrusted(conn, &self.reference, capture))
            }
            Record::Evidence(_) => {
                let origin = origin(conn, &self.reference)?;
                let untrusted = Origin::untrusted(origin.as_ref());
                (origin, untrusted)
            }
            _ => (None, true),
        };
        self.untrusted_input = untrusted_input;
        self.external = origin.as_ref().and_then(|o| o.external);
        self.origin = origin;
        Ok(())
    }
    /// A delivered record with its labels derived, not asserted.
    pub(super) fn read(
        conn: &Connection,
        reference: RevisionRef,
        sequence: i64,
        record: Record,
        possible_time: bool,
    ) -> Result<Hit> {
        let mut hit = Self::unlabelled(conn, reference, sequence, record, possible_time)?;
        hit.label(conn)?;
        Ok(hit)
    }
}

// Historical Record/RevisionRef decoders intentionally allow future fields.
// Strict trusted-host DTO decoding is local to this admission boundary.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictReference {
    object: String,
    revision: String,
}
impl From<StrictReference> for RevisionRef {
    fn from(r: StrictReference) -> Self {
        Self {
            object: r.object,
            revision: r.revision,
        }
    }
}
fn strict_reference<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<RevisionRef, D::Error> {
    Ok(StrictReference::deserialize(d)?.into())
}
pub(crate) fn strict_references<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Vec<RevisionRef>, D::Error> {
    Ok(Vec::<StrictReference>::deserialize(d)?
        .into_iter()
        .map(Into::into)
        .collect())
}
fn strict_source<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<SourceKey, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Source {
        connector: String,
        account: String,
        id: String,
    }
    let source = Source::deserialize(d)?;
    Ok(SourceKey {
        connector: source.connector,
        account: source.account,
        id: source.id,
    })
}

pub(super) fn has_bindings(conn: &Connection) -> Result<bool> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version >= 6 {
        validate_schema(conn)?;
        return Ok(true);
    }
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='external_binding')",
        [],
        |r| r.get(0),
    )?)
}
pub(super) fn validate_schema(conn: &Connection) -> Result<()> {
    conn.prepare(
        "SELECT revision,authority,locator,binding_revision FROM external_binding LIMIT 0",
    )
    .map_err(|_| anyhow::anyhow!("invalid host capture schema"))?;
    // Earlier unpublished v6 fixtures could copy memory without complete
    // lineage. Refuse that schema; never backfill immutable provenance.
    conn.prepare("SELECT identity_hash,payload_hash,receipt_id,projection_object,projection_revision,originals,state,lineage_version FROM host_capture_receipt LIMIT 0")
        .map_err(|_|anyhow::anyhow!("invalid host capture schema"))?;
    let incomplete: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM host_capture_receipt h WHERE h.lineage_version IS NOT 2 OR h.state='active' AND
           (h.projection_revision IS NULL OR h.originals IS NULL OR
            NOT EXISTS(SELECT 1 FROM external_binding b WHERE b.revision=h.projection_revision) OR
            EXISTS(SELECT 1 FROM json_each(h.originals) j WHERE
              NOT EXISTS(SELECT 1 FROM external_binding b WHERE b.revision=json_extract(j.value,'$.revision')))))",
        [], |r|r.get(0)).map_err(|_|anyhow::anyhow!("invalid host capture schema"))?;
    ensure!(!incomplete, "invalid host capture schema");
    Ok(())
}
pub(super) fn valid_binding(b: &ExternalBinding) -> bool {
    identifier(&b.authority, 64)
        && b.authority.is_ascii()
        && digest(&b.locator)
        && digest(&b.revision)
}
fn identifier(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.trim() == s && !s.chars().any(char::is_control)
}
fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn hash<T: Serialize>(value: &T) -> Result<String> {
    Ok(Sha256::digest(serde_json::to_vec(value)?)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

impl Memory {
    #[cfg(test)]
    pub(crate) fn require_host_capture_version(&self, rich: bool) -> Result<()> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(
            if rich {
                matches!(version, 8..=11)
            } else {
                matches!(version, 6 | 7)
            },
            "host capture producer does not match store version"
        );
        Ok(())
    }
    #[cfg(test)]
    pub fn create_host_capture(path: &Path, domain: &str) -> Result<Self> {
        Self::create_schema(path, domain, "CREATE TABLE external_binding(revision TEXT PRIMARY KEY REFERENCES revision(id),authority TEXT NOT NULL,locator TEXT NOT NULL,binding_revision TEXT NOT NULL);
          CREATE TABLE host_capture_receipt(identity_hash TEXT PRIMARY KEY,payload_hash TEXT,receipt_id TEXT,projection_object TEXT,projection_revision TEXT,originals TEXT,state TEXT NOT NULL CHECK(state IN ('active','forgotten')),lineage_version INTEGER NOT NULL CHECK(lineage_version=2));
          PRAGMA user_version=6;")
    }
    pub fn with_source_guard(mut self, guard: Arc<dyn ExternalSourceGuard>) -> Self {
        self.source_guard = Some(guard);
        self
    }
    /// Inspect an exact receipt using current store identity and source authority.
    /// Resolve an already retained ordinary seal; this never admits or retries it.
    pub(crate) fn retained_ordinary_capture(
        &self,
        input: &HostCapture,
        access: &Access,
    ) -> Result<CaptureReceipt> {
        self.check_access(access)?;
        validate_ordinary(input)?;
        let tx = self.conn.unchecked_transaction()?;
        let (id, object, revision, originals): (String, String, String, String) = tx.query_row(
            "SELECT receipt_id,projection_object,projection_revision,originals FROM host_capture_receipt WHERE identity_hash=?1 AND payload_hash=?2 AND state='active'",
            params![hash(&input.identity)?, hash(input)?],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
        ).optional()?.context("ordinary capture has not been retained")?;
        let receipt = CaptureReceipt {
            id,
            projection: RevisionRef { object, revision },
            originals: serde_json::from_str(&originals)?,
        };
        let Some(Record::Evidence(projection)) = lookup(&tx, &receipt.projection)? else {
            anyhow::bail!("ordinary projection unavailable")
        };
        let canonical = projection_input_for_receipt(&tx, &projection, Some(&receipt))?;
        ensure!(
            hash(&canonical)? == hash(input)?,
            "ordinary seal differs from retained capture"
        );
        let checks = SourceChecks::new(self.source_guard.as_deref());
        for reference in receipt
            .originals
            .iter()
            .chain(std::iter::once(&receipt.projection))
        {
            current(&tx, reference)?;
            ensure!(
                fresh(&tx, reference, i64::MAX)?
                    && authorized_with_guard(&tx, reference, access, Some(&checks))?,
                "ordinary learning source unavailable"
            );
        }
        tx.commit()?;
        Ok(receipt)
    }

    #[cfg(test)]
    pub fn capture_semantic_assessment(
        &self,
        receipt: &CaptureReceipt,
        access: &Access,
    ) -> Result<SemanticAssessment> {
        self.check_access(access)?;
        let live = self.reopen_read_only()?;
        let tx = live.conn.unchecked_transaction()?;
        let Some(Record::Evidence(projection)) = lookup(&tx, &receipt.projection)? else {
            anyhow::bail!("host projection missing")
        };
        let input = projection_input_for_receipt(&tx, &projection, Some(receipt))?;
        let bound: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM external_binding WHERE revision=?1 AND authority=?2 AND locator=?3 AND binding_revision=?4)",
            params![
                receipt.projection.revision,
                input.binding.authority,
                input.binding.locator,
                input.binding.revision,
            ],
            |r| r.get(0),
        )?;
        ensure!(
            bound
                && fresh(&tx, &receipt.projection, i64::MAX)?
                && authorized_with_guard(
                    &tx,
                    &receipt.projection,
                    access,
                    live.source_guard.as_deref()
                )?,
            "host source unavailable"
        );
        tx.commit()?;
        Ok(if claims_ordinary_protocol(&input.identity) {
            SemanticAssessment::NotEvaluated
        } else {
            SemanticAssessment::ArtifactCheck(input.artifact)
        })
    }

    pub(crate) fn admit_ordinary_observation(
        &mut self,
        input: OrdinaryObservationCapture,
        access: &Access,
    ) -> Result<CaptureReceipt> {
        admit(self, input.into_host(), access, Admission::Ordinary)
    }

    #[cfg(test)]
    pub(crate) fn admit_host_capture(
        &mut self,
        input: HostCapture,
        access: &Access,
    ) -> Result<CaptureReceipt> {
        admit(self, input, access, Admission::Legacy)
    }
    #[cfg(test)]
    pub(crate) fn admit_host_capture_with_evidence(
        &mut self,
        input: HostCapture,
        access: &Access,
    ) -> Result<CaptureReceipt> {
        admit(self, input, access, Admission::Rich)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Admission {
    #[cfg(test)]
    Legacy,
    #[cfg(test)]
    Rich,
    Ordinary,
}

fn admit(
    db: &mut Memory,
    input: HostCapture,
    access: &Access,
    policy: Admission,
) -> Result<CaptureReceipt> {
    db.check_access(access)?;
    ensure!(
        input.identity.domain == access.domain,
        "invalid host capture domain"
    );
    let version: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(
        match policy {
            #[cfg(test)]
            Admission::Legacy => matches!(version, 6 | 7),
            #[cfg(test)]
            Admission::Rich => matches!(version, 8..=11),
            Admission::Ordinary => matches!(version, 8..=11),
        },
        "host capture producer does not match store version"
    );
    #[cfg(test)]
    if policy != Admission::Ordinary {
        ensure!(
            !claims_ordinary_protocol(&input.identity),
            "ordinary observation requires ordinary admission"
        );
        validate(&input, if matches!(version, 8..=11) { 64 } else { 32 }, 1)?;
        if policy == Admission::Rich {
            validate_rich(&input)?;
        } else {
            ensure!(
                input.originals.iter().all(|p| !matches!(
                    p.kind,
                    PassageKind::ActionInvocation | PassageKind::ArtifactObservation
                )),
                "rich evidence requires version 8"
            );
        }
    }
    let identity = hash(&input.identity)?;
    let payload = hash(&input)?;
    let guard = db.source_guard.as_deref();
    ensure!(
        guard.is_some_and(|g| g.check(&input.binding) == SourceStatus::Checked),
        "host source unavailable"
    );
    let tx = db
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut scopes = input.scopes.clone();
    ensure!(scopes.is_subset(&access.scopes), "host source unavailable");
    for original in &input.originals {
        let key = source_digest(&db.instance, &original.source)?;
        let suppressed: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM suppression WHERE digest=?1)",
            [&key],
            |r| r.get(0),
        )?;
        ensure!(!suppressed, "host source unavailable");
    }
    let mut consulted_objects = BTreeSet::new();
    for dependency in &input.consulted {
        current(&tx, dependency)?;
        ensure!(
            fresh(&tx, dependency, i64::MAX)?
                && authorized_with_guard(&tx, dependency, access, guard)?,
            "host source unavailable"
        );
        // Every closure member must be sealed bridge evidence or a canonical
        // provisional derivative. Legacy Evidence may contain raw host lines.
        // Concept status stays provisional; recapture does not promote it.
        for member in closure(&tx, dependency)? {
            let safe: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM external_binding WHERE revision=?1)",
                [&member.revision],
                |r| r.get(0),
            )?;
            ensure!(
                (safe && matches!(lookup(&tx, &member)?, Some(Record::Evidence(_))))
                    || (matches!(version, 7..=11)
                        && interpretation::canonical(&tx, &member)?
                        && matches!(lookup(&tx, &member)?, Some(Record::Interpretation(_))))
                    || (matches!(version, 7..=11) && concept::canonical_native(&tx, &member)?),
                "unsupported host dependency"
            );
            scopes.extend(required_scopes(&tx, &member.revision)?);
            consulted_objects.insert(member.object);
        }
    }
    let existing = tx.query_row("SELECT payload_hash,receipt_id,projection_object,projection_revision,originals,state FROM host_capture_receipt WHERE identity_hash=?1", [&identity], |r| Ok((r.get::<_,Option<String>>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,Option<String>>(4)?,r.get::<_,String>(5)?))).optional()?;
    if let Some((old, id, object, revision, originals, state)) = existing {
        ensure!(
            state == "active" && old.as_deref() == Some(&payload),
            "host capture conflict or unavailable"
        );
        let receipt = CaptureReceipt {
            id: id.ok_or_else(|| anyhow::anyhow!("host capture unavailable"))?,
            projection: RevisionRef {
                object: object.ok_or_else(|| anyhow::anyhow!("host capture unavailable"))?,
                revision: revision.ok_or_else(|| anyhow::anyhow!("host capture unavailable"))?,
            },
            originals: serde_json::from_str(
                &originals.ok_or_else(|| anyhow::anyhow!("host capture unavailable"))?,
            )?,
        };
        for reference in receipt
            .originals
            .iter()
            .chain(std::iter::once(&receipt.projection))
        {
            current(&tx, reference)?;
            ensure!(
                fresh(&tx, reference, i64::MAX)?
                    && authorized_with_guard(&tx, reference, access, guard)?,
                "host source unavailable"
            );
        }
        tx.commit()?;
        return Ok(receipt);
    }
    let mut originals = Vec::new();
    for passage in &input.originals {
        let key = source_digest(&db.instance, &passage.source)?;
        let old_object: Option<String> = tx
            .query_row(
                "SELECT object_id FROM source_item WHERE digest=?1",
                [&key],
                |r| r.get(0),
            )
            .optional()?;
        let old_reference = old_object
            .as_deref()
            .map(|object| head(&tx, object, i64::MAX))
            .transpose()?
            .flatten()
            .map(|(reference, _, _)| reference);
        let reference = capture_in(
            &tx,
            &db.instance,
            Capture {
                source: passage.source.clone(),
                text: passage.text.clone(),
                occurred_at: passage.occurred_at.clone(),
                scopes: scopes.clone(),
                transcript: None,
            },
        )?;
        // Every separately readable passage can repeat consulted evidence.
        // Seal the same conservative lineage onto originals in this transaction.
        // Reused revisions are immutable: a later prefix cannot add/drop edges.
        ensure!(
            !consulted_objects.contains(&reference.object),
            "unsupported host dependency cycle"
        );
        if old_reference.as_ref() == Some(&reference) {
            let pairs = |refs: &[RevisionRef]| {
                refs.iter()
                    .map(|r| (r.object.clone(), r.revision.clone()))
                    .collect::<BTreeSet<_>>()
            };
            ensure!(
                pairs(&dependencies(&tx, &reference.revision)?) == pairs(&input.consulted),
                "unsupported host source lineage change"
            );
        } else {
            for dependency in &input.consulted {
                tx.execute(
                    "INSERT OR IGNORE INTO dependency VALUES (?1,?2)",
                    params![reference.revision, dependency.revision],
                )?;
            }
        }
        bind(&tx, &reference, &input.binding)?;
        originals.push(reference);
    }
    let projection_source = SourceKey {
        connector: if matches!(version, 7..=11) {
            "host-capture-projection-v2"
        } else {
            "host-capture-projection-v1"
        }
        .into(),
        account: input.identity.account.clone(),
        id: identity.clone(),
    };
    let key = source_digest(&db.instance, &projection_source)?;
    let suppressed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM suppression WHERE digest=?1)",
        [&key],
        |r| r.get(0),
    )?;
    ensure!(!suppressed, "host source unavailable");
    let mut dependencies = originals.clone();
    dependencies.extend(input.consulted.iter().cloned());
    let projection = append(
        &tx,
        None,
        &Record::Evidence(Capture {
            source: projection_source,
            text: projection_text(&input, &originals, version)?,
            occurred_at: input.occurred_at.clone(),
            scopes: scopes.clone(),
            transcript: None,
        }),
        &scopes,
        &dependencies,
        "active",
    )?;
    tx.execute(
        "INSERT INTO source_item VALUES (?1,?2)",
        params![key, projection.object],
    )?;
    bind(&tx, &projection, &input.binding)?;
    let receipt = CaptureReceipt {
        id: uuid::Uuid::new_v4().to_string(),
        projection,
        originals,
    };
    tx.execute(
        "INSERT INTO host_capture_receipt VALUES (?1,?2,?3,?4,?5,?6,'active',2)",
        params![
            identity,
            payload,
            receipt.id,
            receipt.projection.object,
            receipt.projection.revision,
            serde_json::to_string(&receipt.originals)?
        ],
    )?;
    ensure!(
        authorized_with_guard(&tx, &receipt.projection, access, guard)?,
        "host source unavailable"
    );
    tx.commit()?;
    Ok(receipt)
}
fn bind(conn: &Connection, reference: &RevisionRef, binding: &ExternalBinding) -> Result<()> {
    // An unchanged original keeps its first immutable historical binding. A
    // later-prefix projection adds its own binding and must pass both checks;
    // replacing the original binding could silently weaken older receipts.
    conn.execute(
        "INSERT OR IGNORE INTO external_binding VALUES (?1,?2,?3,?4)",
        params![
            reference.revision,
            binding.authority,
            binding.locator,
            binding.revision
        ],
    )?;
    Ok(())
}
pub(super) fn validate(
    input: &HostCapture,
    max_consulted: usize,
    min_receipts: usize,
) -> Result<()> {
    let i = &input.identity;
    super::ordinary_observation::validate_context(
        i,
        input.criterion.as_ref(),
        input.chat_context.as_ref(),
    )?;
    ensure!(
        [
            &i.domain,
            &i.account,
            &i.session_id,
            &i.check_version,
            &i.evaluator_version
        ]
        .iter()
        .all(|s| identifier(s, 256))
            && [&i.prefix_digest, &i.check_id].iter().all(|s| digest(s))
            && valid_binding(&input.binding),
        "invalid host capture identifiers"
    );
    ensure!(
        (1..=MAX_ORIGINALS).contains(&input.originals.len())
            && (min_receipts..=MAX_RECEIPTS).contains(&input.receipts.len())
            && input.consulted.len() <= max_consulted,
        "invalid host capture bounds"
    );
    if let Some(criterion) = &input.criterion {
        ensure!(
            identifier(&criterion.goal, 256)
                && digest(&criterion.criterion_revision)
                && digest(&criterion.confirmation_digest)
                && [&criterion.goal_text, &criterion.criterion_text]
                    .iter()
                    .all(|s| !s.trim().is_empty() && s.len() <= 2048),
            "invalid host criterion"
        );
    }
    if let Some(context) = &input.chat_context {
        context.validate_originals(&input.originals)?;
    }
    let mut sources = BTreeSet::new();
    for p in &input.originals {
        ensure!(
            p.source.account == i.account
                && [&p.source.connector, &p.source.account, &p.source.id]
                    .iter()
                    .all(|s| identifier(s, 256))
                && p.line > 0
                && p.pointer.starts_with('/')
                && p.pointer.len() <= 256
                && !p.text.is_empty()
                && p.text.len()
                    <= if p.kind == PassageKind::ArtifactObservation {
                        16_384
                    } else {
                        MAX_PASSAGE_BYTES
                    }
                && p.source_bytes
                    .is_none_or(|whole| whole > p.text.len() as u64),
            "invalid host passage"
        );
        ensure!(
            sources.insert(serde_json::to_string(&p.source)?),
            "duplicate host source"
        );
        if let Some(t) = &p.occurred_at {
            normalize_time(t).map_err(|_| anyhow::anyhow!("invalid host time"))?;
        }
    }
    for r in &input.receipts {
        ensure!(
            identifier(&r.call_id, 256) && identifier(&r.tool_name, 256),
            "invalid host receipt"
        );
    }
    for r in &input.consulted {
        ensure!(
            identifier(&r.object, 256) && identifier(&r.revision, 256),
            "invalid host dependency"
        );
    }
    ensure!(
        input
            .artifact
            .artifact_digest
            .as_ref()
            .is_none_or(|s| digest(s)),
        "invalid artifact digest"
    );
    if let Some(t) = &input.occurred_at {
        normalize_time(t).map_err(|_| anyhow::anyhow!("invalid host time"))?;
    }
    validate_scopes(&input.scopes)?;
    ensure!(
        serde_json::to_vec(input)?.len() <= MAX_CAPTURE_BYTES,
        "oversized host projection"
    );
    Ok(())
}

pub(super) fn validate_action(passage: &OriginalPassage) -> Result<ActionInvocation> {
    let value: super::UniqueValue = serde_json::from_str(&passage.text)?;
    let action: ActionInvocation = serde_json::from_value(value.0)?;
    ensure!(
        passage.source.connector == "host-action-invocation-v1"
            && passage.pointer.ends_with("/input")
            && digest(&action.input_digest),
        "invalid action evidence"
    );
    let bytes = serde_json::to_vec(&action.input)?;
    match action.input_status {
        InputStatus::Complete => ensure!(
            bytes.len() <= 1024 && hash(&action.input)? == action.input_digest,
            "invalid complete action input"
        ),
        InputStatus::Oversized => {
            ensure!(action.input.is_null(), "invalid omitted action input")
        }
    }
    Ok(action)
}

#[cfg(test)]
fn validate_rich(input: &HostCapture) -> Result<()> {
    ensure!(
        input.identity.check_version == EVIDENCE_CHECK_VERSION,
        "invalid rich check version"
    );
    let mut actions = BTreeSet::new();
    let mut artifacts = 0;
    for passage in &input.originals {
        match passage.kind {
            PassageKind::ActionInvocation => {
                let action = validate_action(passage)?;
                ensure!(
                    actions.insert(action.call_id.clone())
                        && input.receipts.iter().any(|r| {
                            r.call_id == action.call_id && r.tool_name == action.tool_name
                        }),
                    "invalid action evidence"
                );
            }
            PassageKind::ArtifactObservation => {
                artifacts += 1;
                let value: super::UniqueValue = serde_json::from_str(&passage.text)?;
                let artifact: ArtifactObservation = serde_json::from_value(value.0)?;
                ensure!(
                    passage.source.connector == "host-artifact-observation-v1"
                        && passage.pointer == "/artifact_observation"
                        && artifact.artifact_digest == input.artifact.artifact_digest
                        && artifact.verdict == input.artifact.verdict,
                    "invalid artifact evidence"
                );
                if artifact.content_status == ContentStatus::Complete {
                    let text = artifact
                        .artifact_text
                        .as_deref()
                        .context("missing complete artifact")?;
                    let actual = Sha256::digest(text.as_bytes())
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>();
                    ensure!(
                        text.len() <= 2048
                            && artifact.artifact_digest.as_deref() == Some(actual.as_str()),
                        "invalid complete artifact"
                    );
                } else {
                    ensure!(
                        artifact.artifact_text.is_none(),
                        "noncomplete artifact has text"
                    );
                    match artifact.content_status {
                        ContentStatus::Missing | ContentStatus::Unavailable => ensure!(
                            artifact.artifact_digest.is_none()
                                && artifact.verdict == CheckVerdict::Unavailable,
                            "invalid unavailable artifact"
                        ),
                        ContentStatus::Refused => ensure!(
                            artifact.artifact_digest.is_none()
                                && artifact.verdict == CheckVerdict::Refused,
                            "invalid refused artifact"
                        ),
                        ContentStatus::NonUtf8 => ensure!(
                            artifact.artifact_digest.is_some()
                                && artifact.verdict == CheckVerdict::Failed,
                            "invalid non-UTF8 artifact"
                        ),
                        ContentStatus::Oversized => ensure!(
                            if artifact.artifact_digest.is_some() {
                                matches!(
                                    artifact.verdict,
                                    CheckVerdict::Passed | CheckVerdict::Failed
                                )
                            } else {
                                artifact.verdict == CheckVerdict::Refused
                            },
                            "invalid oversized artifact"
                        ),
                        ContentStatus::Complete => unreachable!(),
                    }
                }
            }
            _ => {}
        }
    }
    ensure!(
        artifacts == 1 && actions.len() == input.receipts.len(),
        "incomplete rich evidence"
    );
    Ok(())
}

/// Receipt siblings share the same suppression boundary, whichever member the
/// caller forgets. The fixed-point walk also purges dependent captures.
pub(super) fn extend_forgotten(conn: &Connection) -> Result<usize> {
    if !has_bindings(conn)? {
        return Ok(0);
    }
    Ok(conn.execute("INSERT OR IGNORE INTO doomed SELECT r.object_id FROM host_capture_receipt h JOIN revision r ON r.id=h.projection_revision OR r.id IN (SELECT json_extract(value,'$.revision') FROM json_each(h.originals)) WHERE h.state='active' AND (h.projection_object IN (SELECT id FROM doomed) OR EXISTS(SELECT 1 FROM json_each(h.originals) WHERE json_extract(value,'$.object') IN (SELECT id FROM doomed)))",[])? )
}
pub(super) fn invalidate_forgotten(conn: &Connection) -> Result<()> {
    if !has_bindings(conn)? {
        return Ok(());
    }
    conn.execute("INSERT OR IGNORE INTO suppression SELECT digest FROM source_item WHERE object_id IN (SELECT id FROM doomed)",[])?;
    conn.execute("UPDATE host_capture_receipt SET state='forgotten',payload_hash=NULL,receipt_id=NULL,projection_object=NULL,projection_revision=NULL,originals=NULL WHERE projection_object IN (SELECT id FROM doomed)",[])?;
    conn.execute("DELETE FROM external_binding WHERE revision IN (SELECT id FROM revision WHERE object_id IN (SELECT id FROM doomed))",[])?;
    Ok(())
}
