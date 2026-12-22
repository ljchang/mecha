use super::*;
use crate::{
    agent::scripted_board_agent,
    message::{Block, Message},
    session::{RunConfig, SessionMeta},
    testdir::TestDir,
    tool::ToolCtx,
};
use serde_json::json;

struct Server {
    home: TestDir,
    memory: SessionMemory,
    steps: WebSteps,
    tool: Arc<TodoTool>,
}

impl Server {
    fn new() -> Result<Self> {
        let home = TestDir::new("chat-steps");
        let request = crate::memory_home::initialize(&home.canonicalize()?)?;
        let workspace = home.join("lamps");
        crate::create_private_dir(&workspace)?;
        let memory = SessionMemory::open(&request, &workspace)?;
        Ok(Self {
            home,
            memory,
            steps: WebSteps::default(),
            tool: Arc::default(),
        })
    }

    fn chat(&self) -> Result<(Arc<Session>, ChatMemory)> {
        let session = Arc::new(Session::create(
            &self.home.canonicalize()?.join("sessions"),
            SessionMeta {
                id: Session::new_id(),
                created_at: "2026-12-24T00:00:00Z".parse()?,
                provider: "crates".into(),
                model: "lamps".into(),
                workspace: self.memory.execution_workspace()?.into(),
                title: None,
                kind: Some(SessionKind::Web),
            },
        )?);
        let chat = self
            .memory
            .clone()
            .attach_open_web_chat(&session, ChatAttachMode::Create)?;
        session.append(&Record::Config(RunConfig {
            workspace: session.meta.workspace.clone(),
            tools: vec!["goal_context".into(), "todo".into()],
            ..Default::default()
        }))?;
        Ok((session, chat))
    }

    fn task(&self, sid: &str) -> Result<(TaskSession, TaskRef)> {
        let db = self.memory.memory()?;
        let session = db.task_session(&self.memory.request.account, sid, self.memory.access())?;
        let task = db
            .created_task(&session, &TaskOperationId::new(sid)?)?
            .context("missing web steps")?;
        Ok((session, task))
    }

    async fn run(
        &self,
        chat: &mut ChatMemory,
        session: &Arc<Session>,
        key: &str,
        item: &str,
        hide_seal: Option<&Path>,
    ) -> Result<String> {
        let owner = OwnerInput::new(OwnerSource::AuthenticatedWeb, "Count stock".into())?;
        let turn = chat.begin_open_web_turn(session, &owner)?;
        let reader = chat.goal_memory(&turn)?;
        let inputs = ["in_progress", "completed"].map(
            |status| json!({"items":[{"content":item,"status":status,"check":"count stock"}]}),
        );
        let calls = inputs
            .iter()
            .enumerate()
            .map(|(i, input)| Block::ToolUse {
                name: "todo".into(),
                id: format!("lamp-{i}"),
                input: input.clone(),
            })
            .collect();
        let agent = scripted_board_agent(calls, vec![self.tool.clone(), reader], false)
            .with_dynamic_goals();
        let specs = serde_json::to_vec(&agent.registry().specs())?;
        // Hide the earlier seal from step recovery only. The ordinary
        // recorder and recall independently require that same seal.
        let saved = hide_seal.map(std::fs::read).transpose()?;
        if let Some(path) = hide_seal {
            std::fs::write(path, "0".repeat(64))?;
        }
        let binding = self.steps.begin(chat, &turn, &self.tool, key).unwrap();
        if let Some((path, hash)) = hide_seal.zip(saved) {
            self.steps.drain();
            std::fs::write(path, hash)?;
        }
        let plan = PlanKey::Conversation(key.into());
        assert!(self.tool.step_sink.get(&plan).is_some());
        assert_eq!(specs, serde_json::to_vec(&agent.registry().specs())?);
        // Both keys are bound concurrently, with the same workspace and call ids.
        tokio::task::yield_now().await;
        let mut cx = (**agent.context())
            .clone()
            .with_goal_ingress(vec![owner.clone()], Some(session.clone()))
            .with_compact_goal_records();
        cx.tools = Arc::new(ToolCtx {
            workspace: session.meta.workspace.clone(),
            conversation: Some(key.into()),
            ..(*cx.tools).clone()
        });
        let mut convo = Session::read(&session.path)?.convo;
        self.tool.rehydrate(&plan, &convo.messages);
        convo.messages.push(Message::user(owner.text()));
        session.append(&Record::Message(convo.messages.last().unwrap().clone()))?;
        let before = convo.messages.clone();
        let outcome = agent.run_in(&cx, &mut convo, None).await?;
        assert_eq!(outcome.text, "Lamps counted");
        session.record_run(&before, &convo)?;
        session.record_outcome(&outcome)?;
        session.append(&Record::Taint(convo.taint))?;
        let bytes = std::fs::read(&session.path)?;
        let report = chat.finish_turn(&turn);
        assert_eq!(report.status, SessionMemoryStatus::Retained, "{report:?}");
        self.steps.finish(binding);
        assert!(self.tool.step_sink.get(&plan).is_none());
        assert_eq!(bytes, std::fs::read(&session.path)?);
        assert_eq!(self.tool.items_in(&plan)[0].content, item);
        writer_turn(&session.meta.id, turn.run_id())
    }
}

#[tokio::test]
async fn shared_web_tool_audits_each_native_session_in_authored_order_and_forgets_one() -> Result<()>
{
    let server = Server::new()?;
    server.memory.enable_planning()?;
    let (a, mut lamps) = server.chat()?;
    let (b, mut crates) = server.chat()?;
    let (first, second) = tokio::join!(
        server.run(&mut lamps, &a, "left", "Count lamps", None),
        server.run(&mut crates, &b, "right", "Count crates", None)
    );
    let (first, second) = (first?, second?);
    server.steps.drain();
    let db = server.memory.memory()?;
    for (s, chat, turn, item) in [
        (&a, &lamps, first, "Count lamps"),
        (&b, &crates, second, "Count crates"),
    ] {
        assert_eq!(turn.len(), 89);
        let (session, task) = server.task(&s.meta.id)?;
        let rows = db.plan_turn_entries(&session, &task, &chat.digest, &turn)?;
        assert_eq!(rows.len(), 2);
        let convo = Session::read(&s.path)?.convo;
        let decision = &convo.goal_context.decisions()[0];
        let goal = GoalDecisionStamp::capture(
            decision,
            convo.goal_context.version(decision.version()).unwrap(),
        )?;
        for (i, row) in rows.iter().enumerate() {
            assert!(row.audited);
            let r = &row.value.request;
            assert_eq!(r.occurrence.ordinal, i as u32);
            assert_eq!(r.provider_call_id, format!("lamp-{i}"));
            assert_eq!(r.snapshot.items[0].content, item);
            assert_eq!(r.input_json, convo.messages[1].tool_uses()[i].2.to_string());
            assert!(r.result_text.contains(item));
            crate::planning::board_feedback(r.feedback.text(), &r.provider_call_id)?;
            assert_eq!(r.goal_version, goal.version);
            assert_eq!(r.goal_decision_digest, goal.decision_digest);
            assert_eq!(r.goal_version_digest, goal.version_digest);
        }
        assert_eq!(db.plan_read(&session, &task)?.as_ref(), rows.last());
        assert!(rows[1].value.request.snapshot.declarations[item].frozen);
    }
    let (session, task) = server.task(&a.meta.id)?;
    drop(lamps);
    // Resuming uses another routing key but keeps its native plan. These
    // calls reuse the previous turn's ids with different inputs.
    let mut resumed = server
        .memory
        .clone()
        .attach_open_web_chat(&a, ChatAttachMode::Resume)?;
    let next = server
        .run(&mut resumed, &a, "new-key", "Count gaskets", None)
        .await?;
    server.steps.drain();
    let head = db.plan_read(&session, &task)?.unwrap();
    assert!(head.audited);
    assert_eq!(head.value.request.occurrence.turn_id, next);
    assert_eq!(
        head.value.request.snapshot.items[0].content,
        "Count gaskets"
    );
    assert!(head.value.request.snapshot.declarations["Count lamps"].frozen);
    drop(resumed);
    server.memory.forget_session(&a.meta.id)?;
    assert!(db.plan_read(&session, &task).is_err());
    let (session, task) = server.task(&b.meta.id)?;
    assert!(db.plan_read(&session, &task)?.unwrap().audited);
    Ok(())
}

#[tokio::test]
async fn web_recovery_retries_store_failures_and_audits_only_the_sealed_span() -> Result<()> {
    let server = Server::new()?;
    server.memory.enable_planning()?;
    let (s, mut chat) = server.chat()?;
    let mut db = server.memory.memory()?;
    db.fail_board_write("reconcile")?;
    let first = server
        .run(&mut chat, &s, "left", "Count lamps", None)
        .await?;
    server.steps.drain();
    let (session, task) = server.task(&s.meta.id)?;
    let pending = db.plan_pending(&session, &task)?;
    assert_eq!(pending.len(), 2);
    // The SQL failure persists through recovery. Keep the original list.
    server
        .run(&mut chat, &s, "left", "Count crates", None)
        .await?;
    server.steps.drain();
    db.fail_board_write("clear")?;
    assert_eq!(db.plan_pending(&session, &task)?, pending);
    assert_eq!(db.plan_writers(&session, &task)?, [first]);
    assert_eq!(db.plan_pending(&session, &task)?.len(), 2);
    drop(chat);
    let mut resumed = server
        .memory
        .clone()
        .attach_open_web_chat(&s, ChatAttachMode::Resume)?;
    let owner = OwnerInput::new(OwnerSource::AuthenticatedWeb, "Count gaskets".into())?;
    let turn = resumed.begin_open_web_turn(&s, &owner)?;
    let _reader = resumed.goal_memory(&turn)?;
    let _binding = server
        .steps
        .begin(&resumed, &turn, &server.tool, "resumed")
        .unwrap();
    server.steps.drain();
    assert!(db.plan_pending(&session, &task)?.is_empty());
    let head = db.plan_read(&session, &task)?.unwrap();
    assert!(head.audited);
    assert_eq!(head.value.request.snapshot.items[0].content, "Count lamps");
    // A stale pending receipt cannot retire an already reconciled head.
    assert!(db
        .retire_pending_plan(&session, &task, &resumed.digest, &pending[1])
        .is_err());
    assert_eq!(db.plan_read(&session, &task)?, Some(head));
    assert_eq!(server.steps.warned.lock().unwrap().len(), 1);
    Ok(())
}

#[tokio::test]
async fn unverifiable_web_steps_restart_under_the_same_native_task_and_survive_resume() -> Result<()>
{
    let server = Server::new()?;
    server.memory.enable_planning()?;
    let (s, mut chat) = server.chat()?;
    let db = server.memory.memory()?;
    server
        .run(&mut chat, &s, "left", "Count lamps", None)
        .await?;
    server.steps.drain();
    db.fail_board_write("reconcile")?;
    let interrupted = server
        .run(&mut chat, &s, "left", "Count crates", None)
        .await?;
    server.steps.drain();
    db.fail_board_write("clear")?;
    let (session, task) = server.task(&s.meta.id)?;
    let old = db.plan_read(&session, &task)?.unwrap();
    assert!(!old.audited);
    let (_, run) = parse_writer_turn(&interrupted).unwrap();
    let path = server.memory.authority.file(run, "chat-seal-hash")?;
    let next = server
        .run(&mut chat, &s, "left", "Count gaskets", Some(&path))
        .await?;
    server.steps.drain();
    assert_eq!(server.task(&s.meta.id)?.1, task);
    assert!(db.plan_pending(&session, &task)?.is_empty());
    assert!(db
        .plan_turn_entries(&session, &task, &chat.digest, &interrupted)?
        .is_empty());
    assert_eq!(db.plan_writers(&session, &task)?, [next.clone()]);
    let head = db.plan_read(&session, &task)?.unwrap();
    assert_ne!(head.reference.object, old.reference.object);
    assert!(head.audited);
    assert_eq!(head.value.request.snapshot.declarations.len(), 1);
    assert!(head.value.request.snapshot.declarations["Count gaskets"].frozen);

    drop(chat);
    let mut resumed = server
        .memory
        .clone()
        .attach_open_web_chat(&s, ChatAttachMode::Resume)?;
    // The transcript still remembers the old completion. The new stored list
    // first sees it open, then completed, under a different routing key.
    let later = server
        .run(&mut resumed, &s, "right", "Count lamps", None)
        .await?;
    server.steps.drain();
    let rows = db.plan_turn_entries(&session, &task, &resumed.digest, &later)?;
    assert_eq!(rows.len(), 2);
    assert!(rows
        .iter()
        .all(|row| row.audited && row.reference.object == head.reference.object));
    assert!(!rows[0].value.request.snapshot.declarations["Count lamps"].frozen);
    assert!(rows[1].value.request.snapshot.declarations["Count lamps"].frozen);
    assert_eq!(db.plan_writers(&session, &task)?, [next, later]);
    drop(resumed);
    server.memory.forget_session(&s.meta.id)?;
    assert!(db.task_read(&session, &task).is_err());
    assert!(db.plan_read(&session, &task).is_err());
    Ok(())
}

#[tokio::test]
async fn old_schema_warns_once_and_keeps_recording_web_turns() -> Result<()> {
    let server = Server::new()?;
    let (s, mut chat) = server.chat()?;
    for _ in 0..2 {
        server
            .run(&mut chat, &s, "left", "Count lamps", None)
            .await?;
        server.steps.drain();
        assert_eq!(
            *server.steps.warned.lock().unwrap(),
            BTreeSet::from([(s.meta.id.clone(), StepFailure::Disabled)])
        );
    }
    assert_eq!(server.memory.memory()?.session_schema_version()?, 8);
    Ok(())
}
