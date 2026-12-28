//! Phase 3 of `mecha serve`, continued: tasks and notes.
//!
//! Both stores are the knowledge graph's, reached exactly as the TUI reaches
//! them — every read and mutation drives the CLI (`mecha tasks …`,
//! `mecha kg …`), which reaches the graph over its MCP surface. The board's
//! rules ride along for free: nothing here confirms (every status is one tap
//! from where it was, and the tool surface has no delete), and a notebook entry is
//! evidence — the graph's extractor mines it, and candidates wait in the
//! owner's review queue, never entering belief directly.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

use super::review::{self_json, verb};

type St = State<super::WebState>;

/// Shared with the run feed. One capped graph listing through the CLI,
/// including closed tasks whose runs might still be in the feed's window.
pub(super) async fn read_board(state: &super::WebState) -> anyhow::Result<serde_json::Value> {
    self_json(state, &["tasks", "list", "--closed", "--json"]).await
}

/// A board read by one poll, for the others of the same moment.
pub(super) type Polled =
    tokio::sync::Mutex<Option<(std::time::Instant, Result<serde_json::Value, String>)>>;

/// Under one poll's interval, so no page shows a board older than its last
/// tick would have.
const POLLED_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// [`read_board`] for the feeds a page polls together (`/api/background`,
/// `/api/asks`): each read is a child and an MCP startup. The second caller
/// waits for the first one's answer, a failure included: a board that takes
/// its whole budget to fail must not cost the page that twice. `/api/tasks`
/// reads its own, since the owner has just changed something there.
pub(super) async fn polled_board(state: &super::WebState) -> anyhow::Result<serde_json::Value> {
    let mut last = state.board.lock().await;
    if let Some((at, board)) = &*last {
        if at.elapsed() < POLLED_FOR {
            return board.clone().map_err(anyhow::Error::msg);
        }
    }
    let board = read_board(state).await.map_err(|e| format!("{e:#}"));
    *last = Some((std::time::Instant::now(), board.clone()));
    board.map_err(anyhow::Error::msg)
}

async fn page_board(state: &super::WebState) -> anyhow::Result<serde_json::Value> {
    self_json(
        state,
        &["tasks", "list", "--closed", "--include-parked", "--json"],
    )
    .await
}

#[derive(serde::Deserialize)]
pub struct BoardQuery {
    #[serde(default)]
    projects: bool,
}

/// GET /api/tasks — the board, straight off `kg_task_list`'s own JSON, with
/// how each delegated run *went* attached (D16).
///
/// The child pays an MCP startup (~a second against the graph server), which
/// is why the timeout is generous and the page shows its own loading state.
///
/// **Attached here rather than fetched per card**, and that is the whole of
/// D16 rather than a performance note. The rule is that no two card states
/// render alike and that `failed` must never render as `idle` — a board that
/// paints every task as idle and then flickers into its real state is that
/// rule broken for the first second, on the surface people glance at. One
/// request, every card correct on first paint.
///
/// Bounded the way `runlog`'s scans are: only sessions the board actually
/// names. On this polled route `Turn::read` parses calls, outcomes and taint
/// without parsing message bodies. A task transcript is 9–76 KB and a board names
/// a handful, so this is a few tens of milliseconds beside a child process
/// that pays an MCP startup.
pub async fn tasks(
    State(state): St,
    axum::extract::Query(query): axum::extract::Query<BoardQuery>,
) -> Response {
    // **`--closed`, because the page has a view for closed tasks.** The
    // drawer's `done` filter selects `done | dropped`, and without this the
    // list it filters never contains either — so that view has been
    // structurally empty since it shipped, in the way that reads as "you have
    // finished nothing" rather than as a filter that cannot match. No other
    // view widens: the three above it select `working|next|inbox`, `scheduled` and
    // `waiting`, none of which a closed task can be.
    let result = if query.projects {
        page_board(&state).await
    } else {
        read_board(&state).await
    };
    let mut board = match result {
        Ok(v) => v,
        Err(e) => return (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    };
    if let Ok(dir) = mecha_core::session::Session::default_dir() {
        // **Off the executor.** Even resolved to one `stat` and one read per
        // delegated task, this is blocking filesystem work inside an async
        // handler, and `Tasks.svelte` polls this route every five seconds
        // while a run is in flight. `spawn_blocking` keeps a slow disk from
        // stalling the SSE streams and approval cards this process is also
        // holding.
        board = match tokio::task::spawn_blocking(move || {
            attach_runs(&mut board, &dir);
            board
        })
        .await
        {
            Ok(b) => b,
            // The board itself is the answer; the run summaries are a
            // decoration on it. Losing the join is not a reason to fail the
            // page — but it is a reason to say so rather than serve a board
            // whose every card silently reads `idle`.
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("reading how the runs went: {e}\n"),
                )
                    .into_response()
            }
        };
    }
    if let Some(rows) = board["items"].as_array_mut() {
        for row in rows.iter_mut().filter(|r| r.is_object()) {
            attach_reading(row);
        }
    }
    Json(board).into_response()
}

/// Derive the offer here, even if a graph sends a field with that name.
fn attach_reading(row: &mut serde_json::Value) {
    use mecha_core::capture::{Lane, Shape};
    use serde_json::json;
    row["shape"] = json!(serde_json::from_value::<Shape>(row["shape"].clone()).ok());
    row["lane"] = json!(serde_json::from_value::<Lane>(row["lane"].clone()).ok());
    if let Some(words) = crate::commands::tasks::offer_for(row) {
        row["offer"] = json!(words);
    } else if let Some(fields) = row.as_object_mut() {
        fields.remove("offer");
    }
}

/// Put each task's run beside it, and **only where there was one**.
///
/// A task nobody ever handed to the agent gets no `run` key at all, rather
/// than an empty one. That absence is what the card reads as `idle`, and it
/// is the common case — most of a board is things the owner typed. An
/// object saying "no outcome recorded" on every hand-written task would put
/// every one of them into the state reserved for a delegation that broke.
fn attach_runs(board: &mut serde_json::Value, dir: &std::path::Path) {
    let Some(items) = board["items"].as_array_mut() else {
        return;
    };
    // Only the marker can tell whether a run the board still names is alive.
    // `tasks work` restores `waiting_on` on every exit it controls, and a
    // SIGKILL is not one, so a killed run names the agent on the board
    // forever. This read clears nothing: a dead marker stays on disk until
    // `RunMarkers::running` is next asked about that task.
    let alive = crate::commands::tasks::markers()
        .and_then(|m| m.live_markers())
        .map(|(markers, _)| markers)
        .unwrap_or_default();

    let mut questions = None;
    for task in items.iter_mut() {
        let marker = task["id"].as_str().and_then(|key| alive.get(key));
        let held = task["waiting_on"] == crate::commands::tasks::AGENT;
        if held && marker.is_none() && task["id"].is_string() {
            task["stalled"] = true.into();
        }
        let Some(id) = task["session"].as_str().map(str::to_string) else {
            continue;
        };
        task["run"] = run_summary(dir, &id);
        if held && task["status"] == "waiting" && task["stalled"] != true {
            if let Some(live) = marker
                .filter(|m| m.session.as_ref() == Some(&id))
                .and_then(|m| m.live.as_ref())
            {
                task["run"]["live"] = serde_json::json!(live);
            }
        }
        let workflow = task["id"].as_str().and_then(|key| {
            let w = mecha_core::workflow::WorkflowStore::default_store()
                .and_then(|s| s.get(key))
                .ok()?;
            (w.task_id.as_deref() == Some(key) && w.session_id.as_deref() == Some(&id)).then_some(w)
        });
        if let Some(w) = &workflow {
            task["run"]["started_by"] = serde_json::json!(w.started_by);
            if w.state == "failed" && !task["run"]["recorded"].as_bool().unwrap_or(false) {
                task["run"]["conclusion"] = serde_json::json!("failed");
            }
        }
        if matches!(
            task["run"]["stop_cause"].as_str(),
            Some("parked" | "interrupted") | None
        ) {
            let items = questions.get_or_insert_with(|| {
                mecha_core::questions::QuestionStore::open_existing_default()
                    .and_then(|s| s.items().ok())
                    .unwrap_or_default()
            });
            // The same bound the run feed uses: a question from an earlier
            // delegation cannot describe a later run on the same transcript.
            let since = workflow.as_ref().and_then(|w| {
                w.events
                    .iter()
                    .rev()
                    .find(|e| e.kind == "started")
                    .map(|e| e.at)
            });
            if task["id"].as_str().is_some_and(|task| {
                mecha_core::questions::Question::dismissed_for_run(items, task, &id, since)
                    .is_some()
            }) {
                task["run"]["question_dismissed"] = true.into();
            }
        }
    }
}

/// Is `id` exactly one ordinary path component — never a root, a `..`, empty,
/// or more than one segment?
///
/// A denylist of specific characters was the first cut here and a review
/// caught it citing the wrong file for its own precedent (`valid_key`, an
/// **allowlist**, lives in `chat.rs`) while pointing at the deeper gap: a
/// denylist is complete only for the platform it was checked against.
/// `std::path::Component::Normal` is what the standard library itself calls
/// "an ordinary path segment", so asking it directly — one `Normal`
/// component and nothing else — is correct on whatever platform this runs
/// on rather than needing its own list of what that platform's separators
/// and prefixes are.
pub(super) fn is_bare_path_component(id: &str) -> bool {
    let mut components = std::path::Path::new(id).components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

/// How the run on a session went — or that nobody can say.
///
/// **Three answers, never two.** An outcome record says how the loop stopped;
/// its *absence* on a session that exists says the run did not get as far as
/// recording one — a crash, a kill, or a transcript written before the record
/// existed. That third answer is reported as itself and never folded into
/// either of the others: doctor's rule that a rate over a zero denominator is
/// `None` and never zero, one surface over, where the consequence of getting
/// it wrong is a delegation that died reading exactly like one nobody started
/// (or, in the other direction, every run from before this shipped shouting
/// that it failed).
///
/// The last outcome wins. A session is resumed by answering a question, and
/// what the owner is deciding about is where it stands now.
///
/// **Resolved by name, not by search.** `Session::find` scans the whole
/// session directory and reads the header of every transcript in it, because
/// it accepts an id *prefix*; the board always stores a full id, and
/// `Session::create` names a file `<id>.jsonl`, so a `join` answers it. The
/// first cut called `find` once per delegated task — 423 header reads apiece
/// on this box, on a route polled every five seconds — while carrying a
/// comment claiming it was bounded. The scan survives only as the fallback
/// for a stored id that is somehow not a filename.
fn run_summary(dir: &std::path::Path, session_id: &str) -> serde_json::Value {
    // `session_id` is the board's own `session` field off `kg_task_list` — a
    // read on somebody else's store, not a value this process minted — and
    // it reaches this join with nothing between them. `Path::join` discards
    // `dir` entirely for an absolute argument, so an id shaped like
    // `/etc/passwd` or containing `..` would otherwise be resolved with no
    // containment check at all. `is_bare_path_component` refuses it the same
    // way `chat.rs`'s `valid_key` refuses a session key before it becomes a
    // directory component: a real session id is never a path.
    if !is_bare_path_component(session_id) {
        // Not silent: a `session` field shaped like a path means the graph
        // store is corrupt or being actively pushed at, and the refusal
        // otherwise renders identically to an ordinary swept transcript —
        // "an unreadable store reports as a dash, never as zero," one
        // finding over. Costs nothing on the common path, where this never
        // fires.
        tracing::warn!("refusing a session id shaped like a path: {session_id:?}");
        return serde_json::json!({ "recorded": false, "transcript": false });
    }
    let direct = dir.join(format!("{session_id}.jsonl"));
    let path = if direct.is_file() {
        direct
    } else {
        match mecha_core::session::Session::find(dir, session_id) {
            Ok(p) => p,
            // The transcript is gone. Not "the run failed" and not "it
            // finished": the record this answer is made of is missing.
            Err(_) => return serde_json::json!({ "recorded": false, "transcript": false }),
        }
    };
    // Use the last outcome's own calls, even when the owner resumed the
    // task. Taint still covers the whole conversation.
    let Ok(turn) = mecha_core::conclusion::Turn::read(&path, None) else {
        return serde_json::json!({ "recorded": false, "transcript": true });
    };
    let taint = turn.taint;
    let Some(stats) = &turn.stats else {
        return serde_json::json!({ "recorded": false, "transcript": true, "taint": taint });
    };
    let ending = turn.ending(false, false);
    serde_json::json!({
        "recorded": true,
        "transcript": true,
        "taint": taint,
        // When the run ended, for Tasks → Background's newest-first list.
        // `null` on a record from before the field.
        "ended_at": stats.ended_at,
        // `None` when the loop never named one; the page renders that as
        // unknown rather than as completion, for the reason above.
        "stop_cause": stats.stop_cause,
        // **`cut_short`, which is `StopCause::cut_short()` and not
        // `is_early()`.** The two disagree on exactly one variant —
        // `Interrupted` — and that is the variant a person pressing stop
        // produces, which is the system working and must never read as a
        // failure. Shipping `is_early()` under this name put the broad
        // definition behind the narrow word: harmless only because the page
        // happened to test `stop_cause === 'interrupted'` on the line before
        // it read this, so reordering two lines or adding one consumer would
        // have rendered every stopped run as failed. `cut_short()` exists
        // precisely because there were once two definitions and they
        // disagreed; using the other one here recreated that.
        "cut_short": stats.stop_cause.is_some_and(|c| c.cut_short()),
        // The one word for how it ended (`mecha_core::conclusion`), from
        // the same record as the fields around it. Wider than `cut_short`:
        // a run a shutdown ended is `incomplete` here and not cut short
        // there, because this asks whether the owner got the whole answer.
        // A question it parked reads `needs-you` from its stop cause; the
        // card joins whether that question is still open. `errored` is
        // false because this is only reached with an outcome record, and a
        // run that errored wrote none.
        "conclusion": ending.conclusion,
        "blocked_by": ending.blocked_by,
        // The silent failure: the model stopped of its own accord with its
        // last call failed and answered as though it had not. An observation
        // rather than an error — a task whose right answer is "that file does
        // not exist" ends this way legitimately — so the card shows it and
        // does not rule on it.
        "ended_on_failed_call": stats.ended_on_failed_call,
        // The evidence `ready for review` is supposed to arrive with.
        "turns": stats.turns,
        "tool_calls": stats.tool_calls,
        // Never `tool_errors` alone: a denial is the approver doing its job,
        // and averaging it into failure is how a read-only run reports the
        // harness working as a harness fault.
        "tool_errors": stats.tool_errors,
        "tool_denied": stats.tool_denied,
        "tool_staged": stats.tool_staged,
    })
}

#[derive(serde::Deserialize)]
pub struct TaskSetBody {
    pub task: String,
    pub notes: Option<String>,
    pub now: Option<bool>,
    pub status: Option<String>,
    pub due: Option<String>,
    pub defer: Option<String>,
    pub context: Option<String>,
}

impl TaskSetBody {
    fn argv(&self) -> Option<Vec<&str>> {
        let mut args = vec!["tasks", "set", self.task.as_str()];
        for (flag, value) in [
            ("--status", &self.status),
            ("--due", &self.due),
            ("--defer", &self.defer),
            ("--context", &self.context),
        ] {
            if let Some(v) = value {
                args.extend([flag, v]);
            }
        }
        if self.notes.is_some() {
            args.push("--notes-stdin");
        }
        if let Some(now) = self.now {
            args.extend(["--now", if now { "true" } else { "false" }]);
        }
        if args.len() == 3 {
            return None;
        }
        args.extend(["--surface", "web"]);
        Some(args)
    }
}

#[derive(serde::Deserialize)]
pub struct AutoBody {
    shape: String,
    on: bool,
}

pub async fn task_auto() -> Response {
    automatic(None).await
}

pub async fn set_task_auto(Json(body): Json<AutoBody>) -> Response {
    automatic(Some(body)).await
}

async fn automatic(change: Option<AutoBody>) -> Response {
    use mecha_core::capture::auto::AutoStarts;
    match tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let home = mecha_core::work::mecha_home()?;
        let settings = match change {
            Some(edit) => AutoStarts::change(&home, &edit.shape, edit.on)?,
            None => AutoStarts::read(&home)?,
        };
        Ok(AutoStarts::kinds()
            .map(|word| (word, settings.since(word)))
            .collect::<std::collections::BTreeMap<_, _>>())
    })
    .await
    {
        Ok(Ok(rows)) => Json(rows).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct TaskLaneBody {
    task: String,
    lane: String,
}

pub async fn task_lane(State(state): St, Json(body): Json<TaskLaneBody>) -> Response {
    if !graph_id(&body.task) {
        return invalid();
    }
    verb(
        &state,
        &[
            "tasks",
            "lane",
            "--surface",
            "web",
            "--",
            &body.task,
            &body.lane,
        ],
    )
    .await
}

#[derive(serde::Deserialize)]
pub struct TaskShapeBody {
    task: String,
    shape: String,
}

pub async fn task_shape(State(state): St, Json(body): Json<TaskShapeBody>) -> Response {
    verb(
        &state,
        &[
            "tasks",
            "shape",
            "--surface",
            "web",
            "--",
            &body.task,
            &body.shape,
        ],
    )
    .await
}

/// POST /api/tasks/set — through the one driver.
/// Omitted fields stay omitted: the unset-vs-clear distinction is the
/// tool's, and flattening it here would wipe due dates on status changes.
pub async fn task_set(State(state): St, Json(body): Json<TaskSetBody>) -> Response {
    if !graph_id(&body.task) {
        return invalid();
    }
    let Some(args) = body.argv() else {
        return (StatusCode::BAD_REQUEST, "nothing to change\n").into_response();
    };
    // The readout is this request's only if its record was written after
    // the request began: a repeated tap crosses no line and records nothing,
    // and must not show the earlier tap's appraisal as its own (review).
    let began = chrono::Utc::now();
    let out = if let Some(notes) = body.notes.as_deref() {
        // Notes can contain newlines, NULs or more than one argument can hold.
        match super::review::self_json_input_within(&state, &args, 120, Some(notes)).await {
            Ok(value) => value.to_string(),
            Err(e) => return (StatusCode::CONFLICT, format!("{e}\n")).into_response(),
        }
    } else {
        match super::review::verb_output(&state, &args).await {
            Ok(out) => out,
            Err(refusal) => return *refusal,
        }
    };
    let closure = body
        .status
        .as_deref()
        .and_then(|to| closure_readout(&body.task, to, began));
    Json(serde_json::json!({ "ok": true, "output": out.trim(), "closure": closure }))
        .into_response()
}

/// The move this request just made, and what the closure appraisal said,
/// read back from the closure record — or `None` when the latest record for
/// the task is not this move (a status change that crossed no line, or a
/// record older than the request that could not have been written by it).
fn closure_readout(
    task: &str,
    to: &str,
    began: chrono::DateTime<chrono::Utc>,
) -> Option<serde_json::Value> {
    use mecha_core::closure::{ClosureStore, Entry};
    let store = ClosureStore::open_existing_default()?;
    let (t, readout) = store.move_since(task, to, began).ok()??;
    let (readout, follow_up_staged, project) = match readout {
        Some(Entry::Readout {
            readout,
            follow_up_staged,
            project,
            ..
        }) => (readout, follow_up_staged, project),
        _ => (None, false, None),
    };
    Some(serde_json::json!({
        "move": t.kind,
        "to": t.to,
        "readout": readout,
        "follow_up_staged": follow_up_staged,
        "project": project,
    }))
}

#[derive(serde::Deserialize)]
pub struct TaskWorkBody {
    pub task: String,
    pub note: Option<String>,
}

/// POST /api/tasks/work — run a task in the background.
///
/// **Detached and unattended**, which are two decisions rather than one.
/// Detached because this is a whole agent run that can take twenty minutes,
/// and a request holding a connection open for that is a request that times
/// out — the mail page's drafting verbs spawn the same way, and the board is
/// the meeting point rather than the child.
///
/// Unattended because the approver in this process cannot reach a child
/// process: the web approval cards belong to a chat session's `RunContext`,
/// and a spawned `mecha tasks work` builds its own agent. So the run takes
/// the trigger posture — reads run, sends stage, anything needing approval is
/// refused, apart from work inside the task's own folder
/// (`setup::works_unasked`) — which is D3's rule exactly: *a run gets more permission by
/// acquiring a human, never by asking for one*. The way to give this run more
/// is to open its conversation, where `ask` mode's cards already work.
///
/// **The task's conversation is continued, and the run is told which kind
/// of continuing it is** ([`Continue`]). `tasks work --resume` continues a
/// transcript and opens with the hand-over's words — *the owner has handed
/// this over and left; carry on from what you have both agreed above*.
/// Those are true of a conversation this process holds, where the card's
/// tap is the same act as the chat's *let it carry on without me*. They are
/// false of a transcript that is merely on disk — the board names one after
/// every run, and a finished run's has no owner in it (review of #940) — so
/// that one is continued with `--pick-up`, whose words are true of it: the
/// owner asked for the task to be worked again and is not here. The run
/// then remembers what the earlier one did instead of doing it again (the
/// owner's preference, 2026-12-05). A task with no conversation, or one whose
/// transcript the child finds it cannot continue, gets a new one seeded
/// from the record. Every copy this process holds is released first
/// (`chat::release_for_task_run`): a fresh run beside a conversation still
/// held here would leave two transcripts for one task, and a continued one
/// would leave two writers on one.
///
/// **The answer is what happened** (`mail::spawn_announced`): started, once
/// the child's run marker names the child's own pid, or a 409 with the
/// reason the child gave for exiting. What happens after that is on the
/// board: `waiting_on` names the agent while the run is in flight and the
/// owner when it stops, so the page derives the card's state from the store
/// rather than from anything the run says about itself (D5, D16).
pub async fn task_work(State(state): St, Json(body): Json<TaskWorkBody>) -> Response {
    let task = body.task.trim();
    if !task_id_ok(task) {
        return (StatusCode::BAD_REQUEST, "which task?\n").into_response();
    }
    // The record, through the same door the board page reads it through.
    let board =
        match super::review::self_json(&state, &["tasks", "list", "--closed", "--json"]).await {
            Ok(board) => board,
            Err(e) => {
                return (
                    StatusCode::BAD_GATEWAY,
                    format!("the board could not be read, so nothing was started: {e:#}\n"),
                )
                    .into_response()
            }
        };
    let Some(row) = board["items"]
        .as_array()
        .and_then(|items| items.iter().find(|t| t["id"].as_str() == Some(task)))
    else {
        // A row that did not arrive is unknown, not absent (`find_task_row`,
        // review of #293): the board is printed with its `truncated` flag.
        if board["truncated"].as_bool() == Some(true) {
            return (
                StatusCode::BAD_GATEWAY,
                format!(
                    "{task} is not in the board's answer, which the server truncated — it may \
                     exist past the cut, so nothing was started\n"
                ),
            )
                .into_response();
        }
        return (StatusCode::NOT_FOUND, format!("no such task: {task}\n")).into_response();
    };
    // Refused here, before anything is released or spawned. The child would
    // refuse a closed task too, but it writes its run marker *before* the
    // board move that finds the closure, so that one refusal can be seen as
    // a start (review of #940). A task closed between this read and the
    // child's move is still the child's to refuse, and may read as started.
    if let Some(status) = row["status"]
        .as_str()
        .filter(|s| mecha_core::closure::is_closed_status(s))
    {
        return (
            StatusCode::CONFLICT,
            format!("it is closed ({status}) — reopen it to run it\n"),
        )
            .into_response();
    }
    let named = row["session"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let open = match super::chat::release_for_task_run(&state, task, named).await {
        Ok(open) => open,
        Err(e) => return (StatusCode::CONFLICT, format!("{e:#}\n")).into_response(),
    };
    let argv = work_argv(
        task,
        Continue::of(open.as_deref(), named),
        body.note.as_deref(),
        false,
    );
    super::mail::start_response(
        spawn_task_run(task, &argv).await,
        "running in the background",
    )
}

/// Oldest due first, independently of wake seats and the wake cap.
async fn run_checks(
    state: &super::WebState,
    store: &mecha_core::workflow::WorkflowStore,
    rows: &[mecha_core::workflow::Workflow],
    board: &serde_json::Value,
) {
    use mecha_core::{
        trigger::TriggerStore,
        wait::{Failure, CHECK_CHILD_TIMEOUT},
    };
    let now = chrono::Utc::now();
    let mut due: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let at = row.wait.as_ref()?.due_at()?;
            (at <= now && task_id_ok(&row.id)).then_some((at, row))
        })
        .collect();
    due.sort_by_key(|(at, _)| *at);
    let mut checks = Vec::new();
    for (_, row) in due {
        if checks.len() == 3 || TriggerStore::paused_default().is_some() {
            break;
        }
        let token = match store.reserve_check(row, board, now) {
            Ok(Some(token)) => token,
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!("could not reserve check for {}: {e:#}", row.id);
                continue;
            }
        };
        let task = &row.id;
        checks.push(async move {
            // A held check returns null. A crash, malformed reply or timeout
            // is a failed sample. Never forward the child's diagnostic.
            let outcome = match super::review::self_json_within(
                state,
                &["tasks", "check-wait", task, &token],
                CHECK_CHILD_TIMEOUT.as_secs(),
            )
            .await
            {
                Ok(value) => {
                    serde_json::from_value(value).unwrap_or(Some(Err(Failure::Unavailable)))
                }
                Err(e) if e.is::<tokio::time::error::Elapsed>() => Some(Err(Failure::Timeout)),
                Err(_) => Some(Err(Failure::Unavailable)),
            };
            store.finish_poll(task, &token, chrono::Utc::now(), outcome)
        });
    }
    for result in futures::future::join_all(checks).await {
        if let Err(e) = result {
            tracing::warn!("could not save a task check: {e:#}");
        }
    }
}

/// The minute pass over waits for a serve that came up without a chat,
/// where nothing here can hold a task's conversation. With one, the pass
/// that wakes follow-ups runs it.
pub(super) fn spawn_wait_checks(state: super::WebState) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            if let Err(e) = wake_waits(&state).await {
                tracing::warn!("checking task waits: {e:#}");
            }
        }
    });
}

/// The board is read once per pass. A failed read can still raise a
/// deadline, but cannot establish that either task is safe to start.
pub(super) async fn wake_waits(state: &super::WebState) -> anyhow::Result<()> {
    use mecha_core::{
        feature::Feature, questions::QuestionStore, trigger::TriggerStore, workflow::WorkflowStore,
    };
    if state.gate.refusal(Feature::Tasks).await.is_some() {
        return Ok(());
    }
    let store = WorkflowStore::default_store()?;
    let (mut due, unread) = store.readable()?;
    for e in unread {
        tracing::warn!("a workflow was skipped by the wait pass: {e:#}");
    }
    due.retain(|w| w.wait.as_ref().is_some_and(|a| a.needs_check()));
    if due.is_empty() {
        return Ok(());
    }
    due.sort_by_key(|w| w.wait.as_ref().map(|a| a.since));
    let board = read_board(state).await.unwrap_or_else(|e| {
        tracing::warn!("cannot check the task board: {e:#}");
        serde_json::Value::Null
    });
    run_checks(state, &store, &due, &board).await;
    let questions = QuestionStore::open(QuestionStore::default_root()?)?;
    let seats = crate::commands::tasks::permits()?;
    let mut started = 0;
    for w in due {
        let task = &w.id;
        let may_start = started < 3
            && TriggerStore::paused_default().is_none()
            && seats.live().len() < seats.capacity();
        let claim =
            match store.check_wait(&w, &questions, &board, chrono::Utc::now(), may_start, |n| {
                n.post_best_effort()
            }) {
                Ok(Some(claim)) => claim,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!("checking wait for {task}: {e:#}");
                    continue;
                }
            };
        if TriggerStore::paused_default().is_some() {
            if let Err(e) = store.return_wake(task, &claim.token) {
                tracing::warn!("could not hold the wake of {task}: {e:#}");
            }
            continue;
        }
        match start_wait(state, task, &claim).await {
            Ok(()) => started += 1,
            Err(e) => {
                tracing::warn!("could not start {task}: {e:#}");
                // One failed write must not cost the other waits this pass:
                // the claim ages out and is taken back.
                if let Err(e) =
                    store.refuse_wake(task, &claim.token, &questions, chrono::Utc::now(), |n| {
                        n.post_best_effort()
                    })
                {
                    tracing::warn!("could not record the refusal for {task}: {e:#}");
                }
            }
        }
    }
    Ok(())
}

async fn start_wait(
    state: &super::WebState,
    task: &str,
    claim: &mecha_core::wait::Claim,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        task_id_ok(task) && task_id_ok(&claim.session),
        "invalid task or session"
    );
    let open = super::chat::release_for_task_run(state, task, Some(&claim.session)).await?;
    anyhow::ensure!(
        open.as_ref().is_none_or(|id| id == &claim.session),
        "a different conversation is open"
    );
    let mut argv = work_argv(task, Continue::PickedUp(&claim.session), None, false);
    argv.extend(["--wake-wait".into(), claim.token.clone()]);
    match spawn_task_run(task, &argv).await? {
        super::mail::Start::Refused(why) => anyhow::bail!("{why}"),
        // An unannounced child may still start. It returns its own claim
        // on a later refusal. Never race it by launching a second copy.
        super::mail::Start::Started | super::mail::Start::StillStarting => Ok(()),
    }
}

/// Same process and marker handshake as the task card.
pub(super) async fn start_brief(
    state: &super::WebState,
    task: &str,
    version: &str,
    session: Option<&str>,
) -> anyhow::Result<()> {
    anyhow::ensure!(task_id_ok(task), "Invalid task id.");
    anyhow::ensure!(session.is_none_or(task_id_ok), "Invalid session.");
    super::chat::release_for_task_run(state, task, session).await?;
    let mut argv = work_argv(
        task,
        session.map_or(Continue::Fresh, Continue::PickedUp),
        None,
        false,
    );
    argv.push(format!("--start-brief={version}"));
    match spawn_task_run(task, &argv).await? {
        super::mail::Start::Started => Ok(()),
        super::mail::Start::StillStarting => Ok(()),
        super::mail::Start::Refused(reason) => anyhow::bail!("{reason}"),
    }
}

/// A task id this page may put on a command line and in a marker's file
/// name: one ordinary path segment that no parser reads as a flag.
fn task_id_ok(task: &str) -> bool {
    !task.is_empty() && !task.starts_with('-') && is_bare_path_component(task)
}

/// Which conversation a task run continues, and so what it is told as it
/// starts (`tasks::handover_prompt`, `tasks::pick_up_prompt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Continue<'a> {
    /// None: a new conversation, seeded from the task's record.
    Fresh,
    /// One the owner had open in the chat: the hand-over.
    HandedOver(&'a str),
    /// One nobody had open — an earlier run's, or a chat long closed: the
    /// task is picked back up in it.
    PickedUp(&'a str),
}

impl<'a> Continue<'a> {
    /// `open` is the conversation this process held and has just released;
    /// `named` is the session the board row names. A held one wins: the
    /// owner was in it. The board's name is the store's own string and
    /// reaches a command line here, so one a parser could read as a flag,
    /// or that is not a single path segment, continues nothing. `open` is
    /// not checked for shape: it is the id of a live session this process
    /// held, off that session and not off the board.
    ///
    /// **This checks the name's shape, never whose conversation it is.**
    /// The board's `session` is a field a model can write
    /// (`kg_task_update`). Whose it is is asked on each arm where the
    /// conversation is in hand, by one predicate
    /// (`tasks::recorded_as_this_tasks`): `open` is the copy under the
    /// task's own key, or one the board named whose own record says it is
    /// this task's (`chat::release_for_task_run`); `named` is asked by the
    /// child where the transcript is opened (`tasks::can_pick_up`), which
    /// starts a new conversation over one that is not.
    fn of(open: Option<&'a str>, named: Option<&'a str>) -> Self {
        match (open, named) {
            (Some(session), _) => Continue::HandedOver(session),
            (None, Some(session)) if task_id_ok(session) => Continue::PickedUp(session),
            _ => Continue::Fresh,
        }
    }
}

/// The command line of a detached task run. `again` is the chat's hand-over,
/// which starts whatever the board says about who holds the task; the card's
/// run leaves it off, so a task with a run in flight is refused, by the
/// child, with its reason.
fn work_argv(task: &str, carry_on: Continue, note: Option<&str>, again: bool) -> Vec<String> {
    let mut argv: Vec<String> = vec![
        "tasks".into(),
        "work".into(),
        task.into(),
        "--unattended".into(),
    ];
    if again {
        argv.push("--again".into());
    }
    match carry_on {
        Continue::Fresh => {}
        Continue::HandedOver(session) => {
            argv.push("--resume".into());
            argv.push(session.into());
        }
        Continue::PickedUp(session) => {
            argv.push("--resume".into());
            argv.push(session.into());
            argv.push("--pick-up".into());
        }
    }
    if let Some(note) = note.map(str::trim).filter(|s| !s.is_empty()) {
        argv.push("--note".into());
        argv.push(note.into());
    }
    argv
}

/// Spawn a task run and wait until it has announced itself or refused: the
/// run marker for this task, written by this child and no other.
async fn spawn_task_run(task: &str, argv: &[String]) -> std::io::Result<super::mail::Start> {
    let markers = crate::commands::tasks::markers();
    let task = task.to_string();
    super::mail::spawn_announced(argv, move |pid| {
        markers
            .as_ref()
            .ok()
            .and_then(|m| m.peek(&task))
            .is_some_and(|m| m.pid == pid)
    })
    .await
}

#[derive(serde::Deserialize)]
pub struct TaskPlanBody {
    pub session: String,
    #[cfg(feature = "memory-prototype")]
    pub task: Option<String>,
}

#[cfg(feature = "memory-prototype")]
use mecha_core::memory_session::StoredSteps;

#[cfg(feature = "memory-prototype")]
async fn stored_steps(task: String) -> Option<StoredSteps> {
    static READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
    bounded_steps_read(&READS, std::time::Duration::from_millis(500), move || {
        let home = mecha_core::work::mecha_home().ok()?;
        mecha_core::memory_session::read_task_steps(&home, &task).ok()
    })
    .await
}

#[cfg(feature = "memory-prototype")]
async fn bounded_steps_read(
    reads: &'static tokio::sync::Semaphore,
    limit: std::time::Duration,
    read: impl FnOnce() -> Option<StoredSteps> + Send + 'static,
) -> Option<StoredSteps> {
    // A timeout cannot cancel a blocking file read. Keep its permit until
    // it exits so repeated polls cannot fill the blocking pool.
    let permit = reads.try_acquire().ok()?;
    let read = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        read()
    });
    tokio::time::timeout(limit, read)
        .await
        .ok()?
        .ok()?
        .filter(|steps| !steps.items.is_empty())
}

/// POST /api/tasks/plan. The transcript precedes the background step write,
/// so even an explicit clear wins. A missing or unreadable session returns
/// 200 with the task's verified stored list and its own provenance, or 404
/// if no stored list is available.
pub async fn task_plan(State(_): St, Json(body): Json<TaskPlanBody>) -> Response {
    use mecha_core::{session::Session, tool::todo::TodoTool};
    let id = body.session.trim();
    if id.is_empty() {
        return (StatusCode::BAD_REQUEST, "which session?\n").into_response();
    }
    let found = Session::default_dir()
        .and_then(|dir| Session::find(&dir, id))
        .and_then(|path| Session::load(&path))
        .map(|(meta, convo)| (meta.id, TodoTool::from_transcript(&convo.messages)));
    if let Ok((_, Some(todo))) = &found {
        return Json(serde_json::json!({"todo": todo, "source": "transcript"})).into_response();
    }
    #[cfg(feature = "memory-prototype")]
    if let Some(task) = body.task {
        if let Some(steps) = stored_steps(task).await {
            let wrote = found
                .as_ref()
                .is_ok_and(|(current, _)| steps.writers.contains(current));
            return Json(serde_json::json!({
                "todo": steps.items,
                "source": "stored",
                "taint": steps.taint,
                "earlier": !wrote,
                "generation": steps.generation,
                "revision": steps.revision,
                "plan_revision": steps.plan_revision,
            }))
            .into_response();
        }
    }
    match found {
        Ok(_) => Json(serde_json::json!({"todo": [], "source": "transcript"})).into_response(),
        // Only a readable session can tell us it has no plan. Keep a
        // broken transcript distinguishable from an empty one.
        Err(e) => (StatusCode::NOT_FOUND, format!("{e:#}\n")).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct TaskSourceBody {
    pub task: String,
}

/// POST /api/tasks/source — what the task was captured from, in full.
///
/// **The pointer is on the board and the bytes come from the source**, which
/// is the same split `/api/outbox/{id}` uses for a draft: ids on the wire,
/// content from the store, because a reviewer reading one thing while acting
/// on another is what these surfaces exist to prevent. The page already holds
/// `captured_from` from `/api/tasks` — enough to decide whether to *offer* a
/// way back — and asks here only when somebody actually opens it, so a board
/// of twenty tasks does not fetch twenty mail threads.
///
/// Through the CLI like every other verb here, so the one reader per kind is
/// `mecha tasks source`'s and the page cannot drift from the terminal. Its
/// budget is `self_text`'s minutes rather than seconds: following a mail
/// pointer pays an MCP startup and may refresh an OAuth token.
///
/// **The answer is third-party text and reaches the page as text**, never as
/// anything a run reads back. Nothing here re-enters a prompt and no taint
/// moves: these bytes were accounted for when the mail was first read.
pub async fn task_source(State(state): St, Json(body): Json<TaskSourceBody>) -> Response {
    let task = body.task.trim();
    if task.is_empty() {
        return (StatusCode::BAD_REQUEST, "which task?\n").into_response();
    }
    match super::mail::self_text(&state, &["tasks", "source", task]).await {
        Ok(text) => text.into_response(),
        // A source that cannot be read is not a task without one. The card
        // says which, because a broken pointer and a hand-typed task look
        // identical from a blank panel.
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct TaskStopBody {
    pub task: String,
}

/// POST /api/tasks/stop — ask the run working a task to stop.
///
/// Synchronous, unlike starting one: writing a sentinel is instant, and the
/// answer worth having is whether there was anything to stop. `tasks stop`
/// says so rather than pretending, and that distinction has to survive the
/// wire — a page told "ok" for a stop that stopped nothing will show the run
/// as ended while it carries on.
///
/// It does not kill anything. The run finishes its current step and keeps the
/// partial turn, exactly as Ctrl-C does in a terminal — Copilot's documented
/// recovery for a stuck session is to unassign and reassign, and there is no
/// excuse for reproducing that.
pub async fn task_stop(State(state): St, Json(body): Json<TaskStopBody>) -> Response {
    let task = body.task.trim();
    if task.is_empty() {
        return (StatusCode::BAD_REQUEST, "which task?\n").into_response();
    }
    verb(&state, &["tasks", "stop", task]).await
}

#[derive(serde::Deserialize)]
pub struct TaskChatBody {
    pub task: String,
}

/// POST /api/tasks/chat — open the conversation about a task.
///
/// **D2, which the detached path had quietly dropped.** *"The run is a
/// conversation from the start, not a fire-and-forget job"* — and `ask mecha`
/// spawned an unattended child, so the board moved to `waiting` on the tap
/// and the only conversation available was the one you could read afterwards.
/// This opens the same chat surface everything else here uses: the model's
/// transcript streams to the page, voice and uploads work because they are
/// the chat's, a question is a card, and typing at a run in flight is
/// steering the loop already understands.
///
/// **Nothing on the board moves.** `waiting_on` names who has the ball, and
/// while the owner is in the conversation they do — so the card stays where
/// it was instead of vanishing out of the view it was tapped in. The session
/// id is recorded on the task, because that link is how the card offers the
/// way back, and it is set by the harness rather than by the model (D5).
///
/// Returns the session id and not the key: the page navigates to
/// `#chat/<id>`, whose `resume` already hands back the live key when this
/// process holds the conversation. One door into the chat view.
pub async fn task_chat(State(state): St, Json(body): Json<TaskChatBody>) -> Response {
    let task_id = body.task.trim().to_string();
    if task_id.is_empty() {
        return (StatusCode::BAD_REQUEST, "which task?\n").into_response();
    }
    match super::chat::open_task_conversation(&state, &task_id).await {
        Ok(session) => Json(serde_json::json!({ "session": session })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}\n")).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct TaskHandoverBody {
    pub task: String,
    pub note: Option<String>,
}

/// POST /api/tasks/handover — let the conversation carry on without you.
///
/// **The crossing between the two postures**, and the only place the choice
/// is made. Planning happens in a chat session in this process, where a
/// question is a card and an answer is a second away; autonomous work happens
/// in a detached child, where a question **ends the run** and waits in the
/// question store until morning. Neither is more capable — the chat loop runs
/// unattended just as long — the difference is what happens when nobody is
/// there, and that is a fact about the owner rather than about the run.
///
/// What crossing buys, precisely: its questions park in the question store
/// instead of standing as a card that holds the run, its seat and the
/// model until someone answers (a typed turn's card has had no limit since
/// 2026-12-12), and the board can honestly say `waiting on mecha`,
/// because now it is. And it outlives a restart of `mecha-serve`: the
/// shipped unit's `KillMode=mixed` kills what is left of the unit's cgroup
/// once the main process exits, so the child is launched in a scope of its
/// own (`serve/detach.rs`; raised in review of #938, ruled 2026-12-05).
///
/// Release first, then spawn. Reversing them would have two processes willing
/// to append to one transcript for as long as the child takes to start, which
/// is the failure every `resume` surface here is guarded against.
pub async fn task_handover(State(state): St, Json(body): Json<TaskHandoverBody>) -> Response {
    let task = body.task.trim().to_string();
    if !task_id_ok(&task) {
        return (StatusCode::BAD_REQUEST, "which task?\n").into_response();
    }
    let session = match super::chat::release_task_conversation(&state, &task).await {
        Ok(id) => id,
        Err(e) => return (StatusCode::CONFLICT, format!("{e:#}\n")).into_response(),
    };
    let argv = work_argv(
        &task,
        Continue::HandedOver(&session),
        body.note.as_deref(),
        true,
    );
    // Answered with what happened, like the card's run. A child that refuses
    // *after* the release leaves a conversation this process no longer holds
    // and no run, and the chat page that asked is still open on it — where
    // the next thing typed would start a second, empty conversation under
    // the task's key. So that refusal is told apart from a release that was
    // refused (`released`), and the page leaves for the board with the
    // reason: the board still names the session, and the card's *chat* resumes it.
    //
    // Every failure past this point is past the release — a child that could
    // not be spawned at all as much as one that refused (review of #940).
    let released = |why: String| {
        (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "released": true, "error": why })),
        )
            .into_response()
    };
    match spawn_task_run(&task, &argv).await {
        Ok(super::mail::Start::Refused(why)) => released(why),
        Err(e) => released(format!("its run could not be started: {e:#}")),
        started => super::mail::start_response(
            started,
            "handed over — it carries on from here, and its questions will wait for you",
        ),
    }
}

#[derive(serde::Deserialize)]
pub struct TaskSteerBody {
    pub task: String,
    pub text: String,
}

/// POST /api/tasks/steer — redirect a run in flight without stopping it.
///
/// **The one thing a detached run could not be told.** Everything else the
/// card offers is a fact about the board; this is text for the run itself,
/// and the run is in another process — so it travels the way `stop` does, as
/// a file the runner polls, and lands in the same `queued_input` a TUI's
/// typed steering goes into. The loop sees what it always saw: an
/// instruction arriving on the message that carries the tool results.
///
/// Synchronous, unlike `work`. Queueing is a file write, and the answer the
/// page needs — *was anything actually running?* — is known immediately;
/// spawning it detached would report success for a run that had already
/// ended, which is the confusion `stop`'s non-zero exit was written to stop.
pub async fn task_steer(State(state): St, Json(body): Json<TaskSteerBody>) -> Response {
    let task = body.task.trim();
    let text = body.text.trim();
    if task.is_empty() {
        return (StatusCode::BAD_REQUEST, "which task?\n").into_response();
    }
    if text.is_empty() {
        // Nothing to say is not an instruction. Refused here rather than
        // queued, because an empty steer would still cost the run a turn's
        // attention on a user message with no content in it.
        return (StatusCode::BAD_REQUEST, "steer it with what?\n").into_response();
    }
    verb(&state, &["tasks", "steer", task, text]).await
}

#[derive(serde::Deserialize)]
pub struct TaskAddBody {
    name: String,
    due: Option<String>,
    context: Option<String>,
    lane: Option<String>,
    notes: Option<String>,
    project: Option<String>,
}

impl TaskAddBody {
    fn argv(&self) -> Option<Vec<&str>> {
        let name = self.name.trim();
        if name.is_empty()
            || self
                .lane
                .as_deref()
                .is_some_and(|l| !matches!(l, "yours" | "mecha" | "shared"))
            || self.project.as_deref().is_some_and(|p| !graph_id(p))
        {
            return None;
        }
        let mut args = vec!["tasks", "add", "--surface", "web", "--json"];
        for (flag, value) in [
            ("--due", &self.due),
            ("--context", &self.context),
            ("--lane", &self.lane),
            ("--project", &self.project),
        ] {
            if let Some(v) = value.as_deref().filter(|s| !s.is_empty()) {
                args.extend([flag, v]);
            }
        }
        if self.notes.is_some() {
            args.push("--notes-stdin");
        }
        args.extend(["--", name]);
        Some(args)
    }
}

pub async fn task_add(State(state): St, Json(body): Json<TaskAddBody>) -> Response {
    use serde_json::json;
    let Some(args) = body.argv() else {
        return invalid();
    };
    let created = match super::review::self_json_input_within(
        &state,
        &args,
        120,
        body.notes.as_deref(),
    )
    .await
    {
        Ok(v) => v,
        Err(e) => return (StatusCode::CONFLICT, format!("{e}\n")).into_response(),
    };
    // The insert has committed. A second submit would create a duplicate.
    let Some(id) = created["id"].as_str().filter(|id| graph_id(id)) else {
        return Json(json!({"ok":true,"warning":"Task added without a usable id. Could not read or start it."})).into_response();
    };
    let mut answer = json!({"ok":true,"id":id});
    if created["project_layout"] == "checklist" {
        return Json(answer).into_response();
    }
    if body
        .lane
        .as_deref()
        .is_some_and(|lane| created["lane"] != lane)
    {
        answer["warning"] = json!("Task added. Who does it was not saved. No work started.");
        return Json(answer).into_response();
    }
    if matches!(body.lane.as_deref(), Some("mecha" | "shared")) {
        // Give the ordinary start its shape when available. The reader owns
        // its own lock and seat and can decline without blocking a manual start.
        let _ =
            super::review::self_json_within(&state, &["tasks", "read", id, "--json"], 120).await;
        let run = task_work(
            State(state),
            Json(TaskWorkBody {
                task: id.into(),
                note: None,
            }),
        )
        .await;
        let ok = run.status().is_success();
        let bytes = axum::body::to_bytes(run.into_body(), 65536)
            .await
            .unwrap_or_default();
        if ok {
            answer["run"] = serde_json::from_slice(&bytes).unwrap_or_default();
        } else {
            answer["warning"] = json!(format!(
                "Task added. Could not start mecha. {}",
                String::from_utf8_lossy(&bytes).trim()
            ));
        }
    } else {
        super::read_capture(id);
    }
    Json(answer).into_response()
}

#[derive(serde::Deserialize)]
pub struct ParseBody {
    pub text: String,
}

/// POST /api/tasks/parse — what a capture says about *when* (B2).
///
/// **In-process, and the only handler here that spawns nothing.** Every other
/// verb on this page drives a `mecha …` child, which is right when the child
/// owns something — the board, the outbox, a run. This owns nothing: it is
/// `capture::find_when`, a pure function over a string, called while somebody
/// is typing. A child process per keystroke would pay a fork and an MCP
/// startup to answer a question with no state in it, which is how a feature
/// meant to make capture cheaper makes it slower than the form it replaces.
///
/// The `/triggers` rule is untouched by that: it says a UI must not reach past
/// what the command line can do, and `mecha tasks add` runs the same function
/// on the same string. Nothing here is reachable only from a browser.
///
/// **Returns the span, never a rewritten name.** The page draws a dismissable
/// chip and sends the owner's words unchanged; Things' side of the one
/// disagreement the surveyed apps have.
pub async fn task_parse(State(state): St, Json(body): Json<ParseBody>) -> Response {
    let _ = state;
    match mecha_core::capture::find_when(&body.text) {
        Some(w) => Json(serde_json::json!({
            "due": w.due,
            "text": w.text,
            "start": w.start,
            "end": w.end,
        }))
        .into_response(),
        // A capture with no date is the ordinary case, not a failure — most
        // things somebody types have no deadline in them.
        None => Json(serde_json::json!(null)).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct NoteBody {
    pub text: String,
}

/// POST /api/notes — the owner's own words, staged to the graph as an
/// episode (`kg note`); entities named in it are linked on landing.
///
/// `--` before the text because a note is prose and prose can start with a
/// dash; without it clap reads the owner's first word as a flag it does not
/// have and refuses the capture.
pub async fn note(State(state): St, Json(body): Json<NoteBody>) -> Response {
    let text = body.text.trim();
    if text.is_empty() {
        return (StatusCode::BAD_REQUEST, "an empty note\n").into_response();
    }
    verb(&state, &["kg", "note", "--", text]).await
}

#[derive(serde::Deserialize)]
pub struct NoteEditBody {
    /// The episode key from a `kg_notes` row — not the `uid`, which names
    /// the row but cannot write to it.
    pub source_id: String,
    pub text: String,
}

/// POST /api/notes/edit — rewrite one note in place.
///
/// The whole edit lives in `mecha kg note --edit`, including the part that
/// matters (the note's original `occurred_at` is read back and preserved, so
/// fixing a typo does not restamp when the thing happened). This handler
/// only checks that both halves are present: a note page that could reach a
/// rewrite the terminal cannot is the shape `/tasks` and `/triggers` both
/// refuse.
pub async fn note_edit(State(state): St, Json(body): Json<NoteEditBody>) -> Response {
    let id = body.source_id.trim();
    let text = body.text.trim();
    if id.is_empty() {
        return (StatusCode::BAD_REQUEST, "which note?\n").into_response();
    }
    if text.is_empty() {
        // Emptying a note is not editing it, and there is deliberately no
        // delete here: a note is evidence, and what the graph derived from it
        // is retracted in review, not by blanking the record.
        return (
            StatusCode::BAD_REQUEST,
            "an empty note — clear it in review instead\n",
        )
            .into_response();
    }
    verb(&state, &["kg", "note", "--edit", id, "--", text]).await
}

#[derive(serde::Deserialize)]
pub struct FindQuery {
    pub q: String,
}

/// GET /api/find?q= — `kg search` (the TUI /find verb), for the notes page's search box.
pub async fn find(
    State(state): St,
    axum::extract::Query(query): axum::extract::Query<FindQuery>,
) -> Response {
    let q = query.q.trim();
    if q.is_empty() {
        return Json(serde_json::json!([])).into_response();
    }
    match self_json(&state, &["kg", "search", q, "--json"]).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct EntityQuery {
    pub name: String,
}

/// GET /api/entity — everything the graph knows about one entity, the
/// `kg_entity` envelope verbatim: node, facts (tier and polarity
/// included), episodes, interaction recency, coverage. Ambiguity is the
/// tool's own disambiguation envelope, passed through for the page to
/// render as a candidate list.
///
/// This page existing is itself part of review-on-use: opening an entity
/// is a review trigger, so the unreviewed (`tier != "reviewed"`) facts it
/// shows carry verdict buttons — wired to `/api/queue/shadow/verdict`,
/// the same owner-shaped path the review page uses.
pub async fn entity(
    State(state): St,
    axum::extract::Query(q): axum::extract::Query<EntityQuery>,
) -> Response {
    let name = q.name.trim();
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "name is required
",
        )
            .into_response();
    }
    match self_json(&state, &["kg", "entity", name, "--json"]).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            format!(
                "{e:#}
"
            ),
        )
            .into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct RelatedQuery {
    pub name: String,
    pub hops: Option<u8>,
}

/// GET /api/related — the bounded neighborhood around one node, the
/// `kg_related` envelope verbatim. This is the one graph *rendering* the
/// evidence supports: 1–2 hops around the entity being read, never a global
/// view (`NOTES-GRAPH-DESIGN.md` §2.2 — a graph rendering is a scoped
/// answer to a question, not a homepage).
pub async fn related(
    State(state): St,
    axum::extract::Query(q): axum::extract::Query<RelatedQuery>,
) -> Response {
    let name = q.name.trim();
    if name.is_empty() {
        return (StatusCode::BAD_REQUEST, "name is required\n").into_response();
    }
    // Clamped here as well as tool-side, because this string becomes an argv.
    let hops = q.hops.unwrap_or(1).clamp(1, 2).to_string();
    match self_json(&state, &["kg", "related", name, "--hops", &hops, "--json"]).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct TimelineQuery {
    pub name: String,
}

/// GET /api/timeline — bi-temporal history for one entity, the `kg_timeline`
/// envelope verbatim: superseded facts beside what replaced them, and the
/// episode timeline. The entity page shows only `valid_from` without this;
/// history is the other half of the store's answer.
pub async fn timeline(
    State(state): St,
    axum::extract::Query(q): axum::extract::Query<TimelineQuery>,
) -> Response {
    let name = q.name.trim();
    if name.is_empty() {
        return (StatusCode::BAD_REQUEST, "name is required\n").into_response();
    }
    match self_json(&state, &["kg", "timeline", name, "--json"]).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct FactBody {
    pub subject: String,
    pub predicate: String,
    pub object: Option<String>,
    pub value: Option<String>,
    pub statement: Option<String>,
}

/// POST /api/facts — the owner states a fact, through `mecha kg assert`.
///
/// Lands live, never in the review queue: the owner asserting something is
/// an instruction, not an inference — the CLI's rule, relayed not
/// re-implemented. The response carries the graph's own account (the
/// composed statement, or its refusal naming the unresolvable subject), so
/// the page shows the store's words. A connection is a fact whose object is
/// a node, so this route is also "connect these two" — `edges` is a view.
pub async fn fact(State(state): St, Json(body): Json<FactBody>) -> Response {
    let subject = body.subject.trim();
    let predicate = body.predicate.trim();
    if subject.is_empty() || predicate.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "a fact needs a subject and a predicate\n",
        )
            .into_response();
    }
    let object = body
        .object
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let value = body
        .value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if object.is_none() && value.is_none() {
        return (
            StatusCode::BAD_REQUEST,
            "a fact needs an object (an entity) or a value (a literal)\n",
        )
            .into_response();
    }
    let mut args: Vec<&str> = vec!["kg", "assert"];
    if let Some(v) = value {
        args.extend(["--value", v]);
    }
    if let Some(s) = body
        .statement
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.extend(["--statement", s]);
    }
    args.push("--");
    args.push(subject);
    args.push(predicate);
    if let Some(o) = object {
        args.push(o);
    }
    verb(&state, &args).await
}

#[derive(serde::Deserialize)]
pub struct RetractBody {
    pub uid: String,
}

/// POST /api/facts/retract — retract one fact by uid, through
/// `mecha kg retract`. Never a text match: the uid came off the entity
/// envelope the owner is looking at, so what is retracted is what was
/// tapped. The reviewed-tier deliberately has no other web mutation — a
/// refute is for shadow facts, and this is the owner ending or correcting
/// a belief the store holds.
pub async fn fact_retract(State(state): St, Json(body): Json<RetractBody>) -> Response {
    let uid = body.uid.trim();
    if uid.is_empty() {
        return (StatusCode::BAD_REQUEST, "which fact?\n").into_response();
    }
    verb(&state, &["kg", "retract", "--", uid]).await
}

/// Spawn `mecha-graph` and relay its own words — the owner's curation lane
/// (merge, and the proposals family), deliberately NOT on the MCP tool
/// surface the model sees. `$MECHA_GRAPH_BIN` overrides the `PATH` lookup,
/// the same convention as `serve/proposals.rs`.
///
/// Unlike `verb`, a refusal relays the child's whole stderr, not its last
/// line: `resolve_one` refuses an ambiguous name with the candidate list,
/// and on a no-undo verb that list is the answer, not noise around it.
async fn graph_verb(args: &[&str]) -> Response {
    let bin = std::env::var("MECHA_GRAPH_BIN").unwrap_or_else(|_| "mecha-graph".into());
    let mut cmd = tokio::process::Command::new(&bin);
    if let Some(dir) = super::child_cwd() {
        cmd.current_dir(dir);
    }
    let out =
        // 120s, matching `verb_output` for far cheaper verbs — and the
        // timeout message tells the truth about what a timeout here means:
        // dropping the `output()` future does NOT kill the child (no
        // `kill_on_drop`, deliberately — killing a no-undo merge mid-write
        // risks partial state), so the verb may well complete after the page
        // gave up. The first version said "timed out" and let the owner
        // believe the merge had not happened while it quietly finished.
        match tokio::time::timeout(std::time::Duration::from_secs(120), cmd.args(args).output())
            .await
        {
            Err(_) => {
                return (
                    StatusCode::GATEWAY_TIMEOUT,
                    "timed out waiting — the verb may still be finishing in the background. \
                     Re-open the entity and check what actually happened before retrying.\n",
                )
                    .into_response()
            }
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!(
                    "`{bin}` not found — install mecha-graph, or set MECHA_GRAPH_BIN to its path\n"
                ),
                )
                    .into_response()
            }
            Ok(Err(e)) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("spawning {bin}: {e:#}\n"),
                )
                    .into_response()
            }
            Ok(Ok(out)) => out,
        };
    if out.status.success() {
        if args.first() == Some(&"--json") {
            return match serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                Ok(value) => Json(value).into_response(),
                Err(_) => (
                    StatusCode::BAD_GATEWAY,
                    "Could not read the graph reply. Check the board before retrying.",
                )
                    .into_response(),
            };
        }
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Json(serde_json::json!({ "output": stdout })).into_response();
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let reason = stderr.trim();
    let reason = if reason.is_empty() { "failed" } else { reason };
    (StatusCode::CONFLICT, format!("{reason}\n")).into_response()
}

// Graph ids are single command arguments. Accept neither names nor flags.
fn graph_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn invalid() -> Response {
    (
        StatusCode::BAD_REQUEST,
        "Check the task or project details.\n",
    )
        .into_response()
}

pub async fn projects() -> Response {
    graph_verb(&["--json", "projects", "list"]).await
}

#[derive(serde::Deserialize)]
pub struct Create {
    name: String,
    #[serde(default)]
    insist: bool,
}

pub async fn project_create(Json(body): Json<Create>) -> Response {
    let name = body.name.trim();
    if name.is_empty() {
        return invalid();
    }
    let mut args = vec!["--json", "projects", "create"];
    if body.insist {
        args.push("--insist");
    }
    args.extend(["--", name]);
    graph_verb(&args).await
}

#[derive(serde::Deserialize)]
pub struct Project {
    id: String,
}

async fn listing(verb: &str, id: &str, value: Option<&str>) -> Response {
    if !graph_id(id) {
        return invalid();
    }
    let mut args = vec!["--json", "projects", verb, "--", id];
    args.extend(value);
    graph_verb(&args).await
}

pub async fn project_adopt(Json(p): Json<Project>) -> Response {
    listing("adopt", &p.id, None).await
}

pub async fn project_pin(Json(p): Json<Project>) -> Response {
    listing("pin", &p.id, Some("1")).await
}

pub async fn project_unpin(Json(p): Json<Project>) -> Response {
    listing("unpin", &p.id, None).await
}

pub async fn project_archive(Json(p): Json<Project>) -> Response {
    listing("archive", &p.id, None).await
}

pub async fn project_restore(Json(p): Json<Project>) -> Response {
    listing("restore", &p.id, None).await
}

#[derive(serde::Deserialize)]
pub struct Layout {
    id: String,
    layout: String,
}

pub async fn project_layout(Json(p): Json<Layout>) -> Response {
    if !matches!(p.layout.as_str(), "list" | "checklist") {
        return invalid();
    }
    listing("set-layout", &p.id, Some(&p.layout)).await
}

#[derive(serde::Deserialize)]
pub struct Rename {
    id: String,
    name: String,
}

pub async fn project_rename(Json(p): Json<Rename>) -> Response {
    let name = p.name.trim();
    if name.is_empty() {
        return invalid();
    }
    listing("rename", &p.id, Some(name)).await
}

pub async fn task_rename(State(state): St, Json(t): Json<Rename>) -> Response {
    let name = t.name.trim();
    if name.is_empty() || !graph_id(&t.id) {
        return invalid();
    }
    // The graph's rename verb can also rename people. Require a board row.
    let Ok(board) = page_board(&state).await else {
        return (StatusCode::BAD_GATEWAY, "Could not check the task.").into_response();
    };
    if !board["items"]
        .as_array()
        .is_some_and(|items| items.iter().any(|row| row["id"] == t.id))
    {
        return invalid();
    }
    graph_verb(&["rename", "--", &t.id, name]).await
}

#[derive(serde::Deserialize)]
pub struct Filing {
    task: String,
    // Require an explicit empty string to clear. A missing field is a mistake.
    project: String,
}

pub async fn task_project(Json(t): Json<Filing>) -> Response {
    if !graph_id(&t.task) || (!t.project.is_empty() && !graph_id(&t.project)) {
        return invalid();
    }
    graph_verb(&[
        "task-project",
        "--actor",
        "owner",
        "--surface",
        "web",
        "--",
        &t.task,
        &t.project,
    ])
    .await
}

#[derive(serde::Deserialize)]
pub struct ReturnTask {
    task: String,
}

pub async fn task_bring_back(Json(t): Json<ReturnTask>) -> Response {
    if !graph_id(&t.task) {
        return invalid();
    }
    graph_verb(&[
        "task-bring-back",
        "--actor",
        "owner",
        "--surface",
        "web",
        "--",
        &t.task,
    ])
    .await
}

#[derive(serde::Deserialize)]
pub struct CreateEntityBody {
    pub name: String,
    /// One of the graph's closed type set; empty means person, the common
    /// case for a create-on-miss.
    #[serde(default)]
    pub node_type: String,
}

/// POST /api/entity/create — a node nothing in the graph proposed, created
/// from the lookup's own dead end. Relays `mecha-graph new-person` /
/// `new-node`, whose refusals carry the graph's rules verbatim: an existing
/// name is refused with the node that holds it, and an unknown type with
/// the closed set.
pub async fn entity_create(State(state): St, Json(body): Json<CreateEntityBody>) -> Response {
    let name = body.name.trim();
    if name.is_empty() {
        return (StatusCode::BAD_REQUEST, "a name, at least\n").into_response();
    }
    let _ = &state;
    let t = body.node_type.trim();
    if t.is_empty() || t == "person" {
        graph_verb(&["new-person", "--", name]).await
    } else {
        graph_verb(&["new-node", "--type", t, "--", name]).await
    }
}

#[derive(serde::Deserialize)]
pub struct MergeBody {
    /// The node that stays — the open page's node, by id.
    pub keep_id: String,
    /// The duplicate to fold into it: name, alias or id, resolved graph-side.
    pub dup: String,
}

/// POST /api/entity/merge — fold a duplicate into the open entity, through
/// `mecha-graph proposals file-merge --accept`: the owner's one-gesture
/// merge, and the graph's one no-undo verb always leaves a decided proposal
/// behind it. An ambiguous duplicate name is refused with the candidate
/// list — on a no-undo verb, a guessed resolution is the worst outcome, so
/// the refusal is the feature.
pub async fn entity_merge(State(state): St, Json(body): Json<MergeBody>) -> Response {
    let keep = body.keep_id.trim();
    let dup = body.dup.trim();
    if keep.is_empty() || dup.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "which node stays, and which folds in?\n",
        )
            .into_response();
    }
    let _ = &state;
    graph_verb(&["proposals", "file-merge", "--accept", "--", keep, dup]).await
}

#[derive(serde::Deserialize)]
pub struct OrderMove {
    pub task: String,
    pub position: f64,
}

#[derive(serde::Deserialize)]
pub struct OrderBody {
    pub moves: Vec<OrderMove>,
}

/// The most positions one drag may write. Later drags write only the stretch
/// that moved, but the **first** drag in a view places every task in it
/// (`placeMove`: 1..n where nothing was placed), so the bound is the size of
/// the largest view, not the drag distance — an unprocessed capture inbox can
/// be hundreds (found in review of #935). Each move is one `mecha-graph`
/// spawn — measured at about 15 ms a write (2026-12-01, release build) — so
/// a thousand is about 15 s, inside the page's 90 s deadline on a save.
pub const ORDER_MAX: usize = 1000;

/// Refuse a batch before anything is written: an empty or oversized batch, a
/// task id that is not one token, a position that is not a finite number.
pub fn order_refusal(moves: &[OrderMove]) -> Option<String> {
    if moves.is_empty() {
        return Some("nothing to place".into());
    }
    if moves.len() > ORDER_MAX {
        return Some(format!(
            "{} positions in one drag; at most {ORDER_MAX}",
            moves.len()
        ));
    }
    for m in moves {
        let id = m.task.trim();
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Some(format!("{:?} is not a task id", m.task));
        }
        if !m.position.is_finite() {
            return Some(format!("{}'s position is not a finite number", id));
        }
    }
    None
}

/// POST /api/tasks/order — the owner's drag on the board: each moved task's
/// new place, through `mecha-graph task-position` (the owner's lane; it is
/// not on `kg_task_update`, so no model can rearrange the list). Validated
/// whole before the first write; written in order, and the first refusal is
/// relayed verbatim with the rest left unwritten — a position is
/// presentation, and a half-applied drag is fixed by the next one.
pub async fn task_order(State(state): St, Json(body): Json<OrderBody>) -> Response {
    let _ = &state;
    if let Some(why) = order_refusal(&body.moves) {
        return (StatusCode::BAD_REQUEST, format!("{why}\n")).into_response();
    }
    for m in &body.moves {
        let pos = m.position.to_string();
        let r = graph_verb(&["task-position", "--", m.task.trim(), &pos]).await;
        if !r.status().is_success() {
            return r;
        }
    }
    Json(serde_json::json!({ "placed": body.moves.len() })).into_response()
}

/// POST /api/entity/alias — the add direction, symmetric with unalias: the
/// owner stating another way of saying this node's name. Same id-only
/// contract, same verbatim relay.
pub async fn entity_alias(State(state): St, Json(body): Json<UnaliasBody>) -> Response {
    let id = body.node_id.trim();
    let alias = body.alias.trim();
    if id.is_empty() || alias.is_empty() {
        return (StatusCode::BAD_REQUEST, "which node, and what name?\n").into_response();
    }
    verb(&state, &["kg", "alias", "--", id, alias]).await
}

#[derive(serde::Deserialize)]
pub struct UnaliasBody {
    /// The node's id — an id, never a name. On a conflation repair a name
    /// lookup could resolve through the very alias being removed.
    pub node_id: String,
    pub alias: String,
}

/// POST /api/entity/unalias — remove an alias from a node: the repair for a
/// name that belonged to somebody else, reachable the moment the entity
/// page surfaces it. Relays `mecha kg unalias` verbatim, refusals included.
pub async fn entity_unalias(State(state): St, Json(body): Json<UnaliasBody>) -> Response {
    let id = body.node_id.trim();
    let alias = body.alias.trim();
    if id.is_empty() || alias.is_empty() {
        return (StatusCode::BAD_REQUEST, "which node, and which alias?\n").into_response();
    }
    verb(&state, &["kg", "unalias", "--", id, alias]).await
}

#[derive(serde::Deserialize)]
pub struct NotesQuery {
    pub limit: Option<u64>,
}

/// GET /api/notes — recent notes, the `kg_notes` envelope verbatim.
///
/// `?limit=` rides through to `kg notes --limit`, clamped to 200 the way
/// `shadow` clamps its own. The enforcement point is the graph side's —
/// `kg_notes` in mecha-graph-mcp does `args["limit"].min(200)` (read there
/// 2026-08-30, not inferred) — and the clamp here only mirrors it so the two
/// repos drifting cannot turn this handler into an unbounded child read.
pub async fn notes(
    State(state): St,
    axum::extract::Query(query): axum::extract::Query<NotesQuery>,
) -> Response {
    let limit;
    let mut args = vec!["kg", "notes", "--json"];
    if let Some(n) = query.limit {
        limit = n.min(200).to_string();
        args.extend(["--limit", &limit]);
    }
    match self_json(&state, &args).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[cfg(test)]
mod plan_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn whole_capture_has_one_create_and_keeps_notes_off_argv() {
        use serde_json::json;
        let mut input = json!({"name":"--lamp", "lane":"shared", "project":"p-1", "context":"@box", "due":"today","notes":"paper"});
        let body: super::TaskAddBody = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(
            body.argv().unwrap(),
            [
                "tasks",
                "add",
                "--surface",
                "web",
                "--json",
                "--due",
                "today",
                "--context",
                "@box",
                "--lane",
                "shared",
                "--project",
                "p-1",
                "--notes-stdin",
                "--",
                "--lamp"
            ]
        );
        for (field, value) in [
            ("lane", "unknown"),
            ("project", "../p"),
            ("project", "--help"),
            ("name", " "),
        ] {
            let before = input[field].clone();
            input[field] = json!(value);
            let body: super::TaskAddBody = serde_json::from_value(input.clone()).unwrap();
            assert!(body.argv().is_none());
            input[field] = before;
        }
    }

    #[test]
    fn checklist_and_someday_have_no_offer_even_with_an_old_reading() {
        use serde_json::json;
        for field in ["parked_at", "project_layout"] {
            let mut row = json!({"status":"inbox","shape":"look-up","lane":"mecha","offer":"old"});
            row[field] = json!("checklist");
            super::attach_reading(&mut row);
            assert!(row["offer"].is_null());
        }
    }

    #[test]
    fn only_an_open_unstarted_task_in_its_offered_lane_has_an_offer() {
        use serde_json::json;
        let lookup = "mecha can look this up and say where it found the answer.";
        let contact = "mecha can find the contact details or draft the message for you to send.";
        let draft = "mecha can gather the material and write a draft, after you approve its plan.";
        let decide = "mecha can lay out the options and what each one means for you. You choose.";
        let wait = "mecha can watch for this and tell you when it happens.";
        for (shape, lane, mail_name, words) in [
            ("look-up", "mecha", None, lookup),
            ("reach-someone", "shared", None, contact),
            ("assemble-and-draft", "shared", None, draft),
            ("decide", "shared", None, decide),
            ("wait-for", "shared", None, wait),
            (
                "decide",
                "shared",
                Some("Mail from parts@example.com"),
                decide,
            ),
            (
                "wait-for",
                "shared",
                Some("Mail from parts@example.com"),
                wait,
            ),
            (
                "assemble-and-draft",
                "shared",
                Some("Mail from parts@example.com"),
                draft,
            ),
            (
                "reach-someone",
                "shared",
                Some("Mail from parts@example.com"),
                contact,
            ),
        ] {
            let mut task = json!({"status":"next","shape":shape,"lane":lane,"offer":"untrusted",
                                  "name":mail_name.unwrap_or("Check the lamps")});
            if mail_name.is_some() {
                task["captured_from"] = json!({"kind":"mail","label":"Count the crates"});
            }
            super::attach_reading(&mut task);
            assert_eq!(task["offer"], words);
            for (field, value) in [
                ("status", json!("done")),
                ("status", json!("dropped")),
                ("status", json!("future")),
                ("session", json!("lamp")),
                ("run", json!({})),
                ("waiting_on", json!("mecha")),
                (
                    "lane",
                    json!(if lane == "shared" { "mecha" } else { "shared" }),
                ),
                ("lane", json!("yours")),
                ("lane", json!("future")),
                ("shape", json!("owner-only")),
                ("shape", json!("list-item")),
                ("shape", json!("future")),
                ("shape", json!(null)),
            ] {
                let mut other = task.clone();
                other[field] = value.clone();
                super::attach_reading(&mut other);
                assert!(other.get("offer").is_none(), "{other}");
                if field == "lane" && value == "future" {
                    assert_eq!(other["lane"], "yours");
                }
            }
        }
        for (shape, lane, name) in [
            ("look-up", "mecha", Some("Mail")),
            (
                "reach-someone",
                "shared",
                Some("Mail from parts@example.com open crates"),
            ),
            ("reach-someone", "shared", None),
            ("assemble-and-draft", "shared", Some("Open the crates")),
            ("assemble-and-draft", "shared", None),
            ("decide", "shared", Some("Open the crates")),
            ("wait-for", "shared", Some("Open the crates")),
            ("decide", "shared", None),
            ("wait-for", "shared", None),
        ] {
            let mut task = json!({"status":"next","shape":shape,"lane":lane,"offer":"untrusted",
                                  "name":name,"captured_from":{"kind":"mail"}});
            super::attach_reading(&mut task);
            assert!(task.get("offer").is_none(), "{task}");
        }
    }

    #[test]
    fn a_wait_offer_ends_when_the_task_is_already_waiting() {
        use serde_json::json;
        let task = json!({"status":"next","lane":"shared","shape":"wait-for","waiting_on":""});
        for (field, value, offered) in [
            ("status", json!("waiting"), false),
            ("waiting_on", json!("Pip"), false),
            ("wait", json!({"state":"waiting"}), false),
            ("wait", json!({"state":"expired"}), false),
            ("wait", json!({"state":"cancelled"}), true),
            ("wait", json!({"state":"fired"}), true),
        ] {
            let mut row = task.clone();
            row[field] = value;
            super::attach_reading(&mut row);
            assert_eq!(row["offer"].is_string(), offered, "{row}");
        }
    }

    #[test]
    fn task_edits_keep_empty_and_false_distinct_from_omission() {
        use serde_json::json;
        let edit = |v| serde_json::from_value::<super::TaskSetBody>(v).unwrap();
        assert!(edit(json!({"task":"t"})).argv().is_none());
        assert_eq!(
            edit(json!({"task":"t","notes":"","now":false}))
                .argv()
                .unwrap(),
            [
                "tasks",
                "set",
                "t",
                "--notes-stdin",
                "--now",
                "false",
                "--surface",
                "web"
            ]
        );
        assert_eq!(
            edit(json!({"task":"t","status":"working","due":""}))
                .argv()
                .unwrap(),
            [
                "tasks",
                "set",
                "t",
                "--status",
                "working",
                "--due",
                "",
                "--surface",
                "web"
            ]
        );
        assert!(
            serde_json::from_value::<super::TaskSetBody>(json!({"task":"t","now":"true"})).is_err()
        );
    }

    /// A drag's batch is refused whole before anything is written.
    #[test]
    fn an_order_batch_is_validated_before_any_write() {
        use super::{order_refusal, OrderMove, ORDER_MAX};
        let mv = |task: &str, position: f64| OrderMove {
            task: task.into(),
            position,
        };
        assert!(order_refusal(&[]).is_some(), "an empty drag places nothing");
        assert!(order_refusal(&[mv("task-1a2b", 1.0), mv("task-3c4d", 2.5)]).is_none());
        assert!(
            order_refusal(&[mv("task-1a2b", -3.0)]).is_none(),
            "negative is a place"
        );
        for bad in ["", "  ", "task 1", "task;rm", "../x"] {
            assert!(
                order_refusal(&[mv(bad, 1.0)]).is_some(),
                "{bad:?} must be refused"
            );
        }
        // A dash-led id is one token, and accepted on purpose: it reaches the
        // argv after `--`, so it is a task id there, never a flag.
        assert!(order_refusal(&[mv("--json", 1.0)]).is_none());
        assert!(order_refusal(&[mv("task-1", f64::NAN)]).is_some());
        assert!(order_refusal(&[mv("task-1", f64::INFINITY)]).is_some());
        let many: Vec<_> = (0..=ORDER_MAX)
            .map(|i| mv(&format!("task-{i}"), i as f64))
            .collect();
        assert!(order_refusal(&many).is_some(), "past ORDER_MAX is refused");
    }

    /// The card's run and the chat's hand-over, as the child reads them.
    #[test]
    fn a_task_run_is_asked_for_in_one_shape() {
        use super::{work_argv, Continue};
        assert_eq!(
            work_argv("task-1a2b", Continue::Fresh, None, false),
            ["tasks", "work", "task-1a2b", "--unattended"]
        );
        assert_eq!(
            work_argv("task-1a2b", Continue::PickedUp("s-77"), None, false),
            [
                "tasks",
                "work",
                "task-1a2b",
                "--unattended",
                "--resume",
                "s-77",
                "--pick-up"
            ]
        );
        assert_eq!(
            work_argv("task-1a2b", Continue::HandedOver("s-77"), Some("  "), false),
            [
                "tasks",
                "work",
                "task-1a2b",
                "--unattended",
                "--resume",
                "s-77"
            ]
        );
        assert_eq!(
            work_argv(
                "task-1a2b",
                Continue::HandedOver("s-77"),
                Some(" the short one "),
                true
            ),
            [
                "tasks",
                "work",
                "task-1a2b",
                "--unattended",
                "--again",
                "--resume",
                "s-77",
                "--note",
                "the short one"
            ]
        );
    }

    /// A task id reaches a command line and a marker's file name: one
    /// ordinary segment, and nothing a parser reads as a flag.
    #[test]
    fn a_task_id_is_one_segment_and_never_a_flag() {
        use super::task_id_ok;
        assert!(task_id_ok("task-1a2b3c4d"));
        for bad in ["", "--help", "-x", "../task-1", "a/b", "/etc/passwd", ".."] {
            assert!(!task_id_ok(bad), "{bad:?} must be refused");
        }
    }

    /// Both doors answer with what the child did, never with a bare spawn.
    #[test]
    fn both_hand_off_doors_wait_for_the_run_to_announce_itself() {
        let src = include_str!("board.rs");
        for door in ["pub async fn task_work(", "pub async fn task_handover("] {
            let body = &src[src.find(door).unwrap()..];
            let body = &body[..body.find("\n}\n").unwrap()];
            assert!(body.contains("spawn_task_run("), "{door}");
            assert!(!body.contains("spawn_detached_note("), "{door}");
        }
    }

    #[tokio::test]
    async fn reply_wait_polls_respect_pause_and_need_no_seat_or_code_mode() {
        use mecha_core::{
            trigger::TriggerStore,
            workflow::{Workflow, WorkflowStore},
        };
        use serde_json::json;
        let home = crate::testenv::HomeGuard::new("task-reply");
        let state = super::super::tests::test_state();
        let store = WorkflowStore::default_store().unwrap();
        let now = chrono::Utc::now();
        let since = now - chrono::Duration::minutes(6);
        let mut w = Workflow::new("task-mail".into(), "Check".into(), home.dir.clone(), since);
        w.task_id = Some(w.id.clone());
        w.session_id = Some("chat".into());
        w.state = "waiting".into();
        w.wait=Some(serde_json::from_value(json!({
            "id":"wait-mail","kind":"reply","what":"draft","then":"Check the order.",
            "since":since,"deadline":now+chrono::Duration::days(5),"session":"chat","state":"waiting",
            "reply":{"from":"crew@example.org","days":5,"root":home.dir,"server":"mail","release":"sent",
            "thread":{"account":"box","thread_id":"thread","message_id":"sent"}}
        })).unwrap());
        store.create(w).unwrap();
        let board = json!({"items":[{"id":"task-mail","session":"chat","status":"waiting"}]});
        let (_dir, fake, argv) = stand_in(Some(&board.to_string()));
        let reply = json!({"Ok":{"account":"box","thread_id":"thread","messages":[{"sender":"CREW@example.org","id":"answer","received":now,"automatic":false}]}});
        let script = std::fs::read_to_string(&fake)
            .unwrap()
            .replace("exit 1", &format!("echo '{reply}'"));
        std::fs::write(&fake, script).unwrap();
        let triggers = TriggerStore::open_default().unwrap();
        let seats = crate::commands::tasks::permits().unwrap();
        let _held: Vec<_> = (0..seats.capacity())
            .map(|_| seats.take("box").unwrap().unwrap())
            .collect();
        triggers.pause().unwrap();
        super::super::review::JSON_CHILD_EXE
            .scope(fake, async {
                super::wake_waits(&state).await.unwrap();
                assert!(!argv.exists());
                triggers.resume().unwrap();
                super::wake_waits(&state).await.unwrap();
                let called = std::fs::read_to_string(&argv).unwrap();
                assert!(
                    called.starts_with("tasks\ncheck-wait\ntask-mail") && !called.contains("crew")
                );
                let wait = store.get("task-mail").unwrap().wait.unwrap();
                assert_eq!(
                    wait.checked.unwrap().result,
                    mecha_core::wait::ResultOfCheck::Fired
                );
                assert_eq!(wait.state, mecha_core::wait::State::Waiting);
            })
            .await;
    }

    #[tokio::test]
    async fn wait_checks_pause_but_take_no_seat_and_do_not_publish_results() {
        use mecha_core::{
            trigger::TriggerStore,
            workflow::{Workflow, WorkflowStore},
        };
        use serde_json::json;
        let home = crate::testenv::HomeGuard::new("task-check");
        let state = super::super::tests::test_state();
        let store = WorkflowStore::default_store().unwrap();
        let now = chrono::Utc::now();
        let mut rows = Vec::new();
        for n in 1..=4 {
            let task = format!("task-{n}");
            let session = format!("session-{n}");
            rows.push(json!({"id":task,"session":session,"status":"waiting"}));
            let since = now - chrono::Duration::hours(n);
            let mut w = Workflow::new(task.clone(), "Stack crates".into(), home.dir.clone(), since);
            w.task_id = Some(task);
            w.session_id = Some(session.clone());
            w.state = "waiting".into();
            w.wait = Some(
                serde_json::from_value(json!({
                    "id":format!("wait-{n}"),"kind":"check","what":"the tally",
                    "then":"Compare totals.","since":since,"deadline":now+chrono::Duration::days(2),
                    "session":session,"state":"waiting","program":"tally()","baseline":"seven"
                }))
                .unwrap(),
            );
            store.create(w).unwrap();
        }
        let mut board = json!({"items":rows});
        crate::commands::tasks::attach_waits(&mut board, &store);
        let view = &board["items"][0]["wait"];
        assert_eq!(view["program"], "tally()");
        assert!(view.get("baseline").is_none() && view.get("changed").is_none());
        assert!(!view["line"].as_str().unwrap().contains("tally"));
        let (_dir, fake, argv) = stand_in(Some(&board.to_string()));
        let script = std::fs::read_to_string(&fake).unwrap().replace("exit 1",
            r#"echo '{"Ok":{"text":"eight","tools":[],"taint":{"private":true,"untrusted":true}}}'"#);
        std::fs::write(&fake, script).unwrap();
        let triggers = TriggerStore::open_default().unwrap();
        let seats = crate::commands::tasks::permits().unwrap();
        let _held: Vec<_> = (0..seats.capacity())
            .map(|_| seats.take("box").unwrap().unwrap())
            .collect();
        triggers.pause().unwrap();
        super::super::review::JSON_CHILD_EXE
            .scope(fake, async {
                super::wake_waits(&state).await.unwrap();
                assert!(!argv.exists());
                triggers.resume().unwrap();
                super::wake_waits(&state).await.unwrap();
                let called = std::fs::read_to_string(&argv).unwrap();
                assert!(
                    called.starts_with("tasks\ncheck-wait\ntask-") && !called.contains("tally")
                );
                assert!(store.get("task-1").unwrap().wait.unwrap().checked.is_none());
                for n in 2..=4 {
                    let row = store.get(&format!("task-{n}")).unwrap();
                    assert!(row.waiting());
                    assert_eq!(json!(row.wait)["changed"], "eight");
                }
                super::wake_waits(&state).await.unwrap();
                assert_eq!(json!(store.get("task-1").unwrap().wait)["changed"], "eight");
            })
            .await;
    }

    #[tokio::test]
    async fn two_polls_of_one_moment_share_a_board_read_and_its_failure() {
        use std::os::unix::fs::PermissionsExt;
        let _home = crate::testenv::HomeGuard::new("polled-board");
        let dir = mecha_core::testdir::TestDir::new("polled-board");
        let child = dir.join("board");
        std::fs::write(
            &child,
            "#!/bin/sh\necho x >> \"$0.reads\"\ntest -e \"$0.ok\" || exit 1\necho '{\"items\":[]}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o700)).unwrap();
        let reads = || {
            std::fs::read_to_string(child.with_extension("reads"))
                .unwrap()
                .lines()
                .count()
        };
        let state = super::super::tests::test_state();
        super::super::review::JSON_CHILD_EXE
            .scope(child.clone(), async {
                let (a, b) = tokio::join!(super::polled_board(&state), super::polled_board(&state));
                assert!(a.is_err() && b.is_err());
                assert_eq!(reads(), 1, "one failure, shared");
                std::fs::write(child.with_extension("ok"), "").unwrap();
                *state.board.lock().await = None;
                let (a, b) = tokio::join!(super::polled_board(&state), super::polled_board(&state));
                assert_eq!(a.unwrap(), b.unwrap());
                assert_eq!(reads(), 2, "one read, shared");
                // The owner's own page always asks.
                super::read_board(&state).await.unwrap();
                assert_eq!(reads(), 3);
            })
            .await;
    }

    #[tokio::test]
    async fn wait_check_timeout_kills_both_child_and_worker() {
        let dir = mecha_core::testdir::TestDir::new("check-timeout");
        let path = dir.join("pids");
        let mut command = tokio::process::Command::new("sh");
        command
            .args(["-c", r#"sleep 30 & echo "$$ $!" > "$1"; wait"#, "check"])
            .arg(&path);
        let e = super::super::review::json_child_within(command, 1, None)
            .await
            .unwrap_err();
        assert!(e.is::<tokio::time::error::Elapsed>());
        let pids = std::fs::read_to_string(path).unwrap();
        assert_eq!(pids.split_whitespace().count(), 2);
        let alive = |pid: &str| {
            let ps = std::process::Command::new("ps")
                .args(["-p", pid, "-o", "stat="])
                .output()
                .unwrap();
            let state = String::from_utf8_lossy(&ps.stdout);
            !state.trim().is_empty() && !state.trim().starts_with('Z')
        };
        assert!(alive(&std::process::id().to_string()));
        for pid in pids.split_whitespace() {
            // Orphans may remain zombies until the platform's reaper runs.
            for i in 0..50 {
                if !alive(pid) {
                    break;
                }
                assert!(i < 49, "process {pid} still running");
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }
    }

    #[tokio::test]
    async fn wait_pass_honors_pause_seats_refusal_and_the_three_oldest() {
        use mecha_core::{
            trigger::TriggerStore,
            workflow::{Workflow, WorkflowStore},
        };
        use serde_json::json;
        let home = crate::testenv::HomeGuard::new("task-wake");
        let state = super::super::tests::test_state();
        let store = WorkflowStore::default_store().unwrap();
        let now = chrono::Utc::now();
        let mut rows = Vec::new();
        for n in 1..=4 {
            let task = format!("task-{n}");
            let session = format!("session-{n}");
            rows.push(json!({"id":task,"session":session,"status":"waiting"}));
            let since = now - chrono::Duration::hours(n);
            let mut w = Workflow::new(task.clone(), "Pack lamps".into(), home.dir.clone(), since);
            w.task_id = Some(task);
            w.session_id = Some(session.clone());
            w.state = "waiting".into();
            w.wait = Some(serde_json::from_value(json!({
                "id":format!("wait-{n}"),"kind":"date","what":since+chrono::Duration::minutes(2),
                "then":"Count crates.","since":since,"deadline":now+chrono::Duration::days(2),
                "session":session,"state":"waiting"
            })).unwrap());
            store.create(w).unwrap();
        }
        // One file nobody can read holds up no other task's wait.
        std::fs::write(home.dir.join("workflows/task-broken.json"), "{").unwrap();
        assert!(store.list().is_err());
        let mut board = json!({"items":rows});
        crate::commands::tasks::attach_waits(&mut board, &store);
        let wait = &board["items"][0]["wait"];
        for field in [
            "kind", "what", "since", "deadline", "checked", "state", "line",
        ] {
            assert!(wait.get(field).is_some(), "{field}");
        }
        assert!(wait["line"].as_str().unwrap().contains("deadline"));
        let (_dir, fake, argv) = stand_in(Some(&board.to_string()));
        let triggers = TriggerStore::open_default().unwrap();
        triggers.pause().unwrap();
        super::super::review::JSON_CHILD_EXE.scope(fake.clone(), async {
            super::wake_waits(&state).await.unwrap();
            assert!(!argv.exists());
            triggers.resume().unwrap();
            let seats = crate::commands::tasks::permits().unwrap();
            let held: Vec<_> = (0..seats.capacity())
                .map(|_| seats.take("box").unwrap().unwrap())
                .collect();
            super::wake_waits(&state).await.unwrap();
            assert!(!argv.exists());
            drop(held);
            super::wake_waits(&state).await.unwrap();
            let called = std::fs::read_to_string(&argv).unwrap();
            assert!(called.starts_with("tasks\nwork\ntask-1\n--unattended\n--resume\nsession-1\n--pick-up\n--wake-wait\n"),"{called}");
            assert!(!called.contains("Count crates"));
            assert!(store.readable().unwrap().0.iter().all(Workflow::waiting));
            for row in store.readable().unwrap().0 {
                assert_eq!(json!(row.wait)["refusals"], 1);
            }
            let script = std::fs::read_to_string(&fake).unwrap().replace("exit 1", "exit 0");
            std::fs::write(&fake, script).unwrap();
            super::wake_waits(&state).await.unwrap();
            assert!(store.get("task-1").unwrap().waiting());
            assert_eq!(json!(store.get("task-1").unwrap().wait)["refusals"], 1);
            assert_eq!(store.readable().unwrap().0.iter().filter(|w| w.waiting()).count(), 1);
            super::wake_waits(&state).await.unwrap();
            assert!(!store.readable().unwrap().0.iter().any(Workflow::waiting));
        }).await;
    }

    /// A stand-in for this binary: `tasks list` answers with `board` (or
    /// fails when it is `None`), add and read succeed, and work records its arguments and
    /// refuses the way a real `tasks work` does — one `mecha: ` line, exit 1.
    fn stand_in(
        board: Option<&str>,
    ) -> (
        mecha_core::testdir::TestDir,
        std::path::PathBuf,
        std::path::PathBuf,
    ) {
        use std::os::unix::fs::PermissionsExt;
        let dir = mecha_core::testdir::TestDir::new("task-work");
        let (fake, argv, listed) = (dir.join("mecha"), dir.join("argv"), dir.join("board.json"));
        let list = match board {
            Some(board) => {
                std::fs::write(&listed, board).unwrap();
                format!("cat '{}'; exit 0", listed.display())
            }
            None => "echo 'mecha: the graph server did not start' >&2; exit 1".to_string(),
        };
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nif [ \"$1\" = --ready ]; then exit 0; fi\n\
                 if [ \"$2\" = list ]; then {list}; fi\n\
                 if [ \"$2\" = add ]; then cat >/dev/null; echo '{{\"id\":\"task-fin\",\"lane\":\"shared\"}}'; exit 0; fi\n\
                 if [ \"$2\" = read ]; then echo '{{\"items\":[]}}'; exit 0; fi\n\
                 printf '%s\\n' \"$@\" > '{}'\n\
                 echo 'working it out' >&2\n\
                 echo 'mecha: the model is busy with 1 background run(s)' >&2\nexit 1\n",
                argv.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        // `ExecutableFileBusy` is a file just written whose descriptor
        // another thread's fork still holds, for the instant before its own
        // exec. The doors under test run this through production code,
        // which does not retry, so the wait is here: once it has run, no
        // writer is left (CI on #945 answered 502 for a board that was
        // never read).
        let mut tries = 0;
        loop {
            match std::process::Command::new(&fake).arg("--ready").status() {
                Ok(_) => break,
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 20 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => panic!("the stand-in could not be run: {e}"),
            }
        }
        (dir, fake, argv)
    }

    /// The door, driven. It asks for the home's guard because every path
    /// through it reads the mecha home: `child_cwd` makes a directory under
    /// it for the child to start in, and a test holding no guard has that
    /// directory deleted under it by whichever test moved the home (macOS CI
    /// on c6281300d answered 502 for a board that was never read).
    async fn work(
        _home: &crate::testenv::HomeGuard,
        task: &str,
    ) -> (axum::http::StatusCode, String) {
        let response = super::task_work(
            axum::extract::State(super::super::tests::test_state()),
            axum::Json(super::TaskWorkBody {
                task: task.into(),
                note: None,
            }),
        )
        .await;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test]
    async fn a_refused_start_returns_the_created_task_and_never_starts_with_its_notes() {
        let _home = crate::testenv::HomeGuard::new("capture-start");
        let (_dir, fake, argv) =
            stand_in(Some(r#"{"items":[{"id":"task-fin","status":"inbox"}]}"#));
        super::super::review::JSON_CHILD_EXE
            .scope(fake, async {
                let response = super::task_add(
                    axum::extract::State(super::super::tests::test_state()),
                    axum::Json(
                        serde_json::from_value(serde_json::json!({
                            "name":"Polish fins", "lane":"shared", "notes":"private"
                        }))
                        .unwrap(),
                    ),
                )
                .await;
                assert!(response.status().is_success());
                let bytes = axum::body::to_bytes(response.into_body(), 65536)
                    .await
                    .unwrap();
                let reply: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(reply["id"], "task-fin");
                assert!(reply["warning"].as_str().unwrap().contains("model is busy"));
                assert_eq!(
                    std::fs::read_to_string(argv).unwrap(),
                    "tasks\nwork\ntask-fin\n--unattended\n"
                );
            })
            .await;
    }

    /// The whole door, against a stand-in binary: a run that refuses comes
    /// back as its own reason, and what it was asked is one fresh run, for a
    /// task the board names no conversation for.
    #[tokio::test]
    async fn run_in_background_answers_with_the_reason_a_run_refused() {
        let home = crate::testenv::HomeGuard::new("task-work-refused");
        let board = r#"{"today":"2026-01-05","items":[{"id":"task-1a2b3c4d","name":"Book the room","status":"next","session":null}]}"#;
        let (_dir, fake, argv) = stand_in(Some(board));
        super::super::review::JSON_CHILD_EXE
            .scope(fake, async {
                let (status, said) = work(&home, "task-1a2b3c4d").await;
                assert_eq!(status, axum::http::StatusCode::CONFLICT, "{said}");
                assert_eq!(said, "the model is busy with 1 background run(s)\n");
                assert_eq!(
                    std::fs::read_to_string(&argv).unwrap(),
                    "tasks\nwork\ntask-1a2b3c4d\n--unattended\n"
                );
                std::fs::remove_file(&argv).unwrap();

                // A task the board does not hold starts nothing.
                let (status, said) = work(&home, "task-9z9z9z9z").await;
                assert_eq!(status, axum::http::StatusCode::NOT_FOUND, "{said}");
                assert!(said.contains("no such task"), "{said}");
                // Nor does an id a parser would read as a flag, or as a path.
                for bad in ["--help", "../task-1a2b3c4d", " "] {
                    let (status, _) = work(&home, bad).await;
                    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{bad:?}");
                }
                assert!(!argv.exists(), "a refused request still ran something");
            })
            .await;
    }

    async fn work_in(
        _home: &crate::testenv::HomeGuard,
        state: super::super::WebState,
        task: &str,
    ) -> (axum::http::StatusCode, String) {
        let response = super::task_work(
            axum::extract::State(state),
            axum::Json(super::TaskWorkBody {
                task: task.into(),
                note: None,
            }),
        )
        .await;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Which continuing it is, from what was open and what the board names.
    #[test]
    fn a_held_conversation_is_handed_over_and_a_left_one_picked_up() {
        use super::Continue;
        assert_eq!(Continue::of(None, None), Continue::Fresh);
        assert_eq!(
            Continue::of(None, Some("s-earlier")),
            Continue::PickedUp("s-earlier")
        );
        // The owner was in the held one, whatever the board names.
        assert_eq!(
            Continue::of(Some("s-open"), Some("s-earlier")),
            Continue::HandedOver("s-open")
        );
        assert_eq!(
            Continue::of(Some("s-open"), None),
            Continue::HandedOver("s-open")
        );
        // The board's string reaches a command line: never as a flag, never
        // as a path.
        for bad in ["--note", "-x", "../s-1", "a/b"] {
            assert_eq!(Continue::of(None, Some(bad)), Continue::Fresh, "{bad:?}");
        }
    }

    /// A transcript nobody has open is picked back up, and never with the
    /// hand-over's bare `--resume`: the board names one after every run, and
    /// the hand-over's words — *carry on from what you have both agreed* —
    /// are false over a finished run's transcript (review of #940).
    #[tokio::test]
    async fn a_transcript_nobody_has_open_is_picked_up_not_handed_over() {
        // No transcript is made here: whether it can be continued is the
        // child's to find out, with the fresh run as its own fallback
        // (`tasks::what_to_continue`), so this door only names it.
        let home = crate::testenv::HomeGuard::new("task-work-fresh");
        let board = r#"{"today":"2026-01-05","items":[{"id":"task-1a2b3c4d","name":"Book the room","status":"next","session":"s-earlier-run"}]}"#;
        let (_dir, fake, argv) = stand_in(Some(board));
        super::super::review::JSON_CHILD_EXE
            .scope(fake, async {
                let (status, _) = work(&home, "task-1a2b3c4d").await;
                assert_eq!(status, axum::http::StatusCode::CONFLICT);
                assert_eq!(
                    std::fs::read_to_string(&argv).unwrap(),
                    "tasks\nwork\ntask-1a2b3c4d\n--unattended\n--resume\ns-earlier-run\n--pick-up\n"
                );
            })
            .await;
    }

    /// "Started" means *this* child's marker. Another run's marker for the
    /// same task — a sibling, or this process's own — vouches for nothing:
    /// the child that refused is still answered with its reason.
    #[tokio::test]
    async fn another_runs_marker_does_not_vouch_for_this_one() {
        let home = crate::testenv::HomeGuard::new("task-work-marker");
        crate::commands::tasks::markers()
            .unwrap()
            .mark_running_for("task-1a2b3c4d", None, Some("s-someone-else"))
            .unwrap();
        let board = r#"{"today":"2026-01-05","items":[{"id":"task-1a2b3c4d","name":"Book the room","status":"next","session":null}]}"#;
        let (_dir, fake, _argv) = stand_in(Some(board));
        super::super::review::JSON_CHILD_EXE
            .scope(fake, async {
                let (status, said) = work(&home, "task-1a2b3c4d").await;
                assert_eq!(status, axum::http::StatusCode::CONFLICT, "{said}");
                assert_eq!(said, "the model is busy with 1 background run(s)\n");
            })
            .await;
    }

    /// A conversation the owner has open is the one the run carries on —
    /// under the task's key, or under another key as the session the board
    /// names — and this process gives it up first.
    #[tokio::test]
    async fn a_conversation_open_in_the_chat_is_carried_on() {
        // Reads a session's kind: latched here, never left to another test.
        mecha_core::session::ignore_kind_env_for_tests();
        let home = crate::testenv::HomeGuard::new("task-work-open");
        for (key, on_the_board) in [("t-1a2b3c4d", false), ("chat-from-drawer", true)] {
            let chat = super::super::chat::test_chat();
            // Under the task's key the harness put it there; under another
            // it is the task's by its own record.
            let session = if on_the_board {
                super::super::chat::test_open_task_session(&chat, key, "task-1a2b3c4d").await
            } else {
                super::super::chat::test_open_session(&chat, key).await
            };
            let mut state = super::super::tests::test_state();
            state.chat = Some(std::sync::Arc::clone(&chat));
            let named = if on_the_board {
                format!("\"{session}\"")
            } else {
                "null".to_string()
            };
            let board = format!(
                r#"{{"today":"2026-01-05","items":[{{"id":"task-1a2b3c4d","name":"Book the room","status":"next","session":{named}}}]}}"#
            );
            let (_dir, fake, argv) = stand_in(Some(&board));
            super::super::review::JSON_CHILD_EXE
                .scope(fake, async {
                    let (status, _) = work_in(&home, state.clone(), "task-1a2b3c4d").await;
                    assert_eq!(status, axum::http::StatusCode::CONFLICT, "{key}");
                    assert_eq!(
                        std::fs::read_to_string(&argv).unwrap(),
                        format!("tasks\nwork\ntask-1a2b3c4d\n--unattended\n--resume\n{session}\n"),
                        "{key}"
                    );
                    assert!(!super::super::chat::test_holds(&chat, key).await, "{key}");
                })
                .await;
        }
    }

    /// The board's `session` is a field a model can write. An open chat it
    /// names that is not this task's is neither given up nor handed over:
    /// the chat is still held, and its name goes to the child only as a
    /// pick-up, where `tasks::can_pick_up` asks the same question of the
    /// transcript and starts a new conversation
    /// (`tasks::tests::only_this_tasks_own_conversation_is_picked_up`).
    #[tokio::test]
    async fn an_open_chat_the_board_names_that_is_not_this_tasks_is_left_alone() {
        let home = crate::testenv::HomeGuard::new("task-work-not-its");
        let chat = super::super::chat::test_chat();
        let session = super::super::chat::test_open_session(&chat, "the-owners-chat").await;
        let mut state = super::super::tests::test_state();
        state.chat = Some(std::sync::Arc::clone(&chat));
        let board = format!(
            r#"{{"today":"2026-01-05","items":[{{"id":"task-1a2b3c4d","name":"Book the room","status":"next","session":"{session}"}}]}}"#
        );
        let (_dir, fake, argv) = stand_in(Some(&board));
        super::super::review::JSON_CHILD_EXE
            .scope(fake, async {
                let (status, _) = work_in(&home, state.clone(), "task-1a2b3c4d").await;
                assert_eq!(status, axum::http::StatusCode::CONFLICT);
                assert_eq!(
                    std::fs::read_to_string(&argv).unwrap(),
                    format!(
                        "tasks\nwork\ntask-1a2b3c4d\n--unattended\n--resume\n{session}\n--pick-up\n"
                    ),
                    "never the hand-over's bare --resume"
                );
                assert!(super::super::chat::test_holds(&chat, "the-owners-chat").await);
            })
            .await;
    }

    /// A board cut short does not say a task is absent: nothing is started,
    /// and the answer is not "no such task".
    #[tokio::test]
    async fn run_in_background_does_not_read_a_truncated_board_as_no_such_task() {
        let home = crate::testenv::HomeGuard::new("task-work-truncated");
        let board = r#"{"today":"2026-01-05","truncated":true,"items":[{"id":"task-0000aaaa","name":"Another","status":"next"}]}"#;
        let (_dir, fake, argv) = stand_in(Some(board));
        super::super::review::JSON_CHILD_EXE
            .scope(fake, async {
                let (status, said) = work(&home, "task-1a2b3c4d").await;
                assert_eq!(status, axum::http::StatusCode::BAD_GATEWAY);
                assert!(said.contains("truncated"), "{said}");
                assert!(!said.contains("no such task"), "{said}");
                assert!(!argv.exists(), "a run was started on a guess");
            })
            .await;
    }

    /// A closed task is refused by the door, before a child is spawned: the
    /// child's own refusal comes after its run marker and can read as a start.
    #[tokio::test]
    async fn run_in_background_refuses_a_closed_task_without_spawning() {
        let _home = crate::testenv::HomeGuard::new("task-work-closed");
        let board = r#"{"today":"2026-01-05","items":[{"id":"task-1a2b3c4d","name":"Book the room","status":"done","session":null}]}"#;
        let (_dir, fake, argv) = stand_in(Some(board));
        super::super::review::JSON_CHILD_EXE
            .scope(fake, async {
                let response = super::task_work(
                    axum::extract::State(super::super::tests::test_state()),
                    axum::Json(super::TaskWorkBody {
                        task: "task-1a2b3c4d".into(),
                        note: None,
                    }),
                )
                .await;
                assert_eq!(response.status(), axum::http::StatusCode::CONFLICT);
                let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                    .await
                    .unwrap();
                let said = String::from_utf8_lossy(&bytes).into_owned();
                assert_eq!(said, "it is closed (done) — reopen it to run it\n");
                assert!(!argv.exists(), "a closed task still had a run spawned");
            })
            .await;
    }

    /// The chat's hand-over, refused by its run *after* the conversation was
    /// released: told apart from a release that was refused, because the
    /// page that asked no longer has a conversation to stay on.
    #[tokio::test]
    async fn a_hand_over_refused_after_its_release_says_it_was_released() {
        let _home = crate::testenv::HomeGuard::new("task-handover-refused");
        let chat = super::super::chat::test_chat();
        // `task_key`'s rule: the id's last eight alphanumerics.
        let session = super::super::chat::test_open_session(&chat, "t-1a2b3c4d").await;
        let mut state = super::super::tests::test_state();
        state.chat = Some(std::sync::Arc::clone(&chat));
        let (_dir, fake, argv) = stand_in(Some("{}"));
        super::super::review::JSON_CHILD_EXE
            .scope(fake, async {
                let hand_over = |state: &super::super::WebState| {
                    super::task_handover(
                        axum::extract::State(state.clone()),
                        axum::Json(super::TaskHandoverBody {
                            task: "task-1a2b3c4d".into(),
                            note: None,
                        }),
                    )
                };
                let response = hand_over(&state).await;
                assert_eq!(response.status(), axum::http::StatusCode::CONFLICT);
                let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                    .await
                    .unwrap();
                let said: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(said["released"], true, "{said}");
                assert_eq!(said["error"], "the model is busy with 1 background run(s)");
                assert_eq!(
                    std::fs::read_to_string(&argv).unwrap(),
                    format!(
                        "tasks\nwork\ntask-1a2b3c4d\n--unattended\n--again\n--resume\n{session}\n"
                    )
                );
                assert!(!super::super::chat::test_holds(&chat, "t-1a2b3c4d").await);

                // Asked again, there is nothing to release: plain words, and
                // no `released`, so the page stays where it is.
                std::fs::remove_file(&argv).unwrap();
                let response = hand_over(&state).await;
                assert_eq!(response.status(), axum::http::StatusCode::CONFLICT);
                let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                    .await
                    .unwrap();
                let said = String::from_utf8_lossy(&bytes).into_owned();
                assert!(said.contains("no open conversation"), "{said}");
                assert!(!argv.exists(), "a refused release still ran something");
            })
            .await;
    }

    /// A run that could not even be spawned is past the release too: the
    /// page that asked is told so, exactly as for a run that refused.
    #[tokio::test]
    async fn a_hand_over_that_cannot_spawn_its_run_says_it_was_released() {
        let _home = crate::testenv::HomeGuard::new("task-handover-nospawn");
        let chat = super::super::chat::test_chat();
        super::super::chat::test_open_session(&chat, "t-5e6f7a8b").await;
        let mut state = super::super::tests::test_state();
        state.chat = Some(std::sync::Arc::clone(&chat));
        let nothing = std::env::temp_dir().join(format!("no-mecha-{}", uuid::Uuid::new_v4()));
        super::super::review::JSON_CHILD_EXE
            .scope(nothing, async {
                let response = super::task_handover(
                    axum::extract::State(state.clone()),
                    axum::Json(super::TaskHandoverBody {
                        task: "task-5e6f7a8b".into(),
                        note: None,
                    }),
                )
                .await;
                assert_eq!(response.status(), axum::http::StatusCode::CONFLICT);
                let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                    .await
                    .unwrap();
                let said: serde_json::Value = serde_json::from_slice(&bytes)
                    .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&bytes)));
                assert_eq!(said["released"], true, "{said}");
                assert!(
                    said["error"]
                        .as_str()
                        .unwrap()
                        .contains("could not be started"),
                    "{said}"
                );
                assert!(!super::super::chat::test_holds(&chat, "t-5e6f7a8b").await);
            })
            .await;
    }

    /// A board that cannot be read is said, and nothing is started on a guess
    /// about which conversation is the task's.
    #[tokio::test]
    async fn run_in_background_starts_nothing_when_the_board_cannot_be_read() {
        let home = crate::testenv::HomeGuard::new("task-work-unread");
        let (_dir, fake, argv) = stand_in(None);
        super::super::review::JSON_CHILD_EXE
            .scope(fake, async {
                let (status, said) = work(&home, "task-1a2b3c4d").await;
                assert_eq!(status, axum::http::StatusCode::BAD_GATEWAY, "{said}");
                assert!(said.contains("nothing was started"), "{said}");
                assert!(!argv.exists(), "a run was started without the board");
            })
            .await;
    }

    use super::*;
    use mecha_core::agent::StopCause;
    use mecha_core::session::{Record, RunStats, Session, SessionMeta};

    /// A private directory per test, on this repo's own convention — no
    /// `tempfile` dependency in the binary that reads the owner's stores.
    fn tmpdir(name: &str) -> mecha_core::testdir::TestDir {
        mecha_core::testdir::TestDir::new(&format!("board-test-{name}"))
    }

    fn session(dir: &std::path::Path, id: &str) -> Session {
        Session::create(
            dir,
            SessionMeta {
                id: id.into(),
                created_at: chrono::Utc::now(),
                provider: "local".into(),
                model: "a-model".into(),
                workspace: dir.to_path_buf(),
                title: Some("task: something".into()),
                kind: Some(mecha_core::session::SessionKind::Task),
            },
        )
        .unwrap()
    }

    /// **The third answer, and the reason it exists.** A transcript with no
    /// outcome record is a run that never got as far as saying how it went —
    /// a crash, a kill, or a session written before the record existed. It is
    /// not a failure and it is not a completion, and folding it into either
    /// is how every delegation from before this shipped would shout that it
    /// broke (or how one that really did break would read as idle, which is
    /// the rule D16 states outright).
    #[test]
    fn a_run_that_recorded_no_outcome_says_so_rather_than_guessing() {
        let dir = tmpdir("unrecorded");
        session(&dir, "20260826T090000-aaaaaaaa");
        let v = run_summary(&dir, "20260826T090000-aaaaaaaa");
        assert_eq!(v["transcript"], serde_json::json!(true));
        assert_eq!(v["recorded"], serde_json::json!(false));
        assert!(
            v["stop_cause"].is_null(),
            "and it must not invent one — unknown is the answer"
        );
    }

    /// A session the board names that is not on disk is a third thing again:
    /// the record this answer would be made of is missing.
    #[test]
    fn a_missing_transcript_is_not_a_failed_run() {
        let dir = tmpdir("missing");
        let v = run_summary(&dir, "20260826T090000-nosuch01");
        assert_eq!(v["transcript"], serde_json::json!(false));
        assert_eq!(v["recorded"], serde_json::json!(false));
    }

    /// `session_id` comes off `kg_task_list` — a read on somebody else's
    /// store — and `Path::join` discards `dir` entirely for an absolute
    /// argument, so a value shaped like a path used to reach the
    /// filesystem with nothing in between. Refused before that join, not
    /// after it.
    ///
    /// **A denylist, not an allowlist.** Kept beside the real regression
    /// test below because `is_bare_path_component`'s own doc names the
    /// difference: these six inputs are the ones a hand-picked list would
    /// name, and every one of them is still worth pinning down even though
    /// none of them can distinguish the fixed code from the unfixed code on
    /// an *empty* directory (see the next test for why that distinction
    /// needs a planted file, not an empty one).
    ///
    /// **Not `"a\\b"`.** On this platform `\` is not a separator, so
    /// `is_bare_path_component` correctly *accepts* it as one ordinary
    /// segment (asserted directly in that function's own test) — a case
    /// asserting it must be refused here would describe Windows, not the
    /// platform this suite actually runs on.
    #[test]
    fn a_session_id_shaped_like_a_path_is_refused_not_joined() {
        let dir = tmpdir("path-safety");
        for hostile in ["../../etc/passwd", "/etc/passwd", "..", ".", "", "a/b"] {
            let v = run_summary(&dir, hostile);
            assert_eq!(
                v,
                serde_json::json!({ "recorded": false, "transcript": false }),
                "{hostile:?} must be refused, not joined onto a directory"
            );
        }
    }

    /// **The regression test the guard actually needs.** Found on review:
    /// the test above passes against the *unguarded* code too, because
    /// `tmpdir` starts empty — every hostile id falls through to
    /// `Session::find` on nothing and returns byte-identical JSON either
    /// way, so a future refactor could delete the guard with the suite
    /// green. Proving the guard does something means a transcript that
    /// genuinely exists at the escaped location: a real session, one
    /// directory above `dir`, reached by `../<that directory's name>/<id>`.
    /// Without the guard, `direct.is_file()` is true for that joined path
    /// and this returns `{"recorded": false, "transcript": true}` — the
    /// planted session has no outcome recorded, but it is *found*. With the
    /// guard, `is_bare_path_component` refuses the escape before the join
    /// is ever built, and the answer is the same "nothing to see" as every
    /// other refusal.
    #[test]
    fn an_id_that_would_have_escaped_to_a_real_transcript_is_still_refused() {
        let dir = tmpdir("path-safety-inside");
        let outside = tmpdir("path-safety-outside");
        let planted_id = "20260826T090000-aaaaaaaa";
        session(&outside, planted_id);

        // Sanity: the planted session is genuinely readable at the
        // unescaped path, so the assertion below is about the guard and
        // not about a fixture that never existed.
        assert!(outside.join(format!("{planted_id}.jsonl")).is_file());

        let escape = format!(
            "../{}/{planted_id}",
            outside.file_name().unwrap().to_str().unwrap()
        );
        // Sanity in the other direction: the escape really does resolve to
        // the planted file when nothing stops it, which is what makes the
        // assertion below a test of the guard rather than of geometry that
        // happens not to line up.
        assert!(
            dir.join(format!("{escape}.jsonl")).is_file(),
            "the escape must reach the planted transcript for this test to mean anything"
        );
        assert_eq!(
            run_summary(&dir, &escape),
            serde_json::json!({ "recorded": false, "transcript": false }),
            "an id that resolves outside `dir` must be refused even when \
             something real sits at the far end of it"
        );
    }

    /// The state D16 says must never render as `idle`. `NoOutput` is a real
    /// failure the loop names — the run produced nothing and did not recover
    /// — and the card has to be able to tell it from a completion.
    #[test]
    fn a_run_the_harness_cut_short_is_distinguishable_from_one_that_finished() {
        let dir = tmpdir("cutshort");
        let s = session(&dir, "20260826T090000-bbbbbbbb");
        s.append(&Record::Outcome(RunStats {
            stop_cause: Some(StopCause::NoOutput),
            tool_calls: 3,
            ..RunStats::default()
        }))
        .unwrap();
        let v = run_summary(&dir, "20260826T090000-bbbbbbbb");
        assert_eq!(v["recorded"], serde_json::json!(true));
        assert_eq!(v["cut_short"], serde_json::json!(true));

        let s = session(&dir, "20260826T090000-cccccccc");
        s.append(&Record::Outcome(RunStats {
            stop_cause: Some(StopCause::Completed),
            tool_calls: 3,
            tool_staged: 1,
            ..RunStats::default()
        }))
        .unwrap();
        let v = run_summary(&dir, "20260826T090000-cccccccc");
        assert_eq!(v["cut_short"], serde_json::json!(false));
        assert_eq!(v["tool_staged"], serde_json::json!(1));
    }

    /// **A person pressing stop is not a failed run**, and `cut_short` is the
    /// field that decides which. `is_early()` and `cut_short()` differ on
    /// exactly this variant, so the first cut's `is_early()` reported every
    /// stopped run as cut short — masked only by the page testing
    /// `stop_cause` first, which means reordering two lines of Svelte or
    /// adding a second consumer would have rendered a Ctrl-C as "the run
    /// failed". Doctor excludes `Interrupted` from its own thresholds for
    /// this reason; so does this.
    #[test]
    fn a_run_a_person_stopped_is_not_reported_as_cut_short() {
        let dir = tmpdir("stopped");
        let s = session(&dir, "20260826T090000-ffffffff");
        s.append(&Record::Outcome(RunStats {
            stop_cause: Some(StopCause::Interrupted),
            tool_calls: 4,
            ..RunStats::default()
        }))
        .unwrap();
        let v = run_summary(&dir, "20260826T090000-ffffffff");
        assert_eq!(
            v["cut_short"],
            serde_json::json!(false),
            "Interrupted is the system working — `is_early()` would say true here"
        );
        assert_eq!(v["stop_cause"], serde_json::json!("interrupted"));
    }

    /// Tasks → Background shows a delegated run's taint and end time from
    /// this summary. A transcript with no taint checkpoint says `null` —
    /// unknown, which the page never draws as clean.
    #[test]
    fn a_run_summary_carries_its_taint_and_when_it_ended() {
        let dir = tmpdir("taint");
        let s = session(&dir, "20260826T090000-aaaa0001");
        let ended = chrono::DateTime::parse_from_rfc3339("2026-08-26T09:30:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        s.append(&Record::Outcome(RunStats {
            stop_cause: Some(StopCause::Completed),
            ended_at: Some(ended),
            ..RunStats::default()
        }))
        .unwrap();
        let v = run_summary(&dir, "20260826T090000-aaaa0001");
        assert!(v["taint"].is_null(), "no checkpoint is unknown: {v}");
        assert_eq!(v["ended_at"], serde_json::json!("2026-08-26T09:30:00Z"));
        s.append(&Record::Taint(mecha_core::agent::Taint {
            private: false,
            untrusted: true,
        }))
        .unwrap();
        let v = run_summary(&dir, "20260826T090000-aaaa0001");
        assert_eq!(v["taint"]["untrusted"], serde_json::json!(true));
    }

    #[test]
    fn a_torn_line_does_not_erase_the_run_summary() {
        let dir = tmpdir("torn");
        let path = dir.join("test.jsonl");
        let taint = serde_json::json!({"record":"taint", "untrusted":true});
        let outcome = serde_json::json!({"record":"outcome", "ended_at":"2026-08-26T09:30:00Z",
            "stop_cause":"max_turns", "turns":3, "tool_calls":4, "tool_errors":1,
            "tool_denied":2, "tool_staged":1});
        std::fs::write(&path, format!("{taint}\n{outcome}\n")).unwrap();
        let intact = run_summary(&dir, "test");
        assert_eq!(intact["recorded"], true);
        assert_eq!(intact["taint"]["untrusted"], true);
        assert_eq!(intact["tool_calls"], 4);
        for damaged in [
            format!("{taint}\nnot json\n{outcome}\n").into_bytes(),
            format!("{taint}\n{outcome}\n{{\"record\":\"ca").into_bytes(),
            format!("{taint}\n{outcome}\n{{\"record\":\"call\",\"sess").into_bytes(),
            [format!("{taint}\n{outcome}\n").as_bytes(), b"\xe2\x80"].concat(),
        ] {
            std::fs::write(&path, damaged).unwrap();
            assert_eq!(run_summary(&dir, "test"), intact);
        }
    }

    /// **The path comes from the id, not from a search.** `Session::find`
    /// reads the header of every transcript in the directory because it
    /// accepts a prefix; the board stores full ids, and this route is polled
    /// every five seconds. The assertion is that a decoy session in the same
    /// directory is never opened to answer about another one — which a scan
    /// cannot promise.
    #[test]
    fn a_session_is_found_by_name_rather_than_by_reading_every_transcript() {
        let dir = tmpdir("byname");
        let wanted = session(&dir, "20260826T090000-11111111");
        wanted
            .append(&Record::Outcome(RunStats {
                stop_cause: Some(StopCause::Completed),
                turns: 3,
                ..RunStats::default()
            }))
            .unwrap();
        // A sibling that must not be consulted, and would be by a scan.
        let decoy = dir.join("20260826T090000-22222222.jsonl");
        std::fs::write(
            &decoy,
            "this is not JSON at all
",
        )
        .unwrap();
        let v = run_summary(&dir, "20260826T090000-11111111");
        assert_eq!(v["turns"], serde_json::json!(3));
        // And a torn sibling does not make the answer about it fail either.
        let v = run_summary(&dir, "20260826T090000-22222222");
        assert_eq!(v["transcript"], serde_json::json!(true));
        assert_eq!(v["recorded"], serde_json::json!(false));
    }

    /// **A task nobody delegated has no run, not an empty one.** The card
    /// reads the key's absence as `idle`, and most of a board is things the
    /// owner typed — so a summary attached to every row would put every
    /// hand-written task into the state reserved for a delegation that broke.
    #[test]
    fn a_task_that_was_never_delegated_gets_no_run_at_all() {
        let dir = tmpdir("never");
        let mut board = serde_json::json!({
            "items": [
                { "id": "task-1", "session": null },
                { "id": "task-2" },
                { "id": "task-3", "session": "20260826T090000-eeeeeeee" },
            ]
        });
        session(&dir, "20260826T090000-eeeeeeee");
        attach_runs(&mut board, &dir);
        assert!(board["items"][0].get("run").is_none());
        assert!(board["items"][1].get("run").is_none());
        assert_eq!(
            board["items"][2]["run"]["transcript"],
            serde_json::json!(true),
            "and the one that was delegated is answered for"
        );
    }

    #[test]
    fn only_a_running_task_gets_its_own_live_activity() {
        use serde_json::json;
        let home = crate::testenv::HomeGuard::new("live-card");
        let markers = crate::commands::tasks::markers().unwrap();
        markers
            .mark_running_for("lamp", None, Some("chat"))
            .unwrap();
        let path = markers.dir().join("lamp.running");
        let live = json!({"turn":14,"tool":"fs_read","more":1});
        let mut marker = json!({"pid":std::process::id(),"started_at":chrono::Utc::now(),"session":"chat","live":live});
        std::fs::write(&path, marker.to_string()).unwrap();
        let mut board = json!({"items":[
            {"id":"lamp","session":"chat","status":"waiting","waiting_on":"mecha"},
            {"id":"lamp","session":"earlier","status":"waiting","waiting_on":"mecha"},
            {"id":"lamp","session":"chat","status":"done"}
        ]});
        attach_runs(&mut board, &home.dir);
        let items = &board["items"];
        assert_eq!(items[0]["run"]["live"], live);
        assert!(items[1]["run"].get("live").is_none());
        assert!(items[2]["run"].get("live").is_none());
        marker["pid"] = json!(0);
        std::fs::write(path, marker.to_string()).unwrap();
        attach_runs(&mut board, &home.dir);
        assert_eq!(board["items"][0]["stalled"], true);
        assert!(board["items"][0]["run"].get("live").is_none());
    }

    #[test]
    fn a_manager_failure_without_an_outcome_belongs_only_to_its_own_card() {
        use mecha_core::{notification::StartedBy, workflow::WorkflowStore};
        let home = crate::testenv::HomeGuard::new("manager-card");
        let store = WorkflowStore::default_store().unwrap();
        let now = chrono::Utc::now();
        let run = store
            .start_task(
                "lamp",
                "Find a lamp",
                "chat",
                &home.dir,
                StartedBy::Manager,
                now,
            )
            .unwrap();
        store
            .finish_task("lamp", run.run_id(), true, vec![], vec![], now)
            .unwrap();
        let mut board = serde_json::json!({"items":[
            {"id":"lamp","session":"chat"}, {"id":"lamp","session":"another"}
        ]});
        attach_runs(&mut board, &home.dir);
        assert_eq!(board["items"][0]["run"]["started_by"], "manager");
        assert_eq!(board["items"][0]["run"]["conclusion"], "failed");
        assert!(board["items"][1]["run"]["started_by"].is_null());
    }

    #[test]
    fn a_dismissed_question_changes_only_the_run_summary_on_its_task() {
        let home = crate::testenv::HomeGuard::new("dismissed-board");
        let store = mecha_core::questions::QuestionStore::open(home.dir.join("questions")).unwrap();
        let dir = tmpdir("dismissed");
        let id = "20260826T090000-dddddddd";
        let s = session(&dir, id);
        let q = store
            .park(
                "Which file?",
                vec![],
                id,
                Some("task".into()),
                None,
                Default::default(),
                None,
            )
            .unwrap();
        s.append(&Record::Outcome(RunStats {
            stop_cause: Some(StopCause::Parked),
            ..RunStats::default()
        }))
        .unwrap();
        let mut board = serde_json::json!({"items":[{"id":"task","session":id,"status":"waiting","waiting_on":"owner"}]});
        attach_runs(&mut board, &dir);
        assert!(board["items"][0]["run"]["question_dismissed"].is_null());
        store.dismiss(&q.id).unwrap();
        attach_runs(&mut board, &dir);
        let task = &board["items"][0];
        assert_eq!(task["run"]["question_dismissed"], true);
        assert_eq!(task["status"], "waiting");
        assert_eq!(task["waiting_on"], "owner");
        s.append(&Record::Outcome(RunStats {
            stop_cause: Some(StopCause::Completed),
            ..RunStats::default()
        }))
        .unwrap();
        attach_runs(&mut board, &dir);
        assert!(board["items"][0]["run"]["question_dismissed"].is_null());
        // A later delegation on the same transcript that the owner stopped
        // is not described by the earlier delegation's dismissed question.
        let now = chrono::Utc::now() + chrono::Duration::minutes(5);
        let mut w = mecha_core::workflow::Workflow::new(
            "task".into(),
            "Tally the gasket crates".into(),
            home.dir.clone(),
            now,
        );
        w.task_id = Some("task".into());
        w.session_id = Some(id.into());
        w.record("started", "", now);
        mecha_core::workflow::WorkflowStore::default_store()
            .unwrap()
            .create(w)
            .unwrap();
        s.append(&Record::Outcome(RunStats {
            stop_cause: Some(StopCause::Interrupted),
            ..RunStats::default()
        }))
        .unwrap();
        attach_runs(&mut board, &dir);
        assert!(board["items"][0]["run"]["question_dismissed"].is_null());
    }

    /// **The last outcome wins.** A session is resumed by answering a
    /// question, so a task that asked, was answered and then finished must
    /// not still be reported by the run that stopped to ask — which is the
    /// state the owner already dealt with.
    #[test]
    fn a_resumed_session_is_reported_by_where_it_stands_now() {
        let dir = tmpdir("resumed");
        let s = session(&dir, "20260826T090000-dddddddd");
        s.append(&Record::Outcome(RunStats {
            stop_cause: Some(StopCause::Interrupted),
            ..RunStats::default()
        }))
        .unwrap();
        s.append(&Record::Outcome(RunStats {
            stop_cause: Some(StopCause::Completed),
            turns: 9,
            ..RunStats::default()
        }))
        .unwrap();
        let v = run_summary(&dir, "20260826T090000-dddddddd");
        assert_eq!(v["cut_short"], serde_json::json!(false));
        assert_eq!(v["turns"], serde_json::json!(9));
    }
}
