//! Ordinary web turns mirror the working list. Only the host seal can
//! identify the end of a turn, including when recovery runs much later.
use super::*;
use crate::{
    memory::{
        plan::{PlanTurnPermit, PlanView, VerifiedPlanAudit},
        TaskDraft, TaskOperationId, TaskRef, TaskSession,
    },
    memory_session::task_steps::{
        audit::{call_failure, native_calls, recovery_failure, rewrite_start, Call},
        parse_writer_turn,
        writer::{Binding, Pending},
        writer_turn,
    },
    message::Message,
    planning::GoalDecisionStamp,
    tool::todo::{PlanKey, TodoTool},
};
use anyhow::Context;
use std::sync::mpsc;

type Job = Box<dyn FnOnce() + Send>;
type Failure = Result<(), StepFailure>;

/// One FIFO per server. The only work on the answer path is routing and
/// handing off the snapshots. Even a turn begun immediately after Done
/// recovers *after* the previous flush. Backpressure costs the mirror.
pub struct WebSteps {
    jobs: mpsc::SyncSender<Job>,
    warned: Arc<Mutex<BTreeSet<(String, StepFailure)>>>,
}

pub struct WebStepTurn {
    binding: Binding,
    session: String,
    ready: mpsc::Receiver<Target>,
}

impl Default for WebSteps {
    fn default() -> Self {
        let (jobs, queue) = mpsc::sync_channel::<Job>(64);
        // If spawn fails the disconnected queue takes the ordinary failure path.
        let _ = std::thread::Builder::new()
            .name("web-steps".into())
            .spawn(move || {
                for job in queue {
                    job();
                }
            });
        Self {
            jobs,
            warned: Arc::default(),
        }
    }
}

impl WebSteps {
    fn warn(warned: &Mutex<BTreeSet<(String, StepFailure)>>, session: &str, reason: StepFailure) {
        if warned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((session.into(), reason))
        {
            eprintln!("memory: steps were not stored ({reason})");
        }
    }

    fn submit(&self, session: &str, job: impl FnOnce() -> Failure + Send + 'static) {
        let warned = self.warned.clone();
        let id = session.to_owned();
        if self
            .jobs
            .try_send(Box::new(move || {
                if let Err(reason) = job() {
                    Self::warn(&warned, &id, reason);
                }
            }))
            .is_err()
        {
            Self::warn(&self.warned, session, StepFailure::Unavailable);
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
                Self::warn(&self.warned, sid, reason);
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

    /// Release queued references to the attachment lease before a detach
    /// can be followed by a forget or re-attach. Never called by a turn.
    pub fn drain(&self) {
        let (send, done) = mpsc::channel();
        let _ = self.jobs.send(Box::new(move || {
            let _ = send.send(());
        }));
        let _ = done.recv();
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
        let pending = db.plan_pending(&session, &task)?;
        let Some(head) = pending.last() else {
            return Ok(());
        };
        let turn = head.value.request.occurrence.turn_id.clone();
        // Never retire another attachment's list or a still-live turn.
        let (sid, run) = parse_writer_turn(&turn).ok_or(StepFailure::Unverified)?;
        if sid != self.session
            || run == self.run
            || db.plan_turn_entries(&session, &task, &self.attachment, &turn)? != pending
        {
            return Err(StepFailure::Unverified);
        }
        let verified = self
            .calls(&turn)
            .map_err(recovery_failure)
            .and_then(|calls| Self::verify(&task, &turn, &calls, &pending));
        match verified {
            Ok(()) => self.reconcile(&mut db, &session, &task, &turn, pending),
            Err(StepFailure::Unverified) => {
                db.retire_pending_plan(&session, &task, &self.attachment, head)?;
                eprintln!("memory: this chat's stored steps were started again (an interrupted write could not be verified)");
                Ok(())
            }
            Err(reason) => Err(reason),
        }
    }

    fn flush(&self, pending: Pending) -> Failure {
        if pending.writes.is_empty() {
            return pending.failure.map_or(Ok(()), Err);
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
        let mut head = db.plan_read(&session, &task)?;
        if head.as_ref().is_some_and(|h| !h.audited) {
            return Err(StepFailure::Busy);
        }
        let permit = PlanTurnPermit::from_host(&session, &task, &self.attachment, &turn)?;
        let mut entries = Vec::new();
        let mut conflicts = 0;
        let written = (|| {
            for (index, write) in pending.writes.into_iter().enumerate() {
                let (call, goal) = calls.get(index).ok_or(StepFailure::Unverified)?;
                let (request, count) =
                    write.request(&turn, index as u32, head.as_ref(), call, Some(goal))?;
                let result = db.plan_commit(
                    &session,
                    &permit,
                    &task,
                    head.as_ref().map(|v| &v.reference),
                    request,
                )?;
                head = Some(result.view.clone());
                entries.push(result.view);
                conflicts += count;
            }
            pending.failure.map_or(Ok(()), Err)
        })();
        if !entries.is_empty() {
            Self::verify(&task, &turn, &calls, &entries)?;
            self.reconcile(&mut db, &session, &task, &turn, entries)?;
            if conflicts > 0 {
                tracing::debug!(
                    count = conflicts,
                    "stored steps kept a different frozen check"
                );
            }
        }
        written
    }

    fn verify(
        task: &TaskRef,
        turn: &str,
        calls: &[(Call, GoalDecisionStamp)],
        entries: &[PlanView],
    ) -> Failure {
        for (index, entry) in entries.iter().enumerate() {
            let r = &entry.value.request;
            let (call, goal) = calls.get(index).ok_or(StepFailure::Unverified)?;
            if entry.value.task != *task
                || r.occurrence.turn_id != turn
                || r.occurrence.ordinal as usize != index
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
            "chat transcript changed"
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
