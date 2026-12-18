use super::*;

fn append(rs: &mut Vec<Record>, next: Vec<Record>) {
    rs.extend(next.into_iter().skip(1));
}

fn report(f: &Fixture) -> Value {
    serde_json::to_value(f.report()).unwrap()["version3"].clone()
}

#[test]
fn web_runs_have_separate_batches_and_gate_counts() {
    let f = Fixture::new();
    let mut rs = retry("web", true);
    meta(&mut rs).kind = Some(SessionKind::Web);
    let Record::Message(first) = &mut rs[1] else {
        panic!()
    };
    first.harness = true;
    stats(&mut rs).blocked_sends = 1;
    append(&mut rs, retry("more", false));
    f.save(&rs);
    let v = report(&f);
    let m = &v["measures"];
    assert_eq!(m["runs_read"], 2);
    assert_eq!(m["runs_per_session"]["2"], 1);
    assert_eq!(m["points_per_run"]["1"], 2);
    assert_eq!(m["all_points"]["points"], 2);
    assert_eq!(m["all_points"]["base_rate"], 0.5);
    assert_eq!(m["points_in_runs_with_refusals"], 1);
    assert_eq!(m["units"]["points_per_unit"]["2"], 1);
    assert_eq!(m["units"]["drawn"]["points"], 1);
}

#[test]
fn wake_without_owner_and_double_opening_precede_rewrites() {
    let f = Fixture::new();
    let mut wake = session("wake");
    let mut note = Message::user("continue");
    note.harness = true;
    wake.push(Record::Message(note));
    wake.push(wake[3].clone());
    f.save(&wake);
    let mut double = session("double");
    double.insert(2, Record::Message(Message::user("again")));
    double.push(Record::Rewrite { messages: vec![] });
    f.save(&double);
    let mut clear = session("clear");
    clear.push(Record::GoalContextClear);
    f.save(&clear);
    let mut reversed = session("reversed");
    let outcome = reversed.pop().unwrap();
    reversed.insert(1, outcome);
    f.save(&reversed);
    let v = report(&f);
    let m = &v["measures"];
    assert_eq!(m["excluded"]["outcome_without_opening"], 2);
    assert_eq!(m["excluded"]["opening_without_outcome"], 1);
    assert_eq!(m["excluded"]["rewritten"], 1);
    assert_eq!(m["lost_from_version1"], 1);
    assert_eq!(m["eligible"], 0);
}

#[test]
fn error_and_unfinished_tail_cost_only_their_own_runs() {
    let f = Fixture::new();
    let mut rs = retry("first", true);
    append(&mut rs, retry("error", false));
    rs.pop();
    rs.push(Record::RunError {
        class: crate::session::RunErrorClass::Other,
        rolled_back: false,
        ended_at: None,
    });
    append(&mut rs, retry("last", true));
    append(&mut rs, retry("unfinished", false));
    rs.truncate(rs.len() - 2);
    f.save(&rs);
    let v = report(&f);
    let m = &v["measures"];
    assert_eq!(m["eligible"], 1);
    assert_eq!(m["sessions_with_drops"], 1);
    assert_eq!(m["dropped"]["run_error"], 1);
    assert_eq!(m["dropped"]["unfinished"], 1);
    assert_eq!(m["runs_read"], 2);
    assert_eq!(m["all_points"]["points"], 2);
    assert_eq!(m["all_points"]["base_rate"], 1.0);
}

#[test]
fn settled_pairs_need_a_finished_next_call_and_a_whole_prefix() {
    let f = Fixture::new();
    let mut rs = session("pairs");
    let good = ("a", "x", json!({}), Some(("ok", false)));
    batch(&mut rs, std::slice::from_ref(&good));
    batch(
        &mut rs,
        &[
            good.clone(),
            ("b", "y", json!({}), Some(("Blocked by policy", true))),
            ("c", "z", json!({}), Some((crate::agent::STAGED_STEM, true))),
        ],
    );
    batch(
        &mut rs,
        &[good.clone(), ("d", "w", json!({}), Some(("bad", true)))],
    );
    batch(
        &mut rs,
        &[("e", "v", json!({}), Some(("Denied by the user", true)))],
    );
    batch(&mut rs, std::slice::from_ref(&good));
    batch(&mut rs, &[good.clone(), ("f", "u", json!({}), None)]);
    // After a batch with a missing result the prefix has a hole, so
    // the two settled batches that follow make no point between them.
    batch(&mut rs, std::slice::from_ref(&good));
    batch(&mut rs, &[good]);
    f.save(&rs);
    let v = report(&f);
    let p = &v["measures"]["all_points"];
    assert_eq!(p["points"], 3);
    assert_eq!(p["y1"], 2);
    assert_eq!(p["y0"], 1);
}

#[test]
fn recorded_gate_is_local_to_one_call() {
    let f = Fixture::new();
    let mut rs = retry("gates", false);
    rs.insert(
        rs.len() - 2,
        serde_json::from_value(json!({
            "record":"call","session_id":"gates","version":1,"run_id":"one",
            "batch":1,"ordinal":0,"tool_use_id":"again","name":"moss__plant",
            "harness":false,"effect":"read","disposition":"blocked",
            "blocked_by":"interlock","is_error":true,"not_dispatched":false,
            "input_sha256":"unused","input_bytes":2,"completion_order":0
        }))
        .unwrap(),
    );
    batch(
        &mut rs,
        &[("again", "moss__plant", json!({}), Some(("bad", true)))],
    );
    append(&mut rs, retry("another", false));
    f.save(&rs);
    let v = report(&f);
    let p = &v["measures"]["all_points"];
    assert_eq!(p["points"], 2);
    assert_eq!(p["y0"], 2);
}

#[test]
fn coverage_and_park_are_per_run_until_the_last_park() {
    let f = Fixture::new();
    let mut rs = retry("mixed", true);
    let mut park = retry("park", false);
    stats(&mut park).stop_cause = Some(StopCause::Parked);
    append(&mut rs, park.clone());
    let mut uncovered = retry("uncovered", false);
    uncovered.remove(uncovered.len() - 2);
    append(&mut rs, uncovered.clone());
    f.save(&rs);
    f.save(&uncovered);
    append(&mut rs, park);
    meta(&mut rs).id = "last-park".into();
    f.save(&rs);
    let v = report(&f);
    let m = &v["measures"];
    assert_eq!(m["eligible"], 1);
    assert_eq!(m["dropped"]["parked"], 1);
    assert_eq!(m["dropped"]["uncovered"], 1);
    assert_eq!(m["excluded"]["parked"], 1);
    assert_eq!(m["excluded"]["uncovered"], 1);
    assert_eq!(m["all_points"]["points"], 1);
    assert_eq!(m["all_points"]["y1"], 1);
}

#[test]
fn old_outcomes_must_be_quiet_by_file_time() {
    let f = Fixture::new();
    for (id, seconds) in [("old", 0), ("fresh", 1)] {
        let mut rs = retry(id, true);
        stats(&mut rs).ended_at = None;
        let file = fs::File::options().write(true).open(f.save(&rs)).unwrap();
        file.set_modified((now() - Duration::hours(24) + Duration::seconds(seconds)).into())
            .unwrap();
    }
    let r = f.report();
    assert_eq!(r.measures.unwrap().excluded.untimed, 2);
    let m = r.version3.measures.unwrap();
    assert_eq!(m.eligible, 1);
    assert_eq!(m.admitted_by_mtime, 1);
    assert_eq!(m.recovered_from_v1_untimed, 1);
    assert_eq!(m.excluded.quiet_period, 1);
}

#[test]
fn firings_keep_the_family_and_only_carries_join_them() {
    use crate::goal::GoalRef;
    let f = Fixture::new();
    for id in ["early", "late"] {
        let mut rs = retry(id, true);
        meta(&mut rs).kind = Some(SessionKind::Trigger);
        rs[1] = Record::Message(Message::user("gather dew"));
        rs.push(Record::GoalAnchor {
            goal: Some(GoalRef::Trigger("dew-ZZ9".into())),
        });
        f.save(&rs);
    }
    let r = f.report();
    assert!(!r.to_string().contains("ZZ9"));
    assert_eq!(
        r.measures
            .unwrap()
            .independence_upper_bound
            .unwrap()
            .origin_groups
            .total,
        1
    );
    let units = r.version3.measures.unwrap().units.unwrap();
    assert_eq!(
        (units.total, units.triggers, units.largest_trigger_units),
        (2, 1, Some(2))
    );
    let mut carry = crate::trigger::RunRecord::started("dew-ZZ9", None, false);
    carry.session_id = Some("late".into());
    carry.carried_from = Some("early".into());
    lines(&f.paths.trigger_ledger, &[carry]);
    let units = f.report().version3.measures.unwrap().units.unwrap();
    assert_eq!(
        (units.total, units.triggers, units.largest_trigger_units),
        (1, 1, Some(1))
    );
}

// Encode each position as three bits. Read back the drawn position one
// bit per census and then invert every result and decode it again.
#[test]
fn flipping_every_result_preserves_the_drawn_position() {
    let f = Fixture::new();
    let mut decoded = [0; 2];
    for (flip, position) in decoded.iter_mut().enumerate() {
        for bit in 0..3 {
            let mut rs = session("positions");
            for i in 0..=8 {
                let error = ((i + 7) >> bit) & 1 == flip;
                batch(&mut rs, &[("a", "x", json!({}), Some(("result", error)))]);
            }
            f.save(&rs);
            let units = f.report().version3.measures.unwrap().units.unwrap();
            assert_eq!(units.drawn.points, 1);
            assert_eq!(units.drawn.y1, units.test.drawn.y1);
            *position |= (units.drawn.y1 ^ flip) << bit;
        }
    }
    let seed = crate::sample::SeedStream::new(42).next();
    let expected = crate::sample::with_replacement(8, seed, 1).next().unwrap();
    assert_ne!(expected, 0);
    assert_eq!(decoded, [expected; 2]);
}

#[test]
fn floors_count_units_including_untrusted_and_ignore_deliveries() {
    let f = Fixture::new();
    for i in 0..150 {
        let mut rs = retry(&format!("unit-{i}"), i < 145);
        meta(&mut rs).created_at += Duration::minutes(i);
        let n = rs.len();
        rs[n - 2] = Record::Taint(Taint {
            untrusted: true,
            private: false,
        });
        f.save(&rs);
    }
    let mut carried = retry("delivered", false);
    carried[1] = Record::Message(Message::user(crate::mailbox::DELIVERY_STEM));
    f.save(&carried);
    let r = f.report();
    assert_eq!(r.reading, Reading::ThinRecordMoreFirst);
    assert_eq!(r.version3.reading, Reading::EnoughToBuildTheMiner);
    assert!(r.to_string().contains("Source grouping is not implemented"));
    let u = r.version3.measures.unwrap().units.unwrap();
    assert_eq!(
        (
            u.train.units_with_point,
            u.validation.units,
            u.test.units_with_point
        ),
        (90, 30, 30)
    );
    assert_eq!((u.test.drawn.y0, u.test.drawn.y1), (5, 25));
    assert!(u.test.floor_groups.is_none());
    let mut changed = retry("unit-149", true);
    meta(&mut changed).created_at += Duration::minutes(149);
    stats(&mut changed).ended_at = Some(now() - Duration::days(2));
    f.save(&changed);
    let v = f.report().version3;
    assert_eq!(v.reading, Reading::ThinRecordMoreFirst);
    assert_eq!(v.new_units_with_point_per_month, Some(149. / 3.));
    fs::write(f.paths.sessions.join("torn.jsonl"), "bad").unwrap();
    fs::remove_file(&f.paths.closures).unwrap();
    fs::create_dir(&f.paths.closures).unwrap();
    let v = f.report().version3;
    assert_eq!(v.reading, Reading::Inconclusive);
    assert!(v.new_units_with_point_per_month.is_none());
}

#[test]
fn session_funnel_partitions_and_no_partial_count_survives_store_failure() {
    let f = Fixture::new();
    let mut rs = session("unknown");
    meta(&mut rs).kind = None;
    f.save(&rs[..3]);
    f.save(&session("empty")[..2]);
    let torn = f.save(&session("torn"));
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(torn)
        .unwrap()
        .write_all(b"bad")
        .unwrap();
    let mut owed = session("owed");
    owed.push(Record::PendingNote {
        note: "wait".into(),
    });
    f.save(&owed);
    let mut live = session("live");
    stats(&mut live).ended_at = Some(now());
    f.save(&live);
    crate::runmarker::RunMarkers::new(&f.paths.task_markers)
        .mark_running_for("work", None, Some("live"))
        .unwrap();
    f.save(&session("ok"));
    let r = f.report();
    let v = serde_json::to_value(&r.version3).unwrap();
    let m = &v["measures"];
    let e = &m["excluded"];
    for reason in ["kind_unknown", "no_outcome", "torn", "owed", "live"] {
        assert_eq!(e[reason], 1, "{reason}");
    }
    let excluded: u64 = e
        .as_object()
        .unwrap()
        .values()
        .map(|n| n.as_u64().unwrap())
        .sum();
    assert_eq!(
        excluded + m["eligible"].as_u64().unwrap(),
        r.population.unwrap().admitted as u64
    );
    assert_eq!(r.version3.reading, Reading::Inconclusive);
    assert!(m["all_points"]["base_rate"].is_null());
    assert_eq!(m["units"]["points_per_unit"]["0"], 1);
    fs::write(f.paths.questions.join("bad.json"), "bad").unwrap();
    let v = f.report().version3;
    assert!(v.measures.is_none());
    assert_eq!(v.reading, Reading::Inconclusive);
}

#[test]
fn a_delivery_connects_origins_without_supplying_points() {
    use crate::goal::GoalRef;
    let f = Fixture::new();
    let mut a = retry("a", false);
    a.push(Record::GoalAnchor {
        goal: Some(GoalRef::Task("task".into())),
    });
    f.save(&a);
    let b = retry("b", false);
    f.save(&b);
    let mut bridge = retry("bridge", true);
    bridge[1] = b[1].clone();
    bridge.push(a.last().unwrap().clone());
    let Record::Message(m) = &mut bridge[3] else {
        panic!()
    };
    m.content
        .push(Block::text(crate::tool::concepts::DELIVERY_STEM));
    f.save(&bridge);
    let m = f.report().version3.measures.unwrap();
    assert_eq!(m.received_delivery, 1);
    assert_eq!(m.all_points.points, 3);
    let u = m.units.unwrap();
    assert_eq!((u.total, u.drawn.points, u.drawn.y1), (1, 1, 0));
    assert_eq!(u.points_per_unit[&2], 1);
}

#[test]
fn frozen_report_bytes() {
    let f = Fixture::new();
    f.save(&retry("rain", true));
    f.save(&retry("dry", false));
    f.save(&session("quiet"));
    let mut multi = session("pair");
    multi.extend(session("more").into_iter().skip(1));
    f.save(&multi);
    let json = serde_json::to_string(&f.report()).unwrap();
    // Keep the original field order and spelling, including numerical rates.
    let (prefix, _) = json.split_once(",\"version3\":").unwrap();
    let original = format!("{prefix}}}");
    assert_eq!(
        crate::document::sha256_hex(original.as_bytes()),
        "db928cf180c3521b68e871331ae991de5b12b3a2cf36d6385babcfeb2ae8302d"
    );
}
