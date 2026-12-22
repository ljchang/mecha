//! Ordinary task transcripts carry no chat receipts. Pin the exact host
//! append before committing, so a later resume cannot supply missing evidence.
use super::*;
use crate::{
    memory::{
        plan::{PlanView, VerifiedPlanAudit},
        Memory, TaskSession,
    },
    memory_experience_bridge::open_nofollow,
    memory_session::{chat::task_audit::unique_result, recording},
    message::{Message, Role},
    planning::Feedback,
    session::{Record, Session},
};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::{io::Read, os::unix::fs::MetadataExt, path::PathBuf};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    path: PathBuf,
    device: u64,
    inode: u64,
    start: usize,
    end: usize,
    digest: String,
}

pub(super) fn checkpoint(memory: &SessionMemory, turn: &str) -> Result<PathBuf> {
    let (sid, _) = parse_writer_turn(turn).context("invalid steps writer")?;
    // Session-prefixed, so forget_session also removes an unfinished pin.
    Ok(memory.authority.root.join(format!(
        "{}.steps-{}",
        authority::digest(sid.as_bytes()),
        authority::digest(turn.as_bytes())
    )))
}

/// Remember only the generation, under the native lease. A handover or
/// restart loses the live queue but can still replay its transcript. The
/// session prefix puts this marker in forget_session's existing sweep.
pub(super) fn picked_generation(
    memory: &SessionMemory,
    sid: &str,
    task: &str,
    picked: Option<&StepsLink>,
) -> Result<Option<u64>> {
    let path = memory.authority.root.join(format!(
        "{}.steps-picked-{}",
        authority::digest(sid.as_bytes()),
        authority::digest(task.as_bytes()),
    ));
    if authority::claim_exists(&path)? {
        authority::private(&path, false)?;
        return Ok(Some(serde_json::from_slice(&authority::read(&path, 20)?)?));
    }
    if let Some(link) = picked {
        authority::write(&path, &serde_json::to_vec(&link.generation)?)?;
        return Ok(Some(link.generation));
    }
    Ok(None)
}

pub(super) fn discard_checkpoint(memory: &SessionMemory, turn: &str) {
    if let Ok(path) = checkpoint(memory, turn) {
        let _ = std::fs::remove_file(path);
    }
}

impl Source {
    pub(super) fn start(native: &Session) -> Result<Self> {
        let meta = open_nofollow(&native.path, false)?.metadata()?;
        ensure!(
            meta.len() <= authority::SOURCE_MAX as u64,
            StepFailure::TranscriptSize
        );
        let bytes = authority::read(&native.path, authority::SOURCE_MAX)?;
        ensure!(
            meta.nlink() == 1 && bytes.len() as u64 == meta.len() && bytes.ends_with(b"\n"),
            StepFailure::TranscriptChanged
        );
        Ok(Self {
            path: native.path.clone(),
            device: meta.dev(),
            inode: meta.ino(),
            start: bytes.len(),
            end: bytes.len(),
            digest: authority::digest(&bytes),
        })
    }

    pub(super) fn matches(&self, native: &Session) -> bool {
        self.path == native.path
            && open_nofollow(&native.path, false)
                .and_then(|file| file.metadata())
                .is_ok_and(|m| {
                    m.dev() == self.device
                        && m.ino() == self.inode
                        && m.nlink() == 1
                        && m.len() == self.start as u64
                })
    }

    pub(super) fn close_range(&mut self) -> Result<()> {
        let file = open_nofollow(&self.path, false)?;
        self.end = usize::try_from(file.metadata()?.len())?;
        ensure!(
            self.end <= authority::SOURCE_MAX,
            StepFailure::TranscriptSize
        );
        Ok(())
    }

    pub(super) fn pin(
        &mut self,
        memory: &SessionMemory,
        turn: &str,
    ) -> Result<(PathBuf, Vec<Call>)> {
        ensure!(self.end > self.start, StepFailure::Unverified);
        let bytes = self.read()?;
        ensure!(
            authority::digest(&bytes[..self.start]) == self.digest,
            StepFailure::TranscriptChanged
        );
        self.digest = authority::digest(&bytes);
        let path = checkpoint(memory, turn)?;
        let calls = self.calls(turn, &bytes).map_err(call_failure)?;
        authority::write(&path, &serde_json::to_vec(self)?)?;
        Ok((path, calls))
    }

    fn read(&self) -> Result<Vec<u8>> {
        ensure!(
            self.start < self.end && self.end <= authority::SOURCE_MAX,
            "invalid steps range"
        );
        let file = open_nofollow(&self.path, false)?;
        let meta = file.metadata()?;
        ensure!(
            meta.nlink() == 1 && meta.dev() == self.device && meta.ino() == self.inode,
            StepFailure::TranscriptChanged
        );
        file.sync_all()?;
        let mut bytes = Vec::with_capacity(self.end);
        file.take(self.end as u64).read_to_end(&mut bytes)?;
        ensure!(bytes.len() == self.end, StepFailure::TranscriptChanged);
        Ok(bytes)
    }

    fn calls(&self, turn: &str, bytes: &[u8]) -> Result<Vec<Call>> {
        let (sid, _) = parse_writer_turn(turn).context("invalid steps writer")?;
        ensure!(
            authority::digest(bytes) == self.digest,
            "steps source changed"
        );
        let prior = Session::parse(&self.path, std::str::from_utf8(&bytes[..self.start])?)?;
        ensure!(prior.meta.id == sid, "wrong steps session");
        let mut messages = Vec::new();
        let mut known = prior.convo.messages;
        for record in recording::records(&bytes[self.start..])? {
            match record {
                Record::Meta(_) | Record::Config(_) => anyhow::bail!("unexpected task boundary"),
                Record::Message(m) => messages.push(m),
                Record::Rewrite { messages: next } => {
                    let cut = rewrite_start(known.iter().chain(&messages), &next);
                    known = next[..cut].to_vec();
                    messages.extend_from_slice(&next[cut..]);
                }
                _ => {}
            }
        }
        native_calls(&messages)
    }
}

pub(in crate::memory_session) fn rewrite_start<'a>(
    history: impl Iterator<Item = &'a Message>,
    next: &[Message],
) -> usize {
    // record_run emits pre-compaction states first. A rewrite
    // repeats a retained suffix and can also contain new
    // batches. Never spend a repeated call a second time.
    let mut cursor = 0;
    let mut cut = 0;
    let previous: Vec<_> = history.filter(|m| m.role == Role::Assistant).collect();
    for (index, m) in next
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role == Role::Assistant)
    {
        let Some(pos) = previous[cursor..].iter().position(|old| *old == m) else {
            break;
        };
        cursor += pos + 1;
        cut = index + 1;
    }
    cut
}

pub(in crate::memory_session) struct Call {
    pub message: usize,
    pub id: String,
    pub input: String,
    pub result: String,
    pub feedback: String,
    pub steps: std::ops::Range<usize>,
    pub decision: usize,
}

pub(in crate::memory_session) fn native_calls(messages: &[Message]) -> Result<Vec<Call>> {
    let mut calls = Vec::new();
    for (i, message) in messages.iter().enumerate() {
        if message.role != Role::Assistant || message.harness {
            continue;
        }
        let uses = message.tool_uses();
        let mut decision = 0;
        let mut start = 0;
        for &(id, name, input) in &uses {
            if name != "todo" {
                continue;
            }
            ensure!(
                uses.iter().filter(|u| u.0 == id).count() == 1,
                "ambiguous todo id"
            );
            let result = messages
                .get(i + 1)
                .filter(|m| m.role == Role::User)
                .context("missing result")?;
            let (_, text, error) = unique_result(result, id)?;
            if error {
                continue;
            }
            ensure!(
                result.tool_provenance.get(id) == Some(&false),
                "unknown todo origin"
            );
            // The loop attaches the settled batch to the last harness
            // check's result, or the ordinary result when no checks ran.
            let feedback = messages[i + 1..]
                .iter()
                .take_while(|m| m.role != Role::Assistant || m.harness)
                .find_map(|m| m.planning.as_ref())
                .context(StepFailure::Feedback)?;
            let steps = feedback
                .steps
                .iter()
                .filter(|s| s.call_id.as_deref() == Some(id))
                .cloned()
                .collect::<Vec<_>>();
            let end = start + steps.len();
            ensure!(
                feedback.steps.get(start..end) == Some(steps.as_slice()),
                StepFailure::Order
            );
            let contribution = Feedback {
                steps,
                decisions: vec![feedback
                    .decisions
                    .get(decision)
                    .context(StepFailure::Feedback)?
                    .clone()],
            };
            calls.push(Call {
                message: i,
                id: id.into(),
                input: serde_json::to_string(input)?,
                result: text.clone(),
                feedback: serde_json::to_string(&contribution)?,
                steps: start..end,
                decision,
            });
            if calls.len() == 256 {
                return Ok(calls);
            }
            decision += 1;
            start = end;
        }
    }
    Ok(calls)
}

pub(super) fn reconcile(
    memory: &SessionMemory,
    db: &mut Memory,
    session: &TaskSession,
    task: &TaskRef,
    id: &str,
    entries: Vec<PlanView>,
) -> Result<(), StepFailure> {
    let verify = || -> Result<_> {
        let turn = &entries
            .first()
            .context("missing pending row")?
            .value
            .request
            .occurrence
            .turn_id;
        let (sid, _) = parse_writer_turn(turn).context("invalid steps writer")?;
        let path = checkpoint(memory, turn)?;
        authority::private(&path, false)?;
        let source: Source = serde_json::from_slice(&authority::read(&path, 16384)?)?;
        authority::exclude_path(&source.path, memory.execution_workspace()?)?;
        let calls = source.calls(turn, &source.read()?)?;
        for entry in &entries {
            let r = &entry.value.request;
            let call = calls
                .get(r.occurrence.ordinal as usize)
                .context("task call missing")?;
            ensure!(
                board_request(r)
                    && r.occurrence.turn_id == *turn
                    && entry.value.task == *task
                    && call.id == r.provider_call_id
                    && call.input == r.input_json
                    && call.result == r.result_text
                    && call.feedback == r.feedback.text(),
                "task evidence changed"
            );
        }
        Ok((path, turn.clone(), attachment_digest(id, sid)))
    };
    let (path, turn, digest) = verify().map_err(recovery_failure)?;
    let proof = VerifiedPlanAudit::from_host_verified(session, task, &digest, &turn, entries)?;
    db.plan_reconcile_audit(session, task, &proof)?;
    std::fs::remove_file(path).context("clear task audit checkpoint")?;
    Ok(())
}

/// Preserve specific diagnostics for a live turn. On recovery any failed
/// evidence check invalidates the pending list, except transient I/O.
/// Store operations stay outside these mappings and are always retryable.
pub(in crate::memory_session) fn call_failure(error: anyhow::Error) -> StepFailure {
    error
        .downcast::<StepFailure>()
        .unwrap_or_else(recovery_failure)
}

pub(in crate::memory_session) fn recovery_failure(error: anyhow::Error) -> StepFailure {
    match error.downcast_ref::<std::io::Error>().map(|e| e.kind()) {
        Some(std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData) | None => {
            StepFailure::Unverified
        }
        Some(_) => StepFailure::Unavailable,
    }
}
