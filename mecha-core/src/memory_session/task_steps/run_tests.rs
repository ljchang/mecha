use super::{tests::fixture, *};
use crate::{
    agent::scripted_board_agent,
    memory::{plan::PlanView, TaskSession},
    message::Block,
    notification::StartedBy,
    planning::{Feedback, Verification},
    session::{
        record_run_messages_and_metadata, Record, RunStats, Session, SessionKind, SessionMeta,
    },
    testdir::TestDir,
    tool::{
        todo::{PlanKey, TodoTool},
        Tool, ToolCtx, ToolOutput,
    },
    workflow::WorkflowStore,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::{fs, sync::Arc};

const ID: &str = "task-lamps";
fn date() -> DateTime<Utc> {
    "2026-12-24T00:00:00Z".parse().unwrap()
}

struct Board {
    home: TestDir,
    memory: SessionMemory,
    workflows: WorkflowStore,
}
impl Board {
    fn new() -> Result<Self> {
        let (home, memory) = fixture()?;
        memory.enable_planning()?;
        let workflows = WorkflowStore::at(home.join("workflows"));
        Ok(Self {
            home,
            memory,
            workflows,
        })
    }
    fn session(&self, id: &str) -> Result<Session> {
        Session::create(
            &self.home.canonicalize()?.join("sessions"),
            SessionMeta {
                id: id.into(),
                created_at: date(),
                model: "lamps".into(),
                provider: "crates".into(),
                title: None,
                workspace: self.memory.execution_workspace()?.into(),
                kind: Some(SessionKind::Task),
            },
        )
    }
    fn task(&self) -> Result<(TaskSession, TaskRef)> {
        let account = &self.memory.request.account;
        let db = self.memory.memory()?;
        Ok((
            db.task_session(account, &steps_key(ID)?, self.memory.access())?,
            steps_task(&self.memory, account, ID)?,
        ))
    }
    fn head(&self) -> Result<PlanView> {
        let (session, task) = self.task()?;
        Ok(self.memory.memory()?.plan_read(&session, &task)?.unwrap())
    }
    async fn run(&self, s: &Session, inputs: Vec<Value>, enabled: bool) -> Result<Run> {
        let guard = self.workflows.start_task(
            ID,
            "Lamps",
            &s.meta.id,
            &s.meta.workspace,
            StartedBy::Owner,
            date(),
        )?;
        let tool = Arc::new(TodoTool::new());
        let uses = inputs
            .into_iter()
            .enumerate()
            .map(|(i, input)| Block::ToolUse {
                name: "todo".into(),
                id: format!("lamp-{i}"),
                input,
            })
            .collect();
        let agent = scripted_board_agent(uses, vec![tool.clone(), Arc::new(Check)]);
        let mut cx = (**agent.context()).clone();
        cx.tools = Arc::new(ToolCtx {
            workspace: s.meta.workspace.clone(),
            step_escalation: Some(Arc::default()),
            ..(*cx.tools).clone()
        });
        let mut convo = Session::read(&s.path)?.convo;
        let before = convo.messages.clone();
        tool.rehydrate(&PlanKey::of(&cx.tools), &before);
        crate::agent::append_user_text(&mut convo.messages, "Count lamps".into());
        let definitions = serde_json::to_vec(&agent.registry().specs())?;
        let writer = if enabled {
            self.memory
                .bind_task_steps(s, ID, guard.run_id(), &tool, &cx.tools)
        } else {
            Ok(None)
        };
        assert_eq!(definitions, serde_json::to_vec(&agent.registry().specs())?);
        assert!(tool.read_only() && tool.effect().is_none());
        assert_eq!(tool.capabilities(), TodoTool::new().capabilities());
        assert!(cx.tools.task_plan.is_none() && cx.controller.is_none());
        // Let a contending run bind while this one still owns its lease.
        tokio::task::yield_now().await;
        let outcome = agent.run_in(&cx, &mut convo, None).await?;
        assert_eq!(outcome.text, "Lamps counted");
        // Freeze only the harness call UUID and clock for byte comparisons.
        // The provider's call IDs, messages, outcomes and feedback stay real.
        if before.is_empty() {
            record_run_messages_and_metadata(
                &mut (),
                &s.meta.id,
                &before,
                &convo,
                |_, record| {
                    let mut record = record.clone();
                    if let Record::Call { call, .. } = &mut record {
                        call.run_id = "lamps".into();
                    }
                    s.append(&record)
                },
                |_, _| Ok(true),
            )?;
        } else {
            s.record_run(&before, &convo)?;
        }
        s.append(&Record::Taint(convo.taint))?;
        let stats = RunStats {
            ended_at: Some(date()),
            duration_secs: Some(1.0),
            ..RunStats::from(&outcome)
        };
        s.append(&Record::Outcome(stats))?;
        let bytes = fs::read(&s.path)?;
        let result =
            writer.and_then(|w| w.map_or(Ok(()), |w| w.finish(&self.workflows)?.join().unwrap()));
        assert_eq!(bytes, fs::read(&s.path)?);
        self.workflows
            .finish_task(ID, guard.run_id(), false, vec![], vec![], date())?;
        Ok(Run {
            turn: writer_turn(&s.meta.id, guard.run_id())?,
            result,
            transcript: bytes,
            answer: outcome.text,
        })
    }
}
struct Run {
    turn: String,
    result: Result<(), StepFailure>,
    transcript: Vec<u8>,
    answer: String,
}

struct Check;
#[async_trait::async_trait]
impl Tool for Check {
    fn name(&self) -> &str {
        "shell"
    }
    fn description(&self) -> &str {
        "Check lamps"
    }
    fn input_schema(&self) -> Value {
        json!({"type":"object"})
    }
    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        assert!(ctx.step_escalation.is_some() && ctx.step_checks.is_some());
        assert_eq!(input["command"], "count lamps");
        Ok(ToolOutput::ok("two lamps"))
    }
}

fn lamps(status: &str) -> Value {
    json!({"items":[{"content":"Count lamps","status":status,"check":"count lamps","expect":"two lamps"}]})
}
fn crates() -> Value {
    json!({"items":[{"content":"Pack crates","status":"pending"}]})
}

#[tokio::test]
async fn fresh_resume_fresh_share_audited_task_and_forget_any_writer() -> Result<()> {
    let b = Board::new()?;
    let first = b.session("lamps")?;
    let second = b.session("crates")?;
    let a = b
        .run(&first, vec![lamps("in_progress"), lamps("completed")], true)
        .await?;
    a.result?;
    let (session, task) = b.task()?;
    let db = b.memory.memory()?;
    let rows = db.plan_turn_entries(&session, &task, &attachment_digest(ID, "lamps"), &a.turn)?;
    assert_eq!(rows.len(), 2);
    assert!(rows
        .iter()
        .all(|row| row.audited && board_request(&row.value.request)));
    let r = &rows[1].value.request;
    assert_eq!(r.provider_call_id, "lamp-1");
    assert_eq!(r.input_json, lamps("completed").to_string());
    assert!(r.result_text.contains("Count lamps"));
    let feedback: Feedback = serde_json::from_str(r.feedback.text())?;
    assert_eq!(feedback.steps[0].verification, Verification::Passed);
    assert!(crate::planning::durable_feedback(r.feedback.text(), "lamp-1").is_err());
    crate::tool::todo::memory::check_board_restore(r)?;
    {
        let chat_session = Session::create(
            first.path.parent().unwrap(),
            SessionMeta {
                id: steps_key(ID)?,
                kind: Some(SessionKind::Chat),
                ..first.meta.clone()
            },
        )?;
        let chat = b.memory.clone().attach_task_chat(
            &chat_session,
            Some(TaskDraft {
                title: "Crates".into(),
                intent: "Pack crates".into(),
            }),
            &["goal_context".into(), "todo".into()],
        )?;
        let restored =
            crate::memory_session::chat::task_plan::tests::restore_board(&chat, task.clone())?;
        let items = restored.items_in(&PlanKey::of(&ToolCtx::default()));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].check.as_deref(), Some("count lamps"));
        assert_eq!(items[0].status, crate::tool::todo::Status::Completed);
    }
    let resumed = b.run(&first, vec![crates()], true).await?;
    resumed.result?;
    let fresh = b.run(&second, vec![crates()], true).await?;
    fresh.result?;
    let head = b.head()?;
    let snapshot = &head.value.request.snapshot;
    assert!(head.audited && snapshot.declarations["Count lamps"].frozen);
    assert_eq!(snapshot.declarations["Count lamps"].check, "count lamps");
    assert_eq!(snapshot.items.len(), 1);
    assert_eq!(snapshot.items[0].content, "Pack crates");
    assert_eq!(head.value.task, task);
    let cache = b.workflows.get(ID)?.memory_steps.unwrap();
    assert_eq!(cache.revision, task.reference.revision);
    assert_eq!(cache.object, task.reference.object);
    assert_eq!(cache.generation, 1);
    assert!(db.plan_pending(&session, &task)?.is_empty());
    assert_eq!(
        db.plan_writers(&session, &task)?,
        [a.turn, resumed.turn, fresh.turn]
    );
    b.memory.forget_session("lamp")?;
    db.task_read(&session, &task)?;
    b.memory.forget_session("lamps")?;
    assert!(db.task_read(&session, &task).is_err());
    assert!(db.plan_read(&session, &task).is_err());
    Ok(())
}

#[tokio::test]
async fn a_store_failure_never_changes_the_ordinary_run() -> Result<()> {
    for boundary in ["bind", "commit", "reconcile"] {
        let b = Board::new()?;
        let native = b.session("lamps")?;
        let control =
            Session::create(&b.home.canonicalize()?.join("control"), native.meta.clone())?;
        let off = b.run(&control, vec![crates()], false).await?;
        b.memory.memory()?.fail_board_write(boundary)?;
        let on = b.run(&native, vec![crates()], true).await?;
        assert_eq!(on.result, Err(StepFailure::Unavailable), "{boundary}");
        assert_eq!(on.answer, off.answer);
        assert_eq!(on.transcript, off.transcript, "{boundary}");
        b.memory.memory()?.fail_board_write("clear")?;
        let (session, task) = b.task()?;
        assert_eq!(
            b.memory.memory()?.plan_pending(&session, &task)?.len(),
            usize::from(boundary == "reconcile")
        );
    }
    Ok(())
}

#[tokio::test]
async fn recover_only_the_original_writers_transcript_on_next_bind() -> Result<()> {
    for corrupt in [false, true] {
        let b = Board::new()?;
        let db = b.memory.memory()?;
        db.fail_board_write("reconcile")?;
        let old = b.session("crates")?;
        let a = b.run(&old, vec![crates()], true).await?;
        assert_eq!(a.result, Err(StepFailure::Unavailable));
        db.fail_board_write("clear")?;
        let (session, task) = b.task()?;
        assert_eq!(db.plan_pending(&session, &task)?.len(), 1);
        if corrupt {
            fs::write(
                &old.path,
                fs::read_to_string(&old.path)?.replace("Pack crates", "Pack lamps!"),
            )?;
        }
        old.append(&Record::Taint(Default::default()))?;
        let next = b.run(&b.session("lamps")?, vec![crates()], true).await?;
        if corrupt {
            assert_eq!(next.result, Err(StepFailure::Unverified));
            assert_eq!(db.plan_writers(&session, &task)?, [a.turn]);
        } else {
            next.result?;
            assert!(db.plan_pending(&session, &task)?.is_empty());
            assert_eq!(db.plan_writers(&session, &task)?, [a.turn, next.turn]);
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_second_live_writer_only_loses_its_mirror() -> Result<()> {
    let b = Board::new()?;
    // Two hosts with independent workflow locks targeting the same store.
    let other = Board {
        home: TestDir::new("crates"),
        memory: b.memory.clone(),
        workflows: WorkflowStore::at(b.home.join("other-workflows")),
    };
    let lamps = b.session("lamps")?;
    let crates_session = other.session("crates")?;
    let (first, second) = tokio::join!(
        biased;
        b.run(&lamps, vec![crates()], true),
        other.run(&crates_session, vec![crates()], true)
    );
    let first = first?;
    first.result?;
    assert_eq!(second?.result, Err(StepFailure::Busy));
    let head = b.head()?;
    assert!(head.audited);
    assert_eq!(head.value.request.occurrence.turn_id, first.turn);
    Ok(())
}

#[test]
fn binding_before_planning_is_a_silent_no_op() -> Result<()> {
    let (home, memory) = fixture()?;
    let b = Board {
        workflows: WorkflowStore::at(home.join("workflows")),
        home,
        memory,
    };
    let tool = TodoTool::new();
    let ctx = ToolCtx::default();
    let native = b.session("lamps")?;
    let mut db = b.memory.memory()?;
    for version in [8, 9] {
        if version == 9 {
            db.enable_session_tasks()?;
        }
        assert!(b
            .memory
            .bind_task_steps(&native, ID, "first", &tool, &ctx)?
            .is_none());
        assert!(tool.step_sink.get(&PlanKey::of(&ctx)).is_none());
        assert_eq!(db.session_schema_version()?, version);
    }
    Ok(())
}

#[tokio::test]
async fn bounds_end_only_the_mirror_and_audit_the_prefix() -> Result<()> {
    for large in [
        json!({"items":[{"content":"L".repeat(513),"status":"pending"}]}),
        json!({"items":(0..33).map(|i|json!({"content":format!("Lamp {i}"),"status":"pending"})).collect::<Vec<_>>()}),
    ] {
        let b = Board::new()?;
        let run = b
            .run(
                &b.session("lamps")?,
                vec![crates(), large, lamps("pending")],
                true,
            )
            .await?;
        assert_eq!(run.result, Err(StepFailure::Oversize));
        let head = b.head()?;
        assert!(head.audited);
        assert_eq!(head.value.request.provider_call_id, "lamp-0");
        assert_eq!(head.value.request.snapshot.items[0].content, "Pack crates");
    }
    Ok(())
}
