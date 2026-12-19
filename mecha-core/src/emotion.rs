//! Interpret recorded conditions only at read time. No session type
//! contains an emotion, so changing the interpretation needs no migration.

use crate::planning::{StepFeedback, Verification};
use crate::session::call::{BlockedBy, Call, Disposition, RepeatRung};
use crate::session::RunErrorClass;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    CallFailed,
    CallMalformed,
    CallUnknownTool,
    CallBlocked(BlockedBy),
    CallDenied,
    StagingFailed,
    RunError(RunErrorClass),
    Repeat(RepeatRung),
    ForecastMiss,
    CheckFailed,
}

impl Condition {
    /// Count a condition once regardless of which guard, error or rung it names.
    pub fn name(self) -> &'static str {
        match self {
            Self::CallFailed => "call_failed",
            Self::CallMalformed => "call_malformed",
            Self::CallUnknownTool => "call_unknown_tool",
            Self::CallBlocked(_) => "call_blocked",
            Self::CallDenied => "call_denied",
            Self::StagingFailed => "staging_failed",
            Self::RunError(_) => "run_error",
            Self::Repeat(_) => "repeat",
            Self::ForecastMiss => "forecast_miss",
            Self::CheckFailed => "check_failed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expectation {
    Default,
    PlanStep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    Worse,
    Better,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Emotion {
    Surprise,
    Disappointment,
    Guilt,
    Regret,
    Boredom,
    GoalDrift,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub condition: Condition,
    pub expectation: Option<Expectation>,
    pub sign: Option<Sign>,
    pub run_id: Option<String>,
    pub batch: Option<usize>,
}

impl Reading {
    /// Only a live adverse surprise or a repeat warrants a wait. A run
    /// error is observed after the loop has already given up its turn.
    pub fn warrants_control(&self) -> bool {
        match self.condition {
            Condition::RunError(_) => false,
            Condition::Repeat(_) => true,
            _ => self.sign == Some(Sign::Worse),
        }
    }

    /// Surprise is prediction error in either direction. Disappointment is
    /// the negative part. Guilt requires letting someone down, evidenced
    /// here only by a person's denial. Boredom is stalled progress.
    /// Regret (a better action recognized in hindsight) and goal drift
    /// (work no longer serving the goal) have no detector.
    pub fn emotions(&self) -> &'static [Emotion] {
        use Emotion::*;
        match self.condition {
            Condition::Repeat(_) => &[Boredom],
            Condition::CallDenied => &[Surprise, Disappointment, Guilt],
            Condition::ForecastMiss if self.sign != Some(Sign::Worse) => &[Surprise],
            // Named one by one: a condition added later has to be given
            // its reading here, and cannot inherit this one unnoticed.
            Condition::CallFailed
            | Condition::CallMalformed
            | Condition::CallUnknownTool
            | Condition::CallBlocked(_)
            | Condition::StagingFailed
            | Condition::RunError(_)
            | Condition::ForecastMiss
            | Condition::CheckFailed => &[Surprise, Disappointment],
        }
    }

    fn new(condition: Condition) -> Self {
        use Condition::*;
        let (expectation, sign) = match condition {
            Repeat(_) => (None, None),
            ForecastMiss => (Some(Expectation::PlanStep), None),
            CheckFailed => (Some(Expectation::PlanStep), Some(Sign::Worse)),
            CallFailed | CallMalformed | CallUnknownTool | CallBlocked(_) | CallDenied
            | StagingFailed | RunError(_) => (Some(Expectation::Default), Some(Sign::Worse)),
        };
        Self {
            condition,
            expectation,
            sign,
            run_id: None,
            batch: None,
        }
    }

    fn at(mut self, run_id: &str, batch: usize) -> Self {
        self.run_id = Some(run_id.to_owned());
        self.batch = Some(batch);
        self
    }

    /// Only model calls have a reading. A harness check has its own
    /// verdict in step feedback. Unresolved calls stay in the call counts
    /// until the report's late-result join settles them.
    pub fn call(call: &Call) -> Option<Self> {
        if call.harness {
            return None;
        }
        let condition = match call.disposition {
            Disposition::Ran if call.is_error => Condition::CallFailed,
            Disposition::MalformedInput => Condition::CallMalformed,
            Disposition::UnknownTool => Condition::CallUnknownTool,
            Disposition::Blocked => {
                Condition::CallBlocked(call.blocked_by.unwrap_or(BlockedBy::Unknown))
            }
            Disposition::Denied => Condition::CallDenied,
            Disposition::StagingFailed => Condition::StagingFailed,
            Disposition::Ran
            | Disposition::Staged
            | Disposition::NotDispatched
            | Disposition::Pending
            | Disposition::Discarded
            | Disposition::Unsettled
            | Disposition::Unknown => return None,
        };
        Some(Self::new(condition).at(&call.run_id, call.batch))
    }

    pub(crate) fn late_failure(run_id: &str, batch: usize) -> Self {
        Self::new(Condition::CallFailed).at(run_id, batch)
    }

    pub fn run_error(class: RunErrorClass) -> Self {
        Self::new(Condition::RunError(class))
    }

    pub fn repeat(run_id: &str, batch: usize, rung: RepeatRung) -> Self {
        Self::new(Condition::Repeat(rung)).at(run_id, batch)
    }

    /// A measured difference in either direction is surprising. The
    /// existing plan statistic uses a stricter threshold for learning
    /// from large overruns. An unmeasured step establishes no miss.
    pub fn step(step: &StepFeedback) -> impl Iterator<Item = Self> + '_ {
        let forecast = step
            .expected_calls
            .zip(step.actual_calls)
            .filter(|(expected, actual)| expected != actual)
            .map(|(expected, actual)| {
                let mut reading = Self::new(Condition::ForecastMiss);
                reading.sign = Some(if actual > expected {
                    Sign::Worse
                } else {
                    Sign::Better
                });
                reading
            });
        let check =
            (step.verification == Verification::Failed).then(|| Self::new(Condition::CheckFailed));
        [forecast, check]
            .into_iter()
            .flatten()
            .filter(move |_| step.criterion.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn conditions_have_one_interpretation() {
        use Condition::*;
        use Emotion::*;
        use Expectation::*;
        use Sign::*;
        let negative: &[Emotion] = &[Surprise, Disappointment];
        let worse = Some(Worse);
        for (condition, expectation, sign, emotions) in [
            (CallFailed, Some(Default), worse, negative),
            (CallMalformed, Some(Default), worse, negative),
            (CallUnknownTool, Some(Default), worse, negative),
            (
                CallBlocked(BlockedBy::Policy),
                Some(Default),
                worse,
                negative,
            ),
            (
                CallDenied,
                Some(Default),
                worse,
                &[Surprise, Disappointment, Guilt],
            ),
            (StagingFailed, Some(Default), worse, negative),
            (
                RunError(RunErrorClass::Other),
                Some(Default),
                worse,
                negative,
            ),
            (ForecastMiss, Some(PlanStep), worse, negative),
            (ForecastMiss, Some(PlanStep), Some(Better), &[Surprise]),
            (ForecastMiss, Some(PlanStep), None, &[Surprise]),
            (CheckFailed, Some(PlanStep), worse, negative),
            (Repeat(RepeatRung::Other), None, None, &[Boredom]),
        ] {
            let reading = match (condition, sign) {
                (ForecastMiss, Some(direction)) => {
                    let actual = if direction == Worse { 3 } else { 1 };
                    let step = serde_json::from_value(json!({"step":"test","expected_calls":2,
                        "actual_calls":actual,"verification":"passed"}))
                    .unwrap();
                    let reading = Reading::step(&step).next().unwrap();
                    reading
                }
                _ => Reading::new(condition),
            };
            assert_eq!(reading.condition, condition);
            assert_eq!(
                (reading.expectation, reading.sign),
                (expectation, sign),
                "{condition:?}"
            );
            assert_eq!(reading.emotions(), emotions, "{condition:?}");
        }
    }
}
