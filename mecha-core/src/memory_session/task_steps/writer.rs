//! Observe ordinary writes in list order. Only the native result batch knows
//! the final echo (dispatch budget) and the verdicts of subsequent checks.
use super::*;
use crate::{
    agent::Conversation,
    memory::{plan::*, TaskOperationConflict},
    memory_session::chat::{Lease, LeaseBusy},
    planning::{Feedback, GoalDecisionStamp},
    session::{Record, Session, StepTaint},
    tool::{
        todo::{PlanKey, TodoTool},
        ToolCtx,
    },
    workflow::WorkflowStore,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock, Weak},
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
    #[error("the list this chat picked up was forgotten")]
    PickedUpForgotten,
    #[error("reading the stored steps timed out")]
    Timeout,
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
    #[error("the run was not fully recorded")]
    TranscriptIncomplete,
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

type Inherited = HashMap<String, String>;

fn inherited_checks(
    db: &Memory,
    session: &TaskSession,
    task: &TaskRef,
    sid: &str,
) -> Result<Inherited> {
    let mut checks = Inherited::new();
    for (content, (command, turn)) in db.plan_check_origins(session, task)? {
        if parse_writer_turn(&turn).is_none_or(|(author, _)| author != sid) {
            checks.insert(content, command);
        }
    }
    Ok(checks)
}

struct Write {
    can_check: bool,
    // Populated only when the live proposal was accepted. It travels with
    // this occurrence to the writer, never through the native transcript.
    unrunnable: HashMap<String, String>,
    goal: Option<GoalDecisionStamp>,
    call: String,
    input: String,
    snapshot: PlanSnapshot,
    decision: usize,
    steps: std::ops::Range<usize>,
}

#[derive(Default)]
pub(in crate::memory_session) struct Pending {
    writes: Vec<Write>,
    failure: Option<StepFailure>,
}

impl Pending {
    pub(in crate::memory_session) fn has_writes(&self) -> Result<bool, StepFailure> {
        if self.writes.is_empty() {
            self.failure.map_or(Ok(false), Err)
        } else {
            Ok(true)
        }
    }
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
            inherited: Mutex::default(),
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
    // Transferred on the first call, including when the host rehydrated
    // its own transcript or deliberately started with an empty tracker.
    pub(crate) inherited: Mutex<Option<Inherited>>,
    key: PlanKey,
    pending: Mutex<Pending>,
}

impl StepSink {
    // No later todo can advance this list while a completion is pending.
    // None discards a rejected proposal. An accepted one may have no
    // unrunnable checks at all (every inherited check passed).
    pub(crate) fn settle_completion(&self, call: &str, accepted: Option<HashMap<String, String>>) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(write) = pending.writes.last_mut().filter(|w| w.call == call) {
            if let Some(unrunnable) = accepted {
                write.unrunnable = unrunnable;
            } else {
                pending.writes.pop();
            }
        }
    }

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
            can_check: ctx.step_checks.is_some(),
            unrunnable: HashMap::new(),
            goal: ctx.goal_decision.lock().ok().and_then(|g| g.clone()),
            call: call.clone(),
            input,
            snapshot,
            decision: batch.decisions.len(),
            steps: start..start + added.steps.len(),
        });
    }
}

struct BoardRun {
    generation: u64,
    memory: SessionMemory,
    id: String,
    turn: String,
    workflows: WorkflowStore,
    started: Option<chrono::DateTime<chrono::Utc>>,
    #[cfg(test)]
    interrupt: Option<&'static str>,
}

impl BoardRun {
    // The lease spans the entire flush. A later turn can already own
    // the workflow while the web FIFO drains. In that case require the
    // original start and finish followed by the new start in the journal.
    // Only the steps link may change, never the newer run's outcome.
    fn owns(&self, w: &crate::workflow::Workflow) -> bool {
        let Some((sid, run)) = parse_writer_turn(&self.turn) else {
            return false;
        };
        if w.run_id.as_deref() == Some(run) {
            return w.session_id.as_deref() == Some(sid);
        }
        let Some(started) = self.started else {
            return false;
        };
        let mut events = w
            .events
            .iter()
            .skip_while(|e| e.kind != "started" || e.detail != sid || e.at != started)
            .skip(1);
        w.task_id.as_ref() == Some(&self.id)
            && w.run_id.is_some()
            && events
                .find(|e| matches!(e.kind.as_str(), "started" | "run_finished" | "failed"))
                .is_some_and(|e| e.kind == "run_finished")
            && events
                .filter(|e| e.kind == "started")
                .last()
                .is_some_and(|e| Some(&e.detail) == w.session_id.as_ref())
    }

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
            cache(self, Some(old), old.clone())?;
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
        cache(self, Some(old), steps_link(&task, generation))?;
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
    sink: Binding,
    writer: BoardWriter,
}

pub(in crate::memory_session) struct BoardLeases {
    lease: Lease,
    native: Lease,
    authority: String,
    task: String,
    key: PlanKey,
}

pub(in crate::memory_session) struct BoardWriter {
    inherited: Option<Inherited>,
    pub(in crate::memory_session) picked: Arc<OnceLock<StepsLink>>,
    board: BoardRun,
    leases: Arc<BoardLeases>,
    queued: bool,
    source: audit::Source,
    link: Option<StepsLink>,
    target: Option<(TaskSession, TaskRef)>,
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
        self.prepare_steps(native, (id, run, workflows), ctx, None)?
            .map(|writer| writer.bind(tool))
            .transpose()
    }

    pub(in crate::memory_session) fn prepare_steps(
        &self,
        native: &Session,
        (id, run, workflows): (&str, &str, &WorkflowStore),
        ctx: &ToolCtx,
        web: Option<Weak<BoardLeases>>,
    ) -> Result<Option<BoardWriter>, StepFailure> {
        // Skip old stores silently. Even the encrypted schema probe can
        // meet a lock, so leave an undecided probe to the worker too.
        let probe = if web.is_some() {
            self.read_steps_now()
        } else {
            self.memory_with_wait(false)
        }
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
        let prior = web.as_ref().and_then(Weak::upgrade);
        let queued = prior.is_some();
        let leases = if let Some(leases) = prior {
            if leases.authority != self.authority.identity
                || leases.task != id
                || leases.key != PlanKey::of(ctx)
            {
                return Err(StepFailure::Busy);
            }
            leases.lease.validate()?;
            leases.native.validate()?;
            leases
        } else {
            Arc::new(BoardLeases {
                lease: Lease::acquire(&self.authority, &key)?,
                // Exclude forget_session until the last pending row is durable.
                native: Lease::acquire(&self.authority, sid)?,
                authority: self.authority.identity.clone(),
                task: id.into(),
                key: PlanKey::of(ctx),
            })
        };
        let source = audit::Source::start(native)?;
        // Keep one lease across every generation. The workflow supplies
        // a hint, never authority to open a Task under a different key.
        let workflow = workflows.get(id).map_err(|_| StepFailure::Workflow)?;
        if workflow.session_id.as_ref() != Some(sid) || workflow.run_id.as_deref() != Some(run) {
            return Err(StepFailure::Workflow);
        }
        let link = workflow.memory_steps;
        let generation = link.as_ref().map_or(1, |l| l.generation);
        let board = BoardRun {
            generation,
            memory: self.clone(),
            id: id.into(),
            turn,
            workflows: workflows.clone(),
            started: web.as_ref().and_then(|_| {
                workflow
                    .events
                    .iter()
                    .rfind(|event| event.kind == "started" && event.detail == *sid)
                    .map(|event| event.at)
            }),
            #[cfg(test)]
            interrupt: None,
        };
        // The create receipt is idempotent. On contention retry this exact
        // key and link, with both leases and the native range held throughout.
        let key = steps_key(id, generation).map_err(|_| StepFailure::Generation)?;
        let inherited = match (&db, &link) {
            // We can defer creating a new list to the worker. An existing
            // list needs its guard before the first call, even on resume.
            (None, Some(_)) => return Err(StepFailure::StoreBusy),
            (Some(db), Some(link)) => {
                let (session, op) = steps_target(&self.request, db, &key)?;
                match db.created_task(&session, &op)? {
                    Some(task) if steps_link(&task, generation) == *link => {
                        Some(inherited_checks(db, &session, &task, sid)?)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let target = match db {
            // A web turn does no store writes on the answer path.
            Some(_) if web.is_some() => None,
            Some(mut db) => match steps_task(self, &mut db, &key, link.as_ref()) {
                Ok(target) => Some(target),
                Err(e) if store_busy(&e) || e.is::<ForgottenLink>() => None,
                Err(e) => return Err(e.into()),
            },
            None => None,
        };
        Ok(Some(BoardWriter {
            board,
            leases,
            queued,
            source,
            link,
            target,
            inherited,
            picked: Arc::default(),
        }))
    }
}

pub(in crate::memory_session) struct Pickup {
    head: PlanView,
    taint: StepTaint,
}

impl BoardWriter {
    pub(in crate::memory_session) fn bind(self, tool: &TodoTool) -> Result<TaskSteps, StepFailure> {
        let sink = tool.step_sink.bind(self.leases.key.clone())?;
        *sink
            .sink
            .inherited
            .lock()
            .map_err(|_| StepFailure::Unavailable)? = self.inherited.clone();
        Ok(TaskSteps { sink, writer: self })
    }

    // No route, checkpoint or tracker mutation on a timed-out reader.
    pub(in crate::memory_session) fn read_pickup(
        &self,
        native: &Session,
    ) -> Result<Pickup, StepReadError> {
        use StepReadError::*;
        let link = self.link.as_ref().ok_or(NoLink)?;
        let board = &self.board;
        let db = board.memory.read_steps_now()?;
        let (head, turns, session) =
            reader::audited_head(&board.memory.request, &db, &board.id, link)?;
        if board_request(&head.value.request)
            && !board_receipt(&db, &session, &head.value.task, &board.id, &head)?
        {
            return Err(Invalid);
        }
        drop(db);
        let dir = native.path.parent().ok_or(Checkpoint)?;
        let (_, taint) = reader::writer_taint(dir, &turns);
        Ok(Pickup { head, taint })
    }
}

impl TaskSteps {
    #[cfg(test)]
    pub(super) fn interrupt_retirement(&mut self, step: &'static str) {
        self.writer.board.interrupt = Some(step);
    }

    pub(in crate::memory_session) fn leases(&self) -> Weak<BoardLeases> {
        Arc::downgrade(&self.writer.leases)
    }

    /// The only way stored words enter the volatile tool. The caller owns
    /// both the conversation and the native session until this turn ends.
    pub fn pick_up(&self, native: &Session, convo: &mut Conversation, tool: &TodoTool) {
        if !native.meta.admitted_by_default()
            || TodoTool::from_transcript(&convo.messages).is_some()
        {
            return;
        }
        match self
            .writer
            .read_pickup(native)
            .and_then(|pickup| self.publish(native, convo, tool, pickup))
        {
            Ok(0) | Err(StepReadError::NoLink | StepReadError::NoHead) => {}
            Ok(n) => eprintln!("memory: picked up this task's stored steps ({n} steps)"),
            Err(reason) => eprintln!("memory: stored steps were not picked up ({reason})"),
        }
    }

    pub(in crate::memory_session) fn publish(
        &self,
        native: &Session,
        convo: &mut Conversation,
        tool: &TodoTool,
        Pickup { head, taint }: Pickup,
    ) -> Result<usize, StepReadError> {
        use StepReadError::*;
        let link = self.writer.link.as_ref().ok_or(NoLink)?;
        let key = &self.sink.sink.key;
        if !tool
            .step_sink
            .get(key)
            .is_some_and(|s| Arc::ptr_eq(&s, &self.sink.sink))
        {
            return Err(Invalid);
        }
        let inherited = self.writer.inherited.as_ref().ok_or(StoreBusy)?;
        tool.pick_up_board(key, &head.value.request, inherited, || {
            ensure!(self.writer.source.matches(native), Checkpoint);
            let mut armed = convo.taint;
            armed.private = true;
            armed.untrusted |= taint != StepTaint::Clean;
            native.append(&Record::Taint(armed))?;
            convo.taint = armed;
            let _ = self.writer.picked.set(link.clone());
            Ok(())
        })
    }

    /// Disconnect synchronously, before another turn can use this key.
    pub(in crate::memory_session) fn seal(
        self,
    ) -> Result<impl FnOnce() -> StepReport + Send, StepFailure> {
        let Self { sink, mut writer } = self;
        writer.source.close_range()?;
        let pending = sink.take()?;
        drop(sink);
        Ok(move || {
            let mut restart = None;
            let result = writer.flush(pending, &mut restart);
            StepReport { restart, result }
        })
    }

    /// Called after the native append, independently of observation sealing.
    pub fn finish(self) -> Result<std::thread::JoinHandle<StepReport>, StepFailure> {
        std::thread::Builder::new()
            .name("task-steps".into())
            .spawn(self.seal()?)
            .map_err(|_| StepFailure::Unavailable)
    }
}

impl BoardWriter {
    fn flush(
        &mut self,
        pending: Pending,
        restart: &mut Option<StepRestart>,
    ) -> Result<usize, StepFailure> {
        self.leases.lease.validate()?;
        self.leases.native.validate()?;
        let board = &mut self.board;
        let mut db = match board.memory.steps_worker_db() {
            // A deferred schema probe still skips an old store silently.
            Err(StepFailure::Disabled) if self.target.is_none() => return Ok(0),
            db => db?,
        };
        let (sid, _) = parse_writer_turn(&board.turn).ok_or(StepFailure::Generation)?;
        let workflow = board
            .workflows
            .get(&board.id)
            .map_err(|_| StepFailure::Workflow)?;
        if !board.owns(&workflow) {
            return Err(StepFailure::Workflow);
        }
        if self.queued {
            // A preceding job under these leases may have rotated the list.
            self.link = workflow.memory_steps;
            board.generation = self.link.as_ref().map_or(1, |l| l.generation);
        } else if workflow.memory_steps != self.link {
            return Err(StepFailure::Workflow);
        }
        let link = self.link.as_ref();
        // A snapshot of a forgotten list is never the first write of its
        // successor. A queued turn can already have a newer workflow link.
        let picked = audit::picked_generation(&board.memory, sid, &board.id, self.picked.get())?;
        if let Some(generation) = picked {
            let key = steps_key(&board.id, generation)?;
            let (session, operation) = steps_target(&board.memory.request, &db, &key)?;
            if db.task_operation_forgotten(&session, &operation)? {
                return Err(StepFailure::PickedUpForgotten);
            }
            if link.is_none_or(|link| link.generation != generation) {
                return Err(StepFailure::Generation);
            }
        }
        let (session, task) = if let Some(target) = self.target.take() {
            target
        } else {
            let key =
                steps_key(&board.id, board.generation).map_err(|_| StepFailure::Generation)?;
            match steps_task(&board.memory, &mut db, &key, link) {
                Ok(target) => target,
                Err(e) if e.is::<ForgottenLink>() => {
                    if picked.is_some() {
                        return Err(StepFailure::PickedUpForgotten);
                    }
                    let old = link.ok_or(StepFailure::Generation)?;
                    let (next, session, task) = board.advance(&mut db, old, None, || {})?;
                    board.generation = next;
                    *restart = Some(StepRestart::Forgotten);
                    (session, task)
                }
                Err(e) => return Err(e.into()),
            }
        };
        // Recovery and retirement may need a database wait of their own.
        // Do them only here, before spending any of this run's snapshots.
        let mut list = StepList {
            session,
            task,
            attachment: attachment_digest(&board.id, sid),
        };
        let memory = board.memory.clone();
        let id = board.id.clone();
        if list.recover(&mut db, Host::Board(board), |db, list, _, pending| {
            audit::reconcile(&memory, db, &list.session, &list.task, &id, pending)
        })? {
            *restart = Some(StepRestart::Unverified);
        }
        let mut batch = list.batch(&db, &board.turn)?;
        if !pending.has_writes()? {
            return Ok(0);
        }
        let (path, calls) = self.source.pin(&board.memory, &board.turn)?;
        let written = batch.write(&mut db, Host::Board(board), pending, |index| {
            calls.get(index).map(|call| (call, None))
        });
        if batch.history_restarted {
            *restart = Some(StepRestart::HistoryLimit);
        }
        if batch.entries.is_empty() {
            let _ = std::fs::remove_file(path);
        } else {
            audit::reconcile(
                &board.memory,
                &mut db,
                &batch.list.session,
                &batch.list.task,
                &board.id,
                batch.entries,
            )?;
        }
        written
    }
}

/// Both hosts hold the lease across recovery and flush. A board rotates
/// Tasks via its workflow. A chat's permanent link is the native Task's
/// create receipt, which survives an atomic retirement of just the plan.
pub(in crate::memory_session) struct StepList {
    pub session: TaskSession,
    pub task: TaskRef,
    pub attachment: String,
}

enum Host<'a> {
    Board(&'a mut BoardRun),
    Chat(&'a str),
}

impl Host<'_> {
    fn turn(&self) -> &str {
        match self {
            Self::Board(board) => &board.turn,
            Self::Chat(turn) => turn,
        }
    }
}

impl StepList {
    pub(in crate::memory_session) fn recover_chat(
        &mut self,
        db: &mut Memory,
        turn: &str,
        reconcile: impl FnOnce(&mut Memory, &Self, &str, Vec<PlanView>) -> Result<(), StepFailure>,
    ) -> Result<bool, StepFailure> {
        self.recover(db, Host::Chat(turn), reconcile)
    }

    fn recover(
        &mut self,
        db: &mut Memory,
        mut host: Host<'_>,
        reconcile: impl FnOnce(&mut Memory, &Self, &str, Vec<PlanView>) -> Result<(), StepFailure>,
    ) -> Result<bool, StepFailure> {
        let pending = db.plan_pending(&self.session, &self.task)?;
        let Some(head) = pending.last() else {
            return Ok(false);
        };
        let prior = &head.value.request.occurrence.turn_id;
        // A foreign or live batch is never evidence for retirement.
        if prior == host.turn()
            || pending.iter().any(|entry| {
                entry.value.task != self.task || entry.value.request.occurrence.turn_id != *prior
            })
        {
            return Err(StepFailure::Unverified);
        }
        match &host {
            Host::Board(_) => {
                if !pending.iter().all(|e| board_request(&e.value.request)) {
                    return Err(StepFailure::Unverified);
                }
            }
            Host::Chat(turn) => {
                let (sid, _) = parse_writer_turn(prior).ok_or(StepFailure::Unverified)?;
                if parse_writer_turn(turn).is_none_or(|(current, _)| current != sid)
                    || db.plan_turn_entries(&self.session, &self.task, &self.attachment, prior)?
                        != pending
                {
                    return Err(StepFailure::Unverified);
                }
            }
        }
        let head = head.clone();
        let prior = &head.value.request.occurrence.turn_id;
        match reconcile(db, self, prior, pending) {
            Ok(()) => Ok(false),
            Err(StepFailure::Unverified) => {
                self.restart(
                    db,
                    &mut host,
                    &head,
                    StepRestart::Unverified,
                    &mut Vec::new(),
                )?;
                Ok(true)
            }
            Err(reason) => Err(reason),
        }
    }

    fn restart(
        &mut self,
        db: &mut Memory,
        host: &mut Host<'_>,
        head: &PlanView,
        reason: StepRestart,
        entries: &mut Vec<PlanView>,
    ) -> Result<(), StepFailure> {
        // Never reconcile erased receipts against the replacement. A pin
        // for a history restart still covers the rest of the current turn.
        match host {
            Host::Board(board) => {
                let old = steps_link(&self.task, board.generation);
                (board.generation, self.session, self.task) =
                    board.advance(db, &old, Some((&self.session, &self.task)), || {
                        entries.clear();
                        if reason == StepRestart::Unverified {
                            audit::discard_checkpoint(
                                &board.memory,
                                &head.value.request.occurrence.turn_id,
                            );
                        }
                    })?;
            }
            Host::Chat(_) => {
                db.retire_plan(&self.session, &self.task, &self.attachment, head)?;
                entries.clear();
                eprintln!("memory: this chat's stored steps were started again ({reason})");
            }
        }
        Ok(())
    }

    pub(in crate::memory_session) fn batch(
        self,
        db: &Memory,
        turn: &str,
    ) -> Result<Batch, StepFailure> {
        let head = db.plan_read(&self.session, &self.task)?;
        if head.as_ref().is_some_and(|h| !h.audited) {
            return Err(StepFailure::Busy);
        }
        let permit = PlanTurnPermit::from_host(&self.session, &self.task, &self.attachment, turn)?;
        Ok(Batch {
            list: self,
            head,
            permit,
            entries: Vec::new(),
            history_restarted: false,
        })
    }
}

pub(in crate::memory_session) struct Batch {
    pub list: StepList,
    head: Option<PlanView>,
    permit: PlanTurnPermit,
    pub entries: Vec<PlanView>,
    history_restarted: bool,
}

impl Batch {
    pub(in crate::memory_session) fn write_chat(
        &mut self,
        db: &mut Memory,
        turn: &str,
        pending: Pending,
        calls: &[(audit::Call, GoalDecisionStamp)],
    ) -> Result<usize, StepFailure> {
        self.write(db, Host::Chat(turn), pending, |index| {
            calls.get(index).map(|(call, stamp)| (call, Some(stamp)))
        })
    }

    fn write<'a>(
        &mut self,
        db: &mut Memory,
        mut host: Host<'_>,
        pending: Pending,
        evidence: impl Fn(usize) -> Option<(&'a audit::Call, Option<&'a GoalDecisionStamp>)>,
    ) -> Result<usize, StepFailure> {
        // Reconstruct independently of the live tool, after recovery and
        // any earlier turns in the FIFO. Carrying a command never assigns
        // its authorship to this session.
        let mut inherited = match &host {
            Host::Board(board) if self.head.is_some() => {
                let (sid, _) = parse_writer_turn(&board.turn).ok_or(StepFailure::Generation)?;
                inherited_checks(db, &self.list.session, &self.list.task, sid)?
            }
            _ => Inherited::new(),
        };
        let mut conflicts = 0;
        for (index, write) in pending.writes.into_iter().enumerate() {
            let (call, goal) = evidence(index).ok_or(StepFailure::Unverified)?;
            let mut request = write.request(
                host.turn(),
                index as u32,
                call,
                goal,
                self.head.as_ref(),
                &inherited,
            )?;
            if let Some(head) = &self.head {
                let mut combined = request.snapshot.clone();
                let count = carry(&mut combined, &head.value.request.snapshot);
                match combined.validate().map_err(validation_failure) {
                    Ok(()) => {
                        request.snapshot = combined;
                        conflicts += count;
                    }
                    Err(StepFailure::Oversize) => {
                        // Only history pushed the validated request over the
                        // bound. Keep this write and its transcript ordinal.
                        self.list.restart(
                            db,
                            &mut host,
                            head,
                            StepRestart::HistoryLimit,
                            &mut self.entries,
                        )?;
                        self.history_restarted = true;
                        self.head = None;
                        conflicts = 0;
                        self.permit = PlanTurnPermit::from_host(
                            &self.list.session,
                            &self.list.task,
                            &self.list.attachment,
                            host.turn(),
                        )?;
                    }
                    Err(reason) => return Err(reason),
                }
            }
            let result = db.plan_commit(
                &self.list.session,
                &self.permit,
                &self.list.task,
                self.head.as_ref().map(|v| &v.reference),
                request,
            )?;
            inherited.retain(|key, command| {
                result
                    .view
                    .value
                    .request
                    .snapshot
                    .declarations
                    .get(key)
                    .is_some_and(|d| d.check == *command)
            });
            self.head = Some(result.view.clone());
            self.entries.push(result.view);
            if let Host::Board(board) = &host {
                if index == 0 {
                    let link = steps_link(&self.list.task, board.generation);
                    cache(board, Some(&link), link.clone())?;
                }
            }
        }
        pending.failure.map_or(Ok(conflicts), Err)
    }
}

impl Write {
    fn request(
        self,
        turn: &str,
        ordinal: u32,
        call: &audit::Call,
        goal: Option<&GoalDecisionStamp>,
        prior: Option<&PlanView>,
        inherited: &Inherited,
    ) -> Result<PlanCommitRequest, StepFailure> {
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
        let feedback = StoredPlanFeedback::from_host_text(call.feedback.clone())
            .map_err(validation_failure)?;
        let settled = crate::planning::board_feedback(feedback.text(), &self.call)
            .map_err(|_| StepFailure::Feedback)?;
        // Recheck the native verdict against the original declaration
        // and the exact command the executor saw for this occurrence.
        if let Some(prior) = prior {
            let old = &prior.value.request.snapshot;
            for item in &self.snapshot.items {
                let Some(command) = inherited.get(&item.content) else {
                    continue;
                };
                if !self.can_check && item.check.as_ref() != Some(command) {
                    return Err(StepFailure::Feedback);
                }
                if item.status != PlanItemStatus::Completed
                    || old
                        .items
                        .iter()
                        .any(|i| i.content == item.content && i.status == PlanItemStatus::Completed)
                {
                    continue;
                }
                let mut steps = settled.steps.iter().filter(|s| s.step == item.content);
                let (Some(step), None) = (steps.next(), steps.next()) else {
                    return Err(StepFailure::Feedback);
                };
                if !self.can_check
                    || item.check.as_ref() != Some(command)
                    || !crate::tool::todo::memory::accepts_inherited_check(
                        step,
                        command,
                        &self.unrunnable,
                    )
                {
                    return Err(StepFailure::Feedback);
                }
            }
        }
        let request = PlanCommitRequest {
            occurrence: PlanOccurrence {
                turn_id: turn.into(),
                ordinal,
            },
            snapshot: self.snapshot,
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

pub(super) fn steps_link(task: &TaskRef, generation: u64) -> StepsLink {
    StepsLink {
        object: task.reference.object.clone(),
        revision: task.reference.revision.clone(),
        generation,
    }
}

fn cache(
    board: &BoardRun,
    expected: Option<&StepsLink>,
    link: StepsLink,
) -> Result<(), StepFailure> {
    board
        .workflows
        .update(&board.id, |w| {
            ensure!(
                board.owns(w)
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
