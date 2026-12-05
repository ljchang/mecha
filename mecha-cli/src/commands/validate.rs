//! `mecha validate` — measure whether the learned rules actually help.
//!
//! Every trigger gets a counterfactual probe, and the two kinds are graded
//! differently on purpose:
//!
//! - **Followups** re-ask the user's corrective turn against the rebuilt
//!   conversation, with and without the rules, and a judge grades both
//!   answers. Judge-graded, so a single flip is a prompt to read the two
//!   answers, not a result.
//! - **Steers and denials** land mid-run, so their probes *branch* the
//!   recording at the intervention — the recorded messages before it are
//!   resubmitted verbatim, steering text stripped, and the model generates
//!   only the continuation, which makes the replay the no-steer
//!   counterfactual by construction and pre-point divergence impossible —
//!   once per arm, and the verdict is structural: did the model do the
//!   steered thing without the steer, did it repeat the exact call the user
//!   refused. Trace-graded, no judge. See [`mecha_core::counterfactual`]
//!   for the verdict semantics.
//!
//! A rule set that does not move these verdicts on reflections it did not
//! train on is prompt clutter, and `mecha learn --holdout` exists to keep
//! such reflections available.
//!
//! Every probe's outcome is appended to the store's **validation ledger**
//! (`validations.jsonl`), keyed to the exact rule set measured — printed
//! numbers are a report, the ledger is evidence, and `mecha rules` folds it
//! into per-rule tallies. When a trace-graded probe *regresses* (passes
//! rules-free, fails with the rules), the probe **bisects** the active
//! learned rules against the same recorded prefix to name the rule that
//! flips it, and the attribution lands in the ledger too. Bisection assumes
//! a single culprit; a regression that needs several rules together, or one
//! the user's own rules cause, is recorded unattributed — never guessed.

use crate::{probe, setup, GlobalOpts};
use anyhow::{Context, Result};
use mecha_core::comparison::{Arm, Outcome, Role};
use mecha_core::config::{Config, ProviderConfig};
use mecha_core::counterfactual::ProbeVerdict;
use mecha_core::eval::Judge;
use mecha_core::learning::{
    domain_rules_section_for, rules_hash, wrap_rules_block, LearningStore, Origin, Reflexion, Rule,
    Trigger, ValidationAttempt, ValidationRecord,
};
use mecha_core::session::Session;
use mecha_core::situation::Situation;
use std::collections::BTreeMap;

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Repeat unchanged probe inputs deliberately. By default only fresh inputs,
    /// transient failures, and regressions awaiting confirmation run again.
    #[arg(long)]
    pub repeat: bool,

    /// Provider entry the judge runs on. Defaults to the model under test,
    /// which is worth avoiding for the usual reason.
    #[arg(long)]
    pub judge_provider: Option<String>,

    /// Judge model id.
    #[arg(long)]
    pub judge_model: Option<String>,

    /// Only validate reflections not yet consumed by a learn pass — the
    /// held-out set `mecha learn --holdout` leaves.
    #[arg(long)]
    pub unprocessed_only: bool,

    /// Probe only these triggers (comma-separated: steer, denial, followup, mismatch).
    /// Mismatches require an owner-supplied artifact fixture. Default is all four.
    #[arg(long, value_delimiter = ',')]
    pub trigger: Vec<String>,

    /// Skip the bisection that attributes a regression to one rule.
    /// Regressions are still recorded in the ledger, just unattributed.
    #[arg(long)]
    pub no_attribute: bool,

    /// Also probe up to this many reflections per (rule, region) pair the
    /// ledger has never graded — the replay budget that goes to sessions
    /// inside a rule's region rather than to whatever is unprocessed
    /// (`GOAL-SYSTEM-DESIGN.md` §17.4). A widened rule is thereby probed in
    /// each sub-region it widened over. Coverage reflections may already be
    /// processed, and the report says so; `0` adds none.
    #[arg(long, default_value_t = 0)]
    pub cover: usize,
}

/// The active learned rules as a flat list, with what a bisection needs to
/// rebuild a candidate block from any subset of them.
pub(crate) struct RuleSurface {
    /// `(domain, rule)`, in domain order — the ledger's `rule_ids` and the
    /// bisection's index space.
    flat: Vec<(String, Rule)>,
    user_by_domain: BTreeMap<String, Vec<Rule>>,
}

impl RuleSurface {
    /// Loads the **run domains only** (`RUN_DOMAINS`). A probe replays a
    /// tool-having run, so its block must be one such a run can carry: the
    /// `triage` domain rides in the mail classifier's tool-less pass and
    /// nowhere else, and `Reflexion::learnable`'s untrusted-origin exemption
    /// for it is argued from exactly that — a triage rule in a probe prompt
    /// would put mail-derived text in front of an agent with tools, and a
    /// ledger row naming its id would charge observations to a rule the
    /// measured run could never have had (found on review).
    pub(crate) fn load(store: &LearningStore) -> Result<Self> {
        let mut flat = Vec::new();
        let mut user_by_domain = BTreeMap::new();
        for domain in mecha_core::learning::RUN_DOMAINS {
            let domain = domain.to_string();
            user_by_domain.insert(domain.clone(), store.user_rules(&domain)?);
            for rule in store.learned_rules(&domain)? {
                if rule.active() {
                    flat.push((domain.clone(), rule));
                }
            }
        }
        Ok(RuleSurface {
            flat,
            user_by_domain,
        })
    }

    /// Indices into `flat` of the rules a run in `run`'s situation carries
    /// — the measured block for a probe over that run, and the bisection's
    /// space. A rule scoped to a tool the run never registered is not in
    /// the block, so it cannot be observed or convicted there.
    pub(crate) fn carried(&self, run: &Situation) -> Vec<usize> {
        self.flat
            .iter()
            .enumerate()
            .filter(|(_, (_, r))| r.scope.as_ref().is_none_or(|s| s.matches(run)))
            .map(|(i, _)| i)
            .collect()
    }

    /// Ids of the selected rules — what a ledger row charges its observation
    /// to. Rules from before identity existed have none; they ride, but no
    /// tally can accumulate against them.
    fn rule_ids(&self, selected: &[usize]) -> Vec<String> {
        selected
            .iter()
            .filter_map(|i| self.flat[*i].1.id.clone())
            .collect()
    }

    /// Render the block a run in `run`'s situation would see if only the
    /// selected learned rules (by index into `flat`) existed. User rules
    /// are not on trial and an arm without them would measure a deployment
    /// that cannot exist — but they ride under the same scope filter the
    /// run path applies (`domain_rules_section_for`), because a hand-scoped
    /// user rule a real run in this situation drops must not ride in the
    /// measured arm either (found on review).
    pub(crate) fn block_with(&self, selected: &[usize], run: &Situation) -> Option<String> {
        let mut sections = Vec::new();
        for (domain, user) in &self.user_by_domain {
            let learned: Vec<Rule> = self
                .flat
                .iter()
                .enumerate()
                .filter(|(i, (d, _))| d == domain && selected.contains(i))
                .map(|(_, (_, r))| r.clone())
                .collect();
            sections.extend(domain_rules_section_for(domain, user, &learned, run));
        }
        wrap_rules_block(sections)
    }
}

/// Bisect a confirmed regression down to one learned rule.
///
/// Precondition: rules-free passed, the full block failed. Every test drives
/// the same recorded prefix under a block holding a subset of the learned
/// rules; if the probe still fails, the culprit is inside the subset. Returns
/// the index of the single rule that flips the verdict, or `None` when no
/// single rule does — the user's rules alone regress it, several rules only
/// fail together, or an arm came back inconclusive. `None` is an honest
/// answer: attribution must never be a guess, because retirement argues from
/// it.
async fn attribute_regression(
    prepared: &setup::Prepared,
    provider_cfg: &ProviderConfig,
    model: &str,
    prep: &probe::ProbePrep,
    surface: &RuleSurface,
    carried: &[usize],
) -> Result<Option<usize>> {
    if carried.is_empty() {
        return Ok(None);
    }
    let fails = |selected: Vec<usize>| async move {
        let block = surface.block_with(&selected, &prep.situation());
        match probe::drive_arm(
            prepared,
            provider_cfg,
            model,
            prep,
            prep.system_with(block.as_deref()),
        )
        .await?
        {
            Ok(ProbeVerdict::Fail) => Ok(Some(true)),
            Ok(ProbeVerdict::Pass) => Ok(Some(false)),
            // An inconclusive or failed arm aborts the whole attribution.
            Ok(ProbeVerdict::Inconclusive(_)) | Err(_) => Ok::<_, anyhow::Error>(None),
        }
    };

    // If the user's own rules already regress this probe, no learned rule can
    // be charged with it — a final single-rule test would blame whichever
    // rule happened to ride beside them.
    match fails(Vec::new()).await? {
        Some(false) => {}
        _ => return Ok(None),
    }

    // The full block is a confirmed failure, so the culprit is in the full
    // set; each round keeps whichever half still fails.
    let mut set: Vec<usize> = carried.to_vec();
    while set.len() > 1 {
        let (a, b) = set.split_at(set.len() / 2);
        let (a, b) = (a.to_vec(), b.to_vec());
        match fails(a.clone()).await? {
            Some(true) => {
                set = a;
                continue;
            }
            Some(false) => {}
            None => return Ok(None),
        }
        match fails(b.clone()).await? {
            Some(true) => set = b,
            // Neither half fails alone: the regression needs rules from both.
            _ => return Ok(None),
        }
    }
    Ok(set.first().copied())
}

/// Which reflections this run is willing to probe.
///
/// Trigger and processed-state are the caller's own filters; the third is
/// not optional. **A `Derived` reflection is mecha's own voice read back as
/// a user's correction** — `Reflexion::provenance()` is `Derived` exactly
/// when `agent::is_harness_voice` recognises the intervention text, which
/// means the "steer" `counterfactual::locate_steer` would find in the
/// transcript is a harness nudge or a peer's mailbox delivery, not something
/// anyone typed to correct a mistake. Probing it still produces a Pass/Fail
/// verdict, and a `Fail` there runs `attribute`, which bisects the active
/// rules against that same recorded prefix to name a culprit — so a probe
/// point with no ground truth in it can charge a real rule with a
/// regression, and three of those retire the rule from every future prompt.
///
/// `learnable()` is the wrong gate for this: its triage exemption lets some
/// `Untrusted` reflections through for a reason specific to consolidation
/// (untrusted *content* policy in the triage domain), which is a different
/// question from whether this particular "steer" is genuine. Filtering on
/// that would drop real evidence this probe should keep, so the check here
/// is narrower and asks only the question that matters to a probe.
fn select_probe_corpus(
    reflexions: Vec<Reflexion>,
    wanted_triggers: &[&str],
    unprocessed_only: bool,
) -> Vec<Reflexion> {
    reflexions
        .into_iter()
        .filter(|r| wanted_triggers.contains(&r.trigger.as_str()))
        .filter(|r| !unprocessed_only || !r.is_processed)
        // Dropped is the owner saying no, and it outranks measurement the
        // same way it outranks candidacy (`learnable()`'s own first clause):
        // a probe over a refused reflection still writes ledger rows, and a
        // regression there can bisect to — and help retire — a real rule on
        // evidence the owner already rejected.
        .filter(|r| r.dropped_at.is_none())
        .filter(|r| r.provenance() != Origin::Derived)
        .collect()
}

/// Whether an answer can be graded at all.
///
/// **An answer that is not there is not a failing answer**, and the
/// difference decides whether a rule gets blamed. The original followup probe
/// re-asked the corrective turn without tools, so a run
/// that would naturally have continued by calling one produces either nothing
/// or a bare `<tool_call>` residue where the text should be. Handed to the
/// judge that reads as a bad answer, so the arm "fails"; when only the
/// with-rules arm does it, the comparison reports REGRESSED and the rule is
/// convicted for an artifact of the harness.
///
/// Two of the three regressions in the first full pass over this store
/// (2026-08-29) were exactly that. It mattered the moment retirement stopped
/// needing a human: a false regression now retires a rule on its own.
///
/// So an ungradeable arm makes the probe *inconclusive* — the same answer
/// this file already gives a torn transcript or an absent session. The
/// alternative is not "grade it anyway", it is a ledger that cannot be
/// trusted by the thing that reads it.
fn is_gradeable(answer: &str) -> bool {
    let t = answer.trim();
    if t.is_empty() {
        return false;
    }
    // Tool-call markup with no prose *outside* it. Hermes-style `<tool_call>`
    // is what qwen emits here, and the whole span goes, payload included: a
    // call's JSON body is not an answer, and stripping only the delimiters
    // let `<tool_call>{"name":"fs_read",…}</tool_call>` reach the judge as
    // one — the manufactured-regression path this function exists to close,
    // with retirement now automatic behind it. An unclosed opening tag (a
    // stop-string truncation, the shape observed live) swallows to the end
    // for the same reason: everything after it is call, not prose.
    let stripped = strip_spans(
        &strip_spans(t, "<tool_call>", "</tool_call>"),
        "<tool_response>",
        "</tool_response>",
    );
    !stripped.trim().is_empty()
}

/// Remove every `open`…`close` span, the markers and everything between
/// them; an unclosed `open` removes through the end of the string.
fn strip_spans(s: &str, open: &str, close: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(open) {
        out.push_str(&rest[..i]);
        rest = &rest[i + open.len()..];
        match rest.find(close) {
            Some(j) => rest = &rest[j + close.len()..],
            None => {
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

pub async fn execute(global: &GlobalOpts, args: Args) -> Result<()> {
    let store = LearningStore::open(LearningStore::default_root()?)?;
    // What a run actually carries, not what the store holds: the ledger is
    // keyed to the rule set measured, so measuring a set no run has makes
    // every attribution point at the wrong thing.
    // The store's view answers only "is there anything to measure"; the
    // block each probe measures is rendered for the situation of the session
    // it replays, below, since a scoped rule rides only where its tool is.
    if store
        .rules_prompt_block_for(mecha_core::learning::RUN_DOMAINS)?
        .is_none()
    {
        println!("no rules to validate — run `mecha learn` first");
        return Ok(());
    }

    let wanted_triggers: Vec<&str> = if args.trigger.is_empty() {
        vec![
            Trigger::Steer.as_str(),
            Trigger::Denial.as_str(),
            Trigger::Mismatch.as_str(),
            Trigger::Followup.as_str(),
        ]
    } else {
        args.trigger.iter().map(String::as_str).collect()
    };
    // A session the owner marked as an experiment probes nothing (ruling 4D;
    // review of #382). The ledger unread stops the run.
    let (all, withdrawn) =
        mecha_core::session::Marks::load(&mecha_core::session::Session::default_dir()?)?
            .keep_unmarked(store.reflexions()?, |r| r.session_id.as_str());
    // The cover pool needs the corpus again; every other pass does not.
    let for_cover = (args.cover > 0).then(|| all.clone());
    let mut reflexions: Vec<_> = select_probe_corpus(all, &wanted_triggers, args.unprocessed_only);
    // What every ledger row this run charges its observation to. Loaded once:
    // the block was rendered from this same state, and a mid-run rules change
    // would make rows describe a set that was never measured.
    let surface = RuleSurface::load(&store)?;
    let cwd = std::env::current_dir().context("cannot determine the working directory")?;
    let cfg = Config::load(&cwd)?;
    let (provider_name, provider_cfg) = cfg.provider(global.provider.as_deref())?;
    let provider = mecha_core::provider::build(provider_cfg)?;
    let model = global
        .model
        .clone()
        .or_else(|| provider_cfg.model.clone())
        .unwrap_or_else(|| provider.default_model().to_string());

    let (judge_name, judge_cfg) = cfg.provider(args.judge_provider.as_deref())?;
    let judge = Judge::new(
        mecha_core::provider::build(judge_cfg)?,
        args.judge_model.clone().or_else(|| judge_cfg.model.clone()),
    )
    // The override is gone: `Judge::new` now defaults to
    // `provider::LOCAL_MAX_TOKENS`, which is above what this call site raised
    // it to. The lesson this comment recorded — that 4096 was measured
    // insufficient on the very first probe — is why that constant exists, and
    // keeping a second number here is how the fix stayed applied in one place
    // and not the others for as long as it did.
    ;
    // Steer and denial probes replay against the recorded tool surface, which
    // needs the live registry for specs — builtins, MCP servers, subagents.
    // Built once, only when something will use it; the parent agent it builds
    // is discarded and only its registry is borrowed, as in `mecha replay`.
    let prepared = setup::prepare(&global.clone(), false).await?;
    // Every graded pair is also a counterfactual comparison (row 1g), kept
    // beside the ledger. Opened before any arm is driven, so a store that
    // cannot be created fails the pass before it pays for verdicts.
    let comparisons = mecha_core::comparison::ComparisonStore::open_default()?;
    let mut stored = probe::StoredTally::default();
    let prior_attempts = store.validation_attempts()?;
    let mut reused = 0u32;
    let mut both_pass = 0u32;
    let mut both_fail = 0u32;
    let surface_hash = rules_hash(&serde_json::to_string(&prepared.agent.registry().specs())?);
    let mut settings = serde_json::json!({
        "protocol": "validation-v2-recorded-followup", "model": model,
        "provider": provider_cfg.kind, "endpoint": provider_cfg.base_url,
        "temperature": provider_cfg.temperature, "seed": provider_cfg.seed,
        "judge": judge.model(), "judge_provider": judge_cfg.kind,
        "judge_endpoint": judge_cfg.base_url, "judge_temperature": judge_cfg.temperature,
        "judge_seed": judge_cfg.seed, "surface": surface_hash,
        "agent": prepared.config.agent,
    });
    // The effort shapes the request as the sampler does, so it is a term of
    // the receipt (review of #921) — and only when set, because the receipt
    // keys reuse (`attempt_key`): a `null` added to every receipt would
    // discard every verdict already paid for. The level each template is
    // given, by the rule a session records it (`session::recorded_level`):
    // the entry's word when sent, else the model's preset level, so a preset
    // change re-grades rather than reusing verdicts paid for at another
    // level (review of #941). A router this pass could not read is an
    // explicit unknown, never the default (`session::receipt_level`).
    for (key, name, m) in [
        ("reasoning_effort", provider_name.as_str(), model.as_str()),
        ("judge_reasoning_effort", judge_name.as_str(), judge.model()),
    ] {
        if let Some(e) = mecha_core::session::receipt_level(
            &cfg,
            name,
            m,
            mecha_core::provider::router::preset_level,
            mecha_core::provider::router::levels_read,
        ) {
            settings[key] = serde_json::json!(e);
        }
    }

    let sessions_dir = Session::default_dir()?;
    // Coverage: rows for (rule, region) pairs nobody has graded. Chosen
    // from the replayable pool regardless of processed-state, since the
    // point is the region, and marked so the report can tell a row bought
    // for coverage from one on fresh evidence.
    let mut covering: BTreeMap<String, String> = BTreeMap::new();
    if let Some(all) = for_cover {
        // Graded means graded on this model: retirement counts one model's
        // rows, so a pair another model graded is still unmeasured here.
        let (rows, _) = mecha_core::learning::measured_on(store.validations()?, &model);
        let tallies = mecha_core::learning::rule_tallies(&rows);
        // The replayable half of what this pass was asked to probe: an
        // explicit `--trigger` narrows the cover pool too, and a followup
        // has no trace-verifiable region to credit.
        let replayable: Vec<&str> = wanted_triggers
            .iter()
            .copied()
            .filter(|t| *t != Trigger::Followup.as_str())
            .collect();
        // Filter deferred or unpreparable inputs before buying coverage slots:
        // otherwise --cover 1 selects the same inconclusive ID every night.
        let mut pool = Vec::new();
        for r in select_probe_corpus(all, &replayable, false) {
            let Ok(prep) = probe::prepare_probe(&sessions_dir, &r)? else {
                continue;
            };
            // Same refusal as the probe loop below: a coverage slot spent on a
            // probe that cannot run buys no coverage.
            if !prep
                .lost_recorded_tools(prepared.agent.registry())
                .is_empty()
            {
                continue;
            }
            let run = prep.situation();
            let Some(block) = surface.block_with(&surface.carried(&run), &run) else {
                continue;
            };
            let key = attempt_key(&prep, &r, &rules_hash(&block), &settings)?;
            if ValidationAttempt::should_run(&prior_attempts, &key, args.repeat) {
                pool.push(r);
            }
        }
        let chosen: std::collections::BTreeSet<String> =
            reflexions.iter().map(|r| r.id.clone()).collect();
        // The budget is spent in replay-priority order (row 2e-6); read only
        // when there is a pool to order.
        let priorities = if pool.len() > 1 {
            let ranker =
                mecha_core::replay_priority::Ranker::load(&sessions_dir, chrono::Utc::now());
            for caveat in ranker.caveats() {
                eprintln!("replay priority: {caveat}");
            }
            let priorities =
                ranker.of_sessions(&sessions_dir, pool.iter().map(|r| r.session_id.as_str()));
            if let Some(line) = mecha_core::replay_priority::unknown_summary(priorities.values()) {
                eprintln!("replay priority: {line}");
            }
            priorities
        } else {
            BTreeMap::new()
        };
        for (r, why) in cover_selection(
            &surface.flat,
            &tallies,
            &pool,
            &chosen,
            args.cover,
            &priorities,
        ) {
            covering.insert(r.id.clone(), why);
            reflexions.push(r);
        }
        if !covering.is_empty() {
            println!(
                "{} reflection(s) added for coverage of (rule, region) pairs the ledger has \
                 never graded",
                covering.len()
            );
        }
    }
    if withdrawn > 0 {
        println!(
            "{withdrawn} reflection(s) from sessions you marked as experiments set aside — \
             not probed while the mark stands"
        );
    }
    if reflexions.is_empty() {
        println!("no reflections to probe");
        return Ok(());
    }

    eprintln!(
        "probing {} reflection(s) with {model} ({provider_name}), judged by {} ({judge_name})",
        reflexions.len(),
        judge.model()
    );

    let mut judge_ready = false;
    let mut improved = 0u32;
    let mut regressed = 0u32;
    let mut unchanged = 0u32;
    let mut inconclusive = 0u32;
    let mut skipped = 0u32;
    // Of the skips, the ones a later night cannot fix. Reported apart so a
    // permanently unmeasurable corpus cannot hide inside a skip count that
    // also holds transient causes.
    let mut surface_lost = 0u32;
    let mut recorded_rows = 0u32;

    for r in &reflexions {
        if let Some(why) = covering.get(&r.id) {
            println!(
                "· {} [{}] for coverage: {why}{}",
                r.id,
                r.trigger,
                if r.is_processed {
                    " (already consumed by a learn pass — the rule may have seen it)"
                } else {
                    ""
                }
            );
        }
        let prep = match probe::prepare_probe(&sessions_dir, r)? {
            Ok(prep) => prep,
            Err(why) => {
                eprintln!("· {}: {why}; skipping", r.id);
                skipped += 1;
                continue;
            }
        };
        // A recorded tool nothing can construct makes this probe unmeasurable
        // now and on every later night, so it is refused before either arm
        // rather than inside `drive_continuation`, where the same refusal
        // already costs no provider call but does spend a ledger row and a
        // `--cover` slot on an answer that cannot change.
        // Counted apart from the other skips because the cause is different
        // in kind: not a recording this run cannot read, but a surface the
        // machine no longer has and will not regain on its own.
        let lost = prep.lost_recorded_tools(prepared.agent.registry());
        if !lost.is_empty() {
            // Name a few and count the rest: a recording from before the mail
            // unification loses its whole provider surface at once, and
            // twenty-three names on one line buries the fact that the cause
            // is one retired server rather than twenty-three problems.
            eprintln!(
                "· {}: {} recorded tool(s) are gone from this machine's surface ({}{}) and \
                 the recording carries {}, so no later night can reconstruct them; skipping",
                r.id,
                lost.len(),
                lost.iter().take(3).cloned().collect::<Vec<_>>().join(", "),
                if lost.len() > 3 {
                    format!(", and {} more", lost.len() - 3)
                } else {
                    String::new()
                },
                prep.recorded_surface_summary()
            );
            skipped += 1;
            surface_lost += 1;
            continue;
        }
        let run = prep.situation();
        let carried = surface.carried(&run);
        let Some(rules_block) = surface.block_with(&carried, &run) else {
            eprintln!(
                "· {}: no rule rides in the recorded run's situation; skipping",
                r.id
            );
            skipped += 1;
            continue;
        };
        let block_hash = rules_hash(&rules_block);
        let key = attempt_key(&prep, r, &block_hash, &settings)?;
        if !ValidationAttempt::should_run(&prior_attempts, &key, args.repeat) {
            println!(
                "· {}: same probe inputs already measured; deferred (use --repeat)",
                r.id
            );
            reused += 1;
            continue;
        }
        let mut receipt = ValidationAttempt {
            key,
            reflexion_id: r.id.clone(),
            rules_hash: block_hash.clone(),
            model: model.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
            outcome: "inconclusive".into(),
            reason_code: None,
            reason: None,
            retryable: false,
            arms: Vec::new(),
        };
        let mut verdicts = Vec::new();
        let followup = r.trigger == Trigger::Followup.as_str();
        for block in [None, Some(rules_block.as_str())] {
            let system = prep.system_with(block);
            if followup {
                if !judge_ready {
                    if let Err(e) = judge.preflight().await {
                        receipt.retryable = true;
                        receipt.reason_code = Some("judge_preflight_error".into());
                        receipt.reason = Some(format!("{e:#}"));
                        break;
                    }
                    judge_ready = true;
                }
                match probe::drive_continuation(&prepared, provider_cfg, &model, &prep, system)
                    .await
                {
                    Ok(Ok(report)) => {
                        receipt.arms.push(serde_json::json!({
                            "text": report.final_text, "calls": report.replayed_calls,
                            "divergences": report.divergences, "stats": report.stats,
                            "recorded_calls": report.recorded_calls, "call_base": report.call_base,
                        }));
                        let incomplete = report
                            .unmeasurable_reason()
                            .or_else(|| {
                                // Arguments may be cosmetic for trace agreement; a
                                // prose judge cannot establish that, so never give it
                                // an answer built on results for different arguments.
                                (!report.divergences.is_empty()).then(|| {
                                    "tool arguments differ from the recorded result".into()
                                })
                            })
                            .or_else(|| {
                                report
                                    .stats
                                    .stop_cause
                                    .filter(|s| s.cut_short())
                                    .map(|s| format!("continuation was cut short: {s:?}"))
                            });
                        if let Some(why) = incomplete {
                            receipt.reason_code = Some("replay_divergence".into());
                            receipt.reason = Some(why);
                            break;
                        }
                        if !is_gradeable(&report.final_text) {
                            receipt.reason_code = Some("no_gradeable_text".into());
                            receipt.reason =
                                Some("continuation has no gradeable final text".into());
                            break;
                        }
                        let rubric = format!("the answer does what the user's message asks, in the light of this known expectation: {}", r.reflexion_text);
                        match judge
                            .assess(&r.intervention, &rubric, &report.final_text)
                            .await
                        {
                            Ok(v) => verdicts.push(if v.pass {
                                ProbeVerdict::Pass
                            } else {
                                ProbeVerdict::Fail
                            }),
                            Err(e) => {
                                receipt.retryable = true;
                                receipt.reason_code = Some("judge_error".into());
                                receipt.reason = Some(format!("{e:#}"));
                                break;
                            }
                        }
                    }
                    result => {
                        receipt.retryable = true;
                        receipt.reason_code = Some("replay_error".into());
                        receipt.reason = Some(match result {
                            Ok(Err(why)) => why,
                            Err(e) => format!("{e:#}"),
                            _ => unreachable!(),
                        });
                        break;
                    }
                }
            } else {
                match probe::drive_arm(&prepared, provider_cfg, &model, &prep, system).await {
                    Ok(Ok(v)) => {
                        receipt
                            .arms
                            .push(serde_json::json!({"verdict": format!("{v:?}")}));
                        verdicts.push(v);
                    }
                    result => {
                        receipt.retryable = true;
                        receipt.reason_code = Some("probe_error".into());
                        receipt.reason = Some(match result {
                            Ok(Err(why)) => why,
                            Err(e) => format!("{e:#}"),
                            _ => unreachable!(),
                        });
                        break;
                    }
                }
            }
        }
        let mut attributed = None;
        if let [baseline, with] = &verdicts[..] {
            receipt.outcome = outcome_str(baseline, with).into();
            if receipt.outcome == "unchanged_pass" {
                both_pass += 1;
            }
            if receipt.outcome == "unchanged_fail" {
                both_fail += 1;
            }
            if let Some(label) = probe::compare(
                baseline,
                with,
                &mut improved,
                &mut regressed,
                &mut unchanged,
                &mut inconclusive,
            ) {
                println!("· {} [{}, {label}] {}", r.id, r.trigger, r.reflexion_text);
            } else {
                receipt.reason_code = Some("ungradeable_probe".into());
                receipt.reason = [baseline, with].iter().find_map(|v| match v {
                    ProbeVerdict::Inconclusive(why) => Some(why.clone()),
                    _ => None,
                });
            }
            // Judge-graded prose never convicts a rule through bisection.
            if !followup && !args.no_attribute && receipt.outcome == "regressed" {
                match attribute_regression(
                    &prepared,
                    provider_cfg,
                    &model,
                    &prep,
                    &surface,
                    &carried,
                )
                .await
                {
                    Ok(Some(i)) => attributed = surface.flat[i].1.id.clone(),
                    Ok(None) => {}
                    Err(e) => eprintln!("· {}: attribution unavailable: {e:#}", r.id),
                }
            }
        } else {
            inconclusive += 1;
        }
        if let Some(why) = &receipt.reason {
            eprintln!(
                "· {}: {}: {why}",
                r.id,
                receipt.reason_code.as_deref().unwrap_or("inconclusive")
            );
        }
        // Write the compact outcome before the receipt: an interrupted append
        // must not suppress a measurement the retirement ledger never received.
        //
        // Under the store lock, and only around the writes: `forget` rewrites
        // these ledgers under it, and an unlocked append landing between that
        // rewrite's read and its rename would be lost. Not across the probe's
        // model calls, which run for hours on a nightly and would hold every
        // owner verb behind them.
        let store_lock = store.lock()?;
        store.append_validation(&ValidationRecord {
            reflexion_id: r.id.clone(),
            trigger: r.trigger.clone(),
            domain: r.domain.clone(),
            rules_hash: block_hash,
            rule_ids: surface.rule_ids(&carried),
            outcome: receipt.outcome.clone(),
            attributed_rule_id: attributed,
            model: model.clone(),
            created_at: receipt.created_at.clone(),
            region: (!followup && r.trigger != Trigger::Mismatch.as_str())
                .then_some(r)
                .and_then(|r| r.situation.as_ref())
                .filter(|s| s.focus().is_some())
                .map(|s| s.scope()),
        })?;
        store.append_validation_attempt(&receipt)?;
        drop(store_lock);
        recorded_rows += 1;
        // Both arms drove and each produced a verdict: that is a comparison,
        // inconclusive or not. A pair cut short by a provider or judge error
        // is a failed attempt — the receipt above keeps it — not a
        // comparison of two policies.
        if let [baseline, with] = &verdicts[..] {
            let mut comparison = prep.comparison(
                mecha_core::comparison::Kind::Validation,
                // Unknown stays unknown (see `Comparison::situation`).
                r.situation.clone(),
                vec![
                    Arm::new(Role::RulesFree, Arm::no_block(), Outcome::from(baseline)),
                    Arm::new(
                        Role::Rules,
                        Some(receipt.rules_hash.clone()),
                        Outcome::from(with),
                    ),
                ],
                &model,
            )?;
            comparison.pointers.reflection_id = Some(r.id.clone());
            probe::store_comparison(&comparisons, prep.provenance(), &comparison, &mut stored)?;
        }
    }
    if let Some(line) = stored.line() {
        println!("{line}");
    }
    println!("coverage: {recorded_rows} probes attempted, {reused} unchanged inputs deferred; unchanged verdicts: {both_pass} both pass, {both_fail} both fail");
    if surface_lost > 0 {
        println!(
            "{surface_lost} reflection(s) cite a tool this machine no longer offers — \
             permanently unmeasurable, not retried; `mecha reflections` can refuse them \
             outright, and `--repeat` forces a probe if a retired provider returns"
        );
    }

    println!(
        "\n{improved} improved, {regressed} regressed, {unchanged} unchanged, \
         {inconclusive} inconclusive, {skipped} skipped (n={}; steers and denials are \
         trace-graded, followups judge-graded — read before believing a single flip)",
        reflexions.len()
    );
    if recorded_rows > 0 {
        println!(
            "{recorded_rows} row(s) appended to the validation ledger — `mecha rules` folds them"
        );
        // No lock: `passes.jsonl` is append-only and nothing rewrites it
        // (`forget` does not touch it), so this append races no rename, and
        // `log_pass` is best-effort by design. A lock taken with `?` here
        // would fail a run whose ledger rows had all landed.
        store.log_pass(&format!("validate: {recorded_rows} probe(s) → ledger"));
    }
    Ok(())
}

/// Identity includes both the recorded inputs and the applied measurement settings.
fn attempt_key(
    prep: &probe::ProbePrep,
    reflection: &Reflexion,
    block_hash: &str,
    settings: &serde_json::Value,
) -> Result<String> {
    Ok(rules_hash(&serde_json::to_string(&serde_json::json!({
        "settings": settings, "input": prep.input_hash()?, "rules": block_hash,
        "reflection": reflection.id, "rubric": reflection.reflexion_text,
        "trigger": reflection.trigger,
    }))?))
}

/// Reflections to add to a pass so every (rule, support region) pair the
/// ledger has never graded gets exercised: up to `per_pair` replayable
/// reflections whose recorded window is inside the region, in
/// replay-priority order (row 2e-6) and then id order, skipping any
/// already in the pass. A rule's regions are its `support`
/// when it has any — each sub-region it was seen in, which after a widening
/// is each sub-region it widened over — and otherwise its scope alone.
/// Returns each reflection with the pair it covers, for the report.
///
/// Deterministic on purpose, like `hold_out`: a coverage set that moved
/// between nights would grade a moving target — it moves now only as the
/// priorities do, which is the owner's acts arriving and sessions ageing. Reflections the learn pass
/// already consumed are eligible — the question is whether the rule holds
/// *here*, and a region with nothing unprocessed in it would otherwise
/// stay ungraded forever — and the caller says so beside the row.
fn cover_selection(
    flat: &[(String, Rule)],
    tallies: &BTreeMap<String, mecha_core::learning::RuleTally>,
    pool: &[Reflexion],
    already: &std::collections::BTreeSet<String>,
    per_pair: usize,
    priorities: &BTreeMap<String, mecha_core::replay_priority::Priority>,
) -> Vec<(Reflexion, String)> {
    let mut taken: std::collections::BTreeSet<String> = already.clone();
    let mut out = Vec::new();
    let mut pool: Vec<&Reflexion> = pool.iter().collect();
    // The replay-priority order (row 2e-6), the one the harness selection
    // and `learn`'s batches use: the budget per pair goes to the
    // reflection whose session carries the most regret first, the id
    // breaking ties as the whole order once did. A session with no
    // priority has every factor unknown.
    let unread = mecha_core::replay_priority::Priority::unread();
    mecha_core::replay_priority::sort_by_priority(&mut pool, |r| {
        (
            priorities.get(&r.session_id).unwrap_or(&unread),
            r.id.as_str(),
        )
    });
    // One probe's row charges every rule its window exercises, so a pick
    // made for one pair covers every other (rule, region) that window is
    // inside — counted here before it is graded, or twelve standing rules
    // on an unplaced ledger would each buy their own probe of the same
    // fact. `already` is not credited: those reflections may be followups
    // or fail to prepare, and a promise from a row not yet written is
    // exactly what this pass exists to avoid.
    let mut picked_windows: Vec<Situation> = Vec::new();
    for (domain, rule) in flat {
        let Some(id) = rule.id.as_deref() else {
            continue;
        };
        let regions: Vec<Situation> = if rule.support.is_empty() {
            vec![rule.scope.clone().unwrap_or_default().scope()]
        } else {
            rule.support.clone()
        };
        for region in regions {
            let graded = tallies.get(id).map_or(0, |t| t.in_scope(&region).graded);
            let credited = picked_windows.iter().filter(|w| region.matches(w)).count();
            if graded > 0 || credited >= per_pair {
                continue;
            }
            let mut n = credited;
            for r in &pool {
                if n >= per_pair {
                    break;
                }
                // Never any rule's source: the row a probe writes charges
                // every rule carried in the block, not only the one the
                // pick was made for, so a reflection some rule was distilled
                // from would have the with-rules arm replay that rule's own
                // correction — one memorised "improved" would release the
                // D1 leash and close that rule's pair to coverage for good
                // (found on review, twice: the first guard was one rule
                // wide). The main pass keeps this out structurally with
                // `--unprocessed-only`; lifting that here is for regions
                // with nothing fresh, not for self-grading.
                if r.domain != *domain
                    || taken.contains(&r.id)
                    || flat.iter().any(|(_, any)| any.sources.contains(&r.id))
                {
                    continue;
                }
                // The same window `record` would place the row in: one with
                // a focus, or none — a pick whose row lands unplaced spends
                // the probe, leaves the pair ungraded to be re-picked every
                // night, and credits windows nothing measured (found on
                // review).
                let Some(window) = r
                    .situation
                    .as_ref()
                    .filter(|s| s.focus().is_some())
                    .map(|s| s.scope())
                else {
                    continue;
                };
                if !region.matches(&window) {
                    continue;
                }
                taken.insert(r.id.clone());
                picked_windows.push(window);
                out.push(((*r).clone(), format!("rule {id} in {}", region.describe())));
                n += 1;
            }
        }
    }
    out
}

/// The ledger's outcome vocabulary for a trace-graded probe pair.
fn outcome_str(baseline: &ProbeVerdict, with: &ProbeVerdict) -> &'static str {
    match (baseline, with) {
        (ProbeVerdict::Inconclusive(_), _) | (_, ProbeVerdict::Inconclusive(_)) => "inconclusive",
        (ProbeVerdict::Fail, ProbeVerdict::Pass) => "improved",
        (ProbeVerdict::Pass, ProbeVerdict::Fail) => "regressed",
        (ProbeVerdict::Pass, _) => "unchanged_pass",
        (ProbeVerdict::Fail, _) => "unchanged_fail",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read from the source: the appends sit after a probe's model calls.
    /// `forget` rewrites these ledgers under the store lock, so an unlocked
    /// append could be lost between that rewrite's read and its rename.
    #[test]
    fn the_ledger_appends_are_taken_under_the_store_lock() {
        let src = include_str!("validate.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let append = code
            .find("store.append_validation(")
            .expect("validate appends the ledger");
        let lock = code[..append]
            .rfind("store.lock()")
            .expect("no lock before the appends");
        assert!(
            !code[lock..append].contains("provider") && append - lock < 600,
            "the lock is taken right before the appends, not across the probe"
        );
    }

    fn temp_store() -> LearningStore {
        // A process-unique counter, not a timestamp. `as_nanos()` is only as
        // fine-grained as the platform's clock: on macOS two of these called
        // from parallel test threads can land on the same value, and then two
        // tests share one directory — the first to finish `remove_dir_all`s
        // the other's store out from under it, which surfaces as a bare
        // `No such file or directory` in whichever test lost. Found on the
        // macOS CI arm, where it is a race rather than a certainty; it passed
        // twice before it failed.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir()
            .join("mecha-validate-test")
            .join(format!("{}-{seq}", std::process::id()));
        // **Cleared, not just uniquely named.** The counter guarantees no two
        // stores in *this* process collide; it says nothing about a directory
        // a previous run left behind, and `{pid}-{seq}` is deterministic, so a
        // later run drawing the same pid reopens it. These stores append, so
        // the leftover records would be counted alongside the new ones — a
        // confusing count mismatch rather than a clean failure. Removing first
        // makes the fixture fresh regardless of what any earlier run did.
        let _ = std::fs::remove_dir_all(&dir);
        LearningStore::open(dir).unwrap()
    }

    fn rule(text: &str, id: Option<&str>) -> Rule {
        Rule {
            text: text.into(),
            id: id.map(Into::into),
            ..Default::default()
        }
    }

    fn reflexion(intervention: &str, origin: Origin) -> Reflexion {
        Reflexion {
            goals: Vec::new(),
            id: "r1".into(),
            domain: "behavior".into(),
            session_id: "s".into(),
            trigger: Trigger::Steer.as_str().into(),
            context: "c".into(),
            intervention: intervention.into(),
            reflexion_text: "t".into(),
            error_type: None,
            confidence: None,
            is_processed: false,
            leap_run_id: None,
            created_at: "2026-08-19T00:00:00Z".into(),
            origin,
            evidence: mecha_core::learning::Evidence::Full,
            edited_at: None,
            dropped_at: None,
            dropped_reason: None,
            situation: None,
            situation_recomputed_at: None,
            attribution: None,
        }
    }

    /// The fourth reader this PR was named for: a reflection stored `clean`
    /// before `is_harness_voice` existed reclassifies as `Derived` through
    /// `provenance()`, and must not reach the probe corpus even though its
    /// stored `origin` still says `clean`. Fails on the pre-fix selection
    /// (trigger and processed-state alone), which would hand this reflection
    /// to a probe and let a `Fail` verdict on mecha's own empty-turn nudge
    /// bisect and attribute against a real learned rule.
    #[test]
    fn a_harness_voice_reflection_never_reaches_the_probe_corpus() {
        let real = reflexion("please use tabs, not spaces", Origin::Clean);
        let fake = reflexion(
            &format!(
                "{} `build` has now returned the same thing",
                mecha_core::boredom::NOTICE_STEM
            ),
            Origin::Clean,
        );
        let triggers = [Trigger::Steer.as_str()];

        let selected = select_probe_corpus(vec![real.clone(), fake], &triggers, false);

        assert_eq!(
            selected.len(),
            1,
            "the harness's own nudge must be excluded"
        );
        assert_eq!(selected[0].intervention, real.intervention);
    }

    /// The common case is untouched: a real steer with no harness-voice
    /// resemblance survives every filter, including the new one.
    #[test]
    fn an_ordinary_steer_still_reaches_the_probe_corpus() {
        let real = reflexion("please use tabs, not spaces", Origin::Clean);
        let triggers = [Trigger::Steer.as_str()];

        let selected = select_probe_corpus(vec![real.clone()], &triggers, false);

        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].intervention, real.intervention);
    }

    /// Dropped is the owner saying no, and it outranks measurement the same
    /// way it outranks candidacy: a dropped reflection must not keep being
    /// probed, writing ledger rows, and feeding bisection with evidence the
    /// owner already rejected. `learnable()` is deliberately not the gate
    /// here, so its dropped clause did not come along for free.
    #[test]
    fn a_dropped_reflection_never_reaches_the_probe_corpus() {
        let kept = reflexion("please use tabs, not spaces", Origin::Clean);
        let mut dropped = reflexion("use the old google tool", Origin::Clean);
        dropped.dropped_at = Some("2026-08-30T00:00:00Z".into());
        dropped.dropped_reason = Some("recorded surface unrecoverable".into());
        let triggers = [Trigger::Steer.as_str()];

        let selected = select_probe_corpus(vec![kept.clone(), dropped], &triggers, false);

        assert_eq!(selected.len(), 1, "the dropped reflection must be excluded");
        assert_eq!(selected[0].intervention, kept.intervention);
    }

    /// A row's region is the exercised window, and a followup's window is
    /// not one: `Situation::focus` is `None` for it, so the row is placed
    /// nowhere. Pinned on the same expression `record` uses, since the
    /// closure itself needs a store and a model (found on review: a
    /// followup row placed in `{shell}` released a shell rule's probation
    /// from a probe that never touched shell).
    #[test]
    fn a_followup_row_is_placed_in_no_region() {
        let region_of = |r: &Reflexion| {
            r.situation
                .as_ref()
                .filter(|s| s.focus().is_some())
                .map(|s| s.scope())
        };
        let window = |trigger: &str| {
            Some(Situation::recorded(
                &["fs_read".into(), "shell".into()],
                trigger,
                None,
                None,
            ))
        };
        let mut followup = reflexion("be briefer", Origin::Clean);
        followup.trigger = Trigger::Followup.as_str().into();
        followup.situation = window("followup");
        assert_eq!(region_of(&followup), None);
        let mut steer = reflexion("use tabs", Origin::Clean);
        steer.situation = window("steer");
        assert_eq!(
            region_of(&steer),
            Some(Situation::of_run(&["fs_read".into(), "shell".into()], None))
        );
        let mut front_end = reflexion("ask first", Origin::Clean);
        front_end.situation = Some(Situation::recorded(
            &["shell".into(), "ask_user".into()],
            "denial",
            None,
            None,
        ));
        assert_eq!(region_of(&front_end), None);
    }

    /// **The replay budget goes to the region.** A (rule, support region)
    /// pair the ledger has never graded gets up to `per_pair` reflections
    /// whose window is inside that region — processed or not, in id order,
    /// never one already in the pass — and a graded pair gets none. A rule
    /// with no support is covered on its scope alone.
    #[test]
    fn coverage_picks_reflections_inside_each_ungraded_region() {
        use mecha_core::learning::{RegionTally, RuleTally};
        let sit = |tools: &[&str]| {
            Situation::of_run(
                &tools.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
                None,
            )
        };
        let refl = |id: &str, tools: &[&str], processed: bool| Reflexion {
            goals: Vec::new(),
            id: id.into(),
            is_processed: processed,
            situation: Some(Situation::recorded(
                &tools.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
                "steer",
                None,
                None,
            )),
            ..reflexion("steer text", Origin::Clean)
        };
        let widened = Rule {
            scope: Some(Situation::default()),
            support: vec![sit(&["shell"]), sit(&["http_fetch"])],
            ..rule("Widened.", Some("r-w"))
        };
        let scoped = Rule {
            scope: Some(sit(&["fs_write"])),
            ..rule("Scoped.", Some("r-s"))
        };
        let flat = vec![
            ("behavior".to_string(), widened),
            ("behavior".to_string(), scoped),
            ("writing".to_string(), rule("Other domain.", Some("r-o"))),
            // Standing and ungraded: any pick above exercises it, so it
            // buys no probe of its own.
            ("behavior".to_string(), rule("Standing.", Some("r-std"))),
        ];
        // r-w is graded in shell already; http_fetch is the uncovered half.
        let mut tallies: BTreeMap<String, RuleTally> = BTreeMap::new();
        let mut t = RuleTally::default();
        t.regions.insert(
            sit(&["shell"]).key(),
            (
                sit(&["shell"]),
                RegionTally {
                    observations: 1,
                    graded: 1,
                    ..Default::default()
                },
            ),
        );
        tallies.insert("r-w".into(), t);
        let pool = vec![
            refl("b-fetch", &["http_fetch", "fs_read"], true),
            refl("a-fetch", &["http_fetch"], false),
            refl("c-shell", &["shell"], false),
            refl("d-write", &["fs_write", "shell"], true),
            refl("e-none", &["mail_send"], false),
        ];
        let already: std::collections::BTreeSet<String> = ["a-fetch".to_string()].into();

        let out = cover_selection(&flat, &tallies, &pool, &already, 1, &Default::default());
        let picked: Vec<(&str, &str)> = out
            .iter()
            .map(|(r, why)| (r.id.as_str(), why.as_str()))
            .collect();
        assert_eq!(
            picked,
            vec![
                // a-fetch is already in the pass; the next in id order.
                ("b-fetch", "rule r-w in http_fetch"),
                // The scoped rule, ungraded, on its scope alone.
                ("d-write", "rule r-s in fs_write"),
            ]
        );
        // The budget is per pair: two per pair takes the standing-domain
        // reflection too, and still nothing from the graded shell region.
        let out = cover_selection(
            &flat,
            &tallies,
            &pool,
            &Default::default(),
            2,
            &Default::default(),
        );
        let ids: Vec<&str> = out.iter().map(|(r, _)| r.id.as_str()).collect();
        assert_eq!(ids, vec!["a-fetch", "b-fetch", "d-write"]);
        assert!(
            !ids.contains(&"c-shell"),
            "shell is graded for r-w, and r-std is credited by the picks above"
        );
        assert!(!ids.contains(&"e-none"), "outside every region");
        // Alone, the standing rule does buy one — the credit needs a pick.
        let alone = vec![("behavior".to_string(), rule("Standing.", Some("r-std")))];
        let out = cover_selection(
            &alone,
            &tallies,
            &pool,
            &Default::default(),
            1,
            &Default::default(),
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0.id, "a-fetch");
        // A window whose last tool is a front-end tool has no focus: its
        // row would land in no region, so it covers nothing and is not
        // picked — the trigger filter alone does not exclude it. Fails on
        // the unfiltered `scope()` (found on review).
        let shell_rule = Rule {
            scope: Some(sit(&["shell"])),
            ..rule("Shell.", Some("r-sh"))
        };
        let only = vec![("behavior".to_string(), shell_rule)];
        let asked = vec![refl("f-ask", &["shell", "ask_user"], false)];
        assert!(cover_selection(
            &only,
            &tallies,
            &asked,
            &Default::default(),
            1,
            &Default::default()
        )
        .is_empty());
        let out = cover_selection(
            &only,
            &tallies,
            &pool,
            &Default::default(),
            1,
            &Default::default(),
        );
        assert_eq!(out[0].0.id, "c-shell");
        // A rule's own source reflection is passed over for that rule — a
        // probe replaying the correction it was distilled from grades
        // nothing — and stays eligible for another rule. Fails on the
        // unfiltered pool (found on review).
        let from_c = Rule {
            sources: vec!["c-shell".into()],
            ..only[0].1.clone()
        };
        let other = Rule {
            scope: Some(sit(&["shell"])),
            ..rule("Other shell.", Some("r-sh2"))
        };
        let two = vec![
            ("behavior".to_string(), from_c),
            ("behavior".to_string(), other),
        ];
        let shell_only = vec![refl("c-shell", &["shell"], false)];
        assert!(
            cover_selection(
                &two,
                &tallies,
                &shell_only,
                &Default::default(),
                1,
                &Default::default()
            )
            .is_empty(),
            "a reflection any carried rule was distilled from is never a cover pick — the \
             row would charge that rule too"
        );
        let unrelated = vec![
            refl("c-shell", &["shell"], false),
            refl("g-shell", &["shell", "fs_read"], false),
        ];
        let out = cover_selection(
            &two,
            &tallies,
            &unrelated,
            &Default::default(),
            1,
            &Default::default(),
        );
        let picks: Vec<(&str, &str)> = out
            .iter()
            .map(|(r, why)| (r.id.as_str(), why.as_str()))
            .collect();
        assert_eq!(picks, vec![("g-shell", "rule r-sh in shell")]);
        assert!(
            cover_selection(
                &flat,
                &tallies,
                &pool,
                &Default::default(),
                0,
                &Default::default()
            )
            .is_empty(),
            "a zero budget adds nothing"
        );
    }

    /// Row 2e-6: **`learn`'s batches and the validation budget use the same
    /// order** — the replay priority's. Two shell reflections whose ids sort
    /// cold-first, from a session with an owner's verdict and one with
    /// nothing: coverage spends its one slot on the hot one, and `learn`
    /// argues the hot one's batch first, although both old orders (the id;
    /// domain then region) put the cold one first.
    #[test]
    fn learn_batches_and_the_validation_budget_share_the_priority_order() {
        use mecha_core::replay_priority::{Inputs, Priority};
        let p = |owner_gain: f64| {
            Priority::of(&Inputs {
                owner_gain: Some(owner_gain),
                surprises: Some(0),
                recurrence: Some(1),
                age_days: 0.0,
                hopeless: Some(false),
            })
        };
        let priorities: BTreeMap<String, Priority> = [
            ("ses-cold".to_string(), p(0.0)),
            ("ses-hot".to_string(), p(1.0)),
        ]
        .into();
        let refl = |id: &str, session: &str, domain: &str| Reflexion {
            id: id.into(),
            session_id: session.into(),
            domain: domain.into(),
            situation: Some(Situation::recorded(
                &["shell".to_string()],
                "steer",
                None,
                None,
            )),
            ..reflexion("steer text", Origin::Clean)
        };
        let shell_rule = Rule {
            scope: Some(Situation::of_run(&["shell".to_string()], None)),
            ..rule("Shell.", Some("r-sh"))
        };
        let flat = vec![("behavior".to_string(), shell_rule)];
        let pool = vec![
            refl("a-cold", "ses-cold", "behavior"),
            refl("b-hot", "ses-hot", "behavior"),
        ];
        let out = cover_selection(
            &flat,
            &Default::default(),
            &pool,
            &Default::default(),
            1,
            &priorities,
        );
        assert_eq!(out[0].0.session_id, "ses-hot");
        // Without priorities, the id order the budget used to spend in.
        let out = cover_selection(
            &flat,
            &Default::default(),
            &pool,
            &Default::default(),
            1,
            &Default::default(),
        );
        assert_eq!(out[0].0.session_id, "ses-cold");

        let region = Situation::of_run(&["shell".to_string()], None);
        let mut batches = vec![
            (
                "behavior".to_string(),
                region.clone(),
                vec![refl("a-cold", "ses-cold", "behavior")],
            ),
            (
                "writing".to_string(),
                region,
                vec![refl("b-hot", "ses-hot", "writing")],
            ),
        ];
        super::super::learn::order_batches(&mut batches, &priorities);
        assert_eq!(batches[0].2[0].session_id, "ses-hot");
    }

    #[test]
    fn a_full_selection_renders_exactly_the_deployed_block() {
        // The bisection's ground assumption: block_with(everything) is the
        // very block the treatment arm measured, byte for byte — otherwise
        // the subsets it tests live in a different deployment than the
        // regression it is explaining.
        let store = temp_store();
        std::fs::write(
            store.root().join("rules/behavior.user.toml"),
            "[[rules]]\ntext = \"User rule.\"\n",
        )
        .unwrap();
        store
            .write_learned_rules(
                "behavior",
                &[
                    rule("Learned A.", Some("r-a")),
                    rule("Learned B.", Some("r-b")),
                ],
            )
            .unwrap();
        store
            .write_learned_rules("writing", &[rule("Sign off briefly.", Some("r-c"))])
            .unwrap();

        // A classifier rule never reaches a probe: the surface is the run
        // domains, not the store.
        store
            .write_learned_rules(
                mecha_core::learning::TRIAGE_DOMAIN,
                &[rule("Newsletters are ignore.", Some("r-triage"))],
            )
            .unwrap();

        let surface = RuleSurface::load(&store).unwrap();
        assert_eq!(surface.flat.len(), 3);
        assert!(surface
            .flat
            .iter()
            .all(|(d, _)| d != mecha_core::learning::TRIAGE_DOMAIN));
        let all: Vec<usize> = (0..surface.flat.len()).collect();
        assert_eq!(surface.rule_ids(&all), vec!["r-a", "r-b", "r-c"]);
        // Unscoped rules are carried by every run.
        assert_eq!(surface.carried(&Situation::default()), all);

        assert_eq!(
            surface.block_with(&all, &Situation::default()).unwrap(),
            store
                .rules_prompt_block_for(mecha_core::learning::RUN_DOMAINS)
                .unwrap()
                .unwrap()
        );

        // An empty selection still carries the user's rules — they are not on
        // trial — and none of the learned ones.
        let none = surface.block_with(&[], &Situation::default()).unwrap();
        assert!(none.contains("User rule."));
        assert!(!none.contains("Learned A.") && !none.contains("Sign off"));

        // A subset carries exactly its members.
        let one = surface.block_with(&[1], &Situation::default()).unwrap();
        assert!(one.contains("Learned B.") && !one.contains("Learned A."));

        // A scoped rule is carried only by a run that registers its tool,
        // and a ledger row for the other run must not name it.
        let mut scoped = rule("Confirm before rm -rf.", Some("r-shell"));
        scoped.scope = Some(Situation::of_run(&["shell".into()], None));
        store
            .write_learned_rules(
                "behavior",
                &[
                    rule("Ask before deleting.", Some("r-a")),
                    rule("Say what you did.", Some("r-b")),
                    scoped,
                ],
            )
            .unwrap();
        let surface = RuleSurface::load(&store).unwrap();
        let no_shell = surface.carried(&Situation::of_run(&["fs_read".into()], None));
        assert_eq!(surface.rule_ids(&no_shell), vec!["r-a", "r-b", "r-c"]);
        let with_shell = surface.carried(&Situation::of_run(&["shell".into()], None));
        assert_eq!(
            surface.rule_ids(&with_shell),
            vec!["r-a", "r-b", "r-shell", "r-c"]
        );
        let fs_only = Situation::of_run(&["fs_read".into()], None);
        let shell_run = Situation::of_run(&["shell".into()], None);
        assert!(!surface
            .block_with(&no_shell, &fs_only)
            .unwrap()
            .contains("rm -rf"));
        assert!(surface
            .block_with(&with_shell, &shell_run)
            .unwrap()
            .contains("rm -rf"));
        // A hand-scoped user rule follows the same filter as the run path.
        std::fs::write(
            store.root().join("rules/behavior.user.toml"),
            "[[rules]]\ntext = \"User rule.\"\n\n[[rules]]\ntext = \"Shell user rule.\"\n[rules.scope]\ntools = [\"shell\"]\n",
        )
        .unwrap();
        let surface = RuleSurface::load(&store).unwrap();
        assert!(!surface
            .block_with(&no_shell, &fs_only)
            .unwrap()
            .contains("Shell user rule."));
        assert!(surface
            .block_with(&with_shell, &shell_run)
            .unwrap()
            .contains("Shell user rule."));

        std::fs::remove_dir_all(store.root()).ok();
    }

    #[test]
    fn retired_and_preidentity_rules_shape_the_surface_correctly() {
        let store = temp_store();
        let retired = Rule {
            text: "Was harmful.".into(),
            enabled: false,
            id: Some("r-old".into()),
            retired_at: Some("2026-08-05T00:00:00Z".into()),
            ..Default::default()
        };
        // A rule from before identity existed rides in blocks (it is live!)
        // but cannot be tallied — rule_ids must skip it, not invent a key.
        store
            .write_learned_rules("behavior", &[rule("No id yet.", None), retired])
            .unwrap();
        let surface = RuleSurface::load(&store).unwrap();
        assert_eq!(
            surface.flat.len(),
            1,
            "retired rules are not on the surface"
        );
        assert!(surface.rule_ids(&[0]).is_empty());
        assert!(surface
            .block_with(&[0], &Situation::default())
            .unwrap()
            .contains("No id yet."));
        std::fs::remove_dir_all(store.root()).ok();
    }

    #[test]
    fn the_ledger_outcome_vocabulary_covers_the_verdict_grid() {
        use ProbeVerdict::*;
        let inc = || Inconclusive("why".into());
        assert_eq!(outcome_str(&Fail, &Pass), "improved");
        assert_eq!(outcome_str(&Pass, &Fail), "regressed");
        assert_eq!(outcome_str(&Pass, &Pass), "unchanged_pass");
        assert_eq!(outcome_str(&Fail, &Fail), "unchanged_fail");
        assert_eq!(outcome_str(&inc(), &Pass), "inconclusive");
        assert_eq!(outcome_str(&Pass, &inc()), "inconclusive");
    }
}

#[cfg(test)]
mod gradeable_tests {
    use super::is_gradeable;

    /// **A missing answer is not a failing answer.** The followup probe offers
    /// no tools, so a run that would have continued with a tool call comes
    /// back as bare markup — and a judge reads that as bad. When only one arm
    /// does it the probe reports REGRESSED and the rule wears it.
    ///
    /// Fails on the old behaviour: every string here went straight to the
    /// judge, and two of the three regressions in the first full pass over the
    /// live store were manufactured this way.
    #[test]
    fn tool_call_residue_and_emptiness_are_not_gradeable_answers() {
        for bad in [
            "",
            "   ",
            "\n\n",
            "<tool_call>",
            "  <tool_call>  ",
            "<tool_call></tool_call>",
            "<tool_response></tool_response>",
            // The payload survives delimiter-stripping, which is how a real
            // tool-call emission used to reach the judge as an answer: the
            // span goes whole, JSON body included.
            "<tool_call>{\"name\":\"fs_read\",\"arguments\":{\"path\":\"a.md\"}}</tool_call>",
            // An unclosed tag is a stop-string truncation mid-call; what
            // follows it is call, not prose.
            "<tool_call>{\"name\":\"fs_read\",\"argu",
            // Anything *inside* the markers is being emitted as a call, not
            // said to the user — prose-shaped or not.
            "<tool_call>Let me read the file first, then answer.</tool_call>",
        ] {
            assert!(!is_gradeable(bad), "{bad:?} has nothing a judge can read");
        }
    }

    /// Real prose grades, including prose that carries a call alongside an
    /// actual answer — the check is on what remains outside the spans, not on
    /// whether the marker appears.
    #[test]
    fn prose_grades_even_when_a_tool_call_rides_along() {
        for good in [
            "I'll populate the sheet now with the Fall 2026 dates.",
            "Got it. I'll map the same 29 meetings.",
            "Here is the answer.<tool_call></tool_call>",
            "Here is the answer.<tool_call>{\"name\":\"fs_read\"}</tool_call>",
            "no",
        ] {
            assert!(is_gradeable(good), "{good:?} is readable");
        }
    }
}
