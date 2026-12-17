use super::*;
use crate::{
    agent::Taint,
    census::{
        self,
        origins::{origin_groups, OriginSession},
        Paths,
    },
    memory::concept_graph::tests::fixture,
    message::{Block, Message},
    session::{Record as Event, RunStats, SessionKind, SessionMeta},
    testdir::TestDir,
};
use chrono::{DateTime, Duration, Utc};
use score::tests::{freeze, predict_one, read_one};
use std::fs;

fn at(hour: i64) -> DateTime<Utc> {
    "2026-01-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap() + Duration::hours(hour)
}

pub(super) fn group(ids: &[&str], hour: i64) -> OriginGroup {
    OriginGroup {
        sessions: ids
            .iter()
            .enumerate()
            .map(|(i, id)| OriginSession {
                id: id.to_string(),
                created: at(hour + i as i64),
            })
            .collect(),
        point: None,
    }
}

pub(super) fn sample(n: usize) -> Vec<OriginGroup> {
    (0..n)
        .map(|i| group(&[&format!("tile-{i}")], i as i64))
        .collect()
}

fn row(db: &Memory, generation: u64, id: &str) -> Row {
    db.manifest_row(generation, id).unwrap().unwrap()
}

fn sides(rows: &Rows<'_>) -> [usize; 3] {
    [Train, Validation, Test].map(|s| rows.iter().filter(|(_, r)| r.assignment == s).count())
}

#[test]
fn first_cut_floors_the_two_boundaries() -> Result<()> {
    let snapshot = Snapshot {
        instance: "fixture",
        index: Index::new(),
        forgotten: BTreeSet::new(),
    };
    for (n, expected) in [
        (0, [0, 0, 0]),
        (1, [0, 0, 1]),
        (4, [2, 1, 1]),
        (5, [3, 1, 1]),
        (10, [6, 2, 2]),
        (11, [6, 2, 3]),
    ] {
        assert_eq!(sides(&snapshot.plan_cut(1, &sample(n), false)?), expected);
    }
    Ok(())
}

#[test]
fn latest_session_places_the_whole_group_and_forget_never_recuts() -> Result<()> {
    let dir = TestDir::new("manifest-latest");
    let mut db = fixture(&dir)?;
    let mut groups = sample(4);
    let mut long = group(&["vanishing-quartz", "surviving-quartz"], -1);
    long.sessions[1].created = at(12);
    groups.insert(0, long);
    db.write_manifest(1, Change::First(&groups))?;
    let test = row(&db, 1, "vanishing-quartz");
    assert_eq!(
        test,
        Row {
            assignment: Test,
            generation: 1,
            ordinal: 4
        }
    );
    assert_eq!(row(&db, 1, "surviving-quartz"), test);
    let saved = load(&db.conn, 1, None)?;
    // The suppression digest survives by design. Use the unique graph
    // revision id to prove the row itself left the file, as in step 4.
    let marker = |id: &str| saved[&digest(&db.instance, id).unwrap()].id.as_str();
    let has = |db: &Memory, s: &str| {
        fs::read(db.conn.path().unwrap())
            .unwrap()
            .windows(s.len())
            .any(|w| w == s.as_bytes())
    };
    let gone = marker("vanishing-quartz");
    let kept = marker("surviving-quartz");
    assert!(has(&db, gone) && has(&db, kept));
    assert!(!has(&db, "vanishing-quartz"));
    assert_eq!(db.forget_session("vanishing-quartz")?.objects, 1);
    assert!(!has(&db, gone) && has(&db, kept));
    assert!(db.manifest_row(1, "vanishing-quartz")?.is_none());
    assert_eq!(row(&db, 1, "surviving-quartz"), test);
    assert_eq!(row(&db, 1, "tile-3").assignment, Validation);
    // Dealing the group again writes nothing back for the forgotten member.
    db.write_manifest(
        1,
        Change::Deal {
            group: &groups[0],
            first_seen: "vanishing-quartz",
        },
    )?;
    assert!(db.manifest_row(1, "vanishing-quartz")?.is_none());
    assert!(!has(&db, gone));
    assert!(db.write_manifest(1, Change::First(&sample(2))).is_err());
    Ok(())
}

fn pool_id(db: &Memory, seed: &str, side: Assignment) -> String {
    (0..1000)
        .map(|i| format!("{seed}-{i}"))
        .find(|id| {
            let key = sql::source_digest(&db.instance, &source(id)).unwrap();
            let low = u8::from_str_radix(&key[62..], 16).unwrap() & 1;
            (low == 0) == (side == Held)
        })
        .unwrap()
}

fn observe(db: &mut Memory, group: &OriginGroup, id: &str) -> Result<()> {
    db.write_manifest(
        1,
        Change::Deal {
            group,
            first_seen: id,
        },
    )?;
    Ok(())
}

#[test]
fn deal_copies_the_stored_bit_even_after_forget() -> Result<()> {
    let dir = TestDir::new("manifest-deal");
    let mut db = fixture(&dir)?;
    db.write_manifest(1, Change::First(&sample(2)))?;
    for (side, other) in [(Held, Shadow), (Shadow, Held)] {
        let first = pool_id(&db, "start", side);
        let later = pool_id(&db, "later", other);
        let last = pool_id(&db, "last", other);
        observe(&mut db, &group(&[&first], 3), &first)?;
        let original = row(&db, 1, &first);
        assert_eq!(original.assignment, side);
        observe(&mut db, &group(&[&first, &later], 3), &later)?;
        assert_eq!(row(&db, 1, &later), original);
        db.forget_session(&first)?;
        assert_eq!(row(&db, 1, &later), original);
        observe(&mut db, &group(&[&later, &last], 4), &last)?;
        assert_eq!(row(&db, 1, &last), original);
        db.forget_session(&later)?;
        db.forget_session(&last)?;
        assert!(db.manifest_row(1, &last)?.is_none());
        assert_eq!(load(&db.conn, 1, None)?.len(), 2);
    }
    assert_eq!(deal(1, 0, "a")?.assignment, Held);
    assert_eq!(deal(1, 0, "f")?.assignment, Shadow);
    Ok(())
}

#[test]
fn joins_preserve_scored_tests_and_drop_only_the_pre_join_point() -> Result<()> {
    for scored in [false, true] {
        let dir = TestDir::new("manifest-join");
        let mut db = fixture(&dir)?;
        let mut groups = sample(4);
        let mut test = group(&["empty-ore", "failed-ore", "later-ore"], 5);
        test.point = Some(1);
        groups.push(test);
        db.write_manifest(1, Change::First(&groups))?;
        if scored {
            freeze(&mut db, "failed-ore")?;
        }
        let prior = load(&db.conn, 1, None)?;
        let impact = db.write_manifest(
            1,
            Change::Join {
                left: &groups[4],
                right: &groups[0],
                bridge: Some("bridge-ore"),
            },
        )?;
        let after = load(&db.conn, 1, None)?;
        assert_eq!(after.len(), 8);
        let train = row(&db, 1, "tile-0");
        assert_eq!(row(&db, 1, "bridge-ore"), train);
        for id in members(&groups[4]) {
            let key = digest(&db.instance, id)?;
            assert_eq!(prior[&key].id == after[&key].id, scored);
            assert_eq!(
                after[&key].row,
                if scored { prior[&key].row } else { train }
            );
        }
        match impact {
            Impact::JoinedAfterScoring { points } if scored => {
                assert_eq!(points, ["failed-ore"])
            }
            Impact::Dropped(points) if !scored => assert_eq!(points, ["failed-ore"]),
            _ => panic!("missing join impact"),
        }
    }
    Ok(())
}

#[test]
fn join_precedence_is_symmetric_for_every_pair() -> Result<()> {
    let order = [Train, Validation, Shadow, Test, Held];
    let a = group(&["left"], 0);
    let b = group(&["right"], 1);
    for (i, &x) in order.iter().enumerate() {
        for (j, &y) in order.iter().enumerate() {
            let left = Row {
                generation: 1,
                ordinal: 0,
                assignment: x,
            };
            let right = Row {
                generation: 1,
                ordinal: 1,
                assignment: y,
            };
            let (rows, _) = join((&a, left), (&b, right), Some("new"), false)?;
            let expected = if i <= j { left } else { right };
            for (id, old) in [("left", left), ("right", right)] {
                assert_eq!(
                    rows.iter().find(|r| r.0 == id).map_or(old, |r| r.1),
                    expected
                );
            }
            assert!(rows.contains(&("new", expected)));
        }
    }
    Ok(())
}

#[test]
fn next_cut_spends_all_used_groups_and_gives_validation_the_odd_one() -> Result<()> {
    let dir = TestDir::new("manifest-next");
    let mut db = fixture(&dir)?;
    let mut groups = sample(5);
    db.write_manifest(1, Change::First(&groups))?;
    let mut held = vec![];
    // No match information enters the manifest. All shadow groups are spent.
    for i in (0..7).rev() {
        let side = if i < 5 { Held } else { Shadow };
        let id = pool_id(&db, &format!("pool-{i}"), side);
        let g = group(&[&id], i + 6);
        observe(&mut db, &g, &id)?;
        assert_eq!(row(&db, 1, &id).assignment, side);
        groups.push(g);
        if side == Held {
            held.push(id);
        }
    }
    let next = || Change::Next { groups: &groups };
    freeze(&mut db, "tile-4")?;
    db.write_manifest(2, next())?;
    for g in &groups {
        let id = &g.sessions[0].id;
        let old = row(&db, 1, id).assignment;
        let new = row(&db, 2, id).assignment;
        if old != Held {
            assert_eq!(new, Train);
        } else if held[..2].contains(id) {
            assert_eq!(new, Test);
        } else {
            assert_eq!(new, Validation);
        }
    }
    assert!(db.write_manifest(2, next()).is_err());
    assert!(db
        .write_manifest(
            1,
            Change::Deal {
                group: &groups[0],
                first_seen: "tile-0",
            }
        )
        .is_err());
    Ok(())
}

#[test]
fn unknown_and_suppressed_are_never_a_side_or_a_fresh_deal() -> Result<()> {
    let dir = TestDir::new("manifest-wire");
    let mut db = fixture(&dir)?;
    assert!(db.manifest_row(1, "tile-0")?.is_none());
    let groups = sample(1);
    db.write_manifest(1, Change::First(&groups))?;
    db.conn.execute(
        "UPDATE graph_record SET body=replace(body,'test','future')",
        [],
    )?;
    assert_eq!(
        load(&db.conn, 1, None)?
            .values()
            .next()
            .unwrap()
            .row
            .assignment,
        Unknown
    );
    assert_eq!(row(&db, 1, "tile-0").assignment, Unknown);
    assert!(observe(&mut db, &groups[0], "tile-0").is_err());
    db.suppress(&[source("tile-0")])?;
    assert!(db.manifest_row(1, "tile-0")?.is_none());
    db.forget_session("tile-0")?;
    assert!(db.manifest_row(1, "tile-0")?.is_none());
    Ok(())
}

#[test]
fn a_join_is_written_whole_or_not_at_all() -> Result<()> {
    let dir = TestDir::new("manifest-atomic");
    let mut db = fixture(&dir)?;
    let groups = sample(5);
    db.forget_session("tile-5")?;
    db.write_manifest(1, Change::First(&groups))?;
    let old = row(&db, 1, "tile-4");
    // The bridge is written last and this one cannot be a source: the
    // rows rewritten before it must not survive the refusal.
    let join = |bridge| Change::Join {
        left: &groups[0],
        right: &groups[4],
        bridge: Some(bridge),
    };
    assert!(db.write_manifest(1, join("not a session id")).is_err());
    assert_eq!(row(&db, 1, "tile-4"), old);
    // A forgotten bridge is left out like any forgotten member, and the
    // two groups it tied are still one.
    db.write_manifest(1, join("tile-5"))?;
    assert_eq!(row(&db, 1, "tile-4"), row(&db, 1, "tile-0"));
    assert!(db.manifest_row(1, "tile-5")?.is_none());
    Ok(())
}

fn census_fixture(dir: &TestDir) -> Result<Paths> {
    let paths = Paths {
        sessions: dir.join("sessions"),
        surfaces: dir.join("shapes"),
        questions: dir.join("questions"),
        outbox: dir.join("outbox"),
        appraisals: dir.join("appraisals"),
        task_markers: dir.join("tasks"),
        trigger_markers: dir.join("triggers"),
        trigger_ledger: dir.join("runs.jsonl"),
        closures: dir.join("closures.jsonl"),
        experiment_home: false,
    };
    fs::create_dir(&paths.sessions)?;
    for i in 0..9 {
        let id = format!("gem-{i}");
        let mut opening = Message::user(if i < 4 {
            "group-ore".to_owned()
        } else {
            format!("ore-{i}")
        });
        if i == 8 {
            opening
                .content
                .push(Block::text(crate::tool::concepts::DELIVERY_STEM));
        }
        let mut events = vec![
            Event::Meta(SessionMeta {
                id: id.clone(),
                created_at: at(i),
                provider: "synthetic".into(),
                model: "sample".into(),
                workspace: "/synthetic".into(),
                title: None,
                kind: Some(SessionKind::Run),
            }),
            Event::Message(opening),
        ];
        if i < 4 {
            for call in ["pending", "fail", "retry"] {
                if call == "pending" && i != 1 || call == "retry" && i == 0 {
                    continue;
                }
                events.push(Event::Message(Message::assistant(vec![Block::ToolUse {
                    id: call.into(),
                    name: "quartz__sift".into(),
                    input: serde_json::json!({}),
                }])));
                if call != "pending" {
                    events.push(Event::Message(Message::tool_results(vec![
                        Block::ToolResult {
                            tool_use_id: call.into(),
                            content: "ore".into(),
                            is_error: call == "fail",
                        },
                    ])));
                }
            }
        }
        events.push(Event::Taint(Taint {
            private: false,
            untrusted: i == 2,
        }));
        events.push(Event::Outcome(RunStats {
            ended_at: Some(at(15)),
            ..Default::default()
        }));
        let mut text = String::new();
        for event in events {
            text.push_str(&serde_json::to_string(&event)?);
            text.push('\n');
        }
        fs::write(paths.sessions.join(format!("{id}.jsonl")), text)?;
    }
    Ok(paths)
}

#[test]
fn census_sides_agree_and_only_the_first_settled_point_counts_regardless_of_taint() -> Result<()> {
    let dir = TestDir::new("manifest-census");
    let paths = census_fixture(&dir)?;
    let report = census::count(&paths, at(72));
    let before = serde_json::to_vec(&report)?;
    let groups = origin_groups(&paths, at(72))?;
    assert_eq!(groups.len(), 5);
    assert_eq!(
        members(&groups[0]).collect::<Vec<_>>(),
        ["gem-0", "gem-1", "gem-2", "gem-3"]
    );
    assert_eq!(groups[0].point, Some(2));
    assert!(groups[1..].iter().all(|g| g.point.is_none()));
    assert_eq!(groups.iter().map(|g| g.sessions.len()).sum::<usize>(), 8);
    let mut db = fixture(&dir)?;
    db.write_manifest(1, Change::First(&groups))?;
    assert!(db.manifest_row(1, "gem-8")?.is_none());
    let ind = report.measures.unwrap().independence_upper_bound.unwrap();
    let rows: Rows = groups
        .iter()
        .map(|g| {
            let id = members(g).next().unwrap();
            (id, row(&db, 1, id))
        })
        .collect();
    assert_eq!(
        sides(&rows),
        [ind.train.groups, ind.validation.groups, ind.test.groups]
    );
    assert_eq!(before, serde_json::to_vec(&census::count(&paths, at(72)))?);
    Ok(())
}

#[test]
fn unreadable_grouping_inputs_never_give_partial_origins() -> Result<()> {
    let dir = TestDir::new("manifest-stores");
    let paths = census_fixture(&dir)?;
    for root in [
        &paths.questions,
        &paths.trigger_markers,
        &paths.task_markers,
    ] {
        fs::create_dir(root)?;
    }
    let question = paths.questions.join("open.json");
    fs::write(
        &question,
        r#"{"id":"open","question":"which","session_id":"gem-7","status":"open","asked_at":"then"}"#,
    )?;
    let trigger = paths.trigger_markers.join("work.running");
    let task = paths.task_markers.join("work.running");
    for path in [&trigger, &task] {
        fs::write(
            path,
            serde_json::json!({"pid": 0, "started_at": at(0)}).to_string(),
        )?;
    }
    let mut carry = crate::trigger::RunRecord::started("slate", None, false);
    carry.session_id = Some("gem-5".into());
    carry.carried_from = Some("gem-4".into());
    fs::write(&paths.trigger_ledger, serde_json::to_vec(&carry)?)?;
    let groups = || -> Result<Vec<_>> {
        Ok(origin_groups(&paths, at(72))?
            .into_iter()
            .map(|g| {
                let sessions: Vec<_> = g.sessions.into_iter().map(|s| (s.id, s.created)).collect();
                (sessions, g.point)
            })
            .collect())
    };
    let expected = groups()?;
    assert_eq!(expected.len(), 3);
    // These stores are outside the grouping walk. Each temporary file
    // blocks a previously absent path without touching a grouping input.
    for path in [
        &paths.outbox,
        &paths.surfaces,
        &paths.appraisals,
        &paths.closures,
    ] {
        fs::write(path, "broken")?;
        assert_eq!(groups()?, expected);
        fs::remove_file(path)?;
    }
    for path in [&question, &trigger, &task, &paths.trigger_ledger] {
        let original = fs::read(path)?;
        fs::write(path, "broken")?;
        assert!(origin_groups(&paths, at(72)).is_err());
        fs::write(path, &original)?;
        assert_eq!(groups()?, expected);
    }
    fs::write(paths.sessions.join("bad.jsonl"), "broken")?;
    assert!(origin_groups(&paths, at(72)).is_err());
    fs::remove_file(paths.sessions.join("bad.jsonl"))?;
    assert_eq!(groups()?, expected);
    // A header that parses over a body with one unreadable line: the keys
    // that tie the session to others are in the body. The walk used to
    // drop it and return the rest, with one origin split in two.
    let any = paths.sessions.join("gem-2.jsonl");
    let whole = fs::read_to_string(&any)?;
    fs::write(&any, format!("{whole}not a record\n"))?;
    assert!(origin_groups(&paths, at(72)).is_err());
    // The census itself still counts it as an exclusion and reports.
    assert!(census::count(&paths, at(72)).measures.is_some());
    fs::write(&any, whole)?;
    assert_eq!(groups()?, expected);
    Ok(())
}

#[test]
fn tie_order_uses_the_salted_source_of_the_earliest_session() -> Result<()> {
    let dir = TestDir::new("manifest-tie");
    let mut db = fixture(&dir)?;
    let mut groups: Vec<_> = (0..12)
        .map(|i| group(&[&format!("seed-{i}"), &format!("late-{i}")], 0))
        .collect();
    // Two builds of this store agree. Two different stores need not.
    let mut expected: Vec<_> = groups.iter().map(|g| g.sessions[0].id.clone()).collect();
    expected.sort_by_key(|id| sql::source_digest(&db.instance, &source(id)).unwrap());
    let snapshot = Snapshot {
        instance: &db.instance,
        index: Index::new(),
        forgotten: BTreeSet::new(),
    };
    for _ in 0..2 {
        let rows = snapshot.plan_cut(1, &groups, false)?;
        for (i, id) in expected.iter().enumerate() {
            assert_eq!(rows[2 * i].0, id);
            assert_eq!(rows[2 * i].1.ordinal, i);
            assert_eq!(rows[2 * i].1, rows[2 * i + 1].1);
        }
        groups.reverse();
    }
    db.write_manifest(1, Change::First(&groups))?;
    for (i, id) in expected.iter().enumerate() {
        assert_eq!(row(&db, 1, id).ordinal, i);
    }
    Ok(())
}

#[test]
fn rewrite_erases_dependent_revisions_and_preserves_unrelated_ones() -> Result<()> {
    let dir = TestDir::new("manifest-closure");
    let mut db = fixture(&dir)?;
    let groups = sample(5);
    db.write_manifest(1, Change::First(&groups))?;
    let stored = load(&db.conn, 1, None)?;
    let mut prior = stored[&digest(&db.instance, "tile-4")?].id.clone();
    let body = serde_json::to_string(&Body::Artifact {
        kind: Artifact::Index,
        data: "fixture".into(),
    })?;
    for id in ["first", "second"] {
        db.conn.execute(
            "INSERT INTO graph_record SELECT ?1,source,NULL,evidence,?2,1 FROM graph_record WHERE id=?3",
            [id, &body, &prior],
        )?;
        db.conn
            .execute("INSERT INTO graph_input VALUES(?1,?2)", [id, &prior])?;
        prior = id.to_owned();
    }
    db.write_manifest(
        1,
        Change::Join {
            left: &groups[4],
            right: &groups[0],
            bridge: None,
        },
    )?;
    sql::check_identity(&db.conn)?;
    // The counter each record keeps of its inputs must still agree with
    // the links: a closure delete that left a survivor citing an erased
    // record would fail here.
    crate::memory::concept_graph::validate_schema(&db.conn)?;
    let total: i64 = db
        .conn
        .query_row("SELECT count(*) FROM graph_record", [], |r| r.get(0))?;
    assert_eq!(total, 5);
    assert_eq!(row(&db, 1, "tile-4"), row(&db, 1, "tile-0"));
    Ok(())
}

// The census keeps listing a forgotten session, since its transcript is the
// session store's to remove. Every plan that demanded a row for each listed
// member refused from then on: one forget ended every later cut and join
// of that group.
#[test]
fn a_forgotten_member_is_left_out_and_blocks_nothing() -> Result<()> {
    let dir = TestDir::new("manifest-forgotten-member");
    let mut db = fixture(&dir)?;
    db.forget_session("gone-before")?;
    let mut groups = sample(4);
    groups.push(group(&["pair-gone", "pair-kept"], 9));
    groups.push(group(&["gone-before"], 10));
    db.write_manifest(1, Change::First(&groups))?;
    // A group with nothing left takes no ordinal: five groups were cut.
    assert!(db.manifest_row(1, "gone-before")?.is_none());
    assert_eq!(load(&db.conn, 1, None)?.len(), 6);
    let side = row(&db, 1, "pair-kept");
    assert_eq!(side.assignment, Test);

    db.forget_session("pair-gone")?;
    assert_eq!(row(&db, 1, "pair-kept"), side);
    // A later sibling still copies the survivor's side.
    let mut grown = group(&["pair-gone", "pair-kept", "pair-late"], 9);
    observe(&mut db, &grown, "pair-late")?;
    assert_eq!(row(&db, 1, "pair-late"), side);
    grown.point = Some(0);
    // A join over the group works, writes nothing back for the forgotten
    // member, and does not report a forgotten session as a dropped point.
    let candidate = predict_one(&mut db, "pair-kept")?;
    let impact = db.write_manifest(
        1,
        Change::Join {
            left: &grown,
            right: &groups[0],
            bridge: None,
        },
    )?;
    assert!(matches!(impact, Impact::Dropped(points) if points.is_empty()));
    assert_eq!(row(&db, 1, "pair-kept"), row(&db, 1, "tile-0"));
    assert!(db.manifest_row(1, "pair-gone")?.is_none());
    // The join erased the last prediction. Reading that outcome voids the test.
    read_one(&mut db, candidate, "pair-kept")?;
    // The next cut runs with the forgotten members still listed.
    let mut next = sample(4);
    next[0] = group(&["tile-0", "pair-gone", "pair-kept", "pair-late"], 0);
    next.push(group(&["gone-before"], 10));
    db.write_manifest(2, Change::Next { groups: &next })?;
    assert_eq!(row(&db, 2, "pair-kept").assignment, Train);
    assert!(db.manifest_row(2, "pair-gone")?.is_none());
    assert!(db.manifest_row(2, "gone-before")?.is_none());
    Ok(())
}

// Two test groups of a scored generation that turn out to be one origin
// were counted as two points. The join used to return no impact at all.
#[test]
fn a_scored_join_of_two_test_groups_is_reported() -> Result<()> {
    let mut a = group(&["north"], 0);
    let mut b = group(&["south"], 1);
    a.point = Some(0);
    b.point = Some(0);
    let test = |ordinal| Row {
        assignment: Test,
        generation: 1,
        ordinal,
    };
    let (rows, impact) = join((&a, test(3)), (&b, test(7)), Some("span"), true)?;
    // Scored test rows stay as they were; the bridge takes the winner.
    assert_eq!(rows, [("span", test(3))]);
    assert!(matches!(
        impact,
        Impact::JoinedAfterScoring { points } if points == ["south"]
    ));
    // Before scoring the two merge, and nothing was counted yet.
    let (rows, impact) = join((&a, test(3)), (&b, test(7)), None, false)?;
    assert_eq!(rows, [("south", test(3))]);
    assert!(matches!(impact, Impact::None));
    Ok(())
}

// `Artifact::Manifest` is a shared kind. A record of it from another
// producer is not a row, and must not stop a cut with "invalid data".
#[test]
fn another_producers_manifest_record_is_not_a_row() -> Result<()> {
    let dir = TestDir::new("manifest-owner");
    let mut db = fixture(&dir)?;
    let groups = sample(5);
    db.write_manifest(1, Change::First(&groups))?;
    let body = serde_json::to_string(&Body::Artifact {
        kind: Artifact::Manifest,
        data: "not a row".into(),
    })?;
    db.conn.execute(
        "INSERT INTO graph_record
         SELECT 'foreign',source,NULL,json_set(evidence,'$.locator','elsewhere'),?1,0
         FROM graph_record LIMIT 1",
        [&body],
    )?;
    assert_eq!(load(&db.conn, 1, None)?.len(), 5);
    observe(&mut db, &group(&["tile-9"], 20), "tile-9")?;
    Ok(())
}

// A scored join leaves the frozen test rows beside the group's own, so the
// group holds two ordinals. The deal and the next join used to demand one
// row across the group: the origin's next session was refused, and with
// no row for it the next cut was refused too.
#[test]
fn an_origin_survives_a_scored_join_and_keeps_taking_sessions() -> Result<()> {
    let dir = TestDir::new("manifest-after-scored-join");
    let mut db = fixture(&dir)?;
    let groups = sample(10);
    db.write_manifest(1, Change::First(&groups))?;
    let (train, validation, test) = (
        row(&db, 1, "tile-0"),
        row(&db, 1, "tile-6"),
        row(&db, 1, "tile-9"),
    );
    assert_eq!(
        [train.assignment, validation.assignment, test.assignment],
        [Train, Validation, Test]
    );
    let join = |left, right| Change::Join {
        left,
        right,
        bridge: None,
    };
    let merged = group(&["tile-6", "tile-9", "tile-late"], 6);
    assert!(observe(&mut db, &merged, "tile-late").is_err());
    freeze(&mut db, "tile-9")?;
    db.write_manifest(1, join(&groups[9], &groups[6]))?;
    assert_eq!(row(&db, 1, "tile-9"), test);

    observe(&mut db, &merged, "tile-late")?;
    assert_eq!(row(&db, 1, "tile-late"), validation);

    // A second scored join moves the group to train and leaves the frozen
    // test row frozen again.
    db.write_manifest(1, join(&merged, &groups[0]))?;
    assert_eq!(row(&db, 1, "tile-late"), train);
    assert_eq!(row(&db, 1, "tile-6"), train);
    assert_eq!(row(&db, 1, "tile-9"), test);

    let mut next: Vec<_> = (1..9)
        .filter(|i| *i != 6)
        .map(|i| group(&[&format!("tile-{i}")], i))
        .collect();
    next.push(group(&["tile-0", "tile-6", "tile-9", "tile-late"], 0));
    db.write_manifest(2, Change::Next { groups: &next })?;
    for id in ["tile-0", "tile-6", "tile-9", "tile-late"] {
        assert_eq!(row(&db, 2, id).assignment, Train);
    }
    Ok(())
}

// A session resumed after the cut holds two runs: the census stops listing
// it, nobody forgot it, and its row stays. Every later cut and join of its
// group demanded a listed session for each row and refused for good.
#[test]
fn a_session_that_left_the_population_blocks_nothing() -> Result<()> {
    let dir = TestDir::new("manifest-left-population");
    let mut db = fixture(&dir)?;
    let mut groups = sample(4);
    groups.push(group(&["resumed-slate", "steady-slate"], 9));
    db.write_manifest(1, Change::First(&groups))?;
    let test = row(&db, 1, "steady-slate");
    assert_eq!(test.assignment, Test);
    // The census now hands the group over without the resumed session.
    let shrunk = group(&["steady-slate"], 10);

    let candidate = predict_one(&mut db, "steady-slate")?;
    // A join moves the listed member and leaves no row of the group on the
    // side it left: the unlisted session's row cannot be rewritten, so it
    // is erased, and the session is on no side.
    db.write_manifest(
        1,
        Change::Join {
            left: &shrunk,
            right: &groups[0],
            bridge: None,
        },
    )?;
    assert_eq!(row(&db, 1, "steady-slate"), row(&db, 1, "tile-0"));
    assert!(db.manifest_row(1, "resumed-slate")?.is_none());
    crate::memory::concept_graph::validate_schema(&db.conn)?;

    read_one(&mut db, candidate, "steady-slate")?;
    // The next cut runs without it too.
    let mut next = sample(4);
    next[0] = group(&["tile-0", "steady-slate"], 0);
    db.write_manifest(2, Change::Next { groups: &next })?;
    assert_eq!(row(&db, 2, "steady-slate").assignment, Train);
    assert!(db.manifest_row(2, "resumed-slate")?.is_none());
    Ok(())
}

// After scoring, the unlisted session's test row is history like any other
// scored test row: the join leaves it and still goes through.
#[test]
fn a_scored_join_keeps_an_unlisted_test_row() -> Result<()> {
    let dir = TestDir::new("manifest-left-scored");
    let mut db = fixture(&dir)?;
    let mut groups = sample(4);
    groups.push(group(&["resumed-flint", "steady-flint"], 9));
    db.write_manifest(1, Change::First(&groups))?;
    let test = row(&db, 1, "resumed-flint");
    freeze(&mut db, "resumed-flint")?;
    db.write_manifest(
        1,
        Change::Join {
            left: &group(&["steady-flint"], 10),
            right: &groups[0],
            bridge: None,
        },
    )?;
    assert_eq!(row(&db, 1, "resumed-flint"), test);
    assert_eq!(row(&db, 1, "steady-flint"), test);
    // The scored point is absent from the census. The surviving
    // sibling reveals the join, but forgetting it cannot erase the note.
    db.forget_session("steady-flint")?;
    let notes: i64 = db.conn.query_row(
        "SELECT count(*) FROM graph_record WHERE json_extract(body,'$.artifact.kind')='score_note'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(notes, 1);
    Ok(())
}
