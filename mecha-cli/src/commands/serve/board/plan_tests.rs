use super::*;
use mecha_core::{
    message::{Block, Message},
    session::{Record, Session, SessionKind, SessionMeta},
};
use serde_json::{json, Value};

fn session(id: &str) -> anyhow::Result<Session> {
    Session::create(
        &Session::default_dir()?,
        SessionMeta {
            id: id.into(),
            created_at: "2026-12-24T00:00:00Z".parse()?,
            model: "lamps".into(),
            provider: "crates".into(),
            workspace: mecha_core::work::mecha_home()?.join("work"),
            kind: Some(SessionKind::Task),
            title: None,
        },
    )
}

async fn plan(body: Value) -> (StatusCode, Value) {
    let response = task_plan(
        State(super::super::tests::test_state()),
        Json(serde_json::from_value(body).unwrap()),
    )
    .await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes))),
    )
}

fn call(input: Value) -> Record {
    Record::Message(Message::assistant(vec![Block::ToolUse {
        name: "todo".into(),
        id: "lamp-1".into(),
        input,
    }]))
}

#[tokio::test]
async fn session_only_and_broken_store_keep_the_transcript_answer() -> anyhow::Result<()> {
    let home = crate::testenv::HomeGuard::new("board-plan");
    let current = session("crates")?;
    let db = mecha_core::memory_home::db(&home.dir);
    std::fs::create_dir_all(db.parent().unwrap())?;
    std::fs::write(db, "broken")?;
    for body in [
        json!({"session":"crates"}),
        json!({"session":"crates", "task":"task-lamps"}),
    ] {
        assert_eq!(
            plan(body).await,
            (StatusCode::OK, json!({"todo":[], "source":"transcript"}))
        );
    }
    let missing = plan(json!({"session":"gaskets"})).await;
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
    assert_eq!(
        plan(json!({"session":"gaskets","task":"task-lamps"})).await,
        missing
    );
    let items = json!([{"content":"Pack crates","status":"pending"}]);
    current.append(&call(json!({"items":items})))?;
    assert_eq!(
        plan(json!({"session":"crates"})).await,
        (StatusCode::OK, json!({"todo":items, "source":"transcript"}))
    );
    Ok(())
}

// Exercise the real writer, including its audit against the native result.
#[cfg(feature = "memory-prototype")]
#[tokio::test]
async fn stored_steps_yield_to_any_transcript_write_including_a_clear() -> anyhow::Result<()> {
    use mecha_core::{
        memory_home,
        memory_session::SessionMemory,
        notification::StartedBy,
        tool::{todo::TodoTool, Tool, ToolCtx},
        workflow::WorkflowStore,
    };
    let home = crate::testenv::HomeGuard::new("board-steps");
    let old = session("lamps")?;
    let current = session("crates")?;
    let workspace = &old.meta.workspace;
    std::fs::create_dir_all(workspace)?;
    let memory = SessionMemory::open(&memory_home::initialize(&home.dir)?, workspace)?;
    memory.enable_planning()?;
    let workflows = WorkflowStore::default_store()?;
    let guard = workflows.start_task(
        "task-lamps",
        "Lamps",
        "lamps",
        workspace,
        StartedBy::Owner,
        old.meta.created_at,
    )?;
    let tool = TodoTool::new();
    let ctx = ToolCtx {
        workspace: workspace.clone(),
        call_id: Some("lamp-1".into()),
        plan_feedback: Some(Default::default()),
        ..Default::default()
    };
    let writer = memory
        .bind_task_steps(&old, "task-lamps", guard.run_id(), &tool, &ctx, &workflows)?
        .unwrap();
    let items = json!([{"content":"Count lamps","status":"pending"}]);
    let input = json!({"items":items});
    let output = tool.call(input.clone(), &ctx).await?;
    assert!(!output.is_error);
    old.append(&call(input))?;
    let mut result = Message::tool_results(vec![Block::ToolResult {
        tool_use_id: "lamp-1".into(),
        content: output.content,
        is_error: false,
    }]);
    result.tool_provenance.insert("lamp-1".into(), false);
    result.planning = Some(ctx.plan_feedback.unwrap().lock().unwrap().clone());
    old.append(&Record::Message(result))?;
    old.append(&Record::Taint(mecha_core::agent::Taint {
        untrusted: true,
        ..Default::default()
    }))?;
    writer.finish()?.join().unwrap().result?;
    drop(guard);

    let request = json!({"task":"task-lamps","session":"crates"});
    assert_eq!(
        plan(json!({"session":"crates"})).await,
        (StatusCode::OK, json!({"todo":[], "source":"transcript"}))
    );
    let link = workflows.get("task-lamps")?.memory_steps.unwrap();
    let mut stored = json!({
        "todo":items, "source":"stored", "taint":"outside", "earlier":true,
        "generation":link.generation, "revision":link.revision,
        "plan_revision":mecha_core::memory_session::read_task_steps(&home.dir, "task-lamps")?.plan_revision,
    });
    assert_eq!(
        plan(request.clone()).await,
        (StatusCode::OK, stored.clone())
    );
    assert_eq!(
        plan(json!({"task":"task-lamps","session":"gaskets"})).await,
        (StatusCode::OK, stored.clone())
    );
    let fresh = json!([{"content":"Pack crates","status":"in_progress"}]);
    current.append(&call(json!({"items":fresh})))?;
    assert_eq!(
        plan(request.clone()).await,
        (StatusCode::OK, json!({"todo":fresh,"source":"transcript"}))
    );

    let clear = json!({"items":[]});
    assert!(
        !tool
            .call(clear.clone(), &ToolCtx::default())
            .await?
            .is_error
    );
    current.append(&call(clear))?;
    assert_eq!(
        plan(request).await,
        (StatusCode::OK, json!({"todo":[], "source":"transcript"}))
    );

    // The writing session resumes after a rewrite removed the todo call.
    // Even a prefix resolves to the writer's full id.
    old.append(&Record::Rewrite { messages: vec![] })?;
    stored["earlier"] = json!(false);
    assert_eq!(
        plan(json!({"task":"task-lamps","session":"lam"})).await,
        (StatusCode::OK, stored.clone())
    );

    // A valid header lets find succeed, but the body fails to load.
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(&old.path)?
        .write_all(&[0xff])?;
    assert_eq!(Session::find(&Session::default_dir()?, "lamps")?, old.path);
    assert!(Session::load(&old.path).is_err());
    stored["earlier"] = json!(true);
    stored["taint"] = json!("unknown");
    for missing in [false, true] {
        if missing {
            std::fs::remove_file(&old.path)?;
        }
        assert_eq!(
            plan(json!({"task":"task-lamps","session":"lamps"})).await,
            (StatusCode::OK, stored.clone())
        );
        assert_eq!(
            plan(json!({"task":"task-other","session":"lamps"})).await.0,
            StatusCode::NOT_FOUND
        );
    }
    Ok(())
}

#[cfg(feature = "memory-prototype")]
#[tokio::test]
async fn timeout_and_full_read_pool_both_return_no_stored_list() {
    use std::time::Duration;
    static READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let (release, block) = std::sync::mpsc::channel();
    let list = || StoredSteps {
        items: serde_json::from_value(json!([{"content":"Count lamps","status":"pending"}]))
            .unwrap(),
        taint: mecha_core::session::StepTaint::Clean,
        writers: Default::default(),
        generation: 1,
        revision: "revision".into(),
        plan_revision: "plan".into(),
    };
    let limit = Duration::from_millis(10);
    let timed_out = bounded_steps_read(&READS, limit, move || {
        let _ = block.recv_timeout(Duration::from_millis(500));
        Some(list())
    })
    .await;
    assert!(timed_out.is_none());
    // The timed-out worker still owns the only slot. No second read starts.
    assert_eq!(READS.available_permits(), 0);
    assert!(bounded_steps_read(&READS, limit, move || Some(list()))
        .await
        .is_none());
    release.send(()).unwrap();
    let _returned = READS.acquire().await.unwrap();
}
