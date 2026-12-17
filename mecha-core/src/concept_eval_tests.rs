use super::*;

fn p_value(b: f64, f: f64, m: usize, way: usize) -> f64 {
    let ExactTest::PValue(p) = exact_test(b, f, m, way).unwrap() else {
        panic!("expected a directional test")
    };
    assert!((0.0..=1.0).contains(&p));
    p
}

// Use the coefficient directly for small sizes so the check is independent
// of the log recurrence under test.
fn pmf(k: usize, n: usize, p: f64) -> f64 {
    let choose = (1..=k).fold(1.0, |c, i| c * (n - i + 1) as f64 / i as f64);
    choose * p.powi(k as i32) * (1.0 - p).powi((n - k) as i32)
}

// Sum the §5 rule over matches, then successes, as in found. The other
// four p-values are one in the worst case for first place under Holm.
fn found(n: usize, cover: f64, b: f64, f: f64) -> [f64; 2] {
    let mut power = [0.0; 2];
    for m in 1..=n {
        for k in 0..=m {
            let way = if f > b { k } else { m - k };
            let p = p_value(b, f, m, way);
            let first = holm(&[p, 1.0, 1.0, 1.0, 1.0]).unwrap()[0];
            let observed = gain(b, f, k, m, n).unwrap();
            for (sum, adjusted) in power.iter_mut().zip([p, first]) {
                if meets_test(m, observed, adjusted) {
                    *sum += pmf(m, n, cover) * pmf(k, m, f);
                }
            }
        }
    }
    power
}

#[test]
fn power_matches_the_printed_table() {
    for (n, cover, b, f, expected) in [
        (30, 0.5, 0.5, 0.9, [47, 17]),
        (60, 0.5, 0.5, 0.9, [81, 55]),
        (60, 0.25, 0.5, 0.9, [45, 17]),
        (120, 0.5, 0.5, 0.8, [63, 54]),
        (60, 0.25, 0.75, 0.35, [37, 15]),
    ] {
        let actual = found(n, cover, b, f).map(|x| (100.0 * x).round() as usize);
        assert_eq!(actual, expected, "{n} {cover} {b} {f}");
    }
}

#[test]
fn exact_test_holds_its_level_at_the_midpoint() {
    // A sign-flip test passes 0.107 of the time at m = 20, b = 0.5,
    // f = 0.9. Equally likely signs do not give zero mean loss here.
    for (b, f) in [(0.5, 0.9), (0.5, 0.98), (0.75, 0.35), (0.3, 0.6)] {
        let mid = (b + f) / 2.0;
        for m in 8..=200 {
            let mut size = 0.0;
            for k in 0..=m {
                let way = if f > b { k } else { m - k };
                if p_value(b, f, m, way) <= 0.05 {
                    size += pmf(k, m, mid);
                }
            }
            assert!(size <= 0.05 + 1e-12, "{b} {f} {m} {size}");
        }
    }
}

#[test]
fn mean_changes_sign_at_the_midpoint_in_both_directions() {
    for (b, f) in [(0.5, 0.9), (0.75, 0.35), (0.2, 0.5)] {
        let mid = (b + f) / 2.0;
        let d1 = difference(b, f, true).unwrap();
        let d0 = difference(b, f, false).unwrap();
        let mean = |r: f64| r * d1 + (1.0 - r) * d0;
        assert!(mean(mid).abs() < 1e-15);
        assert!(mean(f) > 0.0 && mean(b) < 0.0);
        assert!((mean(f) - (f - b).powi(2)).abs() < 1e-15);
    }
}

#[test]
fn exact_tails_include_the_observed_outcome_and_keep_small_probabilities() {
    assert_eq!(exact_test(0.5, 0.9, 0, 0), Ok(ExactTest::NoMatches));
    assert_eq!(exact_test(0.5, 0.5, 8, 0), Ok(ExactTest::NoForecast));
    assert!((p_value(0.5, 0.9, 2, 1) - 0.91).abs() < 1e-14);
    assert!((p_value(0.75, 0.35, 2, 2) - 0.45_f64.powi(2)).abs() < 1e-14);
    let (never, always) = (0.0, 1.0);
    for (b, f) in [(0.5, 0.9), (0.75, 0.35), (never, always), (always, never)] {
        assert_eq!(p_value(b, f, 5000, 0), 1.0);
        let mut previous = 1.0;
        for way in [1, 2000, 2500, 3000, 3500, 4000, 4999, 5000] {
            let p = p_value(b, f, 5000, way);
            assert!(p <= previous);
            previous = p;
        }
    }
    let tiny = p_value(0.5, 0.9, 5000, 4000);
    assert!(tiny > 0.0 && tiny < 1e-40);
    assert!((p_value(0.5, 0.9, 5000, 3500) - 0.5).abs() < 0.01);
}

#[test]
fn gain_counts_abstentions_and_cost_is_only_for_selection() {
    assert_eq!(smoothed_rate(0, 0), Ok(0.5));
    assert_eq!(smoothed_rate(8, 8), Ok(0.9));
    assert_eq!(smoothed_rate(0, 8), Ok(0.1));
    assert_eq!(difference(0.4, 0.4, true), Ok(0.0));
    assert_eq!(gain(0.5, 0.9, 0, 0, 10), Ok(0.0));
    assert!((gain(0.5, 0.9, 9, 10, 40).unwrap() - 0.04).abs() < 1e-15);
    assert_eq!(structure_cost(0, 0, 0), 0.0);
    assert_eq!(structure_cost(1, 1, 1), 0.006);
    assert_eq!(structure_cost(6, 6, 1), 0.01);
    assert_eq!(structure_cost(usize::MAX, 1, 1), 0.01);
    assert_eq!(selection_score(0.04, 1, 2, 1), Ok(0.032));
}

#[test]
fn holm_preserves_input_order_and_never_drops_an_earlier_penalty() {
    // Sorted products are .05, .044, .06, .06, .6.
    let adjusted = holm(&[0.03, 0.011, 0.6, 0.01, 0.02]).unwrap();
    assert_eq!(adjusted, [0.06, 0.05, 0.6, 0.05, 0.06]);
    let sorted = holm(&[0.01, 0.011, 0.02, 0.03, 0.6]).unwrap();
    assert!(sorted.windows(2).all(|pair| pair[0] <= pair[1]));
    assert_eq!(holm(&[0.8, 0.8]).unwrap(), [1.0, 1.0]);
    assert_eq!(holm(&[0.03]).unwrap(), [0.03]);
    assert!(holm(&[]).unwrap().is_empty());
}

// `way` of the first `m` matches go the concept's way, the misses first, so
// an earlier look sees as few as the count allows.
fn log(m: usize, way: usize) -> Vec<bool> {
    (0..m).map(|i| i >= m - way).collect()
}

#[test]
fn shadow_admits_at_the_printed_counts_only_at_the_declared_looks() {
    use Shadow::*;
    for (b, f, counts) in [
        (0.5, 0.9, [19, 35, 50]),
        (0.5, 0.8, [18, 33, 48]),
        (0.75, 0.35, [15, 26, 36]),
    ] {
        for (m, need) in [20, 40, 60].into_iter().zip(counts) {
            assert_eq!(shadow_gate(b, f, &log(m, need)), Ok(Admit { look: m }));
            let miss = if m == 60 { ReturnToCandidate } else { Continue };
            assert_eq!(shadow_gate(b, f, &log(m, need - 1)), Ok(miss));
        }
    }
    // Between looks nothing new is read, however good the newest matches.
    for m in [0, 19] {
        assert_eq!(shadow_gate(0.5, 0.9, &log(m, m)), Ok(Continue));
    }
    let mut early = log(20, 18);
    early.extend([true; 19]);
    assert_eq!(shadow_gate(0.5, 0.9, &early), Ok(Continue));
    assert_eq!(shadow_gate(0.5, 0.5, &log(20, 20)), Ok(Continue));
    assert_eq!(shadow_gate(0.5, 0.5, &log(60, 60)), Ok(ReturnToCandidate));
}

#[test]
fn a_count_that_steps_over_a_look_still_reads_it() {
    use Shadow::*;
    // Validity is settled after the fact, so the caller can first ask at 21
    // or at 61. A gate keyed on the count being exactly a look read nothing
    // and returned a concept with 61 of 61 to Candidate.
    assert_eq!(shadow_gate(0.5, 0.9, &log(21, 21)), Ok(Admit { look: 20 }));
    assert_eq!(shadow_gate(0.5, 0.9, &log(61, 61)), Ok(Admit { look: 20 }));
    // A look is the same reading whenever it is asked: matches after the
    // 60th cannot rescue a concept that missed all three.
    let mut late = log(60, 40);
    late.extend([true; 40]);
    assert_eq!(shadow_gate(0.5, 0.9, &late), Ok(ReturnToCandidate));
    // The second look is the first 40, not the newest 40.
    let mut second = log(20, 17);
    second.extend([true; 21]);
    assert_eq!(shadow_gate(0.5, 0.9, &second), Ok(Admit { look: 40 }));
}

fn facts() -> TestFacts {
    TestFacts {
        train: Side {
            points: 90,
            matches: 10,
            matched_successes: 9,
        },
        test: Side {
            points: 30,
            matches: 8,
            matched_successes: 8,
        },
        test_successes: 15,
        mined_tools: 2,
        test_tools: 2,
        gain: 0.04,
        interval_upper: 0.08,
        adjusted_p: Some(0.05),
    }
}

#[test]
fn tested_needs_all_three_conditions_and_uses_the_script_boundary() {
    use Verdict::*;
    let mut x = facts();
    assert_eq!(verdict(x), Ok(Tested));
    x.test.matches = 7;
    x.test.matched_successes = 7;
    assert_eq!(
        verdict(x),
        Ok(Inconclusive(Reading::TooFewMatches { matches: 7 }))
    );
    x = facts();
    x.adjusted_p = Some(0.05_f64.next_up());
    assert_eq!(
        verdict(x),
        Ok(Inconclusive(Reading::AboveLevel { matches: 8 }))
    );
    x = facts();
    x.gain = 0.04 - 1e-12;
    assert_eq!(verdict(x), Ok(Tested));
    x.gain = x.gain.next_down();
    for upper in [0.08, 0.04, 0.04 - 1e-12] {
        x.interval_upper = upper;
        assert_eq!(
            verdict(x),
            Ok(Inconclusive(Reading::IntervalReachesGain { points: 30 }))
        );
    }
    x.interval_upper = x.interval_upper.next_down();
    assert_eq!(verdict(x), Ok(Rejected));
    x.gain = 0.04;
    assert_eq!(verdict(x), Ok(Rejected));
}

#[test]
fn floors_precede_match_readings_in_declared_order() {
    let under = |floor, count| Ok(Verdict::Inconclusive(Reading::UnderFloor { floor, count }));
    let mut x = facts();
    x.train = Side {
        points: 89,
        matches: 7,
        matched_successes: 7,
    };
    x.test = Side {
        points: 29,
        matches: 4,
        matched_successes: 4,
    };
    x.test_successes = 4;
    assert_eq!(verdict(x), under(Floor::TrainPoints, 89));
    x.train.points = 91;
    assert_eq!(verdict(x), under(Floor::TestPoints, 29));
    x.test.points = 30;
    assert_eq!(verdict(x), under(Floor::TestSuccesses, 4));
    x.test_successes = 26;
    assert_eq!(verdict(x), under(Floor::TestFailures, 4));
    x.test_successes = 25;
    assert_eq!(verdict(x), under(Floor::TrainMatches, 7));
    x.train.matches = 9;
    assert_eq!(verdict(x), under(Floor::TrainCoverage, 9));
    x.train.points = 90;
    assert_eq!(
        verdict(x),
        Ok(Verdict::Inconclusive(Reading::TooFewMatches { matches: 4 }))
    );
    x.test.matches = 0;
    x.test.matched_successes = 0;
    x.test_tools = 0;
    x.adjusted_p = None;
    assert_eq!(
        verdict(x),
        Ok(Verdict::Inconclusive(Reading::TooFewMatches { matches: 0 }))
    );
}

#[test]
fn one_shared_outcome_then_one_tool_outrank_scores() {
    use Reading::*;
    use Verdict::*;
    let mut x = facts();
    x.test_tools = 1;
    x.train.matched_successes = 10;
    let shared = Ok(Inconclusive(OneOutcome {
        train_matches: 10,
        test_matches: 8,
    }));
    assert_eq!(verdict(x), shared);
    x.test.matches = 7;
    x.test.matched_successes = 7;
    assert_eq!(verdict(x), Ok(Inconclusive(TooFewMatches { matches: 7 })));
    x.test.matches = 8;
    x.test.matched_successes = 0;
    let single = Ok(Inconclusive(OneTool {
        matches: 8,
        mined_tools: 2,
    }));
    assert_eq!(verdict(x), single);
    x.train.matched_successes = 0;
    assert_eq!(verdict(x), shared);
    x.gain = 0.0;
    x.interval_upper = 0.0;
    assert_eq!(verdict(x), shared);
    x.train.matched_successes = 1;
    assert_eq!(verdict(x), single);
    x = facts();
    x.test_tools = 1;
    x.mined_tools = 1;
    assert_eq!(verdict(x), Ok(Tested));
    x.mined_tools = 2;
    x.adjusted_p = Some(0.1);
    assert_eq!(verdict(x), single);
}

#[test]
fn caller_readings_round_trip_and_keep_their_counts() {
    for (reading, key, count) in [
        (
            Reading::UnderFloorAfterForget {
                floor: Floor::TestPoints,
                count: 29,
            },
            "under_floor_after_forget",
            29,
        ),
        (
            Reading::JoinedAfterScoring { points: 3 },
            "joined_after_scoring",
            3,
        ),
        (
            Reading::MissingPrediction { points: 2 },
            "missing_prediction",
            2,
        ),
    ] {
        let verdict = Verdict::Inconclusive(reading);
        let json = serde_json::to_value(verdict).unwrap();
        let fields = &json["inconclusive"][key];
        assert_eq!(fields.get("count").unwrap_or(&fields["points"]), count);
        assert_eq!(serde_json::from_value::<Verdict>(json).unwrap(), verdict);
    }
    assert_eq!(
        serde_json::from_str::<Verdict>(r#""future""#).unwrap(),
        Verdict::Unknown
    );
    assert!(serde_json::from_str::<Reading>(r#"{"future":{"points":1}}"#).is_err());
}

#[test]
fn bootstrap_redraws_the_whole_side_from_its_seed() {
    let zero = bootstrap(&[0.0; 12], 13).unwrap();
    assert_eq!(
        zero,
        Interval {
            lower: 0.0,
            upper: 0.0,
            seed: 13
        }
    );
    let side = [0.25, -0.125, 0.0, 0.0].repeat(100);
    let interval = bootstrap(&side, 42).unwrap();
    assert_eq!(interval.seed, 42);
    assert_eq!(bootstrap(&side, 42).unwrap(), interval);
    let mean = side.iter().sum::<f64>() / side.len() as f64;
    assert!(interval.lower < mean && interval.upper > mean);
    assert!(interval.lower > 0.015 && interval.upper < 0.05);
    let pair = bootstrap(&[0.0, 1.0], 7).unwrap();
    assert_eq!((pair.lower, pair.upper), (0.0, 1.0));
}

#[test]
fn impossible_inputs_never_become_evidence() {
    use Error::*;
    assert_eq!(smoothed_rate(3, 2), Err(InvalidCounts));
    assert_eq!(gain(0.5, 0.9, 1, 0, 2), Err(InvalidCounts));
    assert_eq!(gain(0.5, 0.9, 1, 3, 2), Err(InvalidCounts));
    assert_eq!(gain(0.5, 0.9, 0, 0, 0), Err(EmptySide));
    assert_eq!(bootstrap(&[], 42), Err(EmptySide));
    assert_eq!(exact_test(0.5, 0.9, 2, 3), Err(InvalidCounts));
    for bad in [f64::NAN, f64::INFINITY, -1.1, 1.1] {
        assert_eq!(difference(bad, 0.0, true), Err(InvalidProbability));
        assert_eq!(gain(0.5, bad, 1, 1, 2), Err(InvalidProbability));
        assert_eq!(holm(&[bad]), Err(InvalidProbability));
        assert_eq!(exact_test(0.5, bad, 0, 0), Err(InvalidProbability));
        assert_eq!(shadow_gate(bad, 0.9, &[]), Err(InvalidProbability));
        assert_eq!(bootstrap(&[bad], 7), Err(InvalidDifference));
        assert_eq!(selection_score(bad, 1, 1, 0), Err(InvalidDifference));
        assert_eq!(
            verdict(TestFacts {
                gain: bad,
                ..facts()
            }),
            Err(InvalidDifference)
        );
        assert_eq!(
            verdict(TestFacts {
                interval_upper: bad,
                ..facts()
            }),
            Err(InvalidDifference)
        );
        assert_eq!(
            verdict(TestFacts {
                adjusted_p: Some(bad),
                ..facts()
            }),
            Err(InvalidProbability)
        );
    }
    assert_eq!(
        verdict(TestFacts {
            adjusted_p: None,
            ..facts()
        }),
        Err(MissingPValue)
    );
    for test_successes in [7, usize::MAX] {
        assert_eq!(
            verdict(TestFacts {
                test_successes,
                ..facts()
            }),
            Err(InvalidCounts)
        );
    }
    let mut x = facts();
    x.test.matched_successes = 9;
    assert_eq!(verdict(x), Err(InvalidCounts));
    x.test.matched_successes = 0;
    x.test_successes = 23;
    assert_eq!(verdict(x), Err(InvalidCounts));
}
