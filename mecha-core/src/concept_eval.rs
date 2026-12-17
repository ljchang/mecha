//! Evaluation arithmetic for version 1 of CONCEPT-EVAL-DESIGN.md.
//!
//! All thresholds here are the author's proposals. The owner has yet to rule.
//! The caller freezes both rates on train and supplies independent points in
//! a stable order, so a reported seed reproduces the interval.

use crate::sample;
use serde::{Deserialize, Serialize};

/// §4 Floors on the sides, test points.
pub const MIN_TEST_POINTS: usize = 30;
/// §4 Floors on the sides, test points of each outcome.
pub const MIN_EACH_OUTCOME: usize = 5;
/// §4 Floors on the sides, train points.
pub const MIN_TRAIN_POINTS: usize = 90;
/// §4 Minimum train support. The row's second half, three floor groups
/// where any support is tainted, is about provenance and is the caller's.
pub const MIN_TRAIN_MATCHES: usize = 8;
/// §4 Minimum coverage, one match per this many train points.
pub const COVERAGE_DENOMINATOR: usize = 10;
/// §4 Held-out matches.
pub const MIN_TEST_MATCHES: usize = 8;
/// §4 Smallest gain worth having.
pub const MIN_GAIN: f64 = 0.04;
/// §4 Selection budget, cost per part from §3.
pub const PART_COST: f64 = 0.002;
/// §4 Selection budget, maximum structure cost from §3.
pub const MAX_COST: f64 = 0.01;
/// §4 Search bounds, roles per pattern.
pub const MAX_ROLES: usize = 6;
/// §4 Search bounds, constraints per pattern.
pub const MAX_CONSTRAINTS: usize = 6;
/// §4 Search bounds, nesting depth.
pub const MAX_DEPTH: usize = 1;
/// §4 Search bounds, candidates scored on train per generation.
pub const MAX_CANDIDATES: usize = 200;
/// §4 Selection budget, concepts sent to test.
pub const SELECTION_BUDGET: usize = 5;
/// §4 Correction for several candidates.
pub const FAMILY_LEVEL: f64 = 0.05;
/// §4 How uncertainty is stated, bootstrap draws of a whole side.
pub const RESAMPLES: usize = 10_000;
/// §4 How uncertainty is stated, central interval in percent.
pub const INTERVAL_PERCENT: usize = 90;
/// §4 Shadow rate, cumulative valid matches at each look (§6).
pub const SHADOW_LOOKS: [usize; 3] = [20, 40, 60];
/// §4 Shadow rate, level at each look (§6).
pub const SHADOW_LEVEL: f64 = FAMILY_LEVEL / SHADOW_LOOKS.len() as f64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("inconsistent counts")]
    InvalidCounts,
    #[error("probability outside [0, 1]")]
    InvalidProbability,
    #[error("gain or paired difference outside [-1, 1]")]
    InvalidDifference,
    #[error("no points on the side")]
    EmptySide,
    #[error("draw count exceeds the index range")]
    TooManyDraws,
    #[error("gain reached the threshold without an adjusted p-value")]
    MissingPValue,
}

pub(crate) fn probability(p: f64) -> Result<(), Error> {
    if (0.0..=1.0).contains(&p) {
        Ok(())
    } else {
        Err(Error::InvalidProbability)
    }
}

fn check_difference(d: f64) -> Result<(), Error> {
    if (-1.0..=1.0).contains(&d) {
        Ok(())
    } else {
        Err(Error::InvalidDifference)
    }
}

/// Smooth both train rates alike (§3), adding one of each outcome.
pub fn smoothed_rate(successes: usize, points: usize) -> Result<f64, Error> {
    if successes > points {
        return Err(Error::InvalidCounts);
    }
    Ok((successes as f64 + 1.0) / (points as f64 + 2.0))
}

/// One matched point's reduction in squared error (§3). An abstention
/// uses the baseline as its forecast and contributes exactly zero.
pub fn difference(base: f64, forecast: f64, success: bool) -> Result<f64, Error> {
    probability(base)?;
    probability(forecast)?;
    let outcome = f64::from(success);
    Ok((base - outcome).powi(2) - (forecast - outcome).powi(2))
}

/// Count successes among matches only, but divide by the whole side (§3).
/// An abstention still occupies a point on that side.
pub fn gain(
    base: f64,
    forecast: f64,
    successes: usize,
    matches: usize,
    points: usize,
) -> Result<f64, Error> {
    if successes > matches || matches > points {
        return Err(Error::InvalidCounts);
    }
    if points == 0 {
        return Err(Error::EmptySide);
    }
    let wins = successes as f64 * difference(base, forecast, true)?;
    let losses = (matches - successes) as f64 * difference(base, forecast, false)?;
    Ok((wins + losses) / points as f64)
}

/// Cap the cost (§3) so even the largest pattern pays at most a quarter
/// of the smallest gain worth having.
pub fn structure_cost(roles: usize, constraints: usize, nested: usize) -> f64 {
    let parts = roles.saturating_add(constraints).saturating_add(nested);
    (parts as f64 * PART_COST).min(MAX_COST)
}

/// Charge for structure on validation (§4). The held-out verdict uses raw gain.
pub fn selection_score(
    validation_gain: f64,
    roles: usize,
    constraints: usize,
    nested: usize,
) -> Result<f64, Error> {
    check_difference(validation_gain)?;
    Ok(validation_gain - structure_cost(roles, constraints, nested))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExactTest {
    NoMatches,
    NoForecast,
    PValue(f64),
}

/// Count outcomes in the forecast's direction (§4). These are failures
/// when the forecast is lower, so both directions use an inclusive upper tail.
pub fn exact_test(
    base: f64,
    forecast: f64,
    matches: usize,
    in_favor: usize,
) -> Result<ExactTest, Error> {
    probability(base)?;
    probability(forecast)?;
    if in_favor > matches {
        return Err(Error::InvalidCounts);
    }
    if matches == 0 {
        return Ok(ExactTest::NoMatches);
    }
    if forecast == base {
        return Ok(ExactTest::NoForecast);
    }
    let rate = if forecast > base {
        (base + forecast) / 2.0
    } else {
        ((1.0 - base) + (1.0 - forecast)) / 2.0
    };
    Ok(ExactTest::PValue(binomial_tail(matches, in_favor, rate)))
}

// Start at the mode with relative mass one and walk out in both directions.
// Adjacent log masses differ by the log of their binomial ratio. This keeps
// even a distant tail independent of overflow in the central coefficient
// and of cancellation from subtracting a probability close to one.
fn binomial_tail(m: usize, k: usize, p: f64) -> f64 {
    if k == 0 || p == 1.0 {
        return 1.0;
    }
    if p == 0.0 {
        return 0.0;
    }
    let mode = (((m as f64 + 1.0) * p) as usize).min(m);
    let log_odds = p.ln() - (-p).ln_1p();
    let mut total = 1.0;
    let mut tail = f64::from(mode >= k);
    let mut log_mass = 0.0;
    for j in mode..m {
        log_mass += ((m - j) as f64 / (j + 1) as f64).ln() + log_odds;
        let mass = log_mass.exp();
        if mass == 0.0 {
            break;
        }
        total += mass;
        if j + 1 >= k {
            tail += mass;
        }
    }
    log_mass = 0.0;
    for j in (1..=mode).rev() {
        log_mass += (j as f64 / (m - j + 1) as f64).ln() - log_odds;
        let mass = log_mass.exp();
        if mass == 0.0 {
            break;
        }
        total += mass;
        if j > k {
            tail += mass;
        }
    }
    tail / total
}

/// Adjust the entire tested family before comparing to FAMILY_LEVEL (§4).
/// A later rank must clear every earlier rank, hence the running maximum.
pub fn holm(values: &[f64]) -> Result<Vec<f64>, Error> {
    for &p in values {
        probability(p)?;
    }
    let mut order: Vec<_> = (0..values.len()).collect();
    order.sort_unstable_by(|&i, &j| values[i].total_cmp(&values[j]));
    let mut adjusted = vec![0.0; values.len()];
    let mut largest = 0.0_f64;
    for (rank, i) in order.into_iter().enumerate() {
        largest = largest.max(values[i] * (values.len() - rank) as f64);
        adjusted[i] = largest.min(1.0);
    }
    Ok(adjusted)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Interval {
    pub lower: f64,
    pub upper: f64,
    pub seed: u64,
}

/// Resample one difference per point, including a zero per abstention (§4).
/// Use nearest ranks for both percentiles, counting from one.
pub fn bootstrap(differences: &[f64], seed: u64) -> Result<Interval, Error> {
    let n = differences.len();
    if n == 0 {
        return Err(Error::EmptySide);
    }
    for &d in differences {
        check_difference(d)?;
    }
    let draws = n.checked_mul(RESAMPLES).ok_or(Error::TooManyDraws)?;
    let mut indices = sample::with_replacement(n, seed, draws);
    let mut means = Vec::with_capacity(RESAMPLES);
    for _ in 0..RESAMPLES {
        let sum: f64 = indices.by_ref().take(n).map(|i| differences[i]).sum();
        means.push(sum / n as f64);
    }
    means.sort_unstable_by(f64::total_cmp);
    // Both are public constants one edit from a panic below: a rank of
    // zero has no element before it.
    const { assert!(RESAMPLES * (100 - INTERVAL_PERCENT) / 200 >= 1) };
    let outside = RESAMPLES * (100 - INTERVAL_PERCENT) / 200;
    Ok(Interval {
        lower: means[outside - 1],
        upper: means[RESAMPLES - outside - 1],
        seed,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Floor {
    TrainPoints,
    TestPoints,
    TestSuccesses,
    TestFailures,
    TrainMatches,
    TrainCoverage,
    #[serde(other)]
    Unknown,
}

/// Evidence behind a §7 reading. A count of points always refers to the
/// side that was read, even if it has since lost points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reading {
    UnderFloor {
        floor: Floor,
        count: usize,
    },
    TooFewMatches {
        matches: usize,
    },
    OneOutcome {
        train_matches: usize,
        test_matches: usize,
    },
    OneTool {
        matches: usize,
        mined_tools: usize,
    },
    AboveLevel {
        matches: usize,
    },
    IntervalReachesGain {
        points: usize,
    },
    /// Step 5b identifies a floor crossed by forgetting and supplies the
    /// remaining count. The arithmetic alone cannot tell why it fell.
    UnderFloorAfterForget {
        floor: Floor,
        count: usize,
    },
    /// Step 5b marks the frozen score with this count, keeping its state (§2).
    JoinedAfterScoring {
        points: usize,
    },
    /// Step 5b voids the generation if any read outcome lacked its record.
    MissingPrediction {
        points: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Tested,
    Rejected,
    Inconclusive(Reading),
    /// Catches an unknown tag only when it carries nothing. A later variant
    /// with data, here or in `Reading`, fails the whole record on load, so
    /// the step that first stores a verdict must wrap it (an optional
    /// field, or an untagged catch-all) and not rely on this.
    #[serde(other)]
    Unknown,
}

/// Counts for one side. Successes here are among matches alone.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Side {
    pub points: usize,
    pub matches: usize,
    pub matched_successes: usize,
}

impl Side {
    fn valid(self) -> bool {
        self.matched_successes <= self.matches && self.matches <= self.points
    }
}

/// One concept after family correction. The caller counts distinct tools
/// at mining and among test matches, and all successes across the test side.
#[derive(Debug, Clone, Copy)]
pub struct TestFacts {
    pub train: Side,
    pub test: Side,
    pub test_successes: usize,
    pub mined_tools: usize,
    pub test_tools: usize,
    pub gain: f64,
    pub interval_upper: f64,
    /// Absent for an exact test with no matches or no direction.
    pub adjusted_p: Option<f64>,
}

// Match the allowance in concept-eval-power.py::found at both gain
// comparisons. Use the stated levels and strict shadow sign without slack.
fn reaches_gain(value: f64) -> bool {
    value >= MIN_GAIN - 1e-12
}

// §5 measures these three conditions alone. Keep them in the verdict's
// path so the power calculation tests the same rule that will run.
fn meets_test(matches: usize, gain: f64, adjusted_p: f64) -> bool {
    matches >= MIN_TEST_MATCHES && reaches_gain(gain) && adjusted_p <= FAMILY_LEVEL
}

/// Decide once on the test side (§4, §7). Check counts before scores so
/// weak evidence can neither admit a concept nor reject it for low gain.
pub fn verdict(facts: TestFacts) -> Result<Verdict, Error> {
    use Reading::*;
    use Verdict::*;

    let TestFacts {
        train,
        test,
        test_successes,
        mined_tools,
        test_tools,
        gain,
        interval_upper,
        adjusted_p,
    } = facts;
    if !train.valid()
        || !test.valid()
        || test_successes > test.points
        || test.matched_successes > test_successes
        || test.matches - test.matched_successes > test.points - test_successes
        || test_tools > test.matches
        || (test_tools == 0) != (test.matches == 0)
        || mined_tools == 0
    {
        return Err(Error::InvalidCounts);
    }
    check_difference(gain)?;
    check_difference(interval_upper)?;
    if let Some(p) = adjusted_p {
        probability(p)?;
    }

    // First applicable reading wins in §7 order. Within floors check
    // train size, test size, successes, failures, train support, coverage.
    // Then check test support, one outcome, one tool, and finally scores.
    for (floor, count, minimum) in [
        (Floor::TrainPoints, train.points, MIN_TRAIN_POINTS),
        (Floor::TestPoints, test.points, MIN_TEST_POINTS),
        (Floor::TestSuccesses, test_successes, MIN_EACH_OUTCOME),
        (
            Floor::TestFailures,
            test.points - test_successes,
            MIN_EACH_OUTCOME,
        ),
        (Floor::TrainMatches, train.matches, MIN_TRAIN_MATCHES),
        (
            Floor::TrainCoverage,
            train.matches,
            train.points.div_ceil(COVERAGE_DENOMINATOR),
        ),
    ] {
        if count < minimum {
            return Ok(Inconclusive(UnderFloor { floor, count }));
        }
    }
    if test.matches < MIN_TEST_MATCHES {
        return Ok(Inconclusive(TooFewMatches {
            matches: test.matches,
        }));
    }
    if (test.matched_successes == 0 && train.matched_successes == 0)
        || (test.matched_successes == test.matches && train.matched_successes == train.matches)
    {
        return Ok(Inconclusive(OneOutcome {
            train_matches: train.matches,
            test_matches: test.matches,
        }));
    }
    if mined_tools > 1 && test_tools == 1 {
        return Ok(Inconclusive(OneTool {
            matches: test.matches,
            mined_tools,
        }));
    }
    if !reaches_gain(gain) {
        return Ok(if reaches_gain(interval_upper) {
            Inconclusive(IntervalReachesGain {
                points: test.points,
            })
        } else {
            Rejected
        });
    }
    let p = adjusted_p.ok_or(Error::MissingPValue)?;
    if !meets_test(test.matches, gain, p) {
        return Ok(Inconclusive(AboveLevel {
            matches: test.matches,
        }));
    }
    // Gain and significance both passed. If the interval still ends under
    // the threshold, §4's rejection rule wins over its Tested rule. (With
    // the p-value above the level the reading above already returned.)
    Ok(if reaches_gain(interval_upper) {
        Tested
    } else {
        Rejected
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shadow {
    /// No look has admitted and a later look remains.
    Continue,
    /// Admitted at the look this many matches in.
    Admit {
        look: usize,
    },
    ReturnToCandidate,
}

/// Read the three looks of §6 over the valid shadow matches in the order
/// their logs were written, `true` where the outcome went the forecast's
/// way (a failure, for a lower forecast).
///
/// The gate takes the matches and not a running count. Validity is settled
/// after the fact, so a count can step from 19 to 21 in one sweep; a gate
/// asked "is 21 a look" would say no, and a concept could pass 60 with
/// every look unread. Each look is the first 20, 40 and 60 matches, so a
/// look is the same reading whenever it is asked and none can be skipped.
pub fn shadow_gate(base: f64, forecast: f64, in_favor: &[bool]) -> Result<Shadow, Error> {
    probability(base)?;
    probability(forecast)?;
    for look in SHADOW_LOOKS {
        let Some(read) = in_favor.get(..look) else {
            return Ok(Shadow::Continue);
        };
        let way = read.iter().filter(|&&w| w).count();
        let successes = if forecast > base { way } else { look - way };
        let mean = gain(base, forecast, successes, look, look)?;
        let test = exact_test(base, forecast, look, way)?;
        if mean > 0.0 && matches!(test, ExactTest::PValue(p) if p <= SHADOW_LEVEL) {
            return Ok(Shadow::Admit { look });
        }
    }
    // A miss at the last look decides it (§6): there is no later look.
    Ok(Shadow::ReturnToCandidate)
}

#[cfg(test)]
#[path = "concept_eval_tests.rs"]
mod tests;
