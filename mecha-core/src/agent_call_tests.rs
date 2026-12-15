mod call_record {
    use super::*;
    use crate::session::{Record, Session, SessionMeta};
    use crate::tool::effect::Effect;

    fn session() -> Session {
        let id = Session::new_id();
        let root = std::env::temp_dir().join(format!("mecha-calls-{id}"));
        Session::create(
            &root,
            SessionMeta {
                id,
                created_at: chrono::Utc::now(),
                provider: "scripted".into(),
                model: "scripted-1".into(),
                workspace: root.clone(),
                title: None,
                kind: None,
            },
        )
        .unwrap()
    }

    fn rows(s: &Session) -> Vec<Value> {
        std::fs::read_to_string(&s.path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row["record"] == "call")
            .collect()
    }

    fn call(id: &str, name: &str, input: Value) -> Block {
        Block::ToolUse {
            id: id.into(),
            name: name.into(),
            input,
        }
    }

    fn done() -> CompletionResponse {
        assistant(vec![Block::text("done")], StopReason::EndTurn)
    }

    struct Decline;
    #[async_trait]
    impl Approver for Decline {
        async fn approve(&self, tool: &dyn Tool, _: &Value) -> Decision {
            assert_eq!(tool.name(), "write");
            Decision::Deny("declined".into())
        }
    }

    struct Fixture(&'static str);
    #[async_trait]
    impl Tool for Fixture {
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self) -> &str {
            "Fixture"
        }
        fn input_schema(&self) -> Value {
            json!({"type":"object"})
        }
        fn read_only(&self) -> bool {
            self.0 == "read"
        }
        fn effect(&self) -> Option<Effect> {
            Some(if self.read_only() {
                Effect::Read
            } else {
                Effect::Workspace
            })
        }
        async fn call(&self, input: Value, _: &ToolCtx) -> Result<ToolOutput> {
            Ok(match input["mode"].as_str() {
                Some("slow") => {
                    tokio::task::yield_now().await;
                    ToolOutput::ok("λ".repeat(8192))
                }
                Some("guard") => ToolOutput::refusal("guard"),
                Some("unsent") => ToolOutput {
                    not_dispatched: true,
                    ..ToolOutput::err("unsent")
                },
                Some("transport") => ToolOutput {
                    failure_kind: Some(crate::tool::ToolFailureKind::Transport),
                    ..ToolOutput::err("lost")
                },
                _ => ToolOutput::ok("private output"),
            })
        }
    }

    #[tokio::test]
    async fn occurrence_identity_and_gate_decisions_survive_reused_ids() {
        let (mut agent, provider) = agent_with_tools(
            vec![
                assistant(
                    vec![
                        call("dup", "write", json!({})),
                        call("dup", "shell", json!({"command":"rm -rf ./build"})),
                        call("", "read", json!({"z":1,"a":{"b":2,"a":"private input"}})),
                    ],
                    StopReason::ToolUse,
                ),
                assistant(vec![call("", "send_data", json!({}))], StopReason::ToolUse),
                done(),
            ],
            vec![
                Arc::new(Fixture("write")),
                Arc::new(Fixture("read")),
                Arc::new(MustNotRun),
                Arc::new(RecordingShell(Default::default())),
            ],
            PermissionMode::Allow,
        );
        agent.set_approver(Arc::new(Decline));
        agent.set_policy(rules(GIT_RULES));
        let (route, _root) = outbox_route("call-record");
        agent.set_outbox(route);
        let mut convo = Conversation::user("test");
        agent.run(&mut convo, None).await.unwrap();
        let s = session();
        s.record_run(&[], &convo).unwrap();
        let calls = rows(&s);
        assert_eq!(calls.len(), 4);
        for (i, (disposition, id)) in [
            ("denied", "dup"),
            ("blocked", "dup"),
            ("ran", ""),
            ("staged", ""),
        ]
        .iter()
        .enumerate()
        {
            let row = &calls[i];
            assert_eq!(row["version"], 1);
            assert_eq!(row["session_id"], s.meta.id);
            assert!(uuid::Uuid::parse_str(row["run_id"].as_str().unwrap()).is_ok());
            assert_eq!(row["run_id"], calls[0]["run_id"]);
            assert_eq!(row["batch"], i / 3);
            assert_eq!(row["ordinal"], i % 3);
            assert_eq!(row["tool_use_id"], *id);
            assert_eq!(row["disposition"], *disposition);
            assert_eq!(row["is_error"], i < 2);
            assert!(!row.to_string().contains("private"));
        }
        assert_eq!(calls[0]["effect"], "workspace");
        assert_eq!(calls[2]["effect"], "read");
        assert_eq!(calls[3]["effect"], "staged");
        let seen = provider.seen.lock().unwrap();
        let spec = seen[0]
            .tools
            .iter()
            .find(|spec| spec.name == "read")
            .unwrap();
        assert_eq!(
            calls[2]["schema_hash"],
            crate::surface::fingerprint(std::slice::from_ref(spec))
        );
        let input = br#"{"a":{"a":"private input","b":2},"z":1}"#;
        assert_eq!(
            calls[2]["input_sha256"],
            "fe6c5435773c35fd5f374ce4813660e3428a3408d02918f7da4a323e9f75992e"
        );
        assert_eq!(calls[2]["input_bytes"], input.len());
        assert_eq!(seen[1].messages, convo.messages[..3]);
    }

    #[tokio::test]
    async fn completion_is_stamped_in_the_future_and_output_precedes_the_cap() {
        let (mut agent, _) = agent_with_tools(
            vec![
                assistant(
                    ["slow", "transport", "guard", "unsent"]
                        .map(|mode| call("", "read", json!({"mode":mode})))
                        .into(),
                    StopReason::ToolUse,
                ),
                done(),
            ],
            vec![Arc::new(Fixture("read"))],
            PermissionMode::Allow,
        );
        agent.ctx_mut().output_budget_bytes = 4096;
        let mut convo = Conversation::user("test");
        agent.run(&mut convo, None).await.unwrap();
        let s = session();
        s.record_run(&[], &convo).unwrap();
        let calls = rows(&s);
        assert_eq!(calls.len(), 4);
        let full = "λ".repeat(8192);
        assert!(
            matches!(&convo.messages[2].content[0], Block::ToolResult {content,..} if content.len()<full.len())
        );
        assert_eq!(calls[0]["output_bytes"], full.len());
        assert_eq!(
            calls[0]["output_sha256"],
            "4050e26b060499730a27ddd4325c04e89dc619bdc08ed4350d2c2189d2a9d195"
        );
        for (i, row) in calls.iter().enumerate() {
            assert_eq!(row["ordinal"], i);
            assert_eq!(row["completion_order"], (i + 3) % 4);
        }
        assert_eq!(calls[1]["failure_kind"], "transport");
        assert_eq!(calls[1]["disposition"], "ran");
        assert_eq!(calls[2]["disposition"], "blocked");
        assert_eq!(calls[3]["disposition"], "not_dispatched");
        assert_eq!(calls[3]["not_dispatched"], true);
    }

    #[tokio::test]
    async fn refused_calls_survive_rollback_and_forward_compatible_loading() {
        let (mut agent, _) = agent_with_tools(
            vec![assistant(
                vec![
                    call("a", "absent", json!({})),
                    call("b", "read", json!({"__malformed_arguments":"{"})),
                    call("c", "send_data", json!({})),
                ],
                StopReason::ToolUse,
            )],
            vec![Arc::new(Fixture("read")), Arc::new(MustNotRun)],
            PermissionMode::Allow,
        );
        let (route, root) = outbox_route("call-record-fail");
        agent.set_outbox(route);
        std::fs::remove_dir_all(root).unwrap();
        let s = session();
        let mut convo = Conversation::user("test");
        let before = convo.messages.clone();
        s.append(&Record::Message(before[0].clone())).unwrap();
        assert!(agent.run(&mut convo, None).await.is_err());
        convo.roll_back_failed_turn(before.clone());
        s.record_run(&before, &convo).unwrap();
        s.append(&Record::Taint(convo.taint)).unwrap();
        let calls = rows(&s);
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0]["disposition"], "unknown_tool");
        assert!(calls[0]["schema_hash"].is_null());
        assert_eq!(calls[1]["disposition"], "malformed_input");
        assert_eq!(calls[2]["disposition"], "staging_failed");
        let text = std::fs::read_to_string(&s.path).unwrap();
        let old = text
            .lines()
            .filter(|l| !l.contains(r#""record":"call""#))
            .collect::<Vec<_>>()
            .join("\n");
        let future = text.replace(
            r#""disposition":"unknown_tool""#,
            r#""disposition":"new_verdict","extra":42"#,
        );
        assert_ne!(text, future);
        for t in [&text, &old, &future] {
            let loaded = Session::parse(&s.path, t).unwrap();
            assert_eq!(loaded.convo.messages, convo.messages);
            assert_eq!(Session::messages_ever(t), before);
            assert!(!crate::tool::spans::held_outside_content(t));
        }
        let line = future.lines().find(|l| l.contains("new_verdict")).unwrap();
        let decoded: Record = serde_json::from_str(line).unwrap();
        assert_eq!(
            serde_json::to_value(decoded).unwrap()["disposition"],
            "unknown"
        );
    }

    #[tokio::test]
    async fn compaction_and_resume_write_only_new_occurrences() {
        let turns = (0..10)
            .map(|i| {
                assistant(
                    vec![
                        Block::text(format!("step {i}")),
                        call(&format!("t{i}"), "echo", json!({"value":"x"})),
                    ],
                    StopReason::ToolUse,
                )
            })
            .collect();
        let (mut agent, _) = agent_with(turns, PermissionMode::Allow);
        agent.cfg.compact_at_tokens = Some(1);
        agent.cfg.compact_keep_recent = 2;
        agent.cfg.max_turns = 6;
        agent.cfg.force_final_answer = false;
        agent.cfg.compact_validate = false;
        let s = session();
        let mut convo = Conversation::user("test");
        let outcome = agent.run(&mut convo, None).await.unwrap();
        assert!(!convo.rewritten.is_empty());
        s.record_run(&[], &convo).unwrap();
        s.append(&Record::Taint(convo.taint)).unwrap();
        let first = rows(&s);
        assert!(first.len() > 1);
        assert_eq!(first.len(), outcome.tool_calls.len());
        for (i, row) in first.iter().enumerate() {
            assert_eq!(row["batch"], i);
        }
        let text = std::fs::read_to_string(&s.path).unwrap();
        let tags: Vec<_> = text
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()["record"].clone())
            .collect();
        let pos = tags.iter().position(|v| v == "call").unwrap();
        assert!(tags.iter().rposition(|v| v == "rewrite").unwrap() < pos);
        assert!(
            tags.iter().rposition(|v| v == "call").unwrap()
                < tags.iter().position(|v| v == "goal_anchor").unwrap()
        );
        assert_eq!(tags.last().unwrap(), "taint");
        let mut resumed = Session::read(&s.path).unwrap().convo;
        let before = resumed.messages.clone();
        resumed.messages.push(Message::user("again"));
        let (next, _) = agent_with(
            vec![
                assistant(vec![call("t0", "echo", json!({}))], StopReason::ToolUse),
                done(),
            ],
            PermissionMode::Allow,
        );
        next.run(&mut resumed, None).await.unwrap();
        s.record_run(&before, &resumed).unwrap();
        let all = rows(&s);
        assert_eq!(all.len(), first.len() + 1);
        assert_eq!(&all[..first.len()], first);
        assert_ne!(all.last().unwrap()["run_id"], first[0]["run_id"]);
        assert_eq!(all.last().unwrap()["batch"], 0);
    }
}
