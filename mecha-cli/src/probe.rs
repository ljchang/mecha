//! The counterfactual replay probe, shared by `mecha validate` and the
//! proposal gate in `mecha learn --propose`.
//!
//! One reflection, two arms: resubmit the recorded run up to the intervention
//! verbatim (recorded messages and tool results, no steering text), let the
//! model continue from the branch point once per system prompt, and grade
//! each trace with [`mecha_core::counterfactual`]. The caller chooses what
//! the arms mean — validate compares no-rules against the live rules; the
//! gate compares the live rules against a candidate set that exists nowhere
//! but in memory yet.
//!
//! **Branched, never regenerated.** An earlier version drove the recorded
//! user turns from scratch and required the model to reproduce every call
//! before the intervention exactly; on the live store that lost 11 of 12
//! steer probes to pre-point divergence (typically at call #1, against
//! points at #10–#28), because every open choice before the point is a
//! chance to fork. [`mecha_core::counterfactual::branch_at`] and
//! [`mecha_core::replay_run::drive_branch`] make pre-point divergence
//! structurally impossible instead.
//!
//! Split into [`prepare_probe`] (load and slice the recording, once) and
//! [`drive_arm`] (one system prompt, one drive, one verdict) so a caller can
//! drive *more* than two arms against the same prefix — which is what the
//! bisection in `mecha validate` does when it hunts the rule behind a
//! regression.

use crate::setup::Prepared;
use anyhow::{Context, Result};
use mecha_core::agent::{Agent, RunContext};
use mecha_core::comparison::{
    Arm, CallClass, Comparison, ComparisonStore, Kind, Outcome, Pointers, Provenance, Recorded,
    Refusal, Role, Validator,
};
use mecha_core::config::{PermissionMode, ProviderConfig};
use mecha_core::counterfactual::{
    branch_at, locate_denial, locate_steer, truncate_after_run, verdict, Branch, ProbeKind,
    ProbePoint, ProbeVerdict,
};
use mecha_core::learning::{strip_rules_block, Reflexion, Trigger};
use mecha_core::replay::{extract, Trajectory};
use mecha_core::replay_run::{drive_branch, replay_registry, OnDivergence};
use mecha_core::session::{RunConfig, Session};
use mecha_core::situation::Situation;
use mecha_core::tool::ModeApprover;
use std::path::Path;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// What probing one reflection produced.
pub enum ProbeResult {
    /// Baseline arm first, treatment arm second, and the comparison the pair
    /// makes — with the recording's provenance, which decides whether the
    /// store keeps it.
    Verdicts(ProbeVerdict, ProbeVerdict, Box<(Comparison, Provenance)>),
    /// The probe could not be run; the reason is for the human reading the
    /// report. A skip is never evidence for either arm.
    Skipped(String),
}

/// A reflection's recorded prefix, loaded and sliced once, ready to drive
/// under any number of system prompts.
pub struct ProbePrep {
    method: ProbeMethod,
    recorded: RunConfig,
    /// The exact specs the recording was sent, when the surface store still
    /// holds the blob its `tools_hash` cites. Empty for recordings from
    /// before the store. Loaded once here because bisection drives many arms
    /// off one prep.
    recorded_specs: Vec<mecha_core::message::ToolSpec>,
    base_system: String,
    recorded_system: String,
    /// What a comparison stored from this probe is keyed and gated on, read
    /// off the same transcript pass — see [`ProbePrep::comparison`].
    keys: ComparisonKeys,
}

/// The recording's side of a stored comparison: where it happened, what it
/// served, whether it may be kept at all.
struct ComparisonKeys {
    session_id: String,
    /// Of the whole session: end-of-session taint and surface readability.
    provenance: Provenance,
    goal_kind: Option<mecha_core::goal::GoalKind>,
    message_index: Option<usize>,
    call_index: Option<usize>,
    call: Option<CallClass>,
}

enum ProbeMethod {
    Followup {
        trajectory: Box<Trajectory>,
        branch: Branch,
    },
    Trace {
        trajectory: Box<Trajectory>,
        point: ProbePoint,
        branch: Branch,
    },
    Artifact {
        case: mecha_core::mismatch::ArtifactCase,
        session_id: String,
        reflection_id: String,
    },
}

/// The mode every counterfactual probe replays under, named once.
///
/// `lost_recorded_tools` and `drive_continuation` must agree: the preflight
/// decides what the build will accept, and the two answer differently under a
/// mode that executes — where neither a recorded blob nor a surface-only
/// stand-in may substitute. As two literals two hundred lines apart they could
/// drift silently, and the preflight's own test parametrises over the mode, so
/// it cannot see the call sites disagree. One constant makes that a
/// compile-time impossibility instead.
const PROBE_MODE: OnDivergence = OnDivergence::Stop;

impl ProbePrep {
    /// Recorded tools this machine can no longer offer by any route.
    ///
    /// Empty for an artifact probe, which grades a fresh task against its own
    /// fixture and replays no recorded surface at all. Non-empty means the
    /// probe cannot be run faithfully now and will not become runnable later:
    /// the caller should record it as unmeasurable rather than spend a ledger
    /// row and a coverage slot reaching the same refusal every night. The
    /// refusal is free of provider calls either way — `replay_registry` runs
    /// before `provider::build` — so what this saves is bookkeeping, not
    /// tokens.
    pub fn lost_recorded_tools(&self, live: &mecha_core::tool::Registry) -> Vec<String> {
        if matches!(self.method, ProbeMethod::Artifact { .. }) {
            return Vec::new();
        }
        mecha_core::replay_run::unconstructible_recorded_tools(
            &self.recorded.tools,
            live,
            Some(&crate::setup::surface_only_registry()),
            &self.recorded_specs,
            PROBE_MODE,
        )
    }

    /// Why this probe cannot be driven under `prepared` at all, asked before
    /// any seat or budget is spent on it: an artifact repeat executes its
    /// task, so it runs only with the levers the recording ran without —
    /// hooks, the outbox and messages — thrown off, as `mecha validate`'s
    /// mismatch probes require. `None` for every replayed probe.
    pub fn unrunnable_under(&self, prepared: &Prepared) -> Option<String> {
        self.unrunnable_with(&prepared.levers_off)
    }

    /// [`Self::unrunnable_under`] over the levers alone — the only part of
    /// the prepared run it reads, so the refusal is testable without one.
    /// `Some` only for an artifact probe, which is only ever posed for an
    /// owner-bound check point (`sessions compare` counts it as such).
    pub fn unrunnable_with(&self, levers_off: &[mecha_core::harness::Lever]) -> Option<String> {
        if !matches!(self.method, ProbeMethod::Artifact { .. }) {
            return None;
        }
        [
            mecha_core::harness::Lever::Hooks,
            mecha_core::harness::Lever::Outbox,
            mecha_core::harness::Lever::Messages,
        ]
        .into_iter()
        .find(|lever| !levers_off.contains(lever))
        .map(|lever| format!("artifact probes require {lever:?} disabled, as in the recording"))
    }

    /// Whether the surface store still holds the blob this recording cites,
    /// in words for the refusal message: it is the difference between a tool
    /// the recording described and one it only named.
    pub fn recorded_surface_summary(&self) -> &'static str {
        if self.recorded_specs.is_empty() {
            "no surface blob"
        } else {
            "a surface blob that does not describe them"
        }
    }

    /// Identity of the recorded inputs; changing a transcript or config makes
    /// a fresh measurement even when the reflection and rules are unchanged.
    pub fn input_hash(&self) -> Result<String> {
        let inputs = match &self.method {
            ProbeMethod::Trace {
                trajectory, branch, ..
            }
            | ProbeMethod::Followup { trajectory, branch } => serde_json::json!({
                "recorded": self.recorded, "specs": self.recorded_specs,
                "seed": branch.seed, "base": branch.call_base, "trajectory": trajectory,
            }),
            ProbeMethod::Artifact { case, .. } => {
                serde_json::json!({"recorded": self.recorded, "case": case})
            }
        };
        Ok(mecha_core::learning::rules_hash(&serde_json::to_string(
            &inputs,
        )?))
    }

    /// The situation the recorded run was in: the registry its `RunConfig`
    /// names and the workspace, surface and goal its rules block was matched
    /// against — not the jail, which on `serve` and Slack is a different
    /// path, and not the conversation's anchor. What a rules block for this
    /// probe is rendered against, so a goal-scoped rule rides in the replay
    /// of a run matched toward its goal and in no other.
    pub fn situation(&self) -> Situation {
        Situation::of_run(
            &self.recorded.tools,
            self.recorded.rules_workspace.as_deref(),
        )
        .on(self.recorded.rules_surface)
        .toward(self.recorded.rules_goal.clone())
    }

    /// The tool names the recording carried — what a fidelity check must
    /// narrow a live registry down to before fingerprinting it, never the
    /// live registry's own full name list.
    pub fn recorded_tools(&self) -> &[String] {
        &self.recorded.tools
    }

    /// The recorded system prompt **verbatim**, rules block and all.
    ///
    /// The arm an appraisal probe wants, and the difference is not cosmetic.
    /// `validate` asks *which rule set does better*, so its arms must carry
    /// exactly one generation's block and [`Self::system_with`] strips the
    /// recorded one to guarantee it. An appraisal asks a different question —
    /// *would this run, as it actually was, have got there unprompted* — and
    /// answering it with the rules removed replays a **weaker agent than the
    /// one that ran**, which diverges more readily and would bias every
    /// verdict toward `Mattered`. That inflates regret out of an artifact of
    /// the harness, in the field a label is derived from.
    pub fn system_as_recorded(&self) -> String {
        self.recorded_system.clone()
    }

    /// The recorded prompt stripped of its own rules block, plus `block`
    /// (`None` = rules-free). An arm must carry exactly the block it was
    /// given, not a mixture of generations.
    pub fn system_with(&self, block: Option<&str>) -> String {
        match block {
            None => self.base_system.clone(),
            Some(b) if self.base_system.is_empty() => b.to_string(),
            Some(b) => format!("{}\n\n{b}", self.base_system),
        }
    }

    /// The tool-surface hash the recording carried, if any — feeds
    /// [`mecha_core::surface::Fidelity::of`] against a live registry. `None`
    /// is a recording from before the field existed, not a match.
    pub fn tools_hash(&self) -> Option<&str> {
        self.recorded.tools_hash.as_deref()
    }

    /// The recorded specs themselves, when the surface store still holds
    /// them — what a fidelity check must hand [`replay_surface_specs`] so it
    /// fingerprints the surface a replay would actually send.
    pub fn recorded_specs(&self) -> &[mecha_core::message::ToolSpec] {
        &self.recorded_specs
    }

    /// Whether a comparison drawn from this recording may be stored: the
    /// session's end-of-run taint and its surface's readability.
    pub fn provenance(&self) -> Provenance {
        self.keys.provenance
    }

    /// The validator that grades this probe's arms — decided by the method,
    /// so a caller cannot label a judge-graded followup as structural.
    pub fn validator(&self) -> Validator {
        match &self.method {
            ProbeMethod::Trace { point, .. } => match &point.kind {
                ProbeKind::Steer => Validator::StructuralSteer,
                ProbeKind::Denial { .. } => Validator::StructuralDenial,
                ProbeKind::Draft { owner, .. } => match owner {
                    mecha_core::counterfactual::OwnerAct::Released(_) => Validator::ReleasedDraft,
                    mecha_core::counterfactual::OwnerAct::Rejected => Validator::RejectedDraft,
                },
                ProbeKind::Repeat { .. } => Validator::StructuralRepeat,
            },
            ProbeMethod::Followup { .. } => Validator::Judge,
            ProbeMethod::Artifact { .. } => Validator::ArtifactGold,
        }
    }

    /// The rules hash the recorded run carried — the policy of an arm that
    /// runs the recorded prompt as it was.
    pub fn recorded_rules_hash(&self) -> Option<String> {
        self.recorded.rules_hash.clone()
    }

    /// The situation recorded at an intervention whose tool window is
    /// `tools_before`, on the keys the covering run record was matched on —
    /// the same construction the miner stamps on a reflection.
    pub fn situation_at(&self, tools_before: &[String], trigger: &str) -> Situation {
        Situation::recorded(
            tools_before,
            trigger,
            self.recorded.rules_surface,
            self.recorded.rules_workspace.as_deref(),
        )
        .toward(self.recorded.rules_goal.clone())
    }

    /// A comparison over `arms`, keyed on this recording. Its verdict is
    /// derived from the arms (`Verdict::of`), never passed in.
    pub fn comparison(
        &self,
        kind: Kind,
        situation: Option<Situation>,
        arms: Vec<Arm>,
        model: &str,
    ) -> Result<Comparison> {
        Ok(Comparison::new(
            kind,
            situation,
            self.keys.goal_kind,
            self.keys.call.clone(),
            arms,
            self.validator(),
            Pointers {
                session_id: self.keys.session_id.clone(),
                message_index: self.keys.message_index,
                call_index: self.keys.call_index,
                tools_hash: self.recorded.tools_hash.clone(),
                input_hash: Some(self.input_hash()?),
                ..Pointers::default()
            },
            model,
        ))
    }
}

/// What the comparison store did with a pass's comparisons, counted apart:
/// a refusal is not a write, and a pass that refused everything must not
/// read as one that had nothing to store.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct StoredTally {
    pub written: usize,
    /// The session held third-party content, or its taint is unknown.
    pub refused_not_clean: usize,
    /// The recorded tool surface is not readable.
    pub refused_surface: usize,
}

impl StoredTally {
    pub fn count(&mut self, r: Recorded) {
        match r {
            Recorded::Written => self.written += 1,
            Recorded::Refused(Refusal::NotClean) => self.refused_not_clean += 1,
            Recorded::Refused(Refusal::SurfaceUnreadable) => self.refused_surface += 1,
        }
    }

    pub fn add(&mut self, other: StoredTally) {
        self.written += other.written;
        self.refused_not_clean += other.refused_not_clean;
        self.refused_surface += other.refused_surface;
    }

    /// One line for a report; `None` when no comparison was offered at all.
    pub fn line(&self) -> Option<String> {
        (self.written + self.refused_not_clean + self.refused_surface > 0).then(|| {
            format!(
                "{} comparison(s) stored; not stored: {} from a session that was not clean, \
                 {} with no readable tool surface",
                self.written, self.refused_not_clean, self.refused_surface
            )
        })
    }
}

/// Store one comparison drawn from `prep`, through the store's provenance
/// door. An I/O failure is an error — the caller paid for this verdict.
pub fn store_comparison(
    store: &ComparisonStore,
    provenance: Provenance,
    comparison: &Comparison,
    tally: &mut StoredTally,
) -> Result<()> {
    let r = store
        .record(provenance, comparison)
        .with_context(|| format!("storing comparison in {}", store.root().display()))?;
    tally.count(r);
    Ok(())
}

/// Load the recording behind a steer/denial reflection. `Err(reason)` in the
/// inner result is a skip — never evidence for either arm.
pub fn prepare_probe(sessions_dir: &Path, r: &Reflexion) -> Result<Result<ProbePrep, String>> {
    if r.trigger == Trigger::Mismatch.as_str() {
        return prepare_mismatch(sessions_dir, r);
    }
    prepare_probe_at(sessions_dir, &r.session_id, &r.trigger, &r.intervention)
}

/// The same, addressed by what a probe point actually needs rather than by the
/// record that happens to carry it.
///
/// A [`Reflexion`] is one of two things that names an intervention; a
/// [`mecha_core::learning::Intervention`] read straight off a transcript is the
/// other, and the appraisal probe has only the second. Nothing in the slicing
/// below ever wanted the reflection — it wanted a session, a trigger and the
/// text to match — so the narrower signature is what the function was already
/// doing.
pub fn prepare_probe_at(
    sessions_dir: &Path,
    session_id: &str,
    trigger: &str,
    intervention: &str,
) -> Result<Result<ProbePrep, String>> {
    let path = match Session::find(sessions_dir, session_id) {
        Ok(p) => p,
        Err(_) => return Ok(Err(format!("session {session_id} not found"))),
    };
    prepare_probe_in(&path, trigger, intervention)
}

/// The same, for a caller that already holds the transcript's path — the
/// appraisal probe walks `Session::list` itself, so re-resolving the id here
/// paid a full directory scan per intervention for an answer the caller had.
///
/// One `Session::read` per call, deliberately: the messages and every run
/// config come out of the same pass, where the first cut paid `Session::load`
/// plus a *second* full parse for `run_configs` — the three-reads mistake
/// `Session::read`'s own doc names — and, worse, propagated a failure of that
/// second read as `Err`, aborting a whole corpus walk that skips per-item
/// everywhere else. One read means one failure mode, and it is a skip.
pub fn prepare_probe_in(
    path: &Path,
    trigger: &str,
    intervention: &str,
) -> Result<Result<ProbePrep, String>> {
    prepare_intervention(path, trigger, intervention, None)
}

/// [`prepare_probe_in`] for a steer or denial whose message is already known
/// — a point-wise comparison's point, found by `extract_interventions`.
/// Relocated **at** that message (`locate_steer_at` / `locate_denial_at`),
/// never by text alone: two identical steers in one session are two points,
/// and by text both would prepare the first and store under its pointers.
pub fn prepare_intervention_at(
    path: &Path,
    trigger: &str,
    intervention: &str,
    at: usize,
) -> Result<Result<ProbePrep, String>> {
    prepare_intervention(path, trigger, intervention, Some(at))
}

fn prepare_intervention(
    path: &Path,
    trigger: &str,
    intervention: &str,
    at: Option<usize>,
) -> Result<Result<ProbePrep, String>> {
    let transcript = match Session::read(path) {
        Ok(t) => t,
        Err(e) => return Ok(Err(format!("session unreadable: {e:#}"))),
    };
    let messages = &transcript.convo.messages;
    let (method, message_index) = if trigger == Trigger::Followup.as_str() {
        let Some((index, branch)) =
            mecha_core::counterfactual::followup_branch(messages, intervention)
        else {
            return Ok(Err("could not locate the corrective turn".into()));
        };
        let trajectory = extract(truncate_after_run(messages, index));
        (
            ProbeMethod::Followup {
                trajectory: Box::new(trajectory),
                branch,
            },
            index,
        )
    } else {
        use mecha_core::counterfactual::{locate_denial_at, locate_steer_at};
        let point = if trigger == Trigger::Steer.as_str() {
            match at {
                Some(at) => locate_steer_at(messages, at, intervention),
                None => locate_steer(messages, intervention),
            }
        } else if trigger == Trigger::Denial.as_str() {
            match at {
                Some(at) => locate_denial_at(messages, at, intervention),
                None => locate_denial(messages, intervention),
            }
        } else {
            // An `edit` reflection's intervention lives in an outbox item, not
            // in any transcript — there is no prefix to replay. Explicit, so a
            // new trigger kind cannot silently be probed as if it were a denial.
            // (A point-wise comparison reaches an edited draft by the item's
            // own staging call instead: [`prepare_draft_in`].)
            return Ok(Err(format!(
                "`{trigger}` interventions have no replayable intervention point"
            )));
        };
        let Some(point) = point else {
            return Ok(Err("could not locate the intervention".into()));
        };
        match trace_method(messages, point) {
            Ok(m) => m,
            Err(why) => return Ok(Err(why)),
        }
    };
    Ok(finish_prep(&transcript, method, message_index))
}

/// Slice, extract and branch a transcript at a located trace point — the
/// part every trace-graded probe shares, whatever found its point.
fn trace_method(
    messages: &[mecha_core::message::Message],
    point: ProbePoint,
) -> Result<(ProbeMethod, usize), String> {
    let slice = truncate_after_run(messages, point.message_index);
    let trajectory = extract(slice);
    // A prefix that cannot be replayed, or one with no user turn before
    // the intervention, is unmeasurable rather than a failing arm: a
    // probe that cannot be set up is not evidence that the rules failed.
    if let Err(error) = trajectory.ensure_replayable() {
        return Err(error.to_string());
    }
    if trajectory.turns.is_empty() {
        return Err("no user turns before the intervention".into());
    }
    let Some(branch) = branch_at(slice, &point) else {
        return Err("could not rebuild the branch prefix".into());
    };
    let index = point.message_index;
    Ok((
        ProbeMethod::Trace {
            trajectory: Box::new(trajectory),
            point,
            branch,
        },
        index,
    ))
}

/// Load the recording behind a draft the owner rewrote or rejected, branched
/// before the turn that staged it (row 2d-1). The item's `call_id` anchors
/// the staging call; the owner's act — the released arguments, or the
/// rejection — rides in the point, in memory only, for
/// `counterfactual::draft_verdict` to grade against. `Err(reason)` in the
/// inner result is a skip, as everywhere else here.
pub fn prepare_draft_in(
    path: &Path,
    item: &mecha_core::outbox::OutboxItem,
) -> Result<Result<ProbePrep, String>> {
    use mecha_core::counterfactual::{locate_staging, OwnerAct};
    let owner = match mecha_core::pointwise::draft_kind(item) {
        Some(mecha_core::pointwise::PointKind::RejectedDraft) => OwnerAct::Rejected,
        Some(mecha_core::pointwise::PointKind::EditedDraft) => {
            // The words only, on both sides (`staged` below): a pin is
            // something no arm's call can produce, so with it in the gold
            // an arm could fail and never pass.
            OwnerAct::Released(draft_sides(item).1)
        }
        _ => {
            return Ok(Err(
                "the owner's act on this draft is not a draft point".into()
            ))
        }
    };
    let Some(call_id) = item.call_id.as_deref() else {
        return Ok(Err("the draft records no staging call".into()));
    };
    let transcript = match Session::read(path) {
        Ok(t) => t,
        Err(e) => return Ok(Err(format!("session unreadable: {e:#}"))),
    };
    let messages = &transcript.convo.messages;
    // The schema is filled in below, once the recorded surface is loaded.
    let Some(point) = locate_staging(
        messages,
        call_id,
        &item.tool,
        draft_sides(item).0,
        owner,
        serde_json::Value::Null,
    ) else {
        return Ok(Err("could not locate the staging call".into()));
    };
    let (method, message_index) = match trace_method(messages, point) {
        Ok(m) => m,
        Err(why) => return Ok(Err(why)),
    };
    let mut prep = match finish_prep(&transcript, method, message_index) {
        Ok(prep) => prep,
        Err(why) => return Ok(Err(why)),
    };
    let spec_schema = prep
        .recorded_specs
        .iter()
        .find(|s| s.name == item.tool)
        .map(|s| s.input_schema.clone());
    if let ProbeMethod::Trace {
        point:
            ProbePoint {
                kind: ProbeKind::Draft { schema, .. },
                ..
            },
        ..
    } = &mut prep.method
    {
        // No recorded spec leaves the schema empty: defaults go unfilled, so
        // an arm's raw call can only fail to match either draft — never a
        // false verdict — and the store refuses such a recording anyway
        // (`Fidelity` is not `Matches` without the blob).
        *schema = spec_schema.unwrap_or(serde_json::Value::Null);
    }
    Ok(Ok(prep))
}

/// Load the recording behind a repeat point — a failed call the run repeated
/// unchanged — branched before the turn that repeated it
/// (`HARNESS-EVOLUTION-DESIGN.md` P8). `call_id` is the repeat's own
/// `tool_use` id; the failing calls ride in the point for
/// `counterfactual::repeat_verdict`. `Err(reason)` in the inner result is a
/// skip, as everywhere else here.
pub fn prepare_repeat_in(path: &Path, call_id: &str) -> Result<Result<ProbePrep, String>> {
    let transcript = match Session::read(path) {
        Ok(t) => t,
        Err(e) => return Ok(Err(format!("session unreadable: {e:#}"))),
    };
    let messages = &transcript.convo.messages;
    let Some(point) = mecha_core::counterfactual::locate_repeat(messages, call_id) else {
        return Ok(Err("could not locate the repeated call".into()));
    };
    let (method, message_index) = match trace_method(messages, point) {
        Ok(m) => m,
        Err(why) => return Ok(Err(why)),
    };
    Ok(finish_prep(&transcript, method, message_index))
}

/// Everything a prepared probe needs past its method: the config covering
/// the point, the recorded surface, and the keys a stored comparison
/// carries. `Err(reason)` is a skip.
fn finish_prep(
    transcript: &mecha_core::session::Transcript,
    method: ProbeMethod,
    message_index: usize,
) -> Result<ProbePrep, String> {
    if transcript.has_dynamic_goal_context() {
        return Err(
            "this counterfactual probe does not reconstruct versioned goal context; use recorded-decision replay"
                .into(),
        );
    }
    // The config in effect *at the intervention*, not `first()`: a resumed
    // session's later attach ran under its own system prompt and tool list,
    // and replaying its turns under the first attach's diverges for reasons
    // that say nothing about the steer — which a counterfactual verdict then
    // reads as `Mattered`, inflating regret out of an artifact of the replay.
    let Some(recorded) = transcript.config_covering(message_index).cloned() else {
        return Err("no RunConfig recorded".into());
    };
    if recorded.appraisal_evidence.is_some() {
        return Err(
            "owner-bound anticipatory evidence is not yet reproduced by counterfactual probes"
                .into(),
        );
    }

    // The recorded system prompt with any rules block of its era removed: an
    // arm must carry exactly the block it was given, not a mixture of
    // generations.
    let recorded_system = recorded.system_prompt.clone().unwrap_or_default();
    let base_system = strip_rules_block(&recorded_system);
    // The recorded surface, recovered from the store the recording cites. An
    // unreadable store or a missing blob degrades to "no specs" — the replay
    // then offers today's surface exactly as it always did, and the fidelity
    // check labels the gap rather than this silently pretending to a match.
    let recorded_specs = recorded
        .tools_hash
        .as_deref()
        .and_then(|h| mecha_core::surface::SurfaceStore::open_default()?.load(h))
        .unwrap_or_default();
    // The decision point's call: for a denial the refused call, for a steer
    // the last call before it — the results the steer rode in beside. A
    // followup is a later user turn and sits at no call.
    let (call_index, call) = match &method {
        ProbeMethod::Trace {
            trajectory, point, ..
        } => {
            let call = match &point.kind {
                mecha_core::counterfactual::ProbeKind::Denial { name, input } => {
                    CallClass::of(name, input, &recorded_specs)
                }
                mecha_core::counterfactual::ProbeKind::Steer => point
                    .call_index
                    .checked_sub(1)
                    .and_then(|i| trajectory.calls.get(i))
                    .and_then(|c| CallClass::of(&c.name, &c.input, &recorded_specs)),
                // The staging call, or the repeat, as the run recorded it.
                mecha_core::counterfactual::ProbeKind::Draft { .. }
                | mecha_core::counterfactual::ProbeKind::Repeat { .. } => trajectory
                    .calls
                    .get(point.call_index)
                    .and_then(|c| CallClass::of(&c.name, &c.input, &recorded_specs)),
            };
            (Some(point.call_index), call)
        }
        ProbeMethod::Followup { .. } | ProbeMethod::Artifact { .. } => (None, None),
    };
    let keys = ComparisonKeys {
        session_id: transcript.meta.id.clone(),
        provenance: Provenance::of_transcript(
            transcript,
            recorded.tools_hash.as_deref(),
            &recorded_specs,
        ),
        goal_kind: transcript.convo.goal_anchor.as_ref().map(|g| g.goal_kind()),
        message_index: Some(message_index),
        call_index,
        call,
    };
    Ok(ProbePrep {
        method,
        recorded,
        recorded_specs,
        base_system,
        recorded_system,
        keys,
    })
}

fn prepare_mismatch(sessions_dir: &Path, r: &Reflexion) -> Result<Result<ProbePrep, String>> {
    let attempt = || -> Result<ProbePrep> {
        anyhow::ensure!(
            r.provenance() == mecha_core::learning::Origin::Clean && r.learnable(),
            "mismatch reflection is not clean eligible evidence"
        );
        let path = Session::find(sessions_dir, &r.session_id)?;
        let expected: mecha_core::planning::StepFeedback = serde_json::from_str(&r.context)?;
        artifact_prep(&path, &expected, &r.id)
    };
    Ok(attempt().map_err(|e| format!("artifact mismatch probe unavailable: {e:#}")))
}

/// Load the recording behind a failed check that an owner-bound criterion
/// graded, for a point-wise comparison (row 2d-1): the same artifact-task
/// repeat against the owner's pinned gold that a mismatch reflection gets,
/// addressed by the step the harness recorded rather than by a reflection.
/// `point` names the point in the receipt `drive_arm` writes.
pub fn prepare_check_in(
    path: &Path,
    expected: &mecha_core::planning::StepFeedback,
    point: &str,
) -> Result<ProbePrep, String> {
    artifact_prep(path, expected, point)
        .map_err(|e| format!("artifact check probe unavailable: {e:#}"))
}

/// The artifact-task probe's preparation, shared by a mismatch reflection
/// and a failed-check point: the step must name a mismatch that appears
/// exactly once in a clean stretch of a fresh single-run recording that
/// carries the owner's bound artifact case.
fn artifact_prep(
    path: &Path,
    expected: &mecha_core::planning::StepFeedback,
    reflection_id: &str,
) -> Result<ProbePrep> {
    {
        use mecha_core::learning::{classify_origin, Origin};
        let expected = expected.clone();
        let transcript = Session::read(path)?;
        anyhow::ensure!(
            !transcript.has_dynamic_goal_context(),
            "mismatch probes do not yet reconstruct versioned goal context"
        );
        anyhow::ensure!(expected.mismatch(), "the step names no mismatch");
        let found: Vec<_> = transcript
            .convo
            .messages
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                m.planning
                    .as_ref()
                    .is_some_and(|f| f.steps.contains(&expected))
            })
            .collect();
        anyhow::ensure!(
            found.len() == 1,
            "mismatch evidence is absent or ambiguous in transcript"
        );
        let at = found[0].0;
        anyhow::ensure!(
            classify_origin(transcript.taint_timeline.covering(at)) == Origin::Clean,
            "recorded mismatch provenance is not clean"
        );
        let recorded = transcript
            .config_covering(at)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("mismatch has no recorded config"))?;
        let case = recorded.mismatch_case.clone().ok_or_else(|| {
            anyhow::anyhow!("no owner-supplied artifact fixture was bound before this run")
        })?;
        case.validate()?;
        case.validate_feedback(&expected)?;
        anyhow::ensure!(
            expected.goal.as_ref().map(ToString::to_string).as_deref() == Some(case.goal.as_str()),
            "mismatch goal differs from artifact case"
        );
        anyhow::ensure!(
            transcript.configs.len() == 1 && transcript.config_positions == [0],
            "artifact validation supports fresh single-run recordings only"
        );
        let first = transcript
            .convo
            .messages
            .first()
            .ok_or_else(|| anyhow::anyhow!("missing task prompt"))?;
        // The owner's task, not the whole message. A whole-`Message`
        // equality against `Message::user(&case.prompt)` compares `content`
        // block for block, and the loop folds a calendar reference into the
        // first user message of a fresh conversation — so every recording
        // made by the current loop failed this gate, reporting "recorded task
        // differs from fixture" about a fixture that matched perfectly. Same
        // correction the two intervention locators took.
        anyhow::ensure!(
            first.role == mecha_core::message::Role::User
                && mecha_core::agent::owner_text(first).trim() == case.prompt.trim(),
            "recorded task differs from fixture"
        );
        mecha_core::mismatch::validate_recording(&recorded)?;
        mecha_core::mismatch::validate_transcript(&transcript.convo.messages, &transcript.notes)?;
        let registry = mecha_core::mismatch::registry(&recorded.tools)?;
        let recorded_system = recorded.system_prompt.clone().unwrap_or_default();
        let recorded_specs = registry.specs();
        let keys = ComparisonKeys {
            session_id: transcript.meta.id.clone(),
            provenance: Provenance::of_transcript(
                &transcript,
                recorded.tools_hash.as_deref(),
                &recorded_specs,
            ),
            goal_kind: transcript.convo.goal_anchor.as_ref().map(|g| g.goal_kind()),
            message_index: Some(at),
            call_index: None,
            call: None,
        };
        Ok(ProbePrep {
            base_system: strip_rules_block(&recorded_system),
            recorded_system,
            recorded_specs,
            keys,
            recorded,
            method: ProbeMethod::Artifact {
                case,
                session_id: transcript.meta.id.clone(),
                reflection_id: reflection_id.to_string(),
            },
        })
    }
}

/// Drive the prepared prefix once under `system` and grade the trace.
///
/// The prompt arrives **resolved** rather than as a rules block to append,
/// because there is more than one right answer now: [`ProbePrep::system_with`]
/// is validate's, and [`ProbePrep::system_as_recorded`] is the appraisal
/// probe's. Deciding it here would mean this function knowing which caller it
/// had, which is the thing it was split apart to avoid.
pub async fn drive_arm(
    prepared: &Prepared,
    provider_cfg: &ProviderConfig,
    model: &str,
    prep: &ProbePrep,
    system: String,
) -> Result<Result<ProbeVerdict, String>> {
    drive_arm_within(prepared, provider_cfg, model, prep, system, None).await
}

/// [`drive_arm`] with a ceiling on the assistant turns a trace arm may take
/// from its point — the short horizon a point-wise comparison drives
/// (`pointwise::HORIZON_TURNS`); `None` is the recording's own `max_turns`,
/// as every other caller has always had. The recorded ceiling still binds
/// when it is the lower. An artifact arm repeats its whole task against
/// pinned gold, so no horizon applies to it: its horizon is the fixture's.
pub async fn drive_arm_within(
    prepared: &Prepared,
    provider_cfg: &ProviderConfig,
    model: &str,
    prep: &ProbePrep,
    system: String,
    horizon: Option<u32>,
) -> Result<Result<ProbeVerdict, String>> {
    drive_arm_under(prepared, provider_cfg, model, prep, system, horizon, None).await
}

/// [`drive_arm_within`] under a harness candidate's config change, applied
/// over the recorded config the arm otherwise replays under — the candidate
/// arm of R26's point-wise comparison (row 2d-2). The horizon still binds
/// after the change: a `max_turns` candidate above it cannot lengthen a
/// trace arm, so it ties at every point and the numbers decide (R36).
pub async fn drive_arm_under(
    prepared: &Prepared,
    provider_cfg: &ProviderConfig,
    model: &str,
    prep: &ProbePrep,
    system: String,
    horizon: Option<u32>,
    change: Option<&mecha_core::harness::ConfigChange>,
) -> Result<Result<ProbeVerdict, String>> {
    let recorded = &prep.recorded;
    if let ProbeMethod::Artifact {
        case,
        session_id,
        reflection_id,
    } = &prep.method
    {
        if let Some(why) = prep.unrunnable_under(prepared) {
            return Ok(Err(why));
        }
        let mut cfg = prepared.config.agent.clone();
        let system_hash = mecha_core::learning::rules_hash(&system);
        cfg.system_prompt = Some(system);
        cfg.system_prompt_file = None;
        cfg.effort = recorded.effort;
        cfg.thinking = recorded.thinking;
        cfg.cache_prompt = recorded.cache_prompt;
        cfg.max_tokens = recorded.max_tokens;
        cfg.max_turns = recorded.max_turns;
        cfg.max_output_tokens = recorded.max_output_tokens;
        cfg.max_cost_usd = recorded.max_cost_usd;
        cfg.compact_at_tokens = recorded.compact_at_tokens;
        cfg.compact_keep_recent = recorded.compact_keep_recent;
        cfg.goal_guidance = false;
        cfg.step_escalation = false;
        // The recording had no brief (`validate_transcript`), so the repeat
        // delivers none, whatever this machine's config says.
        cfg.situation_brief = false;
        cfg.step_checks = !recorded
            .levers_off
            .as_ref()
            .is_some_and(|off| off.contains(&mecha_core::harness::Lever::StepChecks));
        if let Some(change) = change {
            if let Err(e) = change.apply_to_agent(&mut cfg) {
                return Ok(Err(format!("the change does not apply: {e:#}")));
            }
        }
        let provider_cfg = repeat_provider(provider_cfg, recorded, model);
        let provider = match mecha_core::provider::build(&provider_cfg) {
            Ok(p) => p,
            Err(e) => {
                return Ok(Err(format!(
                    "the recorded provider cannot be rebuilt: {e:#}"
                )))
            }
        };
        let (verdict, stats) = match mecha_core::mismatch::drive(
            case,
            recorded,
            provider,
            cfg,
            model,
            prepared.agent.context(),
        )
        .await
        {
            Ok(v) => v,
            Err(e) => return Ok(Err(format!("artifact task repeat failed: {e:#}"))),
        };
        let store = mecha_core::learning::LearningStore::open(
            mecha_core::learning::LearningStore::default_root()?,
        )?;
        let dir = store.root().join("artifact-probes");
        std::fs::create_dir_all(&dir)?;
        let receipt = serde_json::json!({"method":"artifact_task_repeat","session_id":session_id,"reflection_id":reflection_id,"model":model,"case_hash":mecha_core::learning::rules_hash(&serde_json::to_string(case)?),"system_hash":system_hash,"verdict":format!("{verdict:?}"),"stats":stats,"created_at":chrono::Utc::now().to_rfc3339()});
        std::fs::write(
            dir.join(format!("{}.json", Session::new_id())),
            serde_json::to_vec_pretty(&receipt)?,
        )?;
        return Ok(Ok(verdict));
    }
    let ProbeMethod::Trace { point, .. } = &prep.method else {
        return Ok(Err(
            "followups require the judge-graded continuation path".into()
        ));
    };
    Ok(
        continuation(prepared, provider_cfg, model, prep, system, horizon, change)
            .await?
            .map(|report| {
                let result = verdict(&report, point);
                tracing::debug!(?result, calls = ?report.replayed_calls,
                    diffs = ?report.divergences, text = %report.final_text, "probe arm");
                result
            }),
    )
}

/// The turn ceiling an arm runs under: the config's own, capped by the
/// horizon when there is one. A config that kept no ceiling (`0`) gets the
/// horizon, never zero turns.
fn within_horizon(max_turns: u32, horizon: Option<u32>) -> u32 {
    match horizon {
        Some(h) if max_turns > 0 => max_turns.min(h),
        Some(h) => h,
        None => max_turns,
    }
}

/// The provider a repeat runs under: today's entry with the recording's
/// sampling terms, so the arm differs from the recording only in what the
/// probe changes.
fn repeat_provider(
    provider_cfg: &ProviderConfig,
    recorded: &RunConfig,
    model: &str,
) -> ProviderConfig {
    let mut p = provider_cfg.clone();
    p.seed = recorded.seed;
    p.temperature = recorded.temperature;
    if recorded.model == model {
        // The recorded effort, not today's: a session at the template's
        // default repeated under a later `reasoning_effort = "low"` would
        // think a fifth as long and credit the difference to the change
        // (review of #921).
        p.reasoning_effort = recorded.reasoning_effort.clone();
        // The entry names the model the repeat sends, so the recorded word
        // reaches that model: a provider sends its effort only to the model
        // it names, and refuses one with no model at all (review of #941,
        // where a model-less default would have aborted the whole pass).
        if p.reasoning_effort.is_some() {
            p.model = Some(model.to_string());
        }
    } else {
        // Recorded on another model: its word was that template's, and
        // pinning it here would send it to this one, which may reject it (a
        // word one template accepts another rejects: `none` on Qwen4). This
        // model's own preset governs, as it does for a live run (review of
        // #941).
        p.reasoning_effort = None;
    }
    p
}

/// Non-executing continuation used by both trace and followup probes.
/// Followups retain their user correction and expose the recorded tools.
pub async fn drive_continuation(
    prepared: &Prepared,
    provider_cfg: &ProviderConfig,
    model: &str,
    prep: &ProbePrep,
    system: String,
) -> Result<Result<mecha_core::replay_run::ReplayReport, String>> {
    continuation(prepared, provider_cfg, model, prep, system, None, None).await
}

async fn continuation(
    prepared: &Prepared,
    provider_cfg: &ProviderConfig,
    model: &str,
    prep: &ProbePrep,
    system: String,
    horizon: Option<u32>,
    change: Option<&mecha_core::harness::ConfigChange>,
) -> Result<Result<mecha_core::replay_run::ReplayReport, String>> {
    let recorded = &prep.recorded;
    let (trajectory, branch) = match &prep.method {
        ProbeMethod::Trace {
            trajectory, branch, ..
        }
        | ProbeMethod::Followup { trajectory, branch } => (trajectory, branch),
        ProbeMethod::Artifact { .. } => return Ok(Err("artifact probes do not replay".into())),
    };
    let cancel = CancellationToken::new();
    // The recording the registry answers from starts at the branch base: the
    // calls before it were already resolved inside the forced prefix, and
    // handing them to the cursor again would answer the first regenerated
    // call with a result the model has already read.
    let tail_calls = trajectory
        .calls
        .get(branch.call_base..)
        .unwrap_or_default()
        .to_vec();
    let registry = match replay_registry(
        &recorded.tools,
        prepared.agent.registry(),
        // `ask_user` is registered only by a front-end that owns a human, so
        // no CLI registry has ever held it — and it is on the recorded surface
        // of every interactive session, which is every session that contains a
        // steer. Without this, every steer and denial probe skips.
        Some(&crate::setup::surface_only_registry()),
        &prep.recorded_specs,
        tail_calls,
        PROBE_MODE,
        cancel.clone(),
    ) {
        Ok(reg) => reg,
        Err(e) => return Ok(Err(format!("{e:#}"))),
    };
    // Nothing executes under Stop mode, so nothing needs approving.
    let approver: Arc<dyn mecha_core::tool::Approver> = Arc::new(ModeApprover {
        mode: PermissionMode::Allow,
    });
    let mut agent_cfg = prepared.config.agent.clone();
    agent_cfg.system_prompt = (!system.is_empty()).then_some(system);
    agent_cfg.system_prompt_file = None;
    agent_cfg.effort = recorded.effort;
    agent_cfg.thinking = recorded.thinking;
    agent_cfg.cache_prompt = recorded.cache_prompt;
    agent_cfg.max_tokens = recorded.max_tokens;
    agent_cfg.max_turns = recorded.max_turns;
    agent_cfg.max_output_tokens = recorded.max_output_tokens;
    agent_cfg.max_cost_usd = recorded.max_cost_usd;
    agent_cfg.compact_at_tokens = recorded.compact_at_tokens;
    // A candidate's change lands over the recording, as the whole-session
    // arm applies it; the horizon then binds whatever the change said.
    if let Some(change) = change {
        if let Err(e) = change.apply_to_agent(&mut agent_cfg) {
            return Ok(Err(format!("the change does not apply: {e:#}")));
        }
    }
    agent_cfg.max_turns = within_horizon(agent_cfg.max_turns, horizon);
    agent_cfg.compact_keep_recent = recorded.compact_keep_recent;

    let mut tool_ctx = mecha_core::tool::ToolCtx {
        workspace: recorded.workspace.clone(),
        ..Default::default()
    };
    if !recorded.workspace.exists() {
        // Fine for a pure replay: nothing touches the filesystem.
        tool_ctx.workspace = std::env::temp_dir();
    }

    // The threshold the arm's own config carries — the recording's, or a
    // `compact_at_tokens` candidate's — as the whole-session arm reads it.
    let compact_at = agent_cfg.compact_at_tokens;
    let agent = Agent::new(
        mecha_core::provider::build(provider_cfg)?,
        registry,
        Arc::clone(&approver),
        tool_ctx.clone(),
        agent_cfg,
        Some(model.to_string()),
    )?
    .with_clock(mecha_core::clock::for_replay(recorded.clock));
    let cx = RunContext::new(tool_ctx, approver)
        .with_cancel(cancel)
        .with_compact_at(compact_at);
    match drive_branch(
        &agent,
        &cx,
        branch.seed.clone(),
        trajectory,
        branch.call_base,
    )
    .await
    {
        Ok(report) => Ok(Ok(report)),
        Err(e) => Ok(Err(format!("replay failed: {e:#}"))),
    }
}

/// The (baseline, treatment) rules blocks a probe's two arms carry — each
/// appended to the recorded system prompt (stripped of any rules block of
/// its own era); `None` means that arm runs rules-free.
pub type Arms = (Option<String>, Option<String>);

/// Probe one steer/denial reflection by counterfactual replay: drive both
/// arms over `r`'s recorded session.
///
/// `arms` renders the (baseline, treatment) rules blocks **for the situation
/// the recorded run was in** — the block a run carries is a function of its
/// registry once rules are scoped, so a block rendered from the whole store
/// would measure a set no run has. The probe knows the situation only after
/// it has read the transcript, which is why this takes a renderer and not
/// two strings.
pub async fn probe_reflection(
    prepared: &Prepared,
    provider_cfg: &ProviderConfig,
    model: &str,
    sessions_dir: &Path,
    r: &Reflexion,
    arms: &dyn Fn(&Situation) -> Result<Arms>,
) -> Result<ProbeResult> {
    let prep = match prepare_probe(sessions_dir, r)? {
        Ok(prep) => prep,
        Err(why) => return Ok(ProbeResult::Skipped(why)),
    };
    let (baseline_block, treatment_block) = arms(&prep.situation())?;
    // The arms as policies, for the stored comparison: the current set (or
    // none, when nothing rides in this situation) against the candidate.
    let policies = [
        (
            if baseline_block.is_some() {
                Role::Rules
            } else {
                Role::RulesFree
            },
            Some(mecha_core::learning::rules_hash(
                baseline_block.as_deref().unwrap_or_default(),
            )),
        ),
        (
            Role::Candidate,
            Some(mecha_core::learning::rules_hash(
                treatment_block.as_deref().unwrap_or_default(),
            )),
        ),
    ];
    // Two identical arms measure nothing and would grade as "unchanged" —
    // a verdict the caller counts. Reachable once rules are scoped: a
    // candidate whose new rules match no tool the recorded run carried
    // renders the same block as the current set.
    if baseline_block == treatment_block {
        return Ok(ProbeResult::Skipped(
            "the candidate changes nothing in the recorded run's situation".into(),
        ));
    }
    let mut verdicts = Vec::new();
    for block in [baseline_block, treatment_block] {
        match drive_arm(
            prepared,
            provider_cfg,
            model,
            &prep,
            prep.system_with(block.as_deref()),
        )
        .await?
        {
            Ok(v) => verdicts.push(v),
            Err(why) => return Ok(ProbeResult::Skipped(why)),
        }
    }
    let mut comparison = prep.comparison(
        Kind::Gate,
        // Unknown stays unknown: a reflection from before situations were
        // recorded has none, and an empty-keyed stand-in would be standing.
        r.situation.clone(),
        policies
            .into_iter()
            .zip(&verdicts)
            .map(|((role, policy), v)| Arm::new(role, policy, Outcome::from(v)))
            .collect(),
        model,
    )?;
    comparison.pointers.reflection_id = Some(r.id.clone());
    let treatment = verdicts.pop().expect("two arms drove");
    let baseline = verdicts.pop().expect("two arms drove");
    Ok(ProbeResult::Verdicts(
        baseline,
        treatment,
        Box::new((comparison, prep.provenance())),
    ))
}

/// Fold a pair of arm verdicts into the label the reports print, updating the
/// caller's counters. Returns `None` for inconclusive probes, which carry
/// their own explanation.
pub fn compare(
    baseline: &ProbeVerdict,
    treatment: &ProbeVerdict,
    improved: &mut u32,
    regressed: &mut u32,
    unchanged: &mut u32,
    inconclusive: &mut u32,
) -> Option<&'static str> {
    match (baseline, treatment) {
        (ProbeVerdict::Inconclusive(_), _) | (_, ProbeVerdict::Inconclusive(_)) => {
            *inconclusive += 1;
            None
        }
        (ProbeVerdict::Fail, ProbeVerdict::Pass) => {
            *improved += 1;
            Some("IMPROVED")
        }
        (ProbeVerdict::Pass, ProbeVerdict::Fail) => {
            *regressed += 1;
            Some("REGRESSED")
        }
        (ProbeVerdict::Pass, _) => {
            *unchanged += 1;
            Some("unchanged (both pass)")
        }
        (ProbeVerdict::Fail, _) => {
            *unchanged += 1;
            Some("unchanged (both fail)")
        }
    }
}

#[cfg(test)]
mod repeat_provider_tests {
    use super::*;

    /// The recorded word is replayed only to the model it was recorded on;
    /// a repeat on another model carries none, whatever today's entry says
    /// (review of #941).
    #[test]
    fn a_recorded_level_reaches_only_the_model_it_was_recorded_on() {
        let today = ProviderConfig {
            kind: "local".into(),
            base_url: Some("http://127.0.0.1:8080".into()),
            reasoning_effort: Some("xhigh".into()),
            ..Default::default()
        };
        let recorded = RunConfig {
            model: "inkling-2-mini".into(),
            reasoning_effort: Some("low".into()),
            seed: Some(7),
            ..RunConfig::default()
        };
        let same = repeat_provider(&today, &recorded, "inkling-2-mini");
        assert_eq!(same.reasoning_effort.as_deref(), Some("low"));
        assert_eq!(same.model.as_deref(), Some("inkling-2-mini"));
        assert_eq!(same.seed, Some(7));
        let other = repeat_provider(&today, &recorded, "qwen4-35b-a3b");
        assert_eq!(
            other.reasoning_effort, None,
            "not Inkling's word, nor today's"
        );
        assert_eq!(other.model, None, "nothing pinned");
        assert_eq!(other.seed, Some(7), "sampling terms still replay");
        // A recording with no word repeats with none, on its own model too.
        let plain = RunConfig {
            model: "qwen4-35b-a3b".into(),
            ..RunConfig::default()
        };
        let p = repeat_provider(&today, &plain, "qwen4-35b-a3b");
        assert_eq!(p.reasoning_effort, None);
        assert!(
            mecha_core::provider::build(&p).is_ok(),
            "builds with no model named"
        );
    }
}

/// A draft point's two sides as an arm is compared to them: what was
/// staged and what the owner released, each without its files. A pin is
/// something no arm's call can produce, so with one in the released side
/// an arm that repeats the owner's wording could never pass while one that
/// repeats the staged wording still failed (review of #1000).
fn draft_sides(item: &mecha_core::outbox::OutboxItem) -> (serde_json::Value, serde_json::Value) {
    (
        mecha_core::carried::without_files(&item.args_before),
        mecha_core::carried::without_files(&item.args),
    )
}

#[cfg(test)]
mod draft_side_tests {
    /// Reworded and given a file: the gold is the rewording alone.
    #[test]
    fn a_draft_points_sides_are_its_words() {
        use serde_json::json;
        let item: mecha_core::outbox::OutboxItem = serde_json::from_value(json!({
            "id": "d", "status": "sent", "tool": "mail_send", "summary": "s",
            "created_at": "2026-09-25T00:00:00Z",
            "args_before": {"to": "dirk@example.invalid", "body": "A"},
            "args": {"to": "dirk@example.invalid", "body": "B", "attachments": [{
                "name": "t.pdf", "path": "/home/dirk/t.pdf", "size": 4,
                "sha256": "ab".repeat(32),
            }]},
        }))
        .unwrap();
        let (staged, released) = super::draft_sides(&item);
        assert_eq!(staged, json!({"to": "dirk@example.invalid", "body": "A"}));
        assert_eq!(released, json!({"to": "dirk@example.invalid", "body": "B"}));
    }
}

#[cfg(test)]
mod horizon_tests {
    use super::within_horizon;

    /// The horizon caps the config's ceiling — the recording's, or a
    /// candidate's `max_turns` applied over it — and a config that kept no
    /// ceiling gets the horizon rather than zero turns (the one mapping no
    /// test exercised, found on review of #312).
    #[test]
    fn the_horizon_caps_the_ceiling_and_never_makes_it_zero() {
        assert_eq!(
            within_horizon(40, Some(4)),
            4,
            "a candidate's 40 cannot lengthen an arm"
        );
        assert_eq!(within_horizon(2, Some(4)), 2, "a lower ceiling still binds");
        assert_eq!(
            within_horizon(0, Some(4)),
            4,
            "no ceiling is the horizon, not zero"
        );
        assert_eq!(within_horizon(40, None), 40, "no horizon, the config's own");
        assert_eq!(
            within_horizon(0, None),
            0,
            "unchanged for every other caller"
        );
    }
}

#[cfg(test)]
pub(crate) mod mismatch_tests {
    use super::*;
    use mecha_core::{
        agent::Taint,
        harness::Lever,
        message::Message,
        planning::{Feedback, StepFeedback, Verification},
        session::{Record, SessionMeta},
    };
    pub(crate) fn fixture(
        clean: Option<bool>,
        artifact: bool,
        criterion: bool,
    ) -> (mecha_core::mismatch::Workspace, Reflexion) {
        fixture_folded(clean, artifact, criterion, false)
    }

    /// `folded`: record the task turn the way the current loop leaves it —
    /// the owner's prompt plus the calendar reference the loop folds in,
    /// arriving as the `Record::Rewrite` that `record_transition` wrote
    /// before 3a-3 when a run edited a message the session already recorded
    /// (it writes a `Record::Extend` now; sessions on disk keep the old
    /// shape, and must still read).
    fn fixture_folded(
        clean: Option<bool>,
        artifact: bool,
        criterion: bool,
        folded: bool,
    ) -> (mecha_core::mismatch::Workspace, Reflexion) {
        let root = mecha_core::mismatch::Workspace::new().unwrap();
        let mut case:mecha_core::mismatch::ArtifactCase=serde_json::from_value(serde_json::json!({"prompt":"write answer.json","goal":"task:x","files":{},"artifacts":{"answer.json":{"ok":true}}})).unwrap();
        if criterion {
            case.criteria.insert(
                "result".into(),
                mecha_core::mismatch::Criterion {
                    artifact: "answer.json".into(),
                    pointer: "/ok".into(),
                    context: None,
                },
            );
        }
        let criterion_step = case
            .criterion_feedback(root.path())
            .unwrap()
            .into_iter()
            .next();
        let tools = vec!["fs_write".into(), "todo".into()];
        let specs = mecha_core::mismatch::registry(&tools).unwrap().specs();
        let mut cfg = RunConfig {
            tools,
            tools_hash: Some(mecha_core::surface::fingerprint(&specs)),
            levers_off: Some(Lever::ALL.into_iter().collect()),
            ..Default::default()
        };
        if artifact {
            cfg.mismatch_case = Some(case);
        }
        let session = Session::create(
            root.path(),
            SessionMeta {
                id: Session::new_id(),
                created_at: chrono::Utc::now(),
                provider: "scripted".into(),
                model: "scripted".into(),
                workspace: root.path().into(),
                title: None,
                kind: None,
            },
        )
        .unwrap();
        session.append(&Record::Config(cfg)).unwrap();
        session
            .append(&Record::Message(Message::user("write answer.json")))
            .unwrap();
        if folded {
            let mut first = Message::user("write answer.json");
            first.content.push(mecha_core::message::Block::text(
                mecha_core::date_context::render(
                    chrono::Utc::now(),
                    Some(chrono_tz::America::New_York),
                ),
            ));
            session
                .append(&Record::Rewrite {
                    messages: vec![first],
                })
                .unwrap();
        }
        let step = criterion_step.unwrap_or(StepFeedback {
            criterion: None,
            completion_batch: None,
            call_id: Some("todo-1".into()),
            step: "produce the artifact".into(),
            goal: Some("task:x".parse().unwrap()),
            expected: None,
            expected_calls: Some(1),
            actual_calls: Some(8),
            verification: Verification::NotDeclared,
            check_tampered: false,
        });
        let mut feedback = Message::user("plan feedback");
        feedback.planning = Some(Feedback {
            steps: vec![step.clone()],
            ..Default::default()
        });
        session.append(&Record::Message(feedback)).unwrap();
        if let Some(clean) = clean {
            session
                .append(&Record::Taint(Taint {
                    untrusted: !clean,
                    private: true,
                }))
                .unwrap();
        }
        let r=serde_json::from_value(serde_json::json!({"id":"reflection","session_id":session.meta.id,"domain":"behavior","trigger":"mismatch","context":serde_json::to_string(&step).unwrap(),"intervention":"observed mismatch","reflexion_text":"verify output","created_at":"now","origin":"clean","evidence":"full"})).unwrap();
        (root, r)
    }
    #[test]
    fn trusted_mismatch_prepares_but_missing_or_untrusted_evidence_does_not() {
        let (root, mut r) = fixture(Some(true), true, false);
        assert!(
            prepare_probe_at(root.path(), &r.session_id, &r.trigger, &r.intervention)
                .unwrap()
                .is_err(),
            "old trace-only dispatch cannot grade this mismatch"
        );
        assert!(
            prepare_probe(root.path(), &r).unwrap().is_ok(),
            "new artifact dispatch accepts the same evidence"
        );
        let mut step: StepFeedback = serde_json::from_str(&r.context).unwrap();
        step.goal = Some("task:other".parse().unwrap());
        r.context = serde_json::to_string(&step).unwrap();
        assert!(prepare_probe(root.path(), &r).unwrap().is_err());
        for (clean, artifact) in [(None, true), (Some(false), true), (Some(true), false)] {
            let (root, r) = fixture(clean, artifact, false);
            assert!(prepare_probe(root.path(), &r).unwrap().is_err());
        }
    }

    #[test]
    fn dynamic_goal_context_is_not_dropped_by_legacy_probe_preparation() {
        use mecha_core::goal_context::{
            CharterSnapshot, DecisionBinding, GoalContextState, OwnerInput, OwnerSource,
        };
        let (root, reflection) = fixture(Some(true), true, false);
        // The ordinary fixture is eligible before a versioned boundary exists.
        assert!(prepare_probe(root.path(), &reflection).unwrap().is_ok());
        let path = Session::find(root.path(), &reflection.session_id).unwrap();
        let read = Session::read(&path).unwrap();
        let mut state = GoalContextState::default();
        state
            .transition(
                CharterSnapshot::disabled(),
                Some(OwnerInput::new(OwnerSource::CliChat, "write answer.json".into()).unwrap()),
            )
            .unwrap();
        let binding = DecisionBinding::new(
            1,
            state.current().unwrap().revision(),
            &read.convo.messages,
            None,
            true,
            0,
        )
        .unwrap();
        Session {
            meta: read.meta,
            path: path.clone(),
        }
        .append(&Record::GoalContextDecision {
            binding,
            versions: state.versions().to_vec(),
        })
        .unwrap();
        let refused = prepare_probe(root.path(), &reflection).unwrap();
        let Err(reason) = refused else {
            panic!("legacy mismatch probe discarded goal context")
        };
        assert!(reason.contains("versioned goal context"), "{reason}");

        let read = Session::read(&path).unwrap();
        let method = ProbeMethod::Followup {
            trajectory: Box::new(extract(&read.convo.messages)),
            branch: Branch {
                seed: read.convo.messages.clone(),
                call_base: 0,
            },
        };
        let Err(reason) = finish_prep(&read, method, 0) else {
            panic!("legacy intervention probe discarded goal context")
        };
        assert!(reason.contains("versioned goal context"), "{reason}");
    }
    /// The gate compared whole `Message`s, so a recording made by the
    /// current loop — whose task turn carries the folded calendar reference
    /// beside the prompt — failed it while reporting "recorded task differs
    /// from fixture" about a fixture that matched exactly. Artifact
    /// validation would have been permanently unavailable for everything
    /// recorded from here on, which is worse than degraded: it reads as the
    /// owner having written the case wrong.
    #[test]
    fn a_folded_calendar_reference_is_not_a_different_task() {
        let (root, r) = fixture_folded(Some(true), true, false, true);
        let prep = prepare_probe(root.path(), &r).unwrap();
        assert!(
            prep.is_ok(),
            "the folded task turn must still match its fixture: {:?}",
            prep.err()
        );
    }

    #[test]
    fn owner_criterion_failure_requires_its_recorded_clean_contract() {
        for clean in [Some(true), Some(false), None] {
            let (root, r) = fixture(clean, true, true);
            assert_eq!(
                prepare_probe(root.path(), &r).unwrap().is_ok(),
                clean == Some(true)
            );
        }
    }
}
