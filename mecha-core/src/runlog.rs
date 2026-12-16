//! The run-quality corpus: every recorded outcome, across every session.
//!
//! [`crate::session::RunStats`] is written one row per finished run. This is
//! the reader that puts them side by side, which is the whole point of having
//! recorded them: one run's counters say almost nothing, and a thousand runs'
//! counters say what normal looks like and when it stopped.
//!
//! ## Why this reads the transcripts instead of keeping a ledger
//!
//! A second file would be faster and would be a second source of truth. The
//! transcript already holds the rows, written by the process that produced
//! them; a ledger beside it can disagree with it, and then someone has to
//! decide which is right. Same reasoning as the TUI reading a trigger's last
//! answer back from the session record rather than caching it.
//!
//! The cost is that a scan reads files, so every scan is **bounded** —
//! newest-first, with a session cap and an optional cutoff. A corpus reader
//! that must read everything before it answers is one nobody runs
//! interactively, and doctor runs in one pass with no network and no model.
//!
//! ## What it deliberately does not do
//!
//! No judgement. Nothing here decides that a rate is bad, because "bad"
//! depends on what a run was for, and the thresholds belong with the reader
//! that acts on them. This module counts.

use crate::agent::StopCause;
use crate::session::{Record, RunStats, Session, SessionKind, SessionMeta};
use anyhow::Result;
use chrono::{DateTime, Utc};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One finished run, with enough of its session to be identifiable.
#[derive(Debug, Clone)]
pub struct RunRow {
    pub session_id: String,
    /// When the *session* started. A resumed session's later runs share it.
    /// The run's own time is `stats.ended_at`, recorded on rows written since
    /// it existed and `None` before; an older row is never given one from
    /// file mtime, which would be a guess dressed as a measurement.
    pub started_at: DateTime<Utc>,
    pub provider: String,
    pub model: String,
    pub title: Option<String>,
    /// The surface the session was opened through, as its header recorded
    /// it — `None` on a session from before the field, or a kind this build
    /// cannot read. The one authority on surface: a title is prose (`mecha
    /// run` titles its session with the prompt's first words).
    pub kind: Option<SessionKind>,
    /// Where the session was rooted.
    ///
    /// **Recorded in every transcript header since the store existed, and read
    /// into the corpus only on 2026-08-31.** It is what separates populations
    /// this loop had been pooling: a morning-briefing run out of
    /// `~/.mecha/work/morning`, a front-door run, a smoke test in `/tmp` and a
    /// feature test in the source checkout have different normal behaviour,
    /// and a harness change measured across the mixture is measured against
    /// an average of four different jobs. On the day it was added the store
    /// held 389 runs across eight workspaces, only 12% of them in the mecha
    /// checkout.
    ///
    /// Retroactive on purpose, and it is why no new marker was invented: the
    /// field was already on disk in all 490 sessions, so the separation cost
    /// nothing and covers all of history rather than starting from now.
    pub workspace: PathBuf,
    /// Which run within the session, 1-based. A resumed session has several.
    pub run: u32,
    pub stats: RunStats,
}

/// Every run the scan looked at, newest session first.
#[derive(Debug, Clone, Default)]
pub struct Corpus {
    pub rows: Vec<RunRow>,
    /// Sessions read, including those that contributed no rows — the
    /// denominator for "how much of the store did this answer come from".
    pub sessions_read: usize,
    /// Transcripts the scan could not read at all — a headerless file the
    /// listing skipped, or one whose body failed to parse. Never folded into
    /// `sessions_read`: an unreadable store is a finding, not an empty
    /// queue, and a store rotting one file at a time was invisible from
    /// every reader before this was counted.
    pub unreadable: usize,
    /// Sessions the default admission hid for being `SessionKind::Test`.
    /// The same rule as `unreadable`, one filter over: a reader that cannot
    /// see something must count it, or a store of only smoke tests reads
    /// "nothing is there" from every readout — the dash-versus-zero
    /// inversion arriving through the filter added to prevent a different
    /// one (found on review). Zero when `include_tests` is set or a `kind`
    /// was asked for by name.
    pub hidden_tests: usize,
    /// Experiment sessions the scan hid — the twin of `hidden_tests`, for
    /// the same reason: an experiment session that leaked into the real
    /// store must be counted where it was excluded, or "nothing went
    /// wrong" reads identically to "nothing happened".
    pub hidden_experiments: usize,
    /// Driven sessions the scan hid (`DRIVER-DESIGN.md` D1): another
    /// agent's runs on real work, in the owner's own store. Counted for the
    /// same reason as the other two, and more sharply: these sit beside the
    /// owner's sessions, so a readout that hid them without saying so would
    /// read a busy week of driving as a quiet one.
    pub hidden_driven: usize,
}

/// How to bound a scan. Both limits are honest about cost rather than about
/// relevance: the caller decides how much reading it can afford.
#[derive(Debug, Clone)]
pub struct Scan {
    /// Stop after this many sessions, newest first.
    pub max_sessions: Option<usize>,
    /// Skip sessions started before this.
    pub since: Option<DateTime<Utc>>,
    /// Keep only sessions rooted at this path or beneath it.
    ///
    /// A prefix rather than an equality test, because a source checkout has
    /// worktrees under it and they are the same population.
    pub workspace: Option<PathBuf>,
    /// Keep only sessions opened through this surface. A row from before
    /// the field existed has no kind and matches no filter — asking for one
    /// surface must not hand back rows that could be any surface.
    pub kind: Option<SessionKind>,
    /// Read `SessionKind::Test` rows too. Off by default on every corpus
    /// reader, because a smoke test that lands in the health readout is the
    /// contamination `docs/APPRAISAL-RESEARCH.md` §1 measured at a third of
    /// the store. Asking for `kind: Some(Test)` implies it.
    pub include_tests: bool,
    /// Read `SessionKind::Experiment` sessions too. Off by default *unless
    /// this process's home is an experiment home* (`experiment::HOME_MARKER`,
    /// D13): an experiment session that leaked into the real store is
    /// contamination there and stays hidden, and in the home it belongs to
    /// every reader — `reflect`, `learn`, the corpus — admits it without
    /// remembering a flag, which is how counters go unread.
    pub include_experiments: bool,
    /// Read `SessionKind::Driven` sessions too. Off by default everywhere,
    /// with no home that turns it on: a driven run is not the owner's usage,
    /// and fitness is the owner's usage (`SELF-IMPROVEMENT-RESEARCH.md`
    /// §14.7). Asking for `kind: Some(Driven)` implies it.
    pub include_driven: bool,
}

impl Default for Scan {
    fn default() -> Self {
        Self::for_experiment_home(crate::experiment::in_experiment_home())
    }
}

impl Scan {
    /// The same admission for a reader given its stores explicitly.
    pub(crate) fn for_experiment_home(include_experiments: bool) -> Self {
        Scan {
            max_sessions: None,
            since: None,
            workspace: None,
            kind: None,
            include_tests: false,
            include_experiments,
            include_driven: false,
        }
    }

    /// Would the default admission hide this session only for being a
    /// smoke test? Counted by every reader rather than silently skipped —
    /// see [`Corpus::hidden_tests`]. **Ask after [`admits`](Self::admits)
    /// has refused**, never before: a test row outside the date window or
    /// the workspace was not hidden *for being a test*, and counting it
    /// made `health --days 1` report every test row in the store beside a
    /// one-day population none of them was in (found on review).
    pub fn hides_test(&self, meta: &SessionMeta) -> bool {
        // Exact, not merely implied by `!admits`: the row must pass every
        // other filter and fail only the kind rule. The reviewer's own
        // suggested ordering (`admits` first, then this) still counted a
        // test row the window had excluded, because this used to look at
        // the kind alone.
        self.in_window(meta)
            && self.kind.is_none()
            && !self.include_tests
            && meta.kind == Some(SessionKind::Test)
    }

    /// [`Self::hides_test`]'s twin for `SessionKind::Experiment`, built the
    /// same way: exact about the window and the kind, never keyed on the
    /// kind alone.
    pub fn hides_experiment(&self, meta: &SessionMeta) -> bool {
        self.in_window(meta)
            && self.kind.is_none()
            && !self.include_experiments
            && meta.kind == Some(SessionKind::Experiment)
    }

    /// [`Self::hides_test`]'s twin for `SessionKind::Driven`.
    pub fn hides_driven(&self, meta: &SessionMeta) -> bool {
        self.in_window(meta)
            && self.kind.is_none()
            && !self.include_driven
            && meta.kind == Some(SessionKind::Driven)
    }

    /// The date and workspace filters, without the kind rule.
    fn in_window(&self, meta: &SessionMeta) -> bool {
        if self.since.is_some_and(|t| meta.created_at < t) {
            return false;
        }
        !self
            .workspace
            .as_ref()
            .is_some_and(|w| !meta.workspace.starts_with(w))
    }

    /// Does this session's header pass the scan's filters? Shared with the
    /// per-session walk in `sessions appraise`, which reads sessions rather
    /// than runs and so cannot use [`Corpus::scan`] but must agree with it
    /// about which sessions are in the population.
    pub fn admits(&self, meta: &SessionMeta) -> bool {
        if !self.in_window(meta) {
            return false;
        }
        if let Some(k) = self.kind {
            return meta.kind == Some(k);
        }
        if meta.kind == Some(SessionKind::Test) && !self.include_tests {
            return false;
        }
        if meta.kind == Some(SessionKind::Experiment) && !self.include_experiments {
            return false;
        }
        if meta.kind == Some(SessionKind::Driven) && !self.include_driven {
            return false;
        }
        true
    }
}

impl Corpus {
    /// Read outcomes out of the session store.
    ///
    /// Best-effort per session, like every other reader over this store: an
    /// unreadable or torn transcript contributes nothing and does not stop
    /// the ones after it.
    pub fn scan(dir: &Path, scan: &Scan) -> Result<Corpus> {
        let mut out = Corpus::default();
        let (listed, skipped) = Session::list_counting(dir)?;
        out.unreadable = skipped;
        for (meta, path) in listed {
            // The cap first: a test row past it was not hidden *for being a
            // test* any more than one outside the window was, and counting
            // it put a store-sized caveat beside a capped population (found
            // on review, the same inversion on the other bound).
            if scan.max_sessions.is_some_and(|n| out.sessions_read >= n) {
                break;
            }
            if !scan.admits(&meta) {
                // Attributed only once the other filters have had their
                // say: `hides_test` is exact about the window and the kind.
                if scan.hides_test(&meta) {
                    out.hidden_tests += 1;
                }
                if scan.hides_experiment(&meta) {
                    out.hidden_experiments += 1;
                }
                if scan.hides_driven(&meta) {
                    out.hidden_driven += 1;
                }
                continue;
            }
            // Attributed rather than taken from the header: a mid-session
            // model switch writes a `Config`, and crediting those runs to the
            // header's model would defeat `by_model` in the one case where a
            // corpus genuinely blends two.
            //
            // Counted as read only *after* the read succeeds — found on
            // review: incrementing first put a torn-body transcript in both
            // counters, which is exactly the "never folded into
            // `sessions_read`" the field's own doc promises, broken two
            // lines down. The two numbers are disjoint by construction now.
            let Ok(rows) = Session::outcomes_attributed(&path) else {
                out.unreadable += 1;
                continue;
            };
            out.sessions_read += 1;
            for (i, (provider, model, s)) in rows.into_iter().enumerate() {
                out.rows.push(RunRow {
                    session_id: meta.id.clone(),
                    started_at: meta.created_at,
                    provider,
                    model,
                    title: meta.title.clone(),
                    kind: meta.kind,
                    workspace: meta.workspace.clone(),
                    run: i as u32 + 1,
                    stats: s,
                });
            }
        }
        Ok(out)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Keep only the rows a predicate accepts. `sessions_read`,
    /// `unreadable` and `hidden_tests` are preserved, because they describe
    /// the scan and not the selection.
    pub fn filter(&self, keep: impl Fn(&RunRow) -> bool) -> Corpus {
        Corpus {
            rows: self.rows.iter().filter(|r| keep(r)).cloned().collect(),
            sessions_read: self.sessions_read,
            unreadable: self.unreadable,
            hidden_tests: self.hidden_tests,
            hidden_experiments: self.hidden_experiments,
            hidden_driven: self.hidden_driven,
        }
    }

    pub fn tool_calls(&self) -> u64 {
        self.rows
            .iter()
            .map(|r| u64::from(r.stats.tool_calls))
            .sum()
    }

    pub fn tool_errors(&self) -> u64 {
        self.rows
            .iter()
            .map(|r| u64::from(r.stats.tool_errors))
            .sum()
    }

    /// Share of attempted calls the environment refused.
    ///
    /// `None` when nothing was attempted — the denominator is zero, and a
    /// rate over no calls is undefined rather than perfect. That distinction
    /// is the one a threshold silent on zero gets wrong, which is how a
    /// trigger that stopped working entirely read as healthy.
    pub fn tool_error_rate(&self) -> Option<f64> {
        let calls = self.tool_calls();
        (calls > 0).then(|| self.tool_errors() as f64 / calls as f64)
    }

    /// Runs that decided they were done with their last call failed.
    pub fn ended_on_failed_call(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.stats.ended_on_failed_call)
            .count()
    }

    /// Share of runs that did. `None` on an empty corpus, for the reason
    /// above.
    pub fn rate_of(&self, of: impl Fn(&RunRow) -> bool) -> Option<f64> {
        (!self.rows.is_empty())
            .then(|| self.rows.iter().filter(|r| of(r)).count() as f64 / self.rows.len() as f64)
    }

    /// How runs ended. Runs recorded before `stop_cause` existed, or written
    /// by a path that did not set it, count under `None` rather than being
    /// assumed complete.
    pub fn stop_causes(&self) -> BTreeMap<Option<StopCause>, usize> {
        let mut out = BTreeMap::new();
        for row in &self.rows {
            *out.entry(row.stats.stop_cause).or_insert(0) += 1;
        }
        out
    }

    /// What one predictable metric currently costs: its mean over the corpus,
    /// and how many runs have any of it to reduce.
    ///
    /// **The second number is the one that matters, and it is a headroom
    /// check, not a summary.** Every metric here is a cost, so a metric no run
    /// has any of cannot be reduced — a change predicting it can only tie or
    /// worsen, and learning that costs a real model run per episode per arm.
    /// [`crate::candidate::Metric::headroom`] makes the same argument one
    /// episode at a time, for the replay draw; this makes it for the corpus,
    /// before a prediction about it is ever written down.
    pub fn metric_cost(&self, metric: crate::candidate::Metric) -> (f64, usize) {
        if self.rows.is_empty() {
            return (0.0, 0);
        }
        let values: Vec<f64> = self.rows.iter().map(|r| metric.of(&r.stats)).collect();
        let with = values.iter().filter(|v| **v > 0.0).count();
        (values.iter().sum::<f64>() / values.len() as f64, with)
    }

    /// Calls a human or a policy refused — the harness working, and never
    /// averaged into [`Self::tool_errors`].
    ///
    /// Reported beside the error rate because it is the datum that separates
    /// "the environment is failing calls" from "the environment is declining
    /// them", and a diagnostician shown only the total invents which one it
    /// is looking at.
    pub fn tool_denied(&self) -> u64 {
        self.rows
            .iter()
            .map(|r| u64::from(r.stats.tool_denied))
            .sum()
    }

    /// Sends the trifecta interlock refused. The only counter that answers
    /// "is a security control costing this run tool calls?" — the question
    /// the 2026-08-25 nightly answered by guessing.
    pub fn blocked_sends(&self) -> u64 {
        self.rows
            .iter()
            .map(|r| u64::from(r.stats.blocked_sends))
            .sum()
    }

    pub fn compactions(&self) -> u64 {
        self.rows
            .iter()
            .map(|r| u64::from(r.stats.compactions))
            .sum()
    }

    /// Overflow recoveries, and how many rows had the sensor.
    ///
    /// A pair for `cost_usd`'s reason one field over: a total drawn from part
    /// of the corpus is a lower bound, and one that does not say so is a wrong
    /// number. Here the stakes are sharper than for cost, because the corpus
    /// this is read from deliberately spans the introduction of the field —
    /// so a caller that ignores the second element is comparing runs that
    /// could report an overflow against runs that could not.
    pub fn context_overflows(&self) -> (u64, usize) {
        let sensed: Vec<u32> = self
            .rows
            .iter()
            .filter_map(|r| r.stats.context_overflows)
            .collect();
        (sensed.iter().map(|n| u64::from(*n)).sum(), sensed.len())
    }

    /// Share of runs that hit at least one overflow, over the rows that could
    /// have reported one.
    ///
    /// `None` when no row carried the sensor — not zero, which would make a
    /// corpus written before the field indistinguishable from one where the
    /// threshold never failed.
    pub fn overflow_rate(&self) -> Option<f64> {
        Self::share_positive(self.rows.iter().filter_map(|r| r.stats.context_overflows))
    }

    /// Share of runs the harness told at least once that an approach had
    /// stopped teaching them anything, over the rows that could have reported
    /// it (`GOAL-SYSTEM-DESIGN.md` §9.1).
    ///
    /// The number every threshold in `boredom.rs` is answerable against, and
    /// it is a rate rather than a total on purpose: what the constants get
    /// wrong is *how often* a run is spoken to, and a total over a corpus of
    /// unknown size answers that only if you already know the size.
    ///
    /// `None` over no sensed rows, like every rate here — a corpus written
    /// before the detector existed and one where nothing ever got stuck are
    /// opposite findings.
    ///
    /// **The counter's definition changed with #857 (2026-11-08)**, and no
    /// row says which one it was written under: before it, successful edits
    /// to one file shared a key and a refactor read as a loop (15 of 16
    /// driven-pilot trials were told they were stuck); after it, a write is
    /// keyed whole. So this rate falls at that binary's install for a reason
    /// that is not runs getting less stuck. Compare it only within one side,
    /// split on `started_at` at the first install of a binary built from
    /// #857's merge — `docs/HISTORY.md` records that install when the deploy
    /// lands, and the merge commit's own date is a lower bound before then.
    /// `appraisal`'s `boredom_notices` error moves the same way.
    pub fn boredom_rate(&self) -> Option<f64> {
        Self::share_positive(self.rows.iter().filter_map(|r| r.stats.boredom_notices))
    }

    /// The share of runs in which a plan step completed with no call
    /// behind it, over the runs in which that could have happened — those
    /// with at least one *measured* completion (`RunStats::step_measured`:
    /// started and completed in the same run). Not over every run since
    /// the sensor shipped, which would track how often the model plans at
    /// all; not over runs with any completion, since a step written
    /// straight to completed or started in an earlier turn cannot be a
    /// null; and not over runs that only reopened a step, for the same
    /// reason (each found on review). `None` over no such rows, on
    /// `boredom_rate`'s rule.
    pub fn step_null_rate(&self) -> Option<f64> {
        Self::share_positive(self.measured().map(|r| r.stats.step_nulls.unwrap_or(0)))
    }

    /// The share of runs in which a completed step was reopened, over the
    /// runs that had a plan step to speak of — completed or reopened one.
    /// A reopen needs a prior completion but not in the same run: the plan
    /// outlives the run (`TodoTool::lists` is keyed by workspace, and a
    /// resume reinstalls completed items), so a run that only restarts a
    /// step recorded a measured event and counts.
    pub fn step_reopen_rate(&self) -> Option<f64> {
        Self::share_positive(self.planned().map(|r| r.stats.step_reopens.unwrap_or(0)))
    }

    /// Rows that completed or reopened at least one plan step.
    fn planned(&self) -> impl Iterator<Item = &RunRow> {
        self.rows.iter().filter(|r| {
            r.stats.step_completions.is_some_and(|c| c > 0)
                || r.stats.step_reopens.is_some_and(|c| c > 0)
        })
    }

    /// Rows with at least one completion whose span was measured.
    fn measured(&self) -> impl Iterator<Item = &RunRow> {
        self.rows
            .iter()
            .filter(|r| r.stats.step_measured.is_some_and(|c| c > 0))
    }

    /// Rows that ran with a confirmed goal anchor this build can read.
    fn anchored(&self) -> impl Iterator<Item = &RunRow> {
        self.rows.iter().filter(|r| r.stats.goal_anchor.is_some())
    }

    /// Rows that wrote a plan while an anchor stood — the only rows in which
    /// a drift could have been counted. Keyed on the count, not on the
    /// anchor: a plan write is only ever counted under an anchor, and the
    /// anchor is read leniently while the counts are not, so a row written
    /// by a build with a kind this one cannot read comes back anchorless
    /// with its counts intact — and a degrade that dropped it here would
    /// turn a run that provably drifted into one that had no goal (found
    /// on review). The degrade costs `anchored`, the field that is
    /// genuinely unknown for such a row, and nothing else.
    ///
    /// **And only anchors a plan could name** (`GoalRef::a_plan_can_name`):
    /// a trigger- or request-anchored run's writes are counted but never
    /// classified, so they belong to [`Self::planned_unjudged`], not to the
    /// drift population. An anchor this build cannot read stays here, on the
    /// rule above.
    fn planned_under_an_anchor(&self) -> impl Iterator<Item = &RunRow> {
        self.rows.iter().filter(|r| {
            r.stats.goal_plan_writes.is_some_and(|w| w > 0)
                && r.stats
                    .goal_anchor
                    .as_ref()
                    .is_none_or(|g| g.a_plan_can_name())
        })
    }

    /// Rows that wrote a plan under an anchor no plan can name — planned,
    /// and not judged for drift. Kept apart so a corpus of trigger runs that
    /// all plan does not read as "none wrote a plan" (found on review).
    fn planned_unjudged(&self) -> impl Iterator<Item = &RunRow> {
        self.rows.iter().filter(|r| {
            r.stats.goal_plan_writes.is_some_and(|w| w > 0)
                && r.stats
                    .goal_anchor
                    .as_ref()
                    .is_some_and(|g| !g.a_plan_can_name())
        })
    }

    /// Of those, rows that *named* a goal on at least one write under the
    /// anchor — the same pointer or a changed one. The drift rate's
    /// denominator: a run whose every write named nothing could not have
    /// changed the pointer, and counting it would print a run that never
    /// said what it served as one that stayed on its goal — the term
    /// deliberately kept out of the numerator diluting the rate from the
    /// other side (found on review, the seventh time the denominator has
    /// had to be the runs in which the event could happen).
    fn named_under_an_anchor(&self) -> impl Iterator<Item = &RunRow> {
        self.planned_under_an_anchor().filter(|r| {
            r.stats.goal_plan_writes.unwrap_or(0) > r.stats.goal_unnamed_writes.unwrap_or(0)
        })
    }

    /// The share of runs whose plan changed its pointer off the goal the
    /// owner had confirmed, over the runs in which that could have happened
    /// — an anchor stood and at least one plan write *named* a goal under
    /// it (`GOAL-SYSTEM-DESIGN.md` §17.7 item 4, the sensor half). Not over
    /// every anchored run (one that never planned could not drift) and not
    /// over every run that planned (one whose writes all named nothing
    /// could not have changed the pointer). `None` over no such rows, on
    /// `boredom_rate`'s rule.
    pub fn goal_drift_rate(&self) -> Option<f64> {
        Self::share_positive(
            self.named_under_an_anchor()
                .map(|r| r.stats.goal_drift_writes.unwrap_or(0)),
        )
    }

    /// How complete the recorded situation briefs are (1h's phase-1 readout,
    /// `APPRAISAL-WIRING-DESIGN.md` §3: "the recorded brief is complete on
    /// a sample of runs"). Per field, over the runs that carry a brief:
    /// read, unread (its reader ran and could not), missing (not on the
    /// record). Runs with no brief are counted by the surface their session
    /// recorded (`SessionKind`), never its title — `mecha run` titles a
    /// session with the prompt's first words — so a front-end that assembles
    /// none is visible as a count rather than as a smaller denominator.
    pub fn brief_completeness(&self) -> BriefCompleteness {
        use crate::brief::FieldState;
        let mut out = BriefCompleteness {
            runs: self.rows.len(),
            ..BriefCompleteness::default()
        };
        for f in crate::brief::FIELDS {
            out.fields.insert(f, FieldCounts::default());
        }
        for row in &self.rows {
            let Some(brief) = &row.stats.brief else {
                let surface = row.kind.map(SessionKind::as_str).unwrap_or("unknown");
                *out.unbriefed_by_surface
                    .entry(surface.to_string())
                    .or_insert(0) += 1;
                continue;
            };
            out.briefed += 1;
            if brief.complete() {
                out.complete += 1;
            }
            for (name, state) in brief.fields() {
                let c = out.fields.entry(name).or_default();
                match state {
                    FieldState::Known => c.known += 1,
                    FieldState::Unread => c.unread += 1,
                    FieldState::Missing => c.missing += 1,
                }
            }
        }
        out.complete_rate = (out.briefed > 0).then(|| out.complete as f64 / out.briefed as f64);
        out
    }

    /// Anchored rows by the anchor's kind — `task`, `trigger`, `request`,
    /// `charter`, `project` — so the share a structural seed supplies
    /// (`APPRAISAL-WIRING-DESIGN.md` S1) is readable beside the share an
    /// owner confirmed by hand. Only kinds that occur appear; an anchor this
    /// build cannot read is not in `anchored` either, so the two agree.
    /// Each sensored charter line's readings across the corpus, level and
    /// per item side by side — the phase-1 readout "per-item reading
    /// variance" (`APPRAISAL-WIRING-DESIGN.md` §3, S5). A line whose level
    /// reads past its setpoint on every row while its per-item reading
    /// varies is exactly the constant S5 replaces; one whose per-item
    /// variance is zero too has not moved at all. Keyed by line id, in id
    /// order; a line no row read is absent, never a row of zeros.
    pub fn reading_variation(&self) -> Vec<LineVariation> {
        // Keyed by sensor — line, kind, setpoint spelling — as the saturation
        // streak is: an edited setpoint is another sensor, and pooling the two
        // would put two denominators under one count (found on review).
        #[allow(clippy::type_complexity)]
        let mut by_line: BTreeMap<(&str, &str, &str), Vec<&crate::reading::LineReading>> =
            BTreeMap::new();
        for row in &self.rows {
            let Some(readings) = row
                .stats
                .homeostat
                .as_ref()
                .and_then(|h| h.charter.as_ref())
            else {
                continue;
            };
            for r in readings {
                by_line
                    .entry((r.line.as_str(), r.kind.wire(), r.setpoint.as_str()))
                    .or_default()
                    .push(r);
            }
        }
        by_line
            .into_iter()
            .map(|((line, kind, setpoint), rs)| {
                let items: Vec<&crate::reading::Items> =
                    rs.iter().filter_map(|r| r.items.as_ref()).collect();
                let deltas: Vec<crate::backlog::Flow> = rs.iter().filter_map(|r| r.delta).collect();
                LineVariation {
                    line: line.to_string(),
                    kind: kind.to_string(),
                    setpoint: setpoint.to_string(),
                    runs: rs.len(),
                    informative: rs.iter().filter(|r| r.reading.over().is_some()).count(),
                    level_over: rs.iter().filter(|r| r.reading.over() == Some(true)).count(),
                    per_item_runs: items.len(),
                    waiting_variance: variance(items.iter().map(|i| i.waiting as f64)),
                    over_variance: variance(items.iter().map(|i| i.over as f64)),
                    delta_runs: deltas.len(),
                    moved_runs: deltas.iter().filter(|d| d.moved()).count(),
                    withdrawn_runs: rs.iter().filter(|r| r.withdrawn).count(),
                }
            })
            .collect()
    }

    pub fn anchored_by_kind(&self) -> BTreeMap<&'static str, usize> {
        let mut out = BTreeMap::new();
        for row in self.anchored() {
            if let Some(goal) = &row.stats.goal_anchor {
                *out.entry(goal.kind()).or_insert(0) += 1;
            }
        }
        out
    }

    /// The totals [`goal_drift_rate`](Self::goal_drift_rate) is over, each
    /// denominator named: see [`GoalTotals`].
    pub fn goal_totals(&self) -> GoalTotals {
        GoalTotals {
            sensed: self
                .rows
                .iter()
                .filter(|r| r.stats.goal_plan_writes.is_some())
                .count(),
            anchored: self.anchored().count(),
            planned: self.planned_under_an_anchor().count(),
            planned_unjudged: self.planned_unjudged().count(),
            named: self.named_under_an_anchor().count(),
            plan_writes: self
                .planned_under_an_anchor()
                .map(|r| r.stats.goal_plan_writes.unwrap_or(0))
                .sum(),
            drift_writes: self
                .planned_under_an_anchor()
                .map(|r| r.stats.goal_drift_writes.unwrap_or(0))
                .sum(),
            unnamed_writes: self
                .planned_under_an_anchor()
                .map(|r| r.stats.goal_unnamed_writes.unwrap_or(0))
                .sum(),
        }
    }

    /// The totals the rates above are over, each denominator named: see
    /// [`StepTotals`].
    pub fn step_totals(&self) -> StepTotals {
        let sum = |f: fn(&crate::session::RunStats) -> Option<u32>| -> u32 {
            self.planned().map(|r| f(&r.stats).unwrap_or(0)).sum()
        };
        StepTotals {
            sensed: self
                .rows
                .iter()
                .filter(|r| r.stats.step_completions.is_some())
                .count(),
            planned: self.planned().count(),
            measured_runs: self.measured().count(),
            completions: sum(|s| s.step_completions),
            measured: sum(|s| s.step_measured),
            nulls: sum(|s| s.step_nulls),
            reopens: sum(|s| s.step_reopens),
        }
    }

    fn share_positive(sensed: impl Iterator<Item = u32>) -> Option<f64> {
        let sensed: Vec<u32> = sensed.collect();
        (!sensed.is_empty())
            .then(|| sensed.iter().filter(|n| **n > 0).count() as f64 / sensed.len() as f64)
    }

    /// The share of runs the owner stepped into — as the `intervention_rate`
    /// charter sensor reads it (`GOAL-SYSTEM-DESIGN.md` §11.1).
    ///
    /// **Coarser than the learning store's four triggers, on purpose, and
    /// the doc says which one it sees.** A `RunStats` row records a stop by
    /// request (`StopCause::Stopped` — Ctrl-C, a stop button, `tasks stop`)
    /// and nothing else a person did: a steer, a follow-up the reflector
    /// judged a correction and an edited draft live in the transcript, the
    /// reflections and the outbox, and reach the appraisal through
    /// `Cite::Turn` and `Cite::Reflexion`. **`tool_denied` is deliberately
    /// not counted.** Its own doc says it counts "a human or a policy
    /// refusing": a `forbid` rule, a `pre_tool` hook, the interlock and an
    /// in-process guard all set it, so on a machine with one routine policy
    /// rule it pins near one with nobody awake — and that would put machine
    /// policy on the owner's side of a number the doctor reports as "you
    /// stepped in", the split `CLAUDE.md` keeps in the type (`Deny` is
    /// mined, `Blocked` never is). Found on review; the first cut counted
    /// it. Separating the two on the record is a wire-format addition
    /// (`Option<u32>`, unknown on an older row, like `context_overflows`)
    /// that nothing has needed yet. So this under-counts rather than
    /// guesses, and a reading over the corpus is still what a charter
    /// setpoint can be compared against on every surface without a mining
    /// pass. `None` over an empty corpus, like every rate here.
    pub fn intervention_rate(&self) -> Option<f64> {
        self.rate_of(|r| r.stats.stop_cause == Some(StopCause::Stopped))
    }

    /// Average of `Homeostat::peak_context_pressure` over the rows that
    /// sensed it (`GOAL-SYSTEM-DESIGN.md` §4, feeding `diagnose::Evidence`).
    ///
    /// A mean rather than a rate against a threshold, on purpose: this module
    /// counts and never judges, and a fixed "high pressure" cutoff would be
    /// exactly the judgement the reader — `diagnose::Evidence`'s consumer —
    /// is supposed to make. `None` over no sensed rows, like every reading
    /// here: a corpus written before the homeostat existed and one where
    /// every run had headroom to spare are opposite findings.
    pub fn mean_peak_context_pressure(&self) -> Option<f64> {
        let sensed: Vec<f64> = self
            .rows
            .iter()
            .filter_map(|r| r.stats.homeostat.as_ref())
            .filter_map(|h| h.peak_context_pressure)
            .map(f64::from)
            .collect();
        (!sensed.is_empty()).then(|| sensed.iter().sum::<f64>() / sensed.len() as f64)
    }

    /// The **highest** `Homeostat::peak_context_pressure` any row sensed.
    ///
    /// The mean above cannot answer the only question compaction actually
    /// turns on — did any run get near the threshold — because a corpus of
    /// mostly-short runs averages a single long one away. On 2026-08-31 and
    /// 2026-09-01 the diagnostician read `compactions: 0` beside a mean of
    /// ~9% and twice concluded that compaction was *disabled* and context
    /// was "bloated", proposing a change to fix it; the corpus maximum was
    /// nowhere near the threshold, and no field in the brief said so.
    ///
    /// Reported, not judged — same rule as the mean beside it. The brief
    /// puts it next to the threshold and lets the reader do the subtraction.
    pub fn max_peak_context_pressure(&self) -> Option<f64> {
        self.rows
            .iter()
            .filter_map(|r| r.stats.homeostat.as_ref())
            .filter_map(|h| h.peak_context_pressure)
            .map(f64::from)
            .max_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
    }

    /// Average of the `Homeostat::anticipated_guilt` readout — the largest
    /// per-commitment guilt a run started under (`crate::guilt::readout`,
    /// S7) — over the rows that recorded it. For the diagnostician's brief;
    /// no consumer decides on it.
    ///
    /// **Only rows that carry the per-commitment record count.** A row from
    /// before 1f holds the retired three-store fold in the same field, and
    /// it still loads, but averaging it beside the maximum would be a mean
    /// that is neither formula's — the blend this field's doc refused once
    /// already. `None` over no such row, not zero — a corpus predating the
    /// readout must not read as one where nothing was ever owed.
    pub fn mean_anticipated_guilt(&self) -> Option<f64> {
        let sensed: Vec<f64> = self
            .rows
            .iter()
            .filter_map(|r| r.stats.homeostat.as_ref())
            .filter(|h| h.commitments.is_some())
            .filter_map(|h| h.anticipated_guilt)
            .map(f64::from)
            .collect();
        (!sensed.is_empty()).then(|| sensed.iter().sum::<f64>() / sensed.len() as f64)
    }

    /// Total cost, and how many rows knew theirs. Reported as a pair because
    /// a total over partial data is a lower bound, and one that does not say
    /// so is a wrong number.
    pub fn cost_usd(&self) -> (f64, usize) {
        let priced: Vec<f64> = self.rows.iter().filter_map(|r| r.stats.cost_usd).collect();
        // `+ 0.0` normalizes the sign: Rust's `Sum for f64` folds from -0.0 to
        // preserve the sign of a negative-zero summand, so an empty corpus
        // otherwise reports a cost of `-0.00`, which reads as a bug in the
        // price table rather than as an absence of priced runs.
        let total: f64 = priced.iter().sum::<f64>() + 0.0;
        (total, priced.len())
    }

    /// Split by where the session was rooted. See [`RunRow::workspace`].
    ///
    /// `by_model`'s shape and `by_model`'s caveat: `sessions_read` is the
    /// scan's denominator and is carried unchanged into every bucket, because
    /// zero there reads as "from no sessions", which is the one lie that makes
    /// a well-sampled rate look like it came from nowhere.
    pub fn by_workspace(&self) -> BTreeMap<PathBuf, Corpus> {
        let mut out: BTreeMap<PathBuf, Corpus> = BTreeMap::new();
        for row in &self.rows {
            let bucket = out.entry(row.workspace.clone()).or_default();
            bucket.rows.push(row.clone());
            bucket.sessions_read = self.sessions_read;
        }
        out
    }

    /// Split by model, so a rate can be read against the thing that produced
    /// it. A corpus spanning two models has no single error rate worth
    /// quoting.
    pub fn by_model(&self) -> BTreeMap<String, Corpus> {
        let mut out: BTreeMap<String, Corpus> = BTreeMap::new();
        for row in &self.rows {
            let bucket = out.entry(row.model.clone()).or_default();
            bucket.rows.push(row.clone());
            // The scan's denominator, not the slice's: `sessions_read`
            // describes how much of the store was looked at, which is the
            // same for every bucket. Left at zero it reads as "from 0
            // sessions", which is a lie in the one direction that matters —
            // it makes a well-sampled rate look like it came from nowhere.
            bucket.sessions_read = self.sessions_read;
        }
        out
    }
}

/// Every `Record` variant a corpus scan ignores, named so the compiler
/// complains when a new one appears and nobody decided what it means here.
#[allow(dead_code)]
fn exhaustive(record: &Record) {
    match record {
        Record::Meta(_)
        | Record::Message(_)
        | Record::Summary { .. }
        | Record::Config(_)
        | Record::Taint(_)
        | Record::Rewrite { .. }
        | Record::Extend { .. }
        | Record::Notes { .. }
        | Record::Title { .. }
        | Record::Call { .. }
        | Record::SpokenDirection(_)
        | Record::Outcome(_)
        | Record::LateResult { .. }
        | Record::PendingNote { .. }
        | Record::Program { .. }
        | Record::GoalAnchor { .. }
        | Record::GoalContextDecision { .. }
        | Record::GoalContextClear
        | Record::ChatMemory { .. }
        | Record::Grants { .. } => {}
        // Not ignored: `Session::outcomes_attributed`, which the scan reads,
        // adds it to its run's tool errors.
        Record::LateFailure { .. } => {}
    }
}

/// One sensored line across the corpus ([`Corpus::reading_variation`]).
/// Every count names its own denominator; a variance over fewer than two
/// per-item rows is `None`, never `0.0` — "did not vary" and "was not
/// read often enough to say" are different answers.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct LineVariation {
    pub line: String,
    /// The sensor the rows read, as recorded: a line whose setpoint was
    /// edited appears once per spelling.
    pub kind: String,
    pub setpoint: String,
    /// Rows that recorded any reading of the line.
    pub runs: usize,
    /// Of those, rows whose level said something (`Reading::over` is
    /// `Some`) — the saturation streak's own population.
    pub informative: usize,
    /// Of those, rows whose level read past the setpoint.
    pub level_over: usize,
    /// Rows that recorded the per-item form.
    pub per_item_runs: usize,
    /// Population variance of the per-item `waiting` count.
    pub waiting_variance: Option<f64>,
    /// Population variance of the per-item count past the setpoint.
    pub over_variance: Option<f64>,
    /// Rows that recorded the run's per-item delta.
    pub delta_runs: usize,
    /// Of those, rows in which the queue moved — an item added or cleared.
    pub moved_runs: usize,
    /// Rows on which the line was withdrawn from the run as saturated.
    pub withdrawn_runs: usize,
}

/// [`Corpus::brief_completeness`]'s answer.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct BriefCompleteness {
    /// Every run in the corpus.
    pub runs: usize,
    /// Runs that recorded a situation brief.
    pub briefed: usize,
    /// Of those, runs whose every field was read.
    pub complete: usize,
    /// `complete / briefed`; `None` over no briefed run — a rate over
    /// nothing is not a rate.
    pub complete_rate: Option<f64>,
    /// Per field, over the briefed runs.
    pub fields: BTreeMap<&'static str, FieldCounts>,
    /// Runs with no brief, by the surface their session recorded
    /// (`SessionKind`), `unknown` where it recorded none.
    pub unbriefed_by_surface: BTreeMap<String, usize>,
}

/// One brief field across the corpus.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
pub struct FieldCounts {
    pub known: usize,
    pub unread: usize,
    pub missing: usize,
}

/// Population variance, or `None` under two values.
fn variance(values: impl Iterator<Item = f64>) -> Option<f64> {
    let v: Vec<f64> = values.collect();
    if v.len() < 2 {
        return None;
    }
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    Some(v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / v.len() as f64)
}

/// The goal-anchor sensor's totals (`GOAL-SYSTEM-DESIGN.md` §17.7 item 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GoalTotals {
    /// Rows that carry the sensor at all.
    pub sensed: usize,
    /// Of those, rows that ran with a confirmed goal anchor.
    pub anchored: usize,
    /// Rows that wrote a plan while an anchor stood — what the counts
    /// below sum over. Keyed on the count rather than the anchor, so a row
    /// whose anchor this build cannot read still counts here (see
    /// `Corpus::planned_under_an_anchor`); it may therefore exceed
    /// `anchored` on a corpus written by a newer build.
    pub planned: usize,
    /// Rows that wrote a plan under an anchor no plan can name (a trigger,
    /// a request): planned, but outside the drift population.
    pub planned_unjudged: usize,
    /// Of those, rows that named a goal on at least one write — the drift
    /// rate's denominator; a run whose writes all named nothing is in
    /// `planned` and not here.
    pub named: usize,
    pub plan_writes: u32,
    /// Writes that named a different kind or id than the anchor — the
    /// drift rate's numerator.
    pub drift_writes: u32,
    /// Writes that named nothing while an anchor stood — kept apart, and
    /// never in the rate: on a local model a plan rewritten without
    /// repeating `serves` is the likely dominant term (found on review).
    pub unnamed_writes: u32,
}

/// What the step counters sum to over a corpus — see `Corpus::step_totals`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StepTotals {
    /// Rows that carry the sensor at all.
    pub sensed: usize,
    /// Of those, rows that completed or reopened at least one plan step —
    /// the reopen rate's denominator, and what the counts below sum over.
    pub planned: usize,
    /// Rows with at least one measured completion — the null rate's
    /// denominator.
    pub measured_runs: usize,
    pub completions: u32,
    /// Completions whose span was measured, so a null was possible.
    pub measured: u32,
    pub nulls: u32,
    pub reopens: u32,
}

#[cfg(test)]
mod workspace_tests {
    use super::*;

    fn row(ws: &str, model: &str) -> RunRow {
        RunRow {
            session_id: "s".into(),
            started_at: Utc::now(),
            provider: "local".into(),
            model: model.into(),
            title: None,
            kind: None,
            workspace: PathBuf::from(ws),
            run: 1,
            stats: RunStats::default(),
        }
    }

    /// 1h's readout: per field over the briefed runs, read / unread /
    /// missing kept apart, and the unbriefed runs counted by surface rather
    /// than shrinking the denominator out of sight.
    #[test]
    fn brief_completeness_counts_each_field_and_the_runs_with_no_brief() {
        use crate::brief::*;
        let full = SituationBrief {
            assembled_at: Utc::now(),
            goal: Some(GoalChain::NoAnchor),
            attempts: Some(Attempts::NotATask),
            board: Some(Board::Read(BoardCounts::default())),
            commitments: Some(Commitments::Read {
                stores: vec![],
                withdrawn: vec![],
            }),
            time: Some(LocalTime {
                zone: Zone::Set {
                    name: "America/New_York".into(),
                    local: "x".into(),
                    weekday: "Thu".into(),
                },
                quiet: Quiet::Unset,
            }),
            seats: Some(Seats::Read {
                capacity: 3,
                held: 0,
                holders: vec![],
                unreadable: 0,
            }),
            runs: Some(Runs {
                tasks: Flight::Read {
                    others: vec![],
                    unreadable: 0,
                },
                triggers: Flight::Read {
                    others: vec![],
                    unreadable: 0,
                },
            }),
            slots: Some(Slots::NotLocal),
            voice: Some(Voice::NoTurnSeen),
            budget: Some(Budget {
                max_turns: 40,
                max_output_tokens: None,
                max_cost_usd: None,
                context_window: None,
                compact_at_tokens: None,
                context_used_tokens: None,
            }),
        };
        let mut partial = full.clone();
        partial.board = Some(Board::Unread { why: "x".into() });
        partial.slots = None;
        let briefed = |b: SituationBrief, kind: SessionKind| {
            let mut r = row("/tmp", "m");
            r.kind = Some(kind);
            r.stats.brief = Some(Box::new(b));
            r
        };
        // The surface is the recorded kind, never the title: a `mecha run`
        // titles its session with the prompt's first words, so a title
        // that reads like another surface's prefix must not move the bucket.
        let bare = |kind: Option<SessionKind>, title: &str| {
            let mut r = row("/tmp", "m");
            r.kind = kind;
            r.title = Some(title.into());
            r
        };
        let corpus = Corpus {
            rows: vec![
                briefed(full, SessionKind::Task),
                briefed(partial, SessionKind::Web),
                bare(Some(SessionKind::Voice), "voice: call"),
                bare(Some(SessionKind::Voice), "voice: again"),
                bare(Some(SessionKind::Run), "task: check the deploy"),
                bare(None, "web: from before the field"),
            ],
            ..Default::default()
        };
        let c = corpus.brief_completeness();
        assert_eq!((c.runs, c.briefed, c.complete), (6, 2, 1));
        assert_eq!(c.complete_rate, Some(0.5));
        assert_eq!(
            c.fields["board"],
            FieldCounts {
                known: 1,
                unread: 1,
                missing: 0
            }
        );
        assert_eq!(
            c.fields["slots"],
            FieldCounts {
                known: 1,
                unread: 0,
                missing: 1
            }
        );
        assert_eq!(c.unbriefed_by_surface["voice"], 2);
        assert_eq!(
            c.unbriefed_by_surface["run"], 1,
            "not `task`, whatever the title"
        );
        assert_eq!(c.unbriefed_by_surface["unknown"], 1);
        assert!(!c.unbriefed_by_surface.contains_key("task"));
        // A rate over nothing is not a rate.
        assert_eq!(Corpus::default().brief_completeness().complete_rate, None);
    }

    #[test]
    fn a_corpus_splits_by_where_its_runs_were_rooted() {
        // The separation this exists for: on 2026-08-31 the store held 389
        // runs across eight workspaces — briefing runs, front-door runs,
        // smoke tests in /tmp, feature tests in the source checkout — and the
        // loop had been pooling all of them into one average.
        let corpus = Corpus {
            rows: vec![
                row("/home/u/.mecha/work/morning", "m"),
                row("/home/u/.mecha/work/morning", "m"),
                row("/tmp", "m"),
            ],
            sessions_read: 3,
            ..Default::default()
        };
        let by = corpus.by_workspace();
        assert_eq!(by.len(), 2);
        assert_eq!(by[&PathBuf::from("/home/u/.mecha/work/morning")].len(), 2);
        // `by_model`'s caveat, and for its reason: zero here would read as
        // "from no sessions", making a well-sampled rate look like it came
        // from nowhere.
        assert_eq!(by[&PathBuf::from("/tmp")].sessions_read, 3);
    }

    /// The phase-1 readout S5 first produces: a line whose level reads past
    /// its setpoint on every run, beside a per-item reading that varies and
    /// a queue that moved. One row is not enough for a variance.
    #[test]
    fn reading_variation_sets_a_pinned_level_beside_a_moving_per_item_reading() {
        use crate::backlog::Flow;
        use crate::reading::{Items, LineReading, Observed, Reading};
        let reading = |waiting: u64, delta: Option<Flow>, withdrawn: bool| {
            let mut r = row("/tmp", "m");
            r.stats.homeostat = Some(crate::homeostat::Homeostat {
                charter: Some(vec![LineReading {
                    line: "replies".into(),
                    kind: crate::charter::SensorKind::OutboxAge,
                    setpoint: "24h".into(),
                    reading: Reading::Observed {
                        value: Observed::Seconds(432_000),
                        over: true,
                        excess: 0.8,
                    },
                    items: Some(Items {
                        waiting,
                        over: 1,
                        ..Default::default()
                    }),
                    delta,
                    withdrawn,
                }]),
                ..Default::default()
            });
            r
        };
        let moved = Flow {
            added: 2,
            cleared: 0,
        };
        let corpus = Corpus {
            rows: vec![
                reading(4, Some(moved), false),
                reading(6, Some(Flow::default()), true),
                reading(2, None, true),
                row("/tmp", "m"),
            ],
            ..Default::default()
        };
        let v = corpus.reading_variation();
        assert_eq!(v.len(), 1);
        let v = &v[0];
        assert_eq!((v.runs, v.informative, v.level_over), (3, 3, 3));
        assert_eq!(v.per_item_runs, 3);
        // Waiting 4, 6, 2: mean 4, variance 8/3. Over is pinned at one.
        assert!((v.waiting_variance.unwrap() - 8.0 / 3.0).abs() < 1e-9);
        assert_eq!(v.over_variance, Some(0.0));
        assert_eq!((v.delta_runs, v.moved_runs, v.withdrawn_runs), (2, 1, 2));

        assert_eq!(
            (v.kind.as_str(), v.setpoint.as_str()),
            ("outbox_age", "24h")
        );
        // An edited setpoint is another sensor: its row is its own entry.
        let mut edited = corpus.clone();
        let mut r = reading(9, None, false);
        r.stats
            .homeostat
            .as_mut()
            .unwrap()
            .charter
            .as_mut()
            .unwrap()[0]
            .setpoint = "48h".into();
        edited.rows.push(r);
        let split = edited.reading_variation();
        assert_eq!(split.len(), 2);
        assert_eq!(split[0].runs, 3, "24h keeps its own rows");
        assert_eq!((split[1].setpoint.as_str(), split[1].runs), ("48h", 1));

        let one = Corpus {
            rows: vec![reading(4, None, false)],
            ..Default::default()
        };
        assert_eq!(one.reading_variation()[0].waiting_variance, None);
        assert!(Corpus::default().reading_variation().is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::Taint;
    use crate::message::Usage;
    use crate::session::SessionMeta;
    use std::path::PathBuf;

    fn tmpdir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mecha-runlog-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn session_in(
        dir: &Path,
        id: &str,
        model: &str,
        workspace: &str,
        runs: Vec<RunStats>,
    ) -> Session {
        let s = Session::create(
            dir,
            SessionMeta {
                id: id.to_string(),
                created_at: DateTime::parse_from_rfc3339("2026-08-01T00:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc),
                provider: "local".into(),
                model: model.to_string(),
                workspace: PathBuf::from(workspace),
                title: None,
                kind: None,
            },
        )
        .unwrap();
        for stats in runs {
            s.append(&Record::Outcome(stats)).unwrap();
        }
        s
    }

    /// The filter, exercised through `Corpus::scan` rather than through
    /// `PathBuf::starts_with`.
    ///
    /// A first version of this asserted the stdlib's prefix behaviour and left
    /// the `continue` in `scan` unpinned — deleting it broke nothing. Review
    /// caught that, and caught it on the branch where the *other* half of the
    /// same filter (in `draw_episodes`) had been missing entirely while the
    /// brief looked correctly scoped. A filter whose applied half is the
    /// visible half is the one that most needs a test.
    #[test]
    fn the_workspace_filter_selects_through_scan_and_keeps_worktrees() {
        let dir = tmpdir();
        let done = || stats(4, 0, false, StopCause::Completed);
        session_in(
            &dir,
            "20260801T000000-a",
            "opus",
            "/src/mecha",
            vec![done()],
        );
        session_in(
            &dir,
            "20260801T000001-b",
            "opus",
            // Under the checkout: a worktree is the same population, which is
            // why the filter is a prefix and not an equality.
            "/src/mecha/.claude/worktrees/lane",
            vec![done()],
        );
        session_in(&dir, "20260801T000002-c", "opus", "/tmp", vec![done()]);
        // Shares a textual prefix with `/src/mecha` and is a different
        // directory. `starts_with` is component-wise, and this is the case
        // that would pass a naive string check.
        session_in(
            &dir,
            "20260801T000003-d",
            "opus",
            "/src/mecha-other",
            vec![done()],
        );

        assert_eq!(Corpus::scan(&dir, &Scan::default()).unwrap().len(), 4);

        let scoped = Corpus::scan(
            &dir,
            &Scan {
                workspace: Some(PathBuf::from("/src/mecha")),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            scoped.len(),
            2,
            "the checkout and its worktree, and nothing else"
        );
        assert!(scoped
            .rows
            .iter()
            .all(|r| r.workspace.starts_with("/src/mecha")));

        let elsewhere = Corpus::scan(
            &dir,
            &Scan {
                workspace: Some(PathBuf::from("/tmp")),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(elsewhere.len(), 1);
    }

    fn session_with(dir: &Path, id: &str, model: &str, runs: Vec<RunStats>) -> Session {
        let s = Session::create(
            dir,
            SessionMeta {
                id: id.to_string(),
                created_at: DateTime::parse_from_rfc3339("2026-08-01T00:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc),
                provider: "local".into(),
                model: model.to_string(),
                workspace: PathBuf::from("/tmp"),
                title: None,
                kind: None,
            },
        )
        .unwrap();
        for stats in runs {
            s.append(&Record::Outcome(stats)).unwrap();
        }
        s
    }

    fn stats(calls: u32, errors: u32, ended_failed: bool, cause: StopCause) -> RunStats {
        RunStats {
            duration_secs: None,
            ended_at: None,
            homeostat: None,
            brief: None,
            resume_cache: None,
            context_overflows: None,
            boredom_notices: None,
            step_escalations_attempted: None,
            step_escalations_revised: None,
            step_nulls: None,
            step_reopens: None,
            step_completions: None,
            step_measured: None,
            goal_anchor: None,
            goal_plan_writes: None,
            goal_drift_writes: None,
            goal_unnamed_writes: None,
            checks_declared: None,
            checks_passed: None,
            programs: None,
            program_errors: None,
            subcalls: None,
            subcall_tokens: None,
            peeked_bytes: None,
            program_read_bytes: None,
            budget_stops: None,
            turns: 3,
            usage: Usage::default(),
            cost_usd: Some(0.25),
            usage_complete: true,
            stop_cause: Some(cause),
            exhausted: false,
            ended_on_failed_call: ended_failed,
            tool_calls: calls,
            tool_errors: errors,
            tool_denied: 0,
            tool_staged: 0,
            malformed_tool_args: 0,
            blocked_sends: 0,
            compactions: 1,
            taint: Taint::default(),
            delivered: None,
        }
    }

    /// The whole reason `context_overflows` is an `Option` where every other
    /// counter here is a plain `u32`.
    ///
    /// This corpus is the shape the field will actually be read in: rows from
    /// before the sensor existed sitting beside rows from after it. Under a
    /// plain `u32` the old rows arrive as *zero overflows* and land in the
    /// denominator, so the rate they dilute is the one the field was added to
    /// establish — a change measured against it would look better the more
    /// stale corpus it was averaged over.
    #[test]
    fn a_row_without_the_sensor_is_unknown_and_never_a_zero() {
        let dir = tmpdir();
        let sensed = |n: u32| {
            let mut st = stats(4, 0, false, StopCause::Completed);
            st.context_overflows = Some(n);
            st
        };
        session_with(
            &dir,
            "20260801T000000-mixed",
            "opus",
            vec![
                // Written before the field existed: knows nothing.
                stats(4, 0, false, StopCause::Completed),
                sensed(0),
                sensed(3),
            ],
        );

        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(corpus.len(), 3, "all three rows are in the corpus");
        // Three recoveries, but only two rows could have reported any — and
        // the pair says so rather than implying a rate over three.
        assert_eq!(corpus.context_overflows(), (3, 2));
        // One of the two sensed rows hit an overflow. Reading the unsensed row
        // as a clean run would give 1/3 here, which is the quiet dilution.
        assert_eq!(corpus.overflow_rate(), Some(0.5));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "Nobody has the sensor" and "nobody overflowed" are opposite findings,
    /// and a corpus predating the field must not report the reassuring one.
    #[test]
    fn a_corpus_with_no_sensor_at_all_has_no_rate() {
        let dir = tmpdir();
        session_with(
            &dir,
            "20260801T000000-old",
            "opus",
            vec![stats(4, 0, false, StopCause::Completed)],
        );

        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(corpus.context_overflows(), (0, 0));
        assert_eq!(corpus.overflow_rate(), None, "not Some(0.0)");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// §17.7 item 4's sensor, the same shape: unknown before the sensor,
    /// a rate over the runs in which a drift could have been counted —
    /// an anchor stood *and* a plan was written under it — and totals
    /// beside it. An anchored run that never planned is not in the
    /// denominator; a sensed run with no anchor is not either.
    /// `APPRAISAL-WIRING-DESIGN.md` S1's readout: anchored runs counted by
    /// the store the anchor came from, agreeing with `anchored`.
    #[test]
    fn anchored_runs_are_counted_by_the_kind_of_their_anchor() {
        use crate::goal::GoalRef;
        let dir = tmpdir();
        let with = |anchor: Option<GoalRef>| {
            let mut st = stats(4, 0, false, StopCause::Completed);
            st.goal_anchor = anchor;
            st.goal_plan_writes = Some(0);
            st
        };
        session_with(
            &dir,
            "20260924T000000-kinds",
            "opus",
            vec![
                with(Some(GoalRef::Task("t1".into()))),
                with(Some(GoalRef::Trigger("morning".into()))),
                with(Some(GoalRef::Trigger("morning".into()))),
                with(Some(GoalRef::Request("12".into()))),
                with(None),
            ],
        );
        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        let kinds = corpus.anchored_by_kind();
        assert_eq!(kinds.get("task"), Some(&1));
        assert_eq!(kinds.get("trigger"), Some(&2));
        assert_eq!(kinds.get("request"), Some(&1));
        assert_eq!(kinds.values().sum::<usize>(), corpus.goal_totals().anchored);
    }

    /// A trigger-anchored run that wrote plans is planned, not "never
    /// planned": its writes are counted apart from the drift population, so
    /// the readout can say they were not judged instead of saying nobody
    /// planned (review of #292). On the old tree note_plan skipped the
    /// count, `goal_plan_writes` was 0, and `planned_unjudged` did not exist.
    #[test]
    fn plans_under_an_anchor_no_plan_can_name_are_counted_apart_from_drift() {
        use crate::goal::GoalRef;
        let dir = tmpdir();
        let planned = |anchor: GoalRef, writes: u32| {
            let mut st = stats(4, 0, false, StopCause::Completed);
            st.goal_anchor = Some(anchor);
            st.goal_plan_writes = Some(writes);
            st.goal_drift_writes = Some(0);
            st.goal_unnamed_writes = Some(0);
            st
        };
        session_with(
            &dir,
            "20260924T000001-unjudged",
            "opus",
            vec![
                planned(GoalRef::Trigger("morning".into()), 3),
                planned(GoalRef::Request("12".into()), 1),
                planned(GoalRef::Task("t1".into()), 2),
            ],
        );
        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        let totals = corpus.goal_totals();
        assert_eq!(totals.anchored, 3);
        assert_eq!(totals.planned, 1, "only the task anchor is judged");
        assert_eq!(totals.planned_unjudged, 2);
        assert_eq!(totals.plan_writes, 2, "drift sums over the judged rows");
    }

    #[test]
    fn goal_drift_reads_unknown_before_the_sensor_and_over_anchored_planned_runs_after() {
        use crate::goal::GoalRef;
        let dir = tmpdir();
        let sensed = |anchor: Option<&str>, writes: u32, drifted: u32| {
            let mut st = stats(4, 0, false, StopCause::Completed);
            st.goal_anchor = anchor.map(|a| GoalRef::Task(a.into()));
            st.goal_plan_writes = Some(writes);
            st.goal_drift_writes = Some(drifted);
            // One unnamed write per planned run: never in the rate.
            st.goal_unnamed_writes = Some(u32::from(writes > 0));
            st
        };
        session_with(
            &dir,
            "20260906T000000-old",
            "opus",
            vec![stats(4, 0, false, StopCause::Completed)],
        );
        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(corpus.goal_drift_rate(), None, "not Some(0.0)");
        assert_eq!(corpus.goal_totals(), GoalTotals::default());

        session_with(
            &dir,
            "20260906T000001-sensed",
            "opus",
            vec![
                sensed(None, 0, 0),
                sensed(Some("t1"), 0, 0),
                sensed(Some("t1"), 3, 1),
                sensed(Some("t2"), 2, 0),
            ],
        );
        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        let totals = corpus.goal_totals();
        assert_eq!(
            totals,
            GoalTotals {
                sensed: 4,
                anchored: 3,
                planned: 2,
                planned_unjudged: 0,
                named: 2,
                plan_writes: 5,
                drift_writes: 1,
                unnamed_writes: 2,
            }
        );
        // One of the two runs that named a goal under an anchor drifted.
        assert_eq!(corpus.goal_drift_rate(), Some(0.5));

        // A run whose every write under the anchor named nothing could not
        // have changed the pointer: it is planned, not named, and stays
        // out of the rate rather than diluting it (found on review).
        session_with(
            &dir,
            "20260906T000001-unnamed",
            "opus",
            vec![{
                let mut st = sensed(Some("t3"), 4, 0);
                st.goal_unnamed_writes = Some(4);
                st
            }],
        );
        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        let totals = corpus.goal_totals();
        assert_eq!((totals.planned, totals.named), (3, 2));
        assert_eq!(
            corpus.goal_drift_rate(),
            Some(0.5),
            "unchanged by the unnamed run"
        );

        // A row from a newer build whose anchor kind this one cannot read:
        // the anchor degrades, the measured drift does not — the row is
        // still in the denominator and its counts still sum (found on
        // review). Written as raw JSON because no `GoalRef` can spell it.
        let header = std::fs::read_to_string(dir.join("20260906T000001-sensed.jsonl"))
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .replace("20260906T000001-sensed", "20260906T000002-newer");
        let outcome =
            serde_json::to_string(&crate::session::Record::Outcome(sensed(Some("t1"), 2, 2)))
                .unwrap()
                .replace("\"goal_anchor\":\"task:t1\"", "\"goal_anchor\":\"epic:7\"");
        assert!(outcome.contains("epic:7"), "{outcome}");
        std::fs::write(
            dir.join("20260906T000002-newer.jsonl"),
            format!("{header}\n{outcome}\n"),
        )
        .unwrap();
        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        let totals = corpus.goal_totals();
        assert_eq!(
            totals.anchored, 4,
            "the degraded anchor is not counted as one (t1, t1, t2, t3 are)"
        );
        assert_eq!(
            totals.planned, 4,
            "the row that drifted is still in the denominator"
        );
        assert_eq!(totals.named, 3);
        assert_eq!(
            (
                totals.plan_writes,
                totals.drift_writes,
                totals.unnamed_writes
            ),
            (11, 3, 7)
        );
        assert_eq!(corpus.goal_drift_rate(), Some(2.0 / 3.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The step counters are the same shape again: unknown over rows from
    /// before the sensor, a rate over sensed rows only, totals beside it.
    #[test]
    fn step_counters_read_unknown_before_the_sensor_and_as_rates_after() {
        let dir = tmpdir();
        let sensed = |nulls: u32, reopens: u32, completions: u32, measured: u32| {
            let mut st = stats(4, 0, false, StopCause::Completed);
            st.step_nulls = Some(nulls);
            st.step_reopens = Some(reopens);
            st.step_completions = Some(completions);
            st.step_measured = Some(measured);
            st
        };
        session_with(
            &dir,
            "20260905T000000-old",
            "opus",
            vec![stats(4, 0, false, StopCause::Completed)],
        );
        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(corpus.step_null_rate(), None, "not Some(0.0)");
        assert_eq!(corpus.step_reopen_rate(), None);
        assert_eq!(corpus.step_totals(), StepTotals::default());
        // A sensed run that never planned records zeros and is not in the
        // denominator: the rate is over runs that completed a step (found
        // on review — every run since the sensor is the wrong denominator).
        session_with(
            &dir,
            "20260905T000001-sensed",
            "opus",
            vec![
                sensed(2, 0, 3, 3),
                sensed(0, 1, 2, 2),
                sensed(0, 0, 1, 1),
                sensed(0, 0, 0, 0),
                // A run that only restarted a step completed in an earlier
                // run: a measured reopen with no completion of its own. It
                // counts for the reopen rate and cannot count for the null
                // rate, since no null was possible (found on review, twice).
                sensed(0, 1, 0, 0),
                // A completion whose step was started in an earlier turn:
                // in the reopen rate's denominator, not the null rate's.
                sensed(0, 0, 1, 0),
            ],
        );
        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(
            corpus.step_null_rate(),
            Some(1.0 / 3.0),
            "over the three measured runs"
        );
        assert_eq!(
            corpus.step_reopen_rate(),
            Some(2.0 / 5.0),
            "over the five with a step"
        );
        assert_eq!(
            corpus.step_totals(),
            StepTotals {
                sensed: 6,
                planned: 5,
                measured_runs: 3,
                completions: 7,
                measured: 6,
                nulls: 2,
                reopens: 2,
            },
            "the old row is not sensed; the never-planned one is sensed but not planned"
        );
        // Sensed rows that all lack a plan: known, and nothing to rate.
        let dir2 = tmpdir();
        session_with(
            &dir2,
            "20260905T000002-noplan",
            "opus",
            vec![sensed(0, 0, 0, 0)],
        );
        let corpus = Corpus::scan(&dir2, &Scan::default()).unwrap();
        assert_eq!(corpus.step_null_rate(), None);
        assert_eq!(corpus.step_totals().sensed, 1);
        assert_eq!(corpus.step_totals().planned, 0);
        let _ = std::fs::remove_dir_all(&dir2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `boredom_notices` is the same shape as `context_overflows` — an
    /// `Option` because a run written before the sensor existed must not
    /// read as a run it definitely fired zero times in.
    #[test]
    fn a_row_without_the_boredom_sensor_is_unknown_and_never_a_zero() {
        let dir = tmpdir();
        let sensed = |n: u32| {
            let mut st = stats(4, 0, false, StopCause::Completed);
            st.boredom_notices = Some(n);
            st
        };
        session_with(
            &dir,
            "20260801T000000-mixed",
            "opus",
            vec![
                // Written before the field existed: knows nothing.
                stats(4, 0, false, StopCause::Completed),
                sensed(0),
                sensed(1),
            ],
        );

        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(corpus.len(), 3, "all three rows are in the corpus");
        // One of the two sensed rows was told at least once. Reading the
        // unsensed row as a quiet one would give 1/3 here, which is the
        // same dilution `overflow_rate` exists to avoid.
        assert_eq!(corpus.boredom_rate(), Some(0.5));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "Nobody has the sensor" and "nobody ever got stuck" are opposite
    /// findings, and a corpus predating the field must not report the
    /// reassuring one.
    #[test]
    fn a_corpus_with_no_boredom_sensor_at_all_has_no_rate() {
        let dir = tmpdir();
        session_with(
            &dir,
            "20260801T000000-old",
            "opus",
            vec![stats(4, 0, false, StopCause::Completed)],
        );

        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(corpus.boredom_rate(), None, "not Some(0.0)");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_row_without_a_homeostat_snapshot_is_unknown_and_never_a_zero_for_either_mean() {
        let dir = tmpdir();
        let sensed = |pressure: f32, guilt: f32| {
            let mut st = stats(4, 0, false, StopCause::Completed);
            st.homeostat = Some(crate::homeostat::Homeostat {
                peak_context_pressure: Some(pressure),
                anticipated_guilt: Some(guilt),
                commitments: Some(Vec::new()),
                ..Default::default()
            });
            st
        };
        // A row recorded before 1f: the retired fold's scalar in the same
        // field, and no per-commitment record beside it.
        let folded = {
            let mut st = stats(4, 0, false, StopCause::Completed);
            st.homeostat = Some(crate::homeostat::Homeostat {
                anticipated_guilt: Some(0.96875),
                ..Default::default()
            });
            st
        };
        session_with(
            &dir,
            "20260801T000000-mixed",
            "opus",
            vec![
                // Written before Homeostat was recorded: knows nothing.
                stats(4, 0, false, StopCause::Completed),
                sensed(0.25, 0.0),
                sensed(0.75, 0.5),
                folded,
            ],
        );

        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(corpus.len(), 4, "all four rows are in the corpus");
        // Averaged over the two sensed rows only — the unsensed row must not
        // dilute it toward zero, the same dilution `boredom_rate` guards
        // against. Chosen as exact binary fractions so the f32→f64 widening
        // this method does cannot introduce rounding noise into the assertion.
        assert_eq!(corpus.mean_peak_context_pressure(), Some(0.5));
        // And the pre-1f row's fold is not averaged beside the maximum: two
        // formulas in one mean is neither's (it would read 0.4895…).
        assert_eq!(corpus.mean_anticipated_guilt(), Some(0.25));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corpus_predating_the_homeostat_has_neither_mean() {
        let dir = tmpdir();
        session_with(
            &dir,
            "20260801T000000-old",
            "opus",
            vec![stats(4, 0, false, StopCause::Completed)],
        );

        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(corpus.mean_peak_context_pressure(), None, "not Some(0.0)");
        assert_eq!(corpus.mean_anticipated_guilt(), None, "not Some(0.0)");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_scan_collects_every_run_across_every_session() {
        let dir = tmpdir();
        session_with(
            &dir,
            "20260801T000000-a",
            "opus",
            vec![
                stats(4, 1, false, StopCause::Completed),
                // A resumed session: several runs, one row each, numbered.
                stats(6, 0, true, StopCause::MaxTurns),
            ],
        );
        session_with(
            &dir,
            "20260801T000001-b",
            "opus",
            vec![stats(10, 4, false, StopCause::Completed)],
        );

        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(corpus.len(), 3);
        assert_eq!(corpus.sessions_read, 2);
        assert_eq!(corpus.tool_calls(), 20);
        assert_eq!(corpus.tool_errors(), 5);
        assert_eq!(corpus.compactions(), 3);
        assert_eq!(corpus.ended_on_failed_call(), 1);
        assert_eq!(corpus.cost_usd(), (0.75, 3));

        let runs: Vec<u32> = corpus
            .rows
            .iter()
            .filter(|r| r.session_id.ends_with('a'))
            .map(|r| r.run)
            .collect();
        assert_eq!(
            runs,
            vec![1, 2],
            "runs within a session are numbered in order"
        );

        let causes = corpus.stop_causes();
        assert_eq!(causes[&Some(StopCause::Completed)], 2);
        assert_eq!(causes[&Some(StopCause::MaxTurns)], 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_mid_session_model_switch_attributes_each_run_to_the_model_that_ran_it() {
        // The TUI can change model mid-session and records a `Config` when it
        // does. Reading the header instead would credit the second model's
        // runs to the first — defeating `by_model` in the one case where a
        // corpus genuinely blends two, and pointing a threshold at the wrong
        // model.
        let dir = tmpdir();
        let s = session_with(
            &dir,
            "20260801T000000-switch",
            "first-model",
            vec![stats(4, 0, false, StopCause::Completed)],
        );
        s.append(&Record::Config(crate::session::RunConfig {
            provider: "local".into(),
            model: "second-model".into(),
            ..Default::default()
        }))
        .unwrap();
        s.append(&Record::Outcome(stats(6, 3, false, StopCause::Completed)))
            .unwrap();

        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(corpus.len(), 2);
        let by_model = corpus.by_model();
        assert_eq!(by_model["first-model"].tool_error_rate(), Some(0.0));
        assert_eq!(by_model["second-model"].tool_error_rate(), Some(0.5));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rate_over_nothing_is_unknown_rather_than_perfect() {
        // The distinction a threshold silent on zero gets wrong: no calls is
        // not a clean record, it is no evidence. An empty corpus and a corpus
        // of tool-less runs both answer `None`, and a reader that wants to
        // treat that as healthy has to say so itself.
        let dir = tmpdir();
        let empty = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty.tool_error_rate(), None);
        assert_eq!(empty.rate_of(|r| r.stats.ended_on_failed_call), None);

        session_with(
            &dir,
            "20260801T000000-c",
            "opus",
            vec![stats(0, 0, false, StopCause::Completed)],
        );
        let tool_less = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(tool_less.len(), 1);
        assert_eq!(
            tool_less.tool_error_rate(),
            None,
            "no calls is not a clean record"
        );
        // A run-level rate is still defined: there was a run, it just made no
        // calls. The two denominators are different questions.
        assert_eq!(
            tool_less.rate_of(|r| r.stats.ended_on_failed_call),
            Some(0.0)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_scan_is_bounded_and_says_how_much_it_read() {
        let dir = tmpdir();
        for i in 0..5 {
            session_with(
                &dir,
                &format!("20260801T00000{i}-s"),
                "opus",
                vec![stats(2, 0, false, StopCause::Completed)],
            );
        }
        let bounded = Corpus::scan(
            &dir,
            &Scan {
                max_sessions: Some(2),
                since: None,
                workspace: None,
                kind: None,
                include_tests: false,
                include_experiments: false,
                include_driven: false,
            },
        )
        .unwrap();
        assert_eq!(bounded.sessions_read, 2);
        assert_eq!(bounded.len(), 2);

        // The cutoff is on the session's own stamp, and every fixture here
        // predates this one, so nothing survives it.
        let cut = Corpus::scan(
            &dir,
            &Scan {
                max_sessions: None,
                since: Some(
                    DateTime::parse_from_rfc3339("2026-08-02T00:00:00Z")
                        .unwrap()
                        .with_timezone(&Utc),
                ),
                workspace: None,
                kind: None,
                include_tests: false,
                include_experiments: false,
                include_driven: false,
            },
        )
        .unwrap();
        assert!(cut.is_empty());
        assert_eq!(cut.sessions_read, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_with_no_outcomes_is_read_and_contributes_nothing() {
        // Transcripts written before the record existed, and runs that died
        // before producing one. They must not read as a run with zero of
        // everything, which would drag every rate toward a fiction.
        let dir = tmpdir();
        let s = session_with(&dir, "20260801T000000-d", "opus", vec![]);
        s.append_messages(&[crate::message::Message::user("go")])
            .unwrap();
        session_with(
            &dir,
            "20260801T000001-e",
            "opus",
            vec![stats(4, 2, false, StopCause::Completed)],
        );

        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(corpus.sessions_read, 2, "both sessions were read");
        assert_eq!(corpus.len(), 1, "only one contributed a run");
        assert_eq!(corpus.tool_error_rate(), Some(0.5));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rates_split_by_model_because_a_mixed_corpus_has_no_single_one() {
        let dir = tmpdir();
        session_with(
            &dir,
            "20260801T000000-f",
            "opus",
            vec![stats(10, 1, false, StopCause::Completed)],
        );
        session_with(
            &dir,
            "20260801T000001-g",
            "tiny-local",
            vec![stats(10, 9, false, StopCause::Completed)],
        );

        let corpus = Corpus::scan(&dir, &Scan::default()).unwrap();
        // The blended number is true and useless: neither model behaves this
        // way, and a threshold on it fires for the wrong one.
        assert_eq!(corpus.tool_error_rate(), Some(0.5));
        let by_model = corpus.by_model();
        assert_eq!(by_model["opus"].tool_error_rate(), Some(0.1));
        assert_eq!(by_model["tiny-local"].tool_error_rate(), Some(0.9));

        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- session kind -------------------------------------------------------

    fn session_kinded(dir: &Path, id: &str, kind: Option<SessionKind>) {
        session_kinded_at(dir, id, kind, "2026-08-01T00:00:00Z")
    }

    /// With a stamp of its own. `Session::list_counting` sorts newest
    /// first *by `created_at`*, so three fixtures sharing one stamp are a
    /// total tie and walk in whatever order `read_dir` returns — which is
    /// how the cap test passed on one machine and failed on another
    /// (found on review).
    fn session_kinded_at(dir: &Path, id: &str, kind: Option<SessionKind>, stamp: &str) {
        let s = Session::create(
            dir,
            SessionMeta {
                id: id.to_string(),
                created_at: DateTime::parse_from_rfc3339(stamp)
                    .unwrap()
                    .with_timezone(&Utc),
                provider: "local".into(),
                model: "m".into(),
                workspace: PathBuf::from("/tmp"),
                title: None,
                kind,
            },
        )
        .unwrap();
        s.append(&Record::Outcome(stats(1, 0, false, StopCause::Completed)))
            .unwrap();
    }

    fn ids(c: &Corpus) -> Vec<&str> {
        let mut v: Vec<&str> = c.rows.iter().map(|r| r.session_id.as_str()).collect();
        v.sort();
        v
    }

    #[test]
    fn a_test_session_is_out_of_every_corpus_readout_unless_asked_for_by_name() {
        let dir = tmpdir();
        session_kinded(&dir, "20260801T000000-web", Some(SessionKind::Web));
        session_kinded(&dir, "20260801T000001-test", Some(SessionKind::Test));
        session_kinded(&dir, "20260801T000002-old", None);

        let default = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(
            ids(&default),
            vec!["20260801T000000-web", "20260801T000002-old"],
            "the test row is out by default; the unknown row stays, it could be use"
        );
        assert_eq!(default.hidden_tests, 1, "hidden, and counted as hidden");

        let with_tests = Corpus::scan(
            &dir,
            &Scan {
                include_tests: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(with_tests.len(), 3);
        assert_eq!(with_tests.hidden_tests, 0);

        let only_tests = Corpus::scan(
            &dir,
            &Scan {
                kind: Some(SessionKind::Test),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            ids(&only_tests),
            vec!["20260801T000001-test"],
            "`--kind test` implies inclusion"
        );

        let only_web = Corpus::scan(
            &dir,
            &Scan {
                kind: Some(SessionKind::Web),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            ids(&only_web),
            vec!["20260801T000000-web"],
            "a row with no kind matches no filter: asking for one surface must not hand back rows that could be any"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A driven run is hidden from the default scan and counted where it
    /// was hidden, never silently dropped; `--kind driven` and the explicit
    /// opt-in both admit it; and no other mark's switch admits it
    /// (`DRIVER-DESIGN.md` D1). Fails on a build without the rule: the
    /// driven row is admitted by the default scan.
    #[test]
    fn a_driven_session_is_hidden_by_default_and_counted() {
        let dir = tmpdir();
        session_kinded(&dir, "20260801T000000-web", Some(SessionKind::Web));
        session_kinded(&dir, "20260801T000001-driven", Some(SessionKind::Driven));

        let default = Corpus::scan(&dir, &Scan::default()).unwrap();
        assert_eq!(ids(&default), vec!["20260801T000000-web"]);
        assert_eq!(default.hidden_driven, 1, "hidden, and said so");
        assert_eq!(default.hidden_tests, 0, "not miscounted as a test");
        assert_eq!(default.hidden_experiments, 0);

        let other_marks = Corpus::scan(
            &dir,
            &Scan {
                include_tests: true,
                include_experiments: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            ids(&other_marks),
            vec!["20260801T000000-web"],
            "admitting the other marks never admits a driven run"
        );

        let named = Corpus::scan(
            &dir,
            &Scan {
                kind: Some(SessionKind::Driven),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            ids(&named),
            vec!["20260801T000001-driven"],
            "`--kind driven` implies inclusion"
        );
        assert_eq!(
            named.hidden_driven, 0,
            "nothing hidden for being driven when asked for by name"
        );

        let opted = Corpus::scan(
            &dir,
            &Scan {
                include_driven: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(opted.len(), 2);
        assert_eq!(opted.hidden_driven, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_test_row_outside_the_window_was_not_hidden_for_being_a_test() {
        let dir = tmpdir();
        session_kinded(&dir, "20260801T000000-web", Some(SessionKind::Web));
        session_kinded(&dir, "20260801T000001-test", Some(SessionKind::Test));
        let cut = Corpus::scan(
            &dir,
            &Scan {
                since: Some(
                    DateTime::parse_from_rfc3339("2026-08-02T00:00:00Z")
                        .unwrap()
                        .with_timezone(&Utc),
                ),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cut.len(), 0);
        assert_eq!(
            cut.hidden_tests, 0,
            "the window excluded it before the kind filter could; counting it would put a caveat beside a population it was never in"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_test_row_past_the_cap_was_not_hidden_for_being_a_test_either() {
        let dir = tmpdir();
        // Newest first in the listing — by stamp, not by id or by directory
        // order: the web row is admitted and fills a cap of one; the two
        // test rows behind it were never in the population.
        session_kinded_at(
            &dir,
            "20260801T000002-web",
            Some(SessionKind::Web),
            "2026-08-01T00:00:02Z",
        );
        session_kinded_at(
            &dir,
            "20260801T000001-test",
            Some(SessionKind::Test),
            "2026-08-01T00:00:01Z",
        );
        session_kinded_at(
            &dir,
            "20260801T000000-test2",
            Some(SessionKind::Test),
            "2026-08-01T00:00:00Z",
        );
        let capped = Corpus::scan(
            &dir,
            &Scan {
                max_sessions: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(capped.sessions_read, 1);
        assert_eq!(capped.hidden_tests, 0, "{capped:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
