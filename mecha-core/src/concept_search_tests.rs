use super::*;
use crate::tool::concepts::ToolShape;
use crate::tool::pattern::{bracket, linked};
use serde_json::{json, Value};

fn call<'a>(tool: &'a ToolShape, input: &'a Value, is_error: bool) -> Call<'a> {
    Call {
        tool,
        input,
        result: "chalk",
        is_error,
        external: false,
    }
}

fn point<'a>(calls: &'a [Call<'a>], success: bool, group: u64) -> Point<'a> {
    Point {
        calls,
        success,
        group,
    }
}

fn pattern(roles: Vec<Role>) -> Pattern {
    Pattern::new(vec![Rule {
        scope: Scope::Run,
        roles,
    }])
    .unwrap()
}

fn error() -> Role {
    Role {
        outcome: Outcome::Error,
        ..Role::default()
    }
}

fn planted<'a>(calls: &'a [Call<'a>]) -> Vec<Point<'a>> {
    (0..120)
        .flat_map(|group| {
            [
                point(calls, true, group),
                point(&[], false, group),
                point(&[], false, group),
            ]
        })
        .collect()
}

#[test]
fn planted_signal_freezes_full_train_rates_but_fits_each_fold_separately() {
    let tool = ToolShape::of("sift", "", &json!({}));
    let input = json!({"grain": "fine"});
    let calls = [call(&tool, &input, true)];
    let train = planted(&calls);
    let result = search(&train, 41, None).unwrap();
    assert_eq!(result.stop, Stop::NoImprovement);
    let best = &result.ranked[0];
    assert_eq!(best.id, pattern(vec![error()]).id());
    assert_eq!(best.train_matches, 120);
    assert_eq!(best.matched_successes, 120);
    assert_eq!(best.matched_rate, 121.0 / 122.0);
    assert_eq!(best.baseline, 121.0 / 362.0);
    assert_eq!(best.structure_cost, eval::PART_COST);
    // Each fifth holds 24 of 120 groups, one match per three points.
    let gain = ((1.0_f64 - 97.0 / 290.0).powi(2) - (1.0_f64 - 97.0 / 98.0).powi(2)) / 3.0;
    assert!((best.fold_score - (gain - eval::PART_COST)).abs() < 1e-14);
    // The three picks bind alike here. Smaller id wins regardless of order.
    assert_eq!(result.ranked.len(), 3);
    assert!(result.ranked.windows(2).all(|w| w[0].id < w[1].id));
}

#[test]
fn two_distinct_errors_improve_on_one_and_an_extra_takes_the_same_path() {
    let first = ToolShape::of("sift", "", &json!({}));
    let second = ToolShape::of("heap", "", &json!({}));
    let input = json!({});
    let calls = [call(&first, &input, true), call(&second, &input, true)];
    let train: Vec<_> = (0..100)
        .flat_map(|group| {
            [
                point(&calls, true, group),
                point(&calls[..1], false, group),
                point(&[], false, group),
                point(&[], false, group),
            ]
        })
        .collect();
    let result = search(&train, 7, None).unwrap();
    assert_eq!(result.stop, Stop::NoImprovement);
    let best = &result.ranked[0];
    let one = result
        .ranked
        .iter()
        .find(|c| c.id == pattern(vec![error()]).id())
        .unwrap();
    assert_eq!((one.train_matches, one.matched_successes), (200, 100));
    assert_eq!((best.train_matches, best.matched_successes), (100, 100));
    assert!(best.fold_score > one.fold_score + STEP_MARGIN);
    let expected = [Pick::First, Pick::Last, Pick::EarliestComplete]
        .map(|pick| pattern(vec![error(), Role { pick, ..error() }]).id());
    assert_eq!(best.id, *expected.iter().min().unwrap());

    let extra = Pattern::decode(&best.pattern.canonical_bytes()).unwrap();
    let supplied = search(&train, 7, Some(&[extra.clone(), extra])).unwrap();
    let winner = &supplied.ranked[0];
    assert_eq!(winner.id, best.id);
    assert_eq!(winner.fold_score, best.fold_score);
    assert_eq!(winner.structure_cost, best.structure_cost);
    assert_eq!(winner.matched_rate, best.matched_rate);
    assert_eq!(
        supplied.ranked.iter().filter(|c| c.id == best.id).count(),
        1
    );
    // A proposal can win the opening round and itself be refined.
    assert!(supplied.tried > roles().count() + 1);
}

#[test]
fn noise_returns_nothing_across_seeds() {
    let tool = ToolShape::of("heap", "", &json!({}));
    let input = json!({"grain":"rough"});
    let calls = [call(&tool, &input, true), call(&tool, &input, false)];
    // Each prefix occurs with both outcomes in every group.
    let train: Vec<_> = (0..100)
        .flat_map(|group| {
            [
                point(&calls, false, group),
                point(&calls, true, group),
                point(&[], false, group),
                point(&[], true, group),
            ]
        })
        .collect();
    for seed in [0, 1, 8, 93, u64::MAX] {
        let result = search(&train, seed, None).unwrap();
        assert_eq!(result.stop, Stop::NoImprovement);
        assert!(result.ranked.is_empty());
        assert_eq!(result.scored, roles().count());
    }
}

#[test]
fn perfect_inside_one_group_cannot_win() {
    let tool = ToolShape::of("sift", "", &json!({}));
    let input = json!({});
    let calls = [call(&tool, &input, true)];
    let mut train: Vec<_> = (0..120)
        .map(|i| {
            if i < 30 {
                point(&calls, true, 0)
            } else {
                point(&[], false, i)
            }
        })
        .collect();
    let grouped = search(&train, 19, None).unwrap();
    assert!(grouped.ranked.is_empty());
    assert_eq!(grouped.scored, 3);
    // Negative control. Splitting the same evidence by point makes the
    // perfect group appear in both fit and holdout.
    for (i, point) in train.iter_mut().enumerate() {
        point.group = i as u64;
    }
    let leaked = search(&train, 19, None).unwrap();
    assert_eq!(leaked.ranked[0].id, pattern(vec![error()]).id());
    assert!(leaked.ranked[0].fold_score > STEP_MARGIN);
}

#[test]
fn a_small_positive_net_score_does_not_clear_the_step_margin() {
    let tool = ToolShape::of("sift", "", &json!({}));
    let input = json!({});
    let calls = [call(&tool, &input, true)];
    let mut train = Vec::new();
    for group in 0..20 {
        for i in 0..12 {
            train.push(point(&calls, i < 7, group));
            train.push(point(&[], i < 5, group));
        }
    }
    let folds = Folds::new(&train, 7).unwrap();
    let p = Proposal::new(pattern(vec![error()]).alternatives().to_vec()).unwrap();
    let id = p.pattern.id();
    let candidate = folds.score(&train, p, id).unwrap().unwrap();
    assert!(candidate.fold_score > 0.0 && candidate.fold_score < STEP_MARGIN);
    assert!(search(&train, 7, None).unwrap().ranked.is_empty());
}

#[test]
fn shuffled_points_reproduce_the_entire_result_and_seed_controls_groups() {
    let tool = ToolShape::of("heap", "", &json!({}));
    let input = json!({});
    let calls = [call(&tool, &input, true)];
    let mut train = planted(&calls);
    // Unequal groups with different rates make the assignment observable.
    train.extend((0..17).map(|i| point(&calls, false, i)));
    let bytes = |points: &[Point<'_>], seed| {
        let result = search(points, seed, None).unwrap();
        assert!(!result.ranked.is_empty());
        format!("{result:?}").into_bytes()
    };
    let original = bytes(&train, 71);
    assert_eq!(original, bytes(&train, 71));
    assert_ne!(original, bytes(&train, 72));
    assert_eq!(original, bytes(&sample::shuffled(train, 5), 71));
}

#[test]
fn empty_folds_have_no_weight_and_each_point_has_one_vote() {
    let tool = ToolShape::of("heap", "", &json!({}));
    let input = json!({});
    let calls = [call(&tool, &input, true)];
    let train: Vec<_> = (0..120)
        .map(|i| {
            let group = u64::from(i >= 30);
            if i % 3 == 0 {
                point(&calls, true, group)
            } else {
                point(&[], false, group)
            }
        })
        .collect();
    let result = search(&train, 7, None).unwrap();
    let small = eval::gain(31.0 / 92.0, 31.0 / 32.0, 10, 10, 30).unwrap();
    let large = eval::gain(11.0 / 32.0, 11.0 / 12.0, 30, 30, 90).unwrap();
    let expected = (small + 3.0 * large) / 4.0 - eval::PART_COST;
    assert!((result.ranked[0].fold_score - expected).abs() < 1e-14);
}

#[test]
fn train_floor_and_single_group_stop_before_trying_even_an_extra() {
    let extra = [pattern(vec![Role::default()])];
    let train: Vec<_> = (0..eval::MIN_TRAIN_POINTS)
        .map(|_| point(&[], true, 0))
        .collect();
    let points = train.len() - 1;
    let thin = search(&train[..points], 2, Some(&extra)).unwrap();
    assert_eq!(thin.stop, Stop::BelowFloor { points });
    let one = search(&train, 2, Some(&extra)).unwrap();
    assert_eq!(one.stop, Stop::TooFewGroups { groups: 1 });
    for result in [thin, one] {
        assert_eq!((result.tried, result.scored), (0, 0));
        assert!(result.ranked.is_empty());
    }
}

#[test]
fn support_coverage_and_duplicates_apply_before_scoring_extras() {
    let tool = ToolShape::of("sift", "", &json!({}));
    let input = json!({"grain":"fine","size":1});
    let calls = [call(&tool, &input, true)];
    let extra = pattern(vec![Role {
        arity: Arity::AtLeast(2),
        ..error()
    }]);
    let extras = [extra.clone(), extra, pattern(vec![error()])];
    let n = eval::MIN_TRAIN_POINTS + 1;
    let floor = n.div_ceil(eval::COVERAGE_DENOMINATOR);
    for matches in [eval::MIN_TRAIN_MATCHES - 1, floor - 1, floor] {
        let train: Vec<_> = (0..n)
            .map(|i| point(if i < matches { &calls } else { &[] }, false, i as u64))
            .collect();
        let result = search(&train, 2, Some(&extras)).unwrap();
        assert_eq!(result.tried, roles().count() + 1);
        assert_eq!(result.scored, if matches < floor { 0 } else { 4 });
        assert!(result.ranked.is_empty());
    }
}

#[test]
fn extras_and_refinements_spend_one_budget_and_keep_only_the_best_distinct_rivals() {
    let tool = ToolShape::of("sift", "", &json!({}));
    let input = json!({});
    let calls = [call(&tool, &input, true)];
    let train = planted(&calls);
    let mut extras = Vec::new();
    for a in roles() {
        for b in roles() {
            for c in roles() {
                let mut slots = vec![error(), a, b, c];
                for role in &mut slots[1..] {
                    role.optional = true;
                }
                if let Some(p) = Pattern::new(vec![Rule {
                    scope: Scope::Run,
                    roles: slots,
                }]) {
                    extras.push(p);
                }
            }
        }
    }
    assert!(extras.len() > eval::MAX_CANDIDATES);
    // Leave one score for the next round. An optional role binds even
    // when the first error is absent, so it spends the last place.
    let almost = &extras[..eval::MAX_CANDIDATES - 4];
    let later = search(&train, 13, Some(almost)).unwrap();
    assert_eq!(later.stop, Stop::BudgetSpent);
    assert_eq!(later.scored, eval::MAX_CANDIDATES);
    assert!(later.tried > eval::MAX_CANDIDATES + 6);
    let result = search(&train, 13, Some(&extras)).unwrap();
    assert_eq!(result.stop, Stop::BudgetSpent);
    assert_eq!(result.scored, eval::MAX_CANDIDATES);
    // Six of the opening roles miss. All extras bind their first error.
    assert_eq!(result.tried, eval::MAX_CANDIDATES + 6);
    assert_eq!(result.ranked.len(), MAX_RIVALS);
    let mut ids: Vec<_> = extras
        .iter()
        .take(eval::MAX_CANDIDATES - 3)
        .map(Pattern::id)
        .collect();
    ids.sort_unstable();
    for (i, candidate) in result.ranked.iter().enumerate().skip(3) {
        assert_eq!(candidate.id, ids[i - 3]);
    }
}

#[test]
fn every_refinement_is_checked_bounded_and_round_trips() {
    let pair = pattern(vec![Role::default(); 2]);
    let mut parents = vec![
        Pattern::new(vec![bracket()]).unwrap(),
        Pattern::new(vec![linked()]).unwrap(),
        Pattern::new(vec![
            linked(),
            Rule {
                scope: Scope::Run,
                roles: vec![error()],
            },
        ])
        .unwrap(),
    ];
    for n in 1..=eval::MAX_ROLES {
        parents.push(pattern(vec![Role::default(); n]));
    }
    assert_eq!(refinements(None).len(), 9);
    assert_eq!(refinements(Some(&pair)).len(), 21);
    for parent in std::iter::once(None).chain(parents.iter().map(Some)) {
        let mut seen = BTreeSet::new();
        for child in refinements(parent) {
            let bytes = child.pattern.canonical_bytes();
            let decoded = Pattern::decode(&bytes).unwrap();
            assert_eq!(decoded.canonical_bytes(), bytes);
            assert!(seen.insert(decoded.id()));
            assert!(child.roles <= eval::MAX_ROLES);
            assert!(child.constraints <= eval::MAX_CONSTRAINTS);
            if let Some(parent) = parent {
                assert_ne!(parent.id(), decoded.id());
            } else {
                assert_eq!((child.roles, child.constraints), (1, 0));
            }
        }
    }
    // Each alternative is legal on its own. The limits cover their sum.
    let roles = Pattern::new(vec![bracket(), linked()]).unwrap();
    let constraints = Pattern::new(vec![linked(), linked()]).unwrap();
    let train: Vec<_> = (0..eval::MIN_TRAIN_POINTS)
        .map(|i| point(&[], true, i as u64))
        .collect();
    let result = search(&train, 7, Some(&[roles, constraints])).unwrap();
    assert_eq!(result.tried, 9);
    assert_eq!(result.refused, 2);
    assert_eq!(result.scored, 0);
}

#[test]
fn optional_fallback_and_change_witness_are_reachable_one_step_at_a_time() {
    for target in [bracket(), linked()] {
        let goal = Pattern::new(vec![target.clone()]).unwrap();
        let mut parent = None;
        let mut rule = Rule {
            scope: Scope::Run,
            roles: Vec::new(),
        };
        let mut step = |rule: &Rule| {
            let desired = Pattern::new(vec![rule.clone()]).unwrap();
            let next = refinements(parent.as_ref())
                .into_iter()
                .find(|p| p.pattern.id() == desired.id())
                .expect("missing refinement");
            parent = Some(next.pattern);
        };
        for role in &target.roles {
            rule.roles.push(Role {
                pick: role.pick,
                outcome: role.outcome,
                ..Role::default()
            });
            step(&rule);
        }
        if matches!(target.scope, Scope::MostShared { .. }) {
            rule.scope = target.scope;
            step(&rule);
        }
        for (i, role) in target.roles.iter().enumerate() {
            if role.optional {
                rule.roles[i].optional = true;
                step(&rule);
            }
            if !matches!(role.arity, Arity::Any) {
                rule.roles[i].arity = role.arity;
                step(&rule);
            }
            if !matches!(role.tool, Tool::Distinct) {
                rule.roles[i].tool = role.tool;
                step(&rule);
            }
            if !matches!(role.order, Order::Anywhere) {
                rule.roles[i].order = role.order;
                step(&rule);
            }
            if !matches!(role.relation, Relation::Any) {
                rule.roles[i].relation = role.relation;
                step(&rule);
            }
        }
        assert_eq!(parent.unwrap().id(), goal.id());
    }
}

// One error predicts well, and two distinct errors predict a little
// better: more than nothing, less than the step margin. The second is
// then a rival and not the leader, and it must still be on the list
// validation picks from, ahead of the weaker pattern it refines.
fn near_miss<'a>(calls: &'a [Call<'a>], lifted: u64) -> Vec<Point<'a>> {
    (0..NEAR_GROUPS)
        .flat_map(|group| {
            [
                point(calls, true, group),
                point(&calls[..1], group < lifted, group),
                point(&[], false, group),
                point(&[], false, group),
            ]
        })
        .collect()
}

const NEAR_GROUPS: u64 = 300;

#[test]
fn a_later_rival_under_the_step_margin_is_still_ranked_by_its_score() {
    let first = ToolShape::of("sift", "", &json!({}));
    let second = ToolShape::of("heap", "", &json!({}));
    let input = json!({});
    let calls = [call(&first, &input, true), call(&second, &input, true)];
    let one = pattern(vec![error()]).id();
    let two = [Pick::First, Pick::Last, Pick::EarliestComplete]
        .map(|pick| pattern(vec![error(), Role { pick, ..error() }]).id());
    let mut found = 0;
    for lifted in 0..NEAR_GROUPS {
        let train = near_miss(&calls, lifted);
        let result = search(&train, 7, None).unwrap();
        let Some(at) = result.ranked.iter().position(|c| c.id == one) else {
            continue;
        };
        let base = result.ranked[at].fold_score;
        let Some(ahead) = result.ranked[..at].iter().find(|c| two.contains(&c.id)) else {
            continue;
        };
        if ahead.fold_score > base + STEP_MARGIN {
            continue;
        }
        // The refinement scored higher and did not clear the margin:
        // the search stopped on the simpler pattern, and kept both.
        assert_eq!(result.leader, Some(one));
        assert_eq!(result.stop, Stop::NoImprovement);
        found += 1;
    }
    assert!(found > 0, "no fixture landed inside the margin");
}

#[test]
fn a_supplied_pattern_outside_the_bounds_is_counted_as_refused() {
    let tool = ToolShape::of("sift", "", &json!({}));
    let input = json!({"grain": "fine"});
    let calls = [call(&tool, &input, true)];
    let train = planted(&calls);
    // Each alternative is legal alone; the bound is on their sum.
    let wide = Pattern::new(vec![bracket(), linked()]).unwrap();
    let result = search(&train, 7, Some(&[wide])).unwrap();
    assert_eq!(result.refused, 1);
    assert_eq!(search(&train, 7, None).unwrap().refused, 0);
    assert_eq!(result.tried, search(&train, 7, None).unwrap().tried);
}
