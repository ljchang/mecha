use super::*;
use crate::agent::StopCause;
use crate::message::{Block, Message, ToolSpec};
use crate::session::{Record, RunConfig, RunStats};
use crate::surface::SurfaceStore;
use chrono::Duration;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

fn now() -> DateTime<Utc> {
    "2026-02-15T12:00:00Z".parse().unwrap()
}

struct Fixture {
    root: PathBuf,
    paths: Paths,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("census-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let dir = |name: &str| {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            path
        };
        let paths = Paths {
            sessions: dir("sessions"),
            surfaces: dir("surfaces"),
            questions: dir("questions"),
            outbox: dir("outbox"),
            appraisals: dir("appraisals"),
            task_markers: dir("tasks"),
            trigger_markers: dir("triggers"),
            trigger_ledger: root.join("runs.jsonl"),
            closures: root.join("closures.jsonl"),
            experiment_home: false,
        };
        for path in [
            &paths.trigger_ledger,
            &paths.closures,
            &paths.appraisals.join("verdicts.jsonl"),
        ] {
            fs::write(path, "").unwrap();
        }
        Self { root, paths }
    }

    fn report(&self) -> Report {
        count(&self.paths, now())
    }

    fn save(&self, records: &[Record]) -> PathBuf {
        let Record::Meta(m) = &records[0] else {
            panic!()
        };
        let path = self.paths.sessions.join(format!("{}.jsonl", m.id));
        lines(&path, records);
        path
    }
}

fn lines(path: &Path, records: &[impl Serialize]) {
    let mut text = String::new();
    for record in records {
        text.push_str(&serde_json::to_string(record).unwrap());
        text.push('\n');
    }
    fs::write(path, text).unwrap();
}

fn session(id: &str) -> Vec<Record> {
    // The first and last two records stay fixed across the call fixtures.
    vec![
        Record::Meta(SessionMeta {
            id: id.into(),
            created_at: now() - Duration::days(40),
            provider: "provider-ZZ9".into(),
            model: "model-ZZ9".into(),
            workspace: "/workspace-ZZ9".into(),
            title: Some("thread-ZZ9".into()),
            kind: Some(SessionKind::Run),
        }),
        Record::Message(Message::user(format!("prompt-ZZ9 {id}"))),
        Record::Taint(Taint::default()),
        Record::Outcome(RunStats {
            ended_at: Some(now() - Duration::days(39)),
            stop_cause: Some(StopCause::Completed),
            ..Default::default()
        }),
    ]
}

fn meta(rs: &mut [Record]) -> &mut SessionMeta {
    let Record::Meta(m) = &mut rs[0] else {
        panic!()
    };
    m
}

fn stats(rs: &mut [Record]) -> &mut RunStats {
    let Record::Outcome(s) = rs.last_mut().unwrap() else {
        panic!()
    };
    s
}

type Call<'a> = (&'a str, &'a str, Value, Option<(&'a str, bool)>);

fn batch(rs: &mut Vec<Record>, calls: &[Call<'_>]) {
    let mut uses = Vec::new();
    let mut results = Vec::new();
    for &(id, name, ref input, result) in calls {
        uses.push(Block::ToolUse {
            id: id.into(),
            name: name.into(),
            input: input.clone(),
        });
        if let Some((text, failed)) = result {
            results.push(Block::ToolResult {
                tool_use_id: id.into(),
                content: text.into(),
                is_error: failed,
            });
        }
    }
    rs.insert(rs.len() - 2, Record::Message(Message::assistant(uses)));
    if !results.is_empty() {
        rs.insert(
            rs.len() - 2,
            Record::Message(Message::tool_results(results)),
        );
    }
}

fn retry(id: &str, success: bool) -> Vec<Record> {
    let mut rs = session(id);
    batch(
        &mut rs,
        &[("first", "moss__plant", json!({}), Some(("dry", true)))],
    );
    batch(
        &mut rs,
        &[("again", "moss__plant", json!({}), Some(("wet", !success)))],
    );
    rs
}

#[test]
fn first_failure_partitions_admission() {
    let f = Fixture::new();
    let path = f.save(&session("large"));
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_len(32 * 1024 * 1024 + 1)
        .unwrap();
    let path = f.save(&session("torn"));
    let text = fs::read_to_string(&path).unwrap();
    fs::write(path, text.trim_end()).unwrap();
    let mut old = session("kind");
    meta(&mut old).kind = None;
    f.save(&old);
    f.save(&session("no")[..3]);
    let mut several = session("two");
    several.insert(2, Record::Message(Message::user("again")));
    f.save(&several);
    let mut rewritten = session("rewrite");
    rewritten.insert(2, Record::Rewrite { messages: vec![] });
    f.save(&rewritten);
    let mut parked = session("park");
    stats(&mut parked).stop_cause = Some(StopCause::Parked);
    f.save(&parked);
    let mut owed = session("note");
    owed.push(Record::PendingNote {
        note: "later".into(),
    });
    f.save(&owed);
    let mut uncovered = session("uncovered");
    uncovered.remove(2);
    f.save(&uncovered);
    let mut untimed = session("untimed");
    stats(&mut untimed).ended_at = None;
    f.save(&untimed);
    let mut live = session("live");
    stats(&mut live).ended_at = Some(now() - Duration::hours(24) + Duration::seconds(1));
    f.save(&live);
    let mut ok = session("ok");
    stats(&mut ok).ended_at = Some(now() - Duration::hours(24));
    f.save(&ok);
    let report = f.report();
    let m = report.measures.unwrap();
    assert_eq!(m.eligible, 1);
    assert_eq!(report.population.unwrap().admitted, 12);
    let exclusions = serde_json::to_value(&m.excluded).unwrap();
    assert_eq!(exclusions.as_object().unwrap().len(), 13);
    // A live writer and a file that grew need a marker and a race; the
    // marker is `markers_questions_and_late_results`'s.
    for (reason, n) in exclusions.as_object().unwrap() {
        let expected = u64::from(!matches!(reason.as_str(), "live" | "grew_while_read"));
        assert_eq!(n.as_u64(), Some(expected), "{reason}");
    }
    assert_eq!(m.excluded.quiet_period, 1);
    // Missing kind precedes missing outcome. A second outcome precedes a clear.
    let mut both = session("both");
    meta(&mut both).kind = None;
    f.save(&both[..3]);
    let mut two = session("repeat");
    two.push(two[3].clone());
    two.push(Record::GoalContextClear);
    f.save(&two);
    let e = f.report().measures.unwrap().excluded;
    assert_eq!(
        (e.kind_unknown, e.no_outcome, e.several_runs, e.rewritten),
        (2, 1, 2, 1)
    );
}

#[test]
fn strict_records_marks_and_population() {
    let mut f = Fixture::new();
    for (id, kind) in [
        ("test", SessionKind::Test),
        ("driven", SessionKind::Driven),
        ("marked", SessionKind::Chat),
    ] {
        let mut rs = session(id);
        meta(&mut rs).kind = Some(kind);
        f.save(&rs);
    }
    fs::create_dir(f.paths.sessions.join("marks")).unwrap();
    lines(
        &crate::session::Marks::ledger(&f.paths.sessions),
        &[json!({"session_id":"marked","action":"experiment","at":now()})],
    );
    fs::write(f.paths.sessions.join("bad.jsonl"), "bad").unwrap();
    fs::write(f.paths.sessions.join("gone.jsonl.forgetting"), "bad").unwrap();
    for (i, extra) in [
        "\n",
        "{\"record\":\"future\"}\n",
        // An unknown field is fatal only where content is rebuilt.
        "{\"record\":\"extend\",\"index\":0,\"blocks\":[],\"lost\":3}\n",
        "{\"record\":\"title\",\"title\":\"x\",\"title\":\"x\"}\n",
        "bad\n",
    ]
    .into_iter()
    .enumerate()
    {
        use std::io::Write;
        let path = f.save(&session(&i.to_string()));
        fs::OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(extra.as_bytes())
            .unwrap();
    }
    let report = f.report();
    let p = report.population.unwrap();
    assert_eq!((p.listed, p.unreadable_headers, p.admitted), (9, 1, 5));
    assert_eq!(
        (p.hidden_test, p.hidden_driven, p.hidden_experiment),
        (1, 1, 1)
    );
    assert_eq!(report.measures.unwrap().excluded.torn, 5);
    f.paths.experiment_home = true;
    assert_eq!(f.report().measures.unwrap().eligible, 1);
}

#[test]
fn markers_questions_and_late_results() {
    let f = Fixture::new();
    for (dir, id) in [
        (&f.paths.task_markers, "task"),
        (&f.paths.trigger_markers, "trigger"),
    ] {
        f.save(&session(id));
        crate::runmarker::RunMarkers::new(dir)
            .mark_running_for("work", None, Some(id))
            .unwrap();
    }
    let dead = f.paths.task_markers.join("dead.running");
    fs::write(
        &dead,
        json!({"session":"late","pid":0,"started_at":now()}).to_string(),
    )
    .unwrap();
    f.save(&session("waiting"));
    fs::write(f.paths.questions.join("open.json"),json!({"id":"open","question":"which","session_id":"waiting","status":"open","asked_at":"then"}).to_string()).unwrap();
    let mut rs = session("making");
    batch(
        &mut rs,
        &[(
            "a",
            "clay__shape",
            json!({}),
            Some((crate::imagegen::BEING_MADE, false)),
        )],
    );
    f.save(&rs);
    meta(&mut rs).id = "late".into();
    stats(&mut rs).compactions = 1;
    rs.insert(
        2,
        Record::Extend {
            index: 0,
            blocks: vec![Block::text("more")],
        },
    );
    rs.push(Record::LateResult {
        index: 2,
        tool_use_id: "a".into(),
        content: "failed".into(),
        is_error: true,
        external: true,
    });
    rs.push(Record::LateFailure {
        run: 0,
        tool_use_id: "a".into(),
    });
    rs.push(Record::Program { calls: vec![] });
    f.save(&rs);
    assert_eq!(f.report().measures.unwrap().excluded.uncovered, 1);
    rs.push(Record::Taint(Taint {
        private: true,
        untrusted: true,
    }));
    f.save(&rs);
    let m = f.report().measures.unwrap();
    assert_eq!(
        (
            m.excluded.live,
            m.excluded.parked,
            m.excluded.owed,
            m.eligible
        ),
        (2, 1, 1, 1)
    );
    assert_eq!(
        (
            m.late_failure,
            m.late_result,
            m.program,
            m.extended,
            m.compactions_without_rewrite
        ),
        (1, 1, 1, 1, 1)
    );
    assert_eq!(
        (
            m.untrusted.private,
            m.calls.any_failed,
            m.result_origin_recorded
        ),
        (1, 1, 1)
    );
    assert!(dead.exists());
}

#[test]
fn points_are_settled_and_scored_by_distinct_tool_in_the_next_batch() {
    let f = Fixture::new();
    let mut first = session("first");
    batch(&mut first, &[("missing", "alpha", json!({}), None)]);
    batch(
        &mut first,
        &[
            ("a", "beta", json!({}), Some(("fail", true))),
            ("b", "beta", json!({}), Some(("fail", true))),
        ],
    );
    batch(&mut first, &[("a", "beta", json!({}), Some(("ok", false)))]);
    f.save(&first);
    let mut terminal = session("terminal");
    batch(
        &mut terminal,
        &[("a", "beta", json!({}), Some(("fail", true)))],
    );
    terminal.insert(
        terminal.len() - 2,
        Record::Message(Message::assistant(vec![Block::text("end")])),
    );
    f.save(&terminal);
    let mut several = session("several");
    batch(
        &mut several,
        &[
            ("a", "x", json!({}), Some(("fail", true))),
            ("b", "y", json!({}), Some(("fail", true))),
        ],
    );
    batch(&mut several, &[("c", "x", json!({}), Some(("ok", false)))]);
    f.save(&several);
    let mut other = session("other");
    batch(
        &mut other,
        &[
            ("a", "x", json!({}), Some(("fail", true))),
            ("b", "y", json!({}), Some(("Blocked by policy", true))),
        ],
    );
    batch(&mut other, &[("c", "y", json!({}), Some(("ok", false)))]);
    f.save(&other);
    let mut denied = session("denied");
    batch(
        &mut denied,
        &[("a", "x", json!({}), Some(("Denied by the user", true)))],
    );
    f.save(&denied);
    f.save(&retry("failed", false));
    // A retry whose result never landed is unknown, never a failed retry.
    let mut hanging = session("hanging");
    batch(&mut hanging, &[("a", "x", json!({}), Some(("fail", true)))]);
    batch(&mut hanging, &[("b", "x", json!({}), None)]);
    f.save(&hanging);
    // A staged draft ran nothing: not a call, and not a success.
    let mut drafted = session("drafted");
    batch(
        &mut drafted,
        &[(
            "a",
            "x",
            json!({}),
            Some(("Drafted, not sent: staged", false)),
        )],
    );
    f.save(&drafted);
    let m = f.report().measures.unwrap();
    let p = m.predictions;
    assert_eq!(p.unsettled_next, 1);
    assert_eq!(
        (
            p.with_point,
            p.terminal,
            p.unsettled_first,
            p.several_failed_tools
        ),
        (6, 1, 1, 1)
    );
    assert_eq!(
        (p.scoreable, p.retried, p.succeeded, p.base_rate),
        (3, 2, 1, Some(1. / 3.))
    );
    assert_eq!(
        (
            m.calls.zero,
            m.calls.one_to_two,
            m.calls.three_to_nine,
            m.calls.any_failed
        ),
        (2, 4, 2, 6)
    );
    assert_eq!((m.calls.zero_services, m.calls.one_service), (2, 6));
}

#[test]
fn connected_origins_and_delivery() {
    use crate::goal::GoalRef;
    let f = Fixture::new();
    let mut a = retry("a", false);
    meta(&mut a).created_at -= Duration::days(1);
    a.push(Record::GoalAnchor {
        goal: Some(GoalRef::Task("tile".into())),
    });
    f.save(&a);
    let mut b = retry("b", true);
    b.insert(
        1,
        Record::Config(RunConfig {
            rules_goal: Some(GoalRef::Task("tile".into()).into()),
            ..Default::default()
        }),
    );
    f.save(&b);
    let mut c = retry("c", true);
    c[1] = Record::Message(Message::user("  prompt-ZZ9\n b "));
    f.save(&c);
    let mut d = retry("d", true);
    meta(&mut d).kind = Some(SessionKind::Mail);
    f.save(&d);
    let mut e = retry("e", true);
    meta(&mut e).kind = Some(SessionKind::Mail);
    f.save(&e);
    let mut carry = crate::trigger::RunRecord::started("mist", None, false);
    carry.session_id = Some("d".into());
    carry.carried_from = Some("c".into());
    lines(&f.paths.trigger_ledger, &[carry]);
    let mut delivered = retry("delivered", true);
    let Record::Message(m) = &mut delivered[3] else {
        panic!()
    };
    m.content
        .push(Block::text(crate::tool::concepts::DELIVERY_STEM));
    f.save(&delivered);
    let m = f.report().measures.unwrap();
    assert_eq!(
        (
            m.eligible,
            m.received_delivery,
            m.clean_predictions.succeeded
        ),
        (6, 1, 5)
    );
    let independent = m.independence_upper_bound.unwrap();
    assert_eq!(
        (
            independent.origin_groups.total,
            independent.origin_groups.three_to_five
        ),
        (1, 1)
    );
    assert_eq!(
        (
            independent.clean_predictions.scoreable,
            independent.clean_predictions.succeeded
        ),
        (1, 0)
    );
}

#[test]
fn surface_support_and_both_outputs_are_content_free() {
    let f = Fixture::new();
    let store = SurfaceStore::open(&f.paths.surfaces).unwrap();
    let mut hashes = Vec::new();
    for (i, server) in ["fern-ZZ9", "cloud-ZZ9", "pool-ZZ9", "moss-ZZ9", "sand-ZZ9"]
        .into_iter()
        .enumerate()
    {
        let read = format!("{server}__inspect-ZZ9");
        let write = format!("{server}__adjust-ZZ9");
        let spec = |name: String| ToolSpec {
            name,
            description: "description-ZZ9".into(),
            input_schema: json!({"properties":{"unit":{"type":"string"}}}),
        };
        let hash = store
            .record(&[spec(read.clone()), spec(write.clone())])
            .unwrap();
        let mut rs = session(&format!("session-ZZ9-{i}"));
        meta(&mut rs).created_at += Duration::minutes(i as i64);
        rs.insert(
            1,
            Record::Config(RunConfig {
                tools_hash: Some(hash.clone()),
                ..Default::default()
            }),
        );
        batch(
            &mut rs,
            &[
                (
                    "call-ZZ9",
                    &read,
                    json!({"unit":"unit-ZZ9"}),
                    Some(("result-ZZ9", false)),
                ),
                (
                    "change-ZZ9",
                    &write,
                    json!({"unit":"unit-ZZ9","value":5}),
                    Some(("changed-ZZ9", false)),
                ),
            ],
        );
        f.save(&rs);
        hashes.push(hash);
    }
    let report = f.report();
    for output in [report.to_string(), serde_json::to_string(&report).unwrap()] {
        assert!(!output.contains("ZZ9"));
        assert!(!output.contains("change[s]"));
        for hash in &hashes {
            assert!(!output.contains(hash));
        }
    }
    let m = report.measures.unwrap();
    assert_eq!(
        (
            m.eligible,
            m.shapes_known,
            m.surface_cited,
            m.effects_known,
            m.has_call_records
        ),
        (5, Some(5), 5, None, 0)
    );
    assert_eq!(m.arrangements.observed.unwrap().bracket, 5);
    let ind = m.independence_upper_bound.unwrap();
    assert_eq!(ind.clean_keys_on_train_and_test, Some(1));
    let keys = ind.clean_arrangements.unwrap();
    assert_eq!(
        (
            keys.by_supporting_groups.total,
            keys.by_supporting_groups.three_to_five,
            keys.repeated_across_services
        ),
        (1, 1, 1)
    );
    fs::remove_file(store.root().join(format!("{}.json", hashes[0]))).unwrap();
    let m = f.report().measures.unwrap();
    assert_eq!(
        (m.shapes_known, m.arrangements.could_not_be_asked),
        (Some(4), 1)
    );
}

#[test]
fn outcomes_join_at_their_own_scope() {
    let f = Fixture::new();
    let mut a = retry("draft", true);
    stats(&mut a).stop_cause = None;
    f.save(&a);
    for (id, call) in [
        ("good", Some("first")),
        ("old", None),
        ("wrong", Some("absent")),
    ] {
        let item = json!({"id":id,"session_id":if id=="wrong" {"plan"} else {"draft"},"call_id":call,
            "status":"sent","tool":"moss__plant","args_before":{},"args":{},"summary":"item","created_at":"then","resolved_at":"later","resolved_by":"owner"});
        fs::write(f.paths.outbox.join(format!("{id}.json")), item.to_string()).unwrap();
    }
    let mut b = session("plan");
    let Record::Message(m) = &mut b[1] else {
        panic!()
    };
    m.planning = Some(Default::default());
    f.save(&b);
    f.save(&session("close"));
    lines(
        &f.paths.appraisals.join("verdicts.jsonl"),
        &[
            json!({"id":"v","judged_at":now(),"outcome":"held","session_id":"plan"}),
            json!({"id":"old","judged_at":now(),"outcome":"held"}),
        ],
    );
    lines(
        &f.paths.closures,
        &[
            json!({"kind":"transition","id":"c","move":"close","task":"tile","to":"done","actor":"owner","surface":"cli","sessions":["close","plan"],"at":now()}),
            json!({"kind":"transition","id":"old","move":"close","task":"brick","to":"done","actor":"owner","surface":"cli","at":now()}),
        ],
    );
    let m = f.report().measures.unwrap();
    let o = m.outcomes;
    assert_eq!(
        (o.ending, m.stop_unrecorded, o.planning, o.any),
        (2, 1, 1, Some(3))
    );
    for (join, expected) in [
        (o.resolved_draft, 1),
        (o.expectation, 1),
        (o.task_closure, 2),
    ] {
        let j = join.unwrap();
        assert_eq!((j.sessions, j.unjoinable_rows), (expected, 1));
    }
}

#[test]
fn missing_stores_are_unknown_and_marker_failures_stop_the_walk() {
    let f = Fixture::new();
    f.save(&session("a"));
    // Each store is there and is not what it should be: unknown, where a
    // torn row inside a readable store is only passed over and counted.
    for ledger in [
        f.paths.closures.clone(),
        f.paths.trigger_ledger.clone(),
        f.paths.appraisals.join("verdicts.jsonl"),
    ] {
        let _ = fs::remove_file(&ledger);
        fs::create_dir_all(&ledger).unwrap();
    }
    fs::remove_dir(&f.paths.surfaces).unwrap();
    fs::write(&f.paths.surfaces, "bad").unwrap();
    fs::remove_dir(&f.paths.outbox).unwrap();
    fs::write(&f.paths.outbox, "bad").unwrap();
    let report = f.report();
    assert_eq!(report.reading, Reading::Inconclusive);
    assert_eq!(
        report.unavailable,
        BTreeSet::from([
            Store::Outbox,
            Store::Closures,
            Store::Surfaces,
            Store::TriggerLedger,
            Store::ExpectationVerdicts
        ])
    );
    let m = report.measures.unwrap();
    assert_eq!(
        (m.outcomes.any, m.shapes_known, m.predictions.base_rate),
        (None, None, None)
    );
    assert!(
        m.independence_upper_bound.is_none()
            && m.outcomes.task_closure.is_none()
            && m.outcomes.resolved_draft.is_none()
            && m.outcomes.expectation.is_none()
    );
    assert!(f.paths.surfaces.is_file());
    fs::write(f.paths.task_markers.join("bad.running"), "bad").unwrap();
    assert!(f.report().measures.is_none());
    fs::write(f.paths.questions.join("bad.json"), "bad").unwrap();
    fs::write(f.paths.trigger_markers.join("bad.running"), "bad").unwrap();
    let report = f.report();
    assert!(report.measures.is_none());
    for store in [Store::TaskMarkers, Store::TriggerMarkers, Store::Questions] {
        assert!(report.unavailable.contains(&store));
    }
    fs::write(f.paths.sessions.join("marks"), "bad").unwrap();
    assert!(f.report().population.is_none());
}

#[test]
fn reading_boundaries_and_calendar_months() {
    let f = Fixture::new();
    for i in 0..167 {
        let mut rs = retry(&format!("case-{i}"), i >= 162);
        meta(&mut rs).created_at += Duration::minutes(i);
        f.save(&rs);
    }
    let report = f.report();
    let s = report.measures.unwrap().independence_upper_bound.unwrap();
    assert_eq!(
        (
            s.train.clean_scoreable,
            s.validation.groups,
            s.test.clean_scoreable,
            s.test.succeeded
        ),
        (100, 33, 34, 5)
    );
    assert_eq!(report.reading, Reading::EnoughToBuildTheMiner);
    assert!(report.new_clean_scoreable_per_month.is_none());
    let mut change = retry("case-166", false);
    meta(&mut change).created_at += Duration::minutes(166);
    stats(&mut change).ended_at = Some(now() - Duration::days(2));
    f.save(&change);
    let report = f.report();
    assert_eq!(report.reading, Reading::ThinRecordMoreFirst);
    assert_eq!(report.new_clean_scoreable_per_month, Some(166. / 3.));
    let mut m = report.measures.unwrap();
    let decide = |m: &Measures| measure::reading(m, 1, 10, 9);
    let s = m.independence_upper_bound.as_mut().unwrap();
    s.test.clean_scoreable = 30;
    s.test.succeeded = 25;
    assert_eq!(decide(&m), Reading::EnoughToBuildTheMiner);
    assert_eq!(measure::reading(&m, 1, 9, 9), Reading::Inconclusive);
    m.independence_upper_bound.as_mut().unwrap().test.succeeded += 1;
    assert_eq!(decide(&m), Reading::ThinRecordMoreFirst);
    let s = m.independence_upper_bound.as_mut().unwrap();
    s.test.succeeded = 5;
    s.test.clean_scoreable = 29;
    assert_eq!(decide(&m), Reading::ThinRecordMoreFirst);
    let s = m.independence_upper_bound.as_mut().unwrap();
    s.test.clean_scoreable = 30;
    s.train.clean_scoreable = 89;
    assert_eq!(decide(&m), Reading::ThinRecordMoreFirst);
    m.excluded.torn = 1;
    assert_eq!(decide(&m), Reading::Inconclusive);
}

#[test]
fn linked_across_two_services_and_unclean_first_in_a_group() {
    let f = Fixture::new();
    let specs = ["dune__list", "delta__move"].map(|name| ToolSpec {
        name: name.into(),
        description: "Invented".into(),
        input_schema: json!({"type":"object"}),
    });
    let hash = SurfaceStore::open(&f.paths.surfaces)
        .unwrap()
        .record(&specs)
        .unwrap();
    let mut rs = session("linked");
    rs.insert(
        1,
        Record::Config(RunConfig {
            tools_hash: Some(hash),
            ..Default::default()
        }),
    );
    batch(
        &mut rs,
        &[
            ("list", "dune__list", json!({}), Some(("red blue", false))),
            (
                "one",
                "delta__move",
                json!({"key":"red","x":2}),
                Some(("ok", false)),
            ),
            (
                "two",
                "delta__move",
                json!({"key":"blue","x":2}),
                Some(("ok", false)),
            ),
        ],
    );
    f.save(&rs);
    let mut first = retry("source", false);
    meta(&mut first).created_at -= Duration::hours(1);
    let index = first.len() - 2;
    first[index] = Record::Taint(Taint {
        private: false,
        untrusted: true,
    });
    f.save(&first);
    let mut later = retry("another", true);
    later[1] = first[1].clone();
    f.save(&later);
    let m = f.report().measures.unwrap();
    assert_eq!(m.calls.two_services, 1);
    assert_eq!(m.clean_arrangements.observed.unwrap().linked, 1);
    assert_eq!(
        (m.predictions.scoreable, m.clean_predictions.scoreable),
        (2, 1)
    );
    let ind = m.independence_upper_bound.unwrap();
    assert_eq!(ind.origin_groups.two, 1);
    // The untrusted first session is passed over for the clean repeat.
    assert_eq!(ind.clean_predictions.scoreable, 1);
    assert_eq!(ind.clean_predictions.base_rate, Some(1.));
}

#[test]
fn missing_outcome_alone_overrides_thin_and_new_words_fail_closed() {
    let f = Fixture::new();
    f.save(&session("only"));
    assert_eq!(f.report().reading, Reading::ThinRecordMoreFirst);
    // Stores nothing has written yet are empty, never unknown.
    for path in [&f.paths.closures, &f.paths.trigger_ledger] {
        fs::remove_file(path).unwrap();
    }
    for path in [
        &f.paths.questions,
        &f.paths.outbox,
        &f.paths.task_markers,
        &f.paths.surfaces,
    ] {
        fs::remove_dir(path).unwrap();
    }
    let report = f.report();
    assert!(report.unavailable.is_empty());
    assert_eq!(report.reading, Reading::ThinRecordMoreFirst);
    assert_eq!(report.measures.unwrap().outcomes.any, Some(1));
    // The closure store is there and is no ledger: unknown, not empty.
    fs::create_dir(&f.paths.closures).unwrap();
    let report = f.report();
    assert_eq!(report.reading, Reading::Inconclusive);
    let outcomes = report.measures.unwrap().outcomes;
    assert!(outcomes.task_closure.is_none() && outcomes.any.is_none());
    assert_eq!(outcomes.expectation.unwrap().sessions, 0);
    assert_eq!(
        serde_json::from_str::<Reading>(r#""future""#).unwrap(),
        Reading::Inconclusive
    );
    assert_eq!(
        serde_json::from_str::<Store>(r#""future""#).unwrap(),
        Store::Unknown
    );
}

#[test]
fn the_prompt_key_is_the_owners_words_and_never_the_harness_text() {
    let f = Fixture::new();
    // One request on two days: the harness folded a different date
    // reference into each opening message.
    for (id, day) in [("mon", "Monday"), ("tue", "Tuesday")] {
        let mut rs = retry(id, true);
        let mut m = Message::user("file the orchard report");
        m.content.push(Block::text(format!(
            "{}{day}",
            crate::date_context::REFERENCE_STEM
        )));
        rs[1] = Record::Message(m);
        f.save(&rs);
    }
    // Two openings the harness composed share no words of the owner's,
    // and an empty key must not join them.
    for id in ["seed-one", "seed-two"] {
        let mut rs = retry(id, true);
        let mut m = Message::user("composed by the harness");
        m.harness = true;
        rs[1] = Record::Message(m);
        f.save(&rs);
    }
    let groups = f
        .report()
        .measures
        .unwrap()
        .independence_upper_bound
        .unwrap()
        .origin_groups;
    assert_eq!((groups.total, groups.one, groups.two), (3, 2, 1));
}

#[test]
fn an_outcome_from_before_a_later_counter_is_old_and_never_torn() {
    let f = Fixture::new();
    let path = f.save(&session("old"));
    let text = fs::read_to_string(&path).unwrap();
    let mut dropped = 0;
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let mut v: serde_json::Value = serde_json::from_str(line).unwrap();
            if v["record"] == "outcome" {
                // A row written before these counters existed.
                for key in ["blocked_sends", "tool_staged", "usage_complete"] {
                    dropped += usize::from(v.as_object_mut().unwrap().remove(key).is_some());
                }
            }
            v.to_string()
        })
        .collect();
    assert_eq!(dropped, 3, "the fixture no longer writes these keys");
    fs::write(&path, lines.join("\n") + "\n").unwrap();
    // A message that lost a field is still torn: its content is rebuilt.
    let path = f.save(&session("lossy"));
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        text.replacen("\"role\":\"user\"", "\"role\":\"user\",\"future\":1", 1),
    )
    .unwrap();
    let m = f.report().measures.unwrap();
    assert_eq!((m.eligible, m.excluded.torn), (1, 1));
}

#[test]
fn an_old_message_row_is_kept_and_a_message_with_an_unknown_field_is_torn() {
    let f = Fixture::new();
    let mut rs = session("old-message");
    batch(&mut rs, &[("a", "x", json!({}), Some(("ok", false)))]);
    let path = f.save(&rs);
    let text = fs::read_to_string(&path).unwrap();
    // A tool result written before `is_error` was always spelled out.
    assert!(text.contains(",\"is_error\":false"));
    fs::write(&path, text.replace(",\"is_error\":false", "")).unwrap();
    let m = f.report().measures.unwrap();
    assert_eq!((m.eligible, m.excluded.torn, m.calls.one_to_two), (1, 0, 1));
}

#[test]
fn a_home_with_no_sessions_directory_has_a_population_of_zero() {
    let f = Fixture::new();
    fs::remove_dir(&f.paths.sessions).unwrap();
    let report = f.report();
    assert!(report.unavailable.is_empty());
    assert_eq!(report.population.unwrap().listed, 0);
}

#[test]
fn a_memory_delivery_is_recognised_in_a_build_without_the_feature() {
    use crate::tool::transcripts::{MEMORY_DELIVERY_STEM, MEMORY_ERROR_STEM};
    for stem in [MEMORY_DELIVERY_STEM, MEMORY_ERROR_STEM] {
        assert!(crate::agent::is_recall_delivery(&format!(
            "{stem}what it found"
        )));
    }
    assert!(!crate::agent::is_recall_delivery("file the orchard report"));
}

#[test]
fn the_count_creates_nothing_and_leaves_an_existing_store_as_it_was() {
    use std::os::unix::fs::PermissionsExt;
    fn tree(root: &Path) -> Vec<(PathBuf, u32)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let meta = path.symlink_metadata().unwrap();
                out.push((path.clone(), meta.permissions().mode()));
                if meta.is_dir() {
                    stack.push(path);
                }
            }
        }
        out.sort();
        out
    }
    let f = Fixture::new();
    f.save(&session("only"));
    // Opening a store the ordinary way would reset this to 0o700.
    fs::set_permissions(&f.paths.surfaces, fs::Permissions::from_mode(0o755)).unwrap();
    for path in [&f.paths.questions, &f.paths.outbox, &f.paths.task_markers] {
        fs::remove_dir(path).unwrap();
    }
    let before = tree(&f.root);
    f.report();
    assert_eq!(tree(&f.root), before);
    // And an absent surface store is not created either.
    fs::remove_dir(&f.paths.surfaces).unwrap();
    let before = tree(&f.root);
    f.report();
    assert_eq!(tree(&f.root), before);
}

#[test]
fn a_call_the_harness_issued_is_no_call_of_the_runs_and_no_prediction_point() {
    let f = Fixture::new();
    let mut rs = session("checked");
    // A declared plan check that failed, then one that passed.
    batch(&mut rs, &[("c1", "x", json!({}), Some(("no", true)))]);
    batch(&mut rs, &[("c2", "x", json!({}), Some(("ok", false)))]);
    let mut marked = 0;
    for r in &mut rs {
        if let Record::Message(m) = r {
            if m.content.iter().any(|b| matches!(b, Block::ToolUse { .. })) {
                m.harness = true;
                marked += 1;
            }
        }
    }
    assert_eq!(marked, 2);
    f.save(&rs);
    let m = f.report().measures.unwrap();
    assert_eq!(
        (m.eligible, m.calls.zero, m.predictions.with_point),
        (1, 1, 0)
    );
}

#[test]
fn a_group_is_represented_by_its_earliest_point_that_can_be_scored() {
    let f = Fixture::new();
    // The earlier session stopped at its failure: a point, nothing to score.
    let mut gave_up = session("gave-up");
    meta(&mut gave_up).created_at -= Duration::hours(1);
    batch(&mut gave_up, &[("a", "x", json!({}), Some(("no", true)))]);
    f.save(&gave_up);
    // The same ask again, and this time the failed tool is tried once more.
    let mut tried = session("tried");
    tried[1] = gave_up[1].clone();
    batch(&mut tried, &[("a", "x", json!({}), Some(("no", true)))]);
    batch(&mut tried, &[("b", "x", json!({}), Some(("no", true)))]);
    f.save(&tried);
    let m = f.report().measures.unwrap();
    let ind = m.independence_upper_bound.unwrap();
    assert_eq!(ind.origin_groups.two, 1);
    let p = ind.clean_predictions;
    // Chosen on there being a next batch, not on how it went.
    assert_eq!(
        (p.with_point, p.terminal, p.scoreable, p.succeeded),
        (1, 0, 1, 0)
    );
}

#[test]
fn a_memory_tool_call_is_no_call_of_the_runs_and_no_prediction_point() {
    let f = Fixture::new();
    let mut rs = session("remembering");
    batch(
        &mut rs,
        &[("m1", "transcript_search", json!({}), Some(("no", true)))],
    );
    batch(
        &mut rs,
        &[("m2", "transcript_search", json!({}), Some(("ok", false)))],
    );
    f.save(&rs);
    let m = f.report().measures.unwrap();
    assert_eq!(
        (m.eligible, m.calls.zero, m.predictions.with_point),
        (1, 1, 0)
    );
}

#[test]
fn harness_text_after_a_turn_with_no_calls_opens_no_second_run() {
    let f = Fixture::new();
    let mut nudged = session("nudged");
    let at = nudged.len() - 2;
    let mut note = Message::user("composed by the harness");
    note.harness = true;
    nudged.splice(
        at..at,
        [
            Record::Message(Message::assistant(vec![Block::text("thinking")])),
            Record::Message(note),
        ],
    );
    f.save(&nudged);
    // The owner speaking again is a second run, whatever the outcome count.
    let mut again = session("again");
    let at = again.len() - 2;
    again.splice(
        at..at,
        [
            Record::Message(Message::assistant(vec![Block::text("done")])),
            Record::Message(Message::user("and one more thing")),
        ],
    );
    f.save(&again);
    let m = f.report().measures.unwrap();
    assert_eq!((m.eligible, m.excluded.several_runs), (1, 1));
}

#[test]
fn a_torn_row_in_an_audit_trail_is_passed_over_and_counted_and_the_census_still_answers() {
    let f = Fixture::new();
    f.save(&session("a"));
    // One bad line, one of them not even text, ahead of nothing else.
    fs::write(&f.paths.closures, b"bad\n").unwrap();
    fs::write(&f.paths.trigger_ledger, b"\xff\xfe torn\n{\"half\":\n").unwrap();
    fs::write(f.paths.appraisals.join("verdicts.jsonl"), b"bad\n").unwrap();
    fs::write(f.paths.outbox.join("broken.json"), "bad").unwrap();
    let report = f.report();
    assert!(report.unavailable.is_empty(), "{:?}", report.unavailable);
    assert_eq!(report.reading, Reading::ThinRecordMoreFirst);
    let m = report.measures.unwrap();
    for join in [
        m.outcomes.resolved_draft,
        m.outcomes.expectation,
        m.outcomes.task_closure,
    ] {
        assert_eq!(join.unwrap().unjoinable_rows, 1);
    }
    assert_eq!(m.independence_upper_bound.unwrap().carry_rows_unread, 2);
}

#[test]
fn a_surface_naming_no_server_tool_was_not_asked_about_arrangements() {
    let f = Fixture::new();
    let store = SurfaceStore::open(&f.paths.surfaces).unwrap();
    // A server whose tools keep their raw names: nothing says "server".
    let spec = |name: &str| ToolSpec {
        name: name.into(),
        description: "reads or changes a unit".into(),
        input_schema: json!({"properties":{"unit":{"type":"string"}}}),
    };
    let hash = store.record(&[spec("inspect"), spec("adjust")]).unwrap();
    let mut rs = session("raw-names");
    rs.insert(
        1,
        Record::Config(RunConfig {
            tools_hash: Some(hash),
            ..Default::default()
        }),
    );
    batch(
        &mut rs,
        &[
            ("a", "inspect", json!({"unit":"u"}), Some(("ok", false))),
            (
                "b",
                "adjust",
                json!({"unit":"u","value":5}),
                Some(("ok", false)),
            ),
        ],
    );
    f.save(&rs);
    let m = f.report().measures.unwrap();
    // The surface was read, and it is not "asked and found neither".
    assert_eq!((m.shapes_known, m.server_tools_named), (Some(1), Some(0)));
    let a = m.arrangements;
    assert_eq!(
        (a.could_not_be_asked, a.observed.map(|o| o.neither)),
        (1, Some(0))
    );
}

#[test]
fn a_store_file_that_went_away_mid_walk_is_gone_and_no_failure() {
    let f = Fixture::new();
    let gone = f.paths.task_markers.join("finished.running");
    assert!(read::still_there(&gone).unwrap().is_none());
    fs::write(&gone, "{}").unwrap();
    assert!(read::still_there(&gone).unwrap().is_some());
    // There and not a file is still a failure.
    fs::remove_file(&gone).unwrap();
    fs::create_dir(&gone).unwrap();
    assert!(read::still_there(&gone).is_err());
}

#[test]
fn a_point_in_a_run_the_harness_refused_in_is_flagged_and_still_counted() {
    let f = Fixture::new();
    for (id, denied) in [("gated", 1), ("plain", 0)] {
        let mut rs = session(id);
        batch(&mut rs, &[("a", "x", json!({}), Some(("no", true)))]);
        batch(&mut rs, &[("b", "x", json!({}), Some(("ok", false)))]);
        stats(&mut rs).tool_denied = denied;
        f.save(&rs);
    }
    let p = f.report().measures.unwrap().predictions;
    assert_eq!((p.scoreable, p.scoreable_in_runs_with_refusals), (2, 1));
}

#[test]
fn groups_are_cut_by_their_latest_session() {
    let f = Fixture::new();
    // One long-lived origin: its first session is the oldest of all, its
    // last the newest. Ordered by the first it would be training's.
    let mut first = retry("long-first", false);
    meta(&mut first).created_at -= Duration::days(30);
    f.save(&first);
    let mut last = retry("long-last", false);
    last[1] = first[1].clone();
    meta(&mut last).created_at += Duration::hours(12);
    f.save(&last);
    for i in 0..4 {
        let mut rs = retry(&format!("between-{i}"), true);
        meta(&mut rs).created_at += Duration::minutes(i);
        f.save(&rs);
    }
    let ind = f
        .report()
        .measures
        .unwrap()
        .independence_upper_bound
        .unwrap();
    assert_eq!(ind.origin_groups.total, 5);
    // The long-lived group is the only one whose retry failed, and it is
    // the newest fifth's: ordered by its first session it would be
    // training's, and the test side would hold a success.
    assert_eq!(
        (
            ind.train.succeeded,
            ind.validation.succeeded,
            ind.test.succeeded
        ),
        (3, 1, 0)
    );
    assert_eq!((ind.test.groups, ind.test.clean_scoreable), (1, 1));
}

#[test]
fn a_reply_and_a_forward_of_one_mail_thread_are_one_origin() {
    let f = Fixture::new();
    for (id, title) in [
        ("m1", "reply ab12cd34"),
        ("m2", "forward ab12cd34"),
        ("m3", "reply ffff0000"),
    ] {
        let mut rs = session(id);
        let m = meta(&mut rs);
        m.kind = Some(SessionKind::Mail);
        m.title = Some(title.into());
        f.save(&rs);
    }
    let groups = f
        .report()
        .measures
        .unwrap()
        .independence_upper_bound
        .unwrap()
        .origin_groups;
    assert_eq!((groups.total, groups.two, groups.one), (2, 1, 1));
}

#[test]
fn a_row_spelling_out_a_field_now_skipped_when_empty_is_old_and_never_torn() {
    let f = Fixture::new();
    let path = f.save(&session("spelled-out"));
    let text = fs::read_to_string(&path).unwrap();
    let patched = text.replacen(
        "\"role\":\"user\"",
        "\"harness\":false,\"plan_results\":[],\"role\":\"user\"",
        1,
    );
    assert_ne!(patched, text);
    fs::write(&path, patched).unwrap();
    // A key that held something and is dropped is still a loss.
    let path = f.save(&session("lost"));
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        text.replacen("\"role\":\"user\"", "\"future\":[1],\"role\":\"user\"", 1),
    )
    .unwrap();
    let m = f.report().measures.unwrap();
    assert_eq!((m.eligible, m.excluded.torn), (1, 1));
}

#[test]
fn a_session_that_received_another_agents_message_is_no_independent_origin() {
    let f = Fixture::new();
    let mut rs = retry("told", true);
    let Record::Message(opening) = &mut rs[1] else {
        panic!()
    };
    opening.content.push(Block::text(format!(
        "A note {} follows.",
        crate::mailbox::DELIVERY_STEM
    )));
    f.save(&rs);
    f.save(&retry("alone", true));
    let m = f.report().measures.unwrap();
    assert_eq!(m.received_delivery, 1);
    assert_eq!(m.independence_upper_bound.unwrap().origin_groups.total, 1);
}
