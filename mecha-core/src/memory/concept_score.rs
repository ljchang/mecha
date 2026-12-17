//! Freeze a forecast before reading outcomes, and spend each test side
//! once, including a void one (CONCEPT-EVAL-DESIGN §§2, 3, 4 and 7).

use super::*;
use crate::concept_eval::{self as eval, ExactTest, Floor, Reading, Side, TestFacts, Verdict};

const PREDICTION: &str = "concept-prediction-v1";
const SCORE: &str = "concept-score-v1";
const NOTE: &str = "concept-score-join-v1";

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub(crate) struct Concept {
    pub reference: GraphRef,
    pub version: u64,
}

pub(crate) struct Forecast<'a> {
    pub session: &'a str,
    pub matched: bool,
    pub forecast: f64,
}

#[derive(Serialize, Deserialize)]
struct Prediction {
    generation: u64,
    side: Assignment,
    concept: Concept,
    matched: bool,
    // Keep the exact frozen rates. A decimal round trip can move the
    // last bit across a threshold or make two equal forecasts disagree.
    forecast_bits: u64,
    baseline_bits: u64,
}

struct Stored {
    id: GraphRef,
    prediction: Prediction,
}

type Predictions = BTreeMap<Concept, BTreeMap<String, Stored>>;

// Check both links before relying on a prediction. A shared artifact
// kind alone says nothing about who wrote it or what it depends on.
fn predictions(conn: &Connection, generation: u64, rows: &Index) -> Result<Predictions> {
    let mut stmt = conn.prepare(
        "SELECT id,source,json_extract(body,'$.artifact.data'),inputs
         FROM graph_record WHERE json_extract(body,'$.artifact.kind')='prediction'
         AND json_extract(evidence,'$.locator')=?1",
    )?;
    let mut records = stmt.query([PREDICTION])?;
    let mut out = Predictions::new();
    let mut links =
        conn.prepare("SELECT count(*) FROM graph_input WHERE output=?1 AND input IN (?2,?3)")?;
    while let Some(record) = records.next()? {
        let data: String = record.get(2)?;
        let p: Prediction = serde_json::from_str(&data)?;
        if p.generation != generation {
            continue;
        }
        let id: String = record.get(0)?;
        let key: String = record.get(1)?;
        let row = rows.get(&key).context("prediction without manifest")?;
        let count: i64 = links.query_row([&id, &row.id, &p.concept.reference.0], |r| r.get(0))?;
        ensure!(
            row.row.assignment == p.side && record.get::<_, i64>(3)? == 2 && count == 2,
            "invalid prediction inputs"
        );
        let prior = out.entry(p.concept.clone()).or_default().insert(
            key,
            Stored {
                id: GraphRef(id),
                prediction: p,
            },
        );
        ensure!(prior.is_none(), "duplicate prediction");
    }
    Ok(out)
}

impl Memory {
    pub(crate) fn write_predictions(
        &mut self,
        generation: u64,
        side: Assignment,
        concept: &Concept,
        baseline: f64,
        points: &[Forecast<'_>],
    ) -> Result<()> {
        ensure!(
            matches!(side, Train | Validation | Test),
            "expected an evaluation side"
        );
        ensure!(!points.is_empty(), "empty prediction batch");
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(task::version(&tx)? == 11, "predictions require schema v11");
        task::require_live(&tx)?;
        let state = current(&tx, generation)?;
        ensure!(side != Test || state != "scored", "test already scored");
        ensure!(
            node_kind(&tx, &concept.reference)? == NodeKind::Concept,
            "expected a concept node"
        );
        let rows = load(&tx, generation, None)?;
        let existing = predictions(&tx, generation, &rows)?;
        let mut matched = None;
        let mut origins = BTreeSet::new();
        let mut selected = Vec::new();
        // One baseline per generation and one matched rate per version
        // across validation and test (§3). Train folds may differ.
        for (other, records) in &existing {
            let mut test_count = 0;
            for (key, stored) in records {
                let p = &stored.prediction;
                if side == Test && p.side == Test {
                    test_count += 1;
                }
                if p.side != Train && side != Train {
                    ensure!(
                        f64::from_bits(p.baseline_bits) == baseline,
                        "baseline changed"
                    );
                    if other == concept && p.matched {
                        matched = Some(f64::from_bits(p.forecast_bits));
                    }
                }
                if other == concept && p.side == side {
                    origins.insert(rows[key].row.ordinal);
                }
            }
            // Write each version in one batch. Scoring reads one list of
            // outcomes, so every version must cover the same sessions (§3).
            if test_count > 0 {
                ensure!(other != concept, "test predictions already written");
                ensure!(test_count == points.len(), "different test point set");
                selected.push(records);
            }
        }
        if side == Test {
            // Losing the last forecast cannot reopen a frozen test set.
            ensure!(
                state == "cut" || !selected.is_empty(),
                "no test points left"
            );
            ensure!(
                selected.len() < eval::SELECTION_BUDGET,
                "too many test concepts"
            );
        }
        eval::probability(baseline)?;
        for point in points {
            let key = digest(&self.instance, point.session)?;
            let row = rows.get(&key).context("missing manifest row")?;
            ensure!(row.row.assignment == side, "wrong prediction side");
            ensure!(origins.insert(row.row.ordinal), "origin already predicted");
            ensure!(
                selected.iter().all(|records| records.contains_key(&key)),
                "different test point set"
            );
            eval::probability(point.forecast)?;
            if !point.matched {
                ensure!(
                    point.forecast == baseline,
                    "abstention differs from baseline"
                );
            } else if side != Train {
                ensure!(
                    *matched.get_or_insert(point.forecast) == point.forecast,
                    "forecast changed"
                );
            }
            let prediction = Prediction {
                generation,
                side,
                concept: concept.clone(),
                matched: point.matched,
                baseline_bits: baseline.to_bits(),
                forecast_bits: point.forecast.to_bits(),
            };
            artifact(
                &tx,
                &self.instance,
                point.session,
                &[concept.reference.clone(), GraphRef(row.id.clone())],
                Artifact::Prediction,
                PREDICTION,
                &prediction,
            )?;
        }
        if side == Test && state == "cut" {
            tx.execute(
                "UPDATE graph_generation SET state='predicted' WHERE generation=?1",
                [i64::try_from(generation)?],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

pub(crate) struct Candidate {
    pub concept: Concept,
    pub train: Side,
    pub mined_tools: usize,
    pub test_tools: usize,
}

pub(crate) struct Outcome<'a> {
    pub session: &'a str,
    pub success: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Score {
    pub generation: u64,
    pub concept: Concept,
    pub test: Side,
    pub gain: f64,
    pub p: Option<f64>,
    pub adjusted_p: Option<f64>,
    pub interval: eval::Interval,
    #[serde(default, deserialize_with = "read_verdict")]
    pub verdict: Option<Verdict>,
}

// Decode the field separately. A future tag carrying data in either
// enum cannot confer a verdict or hide the rest of the measurement.
fn read_verdict<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Verdict>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?)
        .ok()
        .filter(|v| *v != Verdict::Unknown))
}

#[derive(Debug)]
pub(crate) enum Evaluation {
    Scored(Score),
    Void(Reading),
}

struct Loss {
    train: bool,
    test: bool,
}

impl Loss {
    fn apply(&self, verdict: Verdict) -> Verdict {
        if let Verdict::Inconclusive(Reading::UnderFloor { floor, count }) = verdict {
            let lost = match floor {
                Floor::TrainPoints | Floor::TrainMatches | Floor::TrainCoverage => self.train,
                Floor::TestPoints | Floor::TestSuccesses | Floor::TestFailures => self.test,
                Floor::Unknown => false,
            };
            if lost {
                return Verdict::Inconclusive(Reading::UnderFloorAfterForget { floor, count });
            }
        }
        verdict
    }
}

// The ordered map gives every bootstrap the same order of points even
// when the caller lists them differently. The seed is the first eight
// SHA-256 bytes of the generation, revision id and concept version.
fn measure(
    generation: u64,
    concept: &Concept,
    points: &BTreeMap<String, &Outcome<'_>>,
    records: &BTreeMap<String, Stored>,
) -> Result<Score> {
    let hash = Sha256::new()
        .chain_update(generation.to_be_bytes())
        .chain_update(&concept.reference.0)
        .chain_update(concept.version.to_be_bytes())
        .finalize();
    let seed = u64::from_be_bytes(hash[..8].try_into()?);
    let mut test = Side {
        points: points.len(),
        matches: 0,
        matched_successes: 0,
    };
    let mut differences = Vec::with_capacity(points.len());
    let mut baseline = None;
    let mut rate = None;
    for (key, outcome) in points {
        let p = &records[key].prediction;
        let b = f64::from_bits(p.baseline_bits);
        let f = f64::from_bits(p.forecast_bits);
        ensure!(*baseline.get_or_insert(b) == b, "inconsistent baseline");
        if p.matched {
            ensure!(*rate.get_or_insert(f) == f, "inconsistent forecast");
            test.matches += 1;
            test.matched_successes += usize::from(outcome.success);
        } else {
            ensure!(f == b, "invalid abstention");
        }
        differences.push(eval::difference(b, f, outcome.success)?);
    }
    let b = baseline.context("no test points")?;
    let f = rate.unwrap_or(b);
    let way = if f > b {
        test.matched_successes
    } else {
        test.matches - test.matched_successes
    };
    let p = match eval::exact_test(b, f, test.matches, way)? {
        ExactTest::PValue(p) => Some(p),
        ExactTest::NoMatches | ExactTest::NoForecast => None,
    };
    Ok(Score {
        generation,
        concept: concept.clone(),
        test,
        gain: eval::gain(b, f, test.matched_successes, test.matches, test.points)?,
        p,
        adjusted_p: None,
        interval: eval::bootstrap(&differences, seed)?,
        verdict: None,
    })
}

impl Memory {
    /// Score the whole family in caller order. Check coverage before
    /// consulting any success flag. A missing forecast spends the test
    /// just as surely as a published measurement (§7).
    pub(crate) fn score_generation(
        &mut self,
        generation: u64,
        candidates: &[Candidate],
        outcomes: &[Outcome<'_>],
    ) -> Result<Vec<Evaluation>> {
        ensure!(
            (1..=eval::SELECTION_BUDGET).contains(&candidates.len()),
            "invalid test family size"
        );
        let family: BTreeSet<_> = candidates.iter().map(|c| &c.concept).collect();
        ensure!(
            family.len() == candidates.len(),
            "duplicate concept version"
        );
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(task::version(&tx)? == 11, "score requires schema v11");
        task::require_live(&tx)?;
        ensure!(
            current(&tx, generation)? == "predicted",
            "test is not awaiting outcomes"
        );
        let loss = tx.query_row(
            "SELECT lost_train,lost_test FROM graph_generation WHERE generation=?1",
            [i64::try_from(generation)?],
            |r| {
                Ok(Loss {
                    train: r.get(0)?,
                    test: r.get(1)?,
                })
            },
        )?;
        let rows = load(&tx, generation, None)?;
        let mut records = predictions(&tx, generation, &rows)?;
        records.retain(|_, group| {
            group.retain(|_, s| s.prediction.side == Test);
            !group.is_empty()
        });
        let mut points = BTreeMap::new();
        for outcome in outcomes {
            ensure!(
                points
                    .insert(digest(&self.instance, outcome.session)?, outcome)
                    .is_none(),
                "duplicate outcome"
            );
        }
        let missing = points
            .keys()
            .filter(|key| {
                family
                    .iter()
                    .any(|c| records.get(*c).is_none_or(|r| !r.contains_key(*key)))
            })
            .count();
        tx.execute(
            "UPDATE graph_generation SET state='scored' WHERE generation=?1",
            [i64::try_from(generation)?],
        )?;
        if missing > 0 {
            tx.commit()?;
            return Ok(candidates
                .iter()
                .map(|_| Evaluation::Void(Reading::MissingPrediction { points: missing }))
                .collect());
        }
        // Do not let a caller select a smaller family or drop inconvenient
        // outcomes. A forgotten point has already lost all its forecasts.
        ensure!(
            records.keys().all(|c| family.contains(c))
                && records.values().all(|r| r.len() == points.len()),
            "incomplete test side"
        );
        // If every forecast went away, there is no contributing source
        // for a graph result and no sample for a gain or interval (§7).
        let Some(first) = points.values().next() else {
            let reading = if loss.test {
                Reading::UnderFloorAfterForget {
                    floor: Floor::TestPoints,
                    count: 0,
                }
            } else {
                Reading::UnderFloor {
                    floor: Floor::TestPoints,
                    count: 0,
                }
            };
            tx.commit()?;
            return Ok(candidates
                .iter()
                .map(|_| Evaluation::Void(reading))
                .collect());
        };
        let mut origins = BTreeSet::new();
        for key in points.keys() {
            ensure!(
                origins.insert(rows[key].row.ordinal),
                "duplicate test origin"
            );
        }
        let scores = candidates
            .iter()
            .map(|c| measure(generation, &c.concept, &points, &records[&c.concept]))
            .collect::<Result<Vec<_>>>()?;
        // A directionless member still costs one place in the family.
        // Keep its own p-value absent, as TestFacts requires.
        let adjusted = eval::holm(
            &scores
                .iter()
                .map(|s| s.p.unwrap_or(1.0))
                .collect::<Vec<_>>(),
        )?;
        let test_successes = outcomes.iter().filter(|o| o.success).count();
        // Holm reads the entire family. Forgetting any contributing
        // forecast must therefore take all the adjusted scores (§2).
        let inputs: Vec<_> = records
            .values()
            .flat_map(|r| r.values().map(|s| s.id.clone()))
            .collect();
        let mut results = Vec::new();
        for ((mut score, adjusted), c) in scores.into_iter().zip(adjusted).zip(candidates) {
            score.adjusted_p = score.p.map(|_| adjusted);
            let verdict = eval::verdict(TestFacts {
                train: c.train,
                test: score.test,
                test_successes,
                mined_tools: c.mined_tools,
                test_tools: c.test_tools,
                gain: score.gain,
                interval_upper: score.interval.upper,
                adjusted_p: score.adjusted_p,
            })?;
            score.verdict = Some(loss.apply(verdict));
            artifact(
                &tx,
                &self.instance,
                first.session,
                &inputs,
                Artifact::Score,
                SCORE,
                &score,
            )?;
            results.push(Evaluation::Scored(score));
        }
        tx.commit()?;
        Ok(results)
    }
}

// Follow the frozen rows, since the original point may have left
// the census. Each losing ordinal contributed at most one test point
// per score, even if several forecasts fed the correction (§§1, 2).
pub(super) fn mark_join(tx: &Transaction<'_>, rows: &Index, lost: Row) -> Result<()> {
    let mut stmt = tx.prepare(
        "SELECT DISTINCT r.id FROM graph_input m
         JOIN graph_record p ON p.id=m.output
         JOIN graph_input i ON i.input=p.id JOIN graph_record r ON r.id=i.output
         WHERE m.input=?1 AND json_extract(p.evidence,'$.locator')=?2
         AND json_extract(p.body,'$.artifact.kind')='prediction'
         AND json_extract(r.evidence,'$.locator')=?3
         AND json_extract(r.body,'$.artifact.kind')='score'",
    )?;
    let mut affected = BTreeMap::new();
    for row in rows.values().filter(|r| r.row == lost) {
        let ids = stmt.query_map([row.id.as_str(), PREDICTION, SCORE], |r| {
            r.get::<_, String>(0)
        })?;
        for id in ids {
            *affected.entry(id?).or_default() += 1;
        }
    }
    // One note per result and losing origin. A scored join of two test
    // groups leaves the manifest as it was, so the same join can be
    // asked for again after a crash; the note is what says it ran.
    let mut noted = tx.prepare(
        "SELECT json_extract(r.body,'$.artifact.data') FROM graph_input i
         JOIN graph_record r ON r.id=i.output
         WHERE i.input=?1 AND json_extract(r.evidence,'$.locator')=?2
         AND json_extract(r.body,'$.artifact.kind')='score_note'",
    )?;
    for (id, points) in affected {
        let mut seen = false;
        for data in noted.query_map([id.as_str(), NOTE], |r| r.get::<_, String>(0))? {
            // Read the number alone. A reading from a later build must
            // not hide the note, and a note that cannot be read is still
            // a note: unknown counts as already written.
            seen |=
                serde_json::from_str::<Noted>(&data?).map_or(true, |n| n.ordinal == lost.ordinal);
        }
        if seen {
            continue;
        }
        let data = serde_json::to_string(&Note {
            ordinal: lost.ordinal,
            reading: Reading::JoinedAfterScoring { points },
        })?;
        Memory::insert_score_note(tx, GraphRef(id), evidence(NOTE, &data), data)?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct Noted {
    ordinal: usize,
}

/// What a join after scoring leaves on a result: the origin that lost
/// its place, by its number in the generation, and the reading (§7).
#[derive(Serialize, Deserialize)]
pub(crate) struct Note {
    pub ordinal: usize,
    pub reading: Reading,
}

#[cfg(test)]
#[path = "concept_score_tests.rs"]
pub(super) mod tests;
