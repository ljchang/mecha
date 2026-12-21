//! Observe ordinary writes in list order. Only the native result batch knows
//! the final echo (dispatch budget) and the verdicts of subsequent checks.
use super::*;
use crate::{
    memory::{plan::*, TaskSession},
    memory_session::chat::{Lease, LeaseBusy},
    planning::{Feedback, GoalDecisionStamp},
    session::Session,
    tool::{
        todo::{PlanKey, TodoTool},
        ToolCtx,
    },
    workflow::{StepsLink, WorkflowStore},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};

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

pub(in crate::memory_session) struct Write {
    goal: Option<GoalDecisionStamp>,
    call: String,
    input: String,
    snapshot: PlanSnapshot,
    decision: usize,
    steps: std::ops::Range<usize>,
}

#[derive(Default)]
pub(in crate::memory_session) struct Pending {
    pub writes: Vec<Write>,
    pub failure: Option<StepFailure>,
}

/// The registry outlives a run. Dropping the binding removes its route even
/// on early return, without holding the routing lock while taking snapshots.
#[derive(Clone, Default)]
pub(crate) struct StepRoutes(Arc<Mutex<HashMap<PlanKey, Weak<StepSink>>>>);

pub(in crate::memory_session) struct Binding {
    routes: StepRoutes,
    key: PlanKey,
    sink: Arc<StepSink>,
}

impl StepRoutes {
    pub(crate) fn get(&self, key: &PlanKey) -> Option<Arc<StepSink>> {
        self.0.lock().ok()?.get(key)?.upgrade()
    }

    pub(in crate::memory_session) fn bind(&self, key: PlanKey) -> Result<Binding, StepFailure> {
        let mut routes = self.0.lock().map_err(|_| StepFailure::Unavailable)?;
        if routes.contains_key(&key) {
            return Err(StepFailure::Busy);
        }
        let sink = Arc::new(StepSink::default());
        routes.insert(key.clone(), Arc::downgrade(&sink));
        Ok(Binding {
            routes: self.clone(),
            key,
            sink,
        })
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        self.routes
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

impl Binding {
    pub(in crate::memory_session) fn take(&self) -> Result<Pending, StepFailure> {
        Ok(std::mem::take(
            &mut *self
                .sink
                .pending
                .lock()
                .map_err(|_| StepFailure::Unavailable)?,
        ))
    }
}

#[derive(Default)]
pub(crate) struct StepSink {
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
            goal: ctx.goal_decision.lock().ok().and_then(|g| g.clone()),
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
    sink: Binding,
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
        let sink = tool.step_sink.bind(PlanKey::of(ctx))?;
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
        let pending = self.sink.take()?;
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
                let request =
                    write.request(&self.turn, index as u32, self.head.as_ref(), call, None)?;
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

impl Write {
    pub(in crate::memory_session) fn request(
        self,
        turn: &str,
        ordinal: u32,
        head: Option<&PlanView>,
        call: &audit::Call,
        goal: Option<&GoalDecisionStamp>,
    ) -> Result<PlanCommitRequest, StepFailure> {
        if goal.is_some_and(|stamp| self.goal.as_ref() != Some(stamp))
            || self.call != call.id
            || self.input != call.input
            || self.decision != call.decision
            || self.steps != call.steps
        {
            return Err(StepFailure::Unverified);
        }
        let mut snapshot = self.snapshot;
        // Only the stored copy inherits the chain. Never change a fresh
        // working list, substitute a command, or run a historical check.
        if let Some(head) = head {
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
        crate::planning::board_feedback(feedback.text(), &self.call)?;
        let request = PlanCommitRequest {
            occurrence: PlanOccurrence {
                turn_id: turn.into(),
                ordinal,
            },
            snapshot,
            goal_version: goal.map_or(0, |g| g.version),
            goal_decision_digest: goal
                .map_or_else(|| WRITER_DIGEST.into(), |g| g.decision_digest.clone()),
            goal_version_digest: goal
                .map_or_else(|| WRITER_DIGEST.into(), |g| g.version_digest.clone()),
            provider_call_id: self.call,
            input_json: self.input,
            result_text: call.result.clone(),
            feedback,
        };
        request.validate().map_err(|_| StepFailure::Oversize)?;
        Ok(request)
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
        let binding = tool.step_sink.bind(key.clone())?;
        for i in 0..258 {
            ctx.call_id = Some(format!("lamp-{i}"));
            let value = json!({"items":[{"content":format!("Crate {i}"),"status":"pending"}]});
            assert!(!tool.call(value, &ctx).await?.is_error);
        }
        assert_eq!(tool.items_in(&key)[0].content, "Crate 257");
        let pending = binding.take()?;
        assert_eq!(pending.writes.len(), 256);
        assert_eq!(pending.writes[255].call, "lamp-255");
        assert_eq!(pending.failure, Some(StepFailure::Oversize));
        Ok(())
    }
}
