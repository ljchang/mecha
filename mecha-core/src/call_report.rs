//! Read-only observations over the session writer's call rows. No transcript
//! strings, identifiers, digests or tool payloads leave this module.

use crate::agent::StopCause;
use crate::planning::{Feedback, Verification};
use crate::runlog::Scan;
use crate::session::call::{BlockedBy, Call, Disposition};
use crate::session::{Record, RunStats, Session};
use anyhow::Result;
use serde::Serialize;
use std::collections::BTreeMap;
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
}

#[derive(Default, Serialize)]
pub struct Calls {
    pub total: CallCounts,
    pub by_effect: BTreeMap<&'static str, CallCounts>,
}

/// Each disposition has denominator `rows`. The guard breakdown has
/// denominator `blocked`. Only a call that ran can meet or fail.
#[derive(Default, Serialize)]
pub struct CallCounts {
    pub rows: usize,
    pub met: usize,
    pub failed: usize,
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
    pub by_stop: BTreeMap<String, Signals>,
    pub ended_on_failed_call: Signals,
    pub no_output: Signals,
    pub ceiling: Signals,
}

/// Each row counts runs, even when more than one call fired a signal.
/// Only outcomes with the boredom sensor contribute to its denominator.
#[derive(Default, Serialize)]
pub struct Signals {
    pub runs: usize,
    pub failed: Cell,
    pub blocked: Cell,
    pub consecutive_failures: Cell,
    pub repeat_notices: Cell,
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

#[derive(Default)]
struct Run {
    // In issue order. A false entry also breaks a streak.
    failures: BTreeMap<(usize, usize), bool>,
    blocked: bool,
    outcome: Option<RunStats>,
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
            if let Some(n) = run.outcome.as_ref().and_then(|o| o.boredom_notices) {
                row.repeat_notices.observe(n > 0);
            }
        };
        add(&mut self.all);
        let Some(stats) = &run.outcome else {
            add(&mut self.no_outcome);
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
            Some(StopCause::MaxTurns | StopCause::OutputTokenBudget | StopCause::CostBudget) => {
                add(&mut self.ceiling)
            }
            _ => {}
        }
    }
}

impl CallReport {
    /// Walk the same population as `Corpus::scan`, including headers
    /// reclassified by the owner. Only a successful read spends the cap.
    pub fn scan(dir: &Path, scan: &Scan) -> Result<Self> {
        let (listed, unreadable_sessions) = Session::list_counting(dir)?;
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
            report.session(&meta.id, &text);
        }
        Ok(report)
    }

    fn session(&mut self, session: &str, text: &str) {
        let mut runs: BTreeMap<String, Run> = BTreeMap::new();
        let mut pending = None;
        let mut feedback = Vec::new();
        let before = self.unreadable_rows;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            match serde_json::from_str::<Record>(line) {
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
                    run.blocked |= matches!(call.disposition, Disposition::Blocked);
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
                // RunStats has no run_id. record_run writes one block of
                // calls, then metadata, then the host may write an outcome.
                // Never zip run and outcome indices: an error omits the latter.
                Ok(Record::Outcome(stats)) => {
                    if let Some(run) = pending.take().and_then(|id| runs.get_mut(&id)) {
                        run.outcome = Some(stats);
                    }
                }
                Ok(
                    Record::Notes { .. }
                    | Record::Grants { .. }
                    | Record::GoalAnchor { .. }
                    | Record::Program { .. }
                    | Record::Taint(_)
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
                        if row["record"] == "call" {
                            self.unreadable_call_rows += 1;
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
        if runs.is_empty() && before == self.unreadable_rows {
            self.sessions_without_call_records += 1;
        }
        for run in runs.into_values() {
            self.runs.add(run);
        }
        for f in feedback {
            self.plan.add(&f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::path::PathBuf;

    struct Home(PathBuf);

    impl Home {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("mecha-calls-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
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
                if row["record"] == "call" {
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

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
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
                json!({"record":"outcome","stop_cause":"completed","boredom_notices":0}),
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
                run.repeat_notices.denominator,
                run.repeat_notices.count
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
                missing.repeat_notices.denominator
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
                json!({"record":"outcome","stop_cause":"max_turns","boredom_notices":2}),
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
                t.ceiling.repeat_notices.count,
                t.all.repeat_notices.denominator
            ),
            (1, 1, 0, 1, 1)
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
