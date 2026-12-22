//! Exercise the ordinary web door and its panel without a listening socket.
use super::super::web_memory::OrdinaryMemory;
use super::*;
use mecha_core::{
    memory_session::{read_task_steps, SessionMemory, StepFailure},
    message::{CompletionRequest, CompletionResponse, StopReason},
    notification::StartedBy,
    session::StepTaint,
    tool::{
        todo::{PlanKey, TodoTool},
        ModeApprover, Registry, Tool, ToolOutput,
    },
    workflow::WorkflowStore,
};
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt};

// Observe the turn at dispatch, before todo can change the list. Let the
// test forget a writer while the picking turn still owns its conversation.
struct Dispatch {
    taint: mecha_core::agent::Taint,
    items: Vec<String>,
    resume: tokio::sync::oneshot::Sender<()>,
}

struct Observe(Arc<TodoTool>, tokio::sync::mpsc::UnboundedSender<Dispatch>);

#[async_trait::async_trait]
impl Tool for Observe {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn description(&self) -> &str {
        self.0.description()
    }
    fn input_schema(&self) -> serde_json::Value {
        self.0.input_schema()
    }
    fn read_only(&self) -> bool {
        true
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let (resume, wait) = tokio::sync::oneshot::channel();
        let items = self
            .0
            .items_in(&PlanKey::of(ctx))
            .into_iter()
            .map(|i| i.content)
            .collect();
        if self
            .1
            .send(Dispatch {
                taint: ctx.taint.unwrap(),
                items,
                resume,
            })
            .is_ok()
        {
            let _ = wait.await;
        }
        self.0.call(input, ctx).await
    }
}

struct Count;
#[async_trait::async_trait]
impl mecha_core::provider::Provider for Count {
    fn local(&self) -> bool {
        true
    }
    fn id(&self) -> &str {
        "local"
    }
    fn default_model(&self) -> &str {
        "lamps"
    }
    async fn complete(
        &self,
        request: &CompletionRequest,
        _: Option<&mecha_core::provider::StreamSink>,
    ) -> Result<CompletionResponse> {
        let answered = request.messages.last().is_some_and(|m| {
            m.content
                .iter()
                .any(|b| matches!(b, Block::ToolResult { .. }))
        });
        let (block, stop_reason) = if answered
            || request.tools.is_empty()
            || request
                .messages
                .last()
                .is_some_and(|m| m.text().contains("Observe only"))
        {
            (Block::text("Lamps counted"), StopReason::EndTurn)
        } else {
            (
                Block::ToolUse {
                    id: "lamp-1".into(),
                    name: "todo".into(),
                    input: json!({"items":[{"content":"Count lamps","status":"pending"}]}),
                },
                StopReason::ToolUse,
            )
        };
        Ok(CompletionResponse {
            message: Message::assistant(vec![block]),
            stop_reason,
            usage: Usage::default(),
            refusal: None,
            model: "lamps".into(),
            malformed_tool_args: 0,
        })
    }
}

fn server(home: &std::path::Path) -> Result<(Arc<ChatState>, rusqlite::Connection)> {
    configured(home, false, true, true)
}

fn configured(
    home: &std::path::Path,
    enabled: bool,
    planning: bool,
    ordinary: bool,
) -> Result<(Arc<ChatState>, rusqlite::Connection)> {
    configured_with(home, enabled, planning, ordinary, None)
}

fn configured_with(
    home: &std::path::Path,
    enabled: bool,
    planning: bool,
    ordinary: bool,
    probe: Option<tokio::sync::mpsc::UnboundedSender<Dispatch>>,
) -> Result<(Arc<ChatState>, rusqlite::Connection)> {
    // Attachment checks the native Web and Task kinds even when CI marks runs.
    mecha_core::session::ignore_kind_env_for_tests();
    let mut server = test_chat();
    let state = Arc::get_mut(&mut server).unwrap();
    fs::create_dir_all(&state.work_dir)?;
    state.work_dir = state.work_dir.canonicalize()?;
    let home = home.canonicalize()?;
    state.sessions_dir = home.join("sessions");
    let existing = mecha_core::memory_home::db(&home).exists();
    let request = if existing {
        mecha_core::memory_home::request(&home)?
    } else {
        mecha_core::memory_home::initialize(&home)?
    };
    if planning && !existing {
        SessionMemory::open(&request, &state.work_dir)?.enable_planning()?;
    }
    let manifest = home.join("request.json");
    fs::write(&manifest, serde_json::to_vec(&request)?)?;
    fs::set_permissions(&manifest, fs::Permissions::from_mode(0o600))?;
    let memory = OrdinaryMemory::open(&manifest, true, &state.work_dir)?;
    let tool = Arc::new(TodoTool::new());
    let mut registry = Registry::new();
    if let Some(probe) = probe {
        registry.insert(Arc::new(Observe(tool.clone(), probe)));
    } else {
        registry.insert(tool.clone());
    }
    registry.insert(memory.router.clone());
    let mut config = answering_config(true);
    mecha_core::feature::set_switch(&mut config, mecha_core::feature::Feature::Memory, enabled);
    let agent = Agent::new(
        Box::new(Count),
        registry,
        Arc::new(ModeApprover {
            mode: PermissionMode::ReadOnly,
        }),
        ToolCtx {
            workspace: state.work_dir.clone(),
            ..Default::default()
        },
        config.agent.clone(),
        None,
    )?
    .with_clock(Arc::new(mecha_core::clock::FixedClock(
        "2026-12-24T00:00:00Z".parse()?,
    )));
    let agent = if ordinary {
        agent.with_dynamic_goals()
    } else {
        agent
    };
    state.follower =
        Arc::new(crate::follow::Follower::fixed(agent, "local", "lamps", config).with_todo(tool));
    state.ordinary_memory = ordinary.then_some(memory);
    let db = rusqlite::Connection::open(&request.db)?;
    let key = fs::read_to_string(&request.key_file)?;
    db.execute_batch(&format!("PRAGMA key=\"x'{}'\"", key.trim()))?;
    Ok((server, db))
}

async fn start(chat: &Arc<ChatState>, key: &str, text: &str) -> Result<Started> {
    let bound = chat.follower.current();
    let started = {
        let mut sessions = chat.sessions.lock().await;
        begin_turn(
            chat,
            &bound,
            &mut None,
            &mut sessions,
            key,
            text,
            TurnOpts {
                owner_input: true,
                request_id: None,
                spoken: false,
                approve_all: false,
                unlogged: false,
                tts_streams: false,
                images: vec![],
                draw: None,
                unattended: false,
            },
        )
        .map_err(|e| match e {
            TurnError::Held => anyhow::anyhow!("busy"),
            TurnError::Failed(reason) => anyhow::anyhow!(reason),
        })?
    };
    Ok(started)
}

async fn run(chat: &Arc<ChatState>, key: &str) -> Result<(String, Vec<u8>)> {
    let bound = chat.follower.current();
    let specs = serde_json::to_vec(&bound.agent.registry().specs())?;
    let started = start(chat, key, "Count stock").await?;
    let answer = started.done.await?.map_err(anyhow::Error::msg)?;
    assert_eq!(answer.text, "Lamps counted");
    let mut state = super::super::tests::test_state();
    state.chat = Some(chat.clone());
    let response = todo(State(state), axum::extract::Path(key.into())).await;
    assert_eq!(response.status(), StatusCode::OK);
    let panel = axum::body::to_bytes(response.into_body(), 65536).await?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&panel)?["todo"][0]["content"],
        "Count lamps"
    );
    assert_eq!(specs, serde_json::to_vec(&bound.agent.registry().specs())?);
    Ok((answer.text, panel.to_vec()))
}

#[tokio::test]
async fn only_remembered_web_turns_write_on_the_shared_server() -> Result<()> {
    let home = crate::testenv::HomeGuard::new("web-steps");
    let (chat, db) = server(&home.dir)?;
    let memory = chat.ordinary_memory.as_ref().unwrap();
    let sid = test_open_session(&chat, "left").await;
    let task = test_open_task_session(&chat, "right", "task-crates").await;
    assert_eq!(
        Session::read(&test_transcript(&chat, "right").await)?
            .meta
            .kind,
        Some(mecha_core::session::SessionKind::Task)
    );
    let key = super::super::incognito::new_key();
    let room = super::super::incognito::Room::open(&home.dir.join("rooms"), &key)?;
    let mut slot = held_tests::incognito_slot(room);
    slot.ordinary_mut().unwrap().conversation = Some(Conversation::new());
    chat.sessions.lock().await.insert(key.clone(), slot);
    let (kept, private, card) =
        tokio::join!(run(&chat, "left"), run(&chat, &key), run(&chat, "right"));
    kept?;
    private?;
    card?;
    let bound = chat.follower.current();
    {
        let mut sessions = chat.sessions.lock().await;
        let refused = ensure_session(&chat, &bound, &mut sessions, "p-0123456789ab")
            .err()
            .expect("the ordinary memory door accepted a persona key");
        assert!(format!("{refused}").contains("persona chat"));
    }
    // Even an explicit request for both tools in the persona's separate
    // registry cannot carry the assistant's live observer or reader over.
    let settings = serde_json::from_value(json!({"tools":{"allow":["todo","goal_context"]}}))?;
    let persona = mecha_core::persona::agent::registry_for(bound.agent.registry(), &settings);
    assert!(persona.registry.get("todo").is_none());
    assert!(persona.registry.get("goal_context").is_none());
    memory.detach(&sid, "left").await;
    let writers = db
        .prepare("SELECT turn_id FROM plan_operation WHERE state='audited'")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(writers.len(), 1);
    assert!(writers[0].starts_with(&format!("{sid}:")));
    assert_ne!(sid, task);
    assert_eq!(
        db.query_row("SELECT count(*) FROM task_operation", [], |row| row
            .get::<_, i64>(0))?,
        1
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM plan_operation", [], |row| row
            .get::<_, i64>(0))?,
        1
    );
    chat.close_incognito(&key).await;
    Ok(())
}

// Keep the transcript's actual wire bytes for the owner, decisions, tool
// calls and results, planning metadata, answer and taint. Session headers,
// the attachment marker, run ids, timings and automatic titles vary by run.
fn transcript(path: PathBuf) -> Result<Vec<String>> {
    let mut records = Vec::new();
    for line in fs::read_to_string(path)?.lines() {
        let mut record = serde_json::from_str::<Record>(line)?;
        match &mut record {
            Record::Meta(_)
            | Record::ChatMemory { .. }
            | Record::Config(_)
            | Record::Title { .. } => continue,
            Record::Call { session_id, call } => {
                session_id.clear();
                call.run_id.clear();
            }
            Record::Outcome(stats) => {
                stats.duration_secs = None;
                stats.ended_at = None;
                stats.homeostat = None;
            }
            _ => {
                records.push(line.to_string());
                continue;
            }
        }
        records.push(serde_json::to_string(&record)?);
    }
    assert!(records.iter().any(|line| line.contains("lamp-1")));
    Ok(records)
}

#[tokio::test]
async fn failed_step_audit_preserves_the_answer_transcript_and_todo_endpoint() -> Result<()> {
    let home = crate::testenv::HomeGuard::new("web-steps-failure");
    let (mut chat, db) = server(&home.dir)?;
    let memory = Arc::get_mut(&mut chat)
        .unwrap()
        .ordinary_memory
        .take()
        .unwrap();
    test_open_session(&chat, "off").await;
    // Keep the same registered tools and conversation host, with no
    // attachment on the control session.
    Arc::get_mut(&mut chat).unwrap().ordinary_memory = Some(memory.clone());
    let off = run(&chat, "off").await?;
    let before = transcript(test_transcript(&chat, "off").await)?;
    db.execute_batch("CREATE TRIGGER stop_audit BEFORE UPDATE ON plan_operation BEGIN SELECT RAISE(ABORT,'interrupted'); END;")?;
    let sid = test_open_session(&chat, "on").await;
    let on = run(&chat, "on").await?;
    memory.detach(&sid, "on").await;
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM plan_operation WHERE state='pending'",
            [],
            |row| row.get::<_, i64>(0)
        )?,
        1
    );
    assert_eq!(on, off);
    assert_eq!(transcript(test_transcript(&chat, "on").await)?, before);
    Ok(())
}

#[tokio::test]
async fn releasing_chat_steps_yields_the_runtime_and_sessions_lock_during_recovery() -> Result<()> {
    use tokio::time::{timeout, Duration};
    let home = crate::testenv::HomeGuard::new("web-steps-release");
    let (chat, db) = server(&home.dir)?;
    let memory = chat.ordinary_memory.as_ref().unwrap();
    let sid = test_open_session(&chat, "left").await;
    let other = test_open_session(&chat, "right").await;
    let session = chat.sessions.lock().await["left"]
        .ordinary()
        .unwrap()
        .session
        .kept()
        .unwrap()
        .clone();
    // Leave a real pending audit. A reserved write lock allows the next
    // reader to bind but holds recovery at its IMMEDIATE transaction.
    db.execute_batch("CREATE TRIGGER stop_audit BEFORE UPDATE ON plan_operation BEGIN SELECT RAISE(ABORT,'interrupted'); END;")?;
    run(&chat, "left").await?;
    memory.detach(&sid, "left").await;
    db.execute_batch("DROP TRIGGER stop_audit")?;
    memory.attach(&session, &session.meta.workspace, true)?;
    db.execute_batch("BEGIN IMMEDIATE")?;
    let owner = OwnerInput::new(OwnerSource::AuthenticatedWeb, "Count crates".into())?;
    let bound = chat.follower.current();
    let turn = memory
        .begin(&session, "left", Some(&owner), bound.todo.as_deref())
        .unwrap();
    drop(turn);
    let release = chat.release_recorded(&sid);
    tokio::pin!(release);
    assert!(timeout(Duration::from_millis(50), &mut release)
        .await
        .is_err());
    assert!(memory.steps.detaching(&sid));
    {
        let mut sessions = chat
            .sessions
            .try_lock()
            .expect("release held the sessions lock");
        let (status, _) = resume_locked(&chat, &mut sessions, &sid, true, true).unwrap_err();
        assert_eq!(status, StatusCode::CONFLICT);
    }
    assert!(chat.release_recorded(&sid).await.is_err());
    let mut state = super::super::tests::test_state();
    state.chat = Some(chat.clone());
    for id in [sid.as_str(), &sid[..sid.len() - 1]] {
        let refused = release_for_task_run(&state, "task-lamps", Some(id))
            .await
            .unwrap_err();
        assert_eq!(refused.to_string(), "this conversation is still closing");
    }
    assert_eq!(
        timeout(Duration::from_secs(1), chat.release_recorded(&other))
            .await?
            .unwrap()
            .as_deref(),
        Some("right")
    );
    db.execute_batch("COMMIT")?;
    assert_eq!(
        timeout(Duration::from_secs(2), release)
            .await?
            .unwrap()
            .as_deref(),
        Some("left")
    );
    assert!(!memory.steps.detaching(&sid));
    assert_eq!(
        release_for_task_run(&state, "task-lamps", Some(&sid)).await?,
        None
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM plan_operation WHERE state='audited'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    memory.attach(&session, &session.meta.workspace, true)?;
    Ok(())
}

const TASK: &str = "task-lamps";

async fn write_run(home: &std::path::Path, session: &Session, fresh: bool) -> Result<String> {
    let store = SessionMemory::open(
        &mecha_core::memory_home::request(home)?,
        &session.meta.workspace,
    )?;
    let workflows = WorkflowStore::default_store()?;
    let guard = workflows.start_task(
        TASK,
        "Count lamps",
        &session.meta.id,
        &session.meta.workspace,
        StartedBy::Owner,
        session.meta.created_at,
    )?;
    let tool = TodoTool::new();
    let ctx = ToolCtx {
        workspace: session.meta.workspace.clone(),
        call_id: Some("crates".into()),
        plan_feedback: Some(Default::default()),
        ..Default::default()
    };
    let mut convo = Session::read(&session.path)?.convo;
    let writer = store
        .bind_task_steps(session, TASK, guard.run_id(), &tool, &ctx, &workflows)?
        .unwrap();
    let key = PlanKey::of(&ctx);
    assert_eq!(TodoTool::from_transcript(&convo.messages).is_none(), fresh);
    let before = fs::read(&session.path)?;
    writer.pick_up(session, &mut convo, &tool);
    if fresh {
        assert_eq!(tool.items_in(&key)[0].content, "Count lamps");
        assert!(convo.taint.trifecta_armed());
        assert!(Session::read(&session.path)?.convo.taint.trifecta_armed());
    } else {
        assert_eq!(before, fs::read(&session.path)?);
        assert!(tool.items_in(&key).is_empty());
    }
    let input = json!({"items":[{"content":"Count lamps","status":"in_progress"},{"content":"Pack crates","status":"pending"}]});
    let answer = tool.call(input.clone(), &ctx).await?;
    assert!(!answer.is_error);
    let mut result = Message::tool_results(vec![Block::ToolResult {
        tool_use_id: "crates".into(),
        content: answer.content,
        is_error: false,
    }]);
    result.tool_provenance.insert("crates".into(), false);
    result.planning = Some(ctx.plan_feedback.unwrap().lock().unwrap().clone());
    session.append_messages(&[
        Message::user("Pack crates"),
        Message::assistant(vec![Block::ToolUse {
            name: "todo".into(),
            id: "crates".into(),
            input,
        }]),
        result,
    ])?;
    session.append(&Record::Taint(convo.taint))?;
    writer.finish()?.join().unwrap().result?;
    Ok(format!("{}:{}", session.meta.id, guard.run_id()))
}

#[tokio::test]
async fn task_steps_drain_on_handover_and_share_one_audited_list_with_fresh_runs() -> Result<()> {
    use tokio::time::{timeout, Duration};
    let home = crate::testenv::HomeGuard::new("web-board-steps");
    let (chat, db) = configured(&home.dir, true, true, false)?;
    let key = task_key(TASK);
    let sid = test_open_task_session(&chat, &key, TASK).await;
    let path = test_transcript(&chat, &key).await;
    let session = Session {
        meta: Session::read(&path)?.meta,
        path,
    };
    let mut state = super::super::tests::test_state();
    state.chat = Some(chat.clone());
    db.execute_batch("BEGIN IMMEDIATE")?;
    run(&chat, &key).await?;
    let workflows = WorkflowStore::default_store()?;
    let turn = format!("{sid}:{}", workflows.get(TASK)?.run_id.unwrap());
    let release = release_task_conversation(&state, TASK);
    tokio::pin!(release);
    assert!(timeout(Duration::from_millis(40), &mut release)
        .await
        .is_err());
    assert!(chat.step_queue().detaching(&sid));
    assert!(chat.sessions.try_lock().is_ok());
    assert!(release_for_task_run(&state, TASK, Some(&sid))
        .await
        .is_err());
    db.execute_batch("COMMIT")?;
    assert_eq!(release.await?, sid);
    let saved = read_task_steps(&home.dir, TASK)?;
    assert_eq!(saved.items[0].content, "Count lamps");
    assert_eq!(saved.generation, 1);
    assert_eq!(saved.taint, StepTaint::Clean);
    let next = write_run(&home.dir, &session, false).await?;
    let after = read_task_steps(&home.dir, TASK)?;
    assert_eq!(after.revision, saved.revision);
    assert_eq!(after.items[1].content, "Pack crates");
    assert_ne!(after.plan_revision, saved.plan_revision);
    // The first session is outside. A fresh run takes that warning with it.
    session.append(&Record::Taint(mecha_core::agent::Taint {
        untrusted: true,
        ..Default::default()
    }))?;
    let fresh = Session::create(
        &chat.sessions_dir,
        SessionMeta {
            id: "gaskets".into(),
            ..session.meta.clone()
        },
    )?;
    let third = write_run(&home.dir, &fresh, true).await?;
    let writers = db
        .prepare("SELECT turn_id FROM plan_operation WHERE state='audited' ORDER BY rowid")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(writers, [turn, next, third]);
    assert_eq!(
        db.query_row("SELECT count(*) FROM task_operation", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    let card = read_task_steps(&home.dir, TASK)?;
    assert_eq!(card.revision, saved.revision);
    assert_eq!(card.writers, [sid.clone(), fresh.meta.id].into());
    assert_eq!(card.taint, StepTaint::Outside);
    let store = SessionMemory::open(
        &mecha_core::memory_home::request(&home.dir)?,
        &session.meta.workspace,
    )?;
    store.forget_session(&sid)?;
    assert!(read_task_steps(&home.dir, TASK).is_err());
    Ok(())
}

#[tokio::test]
async fn task_steps_restore_on_the_first_chat_turn_only_and_queue_back_to_back_turns() -> Result<()>
{
    let home = crate::testenv::HomeGuard::new("web-steps-pickup");
    let (chat, db) = configured(&home.dir, true, true, true)?;
    let first = test_open_task_session(&chat, "first", TASK).await;
    run(&chat, "first").await?;
    chat.step_queue().drain(&first).await;
    let path = test_transcript(&chat, "first").await;
    let session = Session {
        meta: Session::read(&path)?.meta,
        path,
    };
    session.append(&Record::Taint(mecha_core::agent::Taint {
        untrusted: true,
        ..Default::default()
    }))?;
    let second = test_open_task_session(&chat, "second", TASK).await;
    db.execute_batch("BEGIN IMMEDIATE")?;
    run(&chat, "second").await?;
    run(&chat, "second").await?;
    db.execute_batch("COMMIT")?;
    chat.step_queue().drain(&second).await;
    let records = fs::read_to_string(test_transcript(&chat, "second").await)?
        .lines()
        .map(serde_json::from_str::<Record>)
        .collect::<serde_json::Result<Vec<_>>>()?;
    let checkpoints = records
        .iter()
        .filter_map(|r| {
            if let Record::Taint(t) = r {
                Some(t)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(checkpoints.len(), 3);
    assert!(checkpoints.iter().all(|t| t.trifecta_armed()));
    assert!(records
        .iter()
        .take_while(
            |r| !matches!(r, Record::Message(m) if m.role == mecha_core::message::Role::Assistant)
        )
        .any(|r| matches!(r, Record::Taint(_))));
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM plan_operation WHERE state='audited'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        3
    );
    assert_eq!(
        read_task_steps(&home.dir, TASK)?.writers,
        [first, second].into()
    );
    Ok(())
}

#[tokio::test]
async fn task_steps_failures_leave_the_answer_record_and_panel_alone() -> Result<()> {
    let home = crate::testenv::HomeGuard::new("web-board-failure");
    let (mut off, _) = configured(&home.dir, false, true, false)?;
    // Keep controls out of the task's previous attempts. Each pair sees
    // exactly the same history, including any interrupted prior write.
    Arc::get_mut(&mut off).unwrap().sessions_dir = home.dir.join("control");
    let (chat, db) = configured(&home.dir, true, true, false)?;
    for (key, boundary) in [
        ("create", Some("INSERT ON task_operation")),
        ("commit", Some("INSERT ON plan_operation")),
        ("audit", Some("UPDATE ON plan_operation")),
        ("pending", None),
        ("missing", None),
    ] {
        if let Some(boundary) = boundary {
            db.execute_batch(&format!("CREATE TRIGGER stop_steps BEFORE {boundary} BEGIN SELECT RAISE(ABORT,'interrupted'); END;"))?;
        }
        test_open_task_session(&off, key, TASK).await;
        let control = run(&off, key).await?;
        let before = transcript(test_transcript(&off, key).await)?;
        assert!(!before.iter().any(|line| line.contains(r#""private":true"#)));
        if key == "missing" {
            let key_file = mecha_core::memory_home::request(&home.dir)?.key_file;
            fs::rename(&key_file, home.dir.join("missing"))?;
        }
        let sid = test_open_task_session(&chat, key, TASK).await;
        assert_eq!(run(&chat, key).await?, control);
        chat.step_queue().drain(&sid).await;
        assert_eq!(
            transcript(test_transcript(&chat, key).await)?,
            before,
            "{key}"
        );
        if boundary.is_some() {
            db.execute_batch("DROP TRIGGER stop_steps")?;
            assert!(read_task_steps(&home.dir, TASK).is_err());
        }
        if key == "pending" {
            // An unaudited head cannot enter the turn. Recovery after the
            // answer verifies it against the previous turn's own span.
            assert_eq!(read_task_steps(&home.dir, TASK)?.writers.len(), 2);
        }
    }
    Ok(())
}

#[tokio::test]
async fn task_steps_only_one_chat_or_run_can_hold_the_list() -> Result<()> {
    let home = crate::testenv::HomeGuard::new("web-board-busy");
    let (chat, db) = configured(&home.dir, true, true, false)?;
    let first = test_open_task_session(&chat, "first", TASK).await;
    let second = test_open_task_session(&chat, "second", TASK).await;
    db.execute_batch("BEGIN IMMEDIATE")?;
    let answer = run(&chat, "first").await?;
    assert_eq!(run(&chat, "second").await?, answer);
    let path = test_transcript(&chat, "second").await;
    let session = Session {
        meta: Session::read(&path)?.meta,
        path,
    };
    let store = SessionMemory::open(
        &mecha_core::memory_home::request(&home.dir)?,
        &session.meta.workspace,
    )?;
    let workflows = WorkflowStore::default_store()?;
    let guard = workflows.start_task(
        TASK,
        "Count lamps",
        &second,
        &session.meta.workspace,
        StartedBy::Owner,
        session.meta.created_at,
    )?;
    let reason = store
        .bind_task_steps(
            &session,
            TASK,
            guard.run_id(),
            &TodoTool::new(),
            &ToolCtx::default(),
            &workflows,
        )
        .err()
        .unwrap();
    assert_eq!(reason, StepFailure::Busy);
    assert_eq!(reason.to_string(), "another writer holds this task's list");
    db.execute_batch("COMMIT")?;
    chat.step_queue().drain(&first).await;
    chat.step_queue().drain(&second).await;
    assert_eq!(read_task_steps(&home.dir, TASK)?.writers, [first].into());
    assert_eq!(
        db.query_row("SELECT count(*) FROM plan_operation", [], |row| row
            .get::<_, i64>(0))?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn task_steps_skip_a_store_without_planning() -> Result<()> {
    let home = crate::testenv::HomeGuard::new("web-board-planning");
    let (chat, _) = configured(&home.dir, true, false, false)?;
    let sid = test_open_task_session(&chat, "lamps", TASK).await;
    run(&chat, "lamps").await?;
    chat.step_queue().drain(&sid).await;
    assert!(WorkflowStore::default_store()?
        .get(TASK)?
        .memory_steps
        .is_none());
    assert!(
        !Session::read(&test_transcript(&chat, "lamps").await)?
            .convo
            .taint
            .private
    );
    Ok(())
}

pub(in crate::commands::serve) async fn outside_list(home: &std::path::Path) -> Result<String> {
    let (chat, _) = configured(home, true, true, false)?;
    let sid = test_open_task_session(&chat, "writer", TASK).await;
    run(&chat, "writer").await?;
    chat.step_queue().drain(&sid).await;
    let path = test_transcript(&chat, "writer").await;
    Session {
        meta: Session::read(&path)?.meta,
        path,
    }
    .append(&Record::Taint(mecha_core::agent::Taint {
        untrusted: true,
        ..Default::default()
    }))?;
    assert_eq!(read_task_steps(home, TASK)?.taint, StepTaint::Outside);
    Ok(sid)
}

#[tokio::test]
async fn task_steps_arm_the_running_turn_and_a_forgotten_seed_cannot_start_another_list(
) -> Result<()> {
    let home = crate::testenv::HomeGuard::new("web-steps-forget");
    let writer = outside_list(&home.dir).await?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (chat, db) = configured_with(&home.dir, true, true, false, Some(tx))?;
    let key = task_key(TASK);
    let sid = test_open_task_session(&chat, &key, TASK).await;
    let started = start(&chat, &key, "Count stock").await?;
    let dispatch = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await?
        .unwrap();
    assert_eq!(dispatch.items, ["Count lamps"]);
    assert!(dispatch.taint.trifecta_armed());
    let memory = SessionMemory::open(
        &mecha_core::memory_home::request(&home.dir)?,
        &chat.work_dir,
    )?;
    memory.forget_session(&writer)?;
    assert!(read_task_steps(&home.dir, TASK).is_err());
    dispatch.resume.send(()).unwrap();
    assert_eq!(
        started.done.await?.map_err(anyhow::Error::msg)?.text,
        "Lamps counted"
    );
    drop(rx);
    chat.step_queue().drain(&sid).await;
    run(&chat, &key).await?;
    chat.step_queue().drain(&sid).await;
    assert!(read_task_steps(&home.dir, TASK).is_err());
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM plan_operation WHERE state <> 'forgotten'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    assert_eq!(
        WorkflowStore::default_store()?
            .get(TASK)?
            .memory_steps
            .unwrap()
            .generation,
        1
    );
    // The FIFO cannot safely clear a tracker another turn may be using.
    // Handover can, even when the next conversation uses the very same key.
    let tool = chat.follower.current().todo.clone().unwrap();
    let plan = PlanKey::Conversation(key.clone());
    assert_eq!(tool.items_in(&plan).len(), 1);
    let mut state = super::super::tests::test_state();
    state.chat = Some(chat.clone());
    assert_eq!(release_task_conversation(&state, TASK).await?, sid);
    let fresh = test_open_task_session(&chat, &key, TASK).await;
    assert_ne!(fresh, sid);
    assert!(tool.items_in(&plan).is_empty());
    Ok(())
}

#[tokio::test]
async fn ordinary_and_incognito_turns_neither_pick_up_nor_write_board_steps() -> Result<()> {
    let home = crate::testenv::HomeGuard::new("web-steps-retry");
    let writer = outside_list(&home.dir).await?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (chat, _) = configured_with(&home.dir, true, true, true, Some(tx))?;
    let ordinary = test_open_session(&chat, "ordinary").await;
    let key = super::super::incognito::new_key();
    let room = super::super::incognito::Room::open(&home.dir.join("rooms"), &key)?;
    let mut slot = held_tests::incognito_slot(room);
    slot.ordinary_mut().unwrap().conversation = Some(Conversation::new());
    chat.sessions.lock().await.insert(key.clone(), slot);
    for other in ["ordinary", &key] {
        let started = start(&chat, other, "Count stock").await?;
        let dispatch = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await?
            .unwrap();
        assert!(dispatch.items.is_empty());
        assert!(!dispatch.taint.trifecta_armed());
        dispatch.resume.send(()).unwrap();
        started.done.await?.map_err(anyhow::Error::msg)?;
    }
    chat.step_queue().drain(&ordinary).await;
    chat.close_incognito(&key).await;
    assert_eq!(read_task_steps(&home.dir, TASK)?.writers, [writer].into());

    Ok(())
}

#[tokio::test]
async fn task_steps_retry_until_a_definitive_pickup_even_with_no_todo_calls() -> Result<()> {
    let home = crate::testenv::HomeGuard::new("web-steps-transient");
    let writer = outside_list(&home.dir).await?;
    let (chat, db) = configured(&home.dir, true, true, false)?;
    let sid = test_open_task_session(&chat, "picker", TASK).await;
    let observe = || async {
        let started = start(&chat, "picker", "Observe only").await?;
        let answer = started.done.await?.map_err(anyhow::Error::msg)?;
        assert_eq!(answer.text, "Lamps counted");
        Ok::<_, anyhow::Error>(())
    };
    let file = mecha_core::memory_home::request(&home.dir)?.key_file;
    let saved = home.dir.join("missing");
    fs::rename(&file, &saved)?;
    observe().await?;
    observe().await?;
    fs::rename(saved, file)?;
    // A busy store prevents rebuilding the guard for an existing list.
    // A turn with no todo write must leave the decision open.
    db.execute_batch("BEGIN EXCLUSIVE")?;
    observe().await?;
    db.execute_batch("COMMIT")?;
    chat.step_queue().drain(&sid).await;
    let path = test_transcript(&chat, "picker").await;
    let tool = chat.follower.current().todo.clone().unwrap();
    let key = PlanKey::Conversation("picker".into());
    assert!(!Session::read(&path)?.convo.taint.untrusted);
    assert!(tool.items_in(&key).is_empty());
    observe().await?;
    assert_eq!(tool.items_in(&key)[0].content, "Count lamps");
    assert!(Session::read(&path)?.convo.taint.trifecta_armed());
    // No transcript write to mask a second pickup. Simulate losing the
    // volatile tracker and ensure the successful decision still stands.
    tool.forget_in(&key);
    observe().await?;
    chat.step_queue().drain(&sid).await;
    assert!(tool.items_in(&key).is_empty());
    assert!(TodoTool::from_transcript(&Session::read(&path)?.convo.messages).is_none());
    assert_eq!(read_task_steps(&home.dir, TASK)?.writers, [writer].into());
    Ok(())
}

#[tokio::test]
async fn task_steps_timeout_releases_the_runtime_and_lock_and_discards_late_reads() -> Result<()> {
    use std::{os::unix::fs::OpenOptionsExt, time::Duration};
    use tokio::time::timeout;

    let home = crate::testenv::HomeGuard::new("web-steps-timeout");
    let writer = outside_list(&home.dir).await?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (chat, _) = configured_with(&home.dir, true, true, false, Some(tx))?;
    let sid = test_open_task_session(&chat, "picker", TASK).await;
    let path = chat.sessions_dir.join(format!("{writer}.jsonl"));
    let saved = home.dir.join("saved");
    fs::rename(&path, &saved)?;
    assert!(std::process::Command::new("mkfifo")
        .arg(&path)
        .status()?
        .success());
    // Block precisely the writer-taint read. Restore the regular file as
    // soon as that reader opens the pipe, so unrelated readers can proceed.
    let (opened, ready) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let blocked = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Ok(_file) = fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&path)
            {
                fs::rename(saved, path).unwrap();
                let _ = opened.send(());
                let _ = wait.recv_timeout(Duration::from_secs(5));
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    });
    let turn = start(&chat, "picker", "Count stock").await?;
    timeout(Duration::from_secs(2), ready).await??;
    assert!(chat.sessions.try_lock().is_ok());
    assert!(timeout(Duration::from_millis(40), rx.recv()).await.is_err());
    let call = timeout(Duration::from_secs(2), rx.recv()).await?.unwrap();
    assert!(call.items.is_empty() && !call.taint.private);
    call.resume.send(()).unwrap();
    turn.done.await?.map_err(anyhow::Error::msg)?;
    release.send(())?;
    blocked.join().unwrap();
    chat.step_queue().drain(&sid).await;
    assert_eq!(read_task_steps(&home.dir, TASK)?.writers, [writer].into());
    assert!(
        !Session::read(&test_transcript(&chat, "picker").await)?
            .convo
            .taint
            .private
    );
    Ok(())
}
