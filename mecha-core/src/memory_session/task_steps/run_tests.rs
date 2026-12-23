use super::{tests::fixture, *};
use crate::{
    agent::scripted_board_agent,
    memory::{plan::PlanView, TaskSession},
    message::{Block, Message},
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
use rusqlite::TransactionBehavior;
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Ordinary,
    ChecksOff,
    BypassGuard,
    Pickup,
    PickupShell,
    PickupFailed,
    ClearDuringCheck,
    Reverse,
    Contended,
    BusyAtBind,
    ExclusiveAtBind,
    ReaderAtBind,
    Interrupt(&'static str),
    Compact,
    MissingTail,
    ChangePrefix,
    InvalidCall,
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
        let link = self.workflows.get(ID)?.memory_steps;
        let generation = link.as_ref().map_or(1, |l| l.generation);
        steps_task(
            &self.memory,
            &mut self.memory.memory()?,
            &steps_key(ID, generation)?,
            link.as_ref(),
        )
    }
    fn head(&self) -> Result<PlanView> {
        let (session, task) = self.task()?;
        Ok(self.memory.memory()?.plan_read(&session, &task)?.unwrap())
    }
    fn rows(&self, s: &Session, run: &Run) -> Result<Vec<PlanView>> {
        let (session, task) = self.task()?;
        self.memory.memory()?.plan_turn_entries(
            &session,
            &task,
            &attachment_digest(ID, &s.meta.id),
            &run.turn,
        )
    }
    async fn run(&self, s: &Session, inputs: Vec<Value>, enabled: bool) -> Result<Run> {
        self.run_scenario(s, inputs, enabled, Scenario::Ordinary)
            .await
    }
    async fn run_scenario(
        &self,
        s: &Session,
        inputs: Vec<Value>,
        enabled: bool,
        scenario: Scenario,
    ) -> Result<Run> {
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
                id: if scenario == Scenario::InvalidCall {
                    " lamp".into()
                } else {
                    format!("lamp-{i}")
                },
                input,
            })
            .collect();
        let registered: Arc<dyn Tool> = if scenario == Scenario::Reverse {
            Arc::new(DelayFirst(tool.clone()))
        } else {
            tool.clone()
        };
        let compact = matches!(scenario, Scenario::Compact | Scenario::MissingTail);
        let pickup = matches!(
            scenario,
            Scenario::Pickup
                | Scenario::PickupShell
                | Scenario::PickupFailed
                | Scenario::ClearDuringCheck
        );
        let agent = scripted_board_agent(
            uses,
            vec![
                registered,
                if scenario == Scenario::PickupShell {
                    Arc::new(crate::tool::builtin::Shell::new(Arc::new(
                        crate::sandbox::Sandbox::new(Default::default()),
                    )))
                } else {
                    Arc::new(Check {
                        scenario,
                        tracker: pickup.then(|| tool.clone()),
                    })
                },
            ],
            compact,
            !matches!(scenario, Scenario::ChecksOff | Scenario::BypassGuard),
        );
        let mut cx = (**agent.context()).clone();
        cx.tools = Arc::new(ToolCtx {
            workspace: s.meta.workspace.clone(),
            step_escalation: Some(Arc::default()),
            ..(*cx.tools).clone()
        });
        let mut convo = Session::read(&s.path)?.convo;
        let before = convo.messages.clone();
        // Isolate the observer unless the scenario also exercises pickup.
        assert!(tool.items_in(&PlanKey::of(&cx.tools)).is_empty());
        crate::agent::append_user_text(&mut convo.messages, "Count lamps".into());
        let definitions = serde_json::to_vec(&agent.registry().specs())?;
        let behavior = match scenario {
            Scenario::ReaderAtBind => Some(TransactionBehavior::Deferred),
            Scenario::BusyAtBind => Some(TransactionBehavior::Immediate),
            Scenario::ExclusiveAtBind => Some(TransactionBehavior::Exclusive),
            _ => None,
        };
        let mut other;
        let lock = if let Some(behavior) = behavior {
            other = self.memory.memory()?;
            let tx = other.board_transaction(behavior)?;
            // A deferred transaction takes its SHARED lock on the first read.
            tx.query_row("SELECT count(*) FROM task_operation", [], |_| Ok(()))?;
            Some(tx)
        } else {
            None
        };
        let start = std::time::Instant::now();
        let writer = if enabled {
            self.memory
                .bind_task_steps(s, ID, guard.run_id(), &tool, &cx.tools, &self.workflows)
        } else {
            Ok(None)
        };
        if lock.is_some() {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(2),
                "bind waited on SQLite"
            );
        }
        if scenario == Scenario::BypassGuard {
            let sink = tool.step_sink.get(&PlanKey::of(&cx.tools)).unwrap();
            assert!(sink
                .inherited
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .contains_key("Count lamps"));
        }
        if pickup {
            writer
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .pick_up(s, &mut convo, &tool);
            assert!(!tool.items_in(&PlanKey::of(&cx.tools)).is_empty());
        }
        drop(lock);
        assert_eq!(definitions, serde_json::to_vec(&agent.registry().specs())?);
        assert!(tool.read_only() && tool.effect().is_none());
        assert_eq!(tool.capabilities(), TodoTool::new().capabilities());
        assert!(cx.tools.task_plan.is_none() && cx.controller.is_none());
        // Let a contending run bind while this one still owns its lease.
        tokio::task::yield_now().await;
        let outcome = agent.run_in(&cx, &mut convo, None).await?;
        assert_eq!(outcome.text, "Lamps counted");
        if scenario == Scenario::ClearDuringCheck {
            assert!(tool.items_in(&PlanKey::of(&cx.tools)).is_empty());
        }
        if scenario == Scenario::PickupFailed {
            assert_eq!(
                json!(tool.items_in(&PlanKey::of(&cx.tools))),
                lamps("pending")["items"]
            );
            assert!(TodoTool::from_transcript(&convo.messages).is_none());
            assert!(convo
                .messages
                .iter()
                .flat_map(|m| &m.content)
                .any(|block| matches!(block,
                Block::ToolResult {tool_use_id, content, is_error: true}
                if tool_use_id == "lamp-0" && content.contains("Leave it open."))));
        }
        if compact {
            assert_eq!(outcome.compactions, 1);
            if scenario == Scenario::MissingTail {
                // Simulate a rewrite that lost the second batch. Its sink
                // snapshot and execution metadata alone cannot prove it.
                let second = convo
                    .messages
                    .iter()
                    .position(|m| m.tool_uses().iter().any(|u| u.0 == "lamp-1"))
                    .unwrap();
                convo.messages.truncate(second);
            }
        }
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
        if scenario == Scenario::ChangePrefix {
            use std::io::Write;
            fs::OpenOptions::new()
                .write(true)
                .open(&s.path)?
                .write_all(b" ")?;
        }
        let bytes = fs::read(&s.path)?;
        let mut restart = None;
        let turn = writer_turn(&s.meta.id, guard.run_id())?;
        let result = if scenario == Scenario::Contended {
            use std::time::{Duration, Instant};
            let pin = audit::checkpoint(&self.memory, &turn)?;
            let mut other = self.memory.memory()?;
            let lock = other.board_transaction(TransactionBehavior::Immediate)?;
            let worker = writer?.unwrap().finish()?;
            // BEGIN IMMEDIATE permits the worker's reads. Wait for it to
            // pin the transcript before timing the collision at plan_commit.
            let deadline = Instant::now() + Duration::from_secs(3);
            while !pin.exists() && !worker.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            std::thread::sleep(Duration::from_millis(50));
            assert!(pin.exists() && !worker.is_finished());
            lock.commit()?;
            worker.join().unwrap().result
        } else {
            writer.and_then(|w| {
                let Some(mut w) = w else { return Ok(0) };
                if let Scenario::Interrupt(step) = scenario {
                    w.interrupt_retirement(step);
                }
                let report = w.finish()?.join().unwrap();
                restart = report.restart;
                report.result
            })
        };
        assert_eq!(bytes, fs::read(&s.path)?);
        self.workflows
            .finish_task(ID, guard.run_id(), false, vec![], vec![], date())?;
        Ok(Run {
            turn,
            result,
            restart,
            transcript: bytes,
            answer: outcome.text,
        })
    }
}
struct Run {
    turn: String,
    result: Result<usize, StepFailure>,
    restart: Option<StepRestart>,
    transcript: Vec<u8>,
    answer: String,
}

// Make the second call take the ordinary tracker lock first. The
// transcript still has the provider's authored order.
struct DelayFirst(Arc<TodoTool>);
#[async_trait::async_trait]
impl Tool for DelayFirst {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn description(&self) -> &str {
        self.0.description()
    }
    fn input_schema(&self) -> Value {
        self.0.input_schema()
    }
    fn read_only(&self) -> bool {
        self.0.read_only()
    }
    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        if ctx.call_id.as_deref() == Some("lamp-0") {
            tokio::task::yield_now().await;
        }
        self.0.call(input, ctx).await
    }
}

struct Check {
    scenario: Scenario,
    tracker: Option<Arc<TodoTool>>,
}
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
        if let Some(tool) = &self.tracker {
            assert_eq!(
                json!(tool.items_in(&PlanKey::of(ctx))),
                lamps("pending")["items"]
            );
            if self.scenario == Scenario::ClearDuringCheck {
                tool.forget_in(&PlanKey::of(ctx));
            }
        }
        if self.scenario == Scenario::PickupFailed {
            return Ok(ToolOutput::err("no lamps"));
        }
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
                id: steps_key(ID, 1)?,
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
async fn pickup_restores_frozen_checks_in_the_tracker_and_audits_the_next_write() -> Result<()> {
    for different in [false, true] {
        let b = Board::new()?;
        let first = b.session("first")?;
        b.run(&first, vec![lamps("in_progress"), lamps("completed")], true)
            .await?
            .result?;
        let prior = b.head()?;
        let frozen = &prior.value.request.snapshot.declarations["Count lamps"];
        assert!(frozen.frozen);
        let mut input = json!({"items":[{"content":"Count lamps","status":"pending"}]});
        if different {
            input["items"][0]["check"] = json!("weigh lamps");
        }
        let second = b.session("second")?;
        let control =
            Session::create(&b.home.canonicalize()?.join("control"), second.meta.clone())?;
        let off = b.run(&control, vec![input.clone()], false).await?;
        let observer = b.run(&second, vec![input.clone()], true).await?;
        assert_eq!(observer.result?, 1);
        assert_eq!(observer.transcript, off.transcript);
        assert_eq!(
            &b.head()?.value.request.snapshot.declarations["Count lamps"],
            frozen
        );
        let on = b
            .run_scenario(
                &b.session("third")?,
                vec![input.clone()],
                true,
                Scenario::Pickup,
            )
            .await?;
        assert_eq!(on.result?, 0);
        assert_ne!(on.transcript, off.transcript);
        assert_eq!(on.answer, off.answer);
        let head = b.head()?;
        assert!(head.audited);
        assert_eq!(head.value.task, prior.value.task);
        let request = &head.value.request;
        assert_eq!(request.occurrence.turn_id, on.turn);
        assert!(request.result_text.contains("count lamps"));
        assert_eq!(request.input_json, input.to_string());
        assert_eq!(&request.snapshot.declarations["Count lamps"], frozen);
        assert_eq!(
            request.snapshot.items[0].check.as_ref(),
            Some(&frozen.check)
        );
        // Re-listing a pending step carries no historical verification.
        // Even the stricter chat feedback reader must accept this row.
        crate::tool::todo::memory::validate_durable_request(request)?;
    }
    Ok(())
}

#[tokio::test]
async fn a_short_lock_at_bind_preserves_the_whole_list_and_the_run() -> Result<()> {
    for scenario in [
        Scenario::ReaderAtBind,
        Scenario::BusyAtBind,
        Scenario::ExclusiveAtBind,
    ] {
        let b = Board::new()?;
        let s = b.session("lamps")?;
        let control = Session::create(&b.home.canonicalize()?.join("control"), s.meta.clone())?;
        // Completing a checked item generates a fresh harness call UUID.
        // Keep both writes open so we can compare the whole transcript.
        let inputs = vec![lamps("in_progress"), crates()];
        let off = b.run(&control, inputs.clone(), false).await?;
        let on = b.run_scenario(&s, inputs.clone(), true, scenario).await?;
        assert_eq!(on.answer, off.answer);
        assert_eq!(on.transcript, off.transcript);
        on.result?;
        let rows = b.rows(&s, &on)?;
        assert_eq!(rows.len(), inputs.len());
        for (i, row) in rows.iter().enumerate() {
            assert!(row.audited);
            assert_eq!(row.value.request.occurrence.ordinal, i as u32);
            assert_eq!(row.value.request.input_json, inputs[i].to_string());
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_lock_through_flush_reports_a_busy_store_without_changing_the_run() -> Result<()> {
    let b = Board::new()?;
    let s = b.session("lamps")?;
    let control = Session::create(&b.home.canonicalize()?.join("control"), s.meta.clone())?;
    let off = b.run(&control, vec![crates()], false).await?;
    let mut other = b.memory.memory()?;
    let lock = other.board_transaction(TransactionBehavior::Immediate)?;
    let on = b.run(&s, vec![crates()], true).await?;
    lock.commit()?;
    assert_eq!(on.answer, off.answer);
    assert_eq!(on.transcript, off.transcript);
    assert_eq!(on.result.unwrap_err().to_string(), "the store was busy");
    assert!(b.workflows.get(ID)?.memory_steps.is_none());
    Ok(())
}

#[tokio::test]
async fn a_short_write_lock_during_flush_preserves_the_whole_list() -> Result<()> {
    let b = Board::new()?;
    let s = b.session("contended")?;
    let inputs = vec![lamps("in_progress"), lamps("completed")];
    let run = b
        .run_scenario(&s, inputs.clone(), true, Scenario::Contended)
        .await?;
    run.result?;
    let rows = b.rows(&s, &run)?;
    assert_eq!(rows.len(), inputs.len());
    for (row, input) in rows.iter().zip(inputs) {
        assert!(row.audited);
        assert_eq!(row.value.request.input_json, input.to_string());
    }
    Ok(())
}

#[tokio::test]
async fn compaction_audits_only_this_runs_writes_once_and_requires_the_rewritten_tail() -> Result<()>
{
    for scenario in [Scenario::Compact, Scenario::MissingTail] {
        let b = Board::new()?;
        let s = b.session("compact")?;
        // Leave enough history to summarise, then a prior todo with a
        // reused provider id that survives in the six-message tail.
        s.append_messages(&[
            Message::user("Open the store"),
            Message::assistant(vec![Block::text("Open")]),
            Message::user("Check the shelves"),
            Message::assistant(vec![Block::text("Checked")]),
        ])?;
        let prior = b.run(&s, vec![crates()], false).await?;
        let inputs = vec![lamps("in_progress"), lamps("completed")];
        let run = b.run_scenario(&s, inputs.clone(), true, scenario).await?;
        let records =
            crate::memory_session::recording::records(&run.transcript[prior.transcript.len()..])?;
        let rewrites: Vec<_> = records
            .iter()
            .filter_map(|r| match r {
                Record::Rewrite { messages } => Some(messages),
                _ => None,
            })
            .collect();
        assert_eq!(rewrites.len(), 1);
        let retained: Vec<_> = rewrites[0]
            .iter()
            .flat_map(Message::tool_uses)
            .filter(|u| u.1 == "todo")
            .map(|u| u.2.clone())
            .collect();
        let expected = if scenario == Scenario::Compact {
            run.result?;
            &inputs[..]
        } else {
            assert_eq!(run.result, Err(StepFailure::Unverified));
            &inputs[..1]
        };
        assert_eq!(retained[0], crates());
        assert_eq!(&retained[1..], expected);
        let rows = b.rows(&s, &run)?;
        assert_eq!(rows.len(), expected.len());
        for (i, (row, input)) in rows.iter().zip(expected).enumerate() {
            assert!(row.audited);
            let request = &row.value.request;
            assert_eq!(request.occurrence.ordinal, i as u32);
            assert_eq!(request.provider_call_id, format!("lamp-{i}"));
            assert_eq!(request.input_json, input.to_string());
        }
    }
    Ok(())
}

#[tokio::test]
async fn extending_a_parked_user_turn_preserves_the_following_write() -> Result<()> {
    let b = Board::new()?;
    let s = b.session("extend")?;
    s.append_messages(&[Message::user("Which lamps?")])?;
    let run = b.run(&s, vec![lamps("pending")], true).await?;
    run.result?;
    let records = crate::memory_session::recording::records(&run.transcript)?;
    assert!(records
        .iter()
        .any(|r| matches!(r, Record::Extend { index: 0, .. })));
    let rows = b.rows(&s, &run)?;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].audited);
    assert_eq!(
        rows[0].value.request.input_json,
        lamps("pending").to_string()
    );
    Ok(())
}

#[tokio::test]
async fn reversed_batch_never_commits_a_snapshot_to_the_wrong_call() -> Result<()> {
    let b = Board::new()?;
    let run = b
        .run_scenario(
            &b.session("reverse")?,
            vec![lamps("pending"), crates()],
            true,
            Scenario::Reverse,
        )
        .await?;
    assert_eq!(run.result, Err(StepFailure::Order));
    let (session, task) = b.task()?;
    let db = b.memory.memory()?;
    assert!(db.plan_read(&session, &task)?.is_none());
    assert!(db.plan_writers(&session, &task)?.is_empty());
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
async fn recover_only_the_original_writers_transcript_on_next_flush() -> Result<()> {
    for damage in [
        "none",
        "moved",
        "pruned",
        "truncated",
        "changed",
        "oversized",
    ] {
        let b = Board::new()?;
        let db = b.memory.memory()?;
        db.fail_board_write("reconcile")?;
        let old = b.session("crates")?;
        let a = b.run(&old, vec![crates()], true).await?;
        assert_eq!(a.result, Err(StepFailure::Unavailable));
        let (session, task) = b.task()?;
        assert_eq!(db.plan_pending(&session, &task)?.len(), 1);
        // A store failure on recovery must never retire valid evidence.
        if damage == "none" {
            let retry = b.run(&b.session("busy")?, vec![crates()], true).await?;
            assert_eq!(retry.result, Err(StepFailure::Unavailable));
            assert_eq!(db.plan_pending(&session, &task)?.len(), 1);
        }
        db.fail_board_write("clear")?;
        match damage {
            "none" => old.append(&Record::Taint(Default::default()))?,
            "oversized" => {
                // A longer append after a valid pin is harmless. Simulate
                // an older writer whose pinned range exceeds today's cap.
                let pin = audit::checkpoint(&b.memory, &a.turn)?;
                let mut source: Value = serde_json::from_slice(&fs::read(&pin)?)?;
                source["end"] = json!(authority::SOURCE_MAX + 1);
                fs::write(pin, serde_json::to_vec(&source)?)?;
            }
            "moved" => fs::rename(&old.path, b.home.join("archive"))?,
            "pruned" => fs::remove_file(&old.path)?,
            "truncated" => fs::write(&old.path, b"")?,
            "changed" => fs::write(
                &old.path,
                fs::read_to_string(&old.path)?.replace("Pack crates", "Pack lamps!"),
            )?,
            _ => unreachable!(),
        }
        let next = b.run(&b.session("lamps")?, vec![crates()], true).await?;
        next.result?;
        if damage == "none" {
            assert_eq!(next.restart, None);
            assert!(db.plan_pending(&session, &task)?.is_empty());
            assert_eq!(db.plan_writers(&session, &task)?, [a.turn, next.turn]);
            continue;
        }
        assert_eq!(next.restart, Some(StepRestart::Unverified));
        assert!(db.task_read(&session, &task).is_err());
        assert!(db.plan_read(&session, &task).is_err());
        let link = b.workflows.get(ID)?.memory_steps.unwrap();
        assert_eq!(link.generation, 2);
        let (current, replacement) = b.task()?;
        assert_ne!(replacement.reference.object, task.reference.object);
        assert_eq!(link.object, replacement.reference.object);
        assert_eq!(link.revision, replacement.reference.revision);
        let head = db.plan_read(&current, &replacement)?.unwrap();
        assert!(head.audited);
        assert_eq!(head.value.request.occurrence.turn_id, next.turn);
        let third = b
            .run(&b.session("third")?, vec![lamps("pending")], true)
            .await?;
        third.result?;
        assert_eq!(third.restart, None);
        assert_eq!(b.workflows.get(ID)?.memory_steps, Some(link));
        assert_eq!(
            db.plan_writers(&current, &replacement)?,
            [next.turn, third.turn]
        );
        assert!(db.plan_pending(&current, &replacement)?.is_empty());
        // A new workflow cannot guess which later generation was current.
        fs::remove_file(b.home.join("workflows").join(format!("{ID}.json")))?;
        let before = db.snapshot()?.sequence;
        let lost = b.run(&b.session("lost")?, vec![crates()], true).await?;
        assert_eq!(lost.result, Err(StepFailure::Generation));
        assert_eq!(before, db.snapshot()?.sequence);
        b.memory.forget_session("crates")?;
        db.task_read(&current, &replacement)?;
        b.memory.forget_session("lamps")?;
        assert!(db.task_read(&current, &replacement).is_err());
    }
    Ok(())
}

#[test]
fn only_sqlite_contention_defers_a_store_error() {
    use rusqlite::ffi;
    for (code, expected) in [
        (ffi::SQLITE_BUSY, StepFailure::StoreBusy),
        (ffi::SQLITE_LOCKED, StepFailure::StoreBusy),
        (ffi::SQLITE_CANTOPEN, StepFailure::Unavailable),
        (ffi::SQLITE_NOTADB, StepFailure::Unavailable),
        (ffi::SQLITE_IOERR, StepFailure::Unavailable),
    ] {
        let error = rusqlite::Error::SqliteFailure(ffi::Error::new(code), None);
        let error = anyhow::Error::new(error).context("checking the schema");
        assert_eq!(store_busy(&error), expected == StepFailure::StoreBusy);
        assert_eq!(StepFailure::from(error), expected);
    }
    assert!(!store_busy(&anyhow::anyhow!("database is locked")));
}

#[test]
fn unavailable_store_fails_at_bind_or_on_the_deferred_retry_even_without_writes() -> Result<()> {
    let b = Board::new()?;
    let native = b.session("lamps")?;
    let guard = b.workflows.start_task(
        ID,
        "Lamps",
        &native.meta.id,
        &native.meta.workspace,
        StartedBy::Owner,
        date(),
    )?;
    let tool = TodoTool::new();
    let ctx = ToolCtx::default();
    let bind = || {
        b.memory
            .bind_task_steps(&native, ID, guard.run_id(), &tool, &ctx, &b.workflows)
    };

    // Force the schema probe to defer, then fail the actual create on
    // the worker. Even an empty sink must report the failed bind.
    let mut other = b.memory.memory()?;
    other.fail_board_write("bind")?;
    let lock = other.board_transaction(TransactionBehavior::Exclusive)?;
    let steps = bind()?.expect("a busy store keeps the sink");
    lock.commit()?;
    let report = steps.finish()?.join().unwrap();
    assert_eq!(report.result, Err(StepFailure::Unavailable));
    assert!(matches!(bind(), Err(StepFailure::Unavailable)));
    drop(other);

    // A missing, empty or unreadable database is never a reason to retry.
    let db = &b.memory.request.db;
    fs::remove_file(db)?;
    assert!(matches!(bind(), Err(StepFailure::Unavailable)));
    for bytes in [b"".as_slice(), b"not an encrypted store"] {
        fs::write(db, bytes)?;
        assert!(matches!(bind(), Err(StepFailure::Unavailable)));
    }
    Ok(())
}

#[test]
fn oversized_transcript_and_changed_workflow_have_distinct_reasons() -> Result<()> {
    let b = Board::new()?;
    let native = b.session("lamps")?;
    let guard = b.workflows.start_task(
        ID,
        "Lamps",
        "lamps",
        &native.meta.workspace,
        StartedBy::Owner,
        date(),
    )?;
    let tool = TodoTool::new();
    let ctx = ToolCtx::default();
    let bind = |run: &str| {
        b.memory
            .bind_task_steps(&native, ID, run, &tool, &ctx, &b.workflows)
    };
    assert!(matches!(bind("changed"), Err(StepFailure::Workflow)));
    fs::OpenOptions::new()
        .write(true)
        .open(&native.path)?
        .set_len(authority::SOURCE_MAX as u64 + 1)?;
    assert!(matches!(
        bind(guard.run_id()),
        Err(StepFailure::TranscriptSize)
    ));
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
            .bind_task_steps(&native, ID, "first", &tool, &ctx, &b.workflows)?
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

#[tokio::test]
async fn the_next_run_writes_after_each_interrupted_retirement_step() -> Result<()> {
    for step in ["forget", "create", "publish"] {
        let b = Board::new()?;
        let db = b.memory.memory()?;
        let old = b.session("old")?;
        db.fail_board_write("reconcile")?;
        let first = b.run(&old, vec![crates()], true).await?;
        assert_eq!(first.result, Err(StepFailure::Unavailable));
        db.fail_board_write("clear")?;
        let (session, task) = b.task()?;
        fs::remove_file(&old.path)?;
        // Simulate the first commit losing its cache update too.
        b.workflows.update(ID, |w| {
            w.memory_steps = None;
            Ok(())
        })?;
        let failed = b
            .run_scenario(
                &b.session("interrupted")?,
                vec![crates()],
                true,
                Scenario::Interrupt(step),
            )
            .await?;
        assert_eq!(failed.result, Err(StepFailure::Unavailable), "{step}");
        assert!(db.task_read(&session, &task).is_err());
        assert_eq!(
            b.workflows.get(ID)?.memory_steps.unwrap().generation,
            if step == "publish" { 2 } else { 1 }
        );
        let next = b
            .run(&b.session("next")?, vec![lamps("pending")], true)
            .await?;
        next.result?;
        assert_eq!(
            next.restart,
            (step != "publish").then_some(StepRestart::Forgotten)
        );
        let link = b.workflows.get(ID)?.memory_steps.unwrap();
        assert_eq!(link.generation, 2);
        let head = b.head()?;
        assert!(head.audited);
        assert_eq!(head.value.request.occurrence.turn_id, next.turn);
        assert_eq!(head.value.task.reference.object, link.object);
        assert_ne!(link.object, task.reference.object);
    }
    Ok(())
}

#[tokio::test]
async fn only_a_forgotten_create_with_a_workflow_link_can_advance() -> Result<()> {
    let b = Board::new()?;
    b.run(&b.session("first")?, vec![crates()], true)
        .await?
        .result?;
    let original = b.workflows.get(ID)?.memory_steps.unwrap();
    b.workflows.update(ID, |w| {
        w.memory_steps.as_mut().unwrap().object = "wrong".into();
        Ok(())
    })?;
    let db = b.memory.memory()?;
    let before = db.snapshot()?.sequence;
    let bad = b.run(&b.session("bad")?, vec![crates()], true).await?;
    assert_eq!(bad.result, Err(StepFailure::Generation));
    assert_eq!(before, db.snapshot()?.sequence);
    b.workflows.update(ID, |w| {
        w.memory_steps = Some(original);
        Ok(())
    })?;
    b.memory.forget_session("first")?;
    let next = b.run(&b.session("second")?, vec![crates()], true).await?;
    next.result?;
    assert_eq!(next.restart, Some(StepRestart::Forgotten));
    assert_eq!(b.workflows.get(ID)?.memory_steps.unwrap().generation, 2);
    assert!(b.head()?.audited);
    Ok(())
}

#[tokio::test]
async fn history_limits_restart_with_the_crossing_write_and_keep_storing() -> Result<()> {
    for (width, count) in [(0, 256), (375, 60)] {
        let b = Board::new()?;
        let list = |start: usize, n: usize| {
            json!({"items":(start..start+n).map(|i| json!({
                "content":format!("Lamp {i} {}", "x".repeat(width)),
                "status":"pending", "check":"count lamps"
            })).collect::<Vec<_>>()})
        };
        // Small names reach 256 declarations. Longer ones hit the byte
        // bound first, even with a dozen items or fewer in any live list.
        let batch = if width == 0 { 32 } else { 12 };
        for start in (0..count).step_by(batch) {
            let run = b
                .run(
                    &b.session(&format!("run{start}"))?,
                    vec![list(start, batch)],
                    true,
                )
                .await?;
            run.result?;
            assert_eq!(run.restart, None);
        }
        let old = b.head()?;
        assert_eq!(old.value.request.snapshot.declarations.len(), count);
        let s = b.session("crossing")?;
        let crossing = list(count, batch);
        let run = b
            .run(&s, vec![crates(), crossing.clone(), lamps("pending")], true)
            .await?;
        run.result?;
        assert_eq!(run.restart, Some(StepRestart::HistoryLimit));
        assert_eq!(b.workflows.get(ID)?.memory_steps.unwrap().generation, 2);
        let rows = b.rows(&s, &run)?;
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.audited));
        assert_eq!(rows[0].value.request.occurrence.ordinal, 1);
        assert_eq!(rows[0].value.request.input_json, crossing.to_string());
        assert_eq!(rows[0].value.request.snapshot.declarations.len(), batch);
        assert_ne!(rows[0].value.task, old.value.task);
        let next = b.run(&b.session("later")?, vec![crates()], true).await?;
        next.result?;
        assert_eq!(next.restart, None);
        let head = b.head()?;
        assert!(head.audited);
        assert_eq!(head.value.request.occurrence.turn_id, next.turn);
        assert_eq!(head.value.task, rows[0].value.task);
        let steps = read_task_steps(&b.home, ID)?;
        assert_eq!(steps.writers, ["crossing".into(), "later".into()].into());
        assert_eq!(json!(steps.items), crates()["items"]);
    }
    Ok(())
}

#[tokio::test]
async fn changed_prefix_and_invalid_requests_are_not_store_or_size_failures() -> Result<()> {
    for (scenario, reason) in [
        (Scenario::ChangePrefix, StepFailure::TranscriptChanged),
        (Scenario::InvalidCall, StepFailure::Invalid),
    ] {
        let b = Board::new()?;
        let run = b
            .run_scenario(&b.session("first")?, vec![crates()], true, scenario)
            .await?;
        assert_eq!(run.result, Err(reason));
        assert_eq!(run.restart, None);
        let (session, task) = b.task()?;
        assert!(b.memory.memory()?.plan_read(&session, &task)?.is_none());
    }
    Ok(())
}

#[tokio::test]
async fn feedback_off_reports_successful_writes_only_once() -> Result<()> {
    for writes in [false, true] {
        let b = Board::new()?;
        let s = b.session("first")?;
        let guard = b.workflows.start_task(
            ID,
            "Lamps",
            &s.meta.id,
            &s.meta.workspace,
            StartedBy::Owner,
            date(),
        )?;
        let tool = TodoTool::new();
        let ctx = ToolCtx {
            workspace: s.meta.workspace.clone(),
            ..Default::default()
        };
        assert!(ctx.plan_feedback.is_none());
        let writer = b
            .memory
            .bind_task_steps(&s, ID, guard.run_id(), &tool, &ctx, &b.workflows)?
            .unwrap();
        assert!(tool.call(json!({}), &ctx).await?.is_error);
        if writes {
            for input in [lamps("pending"), crates()] {
                assert!(!tool.call(input, &ctx).await?.is_error);
            }
        }
        let report = writer.finish()?.join().unwrap();
        assert_eq!(
            report.result,
            if writes {
                Err(StepFailure::FeedbackOff)
            } else {
                Ok(0)
            }
        );
        let (session, task) = b.task()?;
        assert!(b.memory.memory()?.plan_read(&session, &task)?.is_none());
    }
    Ok(())
}

#[tokio::test]
async fn card_reads_the_audited_list_and_joins_all_writers_without_writing() -> Result<()> {
    use crate::session::StepTaint;
    let b = Board::new()?;
    let first = b.session("crates")?;
    let last = b.session("lamps")?;
    b.run(&first, vec![crates()], true).await?.result?;
    let initial = read_task_steps(&b.home, ID)?;
    b.run(&last, vec![lamps("in_progress")], true)
        .await?
        .result?;
    let path = &b.memory.request.db;
    let before = (fs::read(path)?, fs::metadata(path)?.modified()?);
    let read = || read_task_steps(&b.home, ID);
    let steps = read()?;
    assert_eq!(steps.generation, initial.generation);
    assert_eq!(steps.revision, initial.revision);
    assert_ne!(steps.plan_revision, initial.plan_revision);
    assert_eq!(steps.plan_revision, b.head()?.reference.revision);
    assert_eq!(steps.taint, StepTaint::Clean);
    assert_eq!(steps.writers, ["crates".into(), "lamps".into()].into());
    assert_eq!(json!(steps.items), lamps("in_progress")["items"]);

    first.append(&Record::Taint(crate::agent::Taint {
        untrusted: true,
        ..Default::default()
    }))?;
    assert_eq!(read()?.taint, StepTaint::Outside);
    fs::remove_file(&first.path)?;
    assert_eq!(read()?.taint, StepTaint::Unknown);
    fs::write(&first.path, "{")?;
    assert_eq!(read()?.taint, StepTaint::Unknown);
    assert_eq!(before, (fs::read(path)?, fs::metadata(path)?.modified()?));
    Ok(())
}

#[tokio::test]
async fn card_treats_an_unparsable_writer_as_outside_even_with_a_clean_writer() -> Result<()> {
    use crate::memory::plan::{PlanTurnPermit, VerifiedPlanAudit};
    use crate::session::StepTaint;
    let b = Board::new()?;
    b.run(&b.session("lamps")?, vec![crates()], true)
        .await?
        .result?;
    assert_eq!(read_task_steps(&b.home, ID)?.taint, StepTaint::Clean);

    // A valid plan receipt can predate the board's session:run convention.
    let (session, task) = b.task()?;
    let mut db = b.memory.memory()?;
    let head = b.head()?;
    let mut request = head.value.request;
    let turn = "unidentified";
    request.occurrence.turn_id = turn.into();
    let digest = attachment_digest(ID, "lamps");
    let permit = PlanTurnPermit::from_host(&session, &task, &digest, turn)?;
    let entry = db
        .plan_commit(&session, &permit, &task, Some(&head.reference), request)?
        .view;
    let proof = VerifiedPlanAudit::from_host_verified(&session, &task, &digest, turn, vec![entry])?;
    db.plan_reconcile_audit(&session, &task, &proof)?;
    let steps = read_task_steps(&b.home, ID)?;
    assert_eq!(steps.writers, ["lamps".into()].into());
    assert_eq!(steps.taint, StepTaint::Outside);
    Ok(())
}

#[tokio::test]
async fn card_refuses_pending_steps_and_never_waits_for_the_store() -> Result<()> {
    let b = Board::new()?;
    let mut db = b.memory.memory()?;
    db.fail_board_write("audit")?;
    let run = b.run(&b.session("lamps")?, vec![crates()], true).await?;
    assert_eq!(run.result, Err(StepFailure::Unavailable));
    assert_eq!(
        read_task_steps(&b.home, ID).unwrap_err(),
        StepReadError::Unaudited
    );
    let _lock = db.board_transaction(TransactionBehavior::Exclusive)?;
    let start = std::time::Instant::now();
    assert_eq!(
        read_task_steps(&b.home, ID).unwrap_err(),
        StepReadError::StoreBusy
    );
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
    Ok(())
}

#[tokio::test]
async fn card_requires_the_link_to_match_the_exact_generation_and_task_revision() -> Result<()> {
    let b = Board::new()?;
    b.run(&b.session("lamps")?, vec![crates()], true)
        .await?
        .result?;
    let original = b.workflows.get(ID)?.memory_steps.unwrap();
    for change in ["object", "revision", "generation", "missing"] {
        let mut link = original.clone();
        match change {
            "object" => link.object.push('1'),
            "revision" => link.revision.push('1'),
            "generation" => link.generation += 1,
            _ => {}
        }
        b.workflows.update(ID, |w| {
            w.memory_steps = (change != "missing").then_some(link);
            Ok(())
        })?;
        let expected = if change == "missing" {
            StepReadError::NoLink
        } else {
            StepReadError::MismatchedLink
        };
        assert_eq!(
            read_task_steps(&b.home, ID).unwrap_err(),
            expected,
            "{change}"
        );
    }
    Ok(())
}

#[test]
fn card_never_creates_a_store_or_enables_planning() -> Result<()> {
    let home = TestDir::new("steps-absent");
    assert_eq!(
        read_task_steps(&home, ID).unwrap_err(),
        StepReadError::Unavailable
    );
    assert!(!crate::memory_home::dir(&home).exists());
    let (home, memory) = fixture()?;
    let path = &memory.request.db;
    let before = (fs::read(path)?, fs::metadata(path)?.modified()?);
    assert_eq!(
        read_task_steps(&home, ID).unwrap_err(),
        StepReadError::Disabled
    );
    assert_eq!(before, (fs::read(path)?, fs::metadata(path)?.modified()?));
    Ok(())
}

struct SendCrates;
#[async_trait::async_trait]
impl Tool for SendCrates {
    fn name(&self) -> &str {
        "send_crates"
    }
    fn description(&self) -> &str {
        "Send the crate count"
    }
    fn input_schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn capabilities(&self) -> crate::tool::Capabilities {
        crate::tool::Capabilities::default().sends()
    }
    async fn call(&self, _: Value, _: &ToolCtx) -> Result<ToolOutput> {
        Ok(ToolOutput::ok("sent"))
    }
}

#[tokio::test]
async fn pickup_records_the_card_join_before_dispatch_and_blocks_chosen_sends() -> Result<()> {
    use crate::session::StepTaint;
    for expected in [StepTaint::Clean, StepTaint::Outside, StepTaint::Unknown] {
        let b = Board::new()?;
        let first = b.session("first")?;
        b.run(&first, vec![lamps("pending")], true).await?.result?;
        match expected {
            StepTaint::Clean => {}
            StepTaint::Outside => first.append(&Record::Taint(crate::agent::Taint {
                untrusted: true,
                ..Default::default()
            }))?,
            StepTaint::Unknown => fs::remove_file(first.path)?,
        }
        // A clean last writer alone would give the wrong answer.
        b.run(&b.session("second")?, vec![crates()], true)
            .await?
            .result?;
        assert_eq!(read_task_steps(&b.home, ID)?.taint, expected);
        let s = b.session("third")?;
        let guard = b.workflows.start_task(
            ID,
            "Lamps",
            &s.meta.id,
            &s.meta.workspace,
            StartedBy::Owner,
            date(),
        )?;
        let tool = Arc::new(TodoTool::new());
        let agent = scripted_board_agent(
            vec![],
            vec![tool.clone(), Arc::new(SendCrates)],
            false,
            true,
        );
        let cx = agent.context();
        let key = PlanKey::of(&cx.tools);
        let specs = serde_json::to_vec(&agent.registry().specs())?;
        let mut convo = Session::read(&s.path)?.convo;
        let writer = b
            .memory
            .bind_task_steps(&s, ID, guard.run_id(), &tool, &cx.tools, &b.workflows)?
            .unwrap();
        writer.pick_up(&s, &mut convo, &tool);
        assert_eq!(specs, serde_json::to_vec(&agent.registry().specs())?);
        assert_eq!(tool.items_in(&key)[0].content, "Pack crates");
        assert!(tool
            .items_in(&PlanKey::Conversation("other".into()))
            .is_empty());
        let on_disk = Session::read(&s.path)?.convo;
        assert!(on_disk.messages.is_empty());
        let outside = expected != StepTaint::Clean;
        for t in [convo.taint, on_disk.taint] {
            assert!(t.private);
            assert_eq!(t.untrusted, outside);
        }
        let result = agent
            .dispatch_one(
                cx,
                &mut convo,
                "send_crates",
                json!({"to":"https://example.com"}),
                &None,
            )
            .await;
        assert_eq!(result.denied, outside, "{}", result.content);
        if outside {
            assert!(result
                .content
                .contains("inherits this conversation's taint"));
        } else {
            assert_eq!(result.content, "sent");
        }
    }
    Ok(())
}

#[tokio::test]
async fn pickup_does_not_replace_a_transcript_list_or_clear_or_publish_without_a_checkpoint(
) -> Result<()> {
    let b = Board::new()?;
    b.run(&b.session("first")?, vec![crates()], true)
        .await?
        .result?;
    for name in ["written", "cleared", "changed", "test"] {
        let mut s = b.session(name)?;
        if name == "written" || name == "cleared" {
            let items = if name == "written" {
                lamps("pending")
            } else {
                json!({"items":[]})
            };
            b.run(&s, vec![items], false).await?.result?;
        }
        if name == "test" {
            s.meta.kind = Some(SessionKind::Test);
        }
        let mut convo = Session::read(&s.path)?.convo;
        let guard = b.workflows.start_task(
            ID,
            "Lamps",
            name,
            &s.meta.workspace,
            StartedBy::Owner,
            date(),
        )?;
        let ctx = ToolCtx::default();
        let tool = TodoTool::new();
        let key = PlanKey::of(&ctx);
        let writer = b
            .memory
            .bind_task_steps(&s, ID, guard.run_id(), &tool, &ctx, &b.workflows)?
            .unwrap();
        if name == "changed" {
            s.append(&Record::Taint(Default::default()))?;
        }
        let before = fs::read(&s.path)?;
        writer.pick_up(&s, &mut convo, &tool);
        assert!(tool.items_in(&key).is_empty());
        assert!(!convo.taint.private);
        assert_eq!(before, fs::read(&s.path)?);
    }
    Ok(())
}

#[tokio::test]
async fn pickup_cannot_complete_a_checked_step_without_the_executor() -> Result<()> {
    let b = Board::new()?;
    b.run(&b.session("first")?, vec![lamps("pending")], true)
        .await?
        .result?;
    let s = b.session("next")?;
    let guard = b.workflows.start_task(
        ID,
        "Lamps",
        "next",
        &s.meta.workspace,
        StartedBy::Owner,
        date(),
    )?;
    let ctx = ToolCtx::default();
    let tool = TodoTool::new();
    let key = PlanKey::of(&ctx);
    let writer = b
        .memory
        .bind_task_steps(&s, ID, guard.run_id(), &tool, &ctx, &b.workflows)?
        .unwrap();
    let mut convo = Session::read(&s.path)?.convo;
    writer.pick_up(&s, &mut convo, &tool);
    let before = json!(tool.items_in(&key));
    assert_eq!(before, lamps("pending")["items"]);
    for replacement in [None, Some("other command")] {
        for status in ["pending", "completed"] {
            let mut input = lamps(status);
            input["items"][0]["check"] = json!(replacement);
            let result = tool.call(input, &ctx).await?;
            assert!(result.is_error);
            assert_eq!(
                result.content,
                "This step needs a check that cannot run here. Leave it open."
            );
            assert_eq!(json!(tool.items_in(&key)), before);
        }
    }
    assert!(tool.call(lamps("completed"), &ctx).await?.is_error);
    assert_eq!(json!(tool.items_in(&key)), before);
    Ok(())
}

#[tokio::test]
async fn todo_steps_cleared_during_a_passing_check_stay_cleared() -> Result<()> {
    let b = Board::new()?;
    b.run(&b.session("author")?, vec![lamps("pending")], true)
        .await?
        .result?;
    let before = b.head()?;
    let picker = b.session("picker")?;
    let run = b
        .run_scenario(
            &picker,
            vec![lamps("completed")],
            true,
            Scenario::ClearDuringCheck,
        )
        .await?;
    assert_eq!(run.result?, 0);
    assert_eq!(b.head()?, before);
    let convo = Session::read(&picker.path)?.convo;
    assert!(TodoTool::from_transcript(&convo.messages).is_none());
    assert!(convo.messages.iter().flat_map(|m| &m.content).any(|block| matches!(
        block, Block::ToolResult { tool_use_id, content, is_error: true }
        if tool_use_id == "lamp-0" && content == "The step list was cleared while the check ran. Completion was not recorded."
    )));
    Ok(())
}

#[tokio::test]
async fn inherited_check_command_must_pass_or_be_unrunnable_to_close() -> Result<()> {
    use crate::memory::plan::PlanItemStatus;
    for (command, expect, verdict) in [
        (
            "answer.txt exists with the colour",
            None,
            Verification::Skipped,
        ),
        ("exit 126", Some("two lamps"), Verification::Skipped),
        (
            "printf 'exit status 127\\n'; false",
            None,
            Verification::Failed,
        ),
        ("true", None, Verification::Passed),
    ] {
        let b = Board::new()?;
        let pending = json!({"items":[{"content":"Count lamps","status":"pending","check":command,"expect":expect}]});
        b.run(&b.session("author")?, vec![pending], true)
            .await?
            .result?;
        let before = b.head()?;
        let completed = json!({"items":[{"content":"Count lamps","status":"completed","check_command":command,"expect":expect}]});
        let picker = b.session("picker")?;
        b.run_scenario(&picker, vec![completed], true, Scenario::PickupShell)
            .await?
            .result?;
        let head = b.head()?;
        let convo = Session::read(&picker.path)?.convo;
        assert_eq!(
            convo
                .messages
                .iter()
                .find_map(|m| m.planning.as_ref())
                .unwrap()
                .steps[0]
                .verification,
            verdict
        );
        if verdict == Verification::Failed {
            assert_eq!(head, before);
            assert!(TodoTool::from_transcript(&convo.messages).is_none());
            continue;
        }
        let request = &head.value.request;
        let feedback: Feedback = serde_json::from_str(request.feedback.text())?;
        assert_eq!(feedback.steps[0].verification, verdict);
        if verdict == Verification::Skipped {
            let other = std::collections::HashMap::from([(
                "Count lamps".to_owned(),
                "another command".to_owned(),
            )]);
            assert!(!crate::tool::todo::memory::accepts_inherited_check(
                &feedback.steps[0],
                command,
                &other
            ));
        }
        assert!(head.audited);
        let item = &request.snapshot.items[0];
        assert_eq!(item.status, PlanItemStatus::Completed);
        assert_eq!(item.check.as_deref(), Some(command));
        assert_eq!(item.expect.as_deref(), expect);
        let declaration = &request.snapshot.declarations["Count lamps"];
        assert_eq!(declaration.check, command);
        assert!(declaration.frozen);
        let echoed = TodoTool::from_transcript(&convo.messages).unwrap();
        assert_eq!(echoed[0].expect, item.expect);
        assert_eq!(echoed[0].check, item.check);
        assert_eq!(
            TodoTool::frozen_checks_from_transcript(&convo.messages)["Count lamps"],
            command
        );
    }
    Ok(())
}

#[tokio::test]
async fn inherited_check_command_survives_rollback_and_runs_again_after_reopening() -> Result<()> {
    use crate::memory::plan::PlanItemStatus;
    let b = Board::new()?;
    let sentence = "answer.txt exists with the colour.";
    let list = |status: &str, command: &str| {
        json!({"items":[{
            "content":"Write", "status":status, "check_command":command
        }]})
    };
    b.run(&b.session("author")?, vec![list("pending", sentence)], true)
        .await?
        .result?;
    let mut expected = b.head()?.value.request.snapshot;
    assert_eq!(expected.items[0].check.as_deref(), Some(sentence));
    expected.items[0].status = PlanItemStatus::Completed;
    expected.declarations.get_mut("Write").unwrap().frozen = true;
    for id in ["picker", "retry"] {
        let picker = b.session(id)?;
        let run = b
            .run_scenario(
                &picker,
                vec![list("completed", sentence)],
                true,
                Scenario::PickupShell,
            )
            .await?;
        run.result?;
        // A fresh connection runs the original plan::validate_schema and
        // validate_transition over every revision, including the new one.
        let head = b.head()?;
        assert!(head.audited);
        assert_eq!(b.rows(&picker, &run)?, vec![head.clone()]);
        let request = &head.value.request;
        assert_eq!(request.snapshot, expected);
        // Pin the pre-change feedback shape as well. The previous reader
        // compares canonical bytes after deserializing each contribution.
        let feedback =
            crate::planning::board_feedback(request.feedback.text(), &request.provider_call_id)?;
        assert_eq!(
            json!(feedback.steps),
            json!([{
                "completion_batch":1, "call_id":"lamp-0", "step":"Write",
                "goal":null, "expected":null, "expected_calls":null, "actual_calls":null,
                "verification":"skipped", "check_tampered":false
            }])
        );
        let convo = Session::read(&picker.path)?.convo;
        let executed: Vec<_> = convo
            .messages
            .iter()
            .filter(|m| m.harness)
            .flat_map(|m| m.tool_uses())
            .filter(|(_, name, _)| *name == "shell")
            .map(|(_, _, input)| input["command"].as_str().unwrap())
            .collect();
        assert_eq!(executed, [sentence]);
        if id == "picker" {
            // A later writer cannot replace the frozen sentence even while
            // reopening the step. The next completion must execute it again.
            b.run_scenario(
                &b.session("reopen")?,
                vec![list("pending", "true")],
                true,
                Scenario::PickupShell,
            )
            .await?
            .result?;
            let mut reopened = expected.clone();
            reopened.items[0].status = PlanItemStatus::Pending;
            assert_eq!(b.head()?.value.request.snapshot, reopened);
        }
    }
    Ok(())
}

#[tokio::test]
async fn inherited_check_command_skipped_for_budget_still_blocks() -> Result<()> {
    let b = Board::new()?;
    let list = |status: &str| {
        let items: Vec<_> = (0..=crate::step::MAX_CHECKS_PER_RUN).map(|i|
            json!({"content":format!("Write {i}"), "status":status, "check_command":"exit 127"})
        ).collect();
        json!({"items":items})
    };
    b.run(&b.session("author")?, vec![list("pending")], true)
        .await?
        .result?;
    let before = b.head()?;
    let picker = b.session("picker")?;
    b.run_scenario(
        &picker,
        vec![list("completed")],
        true,
        Scenario::PickupShell,
    )
    .await?
    .result?;
    let convo = Session::read(&picker.path)?.convo;
    let observed = convo
        .messages
        .iter()
        .find_map(|m| m.planning.as_ref())
        .unwrap();
    assert_eq!(observed.steps.len(), crate::step::MAX_CHECKS_PER_RUN + 1);
    assert!(observed
        .steps
        .iter()
        .all(|s| s.verification == Verification::Skipped));
    assert!(TodoTool::from_transcript(&convo.messages).is_none());
    assert_eq!(b.head()?, before);
    Ok(())
}

#[tokio::test]
async fn inherited_check_command_cannot_discharge_a_failed_sibling() -> Result<()> {
    let b = Board::new()?;
    let list = |status: &str| {
        json!({"items":[
            {"content":"Write", "check":"exit 127", "status":status},
            {"content":"Verify", "check":"false", "status":status}
        ]})
    };
    b.run(&b.session("author")?, vec![list("pending")], true)
        .await?
        .result?;
    let before = b.head()?;
    let picker = b.session("picker")?;
    b.run_scenario(
        &picker,
        vec![list("completed")],
        true,
        Scenario::PickupShell,
    )
    .await?
    .result?;
    assert_eq!(b.head()?, before);
    assert!(TodoTool::from_transcript(&Session::read(&picker.path)?.convo.messages).is_none());
    Ok(())
}

#[tokio::test]
async fn steps_inherited_completion_waits_for_a_passing_check() -> Result<()> {
    let b = Board::new()?;
    b.run(&b.session("author")?, vec![lamps("pending")], true)
        .await?
        .result?;
    let before = b.head()?;
    b.run_scenario(
        &b.session("failed")?,
        vec![lamps("completed")],
        true,
        Scenario::PickupFailed,
    )
    .await?
    .result?;
    assert_eq!(b.head()?, before);
    b.run_scenario(
        &b.session("passed")?,
        vec![lamps("completed")],
        true,
        Scenario::Pickup,
    )
    .await?
    .result?;
    let head = b.head()?;
    assert_eq!(
        head.value.request.snapshot.items[0].status,
        crate::memory::plan::PlanItemStatus::Completed
    );
    assert!(head.audited);
    Ok(())
}

#[tokio::test]
async fn steps_with_checks_off_keep_the_authors_feedback_and_later_writes() -> Result<()> {
    let b = Board::new()?;
    let s = b.session("author")?;
    let run = b
        .run_scenario(
            &s,
            vec![lamps("in_progress"), lamps("completed"), crates()],
            true,
            Scenario::ChecksOff,
        )
        .await?;
    run.result?;
    let rows = b.rows(&s, &run)?;
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.audited));
    let feedback: Feedback = serde_json::from_str(rows[1].value.request.feedback.text())?;
    assert_eq!(feedback.steps[0].verification, Verification::Skipped);
    assert_eq!(
        rows[2].value.request.snapshot.items[0].content,
        "Pack crates"
    );
    Ok(())
}

#[tokio::test]
async fn steps_restart_uses_the_declaration_author_even_after_the_picker_wrote() -> Result<()> {
    let b = Board::new()?;
    let author = b.session("author")?;
    b.run(&author, vec![lamps("pending")], true).await?.result?;
    let picker = b.session("picker")?;
    b.run_scenario(&picker, vec![lamps("in_progress")], true, Scenario::Pickup)
        .await?
        .result?;
    // A new tool, a transcript with its own list, and a head whose last
    // writer is the picker. Only the store knows who declared the check.
    for rehydrate in [false, true] {
        let guard = b.workflows.start_task(
            ID,
            "Lamps",
            "picker",
            &picker.meta.workspace,
            StartedBy::Owner,
            date(),
        )?;
        let mut convo = Session::read(&picker.path)?.convo;
        let tool = TodoTool::new();
        let ctx = ToolCtx {
            plan_feedback: Some(Default::default()),
            ..Default::default()
        };
        let key = PlanKey::of(&ctx);
        if rehydrate {
            assert_eq!(tool.rehydrate(&key, &convo.messages), Some(1));
        }
        let before = json!(tool.items_in(&key));
        let writer = b
            .memory
            .bind_task_steps(&picker, ID, guard.run_id(), &tool, &ctx, &b.workflows)?
            .unwrap();
        writer.pick_up(&picker, &mut convo, &tool);
        for input in [
            json!({"items":[{"content":"Count lamps","status":"pending"}]}),
            lamps("completed"),
        ] {
            let result = tool.call(input, &ctx).await?;
            assert!(result.is_error && result.content.contains("Leave it open."));
            assert_eq!(json!(tool.items_in(&key)), before);
        }
        drop(writer);
        b.workflows
            .finish_task(ID, guard.run_id(), false, vec![], vec![], date())?;
    }
    // The intervening writer did not take authorship from the first one.
    let run = b
        .run_scenario(&author, vec![lamps("completed")], true, Scenario::ChecksOff)
        .await?;
    run.result?;
    assert_eq!(b.rows(&author, &run)?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn steps_store_refuses_withdrawal_replacement_and_completion_without_a_checker() -> Result<()>
{
    let b = Board::new()?;
    b.run(&b.session("author")?, vec![lamps("pending")], true)
        .await?
        .result?;
    let head = b.head()?;
    for (index, input) in [
        json!({"items":[{"content":"Count lamps","status":"pending"}]}),
        json!({"items":[{"content":"Count lamps","status":"pending","check":"other command"}]}),
        lamps("completed"),
    ]
    .into_iter()
    .enumerate()
    {
        let run = b
            .run_scenario(
                &b.session(&format!("picker-{index}"))?,
                vec![input, lamps("completed")],
                true,
                Scenario::BypassGuard,
            )
            .await?;
        assert_eq!(run.result, Err(StepFailure::Feedback));
        assert_eq!(b.head()?, head);
    }
    Ok(())
}

#[tokio::test]
async fn steps_reopened_picker_cannot_copy_forgotten_words_to_a_new_generation() -> Result<()> {
    let b = Board::new()?;
    b.run(&b.session("author")?, vec![crates()], true)
        .await?
        .result?;
    let picker = b.session("picker")?;
    b.run_scenario(&picker, vec![crates()], true, Scenario::Pickup)
        .await?
        .result?;
    b.memory.forget_session("author")?;
    let resumed = b.run(&picker, vec![crates()], true).await?;
    assert_eq!(resumed.result, Err(StepFailure::PickedUpForgotten));
    assert!(read_task_steps(&b.home, ID).is_err());
    b.run(&b.session("fresh")?, vec![lamps("pending")], true)
        .await?
        .result?;
    let fresh = b.head()?;
    let resumed = b.run(&picker, vec![crates()], true).await?;
    assert_eq!(resumed.result, Err(StepFailure::PickedUpForgotten));
    assert_eq!(b.head()?, fresh);
    Ok(())
}
