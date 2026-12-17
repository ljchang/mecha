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
use std::fs;

fn at(hour: i64) -> DateTime<Utc> {
    "2026-01-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap() + Duration::hours(hour)
}

fn group(ids: &[&str], hour: i64) -> OriginGroup {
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

fn sample(n: usize) -> Vec<OriginGroup> {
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
    };
    for (n, expected) in [
        (0, [0, 0, 0]),
        (1, [0, 0, 1]),
        (4, [2, 1, 1]),
        (5, [3, 1, 1]),
        (10, [6, 2, 2]),
        (11, [6, 2, 3]),
    ] {
        assert_eq!(sides(&snapshot.plan_cut(1, &sample(n))?), expected);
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
    assert!(db
        .write_manifest(
            1,
            Change::Deal {
                group: &groups[0],
                first_seen: "vanishing-quartz"
            }
        )
        .is_err());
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
        let prior = load(&db.conn, 1, None)?;
        let impact = db.write_manifest(
            1,
            Change::Join {
                left: &groups[4],
                right: &groups[0],
                bridge: Some("bridge-ore"),
                scored,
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
            Impact::JoinedAfterScoring { count: 1, points } if scored => {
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
    let next = |scored| Change::Next {
        groups: &groups,
        scored,
    };
    assert!(db.write_manifest(2, next(false)).is_err());
    db.write_manifest(2, next(true))?;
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
    assert!(db.write_manifest(2, next(true)).is_err());
    assert!(db
        .write_manifest(
            1,
            Change::Deal {
                group: &groups[0],
                first_seen: "tile-0"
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
    assert!(db.manifest_row(1, "tile-0")?.is_none());
    assert!(observe(&mut db, &groups[0], "tile-0").is_err());
    db.suppress(&[source("tile-0")])?;
    assert!(db.manifest_row(1, "tile-0")?.is_none());
    db.forget_session("tile-0")?;
    assert!(db.manifest_row(1, "tile-0")?.is_none());
    Ok(())
}

#[test]
fn suppression_rolls_back_the_entire_cut_and_join() -> Result<()> {
    let dir = TestDir::new("manifest-atomic");
    let mut db = fixture(&dir)?;
    let groups = sample(5);
    db.forget_session("tile-5")?;
    assert!(db.write_manifest(1, Change::First(&sample(6))).is_err());
    assert!(load(&db.conn, 1, None)?.is_empty());
    db.write_manifest(1, Change::First(&groups))?;
    let old = row(&db, 1, "tile-4");
    assert!(db
        .write_manifest(
            1,
            Change::Join {
                left: &groups[0],
                right: &groups[4],
                bridge: Some("tile-5"),
                scored: false,
            }
        )
        .is_err());
    assert_eq!(row(&db, 1, "tile-4"), old);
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
    fs::write(&paths.outbox, "unrelated")?;
    assert_eq!(origin_groups(&paths, at(72))?.len(), 5);
    for path in [
        &paths.questions,
        &paths.trigger_markers,
        &paths.task_markers,
        &paths.trigger_ledger,
    ] {
        fs::write(path, "broken")?;
        assert!(origin_groups(&paths, at(72)).is_err());
        fs::remove_file(path)?;
    }
    fs::write(paths.sessions.join("bad.jsonl"), "broken")?;
    assert!(origin_groups(&paths, at(72)).is_err());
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
    };
    for _ in 0..2 {
        let rows = snapshot.plan_cut(1, &groups)?;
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
            scored: false,
        },
    )?;
    sql::check_identity(&db.conn)?;
    let total: i64 = db
        .conn
        .query_row("SELECT count(*) FROM graph_record", [], |r| r.get(0))?;
    assert_eq!(total, 5);
    assert_eq!(row(&db, 1, "tile-4"), row(&db, 1, "tile-0"));
    Ok(())
}
