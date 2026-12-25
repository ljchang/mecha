//! `mecha learn` — the abstraction/consolidation pass.
//!
//! Unprocessed reflections per domain go in; a rewritten learned rule set
//! comes out, within the budget. The user's own rules are immutable context.
//! Every pass appends a `LeapRun` audit record to `runs.jsonl` and a line to
//! `passes.jsonl`, so those two files read as the system's learning history;
//! a rule a pass should not have kept is undone per rule by `mecha rules
//! retire` (which `restore` reverses), never by rewinding the store.
//!
//! `--propose` is the hyperagent gate: instead of writing `learned.toml`,
//! the pass measures its candidate by counterfactual replay (candidate vs
//! the currently deployed rules, on the very interventions it learned from)
//! and stages the result as a proposal for `mecha proposals` to review. A
//! candidate that *regresses* a probe is rejected by the gate before any
//! human sees it. Unattended learning — the nightly timer — should always
//! propose; direct `mecha learn` at a terminal remains apply-with-retire-undo.

use crate::{probe, setup, GlobalOpts};
use anyhow::{Context, Result};
use mecha_core::config::Config;
use mecha_core::learning::{
    batches_by_region, budget_refuses, LeapRun, Learner, LearningStore, Proposal, Reflexion,
    RuleCommit, Trigger, MAX_ACTIVE_RULES_PER_DOMAIN, RULES_CHAR_BUDGET,
};
use mecha_core::session::Session;
use std::collections::{BTreeMap, BTreeSet};

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Minimum reflections per batch. Smaller batches on related tools add up.
    #[arg(long, default_value_t = mecha_core::learning::LEARN_MIN_REFLECTIONS)]
    pub min: usize,

    /// Leave this fraction of unprocessed reflections out of the pass, so
    /// `mecha validate --unprocessed-only` has data the rules never saw.
    /// Those still waiting for `--min` count first, and a ready batch is
    /// never taken below it. The choice is by id and never random, because
    /// a measurement set that changes between runs measures nothing.
    #[arg(long, default_value_t = 0.0)]
    pub holdout: f64,

    /// Stage the result as a proposal instead of writing the live rules.
    /// The candidate is gated by counterfactual replay first; review with
    /// `mecha proposals`.
    #[arg(long)]
    pub propose: bool,

    /// Measure the candidate and apply it when the measurement carries it —
    /// the ungated path, with the gate still in front.
    ///
    /// The middle mode this command was missing. Bare `learn` applies with no
    /// measurement at all; `--propose` measures and then waits for a human,
    /// which is how 27 reflections sat behind four unreviewed proposals. This
    /// runs the same probes and *disposes* of the result:
    ///
    /// - any probe worse than the deployed rules → refused, recorded
    /// - probes ran and none regressed → applied
    /// - **nothing gradeable in the batch → applied on probation**, marked
    ///   and retired sooner. The D1 ruling: holding here reproduces the stall,
    ///   since unmeasurable batches are the common case, and refusing gives up
    ///   the `writing` and `followup` half of the corpus for good.
    #[arg(long, conflicts_with = "propose")]
    pub auto: bool,

    /// Show what would run without calling a model or writing anything.
    #[arg(long)]
    pub dry_run: bool,
}

/// What the gate decided about a candidate, and whether it lands marked.
#[derive(Debug, PartialEq)]
pub struct Disposition {
    /// Recorded on the proposal; also what the store's `passes.jsonl` reads as.
    pub status: &'static str,
    /// Applied without the gate being able to grade it.
    pub probation: bool,
}

/// Turn the probe tally into a decision. Pure, so the three-way split is a
/// unit test rather than a claim about a long function.
///
/// The `measured == 0` arm is the one that matters and the one an intuition
/// gets wrong: it is not a rare near-miss, it is the **common** case, because
/// only steers and denials have a replayable intervention point at all.
/// Refusing there would silently discard every batch of edits and followups —
/// the majority of the corpus — and passing it as though it were clean would
/// lose the only distinction probation exists to record. So it applies, and
/// it applies *marked*.
///
/// Under `--propose` nothing is ever applied, and `measured == 0` still
/// reaches a human, who can read the evidence the gate could not grade.
pub fn dispose(auto: bool, regressed: u32, measured: u32) -> Disposition {
    // A candidate that makes any probe worse than what is deployed is refused
    // in both modes, before anything else is considered. Checked first so no
    // combination of the other two can talk past it.
    if regressed > 0 {
        return Disposition {
            status: "rejected_by_gate",
            probation: false,
        };
    }
    if !auto {
        return Disposition {
            status: "pending",
            probation: false,
        };
    }
    match measured {
        0 => Disposition {
            status: "auto_applied_probation",
            probation: true,
        },
        _ => Disposition {
            status: "auto_applied",
            probation: false,
        },
    }
}

/// Mark a probation pass's rules as applied-ungraded — but only the ones the
/// ledger has never graded.
///
/// A consolidation is a full replacement, so `rules` carries forward
/// long-standing rules with measured records; stamping those "applied
/// ungraded" would contradict `Rule::probation`'s own doc ("the gate ran and
/// *could not grade it*") and put a rule with dozens of clean observations on
/// the stricter retirement leash for an accident of this batch's contents.
///
/// **Stamping and releasing answer different questions, so they use
/// different predicates.** Stamping asks "was this rule born ungraded?" —
/// any verdict-bearing row in the ledger answers no, whatever the verdicts
/// were, so a rule with graded history keeps whatever probation state
/// `finalize_rules` carried for it. Releasing asks "has a probationary rule
/// earned its way off the leash?" — which its own convictions must not
/// answer (`release_probation_when_measured_clean`). An earlier version
/// shared one predicate for both, and once the release stopped keying on
/// bare coverage that stamped a *born-graded* rule whose only verdicts were
/// its convictions: threshold silently 3 → 2 and a `retired_reason` naming
/// a probation it never had — the mirror image of the leash bug.
///
/// The trailing release also *persists* through this pass's write, where
/// retirement's own call lands only when a domain has a conviction to
/// record.
///
/// **Only the batch's own region is stamped.** `finalize_region_rules`
/// carries every other region's active rules through untouched, and a
/// stamp is a verdict about what *this* gate could not grade — a `shell`
/// batch landing on probation must not shorten an unrelated standing
/// rule's leash from 3 to 2 (found on review; it was safe only while a pass
/// rewrote the whole domain). The release below still runs over the whole
/// set, because it is a function of the ledger and not of this batch.
fn stamp_probation(
    rules: &mut [mecha_core::learning::Rule],
    tallies: &BTreeMap<String, mecha_core::learning::RuleTally>,
    region: &mecha_core::situation::Situation,
) {
    for r in rules
        .iter_mut()
        .filter(|r| r.retired_at.is_none() && mecha_core::learning::rewritable_in(r, region))
    {
        // Read off the totals on purpose, where the release reads
        // `in_scope`: stamping asks whether the rule was ever graded at
        // all, and a ride-along grade answers that — the leash it argues
        // *against* is the stricter one, so stamping on the narrower
        // predicate would retire measured rules at 2 for an accident of
        // where their probes fell. The asymmetry survived regions.
        let ever_graded =
            r.id.as_deref()
                .and_then(|id| tallies.get(id))
                .is_some_and(|t| t.graded > 0);
        if !ever_graded {
            r.probation = true;
        }
    }
    mecha_core::learning::release_probation_when_measured_clean(rules, tallies);
}

/// One situation batch of one domain: the domain, the scope and the reflections.
type Batch = (
    String,
    mecha_core::situation::Situation,
    Vec<mecha_core::learning::Reflexion>,
);

/// Put the pass's batches in replay-priority order (row 2e-6): each batch
/// ranks as the highest priority among its reflections' sessions, by the
/// one order (`replay_priority::sort_by_priority`) the harness selection
/// and `validate`'s coverage budget also use. A session with no priority
/// in `priorities` — not found, not read — has every factor unknown. Equal
/// priorities keep the order the batches arrived in (domain, then region),
/// which is the order they were argued in before.
pub(crate) fn order_batches(
    batches: &mut Vec<Batch>,
    priorities: &BTreeMap<String, mecha_core::replay_priority::Priority>,
) {
    use mecha_core::replay_priority::{order_by_priority, sort_by_priority, Priority};
    let unread = Priority::unread();
    let mut keyed: Vec<(Priority, String, Batch)> = batches
        .drain(..)
        .enumerate()
        .map(|(i, b)| {
            let best =
                b.2.iter()
                    .map(|r| priorities.get(&r.session_id).unwrap_or(&unread))
                    .min_by(|x, y| order_by_priority(x, y))
                    .unwrap_or(&unread)
                    .clone();
            (best, format!("{i:08}"), b)
        })
        .collect();
    sort_by_priority(&mut keyed, |(p, i, _)| (p, i.as_str()));
    batches.extend(keyed.into_iter().map(|(_, _, b)| b));
}

/// Which reflections of one domain this pass leaves alone, given a holdout
/// fraction.
///
/// **Those in a batch below `min` are left alone anyway, so they count
/// first.** Only what is still missing comes out of the ready batches, and
/// never past the floor. A quarter used to come off the whole domain before
/// it was split, the same ids every night, which could keep four lessons on
/// mail at two for good while eight others waited unused.
///
/// Deterministic by construction: sort the ready ones by id, take every
/// k-th, then the rest in order if a k-th had none to spare. A random
/// sample would give `mecha validate` a different measurement set on every
/// pass, and a measurement set that moves measures nothing.
///
/// The stride floor of 2 is load-bearing. A fraction near 1 rounds to a stride
/// of 1, which would hold out *everything* and leave the pass with nothing to
/// learn from — a silently empty run that looks like it worked.
fn hold_out(pool: &[Reflexion], fraction: f64, min: usize) -> BTreeSet<String> {
    if fraction <= 0.0 {
        return Default::default();
    }
    let stride = (1.0 / fraction).round().max(2.0) as usize;
    let mut missing = pool.len() / stride;
    let mut spare = Vec::new();
    let mut ready: Vec<(String, usize)> = Vec::new();
    for (_, batch) in batches_by_region(pool.to_vec(), min) {
        if batch.len() < min {
            missing = missing.saturating_sub(batch.len());
        } else {
            ready.extend(batch.iter().map(|r| (r.id.clone(), spare.len())));
            spare.push(batch.len() - min);
        }
    }
    ready.sort();
    // Every k-th first. The rest are asked only when a k-th sits in a
    // batch with nothing to spare.
    let (kth, rest): (Vec<_>, Vec<_>) = ready
        .into_iter()
        .enumerate()
        .partition(|(i, _)| (i + 1) % stride == 0);
    let mut held = BTreeSet::new();
    for (_, (id, batch)) in kth.into_iter().chain(rest) {
        if missing == 0 {
            break;
        }
        if spare[batch] > 0 {
            spare[batch] -= 1;
            missing -= 1;
            held.insert(id);
        }
    }
    held
}

/// Finish (or set aside) a rule change a crash interrupted, saying so. Every
/// CLI writer of the learned rules or the proposals calls this right after
/// taking the store lock (`LearningStore::resume_interrupted`).
pub(crate) fn finish_interrupted(
    store: &LearningStore,
) -> Result<Option<mecha_core::learning::Resumed>> {
    let resumed = store.resume_interrupted()?;
    if let Some(r) = &resumed {
        println!("{}", r.line());
        store.log_pass(&format!("resume: {}", r.line()));
    }
    Ok(resumed)
}

pub async fn execute(global: &GlobalOpts, args: Args) -> Result<()> {
    let store = LearningStore::open(LearningStore::default_root()?)?;
    // Writer lock before reading the reflections this pass will consume —
    // a detached reflect landing mid-pass must wait, not interleave. Held
    // across the model call on purpose: the pass is a read-modify-write of
    // the rule set, and there is no smaller region that keeps it one.
    let _lock = if args.dry_run {
        None
    } else {
        Some(store.lock()?)
    };
    // A change a crash interrupted is finished before this pass reads the
    // rules and the pool it would otherwise re-argue.
    if !args.dry_run {
        finish_interrupted(&store)?;
    }

    anyhow::ensure!(
        (0.0..1.0).contains(&args.holdout),
        "--holdout must be in [0, 1), not {}",
        args.holdout
    );

    // Reflections claimed by a pending proposal are spoken for: consuming
    // them again would either duplicate the proposal nightly until someone
    // reviews it, or double-count them into the live rules on a direct pass.
    let proposals = store.proposals()?;
    let claimed: BTreeSet<String> = proposals
        .iter()
        .filter(|p| p.status == "pending")
        .flat_map(|p| p.reflexion_ids.iter().cloned())
        .collect();

    // Group unprocessed reflections by domain.
    let mut by_domain: BTreeMap<String, Vec<_>> = BTreeMap::new();
    let mut awaiting_review = 0usize;
    let mut excluded_by_origin = 0usize;
    let mut unsupported_observations = 0usize;
    let mut dropped_by_owner = 0usize;
    // D3's attribution (row 2e-3), by class: what `learn` holds back
    // because the correction was not a behaviour error.
    let mut withheld_by_class: BTreeMap<mecha_core::attribution::Class, usize> = BTreeMap::new();
    // And what it let through, by basis: a reflector that always answers
    // `"fact": false` admits everything as it did before 2e-3 and withholds
    // nothing, so without this count the gate going inert reads exactly
    // like a gate with nothing to hold back (found on review of #332).
    let mut admitted_bases = AdmittedBases::default();
    // The owner's session marks (ruling 4D). A ledger that cannot be read
    // stops the pass: a lost mark would admit a probe's lesson as the
    // owner's.
    let withdrawn =
        mecha_core::session::Marks::load(&mecha_core::session::Session::default_dir()?)?
            .withdrawn_ids();
    let mut withdrawn_by_mark = 0usize;
    for r in store.reflexions()? {
        match admission(&r, &claimed, &withdrawn) {
            Admission::Processed => {}
            Admission::Claimed => awaiting_review += 1,
            Admission::Dropped => dropped_by_owner += 1,
            Admission::Withdrawn => withdrawn_by_mark += 1,
            Admission::Unsupported => unsupported_observations += 1,
            Admission::Origin => excluded_by_origin += 1,
            Admission::Attribution(class) => *withheld_by_class.entry(class).or_default() += 1,
            Admission::Admitted => {
                admitted_bases.count(&r);
                by_domain.entry(r.domain.clone()).or_default().push(r)
            }
        }
    }
    if unsupported_observations > 0 {
        println!("{unsupported_observations} cost-only or unreadable mismatch observation(s) excluded: no verified failure supports a behavioral lesson");
    }
    if awaiting_review > 0 {
        println!(
            "{awaiting_review} reflection(s) are claimed by pending proposal(s) — \
             review with `mecha proposals`"
        );
    }
    if excluded_by_origin > 0 {
        println!(
            "{excluded_by_origin} reflection(s) excluded by origin — evidence from \
             untrusted or non-interactive sessions stays in the archive, never in rules"
        );
    }
    for line in withheld_lines(&withheld_by_class) {
        println!("{line}");
    }
    if let Some(line) = admitted_bases.line() {
        println!("{line}");
    }
    if dropped_by_owner > 0 {
        println!(
            "{dropped_by_owner} reflection(s) dropped by you — kept as evidence, never a \
             candidate again"
        );
    }
    if withdrawn_by_mark > 0 {
        println!(
            "{withdrawn_by_mark} reflection(s) from sessions you marked as experiments — \
             kept, never a candidate while the mark stands"
        );
    }
    // R34: rules and waiting reflections toward a goal that has closed,
    // said on every pass — the nightly's log is where a rule going dark
    // lands, and nothing else would say it. The board is read (an MCP
    // connection) only when a task goal is in play.
    let (board, trigger) = super::rules::goal_stores(global, store.goals_need_board()?).await;
    for line in closed_goal_lines(&store.closed_goals(&board, &trigger)?) {
        println!("{line}");
    }

    if args.holdout > 0.0 {
        for (domain, rs) in by_domain.iter_mut() {
            let before = rs.len();
            let held = hold_out(rs, args.holdout, args.min);
            rs.retain(|r| !held.contains(&r.id));
            if before != rs.len() {
                println!(
                    "{domain}: holding out {} of {before} reflection(s)",
                    before - rs.len()
                );
            }
        }
    }

    // Decide every batch before anything expensive is built: which
    // situation batches of which domains this pass will actually argue.
    // One learner call per batch, not per domain — the rules it writes are
    // scoped to the batch region, and it is shown the domain's
    // other rules as context it may not rewrite (`learning::batches_by_region`,
    // `Learner::learn`). Deciding here rather than inside the loop keeps the
    // brakes below ahead of `setup::prepare`: `--auto` on an unchanged pool
    // used to build the whole agent (MCP servers, provider preflight) before
    // discovering there was nothing to argue (found on review).
    let mut batches: Vec<(String, mecha_core::situation::Situation, Vec<_>)> = Vec::new();
    let mut proposing: std::collections::BTreeSet<String> = Default::default();
    // Batches below the floor, counted so the steady state where every
    // region sits at one or two reflections is visible in the summary
    // rather than quiet.
    let mut waiting = 0usize;
    // Every situation batch of every domain, then in replay-priority order
    // (row 2e-6, L1: "regret is reflected on first") — before the brakes
    // below, because the order decides which batch of a domain claims the
    // one proposal slot under `--propose`.
    let mut candidates: Vec<Batch> = by_domain
        .into_iter()
        .flat_map(|(domain, reflexions)| {
            batches_by_region(reflexions, args.min)
                .into_iter()
                .map(move |(region, rs)| (domain.clone(), region, rs))
        })
        .collect();
    // Read only when there is a choice to make: `learn-live.sh` runs this
    // on every session close, and a pass with one batch at the floor needs
    // no corpus walk. Batches below the floor wait whatever their priority:
    // they are sorted too (unread, so first among the waiting lines), which
    // moves only where their "waiting for more" line prints.
    if candidates.iter().filter(|b| b.2.len() >= args.min).count() > 1 {
        let sessions_dir = mecha_core::session::Session::default_dir()?;
        let ranker = mecha_core::replay_priority::Ranker::load(&sessions_dir, chrono::Utc::now());
        for caveat in ranker.caveats() {
            eprintln!("replay priority: {caveat}");
        }
        let priorities = ranker.of_sessions(
            &sessions_dir,
            candidates
                .iter()
                .filter(|b| b.2.len() >= args.min)
                .flat_map(|(_, _, rs)| rs.iter().map(|r| r.session_id.as_str())),
        );
        if let Some(line) = mecha_core::replay_priority::unknown_summary(priorities.values()) {
            eprintln!("replay priority: {line}");
        }
        order_batches(&mut candidates, &priorities);
    }
    for (domain, region, reflexions) in candidates {
        let domain = &domain;
        let reflexions = &reflexions;
        // Apply the floor after pooling, even in a small domain, so the
        // owner sees each waiting batch once and what it still needs.
        if reflexions.len() < args.min {
            waiting += 1;
            println!(
                "{domain} [{}]: {} reflection(s), below --min {}; waiting for more in \
                     this situation",
                region.describe(),
                reflexions.len(),
                args.min
            );
            continue;
        }
        // One pending proposal per domain. Each batch proposes a
        // whole-domain set from the same base, so two pending rows for a
        // domain are alternatives: accepting one moves the rules under
        // the other, and `accept`'s only way past that is `--force`, the
        // lossy path. The later batches wait, unprocessed, behind the
        // review (`--auto` resolves at birth and never parks here).
        if (args.propose || args.auto) && already_argued(&proposals, domain, reflexions) {
            println!(
                "{domain} [{}]: this exact batch of {} reflection(s) was already argued \
                     (see `mecha proposals`); waiting for new reflections",
                region.describe(),
                reflexions.len()
            );
            continue;
        }
        if args.propose && !args.auto {
            // Pending in the store, or admitted earlier in this very
            // pass: every admitted batch under `--propose` writes a
            // proposal, so the second of a domain would be the
            // alternative this check exists to prevent. After the
            // argued brake, not before: a batch the brake turns away
            // must not claim the slot, or a `rejected_by_gate` batch
            // (whose reflections stay unprocessed, so the brake stays
            // true) starves every other region of its domain for good
            // (found on review).
            let pending = proposals
                .iter()
                .any(|p| p.domain == *domain && p.status == "pending")
                || !proposing.insert(domain.clone());
            if pending {
                println!(
                    "{domain} [{}]: a proposal for this domain is pending review; this \
                         batch waits behind it (`mecha proposals`)",
                    region.describe()
                );
                continue;
            }
        }
        // A batch identical to one some proposal already argued — most
        // likely a gate rejection whose reflections rightly returned to the
        // pool — is not argued again until the pool changes. Without this,
        // an unchanged pool means a fresh near-identical proposal (and its
        // probe cost) every night. `--auto` needs the brake most: its
        // `rejected_by_gate` arm leaves the reflections unprocessed, and
        // `learn-live.sh` runs per *session*, so an unguarded identical
        // batch re-pays a learner call plus a probe pair per steer/denial on
        // every session close until the pool changes.
        batches.push((domain.clone(), region, reflexions.clone()));
    }

    if waiting > 0 {
        println!(
            "{waiting} situation batch(es) below --min {} and waiting; `--min 1` learns them now",
            args.min
        );
    }
    if batches.is_empty() {
        println!("nothing to learn from yet");
        return Ok(());
    }

    if args.dry_run {
        for (domain, region, batch) in &batches {
            let learned = store.learned_rules(domain)?;
            println!(
                "{domain} [{}]: would absorb {} reflection(s) into {} existing learned rule(s)",
                region.describe(),
                batch.len(),
                learned.len()
            );
            for r in batch {
                println!("  · {}", r.reflexion_text);
            }
        }
        return Ok(());
    }

    let cwd = std::env::current_dir().context("cannot determine the working directory")?;
    let cfg = Config::load(&cwd)?;
    let (provider_name, provider_cfg) = cfg.provider(global.provider.as_deref())?;
    let provider = mecha_core::provider::build(provider_cfg)?;
    let model = global.model.clone().or_else(|| provider_cfg.model.clone());
    let learner = Learner::new(provider, model);
    eprintln!("learning with {} ({provider_name})", learner.model());

    // The ledger, folded per rule, so the consolidation can drop what has
    // been measured harmful instead of guessing from the rule text. Read once
    // for every domain: it is a scan of one append-only file.
    //
    // **The whole ledger, every model's rows — deliberately not
    // `learning::measured_on`.** Both readers here ask whether a rule was
    // measured, which is a fact about the ledger: probation is written to
    // disk and read on every model, and the consolidation is a full
    // replacement whose drops are global. Folded per model, the first learn
    // after a switch would read every rule graded on the previous model as
    // `[unmeasured]` and stamp it back onto the short leash (found on review
    // of #346). The owner's ruling (2026-09-27, count one model) governs the
    // retirement count, which `rules propose-retirements` makes per model.
    let tallies = mecha_core::learning::rule_tallies(&store.validations()?);

    // The gate replays against the recorded tool surface, which needs the
    // live registry for specs — same borrow `mecha validate` makes.
    let prepared = if args.propose || args.auto {
        Some(setup::prepare(&global.clone(), false).await?)
    } else {
        None
    };
    let sessions_dir = Session::default_dir()?;

    for (domain, region, reflexions) in &batches {
        let user_rules = store.user_rules(domain)?;
        // Read per batch, not per domain: the previous batch of this domain
        // may have just written the set this one carries forward.
        let learned_before = store.learned_rules(domain)?;
        println!(
            "{domain} [{}]: {} reflection(s)",
            region.describe(),
            reflexions.len()
        );

        let Some(rules) = learner
            .learn(
                domain,
                region,
                &user_rules,
                &learned_before,
                reflexions,
                &tallies,
            )
            .await?
        else {
            eprintln!("{domain}: the learner produced no usable rule set; nothing changed");
            continue;
        };

        // Identity before anything persists or is measured: surviving rules
        // keep their id and lineage, new ones are minted with this batch as
        // provenance, retired rules are carried through untouched. The gate
        // below measures exactly what acceptance would deploy.
        let ids: Vec<String> = reflexions.iter().map(|r| r.id.clone()).collect();
        // The sub-regions this batch's evidence was recorded in — a new
        // rule's support, and what a verbatim restatement of an outside
        // rule widens over (`finalize_region_rules`).
        let situations: Vec<mecha_core::situation::Situation> = reflexions
            .iter()
            .filter_map(|r| r.situation.clone())
            .collect();
        let mut rules = mecha_core::learning::finalize_region_rules(
            rules,
            &learned_before,
            region,
            &ids,
            &situations,
            &chrono::Utc::now().to_rfc3339(),
        );
        // What the reply did to the outside rules it was told to restate
        // verbatim: a widening is announced only where the set is
        // persisted (below), since the cap, the gate and `--propose` can
        // each still throw this set away (found on review); a near miss —
        // a copy off by a period — is a new rule beside the old, said now
        // because it is true whatever happens to the set.
        for (new, existing) in mecha_core::learning::near_restatements(&learned_before, &rules) {
            eprintln!(
                "{domain}: warning — \"{new}\" restates \"{existing}\" but not word for word, \
                 so it is a new rule scoped to this batch rather than a widening"
            );
        }
        let widenings = widened(&learned_before, &rules);

        // Retired rules stay in the file but never render, so they cost the
        // budget nothing. Summed over the whole domain's active set, which
        // is now more than any one run carries — the same seam as the
        // count cap, and the warning stays on the store-wide figure
        // because that is the ceiling every run is under.
        let rendered: usize = rules
            .iter()
            .filter(|r| r.active())
            .map(|r| r.text.len() + 2)
            .sum();
        if rendered > RULES_CHAR_BUDGET {
            eprintln!(
                "{domain}: warning — the new rule set renders to {rendered} chars, over the \
                 {RULES_CHAR_BUDGET} budget; kept, but the next pass should consolidate harder"
            );
        }

        // The count cap is a refusal, not a warning: the always-loaded block
        // may never grow past it, however the learner argued. The frames
        // already say fifteen; this is the check that does not depend on the
        // model listening. The batch stays unprocessed, so the reflections
        // return to the next pass — which must merge or retire first.
        let active_before = learned_before.iter().filter(|r| r.active()).count();
        let active_after = rules.iter().filter(|r| r.active()).count();
        if budget_refuses(active_before, active_after) {
            eprintln!(
                "{domain}: refused — {active_after} active rules is over the cap of \
                 {MAX_ACTIVE_RULES_PER_DOMAIN} and no smaller than the current \
                 {active_before}. Nothing changed; consolidate or retire before adding."
            );
            // Recorded, so the argued brake holds. A refusal that left no
            // trace re-paid a learner call on every pass under `--auto` —
            // and with a per-region learner the call that would shrink a
            // domain at the cap is a different call from the one refused,
            // so the pool did not change underneath it (found on review).
            // The reflections stay unprocessed; the brake, not the cap, is
            // what stops the repeat until the pool moves.
            if args.propose || args.auto {
                store.write_proposal(&Proposal {
                    id: Session::new_id(),
                    domain: domain.clone(),
                    status: "rejected_by_cap".into(),
                    reflexion_ids: ids.clone(),
                    rules_before: learned_before.clone(),
                    rules: rules.clone(),
                    evidence: format!(
                        "refused before measurement: {active_after} active rules would be \
                         over the cap of {MAX_ACTIVE_RULES_PER_DOMAIN} (was {active_before}); \
                         consolidate or retire in `{domain}` first"
                    ),
                    created_at: chrono::Utc::now().to_rfc3339(),
                    resolved_at: Some(chrono::Utc::now().to_rfc3339()),
                    reason: None,
                    scope: Some(region.clone()),
                })?;
            }
            continue;
        }

        // ── the gate: measure the candidate, then dispose of it ──
        if args.propose || args.auto {
            let prepared = prepared.as_ref().expect("built under --propose/--auto");
            // Both arms rendered for the situation of the session each probe
            // replays — the domains a run exercising this one would carry,
            // filtered to what that run's registry matches — so the two
            // arms differ in the candidate and nothing else, and neither is
            // a block no run has.
            let arms = |run: &mecha_core::situation::Situation| -> Result<probe::Arms> {
                let domains = mecha_core::learning::run_domains_including(domain);
                let current = store.rules_carried_for(&domains, run)?;
                let candidate = store.rules_carried_with(&domains, run, Some((domain, &rules)))?;
                // The gate measures against the block a run would carry. A
                // sibling domain's learned file that could not be read drops
                // out of both arms, and a verdict stored against that block
                // would name one no run deployed. Refuse instead: the run
                // start that skips it (D1) is a different job.
                if let Some(s) = current.skipped.iter().chain(&candidate.skipped).next() {
                    anyhow::bail!(
                        "the gate cannot measure `{domain}`: learned `{}` rules could not be \
                         read ({}), so neither arm is a block a run would carry",
                        s.domain,
                        s.error
                    );
                }
                Ok((current.block, candidate.block))
            };

            let mut lines = Vec::new();
            // Named before the probes so each stored comparison (row 1g)
            // can point at the proposal that records what the gate did.
            let proposal_id = Session::new_id();
            // Opened before any arm is driven: a store that cannot be created
            // fails the gate before it pays for verdicts it could not keep.
            let comparisons = mecha_core::comparison::ComparisonStore::open_default()?;
            let mut stored = probe::StoredTally::default();
            let (mut improved, mut regressed, mut unchanged, mut inconclusive) =
                (0u32, 0u32, 0u32, 0u32);
            let mut measured = 0u32;
            let mut skipped = 0u32;
            // Steers/denials branch; mismatches need a trusted artifact fixture.
            // Unsupported evidence stays skipped, never measured-clean.
            for r in reflexions.iter().filter(|r| {
                r.trigger == Trigger::Steer.as_str()
                    || r.trigger == Trigger::Denial.as_str()
                    || r.trigger == Trigger::Mismatch.as_str()
            }) {
                match probe::probe_reflection(
                    prepared,
                    provider_cfg,
                    learner.model(),
                    &sessions_dir,
                    r,
                    &arms,
                )
                .await?
                {
                    probe::ProbeResult::Skipped(why) => {
                        skipped += 1;
                        lines.push(format!("{} [{}]: skipped — {why}", r.id, r.trigger));
                    }
                    probe::ProbeResult::Verdicts(b, t, drawn) => {
                        let (mut comparison, provenance) = *drawn;
                        comparison.pointers.proposal_id = Some(proposal_id.clone());
                        probe::store_comparison(
                            &comparisons,
                            provenance,
                            &comparison,
                            &mut stored,
                        )?;
                        // Counted only when the pair *graded* — `compare`
                        // returns `None` on an inconclusive arm. A pair that
                        // ran and concluded nothing is not evidence, and
                        // counting it let an all-inconclusive batch reach
                        // `dispose` as measured-clean and land unmarked on
                        // zero actual verdicts — the exact conflation ("not
                        // measured" read as "measured clean") probation
                        // exists to prevent.
                        match probe::compare(
                            &b,
                            &t,
                            &mut improved,
                            &mut regressed,
                            &mut unchanged,
                            &mut inconclusive,
                        ) {
                            Some(label) => {
                                measured += 1;
                                lines.push(format!("{} [{}]: {label}", r.id, r.trigger));
                            }
                            None => {
                                lines.push(format!("{} [{}]: inconclusive", r.id, r.trigger));
                            }
                        }
                    }
                }
            }
            lines.push(if measured == 0 && inconclusive > 0 {
                // Ran and graded nothing is a different fact from had nothing
                // to run — both land as probation, but the evidence must say
                // which happened.
                format!(
                    "{inconclusive} probe pair(s) ran and none graded (inconclusive); \
                     review by reading"
                )
            } else if measured == 0 && skipped > 0 {
                // Skipped is a third fact: the probe was possible and
                // declined — no rule scoped to that run, or a candidate
                // arm identical to the current one — which is not "had
                // nothing to run".
                format!("{skipped} probe(s) skipped and none ran; review by reading")
            } else if measured == 0 {
                "no trace-gradeable reflections in this batch; review by reading".into()
            } else {
                format!(
                    "candidate vs current rules, replayed on the batch's own interventions: \
                     {improved} improved, {regressed} regressed, {unchanged} unchanged, \
                     {inconclusive} inconclusive"
                )
            });
            let evidence = lines.join("\n");
            // Beside the evidence, not in it: the proposal records what the
            // gate measured, the store what it kept.
            if let Some(line) = stored.line() {
                println!("{domain}: {line}");
            }

            // A candidate that makes any probe worse than what is deployed
            // is refused in both modes — recorded with its evidence, though,
            // because a gate that leaves no trace teaches nobody anything.
            //
            // The three-way split under `--auto` is the D1 ruling made
            // mechanical. `measured == 0` is not a near-miss to be argued
            // about: it is the *common* case, because only steers and denials
            // have a replayable intervention point at all. Treating it as a
            // refusal would silently discard every batch of edits and
            // followups; treating it as a pass would lose the distinction
            // between "measured clean" and "not measured", which is the one
            // thing probation exists to remember.
            let Disposition { status, probation } = dispose(args.auto, regressed, measured);
            if probation {
                stamp_probation(&mut rules, &tallies, region);
            }
            let applied = status == "auto_applied" || status == "auto_applied_probation";
            // The proposal is written whichever way this went. Under `--auto`
            // nobody is going to read it as a decision — it is the audit
            // trail, and it is the only record of *why* a rule set landed or
            // did not, since the gate's probes never reach the validation
            // ledger.
            let proposal = Proposal {
                id: proposal_id,
                domain: domain.clone(),
                status: status.into(),
                reflexion_ids: ids.clone(),
                rules_before: learned_before.clone(),
                rules: rules.clone(),
                evidence: evidence.clone(),
                created_at: chrono::Utc::now().to_rfc3339(),
                // Resolved at birth when the gate decided: nothing is waiting
                // on anyone, and leaving it `None` would make every auto pass
                // read as pending review to `mecha proposals` and to doctor.
                resolved_at: applied
                    .then(|| chrono::Utc::now().to_rfc3339())
                    .or_else(|| {
                        (status == "rejected_by_gate").then(|| chrono::Utc::now().to_rfc3339())
                    }),
                reason: None,
                scope: Some(region.clone()),
            };
            // An applied proposal is written by the commit below, with the
            // rules it records; written here, a crash in between would leave
            // it `auto_applied` over rules that never went live.
            if !applied {
                store.write_proposal(&proposal)?;
            }
            println!(
                "{domain}: proposal {} [{status}] — {} rule(s) from {} reflection(s)",
                proposal.id,
                proposal.rules.len(),
                proposal.reflexion_ids.len()
            );
            println!("{evidence}");
            if status == "pending" {
                println!("review with `mecha proposals show {}`", proposal.id);
                for (text, from, to) in &widenings {
                    println!(
                        "{domain}: would widen (staged) — \"{text}\" loaded with {from}, would \
                         load {to}"
                    );
                }
            }

            if applied {
                let run = LeapRun {
                    id: proposal.id.clone(),
                    domain: domain.clone(),
                    reflexions_processed: ids.len() as u32,
                    rules_before: learned_before.len() as u32,
                    rules_after: rules.len() as u32,
                    created_at: chrono::Utc::now().to_rfc3339(),
                };
                store.commit_rules(&RuleCommit {
                    run,
                    reflexion_ids: ids.clone(),
                    rules: rules.clone(),
                    proposal: Some(proposal.clone()),
                })?;
                for (text, from, to) in &widenings {
                    println!("{domain}: widened — \"{text}\" loaded with {from}, now {to}");
                }
                for r in &rules {
                    println!(
                        "  - {}{}",
                        r.text,
                        if r.probation { "  [probation]" } else { "" }
                    );
                }
                if probation {
                    println!(
                        "  applied on probation: no reflection in this batch had a replayable \
                         intervention point, so the gate could not grade it. Retires at \
                         {} attributed regression(s) rather than {}.",
                        mecha_core::learning::PROBATION_RETIRE_AT,
                        mecha_core::learning::DEFAULT_RETIRE_AT,
                    );
                }
            }

            store.log_pass(&format!(
                "{}[{domain}]: {} rule(s) from {} reflection(s), {status}",
                if applied { "learn" } else { "propose" },
                proposal.rules.len(),
                proposal.reflexion_ids.len()
            ));
            continue;
        }

        let run = LeapRun {
            id: Session::new_id(),
            domain: domain.clone(),
            reflexions_processed: reflexions.len() as u32,
            rules_before: learned_before.len() as u32,
            rules_after: rules.len() as u32,
            created_at: chrono::Utc::now().to_rfc3339(),
        };

        store.commit_rules(&RuleCommit {
            run: run.clone(),
            reflexion_ids: ids.clone(),
            rules: rules.clone(),
            proposal: None,
        })?;
        for (text, from, to) in &widenings {
            println!("{domain}: widened — \"{text}\" loaded with {from}, now {to}");
        }

        println!(
            "{domain}: {} reflection(s) → {} rule(s) (was {})",
            reflexions.len(),
            run.rules_after,
            run.rules_before
        );
        for r in &rules {
            println!("  - {}", r.text);
        }

        store.log_pass(&format!(
            "learn[{domain}]: {} reflection(s), {} → {} rule(s)",
            reflexions.len(),
            run.rules_before,
            run.rules_after
        ));
    }
    Ok(())
}

/// Why one reflection is, or is not, in this pass's pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Admission {
    Processed,
    /// Claimed by a pending proposal.
    Claimed,
    Dropped,
    /// From a session the owner marked as an experiment (ruling 4D): not
    /// the owner's work, so no lesson about the owner comes from it.
    Withdrawn,
    /// A mismatch with no verified failure behind it.
    Unsupported,
    /// Held back by the provenance gate.
    Origin,
    /// Held back by D3's attribution, as this class.
    Attribution(mecha_core::attribution::Class),
    Admitted,
}

/// The pool's gates, in order — pure, so what reaches a learner is tested
/// without one.
fn admission(
    r: &mecha_core::learning::Reflexion,
    claimed: &BTreeSet<String>,
    withdrawn: &BTreeSet<String>,
) -> Admission {
    if r.is_processed {
        return Admission::Processed;
    }
    // The owner's mark on the session, before a pending proposal's claim:
    // `proposals accept` refuses a proposal holding one, so it is withheld,
    // not awaiting review (review of #382). Not over the owner's own drop,
    // which is the more specific act and keeps its own count.
    if withdrawn.contains(&r.session_id) && r.dropped_at.is_none() {
        return Admission::Withdrawn;
    }
    if claimed.contains(&r.id) {
        return Admission::Claimed;
    }
    // The owner's own refusal outranks a provenance argument the same
    // way `learnable()` orders them — checked first and counted
    // separately, or a person dropping lessons they disagree with would
    // read back as "excluded by origin", which is the gate's doing
    // reported as though it were theirs.
    if r.dropped_at.is_some() {
        return Admission::Dropped;
    }
    if r.trigger == Trigger::Mismatch.as_str()
        && !serde_json::from_str::<mecha_core::planning::StepFeedback>(&r.context)
            .is_ok_and(|s| s.learnable_failure())
    {
        return Admission::Unsupported;
    }
    // Structural, before any prompt is built: a lesson drawn while
    // third-party content sat in context must never become a rule that
    // rides in every future run's system prompt. Excluded here rather
    // than scored inside the consolidation — no amount of confidence
    // promotes untrusted evidence.
    if !r.learnable() {
        return Admission::Origin;
    }
    // The attribution half, after provenance: **a behaviour rule is mined
    // only from a behaviour error** (mecha-graph's D3, row 2e-3). A data
    // error is the source's to repair and a gap is a retrieval target;
    // neither teaches the agent anything. Unknown — no attribution
    // recorded, or none placeable — is never clean. Left unprocessed,
    // like every exclusion here: an owner's edit admits it.
    if let Some(class) = r.attribution_withholds() {
        return Admission::Attribution(class);
    }
    Admission::Admitted
}

/// One line per class `learn` held back on attribution, so a withheld
/// lesson is seen and never mistaken for an empty pool: a data error names
/// where its repair goes, a gap that it is a retrieval target, and an
/// unknown that it is counted rather than mined.
fn withheld_lines(withheld: &BTreeMap<mecha_core::attribution::Class, usize>) -> Vec<String> {
    use mecha_core::attribution::Class;
    withheld
        .iter()
        .filter(|(_, n)| **n > 0)
        .map(|(class, n)| match class {
            Class::Data => format!(
                "{n} reflection(s) attributed to a data error — the run used what it was \
                 given; the source is repaired, never a behaviour rule"
            ),
            Class::Gap => format!(
                "{n} reflection(s) attributed to a gap — the run was given neither value; \
                 a retrieval target, never a behaviour rule"
            ),
            // Behaviour is never withheld; Unknown and anything a newer
            // build writes read the same way.
            _ => format!(
                "{n} reflection(s) with no behaviour attribution — recorded before it, or \
                 not placeable — counted, never mined (`mecha reflections` shows each)"
            ),
        })
        .collect()
}

/// The attributed lessons `learn` admitted, split by why they are behaviour:
/// the reflector named no fact at issue, or the run had been given the
/// right value. The first half is the one a reflector can reach by never
/// answering `true`, so its share is printed beside the whole rather than
/// left for a reader to infer from an absence of withheld lines.
#[derive(Debug, Default, PartialEq)]
struct AdmittedBases {
    no_fact: usize,
    placed: usize,
}

impl AdmittedBases {
    fn count(&mut self, r: &mecha_core::learning::Reflexion) {
        use mecha_core::attribution::{in_scope, Basis};
        if r.edited_at.is_some() || !in_scope(&r.domain, &r.trigger) {
            return;
        }
        match r.attribution.as_ref().map(|a| a.basis) {
            Some(Basis::NoFact) => self.no_fact += 1,
            Some(_) => self.placed += 1,
            None => {}
        }
    }

    fn line(&self) -> Option<String> {
        let all = self.no_fact + self.placed;
        (all > 0).then(|| {
            format!(
                "{all} attributed correction(s) admitted as behaviour: {} named no fact at \
                 issue, {} had the right value in what the run read",
                self.no_fact, self.placed
            )
        })
    }
}

/// R34's lines for the learn log: rules toward a closed goal by id with why,
/// waiting reflections toward one, and each goal the stores could not
/// answer for — the last never folded into "nothing is dark". Empty only
/// when the readout found nothing closed and nothing unknown.
fn closed_goal_lines(read: &mecha_core::learning::ClosedGoals) -> Vec<String> {
    let mut out = Vec::new();
    if !read.rules.is_empty() {
        let named: Vec<String> = read
            .rules
            .iter()
            .map(|(domain, rule, why)| format!("{domain}/{rule} ({why})"))
            .collect();
        out.push(format!(
            "{} active rule(s) are scoped to a goal that has closed and load nowhere: {} — \
             each widens only when the lesson is restated toward another goal; `mecha rules` \
             marks them",
            read.rules.len(),
            named.join(", ")
        ));
    }
    if read.reflections > 0 {
        out.push(format!(
            "{} waiting reflection(s) were recorded toward a goal that has closed; a rule \
             learned from them alone would load nowhere",
            read.reflections
        ));
    }
    if !read.unknown.is_empty() {
        let goals: Vec<String> = read
            .unknown
            .iter()
            .map(|(goal, why)| format!("{goal}: {why}"))
            .collect();
        out.push(format!(
            "whether {} active rule(s) and {} waiting reflection(s) are dark is unknown — \
             their goal could not be read ({})",
            read.unknown_rules,
            read.unknown_reflections,
            goals.join("; ")
        ));
    }
    out
}

/// The rules whose scope this batch widened: same id, a scope that now
/// names fewer tools. What the pass prints so a widening is visible in the
/// log the moment it happens rather than only on the roster.
fn widened(
    before: &[mecha_core::learning::Rule],
    after: &[mecha_core::learning::Rule],
) -> Vec<(String, String, String)> {
    let loads = |r: &mecha_core::learning::Rule| match &r.scope {
        Some(s) if !s.is_standing() => s.describe(),
        _ => "everywhere".to_string(),
    };
    // Every scope key counts, not the tools alone: a widening that drops
    // the workspace and keeps the tools is a widening (found on review).
    let keys = |r: &mecha_core::learning::Rule| {
        r.scope.as_ref().map_or(0, |s| {
            let s = s.scope();
            s.tools.len()
                + usize::from(s.workspace.is_some())
                + usize::from(s.surface.is_some())
                + usize::from(s.goal.is_some())
        })
    };
    after
        .iter()
        .filter_map(|r| {
            let prev = before.iter().find(|p| p.id.is_some() && p.id == r.id)?;
            // Fewer keys is wider; a scope that merely changed is not a
            // widening and must not be announced as one.
            (keys(r) < keys(prev)).then(|| (r.text.clone(), loads(prev), loads(r)))
        })
        .collect()
}

/// Whether a proposal already argued exactly this batch of reflections.
fn already_argued(
    proposals: &[mecha_core::learning::Proposal],
    domain: &str,
    batch: &[mecha_core::learning::Reflexion],
) -> bool {
    let ids: std::collections::BTreeSet<&str> = batch.iter().map(|r| r.id.as_str()).collect();
    proposals.iter().any(|p| {
        p.domain == domain
            && p.reflexion_ids.len() == ids.len()
            && p.reflexion_ids.iter().all(|id| ids.contains(id.as_str()))
    })
}

#[cfg(test)]
mod commit_order_tests {
    /// Read from the source, as the lock tests are: the path makes model
    /// calls. The gated path used to write an applied proposal ahead of its
    /// rules, so a crash in between left `auto_applied` over rules that never
    /// went live. An applied proposal now travels inside the commit, and the
    /// only direct write is for one that was not applied.
    #[test]
    fn an_applied_proposal_is_written_by_the_commit_not_before_it() {
        let src = include_str!("learn.rs");
        let code = src.split("#[cfg(test)]").next().unwrap();
        let direct: Vec<usize> = code
            .match_indices("store.write_proposal(&proposal)")
            .map(|(i, _)| i)
            .collect();
        assert_eq!(direct.len(), 1, "one direct proposal write");
        let guard = code[..direct[0]]
            .rfind("if !applied {")
            .expect("no applied guard");
        assert!(
            direct[0] - guard < 80,
            "the direct write is the unapplied branch"
        );
        assert!(
            code.contains("proposal: Some(proposal.clone()),"),
            "the applied proposal rides in the commit"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{already_argued, closed_goal_lines, dispose, hold_out, stamp_probation, widened};
    use mecha_core::learning::Reflexion;
    use mecha_core::situation::Situation;
    use std::collections::BTreeMap;

    /// R34 in the learn log: a rule toward a closed goal is named with why,
    /// waiting reflections are counted, and an unread board is a line of
    /// its own — never silence, which would read as "nothing is dark".
    #[test]
    fn the_learn_log_names_rules_toward_a_closed_goal_and_says_when_it_cannot_tell() {
        use mecha_core::learning::ClosedGoals;
        assert!(closed_goal_lines(&ClosedGoals::default()).is_empty());
        let read = ClosedGoals {
            rules: vec![(
                "behavior".into(),
                "r-done".into(),
                "task:t-done is done".into(),
            )],
            reflections: 2,
            ..Default::default()
        };
        let lines = closed_goal_lines(&read);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with("1 active rule(s)"), "{}", lines[0]);
        assert!(lines[0].contains("behavior/r-done (task:t-done is done)"));
        assert!(lines[1].starts_with("2 waiting reflection(s)"));
        let unread = ClosedGoals {
            unknown: vec![(
                "task:t-open".into(),
                "the board could not be read: no graph server".into(),
            )],
            unknown_rules: 1,
            ..Default::default()
        };
        let lines = closed_goal_lines(&unread);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("is unknown"), "{}", lines[0]);
        assert!(lines[0].contains("no graph server"));
    }

    /// A widening is reported by id: the same rule, a scope that names
    /// fewer tools. A new rule, an unchanged one and a pre-identity one are
    /// not widenings.
    #[test]
    fn a_widening_is_reported_by_id_and_nothing_else_is() {
        use mecha_core::learning::Rule;
        use mecha_core::situation::Situation;
        let scoped = |id: &str, tools: &[&str]| Rule {
            text: format!("Rule {id}."),
            id: Some(id.into()),
            scope: Some(Situation::of_run(
                &tools.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
                None,
            )),
            ..Default::default()
        };
        let at = |id: &str, tools: &[&str], w: &str| Rule {
            scope: Some(Situation::of_run(
                &tools.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
                Some(std::path::Path::new(w)),
            )),
            ..scoped(id, tools)
        };
        let toward = |id: &str, tools: &[&str], g: &str| Rule {
            scope: Some(
                Situation::of_run(
                    &tools.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
                    None,
                )
                .toward(Some(mecha_core::situation::GoalKey::Named(
                    g.parse().unwrap(),
                ))),
            ),
            ..scoped(id, tools)
        };
        let before = vec![
            scoped("a", &["shell"]),
            scoped("b", &["fs_read"]),
            scoped("d", &["shell"]),
            at("e", &["shell"], "/a"),
            toward("f", &["shell"], "trigger:morning"),
        ];
        let mut after = vec![
            scoped("a", &[]),
            // Narrowed, not widened: a scope change the other way.
            scoped("d", &["fs_write", "shell"]),
            scoped("b", &["fs_read"]),
            scoped("c", &["shell"]),
            // Same tools, workspace dropped: a widening, and one the
            // tool count alone could not see (fails on the old closure).
            scoped("e", &["shell"]),
            // Same tools, goal dropped: a widening too.
            scoped("f", &["shell"]),
        ];
        after.push(Rule {
            text: "No id.".into(),
            ..Default::default()
        });
        let out = widened(&before, &after);
        assert_eq!(
            out,
            vec![
                (
                    "Rule a.".to_string(),
                    "shell".to_string(),
                    "everywhere".to_string()
                ),
                (
                    "Rule e.".to_string(),
                    "shell · /a".to_string(),
                    "shell".to_string()
                ),
                (
                    "Rule f.".to_string(),
                    "shell · trigger:morning".to_string(),
                    "shell".to_string()
                ),
            ]
        );
    }

    /// A `shell` batch on probation stamps its own rules and leaves the
    /// standing rule it carried through on the ordinary leash. Fails on the
    /// unscoped stamp, which marked every ungraded rule in the domain.
    #[test]
    fn probation_stamps_only_the_batch_region() {
        use mecha_core::learning::Rule;
        use mecha_core::situation::Situation;
        let shell = Situation::of_run(&["shell".into()], None);
        let mut rules = vec![
            Rule {
                text: "Standing, carried through.".into(),
                id: Some("r-standing".into()),
                ..Default::default()
            },
            Rule {
                text: "New shell rule.".into(),
                id: Some("r-shell".into()),
                scope: Some(shell.clone()),
                ..Default::default()
            },
        ];
        stamp_probation(&mut rules, &BTreeMap::new(), &shell);
        assert!(!rules[0].probation, "not this batch's to stamp");
        assert!(rules[1].probation);
    }

    /// The brake compares one region's batch against the proposals, so a
    /// shell batch already argued waits while a new standing batch in the
    /// same domain still learns.
    #[test]
    fn the_argued_brake_is_per_batch_not_per_domain() {
        use mecha_core::learning::{Proposal, Reflexion};
        let refl = |id: &str| Reflexion {
            goals: Vec::new(),
            id: id.into(),
            domain: "behavior".into(),
            session_id: "s".into(),
            trigger: "denial".into(),
            context: String::new(),
            intervention: String::new(),
            reflexion_text: String::new(),
            error_type: None,
            confidence: None,
            is_processed: false,
            leap_run_id: None,
            created_at: String::new(),
            origin: mecha_core::learning::Origin::Clean,
            evidence: mecha_core::learning::Evidence::Full,
            edited_at: None,
            dropped_at: None,
            dropped_reason: None,
            situation: None,
            situation_recomputed_at: None,
            attribution: None,
        };
        let argued = Proposal {
            id: "p".into(),
            domain: "behavior".into(),
            status: "rejected_by_gate".into(),
            reflexion_ids: vec!["a".into(), "b".into()],
            rules_before: Vec::new(),
            rules: Vec::new(),
            evidence: String::new(),
            created_at: String::new(),
            resolved_at: None,
            reason: None,
            scope: None,
        };
        assert!(already_argued(
            std::slice::from_ref(&argued),
            "behavior",
            &[refl("a"), refl("b")]
        ));
        assert!(!already_argued(
            std::slice::from_ref(&argued),
            "behavior",
            &[refl("a")]
        ));
        assert!(!already_argued(
            std::slice::from_ref(&argued),
            "behavior",
            &[refl("c")]
        ));
        assert!(!already_argued(
            &[argued],
            "writing",
            &[refl("a"), refl("b")]
        ));
    }

    /// Probation marks what this pass could not grade — never a rule the
    /// ledger has already measured. A consolidation is a full replacement, so
    /// the candidate set carries forward long-standing rules with records; on
    /// the old behaviour every one of them was stamped "applied ungraded" and
    /// `rules list` reported measured-clean rules as probationary
    /// indefinitely, since the retirement-side clear only persists when a
    /// domain has a conviction to write.
    #[test]
    fn probation_lands_only_on_rules_the_ledger_never_graded() {
        use mecha_core::learning::{Rule, RuleTally};
        let rule = |id: Option<&str>, probation: bool| Rule {
            text: "r".into(),
            id: id.map(Into::into),
            probation,
            ..Default::default()
        };
        let mut rules = vec![
            rule(Some("measured"), false),
            // Probationary from an earlier pass, since graded clean: the
            // release clears it, and this write persists the clear.
            rule(Some("measured-probationary"), true),
            rule(Some("unmeasured"), false),
            // Pre-identity: no id, so no tally can exist — unmeasured.
            rule(None, false),
            // Born graded, and its only verdicts are its convictions. The
            // stamp must not leash it: stamping asks "born ungraded?", and
            // any graded row answers no — while the *release* predicate,
            // which its convictions fail, must not be the one deciding.
            // Fails on the shared-predicate version, where this rule came
            // out probationary with threshold 3 silently dropped to 2.
            rule(Some("convicted-born-graded"), false),
            // Probationary and convicted: the leash it is on must survive
            // both the stamp and the trailing release.
            rule(Some("convicted-probationary"), true),
        ];
        let retired = Rule {
            retired_at: Some("2026-08-01T00:00:00Z".into()),
            ..rule(Some("retired"), false)
        };
        rules.push(retired);

        // Rows placed in the standing region: a release counts only rows
        // that exercised the rule, and a row with no region exercises none.
        let placed = |observations: u32, graded: u32, regressed: u32, attributed: u32| {
            use mecha_core::learning::RegionTally;
            use mecha_core::situation::Situation;
            let counts = RegionTally {
                observations,
                graded,
                improved: 0,
                regressed,
                attributed_regressions: attributed,
            };
            let mut regions = std::collections::BTreeMap::new();
            regions.insert(Situation::default().key(), (Situation::default(), counts));
            RuleTally {
                observations,
                graded,
                regressed,
                attributed_regressions: attributed,
                regions,
                ..Default::default()
            }
        };
        let mut tallies = std::collections::BTreeMap::new();
        for id in ["measured", "measured-probationary"] {
            // Graded, not merely covered: release keys on verdicts, and
            // observations alone would read as four probes that ran and
            // graded nothing — which releases no leash.
            tallies.insert(id.to_string(), placed(4, 4, 0, 0));
        }
        for id in ["convicted-born-graded", "convicted-probationary"] {
            tallies.insert(id.to_string(), placed(1, 1, 1, 1));
        }

        stamp_probation(
            &mut rules,
            &tallies,
            &mecha_core::situation::Situation::default(),
        );

        let by_id = |want: Option<&str>| {
            rules
                .iter()
                .find(|r| r.id.as_deref() == want)
                .unwrap()
                .probation
        };
        assert!(!by_id(Some("measured")), "a graded rule is not ungraded");
        assert!(
            !by_id(Some("measured-probationary")),
            "the ledger takes back what it has graded"
        );
        assert!(
            by_id(Some("unmeasured")),
            "never graded — the leash applies"
        );
        assert!(by_id(None), "no id means no tally can ever exist: ungraded");
        assert!(
            !by_id(Some("retired")),
            "a retired rule rides in no prompt and wears no leash"
        );
        assert!(
            !by_id(Some("convicted-born-graded")),
            "a born-graded rule must not be leashed by its own convictions"
        );
        assert!(
            by_id(Some("convicted-probationary")),
            "a convicted probationary rule stays on the leash its convictions argue to"
        );
    }

    /// **The three-way split, which is the whole of `--auto`.**
    ///
    /// Fails on the old behaviour: there were two outcomes, and the only
    /// non-refusal was `pending` — a human. That is how 27 reflections came
    /// to sit behind four proposals nobody read.
    #[test]
    fn a_regression_is_refused_in_both_modes_and_nothing_else_can_talk_past_it() {
        for auto in [true, false] {
            let d = dispose(auto, 1, 9);
            assert_eq!(d.status, "rejected_by_gate", "auto={auto}");
            assert!(!d.probation);
            // Even with nothing else measured, a regression still refuses.
            assert_eq!(dispose(auto, 2, 0).status, "rejected_by_gate");
        }
    }

    #[test]
    fn measured_clean_applies_unmarked_under_auto_and_still_waits_under_propose() {
        let auto = dispose(true, 0, 6);
        assert_eq!(auto.status, "auto_applied");
        assert!(!auto.probation, "measured clean is not probation");

        let propose = dispose(false, 0, 6);
        assert_eq!(propose.status, "pending");
        assert!(!propose.probation);
    }

    /// The common case, not a corner: only steers and denials are replayable,
    /// so every batch of edits and followups grades zero. Refusing here would
    /// discard the majority of the corpus.
    #[test]
    fn an_ungradeable_batch_applies_marked_under_auto_and_reaches_a_human_under_propose() {
        let auto = dispose(true, 0, 0);
        assert_eq!(auto.status, "auto_applied_probation");
        assert!(
            auto.probation,
            "ungraded rules must be marked or the leash means nothing"
        );

        // `--propose` never applies, so an ungradeable batch is still a
        // person's to read rather than something marked and shipped.
        let propose = dispose(false, 0, 0);
        assert_eq!(propose.status, "pending");
        assert!(!propose.probation);
    }

    /// Lessons `r00`.. each about one tool; an empty name is the standing batch.
    fn lessons(tools: &[&str]) -> Vec<Reflexion> {
        tools
            .iter()
            .enumerate()
            .map(|(i, tool)| {
                let mut r: Reflexion = serde_json::from_value(serde_json::json!({
                    "id": format!("r{i:02}"), "domain": "behavior", "session_id": "s",
                    "trigger": "steer", "context": "", "intervention": "",
                    "reflexion_text": "Check first.", "is_processed": false,
                    "created_at": "",
                }))
                .unwrap();
                if !tool.is_empty() {
                    r.situation = Some(Situation::recorded(
                        &[tool.to_string()],
                        "steer",
                        None,
                        None,
                    ));
                }
                r
            })
            .collect()
    }

    fn standing(n: usize) -> Vec<Reflexion> {
        lessons(&vec![""; n])
    }

    #[test]
    fn a_zero_fraction_holds_out_nothing() {
        assert!(hold_out(&standing(10), 0.0, 3).is_empty());
    }

    #[test]
    fn a_fraction_takes_every_kth_by_id() {
        let held = hold_out(&standing(10), 0.5, 3);
        assert_eq!(held.len(), 5);
        assert!(held.contains("r01") && held.contains("r09"));
        assert!(!held.contains("r00"));

        let held = hold_out(&standing(12), 0.25, 3);
        assert_eq!(held.len(), 3);
        assert!(held.contains("r03") && held.contains("r07") && held.contains("r11"));
    }

    #[test]
    fn the_order_reflections_arrive_in_does_not_change_the_holdout() {
        // The store returns append order; validate must see the same set
        // whatever order a later pass happens to read them in.
        let mut shuffled = standing(9);
        shuffled.reverse();
        assert_eq!(hold_out(&standing(9), 0.5, 3), hold_out(&shuffled, 0.5, 3));
    }

    #[test]
    fn a_large_fraction_still_leaves_something_to_learn_from() {
        // Rounds to a stride of 1 without the floor, holding out every
        // reflection and turning the pass into a no-op that looks like a run.
        let held = hold_out(&standing(8), 0.9, 3);
        assert!(held.len() < 8, "held out everything: {held:?}");
        assert_eq!(held.len(), 4);
    }

    /// Fails on the holdout taken off the whole domain, which held `r03`,
    /// `r07` and `r11` and left the mail batch at two every night.
    #[test]
    fn waiting_lessons_are_the_holdout_before_a_ready_batch_is() {
        let pool = lessons(&[
            "todo",
            "fs_edit",
            "image_generate",
            "mail__mail_reply",
            "mail__mail_search",
            "shell",
            "docs__docs_create",
            "mail__mail_get_thread",
            "",
            "",
            "mail__mail_attachment_get",
            "browse",
        ]);
        assert!(hold_out(&pool, 0.25, 3).is_empty());
    }

    #[test]
    fn a_ready_batch_gives_only_what_it_has_past_the_floor() {
        // Eight lessons, a quarter is two, and one is waiting: the ready
        // batches owe one. The fourth by id is shell's, which has none to
        // spare, so the standing batch gives it.
        let pool = lessons(&["", "", "shell", "shell", "shell", "", "", "todo"]);
        let held = hold_out(&pool, 0.25, 3);
        assert_eq!(held.into_iter().collect::<Vec<_>>(), ["r00"]);

        // Everything at the floor: learned now, and nothing is held.
        assert!(hold_out(&lessons(&["", "", "", "shell", "shell", "shell"]), 0.5, 3).is_empty());
    }

    /// **A behaviour rule is mined only from a behaviour error** (D3, row
    /// 2e-3): a data error, a gap and an unplaceable correction never reach
    /// a learner, each counted under its class, while the same reflection
    /// attributed to the agent does. Not vacuous: every one of them passes
    /// the provenance gate, which was the pool's last gate before this row —
    /// on that tree all of them were admitted.
    #[test]
    fn no_behaviour_rule_is_mined_from_a_data_error_a_gap_or_an_unknown() {
        use super::{admission, Admission};
        use mecha_core::attribution::{Attribution, Basis, Class};
        use mecha_core::learning::{Evidence, Origin, Reflexion};
        let refl = |trigger: &str, basis: Option<Basis>| Reflexion {
            goals: Vec::new(),
            id: "r".into(),
            domain: "behavior".into(),
            session_id: "s".into(),
            trigger: trigger.into(),
            context: String::new(),
            intervention: "No, Dana is at Lakeside Institute now.".into(),
            reflexion_text: "Check the employer before writing.".into(),
            error_type: None,
            confidence: None,
            is_processed: false,
            leap_run_id: None,
            created_at: String::new(),
            origin: Origin::Clean,
            evidence: Evidence::Full,
            edited_at: None,
            dropped_at: None,
            dropped_reason: None,
            situation: None,
            situation_recomputed_at: None,
            attribution: basis.map(|b| Attribution::new(b, None, None)),
        };
        let none = std::collections::BTreeSet::new();
        for (basis, class) in [
            (Some(Basis::WrongGiven), Class::Data),
            (Some(Basis::NeitherGiven), Class::Gap),
            (Some(Basis::Ungrounded), Class::Unknown),
            (Some(Basis::NotAnswered), Class::Unknown),
            // Recorded before attribution existed: unknown, never clean.
            (None, Class::Unknown),
        ] {
            for trigger in ["steer", "denial", "followup", "reject"] {
                let r = refl(trigger, basis);
                assert!(r.learnable(), "the provenance gate admits it");
                assert_eq!(
                    admission(&r, &none, &none),
                    Admission::Attribution(class),
                    "{trigger} {basis:?}"
                );
            }
        }
        for basis in [Basis::RightGiven, Basis::NoFact] {
            assert_eq!(
                admission(&refl("steer", Some(basis)), &none, &none),
                Admission::Admitted
            );
        }
        // Outside D3's table, admitted as before: a writing edit teaches
        // the owner's voice, not the agent's behaviour.
        let mut edit = refl("edit", None);
        edit.domain = "writing".into();
        assert_eq!(admission(&edit, &none, &none), Admission::Admitted);
        // The owner's own words outrank the class, as they outrank origin.
        let mut owned = refl("steer", Some(Basis::WrongGiven));
        owned.edited_at = Some("2026-09-26T00:00:00Z".into());
        assert_eq!(admission(&owned, &none, &none), Admission::Admitted);
        // And provenance still decides first: the gate it was is unchanged.
        let mut tainted = refl("steer", Some(Basis::RightGiven));
        tainted.origin = Origin::Untrusted;
        assert_eq!(admission(&tainted, &none, &none), Admission::Origin);
        // The owner's mark on its session withholds a lesson that would
        // otherwise be admitted (ruling 4D), and a drop still reads as the
        // owner's drop, not as the mark.
        let marked: std::collections::BTreeSet<String> = ["s".to_string()].into();
        let admitted = refl("steer", Some(Basis::NoFact));
        assert_eq!(admission(&admitted, &none, &none), Admission::Admitted);
        assert_eq!(admission(&admitted, &none, &marked), Admission::Withdrawn);
        // Checked before a pending proposal's claim: `proposals accept`
        // refuses a proposal holding it, so it is not awaiting review.
        let claimed: std::collections::BTreeSet<String> = [admitted.id.clone()].into();
        assert_eq!(admission(&admitted, &claimed, &none), Admission::Claimed);
        assert_eq!(
            admission(&admitted, &claimed, &marked),
            Admission::Withdrawn
        );
        // The owner's own drop keeps its count under a mark: the more
        // specific act (review of #382).
        let mut dropped = refl("steer", Some(Basis::NoFact));
        dropped.dropped_at = Some("2026-09-28T00:00:00Z".into());
        assert_eq!(admission(&dropped, &none, &marked), Admission::Dropped);
    }

    #[test]
    fn the_learn_log_counts_what_the_attribution_gate_let_through_by_basis() {
        use super::AdmittedBases;
        use mecha_core::attribution::{Attribution, Basis};
        use mecha_core::learning::{Evidence, Origin, Reflexion};
        let with = |basis: Option<Basis>| Reflexion {
            goals: Vec::new(),
            id: "r".into(),
            domain: "behavior".into(),
            session_id: "s".into(),
            trigger: "steer".into(),
            context: String::new(),
            intervention: "No, not like that.".into(),
            reflexion_text: "Ask before rewriting.".into(),
            error_type: None,
            confidence: None,
            is_processed: false,
            leap_run_id: None,
            created_at: String::new(),
            origin: Origin::Clean,
            evidence: Evidence::Full,
            edited_at: None,
            dropped_at: None,
            dropped_reason: None,
            situation: None,
            situation_recomputed_at: None,
            attribution: basis.map(|b| Attribution::new(b, None, None)),
        };
        let mut bases = AdmittedBases::default();
        assert_eq!(
            bases.line(),
            None,
            "nothing attributed is no line, not zeros"
        );
        bases.count(&with(None));
        assert_eq!(
            bases.line(),
            None,
            "an unattributed record is not counted here"
        );
        for b in [Basis::NoFact, Basis::NoFact, Basis::RightGiven] {
            bases.count(&with(Some(b)));
        }
        assert_eq!(
            bases.line().unwrap(),
            "3 attributed correction(s) admitted as behaviour: 2 named no fact at issue, \
             1 had the right value in what the run read"
        );
    }

    #[test]
    fn the_learn_log_names_each_withheld_class_and_what_happens_to_it() {
        use super::withheld_lines;
        use mecha_core::attribution::Class;
        assert!(withheld_lines(&BTreeMap::new()).is_empty());
        let lines = withheld_lines(&BTreeMap::from([
            (Class::Data, 2),
            (Class::Gap, 1),
            (Class::Unknown, 3),
        ]));
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("2 reflection(s) attributed to a data error"));
        assert!(lines[1].starts_with("1 reflection(s) attributed to a gap"));
        assert!(lines[2].contains("counted, never mined"));
    }
}
