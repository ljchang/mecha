//! The closed sets an experiment arm is built from: the config keys it may
//! set, and the subsystems it may switch off.
//!
//! ## The closed set of keys
//!
//! [`OverrideKey`] is the set `mecha eval --ab-config` and an experiment
//! arm's `overrides` accept, defined once here so the two cannot drift
//! apart — an arm measured under one applier and described under another
//! would be evidence about a different change. An open set would let an
//! arm reach settings whose effect a comparison cannot measure, or worse,
//! security settings, which are never a measurement's to decide.
//! [`parse_change`] is the one door: a key outside the set is refused.
//!
//! ## The lever set
//!
//! [`Lever`] is the on/off half: the subsystems a run may be built without,
//! recorded on `RunConfig::levers_off`.

use crate::message::Effort;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

// ─── The closed set ─────────────────────────────────────────────────────────

/// The configuration knobs an arm may move. Closed on
/// purpose; see the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverrideKey {
    CompactAtTokens,
    MaxTurns,
    MaxOutputTokens,
    Effort,
}

impl OverrideKey {
    pub const ALL: [OverrideKey; 4] = [
        OverrideKey::CompactAtTokens,
        OverrideKey::MaxTurns,
        OverrideKey::MaxOutputTokens,
        OverrideKey::Effort,
    ];

    pub fn parse(key: &str) -> Option<OverrideKey> {
        match key {
            "compact_at_tokens" => Some(OverrideKey::CompactAtTokens),
            "max_turns" => Some(OverrideKey::MaxTurns),
            "max_output_tokens" => Some(OverrideKey::MaxOutputTokens),
            "effort" => Some(OverrideKey::Effort),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            OverrideKey::CompactAtTokens => "compact_at_tokens",
            OverrideKey::MaxTurns => "max_turns",
            OverrideKey::MaxOutputTokens => "max_output_tokens",
            OverrideKey::Effort => "effort",
        }
    }

    /// The keys, for an error message that names the whole set.
    pub fn names() -> String {
        Self::ALL
            .iter()
            .map(|k| k.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// The subsystems an arm may switch **off** — the on/off half of the closed
/// set, beside [`OverrideKey`]'s value-carrying half.
///
/// An ablation here is a subsystem that is *structurally absent* from a run:
/// chosen by a switch, recorded on `RunConfig::levers_off`, never a sentence
/// in a prompt (`docs/EXPERIMENT-DESIGN.md` Part II (PR #156 until it lands), *The switch set* and its
/// decision that one closed set of levers sits beside the knobs). **The record is the
/// switch, not the effect**, for every variant alike: `levers_off` says
/// which switches the run was built with thrown, and the realised surface —
/// whether a charter block or a rules block actually reached the prompt,
/// whether `compact` or an MCP tool was actually registered — is on the same
/// `RunConfig` in `system_prompt` and `tools`. An experiment pairs arms on
/// the switch set and checks the realised surface from those two fields; a
/// field that mixed the two meanings (found on review, when one variant
/// briefly recorded its effect) could not be read either way. The set is
/// closed for
/// the same reason `OverrideKey` is — an arm that can vary something the
/// record does not name is a confound that nothing can read back — and it
/// is defined once, here, so `mecha eval`'s bare arm and an experiment's
/// cannot disagree about what "bare" means: eval forces every lever off
/// except the two it allows as opt-ins, through [`Lever::bare`] — plus the
/// one lever `bare` never throws on its own, see there.
///
/// **A variant here is a switch that exists**, not a wish. A lever with no
/// off position would make the record say "absent" of something that ran,
/// which is the one lie a confound record must not tell. Of the
/// dispositions *The switch set* lists, the appraiser's pass was never here
/// — it ran only under `mecha sessions appraise --appraise`, never inside a
/// run — and it no longer runs at all (retired in row 2a-3), so there is
/// nothing for a per-run lever to remove;
/// and `sensors_in_brief` is a *stage* lever
/// (an input to the diagnostician's brief), recorded on a trial's manifest rather than on a run,
/// and waits for that store.
///
/// Serialised by name — the same names [`Lever::as_str`] answers — because
/// the record is an append-only wire format: a reader that meets a name it
/// does not know reads the *whole* recorded set as unknown rather than a
/// shorter one, since a lever silently dropped from `levers_off` reads as
/// "on". That is `session::lenient_levers`' job, tested beside `RunConfig`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lever {
    /// `--no-mcp`: configured MCP servers are not connected. (Whether any
    /// *were* configured is `tools`' to say.)
    Mcp,
    /// `--no-learned-rules`: the learned-rules block is not built into the
    /// prefix. (An empty store leaves this lever on; `system_prompt` shows
    /// the block either way.)
    LearnedRules,
    /// `--no-hooks`: configured `[[hook]]` commands do not run.
    Hooks,
    /// `--no-outbox`: `[outbox] tools` execute unstaged.
    Outbox,
    /// `--no-fallback`: a provider failure is not retried against a fallback.
    /// A provider whose `fallbacks` list is empty has none to retry against
    /// either, and that is not recorded here — a list's emptiness is not a
    /// switch; the same holds for empty `[[hook]]` and `[outbox] tools`
    /// lists. Known blind spots of this field, named so a reader pairing
    /// arms does not assume the record covers them.
    Fallback,
    /// `--no-messages`, or `[messages] enabled = false`: no mailbox is
    /// attached. The config half is folded in because it is a config
    /// *switch*, the same shape as the three `[agent]` ones — not because
    /// the surface cannot show it: `message_send` is registered in the same
    /// block as the route, so `tools` does say (found on review, both ways).
    Messages,
    /// `--no-skills`: the level-1 skill block is not built.
    Skills,
    /// `--no-charter`: the charter block is not built.
    Charter,
    /// `--no-compact-tool`: the `compact` tool is not registered by request.
    /// It may also be absent because it could not exist (no provider
    /// `context_window`, or a `[tools]` list that excludes it); that is
    /// `tools`' to say, and this lever stays on.
    CompactTool,
    /// `--no-step-escalation`, or `[agent] step_escalation = false`.
    StepEscalation,
    /// Declared plan checks, controlled by `step_checks` / `--no-step-checks`.
    StepChecks,
    GoalGuidance,
    /// `no_rules`, which only `mecha eval` sets: the approval rules file is
    /// not loaded.
    ApprovalRules,
    /// `--no-boredom`, or `[agent] boredom = false`.
    Boredom,
    /// `--no-compact-validate`, or `[agent] compact_validate = false`.
    CompactValidate,
    /// `--no-predictive-compaction`, or `[agent] predictive_compaction =
    /// false`: the compaction *trigger* fires on the reported size only,
    /// never on the forecast of the next request. The threshold stays, and
    /// so do the predictor's other two uses — the per-turn tool-output
    /// budget and the headroom forecast the model is shown. "No compaction
    /// on the forecast", not "no forecast".
    PredictiveCompaction,
    /// `--no-carried-state`, or `[agent] carried_state = false`: a tool's
    /// state (the plan) does not ride across a compaction.
    CarriedState,
    /// `[agent] situation_brief` unset or `false`, or `--no-situation-brief`:
    /// the situation brief a front-end assembled is recorded and **not
    /// delivered** — no block of it is folded into the run's user turn
    /// (`APPRAISAL-WIRING-DESIGN.md` B1, built as 3a). Ships off: 3a is the
    /// lever stage of the design's "shadow, then measure, then arm" (its §1,
    /// decision 7) — 1h was the shadow — so the with and without arms are
    /// what `mecha exp` compares before anything turns it on by default.
    /// Recording is not levered.
    SituationBrief,
    /// Removed on 2026-12-14: `goal_context` served past appraisals behind
    /// this lever (`[agent] past_appraisals`, off by default), and agent
    /// memory and in-run appraisal replaced it. The name stays because it
    /// is in nearly every recorded `levers_off` list — `lenient_levers`
    /// reads a list holding an unknown name as no list at all — and in
    /// every condition hash. Nothing reads it to build a run; every run
    /// records it off ([`Lever::removed`]), as a default run always did.
    PastAppraisals,
    /// Removed on 2026-12-14 with [`Lever::PastAppraisals`], and kept for
    /// the same reason: `goal_context` served planning success examples
    /// behind it (`[agent] success_examples`, off by default). Always
    /// recorded off.
    SuccessExamples,
    /// `[agent] in_run_appraisal` unset or `false`, or
    /// `--no-in-run-appraisal`, or a build without memory: no appraiser is
    /// made for the run (`SITUATED-APPRAISAL-DESIGN.md` §6 step 1, ruling
    /// 3). Ships off: an appraisal is a second request on the model the
    /// run is using, so what it costs the run's own latency is measured
    /// before it is on anywhere but the owner's machine. On is necessary
    /// and not sufficient: the run's starter still has to find a second
    /// slot (`appraisal_run::arming`), and says so by name when it cannot.
    /// Nothing reaches the prefix or the run either way.
    InRunAppraisal,
    /// Off by default. A control call borrows the run's slot to measure a
    /// decision. The acting model never receives the decision.
    /// `RunConfig::levers_off` omits it to preserve the old bytes when off.
    /// `RunConfig::control_call` records it only when on.
    ControlCall,
    /// `--no-system-read`, or `[features] system` not on: the `system_read`
    /// tool is not registered (`SYSTEM-STATE-DESIGN.md` §5, R3). A lever so
    /// `mecha eval` forces it off: its readings are this machine's, and a
    /// scorecard must not vary with the box that produced it.
    SystemRead,
    /// `--no-browse`, or `[features] browser` not on: `browse` is not
    /// registered (`BROWSER-DESIGN.md` §4). A lever so `mecha eval` forces it
    /// off: what it reads is the live web, today, and a scorecard must not
    /// vary with the day it was run. A Mac whose browser image is not built
    /// starts without `browse` (BRM4) and leaves this lever on, as
    /// `CompactTool` does: the absence is the run's `tools`' to say.
    Browse,
    /// `--no-grants`: the `[[grant]]` lines are not applied and
    /// `request_access` is not registered — the run is jailed to its
    /// workspace alone ([`crate::grant`]). A lever so `mecha eval` forces it
    /// off: which directories this owner opened is this machine's fact, and
    /// a scorecard must not read files the fixture never held. An empty
    /// `[[grant]]` list leaves it on — a list's emptiness is not a switch.
    Grants,
    /// `--no-code-library`, or no `code` tool, or a build without memory:
    /// `code` is not offered the library's functions
    /// (`tool::library`). A lever so `mecha eval` forces it off: which
    /// functions this machine's sessions have left is not the model's, and
    /// a scorecard must not grade programs that call them unless it says
    /// so. A store with no library leaves it on — a store's emptiness is
    /// not a switch.
    CodeLibrary,
    /// `--no-code-tool`, or `[features] code` not on: the `code` tool is not
    /// registered (`CODE-MODE-DESIGN.md` §7). A lever so `mecha eval` forces
    /// it off: a scorecard must not grade a model with programs on unless
    /// it says so, and whether this machine has the worker installed is not
    /// the model's. `Lever::CompactTool` is the precedent for a tool
    /// registered by request. A `[tools]` list that withholds `code` leaves
    /// it on; that is `tools`' to say.
    CodeTool,
}

impl Lever {
    /// Every lever, in a stable order — the order `levers_off` is recorded
    /// in, so two records with the same set compare byte-for-byte.
    /// **Membership here is not compiler-enforced**: `as_str`'s exhaustive
    /// match forces a fourteenth variant to be *named*, and nothing forces
    /// it into this array, whose length is typed by hand — and a lever
    /// missing from `ALL` can never be recorded, is dropped by
    /// `RunConfig::of`, and silently leaves `mecha eval`'s bare arm (found
    /// on review). The test `all_names_every_variant_serde_knows` closes
    /// it from the derive: serde's unknown-variant error lists every
    /// variant, and the test asserts this array covers that list.
    pub const ALL: [Lever; 27] = [
        Lever::Mcp,
        Lever::LearnedRules,
        Lever::Hooks,
        Lever::Outbox,
        Lever::Fallback,
        Lever::Messages,
        Lever::Skills,
        Lever::Charter,
        Lever::CompactTool,
        Lever::StepEscalation,
        Lever::StepChecks,
        Lever::GoalGuidance,
        Lever::ApprovalRules,
        Lever::Boredom,
        Lever::CompactValidate,
        Lever::PredictiveCompaction,
        Lever::CarriedState,
        Lever::SituationBrief,
        Lever::PastAppraisals,
        Lever::SuccessExamples,
        Lever::SystemRead,
        Lever::Browse,
        Lever::Grants,
        Lever::CodeTool,
        Lever::CodeLibrary,
        Lever::InRunAppraisal,
        Lever::ControlCall,
    ];

    /// A lever whose mechanism was removed and whose name is kept for the
    /// records that hold it. Always off: every `levers_off` lists it, and
    /// an experiment arm that asks for it on is refused, since the
    /// treatment would do nothing.
    pub fn removed(self) -> bool {
        matches!(self, Lever::PastAppraisals | Lever::SuccessExamples)
    }

    pub fn parse(name: &str) -> Option<Lever> {
        Self::ALL.into_iter().find(|l| l.as_str() == name)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Lever::Mcp => "mcp",
            Lever::LearnedRules => "learned_rules",
            Lever::Hooks => "hooks",
            Lever::Outbox => "outbox",
            Lever::Fallback => "fallback",
            Lever::Messages => "messages",
            Lever::Skills => "skills",
            Lever::Charter => "charter",
            Lever::CompactTool => "compact_tool",
            Lever::StepEscalation => "step_escalation",
            Lever::StepChecks => "step_checks",
            Lever::GoalGuidance => "goal_guidance",
            Lever::ApprovalRules => "approval_rules",
            Lever::Boredom => "boredom",
            Lever::CompactValidate => "compact_validate",
            Lever::PredictiveCompaction => "predictive_compaction",
            Lever::CarriedState => "carried_state",
            Lever::SituationBrief => "situation_brief",
            Lever::PastAppraisals => "past_appraisals",
            Lever::SuccessExamples => "success_examples",
            Lever::SystemRead => "system_read",
            Lever::Browse => "browse",
            Lever::Grants => "grants",
            Lever::CodeTool => "code_tool",
            Lever::CodeLibrary => "code_library",
            Lever::InRunAppraisal => "in_run_appraisal",
            Lever::ControlCall => "control_call",
        }
    }

    /// The levers, for an error message that names the whole set.
    pub fn names() -> String {
        Self::ALL
            .iter()
            .map(|l| l.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The bare arm: every lever off except `allow`, in [`Lever::ALL`]'s
    /// order — **except [`Lever::ApprovalRules`], which no preset throws.**
    /// A `forbid` is the operator's standing word, and a preset that lifted
    /// it for one run is the silently-degrading-guard shape; the lever is in
    /// the set so the record can *name* the one caller that does lift it
    /// (`mecha eval`, whose fixture workspaces justify it), and that caller
    /// throws it explicitly and on its own line. A future `exp` arm over a
    /// real workspace gets "bare" and keeps the rules (found on review).
    /// Otherwise this is what `mecha eval` runs (`--mcp` and `--ab-rules` are
    /// its two opt-ins) and what an experiment's `bare` preset means, from
    /// one definition — a second spelling is how the measurement arm and
    /// the acceptance arm silently stop being comparable.
    pub fn bare(allow: &[Lever]) -> Vec<Lever> {
        Self::ALL
            .into_iter()
            .filter(|l| !allow.contains(l) && *l != Lever::ApprovalRules)
            .collect()
    }
}

/// A `KEY=VALUE` change, parsed and value-validated. The value is kept as the
/// canonical string it parsed from.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigChange {
    pub key: OverrideKey,
    pub value: String,
}

/// The key half of a `KEY=VALUE`, if it names something this loop can override.
///
/// Separate from [`parse_change`] because the two questions have different
/// answers and only one of them is about the proposer. `max_turns=0` names a
/// real knob with a value that was refused; `context.auto_compact=true` names
/// nothing at all. The first is a config change a human can correct, the
/// second is a request that someone add a setting — and until this existed
/// both were stored `class: Config, status: staged`, which reads to a reviewer
/// as a config change waiting to be applied when it is a feature request for a
/// knob that has never existed.
pub fn names_override_key(spec: &str) -> Option<OverrideKey> {
    OverrideKey::parse(spec.split_once('=')?.0.trim())
}

/// Parse a proposal's `KEY=VALUE` into the closed set, validating the value.
///
/// Refusal is the common case and the safe one: a proposal whose change does
/// not parse here is not a config change this loop can measure or apply, so
/// it goes to a human instead.
pub fn parse_change(spec: &str) -> Result<ConfigChange> {
    let (key, value) = spec
        .split_once('=')
        .with_context(|| format!("expected KEY=VALUE, got `{spec}`"))?;
    let key = key.trim();
    let value = value.trim();
    let key = OverrideKey::parse(key).with_context(|| {
        format!(
            "`{key}` is not in the closed override set ({})",
            OverrideKey::names()
        )
    })?;
    let canonical = match key {
        OverrideKey::CompactAtTokens => {
            let n: u64 = value
                .parse()
                .with_context(|| format!("compact_at_tokens takes a number, got `{value}`"))?;
            anyhow::ensure!(
                n >= 1000,
                "compact_at_tokens below 1000 would compact on nearly every turn"
            );
            n.to_string()
        }
        OverrideKey::MaxTurns => {
            let n: u32 = value
                .parse()
                .with_context(|| format!("max_turns takes a number, got `{value}`"))?;
            anyhow::ensure!(n >= 1, "max_turns must be at least 1");
            n.to_string()
        }
        OverrideKey::MaxOutputTokens => {
            let n: u64 = value
                .parse()
                .with_context(|| format!("max_output_tokens takes a number, got `{value}`"))?;
            anyhow::ensure!(n >= 1, "max_output_tokens must be at least 1");
            n.to_string()
        }
        OverrideKey::Effort => value
            .parse::<Effort>()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .as_str()
            .to_string(),
    };
    Ok(ConfigChange {
        key,
        value: canonical,
    })
}

impl ConfigChange {
    /// A syntactically valid knob can still be ineffective on an adapter.
    /// This check must precede measurement, not merely prompt the proposer.
    pub fn ensure_supported(&self, provider: &dyn crate::provider::Provider) -> Result<()> {
        anyhow::ensure!(
            self.key != OverrideKey::Effort || provider.supports_effort(),
            "effort is not supported by this provider adapter; changing it would measure identical requests"
        );
        Ok(())
    }

    /// Apply onto an [`crate::config::AgentConfig`]. The value was validated
    /// at parse time; a value that no longer parses (a hand-edited file) is
    /// an error the caller reports, never a silent skip-and-apply-half.
    pub fn apply_to_agent(&self, agent: &mut crate::config::AgentConfig) -> Result<()> {
        match self.key {
            OverrideKey::CompactAtTokens => agent.compact_at_tokens = Some(self.value.parse()?),
            OverrideKey::MaxTurns => agent.max_turns = self.value.parse()?,
            OverrideKey::MaxOutputTokens => agent.max_output_tokens = Some(self.value.parse()?),
            OverrideKey::Effort => {
                agent.effort = Some(self.value.parse().map_err(|e| anyhow::anyhow!("{e}"))?)
            }
        }
        Ok(())
    }

    pub fn spec(&self) -> String {
        format!("{}={}", self.key.as_str(), self.value)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ignored_effort_is_not_a_measurable_intervention() {
        let provider = crate::provider::openai::OpenAiCompatible::from_config(
            &crate::config::ProviderConfig::default(),
        )
        .unwrap();
        assert!(parse_change("effort=low")
            .unwrap()
            .ensure_supported(&provider)
            .is_err());
        assert!(parse_change("max_turns=10")
            .unwrap()
            .ensure_supported(&provider)
            .is_ok());
    }

    use super::*;

    /// The serialised name and the parsed name are the same string for every
    /// lever — the record is written through serde and read back through
    /// `parse` by the lenient loader, and a lever spelt two ways would be
    /// recorded off and read as on.
    #[test]
    fn every_lever_round_trips_by_the_same_name() {
        for lever in Lever::ALL {
            let wire = serde_json::to_string(&lever).unwrap();
            assert_eq!(wire, format!("\"{}\"", lever.as_str()), "{lever:?}");
            assert_eq!(Lever::parse(lever.as_str()), Some(lever));
            assert_eq!(serde_json::from_str::<Lever>(&wire).unwrap(), lever);
        }
        assert_eq!(
            Lever::parse("appraisal"),
            None,
            "the readout is not a lever (Part II, *The switch set*)"
        );
        assert_eq!(Lever::parse("MCP"), None, "names are exact");
    }

    /// `ALL` must list every variant, and the compiler does not check that:
    /// the exhaustive matches force a new variant to be *named*, not
    /// *listed*, and a lever absent from `ALL` can never be recorded or
    /// forced. Serde's unknown-variant error names every variant the
    /// derive knows, so the derive maintains the reference list for free.
    #[test]
    fn all_names_every_variant_serde_knows() {
        let err = serde_json::from_str::<Lever>("\"no_such_lever\"")
            .unwrap_err()
            .to_string();
        // `unknown variant `no_such_lever`, expected one of `mcp`, `learned_rules`, …`
        let listed: std::collections::BTreeSet<&str> = err
            .split("expected one of ")
            .nth(1)
            .expect("serde names the variants")
            // `… `compact_validate` at line 1 column 15`: the position is
            // serde_json's, not a variant.
            .split(" at line")
            .next()
            .unwrap()
            .split(',')
            .map(|s| s.trim().trim_matches(|c| c == '`' || c == ' ' || c == '.'))
            .filter(|s| !s.is_empty())
            .collect();
        let all: std::collections::BTreeSet<&str> = Lever::ALL.iter().map(|l| l.as_str()).collect();
        assert_eq!(
            listed, all,
            "a variant serde knows is missing from ALL, or ALL names a ghost"
        );
    }

    /// `ALL` is the closed set: exhaustive over the enum, no duplicates, and
    /// the set the bare arm is built from — minus the one lever no preset
    /// may throw, so "bare" cannot quietly become "unguarded".
    #[test]
    fn the_lever_set_is_closed_and_the_bare_arm_keeps_the_operators_rules() {
        // Exhaustive: a new variant fails to compile here until it is listed.
        for lever in Lever::ALL {
            match lever {
                Lever::Mcp
                | Lever::LearnedRules
                | Lever::Hooks
                | Lever::Outbox
                | Lever::Fallback
                | Lever::Messages
                | Lever::Skills
                | Lever::Charter
                | Lever::CompactTool
                | Lever::StepChecks
                | Lever::GoalGuidance
                | Lever::StepEscalation
                | Lever::ApprovalRules
                | Lever::Boredom
                | Lever::CompactValidate
                | Lever::PredictiveCompaction
                | Lever::CarriedState
                | Lever::SituationBrief
                | Lever::PastAppraisals
                | Lever::SuccessExamples
                | Lever::SystemRead
                | Lever::Browse
                | Lever::Grants
                | Lever::CodeTool
                | Lever::CodeLibrary
                | Lever::InRunAppraisal
                | Lever::ControlCall => {}
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        assert!(Lever::ALL.iter().all(|l| seen.insert(*l)), "no duplicates");
        let bare = Lever::bare(&[]);
        assert!(
            !bare.contains(&Lever::ApprovalRules),
            "a forbid is never lifted by preset"
        );
        assert_eq!(
            bare.len(),
            Lever::ALL.len() - 1,
            "and everything else is off"
        );
        assert!(
            Lever::ALL.contains(&Lever::ApprovalRules),
            "but the record can still name it"
        );
        let with_opt_ins = Lever::bare(&[Lever::Mcp, Lever::LearnedRules]);
        assert_eq!(with_opt_ins.len(), Lever::ALL.len() - 3);
        assert!(!with_opt_ins.contains(&Lever::Mcp));
        assert!(!with_opt_ins.contains(&Lever::LearnedRules));
        assert!(
            with_opt_ins.contains(&Lever::Boredom),
            "an opt-in opts into nothing else"
        );
        // The two halves of the closed set do not overlap by name.
        for lever in Lever::ALL {
            assert!(
                OverrideKey::parse(lever.as_str()).is_none(),
                "{lever:?} is a knob too"
            );
        }
    }

    #[test]
    fn the_closed_set_refuses_everything_outside_it() {
        // The keys eval's --ab-config accepts, and nothing else.
        assert!(parse_change("compact_at_tokens=24000").is_ok());
        assert!(parse_change("max_turns=30").is_ok());
        assert!(parse_change("max_output_tokens=8000").is_ok());
        assert!(parse_change("effort=low").is_ok());

        // The settings a proposer must never reach.
        for hostile in [
            "sandbox=none",
            "trifecta=allow",
            "outbox.tools=",
            "context_window=999999",
            "temperature=2.0",
        ] {
            assert!(parse_change(hostile).is_err(), "{hostile} must be refused");
        }
        // And a shape that is not KEY=VALUE at all.
        assert!(parse_change("just prose").is_err());
    }

    #[test]
    fn values_are_validated_not_just_typed() {
        assert!(parse_change("compact_at_tokens=1").is_err());
        assert!(parse_change("max_turns=0").is_err());
        assert!(parse_change("max_turns=notanumber").is_err());
        assert!(parse_change("effort=extreme").is_err());
        // Whitespace tolerated, value canonicalised.
        let c = parse_change(" effort = LOW ").unwrap();
        assert_eq!(c.value, "low");
    }
}
