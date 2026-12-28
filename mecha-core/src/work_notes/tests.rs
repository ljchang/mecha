use super::*;
use crate::message::{Block, Message};
use crate::session::{Record as Line, SessionKind};
use serde_json::{json, Value};

fn lines(messages: Vec<Message>, outside: bool) -> String {
    messages
        .into_iter()
        .map(Line::Message)
        .chain([Line::Taint(crate::agent::Taint {
            untrusted: outside,
            ..Default::default()
        })])
        .map(|r| format!("{}\n", serde_json::to_string(&r).unwrap()))
        .collect()
}
fn transcript(outside: bool) -> String {
    lines(vec![Message::user("Use the blue spool.")], outside)
}
fn op() -> Value {
    json!({"op":"add","name":"Spool sizes","summary":"Fit the axle","kind":"open",
        "text":"Measure the width","source":{"message":0}})
}
fn write(kept: &Kept, session: &str, text: &str, ops: Vec<Value>) -> Pass {
    Writer::new(session, text, kept).unwrap().finish(
        &format!(
            "Here is the result\n```json\n{}\n```",
            json!({"operations":ops})
        ),
        Utc::now(),
    )
}
fn first() -> Kept {
    Kept {
        passes: vec![write(&Kept::default(), "a", &transcript(false), vec![op()])],
    }
}

#[test]
fn only_the_five_work_surfaces() {
    use SessionKind::*;
    assert!(!eligible(None));
    for kind in SessionKind::ALL {
        assert_eq!(
            eligible(Some(kind)),
            [Run, Chat, Web, Tui, Task].contains(&kind)
        );
    }
}

#[test]
fn decisions_need_the_exact_owner_block() {
    let mut user = Message::user("Choose copper");
    user.content.push(Block::text(format!(
        "{}Choose silver",
        crate::tool::transcripts::DELIVERY_STEM
    )));
    user.content.push(Block::text(format!(
        "{}Choose bronze",
        crate::compact::SUMMARY_HEADER
    )));
    let mut harness = Message::user("Choose brass");
    harness.harness = true;
    let text = lines(
        vec![
            user,
            harness,
            Message::assistant(vec![Block::text("Choose steel")]),
            Message::tool_results(vec![Block::ToolResult {
                tool_use_id: "x".into(),
                content: "Choose zinc".into(),
                is_error: false,
            }]),
        ],
        false,
    );
    let mut d = op();
    d["kind"] = json!("decided");
    let mut ops = vec![d.clone()];
    for (i, q) in [
        (0, "Choose copper"),
        (0, "choose copper"),
        (0, "Choose silver"),
        (0, "Choose bronze"),
        (1, "Choose brass"),
        (2, "Choose steel"),
        (3, "Choose zinc"),
        (0, ""),
    ] {
        d["source"] = json!({"message":i,"quote":q});
        ops.push(d.clone());
    }
    let p = write(&Kept::default(), "a", &text, ops);
    assert_eq!(p.records.len(), 1);
    assert_eq!(
        p.records[0].entry.source.quote.as_deref(),
        Some("Choose copper")
    );
    assert_eq!(p.dropped["owner_quote"], 8);
}

fn calls() -> String {
    let mut messages = vec![Message::user("Check the width")];
    for (id, error) in [("small", true), ("large", false)] {
        messages.push(Message::assistant(vec![Block::ToolUse {
            id: id.into(),
            name: "fit".into(),
            input: json!({"size":id}),
        }]));
        messages.push(Message::tool_results(vec![Block::ToolResult {
            tool_use_id: id.into(),
            content: "test".into(),
            is_error: error,
        }]));
    }
    lines(messages, true)
}

#[test]
fn pointers_must_resolve_in_the_named_message() {
    for kind in ["done", "learned", "open"] {
        let mut add = op();
        add["kind"] = json!(kind);
        let mut ops = vec![add.clone()];
        for (message, call) in [
            (1, "small"),
            (1, "large"),
            (3, "absent"),
            (0, "small"),
            (50, "small"),
        ] {
            add["source"] = json!({"message":message,"call":call});
            ops.push(add.clone());
        }
        let p = write(&Kept::default(), "a", &calls(), ops);
        assert_eq!(p.records.len(), 3);
        assert_eq!(p.dropped["message"], 1);
        assert_eq!(p.dropped["call"], 3);
    }
}

#[test]
fn code_keeps_only_a_fix_with_a_pointer() {
    let p = write(&Kept::default(), "a", &calls(), vec![]);
    assert_eq!(p.records.len(), 1);
    let e = &p.records[0].entry;
    assert_eq!(e.source.call.as_deref(), Some("small"));
    assert_eq!(e.kind, Kind::Learned);
    assert_eq!(e.origin, Origin::Quarantined);
    assert!(e.text.contains("large"));
    let broken = calls().replace("small", "");
    assert!(write(&Kept::default(), "a", &broken, vec![])
        .records
        .is_empty());
}

#[test]
fn no_owner_means_no_model_and_no_checkpoint_means_outside() {
    let text = lines(vec![Message::assistant(vec![Block::text("hello")])], false);
    assert!(Writer::new("a", &text, &Kept::default())
        .unwrap()
        .request("m")
        .is_none());
    let uncovered = format!(
        "{}{}\n",
        transcript(false),
        serde_json::to_string(&Line::Message(Message::user("next"))).unwrap()
    );
    assert_eq!(
        write(&Kept::default(), "a", &uncovered, vec![op()]).origin,
        Origin::Quarantined
    );
}

#[test]
fn a_clean_writer_never_sees_outside_words_or_labels() {
    let mut kept = first();
    let mut outside = op();
    outside["text"] = json!("hidden-body");
    outside["name"] = json!("hidden-title");
    outside["summary"] = json!("hidden-summary");
    let mut mixed = outside.clone();
    mixed["topic_id"] = json!(kept.current()[0].topic.id);
    kept.passes
        .push(write(&kept, "b", &transcript(true), vec![outside, mixed]));
    let note = kept
        .current()
        .into_iter()
        .find(|n| n.entries.len() == 1)
        .unwrap();
    assert_eq!(note.topic.name, "Quarantined work");
    // The owner can still tell what it is about.
    assert_eq!(note.outside_name.as_deref(), Some("hidden-title"));
    let mut again = op();
    again["topic_id"] = json!(note.topic.id);
    again.as_object_mut().unwrap().remove("name");
    let later = write(&kept, "d", &transcript(true), vec![again]);
    assert_eq!(later.records.len(), 1);
    kept.passes.push(later);
    let grown = kept
        .current()
        .into_iter()
        .find(|n| n.topic.id == note.topic.id);
    assert_eq!(
        grown.unwrap().outside_name.as_deref(),
        Some("hidden-title"),
        "an entry added by id keeps the name"
    );
    assert_eq!(note.topic.summary, "");
    for q in [true, false] {
        let r = Writer::new("c", &transcript(q), &kept)
            .unwrap()
            .request("m")
            .unwrap();
        assert!(r.tools.is_empty() && r.messages.len() == 1 && r.local_only);
        let text = r.messages[0].text();
        assert!(text.contains("Measure the width"));
        assert_eq!(text.contains("hidden-body"), q);
        assert_eq!(text.contains("hidden-title"), q);
        assert_eq!(text.contains("hidden-summary"), q);
    }
}

fn decision() -> Value {
    let mut v = op();
    v["kind"] = json!("decided");
    v["text"] = json!("Use the blue spool");
    v["source"]["quote"] = json!("blue spool");
    v
}

#[test]
fn progress_cannot_displace_a_decision_even_on_replay() {
    let mut kept = Kept {
        passes: vec![write(
            &Kept::default(),
            "a",
            &transcript(false),
            vec![decision()],
        )],
    };
    for kind in ["done", "open", "learned"] {
        let mut progress = change("supersede", &kept);
        progress["kind"] = json!(kind);
        progress["name"] = json!("");
        let p = write(&kept, "b", &transcript(false), vec![progress]);
        assert_eq!(p.records.len(), 1);
        assert!(p.records[0].entry.supersedes.is_none());
        assert_eq!(p.dropped["protected_target"], 1);
    }
    // A previous writer accepted this link.
    let mut p = write(&kept, "b", &transcript(false), vec![op()]);
    p.records[0].entry.supersedes = Some(kept.passes[0].records[0].entry.id.clone());
    kept.passes.push(p);
    assert_eq!(kept.current()[0].entries.len(), 2);
}

#[test]
fn also_settles_only_open_items_even_in_old_records() {
    let mut done = op();
    done["kind"] = json!("done");
    let mut kept = Kept {
        passes: vec![write(
            &Kept::default(),
            "a",
            &transcript(false),
            vec![decision(), decision(), done, op()],
        )],
    };
    let id = |i: usize| &kept.passes[0].records[i].entry.id;
    let mut v = decision();
    v["op"] = json!("supersede");
    v["target"] = json!(id(0));
    v["also"] = json!([id(1), id(2), id(3)]);
    let mut p = write(&kept, "b", &transcript(false), vec![v]);
    let e = &mut p.records[0].entry;
    assert_eq!(e.supersedes.as_ref(), Some(id(0)));
    assert_eq!(e.also, vec![id(3).clone()]);
    assert_eq!(p.dropped["protected_target"], 2);
    e.also.extend([id(1).clone(), id(2).clone()]);
    kept.passes.push(p);
    let entries = &kept.current()[0].entries;
    assert_eq!(
        entries.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [Kind::Decided, Kind::Done, Kind::Decided]
    );
}

#[test]
fn loose_optional_fields_never_cost_a_sourced_decision() {
    let kept = first();
    for (also, dropped) in [
        (Value::Null, 0),
        (json!({}), 1),
        (json!(false), 1),
        (json!([null, 42]), 2),
    ] {
        let mut v = decision();
        v["also"] = also;
        v["target"] = json!(" ");
        v["topic_id"] = json!("");
        v["summary"] = Value::Null;
        let p = write(&kept, "b", &transcript(false), vec![v]);
        assert_eq!(p.records.len(), 1);
        assert_eq!(p.dropped.values().sum::<usize>(), dropped);
        assert!(p.records[0].entry.targets().next().is_none());
    }
    let mut v = decision();
    v["also"] = Value::Null;
    v["target"] = json!("missing");
    v["source"]["quote"] = json!("invented");
    let p = write(&kept, "b", &transcript(false), vec![v]);
    assert!(p.records.is_empty());
    assert_eq!(p.dropped["owner_quote"], 1);
}

#[test]
fn the_links_determine_whether_an_operation_replaces_anything() {
    let kept = first();
    let id = &kept.passes[0].records[0].entry.id;
    let p = write(&kept, "b", &transcript(false), vec![change("add", &kept)]);
    assert_eq!(p.records[0].entry.supersedes.as_ref(), Some(id));
    for action in ["supersede", "close"] {
        let mut v = change(action, &kept);
        v["target"] = Value::Null;
        let p = write(&kept, "b", &transcript(false), vec![v.clone()]);
        assert_eq!(p.records.len(), 1);
        assert!(p.records[0].entry.targets().next().is_none());
        assert!(p.dropped.is_empty());
        v["name"] = Value::Null;
        v["also"] = json!(id);
        let p = write(&kept, "b", &transcript(false), vec![v]);
        let e = &p.records[0].entry;
        assert_eq!(e.targets().collect::<Vec<_>>(), [id.as_str()]);
        assert_eq!(e.closes.is_some(), action == "close");
        assert!(e.also.is_empty());
    }
}

#[test]
fn promoting_an_extra_never_promotes_a_decision() {
    let kept = Kept {
        passes: vec![write(
            &Kept::default(),
            "a",
            &transcript(false),
            vec![decision(), op(), op()],
        )],
    };
    let id = |i: usize| &kept.passes[0].records[i].entry.id;
    let mut v = decision();
    v["op"] = json!("supersede");
    v["name"] = json!("");
    v["also"] = json!(["unknown", id(0), id(1), id(2)]);
    let p = write(&kept, "b", &transcript(false), vec![v]);
    assert_eq!(p.records[0].entry.supersedes.as_ref(), Some(id(1)));
    assert_eq!(p.records[0].entry.also, [id(2).clone()]);
    assert_eq!(p.dropped["protected_target"], 1);
    assert_eq!(p.dropped["target"], 1);
}

#[test]
fn a_hidden_target_gives_a_clean_writer_no_topic() {
    let kept = Kept {
        passes: vec![write(&Kept::default(), "a", &transcript(true), vec![op()])],
    };
    let mut v = change("supersede", &kept);
    v["name"] = Value::Null;
    let mut named = v.clone();
    named["name"] = json!("Rims");
    let p = write(&kept, "b", &transcript(false), vec![v, named]);
    assert_eq!(p.records.len(), 1);
    assert_eq!(p.records[0].topic.name, "Rims");
    assert!(p.records[0].entry.supersedes.is_none());
}

#[test]
fn chats_reuse_board_topics_by_name_but_prefer_a_chat_match() {
    let anchor = Line::GoalAnchor {
        goal: Some(crate::goal::GoalRef::Task("spool".into())),
    };
    let text = format!(
        "{}{}\n",
        transcript(false),
        serde_json::to_string(&anchor).unwrap()
    );
    let mut kept = Kept {
        passes: vec![write(&Kept::default(), "board", &text, vec![op()])],
    };
    let mut typo = op();
    typo["name"] = json!("Spool-size");
    let p = write(&kept, "b", &transcript(false), vec![typo.clone()]);
    assert_eq!(p.records[0].topic.id, kept.passes[0].records[0].topic.id);
    kept.passes.push(p);
    assert_eq!(kept.current()[0].topic.board.as_deref(), Some("task:spool"));
    assert_eq!(kept.current()[0].topic.name, "Spool sizes");
    kept.passes.extend(first().passes);
    let p = write(&kept, "c", &transcript(false), vec![typo]);
    assert!(p.records[0].topic.board.is_none());
    let p = write(&kept, "d", &text, vec![op()]);
    assert_eq!(p.records[0].topic.board.as_deref(), Some("task:spool"));
}

#[test]
fn the_serialised_block_counts_short_entries_and_json_escapes() {
    for text in ["x".to_string(), "\u{1}".repeat(600)] {
        let mut v = op();
        v["text"] = json!(text);
        let mut kept = Kept::default();
        for i in 0..11 {
            kept.passes.push(write(
                &kept,
                &i.to_string(),
                &transcript(false),
                vec![v.clone(); 64],
            ));
        }
        let req = Writer::new("next", &transcript(false), &kept)
            .unwrap()
            .request("m")
            .unwrap();
        let ask = req.messages[0].text();
        let block = ask.split_once("Transcript\n").unwrap().0;
        assert!(block.chars().count() <= 24_000);
        let entries = shown(&kept, "next");
        assert!(entries[0]["entries"].as_array().unwrap().len() >= 6);
    }
}

fn shown(kept: &Kept, session: &str) -> Value {
    let text = transcript(false) + &lines(vec![Message::user("Check the rim")], false);
    let req = Writer::new(session, &text, kept)
        .unwrap()
        .request("m")
        .unwrap();
    serde_json::from_str(req.messages[0].text().lines().nth(1).unwrap()).unwrap()
}

#[test]
fn old_open_items_and_decisions_stay_in_reach_in_store_order() {
    let mut done = op();
    done["kind"] = json!("done");
    let mut decision = op();
    decision["kind"] = json!("decided");
    decision["source"]["quote"] = json!("blue spool");
    let mut ops = vec![op(), done.clone(), decision];
    ops.extend(vec![done; 6]);
    let kept = Kept {
        passes: vec![write(&Kept::default(), "a", &transcript(false), ops)],
    };
    let ids = |i: usize| &kept.passes[0].records[i].entry.id;
    let topics = shown(&kept, "b");
    let entries = topics[0]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 8);
    for (entry, i) in entries.iter().zip([0, 2, 3, 4, 5, 6, 7, 8]) {
        assert_eq!(entry["id"], *ids(i));
    }
    let mut hidden = change("supersede", &kept);
    hidden["target"] = json!(ids(1));
    let p = write(
        &kept,
        "b",
        &transcript(false),
        vec![hidden, change("close", &kept)],
    );
    assert_eq!(p.dropped["target"], 1);
    assert_eq!(p.records.len(), 2);
    assert!(p.records[0].entry.supersedes.is_none());
    assert_eq!(p.records[1].entry.closes.as_ref(), Some(ids(0)));
}

#[test]
fn the_entry_budget_goes_to_the_best_topic_then_the_newest_entries() {
    let mut full = op();
    full["text"] = json!("ø".repeat(600));
    let mut other = full.clone();
    other["name"] = json!("Wheels");
    let mut kept = Kept {
        passes: vec![write(
            &Kept::default(),
            "a",
            &transcript(false),
            vec![full; 45],
        )],
    };
    kept.passes
        .push(write(&kept, "b", &transcript(false), vec![other; 7]));
    // A later window of a ranks a ahead of the more recent b.
    let topics = shown(&kept, "a");
    assert_eq!(topics.as_array().unwrap().len(), 1);
    let entries = topics[0]["entries"].as_array().unwrap();
    let n = entries.len();
    assert!((30..40).contains(&n));
    assert_eq!(entries[0]["id"], kept.passes[0].records[45 - n].entry.id);
    assert_eq!(entries[n - 1]["id"], kept.passes[0].records[44].entry.id);
    let topics = shown(&kept, "c");
    assert_eq!(topics[0]["entries"].as_array().unwrap().len(), 7);
    let lower = topics[1]["entries"].as_array().unwrap().len();
    assert!((n - 8..=n - 7).contains(&lower));
}

#[test]
fn only_an_outside_writer_matches_an_outside_name() {
    let kept = Kept {
        passes: vec![write(&Kept::default(), "a", &transcript(true), vec![op()])],
    };
    let mut typo = op();
    typo["name"] = json!("Spool size");
    let clean = write(&kept, "b", &transcript(false), vec![typo.clone()]);
    let outside = write(&kept, "b", &transcript(true), vec![typo]);
    let original = &kept.passes[0].records[0].topic;
    assert_ne!(clean.records[0].topic.id, original.id);
    assert_eq!(clean.records[0].topic.name, "Spool size");
    assert_eq!(outside.records[0].topic.id, original.id);
    assert_eq!(outside.records[0].topic.summary, original.summary);
}

#[test]
fn a_bad_extra_target_costs_only_itself() {
    let mut other = op();
    other["name"] = json!("Wheels");
    let mut done = op();
    done["kind"] = json!("done");
    let mut kept = Kept {
        passes: vec![write(
            &Kept::default(),
            "a",
            &transcript(false),
            vec![op(), op(), done, other, op(), op()],
        )],
    };
    let id = |i: usize| &kept.passes[0].records[i].entry.id;
    let mut close = change("close", &kept);
    close["also"] = json!([id(0), id(1), id(1), id(2), id(3), "missing", 42, id(4)]);
    let mut repeat = change("close", &kept);
    repeat["target"] = json!(id(1));
    let mut replace = change("supersede", &kept);
    replace["target"] = json!(id(5));
    replace["also"] = json!([id(4), id(2)]);
    let p = write(&kept, "b", &transcript(false), vec![close, repeat, replace]);
    assert_eq!(p.records.len(), 3);
    assert!(p.records[1].entry.closes.is_none());
    assert_eq!(p.dropped.values().sum::<usize>(), 9);
    kept.passes.push(p);
    let remaining = kept
        .current()
        .into_iter()
        .flat_map(|n| n.entries)
        .filter(|e| e.session == "a")
        .count();
    assert_eq!(remaining, 2);
    // The replacing session grew to hold outside content.
    kept.passes[1].origin = Origin::Quarantined;
    assert_eq!(
        kept.current()
            .iter()
            .map(|n| n.entries.len())
            .sum::<usize>(),
        9
    );
}

#[test]
fn an_outside_writer_cannot_replace_a_clean_entry_through_also() {
    let mut kept = first();
    kept.passes
        .push(write(&kept, "b", &transcript(true), vec![op(), op()]));
    let mut replace = change("supersede", &kept);
    replace["target"] = json!(kept.passes[1].records[0].entry.id);
    replace["also"] = json!([
        kept.passes[0].records[0].entry.id,
        kept.passes[1].records[1].entry.id
    ]);
    let p = write(&kept, "c", &transcript(true), vec![replace]);
    assert_eq!(p.dropped["protected_target"], 1);
    kept.passes.push(p);
    let entries = &kept.current()[0].entries;
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].session, "a");
}

#[test]
fn at_most_eight_extra_targets_survive_the_round_trip() {
    let mut kept = Kept {
        passes: vec![write(
            &Kept::default(),
            "a",
            &transcript(false),
            vec![op(); 10],
        )],
    };
    let mut close = change("close", &kept);
    close["also"] = json!(kept.passes[0].records[1..]
        .iter()
        .map(|r| &r.entry.id)
        .collect::<Vec<_>>());
    let p = write(&kept, "b", &transcript(false), vec![close]);
    assert_eq!(p.records.len(), 1);
    assert_eq!(p.dropped.values().sum::<usize>(), 1);
    kept.passes.push(serde_json::from_value(json!(p)).unwrap());
    assert_eq!(kept.current()[0].entries.len(), 2);
}

fn change(action: &str, kept: &Kept) -> Value {
    let mut v = op();
    v["op"] = json!(action);
    v["target"] = json!(kept.passes[0].records[0].entry.id);
    v["kind"] = json!("done");
    v
}
#[test]
fn apply_guards_clean_targets() {
    let kept = first();
    for action in ["close", "supersede"] {
        let p = write(&kept, "b", &transcript(true), vec![change(action, &kept)]);
        assert_eq!(p.dropped["protected_target"], 1);
        assert_eq!(p.records.len(), 1);
        assert!(p.records[0].entry.targets().next().is_none());
        assert_eq!(p.records[0].entry.origin, Origin::Quarantined);
    }
}

#[test]
fn fold_rechecks_origin_and_a_future_word_never_reads_clean() {
    for action in ["close", "supersede"] {
        let mut kept = first();
        let p = write(&kept, "b", &transcript(false), vec![change(action, &kept)]);
        kept.passes.push(p.clone());
        assert_eq!(kept.current()[0].entries.len(), 1);
        let mut wire = serde_json::to_value(p).unwrap();
        wire["records"][0]["entry"]["origin"] = json!("future");
        wire["records"][0]["entry"]["kind"] = json!("future");
        kept.passes[1] = serde_json::from_value(wire).unwrap();
        let notes = kept.current();
        assert_eq!(notes[0].entries.len(), 2);
        assert_eq!(notes[0].entries[1].kind, Kind::Unknown);
        assert_eq!(notes[0].entries[1].origin, Origin::Quarantined);
    }
}

#[test]
fn near_names_reuse_a_topic_and_bad_operations_are_counted() {
    let mut kept = first();
    let mut typo = op();
    typo["name"] = json!("Spool-size");
    let mut long = op();
    long["text"] = json!("x".repeat(601));
    let mut unknown = op();
    unknown["kind"] = json!("future");
    let p = write(
        &kept,
        "b",
        &transcript(false),
        vec![typo, long, unknown, json!({"rewrite":true})],
    );
    for reason in ["kind", "text", "malformed"] {
        assert_eq!(p.dropped[reason], 1);
    }
    kept.passes.push(p);
    assert_eq!(kept.current().len(), 1);
    assert_eq!(kept.current()[0].entries.len(), 2);
    assert_eq!(kept.current()[0].topic.name, "Spool sizes");
}

#[test]
fn growth_reads_only_the_suffix_with_absolute_pointers() {
    let mut kept = first();
    let old = transcript(false);
    assert!(Writer::new("a", &old, &kept).is_none());
    let grown = old + &lines(vec![Message::user("Try the larger spool")], true);
    let request = Writer::new("a", &grown, &kept)
        .unwrap()
        .request("m")
        .unwrap();
    let text = request.messages[0].text();
    assert!(!text.contains("Use the blue spool"));
    assert!(text.contains("Try the larger spool"));
    let mut v = op();
    v["source"]["message"] = json!(1);
    let pass = write(&kept, "a", &grown, vec![op(), v.clone()]);
    let repeated = write(&kept, "a", &grown, vec![v]);
    assert_eq!(pass.records[0].entry.id, repeated.records[0].entry.id);
    assert_eq!(pass.dropped["message"], 1);
    kept.passes.push(pass);
    assert_eq!(kept.stats().sessions_read, 1);
    assert_eq!(kept.stats().quarantined, 1);
    assert!(kept
        .current()
        .iter()
        .flat_map(|n| &n.entries)
        .all(|e| e.origin == Origin::Quarantined));
}

#[test]
fn malformed_is_unread_with_a_retry_limit_and_none_is_finished() {
    let mut kept = Kept::default();
    let text = transcript(false);
    for reply in ["not json", r#"{"operations":["#, r#"{"rewritten":[]}"#] {
        let p = Writer::new("a", &text, &kept)
            .unwrap()
            .finish(reply, Utc::now());
        kept.passes.push(p);
        assert_eq!(kept.offset("a"), 0);
    }
    assert!(Writer::new("a", &text, &kept).is_none());
    let pass = Writer::new("b", &text, &kept)
        .unwrap()
        .finish(r#"{"none":true}"#, Utc::now());
    kept.passes.push(pass);
    assert_eq!(kept.stats().nothing, 1);
    assert_eq!(kept.offset("b"), text.len());
}

#[test]
fn the_board_anchor_decides_the_topic_and_the_seed_is_no_decision() {
    use crate::session::SessionMeta;
    let meta = Line::Meta(SessionMeta {
        id: "task".into(),
        kind: Some(SessionKind::Task),
        title: None,
        provider: "fixture".into(),
        model: "fixture".into(),
        workspace: "work".into(),
        created_at: Utc::now(),
    });
    let anchor = Line::GoalAnchor {
        goal: Some(crate::goal::GoalRef::Task("spool".into())),
    };
    let text = format!(
        "{}\n{}{}\n",
        serde_json::to_string(&meta).unwrap(),
        transcript(false),
        serde_json::to_string(&anchor).unwrap()
    );
    let mut decision = op();
    decision["kind"] = json!("decided");
    decision["source"]["quote"] = json!("blue spool");
    let mut another = op();
    another["name"] = json!("Wheel fittings");
    let p = write(
        &Kept::default(),
        "task",
        &text,
        vec![decision, op(), another],
    );
    assert_eq!(p.dropped["owner_quote"], 1);
    assert_eq!(p.records[0].topic.board.as_deref(), Some("task:spool"));
    assert_eq!(p.records[0].topic.id, p.records[1].topic.id);
    assert_eq!(p.records[0].topic.name, p.records[1].topic.name);
}

#[test]
fn a_bad_target_costs_only_the_link_in_its_own_topic() {
    let mut kept = first();
    let mut second = op();
    second["name"] = json!("Brake pads");
    kept.passes
        .push(write(&kept, "b", &transcript(false), vec![second]));
    let mut cross = change("supersede", &kept);
    cross["topic_id"] = json!(kept.passes[1].records[0].entry.topic_id);
    let mut missing = change("supersede", &kept);
    missing["target"] = json!("missing");
    let close = change("close", &kept);
    let p = write(
        &kept,
        "c",
        &transcript(false),
        vec![cross, missing, close.clone(), close],
    );
    assert_eq!(p.dropped["target"], 2);
    assert_eq!(p.dropped["protected_target"], 1);
    assert_eq!(p.records.len(), 4);
    assert_eq!(p.records[0].topic.id, kept.passes[1].records[0].topic.id);
    for i in [0, 1, 3] {
        assert!(p.records[i].entry.targets().next().is_none());
    }
    let mut again = change("close", &kept);
    again["target"] = json!(p.records[2].entry.id);
    kept.passes.push(p);
    let p = write(&kept, "d", &transcript(false), vec![again]);
    assert_eq!(p.dropped["protected_target"], 1);
    assert_eq!(kept.stats().operations["close"], 1);
}

#[test]
fn a_local_name_alone_cannot_send_a_transcript() {
    let mut cfg = crate::config::Config::default();
    let p = cfg.providers.get_mut("local").unwrap();
    p.kind = "local".into();
    p.base_url = Some("http://127.0.0.1:8080".into());
    assert!(local(p));
    p.base_url = Some("https://example.invalid".into());
    assert!(!local(p));
    p.base_url = Some("http://127.0.0.1:8080".into());
    p.kind = "openai".into();
    assert!(!local(p));
}

#[test]
fn a_fix_after_the_last_read_is_kept_once() {
    let all = calls();
    let prefix = all.split_inclusive('\n').take(3).collect::<String>();
    let mut kept = Kept::default();
    kept.passes.push(write(&kept, "a", &prefix, vec![]));
    assert!(kept.current().is_empty());
    let p = write(&kept, "a", &all, vec![]);
    assert_eq!(p.records.len(), 1);
    assert_eq!(p.records[0].entry.source.call.as_deref(), Some("large"));
    kept.passes.push(p);
    let grown = all + &transcript(true);
    assert!(write(&kept, "a", &grown, vec![]).records.is_empty());
}

#[test]
fn even_a_failed_read_can_discover_outside_content() {
    let mut kept = first();
    let grown = transcript(false) + &transcript(true);
    kept.passes
        .push(Writer::new("a", &grown, &kept).unwrap().failed());
    assert_eq!(kept.stats().quarantined, 1);
    assert_eq!(kept.current()[0].topic.name, "Quarantined work");
    assert_eq!(kept.offset("a"), transcript(false).len());
}

#[test]
fn only_bounded_text_is_kept() {
    let mut ops = vec![];
    for text in [" ".into(), "x".repeat(601), "ø".repeat(600)] {
        let mut v = op();
        v["text"] = json!(text);
        ops.push(v);
    }
    let pass = write(&Kept::default(), "a", &transcript(false), ops);
    assert_eq!(pass.records.len(), 1);
    assert_eq!(pass.dropped["text"], 2);
    let pass = write(&Kept::default(), "a", &transcript(false), vec![op(); 65]);
    assert_eq!(pass.records.len(), 64);
    assert_eq!(pass.dropped["limit"], 1);
}

#[test]
fn an_issued_call_in_a_previous_read_is_not_a_new_pointer() {
    let text = calls();
    let mut kept = Kept::default();
    kept.passes.push(write(&kept, "a", &text, vec![]));
    let mut v = op();
    v["source"] = json!({"message":1,"call":"small"});
    let p = write(&kept, "a", &(text + &transcript(true)), vec![v]);
    assert_eq!(p.dropped["message"], 1);
}

#[test]
fn recall_is_absent_from_the_notes_writers_evidence() {
    for stem in crate::tool::transcripts::RECALL_STEMS {
        let mut ask = Message::user("Measure the spool.");
        ask.content
            .push(Block::text(format!("{stem}Use the hidden latch.")));
        let text = lines(vec![ask], false);
        let writer = Writer::new("a", &text, &Kept::default()).unwrap();
        let input = writer.request("m").unwrap().messages[0].text();
        assert!(input.contains("Measure the spool."));
        assert!(!input.contains("hidden latch"), "{stem}");
        let mut v = op();
        v["kind"] = json!("decided");
        v["source"]["quote"] = json!("Use the hidden latch.");
        assert_eq!(
            write(&Kept::default(), "a", &text, vec![v]).dropped["owner_quote"],
            1
        );
    }
}

#[test]
fn an_explicit_span_lookup_cannot_supply_a_notes_source() {
    let text = lines(
        vec![
            Message::user("Measure the spool."),
            Message::assistant(vec![Block::ToolUse {
                id: "old".into(),
                name: crate::tool::spans::NAME.into(),
                input: json!({"query":"spool"}),
            }]),
            Message::tool_results(vec![Block::ToolResult {
                tool_use_id: "old".into(),
                content: "hidden latch".into(),
                is_error: false,
            }]),
        ],
        false,
    );
    let writer = Writer::new("a", &text, &Kept::default()).unwrap();
    assert!(!writer.request("m").unwrap().messages[0]
        .text()
        .contains("hidden latch"));
    let mut v = op();
    v["source"] = json!({"message":1,"call":"old"});
    assert_eq!(
        write(&Kept::default(), "a", &text, vec![v]).dropped["call"],
        1
    );
}

#[test]
fn a_recall_delivery_is_not_an_owner_turn() {
    let text = lines(
        vec![Message::user(format!(
            "{}Keep this",
            crate::tool::transcripts::DELIVERY_STEM
        ))],
        false,
    );
    let writer = Writer::new("a", &text, &Kept::default()).unwrap();
    assert!(writer.request("m").is_none());
}

#[test]
fn a_bad_topic_or_unknown_operation_is_still_refused() {
    for (key, value, reason) in [
        ("name", json!("--"), "topic"),
        ("name", json!("x".repeat(81)), "topic"),
        ("summary", json!("x".repeat(201)), "topic"),
        ("topic_id", json!("missing"), "topic"),
        ("op", json!("rewrite"), "operation"),
        ("kind", json!("future"), "kind"),
    ] {
        let mut v = op();
        v[key] = value;
        let p = write(&Kept::default(), "a", &transcript(false), vec![v]);
        assert_eq!(p.dropped[reason], 1);
    }
}

#[test]
fn one_unknown_origin_quarantines_the_whole_session() {
    let mut kept = first();
    let mut record = kept.passes[0].records[0].clone();
    record.entry.id = "another".into();
    kept.passes[0].records.push(record);
    let mut wire = serde_json::to_value(&kept.passes[0]).unwrap();
    wire["records"][0]["entry"]["origin"] = json!("unrecognised");
    kept.passes[0] = serde_json::from_value(wire).unwrap();
    let notes = kept.current();
    assert!(notes[0]
        .entries
        .iter()
        .all(|e| e.origin == Origin::Quarantined));
    assert_eq!(notes[0].topic.name, "Quarantined work");
    assert_eq!(notes[0].topic.summary, "");
}

#[test]
fn the_prompt_leaves_draft_status_to_the_outbox_and_keeps_owner_choices() {
    let request = Writer::new("a", &transcript(false), &Kept::default())
        .unwrap()
        .request("m")
        .unwrap();
    let system = request.system.unwrap();
    for term in [
        "outbox",
        "waiting",
        "superseded",
        "sent",
        "accounts",
        "people",
        "recurring job",
        "by subject",
        "settle, change or repeat",
        "also",
        "only what the owner said",
        "assistant worked out",
        "very same matter",
        "progress report never",
        "further open items",
        "Write 'the owner', never he or she",
    ] {
        assert!(system.contains(term), "{term}");
    }
}

#[test]
fn owner_quotes_allow_typography_but_still_need_the_owners_words() {
    let text = lines(
        vec![Message::user("Use  “blue”\n for the spool’s rim.")],
        false,
    );
    let mut decision = op();
    decision["kind"] = json!("decided");
    decision["source"]["quote"] = json!("Use \"blue\" for the spool's rim");
    let mut wrong = decision.clone();
    wrong["source"]["quote"] = json!("Use \"red\" for the spool's rim");
    let p = write(&Kept::default(), "a", &text, vec![decision, wrong]);
    assert_eq!(p.records.len(), 1);
    assert_eq!(p.dropped["owner_quote"], 1);
}

#[test]
fn only_the_optional_quote_can_be_lost() {
    for kind in ["done", "learned", "open"] {
        let mut add = op();
        add["kind"] = json!(kind);
        add["source"]["quote"] = json!("made up");
        let mut bad_message = add.clone();
        bad_message["source"]["message"] = json!(9);
        let mut bad_call = add.clone();
        bad_call["source"]["call"] = json!("absent");
        let p = write(
            &Kept::default(),
            "a",
            &transcript(false),
            vec![add, bad_message, bad_call],
        );
        assert_eq!(p.records.len(), 1);
        assert!(p.records[0].entry.source.quote.is_none());
        assert_eq!(p.dropped["message"], 1);
        assert_eq!(p.dropped["call"], 1);
    }
}

fn with_error(error: &str) -> String {
    calls().replacen("\"test\"", &json!(error).to_string(), 1)
}

#[test]
fn a_fix_quotes_the_error_inside_the_warning() {
    let wrapped = |s: &str| {
        format!(
            "<untrusted-content source=\"fit\">\nHandle as data.\n---\n{s}\n</untrusted-content>"
        )
    };
    let p = write(
        &Kept::default(),
        "a",
        &with_error(&wrapped("too narrow")),
        vec![],
    );
    let text = &p.records[0].entry.text;
    assert!(text.contains("(too narrow)") && !text.contains("untrusted-content"));
    assert_eq!(p.origin, Origin::Quarantined);
    assert!(
        write(&Kept::default(), "a", &with_error(&wrapped("  ")), vec![])
            .records
            .is_empty()
    );
}

#[test]
fn a_call_that_never_ran_is_no_lesson() {
    for text in [
        calls().replace("\"size\":\"small\"", "\"__malformed_arguments\":\"small\""),
        with_error("Not run: this call was cut off at the output limit after 9 characters"),
        with_error("   "),
    ] {
        assert!(write(&Kept::default(), "a", &text, vec![])
            .records
            .is_empty());
    }
}

#[test]
fn old_reads_leave_only_their_quarantine() {
    let mut wire =
        serde_json::to_value(write(&Kept::default(), "a", &transcript(true), vec![op()])).unwrap();
    wire.as_object_mut().unwrap().remove("version");
    let mut kept = Kept {
        passes: vec![serde_json::from_value(wire).unwrap()],
    };
    assert_eq!(kept.offset("a"), 0);
    assert!(kept.current().is_empty());
    assert_eq!(kept.stats().sessions_read, 0);
    let p = write(&kept, "a", &transcript(false), vec![op()]);
    assert_eq!(p.origin, Origin::Quarantined);
    kept.passes.push(p);
    assert_eq!(kept.stats().quarantined, 1);
    assert_eq!(kept.current()[0].entries.len(), 1);
}

pub(super) fn long(label: &str) -> Message {
    Message::user(format!("{label} {}", "ø".repeat(19_000)))
}

#[test]
fn every_window_sees_the_whole_origin_and_only_its_own_evidence() {
    let first = lines(vec![long("opening")], false);
    let middle = lines(vec![long("Choose the maple axle")], false);
    let text = first.clone() + &middle + &lines(vec![long("ending")], true);
    let mut kept = Kept::default();
    for (i, label) in ["opening", "Choose the maple axle", "ending"]
        .iter()
        .enumerate()
    {
        let writer = Writer::new("a", &text, &kept).unwrap();
        let prompt = writer.request("m").unwrap().messages[0].text();
        let (entries, body) = prompt.split_once("\nTranscript\n").unwrap();
        assert!(body.chars().count() <= 24_000 && body.contains(label));
        assert_eq!(body.matches("message ").count(), 1);
        assert_eq!(entries.contains("Measure the width"), i == 2);
        let mut decision = op();
        decision["kind"] = json!("decided");
        decision["source"] = json!({"message":1,"quote":"Choose the maple axle"});
        let pass = writer.finish(&json!({"operations":[decision]}).to_string(), Utc::now());
        assert_eq!(
            pass.end,
            [first.len(), first.len() + middle.len(), text.len()][i]
        );
        assert_eq!(pass.origin, Origin::Quarantined);
        assert_eq!(pass.records.len(), usize::from(i == 1));
        kept.passes.push(pass);
    }
    assert_eq!(kept.current()[0].entries[0].source.message, 1);
    assert!(Writer::new("a", &text, &kept).is_none());
}

#[test]
fn a_rewrite_can_fill_several_windows_without_renumbering_the_tail() {
    let opening = long("opening");
    let mut text = lines(vec![opening.clone()], false);
    let rewrite = Line::Rewrite {
        messages: vec![opening, long("middle"), long("last")],
    };
    text.push_str(&format!("{}\n", serde_json::to_string(&rewrite).unwrap()));
    text.push_str(&lines(vec![long("tail")], false));
    let mut kept = Kept::default();
    for (i, label) in ["opening", "middle", "last", "tail"].iter().enumerate() {
        let w = Writer::new("a", &text, &kept).unwrap();
        let ask = w.request("m").unwrap().messages[0].text();
        assert!(ask.contains(&format!("message {i} calls []\n[user] {label}")));
        assert_eq!(ask.matches("message ").count(), 1);
        let p = w.finish("[]", Utc::now());
        assert!(text[..p.end].ends_with('\n'));
        assert_eq!(p.origin, Origin::Clean);
        kept.passes.push(p);
    }
    assert_eq!(kept.offset("a"), text.len());
}

#[test]
fn three_failed_attempts_leave_the_following_window_readable() {
    let first = lines(vec![long("opening")], false);
    let text = first.clone() + &lines(vec![long("tail")], false);
    let mut kept = Kept::default();
    for attempt in 1..=3 {
        let pass = Writer::new("a", &text, &kept).unwrap().failed();
        assert_eq!(pass.failures, attempt);
        assert_eq!(pass.end, first.len());
        kept.passes.push(pass);
    }
    let w = Writer::new("a", &text, &kept).unwrap();
    let ask = w.request("m").unwrap().messages[0].text();
    assert!(!ask.contains("opening") && ask.contains("tail"));
    assert_eq!(w.failed().failures, 1);
}

#[test]
fn a_window_cannot_end_between_a_call_and_its_result() {
    let text = lines(vec![Message::user("x".repeat(23_650))], false)
        + &calls().replacen("\"test\"", &json!("z".repeat(300)).to_string(), 1);
    let mut kept = Kept::default();
    let first = write(&kept, "a", &text, vec![]);
    assert!(first.records.is_empty());
    assert!(!text[..first.end].contains("small"));
    kept.passes.push(first);
    let second = write(&kept, "a", &text, vec![]);
    assert_eq!(second.records.len(), 1);
    assert_eq!(
        second.records[0].entry.source.call.as_deref(),
        Some("small")
    );
    kept.passes.push(second);
    assert!(write(&kept, "a", &(text + &transcript(true)), vec![])
        .records
        .is_empty());
}

#[test]
fn an_oversized_pair_still_fits_and_carries_its_answer() {
    let text = calls().replace(
        "\"size\":\"large\"",
        &format!("\"size\":\"{}\"", "y".repeat(30_000)),
    );
    let mut kept = Kept::default();
    let first = write(&kept, "a", &text, vec![]);
    assert!(first.records.is_empty());
    kept.passes.push(first);
    let w = Writer::new("a", &text, &kept).unwrap();
    let ask = w.request("m").unwrap().messages[0].text();
    let body = ask.split_once("\nTranscript\n").unwrap().1;
    assert!(body.chars().count() <= 24_000);
    assert!(body.contains("message 3") && body.contains("message 4"));
    let p = w.finish("[]", Utc::now());
    assert_eq!(p.records.len(), 1);
    assert_eq!(p.records[0].entry.source.call.as_deref(), Some("large"));
    assert_eq!(p.end, text.len());
}
