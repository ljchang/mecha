//! Ordinary web turns mirror the working list. Only the host seal can
//! identify the end of a turn, including when recovery runs much later.
use super::*;
use crate::{
    memory::{
        plan::{PlanView, VerifiedPlanAudit},
        TaskDraft, TaskOperationId, TaskRef, TaskSession,
    },
    memory_session::task_steps::{
        audit::{call_failure, native_calls, recovery_failure, rewrite_start, Call},
        parse_writer_turn,
        writer::{Binding, BoardLeases, Pending, StepList},
        writer_turn,
    },
    message::Message,
    planning::GoalDecisionStamp,
    tool::todo::{PlanKey, TodoTool},
};
use anyhow::Context;
use std::{
    collections::{HashMap, VecDeque},
    sync::mpsc,
};
use tokio::sync::watch;

type Failure = Result<(), StepFailure>;
type Job = Box<dyn FnOnce() -> Failure + Send>;

/// Only this session's worker runs its jobs. Dropping the sender signals
/// idle after the last job has released its lease, even on early return.
#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    running: Option<watch::Sender<()>>,
    detached: bool,
    board: std::sync::Weak<BoardLeases>,
    task: bool,
    pickup_decided: bool,
    picked: Arc<std::sync::OnceLock<crate::workflow::StepsLink>>,
    pickup_warnings: BTreeSet<StepReadError>,
    warned: BTreeSet<StepFailure>,
}

#[derive(Default)]
struct Queues {
    sessions: HashMap<String, Queue>,
    outstanding: usize,
}

impl Queue {
    // A task can reopen under another web key in the same process. Keep
    // only its warning history, never a lease or a decision to skip pickup.
    fn detach(&mut self) -> bool {
        if !self.task || (self.warned.is_empty() && self.pickup_warnings.is_empty()) {
            return true;
        }
        *self = Self {
            task: true,
            warned: std::mem::take(&mut self.warned),
            pickup_warnings: std::mem::take(&mut self.pickup_warnings),
            ..Default::default()
        };
        false
    }
}

/// A FIFO per native session, bounded across the server. A new turn's
/// recovery follows the preceding flush. An unrelated chat's VACUUM
/// cannot hold up a detach. Workers exit as soon as their queue is empty.
#[derive(Default)]
pub struct WebSteps {
    queues: Arc<Mutex<Queues>>,
}

pub struct WebStepTurn {
    binding: Binding,
    session: String,
    ready: mpsc::Receiver<Target>,
}

impl WebSteps {
    fn warn(queue: &mut Queue, reason: StepFailure) {
        if queue.warned.insert(reason) {
            eprintln!("memory: steps were not stored ({reason})");
        }
    }

    fn submit(&self, session: &str, job: impl FnOnce() -> Failure + Send + 'static) {
        let mut queues = self.queues.lock().unwrap_or_else(|e| e.into_inner());
        let full = queues.outstanding >= 64;
        let queue = queues.sessions.entry(session.into()).or_default();
        if full || queue.detached {
            Self::warn(queue, StepFailure::Unavailable);
            return;
        }
        if queue.running.is_none() {
            let state = self.queues.clone();
            let id = session.to_owned();
            if std::thread::Builder::new()
                .name("web-steps".into())
                .spawn(move || Self::work(state, id))
                .is_err()
            {
                Self::warn(queue, StepFailure::Unavailable);
                return;
            }
            queue.running = Some(watch::channel(()).0);
        }
        queue.jobs.push_back(Box::new(job));
        queues.outstanding += 1;
    }

    fn work(state: Arc<Mutex<Queues>>, id: String) {
        let mut queues = state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let Some(queue) = queues.sessions.get_mut(&id) else {
                return;
            };
            let Some(job) = queue.jobs.pop_front() else {
                if queue.detached && queue.detach() {
                    queues.sessions.remove(&id);
                } else {
                    queue.running = None;
                }
                return;
            };
            drop(queues);
            // A panicking job must not strand later jobs or the detach waiter.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
                .unwrap_or(Err(StepFailure::Unavailable));
            queues = state.lock().unwrap_or_else(|e| e.into_inner());
            queues.outstanding -= 1;
            if let Err(reason) = result {
                let Some(queue) = queues.sessions.get_mut(&id) else {
                    return;
                };
                Self::warn(queue, reason);
            }
        }
    }

    /// The blocking job owns only reads and leases. A timeout drops the
    /// result, even if the read finishes after this turn or a handover.
    async fn bounded_read<T: Send + 'static>(
        read: impl FnOnce() -> Result<T, StepFailure> + Send + 'static,
    ) -> Result<T, StepFailure> {
        static READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
        let permit = READS.try_acquire().map_err(|_| StepFailure::StoreBusy)?;
        let job = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            read()
        });
        tokio::time::timeout(std::time::Duration::from_millis(500), job)
            .await
            .map_err(|_| StepFailure::Timeout)?
            .map_err(|_| StepFailure::Unavailable)?
    }

    /// The task card uses the home store even on servers without ordinary
    /// chat recall. Only this session's FIFO may extend its own leases.
    pub async fn begin_task(
        &self,
        native: &Session,
        convo: &mut crate::agent::Conversation,
        history: Arc<[Message]>,
        (id, run, workflows): (&str, &str, &crate::workflow::WorkflowStore),
        tool: &TodoTool,
        ctx: &crate::tool::ToolCtx,
    ) -> Option<TaskSteps> {
        if native.meta.kind != Some(SessionKind::Task)
            || !native.meta.admitted_by_default()
            || SessionKind::test_override().is_some()
        {
            return None;
        }
        let sid = &native.meta.id;
        let (prior, first, picked) = {
            let mut queues = self.queues.lock().unwrap_or_else(|e| e.into_inner());
            let queue = queues.sessions.entry(sid.clone()).or_default();
            queue.task = true;
            if queue.detached || queue.warned.contains(&StepFailure::PickedUpForgotten) {
                return None;
            }
            (
                queue.board.clone(),
                !queue.pickup_decided,
                queue.picked.clone(),
            )
        };
        let session = native.clone();
        let grants = convo.grants.clone();
        let ctx = ctx.clone();
        let (id, run, workflows) = (id.to_owned(), run.to_owned(), workflows.clone());
        let prepared = Self::bounded_read(move || {
            let request = crate::memory_home::request(&crate::work::mecha_home()?)?;
            let (authority, storage) = authority::credentials(&request, Some(&ctx.workspace))?;
            let memory = SessionMemory {
                request,
                workspace: Some(ctx.workspace.clone()),
                storage,
                authority: Arc::new(authority),
            };
            memory.validate_session_grants(&session, &grants)?;
            let Some(mut writer) =
                memory.prepare_steps(&session, (&id, &run, &workflows), &ctx, Some(prior))?
            else {
                return Ok(None);
            };
            writer.picked = picked;
            let seed = (first && TodoTool::from_transcript(&history).is_none())
                .then(|| writer.read_pickup(&session));
            Ok(Some((writer, seed)))
        })
        .await;
        let bound = prepared.and_then(|ready| {
            ready
                .map(|(writer, seed)| Ok((writer.bind(tool)?, seed)))
                .transpose()
        });
        let (steps, seed) = match bound {
            Ok(Some(bound)) => bound,
            Ok(None) => return None,
            Err(reason) => {
                let mut queues = self.queues.lock().unwrap_or_else(|e| e.into_inner());
                Self::warn(queues.sessions.entry(sid.clone()).or_default(), reason);
                return None;
            }
        };
        // The turn still owns the conversation. Only it may checkpoint and
        // publish, and it must finish both before the first model request.
        let outcome = seed.map(|r| r.and_then(|ready| steps.publish(native, convo, tool, ready)));
        let mut queues = self.queues.lock().unwrap_or_else(|e| e.into_inner());
        let queue = queues.sessions.entry(sid.clone()).or_default();
        queue.board = steps.leases();
        queue.pickup_decided = match outcome {
            None | Some(Ok(0) | Err(StepReadError::NoLink | StepReadError::NoHead)) => true,
            Some(Ok(n)) => {
                eprintln!("memory: picked up this task's stored steps ({n} steps)");
                true
            }
            Some(Err(reason)) => {
                if queue.pickup_warnings.insert(reason) {
                    eprintln!("memory: stored steps were not picked up ({reason})");
                }
                reason == StepReadError::Checkpoint
            }
        };
        Some(steps)
    }

    /// Freeze the endpoint before late results can land. Submit the job
    /// after sending Done, while the session still excludes a handover.
    pub fn seal_task(
        &self,
        sid: &str,
        turn: TaskSteps,
        recorded: bool,
    ) -> impl FnOnce() + Send + 'static {
        let job = if recorded {
            turn.seal()
        } else {
            Err(StepFailure::TranscriptIncomplete)
        };
        let session = sid.to_owned();
        let queue = Self {
            queues: self.queues.clone(),
        };
        move || {
            queue.submit(&session, move || {
                let report = job?();
                if let Some(reason) = report.restart {
                    eprintln!("memory: this task's stored steps were started again ({reason})");
                }
                report.result.map(|_| ())
            })
        }
    }

    /// Only an ordinary web turn with a successfully bound reader qualifies.
    pub fn begin(
        &self,
        chat: &ChatMemory,
        turn: &ChatMemoryTurn,
        tool: &TodoTool,
        conversation: &str,
    ) -> Option<WebStepTurn> {
        let sid = &chat.attachment.session_id;
        if !chat.attachment.open_web()
            || turn.attachment != chat.digest
            || turn.session_id != *sid
            || turn.authority != chat.memory.authority.identity
            || !turn.state.lock().is_ok_and(|s| s.tool_created && !s.sealed)
        {
            return None;
        }
        let binding = match tool
            .step_sink
            .bind(PlanKey::Conversation(conversation.into()))
        {
            Ok(binding) => binding,
            Err(reason) => {
                let mut queues = self.queues.lock().unwrap_or_else(|e| e.into_inner());
                Self::warn(queues.sessions.entry(sid.clone()).or_default(), reason);
                return None;
            }
        };
        let target = Target {
            memory: chat.memory.clone(),
            lease: chat.lease.clone(),
            session: sid.clone(),
            attachment: chat.digest.clone(),
            run: turn.run_id().into(),
        };
        let (send, ready) = mpsc::channel();
        self.submit(sid, move || {
            target.recover()?;
            // Early return before the turn ran simply drops its receiver.
            let _ = send.send(target);
            Ok(())
        });
        Some(WebStepTurn {
            binding,
            session: sid.clone(),
            ready,
        })
    }

    /// Called after finish_turn. Disconnect before the next turn can start.
    pub fn finish(&self, turn: WebStepTurn) {
        let WebStepTurn {
            binding,
            session,
            ready,
        } = turn;
        let pending = binding.take();
        drop(binding);
        self.submit(&session, move || {
            // The earlier job has finished. No target means it already
            // reported a failure, and this turn has no write authority.
            let Ok(target) = ready.try_recv() else {
                return Ok(());
            };
            target.flush(pending?)
        });
    }

    /// Stop accepting work and discard warning history at idle. The
    /// worker owns its lease through cleanup even if the handler goes away.
    pub fn detach(&self, session: &str) {
        let mut queues = self.queues.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(queue) = queues.sessions.get_mut(session) {
            if queue.running.is_some() {
                queue.detached = true;
            } else if queue.detach() {
                queues.sessions.remove(session);
            }
        }
    }

    pub fn detaching(&self, session: &str) -> bool {
        self.queues
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sessions
            .get(session)
            .is_some_and(|q| q.detached)
    }

    /// Task pickup accepts a unique prefix. Check the queues directly so
    /// the caller doesn't have to scan transcripts under the sessions lock.
    pub fn detaching_prefix(&self, prefix: &str) -> bool {
        self.queues
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sessions
            .iter()
            .any(|(id, q)| q.detached && id.starts_with(prefix))
    }

    /// Called outside the server's sessions lock. No marker needs to fit
    /// in the queue, and only the named worker can delay this caller.
    pub fn drain(&self, session: &str) -> impl std::future::Future<Output = ()> + Send + 'static {
        let done = self
            .queues
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sessions
            .get(session)
            .and_then(|q| q.running.as_ref().map(watch::Sender::subscribe));
        async move {
            if let Some(mut done) = done {
                let _ = done.changed().await;
            }
        }
    }
}

struct Target {
    memory: Arc<SessionMemory>,
    lease: Arc<Lease>,
    session: String,
    attachment: String,
    run: String,
}

impl Target {
    fn open(&self) -> Result<(Memory, TaskSession), StepFailure> {
        self.lease.validate()?;
        let db = self.memory.steps_worker_db()?;
        let session = db.task_session(
            &self.memory.request.account,
            &self.session,
            self.memory.access(),
        )?;
        Ok((db, session))
    }

    fn recover(&self) -> Failure {
        let (mut db, session) = self.open()?;
        let Some(task) = db.created_task(&session, &TaskOperationId::new(&self.session)?)? else {
            return Ok(());
        };
        let turn = writer_turn(&self.session, &self.run)?;
        let mut list = StepList {
            session,
            task,
            attachment: self.attachment.clone(),
        };
        list.recover_chat(&mut db, &turn, |db, list, prior, pending| {
            let calls = self.calls(prior).map_err(recovery_failure)?;
            Self::verify(&list.task, prior, &calls, &pending)?;
            self.reconcile(db, &list.session, &list.task, prior, pending)
        })?;
        Ok(())
    }

    fn flush(&self, pending: Pending) -> Failure {
        if !pending.has_writes()? {
            return Ok(());
        }
        let (mut db, session) = self.open()?;
        let turn = writer_turn(&self.session, &self.run)?;
        let calls = self.calls(&turn).map_err(call_failure)?;
        let task = db
            .task_create(
                &session,
                &TaskOperationId::new(&self.session)?,
                TaskDraft {
                    title: self.session.clone(),
                    intent: "Keep the steps for this web chat.".into(),
                },
            )?
            .task;
        let list = StepList {
            session,
            task,
            attachment: self.attachment.clone(),
        };
        let mut batch = list.batch(&db, &turn)?;
        let written = batch.write_chat(&mut db, &turn, pending, &calls);
        if !batch.entries.is_empty() {
            Self::verify(&batch.list.task, &turn, &calls, &batch.entries)?;
            self.reconcile(
                &mut db,
                &batch.list.session,
                &batch.list.task,
                &turn,
                batch.entries,
            )?;
        }
        let conflicts = written?;
        if conflicts > 0 {
            tracing::debug!(
                count = conflicts,
                "stored steps kept a different frozen check"
            );
        }
        Ok(())
    }

    fn verify(
        task: &TaskRef,
        turn: &str,
        calls: &[(Call, GoalDecisionStamp)],
        entries: &[PlanView],
    ) -> Failure {
        // A restart can leave only the suffix of this turn in the store.
        for entry in entries {
            let r = &entry.value.request;
            let (call, goal) = calls
                .get(r.occurrence.ordinal as usize)
                .ok_or(StepFailure::Unverified)?;
            if entry.value.task != *task
                || r.occurrence.turn_id != turn
                || r.provider_call_id != call.id
                || r.input_json != call.input
                || r.result_text != call.result
                || r.feedback.text() != call.feedback
                || r.goal_version != goal.version
                || r.goal_decision_digest != goal.decision_digest
                || r.goal_version_digest != goal.version_digest
            {
                return Err(StepFailure::Unverified);
            }
        }
        Ok(())
    }

    fn reconcile(
        &self,
        db: &mut Memory,
        session: &TaskSession,
        task: &TaskRef,
        turn: &str,
        entries: Vec<PlanView>,
    ) -> Failure {
        let proof =
            VerifiedPlanAudit::from_host_verified(session, task, &self.attachment, turn, entries)?;
        db.plan_reconcile_audit(session, task, &proof)?;
        Ok(())
    }

    fn calls(&self, turn: &str) -> Result<Vec<(Call, GoalDecisionStamp)>> {
        let (sid, run) = parse_writer_turn(turn).context("invalid chat writer")?;
        ensure!(sid == self.session, "wrong chat writer");
        let (sealed, _, begin) = seal(&self.memory.authority, run)?;
        ensure!(
            begin.session_id == sid && begin.attachment == self.attachment,
            "wrong chat turn"
        );
        let (attachment, digest) = attachment(&self.memory.authority, sid)?;
        ensure!(
            digest == self.attachment && attachment.open_web(),
            "wrong attachment"
        );
        let bytes = source_prefix(&attachment, sealed.length)?;
        ensure!(
            authority::digest(&bytes) == sealed.digest,
            StepFailure::TranscriptChanged
        );
        let start = usize::try_from(begin.start_length)?;
        let span = recording::records(&bytes[start..])?;
        ensure!(
            matches!(span.last(), Some(Record::Taint(_))),
            "missing turn checkpoint"
        );
        let prior =
            Session::parse(&attachment.source, std::str::from_utf8(&bytes[..start])?)?.convo;
        let convo = Session::parse(&attachment.source, std::str::from_utf8(&bytes)?)?.convo;
        // A compaction can remove a batch before the final history. Read
        // each state at its own boundary and skip the retained suffix.
        let mut history = prior.messages;
        let mut offset = history.len();
        let mut calls = Vec::new();
        let mut collect = |history: &[Message], offset: usize| -> Result<()> {
            let new = native_calls(&history[offset..])?;
            if new.is_empty() {
                return Ok(());
            }
            let heads = crate::goal_context::history_heads(history)?;
            for call in new {
                let index = offset + call.message;
                let sent = &history[..index];
                let mut decisions = span.iter().filter_map(|record| {
                    let Record::GoalContextDecision { binding, .. } = record else {
                        return None;
                    };
                    let matches = match binding.conversation_shape() {
                        Some((count, head)) => {
                            count == index
                                && index > 0
                                && heads[index - 1] == head
                                && binding.sent_tail_is(&sent[index - 1])
                        }
                        None => binding.conversation_messages() == Some(sent),
                    };
                    matches.then_some(binding)
                });
                let binding = decisions.next().context("missing chat decision")?;
                ensure!(decisions.next().is_none(), "ambiguous chat decision");
                let version = convo
                    .goal_context
                    .version(binding.version())
                    .context("missing chat version")?;
                calls.push((call, GoalDecisionStamp::capture(binding, version)?));
            }
            Ok(())
        };
        for record in &span {
            match record {
                Record::Message(message) => history.push(message.clone()),
                Record::Extend { index, blocks } => {
                    ensure!(
                        index.checked_add(1) == Some(history.len()),
                        "wrong chat tail"
                    );
                    history[*index].content.extend_from_slice(blocks);
                }
                Record::Rewrite { messages } => {
                    collect(&history, offset)?;
                    offset = rewrite_start(history.iter(), messages);
                    history.clone_from(messages);
                }
                _ => {}
            }
        }
        collect(&history, offset)?;
        Ok(calls)
    }
}

#[cfg(test)]
mod tests;
