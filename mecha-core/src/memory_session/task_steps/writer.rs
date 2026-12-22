//! Observe ordinary writes in list order. Only the native result batch knows
//! the final echo (dispatch budget) and the verdicts of subsequent checks.
use super::*;
use crate::{
    memory::{plan::*, TaskOperationConflict},
    memory_session::chat::{Lease, LeaseBusy},
    planning::Feedback,
    session::Session,
    tool::{
        todo::{PlanKey, TodoTool},
        ToolCtx,
    },
    workflow::WorkflowStore,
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
    #[error("the store was busy")]
    StoreBusy,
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
    #[error("the transcript changed during the run")]
    TranscriptChanged,
    #[error("the step update was invalid")]
    Invalid,
    #[error("step feedback is off for this run")]
    FeedbackOff,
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
        } else if store_busy(&e) {
            Self::StoreBusy
        } else {
            Self::Unavailable
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StepRestart {
    #[error("an interrupted write could not be verified")]
    Unverified,
    #[error("the previous list was forgotten")]
    Forgotten,
    #[error("the stored history reached the store's limit")]
    HistoryLimit,
}

/// A restart and a later write failure can both need reporting.
pub struct StepReport {
    pub restart: Option<StepRestart>,
    pub result: Result<usize, StepFailure>,
}

fn validation_failure(error: anyhow::Error) -> StepFailure {
    if error.is::<PlanSizeLimit>() {
        StepFailure::Oversize
    } else {
        StepFailure::Invalid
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
    pub(crate) fn feedback_off(&self, ctx: &ToolCtx) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending
            .failure
            .get_or_insert(if PlanKey::of(ctx) == self.key {
                StepFailure::FeedbackOff
            } else {
                StepFailure::WrongList
            });
    }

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
        if PlanKey::of(ctx) != self.key {
            pending.failure = Some(StepFailure::WrongList);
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
        if input.len() > 65536 {
            pending.failure = Some(StepFailure::Oversize);
            return;
        }
        if let Err(error) = snapshot.validate() {
            pending.failure = Some(validation_failure(error));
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

struct BoardRun {
    memory: SessionMemory,
    id: String,
    turn: String,
    workflows: WorkflowStore,
    #[cfg(test)]
    interrupt: Option<&'static str>,
}

impl BoardRun {
    // The workflow and SQLite cannot commit together. Keep a checked link
    // to N until N+1 exists. After erasure the tombstone for N is the
    // durable instruction to retry N+1, including after a failed VACUUM.
    fn advance(
        &self,
        db: &mut Memory,
        old: &StepsLink,
        retire: Option<(&TaskSession, &TaskRef)>,
        after_forget: impl FnOnce(),
    ) -> Result<(u64, TaskSession, TaskRef), StepFailure> {
        let generation = old
            .generation
            .checked_add(1)
            .ok_or(StepFailure::Generation)?;
        let next = steps_key(&self.id, generation).map_err(|_| StepFailure::Generation)?;
        if let Some((session, task)) = retire {
            // The first write may have committed before its cache update.
            // Establish the recovery link before doing anything irreversible.
            cache(
                &self.workflows,
                &self.id,
                &self.turn,
                Some(old),
                old.clone(),
            )?;
            db.task_forget(session, task)?;
            after_forget();
            #[cfg(test)]
            if self.interrupt == Some("forget") {
                return Err(StepFailure::Unavailable);
            }
        }
        let (session, task) = steps_task(&self.memory, db, &next, None)?;
        #[cfg(test)]
        if self.interrupt == Some("create") {
            return Err(StepFailure::Unavailable);
        }
        cache(
            &self.workflows,
            &self.id,
            &self.turn,
            Some(old),
            steps_link(&task, generation),
        )?;
        #[cfg(test)]
        if self.interrupt == Some("publish") {
            return Err(StepFailure::Unavailable);
        }
        Ok((generation, session, task))
    }
}

/// A per-run owner. Dropping it disconnects the weak sink on the registered
/// tool, even when a host returns early.
pub struct TaskSteps {
    sink: Arc<StepSink>,
    board: BoardRun,
    lease: Lease,
    native_lease: Lease,
    source: audit::Source,
    link: Option<StepsLink>,
    target: Option<(TaskSession, TaskRef)>,
}

struct BoundList<'a> {
    board: &'a BoardRun,
    session: TaskSession,
    task: TaskRef,
    permit: PlanTurnPermit,
    head: Option<PlanView>,
    generation: u64,
    restart: &'a mut Option<StepRestart>,
}

impl SessionMemory {
    pub fn bind_task_steps(
        &self,
        native: &Session,
        id: &str,
        run: &str,
        tool: &TodoTool,
        ctx: &ToolCtx,
        workflows: &WorkflowStore,
    ) -> Result<Option<TaskSteps>, StepFailure> {
        // Skip old stores silently. Even the encrypted schema probe can
        // meet a lock, so leave an undecided probe to the worker too.
        let probe = self
            .memory_with_wait(false)
            .and_then(|db| Ok((db.session_schema_version()?, db)));
        let db = match probe {
            Ok((version, _)) if version < 10 => return Ok(None),
            Ok((_, db)) => Some(db),
            Err(e) if store_busy(&e) => None,
            Err(e) => return Err(e.into()),
        };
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
        let board = BoardRun {
            memory: self.clone(),
            id: id.into(),
            turn,
            workflows: workflows.clone(),
            #[cfg(test)]
            interrupt: None,
        };
        // The create receipt is idempotent. On contention retry this exact
        // key and link, with both leases and the native range held throughout.
        let generation = link.as_ref().map_or(1, |l| l.generation);
        let key = steps_key(id, generation).map_err(|_| StepFailure::Generation)?;
        let target = match db {
            Some(mut db) => match steps_task(self, &mut db, &key, link.as_ref()) {
                Ok(target) => Some(target),
                Err(e) if store_busy(&e) || e.is::<ForgottenLink>() => None,
                Err(e) => return Err(e.into()),
            },
            None => None,
        };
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
            board,
            lease,
            native_lease,
            source,
            link,
            target,
        }))
    }
}

impl TaskSteps {
    #[cfg(test)]
    pub(super) fn interrupt_retirement(&mut self, step: &'static str) {
        self.board.interrupt = Some(step);
    }

    /// Called after the native append, independently of observation sealing.
    pub fn finish(mut self) -> Result<std::thread::JoinHandle<StepReport>, StepFailure> {
        // Take the endpoint while the host still owns the native writer
        // marker. Neither a slow sync nor a store error holds back its answer.
        self.source.close_range()?;
        std::thread::Builder::new()
            .name("task-steps".into())
            .spawn(move || {
                let mut restart = None;
                let result = self.flush(&mut restart);
                StepReport { restart, result }
            })
            .map_err(|_| StepFailure::Unavailable)
    }

    fn flush(&mut self, restart: &mut Option<StepRestart>) -> Result<usize, StepFailure> {
        self.lease.validate()?;
        self.native_lease.validate()?;
        let board = &self.board;
        let mut db = board.memory.memory()?;
        if db.session_schema_version()? < 10 {
            return if self.target.is_none() {
                Ok(0)
            } else {
                Err(StepFailure::Disabled)
            };
        }
        let (sid, run) = parse_writer_turn(&board.turn).ok_or(StepFailure::Generation)?;
        let workflow = board
            .workflows
            .get(&board.id)
            .map_err(|_| StepFailure::Workflow)?;
        if workflow.session_id.as_deref() != Some(sid)
            || workflow.run_id.as_deref() != Some(run)
            || workflow.memory_steps != self.link
        {
            return Err(StepFailure::Workflow);
        }
        let link = self.link.as_ref();
        let mut generation = link.map_or(1, |l| l.generation);
        let (mut session, mut task) = if let Some(target) = self.target.take() {
            target
        } else {
            let key = steps_key(&board.id, generation).map_err(|_| StepFailure::Generation)?;
            match steps_task(&board.memory, &mut db, &key, link) {
                Ok(target) => target,
                Err(e) if e.is::<ForgottenLink>() => {
                    let old = link.ok_or(StepFailure::Generation)?;
                    let (next, session, task) = board.advance(&mut db, old, None, || {})?;
                    generation = next;
                    *restart = Some(StepRestart::Forgotten);
                    (session, task)
                }
                Err(e) => return Err(e.into()),
            }
        };
        // Recovery and retirement may need a database wait of their own.
        // Do them only here, before spending any of this run's snapshots.
        let pending = db.plan_pending(&session, &task)?;
        if let Some(first) = pending.first() {
            let prior = first.value.request.occurrence.turn_id.clone();
            if prior == board.turn
                || pending.iter().any(|entry| {
                    let r = &entry.value.request;
                    !board_request(r) || r.occurrence.turn_id != prior || entry.value.task != task
                })
            {
                return Err(StepFailure::Unverified);
            }
            match audit::reconcile(&board.memory, &mut db, &session, &task, &board.id, pending) {
                Ok(()) => {}
                Err(StepFailure::Unverified) => {
                    (generation, session, task) = board.advance(
                        &mut db,
                        &steps_link(&task, generation),
                        Some((&session, &task)),
                        || audit::discard_checkpoint(&board.memory, &prior),
                    )?;
                    *restart = Some(StepRestart::Unverified);
                }
                Err(reason) => return Err(reason),
            }
        }
        let head = db.plan_read(&session, &task)?;
        if head.as_ref().is_some_and(|h| !h.audited) {
            return Err(StepFailure::Busy);
        }
        let permit = PlanTurnPermit::from_host(
            &session,
            &task,
            &attachment_digest(&board.id, sid),
            &board.turn,
        )?;
        let pending = std::mem::take(
            &mut *self
                .sink
                .pending
                .lock()
                .map_err(|_| StepFailure::Unavailable)?,
        );
        if pending.writes.is_empty() {
            return pending.failure.map_or(Ok(0), Err);
        }
        BoundList {
            board,
            session,
            task,
            permit,
            head,
            generation,
            restart,
        }
        .write(&mut db, &mut self.source, pending)
    }
}

impl BoundList<'_> {
    fn write(
        &mut self,
        db: &mut Memory,
        source: &mut audit::Source,
        pending: Pending,
    ) -> Result<usize, StepFailure> {
        let (path, calls) = source.pin(&self.board.memory, &self.board.turn)?;
        let mut entries = Vec::new();
        let mut conflicts = 0;
        let written = (|| {
            for (index, write) in pending.writes.into_iter().enumerate() {
                let call = calls.get(index).ok_or(StepFailure::Unverified)?;
                let mut request = self.request(index as u32, write, call)?;
                if let Some(head) = &self.head {
                    let mut combined = request.snapshot.clone();
                    let count = carry(&mut combined, &head.value.request.snapshot);
                    match combined.validate().map_err(validation_failure) {
                        Ok(()) => {
                            request.snapshot = combined;
                            conflicts += count;
                        }
                        Err(StepFailure::Oversize) => {
                            // The complete live request already validated. Only
                            // history pushed this copy over the bound. The pin
                            // covers the whole turn, including the new list.
                            self.restart_history(db, &mut entries)?;
                            conflicts = 0;
                        }
                        Err(reason) => return Err(reason),
                    }
                }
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
                    let link = steps_link(&self.task, self.generation);
                    cache(
                        &self.board.workflows,
                        &self.board.id,
                        &self.board.turn,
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
                &self.board.memory,
                db,
                &self.session,
                &self.task,
                &self.board.id,
                entries,
            )?;
        }
        written
    }

    fn restart_history(
        &mut self,
        db: &mut Memory,
        entries: &mut Vec<PlanView>,
    ) -> Result<(), StepFailure> {
        let old = steps_link(&self.task, self.generation);
        let (generation, session, task) = self.board.advance(
            db,
            &old,
            Some((&self.session, &self.task)),
            // Forget purged the old generation's pending rows too. Never
            // present them as evidence for the replacement.
            || entries.clear(),
        )?;
        *self.restart = Some(StepRestart::HistoryLimit);
        let (sid, _) = parse_writer_turn(&self.board.turn).ok_or(StepFailure::Generation)?;
        self.permit = PlanTurnPermit::from_host(
            &session,
            &task,
            &attachment_digest(&self.board.id, sid),
            &self.board.turn,
        )?;
        self.session = session;
        self.task = task;
        self.generation = generation;
        self.head = None;
        Ok(())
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
            return Err(StepFailure::Order);
        }
        let feedback = StoredPlanFeedback::from_host_text(call.feedback.clone())
            .map_err(validation_failure)?;
        crate::planning::board_feedback(feedback.text(), &write.call)
            .map_err(|_| StepFailure::Feedback)?;
        let request = PlanCommitRequest {
            occurrence: PlanOccurrence {
                turn_id: self.board.turn.clone(),
                ordinal,
            },
            snapshot: write.snapshot,
            goal_version: 0,
            goal_decision_digest: WRITER_DIGEST.into(),
            goal_version_digest: WRITER_DIGEST.into(),
            provider_call_id: write.call,
            input_json: write.input,
            result_text: call.result.clone(),
            feedback,
        };
        request.validate().map_err(validation_failure)?;
        Ok(request)
    }
}

// validate_transition requires absent declarations verbatim. An open
// check may change or be withdrawn while open, but completion freezes
// its last value. Only this stored copy changes, never the native echo.
fn carry(snapshot: &mut PlanSnapshot, prior: &PlanSnapshot) -> usize {
    let mut conflicts = 0;
    for (key, declaration) in &prior.declarations {
        let mut carried = declaration.clone();
        if let Some(item) = snapshot.items.iter_mut().find(|i| &i.content == key) {
            if !declaration.frozen && item.status != PlanItemStatus::Completed {
                continue;
            }
            if item.check.as_ref() != Some(&declaration.check) {
                conflicts += 1;
            }
            item.check = Some(declaration.check.clone());
            carried.frozen = true;
        }
        snapshot.declarations.insert(key.clone(), carried);
    }
    conflicts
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
