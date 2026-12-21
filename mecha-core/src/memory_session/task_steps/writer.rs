//! Observe ordinary writes in list order. Only the native result batch knows
//! the final echo (dispatch budget) and the verdicts of subsequent checks.
use super::*;
use crate::{
    memory::{plan::*, TaskSession},
    memory_session::chat::{Lease, LeaseBusy},
    planning::Feedback,
    session::Session,
    tool::{
        todo::{PlanKey, TodoTool},
        ToolCtx,
    },
    workflow::{StepsLink, WorkflowStore},
};
use std::sync::{Arc, Mutex};

/// SHA-256 of "mecha-board-steps-writer-v1". A board run has no goal
/// ingress. Both digest slots identify this writer at version zero, never
/// a chat goal decision or a version of a chat's goal.
const WRITER_DIGEST: &str = "3471fd6642b443bb9283121a168a4d5b312f7debff6f4020586e7d9425d8ab92";

pub(crate) fn board_request(r: &PlanCommitRequest) -> bool {
    r.goal_version == 0
        && r.goal_decision_digest == WRITER_DIGEST
        && r.goal_version_digest == WRITER_DIGEST
        && parse_writer_turn(&r.occurrence.turn_id).is_some()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StepFailure {
    #[error("the store is unavailable")]
    Unavailable,
    #[error("planning is not enabled in the store")]
    Disabled,
    #[error("an earlier write could not be verified")]
    Unverified,
    #[error("the list is larger than the store keeps")]
    Oversize,
    #[error("another writer holds this task's list")]
    Busy,
}

impl From<anyhow::Error> for StepFailure {
    fn from(e: anyhow::Error) -> Self {
        if e.is::<PlanConflict>() || e.is::<LeaseBusy>() {
            Self::Busy
        } else {
            Self::Unavailable
        }
    }
}

struct Write {
    call: String,
    input: String,
    snapshot: PlanSnapshot,
    decision: usize,
    steps: std::ops::Range<usize>,
}

#[derive(Default)]
struct Pending {
    writes: Vec<Write>,
    failure: Option<StepFailure>,
}

pub(crate) struct StepSink {
    key: PlanKey,
    pending: Mutex<Pending>,
}

impl StepSink {
    pub(crate) fn observe(
        &self,
        ctx: &ToolCtx,
        input: &serde_json::Value,
        batch: &Feedback,
        added: &Feedback,
        snapshot: impl FnOnce() -> PlanSnapshot,
    ) {
        if PlanKey::of(ctx) != self.key {
            return;
        }
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.failure.is_some() {
            return;
        }
        let Some(call) = &ctx.call_id else {
            pending.failure = Some(StepFailure::Unavailable);
            return;
        };
        if pending.writes.len() >= 256
            || call.len() > 256
            || input
                .get("items")
                .and_then(|v| v.as_array())
                .is_some_and(|v| v.len() > 32)
        {
            pending.failure = Some(StepFailure::Oversize);
            return;
        }
        let snapshot = snapshot();
        let input = input.to_string();
        if input.len() > 65536 || snapshot.validate().is_err() {
            pending.failure = Some(StepFailure::Oversize);
            return;
        }
        let start = batch.steps.len();
        pending.writes.push(Write {
            call: call.clone(),
            input,
            snapshot,
            decision: batch.decisions.len(),
            steps: start..start + added.steps.len(),
        });
    }
}

/// A per-run owner. Dropping it disconnects the weak sink on the registered
/// tool, even when a host returns early.
pub struct TaskSteps {
    sink: Arc<StepSink>,
    memory: SessionMemory,
    lease: Lease,
    native_lease: Lease,
    session: TaskSession,
    task: TaskRef,
    id: String,
    turn: String,
    permit: PlanTurnPermit,
    head: Option<PlanView>,
    source: audit::Source,
}

impl SessionMemory {
    pub fn bind_task_steps(
        &self,
        native: &Session,
        id: &str,
        run: &str,
        tool: &TodoTool,
        ctx: &ToolCtx,
    ) -> Result<Option<TaskSteps>, StepFailure> {
        let mut db = self.memory_with_wait(false)?;
        if db.session_schema_version()? < 10 {
            return Ok(None);
        }
        let sid = &native.meta.id;
        let turn = writer_turn(sid, run)?;
        let key = steps_key(id)?;
        self.validate_session_grants(native, &ctx.grants.all())?;
        authority::exclude_path(&native.path, self.execution_workspace()?)?;
        let lease = Lease::acquire(&self.authority, &key)?;
        // Exclude forget_session until the last pending row is durable.
        let native_lease = Lease::acquire(&self.authority, sid)?;
        let task = steps_task(self, &self.request.account, id)?;
        let session = db.task_session(&self.request.account, &key, self.access())?;
        let pending = db.plan_pending(&session, &task)?;
        if !pending.is_empty() {
            audit::reconcile(self, &mut db, &session, &task, id, pending)?;
        }
        let head = db.plan_read(&session, &task)?;
        if head.as_ref().is_some_and(|h| !h.audited) {
            return Err(StepFailure::Busy);
        }
        let permit =
            PlanTurnPermit::from_host(&session, &task, &attachment_digest(id, sid), &turn)?;
        let source = audit::Source::start(native)?;
        let sink = Arc::new(StepSink {
            key: PlanKey::of(ctx),
            pending: Mutex::default(),
        });
        let mut slot = tool
            .step_sink
            .lock()
            .map_err(|_| StepFailure::Unavailable)?;
        if slot.as_ref().and_then(std::sync::Weak::upgrade).is_some() {
            return Err(StepFailure::Busy);
        }
        *slot = Some(Arc::downgrade(&sink));
        Ok(Some(TaskSteps {
            sink,
            memory: self.clone(),
            lease,
            native_lease,
            session,
            task,
            id: id.into(),
            turn,
            permit,
            head,
            source,
        }))
    }
}

impl TaskSteps {
    /// Called after the native append, independently of observation sealing.
    /// A later refusal must still reconcile the successful prefix.
    pub fn finish(
        mut self,
        workflows: &WorkflowStore,
    ) -> Result<std::thread::JoinHandle<Result<(), StepFailure>>, StepFailure> {
        // Take the endpoint while the host still owns the native writer
        // marker. Neither a slow sync nor a store error holds back its answer.
        self.source.close_range()?;
        let workflows = workflows.clone();
        std::thread::Builder::new()
            .name("task-steps".into())
            .spawn(move || self.flush(&workflows))
            .map_err(|_| StepFailure::Unavailable)
    }

    fn flush(mut self, workflows: &WorkflowStore) -> Result<(), StepFailure> {
        let pending = std::mem::take(
            &mut *self
                .sink
                .pending
                .lock()
                .map_err(|_| StepFailure::Unavailable)?,
        );
        if pending.writes.is_empty() {
            return pending.failure.map_or(Ok(()), Err);
        }
        self.lease.validate()?;
        self.native_lease.validate()?;
        let mut db = self.memory.memory_with_wait(false)?;
        if db.session_schema_version()? < 10 {
            return Err(StepFailure::Disabled);
        }
        let (path, calls) = self.source.pin(&self.memory, &self.turn)?;
        let mut entries = Vec::new();
        let written = (|| {
            for (index, write) in pending.writes.into_iter().enumerate() {
                let call = calls.get(index).ok_or(StepFailure::Unverified)?;
                let request = self.request(index as u32, write, call)?;
                let result = db.plan_commit(
                    &self.session,
                    &self.permit,
                    &self.task,
                    self.head.as_ref().map(|v| &v.reference),
                    request,
                )?;
                self.head = Some(result.view.clone());
                entries.push(result.view);
                if index == 0 {
                    self.cache(workflows)?;
                }
            }
            pending.failure.map_or(Ok(()), Err)
        })();
        if entries.is_empty() {
            let _ = std::fs::remove_file(path);
        } else {
            audit::reconcile(
                &self.memory,
                &mut db,
                &self.session,
                &self.task,
                &self.id,
                entries,
            )?;
        }
        written
    }

    fn request(
        &self,
        ordinal: u32,
        write: Write,
        call: &audit::Call,
    ) -> Result<PlanCommitRequest, StepFailure> {
        if write.call != call.id
            || write.input != call.input
            || write.decision != call.decision
            || write.steps != call.steps
        {
            return Err(StepFailure::Unverified);
        }
        let mut snapshot = write.snapshot;
        // Only the stored copy inherits the chain. Never change a fresh
        // working list, substitute a command, or run a historical check.
        if let Some(head) = &self.head {
            for (key, prior) in &head.value.request.snapshot.declarations {
                if let Some(item) = snapshot.items.iter().find(|i| &i.content == key) {
                    if prior.frozen {
                        if item.check.as_ref() != Some(&prior.check) {
                            return Err(StepFailure::Unverified);
                        }
                        snapshot.declarations.insert(key.clone(), prior.clone());
                    }
                } else {
                    snapshot.declarations.insert(key.clone(), prior.clone());
                }
            }
        }
        let feedback = StoredPlanFeedback::from_host_text(call.feedback.clone())
            .map_err(|_| StepFailure::Oversize)?;
        crate::planning::board_feedback(feedback.text(), &write.call)?;
        let request = PlanCommitRequest {
            occurrence: PlanOccurrence {
                turn_id: self.turn.clone(),
                ordinal,
            },
            snapshot,
            goal_version: 0,
            goal_decision_digest: WRITER_DIGEST.into(),
            goal_version_digest: WRITER_DIGEST.into(),
            provider_call_id: write.call,
            input_json: write.input,
            result_text: call.result.clone(),
            feedback,
        };
        request.validate().map_err(|_| StepFailure::Oversize)?;
        Ok(request)
    }

    fn cache(&self, workflows: &WorkflowStore) -> Result<()> {
        let reference = &self.task.reference;
        workflows.update(&self.id, |w| {
            ensure!(
                w.session_id.as_deref().zip(w.run_id.as_deref()) == parse_writer_turn(&self.turn),
                "workflow changed"
            );
            // The first Task is generation one. Reusing its create
            // receipt across runs never advances the cache generation.
            let generation = w.memory_steps.as_ref().map_or(1, |link| {
                link.generation
                    .saturating_add(u64::from(link.object != reference.object))
            });
            w.memory_steps = Some(StepsLink {
                object: reference.object.clone(),
                revision: reference.revision.clone(),
                generation,
            });
            Ok(())
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::Tool;
    use serde_json::json;

    #[tokio::test]
    async fn occurrence_limit_never_refuses_or_truncates_the_working_list() -> Result<()> {
        let tool = TodoTool::new();
        let mut ctx = ToolCtx {
            plan_feedback: Some(Arc::default()),
            ..Default::default()
        };
        let key = PlanKey::of(&ctx);
        let sink = Arc::new(StepSink {
            key: key.clone(),
            pending: Mutex::default(),
        });
        *tool.step_sink.lock().unwrap() = Some(Arc::downgrade(&sink));
        for i in 0..258 {
            ctx.call_id = Some(format!("lamp-{i}"));
            let value = json!({"items":[{"content":format!("Crate {i}"),"status":"pending"}]});
            assert!(!tool.call(value, &ctx).await?.is_error);
        }
        assert_eq!(tool.items_in(&key)[0].content, "Crate 257");
        let pending = sink.pending.lock().unwrap();
        assert_eq!(pending.writes.len(), 256);
        assert_eq!(pending.writes[255].call, "lamp-255");
        assert_eq!(pending.failure, Some(StepFailure::Oversize));
        Ok(())
    }
}
