use super::*;
use serde_json::json;

type Step<'a> = (&'a str, Value, &'a str, bool);

fn trace(steps: &[Step<'_>]) -> Vec<Message> {
    let mut messages = Vec::new();
    for (i, (tool, input, result, error)) in steps.iter().enumerate() {
        let id = i.to_string();
        messages.push(Message::assistant(vec![Block::ToolUse {
            id: id.clone(),
            name: (*tool).into(),
            input: input.clone(),
        }]));
        let mut answer = Message::tool_results(vec![Block::ToolResult {
            tool_use_id: id.clone(),
            content: (*result).into(),
            is_error: *error,
        }]);
        answer.tool_provenance.insert(id, false);
        messages.push(answer);
    }
    messages
}

fn shapes() -> Vec<ToolShape> {
    ["kiln", "glaze", "rack", "index", "guide", "chart"]
        .into_iter()
        .map(|name| {
            ToolShape::of(
                name,
                &format!("Studio {name}"),
                &json!({
                    "properties": {"tile": {"type": "string"}, "coat": {"type": "number"}},
                    "required": ["tile"]
                }),
            )
        })
        .collect()
}

// Every trace, including the ones for new rules, visits the independent
// oracle. A key alone misses a changed quote, provenance or role name.
fn compare(
    messages: &[Message],
    shapes: &[ToolShape],
    refused: &Refused,
) -> Option<concepts::Pattern> {
    let result = extract("studio", messages, shapes, refused);
    assert_eq!(
        result,
        concepts::extract("studio", messages, shapes, refused),
        "{messages:?}"
    );
    result
}

fn check(steps: &[Step<'_>]) -> Option<concepts::Pattern> {
    compare(&trace(steps), &shapes(), &Refused::new())
}

fn bind(steps: &[Step<'_>], rules: Vec<Rule>) -> Option<Bindings> {
    let messages = trace(steps);
    let shapes = shapes();
    let refused = Refused::new();
    compare(&messages, &shapes, &refused);
    let pattern = Pattern::new(rules).unwrap();
    let loaded = Pattern::decode(&pattern.canonical_bytes()).unwrap();
    loaded.bind(&calls(&messages, &shapes, &refused))
}

#[test]
fn bracket_winner_needs_distinct_tools_and_no_tie() {
    let mut steps = [
        ("rack", json!({"tile":12,"bin":"aa"}), "ready", false),
        (
            "glaze",
            json!({"id":"12","bin":"bb","coat":1}),
            "done",
            false,
        ),
    ];
    let open = check(&steps).unwrap();
    assert_eq!(open.kind, Kind::Bracket);
    assert_eq!(open.closer, None);
    assert_eq!(open.refused_with, None);
    // Just the bin changes. Now two values have the same support.
    steps[1].1["bin"] = json!("aa");
    assert_eq!(check(&steps), None);
    steps[1].0 = "rack";
    steps[1].1["bin"] = json!("bb");
    assert_eq!(check(&steps), None);

    for (a, b, expected) in [
        (json!(4), json!(4), true),
        (json!(4), json!("4"), false),
        (json!("é"), json!("é"), true),
        (json!(true), json!(true), false),
        (json!(["AB"]), json!(["AB"]), false),
    ] {
        steps[0].1["tile"] = a;
        steps[1].0 = "glaze";
        steps[1].1["id"] = b;
        assert_eq!(check(&steps).is_some(), expected);
    }
}

#[test]
fn a_failed_tool_counts_toward_sharing_but_cannot_be_the_change_without_a_success() {
    let steps = [
        ("kiln", json!({"id":"AA","x":true,"y":true}), "cold", true),
        ("rack", json!({"tile":"AA","bin":"BB"}), "ready", false),
        (
            "glaze",
            json!({"id":"AA","bin":"BB","coat":1}),
            "done",
            false,
        ),
    ];
    assert_eq!(check(&steps[1..]), None);
    let hit = check(&steps).unwrap();
    assert_eq!(hit.change.name, "glaze");
    assert_eq!(hit.refused_with, None);
}

#[test]
fn bracket_commits_to_earliest_qualifying_error_and_last_distinct_neighbours() {
    let thin = json!({"id":"TT"});
    let wide = json!({"id":"TT","flag":true});
    let mut steps = vec![
        ("kiln", thin.clone(), "too narrow", true),
        ("glaze", wide.clone(), "  first  ", true),
        ("kiln", wide.clone(), "another", true),
        ("kiln", wide.clone(), "ready", false),
        ("rack", thin.clone(), "ready", false),
        ("glaze", thin.clone(), "worked narrower", false),
        ("kiln", thin.clone(), "later", false),
        ("chart", thin.clone(), "last", false),
        ("rack", thin.clone(), "again", false),
        ("glaze", wide.clone(), "again", false),
    ];
    let hit = check(&steps).unwrap();
    assert_eq!(hit.change.name, "glaze");
    assert_eq!(hit.enabler.name, "rack");
    assert_eq!(hit.closer.unwrap().name, "chart");
    assert_eq!(hit.refused_with.as_deref(), Some("first"));
    assert_eq!(
        bind(&steps, vec![bracket()]).unwrap().slots,
        [Some(1), Some(5), Some(4), Some(7)]
    );
    // Without either wide error there are two widest tools.
    steps.drain(1..3);
    assert_eq!(check(&steps), None);
    // An error after that tool succeeded cannot resolve the tie.
    steps.push(("glaze", wide, "late", true));
    assert_eq!(check(&steps), None);
}

#[test]
fn bracket_fallback_binds_first_success_even_if_narrow_and_never_retries_it() {
    let steps = [
        ("rack", json!({"id":9}), "ok", false),
        ("glaze", json!({"id":9}), "ok", false),
        ("kiln", json!({"id":9}), "ok", false),
        ("glaze", json!({"id":9,"x":true}), "ok", false),
        ("glaze", json!({"id":9,"x":true}), "late", true),
    ];
    let hit = check(&steps).unwrap();
    assert_eq!(hit.enabler.name, "rack");
    assert_eq!(hit.closer.unwrap().name, "kiln");
    assert_eq!(hit.refused_with, None);
    assert_eq!(check(&steps[1..]), None);
}

#[test]
fn bracket_read_window_is_global_but_external_covers_the_whole_thread() {
    let long = format!("{}界", "x".repeat(299));
    let steps = [
        ("guide", json!({}), "discarded", false),
        ("index", json!({}), "  start ", false),
        ("guide", json!({}), &long, false),
        ("chart", json!({}), "tool later on thread", false),
        ("glaze", json!({"id":"ZZ"}), "elsewhere", false),
        ("guide", json!({}), "too late", false),
        ("glaze", json!({"id":"TT","x":null}), &long, true),
        ("rack", json!({"id":"TT"}), "ready", false),
        ("glaze", json!({"id":"TT","x":null}), "done", false),
        ("chart", json!({"id":"TT"}), "error", true),
    ];
    let mut messages = trace(&steps);
    let run = |m: &[Message]| compare(m, &shapes(), &Refused::new()).unwrap();
    messages[1].tool_provenance.clear();
    let hit = run(&messages);
    assert!(!hit.external);
    let cut = format!("{}…", "x".repeat(299));
    assert_eq!(
        hit.read,
        [
            "index {} → start".to_string(),
            format!("guide {{}} → {cut}")
        ]
    );
    assert_eq!(hit.refused_with, Some(cut));
    messages[19].tool_provenance.clear();
    assert!(run(&messages).external);
    messages[19].tool_provenance.insert("9".into(), false);
    messages[3].tool_provenance.insert("1".into(), true);
    assert!(run(&messages).external);
}

fn pair() -> [Step<'static>; 3] {
    [
        ("glaze", json!({"tile":"AA","coat":1}), "one", false),
        ("index", json!({}), "AA BB", false),
        ("glaze", json!({"coat":1,"tile":"BB"}), "two", false),
    ]
}

#[test]
fn linked_requires_one_changed_string_and_a_literal_witness_before_the_second() {
    let positive = pair();
    assert_eq!(check(&positive).unwrap().kind, Kind::Linked);
    let mut late = positive.clone();
    late.swap(1, 2);
    assert_eq!(check(&late), None);
    let mut two_fields = positive.clone();
    two_fields[2].1["coat"] = json!(2);
    assert_eq!(check(&two_fields), None);
    let mut byte = positive.clone();
    // Both strings still occur literally.
    byte[2].1["tile"] = json!("B");
    assert_eq!(check(&byte), None);
    let mut unary = positive.clone();
    for i in [0, 2] {
        unary[i].1.as_object_mut().unwrap().remove("coat");
    }
    assert_eq!(check(&unary), None);
    let mut missing = positive.clone();
    missing[1].2 = "AA bb";
    assert_eq!(check(&missing), None);
    let mut same = positive.clone();
    same[1].0 = "glaze";
    assert_eq!(check(&same), None);
    for i in 0..3 {
        let mut failed = positive.clone();
        failed[i].3 = true;
        assert_eq!(check(&failed), None);
    }
    let mut renamed = positive;
    renamed[2].1 = json!({"tag":"BB","coat":1});
    assert_eq!(check(&renamed), None);
}

#[test]
fn linked_searches_second_then_first_then_source_and_keeps_two_other_reads() {
    let mut steps = [
        ("glaze", json!({"tile":"XX","coat":1}), "no witness", false),
        ("glaze", json!({"tile":"AA","coat":1}), " first ", false),
        ("glaze", json!({"tile":"AA","coat":1}), "later first", false),
        ("guide", json!({}), "old", false),
        ("index", json!({}), "AA BB CC", false),
        ("chart", json!({}), "AA BB", false),
        ("guide", json!({}), "last", false),
        ("glaze", json!({"tile":"BB","coat":1}), "second", false),
        ("glaze", json!({"tile":"CC","coat":1}), "third", false),
    ];
    assert_eq!(
        bind(&steps, vec![linked()]).unwrap().slots,
        [Some(7), Some(1), Some(4)]
    );
    let hit = check(&steps).unwrap();
    assert_eq!(hit.enabler.name, "index");
    assert_eq!(hit.read.len(), 3);
    assert!(hit.read[0].ends_with("→ first"));
    assert_eq!(&hit.read[1..], ["chart {} → AA BB", "guide {} → last"]);
    steps[7].2 = "first";
    assert_eq!(check(&steps).unwrap().read.len(), 2);
    for i in 0..steps.len() {
        let mut messages = trace(&steps);
        messages[2 * i + 1].tool_provenance.clear();
        let hit = compare(&messages, &shapes(), &Refused::new()).unwrap();
        assert_eq!(hit.external, matches!(i, 1 | 4 | 5 | 6 | 7));
    }
}

#[test]
fn bracket_wins_even_when_linked_finishes_first() {
    let mut steps = pair().to_vec();
    steps.extend([
        ("rack", json!({"id":9}), "ready", false),
        ("kiln", json!({"id":9,"hot":true}), "fired", false),
    ]);
    assert_eq!(check(&steps).unwrap().kind, Kind::Bracket);
    assert!(bind(&steps, vec![linked()]).is_some());
    for rules in [vec![bracket(), linked()], vec![linked(), bracket()]] {
        let n = rules[0].roles.len();
        let hit = bind(&steps, rules).unwrap();
        assert_eq!(hit.alternative, 0);
        assert_eq!(hit.slots.len(), n);
    }
}

/// Retry asks whether a failed tool recovered on the same thing. Recheck
/// asks whether the original tool returned after an intervening operation
/// on that thing. Sweep asks whether one operation was repeated with just
/// a target changed, even without a lookup naming both. They separate
/// recovery, a return visit and repetition from evidence of a link.
#[test]
fn retry_recheck_and_sweep_each_have_a_near_miss() {
    let retry = Rule {
        scope: Scope::Run,
        roles: vec![
            Role {
                outcome: Outcome::Error,
                ..Role::default()
            },
            Role {
                tool: Tool::Same(0),
                order: Order::After(0),
                relation: Relation::SharesValue(0),
                ..Role::default()
            },
        ],
    };
    let mut steps = [
        ("kiln", json!({"tile":12}), "cold", true),
        ("kiln", json!({"id":"12"}), "hot", false),
    ];
    assert!(bind(&steps, vec![retry.clone()]).is_some());
    steps[1].1["id"] = json!("13");
    assert_eq!(bind(&steps, vec![retry]), None);

    let recheck = Rule {
        scope: Scope::MostShared { min_tools: 2 },
        roles: vec![
            Role::default(),
            Role {
                order: Order::After(0),
                ..Role::default()
            },
            Role {
                tool: Tool::Same(0),
                order: Order::After(1),
                ..Role::default()
            },
        ],
    };
    let mut steps = [
        ("rack", json!({"tile":"AA"}), "raw", false),
        ("kiln", json!({"id":"AA"}), "done", false),
        ("rack", json!({"tile":"AA"}), "fired", false),
    ];
    assert!(bind(&steps, vec![recheck.clone()]).is_some());
    steps[2].0 = "chart";
    assert_eq!(bind(&steps, vec![recheck]), None);

    let sweep = Rule {
        scope: Scope::Run,
        roles: vec![
            Role {
                arity: Arity::AtLeast(2),
                ..Role::default()
            },
            Role {
                tool: Tool::Same(0),
                order: Order::After(0),
                relation: Relation::OneStringChange(0),
                ..Role::default()
            },
        ],
    };
    let [one, _, two] = pair();
    let mut steps = [one, two];
    assert!(bind(&steps, vec![sweep.clone()]).is_some());
    assert_eq!(check(&steps), None);
    steps[1].0 = "kiln";
    assert_eq!(bind(&steps, vec![sweep]), None);
}

#[test]
fn result_order_consumes_pending_ids_once_and_refusals_do_not_bind() {
    let steps = [
        ("glaze", json!({"tile":9,"flag":true}), "done", false),
        ("rack", json!({"tile":9}), "ready", false),
    ];
    assert_eq!(check(&steps), None);
    let [change, done, rack, ready]: [_; 4] = trace(&steps).try_into().unwrap();
    let messages = [done.clone(), change, rack, ready.clone(), done, ready];
    let mut tools = shapes();
    let hit = compare(&messages, &tools, &Refused::new()).unwrap();
    assert_eq!(hit.enabler.name, "rack");
    assert_eq!(calls(&messages, &tools, &Refused::new()).len(), 2);
    let refused = Refused::from([("rack".into(), steps[1].1.to_string())]);
    assert_eq!(compare(&messages, &tools, &refused), None);
    tools.retain(|t| t.name != "rack");
    assert_eq!(compare(&messages, &tools, &Refused::new()), None);
    for result in ["Blocked by policy AA BB", "Denied by the user AA BB"] {
        let mut steps = pair();
        steps[1].2 = result;
        assert_eq!(check(&steps), None);
    }
}

#[test]
fn identity_is_pinned_to_the_ordered_wire_format() {
    let single = Pattern::new(vec![Rule {
        scope: Scope::Run,
        roles: vec![Role::default()],
    }])
    .unwrap();
    let bytes = br#"{"version":1,"alternatives":[{"scope":"run","roles":[{"pick":"first","outcome":"success","tool":"distinct","order":"anywhere","arity":"any","relation":"any","optional":false}]}]}"#;
    assert_eq!(single.canonical_bytes(), bytes);
    assert_eq!(single.id(), <[u8; 32]>::from(Sha256::digest(bytes)));
    let both = Pattern::new(vec![bracket(), linked()]).unwrap();
    let reversed = Pattern::new(vec![linked(), bracket()]).unwrap();
    assert_ne!(both.id(), reversed.id());
    let mut wire: Value = serde_json::from_slice(&both.canonical_bytes()).unwrap();
    let pretty = serde_json::to_vec_pretty(&wire).unwrap();
    assert_eq!(Pattern::decode(&pretty).unwrap().id(), both.id());
    wire["alternatives"][0]["roles"][3]["optional"] = json!(false);
    assert_ne!(
        Pattern::decode(&serde_json::to_vec(&wire).unwrap())
            .unwrap()
            .id(),
        both.id()
    );
}

#[test]
fn refuse_the_whole_pattern_on_unknown_syntax_and_unbound_references() {
    let valid = Pattern::new(vec![bracket(), linked()]).unwrap();
    for (path, value) in [
        ("/version", json!(2)),
        ("/alternatives/0/scope", json!("later")),
        ("/alternatives/0/roles/0/pick", json!("later")),
        ("/alternatives/1/roles/1/tool", json!({"same":1})),
        ("/alternatives/1/roles/1/order", json!({"before":255})),
        (
            "/alternatives/1/roles/2/relation",
            json!({"mentions_change":0}),
        ),
        ("/alternatives/1/roles/2/relation", json!({"future":0})),
        ("/alternatives/1/roles/2/pick", json!("earliest_complete")),
    ] {
        let mut wire: Value = serde_json::from_slice(&valid.canonical_bytes()).unwrap();
        *wire.pointer_mut(path).unwrap() = value;
        assert!(
            Pattern::decode(&serde_json::to_vec(&wire).unwrap()).is_none(),
            "{path}"
        );
    }
    let mut wire: Value = serde_json::from_slice(&valid.canonical_bytes()).unwrap();
    wire["alternatives"][0]["roles"][0]["label"] = json!("untyped");
    assert!(Pattern::decode(&serde_json::to_vec(&wire).unwrap()).is_none());
    assert!(Pattern::decode(&vec![b' '; MAX_BYTES + 1]).is_none());
    assert!(Pattern::new(vec![]).is_none());
    assert!(Pattern::new(vec![bracket(); MAX_RULES + 1]).is_none());
    let mut rule = bracket();
    rule.roles = vec![Role::default(); MAX_ROLES + 1];
    assert!(Pattern::new(vec![rule]).is_none());
}

/// Exhaust the short prefixes of a small vocabulary. In particular, a
/// single added error can change the winning value or break a width tie.
#[test]
fn short_prefixes_match_the_full_record() {
    let [first, source, second] = pair();
    let vocabulary = [
        first,
        source,
        second,
        ("rack", json!({"id":"AA"}), "ready", false),
        ("rack", json!({"id":"BB"}), "ready", false),
        ("glaze", json!({"id":"AA","coat":1}), "cold", true),
        ("kiln", json!({"id":"AA","coat":true}), "fired", false),
    ];
    let tools = shapes();
    let refused = Refused::new();
    for len in 0..=4 {
        for mut n in 0..vocabulary.len().pow(len) {
            let steps: Vec<_> = (0..len)
                .map(|_| {
                    let step = vocabulary[n % vocabulary.len()].clone();
                    n /= vocabulary.len();
                    step
                })
                .collect();
            compare(&trace(&steps), &tools, &refused);
        }
    }
}
