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
//! [`Conclusion`] is the one answer, and it is **derived from what was
//! recorded and nothing else**: [`Facts::conclusion`] is a pure function,
//! and what a run says about its own work never enters it. The record is
//! in two places, though. A ledger row or an outcome holds counts; the
//! run's transcript holds one row per call, which says *which* guard
//! refused. So [`RunRecord::ending_in`] and [`Turn::read`] read a file,
//! and a row whose counts show a refusal while its transcript is gone
//! concludes with the counts alone and names no guard. A row written
//! before this module existed has counts and so has a conclusion too (`CLAUDE.md`, "everything a model says about its own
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

use std::io::BufRead;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::agent::{Conversation, StopCause, Taint};
use crate::session::call::{BlockedBy, Call, Disposition};
use crate::session::{Record, RunStats, Session, TaintCheckpoints};
use crate::trigger::{RunRecord, RunStatus};

/// The only delivery signal a trigger's final answer can give.
pub const QUIET_TOKEN: &str = "[nothing to report]";

/// Derived from the run record. The notification log carries the word the
/// bell should show, so a newer build's word must load as [`Self::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Conclusion {
    /// The model finished and nothing below applies.
    Done,
    /// It parked a question or staged something for the owner's approval.
    NeedsYou,
    /// Task waiting for an event without an owner decision.
    Waiting,
    /// It finished, and the harness refused something it needed: a send the
    /// leak guard or the interlock blocked, or all of two or more calls.
    Blocked,
    /// It produced no answer: an error, or turns with no content at all.
    Failed,
    /// The answer was ready, but the schedule's delivery command failed.
    DeliveryFailed,
    /// The run ended before the model was done. This includes a turn or
    /// budget ceiling, the provider's output cap, a loop, a shutdown or
    /// a trigger's wall clock. **Wider than
    /// [`StopCause::cut_short`]**, which leaves `Shutdown` out because it
    /// grades the work; this grades whether the owner got the whole answer.
    Incomplete,
    /// A person stopped it. Their own act, so nothing to tell them.
    Stopped,
    /// The slot was accounted for and no run happened.
    Skipped,
    Unchanged,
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
            Conclusion::Waiting => "waiting",
            Conclusion::Blocked => "blocked",
            Conclusion::Failed => "failed",
            Conclusion::DeliveryFailed => "delivery failed",
            Conclusion::Incomplete => "incomplete",
            Conclusion::Stopped => "stopped",
            Conclusion::Skipped => "skipped",
            Conclusion::Unchanged => "unchanged",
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
    /// Sends refused outright or on escalation.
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
                | StopCause::Truncated
                | StopCause::OutputTokenBudget
                | StopCause::CostBudget
                | StopCause::Loop,
            ) => return Conclusion::Incomplete,
            // A wait is quiet only where a finish would be: a refused send
            // or a draft to release is news whatever the run waits for.
            Some(StopCause::Completed | StopCause::Waiting) => {}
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
        if self.stop_cause == Some(StopCause::Waiting) {
            return Conclusion::Waiting;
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

/// The guard belongs only to a block. A question or a partial answer
/// takes precedence even when a send was refused along the way.
#[derive(Debug, Clone, Copy)]
pub struct Ending {
    pub conclusion: Conclusion,
    pub blocked_by: Option<BlockedBy>,
    pub blocked_sends: u32,
}

#[derive(Default)]
struct Calls {
    total: u32,
    refused: u32,
    sends: u32,
    guard: Option<BlockedBy>,
}

/// Lower ranks win. Keep the send flag in step with `Checked::blocked_send`.
fn guard_priority(guard: BlockedBy) -> (u8, bool) {
    match guard {
        BlockedBy::Interlock => (0, true),
        BlockedBy::LeakGuard => (1, true),
        BlockedBy::EscalatedForbid => (2, true),
        BlockedBy::Policy => (3, false),
        BlockedBy::AccessEscalation => (4, false),
        BlockedBy::Hook => (5, false),
        BlockedBy::PhaseGate => (6, false),
        BlockedBy::Restriction => (7, false),
        BlockedBy::TaskBatch => (8, false),
        BlockedBy::SandboxChanged => (9, false),
        BlockedBy::PictureAlreadyStarted => (10, false),
        BlockedBy::QueueBusy => (11, false),
        BlockedBy::StoppedWhileWaiting => (12, false),
        BlockedBy::ToolFlag => (13, false),
        BlockedBy::ArgumentGuard => (14, false),
        BlockedBy::Unknown => (u8::MAX, false),
    }
}

impl Calls {
    fn count(&mut self, call: &Call) {
        // RunStats::of_run and the trigger ledger both exclude checks and recalls.
        if call.harness {
            return;
        }
        self.total += 1;
        // Both set ToolCallTrace::denied. A human denial names no guard.
        if matches!(call.disposition, Disposition::Denied | Disposition::Blocked) {
            self.refused += 1;
        }
        if let Some(guard) = call.blocked_by.filter(|g| *g != BlockedBy::Unknown) {
            let (priority, send) = guard_priority(guard);
            self.sends += u32::from(send);
            if self
                .guard
                .is_none_or(|old| priority < guard_priority(old).0)
            {
                self.guard = Some(guard);
            }
        }
    }

    /// The rows speak for the turn only where they are whole: no line was
    /// skipped, and they account for every send the outcome counted as
    /// refused. A failed append leaves no line to skip, and a host call
    /// inside a code program is counted and never has a row. Otherwise the
    /// outcome's counts stand, and partial rows only name the guard.
    fn settle(&self, facts: Facts, skipped: bool) -> Ending {
        if !skipped && self.sends >= facts.blocked_sends {
            return self.ending(facts);
        }
        let mut ending = Calls::default().ending(facts);
        if ending.conclusion == Conclusion::Blocked {
            ending.blocked_by = self.guard;
        }
        ending
    }

    fn ending(&self, mut facts: Facts) -> Ending {
        // Replace the denominator too. Mixing sources can make a partial
        // refusal look like every call was refused.
        if self.total > 0 {
            facts.tool_calls = self.total;
            facts.refused = Some(self.refused);
            facts.blocked_sends = self.sends;
        }
        let conclusion = facts.conclusion();
        Ending {
            conclusion,
            blocked_by: self.guard.filter(|_| conclusion == Conclusion::Blocked),
            blocked_sends: facts.blocked_sends,
        }
    }
}

/// A single outcome and its calls. Taint belongs to the whole conversation.
#[derive(Default)]
pub struct Turn {
    pub stats: Option<RunStats>,
    pub taint: Option<Taint>,
    calls: Calls,
    skipped: bool,
}

type Window = (DateTime<Utc>, DateTime<Utc>);

impl Turn {
    /// Same selection as Session::outcome_and_taint. The workflow can
    /// finish before the owner continues in the very same transcript.
    pub fn read(path: &Path, during: Option<Window>) -> anyhow::Result<Self> {
        Self::scan(path, during, false)
    }

    fn scan(path: &Path, during: Option<Window>, first: bool) -> anyhow::Result<Self> {
        // This runs on a poll, and a transcript is mostly message bodies.
        // `record` is the serde tag, so it is the first key of every line
        // this crate writes: the kind is read off the front of the line and
        // a body is never tokenized. A line shaped otherwise is parsed for
        // its tag, so prose inside a message is never mistaken for a call.
        #[derive(Deserialize)]
        struct Tag {
            record: String,
        }
        const FRONT: &str = "{\"record\":\"";
        let mut turn = Self::default();
        let mut taint = TaintCheckpoints::default();
        let mut calls = Calls::default();
        let mut run = None;
        let file = std::fs::File::open(path)?;
        for bytes in std::io::BufReader::new(file).split(b'\n') {
            // A killed writer can leave even a UTF-8 character unfinished.
            let bytes = bytes?;
            let Ok(line) = std::str::from_utf8(&bytes) else {
                turn.skipped = true;
                continue;
            };
            if line.trim().is_empty() {
                continue;
            }
            let parsed;
            let kind = match line
                .strip_prefix(FRONT)
                .filter(|_| line.trim_end().ends_with('}'))
                .and_then(|rest| rest.split_once('"'))
            {
                Some((kind, _)) => kind,
                None => {
                    let Ok(tag) = serde_json::from_str::<Tag>(line) else {
                        turn.skipped = true;
                        continue;
                    };
                    parsed = tag.record;
                    parsed.as_str()
                }
            };
            match kind {
                "call" | "outcome" | "taint" => {}
                "run_error" if first => break,
                "run_error" | "message" | "rewrite" | "extend" | "config" => {
                    calls = Calls::default();
                    run = None;
                    continue;
                }
                _ => continue,
            }
            match serde_json::from_str::<Record>(line) {
                Ok(Record::Call { session_id, call }) => {
                    if path.file_stem().and_then(|s| s.to_str()) != Some(session_id.as_str())
                        || call.run_id.is_empty()
                    {
                        turn.skipped = true;
                        continue;
                    }
                    // A failed run may have left calls without an outcome.
                    if run.as_ref() != Some(&call.run_id) {
                        calls = Calls::default();
                        run = Some(call.run_id.clone());
                    }
                    calls.count(&call);
                }
                Ok(Record::Outcome(stats)) => {
                    if first {
                        break;
                    }
                    if during.is_none_or(|(start, end)| {
                        turn.stats.is_none()
                            && stats.ended_at.is_some_and(|at| start <= at && at <= end)
                    }) {
                        turn.stats = Some(stats);
                        turn.calls = calls;
                    }
                    calls = Calls::default();
                    run = None;
                }
                Ok(Record::Taint(t)) => taint.record(t),
                Err(_) => turn.skipped = true,
                Ok(_) => {}
            }
        }
        turn.taint = taint.merged;
        if first {
            turn.calls = calls;
        }
        Ok(turn)
    }

    pub fn ending(&self, errored: bool, asked: bool) -> Ending {
        let facts = turn_facts(self.stats.as_ref(), errored, asked);
        self.calls.settle(facts, self.skipped)
    }
}

impl RunRecord {
    /// Record the match before shortening the answer for the ledger.
    pub fn record_quiet_token(&mut self, answer: &str) {
        self.quiet_token = (answer.trim() == QUIET_TOKEN).then_some(true);
    }

    /// Even one refusal disqualifies the signal, including when the
    /// conclusion is Done. Positive zero counts make the ledger sufficient.
    /// A run that read outside content is never quiet: the token is text
    /// the model emits, and an injection that makes it answer with the
    /// token would otherwise switch off the delivery, the bell and the
    /// unread result. Such a run says what it found in words.
    pub fn said_nothing(&self) -> bool {
        self.quiet_token == Some(true)
            && !self.manual
            && !self.taint.untrusted
            && self.slot.is_some()
            && self.tool_denied == Some(0)
            && self.blocked_sends == 0
            && self.ending_in(None).conclusion == Conclusion::Done
    }

    /// Nothing to deliver either: the run said nothing and the harness had
    /// no asks to add. For what the *answer* was, ask [`Self::said_nothing`],
    /// or the bare token reaches a screen.
    pub fn is_quiet(&self) -> bool {
        self.said_nothing() && self.ask_briefing.is_none()
    }

    /// A trigger starts its own session. Any resumed turn belongs to the
    /// person who opened it, even if it answered the trigger's question.
    pub fn ending_in(&self, sessions: Option<&Path>) -> Ending {
        let facts = Facts::from(self);
        let mut ending = Calls::default().ending(facts);
        match self.status {
            RunStatus::SkippedOverlap | RunStatus::SkippedStale => {
                ending.conclusion = Conclusion::Skipped
            }
            RunStatus::Unchanged => ending.conclusion = Conclusion::Unchanged,
            RunStatus::Stopped => ending.conclusion = Conclusion::Stopped,
            RunStatus::Unknown => ending.conclusion = Conclusion::Unknown,
            // The ledger's own counts say whether anything was refused.
            // Where they say nothing was, the rows could only agree, and
            // this is read for every row of a polled feed: no file is
            // opened. A row from before the count was kept is read.
            RunStatus::Ok
                if self.session_id.is_some()
                    && (self.tool_denied != Some(0) || self.blocked_sends > 0) =>
            {
                let turn = sessions
                    .zip(self.session_id.as_deref())
                    .and_then(|(dir, id)| {
                        let name = format!("{id}.jsonl");
                        if Path::new(&name).file_name()? != name.as_str() {
                            return None;
                        }
                        Turn::scan(&dir.join(name), None, true).ok()
                    });
                // The board can show surviving checkpoints. Partial call
                // counts cannot overrule the ledger or prove a clean finish.
                let whole = turn.as_ref().is_some_and(|t| !t.skipped);
                if let Some(turn) = &turn {
                    ending = turn.calls.settle(facts, turn.skipped);
                }
                if !whole && ending.conclusion == Conclusion::Done {
                    ending.conclusion = Conclusion::Unknown;
                }
            }
            _ => {}
        }
        ending
    }

    pub fn conclusion(&self) -> Conclusion {
        self.ending_in(Session::default_dir().ok().as_deref())
            .conclusion
    }
}

fn turn_facts(stats: Option<&RunStats>, errored: bool, asked: bool) -> Facts {
    let mut facts = Facts {
        errored,
        asked,
        ..Facts::default()
    };
    if let Some(stats) = stats {
        facts.stop_cause = stats.stop_cause;
        facts.tool_calls = stats.tool_calls;
        facts.refused = Some(stats.tool_denied);
        facts.blocked_sends = stats.blocked_sends;
        facts.staged = stats.tool_staged;
    }
    facts
}

/// A live task has its own buffer, even if writing the outcome failed.
/// Reading the last outcome on disk could ring for the preceding turn.
pub fn of_live_turn(
    convo: &Conversation,
    stats: Option<&RunStats>,
    errored: bool,
    asked: bool,
) -> Conclusion {
    let mut calls = Calls::default();
    for call in convo.calls.iter() {
        calls.count(call);
    }
    // A host call inside a code program is counted in the stats and has
    // no row here, so the rows may not lower the count of refused sends.
    calls
        .settle(turn_facts(stats, errored, asked), false)
        .conclusion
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
            StopCause::Truncated,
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
            assert!(facts.conclusion().interrupts(), "{cause:?}");
        }
    }

    #[test]
    fn a_wait_is_quiet_unless_a_send_was_refused_or_a_draft_is_left() {
        let mut facts = Facts {
            stop_cause: Some(StopCause::Waiting),
            ..completed()
        };
        assert_eq!(facts.conclusion(), Conclusion::Waiting);
        assert!(!facts.conclusion().interrupts());
        facts.staged = 1;
        assert_eq!(facts.conclusion(), Conclusion::NeedsYou);
        assert!(facts.conclusion().interrupts());
        facts.blocked_sends = 1;
        assert_eq!(facts.conclusion(), Conclusion::Blocked);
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
        assert_eq!(
            of_live_turn(&Conversation::new(), Some(&stats), false, false),
            Conclusion::Unknown
        );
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
    fn only_a_whole_quiet_token_with_known_clean_counts_is_quiet() {
        let mut r = RunRecord::started("sweep", Some(Utc::now()), false);
        r.tool_denied = Some(0);
        for text in [
            format!("report {QUIET_TOKEN}"),
            format!("{QUIET_TOKEN}\nmore"),
            QUIET_TOKEN.to_uppercase(),
        ] {
            r.record_quiet_token(&text);
            assert!(!r.is_quiet());
            assert!(serde_json::to_value(&r)
                .unwrap()
                .get("quiet_token")
                .is_none());
        }
        r.record_quiet_token(&format!(" \n{QUIET_TOKEN}\t"));
        let mut saved: RunRecord =
            serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        assert!(saved.is_quiet());
        saved.tool_denied = None;
        assert!(!saved.is_quiet());
        saved.tool_denied = Some(1);
        assert_eq!(saved.conclusion(), Conclusion::Done);
        assert!(!saved.is_quiet());
        // Outside content cannot buy the silence.
        let mut read_mail = r.clone();
        assert!(read_mail.is_quiet());
        read_mail.taint.untrusted = true;
        assert!(!read_mail.is_quiet());
        r.manual = true;
        assert!(!r.is_quiet());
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
    fn call(disposition: &str, guard: Option<&str>, ordinal: usize) -> serde_json::Value {
        serde_json::json!({
            "record":"call", "session_id":"test", "version":1, "run_id":"a",
            "batch":0, "ordinal":ordinal, "tool_use_id":"reused", "name":"fixture",
            "effect":"read", "harness":false, "disposition":disposition, "blocked_by":guard,
            "is_error":true, "not_dispatched":false, "input_sha256":"fixture",
            "input_bytes":1, "completion_order":ordinal
        })
    }

    #[test]
    fn a_successful_harness_check_cannot_hide_two_denied_model_calls() {
        let dir = crate::testdir::TestDir::new("check");
        let path = dir.join("test.jsonl");
        let first = call("denied", None, 0);
        let second = call("denied", None, 1);
        let mut check = call("ran", None, 0);
        check["batch"] = 1.into();
        check["harness"] = true.into();
        check["is_error"] = false.into();
        let outcome = serde_json::json!({"record":"outcome", "stop_cause":"completed",
            "tool_calls":2, "tool_denied":2});
        std::fs::write(&path, format!("{first}\n{second}\n{check}\n{outcome}\n")).unwrap();
        let mut row = RunRecord::started("check", None, false);
        row.status = RunStatus::Ok;
        row.session_id = Some("test".into());
        row.tool_calls = 2;
        row.tool_denied = Some(2);
        assert_eq!(row.ending_in(Some(&dir)).conclusion, Conclusion::Blocked);
        let turn = Turn::read(&path, None).unwrap();
        assert_eq!(turn.ending(false, false).conclusion, Conclusion::Blocked);
    }

    /// A send refused inside a code program is counted in the run's stats
    /// and has no call row of its own.
    #[test]
    fn a_send_refused_inside_a_program_is_not_cleared_by_the_programs_own_row() {
        let mut convo = Conversation::new();
        convo
            .calls
            .issue([("a", "code", &serde_json::json!({}))], false, &[], |_| {
                crate::tool::effect::EffectClass::Read
            });
        let stats = RunStats {
            stop_cause: Some(StopCause::Completed),
            tool_calls: 2,
            tool_denied: 1,
            blocked_sends: 1,
            ..RunStats::default()
        };
        assert_eq!(
            of_live_turn(&convo, Some(&stats), false, false),
            Conclusion::Blocked
        );
    }

    #[test]
    fn an_interlocked_harness_check_neither_blocks_nor_names_a_guard() {
        let mut convo = Conversation::new();
        let rows = convo
            .calls
            .issue([("a", "check", &serde_json::json!({}))], true, &[], |_| {
                crate::tool::effect::EffectClass::Read
            });
        rows[0]
            .as_mut()
            .unwrap()
            .blocked(0, BlockedBy::Interlock, "blocked");
        let stats = RunStats {
            stop_cause: Some(StopCause::Completed),
            ..RunStats::default()
        };
        assert_eq!(
            of_live_turn(&convo, Some(&stats), false, false),
            Conclusion::Done
        );

        let dir = crate::testdir::TestDir::new("interlocked-check");
        let path = dir.join("test.jsonl");
        let check = Record::Call {
            session_id: "test".into(),
            call: convo.calls.iter().next().unwrap().clone(),
        };
        let mut log = crate::session::encode_record_line(&check).unwrap();
        log.extend(crate::session::encode_record_line(&Record::Outcome(stats)).unwrap());
        std::fs::write(&path, log).unwrap();
        let ending = Turn::read(&path, None).unwrap().ending(false, false);
        assert_eq!(ending.conclusion, Conclusion::Done);
        assert_eq!(ending.blocked_sends, 0);
        assert_eq!(ending.blocked_by, None);
    }

    #[test]
    fn the_scheduled_runs_calls_raise_the_ledgers_counts_and_never_erase_a_refused_send() {
        let _home = crate::work::tests::HomeGuard::new();
        let dir = crate::session::Session::default_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let mut row = RunRecord::started("check", None, false);
        row.status = RunStatus::Ok;
        row.session_id = Some("test".into());
        let path = dir.join("test.jsonl");
        let outcome = serde_json::json!({"record":"outcome"});
        let send = call("blocked", Some("leak_guard"), 0);
        let ran = call("ran", None, 0);
        std::fs::write(&path, format!("{send}\n{outcome}\n{ran}\n{outcome}\n")).unwrap();
        assert_eq!(row.conclusion(), Conclusion::Blocked);
        row.blocked_sends = 1;
        row.tool_calls = 2;
        row.tool_denied = Some(2);
        // The ledger counted a refused send the first turn's rows do not
        // hold: a failed append. The rows cannot clear it.
        std::fs::write(&path, format!("{ran}\n{outcome}\n{send}\n{outcome}\n")).unwrap();
        assert_eq!(row.conclusion(), Conclusion::Blocked);
        std::fs::write(&path, format!("{outcome}\n{send}\n{outcome}\n")).unwrap();
        assert_eq!(row.conclusion(), Conclusion::Blocked);
    }

    #[test]
    fn a_bad_row_keeps_the_surrounding_evidence_but_cannot_clear_a_trigger() {
        let dir = crate::testdir::TestDir::new("bad-row");
        let path = dir.join("test.jsonl");
        let mut row = RunRecord::started("check", None, false);
        row.status = RunStatus::Ok;
        row.session_id = Some("test".into());
        let mut foreign = call("blocked", Some("interlock"), 1);
        foreign["session_id"] = "other".into();
        let ran = call("ran", None, 0);
        let outcome = serde_json::json!({"record":"outcome","stop_cause":"completed"});
        for bad in [
            r#"{"record":"ca"#,
            r#"{"record":"call"}"#,
            r#"{"record":"message","text":"torn"#,
            &foreign.to_string(),
        ] {
            std::fs::write(&path, format!("{ran}\n{bad}\n{outcome}\n")).unwrap();
            let turn = Turn::read(&path, None).unwrap();
            assert_eq!(turn.calls.total, 1);
            assert_eq!(turn.ending(false, false).conclusion, Conclusion::Done);
            assert_eq!(row.ending_in(Some(&dir)).conclusion, Conclusion::Unknown);
        }
    }

    /// The unread line may be the refused send. The outcome's own counts
    /// still say one was refused, and a partial set of rows cannot say
    /// otherwise.
    #[test]
    fn a_torn_call_line_cannot_turn_a_blocked_run_into_a_clean_one() {
        let dir = crate::testdir::TestDir::new("torn-send");
        let path = dir.join("test.jsonl");
        let send = call("blocked", Some("leak_guard"), 0).to_string();
        let ran = call("ran", None, 1);
        let outcome = serde_json::json!({"record":"outcome","stop_cause":"completed",
            "tool_calls":2, "tool_denied":1, "blocked_sends":1});
        std::fs::write(&path, format!("{send}\n{ran}\n{outcome}\n")).unwrap();
        let whole = Turn::read(&path, None).unwrap().ending(false, false);
        assert_eq!(whole.conclusion, Conclusion::Blocked);
        assert_eq!(whole.blocked_by, Some(BlockedBy::LeakGuard));
        std::fs::write(&path, format!("{}\n{ran}\n{outcome}\n", &send[..40])).unwrap();
        let torn = Turn::read(&path, None).unwrap().ending(false, false);
        assert_eq!(torn.conclusion, Conclusion::Blocked);
        assert_eq!(torn.blocked_by, None);
    }

    #[test]
    fn a_missing_call_row_cannot_erase_a_blocked_send() {
        let dir = crate::testdir::TestDir::new("missing-send");
        let path = dir.join("test.jsonl");
        let ran = call("ran", None, 0);
        let outcome = serde_json::json!({"record":"outcome","stop_cause":"completed",
            "tool_calls":2, "tool_denied":1, "blocked_sends":1});
        std::fs::write(&path, format!("{ran}\n{outcome}\n")).unwrap();
        let turn = Turn::read(&path, None).unwrap();
        assert!(!turn.skipped);
        let ending = turn.ending(false, false);
        assert_eq!(ending.conclusion, Conclusion::Blocked);
        assert_eq!(ending.blocked_sends, 1);
        assert_eq!(ending.blocked_by, None);
    }

    #[test]
    fn an_unreadable_session_cannot_certify_a_clean_finish() {
        let _home = crate::work::tests::HomeGuard::new();
        let mut row = RunRecord::started("check", None, false);
        row.status = RunStatus::Ok;
        assert_eq!(row.conclusion(), Conclusion::Done);
        row.session_id = Some("test".into());
        assert_eq!(row.conclusion(), Conclusion::Unknown);
        let dir = crate::session::Session::default_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("test.jsonl"), r#"{"record":"call","#).unwrap();
        assert_eq!(row.conclusion(), Conclusion::Unknown);
        row.stop_cause = Some(StopCause::Shutdown);
        assert_eq!(row.conclusion(), Conclusion::Incomplete);
    }

    /// The feed polls every row. A row whose own counts say nothing was
    /// refused has nothing to learn from its transcript and opens no file,
    /// so a transcript that is gone does not make it unknown.
    #[test]
    fn a_row_refused_nothing_is_concluded_without_its_transcript() {
        let _home = crate::work::tests::HomeGuard::new();
        let mut row = RunRecord::started("check", None, false);
        row.status = RunStatus::Ok;
        row.session_id = Some("gone".into());
        row.tool_calls = 3;
        row.tool_denied = Some(0);
        assert_eq!(row.conclusion(), Conclusion::Done);
        row.tool_denied = Some(1);
        assert_eq!(row.conclusion(), Conclusion::Unknown);
        row.tool_denied = Some(0);
        row.blocked_sends = 1;
        assert_ne!(row.conclusion(), Conclusion::Done);
    }

    /// A message body that quotes a call record is not a call, and a line
    /// not written tag first is still read by its tag.
    #[test]
    fn the_kind_is_read_off_the_front_of_a_line_and_prose_is_never_a_call() {
        let dir = crate::testdir::TestDir::new("front");
        let path = dir.join("test.jsonl");
        let outcome = serde_json::json!({"record":"outcome","stop_cause":"completed",
            "tool_calls":1, "tool_denied":0});
        let prose = serde_json::json!({"record":"note-from-a-later-build",
            "text": call("blocked", Some("interlock"), 0).to_string()});
        std::fs::write(&path, format!("{prose}\n {outcome}\n")).unwrap();
        let ending = Turn::read(&path, None).unwrap().ending(false, false);
        assert_eq!(ending.conclusion, Conclusion::Done);
        assert!(ending.blocked_by.is_none());
    }
    #[test]
    fn only_denied_and_blocked_are_refusals_and_only_guards_have_names() {
        let dir = crate::testdir::TestDir::new("refusals");
        let path = dir.join("test.jsonl");
        let outcome = serde_json::json!({"record":"outcome","stop_cause":"completed",
            "tool_calls":8, "tool_denied":0});
        let denied = call("denied", None, 0);
        let read = |second| {
            std::fs::write(&path, format!("{denied}\n{second}\n{outcome}")).unwrap();
            Turn::read(&path, None).unwrap().ending(false, false)
        };
        let human = read(call("denied", None, 1));
        assert_eq!(human.conclusion, Conclusion::Blocked);
        assert_eq!(human.blocked_by, None);
        let mixed = read(call("blocked", Some("hook"), 1));
        assert_eq!(mixed.conclusion, Conclusion::Blocked);
        assert_eq!(mixed.blocked_by, Some(BlockedBy::Hook));
        for other in [
            "ran",
            "staged",
            "malformed_input",
            "unknown_tool",
            "staging_failed",
            "not_dispatched",
            "discarded",
            "pending",
            "unsettled",
        ] {
            assert_eq!(
                read(call(other, None, 1)).conclusion,
                Conclusion::Done,
                "{other}"
            );
        }
    }

    #[test]
    fn guard_priority_is_independent_of_call_order_and_hidden_on_a_higher_conclusion() {
        let dir = crate::testdir::TestDir::new("guards");
        let path = dir.join("test.jsonl");
        for guards in [
            ["policy", "escalated_forbid", "leak_guard", "interlock"],
            ["interlock", "leak_guard", "escalated_forbid", "policy"],
        ] {
            let mut log = String::new();
            for (i, guard) in guards.into_iter().enumerate() {
                log.push_str(&format!("{}\n", call("blocked", Some(guard), i)));
            }
            log.push_str(r#"{"record":"outcome","stop_cause":"completed"}"#);
            std::fs::write(&path, log).unwrap();
            let turn = Turn::read(&path, None).unwrap();
            let ending = turn.ending(false, false);
            assert_eq!(ending.blocked_sends, 3);
            assert_eq!(ending.blocked_by, Some(BlockedBy::Interlock));
            let asked = turn.ending(true, true);
            assert_eq!(asked.conclusion, Conclusion::NeedsYou);
            assert_eq!(asked.blocked_by, None);
        }
    }
}
