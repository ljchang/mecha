mod control_tests {
    use super::*;
    use crate::appraisal_store::{AppraisalStore, Control, ControlOutcome as Outcome, ControlRow};
    use crate::control::Controller;
    use crate::session::{Mark, MarkAction, Marks, Record, RunStats};
    use crate::testdir::TestDir;
    use crate::tool::todo::TodoTool;

    const ANSWER: &str = r#"{"reason":"The input is absent.","control":"end_run","prediction":"No further work.","expectation_kind":"uncheckable"}"#;

    fn scripted(replies: &[&str]) -> Arc<ScriptedProvider> {
        Arc::new(ScriptedProvider {
            turns: Mutex::new(
                replies
                    .iter()
                    .map(|s| assistant(vec![Block::text(*s)], StopReason::EndTurn))
                    .collect(),
            ),
            seen: Mutex::default(),
        })
    }

    fn tool(id: &str, name: &str, input: Value) -> CompletionResponse {
        assistant(
            vec![Block::ToolUse {
                id: id.into(),
                name: name.into(),
                input,
            }],
            StopReason::ToolUse,
        )
    }

    fn fixture(mut turns: Vec<CompletionResponse>) -> (Agent, Arc<ScriptedProvider>) {
        turns.push(assistant(
            vec![Block::text("finished")],
            StopReason::EndTurn,
        ));
        let (mut agent, provider) = agent_with_tools(
            turns,
            vec![
                Arc::new(FailingTool),
                Arc::new(UntrustedTool),
                Arc::new(EchoTool),
            ],
            PermissionMode::Allow,
        );
        agent.cfg.max_turns = 20;
        (agent, provider)
    }

    fn store(root: &TestDir) -> AppraisalStore {
        AppraisalStore::open(root.join("appraisals"))
            .unwrap()
            .with_marks_from(root.join("sessions"))
    }

    fn rows(root: &TestDir) -> Vec<ControlRow> {
        let (rows, skipped) = store(root).controls_for_owner().unwrap();
        assert_eq!(skipped, 0);
        rows
    }

    fn controller(root: &TestDir, provider: Arc<dyn Provider>) -> Controller {
        Controller::new(provider, "scripted-1", "s", store(root))
    }

    fn failed() -> CompletionResponse {
        tool("e", "fs_edit", json!({}))
    }

    // Keep the turn number so a pair emitted for the wrong batch fails too.
    #[derive(Debug, PartialEq)]
    enum Wait {
        Start(u32),
        End(u32, Outcome, u64),
    }

    fn waits(mut rx: tokio::sync::mpsc::UnboundedReceiver<AgentEvent>) -> Vec<Wait> {
        let mut turn = 0;
        let mut waits = Vec::new();
        while let Ok(event) = rx.try_recv() {
            match event {
                AgentEvent::TurnStart { turn: n } => turn = n,
                AgentEvent::ControlStart => waits.push(Wait::Start(turn)),
                AgentEvent::ControlEnd { outcome, wall_ms } => {
                    waits.push(Wait::End(turn, outcome, wall_ms))
                }
                _ => {}
            }
        }
        waits
    }

    #[tokio::test]
    async fn an_answer_is_recorded_under_live_taint_and_delivers_nothing() {
        let root = TestDir::new("control");
        let script = || vec![tool("f", "fetch_page", json!({})), failed()];
        let (off, _) = fixture(script());
        let mut before = Conversation::user("inspect fixture");
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let outcome = off.run(&mut before, Some(tx)).await.unwrap();
        assert!(waits(rx).is_empty());
        let record = Record::Outcome(RunStats::from(&outcome));
        assert!(!serde_json::to_string(&record)
            .unwrap()
            .contains("\"control\""));
        assert!(!root.join("appraisals/control.jsonl").exists());
        let pass = scripted(&[ANSWER]);
        let (agent, _) = fixture(script());
        let mut cx = agent.context().as_ref().clone().with_budget(Budget {
            max_turns: Some(3),
            max_output_tokens: Some(11),
            max_cost_usd: None,
        });
        cx.controller = Some(Arc::new(controller(&root, pass.clone())));
        let mut convo = Conversation::user("inspect fixture");
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let after = agent.run_in(&cx, &mut convo, Some(tx)).await.unwrap();
        assert_eq!(
            serde_json::to_vec(&before.messages).unwrap(),
            serde_json::to_vec(&convo.messages).unwrap()
        );
        assert_eq!(
            (after.text.as_str(), after.turns, after.usage.output_tokens),
            ("finished", 3, 15)
        );
        let stats = RunStats::from(&after).control.unwrap();
        assert_eq!(
            (
                stats.calls,
                stats.answered,
                stats.input_tokens,
                stats.output_tokens
            ),
            (1, 1, Some(10), Some(5))
        );
        let records = rows(&root);
        assert_eq!(records.len(), 1);
        let row = &records[0];
        assert_eq!(
            waits(rx),
            [Wait::Start(2), Wait::End(2, Outcome::Answered, row.wall_ms)]
        );
        assert_eq!(
            (row.outcome, row.control),
            (Outcome::Answered, Some(Control::EndRun))
        );
        assert_eq!(row.conditions.iter().collect::<Vec<_>>(), ["call_failed"]);
        assert_eq!(
            (&row.run_id, row.batch, row.turn),
            (&convo.calls.iter().next().unwrap().run_id, 1, 2)
        );
        assert!(row.taint.untrusted);
        let seen = pass.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let req = &seen[0];
        assert!(req.local_only && req.tools.is_empty() && !req.thinking && !req.cache_prompt);
        assert_eq!(req.think, Some(false));
        assert_eq!(req.messages.len(), 1);
        let prompt = req.messages[0].text();
        for part in [
            "no plan",
            "call_failed (fs_edit)",
            "result:e error",
            "Turns used: 2 of 3",
            "Output tokens left: 1",
        ] {
            assert!(prompt.contains(part), "{prompt}");
        }
        assert!(prompt.find("\"reason\"").unwrap() < prompt.find("\"control\"").unwrap());
        Marks::append(
            &root.join("sessions"),
            &Mark {
                session_id: "s".into(),
                action: MarkAction::Experiment,
                at: chrono::Utc::now(),
                reason: None,
            },
        )
        .unwrap();
        assert!(rows(&root).is_empty());
        assert_eq!(
            std::fs::read_to_string(root.join("appraisals/control.jsonl"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn only_the_crossing_of_a_successful_repeat_waits() {
        let root = TestDir::new("crossing");
        let (agent, _) = fixture(repeated_echo().into_iter().take(4).collect());
        let mut cx = agent.context().as_ref().clone();
        cx.controller = Some(Arc::new(controller(&root, scripted(&[ANSWER]))));
        agent
            .run_in(&cx, &mut Conversation::user("check"), None)
            .await
            .unwrap();
        let rows = rows(&root);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].conditions.contains("repeat"));
        assert_eq!((rows[0].batch, rows[0].outcome), (2, Outcome::Answered));
    }

    #[tokio::test]
    async fn quiet_consumes_one_batch_and_only_sent_passes_spend_the_cap() {
        for quiet in [true, false] {
            let root = TestDir::new("restraint");
            let turns = (0..7)
                .map(|i| {
                    tool(
                        &format!("c{i}"),
                        if quiet || i % 2 == 0 {
                            "fs_edit"
                        } else {
                            "missing"
                        },
                        json!({}),
                    )
                })
                .collect();
            let (mut agent, _) = fixture(turns);
            agent.cfg.boredom = false;
            let mut cx = agent.context().as_ref().clone();
            let provider = scripted(&[ANSWER; 6]);
            cx.controller = Some(Arc::new(controller(&root, provider.clone())));
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let result = agent
                .run_in(&cx, &mut Conversation::user("inspect"), Some(tx))
                .await
                .unwrap();
            let rows = rows(&root);
            assert_eq!(rows.len(), 7);
            for (i, row) in rows.iter().enumerate() {
                assert_eq!(
                    row.outcome,
                    if quiet && i % 2 == 1 {
                        Outcome::Quiet
                    } else if !quiet && i == 6 {
                        Outcome::Capped
                    } else {
                        Outcome::Answered
                    }
                );
            }
            let sent = if quiet { 4 } else { 6 };
            let expected: Vec<_> = rows
                .iter()
                .filter(|r| r.sent)
                .flat_map(|r| {
                    [
                        Wait::Start(r.turn),
                        Wait::End(r.turn, Outcome::Answered, r.wall_ms),
                    ]
                })
                .collect();
            assert_eq!(waits(rx), expected);
            assert_eq!(provider.seen.lock().unwrap().len(), sent);
            assert_eq!(result.control.unwrap().calls, sent);
        }
    }

    struct Hanging {
        entered: tokio::sync::Notify,
        local: bool,
    }
    #[async_trait]
    impl Provider for Hanging {
        fn local(&self) -> bool {
            self.local
        }
        fn id(&self) -> &str {
            "fixture"
        }
        fn default_model(&self) -> &str {
            "scripted-1"
        }
        async fn complete(
            &self,
            _: &CompletionRequest,
            _: Option<&StreamSink>,
        ) -> Result<CompletionResponse> {
            self.entered.notify_one();
            std::future::pending().await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_pass_times_out_or_stops_immediately() {
        for cancel in [false, true] {
            let root = TestDir::new("stalled");
            let (agent, actor) = fixture(vec![failed()]);
            let token = CancellationToken::new();
            let queue = Arc::new(Mutex::new(VecDeque::new()));
            let mut cx = agent
                .context()
                .as_ref()
                .clone()
                .with_cancel(token.clone())
                .with_queued_input(queue.clone());
            let pass = Arc::new(Hanging {
                entered: Default::default(),
                local: true,
            });
            cx.controller = Some(Arc::new(controller(&root, pass.clone())));
            let mut convo = Conversation::user("test");
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let during = async {
                pass.entered.notified().await;
                assert!(std::iter::from_fn(|| rx.try_recv().ok())
                    .any(|e| matches!(e, AgentEvent::ControlStart)));
                assert!(rx.is_empty(), "the wait is still open");
                assert_eq!(actor.seen.lock().unwrap().len(), 1);
                if cancel {
                    token.cancel();
                } else {
                    queue
                        .lock()
                        .unwrap()
                        .push_back("check the second fixture".to_owned());
                }
            };
            let (outcome, ()) = tokio::join!(agent.run_in(&cx, &mut convo, Some(tx)), during);
            let outcome = outcome.unwrap();
            let rows = rows(&root);
            assert_eq!(rows.len(), 1);
            let row = &rows[0];
            assert!(
                matches!(rx.try_recv(), Ok(AgentEvent::ControlEnd { outcome, wall_ms }) if (outcome, wall_ms) == (row.outcome, row.wall_ms))
            );
            assert!(row.sent && row.input_tokens.is_none() && row.output_tokens.is_none());
            if cancel {
                assert_eq!((row.outcome, row.wall_ms), (Outcome::Cancelled, 0));
                assert_eq!(outcome.stop_cause, StopCause::Interrupted);
            } else {
                assert_eq!((row.outcome, row.wall_ms), (Outcome::TimedOut, 60_000));
                assert_eq!(outcome.text, "finished");
                let seen = actor.seen.lock().unwrap();
                let steered = seen[1].messages.last().unwrap();
                assert!(steered.text().contains("check the second fixture"));
                assert!(steered
                    .content
                    .iter()
                    .any(|b| matches!(b, Block::ToolResult { .. })));
            }
        }
    }

    #[test]
    fn arming_requires_local_recording_and_idle_voice_but_one_slot_suffices() {
        use crate::appraisal_run::NotArmed;
        use crate::brief::{Slots, Voice};
        use crate::control::arming;
        let mut brief = a_brief(0);
        brief.slots = Some(Slots::Read { total: 1, busy: 1 });
        brief.voice = Some(Voice::NoTurnSeen);
        let provider = scripted(&[]);
        let remote = Hanging {
            entered: Default::default(),
            local: false,
        };
        assert_eq!(arming(&remote, "s", Some(&brief)), Err(NotArmed::NotLocal));
        assert_eq!(
            arming(provider.as_ref(), "", Some(&brief)),
            Err(NotArmed::NotRecorded)
        );
        assert_eq!(arming(provider.as_ref(), "s", Some(&brief)), Ok(()));
        brief.voice = Some(Voice::InCall { last_turn_secs: 2 });
        assert_eq!(
            arming(provider.as_ref(), "s", Some(&brief)),
            Err(NotArmed::InCall)
        );
        let (agent, _) = fixture(vec![]);
        let mut agent = agent.with_clock(Arc::new(crate::clock::TestClock::at(
            "2026-10-03T11:00:00Z",
        )));
        let recorded = |a: &Agent, off: &[_]| {
            serde_json::to_value(crate::session::RunConfig::of(
                a,
                &crate::config::Config::default(),
                "fixture",
                off,
                None,
            ))
            .unwrap()
        };
        let old = recorded(&agent, &[]);
        assert_eq!(old, recorded(&agent, &[crate::harness::Lever::ControlCall]));
        assert!(old.get("control_call").is_none());
        assert!(Controller::for_run(&agent, None, None, None, None, None)
            .unwrap()
            .is_none());
        agent.cfg.control_call = true;
        assert_eq!(recorded(&agent, &[])["control_call"], true);
        assert!(matches!(
            Controller::for_run(&agent, None, None, None, None, None),
            Err(NotArmed::NotRecorded)
        ));
    }

    #[tokio::test]
    async fn forecast_direction_and_declared_check_come_from_the_settled_step() {
        struct Check;
        #[async_trait]
        impl Tool for Check {
            fn name(&self) -> &str {
                "shell"
            }
            fn description(&self) -> &str {
                "fixture check"
            }
            fn input_schema(&self) -> Value {
                json!({"type":"object"})
            }
            async fn call(&self, _: Value, _: &ToolCtx) -> Result<ToolOutput> {
                Ok(ToolOutput::err("check failed"))
            }
        }
        for (expected, check) in [(3, false), (1, false), (2, true)] {
            let root = TestDir::new("planned");
            let todo = Arc::new(TodoTool::new());
            let plan = |id, status| {
                let mut item = json!({"content":"sort fixture","status":status,"expect":"sorted","expect_calls":expected});
                if check {
                    item["check"] = json!("verify");
                }
                tool(id, "todo", json!({"items":[item]}))
            };
            let (agent, _) = agent_with_tools(
                vec![
                    plan("p1", "in_progress"),
                    tool("a", "echo", json!({"value":"one"})),
                    tool("b", "echo", json!({"value":"two"})),
                    plan("p2", "completed"),
                    assistant(vec![Block::text("done")], StopReason::EndTurn),
                ],
                vec![todo.clone(), Arc::new(EchoTool), Arc::new(Check)],
                PermissionMode::Allow,
            );
            let mut cx = agent.context().as_ref().clone();
            let pass = scripted(&[ANSWER]);
            let mut handle = controller(&root, pass.clone());
            handle.todo = Some(todo);
            cx.controller = Some(Arc::new(handle));
            let mut convo = Conversation::user("sort");
            let outcome = agent.run_in(&cx, &mut convo, None).await.unwrap();
            let observed = convo
                .messages
                .iter()
                .filter_map(|m| m.planning.as_ref())
                .flat_map(|f| &f.steps)
                .next()
                .unwrap();
            assert_eq!(
                (observed.actual_calls, observed.expected_calls),
                (Some(2), Some(expected))
            );
            if expected == 3 {
                assert!(
                    pass.seen.lock().unwrap().is_empty()
                        && rows(&root).is_empty()
                        && outcome.control.is_none()
                );
            } else {
                let rows = rows(&root);
                assert_eq!(rows.len(), 1);
                let row = &rows[0];
                assert_eq!(row.batch, 3);
                assert_eq!(row.conditions.len(), 1);
                assert!(row.conditions.contains(if check {
                    "check_failed"
                } else {
                    "forecast_miss"
                }));
                let prompt = pass.seen.lock().unwrap()[0].messages[0].text();
                assert!(
                    prompt.contains("Active steps entering batch: [\"sort fixture\"]")
                        && prompt.contains("sorted"),
                    "{prompt}"
                );
                assert_eq!(prompt.contains("result:mecha-check-"), check);
            }
        }
    }

    #[tokio::test]
    async fn malformed_and_future_words_do_not_lose_the_point() {
        let root = TestDir::new("malformed");
        let (agent, _) = fixture(vec![
            failed(),
            tool("u", "missing", json!({})),
            failed(),
            tool("v", "missing", json!({})),
        ]);
        let mut cx = agent.context().as_ref().clone();
        let long = ANSWER.replace("The input is absent.", &"ä".repeat(401));
        let pass = scripted(&["broken", &ANSWER.replace("end_run", "future"), &long]);
        cx.controller = Some(Arc::new(controller(&root, pass)));
        let stats = agent
            .run_in(&cx, &mut Conversation::user("inspect"), None)
            .await
            .unwrap()
            .control
            .unwrap();
        assert_eq!(
            (stats.calls, stats.answered, stats.input_tokens),
            (4, 1, None)
        );
        let mut records = rows(&root);
        assert_eq!(records.len(), 4);
        assert_eq!(records[0].outcome, Outcome::Malformed);
        assert_eq!(records[0].reason.as_deref(), Some("no_json"));
        assert_eq!(records[1].outcome, Outcome::Malformed);
        assert_eq!(records[1].reason.as_deref(), Some("shape:control"));
        assert_eq!(records[3].outcome, Outcome::Failed);
        let row = records.remove(2);
        let reason = row.reason.as_ref().unwrap();
        assert!(reason.ends_with("[…]") && reason.chars().count() == 400);
        let mut wire = serde_json::to_value(row).unwrap();
        for key in ["control", "outcome", "expectation_kind"] {
            wire[key] = json!("future");
        }
        let row: ControlRow = serde_json::from_value(wire).unwrap();
        assert_eq!(
            (row.control, row.outcome),
            (Some(Control::Unknown), Outcome::Unknown)
        );
        assert_eq!(
            row.expectation_kind,
            Some(crate::appraisal_store::ExpectationKind::Unknown)
        );
    }

    #[tokio::test]
    async fn a_pending_switch_yields_before_sending() {
        let root = TestDir::new("switch");
        let (agent, _) = fixture(vec![failed()]);
        let mut cx = agent.context().as_ref().clone();
        let pass = scripted(&[ANSWER]);
        let mut handle = controller(&root, pass.clone());
        let holds = crate::hold::Holds::new(root.join("holds"));
        let base = "http://127.0.0.1:9";
        let _switch = holds
            .begin_switch(base, Some("scripted-1"), "other")
            .unwrap()
            .unwrap();
        handle.served = Some(crate::appraisal_run::Served::new(
            holds,
            base,
            "control call",
        ));
        cx.controller = Some(Arc::new(handle));
        let result = agent
            .run_in(&cx, &mut Conversation::user("inspect"), None)
            .await
            .unwrap();
        assert_eq!(result.control.unwrap().calls, 0);
        assert!(pass.seen.lock().unwrap().is_empty());
        assert_eq!(rows(&root)[0].outcome, Outcome::Yielded);
    }

    #[tokio::test]
    async fn an_unwritable_ledger_is_counted_and_the_run_continues() {
        let root = TestDir::new("unwritten");
        let (agent, _) = fixture(vec![failed()]);
        let mut cx = agent.context().as_ref().clone();
        cx.controller = Some(Arc::new(controller(&root, scripted(&[ANSWER]))));
        std::fs::create_dir(root.join("appraisals/control.jsonl")).unwrap();
        let outcome = agent
            .run_in(&cx, &mut Conversation::user("inspect"), None)
            .await
            .unwrap();
        assert_eq!(outcome.text, "finished");
        assert!(cx
            .controller
            .unwrap()
            .line()
            .unwrap()
            .contains("1 unwritten"));
    }
}
