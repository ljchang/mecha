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
        let dir = TestDir::new("brief-run");
        let store = Store::in_home(&dir);
        let key = Thread {
            account: "mint".into(),
            thread_id: "spruce".into(),
        };
        let brief = serde_json::from_value(json!({
            "deliverable":"reply","goes_to":{"addresses":[{"address":"a@example.test"}]},
            "preview":{"text":"{{count}} at {{where}}.","blanks":[{"name":"count","source":{"kind":"read","tool":"read_tiles"}},{"name":"where","source":{"kind":"owner"}}]},
            "steps":[{"by":"mecha","text":"Count tiles"}],"people_to_ask":[],
            "done_when":{"kind":"reply_sent","id":"spruce"}
        }))?;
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
    assert!(wait.reply.as_ref().unwrap().awaiting_send());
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
    assert!(!wait.reply.as_ref().unwrap().awaiting_send());
    assert!(wait.reply.as_ref().unwrap().problem().is_none());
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
    let f = Fixture::new()?;
    f.attempt(
        &f.session()?,
        "first",
        vec![
            fetch(),
            call("draft", "mail_reply", json!({"thread_id":"spruce"})),
        ],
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
    assert!(!item.confirmed(&sent));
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
    assert!(many
        .startable()
        .unwrap_err()
        .to_string()
        .contains("one person"));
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
        assert_eq!(item.recovery(store)?, Some(Recovery::Retry));
        let d = row
            .stage(&item, &Fake("mail_send"), route, agent.context())
            .await?;
        item.drafts.push(d.id.clone());
        if let Some(outcome) = outcome {
            store.begin_delivery(&d.id)?;
            assert_eq!(
                item.recovery(store)?,
                Some(Recovery::Uncertain(d.id.clone()))
            );
            assert!(item.supersede_request(store).is_err());
            store.reconcile_delivery(&d.id, outcome, "Checked Sent.", Actor::Owner)?;
            if outcome == DeliveryOutcome::Delivered {
                assert_eq!(item.recovery(store)?, Some(Recovery::Sent));
                assert!(item.supersede_request(store).is_err());
                item.runs.push(Run {
                    session_id: "fern".into(),
                    run_id: "next".into(),
                });
                assert_eq!(item.recovery(store)?, None);
                continue;
            }
        }
        assert_eq!(item.recovery(store)?, Some(Recovery::Retry));
        item.supersede_request(store)?;
        assert_eq!(store.item(&d.id)?.status, "rejected");
    }
    Ok(())
}

#[path = "measure_tests.rs"]
mod measure_tests;
