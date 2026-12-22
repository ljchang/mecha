use super::*;
use crate::{
    agent::scripted_board_agent,
    message::{Block, Message},
    session::{RunConfig, SessionMeta},
    testdir::TestDir,
    tool::ToolCtx,
};
use serde_json::json;
use std::time::Duration;
use tokio::time::timeout;

impl WebSteps {
    fn warnings(&self, session: &str) -> BTreeSet<StepFailure> {
        self.queues.lock().unwrap().sessions[session].warned.clone()
    }
}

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

    fn session(&self, kind: SessionKind) -> Result<Session> {
        Session::create(
            &self.home.canonicalize()?.join("sessions"),
            SessionMeta {
                id: Session::new_id(),
                created_at: "2026-12-24T00:00:00Z".parse()?,
                provider: "crates".into(),
                model: "lamps".into(),
                workspace: self.memory.execution_workspace()?.into(),
                title: None,
                kind: Some(kind),
            },
        )
    }

    fn chat(&self) -> Result<(Arc<Session>, ChatMemory)> {
        let session = Arc::new(self.session(SessionKind::Web)?);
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
        let inputs = ["in_progress", "completed"].map(
            |status| json!({"items":[{"content":item,"status":status,"check":"count stock"}]}),
        );
        self.run_inputs(chat, session, key, &inputs, hide_seal, false)
            .await
    }

    async fn run_inputs(
        &self,
        chat: &mut ChatMemory,
        session: &Arc<Session>,
        key: &str,
        inputs: &[serde_json::Value],
        hide_seal: Option<&Path>,
        busy: bool,
    ) -> Result<String> {
        let owner = OwnerInput::new(OwnerSource::AuthenticatedWeb, "Count stock".into())?;
        let turn = chat.begin_open_web_turn(session, &owner)?;
        let reader = chat.goal_memory(&turn)?;
        let calls = inputs
            .iter()
            .enumerate()
            .map(|(i, input)| Block::ToolUse {
                name: "todo".into(),
                id: format!("lamp-{i}"),
                input: input.clone(),
            })
            .collect();
        let agent = scripted_board_agent(calls, vec![self.tool.clone(), reader], false, true)
            .with_dynamic_goals();
        let specs = serde_json::to_vec(&agent.registry().specs())?;
        // Hide the earlier seal from step recovery only. The ordinary
        // recorder and recall independently require that same seal.
        let saved = hide_seal.map(std::fs::read).transpose()?;
        if let Some(path) = hide_seal {
            std::fs::write(path, "0".repeat(64))?;
        }
        // Lock even the encrypted schema probe after the ordinary reader
        // is bound. Step binding must return while recovery is still waiting.
        let mut other;
        let lock = if busy {
            other = self.memory.memory()?;
            let lock = other.board_transaction(rusqlite::TransactionBehavior::Exclusive)?;
            assert!(matches!(
                self.memory
                    .memory_with_wait(false)
                    .map_err(StepFailure::from),
                Err(StepFailure::StoreBusy)
            ));
            Some(lock)
        } else {
            None
        };
        let binding = self.steps.begin(chat, &turn, &self.tool, key).unwrap();
        if let Some(lock) = lock {
            assert!(timeout(
                Duration::from_millis(50),
                self.steps.drain(&session.meta.id)
            )
            .await
            .is_err());
            lock.commit()?;
        }
        if let Some((path, hash)) = hide_seal.zip(saved) {
            self.steps.drain(&session.meta.id).await;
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
        assert_eq!(
            self.tool.items_in(&plan)[0].content,
            inputs.last().unwrap()["items"][0]["content"]
        );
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
    server.steps.drain(&a.meta.id).await;
    server.steps.drain(&b.meta.id).await;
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
    server.steps.drain(&a.meta.id).await;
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
async fn a_board_task_cannot_read_a_chats_list_even_with_its_id_and_link() -> Result<()> {
    use crate::{
        memory_session::{read_task_steps, StepReadError},
        workflow::{StepsLink, Workflow, WorkflowStore},
    };
    let server = Server::new()?;
    server.memory.enable_planning()?;
    let (s, mut chat) = server.chat()?;
    server
        .run(&mut chat, &s, "left", "Count lamps", None)
        .await?;
    let id = &s.meta.id;
    server.steps.drain(id).await;
    let (session, task) = server.task(id)?;
    assert!(
        server
            .memory
            .memory()?
            .plan_read(&session, &task)?
            .unwrap()
            .audited
    );
    let mut workflow = Workflow::new(
        id.clone(),
        "Lamps".into(),
        s.meta.workspace.clone(),
        s.meta.created_at,
    );
    workflow.memory_steps = Some(StepsLink {
        object: task.reference.object,
        revision: task.reference.revision,
        generation: 1,
    });
    WorkflowStore::at(server.home.join("workflows")).create(workflow)?;
    assert_eq!(
        read_task_steps(&server.home, id).unwrap_err(),
        StepReadError::MismatchedLink
    );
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
    server.steps.drain(&s.meta.id).await;
    let (session, task) = server.task(&s.meta.id)?;
    let pending = db.plan_pending(&session, &task)?;
    assert_eq!(pending.len(), 2);
    // The SQL failure persists through recovery. Keep the original list.
    server
        .run(&mut chat, &s, "left", "Count crates", None)
        .await?;
    server.steps.drain(&s.meta.id).await;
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
    server.steps.drain(&s.meta.id).await;
    assert!(db.plan_pending(&session, &task)?.is_empty());
    let head = db.plan_read(&session, &task)?.unwrap();
    assert!(head.audited);
    assert_eq!(head.value.request.snapshot.items[0].content, "Count lamps");
    // A stale pending receipt cannot retire an already reconciled head.
    assert!(db
        .retire_plan(&session, &task, &resumed.digest, &pending[1])
        .is_err());
    assert_eq!(db.plan_read(&session, &task)?, Some(head));
    assert_eq!(server.steps.warnings(&s.meta.id).len(), 1);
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
    server.steps.drain(&s.meta.id).await;
    db.fail_board_write("reconcile")?;
    let interrupted = server
        .run(&mut chat, &s, "left", "Count crates", None)
        .await?;
    server.steps.drain(&s.meta.id).await;
    db.fail_board_write("clear")?;
    let (session, task) = server.task(&s.meta.id)?;
    let old = db.plan_read(&session, &task)?.unwrap();
    assert!(!old.audited);
    let (_, run) = parse_writer_turn(&interrupted).unwrap();
    let path = server.memory.authority.file(run, "chat-seal-hash")?;
    let next = server
        .run(&mut chat, &s, "left", "Count gaskets", Some(&path))
        .await?;
    server.steps.drain(&s.meta.id).await;
    assert_eq!(server.task(&s.meta.id)?.1, task);
    assert!(db.plan_pending(&session, &task)?.is_empty());
    assert!(db
        .plan_turn_entries(&session, &task, &chat.digest, &interrupted)?
        .is_empty());
    assert_eq!(
        db.plan_writers(&session, &task)?,
        *std::slice::from_ref(&next)
    );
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
    server.steps.drain(&s.meta.id).await;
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
        server.steps.drain(&s.meta.id).await;
        assert_eq!(
            server.steps.warnings(&s.meta.id),
            BTreeSet::from([StepFailure::Disabled])
        );
    }
    assert_eq!(server.memory.memory()?.session_schema_version()?, 8);
    Ok(())
}

#[tokio::test]
async fn next_web_turn_stores_after_each_interrupted_restart_step() -> Result<()> {
    // The native Task and create receipt survive every boundary. Abort
    // retirement inside its transaction, then separately fail the first
    // and second replacement commits and the final audit.
    for boundary in ["retire", "commit", "second", "audit"] {
        let server = Server::new()?;
        server.memory.enable_planning()?;
        let (s, mut chat) = server.chat()?;
        let db = server.memory.memory()?;
        db.fail_board_write("reconcile")?;
        let first = server
            .run(&mut chat, &s, "left", "Count lamps", None)
            .await?;
        server.steps.drain(&s.meta.id).await;
        db.fail_board_write("clear")?;
        let (session, task) = server.task(&s.meta.id)?;
        let old = db.plan_pending(&session, &task)?;
        assert_eq!(old.len(), 2);
        let (_, run) = parse_writer_turn(&first).unwrap();
        let seal = server.memory.authority.file(run, "chat-seal-hash")?;
        server.steps.detach(&s.meta.id);
        db.fail_board_write(boundary)?;
        let interrupted = server
            .run(&mut chat, &s, "left", "Count crates", Some(&seal))
            .await?;
        server.steps.drain(&s.meta.id).await;
        db.fail_board_write("clear")?;
        assert_eq!(
            server.steps.warnings(&s.meta.id),
            BTreeSet::from([StepFailure::Unavailable]),
            "{boundary}"
        );
        assert_eq!(server.task(&s.meta.id)?.1, task);
        let rows = db.plan_turn_entries(&session, &task, &chat.digest, &interrupted)?;
        match boundary {
            "retire" => assert_eq!(db.plan_pending(&session, &task)?, old),
            "commit" => assert!(db.plan_read(&session, &task)?.is_none()),
            "second" => {
                assert_eq!(rows.len(), 1);
                assert!(rows[0].audited);
            }
            "audit" => {
                assert_eq!(rows.len(), 2);
                assert_eq!(db.plan_pending(&session, &task)?, rows);
            }
            _ => unreachable!(),
        }

        // Discard all in-memory state. A rolled-back retirement must
        // retry against the same unverifiable evidence.
        drop(chat);
        let mut resumed = server
            .memory
            .clone()
            .attach_open_web_chat(&s, ChatAttachMode::Resume)?;
        let next = server
            .run(
                &mut resumed,
                &s,
                "right",
                "Count gaskets",
                (boundary == "retire").then_some(seal.as_path()),
            )
            .await?;
        server.steps.drain(&s.meta.id).await;
        assert_eq!(server.task(&s.meta.id)?.1, task);
        assert!(db.plan_pending(&session, &task)?.is_empty());
        assert!(db
            .plan_turn_entries(&session, &task, &resumed.digest, &first)?
            .is_empty());
        let rows = db.plan_turn_entries(&session, &task, &resumed.digest, &next)?;
        assert_eq!(rows.len(), 2, "{boundary}");
        assert!(rows
            .iter()
            .all(|r| r.audited && r.reference.object != old[0].reference.object));
        assert_eq!(db.plan_read(&session, &task)?.as_ref(), rows.last());
        let declarations = &rows[1].value.request.snapshot.declarations;
        assert!(declarations["Count gaskets"].frozen);
        assert!(!declarations.contains_key("Count lamps"));
        assert_eq!(
            declarations.contains_key("Count crates"),
            matches!(boundary, "second" | "audit")
        );
    }
    Ok(())
}

#[tokio::test]
async fn long_web_chat_keeps_the_crossing_write_and_later_turns() -> Result<()> {
    let server = Server::new()?;
    server.memory.enable_planning()?;
    let (s, mut chat) = server.chat()?;
    let db = server.memory.memory()?;
    let completed = |start: usize, n: usize| {
        json!({"items":(start..start+n).map(|i|
        json!({"content":format!("Lamp {i}"),"status":"completed","check":"count stock"})
    ).collect::<Vec<_>>()})
    };
    for start in (0..256).step_by(32) {
        server
            .run_inputs(&mut chat, &s, "left", &[completed(start, 32)], None, false)
            .await?;
        server.steps.drain(&s.meta.id).await;
        let (session, task) = server.task(&s.meta.id)?;
        let head = db.plan_read(&session, &task)?.unwrap();
        let checks = &head.value.request.snapshot.declarations;
        assert!(head.audited && checks.values().all(|d| d.frozen));
        assert_eq!(checks.len(), start + 32);
    }
    let (session, task) = server.task(&s.meta.id)?;
    let old = db.plan_read(&session, &task)?.unwrap();
    let crossing = completed(256, 1);
    let turn = server
        .run_inputs(
            &mut chat,
            &s,
            "left",
            &[completed(255, 1), crossing.clone(), completed(257, 1)],
            None,
            false,
        )
        .await?;
    server.steps.drain(&s.meta.id).await;
    let rows = db.plan_turn_entries(&session, &task, &chat.digest, &turn)?;
    assert_eq!(rows.len(), 2);
    assert!(rows
        .iter()
        .all(|r| r.audited && r.reference.object != old.reference.object));
    let first = &rows[0].value.request;
    assert_eq!(first.occurrence.ordinal, 1);
    assert_eq!(first.input_json, crossing.to_string());
    assert_eq!(first.snapshot.declarations.len(), 1);
    assert!(first.snapshot.declarations["Lamp 256"].frozen);
    assert_eq!(rows[1].value.request.occurrence.ordinal, 2);
    let later = server
        .run(&mut chat, &s, "left", "Count gaskets", None)
        .await?;
    server.steps.drain(&s.meta.id).await;
    let head = db.plan_read(&session, &task)?.unwrap();
    assert!(head.audited);
    assert_eq!(head.reference.object, rows[0].reference.object);
    assert_eq!(head.value.request.occurrence.turn_id, later);
    let checks = &head.value.request.snapshot.declarations;
    assert_eq!(checks.len(), 3);
    assert!(
        checks["Lamp 256"].frozen && checks["Lamp 257"].frozen && checks["Count gaskets"].frozen
    );
    assert!(server.steps.warnings(&s.meta.id).is_empty());
    Ok(())
}

#[tokio::test]
async fn busy_store_at_web_bind_keeps_both_writes_in_order() -> Result<()> {
    let server = Server::new()?;
    server.memory.enable_planning()?;
    let (s, mut chat) = server.chat()?;
    let inputs = ["Count lamps", "Count crates"]
        .map(|item| json!({"items":[{"content":item,"status":"pending"}]}));
    let turn = server
        .run_inputs(&mut chat, &s, "left", &inputs, None, true)
        .await?;
    server.steps.drain(&s.meta.id).await;
    let (session, task) = server.task(&s.meta.id)?;
    let rows = server
        .memory
        .memory()?
        .plan_turn_entries(&session, &task, &chat.digest, &turn)?;
    assert_eq!(rows.len(), inputs.len());
    for (i, row) in rows.iter().enumerate() {
        assert!(row.audited);
        assert_eq!(row.value.request.occurrence.ordinal, i as u32);
        assert_eq!(row.value.request.input_json, inputs[i].to_string());
    }
    assert!(server.steps.warnings(&s.meta.id).is_empty());
    Ok(())
}

#[tokio::test]
async fn losing_a_running_queue_releases_drain_even_when_the_job_fails() -> Result<()> {
    for result in [Ok(()), Err(StepFailure::Unavailable)] {
        let steps = WebSteps::default();
        let state = steps.queues.clone();
        let mut queue = Queue {
            running: Some(watch::channel(()).0),
            detached: true,
            ..Default::default()
        };
        queue.jobs.push_back(Box::new(move || {
            state.lock().unwrap().sessions.remove("lamps");
            result
        }));
        {
            let mut queues = steps.queues.lock().unwrap();
            queues.sessions.insert("lamps".into(), queue);
            queues.outstanding = 1;
        }
        let drain = steps.drain("lamps");
        WebSteps::work(steps.queues.clone(), "lamps".into());
        timeout(Duration::from_secs(1), drain).await?;
        assert!(!steps.detaching("lamps"));
    }
    Ok(())
}

#[tokio::test]
async fn web_detach_waits_only_for_its_queue_and_prunes_even_late_warnings() -> Result<()> {
    let steps = WebSteps::default();
    let (release, blocked) = mpsc::channel();
    let (started, running) = tokio::sync::oneshot::channel();
    steps.submit("slow", move || {
        let _ = started.send(());
        let _ = blocked.recv_timeout(Duration::from_secs(5));
        Err(StepFailure::Unavailable)
    });
    running.await?;
    steps.submit("slow", || Err(StepFailure::FeedbackOff));
    for _ in 0..2 {
        steps.submit("fast", || Err(StepFailure::FeedbackOff));
    }
    timeout(Duration::from_secs(1), steps.drain("fast")).await?;
    assert_eq!(
        steps.warnings("fast"),
        BTreeSet::from([StepFailure::FeedbackOff])
    );
    steps.detach("slow");
    assert!(steps.detaching("slow"));
    assert!(timeout(Duration::from_millis(50), steps.drain("slow"))
        .await
        .is_err());
    release.send(())?;
    timeout(Duration::from_secs(1), steps.drain("slow")).await?;
    assert!(!steps.queues.lock().unwrap().sessions.contains_key("slow"));
    assert_eq!(
        steps.warnings("fast"),
        BTreeSet::from([StepFailure::FeedbackOff])
    );
    steps.detach("fast");
    assert!(steps.queues.lock().unwrap().sessions.is_empty());
    Ok(())
}

#[tokio::test]
async fn task_steps_detach_prunes_pickup_and_save_warnings_even_after_a_late_job() -> Result<()> {
    let server = Server::new()?;
    let steps = &server.steps;
    let native = server.session(SessionKind::Task)?;
    let id = &native.meta.id;
    let workflows = crate::workflow::WorkflowStore::at(server.home.join("workflows"));
    for running in [false, true] {
        {
            let mut queues = steps.queues.lock().unwrap();
            let queue = queues.sessions.entry(id.clone()).or_default();
            queue.pickup_warnings.insert(StepReadError::StoreBusy);
            WebSteps::warn(queue, StepFailure::PickedUpForgotten);
            if running {
                queue.running = Some(watch::channel(()).0);
                queue.jobs.push_back(Box::new(|| Err(StepFailure::Timeout)));
                queues.outstanding = 1;
            }
        }
        // While attached, a forgotten pickup still stops the next turn before any store read.
        assert!(steps
            .begin_task(
                &native,
                &mut Default::default(),
                Arc::from([]),
                ("lamps", "run", &workflows),
                &server.tool,
                &ToolCtx::default(),
            )
            .await
            .is_none());
        steps.detach(id);
        if running {
            assert!(steps.detaching(id));
            WebSteps::work(steps.queues.clone(), id.clone());
        }
        assert!(!steps.queues.lock().unwrap().sessions.contains_key(id));
    }
    Ok(())
}
