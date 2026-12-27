use super::*;
use crate::{forget, outbox::OutboxStore, testdir::TestDir};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

fn key(account: &str) -> Thread {
    Thread {
        account: account.into(),
        thread_id: "thread/7".into(),
    }
}
fn make() -> Act {
    Act::Make {
        shape: Shape::ReachSomeone,
        task_id: Some("task-7".into()),
    }
}
fn brief() -> Brief {
    serde_json::from_value(json!({
        "deliverable":"reply", "goes_to":{"addresses":[{"address":"desk@example.test"}]},
        "preview":{"text":"We counted {{count}} at {{place}}.",
            "blanks":[{"name":"count","source":{"kind":"tool","session_id":"plan-7","call_id":"tool-7"}},
                      {"name":"place","source":{"kind":"outreach","request_id":"row-1"}}]},
        "steps":[{"text":"Count tiles","by":"mecha"},{"text":"Wait for the location","by":"wait"},{"text":"Check","by":"owner"}],
        "people_to_ask":[{"id":"row-1","to":{"address":"room@example.test","display_name":"Stores"},
            "subject":"Location","body":"Where is the crate?",
            "attachments":[{"path":"plans/grid.txt","name":"grid.txt","size":42,"mime_type":"text/plain","sha256":"a".repeat(64)}]}],
        "done_when":{"kind":"reply_sent","id":"thread/7"}
    })).unwrap()
}
fn propose(b: Brief) -> Act {
    Act::Propose {
        session_id: "plan-7".into(),
        brief: b,
    }
}
async fn proposed(store: &Store) -> Item {
    let k = key("blue");
    for act in [make(), Act::DrawOpenThread, Act::Take] {
        store.apply(&k, act, None).await.unwrap();
    }
    store.apply(&k, propose(brief()), None).await.unwrap()
}

#[tokio::test]
async fn each_act_once_and_no_backward_moves() -> Result<()> {
    let dir = TestDir::new("work-acts");
    let store = Store::in_home(&dir);
    let k = key("blue");
    let unseen = key("red");
    let mut other = make();
    if let Act::Make { task_id, .. } = &mut other {
        *task_id = None;
    }
    store.apply(&unseen, other, None).await?;
    let expired = store.apply(&unseen, Act::ThreadActedOn, None).await?;
    assert_eq!(
        expired.pending.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [EventKind::OfferMade, EventKind::OfferExpired]
    );
    assert!(store
        .apply(&unseen, Act::DrawOpenThread, None)
        .await
        .is_err());
    store.apply(&k, make(), None).await?;
    assert!(store.apply(&k, Act::Take, None).await.is_err());
    assert!(store.apply(&k, Act::Decline, None).await.is_err());
    assert!(store.apply(&k, propose(brief()), None).await.is_err());
    let first = proposed(&store).await;
    assert_ne!(expired.item_id, first.item_id);
    assert_eq!(first.pending_count(), 4);
    assert!(first.warned);
    assert_eq!(
        store
            .apply(&k, propose(brief()), None)
            .await?
            .pending_count(),
        4
    );
    let mut changed = brief();
    changed.steps[0].text = "Count crates".into();
    changed.people_to_ask[0].to.display_name = Some("Warehouse".into());
    changed.goes_to.as_mut().unwrap().addresses[0].address = "other@example.test".into();
    for _ in 0..2 {
        let item = store.apply(&k, Act::Approve(changed.clone()), None).await?;
        assert_eq!(item.status, Status::Approved);
        assert_eq!(item.changed_fields, [Field::GoesTo, Field::Steps]);
        assert_eq!(item.pending_count(), 5);
        assert_eq!(
            item.pending.last().unwrap().changed_fields.as_ref(),
            Some(&item.changed_fields)
        );
        assert_eq!(item.proposed.unwrap(), brief());
        assert_eq!(item.approved.unwrap(), changed);
    }
    for act in [
        Act::DrawOpenThread,
        Act::Decline,
        propose(brief()),
        Act::Approve(brief()),
        Act::AnswerAsk("q-1".into()),
    ] {
        assert!(store.apply(&k, act, None).await.is_err());
    }
    for _ in 0..2 {
        store.apply(&k, Act::RaiseAsk("q-1".into()), None).await?;
    }
    for _ in 0..2 {
        assert_eq!(
            store
                .apply(&k, Act::AnswerAsk("q-1".into()), None)
                .await?
                .pending_count(),
            7
        );
    }
    assert!(store
        .apply(&k, Act::RaiseAsk("q-1".into()), None)
        .await
        .is_err());
    let item = store.apply(&k, Act::ThreadActedOn, None).await?;
    assert_eq!(item.offer, Offer::Expired);
    assert_eq!(
        item.approved.as_ref(),
        Some(&changed),
        "an agreed brief stays"
    );
    assert_eq!(
        store
            .apply(&k, Act::ThreadActedOn, None)
            .await?
            .pending_count(),
        8
    );
    Ok(())
}

#[tokio::test]
async fn only_the_planning_conversation_can_revise_until_agreement() -> Result<()> {
    let dir = TestDir::new("work-revisions");
    let store = Store::in_home(&dir);
    let k = key("blue");
    let original = proposed(&store).await;
    let first = &original.pending[3];
    assert_eq!(first.kind, EventKind::BriefProposed);
    let mut old = serde_json::to_value(&original)?;
    old.as_object_mut().unwrap().remove("revisions");
    assert_eq!(serde_json::from_value::<Item>(old)?.revisions, 0);

    let mut plan = brief();
    for n in 1..=2 {
        plan.steps[0].text = format!("Count tiles in room {n}");
        let revised = store.apply(&k, propose(plan.clone()), None).await?;
        assert_eq!(revised.revisions, n);
        assert_eq!(revised.proposed.as_ref(), Some(&plan));
        assert_eq!(revised.pending_count(), 4);
        assert_eq!(revised.pending[3].event_id, first.event_id);
        let path = store.path(&k);
        use std::os::unix::fs::MetadataExt;
        let before = fs::read(&path)?;
        let inode = fs::metadata(&path)?.ino();
        let replay = store.apply(&k, propose(plan.clone()), None).await?;
        assert_eq!(replay.revisions, n);
        assert_eq!(fs::metadata(&path)?.ino(), inode);
        let mut unsafe_label = plan.clone();
        unsafe_label.people_to_ask[0].to.display_name = Some("a\u{202e}".into());
        for act in [
            propose(unsafe_label),
            Act::Propose {
                session_id: "other-plan".into(),
                brief: plan.clone(),
            },
            Act::Propose {
                session_id: "other-plan".into(),
                brief: brief(),
            },
        ] {
            assert!(store.apply(&k, act, None).await.is_err());
        }
        assert_eq!(fs::read(&path)?, before);
    }
    let mut edit = plan.clone();
    edit.preview.text.push('!');
    let agreed = store.apply(&k, Act::Approve(edit), None).await?;
    assert_eq!(agreed.proposed, Some(plan.clone()));
    assert_eq!(agreed.changed_fields, [Field::Preview]);
    assert_eq!(agreed.pending_count(), 5);
    for late in [plan, brief()] {
        assert!(store.apply(&k, propose(late), None).await.is_err());
    }
    assert_eq!(store.get(&k)?.unwrap().revisions, 2);
    Ok(())
}

#[tokio::test]
async fn four_hundred_characters_fit_and_refusals_name_the_field_and_limit() -> Result<()> {
    let dir = TestDir::new("work-length");
    let store = Store::in_home(&dir);
    let k = key("blue");
    proposed(&store).await;
    let mut plan = brief();
    plan.steps[0].text = "木".repeat(400);
    store.apply(&k, propose(plan.clone()), None).await?;
    let check = |bad: Brief, field: &str, limit: &str| {
        let message = bad.validate(&k).unwrap_err().to_string();
        assert!(
            message.contains(field) && message.contains(limit),
            "{message}"
        );
    };
    let mut bad = plan.clone();
    bad.steps[0].text.push('木');
    check(bad.clone(), "steps[0].text", "400");
    assert!(store.apply(&k, propose(bad), None).await.is_err());
    let mut bad = plan.clone();
    bad.people_to_ask[0].to.address = format!("{}@t.test", "a".repeat(248));
    check(bad, "people_to_ask[0].to.address", "254");
    let mut bad = plan.clone();
    bad.people_to_ask[0].attachments[0].name = "x".repeat(121);
    check(bad, "attachments[0].name", "120");
    let mut bad = plan.clone();
    bad.people_to_ask[0].attachments[0].sha256.push('0');
    check(bad, "attachments[0].sha256", "64");
    let mut bad = plan.clone();
    bad.preview.blanks[0].source = Source::Outreach {
        request_id: "a".repeat(65),
    };
    check(bad, "request_id", "64");
    let agreed = store.apply(&k, Act::Approve(plan), None).await?;
    assert_eq!(agreed.revisions, 1);
    Ok(())
}

#[tokio::test]
async fn decline_is_a_button_and_a_started_fixture_survives_dismissal() -> Result<()> {
    let dir = TestDir::new("work-drop");
    let store = Store::in_home(&dir);
    proposed(&store).await;
    let k = key("blue");
    store.apply(&k, Act::Approve(brief()), None).await?;
    store
        .apply(
            &k,
            Act::Run(Run {
                session_id: "mint".into(),
                run_id: "oak".into(),
            }),
            None,
        )
        .await?;
    let untouched = store.apply(&k, Act::ThreadActedOn, None).await?;
    assert_eq!(untouched.status, Status::Started);
    assert!(untouched.approved.is_some());
    assert_eq!(
        store.apply(&k, Act::DropTask, None).await?.status,
        Status::Dropped
    );
    assert!(store.apply(&k, Act::Take, None).await.is_err());
    assert_eq!(store.forget_task("task-7")?, 1);
    proposed(&store).await;
    for _ in 0..2 {
        let item = store.apply(&k, Act::Decline, None).await?;
        assert!(item.proposed.is_none());
        assert_eq!(item.offer, Offer::Declined);
        assert_eq!(item.pending_count(), 5);
    }
    Ok(())
}

#[tokio::test]
async fn invalid_brief_never_partly_replaces_either_snapshot() -> Result<()> {
    let dir = TestDir::new("work-validation");
    let store = Store::in_home(&dir);
    let k = key("blue");
    proposed(&store).await;
    let path = store.path(&k);
    let bytes = fs::read(&path)?;
    let valid = brief();
    let recipient = &valid.people_to_ask[0].to;
    assert!(recipient.matches("ROOM@example.test"));
    for other in [
        "Stores",
        "room@example.test.evil",
        "a@x,room@example.test",
        "a <room@example.test>",
    ] {
        assert!(!recipient.matches(other));
    }
    let invalid: &[fn(&mut Brief)] = &[
        |b| b.steps.clear(),
        |b| b.steps = vec![b.steps[0].clone(); 13],
        |b| b.steps[0].text = "x".repeat(401),
        |b| b.steps[0].by = By::Unknown,
        |b| b.goes_to = None,
        |b| b.goes_to.as_mut().unwrap().subject = Some("extra".into()),
        |b| b.deliverable = Deliverable::Unknown,
        |b| b.done_when.id = "other".into(),
        |b| b.done_when.kind = DoneKind::DecisionRecorded,
        |b| b.goes_to.as_mut().unwrap().addresses[0].address = "Desk <a@b.test>".into(),
        |b| b.goes_to.as_mut().unwrap().addresses.clear(),
        |b| b.preview.text.push_str("{{other}}"),
        |b| b.preview.text = "{{place}}".into(),
        |b| b.preview.blanks[0].name = "place".into(),
        |b| b.preview.blanks[1].source = Source::Unknown,
        |b| {
            b.preview.blanks[1].source = Source::Outreach {
                request_id: "missing".into(),
            }
        },
        |b| b.preview.text.push('\u{202e}'),
        |b| b.people_to_ask[0].to.display_name = Some("a\u{600}".into()),
        |b| b.people_to_ask[0].subject.push('\r'),
        |b| b.people_to_ask[0].body.push('\0'),
        |b| b.people_to_ask[0].attachments[0].path.push('\n'),
        |b| b.people_to_ask[0].attachments[0].sha256 = "g".repeat(64),
        |b| b.people_to_ask[0].attachments[0].size = u64::MAX,
        |b| b.people_to_ask[0].attachments[0].mime_type = "other".into(),
        |b| {
            let mut r = b.people_to_ask[0].clone();
            r.id = "row-2".into();
            r.to.address = "Room@example.test".into();
            r.to.display_name = None;
            b.people_to_ask.push(r);
        },
    ];
    for (i, change) in invalid.iter().enumerate() {
        let mut b = valid.clone();
        change(&mut b);
        assert!(
            store.apply(&k, Act::Approve(b), None).await.is_err(),
            "case {i}"
        );
        assert_eq!(fs::read(&path)?, bytes);
    }
    Ok(())
}

#[tokio::test]
async fn armed_even_when_missing_or_false_unknown_inert_corrupt_named() -> Result<()> {
    let dir = TestDir::new("work-wire");
    let store = Store::in_home(&dir);
    let k = key("blue");
    let mut wire = serde_json::to_value(proposed(&store).await)?;
    let path = store.path(&k);
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
    wire.as_object_mut().unwrap().remove("armed");
    for mark in [
        None,
        Some(json!(false)),
        Some(json!("future")),
        Some(json!({"private":false,"untrusted":false})),
    ] {
        if let Some(m) = mark {
            wire["armed"] = m;
        }
        fs::write(&path, serde_json::to_vec(&wire)?)?;
        assert!(store.get(&k)?.unwrap().taint().trifecta_armed());
    }
    wire["proposed"]["deliverable"] = json!("future");
    fs::write(&path, serde_json::to_vec(&wire)?)?;
    assert_eq!(
        store.get(&k)?.unwrap().proposed.unwrap().deliverable,
        Deliverable::Unknown
    );
    assert!(store.apply(&k, Act::Approve(brief()), None).await.is_err());
    fs::write(&path, b"{")?;
    assert!(store.get(&k).is_err());
    assert!(store.apply(&k, make(), None).await.is_err());
    assert_eq!(fs::read(&path)?, b"{");
    assert!(crate::doctor::check_work_briefs(&dir)[0]
        .detail
        .contains(path.file_name().unwrap().to_str().unwrap()));
    Ok(())
}

fn recorded_call(text: &str) -> Recorded<'_> {
    Recorded::Call {
        tool: "inventory__read",
        text,
        holds_own_thread: false,
        run_id: Some("run-1"),
        effect: crate::tool::effect::EffectClass::Read,
    }
}

fn check_count(item: &Item, source: &Source, record: Option<Recorded<'_>>) -> Check {
    let fills = BTreeMap::from([(
        "count".into(),
        Fill {
            source,
            text: "seven",
        },
    )]);
    item.check_blanks(&fills, |name, cited| {
        assert_eq!(name, "count");
        assert_eq!(cited, source);
        record
    })
    .unwrap()
    .remove("count")
    .unwrap()
}

/// The owner answering the thread themselves ends the work, and is the common
/// way it ends. A draft staged before that still shows its blank.
#[tokio::test]
async fn a_staged_draft_keeps_its_blanks_after_the_work_is_over() -> Result<()> {
    for over in [Act::ThreadActedOn, Act::DropTask] {
        let dir = TestDir::new("work-over");
        let store = Store::in_home(&dir);
        proposed(&store).await;
        let k = key("blue");
        store.apply(&k, Act::Approve(brief()), None).await?;
        let outbox = OutboxStore::open(dir.join("outbox"))?;
        let draft = outbox.stage_by_harness(
            "mail__mail_reply",
            json!({"body_markdown":"Found {{count}}"}),
        )?;
        store.apply(&k, Act::Stage(draft.id.clone()), None).await?;
        let release = || outbox.begin_delivery_with(&draft.id, || Ok(vec![dir.to_path_buf()]));
        assert!(release().is_err());
        // Known by its task's stamp alone, never staged through the item.
        let mut stamped =
            outbox.stage_by_harness("mail__mail_reply", json!({"body_markdown":"At {{place}}"}))?;
        stamped.task_mail = Some(crate::outbox::TaskMail {
            work: None,
            task: "task-7".into(),
            server: "mail".into(),
        });
        let item = store.apply(&k, over, None).await?;
        assert!(store.check_release(&stamped, "At {{place}}").is_err());
        assert_eq!(item.status, Status::Dropped);
        assert!(release().is_err(), "the blank went out");
        assert!(store.get(&k)?.is_some(), "and the item still reads");
    }
    Ok(())
}

/// A preview is a mail. One that could hold no line break would make every
/// reply a single paragraph.
#[test]
fn mail_has_paragraphs_and_nothing_else_a_line_may_not_hold() {
    let k = key("blue");
    let mut b = brief();
    b.preview.text = "Hello,\n\nWe counted {{count}}:\r\n\t- at {{place}}\n\nBest".into();
    b.people_to_ask[0].body = "Hello,\n\nWhere is the crate?\n".into();
    b.validate(&k).unwrap();
    for bad in ["a\u{202e}b", "a\u{1b}[2Jb", "a\u{2028}b", "\n \n"] {
        let mut b = brief();
        b.people_to_ask[0].body = bad.into();
        assert!(b.validate(&k).is_err(), "{bad:?}");
    }
    let mut b = brief();
    b.steps[0].text = "one\ntwo".into();
    assert!(b.validate(&k).is_err(), "a step is one line");
}

#[tokio::test]
async fn only_the_named_source_can_fill_a_blank() -> Result<()> {
    let dir = TestDir::new("work-fill");
    let item = proposed(&Store::in_home(&dir)).await;
    let blanks = &item.proposed.as_ref().unwrap().preview.blanks;
    let fills = BTreeMap::from([(
        "count".into(),
        Fill {
            source: &blanks[0].source,
            text: "seven",
        },
    )]);
    let checks = item.check_blanks(&fills, |_, s| {
        (*s == blanks[0].source).then_some(recorded_call("Found seven tiles."))
    })?;
    assert_eq!(checks["count"], Check::Filled);
    assert_eq!(checks["place"], Check::Blank);
    let call = &blanks[0].source;
    for (record, why) in [
        (None, Reason::MissingRecord),
        (Some(recorded_call("seventeen")), Reason::ValueNotFound),
        (Some(recorded_call("[stale: seven tiles]")), Reason::Stale),
        (
            Some(Recorded::Call {
                tool: "mail_read",
                text: "seven",
                holds_own_thread: true,
                run_id: None,
                effect: crate::tool::effect::EffectClass::Read,
            }),
            Reason::OwnThread,
        ),
    ] {
        assert_eq!(check_count(&item, call, record), Check::Elsewhere(why));
    }
    for wrong in [
        &blanks[1].source,
        &Source::Tool {
            session_id: "plan-7".into(),
            call_id: "other".into(),
        },
    ] {
        assert_eq!(
            check_count(&item, wrong, Some(recorded_call("seven"))),
            Check::Elsewhere(Reason::WrongSource)
        );
    }
    // Even an exact citation cannot turn another conversation's call
    // into one the planner made.
    let mut foreign = item.clone();
    foreign.planning_session = Some("plan-8".into());
    assert_eq!(
        check_count(&foreign, call, Some(recorded_call("seven"))),
        Check::Elsewhere(Reason::WrongSource)
    );
    let outreach = BTreeMap::from([(
        "place".into(),
        Fill {
            source: &blanks[1].source,
            text: "hall",
        },
    )]);
    assert_eq!(
        item.check_blanks(&outreach, |_, _| Some(recorded_call("In the hall.")))?["place"],
        Check::Filled
    );
    assert_eq!(item.visible_blank("{{counts}}"), None);
    assert_eq!(item.visible_blank("Here {{count}}."), Some("count"));
    Ok(())
}

#[tokio::test]
async fn only_the_owners_own_words_fill_owner_blanks() -> Result<()> {
    use Recorded::*;
    let dir = TestDir::new("work-owner");
    let store = Store::in_home(&dir);
    let k = key("blue");
    proposed(&store).await;
    let mut plan = brief();
    plan.preview.blanks[0].source = Source::Owner;
    let open = store.apply(&k, propose(plan.clone()), None).await?;
    assert_eq!(
        open.check_blanks(&BTreeMap::new(), |_, _| unreachable!())?["count"],
        Check::Blank
    );
    let owner = |item: &Item, record| check_count(item, &Source::Owner, Some(record));
    assert_eq!(
        owner(&open, OwnerPreviewBeforeStart { value: "seven" }),
        Check::Filled
    );
    assert_eq!(
        owner(&open, OwnerPreviewBeforeStart { value: "seventeen" }),
        Check::Elsewhere(Reason::ValueNotFound)
    );
    assert_eq!(
        owner(&open, recorded_call("seven")),
        Check::Elsewhere(Reason::UnconfirmedOwner)
    );
    assert_eq!(
        check_count(&open, &Source::Owner, None),
        Check::Elsewhere(Reason::MissingRecord)
    );
    assert_eq!(
        check_count(
            &open,
            &brief().preview.blanks[0].source,
            Some(OwnerPreviewBeforeStart { value: "seven" })
        ),
        Check::Elsewhere(Reason::WrongSource)
    );
    store.apply(&k, Act::Approve(plan), None).await?;
    let waiting = store.apply(&k, Act::RaiseAsk("ask-7".into()), None).await?;
    let answer = OwnerAnswer {
        ask_id: "ask-7",
        value: "seven",
    };
    let edit = OwnerDraftEdit {
        draft_id: "draft-7",
        value: "seven",
    };
    for record in [answer, edit] {
        assert_eq!(
            owner(&waiting, record),
            Check::Elsewhere(Reason::UnconfirmedOwner)
        );
    }
    store
        .apply(&k, Act::AnswerAsk("ask-7".into()), None)
        .await?;
    let linked = store.apply(&k, Act::Stage("draft-7".into()), None).await?;
    for record in [answer, edit] {
        assert_eq!(owner(&linked, record), Check::Filled);
    }
    for other in [
        OwnerAnswer {
            ask_id: "ask-77",
            value: "seven",
        },
        OwnerDraftEdit {
            draft_id: "draft-77",
            value: "seven",
        },
    ] {
        assert_eq!(
            owner(&linked, other),
            Check::Elsewhere(Reason::UnconfirmedOwner)
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_future_read_needs_the_cited_call_in_the_exact_run_and_no_original_thread() -> Result<()>
{
    use crate::tool::effect::EffectClass::*;
    use Reason::*;
    let dir = TestDir::new("work-read");
    let store = Store::in_home(&dir);
    let k = key("blue");
    proposed(&store).await;
    let mut plan = brief();
    let read = |tool: String| Source::Read { tool };
    for tool in ["".into(), "bad\u{202e}".into(), "x".repeat(65)] {
        plan.preview.blanks[0].source = read(tool);
        let message = plan.validate(&k).unwrap_err().to_string();
        assert!(message.contains("source.tool") && message.contains("64"));
    }
    let expected = read("inventory__read".into());
    plan.preview.blanks[0].source = expected.clone();
    store.apply(&k, propose(plan.clone()), None).await?;
    store.apply(&k, Act::Approve(plan), None).await?;
    for n in 1..=2 {
        store
            .apply(
                &k,
                Act::Run(Run {
                    run_id: format!("run-{n}"),
                    session_id: format!("wake-{n}"),
                }),
                None,
            )
            .await?;
    }
    let item = store.get(&k)?.unwrap();
    let cite = |s: &str| Source::Tool {
        session_id: s.into(),
        call_id: "actual-3".into(),
    };
    let source = cite("wake-1");
    let result = Some(recorded_call("seven"));
    assert_eq!(check_count(&item, &source, result), Check::Filled);
    let missing_call = Source::Tool {
        session_id: "wake-1".into(),
        call_id: String::new(),
    };
    assert_eq!(
        check_count(&item, &missing_call, result),
        Check::Elsewhere(WrongSource)
    );
    let later = Recorded::Call {
        tool: "inventory__read",
        text: "seven",
        holds_own_thread: false,
        run_id: Some("run-2"),
        effect: ReadThatRecords,
    };
    assert_eq!(
        check_count(&item, &cite("wake-2"), Some(later)),
        Check::Filled
    );
    for session in ["plan-7", "wake-2", "other"] {
        assert_eq!(
            check_count(&item, &cite(session), result),
            Check::Elsewhere(WrongRun)
        );
    }
    assert_eq!(
        check_count(&item, &expected, result),
        Check::Elsewhere(WrongSource)
    );
    assert_eq!(
        check_count(&item, &source, None),
        Check::Elsewhere(MissingRecord)
    );
    let ok = Some("run-1");
    for (tool, text, holds_own_thread, run_id, effect, why) in [
        ("inventory__read", "seven", false, None, Read, WrongRun),
        ("other__read", "seven", false, ok, Read, WrongTool),
        ("inventory__read", "seven", false, ok, StoreWrite, NotRead),
        ("inventory__read", "seven", false, ok, Undeclared, NotRead),
        ("inventory__read", "seven", true, ok, Read, OwnThread),
        (
            "inventory__read",
            "seventeen",
            false,
            ok,
            Read,
            ValueNotFound,
        ),
        ("inventory__read", "[stale: seven]", false, ok, Read, Stale),
    ] {
        let record = Recorded::Call {
            tool,
            text,
            holds_own_thread,
            run_id,
            effect,
        };
        assert_eq!(
            check_count(&item, &source, Some(record)),
            Check::Elsewhere(why)
        );
    }
    Ok(())
}

#[tokio::test]
async fn release_checks_the_actual_draft_before_an_attempt() -> Result<()> {
    let dir = TestDir::new("work-outbox");
    let store = Store::in_home(&dir);
    proposed(&store).await;
    let k = key("blue");
    store.apply(&k, Act::Approve(brief()), None).await?;
    let outbox = OutboxStore::open(dir.join("elsewhere/outbox"))?;
    let release = |id: &str| {
        outbox.begin_delivery_with(id, || Ok(vec![dir.join("elsewhere"), dir.to_path_buf()]))
    };
    for tool in ["mail__mail_reply", "mail_send", "mail_forward", "other"] {
        let stage = |body: &str| outbox.stage_by_harness(tool, json!({"body_markdown":body}));
        release(&stage("{{count}}")?.id)?;
        let draft = stage("Found {{count}}")?;
        store.apply(&k, Act::Stage(draft.id.clone()), None).await?;
        if tool == "other" {
            release(&draft.id)?;
            continue;
        }
        assert!(release(&draft.id)
            .unwrap_err()
            .to_string()
            .contains("count"));
        assert!(outbox.item(&draft.id)?.delivery_attempts.is_empty());
        let titled = outbox.stage_by_harness(
            tool,
            json!({"subject":"We counted {{count}}","body_markdown":"See above."}),
        )?;
        store.apply(&k, Act::Stage(titled.id.clone()), None).await?;
        assert!(release(&titled.id).is_err(), "a blank in the subject");
        for respelled in ["Found {{ count }}", "Found {{Count}}"] {
            let draft = stage(respelled)?;
            store.apply(&k, Act::Stage(draft.id.clone()), None).await?;
            assert!(release(&draft.id).is_err(), "{respelled}");
        }
        let harmless = stage("{{someone_else}}")?;
        store
            .apply(&k, Act::Stage(harmless.id.clone()), None)
            .await?;
        release(&harmless.id)?;
    }
    Ok(())
}

struct Absent;
impl forget::GraphRedactor for Absent {
    fn redact_session(&self, _: &str) -> Result<forget::GraphOutcome> {
        Ok(forget::GraphOutcome::Absent)
    }
}

#[tokio::test]
async fn forgetting_a_conversation_or_task_removes_only_its_items() -> Result<()> {
    let dir = TestDir::new("work-forget");
    let store = Store::in_home(&dir);
    proposed(&store).await;
    let other = key("red");
    store
        .apply(
            &other,
            Act::Make {
                shape: Shape::LookUp,
                task_id: Some("task-8".into()),
            },
            None,
        )
        .await?;
    let roots = forget::Roots::under(&dir);
    fs::create_dir_all(&roots.sessions)?;
    fs::write(roots.sessions.join("plan-7.jsonl"), "")?;
    let report = forget::forget(&roots, "plan-7", &Absent)?;
    assert!(report.complete, "{:?}", report.errors);
    assert!(store.get(&key("blue"))?.is_none());
    assert!(store.get(&other)?.is_some());
    assert_eq!(store.forget_task("task-8")?, 1);
    assert!(store.get(&other)?.is_none());
    Ok(())
}

// A real stdio inventory and calls. The old peer would silently accept
// metadata it did not understand, so assert it receives no call at all.
async fn peer(root: &Path, mode: &str) -> Result<std::sync::Arc<crate::mcp::McpClient>> {
    use crate::{
        config::McpServerConfig,
        sandbox::{Sandbox, SandboxConfig},
    };
    let script = root.join("mecha-graph-mcp");
    if !script.exists() {
        fs::write(
            &script,
            r#"#!/usr/bin/env python3
import json,sys
mode,log=sys.argv[1:]
for line in sys.stdin:
    req=json.loads(line)
    if 'id' not in req: continue
    result={}
    if req['method']=='initialize':
        result={'protocolVersion':'2025-06-18','capabilities':{'tools':{}},'serverInfo':{'name':'fixture','version':'1'}}
    elif req['method']=='tools/list':
        tool={'name':'kg_task_update','inputSchema':{'type':'object'}}
        if mode!='old': tool['_meta']={'mecha-factory.ai/work-event':1}
        result={'tools':[tool]}
    elif req['method']=='tools/call':
        p=req['params']
        with open(log,'a') as f: print(json.dumps(p),file=f)
        event=p['_meta']['mecha-factory.ai/work-event']
        ack={'recorded':event['event_id']} if mode=='new' else {'updated':True}
        result={'content':[{'type':'text','text':json.dumps(ack)}],'isError':False}
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}),flush=True)
"#,
        )?;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
    }
    let cfg = McpServerConfig {
        name: "board".into(),
        command: script.display().to_string(),
        args: vec![mode.into(), root.join("calls").display().to_string()],
        from_operator: true,
        ..Default::default()
    };
    crate::mcp::McpClient::connect(&cfg, &Sandbox::new(SandboxConfig::default()), root).await
}

#[tokio::test]
async fn old_graph_gets_no_write_and_only_an_exact_ack_drains_pending() -> Result<()> {
    let dir = TestDir::new("work-mcp");
    let store = Store::in_home(&dir);
    let k = key("blue");
    let calls = dir.join("calls");
    let old = peer(&dir, "old").await?;
    let item = store.apply(&k, make(), Some(&old)).await?;
    assert!(item.warned);
    assert_eq!(item.pending_count(), 1);
    assert!(!calls.exists());
    let vague = peer(&dir, "vague").await?;
    let shown = store.apply(&k, Act::DrawOpenThread, Some(&vague)).await?;
    assert_eq!(shown.pending_count(), 2);
    let new = peer(&dir, "new").await?;
    let taken = store.apply(&k, Act::Take, Some(&new)).await?;
    assert_eq!(taken.pending_count(), 0);
    store.apply(&k, propose(brief()), Some(&new)).await?;
    store.apply(&k, Act::Approve(brief()), Some(&new)).await?;
    let wire = fs::read_to_string(calls)?;
    for private in [
        "thread/7",
        "blue",
        "@",
        "tiles",
        "plan-7",
        "Warehouse",
        "grid.txt",
    ] {
        assert!(!wire.contains(private));
    }
    let sent: Vec<Value> = wire
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(sent.len(), 6);
    assert_eq!(sent[0], sent[1], "retry must have the original time and id");
    for p in &sent {
        assert_eq!(p["name"], "kg_task_update");
        assert_eq!(p["arguments"], json!({"task":"task-7"}));
    }
    assert_eq!(
        sent[5]["_meta"]["mecha-factory.ai/work-event"]["changed_fields"],
        json!([])
    );
    Ok(())
}

#[tokio::test]
async fn bindings_are_exact_and_the_task_stamp_also_guards_release() -> Result<()> {
    let dir = TestDir::new("work-links");
    let store = Store::in_home(&dir);
    let k = key("blue");
    proposed(&store).await;
    store.apply(&k, Act::Approve(brief()), None).await?;
    for _ in 0..2 {
        for act in [
            Act::Run(Run {
                run_id: "run-1".into(),
                session_id: "wake-1".into(),
            }),
            Act::Outreach {
                request_id: "row-1".into(),
                thread: key("red"),
            },
            Act::Deliverable("mail-1".into()),
        ] {
            store.apply(&k, act, None).await?;
        }
    }
    for act in [
        Act::Run(Run {
            run_id: "run-1".into(),
            session_id: "wake-2".into(),
        }),
        Act::Outreach {
            request_id: "row-1".into(),
            thread: key("green"),
        },
        Act::Outreach {
            request_id: "absent".into(),
            thread: key("green"),
        },
        Act::Deliverable("mail-2".into()),
        Act::BindTask("task-8".into()),
    ] {
        assert!(store.apply(&k, act, None).await.is_err());
    }
    let item = store.get(&k)?.unwrap();
    assert_eq!(item.runs.len(), 1);
    assert_eq!(item.outreach["row-1"], key("red"));
    let outbox = OutboxStore::open(dir.join("outbox"))?;
    let mut draft = outbox.stage_by_harness("mail_reply", json!({"body_markdown":"{{place}}"}))?;
    draft.task_mail = Some(crate::outbox::TaskMail {
        work: None,
        task: "task-7".into(),
        server: "mail".into(),
    });
    assert!(store.check_release(&draft, "{{place}}").is_err());
    draft.task_mail.as_mut().unwrap().task = "task-77".into();
    store.check_release(&draft, "{{place}}")?;
    assert_eq!(store.forget_session("wake-1", &[], &[])?, 1);
    Ok(())
}

#[test]
fn the_deliverable_decides_what_can_be_addressed() {
    for (deliverable, kind) in [
        (Deliverable::NewMessage, DoneKind::MessageSent),
        (Deliverable::Decision, DoneKind::DecisionRecorded),
        (Deliverable::Report, DoneKind::ReportSaved),
    ] {
        let mut b = brief();
        b.deliverable = deliverable;
        b.done_when = DoneWhen {
            kind,
            id: "result-1".into(),
        };
        assert!(b.validate(&key("blue")).is_err());
        if deliverable == Deliverable::NewMessage {
            b.goes_to.as_mut().unwrap().subject = Some("Inventory".into());
        } else {
            b.goes_to = None;
        }
        b.validate(&key("blue")).unwrap();
    }
}

/// A program being started holds a copy of every open descriptor until it
/// runs. The copy here is made without starting one, which would lend every
/// other test's locks out too.
#[test]
fn a_released_ticket_is_free_while_a_copy_of_its_descriptor_lives() -> Result<()> {
    let dir = TestDir::new("work-ticket-copy");
    let (store, k) = (Store::in_home(&dir), key("blue"));
    let turn = store.planning_turn(&k)?;
    let _copy = turn.0.try_clone()?;
    assert!(store.planning_turn(&k).is_err());
    drop(turn);
    let _again = store.planning_turn(&k)?;
    Ok(())
}

#[tokio::test]
async fn planning_without_an_offer_binds_early_and_never_invents_an_impression() -> Result<()> {
    let dir = TestDir::new("manual-brief");
    let store = Store::in_home(&dir);
    let k = key("blue");
    let plan = Act::Plan {
        session_id: "plan-7".into(),
        take: false,
    };
    let item = store.apply(&k, plan, None).await?;
    assert_eq!(item.status, Status::Planning);
    assert_eq!(item.pending_count(), 0);
    assert!(store.apply(&k, Act::Decline, None).await.is_err());
    assert_eq!(
        Store::in_home(&dir)
            .get(&k)?
            .unwrap()
            .planning_session
            .as_deref(),
        Some("plan-7")
    );
    assert!(store
        .apply(
            &k,
            Act::Propose {
                session_id: "plan-8".into(),
                brief: brief()
            },
            None
        )
        .await
        .is_err());
    let item = store.apply(&k, propose(brief()), None).await?;
    assert_eq!(item.pending.len(), 1);
    assert_eq!(item.pending[0].kind, EventKind::BriefProposed);
    let turn = store.planning_turn(&k)?;
    assert!(store.planning_turn(&k).is_err());
    let _other = store.planning_turn(&key("red"))?;
    let _capture = store.capture_ticket(&k)?;
    assert!(Store::in_home(&dir).capture_ticket(&k).is_err());
    drop(turn);
    let _again = store.planning_turn(&k)?;
    Ok(())
}

#[tokio::test]
async fn edit_refuses_call_ids_like_propose_brief() -> Result<()> {
    let dir = TestDir::new("work-source");
    let store = Store::in_home(&dir);
    let version = proposed(&store).await.version();
    let err = store
        .apply(
            &key("blue"),
            Act::Edit {
                version,
                brief: brief(),
            },
            None,
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("owner, read or outreach"));
    Ok(())
}

fn editable_brief() -> Brief {
    let mut b = brief();
    b.preview.blanks[0].source = Source::Owner;
    b
}

#[tokio::test]
async fn direct_changes_survive_a_revision_and_a_stale_agreement_fails() -> Result<()> {
    let dir = TestDir::new("mail-edits");
    let store = Store::in_home(&dir);
    let k = key("blue");
    proposed(&store).await;
    let offered = store.apply(&k, propose(editable_brief()), None).await?;
    let mut edit = editable_brief();
    edit.steps.remove(1);
    edit.goes_to.as_mut().unwrap().addresses[0].address = "new@example.test".into();
    let edited = store
        .apply(
            &k,
            Act::Edit {
                version: offered.version(),
                brief: edit.clone(),
            },
            None,
        )
        .await?;
    let mut revision = editable_brief();
    revision.preview.text = "From the new paper: {{count}} at {{place}}".into();
    // Echoing an edit back once must not release it on the next proposal.
    let echo = store.apply(&k, propose(edit.clone()), None).await?;
    assert!(echo.kept.is_empty());
    let next = store.apply(&k, propose(revision.clone()), None).await?;
    assert_eq!(next.kept, [Field::GoesTo, Field::Steps]);
    assert_eq!(next.brief().unwrap().steps, edit.steps);
    assert_eq!(next.brief().unwrap().goes_to, edit.goes_to);
    assert_eq!(next.brief().unwrap().preview, revision.preview);
    assert_eq!(next.proposed.as_ref(), Some(&revision));
    assert!(store
        .apply(
            &k,
            Act::Agree {
                version: edited.version()
            },
            None
        )
        .await
        .is_err());
    let final_item = Store::in_home(&dir)
        .apply(
            &k,
            Act::Agree {
                version: next.version(),
            },
            None,
        )
        .await?;
    assert_eq!(final_item.changed_fields, [Field::GoesTo, Field::Steps]);
    assert_eq!(final_item.approved.as_ref(), next.brief());
    assert!(final_item.drafts.is_empty() && final_item.runs.is_empty());
    Ok(())
}

#[tokio::test]
async fn triage_makes_once_and_dismissal_expires_even_an_unseen_offer() -> Result<()> {
    let dir = TestDir::new("mail-offer");
    let store = Store::in_home(&dir);
    let triage = crate::mail_triage::TriageStore::open(dir.join("mail-triage"))?;
    let k = key("blue");
    let mut row: crate::mail_triage::Record = serde_json::from_value(json!({
        "thread_id":k.thread_id,"account":k.account,"state":"classified",
        "subject":"Announce me first", "verdict":{"bucket":"notify","urgency":"week","proposed":"reply"}
    }))?;
    assert_eq!(triage.put(&row)?, crate::mail_triage::Put::Written);
    assert!(store.get(&k)?.is_none());
    row.verdict.as_mut().unwrap().request_type = Some("meeting".into());
    assert_eq!(triage.put(&row)?, crate::mail_triage::Put::Written);
    assert_eq!(triage.put(&row)?, crate::mail_triage::Put::Written);
    let first = store.get(&k)?.unwrap();
    assert_eq!(first.pending_count(), 1);
    assert_eq!(first.offer, Offer::Made);
    assert_eq!(first.shape, Shape::ReachSomeone);
    assert!(!planning::offer_words(first.shape).contains(&row.subject));
    triage.mark(
        &k.account,
        &k.thread_id,
        "dismiss",
        crate::mail_triage::DISMISSED,
    )?;
    let last = store.get(&k)?.unwrap();
    assert_eq!(
        last.pending.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [EventKind::OfferMade, EventKind::OfferExpired]
    );
    row.verdict.as_mut().unwrap().request_type = None;
    row.verdict.as_mut().unwrap().bucket = crate::mail_triage::Bucket::Respond;
    assert_eq!(triage.put(&row)?, crate::mail_triage::Put::Written);
    assert_eq!(store.get(&k)?.unwrap().offer, Offer::Expired);
    assert!(planning::offer_shape(row.verdict.as_ref().unwrap()).is_some());
    Ok(())
}

#[tokio::test]
async fn only_a_drawn_offer_can_be_taken_and_reply_after_keeps_the_plan() -> Result<()> {
    let dir = TestDir::new("row-take");
    let store = Store::in_home(&dir);
    let triage = crate::mail_triage::TriageStore::open(dir.join("mail-triage"))?;
    let k = key("blue");
    let mut row: crate::mail_triage::Record = serde_json::from_value(json!({
        "thread_id":k.thread_id,"account":k.account,"state":"classified",
        "verdict":{"bucket":"respond","urgency":"week","proposed":"reply"}
    }))?;
    assert_eq!(triage.put(&row)?, crate::mail_triage::Put::Written);
    let take = || Act::Plan {
        session_id: "plan-7".into(),
        take: true,
    };
    assert!(store.apply(&k, take(), None).await.is_err());
    for _ in 0..2 {
        store.apply(&k, Act::DrawOpenThread, None).await?;
    }
    store.apply(&k, take(), None).await?;
    assert!(store.apply(&k, take(), None).await.is_err());
    let proposed = store.apply(&k, propose(brief()), None).await?;
    assert_eq!(
        proposed.pending.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [
            EventKind::OfferMade,
            EventKind::OfferShown,
            EventKind::OfferTaken,
            EventKind::BriefProposed
        ]
    );
    let mut link = crate::mail_triage::reply::Reply::new(
        &row,
        None,
        crate::capture::Lane::Shared,
        None,
        chrono::Utc::now(),
    )?;
    link.task = Some("task-7".into());
    {
        let lock = triage.lock()?;
        lock.save(&mut row, &link)?;
        lock.linked(&mut row, &mut link)?;
    }
    let linked = store
        .apply(&k, Act::BindTask("task-7".into()), None)
        .await?;
    assert_eq!(linked.version(), proposed.version());
    assert_eq!(linked.offer, Offer::Taken);
    let agreed = store
        .apply(
            &k,
            Act::Agree {
                version: linked.version(),
            },
            None,
        )
        .await?;
    assert_eq!(agreed.task_id, link.task);
    assert_eq!(
        agreed.pending.last().unwrap().kind,
        EventKind::BriefApproved
    );
    assert_eq!(
        triage
            .get(&k.account, &k.thread_id)
            .unwrap()
            .reply_task_id(),
        Some("task-7")
    );
    Ok(())
}

#[tokio::test]
async fn an_unagreed_plan_moves_to_the_open_task_and_an_agreed_one_never_does() -> Result<()> {
    let dir = TestDir::new("work-agree-under");
    let store = Store::in_home(&dir);
    let k = key("blue");
    proposed(&store).await;
    // The task it began beside was closed on the board: agreeing goes on.
    let item = store
        .apply(&k, Act::AgreeUnder("task-8".into()), None)
        .await?;
    assert_eq!(item.task_id.as_deref(), Some("task-8"));
    let version = item.version();
    store.apply(&k, Act::Agree { version }, None).await?;
    store
        .apply(&k, Act::AgreeUnder("task-8".into()), None)
        .await?;
    let moved = store
        .apply(&k, Act::AgreeUnder("task-9".into()), None)
        .await;
    assert!(moved.is_err());
    assert_eq!(store.get(&k)?.unwrap().task_id.as_deref(), Some("task-8"));
    Ok(())
}

#[tokio::test]
async fn the_same_proposal_after_an_owners_edit_changes_nothing() -> Result<()> {
    let dir = TestDir::new("work-replay-edited");
    let store = Store::in_home(&dir);
    let k = key("blue");
    let version = proposed(&store).await.version();
    let mut edit = editable_brief();
    edit.steps.pop();
    let edited = store
        .apply(
            &k,
            Act::Edit {
                version,
                brief: edit,
            },
            None,
        )
        .await?;
    let again = store.apply(&k, propose(brief()), None).await?;
    assert_eq!(again.version(), edited.version());
    assert_eq!(again.revisions, edited.revisions);
    assert_eq!(again.brief().unwrap().steps.len(), 2);
    Ok(())
}

#[tokio::test]
async fn an_ended_job_has_no_seed_and_a_new_plan_keeps_the_earlier_draft_guards() -> Result<()> {
    for end in [Act::DropTask, Act::Deliverable("sent".into())] {
        let dir = TestDir::new("fresh-plan");
        let store = Store::in_home(&dir);
        let k = key("blue");
        proposed(&store).await;
        store.record(&k, Act::Approve(brief()))?;
        assert!(store.with_run(&k)?.is_none());
        let first = store.record(
            &k,
            Act::Run(Run {
                session_id: "cedar".into(),
                run_id: "maple".into(),
            }),
        )?;
        assert_eq!(store.with_run(&k)?.unwrap().item_id, first.item_id);
        let out = OutboxStore::open(dir.join("outbox"))?;
        let mut legacy =
            out.stage_by_harness("mail_reply", json!({"body_markdown":"{{count}}"}))?;
        store.record(&k, Act::Stage(legacy.id.clone()))?;
        store.record(&k, end)?;
        assert!(store.for_task("task-7")?.is_none());
        let fresh = store.record(
            &k,
            Act::Plan {
                session_id: "birch".into(),
                take: false,
            },
        )?;
        assert_ne!(fresh.item_id, first.item_id);
        assert!(fresh.task_id.is_none() && fresh.brief().is_none() && fresh.runs.is_empty());
        assert!(store
            .for_run("task-7", true, Some("cedar"))?
            .unwrap()
            .ended());
        assert!(store.check_release(&legacy, "{{count}}").is_err());
        legacy.task_mail = Some(crate::outbox::TaskMail {
            task: "task-7".into(),
            server: "mail".into(),
            work: Some(execution::Review {
                reminder: None,
                item: first.item_id,
                request: None,
                done_when: None,
                allowed: vec![],
                outside: vec![],
                blanks: vec!["other".into()],
                located: vec![],
            }),
        });
        assert!(store.check_release(&legacy, "{{OTHER}}").is_err());
        assert_eq!(store.forget_task("task-7")?, 1);
        assert!(store.check_release(&legacy, "{{other}}").is_err());
        assert!(store.get(&k)?.is_some());
    }
    Ok(())
}

#[tokio::test]
async fn unreadable_mail_stops_mail_runs_only_and_listing_skips_unstarted_bodies() -> Result<()> {
    let dir = TestDir::new("brief-read");
    let store = Store::in_home(&dir);
    proposed(&store).await;
    let k = key("blue");
    fs::write(store.path(&k), br#"{"runs":[],"truncated"#)?;
    assert!(store.with_run(&k)?.is_none());
    assert!(store.for_run("task-7", true, None).is_err());
    assert!(store.for_run("task-8", false, None)?.is_none());
    Ok(())
}
