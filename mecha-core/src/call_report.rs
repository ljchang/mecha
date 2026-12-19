//! Read-only observations over the session writer's call rows. No transcript
//! strings, identifiers, digests or tool payloads leave this module.

use crate::agent::StopCause;
use crate::appraisal_store::{AppraisalStore, Control, ControlOutcome, ControlRow};
use crate::emotion::{Emotion, Reading};
use crate::planning::{Feedback, Verification};
use crate::runlog::Scan;
use crate::session::call::{BlockedBy, Call, Disposition};
use crate::session::{Record, RunStats, Session};
use anyhow::Result;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Default, Serialize)]
pub struct CallReport {
    pub sessions_read: usize,
    pub sessions_without_call_records: usize,
    pub unreadable_sessions: usize,
    pub hidden_tests: usize,
    pub hidden_driven: usize,
    pub hidden_experiments: usize,
    pub rows_read: usize,
    /// Malformed JSONL records, including torn lines of unknown kind.
    pub unreadable_rows: usize,
    /// Subset identifiable as call rows, including invalid occurrence keys.
    pub unreadable_call_rows: usize,
    pub model: Calls,
    pub harness: Calls,
    pub plan: PlanSteps,
    pub runs: RunTable,
    pub run_errors: RunErrors,
    pub emotions: Emotions,
    pub control: ControlReport,
}

#[derive(Default, Serialize)]
pub struct ControlReport {
    pub by_condition: BTreeMap<String, ControlBatches>,
    pub median_wall_ms: Option<f64>,
    pub max_wall_ms: Option<u64>,
    pub runs_with_pass: Cell,
    pub unreadable_rows: usize,
}

#[derive(Default, Serialize)]
pub struct ControlBatches {
    pub eligible: usize,
    pub outcomes: BTreeMap<ControlOutcome, usize>,
    pub controls: BTreeMap<Control, usize>,
}

impl ControlReport {
    fn add(&mut self, row: &ControlRow, waits: &mut Vec<u64>) {
        let answered = row.outcome == ControlOutcome::Answered;
        if answered {
            waits.push(row.wall_ms);
        }
        for condition in &row.conditions {
            let group = self.by_condition.entry(condition.clone()).or_default();
            group.eligible += 1;
            *group.outcomes.entry(row.outcome).or_default() += 1;
            if answered {
                *group
                    .controls
                    .entry(row.control.unwrap_or(Control::Unknown))
                    .or_default() += 1;
            }
        }
    }

    fn waits(&mut self, mut waits: Vec<u64>) {
        waits.sort_unstable();
        self.max_wall_ms = waits.last().copied();
        if !waits.is_empty() {
            let mid = waits.len() / 2;
            self.median_wall_ms =
                Some((waits[(waits.len() - 1) / 2] as f64 + waits[mid] as f64) / 2.);
        }
    }
}

#[derive(Default, Serialize)]
pub struct EmotionCounts {
    pub readings: usize,
    pub runs: usize,
    /// Retained steps with no unambiguous link to a run contribute to
    /// readings alone. A provider's call id can be empty or reused.
    pub unattributed: usize,
}

#[derive(Serialize)]
pub struct Emotions {
    pub by_emotion: BTreeMap<Emotion, Option<EmotionCounts>>,
    pub by_condition: BTreeMap<&'static str, usize>,
    pub unresolved_calls: usize,
    /// Only runs with a crossing-capable writer and a measured outcome
    /// whose count agrees with the retained rows enter this rate. A
    /// missing append cannot turn a stall into a measured zero. Raw
    /// readings and runs above include repeats even after rollback.
    pub boredom_runs: Cell,
}

impl Default for Emotions {
    fn default() -> Self {
        use Emotion::*;
        Self {
            by_emotion: BTreeMap::from([
                (Surprise, Some(EmotionCounts::default())),
                (Disappointment, Some(EmotionCounts::default())),
                (Guilt, Some(EmotionCounts::default())),
                (Regret, None),
                (Boredom, Some(EmotionCounts::default())),
                (GoalDrift, None),
            ]),
            by_condition: BTreeMap::new(),
            unresolved_calls: 0,
            boredom_runs: Cell::default(),
        }
    }
}

impl Emotions {
    fn add(&mut self, reading: Reading, mut run: Option<&mut Run>) {
        *self
            .by_condition
            .entry(reading.condition.name())
            .or_default() += 1;
        for &emotion in reading.emotions() {
            let counts = self
                .by_emotion
                .entry(emotion)
                .or_default()
                .get_or_insert_default();
            counts.readings += 1;
            if let Some(run) = &mut run {
                counts.runs += usize::from(run.emotions.insert(emotion));
            } else if matches!(reading.condition, crate::emotion::Condition::RunError(_)) {
                // An error closes one run even when there was no call.
                counts.runs += 1;
            } else {
                counts.unattributed += 1;
            }
        }
    }
}

/// Runs a host recorded as having come back as an error
/// (`Record::RunError`), whether or not they left call rows. A session from
/// before the record has none, so a zero here is not "no run errored".
#[derive(Default, Serialize)]
pub struct RunErrors {
    pub recorded: usize,
    /// The part whose failed turn the host dropped before recording. Only
    /// the messages go: a rolled-back run that made a call keeps its call
    /// rows and is in [`RunTable::errored`] as well.
    pub rolled_back: usize,
    pub by_class: BTreeMap<&'static str, usize>,
}

#[derive(Default, Serialize)]
pub struct Calls {
    pub total: CallCounts,
    pub by_effect: BTreeMap<&'static str, CallCounts>,
}

/// Each disposition has denominator `rows`. The guard breakdown has
/// denominator `blocked`. Only a call that ran can meet or fail, in its
/// run or late.
/// `settled_late` is the part of `met` and `failed` whose result arrived
/// after the run closed.
#[derive(Default, Serialize)]
pub struct CallCounts {
    pub rows: usize,
    pub met: usize,
    pub failed: usize,
    pub settled_late: usize,
    pub denied: usize,
    pub blocked: usize,
    pub blocked_by: BTreeMap<String, usize>,
    pub staged: usize,
    pub malformed_input: usize,
    pub unknown_tool: usize,
    pub staging_failed: usize,
    pub not_dispatched: usize,
    pub no_outcome: usize,
    pub discarded: usize,
    pub pending: usize,
    pub unsettled: usize,
    pub unknown: usize,
}

impl CallCounts {
    fn add(&mut self, call: &Call) {
        self.rows += 1;
        match call.disposition {
            Disposition::Ran if call.is_error => self.failed += 1,
            Disposition::Ran => self.met += 1,
            Disposition::Denied => self.denied += 1,
            Disposition::Blocked => {
                self.blocked += 1;
                let guard =
                    crate::appraisal::enum_name(&call.blocked_by.unwrap_or(BlockedBy::Unknown));
                *self.blocked_by.entry(guard).or_default() += 1;
            }
            Disposition::Staged => self.staged += 1,
            Disposition::MalformedInput => self.malformed_input += 1,
            Disposition::UnknownTool => self.unknown_tool += 1,
            Disposition::StagingFailed => self.staging_failed += 1,
            Disposition::NotDispatched => self.not_dispatched += 1,
            Disposition::Discarded => self.discarded += 1,
            Disposition::Pending => self.pending += 1,
            Disposition::Unsettled => self.unsettled += 1,
            Disposition::Unknown => self.unknown += 1,
        }
        self.no_outcome = self.discarded + self.pending + self.unsettled + self.unknown;
    }

    /// A pending row whose result came back after its run closed.
    fn settle_late(&mut self, is_error: bool) {
        self.pending -= 1;
        self.no_outcome -= 1;
        self.settled_late += 1;
        if is_error {
            self.failed += 1;
        } else {
            self.met += 1;
        }
    }
}

/// Observations in the retained message history. A PlanResultAudit points
/// into this same feedback. Counting the receipt as well would duplicate it.
#[derive(Default, Serialize)]
pub struct PlanSteps {
    pub steps: usize,
    pub expectation_or_check: usize,
    pub expectations: usize,
    pub forecasts: usize,
    pub measurable_forecasts: usize,
    pub forecast_misses: usize,
    pub checks: usize,
    pub checks_run: usize,
    pub failed_checks: usize,
}

impl PlanSteps {
    fn add(&mut self, feedback: &Feedback) {
        for step in &feedback.steps {
            // Post-run artifact criteria share this type with todo.
            if step.criterion.is_some() {
                continue;
            }
            let expectation = step.expected.is_some() || step.expected_calls.is_some();
            let check = step.verification != Verification::NotDeclared;
            self.steps += 1;
            self.expectation_or_check += usize::from(expectation || check);
            self.expectations += usize::from(expectation);
            self.forecasts += usize::from(step.expected_calls.is_some());
            self.measurable_forecasts +=
                usize::from(step.expected_calls.is_some() && step.actual_calls.is_some());
            self.forecast_misses += usize::from(step.forecast_miss());
            self.checks += usize::from(check);
            self.checks_run += usize::from(matches!(
                step.verification,
                Verification::Passed | Verification::Failed
            ));
            self.failed_checks += usize::from(step.verification == Verification::Failed);
        }
    }
}

#[derive(Default, Serialize)]
pub struct RunTable {
    pub all: Signals,
    pub with_outcome: Signals,
    pub no_outcome: Signals,
    /// The part of `no_outcome` with an error on record.
    pub errored: Signals,
    pub by_stop: BTreeMap<String, Signals>,
    pub ended_on_failed_call: Signals,
    pub no_output: Signals,
    pub ceiling: Signals,
}

/// Each row counts runs, even when more than one call fired a signal.
/// Only outcomes that recorded `boredom_rungs` enter the repeat denominator.
/// An earlier row recorded delivered notices only, and its zero cannot tell
/// detection switched off from a run that never stalled.
#[derive(Default, Serialize)]
pub struct Signals {
    pub runs: usize,
    pub failed: Cell,
    pub blocked: Cell,
    pub consecutive_failures: Cell,
    pub repeats: Cell,
}

#[derive(Default, Serialize)]
pub struct Cell {
    pub count: usize,
    pub denominator: usize,
    pub rate: Option<f64>,
}

impl Cell {
    fn observe(&mut self, hit: bool) {
        self.denominator += 1;
        self.count += usize::from(hit);
        self.rate = Some(self.count as f64 / self.denominator as f64);
    }
}

/// A call handed to the host's queue, until its result is read.
struct Waiting {
    harness: bool,
    effect: &'static str,
    run_id: String,
    batch: usize,
}

#[derive(Default)]
struct Run {
    // In issue order. A false entry also breaks a streak.
    failures: BTreeMap<(usize, usize), bool>,
    blocked: bool,
    outcome: Option<RunStats>,
    errored: bool,
    emotions: BTreeSet<Emotion>,
    repeat_records: bool,
    repeats: usize,
}

impl RunTable {
    fn add(&mut self, run: Run) {
        let failed = run.failures.values().any(|&f| f);
        let mut previous = None;
        let mut consecutive = false;
        for ((batch, ordinal), failure) in run.failures {
            if failure
                && previous.is_some_and(|(b, i): (usize, usize)| {
                    (batch == b && i.checked_add(1) == Some(ordinal))
                        || (b.checked_add(1) == Some(batch) && ordinal == 0)
                })
            {
                consecutive = true;
            }
            previous = failure.then_some((batch, ordinal));
        }
        let add = |row: &mut Signals| {
            row.runs += 1;
            row.failed.observe(failed);
            row.blocked.observe(run.blocked);
            row.consecutive_failures.observe(consecutive);
            if let Some(rungs) = run.outcome.as_ref().and_then(|o| o.boredom_rungs) {
                row.repeats.observe(rungs.count > 0);
            }
        };
        add(&mut self.all);
        let Some(stats) = &run.outcome else {
            add(&mut self.no_outcome);
            if run.errored {
                add(&mut self.errored);
            }
            return;
        };
        add(&mut self.with_outcome);
        let stop = stats
            .stop_cause
            .map(|s| crate::appraisal::enum_name(&s))
            .unwrap_or_else(|| "unrecorded".into());
        add(self.by_stop.entry(stop).or_default());
        if stats.ended_on_failed_call {
            add(&mut self.ended_on_failed_call);
        }
        match stats.stop_cause {
            Some(StopCause::NoOutput) => add(&mut self.no_output),
            Some(
                StopCause::MaxTurns
                | StopCause::Truncated
                | StopCause::OutputTokenBudget
                | StopCause::CostBudget,
            ) => add(&mut self.ceiling),
            _ => {}
        }
    }
}

impl CallReport {
    /// Walk the same population as `Corpus::scan`, including headers
    /// reclassified by the owner. Only a successful read spends the cap.
    pub fn scan(dir: &Path, scan: &Scan) -> Result<Self> {
        Self::scan_with_store(dir, scan, None)
    }

    pub fn scan_with_store(
        dir: &Path,
        scan: &Scan,
        store: Option<&AppraisalStore>,
    ) -> Result<Self> {
        let (listed, unreadable_sessions) = Session::list_counting(dir)?;
        let (controls, skipped) = store
            .map(AppraisalStore::controls_for_owner)
            .transpose()?
            .unwrap_or_default();
        let mut by_session = BTreeMap::<&str, Vec<&ControlRow>>::new();
        for row in &controls {
            by_session.entry(&row.session_id).or_default().push(row);
        }
        let mut waits = Vec::new();
        let mut report = Self {
            unreadable_sessions,
            ..Self::default()
        };
        for (meta, path) in listed {
            if scan.max_sessions.is_some_and(|n| report.sessions_read >= n) {
                break;
            }
            if !scan.admits(&meta) {
                report.hidden_tests += usize::from(scan.hides_test(&meta));
                report.hidden_driven += usize::from(scan.hides_driven(&meta));
                report.hidden_experiments += usize::from(scan.hides_experiment(&meta));
                continue;
            }
            let Ok(text) = std::fs::read_to_string(path) else {
                report.unreadable_sessions += 1;
                continue;
            };
            report.sessions_read += 1;
            let rows = by_session.remove(meta.id.as_str()).unwrap_or_default();
            report.session(&meta.id, &text, &rows, &mut waits);
        }
        report.control.unreadable_rows = skipped;
        report.control.waits(waits);
        Ok(report)
    }

    /// Call counts and readings only. The run table says what came before a run's
    /// ending, and a late result came after it.
    fn settle_late(
        &mut self,
        waiting: &mut BTreeMap<String, Vec<Waiting>>,
        runs: &mut BTreeMap<String, Run>,
        id: &str,
        is_error: bool,
    ) -> bool {
        let Some(call) = waiting.get_mut(id).and_then(Vec::pop) else {
            return false;
        };
        let calls = if call.harness {
            &mut self.harness
        } else {
            &mut self.model
        };
        calls.total.settle_late(is_error);
        if let Some(counts) = calls.by_effect.get_mut(call.effect) {
            counts.settle_late(is_error);
        }
        if is_error && !call.harness {
            self.emotions.add(
                Reading::late_failure(&call.run_id, call.batch),
                runs.get_mut(&call.run_id),
            );
        }
        true
    }

    fn session(
        &mut self,
        session: &str,
        text: &str,
        controls: &[&ControlRow],
        waits: &mut Vec<u64>,
    ) {
        let mut runs: BTreeMap<String, Run> = BTreeMap::new();
        let mut pending = None;
        let mut feedback = Vec::new();
        // Rewrites retain step call ids, but can move or remove messages.
        // Attribute a retained step only if its id names one model run.
        let mut issuers: BTreeMap<String, Option<String>> = BTreeMap::new();
        // Oldest first under each id. A provider may reuse an id across runs.
        let mut waiting: BTreeMap<String, Vec<Waiting>> = BTreeMap::new();
        // The id an erroring late result just settled. The writer books the
        // same failure again as a late failure, which must not settle another.
        // Only the taint it writes between the two may sit inside the pair.
        let mut twin: Option<String> = None;
        let before = self.unreadable_rows;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let record = serde_json::from_str::<Record>(line);
            if matches!(record, Ok(Record::Taint(_))) {
                continue;
            }
            let paired = twin.take();
            match record {
                Ok(Record::Call { session_id, call }) => {
                    if session_id != session || call.run_id.is_empty() {
                        self.unreadable_rows += 1;
                        self.unreadable_call_rows += 1;
                        pending = None;
                        continue;
                    }
                    let run = runs.entry(call.run_id.clone()).or_default();
                    let failed = matches!(call.disposition, Disposition::Ran) && call.is_error;
                    let std::collections::btree_map::Entry::Vacant(slot) =
                        run.failures.entry((call.batch, call.ordinal))
                    else {
                        self.unreadable_rows += 1;
                        self.unreadable_call_rows += 1;
                        if pending.as_ref() != Some(&call.run_id) {
                            pending = None;
                        }
                        continue;
                    };
                    slot.insert(failed);
                    run.repeat_records |= call.repeat_records;
                    if !call.harness && !call.tool_use_id.is_empty() {
                        issuers
                            .entry(call.tool_use_id.clone())
                            .and_modify(|id| {
                                if id.as_ref() != Some(&call.run_id) {
                                    *id = None;
                                }
                            })
                            .or_insert_with(|| Some(call.run_id.clone()));
                    }
                    if let Some(reading) = Reading::call(&call) {
                        self.emotions.add(reading, Some(run));
                    }
                    run.blocked |= matches!(call.disposition, Disposition::Blocked);
                    if matches!(call.disposition, Disposition::Pending)
                        && !call.tool_use_id.is_empty()
                    {
                        waiting
                            .entry(call.tool_use_id.clone())
                            .or_default()
                            .push(Waiting {
                                harness: call.harness,
                                effect: call.effect.as_str(),
                                run_id: call.run_id.clone(),
                                batch: call.batch,
                            });
                    }
                    self.rows_read += 1;
                    let calls = if call.harness {
                        &mut self.harness
                    } else {
                        &mut self.model
                    };
                    calls.total.add(&call);
                    calls
                        .by_effect
                        .entry(call.effect.as_str())
                        .or_default()
                        .add(&call);
                    pending = Some(call.run_id);
                }
                Ok(Record::Repeat {
                    session_id,
                    run_id,
                    batch,
                    rung,
                    ..
                }) => {
                    // The call row's guard: a line from another session's
                    // file is no reading of this one.
                    if session_id != session || run_id.is_empty() {
                        self.unreadable_rows += 1;
                        continue;
                    }
                    let run = runs.entry(run_id.clone()).or_default();
                    run.repeats += 1;
                    self.emotions
                        .add(Reading::repeat(&run_id, batch, rung), Some(run));
                }
                // RunStats has no run_id. record_run writes one block of
                // calls, then metadata, then the host may write an outcome.
                // Never zip run and outcome indices: an error omits the latter.
                Ok(Record::Outcome(stats)) => {
                    if let Some(run) = pending.take().and_then(|id| runs.get_mut(&id)) {
                        run.outcome = Some(stats);
                    }
                }
                // Written where the outcome would have been, so it closes
                // the same block of calls. A run that made no call is counted
                // here and nowhere in the run table. A rollback removes
                // messages and never call rows, so a rolled-back run that
                // called a tool is in both.
                Ok(Record::RunError {
                    class, rolled_back, ..
                }) => {
                    self.run_errors.recorded += 1;
                    self.run_errors.rolled_back += usize::from(rolled_back);
                    *self.run_errors.by_class.entry(class.as_str()).or_default() += 1;
                    let mut run = pending.take().and_then(|id| runs.get_mut(&id));
                    if let Some(r) = &mut run {
                        r.errored = true;
                    }
                    self.emotions.add(Reading::run_error(class), run);
                }
                Ok(
                    Record::Notes { .. }
                    | Record::Grants { .. }
                    | Record::GoalAnchor { .. }
                    | Record::Program { .. }
                    | Record::Summary { .. },
                ) => {}
                Ok(Record::Message(message)) => {
                    // run can append the owner's artifact observations just
                    // before its summary. Every other message starts new work.
                    if !(message.harness
                        && message.planning.as_ref().is_some_and(|p| {
                            !p.steps.is_empty() && p.steps.iter().all(|s| s.criterion.is_some())
                        }))
                    {
                        pending = None;
                    }
                    feedback.extend(message.planning);
                }
                // A result that arrived after its run closed settles the
                // newest call still waiting under its id. One whose message
                // a compaction cut leaves no record unless it failed.
                Ok(Record::LateResult {
                    tool_use_id,
                    is_error,
                    ..
                }) => {
                    pending = None;
                    let settled = self.settle_late(&mut waiting, &mut runs, &tool_use_id, is_error);
                    twin = (settled && is_error).then_some(tool_use_id);
                }
                Ok(Record::LateFailure { tool_use_id, .. }) => {
                    pending = None;
                    if paired.as_ref() != Some(&tool_use_id) {
                        self.settle_late(&mut waiting, &mut runs, &tool_use_id, true);
                    }
                }
                Ok(Record::Rewrite { messages }) => {
                    pending = None;
                    feedback = messages.into_iter().filter_map(|m| m.planning).collect();
                }
                Ok(_) => pending = None,
                Err(_) => {
                    self.unreadable_rows += 1;
                    // A broken final call need not orphan its siblings' outcome.
                    // Preserve an existing match only with both IDs intact.
                    if let Ok(row) = serde_json::from_str::<serde_json::Value>(line) {
                        // A repeat row sits in the same slot, between the
                        // call rows and the outcome, and the writer may
                        // leave one half-written.
                        if row["record"] == "call" || row["record"] == "repeat" {
                            self.unreadable_call_rows += usize::from(row["record"] == "call");
                            if row["session_id"] == session
                                && pending.as_ref().is_some_and(|id| row["run_id"] == *id)
                            {
                                continue;
                            }
                        }
                    }
                    pending = None;
                }
            }
        }
        // A damaged record could itself be the only call.
        if runs.values().all(|run| run.failures.is_empty()) && before == self.unreadable_rows {
            self.sessions_without_call_records += 1;
        }
        self.emotions.unresolved_calls = self.model.total.no_outcome;
        for f in feedback {
            self.plan.add(&f);
            for step in &f.steps {
                let issuer = step
                    .call_id
                    .as_ref()
                    .and_then(|id| issuers.get(id))
                    .and_then(Option::as_ref);
                for reading in Reading::step(step) {
                    self.emotions
                        .add(reading, issuer.and_then(|id| runs.get_mut(id)));
                }
            }
        }
        // A run id is local to its session. Use the run table's population,
        // including runs whose host recorded no outcome after a rollback.
        let mut sent = BTreeSet::new();
        for row in controls {
            self.control.add(row, waits);
            if row.sent {
                sent.insert(row.run_id.as_str());
            }
        }
        for (id, run) in runs.into_iter().filter(|(_, r)| !r.failures.is_empty()) {
            self.control
                .runs_with_pass
                .observe(sent.contains(id.as_str()));
            if let Some(rungs) = run.outcome.as_ref().and_then(|o| o.boredom_rungs) {
                if (run.repeat_records || run.repeats > 0) && run.repeats == rungs.count as usize {
                    self.emotions.boredom_runs.observe(run.repeats > 0);
                }
            }
            self.runs.add(run);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    struct Home(crate::testdir::TestDir);

    impl Home {
        fn new() -> Self {
            Self(crate::testdir::TestDir::new("mecha-calls"))
        }

        fn write(&self, session: &str, kind: &str, rows: Vec<Value>) {
            let mut text = format!(
                "{}\n",
                json!({
                    "record":"meta", "id":session, "kind":kind,
                    "created_at":"2026-10-01T00:00:00Z", "workspace":"/work",
                    "provider":"fixture", "model":"fixture"
                })
            );
            for mut row in rows {
                if row["record"] == "call"
                    || (row["record"] == "repeat" && row.get("session_id").is_none())
                {
                    row["session_id"] = json!(session);
                }
                text.push_str(&format!("{row}\n"));
            }
            std::fs::write(self.0.join(format!("{session}.jsonl")), text).unwrap();
        }

        fn report(&self) -> CallReport {
            CallReport::scan(
                &self.0,
                &Scan {
                    include_experiments: false,
                    ..Scan::default()
                },
            )
            .unwrap()
        }
    }

    fn call(run: &str, ordinal: usize, disposition: &str) -> Value {
        json!({
            "record":"call","version":1,"run_id":run,"batch":0,"ordinal":ordinal,
            "tool_use_id": if ordinal < 2 { "reused" } else { "" },
            "name":"fixture","effect":"read","harness":false,
            "disposition":disposition, "is_error":true, "not_dispatched":false,
            "input_sha256":"fixture","input_bytes":1,"completion_order":0
        })
    }

    #[test]
    fn control_costs_count_each_batch_once_and_only_in_selected_sessions() {
        let home = Home::new();
        let store = AppraisalStore::open(home.0.join("appraisals")).unwrap();
        let report = || {
            CallReport::scan_with_store(&home.0, &Scan::for_experiment_home(false), Some(&store))
                .unwrap()
                .control
        };
        assert_eq!(report().runs_with_pass.rate, None);
        home.write(
            "s",
            "chat",
            vec![call("r", 0, "ran"), call("clean", 0, "ran")],
        );
        home.write("hidden", "test", vec![call("r", 0, "ran")]);
        let row = |session, batch, outcome, ms| {
            json!({
            "id":format!("{session}-{batch}"), "session_id":session,"run_id":"r","batch":batch,
            "turn":batch,"at":"2026-10-01T00:00:00Z","model":"fixture","taint":{},
            "conditions":["call_failed","repeat","repeat"],"outcome":outcome,
            "sent":outcome=="answered","control":"recall","wall_ms":ms,"reason":"private fixture"
        }).to_string()
        };
        std::fs::write(
            store.root().join("control.jsonl"),
            [
                row("s", 0, "answered", 4),
                row("s", 1, "quiet", 0),
                row("s", 2, "answered", 9),
                row("hidden", 0, "answered", 50),
                row("missing", 0, "answered", 90),
            ]
            .join("\n"),
        )
        .unwrap();
        let got = report();
        assert_eq!(got.runs_with_pass.rate, Some(0.5));
        assert_eq!((got.median_wall_ms, got.max_wall_ms), (Some(6.5), Some(9)));
        assert_eq!(got.by_condition.len(), 2);
        for group in got.by_condition.values() {
            assert_eq!(group.eligible, 3);
            assert_eq!(group.controls[&Control::Recall], 2);
            assert_eq!(group.outcomes[&ControlOutcome::Quiet], 1);
        }
        assert!(!serde_json::to_string(&got)
            .unwrap()
            .contains("private fixture"));
    }

    #[test]
    fn readings_follow_late_settlement_and_count_each_run_once() {
        let home = Home::new();
        let mut harness = waiting("h", 0, "job");
        harness["harness"] = json!(true);
        let mut met = call("r", 6, "ran");
        met["is_error"] = json!(false);
        home.write(
            "a",
            "chat",
            vec![
                waiting("old", 0, "job"),
                harness,
                late("job", true),
                json!({"record":"late_failure","run":1,"tool_use_id":"job"}),
                waiting("r", 0, "job"),
                call("r", 1, "denied"),
                call("r", 2, "blocked"),
                call("r", 3, "unknown_tool"),
                call("r", 4, "staged"),
                call("r", 5, "not_dispatched"),
                met,
                call("r", 7, "future"),
                call("r", 8, "unsettled"),
                call("r", 9, "discarded"),
                waiting("r", 10, "success"),
                waiting("r", 11, "cut"),
                json!({"record":"run_error","class":"transport"}),
                json!({"record":"run_error","class":"other"}),
                late("success", false),
                late("job", true),
                json!({"record":"taint","private":false,"untrusted":false}),
                json!({"record":"late_failure","run":2,"tool_use_id":"job"}),
                json!({"record":"late_failure","run":2,"tool_use_id":"cut"}),
            ],
        );
        home.write("b", "chat", vec![call("r", 0, "ran")]);
        let report = home.report();
        let e = &serde_json::to_value(&report).unwrap()["emotions"];
        assert_eq!(e["unresolved_calls"], 4);
        assert_eq!(e["by_condition"]["call_failed"], 3);
        assert_eq!(e["by_condition"]["run_error"], 2);
        assert_eq!(e["by_emotion"]["surprise"]["readings"], 8);
        assert_eq!(e["by_emotion"]["disappointment"]["runs"], 3);
        assert_eq!(e["by_emotion"]["guilt"]["readings"], 1);
        for name in ["regret", "goal_drift"] {
            assert_eq!(e["by_emotion"].get(name), Some(&Value::Null));
        }
        assert_eq!(report.runs.all.failed.count, 1);
    }

    #[test]
    fn a_damaged_repeat_row_keeps_its_run_s_outcome() {
        let home = Home::new();
        home.write(
            "a",
            "chat",
            vec![
                call("r", 0, "ran"),
                json!({"record":"repeat","run_id":"r","batch":"zero",
                    "rung":"change","tool":"fixture"}),
                json!({"record":"outcome","boredom_rungs":{"count":1}}),
            ],
        );
        let report = home.report();
        assert_eq!(report.unreadable_rows, 1);
        assert_eq!(report.unreadable_call_rows, 0);
        assert_eq!(report.runs.with_outcome.runs, 1);
        // One crossing reported and none readable: no measured rate.
        assert_eq!(report.emotions.boredom_runs.denominator, 0);
    }

    #[test]
    fn only_runs_with_observable_crossings_enter_the_boredom_rate() {
        let home = Home::new();
        let outcome = |count| json!({"record":"outcome","boredom_rungs":{"count":count}});
        let repeat = |run, batch| {
            json!({"record":"repeat","run_id":run,"batch":batch,
            "rung":"future","tool":"fixture"})
        };
        let current = |run| {
            let mut row = call(run, 0, "staged");
            row["repeat_records"] = json!(true);
            row
        };
        home.write(
            "a",
            "chat",
            vec![
                call("old", 0, "ran"),
                outcome(1),
                call("older", 0, "ran"),
                outcome(0),
                current("disabled"),
                json!({"record":"outcome"}),
            ],
        );
        let before = home.report();
        assert_eq!(before.runs.all.repeats.denominator, 2);
        assert_eq!(
            serde_json::to_value(&before).unwrap()["emotions"]["boredom_runs"].get("rate"),
            Some(&Value::Null)
        );
        home.write(
            "b",
            "chat",
            vec![
                current("quiet"),
                outcome(0),
                current("stalled"),
                repeat("stalled", 0),
                repeat("stalled", 1),
                // Another session's line, copied into this file: no reading.
                json!({"record":"repeat","session_id":"elsewhere","run_id":"stalled",
                    "batch":2,"rung":"change","tool":"fixture"}),
                outcome(2),
                current("lost"),
                outcome(1),
                current("rollback"),
                repeat("rollback", 0),
                json!({"record":"run_error","rolled_back":true}),
            ],
        );
        let report = home.report();
        assert_eq!(report.runs.errored.runs, 1);
        let e = &serde_json::to_value(&report).unwrap()["emotions"];
        assert_eq!(e["by_condition"]["repeat"], 3);
        assert_eq!(e["by_emotion"]["boredom"]["runs"], 2);
        assert_eq!(
            e["boredom_runs"],
            json!({"count":1,"denominator":2,"rate":0.5})
        );
    }

    #[test]
    fn retained_step_readings_share_a_run_with_their_model_call() {
        let home = Home::new();
        let message = json!({"role":"user","content":[],"planning":{"steps":[
            {"step":"a","call_id":"reused","expected_calls":2,"actual_calls":6,"verification":"failed"},
            {"step":"b","call_id":"reused","expected_calls":8,"actual_calls":2,"verification":"refused"},
            {"step":"c","expected_calls":2,"actual_calls":2,"verification":"skipped"},
            {"step":"d","expected_calls":2,"verification":"not_declared"},
            {"step":"e","verification":"failed","criterion":{"id":"test","artifact":"x","pointer":""}}
        ]}});
        let mut original = message.clone();
        original["record"] = json!("message");
        home.write(
            "a",
            "chat",
            vec![
                original,
                call("r", 0, "ran"),
                json!({"record":"rewrite","messages":[message]}),
            ],
        );
        let report = home.report();
        assert_eq!(report.plan.forecast_misses, 1);
        let e = &serde_json::to_value(&report).unwrap()["emotions"];
        assert_eq!(e["by_condition"]["forecast_miss"], 2);
        assert_eq!(e["by_condition"]["check_failed"], 1);
        assert_eq!(e["by_emotion"]["surprise"]["runs"], 1);
        assert_eq!(e["by_emotion"]["surprise"]["readings"], 4);
        assert_eq!(e["by_emotion"]["disappointment"]["readings"], 3);
    }

    #[test]
    fn mixed_batch_counts_occurrences_and_splits_guards_and_effects() {
        let home = Home::new();
        let mut met = call("r", 0, "ran");
        met["is_error"] = json!(false);
        let mut blocked = call("r", 2, "blocked");
        blocked["blocked_by"] = json!("interlock");
        let mut staged = call("r", 3, "staged");
        staged["effect"] = json!("staged");
        home.write(
            "a",
            "chat",
            vec![
                met,
                call("r", 1, "denied"),
                blocked,
                staged,
                json!({"record":"outcome","stop_cause":"completed","boredom_rungs":{"count":0}}),
            ],
        );
        let report = home.report();
        let m = &report.model.total;
        assert_eq!((report.rows_read, report.runs.all.runs), (4, 1));
        assert_eq!(
            (
                m.rows,
                m.met,
                m.failed,
                m.denied,
                m.blocked,
                m.staged,
                m.no_outcome
            ),
            (4, 1, 0, 1, 1, 1, 0)
        );
        assert_eq!(m.blocked_by["interlock"], 1);
        let read = &report.model.by_effect["read"];
        assert_eq!((read.rows, read.blocked_by["interlock"]), (3, 1));
        assert_eq!(report.model.by_effect["staged"].staged, 1);
        let run = &report.runs.by_stop["completed"];
        assert_eq!(
            (
                run.runs,
                run.failed.count,
                run.blocked.count,
                run.repeats.denominator,
                run.repeats.count
            ),
            (1, 0, 1, 1, 0)
        );
    }

    #[test]
    fn unresolved_rows_unknown_disposition_and_bad_row_never_count_as_failures() {
        let home = Home::new();
        home.write(
            "a",
            "run",
            vec![
                call("r", 0, "pending"),
                call("r", 1, "unsettled"),
                call("r", 2, "discarded"),
                call("r", 3, "future"),
                json!({"record":"call","run_id":"r"}),
            ],
        );
        home.write("bad", "run", vec![json!({"record":"call"})]);
        let report = home.report();
        assert_eq!(
            (
                report.sessions_read,
                report.sessions_without_call_records,
                report.rows_read,
                report.unreadable_rows
            ),
            (2, 0, 4, 2)
        );
        let m = &report.model.total;
        // Four calls with no outcome on record, one of each kind, and
        // none of them folded into met or failed.
        assert_eq!(m.no_outcome, 4);
        assert_eq!([m.pending, m.unsettled], [1, 1]);
        assert_eq!([m.discarded, m.unknown], [1, 1]);
        assert_eq!([m.met, m.failed], [0, 0]);
        let missing = report.runs.no_outcome;
        assert_eq!(
            (
                missing.runs,
                missing.failed.count,
                missing.repeats.denominator
            ),
            (1, 0, 0)
        );
    }

    #[test]
    fn a_damaged_call_can_preserve_but_never_create_an_outcome_match() {
        let home = Home::new();
        for id in ["same", "different"] {
            home.write(
                id,
                "chat",
                vec![
                    call("same", 0, "ran"),
                    json!({"record":"call","run_id":id}),
                    json!({"record":"outcome","stop_cause":"no_output"}),
                ],
            );
        }
        let report = home.report();
        assert_eq!(report.unreadable_call_rows, 2);
        assert_eq!(report.runs.no_output.failed.count, 1);
        assert_eq!(report.runs.no_outcome.failed.count, 1);
    }

    #[test]
    fn issue_order_and_session_identity_survive_missing_outcomes() {
        let home = Home::new();
        let mut second = call("same", 0, "ran");
        second["batch"] = json!(1);
        second["effect"] = json!("workspace");
        home.write(
            "a",
            "run",
            vec![
                second,
                call("same", 0, "ran"),
                json!({"record":"message","role":"user","content":[]}),
                json!({"record":"outcome","stop_cause":"completed"}),
                call("next", 0, "ran"),
                call("next", 2, "ran"),
                call("next", 1, "blocked"),
                json!({"record":"grants","grants":[]}),
                json!({"record":"goal_anchor","goal":null}),
                json!({"record":"outcome","stop_cause":"max_turns","boredom_rungs":{"count":2,"highest":1}}),
            ],
        );
        let mut check = call("same", 0, "ran");
        check["harness"] = json!(true);
        home.write(
            "b",
            "chat",
            vec![
                check,
                json!({"record":"outcome","stop_cause":"completed","ended_on_failed_call":true}),
            ],
        );
        let report = home.report();
        assert_eq!(
            (
                report.model.total.rows,
                report.model.total.failed,
                report.harness.total.failed
            ),
            (5, 4, 1)
        );
        assert_eq!(report.model.by_effect["workspace"].failed, 1);
        assert_eq!(report.model.total.blocked_by["unknown"], 1);
        let t = report.runs;
        assert_eq!(
            (
                t.all.runs,
                t.all.failed.count,
                t.all.consecutive_failures.count,
                t.all.blocked.count
            ),
            (3, 3, 1, 1)
        );
        assert_eq!(
            (
                t.with_outcome.runs,
                t.no_outcome.runs,
                t.no_outcome.consecutive_failures.count
            ),
            (2, 1, 1)
        );
        assert_eq!(
            (
                t.by_stop["completed"].runs,
                t.ended_on_failed_call.failed.count,
                t.no_output.runs
            ),
            (1, 1, 0)
        );
        assert_eq!(
            (
                t.ceiling.runs,
                t.ceiling.blocked.count,
                t.ceiling.consecutive_failures.count,
                t.ceiling.repeats.count,
                t.all.repeats.denominator
            ),
            (1, 1, 0, 1, 1)
        );
    }

    #[test]
    fn a_notice_count_alone_is_not_a_repeat_reading() {
        let home = Home::new();
        home.write(
            "a",
            "chat",
            vec![
                call("r", 0, "ran"),
                json!({"record":"outcome","stop_cause":"completed","boredom_notices":2}),
            ],
        );
        let cell = home.report().runs.all.repeats;
        assert_eq!((cell.count, cell.denominator, cell.rate), (0, 0, None));
    }

    fn waiting(run: &str, ordinal: usize, id: &str) -> Value {
        let mut row = call(run, ordinal, "pending");
        row["tool_use_id"] = json!(id);
        row["is_error"] = json!(false);
        row
    }

    fn late(id: &str, is_error: bool) -> Value {
        json!({"record":"late_result","index":0,"tool_use_id":id,"content":"private","is_error":is_error})
    }

    #[test]
    fn a_late_result_settles_the_newest_call_waiting_under_its_id() {
        let home = Home::new();
        let mut met = call("first", 1, "ran");
        met["is_error"] = json!(false);
        home.write(
            "a",
            "chat",
            vec![
                waiting("first", 0, "job"),
                met,
                json!({"record":"outcome","stop_cause":"completed"}),
                waiting("second", 0, "job"),
                json!({"record":"outcome","stop_cause":"completed"}),
                // The second run's job fails late. The writer books the
                // failure twice, and the first run's call is still out.
                late("job", true),
                json!({"record":"taint","private":true,"untrusted":false}),
                json!({"record":"late_failure","run":1,"tool_use_id":"job"}),
                late("never-recorded", true),
            ],
        );
        let report = home.report();
        assert!(!serde_json::to_string(&report).unwrap().contains("private"));
        let m = &report.model.total;
        assert_eq!(
            (
                m.rows,
                m.met,
                m.failed,
                m.settled_late,
                m.pending,
                m.no_outcome
            ),
            (3, 1, 1, 1, 1, 1)
        );
        let read = &report.model.by_effect["read"];
        assert_eq!((read.failed, read.settled_late, read.pending), (1, 1, 1));
        // It failed after its run had ended, so it preceded no ending.
        let done = &report.runs.by_stop["completed"];
        assert_eq!((done.runs, done.failed.count), (2, 0));
    }

    #[test]
    fn a_late_success_meets_and_a_lone_late_failure_fails() {
        let home = Home::new();
        home.write(
            "a",
            "chat",
            vec![
                waiting("r", 0, "kept"),
                waiting("r", 1, "cut"),
                waiting("r", 2, "cut"),
                json!({"record":"outcome","stop_cause":"completed"}),
                late("kept", false),
                // An erroring late result with no failure booked after it,
                // as a repair writes. It pairs with nothing later.
                late("cut", true),
                json!({"record":"notes","notes":[]}),
                // Its message was compacted away, so only the failure is left.
                json!({"record":"late_failure","run":0,"tool_use_id":"cut"}),
            ],
        );
        let report = home.report();
        let m = &report.model.total;
        assert_eq!(
            (m.met, m.failed, m.settled_late, m.pending, m.no_outcome),
            (1, 2, 3, 0, 0)
        );
        assert_eq!(report.runs.all.failed.count, 0);
    }

    #[test]
    fn a_recorded_error_is_counted_with_or_without_call_rows() {
        let home = Home::new();
        home.write(
            "a",
            "chat",
            vec![
                // Kept: the failed turn's calls are on file, then the error
                // where the outcome would have been, then the taint.
                call("kept", 0, "ran"),
                json!({"record":"run_error","class":"transport","rolled_back":false}),
                json!({"record":"taint","private":false,"untrusted":false}),
                // Rolled back: nothing of the turn is left but the record.
                json!({"record":"run_error","class":"auth","rolled_back":true}),
                // A word from a later build still counts as an error.
                json!({"record":"run_error","class":"a_later_word"}),
                // A run that simply has no outcome is not an errored one.
                call("silent", 0, "ran"),
                // Rolled back after a call, in the order a host writes it:
                // the rewrite, the call that ran, the metadata, the error.
                json!({"record":"rewrite","messages":[]}),
                call("undone", 0, "ran"),
                json!({"record":"grants","grants":[]}),
                json!({"record":"goal_anchor","goal":null}),
                json!({"record":"run_error","class":"rate_limit","rolled_back":true}),
                json!({"record":"taint","private":false,"untrusted":false}),
                // And an error never closes a run that did finish.
                call("done", 0, "ran"),
                json!({"record":"outcome","stop_cause":"completed"}),
                json!({"record":"run_error","class":"transport","rolled_back":true}),
            ],
        );
        let report = home.report();
        let e = &report.run_errors;
        assert_eq!((e.recorded, e.rolled_back), (5, 3));
        assert_eq!(
            e.by_class,
            BTreeMap::from([
                ("auth", 1),
                ("other", 1),
                ("rate_limit", 1),
                ("transport", 2)
            ])
        );
        let runs = &report.runs;
        assert_eq!(
            (
                runs.all.runs,
                runs.no_outcome.runs,
                runs.errored.runs,
                runs.with_outcome.runs
            ),
            (4, 3, 2, 1)
        );
    }

    #[test]
    fn non_execution_errors_and_gaps_break_streaks() {
        let home = Home::new();
        let mut rows: Vec<_> = [
            "ran",
            "malformed_input",
            "unknown_tool",
            "staging_failed",
            "not_dispatched",
            "ran",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, d)| call("r", i, d))
        .collect();
        rows.push(call("r", 7, "ran"));
        home.write("a", "chat", rows);
        let report = home.report();
        let m = report.model.total;
        assert_eq!(
            (
                m.rows,
                m.failed,
                m.malformed_input,
                m.unknown_tool,
                m.staging_failed,
                m.not_dispatched
            ),
            (7, 3, 1, 1, 1, 1)
        );
        assert_eq!(report.runs.all.consecutive_failures.count, 0);
    }

    #[test]
    fn admission_and_legacy_coverage_match_the_corpus() {
        let home = Home::new();
        for kind in ["test", "driven", "experiment"] {
            home.write(kind, kind, vec![call("r", 0, "ran")]);
        }
        home.write("old", "chat", vec![json!({"record":"outcome"})]);
        std::fs::write(home.0.join("torn.jsonl"), "{").unwrap();
        let report = home.report();
        assert_eq!(
            (
                report.sessions_read,
                report.unreadable_sessions,
                report.sessions_without_call_records
            ),
            (1, 1, 1)
        );
        assert_eq!(
            (
                report.hidden_tests,
                report.hidden_driven,
                report.hidden_experiments
            ),
            (1, 1, 1)
        );
        assert_eq!((report.rows_read, report.runs.all.runs), (0, 0));
    }

    #[test]
    fn retained_feedback_counts_measurements_once_across_rewrites() {
        let home = Home::new();
        let message = json!({"role":"user","content":[],"planning":{"steps":[
            {"step":"private","expected":"private","expected_calls":2,"actual_calls":6,"verification":"failed"},
            {"step":"private","expected_calls":2,"verification":"not_declared"},
            {"step":"private","verification":"refused"},
            {"step":"private","verification":"not_declared"}
        ]}});
        let mut original = message.clone();
        original["record"] = json!("message");
        home.write(
            "a",
            "chat",
            vec![original, json!({"record":"rewrite","messages":[message]})],
        );
        let report = home.report();
        assert!(!serde_json::to_string(&report).unwrap().contains("private"));
        let p = report.plan;
        assert_eq!(
            (p.steps, p.expectations, p.expectation_or_check, p.checks),
            (4, 2, 3, 2)
        );
        assert_eq!(
            (
                p.forecasts,
                p.measurable_forecasts,
                p.forecast_misses,
                p.checks_run,
                p.failed_checks
            ),
            (2, 1, 1, 1, 1)
        );
    }
}
