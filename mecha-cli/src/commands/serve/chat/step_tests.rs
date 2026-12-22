//! Exercise the ordinary web door and its panel without a listening socket.
use super::super::web_memory::OrdinaryMemory;
use super::*;
use mecha_core::{
    memory_session::SessionMemory,
    message::{CompletionRequest, CompletionResponse, StopReason},
    tool::{todo::TodoTool, ModeApprover, Registry},
};
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt};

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
        let (block, stop_reason) = if answered || request.tools.is_empty() {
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
    // Attachment checks the native Web and Task kinds even when CI marks runs.
    mecha_core::session::ignore_kind_env_for_tests();
    let mut server = test_chat();
    let state = Arc::get_mut(&mut server).unwrap();
    fs::create_dir_all(&state.work_dir)?;
    state.work_dir = state.work_dir.canonicalize()?;
    let home = home.canonicalize()?;
    let request = mecha_core::memory_home::initialize(&home)?;
    SessionMemory::open(&request, &state.work_dir)?.enable_planning()?;
    let manifest = home.join("request.json");
    fs::write(&manifest, serde_json::to_vec(&request)?)?;
    fs::set_permissions(&manifest, fs::Permissions::from_mode(0o600))?;
    let memory = OrdinaryMemory::open(&manifest, true, &state.work_dir)?;
    let tool = Arc::new(TodoTool::new());
    let mut registry = Registry::new();
    registry.insert(tool.clone());
    registry.insert(memory.router.clone());
    let config = answering_config(true);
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
    )))
    .with_dynamic_goals();
    state.follower =
        Arc::new(crate::follow::Follower::fixed(agent, "local", "lamps", config).with_todo(tool));
    state.ordinary_memory = Some(memory);
    let db = rusqlite::Connection::open(&request.db)?;
    let key = fs::read_to_string(&request.key_file)?;
    db.execute_batch(&format!("PRAGMA key=\"x'{}'\"", key.trim()))?;
    Ok((server, db))
}

async fn run(chat: &Arc<ChatState>, key: &str) -> Result<(String, Vec<u8>)> {
    let bound = chat.follower.current();
    let specs = serde_json::to_vec(&bound.agent.registry().specs())?;
    let started = {
        let mut sessions = chat.sessions.lock().await;
        begin_turn(
            chat,
            &bound,
            &mut None,
            &mut sessions,
            key,
            "Count stock",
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
    assert!(memory.detaching(&sid));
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
    assert!(!memory.detaching(&sid));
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
