//! Observe ordinary writes in list order. Only the native result batch knows
//! the final echo (dispatch budget) and the verdicts of subsequent checks.
use super::*;
use crate::{
    memory::{plan::*, TaskOperationConflict},
    memory_session::chat::{Lease, LeaseBusy},
    planning::{Feedback, GoalDecisionStamp},
    session::Session,
    tool::{
        todo::{PlanKey, TodoTool},
        ToolCtx,
    },
    workflow::WorkflowStore,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, thiserror::Error)]
pub enum StepFailure {
    #[error("the store is unavailable")]
    Unavailable,
    #[error("planning is not enabled in the store")]
    Disabled,
    #[error("the step list belongs to a different conversation")]
    WrongList,
    #[error("the workflow changed")]
    Workflow,
    #[error("the stored list could not be identified")]
    Generation,
    #[error("the transcript is too large")]
    TranscriptSize,
    #[error("the step feedback could not be verified")]
    Feedback,
    #[error("the step updates did not match the transcript order")]
    Order,
    #[error("the step write could not be verified")]
    Unverified,
    #[error("the list is larger than the store keeps")]
    Oversize,
    #[error("another writer holds this task's list")]
    Busy,
}

impl From<anyhow::Error> for StepFailure {
    fn from(e: anyhow::Error) -> Self {
        if let Some(reason) = e.downcast_ref::<Self>() {
            *reason
        } else if e.is::<TaskOperationConflict>() {
            // A forgotten create receipt must never lead us to guess the
            // next generation if the workflow was lost.
            Self::Generation
        } else if e.is::<PlanConflict>() || e.is::<LeaseBusy>() {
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
        let sink = Arc::new(StepSink {
            key: key.clone(),
            pending: Mutex::default(),
        });
        routes.insert(key, Arc::downgrade(&sink));
        Ok(Binding {
            routes: self.clone(),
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
            .remove(&self.sink.key);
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
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if PlanKey::of(ctx) != self.key {
            pending.failure.get_or_insert(StepFailure::WrongList);
            return;
        }
        if pending.failure.is_some() {
            return;
        }
        let Some(call) = &ctx.call_id else {
            pending.failure = Some(StepFailure::Unverified);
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
    workflows: WorkflowStore,
    generation: u64,
    restarted: bool,
}

impl SessionMemory {
    // Both background writers wait the ordinary bounded time, including
    // recovery on the web queue. Only board pre-run binding is zero-wait.
    pub(in crate::memory_session) fn steps_worker_db(&self) -> Result<Memory, StepFailure> {
        let db = self.memory()?;
        if db.session_schema_version()? < 10 {
            return Err(StepFailure::Disabled);
        }
        Ok(db)
    }

    pub fn bind_task_steps(
        &self,
        native: &Session,
        id: &str,
        run: &str,
        tool: &TodoTool,
        ctx: &ToolCtx,
        workflows: &WorkflowStore,
    ) -> Result<Option<TaskSteps>, StepFailure> {
        // Binding (including recovery of a previous run) delays the run's
        // first turn, so only this connection skips the SQLite busy wait.
        let mut db = self.memory_with_wait(false)?;
        if db.session_schema_version()? < 10 {
            return Ok(None);
        }
        let sid = &native.meta.id;
        let turn = writer_turn(sid, run)?;
        let key = steps_key(id, 1).map_err(|_| StepFailure::Generation)?;
        self.validate_session_grants(native, &ctx.grants.all())?;
        authority::exclude_path(&native.path, self.execution_workspace()?)?;
        let lease = Lease::acquire(&self.authority, &key)?;
        // Exclude forget_session until the last pending row is durable.
        let native_lease = Lease::acquire(&self.authority, sid)?;
        let source = audit::Source::start(native)?;
        // Keep one lease across every generation. The workflow supplies
        // a hint, never authority to open a Task under a different key.
        let workflow = workflows.get(id).map_err(|_| StepFailure::Workflow)?;
        if workflow.session_id.as_ref() != Some(sid) || workflow.run_id.as_deref() != Some(run) {
            return Err(StepFailure::Workflow);
        }
        let link = workflow.memory_steps;
        let mut generation = link.as_ref().map_or(1, |l| l.generation);
        let key = steps_key(id, generation).map_err(|_| StepFailure::Generation)?;
        let (mut session, mut task) = steps_task(self, &mut db, &key, link.as_ref())?;
        let pending = db.plan_pending(&session, &task)?;
        let mut restarted = false;
        if let Some(first) = pending.first() {
            let prior = first.value.request.occurrence.turn_id.clone();
            if prior == turn
                || pending.iter().any(|entry| {
                    let r = &entry.value.request;
                    !board_request(r) || r.occurrence.turn_id != prior || entry.value.task != task
                })
            {
                return Err(StepFailure::Unverified);
            }
            match audit::reconcile(self, &mut db, &session, &task, id, pending) {
                Ok(()) => {}
                Err(StepFailure::Unverified) => {
                    // Check bounds before erasure. Only a failed evidence
                    // check retires a list. SQL errors remain retryable.
                    generation = generation.checked_add(1).ok_or(StepFailure::Generation)?;
                    let next = steps_key(id, generation).map_err(|_| StepFailure::Generation)?;
                    db.task_forget(&session, &task)?;
                    audit::discard_checkpoint(self, &prior);
                    (session, task) = steps_task(self, &mut db, &next, None)?;
                    // Even a run with no todo must leave the next bind
                    // pointing at the replacement.
                    cache(
                        workflows,
                        id,
                        &turn,
                        link.as_ref(),
                        steps_link(&task, generation),
                    )?;
                    restarted = true;
                }
                Err(reason) => return Err(reason),
            }
        }
        let head = db.plan_read(&session, &task)?;
        if head.as_ref().is_some_and(|h| !h.audited) {
            return Err(StepFailure::Busy);
        }
        let permit =
            PlanTurnPermit::from_host(&session, &task, &attachment_digest(id, sid), &turn)?;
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
            workflows: workflows.clone(),
            generation,
            restarted,
        }))
    }
}

impl TaskSteps {
    pub fn restarted(&self) -> bool {
        self.restarted
    }

    /// Called after the native append, independently of observation sealing.
    /// A later refusal must still reconcile the successful prefix. The
    /// worker counts conflicting checks kept out of the stored snapshots.
    pub fn finish(
        mut self,
    ) -> Result<std::thread::JoinHandle<Result<usize, StepFailure>>, StepFailure> {
        // Take the endpoint while the host still owns the native writer
        // marker. Neither a slow sync nor a store error holds back its answer.
        self.source.close_range()?;
        std::thread::Builder::new()
            .name("task-steps".into())
            .spawn(move || self.flush())
            .map_err(|_| StepFailure::Unavailable)
    }

    fn flush(mut self) -> Result<usize, StepFailure> {
        let pending = self.sink.take()?;
        if pending.writes.is_empty() {
            return pending.failure.map_or(Ok(0), Err);
        }
        self.lease.validate()?;
        self.native_lease.validate()?;
        // The host joins this worker after presenting the answer. Let both
        // commits and reconciliation wait out a short-lived competing writer.
        let mut db = self.memory.steps_worker_db()?;
        let (path, calls) = self.source.pin(&self.memory, &self.turn)?;
        let mut entries = Vec::new();
        let mut conflicts = 0;
        let written = (|| {
            for (index, write) in pending.writes.into_iter().enumerate() {
                let call = calls.get(index).ok_or(StepFailure::Unverified)?;
                let (request, count) =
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
                conflicts += count;
                if index == 0 {
                    let link = steps_link(&self.task, self.generation);
                    cache(
                        &self.workflows,
                        &self.id,
                        &self.turn,
                        Some(&link),
                        link.clone(),
                    )?;
                }
            }
            pending.failure.map_or(Ok(conflicts), Err)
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
}

impl Write {
    pub(in crate::memory_session) fn request(
        self,
        turn: &str,
        ordinal: u32,
        head: Option<&PlanView>,
        call: &audit::Call,
        goal: Option<&GoalDecisionStamp>,
    ) -> Result<(PlanCommitRequest, usize), StepFailure> {
        if goal.is_some_and(|stamp| self.goal.as_ref() != Some(stamp)) {
            return Err(StepFailure::Unverified);
        }
        if self.call != call.id
            || self.input != call.input
            || self.decision != call.decision
            || self.steps != call.steps
        {
            return Err(StepFailure::Order);
        }
        let mut snapshot = self.snapshot;
        let mut conflicts = 0;
        // The transcript can outlive a stored list. Only present items can
        // introduce declarations, and only a stored completion can freeze
        // one. Restore the stored history (including absent items) below.
        snapshot.declarations.retain(|key, declaration| {
            let Some(item) = snapshot.items.iter().find(|i| &i.content == key) else {
                return false;
            };
            declaration.frozen = item.status == PlanItemStatus::Completed;
            true
        });
        // The store freezes the check for the life of the list. Keep the
        // item consistent with its declaration only in this copy. The
        // native input, result and feedback still say what actually ran.
        if let Some(head) = head {
            for (key, prior) in &head.value.request.snapshot.declarations {
                if let Some(item) = snapshot.items.iter_mut().find(|i| &i.content == key) {
                    if !prior.frozen {
                        continue;
                    }
                    if item.check.as_ref().is_some_and(|c| c != &prior.check) {
                        conflicts += 1;
                    }
                    item.check = Some(prior.check.clone());
                }
                snapshot.declarations.insert(key.clone(), prior.clone());
            }
        }
        let feedback = StoredPlanFeedback::from_host_text(call.feedback.clone())
            .map_err(|_| StepFailure::Oversize)?;
        crate::planning::board_feedback(feedback.text(), &self.call)
            .map_err(|_| StepFailure::Feedback)?;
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
        Ok((request, conflicts))
    }
}

fn steps_link(task: &TaskRef, generation: u64) -> StepsLink {
    StepsLink {
        object: task.reference.object.clone(),
        revision: task.reference.revision.clone(),
        generation,
    }
}

fn cache(
    workflows: &WorkflowStore,
    id: &str,
    turn: &str,
    expected: Option<&StepsLink>,
    link: StepsLink,
) -> Result<(), StepFailure> {
    workflows
        .update(id, |w| {
            ensure!(
                w.session_id.as_deref().zip(w.run_id.as_deref()) == parse_writer_turn(turn)
                    && (w.memory_steps.as_ref() == expected
                        || (link.generation == 1 && w.memory_steps.is_none())),
                StepFailure::Workflow
            );
            w.memory_steps = Some(link);
            Ok(())
        })
        .map_err(|_| StepFailure::Workflow)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::Tool;
    use serde_json::json;

    #[test]
    fn routed_sink_rechecks_the_key_it_was_bound_to() -> Result<()> {
        let tool = TodoTool::new();
        let ctx = ToolCtx {
            conversation: Some("right".into()),
            ..Default::default()
        };
        let key = PlanKey::Conversation("left".into());
        let binding = tool.step_sink.bind(key.clone())?;
        assert!(matches!(
            tool.step_sink.bind(key.clone()),
            Err(StepFailure::Busy)
        ));
        let sink = tool.step_sink.get(&key).unwrap();
        sink.observe(
            &ctx,
            &json!({}),
            &Feedback::default(),
            &Feedback::default(),
            || unreachable!(),
        );
        assert_eq!(binding.take()?.failure, Some(StepFailure::WrongList));
        drop(binding);
        assert!(tool.step_sink.get(&key).is_none());
        Ok(())
    }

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
