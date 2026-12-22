//! A board task can stop until a date or another task's completion.
//! Only serve checks waits. The workflow lock serializes claims and the
//! question lock comes first, as it does when answering a task question.

use crate::agent::Taint;
use crate::notification::{Notification, Source, StartedBy};
use crate::questions::{Question, QuestionKind, QuestionStore, Resume};
use crate::workflow::{Workflow, WorkflowStore};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_DAYS: i64 = 90;
const MAX_WAKES: u8 = 5;
const MAX_REFUSALS: u8 = 10;
const CLAIM_TIMEOUT: Duration = Duration::minutes(5);
const PROBLEM_CHECKS: u8 = 3;
const CONTINUE: &str = "Go on";
const KEEP: &str = "Keep waiting";
const GO: &str = "Go on without it";
const STOP: &str = "Stop";
pub const WAKE_STEM: &str = "From the harness, continuing a task after a wait.";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Date,
    Task,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Waiting,
    Fired,
    Expired,
    Cancelled,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum TargetProblem {
    Dropped,
    Missing,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResultOfCheck {
    NotYet,
    Fired,
    #[serde(other)]
    CannotCheck,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Check {
    pub at: DateTime<Utc>,
    pub result: ResultOfCheck,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Wait {
    pub id: String,
    pub kind: Kind,
    pub what: String,
    pub then: String,
    pub since: DateTime<Utc>,
    pub deadline: DateTime<Utc>,
    pub session: String,
    #[serde(
        default = "crate::agent::unknown_taint",
        deserialize_with = "crate::agent::StoredTaint::deserialize"
    )]
    pub taint: Taint,
    pub state: State,
    pub checked: Option<Check>,
    question: Option<String>,
    #[serde(default)]
    go_ahead: bool,
    /// Once seen, a completion still counts if the board changes while
    /// starts are paused or a background seat is unavailable.
    #[serde(default)]
    observed: bool,
    // A successor wait inherits the number of automatic starts.
    #[serde(default)]
    wakes: u8,
    last_wake: Option<DateTime<Utc>>,
    // A different token on every attempt. Late refusals cannot undo a
    // later claim, even if the task and wait ids are still the same.
    claim: Option<String>,
    claimed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    refusals: u8,
    problem: Option<TargetProblem>,
    #[serde(default)]
    problem_checks: u8,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    kind: Kind,
    what: String,
    then: String,
    deadline: DateTime<Utc>,
}

impl Wait {
    pub(crate) fn parse(
        input: Value,
        task: &str,
        session: &str,
        taint: Taint,
        now: DateTime<Utc>,
    ) -> Result<Self> {
        let Request {
            kind,
            what,
            then,
            deadline,
        } = serde_json::from_value(input)?;
        ensure!(
            deadline > now && deadline <= now + Duration::days(MAX_DAYS),
            "The deadline must be in the next {MAX_DAYS} days."
        );
        ensure!(
            !then.trim().is_empty()
                && then.chars().count() <= 300
                && !then.chars().any(char::is_control),
            "Give one line of 1 to 300 characters for then."
        );
        let mut wait = Self {
            id: uuid::Uuid::new_v4().to_string(),
            kind,
            what,
            then,
            since: now,
            deadline,
            session: session.into(),
            taint,
            state: State::Waiting,
            checked: None,
            question: None,
            go_ahead: false,
            observed: false,
            wakes: 0,
            last_wake: None,
            claim: None,
            claimed_at: None,
            refusals: 0,
            problem: None,
            problem_checks: 0,
        };
        match kind {
            Kind::Date => {
                let at = wait
                    .what
                    .parse::<DateTime<Utc>>()
                    .context("Use an RFC 3339 date and time with a zone.")?;
                ensure!(
                    at > now && at <= deadline,
                    "The date must be in the future and no later than the deadline."
                );
                wait.what = at.to_rfc3339();
            }
            Kind::Task => ensure!(
                task != wait.what
                    && !wait.what.is_empty()
                    && wait.what.len() <= 128
                    && wait
                        .what
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
                "Give the id of another board task."
            ),
            Kind::Unknown => anyhow::bail!("Use date or task."),
        }
        Ok(wait)
    }

    pub fn needs_check(&self) -> bool {
        self.open()
            || (self.state == State::Fired && self.claim.is_some())
            || (self.state == State::Cancelled && self.question.is_some())
    }

    pub fn owns_claim(&self, session: &str, token: &str) -> bool {
        self.state == State::Fired
            && self.claim.as_deref() == Some(token)
            && self.session == session
    }

    pub fn open(&self) -> bool {
        matches!(self.state, State::Waiting | State::Expired)
    }

    /// A manual Start can also overtake an observed event held by Pause all.
    pub fn start_notice(&self) -> Option<&'static str> {
        self.open().then_some(if self.observed {
            "The owner started this task after the event, so the wait has ended and you may set another."
        } else {
            "The owner started this task before the event, so the wait has ended and you may set another."
        })
    }

    fn event(&self) -> String {
        match self.kind {
            Kind::Date => self.what.clone(),
            Kind::Task => format!("task {} to finish", self.what),
            Kind::Unknown => "an event this version cannot check".into(),
        }
    }

    pub fn line(&self) -> String {
        let check = self.checked.as_ref().map_or_else(
            || "unchecked".into(),
            |c| {
                let result = match c.result {
                    ResultOfCheck::NotYet => "not yet",
                    ResultOfCheck::CannotCheck => "cannot check",
                    ResultOfCheck::Fired => "fired",
                };
                format!("{result} at {}", stamp(c.at))
            },
        );
        let state = match self.state {
            State::Waiting => "Waiting",
            State::Expired => "Expired",
            State::Fired => "Fired",
            State::Cancelled => "Cancelled",
            State::Unknown => "Unknown",
        };
        let kind = match self.kind {
            Kind::Date => "date",
            Kind::Task => "task",
            Kind::Unknown => "unknown",
        };
        format!(
            "{state} for {kind} {} since {}, deadline {}, {check}",
            self.what,
            stamp(self.since),
            stamp(self.deadline)
        )
    }

    fn clear_claim(&mut self) {
        self.claim = None;
        self.claimed_at = None;
    }

    fn check(&mut self, now: DateTime<Utc>, board: &Value) -> ResultOfCheck {
        use ResultOfCheck::*;
        match self.kind {
            Kind::Date => match self.what.parse::<DateTime<Utc>>() {
                Ok(at) if now >= at => Fired,
                Ok(_) => NotYet,
                Err(_) => CannotCheck,
            },
            Kind::Task => self.check_task(board),
            Kind::Unknown => CannotCheck,
        }
    }

    fn check_task(&mut self, board: &Value) -> ResultOfCheck {
        use ResultOfCheck::*;
        let (result, problem) = match status(board, &self.what) {
            Some("done") => (Fired, None),
            Some("dropped") => (NotYet, Some(TargetProblem::Dropped)),
            Some(_) => (NotYet, None),
            None if absent_from_complete_board(board, &self.what) => {
                (CannotCheck, Some(TargetProblem::Missing))
            }
            // A failed read or ambiguous row supplies no evidence either way.
            None => return CannotCheck,
        };
        // Remember why we asked until the owner decides or the event fires.
        if self.question.is_none() || self.problem_checks < PROBLEM_CHECKS {
            if self.problem != problem {
                self.problem_checks = 0;
                self.problem = problem;
            }
            if problem.is_some() {
                self.problem_checks = self.problem_checks.saturating_add(1);
            }
        }
        result
    }

    /// Build the harness turn and arm the conversation before any model call.
    pub fn opening(&self, taint: &mut Taint) -> String {
        taint.merge(self.taint);
        let event = if self.go_ahead && !self.observed {
            if self
                .checked
                .as_ref()
                .is_some_and(|c| c.result == ResultOfCheck::CannotCheck)
            {
                "The event could not be checked. The owner chose to go on without confirmation."
            } else {
                "The event did not happen. The owner chose to go on without it."
            }
        } else {
            "The event happened."
        };
        format!("{WAKE_STEM} You began waiting for {} at {}. {event} The owner is away. Your own earlier words about what to do next were {}.\n{}",
            self.event(), self.since, serde_json::json!(self.then), crate::agent::UNATTENDED_TERMS)
    }

    fn question(&self, id: &str, task: &str, now: DateTime<Utc>) -> Question {
        let reason = if self.refusals >= MAX_REFUSALS {
            if self.observed {
                "The event happened, but the task could not be continued after ten attempts."
            } else {
                "You chose to go on, but the task could not be continued after ten attempts."
            }
        } else if self.wakes >= MAX_WAKES && self.observed {
            "The event happened. The task has resumed five times without your input."
        } else if self.problem_checks >= PROBLEM_CHECKS
            && self.problem == Some(TargetProblem::Dropped)
        {
            "The other task was marked dropped on three checks."
        } else if self.problem_checks >= PROBLEM_CHECKS
            && self.problem == Some(TargetProblem::Missing)
        {
            "The other task was missing from the board on three checks. I cannot check whether it finished."
        } else if self
            .checked
            .as_ref()
            .is_some_and(|c| c.result == ResultOfCheck::CannotCheck)
        {
            "The deadline passed. I cannot check this event."
        } else {
            "The deadline passed."
        };
        Question {
            id: id.into(),
            kind: QuestionKind::Wait,
            status: crate::questions::OPEN.into(),
            question: format!(
                "This task has waited for {} since {}. {reason} What should happen next?",
                self.event(),
                self.since
            ),
            options: if self.observed || self.go_ahead {
                [CONTINUE, STOP].map(String::from).into()
            } else {
                [KEEP, GO, STOP].map(String::from).into()
            },
            session_id: self.session.clone(),
            task_id: Some(task.into()),
            workspace: None,
            taint: self.taint,
            asked_at: now.to_rfc3339(),
            answered_at: None,
            dismissed_at: None,
            answer: None,
            goal: None,
            plan: None,
            trigger: None,
            resume: Resume::Background,
        }
    }
}

fn stamp(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M UTC").to_string()
}

fn absent_from_complete_board(board: &Value, task: &str) -> bool {
    let complete = board.get("truncated").is_none_or(|flag| flag == false);
    complete
        && board["items"].as_array().is_some_and(|items| {
            items.iter().all(|row| {
                row["id"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty() && id != task)
            })
        })
}

fn status<'a>(board: &'a Value, task: &str) -> Option<&'a str> {
    let mut rows = board["items"]
        .as_array()?
        .iter()
        .filter(|t| t["id"] == task);
    let status = rows.next()?["status"].as_str()?;
    (rows.next().is_none() && crate::closure::is_known_status(status)).then_some(status)
}

impl Workflow {
    pub fn waiting(&self) -> bool {
        self.wait.as_ref().is_some_and(Wait::open)
    }

    pub fn cancel_wait(&mut self) {
        if let Some(wait) = &mut self.wait {
            if wait.open() || (wait.state == State::Fired && wait.claim.is_some()) {
                wait.state = State::Cancelled;
                wait.clear_claim();
                if self.state == "waiting" {
                    self.state = "awaiting_owner".into();
                }
            }
        }
    }

    fn give_back(&mut self, token: &str) -> Option<&mut Wait> {
        let wait = self
            .wait
            .as_mut()
            .filter(|a| a.state == State::Fired && a.claim.as_deref() == Some(token))?;
        wait.clear_claim();
        wait.state = State::Waiting;
        if self.closed_at.is_none() && self.state != "running" {
            self.state = "waiting".into();
        }
        Some(wait)
    }

    fn ask_about_wait(&mut self) {
        let wait = self.wait.as_mut().expect("asking about an existing wait");
        wait.state = State::Expired;
        let id = wait
            .question
            .get_or_insert_with(crate::session::Session::new_id);
        if !self.questions.contains(id) {
            self.questions.push(id.clone());
        }
    }

    pub fn owner_acted(&mut self) {
        if let Some(wait) = &mut self.wait {
            wait.wakes = 0;
        }
    }

    pub(crate) fn set_wait(&mut self, mut next: Wait) -> Result<()> {
        self.ensure_open()?;
        ensure!(
            self.state == "running"
                && self.runner_pid == Some(std::process::id())
                && self.task_id.as_deref() == Some(&self.id)
                && self.session_id.as_deref() == Some(&next.session),
            "This run no longer owns the task."
        );
        ensure!(!self.waiting(), "This task already has an open wait.");
        if let Some(previous) = &self.wait {
            next.wakes = previous.wakes;
            next.last_wake = previous.last_wake;
        }
        self.record("wait_set", &next.id, next.since);
        self.wait = Some(next);
        Ok(())
    }
}

#[derive(Debug)]
pub struct Claim {
    pub token: String,
    pub session: String,
}

impl WorkflowStore {
    /// Check against one board snapshot. A missing source task blocks a start,
    /// but cannot hide a deadline. Persist the question id before publishing
    /// it so a retry after a failed write still publishes only one question.
    pub fn check_wait(
        &self,
        listed: &Workflow,
        questions: &QuestionStore,
        board: &Value,
        now: DateTime<Utc>,
        may_start: bool,
        notify: impl FnOnce(Notification),
    ) -> Result<Option<Claim>> {
        let Some(old) = listed.wait.as_ref() else {
            return Ok(None);
        };
        let task = &listed.id;
        let released = old.wakes > 0 && owner_released(listed, old);
        let _lock = questions.lock()?;
        let mut claim = None;
        let mut publish = false;
        let updated = self.update(task, |w| {
            if w.runner_pid.is_some_and(crate::process_alive) || w.task_id.as_ref() != Some(task) {
                return Ok(());
            }
            if !w
                .wait
                .as_ref()
                .is_some_and(|a| a.id == old.id && a.since == old.since && a.needs_check())
            {
                return Ok(());
            }
            let source = status(board, task);
            if w.closed_at.is_some() || source.is_some_and(crate::closure::is_closed_status) {
                w.cancel_wait();
            }
            // If the owner answer reached disk but the workflow write
            // failed, apply it before acting on the event.
            if let Some(id) = w.wait.as_ref().and_then(|a| a.question.as_ref()) {
                if questions.exists(id)? {
                    let q = questions.get(id)?;
                    ensure!(
                        q.kind == QuestionKind::Wait
                            && q.id == *id
                            && q.task_id.as_ref() == Some(task),
                        "Wrong wait question"
                    );
                    if q.status == crate::questions::ANSWERED {
                        apply_answer(w, &q, now)?;
                    } else if matches!(
                        q.status.as_str(),
                        crate::questions::DISMISSED | crate::questions::ABANDONED
                    ) {
                        // The ask is gone and will not be made again, so a
                        // wait left open would claim an ask nobody can see.
                        w.cancel_wait();
                    }
                }
            }
            let wait = w.wait.as_mut().context("Missing wait")?;
            if wait.state == State::Fired && wait.claim.is_some() {
                // Older records have a check time but no separate claim time.
                let at = *wait
                    .claimed_at
                    .get_or_insert_with(|| wait.checked.as_ref().map_or(now, |c| c.at));
                if now - at < CLAIM_TIMEOUT {
                    return Ok(());
                }
                wait.clear_claim();
                wait.state = State::Waiting;
                w.state = "waiting".into();
                w.runner_pid = None;
            }
            if !wait.open() {
                withdraw(questions, wait)?;
                return Ok(());
            }
            if released && wait.last_wake == old.last_wake {
                wait.wakes = 0;
            }

            let result = wait.check(now, board);
            wait.checked = Some(Check { at: now, result });
            if wait.kind == Kind::Unknown {
                wait.observed = false;
            } else {
                wait.observed |= result == ResultOfCheck::Fired;
            }
            let ready = wait.go_ahead || wait.observed;
            let capped = ready && wait.wakes >= MAX_WAKES;
            if capped
                || wait.refusals >= MAX_REFUSALS
                || (!ready
                    && (now >= wait.deadline
                        || wait.problem_checks >= PROBLEM_CHECKS
                        || wait.question.is_some()))
            {
                w.ask_about_wait();
                publish = true;
                return Ok(());
            }
            if !ready {
                return Ok(());
            }
            withdraw(questions, wait)?;
            wait.state = State::Waiting;
            if !may_start || source.is_none() || w.session_id.as_ref() != Some(&wait.session) {
                return Ok(());
            }
            let token = uuid::Uuid::new_v4().to_string();
            wait.state = State::Fired;
            wait.claim = Some(token.clone());
            wait.claimed_at = Some(now);
            claim = Some(Claim {
                token,
                session: wait.session.clone(),
            });
            Ok(())
        })?;
        if publish {
            Self::publish_wait(updated, questions, now, notify)?;
        }
        Ok(claim)
    }

    // Caller holds the question lock across the workflow decision and publication.
    fn publish_wait(
        updated: Workflow,
        questions: &QuestionStore,
        now: DateTime<Utc>,
        notify: impl FnOnce(Notification),
    ) -> Result<()> {
        let task = &updated.id;
        let wait = updated.wait.context("missing wait")?;
        let id = wait.question.as_deref().context("missing wait question")?;
        let q = wait.question(id, task, now);
        if questions.exists(id)? {
            let mut stored = questions.get(id)?;
            if stored.is_open() && (stored.question != q.question || stored.options != q.options) {
                stored.question = q.question;
                stored.options = q.options;
                questions.put(&stored)?;
            }
        } else {
            questions.put(&q)?;
            let note = Notification {
                id: format!("wait:{id}"),
                at: now,
                source: Source::Task,
                started_by: StartedBy::FollowUp,
                name: task.clone(),
                conclusion: crate::conclusion::Conclusion::NeedsYou,
                session: Some(wait.session),
                question: Some(q.id),
                staged: false,
            };
            notify(note);
        }
        Ok(())
    }

    pub fn answer_wait(
        &self,
        questions: &QuestionStore,
        id: &str,
        answer: &str,
        now: DateTime<Utc>,
    ) -> Result<()> {
        // The answer is the durable decision. A failed question write
        // must never authorize a run. The next check can replay the
        // decision if this process stops between the two writes.
        let q = questions.answer_with(id, answer, |q| {
            ensure!(q.kind == QuestionKind::Wait, "This is not a wait question.");
            choice(q, answer)?;
            let w = self.get(q.task_id.as_deref().context("missing task")?)?;
            w.ensure_open()?;
            ensure!(
                w.wait.is_some_and(
                    |a| a.state == State::Expired && a.question.as_ref() == Some(&q.id)
                ),
                "This wait is no longer open."
            );
            Ok(())
        })?;
        self.update(q.task_id.as_deref().context("missing task")?, |w| {
            apply_answer(w, &q, now)
        })?;
        Ok(())
    }

    pub fn claimed_wait(&self, task: &str, session: &str, token: &str) -> Result<Wait> {
        let w = self.get(task)?;
        w.ensure_open()?;
        w.wait
            .filter(|a| a.owns_claim(session, token))
            .context("This wait no longer owns a wake.")
    }

    pub fn begin_wake(&self, task: &str, run: &str, token: &str, now: DateTime<Utc>) -> Result<()> {
        self.update(task, |w| {
            w.ensure_open()?;
            ensure!(
                w.run_id.as_deref() == Some(run)
                    && w.state == "running"
                    && w.started_by == StartedBy::FollowUp,
                "Run superseded"
            );
            let wait = w
                .wait
                .as_mut()
                .filter(|a| {
                    w.session_id
                        .as_deref()
                        .is_some_and(|session| a.owns_claim(session, token))
                })
                .context("Wake superseded")?;
            wait.clear_claim();
            ensure!(
                wait.wakes < MAX_WAKES,
                "The owner must decide before another wake."
            );
            wait.refusals = 0;
            wait.wakes += 1;
            wait.last_wake = Some(now);
            Ok(())
        })?;
        Ok(())
    }

    /// A seat, pause or live writer can change between the pass and the child.
    /// These are holds, so they leave the refusal count alone.
    pub fn return_wake(&self, task: &str, token: &str) -> Result<()> {
        self.update(task, |w| {
            w.give_back(token);
            Ok(())
        })?;
        Ok(())
    }

    /// Serve and its child may both report one refusal. Only the process
    /// returning the outstanding token counts it or posts a question.
    pub fn refuse_wake(
        &self,
        task: &str,
        token: &str,
        questions: &QuestionStore,
        now: DateTime<Utc>,
        notify: impl FnOnce(Notification),
    ) -> Result<()> {
        let _lock = questions.lock()?;
        let mut publish = false;
        let updated = self.update(task, |w| {
            let busy = w.runner_pid.is_some_and(crate::process_alive);
            if let Some(wait) = w.give_back(token) {
                if !busy {
                    wait.refusals = wait.refusals.saturating_add(1);
                    if wait.refusals >= MAX_REFUSALS {
                        w.ask_about_wait();
                        publish = true;
                    }
                }
            }
            Ok(())
        })?;
        if publish {
            Self::publish_wait(updated, questions, now, notify)?;
        }
        Ok(())
    }
}

fn choice(q: &Question, answer: &str) -> Result<&'static str> {
    [KEEP, GO, CONTINUE, STOP]
        .into_iter()
        .find(|s| s.eq_ignore_ascii_case(answer.trim()) && q.options.iter().any(|o| o == s))
        .with_context(|| format!("Choose one of {}", q.options.join(" | ")))
}

fn apply_answer(w: &mut Workflow, q: &Question, now: DateTime<Utc>) -> Result<()> {
    let Some(wait) = w
        .wait
        .as_mut()
        .filter(|a| a.state == State::Expired && a.question.as_ref() == Some(&q.id))
    else {
        return Ok(());
    };
    wait.wakes = 0;
    wait.refusals = 0;
    wait.problem = None;
    wait.problem_checks = 0;
    wait.question = None;
    wait.state = State::Waiting;
    match choice(q, q.answer.as_deref().context("Missing wait answer")?)? {
        KEEP => {
            wait.deadline = now + (wait.deadline - wait.since);
            wait.since = now;
            wait.checked = None;
            wait.observed = false;
        }
        GO | CONTINUE => wait.go_ahead = true,
        _ => w.cancel_wait(),
    }
    Ok(())
}

pub(crate) fn withdraw(questions: &QuestionStore, wait: &mut Wait) -> Result<()> {
    if let Some(id) = wait.question.take() {
        if questions.exists(&id)? {
            let mut q = questions.get(&id)?;
            ensure!(
                q.id == id && q.kind == QuestionKind::Wait,
                "invalid wait question"
            );
            if q.is_open() {
                q.status = crate::questions::WITHDRAWN.into();
                questions.put(&q)?;
            }
        }
    }
    Ok(())
}

fn owner_released(w: &Workflow, wait: &Wait) -> bool {
    use crate::outbox::OutboxStore;
    let Some(last) = wait.last_wake else {
        return false;
    };
    if w.outbox.is_empty() {
        return false;
    }
    let Some(root) = w
        .outbox_root
        .clone()
        .or_else(|| OutboxStore::default_root().ok())
    else {
        return false;
    };
    if !root.is_dir() {
        return false;
    }
    let Ok(store) = OutboxStore::open(root) else {
        return false;
    };
    w.outbox.iter().any(|id| {
        store.item_exact(id).ok().flatten().is_some_and(|item| {
            item.session_id.as_deref() == Some(&wait.session)
                && item.resolved_by() == crate::closure::Actor::Owner
                && item.delivery_confirmed()
                && item
                    .resolved_at
                    .as_deref()
                    .and_then(|s| s.parse::<DateTime<Utc>>().ok())
                    .is_some_and(|at| at > last)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{CancelReason, StopCause};
    use crate::conclusion::{Conclusion, Facts};
    use crate::questions::ParkingAsker;
    use crate::tool::{ask::Asker, wait_for::WaitFor, Tool, ToolCtx};
    use serde_json::json;
    use std::sync::Arc;

    struct Fixture {
        dir: crate::testdir::TestDir,
        store: WorkflowStore,
        questions: Arc<QuestionStore>,
        now: DateTime<Utc>,
    }

    fn input(now: DateTime<Utc>) -> Value {
        json!({"kind":"task","what":"task-lantern","then":"Count the crates.","deadline":now + Duration::days(2)})
    }

    fn board(status: &str) -> Value {
        json!({"items":[{"id":"task-box","status":"waiting"},{"id":"task-lantern","status":status}]})
    }

    impl Fixture {
        fn new() -> Self {
            let dir = crate::testdir::TestDir::new("waits");
            let store = WorkflowStore::at(dir.join("workflows"));
            let questions = Arc::new(QuestionStore::open(dir.join("questions")).unwrap());
            Self {
                dir,
                store,
                questions,
                now: Utc::now(),
            }
        }
        fn launch(&self, by: StartedBy) -> crate::workflow::WorkflowRun {
            self.store
                .start_task(
                    "task-box",
                    "Crates",
                    "session-lamp",
                    &self.dir,
                    by,
                    self.now,
                )
                .unwrap()
        }
        fn wait(&self) -> Wait {
            Wait::parse(
                input(self.now),
                "task-box",
                "session-lamp",
                Taint {
                    private: false,
                    untrusted: true,
                },
                self.now,
            )
            .unwrap()
        }
        fn park(&self, run: &crate::workflow::WorkflowRun) -> Workflow {
            self.store
                .update("task-box", |w| w.set_wait(self.wait()))
                .unwrap();
            self.store
                .finish_task("task-box", run.run_id(), false, vec![], vec![], self.now)
                .unwrap()
        }
        fn row(&self) -> Workflow {
            self.store.get("task-box").unwrap()
        }
        fn pass(&self, board: &Value) -> Option<Claim> {
            self.store
                .check_wait(&self.row(), &self.questions, board, self.now, true, |_| {})
                .unwrap()
        }
    }

    #[test]
    fn old_workflows_stay_small_and_unknown_events_reach_the_deadline() {
        let mut f = Fixture::new();
        let run = f.launch(StartedBy::Owner);
        let wire = serde_json::to_value(f.row()).unwrap();
        assert!(wire.get("wait").is_none());
        let old: Workflow = serde_json::from_value(wire).unwrap();
        assert!(!old.waiting());
        let mut wire = serde_json::to_value(f.park(&run)).unwrap();
        wire["wait"]["kind"] = json!("future_event");
        wire["wait"]["taint"] = json!({"private":false});
        let w: Workflow = serde_json::from_value(wire).unwrap();
        f.store
            .update("task-box", |row| {
                row.wait = w.wait;
                Ok(())
            })
            .unwrap();
        f.now += Duration::days(3);
        let mut notes = vec![];
        for _ in 0..2 {
            assert!(f
                .store
                .check_wait(&f.row(), &f.questions, &board("done"), f.now, true, |n| {
                    notes.push(n)
                })
                .unwrap()
                .is_none());
        }
        assert_eq!(notes.len(), 1);
        let wait = f.row().wait.unwrap();
        assert_eq!(wait.kind, Kind::Unknown);
        assert!(wait.line().contains("cannot check"));
        let items = f.questions.open_items().unwrap();
        assert_eq!(items.len(), 1);
        assert!(items[0].taint.untrusted);
        assert!(items[0].question.contains("cannot check"));
        assert_eq!(items[0].options, [KEEP, GO, STOP]);
        assert_eq!(notes[0].question.as_ref(), Some(&items[0].id));
    }

    #[test]
    fn typed_inputs_dates_and_missing_board_evidence() {
        let f = Fixture::new();
        let now = f.now;
        let parse = |v| Wait::parse(v, "task-box", "session-lamp", Taint::default(), now);
        for (key, bad) in [
            ("kind", json!("reply")),
            ("what", json!("task-box")),
            ("what", json!("../a")),
            ("then", json!("a\nb")),
            ("deadline", Value::Null),
            ("deadline", json!(now)),
            (
                "deadline",
                json!(now + Duration::days(90) + Duration::seconds(1)),
            ),
            ("extra", json!(true)),
        ] {
            let mut v = input(now);
            v[key] = bad;
            assert!(parse(v).is_err(), "{key}");
        }
        let mut v = input(now);
        v["deadline"] = json!(now + Duration::days(90));
        v["kind"] = json!("date");
        assert!(parse(v.clone()).is_err());
        v["what"] = json!(now + Duration::days(1));
        let mut date = parse(v).unwrap();
        assert_eq!(date.check(now, &Value::Null), ResultOfCheck::NotYet);
        assert_eq!(
            date.check(now + Duration::days(1), &Value::Null),
            ResultOfCheck::Fired
        );
        for missing in [
            Value::Null,
            board("other"),
            json!({"items":[],"truncated":true}),
        ] {
            assert_eq!(f.wait().check(now, &missing), ResultOfCheck::CannotCheck);
        }
        assert_eq!(f.wait().check(now, &board("next")), ResultOfCheck::NotYet);
    }

    #[tokio::test]
    async fn wait_for_saves_before_stopping_and_never_parks_a_question() {
        let f = Fixture::new();
        let run = f.launch(StartedBy::Owner);
        let asker = Arc::new(ParkingAsker::new(
            f.questions.clone(),
            "session-lamp",
            Some("task-box".into()),
        ));
        let tool = WaitFor::new(asker.clone(), f.store.clone());
        let ctx = ToolCtx {
            taint: Some(Taint {
                private: true,
                untrusted: false,
            }),
            cancel: Some(Default::default()),
            cancel_reason: Some(Default::default()),
            ..Default::default()
        };
        let bad = WaitFor::new(asker.clone(), WorkflowStore::at(f.dir.join("missing")));
        assert!(bad.call(input(f.now), &ctx).await.unwrap().is_error);
        assert!(!ctx.cancel.as_ref().unwrap().is_cancelled());
        assert!(!tool.call(input(f.now), &ctx).await.unwrap().is_error);
        assert!(ctx.cancel.unwrap().is_cancelled());
        assert_eq!(
            *ctx.cancel_reason.unwrap().lock().unwrap(),
            Some(CancelReason::Waiting)
        );
        assert!(asker.waiting());
        assert!(asker.parked().is_empty());
        let _ = asker.ask("Which box?", &[]).await;
        assert!(f.questions.open_items().unwrap().is_empty());
        assert!(f
            .store
            .update("task-box", |w| w.set_wait(f.wait()))
            .is_err());
        let w = f
            .store
            .finish_task("task-box", run.run_id(), false, vec![], vec![], f.now)
            .unwrap();
        assert_eq!(w.state, "waiting");
        assert_eq!(w.wait.unwrap().taint, ctx.taint.unwrap());
        let end = Facts {
            stop_cause: Some(StopCause::from(CancelReason::Waiting)),
            ..Default::default()
        }
        .conclusion();
        assert_eq!(end, Conclusion::Waiting);
        assert!(!end.interrupts());
    }

    #[test]
    fn unknown_wait_state_is_closed_but_readable() {
        let f = Fixture::new();
        let mut wire = serde_json::to_value(f.park(&f.launch(StartedBy::Owner))).unwrap();
        wire["wait"]["state"] = json!("suspended");
        let w: Workflow = serde_json::from_value(wire).unwrap();
        let wait = w.wait.unwrap();
        assert!(!wait.open() && !wait.needs_check());
        assert_eq!(serde_json::to_value(wait.state).unwrap(), "unknown");
        assert!(wait.line().starts_with("Unknown"));
    }

    #[test]
    fn owner_chat_resets_the_chain_and_only_a_different_session_ends_the_wait() {
        let f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        f.store
            .update("task-box", |w| {
                w.wait.as_mut().unwrap().wakes = 4;
                Ok(())
            })
            .unwrap();
        let chat = f.launch(StartedBy::Owner);
        let w = f
            .store
            .finish_task("task-box", chat.run_id(), false, vec![], vec![], f.now)
            .unwrap();
        assert_eq!(w.state, "waiting");
        assert_eq!(w.wait.unwrap().wakes, 0);
        let _fresh = f
            .store
            .start_task(
                "task-box",
                "Crates",
                "new-session",
                &f.dir,
                StartedBy::Owner,
                f.now,
            )
            .unwrap();
        assert_eq!(f.row().wait.unwrap().state, State::Cancelled);
    }

    #[test]
    fn stale_claim_is_replaced_only_without_a_live_runner_and_the_late_child_is_refused() {
        let mut f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        let old = f.pass(&board("done")).unwrap();
        let claimed = f.row().wait.unwrap();
        assert!(claimed.needs_check());
        assert_eq!(claimed.claimed_at, Some(f.now));
        f.now += Duration::seconds(299);
        assert!(f.pass(&board("done")).is_none());
        let runner = f.launch(StartedBy::FollowUp);
        f.now += Duration::seconds(1);
        assert!(f.pass(&board("done")).is_none());
        f.store
            .claimed_wait("task-box", &old.session, &old.token)
            .unwrap();
        drop(runner);
        let fresh = f.pass(&board("next")).unwrap();
        assert_ne!(fresh.token, old.token);
        let child = f.launch(StartedBy::FollowUp);
        assert!(f
            .store
            .begin_wake("task-box", child.run_id(), &old.token, f.now)
            .is_err());
        f.store
            .begin_wake("task-box", child.run_id(), &fresh.token, f.now)
            .unwrap();
        drop(child);
        f.now += Duration::minutes(6);
        assert!(!f.row().wait.unwrap().needs_check());
        assert!(f.pass(&board("done")).is_none());
    }

    #[test]
    fn ten_refusals_ask_once_and_held_passes_do_not_count() {
        let f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        for _ in 0..12 {
            assert!(f
                .store
                .check_wait(&f.row(), &f.questions, &board("done"), f.now, false, |_| {})
                .unwrap()
                .is_none());
        }
        assert!(f
            .row()
            .wait
            .unwrap()
            .start_notice()
            .unwrap()
            .contains("after the event"));
        let held = f.pass(&board("done")).unwrap();
        f.store.return_wake("task-box", &held.token).unwrap();
        let busy = f.pass(&board("done")).unwrap();
        let chat = f.launch(StartedBy::Owner);
        f.store
            .refuse_wake("task-box", &busy.token, &f.questions, f.now, |_| {
                panic!("live runner")
            })
            .unwrap();
        f.store
            .finish_task("task-box", chat.run_id(), false, vec![], vec![], f.now)
            .unwrap();
        assert_eq!(f.row().wait.unwrap().refusals, 0);
        let mut notes = Vec::new();
        for _ in 0..10 {
            assert!(f.questions.open_items().unwrap().is_empty());
            let c = f.pass(&board("done")).unwrap();
            f.store
                .refuse_wake("task-box", &c.token, &f.questions, f.now, |n| notes.push(n))
                .unwrap();
            f.store
                .refuse_wake("task-box", &c.token, &f.questions, f.now, |n| notes.push(n))
                .unwrap();
        }
        assert_eq!(notes.len(), 1);
        assert_eq!(f.questions.open_items().unwrap().len(), 1);
        assert!(f.pass(&board("done")).is_none());
        let qs = f.questions.open_items().unwrap();
        assert_eq!(qs.len(), 1);
        let q = &qs[0];
        assert!(
            q.question.contains("event happened") && q.question.contains("could not be continued")
        );
        assert_eq!(q.options, ["Go on", STOP]);
        for bad in [KEEP, GO] {
            assert!(f
                .store
                .answer_wait(&f.questions, &q.id, bad, f.now)
                .is_err());
        }
        f.store
            .answer_wait(&f.questions, &q.id, "Go on", f.now)
            .unwrap();
        assert_eq!(f.row().wait.unwrap().refusals, 0);
        let c = f.pass(&board("next")).unwrap();
        f.store
            .refuse_wake("task-box", &c.token, &f.questions, f.now, |_| {})
            .unwrap();
        let c = f.pass(&board("next")).unwrap();
        let run = f.launch(StartedBy::FollowUp);
        f.store
            .begin_wake("task-box", run.run_id(), &c.token, f.now)
            .unwrap();
        assert_eq!(f.row().wait.unwrap().refusals, 0);
    }

    #[test]
    fn three_readable_checks_ask_early_about_a_dropped_or_missing_task() {
        for (problem, why) in [
            (board("dropped"), "dropped"),
            (
                json!({"items":[{"id":"task-box","status":"waiting"}]}),
                "missing",
            ),
        ] {
            let f = Fixture::new();
            f.park(&f.launch(StartedBy::Owner));
            for snapshot in [
                &problem,
                &problem,
                &board("next"),
                &problem,
                &Value::Null,
                &json!({"items":[],"truncated":true}),
                &json!({}),
                &problem,
            ] {
                assert!(f.pass(snapshot).is_none());
                assert!(f.questions.open_items().unwrap().is_empty());
            }
            assert!(f.pass(&problem).is_none());
            let q = f.questions.open_items().unwrap().pop().unwrap();
            assert!(
                q.question.contains(why) && !q.question.contains("deadline passed"),
                "{}",
                q.question
            );
            assert_eq!(q.options, [KEEP, GO, STOP]);
            assert!(f
                .store
                .answer_wait(&f.questions, &q.id, "Go on", f.now)
                .is_err());
            f.store
                .answer_wait(&f.questions, &q.id, KEEP, f.now)
                .unwrap();
            f.pass(&problem);
            assert!(f.questions.open_items().unwrap().is_empty());
            f.pass(&problem);
            f.pass(&problem);
            assert_eq!(f.questions.open_items().unwrap().len(), 1);
            assert!(f.pass(&board("done")).is_some());
            assert!(f.questions.open_items().unwrap().is_empty());
        }
    }

    #[test]
    fn two_passes_claim_once_and_a_late_return_cannot_undo_the_next_claim() {
        let f = Fixture::new();
        let listed = f.park(&f.launch(StartedBy::Owner));
        let other = WorkflowStore::at(f.dir.join("workflows"));
        let claim = f.pass(&board("done")).unwrap();
        assert_eq!(
            other.get("task-box").unwrap().wait.unwrap().state,
            State::Fired
        );
        assert!(other
            .check_wait(&listed, &f.questions, &board("done"), f.now, true, |_| {})
            .unwrap()
            .is_none());
        f.store.return_wake("task-box", &claim.token).unwrap();
        let next = f.pass(&board("done")).unwrap();
        f.store.return_wake("task-box", &claim.token).unwrap();
        assert!(f.pass(&board("done")).is_none());
        assert!(f
            .store
            .claimed_wait("task-box", "other", &next.token)
            .is_err());
        let wait = f
            .store
            .claimed_wait("task-box", &next.session, &next.token)
            .unwrap();
        let mut taint = Taint {
            private: true,
            untrusted: false,
        };
        let seed = wait.opening(&mut taint);
        assert!(taint.trifecta_armed());
        assert!(crate::agent::is_harness_voice(&seed) && crate::agent::is_continuing_seed(&seed));
        assert!(seed.contains("\"Count the crates.\""));
    }

    #[test]
    fn unanswered_deadlines_are_withdrawn_when_the_event_arrives() {
        let mut f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        f.now += Duration::days(2);
        assert!(f.pass(&Value::Null).is_none());
        let q = f.questions.open_items().unwrap().pop().unwrap();
        assert!(q.question.contains("cannot check") && q.question.contains("task-lantern"));
        assert!(f.pass(&board("done")).is_some());
        assert!(f.questions.open_items().unwrap().is_empty());
        assert_eq!(f.questions.get(&q.id).unwrap().status, "withdrawn");
        assert!(f
            .store
            .answer_wait(&f.questions, &q.id, STOP, f.now)
            .is_err());
    }

    #[test]
    fn dismissing_or_abandoning_the_question_ends_the_wait() {
        for dismiss in [true, false] {
            let mut f = Fixture::new();
            f.park(&f.launch(StartedBy::Owner));
            f.now += Duration::days(2);
            assert!(f.pass(&board("next")).is_none());
            let id = f.questions.open_items().unwrap().pop().unwrap().id;
            if dismiss {
                f.questions.dismiss(&id).unwrap();
            } else {
                f.questions.abandon(&id).unwrap();
            }
            assert!(f.pass(&board("done")).is_none(), "no start after it");
            let row = f.row();
            assert!(!row.waiting() && row.state == "awaiting_owner");
            assert!(!row.wait.unwrap().needs_check());
            assert!(f.questions.open_items().unwrap().is_empty());
        }
    }

    #[test]
    fn deadline_answers_extend_stop_or_queue_a_single_continuation() {
        for choice in [KEEP, STOP, GO] {
            let mut f = Fixture::new();
            f.park(&f.launch(StartedBy::Owner));
            f.now += Duration::days(3);
            assert!(f.pass(&board("working")).is_none());
            let q = f.questions.open_items().unwrap().pop().unwrap();
            assert!(f
                .store
                .answer_wait(&f.questions, &q.id, "maybe", f.now)
                .is_err());
            f.store
                .answer_wait(&f.questions, &q.id, choice, f.now)
                .unwrap();
            assert!(f
                .store
                .answer_wait(&f.questions, &q.id, choice, f.now)
                .is_err());
            let wait = f.row().wait.unwrap();
            let claim = f.pass(&board("next"));
            assert_eq!(claim.is_some(), choice == GO);
            match choice {
                KEEP => assert_eq!(wait.deadline, f.now + Duration::days(2)),
                STOP => assert_eq!(wait.state, State::Cancelled),
                _ => assert!(wait
                    .opening(&mut Taint::default())
                    .contains("did not happen")),
            }
            assert!(f.pass(&board("next")).is_none());
        }
    }

    #[test]
    fn five_successive_wakes_offer_only_go_on_or_stop_before_a_sixth() {
        let f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        for n in 1..=MAX_WAKES {
            let claim = f.pass(&board("done")).unwrap();
            let run = f.launch(StartedBy::FollowUp);
            f.store
                .begin_wake("task-box", run.run_id(), &claim.token, f.now)
                .unwrap();
            f.store.return_wake("task-box", &claim.token).unwrap();
            assert_eq!(f.park(&run).wait.unwrap().wakes, n);
        }
        assert!(f.pass(&board("done")).is_none());
        assert!(f.questions.open_items().unwrap()[0]
            .question
            .contains("five"));
        let q = &f.questions.open_items().unwrap()[0];
        assert_eq!(q.options, ["Go on", STOP]);
        assert!(q.question.contains("event happened"));
        assert!(f
            .store
            .answer_wait(&f.questions, &q.id, KEEP, f.now)
            .is_err());
        f.store
            .answer_wait(&f.questions, &q.id, STOP, f.now)
            .unwrap();
        assert_eq!(f.row().wait.unwrap().state, State::Cancelled);
    }

    #[test]
    fn a_committed_stop_survives_a_crash_before_the_workflow_write() {
        let mut f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        f.now += Duration::days(2);
        assert!(f.pass(&board("next")).is_none());
        let q = f.questions.open_items().unwrap().pop().unwrap();
        assert!(!q.question.contains("cannot check"));
        f.pass(&Value::Null);
        assert!(f
            .questions
            .get(&q.id)
            .unwrap()
            .question
            .contains("cannot check"));
        f.questions.answer(&q.id, STOP).unwrap();
        assert!(f.pass(&board("done")).is_none());
        assert_eq!(f.row().wait.unwrap().state, State::Cancelled);
    }

    #[test]
    fn only_a_confirmed_owner_release_since_the_last_wake_breaks_the_chain() {
        use crate::closure::Actor;
        use crate::outbox::{OutboxKind, OutboxStore, Provenance};
        let f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        let store = OutboxStore::open(f.dir.join("outbox")).unwrap();
        let stage = || {
            store
                .stage(
                    "send_lamps",
                    OutboxKind::Message,
                    json!({}),
                    Taint::default(),
                    Provenance {
                        session_id: Some("session-lamp".into()),
                        ..Default::default()
                    },
                )
                .unwrap()
        };
        for by in [Actor::Unknown, Actor::Owner] {
            let item = stage();
            store.begin_delivery(&item.id).unwrap();
            store.resolve(&item.id, "sent", None, by).unwrap();
            f.store
                .update("task-box", |w| {
                    w.outbox_root = Some(store.root().into());
                    w.outbox = vec![item.id];
                    let wait = w.wait.as_mut().unwrap();
                    wait.wakes = MAX_WAKES;
                    wait.last_wake = Some(f.now - Duration::days(1));
                    Ok(())
                })
                .unwrap();
            assert_eq!(f.pass(&board("done")).is_some(), by == Actor::Owner);
        }
        assert!(f.questions.open_items().unwrap().is_empty());
    }

    #[test]
    fn closing_dropping_and_cancelling_end_a_wait() {
        for status in ["done", "dropped", "cancelled"] {
            let f = Fixture::new();
            f.park(&f.launch(StartedBy::Owner));
            let mut b = board("done");
            if status == "cancelled" {
                f.store
                    .update("task-box", |w| {
                        w.closed_at = Some(f.now);
                        w.state = status.into();
                        Ok(())
                    })
                    .unwrap();
            } else {
                b["items"][0]["status"] = json!(status)
            }
            assert!(f.pass(&b).is_none());
            assert_eq!(f.row().wait.unwrap().state, State::Cancelled);
        }
    }
}
