//! Tasks → Background: every unattended run in one place
//! (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Tasks → Background, ruling B1).
//!
//! This view lists and links. The board still owns Stop, Review owns
//! answers and a workflow owns dismissal. The browser skips its board
//! and question requests here. Instead this endpoint shares `board::polled_board`
//! with /api/asks (one CLI child with a 30-second timeout, behind the
//! same feature gate), reads open questions and live markers once and
//! joins at most `TASK_ROWS` workflows and transcripts by exact filename.
//! No graph schema, prefix searches or per-card children.
//!
//! **Each section carries its own answer.** `{"rows": […]}`, `{"error": …}`,
//! or — jobs only — `{"unavailable": …}`. One unreadable store never blanks
//! the others, and none of them renders its own failure as an empty list:
//! "nothing ran" and "I could not look" are opposite findings (doctor's
//! dash-never-zero rule). A Mac runs these jobs under launchd, so there the
//! jobs section says it cannot read them, never "no jobs".
//!
//! **Other reads.** One ledger tail scan, one trigger marker-directory
//! read, one trigger file per schedule shown, one workflow-store listing,
//! and up to two `systemctl` calls (the timer list, then every service's
//! state at once), each under a timeout —
//! plus, per row, one question-store read for each `waiting` trigger row
//! (at most `TRIGGER_ROWS`), one transcript read for each failed trigger row
//! (its ledger row carries no reading of its taint) and for each `ok` row
//! whose counts show a refused call or do not say (to name the guard; a
//! row refused nothing opens no file), and one for each woken
//! follow-up in the seven-day window, as the board's run summaries read
//! theirs.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::Path;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Serialize;

use mecha_core::agent::{StopCause, Taint};
use mecha_core::conclusion::{Conclusion, Ending, Turn};
use mecha_core::notification::StartedBy;
use mecha_core::questions::QuestionStore;
use mecha_core::runmarker::Live;
use mecha_core::session::{call::BlockedBy, Session};
use mecha_core::trigger::{RunRecord, RunStatus, TriggerStore};
use mecha_core::workflow::{
    Workflow, WorkflowStore, FOLLOW_UP_ANSWERED, FOLLOW_UP_ASKED, FOLLOW_UP_FAILED,
    FOLLOW_UP_NOT_WOKEN, FOLLOW_UP_WOKEN,
};

type St = State<super::WebState>;

/// How far back the view looks. Longer history is `mecha trigger show
/// <name>`'s, and the workflow card's.
pub(super) const WINDOW: chrono::Duration = chrono::Duration::days(7);

/// The most trigger rows one answer carries. A five-minute trigger writes
/// two thousand rows a week; the newest are the ones worth reading, and the
/// section says when it stopped short (`truncated`) rather than implying it
/// showed everything.
pub(super) const TRIGGER_ROWS: usize = 200;

/// The most task rows one answer joins to a workflow and a transcript. The
/// cap keeps the first rows of the board's own listing, so which runs
/// survive it is the board's order: if that listing were ever oldest-first,
/// the cap would drop the newest runs. `truncated` says the cap was hit.
const TASK_ROWS: usize = 200;

/// How long either `systemctl` call may take before the section says so.
const SYSTEMCTL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// One section's answer: rows, or why there are none to show.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(untagged)]
pub(super) enum Section<T> {
    Rows {
        rows: Vec<T>,
        /// Ledger rows or run markers that could not be read — each of
        /// which may be a run this list does not show.
        #[serde(skip_serializing_if = "is_zero")]
        unreadable: usize,
        /// The list stopped at its cap; older rows exist.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        truncated: bool,
    },
    /// The store exists and could not be read.
    Error { error: String },
    /// There is nothing on this machine to ask (jobs only): no `systemctl`,
    /// or no user session bus.
    Unavailable { unavailable: String },
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl<T> Section<T> {
    fn rows(rows: Vec<T>) -> Self {
        Section::Rows {
            rows,
            unreadable: 0,
            truncated: false,
        }
    }

    pub(super) fn error(why: impl Into<String>) -> Self {
        Section::Error { error: why.into() }
    }
}

/// Where an assistant run stands. A closed set, and `Unknown` is a real
/// answer: a status this build cannot name, or a record that says too
/// little — never shown as done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RunState {
    Running,
    Waiting,
    Done,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    Trigger,
    Task,
    FollowUp,
}

/// One assistant run.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub(super) struct RunRow {
    pub kind: Kind,
    pub started_by: StartedBy,
    /// What it is: the schedule or task name, or the follow-up's words.
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Only for a person reading the run card. Keep the stored name intact.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mail_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mail_thread: Option<serde_json::Value>,
    pub state: RunState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<Live>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask_briefing: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub checking: bool,
    /// The session id *Open chat* resumes (`#chat/<id>`) — never a chat key,
    /// which that route would look up as a session and 404 (review of #904).
    pub session: Option<String>,
    /// The parked question, for a `waiting` row's link to Tasks → Review.
    pub question: Option<String>,
    /// Live owner decision, separate from how the run ended.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub question_dismissed: bool,
    /// What had entered the run's conversation. `None` is not recorded,
    /// which the page shows as unknown, never as clean.
    pub taint: Option<Taint>,
    /// A trigger's ledger summary, first line.
    pub summary: Option<String>,
    /// Why it failed, why it is unknown, or what became of its question.
    pub detail: Option<String>,
    /// Latest delegation of the task, even when it resumed a shared chat.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<super::results::RunResult>,
    /// The board key for a delegated run.
    pub task: Option<String>,
    /// A follow-up's workflow, for the workflow card.
    pub workflow: Option<String>,
    /// How the run ended, from its record (`mecha_core::conclusion`). It is
    /// what `state` cannot say: a `done` row whose run was cut off or
    /// refused. Absent while running, unknown on insufficient evidence.
    pub conclusion: Option<Conclusion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<BlockedBy>,
}

impl RunRow {
    fn dismissed(&mut self, id: &str) {
        self.question = Some(id.into());
        self.question_dismissed = true;
        // A parked trigger's ledger summary still says "waiting on you".
        self.summary = None;
        self.state = RunState::Done;
        self.detail = Some("You dismissed the question.".into());
    }

    // Missing evidence leaves the ledger's waiting state intact. A newer
    // closed word is unknown until we know how to display it.
    fn join_question(&mut self, questions: Option<&QuestionStore>, id: &str) {
        self.question = Some(id.into());
        let Some(q) = questions.and_then(|store| store.get(id).ok()) else {
            return;
        };
        match q.status.as_str() {
            mecha_core::questions::OPEN => return,
            mecha_core::questions::DISMISSED => return self.dismissed(id),
            mecha_core::questions::ANSWERED => {
                self.detail = Some("You answered the question in its chat.".into());
            }
            mecha_core::questions::ABANDONED => {
                self.detail = Some("you gave up on its question".into());
            }
            other => {
                self.state = RunState::Unknown;
                self.detail = Some(format!("its question is {other}"));
                return;
            }
        }
        self.state = RunState::Done;
    }

    fn set_ending(&mut self, ending: Ending) {
        self.conclusion = Some(ending.conclusion);
        self.blocked_by = ending.blocked_by;
    }

    pub(super) fn new(kind: Kind, name: String, state: RunState) -> Self {
        RunRow {
            kind,
            started_by: match kind {
                Kind::FollowUp => StartedBy::FollowUp,
                Kind::Trigger => StartedBy::Schedule,
                Kind::Task => StartedBy::Unknown,
            },
            name,
            project_id: None,
            mail_title: None,
            mail_thread: None,
            state,
            live: None,
            started_at: None,
            finished_at: None,
            retry_at: None,
            quiet: false,
            ask_briefing: None,
            checking: false,
            session: None,
            question: None,
            question_dismissed: false,
            taint: None,
            summary: None,
            detail: None,
            run_id: None,
            result: None,
            task: None,
            workflow: None,
            conclusion: None,
            blocked_by: None,
        }
    }
}

/// GET /api/background — the three kinds of runs and the system timers
/// of the last seven days. Read-only.
pub async fn list(State(state): St) -> Response {
    let now = Utc::now();
    // Store reads off the executor — a slow disk must not stall the SSE
    // streams and approval cards this process is also holding — and beside
    // the systemctl calls rather than after them.
    let (tasks, stores, history, jobs, pause) = tokio::join!(
        task_section(&state, now),
        tokio::task::spawn_blocking(move || default_stores(now)),
        tokio::task::spawn_blocking(super::results::history),
        jobs(OsStr::new("systemctl"), SYSTEMCTL_TIMEOUT),
        tokio::task::spawn_blocking(TriggerStore::paused_default),
    );
    let (mut triggers, mut follow_ups) = match stores {
        Ok(pair) => pair,
        Err(e) => (
            Section::error(format!("reading the stores: {e}")),
            Section::error(format!("reading the stores: {e}")),
        ),
    };
    // Keep the runs visible when their read state is unknown.
    let results_error = match history {
        Ok(Ok(history)) => {
            for section in [&mut triggers, &mut follow_ups] {
                if let Section::Rows { rows, .. } = section {
                    for row in rows {
                        row.result = history.result(row);
                    }
                }
            }
            history.unreadable > 0
        }
        _ => true,
    };
    Json(serde_json::json!({
        "pause": pause.unwrap_or_else(|e| Some(mecha_core::trigger::Paused::Unreadable { error: e.to_string() })),
        "results_error": results_error,
        "triggers": triggers,
        "tasks": tasks,
        "follow_ups": follow_ups,
        "jobs": jobs,
    }))
    .into_response()
}

/// The two store sections over the owner's own stores, each opened only if
/// it exists, so drawing the page never creates what it examines.
pub(super) fn default_stores(now: DateTime<Utc>) -> (Section<RunRow>, Section<RunRow>) {
    let questions = QuestionStore::open_existing_default();
    let sessions = mecha_core::session::Session::default_dir().ok();
    let triggers = match TriggerStore::default_root() {
        Ok(root) => trigger_rows(
            TriggerStore::existing_at(&root).as_ref(),
            sessions.as_deref(),
            questions.as_ref(),
            now,
        ),
        Err(e) => Section::error(format!("{e:#}")),
    };
    let follow_ups = match WorkflowStore::default_store() {
        Ok(store) => follow_up_rows(&store, sessions.as_deref(), questions.as_ref(), now),
        Err(e) => Section::error(format!("{e:#}")),
    };
    (triggers, follow_ups)
}

async fn task_section(state: &super::WebState, now: DateTime<Utc>) -> Section<RunRow> {
    if let Some(off) = state
        .gate
        .refusal(mecha_core::feature::Feature::Tasks)
        .await
    {
        return Section::error(off.sentence());
    }
    let board = match super::board::polled_board(state).await {
        Ok(board) => board,
        Err(e) => return Section::error(format!("{e:#}")),
    };
    match tokio::task::spawn_blocking(move || task_rows(&board, now)).await {
        Ok(Ok(rows)) => rows,
        Ok(Err(e)) => Section::error(format!("{e:#}")),
        Err(e) => Section::error(format!("reading task runs: {e}")),
    }
}

fn task_rows(board: &serde_json::Value, now: DateTime<Utc>) -> anyhow::Result<Section<RunRow>> {
    use anyhow::Context;
    let items = board["items"]
        .as_array()
        .context("the board returned no task list")?;
    let sessions = Session::default_dir()?;
    let store = WorkflowStore::default_store()?;
    let (live, unreadable) = crate::commands::tasks::markers()?.live_markers()?;
    let (questions, mut skipped) =
        QuestionStore::at(QuestionStore::default_root()?).items_counting()?;
    // The question store lists newest first. Keep the first per task.
    let mut open = HashMap::new();
    for q in questions.iter().filter(|q| q.is_open()) {
        if let Some(task) = q.task_id.as_deref() {
            open.entry(task).or_insert(q.id.clone());
        }
    }
    let mut rows = Vec::new();
    let mut truncated = board["truncated"].as_bool().unwrap_or(false);
    for (index, t) in items
        .iter()
        .filter(|t| t["session"].as_str().is_some_and(|s| !s.is_empty()))
        .enumerate()
    {
        if index >= TASK_ROWS {
            truncated = true;
            break;
        }
        let task = t["id"].as_str().context("a delegated task has no id")?;
        let session = t["session"].as_str().context("missing session")?;
        let workflow = match store.get(task) {
            Ok(w) => Some(w),
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
            {
                None
            }
            Err(e) => return Err(e.context("reading a task workflow")),
        };
        let run = workflow.as_ref().filter(|w| {
            w.task_id.as_deref() == Some(task) && w.session_id.as_deref() == Some(session)
        });
        let end = run.and_then(|w| {
            w.events
                .iter()
                .rev()
                .find(|e| matches!(e.kind.as_str(), "started" | "failed" | "run_finished"))
        });
        let start = run.and_then(|w| w.events.iter().rev().find(|e| e.kind == "started"));
        // A later chat turn cannot complete a task run that left no
        // outcome. Task writers finish the workflow after recording.
        let during = start.zip(end).map(|(a, b)| (a.at, b.at));
        let failure = end.filter(|e| e.kind == "failed").map(|e| e.at);
        let path = sessions.join(format!("{session}.jsonl"));
        let transcript = super::board::is_bare_path_component(session) && path.try_exists()?;
        let turn = if transcript {
            Turn::read(&path, during).unwrap_or_else(|_| {
                skipped += 1;
                Turn::default()
            })
        } else {
            Turn::default()
        };
        let held = t["waiting_on"] == crate::commands::tasks::AGENT;
        let marker = live.get(task);
        let stalled = t["stalled"] == true || (held && marker.is_none());
        let mut row = delegated_row(
            t,
            &turn,
            failure,
            open.get(task).cloned(),
            stalled,
            transcript,
        );
        if row.state == RunState::Running {
            row.live = marker
                .filter(|m| m.session.as_deref() == Some(session))
                .and_then(|m| m.live.clone());
        }
        // Older parks recorded an interruption or no outcome. A question
        // survives either, but cannot describe a later completed turn.
        let could_have_parked = matches!(
            turn.stats.as_ref().and_then(|s| s.stop_cause),
            None | Some(StopCause::Parked | StopCause::Interrupted)
        );
        if could_have_parked && !stalled && matches!(row.state, RunState::Done | RunState::Unknown)
        {
            if let Some(q) = mecha_core::questions::Question::dismissed_for_run(
                &questions,
                task,
                session,
                start.map(|e| e.at),
            ) {
                row.dismissed(&q.id);
                row.set_ending(turn.ending(false, true));
            }
        }
        row.run_id = run.and_then(|w| w.run_id.clone());
        row.started_by = run.map_or(StartedBy::Unknown, |w| w.started_by);
        let closed = matches!(t["status"].as_str(), Some("done" | "dropped"));
        if matches!(row.state, RunState::Running | RunState::Waiting)
            || row.finished_at.map_or(!closed, |at| at >= now - WINDOW)
        {
            rows.push(row);
        }
    }
    Ok(Section::Rows {
        rows,
        unreadable: skipped + unreadable,
        truncated,
    })
}

/// An open question takes priority. A dead marker and a missing outcome
/// prove no success. A workflow can positively record a failure even when
/// the loop returned no stats.
fn delegated_row(
    t: &serde_json::Value,
    turn: &Turn,
    failure: Option<DateTime<Utc>>,
    question: Option<String>,
    stalled: bool,
    transcript: bool,
) -> RunRow {
    let task = t["id"].as_str().unwrap_or_default();
    let name = t["name"].as_str().unwrap_or(task);
    let mut row = RunRow::new(Kind::Task, name.into(), RunState::Unknown);
    let source = &t["captured_from"];
    if source["kind"] == "mail" {
        row.mail_thread =
            Some(serde_json::json!({"kind":"mail","account":source["account"],"id":source["id"]}));
    }
    row.mail_title =
        crate::commands::tasks::mail_title(name, source["kind"].as_str(), source["label"].as_str());
    row.task = Some(task.into());
    row.session = t["session"].as_str().map(str::to_owned);
    row.question = question;
    row.taint = turn.taint;
    row.set_ending(turn.ending(failure.is_some(), row.question.is_some()));
    if row.question.is_some() {
        row.state = RunState::Waiting;
    } else if t["wait"]["state"] == "waiting" {
        // The last turn keeps an outcome its bell carries: a draft, a
        // refused send, or a chat turn that failed while the task waited.
        // The card says that the task also waits.
        if turn.stats.is_some() && row.conclusion.is_some_and(Conclusion::interrupts) {
            row.state = RunState::Done;
            row.finished_at = turn.stats.as_ref().and_then(|s| s.ended_at);
        } else {
            row.state = RunState::Waiting;
            row.conclusion = Some(Conclusion::Waiting);
            row.blocked_by = None;
            row.detail = t["wait"]["line"].as_str().map(str::to_owned);
        }
    } else if stalled {
        row.detail = Some("the board says mecha has it, and no run is alive".into());
        row.conclusion = Some(Conclusion::Unknown);
        row.blocked_by = None;
    } else if t["status"] == "waiting" && t["waiting_on"] == crate::commands::tasks::AGENT {
        row.state = RunState::Running;
        row.conclusion = None;
        row.blocked_by = None;
    } else if failure.is_some() {
        row.state = RunState::Failed;
        row.finished_at = failure;
    } else if let Some(stats) = &turn.stats {
        row.finished_at = stats.ended_at;
        match stats.stop_cause {
            Some(
                cause @ (StopCause::Interrupted
                | StopCause::Waiting
                | StopCause::Parked
                | StopCause::Stopped
                | StopCause::Shutdown),
            ) => {
                row.state = RunState::Done;
                row.detail = Some(cause.describe().into());
            }
            cause if stats.ended_on_failed_call || cause.is_some_and(|c| c.cut_short()) => {
                row.state = RunState::Failed;
                row.detail = Some(if stats.ended_on_failed_call {
                    "stopped on a failed call".into()
                } else {
                    cause
                        .map_or("no cause recorded", StopCause::describe)
                        .into()
                });
            }
            Some(_) => row.state = RunState::Done,
            None => row.detail = Some("no stop cause recorded".into()),
        }
    } else {
        row.detail = Some(
            if transcript {
                "no outcome recorded"
            } else {
                "its conversation is gone"
            }
            .into(),
        );
    }
    row
}

/// The first line of a ledger summary, bounded for a list.
fn first_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    const MAX: usize = 240;
    Some(if line.chars().count() > MAX {
        let mut cut: String = line.chars().take(MAX).collect();
        cut.push('…');
        cut
    } else {
        line.to_string()
    })
}

/// Scheduled triggers: runs in flight from their markers, then the ledger's
/// rows newest first over [`WINDOW`].
///
/// An absent store is no rows; one whose ledger or markers cannot be read
/// is the section's error. The ledger is read from its tail
/// (`scan_runs_rev`) and the scan stops at the first row that ended before
/// the window — rows are appended as runs finish, so that is where the
/// window ends; a torn line is skipped and counted, never fatal.
/// Skipped slots (`skipped-overlap`, `skipped-stale`) are accounting, not
/// runs, and are left out.
pub(super) fn trigger_rows(
    store: Option<&TriggerStore>,
    sessions: Option<&Path>,
    questions: Option<&QuestionStore>,
    now: DateTime<Utc>,
) -> Section<RunRow> {
    let Some(store) = store else {
        return Section::rows(Vec::new());
    };
    let cutoff = now - WINDOW;
    let (live, unreadable) = match store.markers().live_markers() {
        Ok(live) => live,
        Err(e) => return Section::error(format!("{e:#}")),
    };
    let mut rows = Vec::new();
    for (name, marker) in live {
        let mut row = RunRow::new(Kind::Trigger, name, RunState::Running);
        row.live = marker.live;
        row.checking = marker.checking;
        if marker.slot.is_none() {
            row.started_by = StartedBy::Owner;
        }
        row.started_at = Some(marker.started_at);
        row.session = marker.session;
        rows.push(row);
    }
    let mut truncated = false;
    let mut ledger = Vec::new();
    let skipped = store.scan_with_retries(now, |r, retry_at| {
        if r.finished_at.unwrap_or(r.started_at) < cutoff {
            return false;
        }
        if matches!(
            r.status,
            RunStatus::Unchanged | RunStatus::SkippedOverlap | RunStatus::SkippedStale
        ) {
            return true;
        }
        if ledger.len() >= TRIGGER_ROWS {
            truncated = true;
            return false;
        }
        let mut row = trigger_row(&r, sessions, questions);
        row.retry_at = retry_at;
        ledger.push(row);
        true
    });
    let skipped = match skipped {
        Ok(n) => n,
        Err(e) => return Section::error(format!("{e:#}")),
    };
    rows.extend(ledger);
    // Both live and finished runs take their label from the current file.
    let mut projects = HashMap::new();
    for row in &mut rows {
        let id = projects.entry(row.name.as_str()).or_insert_with(|| {
            mecha_core::trigger::Trigger::valid_name(&row.name).ok()?;
            store.get(&row.name).ok()?.project
        });
        row.project_id.clone_from(id);
    }
    Section::Rows {
        rows,
        unreadable: skipped + unreadable,
        truncated,
    }
}

/// One ledger row as the view shows it.
pub(super) fn trigger_row(
    r: &RunRecord,
    sessions: Option<&Path>,
    questions: Option<&QuestionStore>,
) -> RunRow {
    let (state, detail) = match r.status {
        RunStatus::Ok => (
            RunState::Done,
            r.notify_error
                .as_ref()
                .map(|e| format!("ran, and was not delivered: {e}")),
        ),
        RunStatus::Error => (
            RunState::Failed,
            Some(
                r.error
                    .clone()
                    .unwrap_or_else(|| "no reason recorded".into()),
            ),
        ),
        RunStatus::Waiting => (RunState::Waiting, None),
        RunStatus::Stopped => (RunState::Done, Some("Stopped while checking".into())),
        // The ledger is a wire format: a newer build's status loads as
        // `Unknown`, and nothing reads it as done.
        RunStatus::Unknown
        | RunStatus::Unchanged
        | RunStatus::SkippedOverlap
        | RunStatus::SkippedStale => (
            RunState::Unknown,
            Some("a status this build cannot name".into()),
        ),
    };
    let mut row = RunRow::new(Kind::Trigger, r.trigger.clone(), state);
    if r.manual {
        row.started_by = StartedBy::Owner;
    }
    row.started_at = Some(r.started_at);
    row.finished_at = r.finished_at;
    row.session = r.session_id.clone();
    row.question = r.question_id.clone();
    row.taint = trigger_taint(r, sessions);
    row.quiet = r.is_quiet();
    row.ask_briefing.clone_from(&r.ask_briefing);
    row.summary = first_line(&r.summary);
    row.detail = detail;
    if state == RunState::Waiting {
        match &r.question_id {
            Some(id) => row.join_question(questions, id),
            None => row.detail = Some("waiting, with no question recorded".into()),
        }
    }
    row.set_ending(r.ending_in(sessions));
    row
}

/// Woken follow-ups: workflows a follow-up was accepted into
/// (`followup::proposal_of`) that have been woken, within [`WINDOW`].
///
/// State comes from the workflow's own events after its latest
/// `follow_up_woken`: none yet is `running`, `follow_up_asked` is `waiting`
/// (or done, once the question store says it was answered or given up),
/// `follow_up_answered` is `done`, `follow_up_failed` is `failed`. A
/// follow-up the host decided never to wake (`follow_up_not_woken`) ran
/// nothing, so it is not a row — its workflow card says why. A `woken_at`
/// with neither event is `unknown`: the claim is taken before the turn
/// starts, and a record that stops there says nothing about a run.
pub(super) fn follow_up_rows(
    store: &WorkflowStore,
    sessions: Option<&Path>,
    questions: Option<&QuestionStore>,
    now: DateTime<Utc>,
) -> Section<RunRow> {
    let workflows = match store.list() {
        Ok(w) => w,
        Err(e) => return Section::error(format!("{e:#}")),
    };
    let cutoff = now - WINDOW;
    let rows = workflows
        .iter()
        .filter(|w| mecha_core::followup::proposal_of(w).is_some())
        .filter(|w| w.woken_at.is_some_and(|at| at >= cutoff))
        .filter_map(|w| follow_up_row(w, sessions, questions))
        .collect();
    Section::rows(rows)
}

/// One woken follow-up as the view shows it; `None` when it never ran.
pub(super) fn follow_up_row(
    w: &Workflow,
    sessions: Option<&Path>,
    questions: Option<&QuestionStore>,
) -> Option<RunRow> {
    let name = mecha_core::followup::wake_words(w).to_string();
    let woke = w
        .events
        .iter()
        .rposition(|e| e.kind == FOLLOW_UP_WOKEN || e.kind == FOLLOW_UP_NOT_WOKEN);
    let Some(woke) = woke else {
        let mut row = RunRow::new(Kind::FollowUp, name, RunState::Unknown);
        row.started_at = w.woken_at;
        row.session = w.session_id.clone();
        row.workflow = Some(w.id.clone());
        row.conclusion = Some(Conclusion::Unknown);
        row.detail = Some("claimed for waking, with no record of the run".into());
        return Some(row);
    };
    if w.events[woke].kind == FOLLOW_UP_NOT_WOKEN {
        return None;
    }
    let woken = &w.events[woke];
    let outcome = w.events[woke + 1..].iter().rev().find(|e| {
        matches!(
            e.kind.as_str(),
            FOLLOW_UP_ASKED | FOLLOW_UP_ANSWERED | FOLLOW_UP_FAILED
        )
    });
    let mut row = RunRow::new(Kind::FollowUp, name, RunState::Running);
    row.started_at = Some(woken.at);
    row.workflow = Some(w.id.clone());
    // The woken event's detail is the session the turn ran in; the
    // workflow's own is the fallback on a record that left it blank.
    row.session = Some(woken.detail.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| w.session_id.clone());
    if let Some(e) = outcome {
        row.finished_at = Some(e.at);
        match e.kind.as_str() {
            FOLLOW_UP_ASKED => {
                row.state = RunState::Waiting;
                row.join_question(questions, &e.detail);
            }
            FOLLOW_UP_ANSWERED => row.state = RunState::Done,
            _ => {
                row.state = RunState::Failed;
                row.detail = Some(e.detail.clone());
            }
        }
    }
    let during = row
        .finished_at
        .map(|end| (w.woken_at.unwrap_or(woken.at), end));
    let turn = sessions
        .zip(row.session.as_deref())
        .filter(|(_, id)| super::board::is_bare_path_component(id))
        .and_then(|(dir, id)| Turn::read(&dir.join(format!("{id}.jsonl")), during).ok())
        .unwrap_or_default();
    row.taint = turn.taint;
    if let Some(e) = outcome {
        row.set_ending(turn.ending(e.kind == FOLLOW_UP_FAILED, e.kind == FOLLOW_UP_ASKED));
    }
    Some(row)
}

/// What a trigger run read. A finished or cleanly parked run's ledger row
/// carries the run's taint, stamped on the way out; a run that failed —
/// before or after parking a question — (or whose
/// status this build cannot name) appended its row with the field's
/// default, which is not a reading — so its taint is its transcript's
/// checkpoints, merged with the row, and `None` (drawn *taint unknown*)
/// when the transcript has none. Unknown is never clean (review of #906;
/// `carried_block` reads the same row the same way).
fn trigger_taint(r: &RunRecord, sessions: Option<&Path>) -> Option<Taint> {
    match r.status {
        // A run that parked a question and then failed is `waiting` with its
        // error beside it (`trigger::settle`), and its taint was never
        // stamped either: only a waiting row with no error carries a
        // reading (review of #906).
        RunStatus::Ok => Some(r.taint),
        RunStatus::Waiting if r.error.is_none() => Some(r.taint),
        _ => {
            let mut taint = transcript_taint(sessions?, r.session_id.as_deref()?)?;
            taint.merge(r.taint);
            Some(taint)
        }
    }
}

/// The recorded taint of the transcript `id` in `dir`, resolved by name as
/// the board resolves it — `None` when the id is not a bare file name, the
/// transcript is gone, or it records no checkpoint.
fn transcript_taint(dir: &Path, id: &str) -> Option<Taint> {
    if !super::board::is_bare_path_component(id) {
        return None;
    }
    let path = dir.join(format!("{id}.jsonl"));
    mecha_core::session::Session::last_outcome_and_taint(&path)
        .ok()
        .and_then(|(_, taint)| taint)
}

// ---------------------------------------------------------------------------
// System timers: the machine's `mecha-*` systemd user timers (the page's
// "System timers"; the owner's schedules are listed above them)
// ---------------------------------------------------------------------------

/// Where a scheduled job stands, from its service's last run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum JobState {
    Running,
    Ok,
    Failed,
    Unknown,
}

/// One scheduled job, one line.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub(super) struct JobRow {
    pub timer: String,
    pub service: Option<String>,
    pub last_run: Option<DateTime<Utc>>,
    pub next_run: Option<DateTime<Utc>>,
    pub state: JobState,
    pub detail: Option<String>,
}

/// A `systemctl` call that did not produce output to read.
#[derive(Debug)]
enum Probe {
    /// No binary at all.
    Missing,
    /// It ran, or tried to, and did not answer.
    Failed(String),
}

/// Run `systemctl` once, killed if it takes longer than `timeout`
/// ([`SYSTEMCTL_TIMEOUT`] in serve).
///
/// The binary is a parameter so a test can hand in a stand-in script
/// (`doctor`'s `mail_rules_timer_with`); a file just written can be busy
/// for the instant another thread's fork holds its descriptor, so that one
/// error is retried briefly, as there.
async fn systemctl_run(
    systemctl: &OsStr,
    args: &[&str],
    timeout: std::time::Duration,
) -> Result<std::process::Output, Probe> {
    let mut tries = 0;
    let child = loop {
        let spawned = tokio::process::Command::new(systemctl)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn();
        match spawned {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 20 => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Probe::Missing),
            Err(e) => return Err(Probe::Failed(format!("systemctl could not start: {e}"))),
            Ok(child) => break child,
        }
    };
    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(Probe::Failed(format!("reading systemctl: {e}"))),
        Err(_) => Err(Probe::Failed(format!(
            "systemctl did not answer within {:.1}s",
            timeout.as_secs_f32()
        ))),
    }
}

/// Is this `systemctl` failure "there is no user session to ask" — a
/// machine fact, like a missing binary — rather than a broken one?
fn no_user_bus(stderr: &str) -> bool {
    let s = stderr.to_ascii_lowercase();
    s.contains("failed to connect to bus")
        || s.contains("failed to connect to user scope bus")
        || s.contains("dbus_session_bus_address")
}

fn first_stderr_line(out: &std::process::Output) -> String {
    let text = String::from_utf8_lossy(&out.stderr);
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("exited {}", out.status))
}

/// The scheduled jobs: `list-timers` for last and next, then one `show`
/// over every service for how its last run went.
pub(super) async fn jobs(systemctl: &OsStr, timeout: std::time::Duration) -> Section<JobRow> {
    let out = match systemctl_run(
        systemctl,
        &[
            "--user",
            "list-timers",
            "mecha-*",
            "--all",
            "--no-pager",
            "-o",
            "json",
        ],
        timeout,
    )
    .await
    {
        Ok(out) => out,
        Err(Probe::Missing) => {
            return Section::Unavailable {
                unavailable: "systemctl is not on this machine, so its scheduled jobs cannot be \
                              read here (a Mac runs them under launchd)"
                    .into(),
            }
        }
        Err(Probe::Failed(why)) => return Section::error(why),
    };
    if !out.status.success() {
        let why = first_stderr_line(&out);
        if no_user_bus(&why) {
            return Section::Unavailable {
                unavailable: format!("there is no systemd user session to ask ({why})"),
            };
        }
        return Section::error(format!("systemctl list-timers failed: {why}"));
    }
    let timers = match parse_timers(&out.stdout) {
        Ok(t) => t,
        Err(why) => return Section::error(why),
    };
    let services: Vec<&str> = timers
        .iter()
        .filter_map(|t| t.service.as_deref())
        .filter(|s| !s.starts_with('-'))
        .collect();
    let props: Result<HashMap<String, HashMap<String, String>>, String> = if services.is_empty() {
        Ok(HashMap::new())
    } else {
        let mut args = vec!["--user", "show", "--no-pager"];
        args.extend([
            "--property=Id,LoadState,ActiveState,Result",
            // `--` so a unit name can never read as a flag.
            "--",
        ]);
        args.extend(services.iter().copied());
        match systemctl_run(systemctl, &args, timeout).await {
            Ok(out) => {
                let blocks = parse_show(&String::from_utf8_lossy(&out.stdout));
                // A missing unit can make `show` exit nonzero while it still
                // prints every other unit's block, as `doctor`'s timer reader
                // found: keep the blocks it printed (a unit without one reads
                // unknown), and fail only when it printed none.
                if out.status.success() || !blocks.is_empty() {
                    Ok(blocks)
                } else {
                    Err(format!(
                        "systemctl show failed: {}",
                        first_stderr_line(&out)
                    ))
                }
            }
            Err(Probe::Missing) => Err("systemctl went missing between two calls".into()),
            Err(Probe::Failed(why)) => Err(why),
        }
    };
    let rows = timers
        .into_iter()
        .map(|t| {
            let (state, detail) = match &props {
                Ok(props) => job_state(t.last, t.service.as_deref().and_then(|s| props.get(s))),
                Err(why) => (
                    JobState::Unknown,
                    Some(format!("its service's state could not be read: {why}")),
                ),
            };
            JobRow {
                timer: t.unit,
                service: t.service,
                last_run: t.last,
                next_run: t.next,
                state,
                detail,
            }
        })
        .collect();
    Section::rows(rows)
}

/// One entry of `list-timers -o json`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Timer {
    pub unit: String,
    pub service: Option<String>,
    pub last: Option<DateTime<Utc>>,
    pub next: Option<DateTime<Utc>>,
}

/// `list-timers -o json`: an array of `{unit, activates, last, next}` with
/// times in microseconds since the epoch, `0` or `null` for never. Anything
/// else is garbled, and garbled is an error — never a list of jobs that
/// look fine. A systemd too old to print JSON prints its table, and lands
/// here too.
pub(super) fn parse_timers(stdout: &[u8]) -> Result<Vec<Timer>, String> {
    let value: serde_json::Value = serde_json::from_slice(stdout).map_err(|e| {
        format!("systemctl's timer list did not read as JSON ({e}) — a systemd that cannot list timers as JSON cannot be read here")
    })?;
    let entries = value
        .as_array()
        .ok_or("systemctl's timer list was not a list")?;
    let usec = |v: &serde_json::Value| {
        v.as_u64()
            .filter(|n| *n > 0)
            .and_then(|n| i64::try_from(n).ok())
            .and_then(DateTime::from_timestamp_micros)
    };
    entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let unit = e["unit"]
                .as_str()
                .filter(|u| !u.is_empty())
                .ok_or_else(|| format!("systemctl's timer list: entry {i} names no unit"))?;
            Ok(Timer {
                unit: unit.to_string(),
                service: e["activates"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                last: usec(&e["last"]),
                next: usec(&e["next"]),
            })
        })
        .collect()
}

/// `systemctl show`'s `Key=value` blocks, one per unit and separated by a
/// blank line, keyed by each block's `Id`. A block without one is dropped:
/// its job reads as unknown below, never as fine.
pub(super) fn parse_show(text: &str) -> HashMap<String, HashMap<String, String>> {
    let mut out = HashMap::new();
    for block in text.split("\n\n") {
        let props: HashMap<String, String> = block
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        if let Some(id) = props.get("Id").cloned() {
            out.insert(id, props);
        }
    }
    out
}

/// How a job's last run went, from its service's properties.
///
/// `ok` needs the whole story: a loaded service, inactive, whose last
/// `Result` was `success`, and a timer that has fired at least once — a
/// service that never ran is also inactive and successful, and "nothing
/// went wrong" is not "it ran" (`unknown`, *not run yet*).
pub(super) fn job_state(
    last: Option<DateTime<Utc>>,
    props: Option<&HashMap<String, String>>,
) -> (JobState, Option<String>) {
    let Some(p) = props else {
        return (
            JobState::Unknown,
            Some("systemctl said nothing about its service".into()),
        );
    };
    let get = |k: &str| p.get(k).map(String::as_str).filter(|v| !v.is_empty());
    if let Some(load) = get("LoadState").filter(|l| *l != "loaded") {
        return (JobState::Unknown, Some(format!("its service is {load}")));
    }
    match (get("ActiveState"), get("Result")) {
        (Some("active" | "activating" | "deactivating" | "reloading" | "refreshing"), _) => {
            (JobState::Running, None)
        }
        (Some("failed"), result) => (
            JobState::Failed,
            Some(format!("last run: {}", result.unwrap_or("failed"))),
        ),
        (Some("inactive"), Some("success")) if last.is_some() => (JobState::Ok, None),
        (Some("inactive"), Some("success")) => (JobState::Unknown, Some("not run yet".into())),
        (Some("inactive"), Some(result)) => (JobState::Failed, Some(format!("last run: {result}"))),
        (active, result) => (
            JobState::Unknown,
            Some(format!(
                "systemd says {} / {}",
                active.unwrap_or("no state"),
                result.unwrap_or("no result")
            )),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use mecha_core::followup::{self, FollowUp};
    use mecha_core::session::RunStats;
    use std::path::PathBuf;

    /// A scratch directory under the temp dir, never the mecha home.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "mecha-background-{tag}-{}",
                mecha_core::session::Session::new_id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn rows<T: Clone + Serialize>(s: &Section<T>) -> Vec<T> {
        match s {
            Section::Rows { rows, .. } => rows.clone(),
            other => panic!(
                "expected rows, got {}",
                serde_json::to_string(other).unwrap()
            ),
        }
    }

    fn run(trigger: &str, status: RunStatus, ended: DateTime<Utc>) -> RunRecord {
        let mut r = RunRecord::started(trigger, None, false);
        r.started_at = ended - Duration::minutes(3);
        r.finished_at = Some(ended);
        r.status = status;
        r.session_id = Some(format!("20261120T090000-{trigger}"));
        r.summary = format!("{trigger} summary line\nsecond line");
        r
    }

    #[test]
    fn trigger_retry_time_belongs_only_to_the_pending_attempt() {
        let dir = Scratch::new("trigger-retry");
        let store = TriggerStore::open(dir.0.join("triggers")).unwrap();
        let mut t = mecha_core::trigger::Trigger::new(
            "sweep",
            "0 * * * *".parse().unwrap(),
            "check the bin",
        );
        let now: DateTime<Utc> = "2031-04-17T07:00:00Z".parse().unwrap();
        t.created_at = Some(now - Duration::hours(1));
        store.save(&t, false).unwrap();
        let feed = || {
            rows(&trigger_rows(
                Some(&store),
                None,
                None,
                now + Duration::minutes(6),
            ))
        };
        for (minute, expected) in [(0, 5), (5, 15)] {
            let at = now + Duration::minutes(minute);
            let latest = store.last_scheduled().unwrap();
            let plan = store.scheduled(&t, latest.get(&t.name), at, None);
            // The run lock is a flock. Another test forking a child holds a
            // copy of the last attempt's descriptor until its exec, so the
            // claim can lose for a moment (seen once on CI, 2026-12-20).
            let mut fire = (0..200)
                .find_map(|_| {
                    let fire = plan.claim(&store, &t, at, None).unwrap();
                    if fire.is_none() {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    fire
                })
                .unwrap();
            assert!(feed().iter().all(|row| row.retry_at.is_none()));
            fire.record.status = RunStatus::Error;
            fire.finish(&store, at);
            store.append_run(&fire.record).unwrap();
            let rows = feed();
            assert_eq!(rows[0].retry_at, Some(now + Duration::minutes(expected)));
            assert!(rows[1..].iter().all(|row| row.retry_at.is_none()));
        }
    }

    /// A failed run's ledger row carries the taint field's default, not a
    /// reading: its taint is its transcript's, and with no checkpoint there
    /// it is unknown — never drawn clean. A finished run's row is its own.
    #[test]
    fn a_failed_trigger_run_s_taint_is_its_transcript_s_never_the_row_default() {
        use mecha_core::session::{Record, Session, SessionMeta};
        let dir = Scratch::new("trigger-taint");
        let sessions = dir.0.join("sessions");
        let transcript = |id: &str, taint: Option<Taint>| {
            let s = Session::create(
                &sessions,
                SessionMeta {
                    id: id.into(),
                    created_at: Utc::now(),
                    provider: "scripted".into(),
                    model: "test".into(),
                    workspace: "/tmp".into(),
                    title: None,
                    kind: Some(mecha_core::session::SessionKind::Trigger),
                },
            )
            .unwrap();
            if let Some(t) = taint {
                s.append(&Record::Taint(t)).unwrap();
            }
        };
        let read_outside = Taint {
            private: false,
            untrusted: true,
        };
        transcript("20261120T090000-failed", Some(read_outside));
        transcript("20261120T090000-blank", None);
        let now = Utc::now();
        let failed = run("failed", RunStatus::Error, now);
        let blank = run("blank", RunStatus::Error, now);
        let mut good = run("good", RunStatus::Ok, now);
        good.taint = Taint {
            private: true,
            untrusted: false,
        };

        let row = trigger_row(&failed, Some(&sessions), None);
        assert_eq!(
            row.taint.map(|t| t.untrusted),
            Some(true),
            "a failed run that read outside content drew clean"
        );
        assert_eq!(
            trigger_row(&blank, Some(&sessions), None).taint,
            None,
            "no checkpoint is unknown, not clean"
        );
        assert_eq!(trigger_row(&failed, None, None).taint, None);
        // Parked a question, then failed: waiting, with its error — and the
        // taint never stamped. Its transcript's, not the row's default.
        transcript("20261120T090000-parked", Some(read_outside));
        let mut parked = run("parked", RunStatus::Waiting, now);
        parked.error = Some("the transcript could not be written".into());
        assert_eq!(
            trigger_row(&parked, Some(&sessions), None)
                .taint
                .map(|t| t.untrusted),
            Some(true),
            "a run that parked and then failed drew clean"
        );
        assert_eq!(
            trigger_row(&good, Some(&sessions), None).taint,
            Some(good.taint)
        );
    }

    /// Every ledger status lands on its own state, and a status this build
    /// cannot name is `unknown` — never done. Skipped slots are not runs.
    #[test]
    fn trigger_rows_map_each_status_and_never_read_unknown_as_done() {
        let dir = Scratch::new("trigger-states");
        let store = TriggerStore::open(dir.0.join("triggers")).unwrap();
        let questions = QuestionStore::open(dir.0.join("questions")).unwrap();
        let now = Utc::now();
        let open = questions
            .park(
                "Which branch should the nightly build use?",
                vec![],
                "20261120T090000-waiting",
                None,
                None,
                Taint::default(),
                None,
            )
            .unwrap();
        let answered = questions
            .park(
                "Should the report go out today?",
                vec![],
                "20261120T090000-answered",
                None,
                None,
                Taint::default(),
                None,
            )
            .unwrap();
        questions.answer(&answered.id, "yes").unwrap();
        // A status a newer build writes: closed, but not one this build can
        // name, so the run it held is unknown — never done.
        let mut widened = questions
            .park(
                "Which room is the review in?",
                vec![],
                "20261120T090000-widened",
                None,
                None,
                Taint::default(),
                None,
            )
            .unwrap();
        widened.status = "superseded-by-a-later-build".into();
        questions.put(&widened).unwrap();

        let mut good = run("good", RunStatus::Ok, now - Duration::hours(5));
        good.session_id = None;
        store.append_run(&good).unwrap();
        let mut bad = run("bad", RunStatus::Error, now - Duration::hours(4));
        bad.error = Some("provider timed out".into());
        store.append_run(&bad).unwrap();
        let mut waiting = run("asks", RunStatus::Waiting, now - Duration::hours(3));
        waiting.question_id = Some(open.id.clone());
        waiting.taint = Taint {
            private: true,
            untrusted: true,
        };
        store.append_run(&waiting).unwrap();
        let mut widened_run = run("widened", RunStatus::Waiting, now - Duration::minutes(150));
        widened_run.question_id = Some(widened.id.clone());
        store.append_run(&widened_run).unwrap();
        let mut moved_on = run("asked", RunStatus::Waiting, now - Duration::hours(2));
        moved_on.question_id = Some(answered.id.clone());
        store.append_run(&moved_on).unwrap();
        store
            .append_run(&run(
                "skipped",
                RunStatus::SkippedOverlap,
                now - Duration::hours(1),
            ))
            .unwrap();
        // A newer build's status, written as that build would write it.
        let mut future = serde_json::to_value(run("future", RunStatus::Ok, now)).unwrap();
        future["status"] = "re-queued-by-a-later-build".into();
        use std::io::Write;
        let mut ledger = std::fs::OpenOptions::new()
            .append(true)
            .open(store.ledger_path())
            .unwrap();
        writeln!(ledger, "{future}").unwrap();

        let section = trigger_rows(Some(&store), None, Some(&questions), now);
        let got = rows(&section);
        let state = |name: &str| {
            got.iter()
                .find(|r| r.name == name)
                .unwrap_or_else(|| panic!("no row for {name}"))
                .state
        };
        assert_eq!(state("good"), RunState::Done);
        assert_eq!(state("bad"), RunState::Failed);
        assert_eq!(state("asks"), RunState::Waiting);
        assert_eq!(state("future"), RunState::Unknown, "unknown is never done");
        assert_eq!(
            state("widened"),
            RunState::Unknown,
            "a question status this build cannot name is not done"
        );
        assert_eq!(
            state("asked"),
            RunState::Done,
            "a question since answered is not waiting on you"
        );
        assert!(
            got.iter().all(|r| r.name != "skipped"),
            "a skip is not a run"
        );

        let asks = got.iter().find(|r| r.name == "asks").unwrap();
        assert_eq!(asks.question.as_deref(), Some(open.id.as_str()));
        assert_eq!(asks.taint.map(|t| t.untrusted), Some(true));
        assert_eq!(asks.summary.as_deref(), Some("asks summary line"));
        assert_eq!(asks.session.as_deref(), Some("20261120T090000-asks"));
        let bad = got.iter().find(|r| r.name == "bad").unwrap();
        assert_eq!(bad.detail.as_deref(), Some("provider timed out"));
        // Each row carries how the run concluded, in the ledger's words.
        use mecha_core::conclusion::Conclusion;
        assert_eq!(bad.conclusion, Some(Conclusion::Failed));
        assert_eq!(asks.conclusion, Some(Conclusion::NeedsYou));
        let good = got.iter().find(|r| r.name == "good").unwrap();
        assert_eq!(good.conclusion, Some(Conclusion::Done));
        let future = got.iter().find(|r| r.name == "future").unwrap();
        assert_eq!(
            future.conclusion,
            Some(Conclusion::Unknown),
            "a status this build cannot name did not conclude done"
        );
        // Newest first: the ledger's tail is read first.
        assert_eq!(got.first().unwrap().name, "future");
    }

    /// A live marker is a run in flight; rows that ended before the window
    /// are left out; a torn line is counted, not fatal.
    #[test]
    fn a_live_marker_is_running_and_the_window_is_seven_days() {
        let dir = Scratch::new("trigger-window");
        let store = TriggerStore::open(dir.0.join("triggers")).unwrap();
        let now = Utc::now();
        store
            .append_run(&run("ancient", RunStatus::Ok, now - Duration::days(8)))
            .unwrap();
        store
            .append_run(&run("recent", RunStatus::Ok, now - Duration::days(6)))
            .unwrap();
        use std::io::Write;
        let mut ledger = std::fs::OpenOptions::new()
            .append(true)
            .open(store.ledger_path())
            .unwrap();
        writeln!(ledger, "{{\"trigger\": \"torn").unwrap();
        // This process is alive, so its marker is a run in flight.
        store.mark_running("nightly-build", None).unwrap();
        let section = trigger_rows(Some(&store), None, None, now);
        assert_eq!(
            rows(&section)[0].session,
            None,
            "a run that has not named its transcript yet opens no chat"
        );
        // And once the run names the transcript it is writing, the row
        // carries it for *Open chat* (review of #904).
        store
            .name_session("nightly-build", "20261120T110000-nightly1")
            .unwrap();
        let path = store.markers().dir().join("nightly-build.running");
        let mut marker = serde_json::to_value(store.running("nightly-build").unwrap()).unwrap();
        let live = serde_json::json!({"turn":3,"tool":null,"more":0});
        marker["live"] = live.clone();
        std::fs::write(path, marker.to_string()).unwrap();

        let section = trigger_rows(Some(&store), None, None, now);
        let got = rows(&section);
        let names: Vec<&str> = got.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["nightly-build", "recent"]);
        assert_eq!(got[0].started_by, StartedBy::Owner);
        assert_eq!(got[1].started_by, StartedBy::Schedule);
        let mut manual = run("manual", RunStatus::Ok, now);
        manual.manual = true;
        assert_eq!(
            trigger_row(&manual, None, None).started_by,
            StartedBy::Owner
        );
        assert_eq!(got[0].state, RunState::Running);
        let wire = serde_json::to_value(&got).unwrap();
        assert_eq!(wire[0]["live"], live);
        assert!(wire[1].get("live").is_none());
        assert!(got[0].started_at.is_some());
        assert_eq!(got[0].session.as_deref(), Some("20261120T110000-nightly1"));
        let Section::Rows { unreadable, .. } = section else {
            unreachable!()
        };
        assert_eq!(unreadable, 1, "the torn line is said");
    }

    /// An absent store is no rows; one whose ledger cannot be read is the
    /// section's error, never an empty list.
    #[test]
    fn an_unreadable_ledger_is_the_section_s_error_not_an_empty_list() {
        let dir = Scratch::new("trigger-unreadable");
        assert_eq!(
            trigger_rows(None, None, None, Utc::now()),
            Section::rows(vec![])
        );
        let store = TriggerStore::open(dir.0.join("triggers")).unwrap();
        std::fs::create_dir(store.ledger_path()).unwrap();
        let section = trigger_rows(Some(&store), None, None, Utc::now());
        assert!(
            matches!(section, Section::Error { .. }),
            "{}",
            serde_json::to_string(&section).unwrap()
        );
    }

    fn follow_up(tail: &str, what: &str, woken: Option<DateTime<Utc>>) -> Workflow {
        let f = FollowUp {
            id: format!("20261118T090000-{tail}"),
            status: followup::ACCEPTED.into(),
            what: what.into(),
            due_at: Utc::now() - Duration::days(1),
            session_id: format!("20261118T050000-{tail}"),
            workspace: None,
            taint: Some(Taint::default()),
            proposed_at: Utc::now() - Duration::days(2),
            decided_at: Some(Utc::now() - Duration::days(2)),
            workflow_id: None,
            reason: None,
            accepted_by: Some(followup::Acceptance::Owner),
        };
        let mut w = followup::workflow_for(
            &f,
            "/tmp/w".into(),
            None,
            followup::Acceptance::Owner,
            Utc::now(),
        );
        w.woken_at = woken;
        w
    }

    /// Each follow-up event lands on its state; a follow-up never woken, one
    /// the host chose not to wake, an ordinary workflow, and one woken
    /// before the window are not rows.
    #[test]
    fn follow_up_rows_read_their_state_from_the_latest_outcome() {
        let dir = Scratch::new("follow-ups");
        let store = WorkflowStore::at(dir.0.join("workflows"));
        let sessions = dir.0.join("sessions");
        let questions = QuestionStore::open(dir.0.join("questions")).unwrap();
        let now = Utc::now();
        let at = now - Duration::hours(2);

        let mut running = follow_up("run00001", "check the nightly build", Some(at));
        running.record(FOLLOW_UP_WOKEN, "20261118T050000-run00001", at);
        store.create(running).unwrap();

        let q = questions
            .park(
                "Which mirror should the build use?",
                vec![],
                "20261118T050000-ask00001",
                None,
                None,
                Taint::default(),
                None,
            )
            .unwrap();
        let mut asked = follow_up("ask00001", "ask about the mirror", Some(at));
        asked.record(FOLLOW_UP_WOKEN, "20261118T050000-ask00001", at);
        asked.record(FOLLOW_UP_ASKED, q.id.clone(), at + Duration::minutes(2));
        store.create(asked).unwrap();

        let mut done = follow_up("ans00001", "send the example-lab summary", Some(at));
        done.record(FOLLOW_UP_WOKEN, "20261118T050000-ans00001", at);
        done.record(
            FOLLOW_UP_ANSWERED,
            "20261118T050000-ans00001",
            at + Duration::minutes(5),
        );
        // A later bookkeeping event does not hide the outcome.
        done.record(
            "source_changed",
            "a draft was linked",
            at + Duration::minutes(6),
        );
        store.create(done).unwrap();

        let mut failed = follow_up("fai00001", "look at the queue", Some(at));
        failed.record(FOLLOW_UP_WOKEN, "20261118T050000-fai00001", at);
        failed.record(
            FOLLOW_UP_FAILED,
            "provider refused",
            at + Duration::minutes(1),
        );
        store.create(failed).unwrap();

        // `woken_at` claimed, and no record of a run after it.
        store
            .create(follow_up("clm00001", "claimed and silent", Some(at)))
            .unwrap();

        let mut never = follow_up("nev00001", "a memory chat", Some(at));
        never.record(FOLLOW_UP_NOT_WOKEN, "it is a memory chat", at);
        store.create(never).unwrap();
        store
            .create(follow_up("unw00001", "not due yet", None))
            .unwrap();
        let mut old = follow_up("old00001", "last month", Some(now - Duration::days(9)));
        old.record(
            FOLLOW_UP_WOKEN,
            "20261118T050000-old00001",
            now - Duration::days(9),
        );
        store.create(old).unwrap();
        let mut plain = Workflow::new(
            "plain-1".into(),
            "a task's workflow".into(),
            "/tmp/w".into(),
            now,
        );
        plain.woken_at = Some(at);
        plain.record(FOLLOW_UP_WOKEN, "s", at);
        store.create(plain).unwrap();

        // The asked follow-up's transcript read outside content.
        let s = mecha_core::session::Session::create(
            &sessions,
            mecha_core::session::SessionMeta {
                id: "20261118T050000-ask00001".into(),
                created_at: at,
                provider: "scripted".into(),
                model: "test-model".into(),
                workspace: "/tmp".into(),
                title: None,
                kind: None,
            },
        )
        .unwrap();
        s.append(&mecha_core::session::Record::Taint(Taint {
            private: false,
            untrusted: true,
        }))
        .unwrap();

        let got = rows(&follow_up_rows(
            &store,
            Some(&sessions),
            Some(&questions),
            now,
        ));
        let by = |what: &str| got.iter().find(|r| r.name == what).cloned();
        assert_eq!(
            by("check the nightly build").unwrap().state,
            RunState::Running
        );
        let asked = by("ask about the mirror").unwrap();
        assert_eq!(asked.state, RunState::Waiting);
        assert_eq!(asked.question.as_deref(), Some(q.id.as_str()));
        assert_eq!(asked.session.as_deref(), Some("20261118T050000-ask00001"));
        assert_eq!(asked.taint.map(|t| t.untrusted), Some(true));
        let done = by("send the example-lab summary").unwrap();
        assert_eq!(done.state, RunState::Done);
        assert_eq!(done.taint, None, "no transcript: unknown, not clean");
        let failed = by("look at the queue").unwrap();
        assert_eq!(failed.state, RunState::Failed);
        assert_eq!(failed.detail.as_deref(), Some("provider refused"));
        assert_eq!(by("claimed and silent").unwrap().state, RunState::Unknown);
        for gone in [
            "a memory chat",
            "not due yet",
            "last month",
            "a task's workflow",
        ] {
            assert!(by(gone).is_none(), "{gone} is not a woken follow-up's run");
        }
        assert_eq!(got.len(), 5);

        // Answered since: no longer waiting on you.
        questions.answer(&q.id, "the second one").unwrap();
        let got = rows(&follow_up_rows(
            &store,
            Some(&sessions),
            Some(&questions),
            now,
        ));
        let asked = got
            .iter()
            .find(|r| r.name == "ask about the mirror")
            .unwrap();
        assert_eq!(asked.state, RunState::Done);
    }

    /// A workflow store that cannot be read is the section's error.
    #[test]
    fn an_unreadable_workflow_store_is_an_error_not_an_empty_list() {
        let dir = Scratch::new("follow-ups-bad");
        let root = dir.0.join("workflows");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("broken.json"), "{ not json").unwrap();
        let store = WorkflowStore::at(&root);
        let section = follow_up_rows(&store, None, None, Utc::now());
        assert!(matches!(section, Section::Error { .. }));
        // And an absent one is no rows.
        let absent = WorkflowStore::at(dir.0.join("nowhere"));
        assert_eq!(
            follow_up_rows(&absent, None, None, Utc::now()),
            Section::rows(vec![])
        );
    }

    /// A stand-in `systemctl` at a path of the test's own: `list-timers`
    /// answers with `timers`, `show` with `show` (exit status `show_exit`).
    fn fake_systemctl(dir: &Path, timers: &str, show: &str, show_exit: i32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("systemctl");
        std::fs::write(dir.join("timers.out"), timers).unwrap();
        std::fs::write(dir.join("show.out"), show).unwrap();
        let script = format!(
            "#!/bin/sh\ncase \"$2\" in\n  list-timers) cat '{d}/timers.out' ;;\n  show) cat '{d}/show.out'; exit {show_exit} ;;\n  *) echo \"unexpected: $*\" >&2; exit 2 ;;\nesac\n",
            d = dir.display()
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    // Realistic `list-timers -o json` output (systemd 255), microseconds.
    const TIMERS: &str = r#"[{"next":1795194900000000,"left":1795194900000000,"last":1795194600250848,"passed":1052750104210,"unit":"mecha-mail-rules.timer","activates":"mecha-mail-rules.service"},{"next":1795231800000000,"left":1795231800000000,"last":1795145402243213,"passed":1003552096575,"unit":"mecha-ruminate.timer","activates":"mecha-ruminate.service"},{"next":1795261243359751,"left":1795261243359751,"last":1795175367243044,"passed":1033517096410,"unit":"mecha-github-collect.timer","activates":"mecha-github-collect.service"},{"next":1795300000000000,"left":1795300000000000,"last":null,"passed":null,"unit":"mecha-hud-refresh.timer","activates":"mecha-hud-refresh.service"}]"#;

    const SHOW: &str = "Result=success\nId=mecha-mail-rules.service\nLoadState=loaded\nActiveState=inactive\n\n\
                        Result=exit-code\nId=mecha-ruminate.service\nLoadState=loaded\nActiveState=failed\n\n\
                        Result=success\nId=mecha-github-collect.service\nLoadState=loaded\nActiveState=activating\n\n\
                        Result=success\nId=mecha-hud-refresh.service\nLoadState=loaded\nActiveState=inactive\n";

    const QUICK: std::time::Duration = std::time::Duration::from_secs(5);

    #[tokio::test]
    async fn jobs_read_ok_failed_and_running_from_a_realistic_systemctl() {
        let dir = Scratch::new("jobs-ok");
        let bin = fake_systemctl(&dir.0, TIMERS, SHOW, 0);
        let got = rows(&jobs(bin.as_os_str(), QUICK).await);
        let state = |timer: &str| got.iter().find(|j| j.timer == timer).unwrap().state;
        assert_eq!(state("mecha-mail-rules.timer"), JobState::Ok);
        assert_eq!(state("mecha-ruminate.timer"), JobState::Failed);
        assert_eq!(state("mecha-github-collect.timer"), JobState::Running);
        assert_eq!(
            state("mecha-hud-refresh.timer"),
            JobState::Unknown,
            "never run is not ok"
        );
        let mail = got
            .iter()
            .find(|j| j.timer == "mecha-mail-rules.timer")
            .unwrap();
        assert_eq!(mail.service.as_deref(), Some("mecha-mail-rules.service"));
        assert_eq!(
            mail.last_run,
            DateTime::from_timestamp_micros(1_795_194_600_250_848)
        );
        assert_eq!(
            mail.next_run,
            DateTime::from_timestamp_micros(1_795_194_900_000_000)
        );
        let ruminate = got
            .iter()
            .find(|j| j.timer == "mecha-ruminate.timer")
            .unwrap();
        assert_eq!(ruminate.detail.as_deref(), Some("last run: exit-code"));
    }

    /// No binary, and no user bus, are this machine's facts: `unavailable`
    /// with a reason, never an empty list.
    #[tokio::test]
    async fn no_systemctl_or_no_user_bus_is_unavailable_never_empty() {
        let dir = Scratch::new("jobs-missing");
        let missing = jobs(dir.0.join("no-such-systemctl").as_os_str(), QUICK).await;
        assert!(
            matches!(&missing, Section::Unavailable { unavailable } if unavailable.contains("launchd")),
            "{}",
            serde_json::to_string(&missing).unwrap()
        );
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.0.join("systemctl");
        std::fs::write(
            &bin,
            "#!/bin/sh\necho 'Failed to connect to bus: No medium found' >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(matches!(
            jobs(bin.as_os_str(), QUICK).await,
            Section::Unavailable { .. }
        ));
    }

    /// A systemctl that fails, prints something else, or says nothing about
    /// a service never yields an `ok` job.
    #[tokio::test]
    async fn a_failing_or_garbled_systemctl_is_an_error_or_unknown_never_ok() {
        let dir = Scratch::new("jobs-garbled");
        // An older systemd's table instead of JSON.
        let table = "Fri 2026-11-20 17:15:00 UTC 1min left Fri 2026-11-20 17:10:00 UTC 3min ago mecha-mail-rules.timer mecha-mail-rules.service\n";
        let bin = fake_systemctl(&dir.0, table, SHOW, 0);
        assert!(matches!(
            jobs(bin.as_os_str(), QUICK).await,
            Section::Error { .. }
        ));
        // A list that names no unit.
        let bin = fake_systemctl(&dir.0, r#"[{"next":1}]"#, SHOW, 0);
        assert!(matches!(
            jobs(bin.as_os_str(), QUICK).await,
            Section::Error { .. }
        ));
        // `show` exiting nonzero while it still printed the blocks (a
        // missing unit, on some systemd): the printed blocks are read.
        let bin = fake_systemctl(&dir.0, TIMERS, SHOW, 1);
        let got = rows(&jobs(bin.as_os_str(), QUICK).await);
        assert!(
            got.iter().any(|j| j.state == JobState::Ok)
                && got.iter().any(|j| j.state == JobState::Failed),
            "a nonzero show threw away what it printed: {got:?}"
        );
        // `show` failing: every job unknown, with the reason.
        let bin = fake_systemctl(&dir.0, TIMERS, "", 1);
        let got = rows(&jobs(bin.as_os_str(), QUICK).await);
        assert_eq!(got.len(), 4);
        assert!(got.iter().all(|j| j.state == JobState::Unknown), "{got:?}");
        // `show` answering with blocks that carry no `Id`: unknown, not ok.
        let bin = fake_systemctl(&dir.0, TIMERS, "Result=success\nActiveState=inactive\n", 0);
        let got = rows(&jobs(bin.as_os_str(), QUICK).await);
        assert!(got.iter().all(|j| j.state == JobState::Unknown), "{got:?}");
        // A list-timers that exits nonzero for another reason is an error.
        let bin = fake_systemctl(&dir.0, TIMERS, SHOW, 0);
        std::fs::write(&bin, "#!/bin/sh\necho 'Access denied' >&2\nexit 1\n").unwrap();
        assert!(matches!(
            jobs(bin.as_os_str(), QUICK).await,
            Section::Error { .. }
        ));
        // A hung systemctl is cut off and said.
        std::fs::write(&bin, "#!/bin/sh\nexec sleep 5\n").unwrap();
        let hung = jobs(bin.as_os_str(), std::time::Duration::from_millis(200)).await;
        assert!(
            matches!(&hung, Section::Error { error } if error.contains("did not answer")),
            "{}",
            serde_json::to_string(&hung).unwrap()
        );
    }

    #[test]
    fn a_dismissed_question_is_history_for_each_kind_of_run() {
        let home = crate::testenv::HomeGuard::new("dismissed-feed");
        let store = QuestionStore::open(home.dir.join("questions")).unwrap();
        let q = store
            .park(
                "Which crate holds the gaskets?",
                vec![],
                "s",
                Some("task".into()),
                None,
                Taint::default(),
                None,
            )
            .unwrap();
        let now = Utc::now();
        let mut schedule = run("check", RunStatus::Waiting, now);
        schedule.summary = "waiting on you: Which crate holds the gaskets?".into();
        schedule.question_id = Some(q.id.clone());
        schedule.session_id = Some("s".into());
        let mut follow = follow_up("check", "Tally the gasket crates", Some(now));
        follow.record(FOLLOW_UP_WOKEN, "s", now);
        follow.record(FOLLOW_UP_ASKED, q.id.clone(), now);
        let board = serde_json::json!({"items":[{"id":"task","session":"s","status":"waiting","waiting_on":"owner"}]});
        let sessions = Session::default_dir().unwrap();
        std::fs::create_dir_all(&sessions).unwrap();
        let outcome = RunStats {
            stop_cause: Some(StopCause::Parked),
            ended_at: Some(now),
            ..Default::default()
        };
        std::fs::write(
            sessions.join("s.jsonl"),
            serde_json::to_vec(&mecha_core::session::Record::Outcome(outcome)).unwrap(),
        )
        .unwrap();
        let feed = || {
            [
                trigger_row(&schedule, None, Some(&store)),
                follow_up_row(&follow, None, Some(&store)).unwrap(),
                rows(&task_rows(&board, now).unwrap()).remove(0),
            ]
        };
        for r in feed() {
            assert_eq!(r.state, RunState::Waiting);
        }
        store.dismiss(&q.id).unwrap();
        for r in feed() {
            assert_eq!(r.state, RunState::Done, "{:?}", r.kind);
            assert_eq!(r.conclusion, Some(Conclusion::NeedsYou));
            assert_eq!(r.question.as_ref(), Some(&q.id));
            assert_eq!(r.detail.as_deref(), Some("You dismissed the question."));
            assert!(r.summary.is_none());
            assert!(super::super::results::History::default()
                .result(&r)
                .is_none());
        }
        // Legacy task records may have only a question and a session link.
        std::fs::write(sessions.join("s.jsonl"), "").unwrap();
        assert!(rows(&task_rows(&board, now).unwrap())[0].question_dismissed);
    }

    #[test]
    fn a_wait_is_quiet_even_if_the_transcript_has_no_outcome() {
        let task = serde_json::json!({"id":"task-box", "status":"waiting",
            "wait":{"state":"waiting","line":"Waiting for task-lamp"}});
        let row = delegated_row(&task, &Turn::default(), None, None, false, false);
        assert_eq!(row.state, RunState::Waiting);
        assert_eq!(row.conclusion, Some(Conclusion::Waiting));
        assert!(row.question.is_none());
        assert_eq!(row.detail.as_deref(), Some("Waiting for task-lamp"));

        let stats = mecha_core::session::RunStats {
            stop_cause: Some(StopCause::Waiting),
            tool_staged: 1,
            ended_at: Some(Utc::now()),
            ..Default::default()
        };
        let mut turn = Turn::default();
        turn.stats = Some(stats);
        let row = delegated_row(&task, &turn, None, None, false, true);
        assert_eq!(row.state, RunState::Done);
        assert_eq!(
            row.conclusion,
            Some(Conclusion::NeedsYou),
            "its draft rings"
        );
        assert!(row.finished_at.is_some());

        let mut turn = Turn::default();
        turn.stats = Some(mecha_core::session::RunStats {
            stop_cause: Some(StopCause::NoOutput),
            ..Default::default()
        });
        let row = delegated_row(&task, &turn, None, None, false, true);
        assert_eq!(row.conclusion, Some(Conclusion::Failed));
    }

    #[test]
    fn delegated_rows_keep_live_waiting_and_undated_open_work_only() {
        use serde_json::json;
        let home = crate::testenv::HomeGuard::new("delegated-rows");
        let now = Utc::now();
        let dir = Session::default_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let mut items = vec![json!({"id":"never"})];
        for (id, status, stop, at, bad_call) in [
            (
                "old",
                "next",
                StopCause::Completed,
                Some(now - Duration::days(8)),
                false,
            ),
            (
                "edge",
                "done",
                StopCause::Completed,
                Some(now - WINDOW),
                false,
            ),
            ("quiet", "next", StopCause::Stopped, None, true),
            ("cut", "next", StopCause::MaxTurns, None, false),
            ("untimed", "next", StopCause::Completed, None, false),
            ("closed", "dropped", StopCause::Completed, None, false),
            ("bad", "next", StopCause::Completed, Some(now), true),
        ] {
            let row = RunStats {
                stop_cause: Some(stop),
                ended_at: at,
                ended_on_failed_call: bad_call,
                ..Default::default()
            };
            std::fs::write(
                dir.join(format!("{id}.jsonl")),
                serde_json::to_vec(&mecha_core::session::Record::Outcome(row)).unwrap(),
            )
            .unwrap();
            items.push(json!({"id":id,"session":id,"status":status}));
        }
        items.extend([
            json!({"id":"lost","session":"gone"}),
            json!({"id":"gone","session":"gone","status":"done"}),
            json!({"id":"live","session":"old","status":"waiting","waiting_on":"mecha",
                   "name":"Mail on 2026-12-18","captured_from":{"kind":"mail","label":"Check the lamps"}}),
            json!({"id":"stalled","session":"bad","status":"waiting","waiting_on":"mecha"}),
            json!({"id":"asked","session":"old","status":"waiting","waiting_on":"mecha"}),
        ]);
        let q = QuestionStore::open(home.dir.join("questions"))
            .unwrap()
            .park(
                "Which one?",
                vec![],
                "old",
                Some("asked".into()),
                None,
                Taint::default(),
                None,
            )
            .unwrap();
        let markers = crate::commands::tasks::markers().unwrap();
        markers.mark_running_for("live", None, Some("old")).unwrap();
        let live = json!({"turn":14,"tool":"fs_read","more":1});
        let mut marker =
            json!({"pid":std::process::id(),"started_at":now,"session":"old","live":live});
        std::fs::write(markers.dir().join("live.running"), marker.to_string()).unwrap();
        marker["pid"] = json!(0);
        marker["session"] = json!("bad");
        std::fs::write(markers.dir().join("stalled.running"), marker.to_string()).unwrap();
        let got = rows(&task_rows(&json!({"items": items}), now).unwrap());
        assert_eq!(got.len(), 9, "{got:?}");
        let by = |id: &str| got.iter().find(|r| r.task.as_deref() == Some(id)).unwrap();
        assert_eq!(by("edge").state, RunState::Done);
        assert_eq!(by("quiet").conclusion, Some(Conclusion::Stopped));
        assert_eq!(by("quiet").state, RunState::Done);
        assert_eq!(by("cut").state, RunState::Failed);
        assert_eq!(by("cut").conclusion, Some(Conclusion::Incomplete));
        assert_eq!(by("bad").state, RunState::Failed);
        assert_eq!(by("untimed").finished_at, None);
        assert_eq!(by("live").name, "Mail on 2026-12-18");
        assert_eq!(by("live").mail_title.as_deref(), Some("Check the lamps"));
        assert_eq!(by("live").state, RunState::Running);
        assert_eq!(serde_json::to_value(by("live")).unwrap()["live"], live);
        for row in got.iter().filter(|r| r.state != RunState::Running) {
            assert!(serde_json::to_value(row).unwrap().get("live").is_none());
        }
        assert_eq!(by("live").conclusion, None);
        assert_eq!(by("asked").state, RunState::Waiting);
        assert_eq!(by("asked").question.as_ref(), Some(&q.id));
        for id in ["lost", "stalled"] {
            assert_eq!(by(id).state, RunState::Unknown);
            assert_eq!(by(id).conclusion, Some(Conclusion::Unknown));
            assert_eq!(by(id).taint, None);
        }
    }

    #[test]
    fn each_background_row_uses_the_guards_from_its_own_turn() {
        let home = crate::testenv::HomeGuard::new("feed-guards");
        let now = Utc::now();
        let start = now - Duration::minutes(5);
        let mut w = follow_up("turn", "check a build", Some(start));
        w.record(FOLLOW_UP_WOKEN, "chat", start);
        w.record(FOLLOW_UP_ANSWERED, "chat", now);
        let dir = Session::default_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let mut log = String::new();
        for (at, guard) in [
            (start - Duration::seconds(1), "interlock"),
            (start + Duration::seconds(1), "leak_guard"),
            (now + Duration::seconds(1), "escalated_forbid"),
        ] {
            let call = serde_json::json!({
                "record":"call","session_id":"chat","version":1,"run_id":guard,
                "batch":0,"ordinal":0,"tool_use_id":"reused","name":"fixture",
                "effect":"read","harness":false,"disposition":"blocked","blocked_by":guard,
                "is_error":true,"not_dispatched":false,"input_sha256":"fixture",
                "input_bytes":1,"completion_order":0
            });
            let outcome =
                serde_json::json!({"record":"outcome","ended_at":at,"stop_cause":"completed"});
            log.push_str(&format!("{call}\n{outcome}\n"));
        }
        std::fs::write(dir.join("chat.jsonl"), log).unwrap();
        let mut r = run("check", RunStatus::Ok, now);
        r.session_id = Some("chat".into());
        let scheduled = trigger_row(&r, Some(&dir), None);
        assert_eq!(scheduled.blocked_by, Some(BlockedBy::Interlock));
        let follow = follow_up_row(&w, Some(&dir), None).unwrap();
        assert_eq!(follow.conclusion, Some(Conclusion::Blocked));
        assert_eq!(
            serde_json::to_value(follow).unwrap()["blocked_by"],
            "leak_guard"
        );
        let workflows = WorkflowStore::default_store().unwrap();
        let run = workflows
            .start_task(
                "task-a",
                "build",
                "chat",
                &home.dir,
                StartedBy::Owner,
                start,
            )
            .unwrap();
        workflows
            .finish_task("task-a", run.run_id(), false, vec![], vec![], now)
            .unwrap();
        let board = serde_json::json!({"items":[{"id":"task-a","session":"chat"}]});
        let tasks = rows(&task_rows(&board, now).unwrap());
        assert_eq!(tasks[0].blocked_by, Some(BlockedBy::LeakGuard));
    }

    #[test]
    fn the_workflow_selects_its_own_turn_and_records_a_failure_without_an_outcome() {
        let home = crate::testenv::HomeGuard::new("feed-turn");
        let now = Utc::now();
        let start = now - Duration::minutes(5);
        let mut w = follow_up("turn", "check a build", Some(start));
        w.record(FOLLOW_UP_WOKEN, "chat", start);
        w.record(FOLLOW_UP_ANSWERED, "chat", now);
        let dir = Session::default_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chat.jsonl");
        let mut log = String::new();
        for (at, blocked_sends) in [
            (start - Duration::seconds(1), 0),
            (start + Duration::seconds(1), 1),
            (now + Duration::seconds(1), 0),
        ] {
            let stats = RunStats {
                stop_cause: Some(StopCause::Completed),
                ended_at: Some(at),
                blocked_sends,
                ..Default::default()
            };
            log.push_str(
                &serde_json::to_string(&mecha_core::session::Record::Outcome(stats)).unwrap(),
            );
            log.push('\n');
        }
        std::fs::write(path, log).unwrap();
        let row = follow_up_row(&w, Some(&dir), None).unwrap();
        assert_eq!(row.conclusion, Some(Conclusion::Blocked));
        let workflows = WorkflowStore::default_store().unwrap();
        let run = workflows
            .start_task(
                "task-a",
                "build",
                "chat",
                &home.dir,
                StartedBy::Manager,
                start,
            )
            .unwrap();
        workflows
            .finish_task("task-a", run.run_id(), true, vec![], vec![], now)
            .unwrap();
        let board = serde_json::json!({"items":[{"id":"task-a","session":"chat"}]});
        let got = rows(&task_rows(&board, now).unwrap());
        assert_eq!(got[0].started_by, StartedBy::Manager);
        assert_eq!(got[0].conclusion, Some(Conclusion::Failed));
        assert_eq!(got[0].finished_at, Some(now));

        // A successful slot with no outcome of its own must not borrow
        // the answer written a second later.
        let run = workflows
            .start_task("task-b", "build", "chat", &home.dir, StartedBy::Owner, now)
            .unwrap();
        workflows
            .finish_task("task-b", run.run_id(), false, vec![], vec![], now)
            .unwrap();
        let board = serde_json::json!({"items":[{"id":"task-b","session":"chat"}]});
        let got = rows(&task_rows(&board, now).unwrap());
        assert_eq!(got[0].started_by, StartedBy::Owner);
        assert_eq!(got[0].conclusion, Some(Conclusion::Unknown));
    }

    /// The real handler, through the router, over a scratch home: the
    /// trigger ledger cannot be read, and the follow-ups section still has
    /// its row — one unreadable store never blanks the others.
    #[tokio::test]
    async fn the_endpoint_answers_each_section_on_its_own() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::util::ServiceExt;
        let home = crate::testenv::HomeGuard::new("serve-background");
        let triggers = TriggerStore::open(TriggerStore::root_under(&home.dir)).unwrap();
        std::fs::create_dir(triggers.ledger_path()).unwrap();
        let workflows = WorkflowStore::at(home.dir.join("workflows"));
        let at = Utc::now() - Duration::hours(1);
        let mut w = follow_up("end00001", "check the nightly build", Some(at));
        w.record(FOLLOW_UP_WOKEN, "20261118T050000-end00001", at);
        workflows.create(w).unwrap();

        let bin = home.dir.join("board");
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(
            &bin,
            r#"#!/bin/sh
echo '{"items":[{"id":"task-a","session":"gone"}],"truncated":true}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        let response = super::super::review::JSON_CHILD_EXE
            .scope(
                bin,
                super::super::tests::test_router().oneshot(
                    Request::builder()
                        .uri("/api/background")
                        .header("Tailscale-User-Login", "owner@example.com")
                        .body(Body::empty())
                        .unwrap(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(v["triggers"]["error"].is_string(), "{v}");
        assert_eq!(v["tasks"]["rows"][0]["kind"], "task", "{v}");
        assert_eq!(v["tasks"]["rows"][0]["conclusion"], "unknown");
        assert_eq!(v["tasks"]["rows"][0]["started_by"], "unknown");
        assert_eq!(v["tasks"]["truncated"], true);
        let follow_ups = v["follow_ups"]["rows"].as_array().unwrap();
        assert_eq!(follow_ups.len(), 1, "{v}");
        assert_eq!(follow_ups[0]["state"], "running");
        assert_eq!(follow_ups[0]["kind"], "follow_up");
        assert_eq!(follow_ups[0]["started_by"], "follow-up");
        assert_eq!(follow_ups[0]["session"], "20261118T050000-end00001");
        // Jobs read this machine's systemd, whatever it is: one of the three
        // answers, never absent.
        let jobs = v["jobs"].as_object().unwrap();
        assert!(
            jobs.contains_key("rows")
                || jobs.contains_key("error")
                || jobs.contains_key("unavailable"),
            "{v}"
        );
    }
}
