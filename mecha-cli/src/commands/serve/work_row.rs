//! Owner-only mail planning. A turn is a normal Web transcript in a
//! dedicated folder. Only this door reconstructs its restricted surface.
use super::WebState;
use crate::{commands::mail, follow::Bound, setup};
use anyhow::{bail, ensure, Context, Result};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use mecha_core::{
    agent::{self, Conversation},
    feature::Feature,
    mail_triage::{self, TriageStore},
    mcp::McpClient,
    message::Role,
    session::{Record, RunConfig, Session, SessionKind, SessionMeta},
    work,
    work_brief::{planning, Act, Brief, Status, Store, Thread},
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::Path, sync::Arc};

#[derive(Deserialize)]
#[serde(tag = "act", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    View,
    Shown,
    Decline,
    Take,
    Plan,
    Revise { version: String, text: String },
    Edit { version: String, brief: Box<Brief> },
    Agree { version: String },
    Height { height: u16 },
}
#[derive(Deserialize)]
pub struct Request {
    thread: Thread,
    #[serde(flatten)]
    action: Action,
}

pub(super) fn owns(meta: &SessionMeta) -> bool {
    meta.workspace
        .file_name()
        .is_some_and(|n| n == format!("plan-{}", meta.id.to_ascii_lowercase()).as_str())
}

fn record(key: &Thread) -> Result<mail_triage::Record> {
    ensure!(!key.account.contains('/'), "Invalid account.");
    if let Some(store) = TriageStore::open_existing_default() {
        if let Some(r) = store.get_checked(&key.account, &key.thread_id)? {
            ensure!(
                r.account == key.account && r.thread_id == key.thread_id,
                "Wrong mailbox or thread."
            );
            return Ok(r);
        }
    }
    // Plain inbox mail need not have a classification. Never accept its
    // subject, sender or a putative verdict back from the client.
    Ok(serde_json::from_value(
        json!({"account":key.account,"thread_id":key.thread_id,"state":"inbox"}),
    )?)
}

fn graph(bound: &Bound) -> Option<&Arc<McpClient>> {
    let name = setup::find_tool(bound.agent.registry(), "kg_task_create")?.mcp_server()?;
    bound.mcp().iter().find(|m| m.name() == name)
}

// The CLI committed the triage act. Only flush a queued observation
// with a known task. No extra board read or change to the act's result.
pub(super) async fn flush(state: &WebState, account: &str, thread_id: &str) {
    let (Some(chat), Ok(home)) = (&state.chat, work::mecha_home()) else {
        return;
    };
    let store = Store::in_home(&home);
    let key = Thread {
        account: account.into(),
        thread_id: thread_id.into(),
    };
    if let Ok(Some(item)) = store.get(&key) {
        if item.task_id.is_some() && item.pending_count() > 0 {
            let bound = chat.follower.current();
            let _ = store.apply(&key, Act::Retry, graph(&bound)).await;
        }
    }
}

fn load(dir: &Path, id: &str) -> Result<(Session, Conversation)> {
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        "Invalid session id."
    );
    let path = dir.join(format!("{id}.jsonl"));
    let (meta, conv) = Session::load(&path)?;
    ensure!(
        meta.id == id && owns(&meta),
        "This is not the planning conversation."
    );
    Ok((Session { meta, path }, conv))
}

fn eligible(r: &mail_triage::Record) -> bool {
    r.state == mail_triage::CLASSIFIED
        && r.verdict.as_ref().and_then(planning::offer_shape).is_some()
}

// A shared poll is a hint for logging only. A miss never authorizes create.
async fn associated(state: &WebState, r: &mail_triage::Record) -> Option<String> {
    if let Some(link) = r.reply().ok()? {
        return link.task.filter(|_| link.linked);
    }
    if state.gate.refusal(Feature::Tasks).await.is_some() {
        return None;
    }
    let board = super::board::polled_board(state).await.ok()?;
    mail::reply::open_on(&board, r)
        .ok()
        .flatten()
        .map(str::to_owned)
}

fn view(store: &Store, key: &Thread, dir: &Path) -> Result<Value> {
    let height = store.height();
    let mut view = json!({"height":height});
    if let Some(item) = store.get(key)? {
        ensure!(!item.unknown(), "Unrecognized work item.");
        view["status"] = json!(item.status);
        view["version"] = json!(item.version());
        view["brief"] = json!(item.brief());
        view["kept"] = json!(item.kept);
        view["changed"] = json!(item.changed_fields);
        view["task"] = json!(item.task_id);
        if item.status == Status::Offered && eligible(&record(key)?) {
            view["offer"] = json!(planning::offer_words(item.shape));
        }
        if let Some(id) = &item.planning_session {
            view["busy"] = json!(store.planning_turn(key).is_err());
            let (_, conv) = load(dir, id)?;
            let mut messages = vec![];
            for m in conv.messages.iter().filter(|m| !m.harness) {
                if m.is_plain_user_text() {
                    for line in m.text().lines() {
                        if let Some(text) = line
                            .strip_prefix("Owner change: ")
                            .and_then(|t| serde_json::from_str::<String>(t).ok())
                        {
                            messages.push(json!({"owner":true,"text":text}));
                        }
                    }
                } else if m.role == Role::Assistant
                    && m.tool_uses().is_empty()
                    && !m.text().trim().is_empty()
                {
                    messages.push(json!({"owner":false,"text":m.text()}));
                }
            }
            view["messages"] = json!(messages);
        }
    }
    Ok(view)
}

pub async fn handle(State(state): State<WebState>, Json(body): Json<Request>) -> Response {
    match dispatch(state, body).await {
        Ok(data) => Json(data).into_response(),
        Err(e) => (StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    }
}

async fn dispatch(state: WebState, body: Request) -> Result<Value> {
    let Request {
        thread: key,
        action,
    } = body;
    let home = work::mecha_home()?;
    let store = Store::in_home(&home);
    let dir = Session::default_dir()?;
    ensure!(
        mecha_core::wait::valid_mail_pointer(&key.account)
            && mecha_core::wait::valid_mail_pointer(&key.thread_id),
        "Invalid mail pointer."
    );
    let r = record(&key)?;
    if matches!(action, Action::View) {
        // Backfill a verdict classified before the row existed.
        if store.get(&key)?.is_none() && r.state == mail_triage::CLASSIFIED {
            if let Some(shape) = r.verdict.as_ref().and_then(planning::offer_shape) {
                store
                    .apply(
                        &key,
                        Act::Make {
                            shape,
                            task_id: None,
                        },
                        None,
                    )
                    .await?;
            }
        }
        return view(&store, &key, &dir);
    }
    if let Action::Height { height } = action {
        store.remember_height(height)?;
        return Ok(json!({}));
    }
    let bound = state.chat.as_ref().map(|c| c.follower.current());
    let writer = bound.as_deref().and_then(graph);
    if matches!(action, Action::Shown | Action::Decline | Action::Take) {
        ensure!(eligible(&r), "Offer no longer available.");
    }
    if matches!(action, Action::Shown) {
        let shown = store.apply(&key, Act::DrawOpenThread, writer).await?;
        if shown.task_id.is_none() {
            if let Some(task) = associated(&state, &r).await {
                store.apply(&key, Act::BindTask(task), writer).await?;
            }
        }
        return view(&store, &key, &dir);
    }
    let ticket = store.planning_turn(&key)?;
    let current = store.get(&key)?;
    ensure!(
        current.as_ref().is_none_or(|item| !item.unknown()),
        "Unrecognized work item."
    );
    if matches!(action, Action::Decline) {
        ensure!(
            current
                .as_ref()
                .is_some_and(|i| i.status == Status::Offered),
            "Offer changed."
        );
        store.apply(&key, Act::Decline, writer).await?;
        return view(&store, &key, &dir);
    }
    let chat = state.chat.as_ref().context("Chat is unavailable.")?;
    let bound = bound.context("Chat is unavailable.")?;
    match action {
        Action::Edit { version, brief } => {
            store
                .apply(
                    &key,
                    Act::Edit {
                        version,
                        brief: *brief,
                    },
                    graph(&bound),
                )
                .await?;
        }
        Action::Agree { version } => {
            let item = current.context("No plan.")?;
            ensure!(
                item.status == Status::Proposed && item.version() == version,
                "The brief changed. Review it again."
            );
            if let Some(reason) = state.gate.refusal(Feature::Tasks).await {
                bail!("{}", reason.why);
            }
            let _capture = store.capture_ticket(&key)?;
            let prepared = setup::prepare_tools(chat.follower.opts(), false).await?;
            let r = record(&key)?;
            let task = mail::task_for_brief(&prepared, &r, item.task_id.as_deref()).await?;
            let writer = mail::work_graph(&prepared);
            store.apply(&key, Act::BindTask(task), writer).await?;
            store.apply(&key, Act::Agree { version }, writer).await?;
        }
        Action::Plan | Action::Take | Action::Revise { .. } => {
            let (item, text) =
                if let Action::Revise { version, text } = action {
                    let item = current.context("No conversation.")?;
                    ensure!(
                        matches!(item.status, Status::Planning | Status::Proposed)
                            && item.version() == version,
                        "Reopen the changed plan."
                    );
                    ensure!(!text.trim().is_empty(), "Say what to change.");
                    (item, Some(text))
                } else {
                    let take = matches!(action, Action::Take);
                    let offered = current
                        .as_ref()
                        .is_some_and(|i| i.status == Status::Offered);
                    ensure!(
                        current.as_ref().is_none_or(|i| !i.unknown()
                            && matches!(i.status, Status::Dropped | Status::Offered))
                            && take == (offered && eligible(&r)),
                        "Reopen this thread before planning."
                    );
                    let id = Session::new_id();
                    let workspace = work::ensure(&format!("plan-{}", id.to_ascii_lowercase()))?;
                    Session::create(
                        &dir,
                        SessionMeta {
                            id: id.clone(),
                            created_at: chrono::Utc::now(),
                            provider: bound.provider_name.clone(),
                            model: bound.model.clone(),
                            workspace,
                            title: Some("Mail plan".into()),
                            kind: Some(SessionKind::Web),
                        },
                    )?;
                    let item = store
                        .apply(
                            &key,
                            Act::Plan {
                                session_id: id,
                                take,
                            },
                            graph(&bound),
                        )
                        .await?;
                    (item, None)
                };
            let tracker = chat.runs.clone();
            let chat = chat.clone();
            let _admission = chat.sessions.lock().await;
            ensure!(!chat.stopping.is_cancelled(), "Server is shutting down.");
            let worker = chat.clone();
            let handle = tracker.spawn(async move {
                let _ticket = ticket;
                let (held, bound) = worker.follower.enter("mail plan", |_| {}).await?;
                let cancel = worker.stopping.child_token();
                if let Some(hold) = &held {
                    let stop = cancel.clone();
                    hold.on_cancel(move || stop.cancel());
                }
                let id = item
                    .planning_session
                    .as_deref()
                    .context("Missing planning session")?;
                let (s, mut conv) = load(&dir, id)?;
                let agent = planning::agent(
                    &bound.agent,
                    Store::in_home(&home),
                    &item,
                    s.meta.workspace.clone(),
                )?;
                s.append(&Record::Config(RunConfig::of(
                    &agent,
                    &bound.config,
                    &bound.provider_name,
                    &bound.levers_off,
                    None,
                )))?;
                let mut cx = (**agent.context()).clone().with_cancel(cancel);
                cx.compact_at_tokens = bound.agent.context().compact_at_tokens;
                cx.budget.max_turns = Some(12);
                let prompt = planning::prompt(&item, text.as_deref());
                if item.brief().is_some() {
                    conv.taint.merge(item.taint());
                    s.append(&Record::Taint(conv.taint))?;
                }
                let previous = conv.messages.clone();
                agent::append_user_text(&mut conv.messages, prompt);
                s.record_messages(&previous, &conv.messages)?;
                let before = conv.messages.clone();
                let outcome = agent.run_in(&cx, &mut conv, None).await;
                s.append(&Record::Taint(conv.taint))?;
                s.record_run(&before, &conv)?;
                match outcome {
                    Ok(o) => s.record_outcome(&o)?,
                    Err(e) => {
                        s.record_run_error(
                            mecha_core::session::RunErrorClass::of(&e),
                            mecha_core::session::FailedTurn::Kept,
                        )?;
                        return Err(e);
                    }
                }
                let act = if item.task_id.is_none() {
                    associated(&state, &r)
                        .await
                        .map(Act::BindTask)
                        .unwrap_or(Act::Retry)
                } else {
                    Act::Retry
                };
                Store::in_home(&home)
                    .apply(&key, act, graph(&bound))
                    .await?;
                drop(_ticket);
                view(&Store::in_home(&home), &key, &dir)
            });
            drop(_admission);
            return handle.await?;
        }
        _ => unreachable!(),
    }
    drop(ticket);
    view(&store, &key, &dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mecha_core::message::{Block, Message};

    #[test]
    fn work_actions_accept_a_pointer_and_never_a_task_or_verdict() -> Result<()> {
        let body = json!({"thread":{"account":"studio","thread_id":"paper"},"act":"revise","text":"About sound","version":"abc"});
        let req: Request = serde_json::from_value(body.clone())?;
        assert!(matches!(req.action, Action::Revise { .. }));
        for key in ["verdict", "task", "session_id"] {
            let mut bad = body.clone();
            bad[key] = json!("override");
            assert!(serde_json::from_value::<Request>(bad).is_err());
        }
        for act in ["start", "stage", "send", "approve", "propose_brief"] {
            assert!(
                serde_json::from_value::<Request>(json!({"thread":body["thread"],"act":act}))
                    .is_err()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_reopened_row_reads_its_own_web_transcript_and_owner_change() -> Result<()> {
        let home = crate::testenv::HomeGuard::new("row-resume");
        let dir = home.dir.join("sessions");
        let id = Session::new_id();
        let mut meta = SessionMeta {
            id: id.clone(),
            created_at: chrono::Utc::now(),
            provider: "script".into(),
            model: "script".into(),
            workspace: home.dir.join(format!("plan-{}", id.to_ascii_lowercase())),
            title: Some("Mail plan".into()),
            kind: Some(SessionKind::Web),
        };
        assert!(owns(&meta));
        let session = Session::create(&dir, meta.clone())?;
        meta.workspace = home.dir.join("other");
        assert!(!owns(&meta));
        let key = Thread {
            account: "studio".into(),
            thread_id: "paper".into(),
        };
        let store = Store::in_home(&home.dir);
        store.remember_height(372)?;
        let item = store
            .apply(
                &key,
                Act::Plan {
                    session_id: id.clone(),
                    take: false,
                },
                None,
            )
            .await?;
        let change = "The one about sound.\nKeep it short.";
        let mut conv = Conversation::user(planning::prompt(&item, Some(change)));
        conv.messages.push(Message::assistant(vec![Block::text(
            "I changed the paper.",
        )]));
        session.append(&Record::Taint(item.taint()))?;
        session.record_messages(&[], &conv.messages)?;
        let data = view(&Store::in_home(&home.dir), &key, &dir)?;
        assert_eq!(data["height"], 372);
        assert_eq!(
            data["messages"],
            json!([{"owner":true,"text":change},{"owner":false,"text":"I changed the paper."}])
        );
        assert!(load(&dir, &id)?.1.taint.trifecta_armed());
        assert!(load(&dir, "../paper").is_err());
        Ok(())
    }
}
