//! How an unattended run ended, as the owner needs to know it.
//!
//! A scheduled run, a task run and a woken follow-up each record how they
//! stopped in their own shape: a ledger row's [`RunStatus`], a transcript's
//! [`RunStats`], a workflow's state. Every reader then re-derives "did this
//! go well, and does it need me" from those, and they disagree: a trigger
//! cut off by its wall clock records `ok` and its partial text is delivered
//! as the answer, and a run whose send was refused says so only in whatever
//! the model chose to write last.
//!
//! [`Conclusion`] is the one answer, and it is **a pure function of the
//! record**. The ledger stores the facts, so a row written
//! before this module existed has one too, and what a run says about its own
//! work never enters it (`CLAUDE.md`, "everything a model says about its own
//! work is hearsay").
//!
//! It says how the run *ended*. Whether a question it parked has since been
//! answered, or a draft it staged released, is live state a reader joins from
//! the question store and the outbox.
//!
//! The name follows a CI check's two words: a `status` that says where the
//! run stands in its lifecycle, and a `conclusion` that says how it went.
//! Here the ledger's status accounts for the slot and this is the other
//! word. It is not `RunOutcome` because [`crate::agent::RunOutcome`] is the
//! loop's own return value, and the wider class below is `Incomplete`, not
//! "cut short", because [`StopCause::cut_short`] already means the narrower
//! one.

use serde::{Deserialize, Serialize};

use crate::agent::StopCause;
use crate::session::RunStats;
use crate::trigger::{RunRecord, RunStatus};

/// Derived from the run record. The notification log carries the word the
/// bell should show, so a newer build's word must load as [`Self::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Conclusion {
    /// The model finished and nothing below applies.
    Done,
    /// It parked a question or staged something for the owner's approval.
    NeedsYou,
    /// It finished, and the harness refused something it needed: a send the
    /// leak guard or the interlock blocked, or all of two or more calls.
    Blocked,
    /// It produced no answer: an error, or turns with no content at all.
    Failed,
    /// The answer was ready, but the schedule's delivery command failed.
    DeliveryFailed,
    /// The harness or the process ended it before the model was done, so
    /// what it left is partial: a turn or budget ceiling, a loop, a
    /// shutdown, a trigger's wall clock. **Wider than
    /// [`StopCause::cut_short`]**, which leaves `Shutdown` out because it
    /// grades the work; this grades whether the owner got the whole answer.
    Incomplete,
    /// A person stopped it. Their own act, so nothing to tell them.
    Stopped,
    /// The slot was accounted for and no run happened.
    Skipped,
    /// The record does not say, or says it in a word this build cannot
    /// name. Never read as done.
    #[serde(other)]
    Unknown,
}

impl Conclusion {
    pub fn as_str(self) -> &'static str {
        match self {
            Conclusion::Done => "done",
            Conclusion::NeedsYou => "needs you",
            Conclusion::Blocked => "blocked",
            Conclusion::Failed => "failed",
            Conclusion::DeliveryFailed => "delivery failed",
            Conclusion::Incomplete => "incomplete",
            Conclusion::Stopped => "stopped",
            Conclusion::Skipped => "skipped",
            Conclusion::Unknown => "unknown",
        }
    }

    /// The owner should hear about this without going to look. `Unknown` is
    /// not here: it is what every old row reads as, and a surface that rang
    /// for each would be ringing for the past.
    pub fn interrupts(self) -> bool {
        matches!(
            self,
            Conclusion::NeedsYou
                | Conclusion::Blocked
                | Conclusion::Failed
                | Conclusion::DeliveryFailed
                | Conclusion::Incomplete
        )
    }
}

impl std::fmt::Display for Conclusion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a record holds about a run's end, in one shape for every kind of
/// run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Facts {
    /// The run returned an error and no answer.
    pub errored: bool,
    /// A schedule's delivery command reported a failure after the run.
    pub delivery_failed: bool,
    /// It parked a question to the owner.
    pub asked: bool,
    /// Why the loop stopped. `None` is *not recorded*, never `Completed`.
    pub stop_cause: Option<StopCause>,
    pub tool_calls: u32,
    /// Calls a policy, a hook or an approver refused. `None` on a record
    /// from before the count was kept: unknown, never zero.
    pub refused: Option<u32>,
    /// Sends the leak guard or the interlock refused.
    pub blocked_sends: u32,
    /// Calls the outbox staged for the owner.
    pub staged: u32,
}

impl Facts {
    /// The one rule. Order is the point: a parked question outranks an
    /// error after it (the question is open and answerable, `settle`'s
    /// rule in the trigger command), an error outranks how the loop
    /// stopped, and a partial answer outranks what was refused along the
    /// way.
    pub fn conclusion(&self) -> Conclusion {
        if self.asked {
            return Conclusion::NeedsYou;
        }
        if self.errored {
            return Conclusion::Failed;
        }
        match self.stop_cause {
            // `Interrupted` is a cancellation whose canceller did not say
            // why: a person, a shutdown or a timeout, and the record cannot
            // tell which, so neither can this.
            None | Some(StopCause::Interrupted) => return Conclusion::Unknown,
            Some(StopCause::Parked) => return Conclusion::NeedsYou,
            Some(StopCause::Stopped) => return Conclusion::Stopped,
            Some(StopCause::NoOutput) => return Conclusion::Failed,
            Some(
                StopCause::Shutdown
                | StopCause::MaxTurns
                | StopCause::OutputTokenBudget
                | StopCause::CostBudget
                | StopCause::Loop,
            ) => return Conclusion::Incomplete,
            Some(StopCause::Completed) => {}
        }
        // **Not "any refusal".** A read-only trigger refuses every call
        // outside its allowlist as a matter of course, and a rule that read
        // one refusal as a block would report the shipped morning briefing
        // as blocked every day for behaving correctly (the same reason
        // `tool_errors` leaves denials out). Two things are a block: a send
        // that was refused, which is the run trying to reach someone and
        // not reaching them, and a run that made at least two calls and
        // had every one refused.
        let all_refused = self.tool_calls >= 2 && self.refused == Some(self.tool_calls);
        if self.blocked_sends > 0 || all_refused {
            return Conclusion::Blocked;
        }
        if self.staged > 0 {
            return Conclusion::NeedsYou;
        }
        // Keep an actionable outcome (especially a parked question) ahead
        // of a failed delivery. Only an otherwise quiet finish changes.
        if self.delivery_failed {
            return Conclusion::DeliveryFailed;
        }
        Conclusion::Done
    }
}

impl From<&RunRecord> for Facts {
    fn from(r: &RunRecord) -> Self {
        Facts {
            errored: r.status == RunStatus::Error,
            delivery_failed: r.notify_error.is_some(),
            asked: r.status == RunStatus::Waiting || r.question_id.is_some(),
            // The ledger records a stop cause "only when it is news", so on
            // a row whose run happened an absent one is `Completed`. That
            // is this store's rule and no other's.
            stop_cause: Some(r.stop_cause.unwrap_or(StopCause::Completed)),
            tool_calls: r.tool_calls,
            refused: r.tool_denied,
            blocked_sends: r.blocked_sends,
            staged: r.staged,
        }
    }
}

impl RunRecord {
    /// How this fire ended. A row that only accounts for a slot is
    /// `Skipped`, and a status this build cannot name is `Unknown`.
    pub fn conclusion(&self) -> Conclusion {
        match self.status {
            RunStatus::SkippedOverlap | RunStatus::SkippedStale => Conclusion::Skipped,
            RunStatus::Unknown => Conclusion::Unknown,
            RunStatus::Ok | RunStatus::Error | RunStatus::Waiting => Facts::from(self).conclusion(),
        }
    }
}

/// From a transcript's outcome record, for a run with no ledger row (a task
/// run, a woken follow-up). The record cannot say two things, so the caller
/// does: `errored`, because a run that failed may have written no outcome at
/// all, and `asked`, which the question store knows.
///
/// One place this is weaker than a ledger row: `RunStats::tool_denied` is a
/// plain count that defaults to zero, so a transcript from before it was
/// kept reads "refused nothing" where the truth is unknown. Such a run can
/// conclude `Done` where it was `Blocked`, never the reverse.
pub fn of_stats(stats: &RunStats, errored: bool, asked: bool) -> Conclusion {
    Facts {
        errored,
        delivery_failed: false,
        asked,
        stop_cause: stats.stop_cause,
        tool_calls: stats.tool_calls,
        refused: Some(stats.tool_denied),
        blocked_sends: stats.blocked_sends,
        staged: stats.tool_staged,
    }
    .conclusion()
}

/// A failed run may leave no outcome. The workflow still records its
/// failure and a parked question takes precedence over it. Without any
/// of those facts, there is no evidence of completion.
pub fn of_turn(stats: Option<&RunStats>, errored: bool, asked: bool) -> Conclusion {
    match stats {
        Some(stats) => of_stats(stats, errored, asked),
        None => Facts {
            errored,
            asked,
            ..Facts::default()
        }
        .conclusion(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completed() -> Facts {
        Facts {
            stop_cause: Some(StopCause::Completed),
            refused: Some(0),
            ..Facts::default()
        }
    }

    #[test]
    fn a_clean_finish_is_done_and_rings_nobody() {
        let d = completed().conclusion();
        assert_eq!(d, Conclusion::Done);
        assert!(!d.interrupts());
    }

    /// The defect this module exists for: a trigger that hit its wall clock
    /// wrote `status: ok`, and its partial text went out as the answer.
    #[test]
    fn a_timed_out_trigger_is_incomplete_though_its_ledger_status_is_ok() {
        let mut row = RunRecord::started("morning", None, false);
        row.status = RunStatus::Ok;
        row.stop_cause = Some(StopCause::Shutdown);
        assert_eq!(row.conclusion(), Conclusion::Incomplete);
        assert!(row.conclusion().interrupts());
    }

    #[test]
    fn every_ceiling_and_the_loop_guard_leave_a_partial_answer() {
        for cause in [
            StopCause::MaxTurns,
            StopCause::OutputTokenBudget,
            StopCause::CostBudget,
            StopCause::Loop,
            StopCause::Shutdown,
        ] {
            let facts = Facts {
                stop_cause: Some(cause),
                ..completed()
            };
            assert_eq!(facts.conclusion(), Conclusion::Incomplete, "{cause:?}");
        }
    }

    #[test]
    fn turns_with_no_content_are_a_failure_not_a_quiet_finish() {
        let facts = Facts {
            stop_cause: Some(StopCause::NoOutput),
            ..completed()
        };
        assert_eq!(facts.conclusion(), Conclusion::Failed);
    }

    #[test]
    fn a_person_stopping_it_is_their_act_and_rings_nobody() {
        let facts = Facts {
            stop_cause: Some(StopCause::Stopped),
            ..completed()
        };
        assert_eq!(facts.conclusion(), Conclusion::Stopped);
        assert!(!facts.conclusion().interrupts());
    }

    /// Unknown is never done: an absent stop cause in a transcript, and the
    /// cancellation that did not say who cancelled.
    #[test]
    fn an_unrecorded_or_unattributed_stop_is_unknown_and_never_done() {
        let stats = RunStats::default();
        assert_eq!(of_stats(&stats, false, false), Conclusion::Unknown);
        let facts = Facts {
            stop_cause: Some(StopCause::Interrupted),
            ..completed()
        };
        assert_eq!(facts.conclusion(), Conclusion::Unknown);
        assert!(!Conclusion::Unknown.interrupts());
    }

    #[test]
    fn a_parked_question_outranks_the_error_that_followed_it() {
        let facts = Facts {
            asked: true,
            errored: true,
            ..completed()
        };
        assert_eq!(facts.conclusion(), Conclusion::NeedsYou);
        let mut row = RunRecord::started("morning", None, false);
        row.status = RunStatus::Error;
        row.question_id = Some("q-1".into());
        assert_eq!(row.conclusion(), Conclusion::NeedsYou);
    }

    #[test]
    fn an_error_is_a_failure_however_the_loop_says_it_stopped() {
        let mut row = RunRecord::started("morning", None, false);
        row.status = RunStatus::Error;
        assert_eq!(row.conclusion(), Conclusion::Failed);
    }

    /// A read-only trigger refuses calls outside its allowlist every day.
    /// That is the harness working, and it must not read as a block.
    #[test]
    fn some_refused_calls_among_others_are_not_a_block() {
        let facts = Facts {
            tool_calls: 6,
            refused: Some(2),
            ..completed()
        };
        assert_eq!(facts.conclusion(), Conclusion::Done);
    }

    #[test]
    fn all_refused_requires_at_least_two_calls_and_no_exceptions() {
        for (tool_calls, refused, expected) in [
            (0, 0, Conclusion::Done),
            (1, 1, Conclusion::Done),
            (2, 2, Conclusion::Blocked),
            (2, 1, Conclusion::Done),
        ] {
            let facts = Facts {
                tool_calls,
                refused: Some(refused),
                ..completed()
            };
            assert_eq!(
                facts.conclusion(),
                expected,
                "{refused} of {tool_calls} refused"
            );
        }
    }

    #[test]
    fn a_refused_send_or_a_run_refused_everything_is_blocked() {
        let send = Facts {
            tool_calls: 1,
            blocked_sends: 1,
            ..completed()
        };
        assert_eq!(send.conclusion(), Conclusion::Blocked);
        let all = Facts {
            tool_calls: 3,
            refused: Some(3),
            ..completed()
        };
        assert_eq!(all.conclusion(), Conclusion::Blocked);
    }

    /// A row from before the refused count was kept knows nothing about it,
    /// and must not read as a run that was refused everything or nothing.
    #[test]
    fn an_unknown_refused_count_is_not_read_as_all_or_none() {
        let facts = Facts {
            tool_calls: 3,
            refused: None,
            ..completed()
        };
        assert_eq!(facts.conclusion(), Conclusion::Done);
    }

    #[test]
    fn a_staged_draft_waits_on_the_owner() {
        let facts = Facts {
            tool_calls: 2,
            staged: 1,
            ..completed()
        };
        assert_eq!(facts.conclusion(), Conclusion::NeedsYou);
    }

    #[test]
    fn a_partial_answer_outranks_what_was_refused_on_the_way() {
        let facts = Facts {
            stop_cause: Some(StopCause::MaxTurns),
            blocked_sends: 2,
            staged: 1,
            ..completed()
        };
        assert_eq!(facts.conclusion(), Conclusion::Incomplete);
    }

    #[test]
    fn a_row_that_only_accounts_for_a_slot_is_skipped() {
        for status in [RunStatus::SkippedOverlap, RunStatus::SkippedStale] {
            let mut row = RunRecord::started("morning", None, false);
            row.status = status;
            assert_eq!(row.conclusion(), Conclusion::Skipped);
        }
        let mut row = RunRecord::started("morning", None, false);
        row.status = RunStatus::Unknown;
        assert_eq!(row.conclusion(), Conclusion::Unknown);
    }

    /// The notification log can contain a word this build predates.
    #[test]
    fn a_word_this_build_cannot_name_loads_as_unknown() {
        let d: Conclusion = serde_json::from_str("\"requeued-by-a-later-build\"").unwrap();
        assert_eq!(d, Conclusion::Unknown);
        assert_eq!(
            serde_json::to_string(&Conclusion::NeedsYou).unwrap(),
            "\"needs-you\""
        );
    }
}
