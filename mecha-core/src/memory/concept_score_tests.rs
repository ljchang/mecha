use super::*;

fn candidate(db: &mut Memory, id: &str) -> Result<Candidate> {
    candidate_of(db, id, NodeKind::Concept)
}

fn candidate_of(db: &mut Memory, id: &str, kind: NodeKind) -> Result<Candidate> {
    let reference = db.support_node(
        Projection {
            session: id,
            evidence: Evidence {
                locator: "sample".into(),
                digest: [1; 32],
                channel: Channel::Derived,
                corroboration: Corroboration::Unverified,
                completeness: Completeness::Full,
                occurred_at: None,
                scopes: BTreeSet::new(),
            },
            consulted: &[],
            revisions: &[],
        },
        Node {
            kind,
            namespace: "sample".into(),
            id: id.into(),
        },
    )?;
    Ok(Candidate {
        concept: Concept {
            reference,
            version: 1,
        },
        train: Side {
            points: 100,
            matches: 20,
            matched_successes: 10,
        },
        mined_tools: 1,
        test_tools: 1,
    })
}

fn forecast(session: &str) -> Forecast<'_> {
    Forecast {
        session,
        matched: true,
        forecast: 0.9,
    }
}

pub(in crate::memory::concept_manifest) fn predict_one(
    db: &mut Memory,
    id: &str,
) -> Result<Candidate> {
    let c = candidate(db, "support")?;
    db.write_predictions(1, Test, &c.concept, 0.5, &[forecast(id)])?;
    Ok(c)
}

pub(in crate::memory::concept_manifest) fn read_one(
    db: &mut Memory,
    c: Candidate,
    id: &str,
) -> Result<()> {
    db.score_generation(
        1,
        &[c],
        &[Outcome {
            session: id,
            success: true,
        }],
    )?;
    Ok(())
}

pub(in crate::memory::concept_manifest) fn freeze(db: &mut Memory, id: &str) -> Result<()> {
    let c = predict_one(db, id)?;
    read_one(db, c, id)
}
use super::super::tests::{group, sample};
use crate::{memory::concept_graph::tests::fixture, testdir::TestDir};
use std::path::PathBuf;

fn reopen(db: Memory) -> Result<Memory> {
    let path = PathBuf::from(db.conn.path().unwrap());
    drop(db);
    Memory::open(&path)
}

fn stored(db: &Memory, locator: &str) -> Result<Vec<(String, String)>> {
    let mut stmt = db.conn.prepare(
        "SELECT id,json_extract(body,'$.artifact.data') FROM graph_record
        WHERE json_extract(evidence,'$.locator')=?1 ORDER BY id",
    )?;
    let rows = stmt.query_map([locator], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn score(result: &Evaluation) -> &Score {
    let Evaluation::Scored(s) = result else {
        panic!("unexpected void test")
    };
    s
}

#[test]
fn two_frozen_forecasts_are_scored_once_over_the_whole_side() -> Result<()> {
    let dir = TestDir::new("score-worked");
    let mut db = fixture(&dir)?;
    let groups = sample(200);
    db.write_manifest(1, Change::First(&groups))?;
    let family = [candidate(&mut db, "first")?, candidate(&mut db, "second")?];
    let mut points: Vec<_> = groups[160..]
        .iter()
        .enumerate()
        .map(|(i, g)| Outcome {
            session: &g.sessions[0].id,
            success: i < 20,
        })
        .collect();
    for (i, c) in family.iter().enumerate() {
        let forecasts: Vec<_> = points
            .iter()
            .enumerate()
            .map(|(j, p)| {
                let matched = j / 20 == i;
                Forecast {
                    session: p.session,
                    matched,
                    forecast: if matched { 0.9 } else { 0.5 },
                }
            })
            .collect();
        db.write_predictions(1, Test, &c.concept, 0.5, &forecasts)?;
        assert!(db
            .write_predictions(1, Test, &c.concept, 0.5, &forecasts)
            .is_err());
    }
    assert_eq!(stored(&db, PREDICTION)?.len(), 80);
    let mut db = reopen(db)?;
    assert!(db.score_generation(1, &family[..1], &points).is_err());
    assert!(db.score_generation(1, &family, &points[..39]).is_err());
    points.reverse();
    let results = db.score_generation(1, &family, &points)?;
    assert_eq!(results.len(), 2);
    // The supplied train counts would give a half. Only the first
    // forecast wins on every match at a null rate of seven tenths.
    for (i, result) in results.iter().enumerate() {
        let s = score(result);
        let mut gain = 0.0;
        let mut wins = 0;
        for point in &points {
            let y = f64::from(point.success);
            if point.success == (i == 0) {
                gain += (0.5 - y).powi(2) - (0.9 - y).powi(2);
                wins += i32::from(point.success);
            }
        }
        gain /= points.len() as f64;
        let p = 0.7_f64.powi(wins);
        let adjusted = (2.0 * p).min(1.0);
        let expected = if gain >= 0.04 && adjusted <= 0.05 {
            Verdict::Tested
        } else {
            Verdict::Rejected
        };
        assert!((s.gain - gain).abs() < 1e-12);
        assert!((s.p.unwrap() - p).abs() < 1e-12);
        assert!((s.adjusted_p.unwrap() - adjusted).abs() < 1e-12);
        assert_eq!(s.verdict, Some(expected));
        assert_eq!(s.test.matches, 20);
        let mut differences: Vec<_> = points
            .iter()
            .map(|o| {
                let d = if o.success != (i == 0) {
                    0.0
                } else if o.success {
                    0.24
                } else {
                    -0.56
                };
                (digest(&db.instance, o.session).unwrap(), d)
            })
            .collect();
        differences.sort_by(|a, b| a.0.cmp(&b.0));
        let sample: Vec<_> = differences.iter().map(|x| x.1).collect();
        let check = eval::bootstrap(&sample, s.interval.seed)?;
        assert!((s.interval.lower - check.lower).abs() < 1e-12);
        assert!((s.interval.upper - check.upper).abs() < 1e-12);
    }
    assert_ne!(
        score(&results[0]).interval.seed,
        score(&results[1]).interval.seed
    );
    let mut db = reopen(db)?;
    assert!(db.score_generation(1, &family, &points).is_err());
    let frozen = stored(&db, SCORE)?;
    assert_eq!(frozen.len(), 2);
    for (_, data) in &frozen {
        let s: Score = serde_json::from_str(data)?;
        assert!(s.verdict.is_some());
    }
    // Pick a point other than the source of the result. Its prediction
    // must be enough to take both scores with it.
    let other = points
        .iter()
        .max_by_key(|p| digest(&db.instance, p.session).unwrap())
        .unwrap();
    db.forget_session(other.session)?;
    assert_eq!(stored(&db, PREDICTION)?.len(), 78);
    assert!(stored(&db, SCORE)?.is_empty());
    assert_eq!(current(&db.conn, 1)?, "scored");
    Ok(())
}

#[test]
fn an_unpredicted_cut_retires_atomically_and_reuses_only_unread_groups() -> Result<()> {
    let dir = TestDir::new("score-retired");
    let mut db = fixture(&dir)?;
    let groups = sample(11);
    db.write_manifest(1, Change::First(&groups))?;
    let c = candidate(&mut db, "support")?;
    db.write_predictions(1, Train, &c.concept, 0.5, &[forecast("tile-0")])?;
    db.write_predictions(1, Validation, &c.concept, 0.5, &[forecast("tile-6")])?;
    let undealt = sample(12);
    assert!(db
        .write_manifest(2, Change::Next { groups: &undealt })
        .is_err());
    assert_eq!(current(&db.conn, 1)?, "cut");
    // A former test group tied to a train group goes to train with it.
    let mut next = sample(10);
    next[0] = group(&["tile-0", "tile-10"], 0);
    db.write_manifest(2, Change::Next { groups: &next })?;
    let mut db = reopen(db)?;
    let state: String = db.conn.query_row(
        "SELECT state FROM graph_generation WHERE generation=1",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(state, "retired");
    assert_eq!(current(&db.conn, 2)?, "cut");
    for (i, g) in groups.iter().enumerate() {
        let id = &g.sessions[0].id;
        let old = db.manifest_row(1, id)?.unwrap().assignment;
        let new = db.manifest_row(2, id)?.unwrap().assignment;
        assert_eq!(old == Test, i >= 8);
        let expected = match i {
            8 => Validation,
            9 => Test,
            _ => Train,
        };
        assert_eq!(new, expected);
    }
    assert!(db
        .write_predictions(1, Test, &c.concept, 0.5, &[forecast("tile-9")])
        .is_err());
    assert!(read_one(&mut db, c, "tile-9").is_err());
    for change in [
        Change::Deal {
            group: &groups[0],
            first_seen: "tile-0",
        },
        Change::Join {
            left: &groups[0],
            right: &groups[9],
            bridge: None,
        },
    ] {
        assert!(db.write_manifest(1, change).is_err());
    }
    Ok(())
}

#[test]
fn versions_of_one_support_have_distinct_reproducible_seeds() -> Result<()> {
    let dir = TestDir::new("score-seed");
    let mut db = fixture(&dir)?;
    db.write_manifest(1, Change::First(&sample(1)))?;
    let first = candidate(&mut db, "support")?;
    let mut second = first.concept.clone();
    second.version = 2;
    let family = [
        Candidate {
            concept: second,
            ..first
        },
        first,
    ];
    for c in &family {
        db.write_predictions(1, Test, &c.concept, 0.5, &[forecast("tile-0")])?;
    }
    let outcomes = [Outcome {
        session: "tile-0",
        success: true,
    }];
    let results = db.score_generation(1, &family, &outcomes)?;
    let seeds = [0, 1].map(|i| score(&results[i]).interval.seed);
    assert_ne!(seeds[0], seeds[1]);
    for (c, seed) in family.iter().zip(seeds) {
        let mut bytes = 1_u64.to_be_bytes().to_vec();
        bytes.extend_from_slice(c.concept.reference.0.as_bytes());
        bytes.extend_from_slice(&c.concept.version.to_be_bytes());
        assert_eq!(seed.to_be_bytes(), Sha256::digest(bytes)[..8]);
    }
    Ok(())
}

#[test]
fn one_batch_per_version_covers_the_same_test_sessions_in_any_order() -> Result<()> {
    let dir = TestDir::new("score-coverage");
    let mut db = fixture(&dir)?;
    let mut groups = sample(15);
    groups[14] = group(&["tile-14", "sibling"], 14);
    db.write_manifest(1, Change::First(&groups))?;
    let a = candidate(&mut db, "first")?;
    let b = candidate(&mut db, "second")?;
    let points = ["tile-12", "tile-14"].map(forecast);
    db.write_predictions(1, Test, &a.concept, 0.5, &points)?;
    let mut db = reopen(db)?;
    let before = stored(&db, PREDICTION)?;
    assert!(db
        .write_predictions(1, Test, &a.concept, 0.5, &[forecast("tile-13")])
        .is_err());
    for ids in [
        &["tile-12"][..],
        &["tile-12", "tile-13"],
        &["tile-12", "sibling"],
        &["tile-12", "tile-13", "tile-14"],
    ] {
        let batch: Vec<_> = ids.iter().map(|id| forecast(id)).collect();
        assert!(db
            .write_predictions(1, Test, &b.concept, 0.5, &batch)
            .is_err());
        assert_eq!(stored(&db, PREDICTION)?, before);
    }
    db.write_predictions(
        1,
        Test,
        &b.concept,
        0.5,
        &["tile-14", "tile-12"].map(forecast),
    )?;
    assert_eq!(stored(&db, PREDICTION)?.len(), 4);
    Ok(())
}

#[test]
fn missing_prediction_voids_every_concept_and_spends_the_generation() -> Result<()> {
    let dir = TestDir::new("score-missing");
    let mut db = fixture(&dir)?;
    db.write_manifest(1, Change::First(&sample(10)))?;
    let family = [candidate(&mut db, "a")?, candidate(&mut db, "b")?];
    let points = ["tile-8", "tile-9"].map(|session| Outcome {
        session,
        success: true,
    });
    let forecasts = ["tile-8", "tile-9"].map(forecast);
    db.write_predictions(
        1,
        Validation,
        &family[0].concept,
        0.5,
        &[forecast("tile-6")],
    )?;
    assert!(db.score_generation(1, &family, &points).is_err());
    assert_eq!(current(&db.conn, 1)?, "cut");
    for c in &family {
        db.write_predictions(1, Test, &c.concept, 0.5, &forecasts[..1])?;
    }
    assert!(db.write_manifest(2, Change::Next { groups: &[] }).is_err());
    assert_eq!(current(&db.conn, 1)?, "predicted");
    let before = stored(&db, PREDICTION)?;
    let results = db.score_generation(1, &family, &points)?;
    assert_eq!(results.len(), 2);
    for r in results {
        assert!(matches!(
            r,
            Evaluation::Void(Reading::MissingPrediction { points: 1 })
        ));
    }
    let mut db = reopen(db)?;
    assert_eq!(current(&db.conn, 1)?, "scored");
    assert!(db.score_generation(1, &family, &points).is_err());
    assert!(db
        .write_predictions(1, Test, &family[1].concept, 0.5, &forecasts[1..])
        .is_err());
    assert!(stored(&db, SCORE)?.is_empty());
    assert_eq!(before, stored(&db, PREDICTION)?);
    db.write_manifest(
        2,
        Change::Next {
            groups: &sample(10),
        },
    )?;
    Ok(())
}

#[test]
fn predictions_are_atomic_and_tied_to_exact_inputs() -> Result<()> {
    let dir = TestDir::new("score-links");
    let mut db = fixture(&dir)?;
    let mut groups = sample(10);
    groups[9] = group(&["tile-9", "sibling"], 9);
    db.write_manifest(1, Change::First(&groups))?;
    let c = candidate(&mut db, "support")?;
    for bad in ["absent", "tile-0", "tile-6", "tile-9", "sibling"] {
        assert!(db
            .write_predictions(
                1,
                Test,
                &c.concept,
                0.5,
                &[forecast("tile-9"), forecast(bad)]
            )
            .is_err());
    }
    for bad in [f64::NAN, f64::INFINITY, -0.1, 1.1] {
        let mut points = [forecast("tile-8"), forecast("tile-9")];
        assert!(db
            .write_predictions(1, Test, &c.concept, bad, &points)
            .is_err());
        points[1].forecast = bad;
        assert!(db
            .write_predictions(1, Test, &c.concept, 0.5, &points)
            .is_err());
    }
    assert_eq!(current(&db.conn, 1)?, "cut");
    assert!(stored(&db, PREDICTION)?.is_empty());
    db.write_predictions(
        1,
        Test,
        &c.concept,
        0.5,
        &[forecast("tile-8"), forecast("tile-9")],
    )?;
    assert!(db
        .write_predictions(1, Test, &c.concept, 0.5, &[forecast("tile-8")])
        .is_err());
    assert_eq!(stored(&db, PREDICTION)?.len(), 2);
    db.write_manifest(
        1,
        Change::Join {
            left: &groups[9],
            right: &groups[0],
            bridge: None,
        },
    )?;
    assert_eq!(stored(&db, PREDICTION)?.len(), 1);
    db.forget_session("support")?;
    assert!(stored(&db, PREDICTION)?.is_empty());
    assert_eq!(current(&db.conn, 1)?, "predicted");
    let other = candidate(&mut db, "other")?;
    assert!(db
        .write_predictions(1, Test, &other.concept, 0.5, &[forecast("tile-8")])
        .is_err());
    Ok(())
}

#[test]
fn no_row_left_does_not_mean_never_cut() -> Result<()> {
    let dir = TestDir::new("score-state");
    let mut db = fixture(&dir)?;
    let groups = sample(1);
    let deal = || Change::Deal {
        group: &groups[0],
        first_seen: "tile-0",
    };
    assert!(db.write_manifest(1, deal()).is_err());
    assert!(db
        .write_manifest(1, Change::First(&[group(&["bad id"], 1)]))
        .is_err());
    db.write_manifest(1, Change::First(&groups))?;
    freeze(&mut db, "tile-0")?;
    db.forget_session("tile-0")?;
    let mut db = reopen(db)?;
    assert!(load(&db.conn, 1, None)?.is_empty());
    assert!(db.write_manifest(1, Change::First(&sample(2))).is_err());
    db.write_manifest(1, deal())?;
    db.write_manifest(2, Change::Next { groups: &groups })?;
    assert!(db.write_manifest(1, deal()).is_err());
    assert!(db
        .write_manifest(2, Change::Next { groups: &groups })
        .is_err());
    assert_eq!(current(&db.conn, 2)?, "cut");
    Ok(())
}

#[test]
fn the_family_cannot_grow_past_the_budget() -> Result<()> {
    let dir = TestDir::new("score-family");
    let mut db = fixture(&dir)?;
    db.write_manifest(1, Change::First(&sample(1)))?;
    let mut family = Vec::new();
    for i in 0..=eval::SELECTION_BUDGET {
        let c = candidate(&mut db, &format!("concept-{i}"))?;
        let write = db.write_predictions(1, Test, &c.concept, 0.5, &[forecast("tile-0")]);
        assert_eq!(write.is_ok(), i < eval::SELECTION_BUDGET);
        family.push(c);
    }
    let points = [Outcome {
        session: "tile-0",
        success: true,
    }];
    assert!(db.score_generation(1, &family, &points).is_err());
    assert_eq!(current(&db.conn, 1)?, "predicted");
    Ok(())
}

#[test]
fn a_join_marks_the_frozen_result_and_forget_takes_the_note() -> Result<()> {
    let dir = TestDir::new("score-note");
    let mut db = fixture(&dir)?;
    let mut groups = sample(5);
    groups[4].point = Some(0);
    db.write_manifest(1, Change::First(&groups))?;
    freeze(&mut db, "tile-4")?;
    let before = stored(&db, SCORE)?;
    assert_eq!(before.len(), 1);
    db.write_manifest(
        1,
        Change::Join {
            left: &groups[4],
            right: &groups[0],
            bridge: None,
        },
    )?;
    // The manifest is unchanged by a scored join of two test groups,
    // so the same join can be asked for again. It is noted once.
    db.write_manifest(
        1,
        Change::Join {
            left: &groups[4],
            right: &groups[0],
            bridge: None,
        },
    )?;
    assert_eq!(stored(&db, SCORE)?, before);
    let notes = stored(&db, NOTE)?;
    assert_eq!(notes.len(), 1);
    assert_eq!(
        serde_json::from_str::<Note>(&notes[0].1)?.reading,
        Reading::JoinedAfterScoring { points: 1 }
    );
    let input: String = db.conn.query_row(
        "SELECT input FROM graph_input WHERE output=?1",
        [&notes[0].0],
        |r| r.get(0),
    )?;
    assert_eq!(input, before[0].0);
    // A note this build cannot read is still a note for that result.
    db.conn.execute(
        "UPDATE graph_record SET body=json_set(body,'$.artifact.data','{\"later\":true}') WHERE id=?1",
        [&notes[0].0],
    )?;
    db.write_manifest(
        1,
        Change::Join {
            left: &groups[4],
            right: &groups[0],
            bridge: None,
        },
    )?;
    assert_eq!(stored(&db, NOTE)?.len(), 1);
    db.forget_session("support")?;
    assert!(stored(&db, NOTE)?.is_empty());
    assert!(stored(&db, SCORE)?.is_empty());
    Ok(())
}

#[test]
fn future_data_in_either_enum_leaves_the_score_without_a_verdict() -> Result<()> {
    let dir = TestDir::new("score-wire");
    let mut db = fixture(&dir)?;
    db.write_manifest(1, Change::First(&sample(1)))?;
    freeze(&mut db, "tile-0")?;
    let mut data: serde_json::Value = serde_json::from_str(&stored(&db, SCORE)?[0].1)?;
    let future = serde_json::json!({"later": {"count": 7}});
    for variant in [future.clone(), serde_json::json!({"inconclusive":future})] {
        data["verdict"] = variant;
        let score: Score = serde_json::from_value(data.clone())?;
        assert_eq!(score.verdict, None);
        assert_eq!(score.test.points, 1);
    }
    Ok(())
}

#[test]
fn the_floor_uses_current_points_and_forgets_on_that_side_only() -> Result<()> {
    for forgotten in ["tile-149", "tile-0"] {
        let dir = TestDir::new("score-floor");
        let mut db = fixture(&dir)?;
        let groups = sample(150);
        db.write_manifest(1, Change::First(&groups))?;
        let mut c = candidate(&mut db, "support")?;
        let points: Vec<_> = groups[120..]
            .iter()
            .map(|g| forecast(&g.sessions[0].id))
            .collect();
        db.write_predictions(1, Test, &c.concept, 0.5, &points)?;
        db.forget_session(forgotten)?;
        let outcomes: Vec<_> = points
            .iter()
            .filter(|p| p.session != forgotten)
            .enumerate()
            .map(|(i, p)| Outcome {
                session: p.session,
                success: i < 4,
            })
            .collect();
        c.train.points = if forgotten == "tile-0" { 89 } else { 90 };
        let results = db.score_generation(1, &[c], &outcomes)?;
        let (floor, count) = if forgotten == "tile-0" {
            (Floor::TrainPoints, 89)
        } else {
            (Floor::TestPoints, 29)
        };
        assert_eq!(
            score(&results[0]).verdict,
            Some(Verdict::Inconclusive(Reading::UnderFloorAfterForget {
                floor,
                count
            }))
        );
    }
    Ok(())
}

#[test]
fn a_failed_second_result_rolls_back_the_first_and_the_state() -> Result<()> {
    let dir = TestDir::new("score-atomic");
    let mut db = fixture(&dir)?;
    db.write_manifest(1, Change::First(&sample(1)))?;
    let family = [candidate(&mut db, "a")?, candidate(&mut db, "b")?];
    for c in &family {
        db.write_predictions(1, Test, &c.concept, 0.5, &[forecast("tile-0")])?;
    }
    db.conn.execute_batch(
        "CREATE TEMP TRIGGER refuse_second BEFORE INSERT ON graph_record
        WHEN EXISTS(SELECT 1 FROM graph_record WHERE json_extract(body,'$.artifact.kind')='score')
        BEGIN SELECT RAISE(ABORT,'second score'); END;",
    )?;
    let outcomes = [Outcome {
        session: "tile-0",
        success: true,
    }];
    assert!(db.score_generation(1, &family, &outcomes).is_err());
    assert!(stored(&db, SCORE)?.is_empty());
    assert_eq!(current(&db.conn, 1)?, "predicted");
    db.conn.execute_batch("DROP TRIGGER refuse_second")?;
    db.score_generation(1, &family, &outcomes)?;
    db.forget_session("a")?;
    assert!(stored(&db, SCORE)?.is_empty());
    assert_eq!(stored(&db, PREDICTION)?.len(), 1);
    Ok(())
}

#[test]
fn no_point_left_means_no_source_for_a_result() -> Result<()> {
    let dir = TestDir::new("score-empty");
    let mut db = fixture(&dir)?;
    db.write_manifest(1, Change::First(&sample(1)))?;
    let c = predict_one(&mut db, "tile-0")?;
    db.forget_session("tile-0")?;
    let result = db.score_generation(1, &[c], &[])?;
    assert!(matches!(
        result.as_slice(),
        [Evaluation::Void(Reading::UnderFloorAfterForget {
            floor: Floor::TestPoints,
            count: 0
        })]
    ));
    assert!(stored(&db, SCORE)?.is_empty());
    db.write_manifest(2, Change::Next { groups: &[] })?;
    Ok(())
}

#[test]
fn frozen_rates_and_absent_directions_survive_validation_and_test() -> Result<()> {
    let dir = TestDir::new("score-rates");
    let mut db = fixture(&dir)?;
    db.write_manifest(1, Change::First(&sample(10)))?;
    let mut c = candidate(&mut db, "a")?;
    db.write_predictions(1, Validation, &c.concept, 0.5, &[forecast("tile-7")])?;
    let mut f = forecast("tile-8");
    assert!(db
        .write_predictions(1, Test, &c.concept, 0.4, &[f])
        .is_err());
    f = forecast("tile-8");
    f.forecast = 0.8;
    assert!(db
        .write_predictions(1, Test, &c.concept, 0.5, &[f])
        .is_err());
    let mut abstain = Forecast {
        session: "tile-8",
        forecast: 0.9,
        matched: false,
    };
    assert!(db
        .write_predictions(1, Test, &c.concept, 0.5, std::slice::from_ref(&abstain))
        .is_err());
    abstain.forecast = 0.5;
    db.write_predictions(1, Test, &c.concept, 0.5, &[abstain])?;
    c.test_tools = 0;
    let result = db.score_generation(
        1,
        &[c],
        &[Outcome {
            session: "tile-8",
            success: true,
        }],
    )?;
    let s = score(&result[0]);
    assert_eq!((s.test.matches, s.p, s.adjusted_p), (0, None, None));
    assert_eq!(
        s.verdict,
        Some(Verdict::Inconclusive(Reading::UnderFloor {
            floor: Floor::TestPoints,
            count: 1
        }))
    );
    Ok(())
}

#[test]
fn only_a_concept_node_can_be_forecast_for() -> Result<()> {
    let dir = TestDir::new("score-kind");
    let mut db = fixture(&dir)?;
    let mut groups = sample(5);
    groups[4].point = Some(0);
    db.write_manifest(1, Change::First(&groups))?;
    let other = candidate_of(&mut db, "support", NodeKind::Episode)?;
    let refused = db.write_predictions(1, Test, &other.concept, 0.5, &[forecast("tile-4")]);
    assert!(refused.is_err());
    assert!(stored(&db, PREDICTION)?.is_empty());
    Ok(())
}
