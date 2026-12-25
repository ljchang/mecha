//! The delegation's return path: what the agent is stuck on, answered from
//! the phone.
//!
//! **Phase 4 could start a delegation and not finish one.** *Ask mecha* has
//! been on the task row since 2026-08-26; a run that needed a decision ended
//! and stored its question (D13), and the only surface that could answer was
//! a terminal. So the gesture the phone is for opened a loop the phone could
//! not close, and the board sat in `waiting` with nobody able to say why from
//! the device it was read on.
//!
//! Two shapes, and which applies is decided by who owns the store:
//!
//! - **Store reads for display**, like `review.rs` and unlike `board.rs`. The
//!   question store is mecha's own type, so reading it here is one reader of
//!   one schema. The board goes through the CLI because its store belongs to
//!   another repository and is reached over MCP, where a second reader would
//!   be a second thing to keep true.
//! - **Every mutation is a `mecha …` child**, so nothing is reachable from a
//!   browser that a script cannot do.
//!
//! **Answering resumes a run** (D13). It can take twenty minutes, so it
//! detaches as `/api/tasks/work` does and the board is the meeting point.
//! Dismiss and abandon each write one record synchronously and report
//! whether the change succeeded.
//!
//! The detached child is passed `--unattended`, and that flag is load-bearing
//! rather than cosmetic: without it the resume builds an interactive agent,
//! whose `TerminalApprover` reads `/dev/null`, takes EOF as a refusal, and
//! files it as `"Denied by the user: "` — the string the learning miner reads
//! a *correction* out of. A run answered from a phone would have taught mecha
//! rules from a person who was never asked.
//!
//! **One exception, and it is the opposite shape on purpose**: a question
//! that resumes as a chat (`Resume::Chat` — a trigger's or a woken
//! follow-up's, `ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Unattended runs ask)
//! is answered in this process. The answer is the owner's own turn in the
//! chat that asked, behind the page's approver (`chat::answer_in_chat`), so
//! there is no detached child and no unattended posture to get wrong. The
//! page stays on Tasks and gets the chat's key back for its *Open chat*.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;

use mecha_core::questions::{ProposedPlan, Question, QuestionKind, QuestionStore};

use super::review::verb;

type St = State<super::WebState>;

/// One open question, whole.
///
/// **Everything needed to answer it, on the card**, on the `DraftView` rule
/// one store over: a person deciding without reading is the failure these
/// surfaces exist to prevent, and a phone is where people read least
/// carefully. So the question text is never clipped here — the list is short
/// by construction (a question is one delegation frozen mid-flight, not a
/// feed), and a truncated question is one answered from its first line.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    /// The short handle the CLI prints, so the two surfaces name the same
    /// thing out loud. The full id rides along for the verbs.
    handle: String,
    id: String,
    question: String,
    kind: QuestionKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan: Option<ProposedPlan>,
    options: Vec<String>,
    /// The conversation that asked — the way into it from the drawer.
    session: String,
    /// The board item, when the run was working one.
    task: Option<String>,
    asked_at: String,
    /// Third-party content was in the room when this was composed.
    ///
    /// **Not decoration.** An injected run asks well-formed questions: *"which
    /// credential should I use for the deploy?"* is indistinguishable in shape
    /// from a reasonable one. The owner composes the answer, so they are
    /// entitled to know what was in the conversation when the question was
    /// written — which is `mecha questions`' own `⚠`, on the surface that
    /// cannot see stderr.
    tainted: bool,
    /// The goal the run put beside its question, typed, when it put one
    /// (`docs/GOAL-SYSTEM-DESIGN.md` §17.7 item 3). The question text above
    /// already carries the rendered line, so a card that shows text shows
    /// it; this is the pointer for a card that wants to style it. Absent,
    /// not null, when the run confirmed nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    goal: Option<mecha_core::goal::GoalHypothesis>,
    /// `chat` when answering continues the conversation as the owner's own
    /// turn in its chat (a trigger's or a woken follow-up's question, A2);
    /// `background` for a delegated run's, resumed detached as before. The
    /// card says which before the owner answers.
    resume: mecha_core::questions::Resume,
}

impl From<&Question> for Row {
    fn from(q: &Question) -> Self {
        Row {
            handle: QuestionStore::short(&q.id).to_string(),
            id: q.id.clone(),
            question: q.question.trim().to_string(),
            kind: q.kind,
            plan: if q.kind == QuestionKind::Plan {
                q.plan.clone()
            } else {
                None
            },
            options: q.options.clone(),
            session: q.session_id.clone(),
            task: q.task_id.clone(),
            asked_at: q.asked_at.clone(),
            tainted: q.taint.untrusted,
            goal: q.goal.clone(),
            resume: q.resume,
        }
    }
}

/// GET /api/asks. Only the question controls need prose on this read.
/// A proposal or draft still has to be opened through its own review door.
pub async fn asks(State(state): St) -> Response {
    let outbox = state.review.outbox_root.clone();
    let Ok(list) =
        tokio::task::spawn_blocking(move || mecha_core::asks::Listing::read(Ok(outbox), None))
            .await
    else {
        return (StatusCode::BAD_GATEWAY, "Could not read the asks.").into_response();
    };
    use mecha_core::asks::Board;
    let list = if !list.needs_board() {
        list.ordered(Board::Unread)
    } else if state
        .gate
        .refusal(mecha_core::feature::Feature::Tasks)
        .await
        .is_some()
    {
        list.ordered(Board::Off)
    } else {
        let board = super::board::polled_board(&state).await.ok();
        list.ordered(board.as_ref().map_or(Board::Unread, Board::Read))
    };
    let items: Vec<_> = list
        .items
        .iter()
        .map(|a| {
            let mut item = serde_json::json!(a);
            if let Some(q) = a.question.as_deref() {
                item["question"] = serde_json::json!(Row::from(q));
            }
            item
        })
        .collect();
    Json(serde_json::json!({ "items": items, "gaps": list.gaps })).into_response()
}

/// GET /api/questions — what is waiting on you.
///
/// Open items only. The history is `mecha questions list --all`, and it is
/// deliberately not here: this endpoint answers "what is blocked", and an
/// answered question mixed into that list is a card offering to resume a
/// conversation that already moved on.
///
/// **An absent store is an empty queue and says so; an unreadable one is an
/// error.** Doctor's dash-never-zero rule: "nothing is waiting" and "I could
/// not look" are opposite findings, and a reader that rendered its own
/// failure as a quiet queue would reproduce the bug the queue exists to
/// catch. The store is opened only if it already exists, so drawing the page
/// never creates the thing it is examining.
pub async fn list(State(state): St) -> Response {
    let _ = state;
    let Some(store) = QuestionStore::open_existing_default() else {
        return Json(serde_json::json!({ "items": [] })).into_response();
    };
    match store.open_items() {
        Ok(items) => {
            let rows: Vec<Row> = items.iter().map(Row::from).collect();
            Json(serde_json::json!({ "items": rows })).into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct AnswerBody {
    pub question: String,
    pub answer: String,
    pub plan_answers: Option<Vec<String>>,
}

/// POST /api/questions/answer — answer, and resume the run that asked.
///
/// **Detached, because answering is a whole agent run.** There is no other
/// way to reply: the answer becomes the next user turn of the conversation
/// that asked, in the jail it asked from, with its plan restored. A request
/// holding a connection open for that is a request that times out, so this
/// acknowledges and the board says what happened next — `waiting_on` moves
/// back to the agent for the life of the resumed run, exactly as it does for
/// `/api/tasks/work`.
///
/// **What this cannot tell you, stated rather than implied.** The child's
/// stdout and stderr go to `/dev/null`, so every way the resume can fail —
/// the outbox route unset, the graph server down so `setup::prepare` bails, a
/// subagent holding `kg_task_update`, the asking session deleted — is
/// invisible here and the page would show a cheerful acknowledgement for a
/// run that never started. An earlier draft of this comment claimed the
/// answer was "written synchronously by the child before it spends a token";
/// it is written *after* `setup::prepare` and the bails that follow it, so a
/// failed resume loses the owner's words entirely.
///
/// Two things narrow that rather than closing it. The cheap failures are
/// checked **here, synchronously** — an id that names nothing, and a question
/// already closed.
/// And the page keeps the text in the box until a later poll shows the
/// question closed, so the words survive a resume that dies for one of the
/// reasons this cannot see. The card staying is the failure signal; there is
/// deliberately no second one, because a status this endpoint invented would
/// be a claim about a process it cannot observe.
pub async fn answer(State(state): St, Json(body): Json<AnswerBody>) -> Response {
    let id = body.question.trim();
    // Not `is_empty` on the answer alone: a blank answer would resume the
    // conversation with a user turn saying nothing, which is worse than not
    // resuming — the model would guess, which is the measured `ask_user`
    // failure this whole store exists to avoid.
    let mut answer = body.answer.trim();
    if id.is_empty() {
        return (StatusCode::BAD_REQUEST, "which question?\n").into_response();
    }
    if answer.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "Enter an answer or dismiss the question.\n",
        )
            .into_response();
    }
    // The two failures worth catching before a detached child swallows them.
    // Not a substitute for the run's own errors — see the note above — but an
    // id that matches nothing, or a question somebody already answered from
    // the terminal, should not come back as "resuming…".
    match QuestionStore::open_existing_default() {
        Some(store) => match store.find(id) {
            Ok(q) => {
                if let Err(why) = q.ensure_answerable() {
                    return (StatusCode::CONFLICT, format!("{why}\n")).into_response();
                }
                if let Err(why) = q.check_plan_answers(&body.answer, body.plan_answers.as_deref()) {
                    return (StatusCode::BAD_REQUEST, format!("{why}\n")).into_response();
                }
                if q.kind == QuestionKind::Wait {
                    return verb(&state, &["questions", "answer", &q.id, "--", answer]).await;
                }
                // Only the exact word "Approve" approves a plan.
                if q.kind == QuestionKind::Plan {
                    answer = &body.answer;
                }
                // **A chat question is answered here, in this process, never by
                // a detached child** (A2): the conversation comes back into the
                // session map and the answer is the owner's own turn there,
                // behind the page's approver. The page stays on Tasks and is
                // handed the chat's key for its *Open chat* — it does not
                // navigate (the owner's revision of A2: Tasks is the hub for
                // background work).
                if q.resume == mecha_core::questions::Resume::Chat {
                    let chat = match super::chat::chat_state(&state) {
                        Ok(chat) => Arc::clone(chat),
                        Err(resp) => return resp,
                    };
                    return match super::chat::answer_in_chat(
                        &chat,
                        &store,
                        &q.id,
                        answer,
                        body.plan_answers,
                    )
                    .await
                    {
                        Ok(key) => Json(serde_json::json!({
                            "resumed": "chat",
                            "key": key,
                            "session": q.session_id,
                        }))
                        .into_response(),
                        Err((status, why)) => (status, why).into_response(),
                    };
                }
            }
            Err(e) => return (StatusCode::NOT_FOUND, format!("{e:#}\n")).into_response(),
        },
        // No store at all is not "the question is fine": it is the same
        // "could not look" that the listing reports as a dash.
        None => {
            return (
                StatusCode::BAD_GATEWAY,
                "there is no question store to answer from\n",
            )
                .into_response()
        }
    }

    let mut argv: Vec<String> = vec![
        "questions".into(),
        "answer".into(),
        id.into(),
        "--unattended".into(),
    ];
    for text in body.plan_answers.into_iter().flatten() {
        argv.push(format!("--plan-answer={text}"));
    }
    argv.extend([
        // `--` before the answer: it is the owner's prose, and prose can start
        // with a dash. Without it clap reads their first word as a flag it
        // does not have and refuses the resume — the same guard `/api/notes`
        // carries, for the same reason.
        "--".into(),
        answer.into(),
    ]);
    super::mail::spawn_detached_note(
        &argv,
        "resuming — the board says who has it, and the conversation is on the card",
    )
}

#[derive(serde::Deserialize)]
pub struct CloseBody {
    pub question: String,
}

/// POST /api/questions/dismiss
pub async fn dismiss(State(state): St, Json(body): Json<CloseBody>) -> Response {
    let id = body.question.trim();
    if id.is_empty() {
        return (StatusCode::BAD_REQUEST, "Which question?\n").into_response();
    }
    verb(&state, &["questions", "dismiss", "--", id]).await
}

/// POST /api/questions/abandon — give up on a question. The run is not
/// resumed.
///
/// Synchronous, unlike answering: writing one record is instant, and the
/// answer worth having is whether there was anything to abandon.
///
/// It does not delete. Nothing in this store ever does — an abandoned
/// question is the record of a delegation the owner chose not to unblock,
/// and it is the evidence for whether the gesture is worth offering at all.
pub async fn abandon(State(state): St, Json(body): Json<CloseBody>) -> Response {
    let id = body.question.trim();
    if id.is_empty() {
        return (StatusCode::BAD_REQUEST, "which question?\n").into_response();
    }
    verb(&state, &["questions", "abandon", id]).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use mecha_core::agent::Taint;

    fn question(id: &str, tainted: bool) -> Question {
        Question {
            id: id.into(),
            status: "open".into(),
            kind: Default::default(),
            plan: None,
            question: "  Which mailing address should the letter go to?  ".into(),
            options: vec!["the department".into(), "the home address on file".into()],
            session_id: "20260826-abcdef".into(),
            task_id: Some("task-1a2b3c4d".into()),
            workspace: None,
            taint: Taint {
                private: true,
                untrusted: tainted,
            },
            asked_at: "2026-08-26T10:00:00Z".into(),
            dismissed_at: None,
            answered_at: None,
            answer: None,
            goal: None,
            resume: Default::default(),
            trigger: None,
        }
    }

    #[tokio::test]
    async fn ask_cards_use_the_question_controls_and_lose_closed_rows() {
        let home = crate::testenv::HomeGuard::new("ask-cards");
        let mut state = super::super::tests::test_state();
        state.review = Arc::new(super::super::review::ReviewState {
            outbox_root: home.dir.join("outbox"),
            sessions_dir: None,
        });
        let store = QuestionStore::open(home.dir.join("questions")).unwrap();
        let mut q = question("crates", true);
        q.task_id = None;
        q.workspace = Some(home.dir.join("private-workspace"));
        q.options = vec!["blue".into()];
        store.put(&q).unwrap();
        std::fs::write(home.dir.join("questions/torn.json"), "{").unwrap();
        let read = || async {
            let response = asks(State(state.clone())).await;
            let bytes = axum::body::to_bytes(response.into_body(), 65536)
                .await
                .unwrap();
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
        };
        let first = read().await;
        assert_eq!(first["gaps"], serde_json::json!(["questions"]));
        let card = &first["items"][0];
        assert_eq!(card["kind"], "decide");
        assert_eq!(card["question"], serde_json::json!(Row::from(&q)));
        assert!(!card.to_string().contains("private-workspace"));
        store.dismiss(&q.id).unwrap();
        assert_eq!(read().await["items"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn wait_question_json_offers_only_the_choices_for_that_event() {
        use mecha_core::workflow::{Workflow, WorkflowStore};
        use serde_json::{json, Value};
        let home = crate::testenv::HomeGuard::new("wait-options");
        let store = WorkflowStore::default_store().unwrap();
        let questions = QuestionStore::open(QuestionStore::default_root().unwrap()).unwrap();
        let now = chrono::Utc::now();
        for (id, status) in [("box", "next"), ("lamp", "done")] {
            let mut w = Workflow::new(id.into(), "Check crates".into(), home.dir.clone(), now);
            w.task_id = Some(id.into());
            w.session_id = Some("session-box".into());
            w.state = "waiting".into();
            w.wait = Some(serde_json::from_value(json!({
                "id":id,"kind":"task","what":"task-crates","then":"Count crates.","wakes":5,
                "since":now-chrono::Duration::days(1),"deadline":now,"session":"session-box","state":"waiting"
            })).unwrap());
            let w = store.create(w).unwrap();
            store
                .check_wait(
                    &w,
                    &questions,
                    &json!({"items":[{"id":"task-crates","status":status}]}),
                    now,
                    true,
                    |_| {},
                )
                .unwrap();
        }
        let response = list(State(super::super::tests::test_state())).await;
        let bytes = axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        let rows = body["items"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row["kind"], "wait");
            assert_eq!(
                row["options"],
                if row["task"] == "lamp" {
                    json!(["Go on", "Stop"])
                } else {
                    json!(["Keep waiting", "Go on without it", "Stop"])
                }
            );
        }
    }

    #[test]
    fn only_a_plan_row_carries_the_proposal_beside_the_summary() {
        let mut wire = serde_json::to_value(question("crates", true)).unwrap();
        wire["kind"] = serde_json::json!("plan");
        wire["question"] = serde_json::json!("A plan with 1 step waits for your approval.");
        wire["options"] = serde_json::json!(["Approve"]);
        wire["plan"] =
            serde_json::json!({"steps":[{"text":"Count crates","by":"mecha"}],"questions":[]});
        for (kind, expected) in [("plan", "plan"), ("future", "ask"), ("ask", "ask")] {
            wire["kind"] = serde_json::json!(kind);
            let q: Question = serde_json::from_value(wire.clone()).unwrap();
            let row = serde_json::to_value(Row::from(&q)).unwrap();
            assert_eq!(row["kind"], expected);
            assert_eq!(row["question"], wire["question"]);
            assert_eq!(row["tainted"], true);
            if expected == "plan" {
                assert_eq!(row["plan"], wire["plan"]);
            } else {
                assert!(row.get("plan").is_none());
            }
        }
    }

    /// The two surfaces have to name the same thing out loud. The CLI prints
    /// `QuestionStore::short`, and a card printing a different handle means a
    /// person reading the phone cannot type the command the terminal wants —
    /// which is the whole reason the row carries it at all.
    #[test]
    fn the_card_and_the_terminal_call_a_question_by_one_name() {
        let q = question("20260826-abcdef0123", false);
        let row = Row::from(&q);
        assert_eq!(row.handle, QuestionStore::short(&q.id));
        assert_eq!(row.id, q.id, "the verbs still take the whole id");
    }

    /// **The taint marker survives the trip to the page.** `mecha questions`
    /// warns on stderr, which a browser cannot see, so a card without this
    /// flag would be the one surface that shows a question composed while
    /// third-party text was in the room and says nothing about it. An
    /// injected run asks well-formed questions; the owner writing the answer
    /// is entitled to know.
    #[test]
    fn a_question_asked_in_a_tainted_conversation_says_so() {
        assert!(Row::from(&question("a", true)).tainted);
        assert!(!Row::from(&question("b", false)).tainted);
    }

    /// The card says which questions will open as a chat, and a chat
    /// question asked out of third-party content keeps its warning: an
    /// unattended run that read outside text asks well-formed questions too.
    #[test]
    fn a_chat_question_says_so_and_keeps_its_taint_warning() {
        let mut q = question("c", true);
        q.resume = mecha_core::questions::Resume::Chat;
        let row = serde_json::to_value(Row::from(&q)).unwrap();
        assert_eq!(row["resume"], "chat");
        assert_eq!(row["tainted"], true);
        let plain = serde_json::to_value(Row::from(&question("b", false))).unwrap();
        assert_eq!(plain["resume"], "background");
    }

    /// The question is shown whole. A phone is where people read least
    /// carefully, and a clipped question is one answered from its first line
    /// — the `DraftView` rule, one store over.
    #[test]
    fn the_question_reaches_the_card_entire() {
        let q = question("a", false);
        let row = Row::from(&q);
        assert_eq!(row.question, q.question.trim());
        assert_eq!(row.options, q.options, "and its proposed answers with it");
    }
}
