use super::*;
use crate::{
    config::{AgentConfig, PermissionMode},
    message::{Block, CompletionRequest, CompletionResponse, Message, StopReason},
    outbox::{MailReceipt, OutboxStore},
    provider::{Provider, StreamSink},
    session::{SessionKind, SessionMeta},
    testdir::TestDir,
    tool::{Capabilities, ModeApprover, Registry},
};
use async_trait::async_trait;

struct Script(Mutex<Vec<Block>>);
#[async_trait]
impl Provider for Script {
    fn local(&self) -> bool {
        true
    }
    fn id(&self) -> &str {
        "script"
    }
    fn default_model(&self) -> &str {
        "script"
    }
    async fn complete(
        &self,
        _: &CompletionRequest,
        _: Option<&StreamSink>,
    ) -> Result<CompletionResponse> {
        let block = self.0.lock().unwrap().remove(0);
        Ok(CompletionResponse {
            stop_reason: if matches!(block, Block::ToolUse { .. }) {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            },
            message: Message::assistant(vec![block]),
            usage: Default::default(),
            refusal: None,
            model: "script".into(),
            malformed_tool_args: 0,
        })
    }
}
struct Fake(&'static str);
#[async_trait]
impl Tool for Fake {
    fn name(&self) -> &str {
        self.0
    }
    fn description(&self) -> &str {
        "Fixture"
    }
    fn read_only(&self) -> bool {
        matches!(
            self.0,
            "http_fetch" | "read_tiles" | "mail_get_thread" | "mail_search" | "mail_attachment_get"
        )
    }
    fn capabilities(&self) -> Capabilities {
        if self.read_only() && self.0 != "http_fetch" {
            Capabilities::default().private().untrusted()
        } else {
            Capabilities::default().sends()
        }
    }
    fn effect(&self) -> Option<Effect> {
        Some(if self.0 == "mail_attachment_get" {
            Effect::Workspace
        } else {
            Effect::Read
        })
    }
    fn input_schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn mcp_server(&self) -> Option<&str> {
        Some("mint")
    }
    fn carried_files_arg(&self) -> Option<&'static str> {
        self.0.starts_with("mail_").then_some("attachments")
    }
    async fn call(&self, _: Value, _: &ToolCtx) -> Result<ToolOutput> {
        if self.0 == "mail_attachment_get" {
            return Ok(ToolOutput::ok("saved: attachments/fern.pdf").from_outside());
        }
        if self.0 == "mail_search" {
            return Ok(ToolOutput::ok("spruce, alder: fern.pdf").from_outside());
        }
        ensure!(
            matches!(self.0, "read_tiles" | "mail_get_thread"),
            "No direct send."
        );
        Ok(ToolOutput::ok("seven tiles").from_outside())
    }
}

struct Fixture {
    dir: TestDir,
    store: Store,
    item: Item,
}
impl Fixture {
    fn new() -> Result<Self> {
        Self::job(Deliverable::Reply)
    }

    fn job(kind: Deliverable) -> Result<Self> {
        let dir = TestDir::new("brief-run");
        let store = Store::in_home(&dir);
        let key = Thread {
            account: "mint".into(),
            thread_id: "spruce".into(),
        };
        let mut brief: Brief = serde_json::from_value(json!({
            "deliverable":"reply","goes_to":{"addresses":[{"address":"a@example.test"}]},
            "preview":{"text":"{{count}} at {{where}}.","blanks":[{"name":"count","source":{"kind":"read","tool":"read_tiles"}},{"name":"where","source":{"kind":"owner"}}]},
            "steps":[{"by":"mecha","text":"Count tiles"}],"people_to_ask":[],
            "done_when":{"kind":"reply_sent","id":"spruce"}
        }))?;
        if kind != Deliverable::Reply {
            brief.deliverable = kind;
            brief.done_when.id = "model-claim".into();
            brief.done_when.kind = match kind {
                Deliverable::Report => DoneKind::ReportSaved,
                Deliverable::Decision => DoneKind::DecisionRecorded,
                Deliverable::NewMessage => DoneKind::MessageSent,
                _ => unreachable!(),
            };
            if kind == Deliverable::NewMessage {
                brief.goes_to.as_mut().unwrap().subject = Some("Tiles".into());
            } else {
                brief.goes_to = None;
            }
        }
        store.record(
            &key,
            Act::Plan {
                session_id: "plan".into(),
                take: false,
            },
        )?;
        let proposal = store.record(
            &key,
            Act::Propose {
                session_id: "plan".into(),
                brief,
            },
        )?;
        store.record(&key, Act::AgreeUnder("tile-task".into()))?;
        let item = store.record(
            &key,
            Act::Agree {
                version: proposal.version(),
            },
        )?;
        Ok(Self { dir, store, item })
    }

    fn session(&self) -> Result<Session> {
        Session::create(
            &self.dir.join("sessions"),
            SessionMeta {
                id: Session::new_id(),
                created_at: chrono::Utc::now(),
                provider: "script".into(),
                model: "script".into(),
                workspace: self.dir.to_path_buf(),
                title: None,
                kind: Some(SessionKind::Task),
            },
        )
    }

    fn agent(&self, blocks: Vec<Block>) -> Result<Agent> {
        let mut registry = Registry::new();
        for name in [
            "http_fetch",
            "read_tiles",
            "mail_search",
            "mail_attachment_get",
            "mail_get_thread",
            "mail_send",
            "mail_reply",
            "mail_forward",
        ] {
            registry.insert(Arc::new(Fake(name)));
        }
        let mut agent = Agent::new(
            Box::new(Script(Mutex::new(blocks))),
            registry,
            Arc::new(ModeApprover {
                mode: PermissionMode::ReadOnly,
            }),
            ToolCtx {
                workspace: self.dir.to_path_buf(),
                ..Default::default()
            },
            AgentConfig::default(),
            None,
        )?;
        let route = OutboxRoute::new(
            OutboxStore::open(self.dir.join("outbox"))?,
            [
                "mail_send".into(),
                "mail_reply".into(),
                "mail_forward".into(),
            ],
            [],
        );
        route.task.set("tile-task".into()).unwrap();
        agent.set_outbox(Arc::new(route));
        Ok(agent)
    }

    async fn attempt(
        &self,
        session: &Session,
        run: &str,
        mut blocks: Vec<Block>,
    ) -> Result<Conversation> {
        blocks.push(Block::text("Done"));
        let mut agent = self.agent(blocks)?;
        let item = self.store.for_task("tile-task")?.unwrap();
        let mut convo = Conversation::new();
        agent
            .context()
            .outbox
            .as_ref()
            .unwrap()
            .set_session_id(&session.meta.id);
        Execution::install(
            &mut agent,
            self.store.clone(),
            &item,
            session,
            &mut convo,
            run,
            None,
        )?;
        convo.push(Message::user(item.opening()?));
        session.record_messages(&[], &convo.messages)?;
        let before = convo.messages.clone();
        let out = agent.run(&mut convo, None).await?;
        assert!(out.tool_calls[0].blocked);
        assert!(convo.taint.trifecta_armed());
        session.record_run(&before, &convo)?;
        let wire = std::fs::read_to_string(&session.path)?;
        assert!(wire.find("\"untrusted\":true").unwrap() < wire.find("Approved brief").unwrap());
        Ok(convo)
    }
}

fn call(id: &str, name: &str, input: Value) -> Block {
    Block::ToolUse {
        id: id.into(),
        name: name.into(),
        input,
    }
}
fn fetch() -> Block {
    call("first", "http_fetch", json!({"url":"https://test.invalid"}))
}

#[tokio::test]
async fn first_turn_blocks_fetch_with_no_planner_history() -> Result<()> {
    let f = Fixture::new()?;
    f.attempt(&f.session()?, "first", vec![fetch()]).await?;
    let item = f.store.for_task("tile-task")?.unwrap();
    assert_eq!(item.status, Status::Started);
    assert_eq!(item.runs[0].run_id, "first");
    Ok(())
}

#[tokio::test]
async fn wake_blocks_fetch_and_reads_an_earlier_record_after_rewrite() -> Result<()> {
    let f = Fixture::new()?;
    let first = f.session()?;
    f.attempt(
        &first,
        "first",
        vec![fetch(), call("tiles", "read_tiles", json!({}))],
    )
    .await?;
    first.append(&Record::Rewrite {
        messages: vec![Message::user("compacted")],
    })?;
    f.attempt(
        &f.session()?,
        "wake",
        vec![
            fetch(),
            call(
                "fill",
                "fill_blank",
                json!({"name":"count","value":"seven","call_id":"tiles"}),
            ),
            call(
                "reply",
                "mail_reply",
                json!({"thread_id":"spruce","body_markdown":"Guessed a place."}),
            ),
        ],
    )
    .await?;
    let out = OutboxStore::open(f.dir.join("outbox"))?.items_strict()?;
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].args["body_markdown"], "seven at {{where}}.");
    assert_eq!(out[0].args["account"], "mint");
    assert!(out[0]
        .work_review()
        .unwrap()
        .check(&out[0], Some(&json!({"to":["a@example.test"]})), &[])
        .is_err());
    Ok(())
}

#[tokio::test]
async fn missing_or_unreadable_mark_still_blocks_first_fetch_and_bad_item_stops() -> Result<()> {
    let f = Fixture::new()?;
    let path = f.store.path(&f.item.thread);
    for (n, mark) in [None, Some(json!("unknown")), Some(json!(false))]
        .into_iter()
        .enumerate()
    {
        let mut wire = serde_json::to_value(&f.item)?;
        wire.as_object_mut().unwrap().remove("armed");
        if let Some(mark) = mark {
            wire["armed"] = mark;
        }
        std::fs::write(&path, serde_json::to_vec(&wire)?)?;
        f.attempt(&f.session()?, &format!("run{n}"), vec![fetch()])
            .await?;
    }
    std::fs::write(&path, "{")?;
    assert!(f.store.for_task("tile-task").is_err());
    Ok(())
}

#[tokio::test]
async fn forward_is_refused_and_an_outside_message_is_one_approval() -> Result<()> {
    let f = Fixture::new()?;
    let send = json!({"to":"a@example.test","subject":"Ask","body_markdown":"Please check."});
    f.attempt(
        &f.session()?,
        "first",
        vec![
            fetch(),
            call("forward", "mail_forward", send.clone()),
            call("send", "mail_send", send.clone()),
            call("repeat", "mail_send", send),
        ],
    )
    .await?;
    let drafts = OutboxStore::open(f.dir.join("outbox"))?.items_strict()?;
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].tool, "mail_send");
    let w = drafts[0].work_review().unwrap();
    assert_eq!(w.outside, ["a@example.test"]);
    assert!(w.check(&drafts[0], None, &[]).is_err());
    assert_eq!(f.store.for_task("tile-task")?.unwrap().asks.len(), 1);
    Ok(())
}

#[test]
fn new_mail_checks_every_field_and_a_reply_requires_every_extra_address() -> Result<()> {
    let mut f = Fixture::new()?;
    let mut args = json!({"thread_id":"spruce"});
    let review = f.item.prepare("mail_reply", &mut args)?;
    args["body_markdown"] = json!("seven at noon");
    let mut draft = OutboxStore::open(f.dir.join("outbox"))?.stage(
        "mail_reply",
        OutboxKind::Message,
        args,
        f.item.taint(),
        Default::default(),
    )?;
    assert!(review.check(&draft, None, &[]).is_err());
    let list = json!({"to":["a@example.test","b@example.test"],"cc":["c@example.test"]});
    let approvals = ["b@example.test".into(), "c@example.test".into()];
    assert!(review.check(&draft, Some(&list), &approvals[..1]).is_err());
    review.check(&draft, Some(&list), &approvals)?;
    draft.args["recipients"] = json!({"to":["a@example.test"]});
    assert!(review.check(&draft, Some(&list), &approvals).is_err());
    let b = f.item.approved.as_mut().unwrap();
    b.deliverable = Deliverable::NewMessage;
    b.goes_to.as_mut().unwrap().subject = Some("Count".into());
    for key in ["to", "cc", "bcc"] {
        let mut args = json!({"to":"A@example.test"});
        assert!(f.item.prepare("mail_send", &mut args)?.outside.is_empty());
        args[key] = json!("other@example.test");
        assert_eq!(
            f.item.prepare("mail_send", &mut args)?.outside,
            ["other@example.test"]
        );
    }
    Ok(())
}

#[tokio::test]
async fn request_is_harness_mail_with_exact_arguments_and_a_real_reply_wait() -> Result<()> {
    let f = Fixture::new()?;
    let agent = f.agent(vec![])?;
    let route = agent.context().outbox.as_ref().unwrap();
    route.set_session_id("pine");
    let row: Request = serde_json::from_value(
        json!({"id":"venue","to":{"address":"room@example.test"},"subject":"Place","body":"Which room?","attachments":[]}),
    )?;
    let account = &f.item.thread.account;
    let draft = row
        .stage(&f.item, &Fake("mail_send"), route, agent.context())
        .await?;
    assert_eq!(
        draft.args,
        json!({"to":"room@example.test","subject":"Place","account":"mint","body_markdown":"Which room?"})
    );
    row.check_draft(account, &draft)?;
    let mut changed = draft.clone();
    changed.args_before["bcc"] = json!("else@example.test");
    assert!(row.check_draft(account, &changed).is_err());
    for (key, value) in [
        ("subject", json!("Changed")),
        ("body_markdown", json!("Changed")),
        ("to", json!("other@example.test")),
        ("attachments", json!(["x"])),
        ("bcc", json!("b@example.test")),
    ] {
        let mut altered = draft.clone();
        altered.args[key] = value;
        assert!(row.check_draft(account, &altered).is_err());
    }
    let mail = crate::wait::MailRoute::for_run(route, agent.registry(), None).unwrap();
    let mut wait =
        crate::wait::Wait::planned_request("tile-task", "pine", &mail, &draft.id, &row.to.address)?;
    assert!(wait.due_at().is_none());
    route.store.begin_delivery(&draft.id)?;
    let sent = route.store.resolve_with_receipt(
        &draft.id,
        "sent",
        None,
        None,
        crate::closure::Actor::Owner,
        Some(MailReceipt {
            account: "mint".into(),
            thread_id: "elm".into(),
            message_id: "ask".into(),
            recipients: vec![row.to.address.clone()],
        }),
    )?;
    wait.refresh_release("tile-task");
    assert!(wait.due_at().is_some());
    assert!(wait.line().contains("Waiting for"));
    assert!(!f.item.confirmed(&sent));
    Ok(())
}

#[tokio::test]
async fn own_thread_and_owner_blanks_do_not_accept_recorded_calls() -> Result<()> {
    let f = Fixture::new()?;
    let mut wire = serde_json::to_value(&f.item)?;
    for key in ["approved", "proposed"] {
        wire[key]["preview"]["blanks"][0]["source"]["tool"] = json!("mail_get_thread");
    }
    std::fs::write(f.store.path(&f.item.thread), serde_json::to_vec(&wire)?)?;
    f.attempt(
        &f.session()?,
        "first",
        vec![
            fetch(),
            call(
                "mail",
                "mail_get_thread",
                json!({"account":"mint","thread_id":"spruce"}),
            ),
            call(
                "fill",
                "fill_blank",
                json!({"name":"count","value":"seven","call_id":"mail"}),
            ),
            call(
                "guess",
                "fill_blank",
                json!({"name":"where","value":"tiles","call_id":"mail"}),
            ),
            call(
                "draft",
                "mail_reply",
                json!({"thread_id":"spruce","body_markdown":"seven at tiles."}),
            ),
        ],
    )
    .await?;
    let out = OutboxStore::open(f.dir.join("outbox"))?.items_strict()?;
    assert_eq!(out[0].args["body_markdown"], "{{count}} at {{where}}.");
    Ok(())
}

#[tokio::test]
async fn only_a_confirmed_deliverable_on_the_approved_account_and_thread_counts() -> Result<()> {
    for (kind, tool, args) in [
        (
            Deliverable::Reply,
            "mail_reply",
            json!({"thread_id":"spruce"}),
        ),
        (
            Deliverable::NewMessage,
            "mail_send",
            json!({"to":"a@example.test"}),
        ),
    ] {
        let f = Fixture::job(kind)?;
        f.attempt(
            &f.session()?,
            "first",
            vec![fetch(), call("draft", tool, args)],
        )
        .await?;
        let store = OutboxStore::open(f.dir.join("outbox"))?;
        let mut draft = store.items_strict()?.remove(0);
        let item = f.store.for_task("tile-task")?.unwrap();
        assert!(!item.confirmed(&draft));
        draft.args["body_markdown"] = json!("seven at noon.");
        let receipt = MailReceipt {
            account: "mint".into(),
            thread_id: "spruce".into(),
            message_id: "leaf".into(),
            recipients: vec!["a@example.test".into()],
        };
        draft.status = "sent".into();
        draft.mail_receipt = Some(receipt.clone());
        assert!(!item.confirmed(&draft));
        let owner = crate::closure::Actor::Owner;
        store.update_args(&draft.id, draft.args, owner)?;
        store.begin_delivery(&draft.id)?;
        let mut sent =
            store.resolve_with_receipt(&draft.id, "sent", None, None, owner, Some(receipt))?;
        assert!(item.confirmed(&sent));
        sent.mail_receipt.as_mut().unwrap().account = "another".into();
        assert!(!item.confirmed(&sent));
        sent.mail_receipt.as_mut().unwrap().account = "mint".into();
        sent.mail_receipt.as_mut().unwrap().thread_id = "other".into();
        assert_eq!(item.confirmed(&sent), kind == Deliverable::NewMessage);
        sent.mail_receipt.as_mut().unwrap().recipients.clear();
        assert!(!item.confirmed(&sent));
        assert!(f.store.local_delivery(&item)?.is_none());
    }
    Ok(())
}

#[test]
fn a_saved_agreement_allows_only_the_named_owner_fill_before_start() -> Result<()> {
    let f = Fixture::new()?;
    let supply = |name: &str| Act::OwnerFill {
        version: f.item.version(),
        name: name.into(),
        value: "Orchard".into(),
    };
    assert!(f.store.record(&f.item.thread, supply("count")).is_err());
    let ready = f.store.record(&f.item.thread, supply("where"))?;
    assert_eq!(ready.startable()?.preview.text, "{{count}} at Orchard.");
    assert!(f.store.record(&f.item.thread, supply("where")).is_err());
    let mut many = ready;
    let person = |id: &str| {
        serde_json::from_value::<Request>(json!({
            "id":id,"to":{"address":format!("{id}@example.test")},
            "subject":"Place","body":"Which room?","attachments":[]
        }))
        .unwrap()
    };
    many.approved.as_mut().unwrap().people_to_ask = vec![person("oak"), person("elm")];
    assert_eq!(many.startable()?.people_to_ask.len(), 2);
    Ok(())
}

#[test]
fn only_known_read_families_substitute_and_refusals_give_directions() -> Result<()> {
    let mut f = Fixture::new()?;
    f.item.runs.push(Run {
        session_id: "studio".into(),
        run_id: "leaf".into(),
    });
    let mut blank = f.item.brief().unwrap().preview.blanks[0].clone();
    let pairs = [
        ("mail_search", "mail__mail_get_thread"),
        ("calendar_list", "calendar_freebusy"),
        ("docs_list", "sheets_read"),
        ("kg_search", "kg_entity"),
        ("fs_list", "document_read"),
        ("web_search", "web_open"),
    ];
    for (expected, _) in pairs {
        blank.source = Source::Read {
            tool: expected.into(),
        };
        for (family, tool) in pairs {
            let result = f.item.verify_fill(
                &blank,
                &Fill {
                    source: &Source::Tool {
                        session_id: "studio".into(),
                        call_id: "call".into(),
                    },
                    text: "seven",
                },
                &|_, _| {
                    Some(Recorded::Call {
                        tool,
                        text: "seven",
                        holds_own_thread: false,
                        run_id: Some("leaf"),
                        effect: EffectClass::Read,
                    })
                },
            );
            if family == expected {
                assert_eq!(result, Ok(()));
            } else {
                assert_eq!(result, Err(Reason::WrongTool));
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_search_that_includes_the_sender_needs_a_separate_attachment_read() -> Result<()> {
    let f = Fixture::new()?;
    let mut wire = serde_json::to_value(&f.item)?;
    for field in ["approved", "proposed"] {
        wire[field]["preview"]["blanks"][0]["source"]["tool"] = json!("mail_search");
    }
    std::fs::write(f.store.path(&f.item.thread), serde_json::to_vec(&wire)?)?;
    let fill = |id: &str, source: &str| {
        call(
            id,
            "fill_blank",
            json!({"name":"count","value":"fern.pdf","call_id":source}),
        )
    };
    let attach = |id: &str, thread: &str| {
        call(
            id,
            "mail_attachment_get",
            json!({"thread_id":thread,"attachment":1}),
        )
    };
    let c = f
        .attempt(
            &f.session()?,
            "leaf",
            vec![
                fetch(),
                call("query", "mail_search", json!({"query":"fern"})),
                fill("mixed", "query"),
                attach("own", "spruce"),
                fill("self", "own"),
                attach("paper", "alder"),
                fill("other", "paper"),
                call("draft", "mail_reply", json!({"thread_id":"spruce"})),
            ],
        )
        .await?;
    let wire = serde_json::to_string(&c.messages)?;
    assert!(wire.contains("has call_id paper"), "{wire}");
    assert_eq!(
        wire.matches("Open the other thread and use that call.")
            .count(),
        2
    );
    let d = OutboxStore::open(f.dir.join("outbox"))?
        .items_strict()?
        .remove(0);
    assert_eq!(d.args["body_markdown"], "fern.pdf at {{where}}.", "{wire}");
    assert_eq!(
        serde_json::to_value(d.work_review())?["located"],
        json!(["fern.pdf"])
    );
    for word in ["mail_attachment_get", "attachments", "file name"] {
        assert!(f.item.opening()?.contains(word));
    }
    Ok(())
}

#[test]
fn a_fill_cannot_create_a_second_substitution_and_goes_to_controls_reply_all() -> Result<()> {
    let mut f = Fixture::new()?;
    f.item.fills.insert("a".into(), "{".into());
    f.item.fills.insert("b".into(), "wrong".into());
    assert_eq!(f.item.rendered("{{a}}{b}} {{b}}"), "{{b}} wrong");
    for all in [false, true] {
        let mut args = json!({"thread_id":"spruce","reply_all":!all,"from_only":true});
        f.item.prepare("mail_reply", &mut args)?;
        assert_eq!(args["reply_all"], all);
        assert_eq!(args["from_only"], false);
        f.item
            .approved
            .as_mut()
            .unwrap()
            .goes_to
            .as_mut()
            .unwrap()
            .addresses
            .push(Address {
                address: "b@example.test".into(),
                display_name: None,
            });
    }
    Ok(())
}

#[tokio::test]
async fn a_request_can_only_be_replaced_when_known_unsent() -> Result<()> {
    use crate::{closure::Actor, outbox::DeliveryOutcome};
    for outcome in [
        None,
        Some(DeliveryOutcome::NotDelivered),
        Some(DeliveryOutcome::Delivered),
    ] {
        let f = Fixture::new()?;
        let agent = f.agent(vec![])?;
        let route = agent.context().outbox.as_ref().unwrap();
        route.set_session_id("pine");
        let row: Request = serde_json::from_value(
            json!({"id":"room","to":{"address":"elm@example.test"},"subject":"Room","body":"Which room?","attachments":[]}),
        )?;
        let mut item = f.item;
        item.approved
            .as_mut()
            .unwrap()
            .people_to_ask
            .push(row.clone());
        item.status = Status::Started;
        item.runs.push(Run {
            session_id: "pine".into(),
            run_id: "leaf".into(),
        });
        let store = &route.store;
        assert_eq!(item.recovery(store)?.map(|(_, r)| r), Some(Recovery::Retry));
        let d = row
            .stage(&item, &Fake("mail_send"), route, agent.context())
            .await?;
        item.drafts.push(d.id.clone());
        if let Some(outcome) = outcome {
            store.begin_delivery(&d.id)?;
            assert_eq!(
                item.recovery(store)?.map(|(_, r)| r),
                Some(Recovery::Uncertain(d.id.clone()))
            );
            assert!(item.supersede_request(store, &row).is_err());
            store.reconcile_delivery(&d.id, outcome, "Checked Sent.", Actor::Owner)?;
            if outcome == DeliveryOutcome::Delivered {
                assert_eq!(item.recovery(store)?.map(|(_, r)| r), Some(Recovery::Sent));
                assert!(item.supersede_request(store, &row).is_err());
                item.without.insert(row.id.clone());
                item.runs.push(Run {
                    session_id: "fern".into(),
                    run_id: "next".into(),
                });
                assert_eq!(item.recovery(store)?.map(|(_, r)| r), None);
                continue;
            }
        }
        assert_eq!(item.recovery(store)?.map(|(_, r)| r), Some(Recovery::Retry));
        item.supersede_request(store, &row)?;
        assert_eq!(store.item(&d.id)?.status, "rejected");
    }
    Ok(())
}

#[path = "measure_tests.rs"]
mod measure_tests;

fn person(id: &str) -> Request {
    serde_json::from_value(json!({
        "id":id,"to":{"address":format!("{id}@example.test"),"display_name":id},
        "subject":id,"body":format!("Which room, {id}?"),"attachments":[]
    }))
    .unwrap()
}

#[tokio::test]
async fn several_requests_recover_only_the_failed_row_even_before_the_thread_was_saved(
) -> Result<()> {
    use crate::{closure::Actor, outbox::DeliveryOutcome};
    for failed in 0..3 {
        let mut f = Fixture::new()?;
        let agent = f.agent(vec![])?;
        let route = agent.context().outbox.as_ref().unwrap();
        route.set_session_id("pine");
        let rows = ["Ana", "Bo", "Cy"].map(person);
        f.item.approved.as_mut().unwrap().people_to_ask = rows.to_vec();
        f.item.status = Status::Started;
        f.item.runs.push(Run {
            session_id: "pine".into(),
            run_id: "leaf".into(),
        });
        assert_eq!(f.item.startable()?.people_to_ask.len(), 3);
        let out = &route.store;
        for (i, row) in rows.iter().enumerate() {
            let d = row
                .stage(&f.item, &Fake("mail_send"), route, agent.context())
                .await?;
            assert_eq!(d.args, row.arguments("mint"));
            assert!(rows[(i + 1) % 3].check_draft("mint", &d).is_err());
            let mut extra = d.clone();
            extra.args["bcc"] = json!("extra@example.test");
            extra.args_before = extra.args.clone();
            assert!(row.check_draft("mint", &extra).is_err());
            f.item.drafts.push(d.id.clone());
            out.begin_delivery(&d.id)?;
            if i != failed {
                out.resolve_with_receipt(
                    &d.id,
                    "sent",
                    None,
                    None,
                    Actor::Owner,
                    Some(MailReceipt {
                        account: "mint".into(),
                        thread_id: format!("t{i}"),
                        message_id: format!("m{i}"),
                        recipients: vec![row.to.address.clone()],
                    }),
                )?;
                // Crash after the durable receipt but before Act::Outreach.
            }
        }
        let id = &f.item.drafts[failed];
        assert_eq!(
            f.item.recovery(out)?.map(|(r, reason)| {
                assert_eq!(r.id, rows[failed].id);
                reason
            }),
            Some(Recovery::Uncertain(id.clone()))
        );
        assert!(f.item.supersede_request(out, &rows[failed]).is_err());
        out.reconcile_delivery(
            id,
            DeliveryOutcome::NotDelivered,
            "Checked Sent.",
            Actor::Owner,
        )?;
        assert_eq!(
            f.item.recovery(out)?.map(|(r, reason)| {
                assert_eq!(r.id, rows[failed].id);
                reason
            }),
            Some(Recovery::Retry)
        );
        f.item.supersede_request(out, &rows[failed])?;
        for (i, id) in f.item.drafts.iter().enumerate() {
            assert_eq!(
                out.item(id)?.status,
                if i == failed { "rejected" } else { "sent" }
            );
        }
        std::fs::write(out.root().join(format!("{id}.json")), b"{")?;
        assert!(f.item.recovery(out).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn several_requests_block_the_preview_and_only_the_named_answer_fills_it() -> Result<()> {
    let f = Fixture::new()?;
    let mut wire = serde_json::to_value(&f.item)?;
    for key in ["approved", "proposed"] {
        wire[key]["people_to_ask"] = json!([person("Ana"), person("Bo")]);
        wire[key]["preview"]["blanks"][0]["source"] = json!({"kind":"outreach","request_id":"Bo"});
    }
    std::fs::write(f.store.path(&f.item.thread), serde_json::to_vec(&wire)?)?;
    let key = &f.item.thread;
    f.store.record(
        key,
        Act::Run(Run {
            session_id: "pine".into(),
            run_id: "leaf".into(),
        }),
    )?;
    Session::create(
        &f.dir.join("sessions"),
        SessionMeta {
            id: "pine".into(),
            ..f.session()?.meta.clone()
        },
    )?;
    let thread = |name: &str| Thread {
        account: "mint".into(),
        thread_id: format!("thread-{name}"),
    };
    for name in ["Ana", "Bo"] {
        f.store.record(
            key,
            Act::Outreach {
                request_id: name.into(),
                thread: thread(name),
            },
        )?;
    }
    let mut item = f.store.record(
        key,
        Act::Answer {
            thread: thread("Ana"),
            message: "one".into(),
        },
    )?;
    let reply = || json!({"thread_id":"spruce"});
    assert!(item.prepare("mail_reply", &mut reply()).is_err());
    assert!(item.opening()?.contains("Ana answered. Waiting for Bo."));

    item.without.insert("Bo".into());
    let mut args = reply();
    let review = item.prepare("mail_reply", &mut args)?;
    assert!(args["body_markdown"]
        .as_str()
        .unwrap()
        .contains("{{count}}"));
    assert!(review
        .check_blanks(args["body_markdown"].as_str().unwrap())
        .is_err());
    f.store.record(
        key,
        Act::Answer {
            thread: thread("Bo"),
            message: "two".into(),
        },
    )?;
    let session = f.session()?;
    for (n, who, answer, ok) in [
        ("first", "Ana", "one", false),
        ("second", "Bo", "one", false),
        ("third", "Bo", "two", true),
    ] {
        f.attempt(
            &session,
            n,
            vec![
                fetch(),
                call(
                    n,
                    "mail_get_thread",
                    json!({"account":"mint","thread_id":thread(who).thread_id,"answer_id":answer}),
                ),
                call(
                    &format!("fill-{n}"),
                    "fill_blank",
                    json!({"name":"count","value":"seven","call_id":n}),
                ),
            ],
        )
        .await?;
        assert_eq!(f.store.get(key)?.unwrap().fills.contains_key("count"), ok);
    }
    Ok(())
}

#[tokio::test]
async fn several_requests_end_with_the_brief_or_its_planning_session() -> Result<()> {
    use crate::workflow::{Workflow, WorkflowStore};
    for action in ["drop", "task", "plan", "run"] {
        let f = Fixture::new()?;
        let now = chrono::Utc::now();
        f.store.record(
            &f.item.thread,
            Act::Run(Run {
                session_id: "pine".into(),
                run_id: "one".into(),
            }),
        )?;
        let flows = WorkflowStore::at(f.dir.join("workflows"));
        let mut w = Workflow::new("tile-task".into(), "Tiles".into(), f.dir.to_path_buf(), now);
        w.task_id = Some(w.id.clone());
        w.session_id = Some("pine".into());
        w.state = "waiting".into();
        let rows=["Ana","Bo"].map(|name|json!({
            "draft":name,"request":name,"item":f.item.item_id,"name":name,"since":now,"deadline":now,
            "reply":{"from":format!("{name}@example.test"),"days":5,"root":f.dir.join("outbox"),"server":"mail","release":"pending"},
            "problems":0,"without":false
        }));
        w.wait = Some(serde_json::from_value(
            json!({"id":"wait","kind":"reply","what":"Ana","then":"Read","session":"pine","state":"waiting","since":now,"deadline":now,"outreach":rows}),
        )?);
        flows.create(w)?;
        match action {
            "drop" => {
                f.store.apply(&f.item.thread, Act::DropTask, None).await?;
            }
            "task" => {
                f.store.forget_task("tile-task")?;
            }
            _ => {
                f.store
                    .forget_session(if action == "plan" { "plan" } else { "pine" }, &[], &[])?;
            }
        }
        assert!(flows.get("tile-task")?.wait.is_none(), "{action}");
    }
    Ok(())
}

#[test]
fn only_a_changed_finished_report_from_this_run_can_bind() -> Result<()> {
    use crate::agent::StopCause;
    use std::{fs, os::unix::fs::symlink};
    let f = Fixture::job(Deliverable::Report)?;
    let folder = f.dir.join("work/tile-task");
    fs::create_dir_all(&folder)?;
    let file = folder.join(REPORT_FILE);
    let session = f.session()?;
    let begin = || -> Result<Report> {
        let mut agent = f.agent(vec![])?;
        agent.ctx_mut().workspace = folder.clone();
        let item = f.store.for_task("tile-task")?.unwrap();
        assert!(item.opening()?.contains("report.md"));
        Ok(Execution::install(
            &mut agent,
            f.store.clone(),
            &item,
            &session,
            &mut Conversation::new(),
            &Session::new_id(),
            None,
        )?
        .unwrap())
    };
    let done = StopCause::Completed;
    assert!(begin()?.finish(done)?.is_none());
    for bytes in [
        vec![],
        b"   \n".to_vec(),
        vec![255],
        vec![b'a'; 1024 * 1024 + 1],
        b"See {{ Other }}.".to_vec(),
    ] {
        let run = begin()?;
        fs::write(&file, bytes)?;
        assert!(run.finish(done)?.is_none());
    }
    fs::remove_file(&file)?;
    let run = begin()?;
    fs::create_dir(&file)?;
    assert!(run.finish(done)?.is_none());
    fs::remove_dir(&file)?;
    for target in [f.dir.join("outside"), folder.join("inside")] {
        let run = begin()?;
        fs::write(&target, "Seven tiles")?;
        symlink(target, &file)?;
        assert!(run.finish(done)?.is_none());
        fs::remove_file(&file)?;
    }
    let run = begin()?;
    fs::write(&file, "Old")?;
    assert!(run.finish(StopCause::Stopped)?.is_none());
    let run = begin()?;
    fs::write(&file, "Old")?;
    assert!(run.finish(done)?.is_none());
    let old = f.store.for_task("tile-task")?.unwrap();
    let wire = serde_json::to_value(&old)?;
    assert!(wire.get("report_sha256").is_none() && wire.get("decision_question").is_none());
    let old: Item = serde_json::from_value(wire)?;
    assert!(!old.ended() && f.store.local_delivery(&old)?.is_none());
    let stale = begin()?;
    let run = begin()?;
    fs::write(&file, "Seven tiles")?;
    assert!(stale.finish(done).is_err());
    run.finish(done)?.unwrap();
    let saved = f.store.for_task("tile-task")?.unwrap();
    let id = f.store.local_delivery(&saved)?.unwrap();
    assert!(crate::carried::is_sha256(id));
    assert_eq!(f.store.report(&saved)?, b"Seven tiles");
    assert!(f.store.bind_delivery(&saved, "model-claim").is_err());
    let end = f.store.bind_delivery(&saved, id)?;
    assert!(end.ended() && f.store.local_delivery(&end)?.is_none());
    assert_eq!(
        f.store.bind_delivery(&saved, id)?.deliverable_id.as_deref(),
        Some(id)
    );
    fs::write(&file, "Other")?;
    assert!(f.store.report(&end).is_err());
    let next = f.store.record(
        &end.thread,
        Act::Plan {
            session_id: "next".into(),
            take: false,
        },
    )?;
    assert!(!next.ended() && next.report_sha256.is_none());
    assert!(f.store.bind_delivery(&saved, id).is_err());
    Ok(())
}

#[tokio::test]
async fn only_the_parked_decision_accepts_the_owners_answer() -> Result<()> {
    use crate::questions::{ParkingAsker, QuestionStore};
    for action in ["dismiss", "abandon", "answer", "drop"] {
        let f = Fixture::job(Deliverable::Decision)?;
        let session = f.session()?;
        let questions = Arc::new(QuestionStore::open(f.dir.join("questions"))?);
        let asker = Arc::new(ParkingAsker::new(
            questions.clone(),
            &session.meta.id,
            f.item.task_id.clone(),
        ));
        let mut agent = f.agent(vec![])?;
        Execution::install(
            &mut agent,
            f.store.clone(),
            &f.item,
            &session,
            &mut Conversation::new(),
            "run",
            Some(&asker),
        )?;
        let ask = agent.registry().get("ask_decision").unwrap().clone();
        let options = vec!["Blue".to_string(), "Gold".to_string()];
        let input = json!({"question":"Which tile?", "options":options});
        let side = || {
            questions.park(
                "Your answer ends this job. Which tile?",
                options.clone(),
                &session.meta.id,
                f.item.task_id.clone(),
                None,
                f.item.taint(),
                None,
            )
        };
        let before = side()?;
        assert!(!ask.call(input.clone(), agent.ctx()).await?.is_error);
        assert!(ask.call(input, agent.ctx()).await?.is_error);
        assert_eq!(asker.parked().len(), 1);
        let id = &asker.parked()[0];
        let after = side()?;
        let item = f.store.for_task("tile-task")?.unwrap();
        assert_eq!(item.decision_question.as_ref(), Some(id));
        assert!(f.store.bind_delivery(&item, id).is_err());
        for q in [before, after] {
            assert!(!item.asks_decision(&questions.answer(&q.id, "Blue")?));
            assert!(f.store.local_delivery(&item)?.is_none());
        }
        match action {
            "dismiss" => {
                questions.dismiss(id)?;
            }
            "abandon" => {
                questions.abandon(id)?;
            }
            "drop" => {
                questions.answer(id, "Gold")?;
                f.store.record(&item.thread, Act::DropTask)?;
                assert!(f.store.bind_delivery(&item, id).is_err());
            }
            _ => {
                questions.answer(id, "Gold")?;
                let saved = f.store.local_delivery(&item)?.unwrap();
                assert_eq!(saved, id);
                assert!(f.store.bind_delivery(&item, saved)?.ended());
                continue;
            }
        }
        let current = f.store.get(&item.thread)?.unwrap();
        assert!(current.deliverable_id.is_none() && f.store.local_delivery(&current)?.is_none());
    }
    Ok(())
}
