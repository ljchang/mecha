//! Greedy search over training prefixes (CONCEPT-GRAPH-DESIGN §7 and §8).
//! The caller owns point eligibility, provenance and the split. Only training
//! outcomes belong here. The returned rates are frozen before validation.

use crate::concept_eval as eval;
use crate::sample;
use crate::tool::pattern::{
    Arity, Call, Order, Outcome, Pattern, Pick, Relation, Role, Rule, Scope, Tool,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// This module proposes one part's cost until the contract names a step margin.
/// MIN_GAIN is the threshold on test, where there is no structure charge.
pub const STEP_MARGIN: f64 = eval::PART_COST;
const FOLDS: usize = 5;
const RIVAL_FACTOR: usize = 2;
pub const MAX_RIVALS: usize = RIVAL_FACTOR * eval::SELECTION_BUDGET;

/// Only finished calls available at the prediction point, in result order.
pub struct Point<'a> {
    pub calls: &'a [Call<'a>],
    pub success: bool,
    pub group: u64,
}

#[derive(Debug)]
pub struct Candidate {
    pub pattern: Pattern,
    pub id: [u8; 32],
    pub train_matches: usize,
    pub matched_successes: usize,
    pub matched_rate: f64,
    pub baseline: f64,
    /// Mean held-out gain over all train points, less structure cost.
    pub fold_score: f64,
    pub structure_cost: f64,
}

impl Candidate {
    fn rank(&self, other: &Self) -> Ordering {
        other
            .fold_score
            .total_cmp(&self.fold_score)
            .then_with(|| self.structure_cost.total_cmp(&other.structure_cost))
            .then_with(|| self.id.cmp(&other.id))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    BelowFloor {
        points: usize,
    },
    TooFewGroups {
        groups: usize,
    },
    NoImprovement,
    /// The leader has no refinement left inside the bounds.
    NothingLeftToTry,
    BudgetSpent,
}

#[derive(Debug)]
pub struct SearchResult {
    /// Best first, whichever round scored them. Validation picks from
    /// here, so a place does not depend on when a candidate was tried.
    pub ranked: Vec<Candidate>,
    /// The pattern the search was refining when it stopped. It need not
    /// be first in `ranked`: a refinement can score higher without
    /// clearing the step margin, and it is then a rival, not the leader.
    pub leader: Option<[u8; 32]>,
    /// Distinct in-bounds patterns, including those below support or coverage.
    pub tried: usize,
    pub scored: usize,
    /// Supplied patterns outside the role or constraint bounds. They are
    /// not tried, and "proposed nothing" must not look the same.
    pub refused: usize,
    pub stop: Stop,
}

// Read only checked patterns. Pattern keeps its rules private, and its
// canonical encoding preserves both binding order and alternative order.
fn rules(pattern: &Pattern) -> Vec<Rule> {
    #[derive(serde::Deserialize)]
    struct Body {
        alternatives: Vec<Rule>,
    }
    serde_json::from_slice::<Body>(&pattern.canonical_bytes())
        .expect("Pattern encodes its checked rules")
        .alternatives
}

struct Proposal {
    pattern: Pattern,
    roles: usize,
    constraints: usize,
}

impl Proposal {
    // Count across all alternatives. Each role pays for its pick, outcome
    // and optionality. Charge each explicit restriction on the domain or
    // on which calls qualify once, including a fallback tool reference.
    fn new(rules: Vec<Rule>) -> Option<Self> {
        let mut roles = 0;
        let mut constraints = 0;
        for rule in &rules {
            roles += rule.roles.len();
            constraints += usize::from(!matches!(rule.scope, Scope::Run));
            for role in &rule.roles {
                constraints += usize::from(!matches!(role.tool, Tool::Distinct))
                    + usize::from(!matches!(role.order, Order::Anywhere))
                    + usize::from(!matches!(role.arity, Arity::Any))
                    + usize::from(!matches!(role.relation, Relation::Any));
            }
        }
        if roles > eval::MAX_ROLES || constraints > eval::MAX_CONSTRAINTS {
            return None;
        }
        // Version 1 has no nested references, so depth and nested cost are zero.
        Some(Self {
            pattern: Pattern::new(rules)?,
            roles,
            constraints,
        })
    }
}

fn roles() -> impl Iterator<Item = Role> {
    [Pick::First, Pick::Last, Pick::EarliestComplete]
        .into_iter()
        .flat_map(|pick| {
            [
                Outcome::Success,
                Outcome::Error,
                Outcome::ErrorBeforeFirstSuccess,
            ]
            .into_iter()
            .map(move |outcome| Role {
                pick,
                outcome,
                ..Role::default()
            })
        })
}

// Change one field at a time. Only earlier slots can be referenced.
// Pattern::new checks fallback, witness and backtracking eligibility.
fn variants(role: Role, index: usize) -> Vec<Role> {
    let mut next = Vec::new();
    if !role.optional {
        next.push(Role {
            optional: true,
            ..role
        });
    }
    if matches!(role.arity, Arity::Any) {
        // Use the width threshold of pattern::linked. Learning thresholds
        // from observed widths would make the vocabulary data dependent.
        for arity in [Arity::AtLeast(2), Arity::MaxSuccessful] {
            next.push(Role { arity, ..role });
        }
    }
    for slot in 0..index as u8 {
        if matches!(role.tool, Tool::Distinct) {
            for tool in [Tool::Same(slot), Tool::SameOrUniqueWidest(slot)] {
                next.push(Role { tool, ..role });
            }
        }
        if matches!(role.order, Order::Anywhere) {
            for order in [Order::Before(slot), Order::After(slot)] {
                next.push(Role { order, ..role });
            }
        }
        if matches!(role.relation, Relation::Any) {
            for relation in [
                Relation::SharesValue(slot),
                Relation::OneStringChange(slot),
                Relation::MentionsChange(slot),
            ] {
                next.push(Role { relation, ..role });
            }
        }
    }
    next
}

// Append roles so existing references retain their meaning. Precedence
// belongs to the parent, so refine just one alternative per step.
fn refinements(parent: Option<&Pattern>) -> Vec<Proposal> {
    let Some(parent) = parent else {
        return roles()
            .filter_map(|role| {
                Proposal::new(vec![Rule {
                    scope: Scope::Run,
                    roles: vec![role],
                }])
            })
            .collect();
    };
    let original = rules(parent);
    let mut next = Vec::new();
    for (i, rule) in original.iter().enumerate() {
        let mut add = |changed| {
            let mut copy = original.clone();
            copy[i] = changed;
            if let Some(proposal) = Proposal::new(copy) {
                next.push(proposal);
            }
        };
        for role in roles() {
            let mut changed = rule.clone();
            changed.roles.push(role);
            add(changed);
        }
        if matches!(rule.scope, Scope::Run) {
            // Use the same sharing threshold as pattern::bracket.
            add(Rule {
                scope: Scope::MostShared { min_tools: 2 },
                ..rule.clone()
            });
        }
        for (index, &role) in rule.roles.iter().enumerate() {
            for variant in variants(role, index) {
                let mut changed = rule.clone();
                changed.roles[index] = variant;
                add(changed);
            }
        }
    }
    next
}

#[derive(Default, Clone, Copy)]
struct Counts {
    points: usize,
    successes: usize,
}

impl Counts {
    fn record(&mut self, success: bool) {
        self.points += 1;
        self.successes += usize::from(success);
    }

    fn without(self, held: Self) -> Self {
        Self {
            points: self.points - held.points,
            successes: self.successes - held.successes,
        }
    }

    fn rate(self) -> Result<f64, eval::Error> {
        eval::smoothed_rate(self.successes, self.points)
    }
}

struct Folds {
    assignment: Vec<usize>,
    all: Counts,
    held: [Counts; FOLDS],
}

impl Folds {
    fn new(train: &[Point<'_>], seed: u64) -> Result<Self, Stop> {
        if train.len() < eval::MIN_TRAIN_POINTS {
            return Err(Stop::BelowFloor {
                points: train.len(),
            });
        }
        let groups: BTreeSet<_> = train.iter().map(|p| p.group).collect();
        if groups.len() < 2 {
            return Err(Stop::TooFewGroups {
                groups: groups.len(),
            });
        }
        // Shuffle sorted group numbers once. Dealing whole groups in turn
        // keeps retries together even when the input order changes.
        let group_fold: BTreeMap<_, _> = sample::shuffled(groups.into_iter().collect(), seed)
            .into_iter()
            .enumerate()
            .map(|(i, group)| (group, i % FOLDS))
            .collect();
        let mut all = Counts::default();
        let mut held = [Counts::default(); FOLDS];
        let mut assignment = Vec::with_capacity(train.len());
        for point in train {
            let fold = group_fold[&point.group];
            assignment.push(fold);
            all.record(point.success);
            held[fold].record(point.success);
        }
        Ok(Self {
            assignment,
            all,
            held,
        })
    }

    fn score(
        &self,
        train: &[Point<'_>],
        proposal: Proposal,
        id: [u8; 32],
    ) -> Result<Option<Candidate>, eval::Error> {
        // Bind once per point. Integer counts suffice for every fitting
        // complement and for the frozen rates (CONCEPT-EVAL-DESIGN §3).
        let mut matched = Counts::default();
        let mut hits = [Counts::default(); FOLDS];
        for (point, &fold) in train.iter().zip(&self.assignment) {
            if proposal.pattern.bind(point.calls).is_some() {
                matched.record(point.success);
                hits[fold].record(point.success);
            }
        }
        if matched.points < eval::MIN_TRAIN_MATCHES
            || matched.points < train.len().div_ceil(eval::COVERAGE_DENOMINATOR)
        {
            return Ok(None);
        }

        let mut sum = 0.0;
        for (held, hit) in self.held.into_iter().zip(hits) {
            // Empty folds have no weight. With no fitting match the
            // pattern abstains on the entire fold, including its hits.
            if held.points == 0 {
                continue;
            }
            let base = self.all.without(held).rate()?;
            let fit = matched.without(hit);
            let forecast = if fit.points == 0 { base } else { fit.rate()? };
            let gain = eval::gain(base, forecast, hit.successes, hit.points, held.points)?;
            sum += gain * held.points as f64;
        }
        let gain = sum / self.all.points as f64;
        let Proposal {
            pattern,
            roles,
            constraints,
        } = proposal;
        Ok(Some(Candidate {
            pattern,
            id,
            train_matches: matched.points,
            matched_successes: matched.successes,
            matched_rate: matched.rate()?,
            baseline: self.all.rate()?,
            fold_score: eval::selection_score(gain, roles, constraints, 0)?,
            structure_cost: eval::structure_cost(roles, constraints, 0),
        }))
    }
}

/// Search once per generation. Decoded proposals join the first round
/// after the single roles, in caller order, under the same limits.
pub fn search(
    train: &[Point<'_>],
    seed: u64,
    extra: Option<&[Pattern]>,
) -> Result<SearchResult, eval::Error> {
    let mut result = SearchResult {
        ranked: Vec::new(),
        leader: None,
        tried: 0,
        scored: 0,
        refused: 0,
        stop: Stop::NoImprovement,
    };
    let folds = match Folds::new(train, seed) {
        Ok(folds) => folds,
        Err(stop) => return Ok(SearchResult { stop, ..result }),
    };
    let mut seen = BTreeSet::new();
    let mut extras = Vec::new();
    for pattern in extra.unwrap_or_default() {
        match Proposal::new(rules(pattern)) {
            Some(proposal) => extras.push(proposal),
            None => result.refused += 1,
        }
    }
    let mut extras = extras.into_iter();
    // The leader is kept apart from the rivals. A refinement must beat
    // the leader by the step margin to be refined in its turn; a rival
    // only has to clear the margin from nothing, the bar of the first
    // round, so the list is the best scored and not the earliest.
    let mut leader: Option<(Pattern, f64)> = None;
    loop {
        let previous = leader.as_ref().map_or(0.0, |(_, score)| *score);
        let round = refinements(leader.as_ref().map(|(pattern, _)| pattern));
        let mut next: Option<Candidate> = None;
        let mut any = false;
        for proposal in round.into_iter().chain(&mut extras) {
            any = true;
            let id = proposal.pattern.id();
            if !seen.insert(id) {
                continue;
            }
            result.tried += 1;
            let Some(candidate) = folds.score(train, proposal, id)? else {
                continue;
            };
            result.scored += 1;
            if candidate.fold_score > previous + STEP_MARGIN
                && next.as_ref().is_none_or(|n| candidate.rank(n).is_lt())
            {
                next = Some(Candidate {
                    pattern: candidate.pattern.clone(),
                    ..candidate
                });
            }
            if candidate.fold_score > STEP_MARGIN {
                result.ranked.push(candidate);
                result.ranked.sort_unstable_by(Candidate::rank);
                result.ranked.truncate(MAX_RIVALS);
            }
            if result.scored >= eval::MAX_CANDIDATES {
                if let Some(n) = next {
                    result.leader = Some(n.id);
                }
                result.stop = Stop::BudgetSpent;
                return Ok(result);
            }
        }
        let Some(n) = next else {
            if !any && leader.is_some() {
                result.stop = Stop::NothingLeftToTry;
            }
            return Ok(result);
        };
        result.leader = Some(n.id);
        leader = Some((n.pattern, n.fold_score));
    }
}

#[cfg(test)]
#[path = "concept_search_tests.rs"]
mod tests;
