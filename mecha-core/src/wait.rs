//! A board task can stop until a date, a task completion or a changed reading.
//! Only serve checks waits. The workflow lock serializes claims and the
//! question lock comes first, as it does when answering a task question.

mod outreach;
mod reminder;
mod reply;
pub(crate) use outreach::people_line;
use outreach::Outreach;
pub use reminder::Reminder;
use reminder::REMIND;
pub use reply::pointer as valid_mail_pointer;
pub use reply::{Arrival, Arrivals, MailRoute, Reply, ARRIVALS};

use crate::agent::Taint;
use crate::notification::{Notification, Source, StartedBy};
use crate::questions::{Question, QuestionKind, QuestionStore, Resume};
use crate::workflow::{Workflow, WorkflowStore};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// What one program may take.
pub const CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// What the process around a timed check may take: the program, and before
/// it the config, the servers it needs and the interpreter's preflight. With
/// one clock for both, a slow sign-in read as a broken program.
pub const CHECK_CHILD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
pub const PROGRAM_BYTES: usize = 8192;
const CHECK_INTERVAL: Duration = Duration::minutes(5);

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Empty,
    NotText,
    TooLong,
    Program,
    Limit,
    Timeout,
    LocalRead,
    Provider,
    CodeOff,
    WorkspaceMoved,
    PageBlocked,
    PageFetch,
    PageMoved,
    PageLarge,
    PageType,
    PageEmpty,
    PageStatus,
    #[serde(other)]
    Unavailable,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for Failure {}

impl Failure {
    pub fn reason(self) -> &'static str {
        match self {
            Self::PageBlocked => "The web address could not be resolved or is blocked.",
            Self::PageFetch => "The web page could not be read completely.",
            Self::PageMoved => "The page has moved. Open the address in a browser and use the address it ends at.",
            Self::PageLarge => "The page is larger than 2 MiB.",
            Self::PageType => "The website returned a non-text response.",
            Self::PageEmpty => "The program returned no text and the page had no readable text. It may need JavaScript.",
            Self::PageStatus => "The website returned an unsuccessful status.",
            Self::CodeOff => "Code mode is off.",
            Self::WorkspaceMoved => "Check workspace moved or is unavailable.",
            Self::Empty => "The check returned no text. End with a nonempty string expression.",
            Self::NotText => "The check must end with a string expression.",
            Self::TooLong => "The check returned more than 2000 characters.",
            Self::Program => "The program raised an exception.",
            Self::Limit => "The interpreter stopped the program at a resource limit.",
            Self::Timeout => "The check exceeded 30 seconds.",
            Self::LocalRead => "A file could not be read. A check makes at most eight reads, each of a file from its start, and holds 1 MiB in all.",
            Self::Provider => "A server refused a read or gave only part of an answer, or the check passed its limit of eight reads and 1 MiB.",
            Self::Unavailable => "The interpreter or a required read was unavailable.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub text: String,
    #[serde(
        default = "crate::agent::unknown_taint",
        deserialize_with = "crate::agent::StoredTaint::deserialize"
    )]
    pub taint: Taint,
    pub tools: Vec<String>,
}

pub type CheckOutcome = Result<Reading, Failure>;

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Sample {
    Arrivals(Arrivals),
    Outreach(BTreeMap<String, Result<Arrivals, Failure>>),
    Check(Reading),
}
pub type PollOutcome = Result<Sample, Failure>;

/// Room for a week of events or a page of rows, one line each. At 512 the
/// local model returned a hash of them, which told the owner nothing.
pub const RESULT_CHARS: usize = 2000;

pub(crate) fn result_text(text: &str) -> Result<&str, Failure> {
    if text.chars().nth(RESULT_CHARS).is_some() {
        return Err(Failure::TooLong);
    }
    let text = text.trim();
    if text.is_empty() {
        return Err(Failure::Empty);
    }
    Ok(text)
}

const MAX_DAYS: i64 = 90;
pub(crate) const MAX_MINUTES: i64 = MAX_DAYS * 24 * 60;
const MAX_WAKES: u8 = 5;
const MAX_REFUSALS: u8 = 10;
const CLAIM_TIMEOUT: Duration = Duration::minutes(5);
const PROBLEM_CHECKS: u8 = 3;
const CONTINUE: &str = "Go on";
const KEEP: &str = "Keep waiting";
const GO: &str = "Go on without it";
const STOP: &str = "Stop";
pub const WAKE_STEM: &str = "From the harness, continuing a task after a wait.";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Date,
    Task,
    Reply,
    Check,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Waiting,
    Fired,
    Expired,
    Cancelled,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum TargetProblem {
    Dropped,
    Missing,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResultOfCheck {
    NotYet,
    Fired,
    #[serde(other)]
    CannotCheck,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Check {
    pub at: DateTime<Utc>,
    pub result: ResultOfCheck,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Wait {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<Reply>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    outreach: Vec<Outreach>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    targets: Vec<String>,
    pub id: String,
    pub kind: Kind,
    pub what: String,
    pub then: String,
    pub since: DateTime<Utc>,
    pub deadline: DateTime<Utc>,
    pub session: String,
    #[serde(
        default = "crate::agent::unknown_taint",
        deserialize_with = "crate::agent::StoredTaint::deserialize"
    )]
    pub taint: Taint,
    pub state: State,
    pub checked: Option<Check>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<Failure>,
    #[serde(flatten)]
    pub(crate) reach: CheckReach,
    #[serde(skip_serializing_if = "Option::is_none")]
    polling: Option<Poll>,
    question: Option<String>,
    #[serde(default)]
    go_ahead: bool,
    /// Once seen, a completion still counts if the board changes while
    /// starts are paused or a background seat is unavailable.
    #[serde(default)]
    observed: bool,
    // A successor wait inherits the number of automatic starts.
    #[serde(default)]
    wakes: u8,
    last_wake: Option<DateTime<Utc>>,
    // A different token on every attempt. Late refusals cannot undo a
    // later claim, even if the task and wait ids are still the same.
    claim: Option<String>,
    claimed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    refusals: u8,
    problem: Option<TargetProblem>,
    #[serde(default)]
    problem_checks: u8,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    kind: Kind,
    then: String,
    deadline: Option<DateTime<Utc>>,
    // One field for each kind, named for what goes in it. They were one
    // field, `what`, and on 2026-12-22 the first live run put a description
    // there seven times where a date wait wanted a time.
    at: Option<String>,
    after_minutes: Option<i64>,
    task: Option<String>,
    watching: Option<String>,
    program: Option<String>,
    draft: Option<String>,
    from: Option<String>,
    working_days: Option<u64>,
}

impl Request {
    /// The field this kind is about. Each refusal names the field, so the
    /// model knows which one to change.
    fn subject(&mut self) -> Result<String> {
        let given = [
            ("at", self.at.is_some()),
            ("task", self.task.is_some()),
            ("watching", self.watching.is_some()),
            ("program", self.program.is_some()),
            ("draft", self.draft.is_some()),
            ("from", self.from.is_some()),
        ];
        let wanted: &[&str] = match self.kind {
            Kind::Date => &["at"],
            Kind::Task => &["task"],
            Kind::Check => &["watching", "program"],
            Kind::Reply => &["draft", "from"],
            Kind::Unknown => anyhow::bail!("Use a listed kind."),
        };
        for (name, there) in given {
            let wants = wanted.contains(&name);
            ensure!(there || !wants, "This kind of wait needs `{name}`.");
            ensure!(wants || !there, "This kind of wait takes no `{name}`.");
        }
        // A reply counts from the day the owner sends the mail, so it takes
        // a number of days and no moment.
        let reply = self.kind == Kind::Reply;
        ensure!(
            reply || self.working_days.is_none(),
            "Only a reply takes `working_days`."
        );
        ensure!(
            !reply || self.deadline.is_none(),
            "A reply takes `working_days` and no `deadline`."
        );
        let subject = match self.kind {
            Kind::Date => self.at.take(),
            Kind::Task => self.task.take(),
            Kind::Reply => self.draft.take(),
            _ => self.watching.take(),
        };
        subject.context("Missing subject")
    }
}

impl Wait {
    pub(crate) fn parse(
        input: Value,
        task: &str,
        session: &str,
        taint: Taint,
        now: DateTime<impl chrono::TimeZone>,
    ) -> Result<Self> {
        // Models fill unused fields with null, which counts as not given.
        let mut request: Request = serde_json::from_value(input)?;
        if request.kind == Kind::Date {
            ensure!(
                request.at.is_some() != request.after_minutes.is_some(),
                "A date needs exactly one of `at` and `after_minutes`."
            );
        }
        if let Some(minutes) = request.after_minutes {
            ensure!(
                request.kind == Kind::Date,
                "Only a date takes `after_minutes`."
            );
            ensure!(
                (1..=MAX_MINUTES).contains(&minutes),
                "`after_minutes` must be 1 to {MAX_MINUTES} whole minutes."
            );
            // Add elapsed time first so the offset belongs to the wake instant.
            let wake = now.to_utc() + Duration::minutes(minutes);
            request.at = Some(
                wake.with_timezone(&now.timezone())
                    .fixed_offset()
                    .to_rfc3339(),
            );
        }
        let now = now.to_utc();
        let what = request.subject()?;
        let Request {
            kind,
            program,
            then,
            deadline,
            from,
            working_days,
            ..
        } = request;
        let reply = (kind == Kind::Reply)
            .then(|| {
                ensure!(
                    crate::outbox::is_item_id(&what),
                    "`draft` must be the id the staging result gave."
                );
                Reply::new(from, working_days)
            })
            .transpose()?;
        let at = (kind == Kind::Date)
            .then(|| {
                what.parse::<DateTime<chrono::FixedOffset>>()
                    .with_context(|| {
                        format!(
                            "`at` must be only a time, like {}. It was {:?}.",
                            (now + Duration::hours(1)).format("%Y-%m-%dT%H:%M:%SZ"),
                            what.chars().take(80).collect::<String>()
                        )
                    })
            })
            .transpose()?;
        // A date is its own deadline.
        // Named for the field that was given: a date is refused as `at`.
        let limit = if deadline.is_some() { "deadline" } else { "at" };
        let deadline = match (&reply, deadline.or_else(|| at.map(|time| time.to_utc()))) {
            // Older readers require a deadline. They read the kind as
            // unknown and must not ask while the draft is pending.
            (Some(_), _) => "9999-12-31T00:00:00Z".parse()?,
            (None, given) => given.context("This kind of wait needs `deadline`.")?,
        };
        ensure!(
            reply.is_some() || deadline > now && deadline <= now + Duration::days(MAX_DAYS),
            "`{limit}` must be in the next {MAX_DAYS} days."
        );
        ensure!(
            !then.trim().is_empty()
                && then.chars().count() <= 300
                && !then.chars().any(char::is_control),
            "`then` must be one line of 1 to 300 characters."
        );
        let mut wait = Self {
            reply,
            outreach: vec![],
            targets: vec![],
            reach: CheckReach::default(),
            polling: None,
            program,
            baseline: None,
            changed: None,
            failure: None,

            id: uuid::Uuid::new_v4().to_string(),
            kind,
            what,
            then,
            since: now,
            deadline,
            session: session.into(),
            taint,
            state: State::Waiting,
            checked: None,
            question: None,
            go_ahead: false,
            observed: false,
            wakes: 0,
            last_wake: None,
            claim: None,
            claimed_at: None,
            refusals: 0,
            problem: None,
            problem_checks: 0,
        };
        match kind {
            Kind::Reply => {}
            Kind::Date => {
                let at = at.context("Missing time")?;
                ensure!(
                    at > now && at <= deadline,
                    "`at` must be in the future and no later than `deadline`."
                );
                wait.what = at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            }
            Kind::Task => ensure!(
                task != wait.what
                    && !wait.what.is_empty()
                    && wait.what.len() <= 128
                    && wait
                        .what
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
                "`task` must be the id of another board task, like task-1a2b3c4d."
            ),
            Kind::Check => {
                validate_check(&wait.what, wait.program.as_deref().unwrap_or_default())?;
            }
            Kind::Unknown => anyhow::bail!("Use a listed wait kind."),
        }
        Ok(wait)
    }

    fn valid_program(&self) -> Option<&str> {
        self.program
            .as_deref()
            .filter(|s| s.len() <= PROGRAM_BYTES && !s.trim().is_empty())
    }

    pub(crate) fn check_program(&self) -> Result<&str, Failure> {
        result_text(self.baseline.as_deref().ok_or(Failure::Unavailable)?)?;
        self.valid_program().ok_or(Failure::Unavailable)
    }

    /// A launch optimization only. The live registry and gate still decide
    /// each call, even if a name appeared in a string or a comment.
    pub fn needed_servers(&self) -> Result<BTreeSet<&str>, Failure> {
        if self.kind == Kind::Reply {
            if self.planned() {
                return Ok(self
                    .outreach
                    .iter()
                    .filter(|e| e.poll())
                    .map(|e| e.reply.server.as_str())
                    .collect());
            }
            let r = self
                .reply
                .as_ref()
                .filter(|r| r.watching())
                .ok_or(Failure::Unavailable)?;
            return Ok(BTreeSet::from([r.server.as_str()]));
        }
        let program = self.check_program()?;
        Ok(self.reach.needed_servers(program))
    }

    pub(crate) fn set_baseline(&mut self, reading: Reading) {
        self.taint.merge(reading.taint);
        self.baseline = Some(reading.text);
        self.reach.check_tools = reading.tools;
        self.checked = Some(Check {
            at: self.since,
            result: ResultOfCheck::NotYet,
        });
    }

    fn sample(&mut self, outcome: CheckOutcome, now: DateTime<Utc>) {
        let result = match outcome.and_then(|r| {
            self.taint.merge(r.taint);
            let baseline = result_text(self.baseline.as_deref().ok_or(Failure::Unavailable)?)?;
            let text = result_text(&r.text)?;
            Ok((text != baseline).then(|| text.to_owned()))
        }) {
            Ok(changed) => {
                self.problem_checks = 0;
                self.failure = None;
                self.changed = changed;
                self.observed = self.changed.is_some();
                if self.observed {
                    ResultOfCheck::Fired
                } else {
                    ResultOfCheck::NotYet
                }
            }
            Err(failure) => {
                self.failure = Some(failure);
                self.problem_checks = self.problem_checks.saturating_add(1);
                ResultOfCheck::CannotCheck
            }
        };
        self.checked = Some(Check { at: now, result });
    }

    pub fn due_at(&self) -> Option<DateTime<Utc>> {
        ((self.kind == Kind::Check
            || self.kind == Kind::Reply
                && (self.reply.as_ref().is_some_and(Reply::watching)
                    || self.outreach.iter().any(|e| e.silent())))
            && self.open()
            && !self.observed
            && !self.go_ahead)
            .then(|| {
                self.polling
                    .as_ref()
                    .map(|p| p.at)
                    .or_else(|| self.checked.as_ref().map(|c| c.at))
                    .unwrap_or(self.since)
                    + CHECK_INTERVAL
            })
    }

    pub fn needs_check(&self) -> bool {
        self.open()
            || (self.state == State::Fired && self.claim.is_some())
            || self.has_other()
            || (self.state == State::Cancelled && self.question.is_some())
    }

    pub fn owns_claim(&self, session: &str, token: &str) -> bool {
        self.state == State::Fired
            && self.claim.as_deref() == Some(token)
            && self.session == session
    }

    pub fn open(&self) -> bool {
        matches!(self.state, State::Waiting | State::Expired)
    }

    /// A manual Start can also overtake an observed event held by Pause all.
    pub fn start_notice(&self) -> Option<&'static str> {
        self.open().then_some(if self.observed {
            "The owner started this task after the event, so the wait has ended and you may set another."
        } else {
            "The owner started this task before the event, so the wait has ended and you may set another."
        })
    }

    fn event(&self) -> String {
        if self.planned() {
            return "answers to the approved requests".into();
        }
        match self.kind {
            Kind::Reply => self.reply.as_ref().map_or_else(
                || "an unknown mail reply".into(),
                |r| format!("a reply from {}", r.from),
            ),
            Kind::Date => self.what.clone(),
            Kind::Check => "a change in a check mecha wrote".into(),
            Kind::Task => format!("task {} to finish", self.what),
            Kind::Unknown => "an event this version cannot check".into(),
        }
    }

    pub fn line(&self) -> String {
        if self.open() {
            if let Some(line) = self.people() {
                return line;
            }
            if self.planned() {
                return "Going on without an answer.".into();
            }
        }
        let check = self.checked.as_ref().map_or_else(
            || "unchecked".into(),
            |c| {
                let result = match c.result {
                    ResultOfCheck::NotYet => "not yet",
                    ResultOfCheck::CannotCheck => "cannot check",
                    ResultOfCheck::Fired => "fired",
                };
                format!("{result} at {}", stamp(c.at))
            },
        );
        let state = match self.state {
            State::Waiting => "Waiting",
            State::Expired => "Expired",
            State::Fired => "Fired",
            State::Cancelled => "Cancelled",
            State::Unknown => "Unknown",
        };
        let kind = match self.kind {
            Kind::Reply => {
                let Some(r) = &self.reply else {
                    return "Cannot check this reply.".into();
                };
                let link = format!("mecha outbox show {}", self.what);
                if r.rejected() {
                    return format!("Draft rejected. The task is back with you ({link}).");
                }
                if r.awaiting_send() && self.open() {
                    let problem = r.problem().unwrap_or("");
                    return format!(
                        "Waiting for you to send the mail to {} ({link}). {problem}",
                        r.from
                    )
                    .trim_end()
                    .into();
                }
                if let Some(problem) = r.problem() {
                    return format!("{} ({}). {problem}", self.event(), link);
                }
                let label = if self.open() { "Waiting" } else { state };
                return format!(
                    "{label} for {} since {}, asks you {}, {check} ({link})",
                    self.event(),
                    stamp(self.since),
                    stamp(self.deadline)
                );
            }
            Kind::Date => "date",
            Kind::Check => {
                return format!(
                    "{state} for a check mecha wrote to change since {}, deadline {}, {check}",
                    stamp(self.since),
                    stamp(self.deadline)
                )
            }
            Kind::Task => "task",
            Kind::Unknown => "unknown",
        };
        format!(
            "{state} for {kind} {} since {}, deadline {}, {check}",
            self.what,
            stamp(self.since),
            stamp(self.deadline)
        )
    }

    fn clear_claim(&mut self) {
        self.claim = None;
        self.claimed_at = None;
    }

    fn check(&mut self, now: DateTime<Utc>, board: &Value) -> ResultOfCheck {
        use ResultOfCheck::*;
        match self.kind {
            Kind::Date => match self.what.parse::<DateTime<Utc>>() {
                Ok(at) if now >= at => Fired,
                Ok(_) => NotYet,
                Err(_) => CannotCheck,
            },
            Kind::Task => self.check_task(board),
            Kind::Check | Kind::Reply | Kind::Unknown => CannotCheck,
        }
    }

    fn check_task(&mut self, board: &Value) -> ResultOfCheck {
        use ResultOfCheck::*;
        let (result, problem) = match status(board, &self.what) {
            Some("done") => (Fired, None),
            Some("dropped") => (NotYet, Some(TargetProblem::Dropped)),
            Some(_) => (NotYet, None),
            None if absent_from_complete_board(board, &self.what) => {
                (CannotCheck, Some(TargetProblem::Missing))
            }
            // A failed read or ambiguous row supplies no evidence either way.
            None => return CannotCheck,
        };
        // Remember why we asked until the owner decides or the event fires.
        if self.question.is_none() || self.problem_checks < PROBLEM_CHECKS {
            if self.problem != problem {
                self.problem_checks = 0;
                self.problem = problem;
            }
            if problem.is_some() {
                self.problem_checks = self.problem_checks.saturating_add(1);
            }
        }
        result
    }

    /// Build the harness turn and arm the conversation before any model call.
    pub fn opening(&self, taint: &mut Taint) -> String {
        taint.merge(self.taint);
        if self.kind == Kind::Reply {
            taint.merge(crate::agent::unknown_taint())
        }
        let event = if self.go_ahead && !self.observed {
            if self.kind == Kind::Reply
                && self
                    .checked
                    .as_ref()
                    .is_some_and(|c| c.result == ResultOfCheck::NotYet)
            {
                "No reply from that address at the last check. The owner chose to go on without it."
            } else if self.kind == Kind::Reply
                || self
                    .checked
                    .as_ref()
                    .is_some_and(|c| c.result == ResultOfCheck::CannotCheck)
            {
                "The event could not be checked. The owner chose to go on without confirmation."
            } else {
                "The event did not happen. The owner chose to go on without it."
            }
        } else {
            "The event happened."
        };
        let change = if self.kind == Kind::Reply && self.observed {
            self.reply_opening()
        } else if self.kind == Kind::Check && self.observed {
            changed_results(&self.id, self.baseline.as_deref(), self.changed.as_deref())
        } else {
            String::new()
        };
        format!("{WAKE_STEM} You began waiting for {} at {}. {event}{change} The owner is away. Your own earlier words about what to do next were {}.\n{}",
            self.event(), stamp(self.since), serde_json::json!(self.then), crate::agent::UNATTENDED_TERMS)
    }

    fn question(&self, id: &str, task: &str, now: DateTime<Utc>) -> Question {
        let failed;
        let reason = if self.refusals >= MAX_REFUSALS {
            if self.observed {
                "The event happened, but the task could not be continued after ten attempts."
            } else if self.go_ahead {
                "You chose to go on, but the task could not be continued after ten attempts."
            } else {
                "The task could not be continued after ten attempts."
            }
        } else if self.wakes >= self.wake_limit() && self.observed {
            failed = format!(
                "The event happened. The task has resumed {} times without your input.",
                self.wakes
            );
            &failed
        } else if let Some(r) = &self.reply {
            failed = r.reason(self, now);
            &failed
        } else if self.kind == Kind::Check
            && self.failure.is_some()
            // One failed sample is not why the owner is asked at a deadline.
            && (self.problem_checks >= PROBLEM_CHECKS || now < self.deadline)
        {
            let when = if self.problem_checks >= PROBLEM_CHECKS {
                "I could not run the check successfully three times in a row."
            } else {
                "I could not check for a change."
            };
            failed = format!(
                "{when} {}",
                self.failure.unwrap_or(Failure::Unavailable).reason()
            );
            &failed
        } else if self.kind == Kind::Check && now < self.deadline && self.question.is_some() {
            "The check failed three times earlier and has since recovered."
        } else if self.problem_checks >= PROBLEM_CHECKS
            && self.problem == Some(TargetProblem::Dropped)
        {
            "The other task was marked dropped on three checks."
        } else if self.problem_checks >= PROBLEM_CHECKS
            && self.problem == Some(TargetProblem::Missing)
        {
            "The other task was missing from the board on three checks. I cannot check whether it finished."
        } else if self
            .checked
            .as_ref()
            .is_some_and(|c| c.result == ResultOfCheck::CannotCheck)
        {
            "The deadline passed. I cannot check this event."
        } else {
            "The deadline passed."
        };
        let mut q = Question {
            id: id.into(),
            kind: QuestionKind::Wait,
            status: crate::questions::OPEN.into(),
            question: if self.reply.is_some() {
                format!(
                    "{} What should happen next?",
                    format!("{} {reason}", self.line()).trim_end()
                )
            } else {
                format!(
                    "This task has waited for {} since {}. {reason} What should happen next?",
                    self.event(),
                    stamp(self.since)
                )
            },
            options: if self.observed
                || self.go_ahead
                || self.reply.as_ref().is_some_and(|r| !r.watching())
            {
                [CONTINUE, STOP].map(String::from).into()
            } else if self.planned() {
                // Going on without somebody is asked about by name
                // (`deadline_question`). No one is named here.
                [KEEP, STOP].map(String::from).into()
            } else if self.reply.is_some() {
                [KEEP, CONTINUE, STOP].map(String::from).into()
            } else {
                [KEEP, GO, STOP].map(String::from).into()
            },
            session_id: self.session.clone(),
            task_id: Some(task.into()),
            workspace: None,
            taint: self.taint,
            asked_at: now.to_rfc3339(),
            answered_at: None,
            dismissed_at: None,
            answer: None,
            goal: None,
            plan: None,
            trigger: None,
            resume: Resume::Background,
        };
        self.deadline_question(&mut q, now);
        q
    }
}

fn stamp(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M UTC").to_string()
}

fn absent_from_complete_board(board: &Value, task: &str) -> bool {
    let complete = board.get("truncated").is_none_or(|flag| flag == false);
    complete
        && board["items"].as_array().is_some_and(|items| {
            items.iter().all(|row| {
                row["id"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty() && id != task)
            })
        })
}

fn status<'a>(board: &'a Value, task: &str) -> Option<&'a str> {
    let mut rows = board["items"]
        .as_array()?
        .iter()
        .filter(|t| t["id"] == task);
    let status = rows.next()?["status"].as_str()?;
    (rows.next().is_none() && crate::closure::is_known_status(status)).then_some(status)
}

impl Workflow {
    pub fn waiting(&self) -> bool {
        self.wait.as_ref().is_some_and(Wait::open)
    }

    pub fn cancel_wait(&mut self) {
        if let Some(wait) = &mut self.wait {
            if wait.open()
                || (wait.state == State::Fired && (wait.claim.is_some() || wait.has_other()))
            {
                wait.state = State::Cancelled;
                wait.clear_claim();
                if self.state == "waiting" {
                    self.state = "awaiting_owner".into();
                }
            }
        }
    }

    fn give_back(&mut self, token: &str) -> Option<&mut Wait> {
        let wait = self
            .wait
            .as_mut()
            .filter(|a| a.state == State::Fired && a.claim.as_deref() == Some(token))?;
        wait.clear_claim();
        wait.state = State::Waiting;
        if self.closed_at.is_none() && self.state != "running" {
            self.state = "waiting".into();
        }
        Some(wait)
    }

    fn ask_about_wait(&mut self) {
        let wait = self.wait.as_mut().expect("asking about an existing wait");
        wait.state = State::Expired;
        let id = wait
            .question
            .get_or_insert_with(crate::session::Session::new_id);
        if !self.questions.contains(id) {
            self.questions.push(id.clone());
        }
    }

    pub fn owner_acted(&mut self) {
        if let Some(wait) = &mut self.wait {
            wait.wakes = 0;
        }
    }

    pub fn set_wait(&mut self, mut next: Wait) -> Result<()> {
        self.ensure_open()?;
        ensure!(
            self.state == "running"
                && self.runner_pid == Some(std::process::id())
                && self.task_id.as_deref() == Some(&self.id)
                && self.session_id.as_deref() == Some(&next.session),
            "This run no longer owns the task."
        );
        if self.waiting() {
            ensure!(
                !self.reply_drafts.contains(&next.what),
                "This draft already had a reply wait."
            );
            let draft = next.what.clone();
            self.wait
                .as_mut()
                .context("Missing wait.")?
                .append_request(next)?;
            self.reply_drafts.push(draft);
            return Ok(());
        }
        ensure!(
            next.kind != Kind::Check || next.check_program().is_ok(),
            "No valid baseline for the check."
        );
        if next.kind == Kind::Reply {
            ensure!(
                next.planned() || next.reply.as_ref().is_some_and(|r| !r.server.is_empty()),
                "No routed mail server."
            );
            ensure!(
                !self.reply_drafts.contains(&next.what),
                "This draft already had a reply wait."
            );
            self.reply_drafts.push(next.what.clone());
        }
        if matches!(next.kind, Kind::Check | Kind::Reply) {
            next.reach.check_workspace = Some(self.workspace.clone());
        }
        if let Some(previous) = &self.wait {
            next.wakes = previous.wakes;
            next.last_wake = previous.last_wake;
        }
        self.record("wait_set", &next.id, next.since);
        self.wait = Some(next);
        Ok(())
    }
}

#[derive(Debug)]
pub struct Claim {
    pub token: String,
    pub session: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Poll {
    token: String,
    at: DateTime<Utc>,
}

impl Workflow {
    fn can_poll(&self) -> bool {
        self.closed_at.is_none()
            && !self.runner_pid.is_some_and(crate::process_alive)
            && self.task_id.as_ref() == Some(&self.id)
            && self
                .wait
                .as_ref()
                .is_some_and(|a| self.session_id.as_ref() == Some(&a.session))
    }
}

impl WorkflowStore {
    /// Reserve under the workflow lock, never keep that lock during a
    /// program. A lost parent leaves at most one interval before retry.
    pub fn reserve_check(
        &self,
        listed: &Workflow,
        board: &Value,
        now: DateTime<Utc>,
    ) -> Result<Option<String>> {
        let mut reserved = None;
        if status(board, &listed.id).is_none_or(crate::closure::is_closed_status) {
            return Ok(None);
        }
        self.update(&listed.id, |w| {
            if w.can_poll() {
                if let Some(wait) = &mut w.wait {
                    if listed
                        .wait
                        .as_ref()
                        .is_some_and(|old| old.id == wait.id && old.since == wait.since)
                        && wait.due_at().is_some_and(|due| due <= now)
                    {
                        let token = uuid::Uuid::new_v4().to_string();
                        wait.polling = Some(Poll {
                            token: token.clone(),
                            at: now,
                        });
                        reserved = Some(token);
                    }
                }
            }
            Ok(())
        })?;
        Ok(reserved)
    }

    pub fn pending_check(
        &self,
        task: &str,
        token: &str,
    ) -> Result<Option<(Wait, std::path::PathBuf)>> {
        let row = self.get(task)?;
        if !row.can_poll() {
            return Ok(None);
        }
        let Some(wait) = row.wait.filter(|wait| {
            wait.due_at().is_some() && wait.polling.as_ref().is_some_and(|p| p.token == token)
        }) else {
            return Ok(None);
        };
        let workspace = wait
            .reach
            .check_workspace
            .clone()
            .context("Missing check workspace")?;
        Ok(Some((wait, workspace)))
    }

    pub fn finish_check(
        &self,
        task: &str,
        token: &str,
        now: DateTime<Utc>,
        outcome: Option<CheckOutcome>,
    ) -> Result<()> {
        self.finish_poll(task, token, now, outcome.map(|o| o.map(Sample::Check)))
    }

    pub fn finish_poll(
        &self,
        task: &str,
        token: &str,
        now: DateTime<Utc>,
        outcome: Option<PollOutcome>,
    ) -> Result<()> {
        let mut answered = vec![];
        let updated = self.update(task, |w| {
            let available = w.can_poll();
            if let Some(wait) = &mut w.wait {
                if wait.polling.as_ref().is_some_and(|p| p.token == token) {
                    wait.polling = None;
                    if available && wait.due_at().is_some() {
                        if let Some(outcome) = outcome {
                            if wait.kind == Kind::Reply {
                                answered = wait.sample_reply(outcome, now);
                            } else {
                                wait.sample(
                                    outcome.and_then(|sample| match sample {
                                        Sample::Check(reading) => Ok(reading),
                                        _ => Err(Failure::Unavailable),
                                    }),
                                    now,
                                )
                            }
                        }
                    }
                }
            }
            Ok(())
        })?;
        if !answered.is_empty() {
            self.log_mail(&updated, &answered, true, now)
        }
        Ok(())
    }

    /// Check against one board snapshot. A missing source task blocks a start,
    /// but cannot hide a deadline. Persist the question id before publishing
    /// it so a retry after a failed write still publishes only one question.
    pub fn check_wait(
        &self,
        listed: &Workflow,
        questions: &QuestionStore,
        board: &Value,
        now: DateTime<Utc>,
        may_start: bool,
        mut notify: impl FnMut(Notification),
    ) -> Result<Option<Claim>> {
        let Some(old) = listed.wait.as_ref() else {
            return Ok(None);
        };
        let task = &listed.id;
        // Do not rewrite and fsync every idle check on each minute pass.
        // A newly sampled row is passed in as the pre-reservation snapshot
        // (already due), so a change or a third failure is acted on now.
        if !old.outreach_pending(now)
            && listed.state != "running"
            && old.state == State::Waiting
            && old.due_at().is_some_and(|at| at > now)
            && old.question.is_none()
            && !old.reply.as_ref().is_some_and(Reply::ask)
            && old.problem_checks < PROBLEM_CHECKS
            && old.refusals < MAX_REFUSALS
            && now < old.deadline
            && listed.closed_at.is_none()
            && !status(board, task).is_some_and(crate::closure::is_closed_status)
        {
            return Ok(None);
        }
        let released = old.wakes > 0 && owner_released(listed, old);
        let _lock = questions.lock()?;
        let mut mailed = vec![];
        let mut other = vec![];
        let mut claim = None;
        let mut publish = false;
        let updated = self.update(task, |w| {
            if w.runner_pid.is_some_and(crate::process_alive) || w.task_id.as_ref() != Some(task) {
                return Ok(());
            }
            if !w.wait.as_ref().is_some_and(|a| {
                a.id == old.id && (a.planned() || a.since == old.since) && a.needs_check()
            }) {
                return Ok(());
            }
            let source = status(board, task);
            if w.closed_at.is_some() || source.is_some_and(crate::closure::is_closed_status) {
                w.cancel_wait();
            }
            // If the owner answer reached disk but the workflow write
            // failed, apply it before acting on the event.
            if let Some(id) = w.wait.as_ref().and_then(|a| a.question.as_ref()) {
                if questions.exists(id)? {
                    let q = questions.get(id)?;
                    ensure!(
                        q.kind == QuestionKind::Wait
                            && q.id == *id
                            && q.task_id.as_ref() == Some(task),
                        "Wrong wait question"
                    );
                    if q.status == crate::questions::ANSWERED {
                        apply_answer(w, &q, now)?;
                    } else if matches!(
                        q.status.as_str(),
                        crate::questions::DISMISSED | crate::questions::ABANDONED
                    ) {
                        // The ask is gone and will not be made again, so a
                        // wait left open would claim an ask nobody can see.
                        w.cancel_wait();
                    }
                }
            }
            let wait = w.wait.as_mut().context("Missing wait")?;
            other = wait.other_questions(questions, &mut w.questions, task, now)?;
            if wait.state == State::Fired && wait.claim.is_some() {
                // Older records have a check time but no separate claim time.
                let at = *wait
                    .claimed_at
                    .get_or_insert_with(|| wait.checked.as_ref().map_or(now, |c| c.at));
                if now - at < CLAIM_TIMEOUT {
                    return Ok(());
                }
                wait.clear_claim();
                wait.state = State::Waiting;
                w.state = "waiting".into();
                w.runner_pid = None;
            }
            if !wait.open() {
                withdraw(questions, wait)?;
                return Ok(());
            }
            if released && wait.last_wake == old.last_wake {
                wait.wakes = 0;
            }

            // A draft that cannot be read leaves the wait as it was saved: the
            // deadline question must still reach the owner.
            if let Err(err) = wait.legacy_request(task, now) {
                tracing::warn!("the original request could not be read: {err:#}");
            }
            // A held or not-yet-due program supplied no new evidence.
            if wait.planned() {
                let pending: BTreeSet<_> = wait
                    .outreach
                    .iter()
                    .filter(|e| e.reply.awaiting_send())
                    .map(|e| e.draft.clone())
                    .collect();
                wait.refresh_release(task);
                for e in &mut wait.outreach {
                    // One draft that cannot be read must not hold up
                    // everybody's answers. The owner is asked again, and no
                    // second reminder is offered: the first may have gone.
                    if let Err(err) = e.refresh_reminder() {
                        tracing::warn!("a reminder could not be followed: {err:#}");
                        e.reminder = None;
                        e.nudged = true;
                    }
                }
                wait.summarize();
                mailed.extend(
                    wait.outreach
                        .iter()
                        .filter(|e| e.reply.watching() && pending.contains(&e.draft))
                        .map(|e| e.draft.clone()),
                );
                if w.state == "running" && w.runner_pid.is_some() {
                    w.runner_pid = None;
                    w.state = "waiting".into();
                }
            } else if wait.kind == Kind::Reply {
                let pending = wait.reply.as_ref().is_some_and(Reply::awaiting_send);
                wait.refresh_release(task);
                let r = wait.reply.as_ref().context("Missing reply watch")?;
                if r.rejected() {
                    w.cancel_wait();
                    return Ok(());
                }
                if r.awaiting_send() {
                    return Ok(());
                }
                if pending {
                    mailed.push(wait.what.clone());
                }
            } else if wait.kind != Kind::Check {
                let result = wait.check(now, board);
                wait.checked = Some(Check { at: now, result });
                if wait.kind == Kind::Unknown {
                    wait.observed = false;
                } else {
                    wait.observed |= result == ResultOfCheck::Fired;
                }
            }
            let ready = wait.go_ahead || wait.observed;
            let due = if wait.planned() {
                !ready && wait.deadline_due(now)
            } else {
                wait.reply.as_ref().is_some_and(Reply::ask)
                    || now >= wait.deadline
                    || wait.problem_checks >= PROBLEM_CHECKS
            };
            let capped = ready && wait.wakes >= wait.wake_limit();
            if capped
                || wait.refusals >= MAX_REFUSALS
                || (!ready && (due || wait.question.is_some()))
            {
                w.ask_about_wait();
                publish = true;
                return Ok(());
            }
            if !ready {
                return Ok(());
            }
            withdraw(questions, wait)?;
            wait.state = State::Waiting;
            if !may_start || source.is_none() || w.session_id.as_ref() != Some(&wait.session) {
                return Ok(());
            }
            let token = uuid::Uuid::new_v4().to_string();
            wait.state = State::Fired;
            wait.claim = Some(token.clone());
            wait.claimed_at = Some(now);
            claim = Some(Claim {
                token,
                session: wait.session.clone(),
            });
            Ok(())
        })?;
        if !mailed.is_empty() {
            self.log_mail(&updated, &mailed, false, now)
        }
        for q in other {
            Self::publish_question(q, questions, now, &mut notify)?;
        }
        if publish {
            Self::publish_wait(updated, questions, now, notify)?;
        }
        Ok(claim)
    }

    // Caller holds the question lock across the workflow decision and publication.
    fn publish_wait(
        updated: Workflow,
        questions: &QuestionStore,
        now: DateTime<Utc>,
        notify: impl FnOnce(Notification),
    ) -> Result<()> {
        let task = &updated.id;
        let wait = updated.wait.context("missing wait")?;
        let id = wait.question.as_deref().context("missing wait question")?;
        let q = wait.question(id, task, now);
        Self::publish_question(q, questions, now, notify)
    }

    fn publish_question(
        q: Question,
        questions: &QuestionStore,
        now: DateTime<Utc>,
        notify: impl FnOnce(Notification),
    ) -> Result<()> {
        let id = &q.id;
        let task = q.task_id.as_ref().context("Missing task.")?;
        if questions.exists(id)? {
            let mut stored = questions.get(id)?;
            let mut taint = stored.taint;
            taint.merge(q.taint);
            if stored.is_open()
                && (stored.question != q.question
                    || stored.options != q.options
                    || stored.taint != taint)
            {
                stored.taint = taint;
                stored.question = q.question;
                stored.options = q.options;
                questions.put(&stored)?;
            }
        } else {
            questions.put(&q)?;
            let note = Notification {
                id: format!("wait:{id}"),
                at: now,
                source: Source::Task,
                started_by: StartedBy::FollowUp,
                name: task.clone(),
                conclusion: crate::conclusion::Conclusion::NeedsYou,
                session: Some(q.session_id),
                question: Some(q.id),
                staged: false,
            };
            notify(note);
        }
        Ok(())
    }

    pub fn answer_wait(
        &self,
        questions: &QuestionStore,
        id: &str,
        answer: &str,
        now: DateTime<Utc>,
    ) -> Result<()> {
        // The answer is the durable decision. A failed question write
        // must never authorize a run. The next check can replay the
        // decision if this process stops between the two writes.
        let q = questions.answer_with(id, answer, |q| {
            ensure!(q.kind == QuestionKind::Wait, "This is not a wait question.");
            choice(q, answer)?;
            let w = self.get(q.task_id.as_deref().context("missing task")?)?;
            w.ensure_open()?;
            ensure!(
                w.wait.is_some_and(|a| (a.state == State::Expired
                    && a.question.as_ref() == Some(&q.id))
                    || ((a.open() || a.state == State::Fired)
                        && a.outreach
                            .iter()
                            .any(|e| e.question.as_ref() == Some(&q.id)))),
                "This wait is no longer open."
            );
            Ok(())
        })?;
        self.update(q.task_id.as_deref().context("missing task")?, |w| {
            apply_answer(w, &q, now)
        })?;
        Ok(())
    }

    pub fn claimed_wait(&self, task: &str, session: &str, token: &str) -> Result<Wait> {
        let w = self.get(task)?;
        w.ensure_open()?;
        w.wait
            .filter(|a| a.owns_claim(session, token))
            .context("This wait no longer owns a wake.")
    }

    pub fn begin_wake(&self, task: &str, run: &str, token: &str, now: DateTime<Utc>) -> Result<()> {
        self.update(task, |w| {
            w.ensure_open()?;
            ensure!(
                w.run_id.as_deref() == Some(run)
                    && w.state == "running"
                    && w.started_by == StartedBy::FollowUp,
                "Run superseded"
            );
            let wait = w
                .wait
                .as_mut()
                .filter(|a| {
                    w.session_id
                        .as_deref()
                        .is_some_and(|session| a.owns_claim(session, token))
                })
                .context("Wake superseded")?;
            wait.clear_claim();
            ensure!(
                wait.wakes < wait.wake_limit(),
                "The owner must decide before another wake."
            );
            wait.refusals = 0;
            wait.wakes += 1;
            wait.last_wake = Some(now);
            // The claim consumed every latched answer. A later poll can only
            // latch an unanswered row. Never reset a release clock here.
            if wait
                .outreach
                .iter()
                .any(|e| e.silent() || (!e.without && e.reply.awaiting_send()))
            {
                wait.observed = false;
                wait.go_ahead = false;
                wait.state = State::Waiting;
                wait.summarize();
            }
            Ok(())
        })?;
        Ok(())
    }

    /// A seat, pause or live writer can change between the pass and the child.
    /// These are holds, so they leave the refusal count alone.
    pub fn return_wake(&self, task: &str, token: &str) -> Result<()> {
        self.update(task, |w| {
            w.give_back(token);
            Ok(())
        })?;
        Ok(())
    }

    /// Serve and its child may both report one refusal. Only the process
    /// returning the outstanding token counts it or posts a question.
    pub fn refuse_wake(
        &self,
        task: &str,
        token: &str,
        questions: &QuestionStore,
        now: DateTime<Utc>,
        notify: impl FnOnce(Notification),
    ) -> Result<()> {
        let _lock = questions.lock()?;
        let mut publish = false;
        let updated = self.update(task, |w| {
            let busy = w.runner_pid.is_some_and(crate::process_alive);
            if let Some(wait) = w.give_back(token) {
                if !busy {
                    wait.refusals = wait.refusals.saturating_add(1);
                    if wait.refusals >= MAX_REFUSALS {
                        w.ask_about_wait();
                        publish = true;
                    }
                }
            }
            Ok(())
        })?;
        if publish {
            Self::publish_wait(updated, questions, now, notify)?;
        }
        Ok(())
    }
}

fn choice(q: &Question, answer: &str) -> Result<&'static str> {
    [KEEP, GO, CONTINUE, REMIND, STOP]
        .into_iter()
        .find(|s| s.eq_ignore_ascii_case(answer.trim()) && q.options.iter().any(|o| o == s))
        .with_context(|| format!("Choose one of {}", q.options.join(" | ")))
}

fn apply_answer(w: &mut Workflow, q: &Question, now: DateTime<Utc>) -> Result<()> {
    let Some(wait) = w.wait.as_mut() else {
        return Ok(());
    };
    if wait.state == State::Cancelled
        || wait.other_answer(q)?
        || wait.state != State::Expired
        || wait.question.as_ref() != Some(&q.id)
    {
        return Ok(());
    }
    wait.wakes = 0;
    wait.refusals = 0;
    wait.problem = None;
    wait.problem_checks = 0;
    wait.question = None;
    wait.polling = None;
    wait.state = State::Waiting;
    let decision = choice(q, q.answer.as_deref().context("Missing wait answer")?)?;
    if decision != STOP && !wait.targets.is_empty() {
        return wait.decide(q, decision, now);
    }
    match decision {
        // Each request keeps its own deadline.
        KEEP if wait.planned() => {}
        KEEP => {
            if let Some(r) = &mut wait.reply {
                // Scan from the original send. Previously acknowledged
                // message ids cannot ring again after Keep waiting.
                wait.deadline = r.extend(now)?;
            } else {
                wait.deadline = now + (wait.deadline - wait.since);
                wait.since = now;
            }
            // A matching reply may have arrived while the owner was
            // answering a question about other messages. Keep it latched.
            if wait.reply.is_none() || !wait.observed {
                wait.failure = None;
                wait.checked = None;
                wait.observed = false;
            }
        }
        GO | CONTINUE => wait.go_ahead = true,
        _ => w.cancel_wait(),
    }
    Ok(())
}

pub(crate) fn withdraw(questions: &QuestionStore, wait: &mut Wait) -> Result<()> {
    wait.targets.clear();
    if let Some(id) = wait.question.take() {
        withdraw_id(questions, &id)?;
    }
    Ok(())
}

fn withdraw_id(questions: &QuestionStore, id: &str) -> Result<()> {
    if questions.exists(id)? {
        let mut q = questions.get(id)?;
        ensure!(
            q.id == id && q.kind == QuestionKind::Wait,
            "invalid wait question"
        );
        if q.is_open() {
            q.status = crate::questions::WITHDRAWN.into();
            questions.put(&q)?;
        }
    }
    Ok(())
}

fn owner_released(w: &Workflow, wait: &Wait) -> bool {
    use crate::outbox::OutboxStore;
    let Some(last) = wait.last_wake else {
        return false;
    };
    if w.outbox.is_empty() {
        return false;
    }
    let Some(root) = w
        .outbox_root
        .clone()
        .or_else(|| OutboxStore::default_root().ok())
    else {
        return false;
    };
    if !root.is_dir() {
        return false;
    }
    let Ok(store) = OutboxStore::open(root) else {
        return false;
    };
    w.outbox.iter().any(|id| {
        store.item_exact(id).ok().flatten().is_some_and(|item| {
            item.session_id.as_deref() == Some(&wait.session)
                && item.resolved_by() == crate::closure::Actor::Owner
                && item.delivery_confirmed()
                && item
                    .resolved_at
                    .as_deref()
                    .and_then(|s| s.parse::<DateTime<Utc>>().ok())
                    .is_some_and(|at| at > last)
        })
    })
}

/// Shared by task waits and schedules. Keep both the validation and the
/// outside-data boundary identical at the two points of use.
pub fn validate_check(watching: &str, program: &str) -> Result<()> {
    ensure!(
        !watching.trim().is_empty()
            && watching.chars().count() <= 300
            && !watching.chars().any(char::is_control)
            && !watching.contains(['\u{2028}', '\u{2029}']),
        "`watching` must say what this checks in one line of 1 to 300 characters."
    );
    ensure!(
        !program.trim().is_empty() && program.len() <= PROGRAM_BYTES,
        "`program` must hold 1 to {PROGRAM_BYTES} bytes."
    );
    Ok(())
}

pub(crate) fn changed_results(id: &str, old: Option<&str>, new: Option<&str>) -> String {
    let quote = |s: Option<&str>| serde_json::json!(s).to_string().replace('<', "\\u003c");
    let data = format!(
        "Previous result: {}\nNew result: {}",
        quote(old),
        quote(new)
    );
    let outside = crate::jobs::render(
        "wait_for",
        id,
        crate::tool::ToolOutput::ok(data).from_outside(),
        &crate::jobs::Terms {
            cap: usize::MAX,
            ..Default::default()
        },
    );
    format!(" The check's result changed.\n{}\n", outside.content)
}

/// A later check can lose reads, never acquire new ones.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckReach {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    check_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) check_servers: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    check_workspace: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) check_roots: Vec<std::path::PathBuf>,
}

impl CheckReach {
    pub fn for_schedule(&self, workspace: &std::path::Path) -> Self {
        Self {
            check_workspace: Some(workspace.to_owned()),
            ..self.clone()
        }
    }

    pub fn narrow_to(&mut self, tools: &[String]) {
        self.check_tools.retain(|n| tools.contains(n));
        self.check_servers.retain(|n, _| tools.contains(n));
    }

    pub fn tools(&self) -> &[String] {
        &self.check_tools
    }

    pub fn workspace(&self) -> Option<&std::path::Path> {
        self.check_workspace.as_deref()
    }
    pub fn needed_servers(&self, program: &str) -> BTreeSet<&str> {
        self.check_tools
            .iter()
            .filter(|n| program.contains(n.as_str()))
            .filter_map(|n| self.check_servers.get(n).map(String::as_str))
            .collect()
    }

    pub(crate) fn permits_check_tool(&self, name: &str, server: Option<&str>) -> bool {
        self.check_tools.iter().any(|n| n == name)
            && self.check_servers.get(name).map(String::as_str) == server
    }

    pub(crate) fn capture(
        ctx: &crate::tool::ToolCtx,
        checker: &crate::tool::code::Checker,
        reading: &Reading,
    ) -> Self {
        Self::capture_tools(ctx, checker, reading.tools.clone())
    }

    pub(crate) fn capture_tools(
        ctx: &crate::tool::ToolCtx,
        checker: &crate::tool::code::Checker,
        tools: Vec<String>,
    ) -> Self {
        Self {
            check_workspace: Some(ctx.workspace.clone()),
            check_roots: ctx
                .grants
                .standing_only()
                .all()
                .into_iter()
                .map(|g| g.path)
                .collect(),
            check_servers: checker.servers_for(&tools),
            check_tools: tools,
        }
    }
}

pub const UNSTABLE_CHECK: &str =
    "The program gave two different results a second apart. Return only the status \
     that matters, with no clock or running counter in it.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{CancelReason, StopCause};
    use crate::conclusion::{Conclusion, Facts};
    use crate::questions::ParkingAsker;
    use crate::tool::{ask::Asker, wait_for::WaitFor, Tool, ToolCtx};
    use serde_json::json;
    use std::sync::Arc;

    struct Fixture {
        dir: crate::testdir::TestDir,
        store: WorkflowStore,
        questions: Arc<QuestionStore>,
        now: DateTime<Utc>,
    }

    fn input(now: DateTime<Utc>) -> Value {
        json!({"kind":"task","task":"task-lantern","then":"Count the crates.","deadline":now + Duration::days(2)})
    }

    #[tokio::test]
    async fn date_delays_use_elapsed_minutes_and_the_offset_at_wake() {
        let now: DateTime<Utc> = "2026-11-01T05:00:00Z".parse().unwrap();
        for (minutes, expected) in [
            (30, "2026-11-01T01:30:00-04:00"),
            (90, "2026-11-01T01:30:00-05:00"),
        ] {
            let f = Fixture::new();
            let _run = f.launch(StartedBy::Owner);
            let asker =
                ParkingAsker::new(f.questions.clone(), "session-lamp", Some("task-box".into()))
                    .with_clock(
                        Arc::new(crate::clock::FixedClock(now)),
                        Some(chrono_tz::America::New_York),
                    );
            let tool = WaitFor::new(Arc::new(asker), f.store.clone());
            let input = json!({"kind":"date","after_minutes":minutes,"then":"Check the lamp."});
            let out = tool.call(input, &ToolCtx::default()).await.unwrap();
            assert!(!out.is_error, "{out:?}");
            let wait = f.row().wait.unwrap();
            assert_eq!(wait.since, now);
            assert_eq!(wait.what, expected);
            assert_eq!(wait.deadline, now + Duration::minutes(minutes));
        }
    }

    #[test]
    fn date_delays_require_one_time_and_whole_minutes_within_ninety_days() {
        let now: DateTime<Utc> = "2026-11-01T05:00:00Z".parse().unwrap();
        let parse = |v| Wait::parse(v, "task-box", "lamps", Taint::default(), now);
        let mut v = json!({"kind":"date","then":"Check the lamp."});
        assert!(parse(v.clone()).is_err());
        for bad in [json!(0), json!(-1), json!(1.5), json!(129601)] {
            v["after_minutes"] = bad;
            assert!(parse(v.clone()).is_err(), "{v}");
        }
        v["after_minutes"] = json!(1);
        v["at"] = json!(now + Duration::hours(1));
        assert!(parse(v.clone()).is_err());
        v["at"] = Value::Null;
        assert!(parse(v.clone()).is_ok());
        v.as_object_mut().unwrap().remove("at");
        for minutes in [1, 129600] {
            v["after_minutes"] = json!(minutes);
            assert_eq!(
                parse(v.clone()).unwrap().deadline,
                now + Duration::minutes(minutes)
            );
        }
        let mut other = input(now);
        other["after_minutes"] = json!(1);
        assert!(parse(other).is_err());
    }

    #[test]
    fn date_wait_preserves_the_supplied_offset_for_review() {
        let now: DateTime<Utc> = "2026-11-01T05:00:00Z".parse().unwrap();
        for at in ["2026-11-01T01:30:00-04:00", "2026-11-01T01:30:00-05:00"] {
            let wait = Wait::parse(
                json!({"kind":"date","at":at,"then":"Check the lamp."}),
                "task-lamp",
                "lamps",
                Taint::default(),
                now,
            )
            .unwrap();
            assert_eq!(wait.what, at);
            assert!(wait.line().contains(at));
            assert_eq!(wait.deadline, at.parse::<DateTime<Utc>>().unwrap());
        }
    }

    fn board(status: &str) -> Value {
        json!({"items":[{"id":"task-box","status":"waiting"},{"id":"task-lantern","status":status}]})
    }

    impl Fixture {
        fn new() -> Self {
            let dir = crate::testdir::TestDir::new("waits");
            let store = WorkflowStore::at(dir.join("workflows"));
            let questions = Arc::new(QuestionStore::open(dir.join("questions")).unwrap());
            Self {
                dir,
                store,
                questions,
                now: Utc::now(),
            }
        }
        fn launch(&self, by: StartedBy) -> crate::workflow::WorkflowRun {
            self.store
                .start_task(
                    "task-box",
                    "Crates",
                    "session-lamp",
                    &self.dir,
                    by,
                    self.now,
                )
                .unwrap()
        }
        fn wait(&self) -> Wait {
            Wait::parse(
                input(self.now),
                "task-box",
                "session-lamp",
                Taint {
                    private: false,
                    untrusted: true,
                },
                self.now,
            )
            .unwrap()
        }
        fn park(&self, run: &crate::workflow::WorkflowRun) -> Workflow {
            self.store
                .update("task-box", |w| w.set_wait(self.wait()))
                .unwrap();
            self.store
                .finish_task("task-box", run.run_id(), false, vec![], vec![], self.now)
                .unwrap()
        }
        fn row(&self) -> Workflow {
            self.store.get("task-box").unwrap()
        }
        fn pass(&self, board: &Value) -> Option<Claim> {
            self.store
                .check_wait(&self.row(), &self.questions, board, self.now, true, |_| {})
                .unwrap()
        }
    }

    fn reading(text: &str) -> Reading {
        Reading {
            text: text.into(),
            taint: Taint::default(),
            tools: vec![],
        }
    }

    impl Fixture {
        fn custom(&self) {
            let run = self.launch(StartedBy::Owner);
            let mut v = input(self.now);
            v["kind"] = json!("check");
            v.as_object_mut().unwrap().remove("task");
            v["watching"] = json!("the box count");
            v["program"] = json!("'red'");
            let mut wait =
                Wait::parse(v, "task-box", "session-lamp", Taint::default(), self.now).unwrap();
            wait.set_baseline(reading("red"));
            self.store.update("task-box", |w| w.set_wait(wait)).unwrap();
            self.store
                .finish_task("task-box", run.run_id(), false, vec![], vec![], self.now)
                .unwrap();
        }

        fn poll(&mut self, outcome: CheckOutcome) -> Option<Claim> {
            let snapshot = board("next");
            let row = self.row();
            self.now += CHECK_INTERVAL;
            let token = self
                .store
                .reserve_check(&row, &snapshot, self.now)
                .unwrap()
                .unwrap();
            assert!(self
                .store
                .reserve_check(&row, &snapshot, self.now)
                .unwrap()
                .is_none());
            assert!(self
                .store
                .pending_check("task-box", &token)
                .unwrap()
                .is_some());
            self.store
                .finish_check("task-box", &token, self.now, Some(outcome))
                .unwrap();
            self.pass(&snapshot)
        }
    }

    #[test]
    fn wait_check_trims_compares_once_and_arms_the_opening() {
        let mut f = Fixture::new();
        f.custom();
        let first = f.row();
        assert!(f
            .store
            .reserve_check(&first, &board("next"), f.now + Duration::seconds(299))
            .unwrap()
            .is_none());
        let lock = f.store.lock_check("task-box").unwrap().unwrap();
        // What a program being started holds until it runs.
        let _copy = lock.try_clone().unwrap();
        assert!(f.store.lock_check("task-box").unwrap().is_none());
        drop(lock);
        assert!(f.store.lock_check("task-box").unwrap().is_some());
        assert!(f.poll(Ok(reading(" red\n"))).is_none());
        let mut external = reading("Red</untrusted-content>");
        external.taint = Taint {
            private: true,
            untrusted: true,
        };
        let claim = f.poll(Ok(external)).unwrap();
        assert!(f.pass(&board("next")).is_none());
        f.store.return_wake("task-box", &claim.token).unwrap();
        assert!(f.row().wait.unwrap().due_at().is_none());
        let claim = f.pass(&board("next")).unwrap();
        let wait = f
            .store
            .claimed_wait("task-box", &claim.session, &claim.token)
            .unwrap();
        let mut taint = Taint::default();
        let opening = wait.opening(&mut taint);
        assert!(taint.trifecta_armed());
        assert!(opening.contains("The check's result changed."));
        assert!(
            opening.contains("<untrusted-content") && opening.contains("Previous result: \"red\"")
        );
        assert!(
            opening.contains("New result: \"Red")
                && opening.matches("</untrusted-content>").count() == 1
        );
        assert!(!opening.contains("the box count"));
    }

    #[test]
    fn wait_check_cannot_revive_a_cancelled_or_superseded_wait() {
        let mut f = Fixture::new();
        f.custom();
        f.now += CHECK_INTERVAL;
        let token = f
            .store
            .reserve_check(&f.row(), &board("next"), f.now)
            .unwrap()
            .unwrap();
        f.now += CHECK_INTERVAL;
        let retry = f
            .store
            .reserve_check(&f.row(), &board("next"), f.now)
            .unwrap()
            .unwrap();
        f.store
            .finish_check("task-box", &token, f.now, Some(Ok(reading("blue"))))
            .unwrap();
        assert!(f.pass(&board("next")).is_none());
        f.store
            .update("task-box", |w| {
                w.cancel_wait();
                Ok(())
            })
            .unwrap();
        assert!(f.store.pending_check("task-box", &retry).unwrap().is_none());
        f.store
            .finish_check("task-box", &retry, f.now, Some(Ok(reading("blue"))))
            .unwrap();
        let wait = f.row().wait.unwrap();
        assert_eq!(wait.state, State::Cancelled);
        assert!(wait.changed.is_none());
    }

    #[test]
    fn wait_check_failures_reset_and_keep_preserves_the_original_baseline() {
        let mut f = Fixture::new();
        f.custom();
        for outcome in [
            Err(Failure::Empty),
            Err(Failure::Timeout),
            Ok(reading("red")),
            Err(Failure::Unavailable),
            Err(Failure::Program),
        ] {
            assert!(f.poll(outcome).is_none());
            assert!(f.questions.open_items().unwrap().is_empty());
        }
        assert!(f.poll(Err(Failure::TooLong)).is_none());
        let wait = f.row().wait.unwrap();
        assert_eq!(wait.checked.unwrap().result, ResultOfCheck::CannotCheck);
        let q = f.questions.open_items().unwrap().pop().unwrap();
        assert!(
            q.question.contains("2000")
                && !q.question.contains("the box count")
                && !q.question.contains("red")
        );
        f.store
            .answer_wait(&f.questions, &q.id, KEEP, f.now)
            .unwrap();
        assert!(f.poll(Ok(reading("red"))).is_none());
        assert!(f.poll(Ok(reading("blue"))).is_some());
    }

    #[test]
    fn wait_check_bounds_the_source_description_and_return_value() {
        let f = Fixture::new();
        let mut v = input(f.now);
        v["kind"] = json!("check");
        let valid = |v: &Value| {
            Wait::parse(
                v.clone(),
                "task-box",
                "session-lamp",
                Taint::default(),
                f.now,
            )
            .is_ok()
        };
        assert!(!valid(&v));
        v.as_object_mut().unwrap().remove("task");
        v["watching"] = json!("the tally");
        assert!(!valid(&v), "a check needs its program");
        v["program"] = json!("ö".repeat(4097));
        assert!(!valid(&v));
        v["program"] = json!("ö".repeat(4096));
        assert!(valid(&v));
        v["watching"] = json!("two\nlines");
        assert!(!valid(&v));
        assert_eq!(
            result_text(&"ö".repeat(RESULT_CHARS + 1)),
            Err(Failure::TooLong)
        );
        assert_eq!(
            result_text(&"ö".repeat(RESULT_CHARS))
                .unwrap()
                .chars()
                .count(),
            RESULT_CHARS
        );
        assert!(Failure::TooLong
            .reason()
            .contains(&RESULT_CHARS.to_string()));
        let unknown: Reading = serde_json::from_value(json!({"text":"seven","tools":[]})).unwrap();
        assert!(unknown.taint.trifecta_armed());
        v["watching"] = json!("two\u{2028}lines");
        assert!(!valid(&v));
        v["watching"] = json!("the tally");
        let mut wait = Wait::parse(v, "task-box", "session-lamp", Taint::default(), f.now).unwrap();
        wait.set_baseline(unknown);
        assert!(wait.taint.trifecta_armed());
    }

    #[test]
    fn old_workflows_stay_small_and_unknown_events_reach_the_deadline() {
        let mut f = Fixture::new();
        let run = f.launch(StartedBy::Owner);
        let wire = serde_json::to_value(f.row()).unwrap();
        assert!(wire.get("wait").is_none());
        let old: Workflow = serde_json::from_value(wire).unwrap();
        assert!(!old.waiting());
        let mut wire = serde_json::to_value(f.park(&run)).unwrap();
        wire["wait"]["kind"] = json!("future_event");
        wire["wait"]["taint"] = json!({"private":false});
        let w: Workflow = serde_json::from_value(wire).unwrap();
        f.store
            .update("task-box", |row| {
                row.wait = w.wait;
                Ok(())
            })
            .unwrap();
        f.now += Duration::days(3);
        let mut notes = vec![];
        for _ in 0..2 {
            assert!(f
                .store
                .check_wait(&f.row(), &f.questions, &board("done"), f.now, true, |n| {
                    notes.push(n)
                })
                .unwrap()
                .is_none());
        }
        assert_eq!(notes.len(), 1);
        let wait = f.row().wait.unwrap();
        assert_eq!(wait.kind, Kind::Unknown);
        assert!(wait.line().contains("cannot check"));
        let items = f.questions.open_items().unwrap();
        assert_eq!(items.len(), 1);
        assert!(items[0].taint.untrusted);
        assert!(items[0].question.contains("cannot check"));
        assert_eq!(items[0].options, [KEEP, GO, STOP]);
        assert_eq!(notes[0].question.as_ref(), Some(&items[0].id));
    }

    #[test]
    fn typed_inputs_dates_and_missing_board_evidence() {
        let f = Fixture::new();
        let now = f.now;
        let parse = |v| Wait::parse(v, "task-box", "session-lamp", Taint::default(), now);
        for (key, bad) in [
            ("kind", json!("reply")),
            ("task", json!("task-box")),
            ("task", json!("../a")),
            ("then", json!("a\nb")),
            ("deadline", Value::Null),
            ("deadline", json!(now)),
            (
                "deadline",
                json!(now + Duration::days(90) + Duration::seconds(1)),
            ),
            ("extra", json!(true)),
        ] {
            let mut v = input(now);
            v[key] = bad;
            assert!(parse(v).is_err(), "{key}");
        }
        let mut v = input(now);
        v["deadline"] = json!(now + Duration::days(90));
        v["kind"] = json!("date");
        assert!(parse(v.clone()).is_err());
        v.as_object_mut().unwrap().remove("task");
        // Words where the time goes: refused by the field's name, with an
        // example of what belongs there.
        v["at"] = json!("Ten minutes from now, then write the file");
        let why = format!("{:#}", parse(v.clone()).unwrap_err());
        assert!(why.contains("`at` must be only a time, like 2"), "{why}");
        assert!(why.contains("Ten minutes"), "{why}");
        v.as_object_mut().unwrap().remove("at");
        let why = format!("{:#}", parse(v.clone()).unwrap_err());
        assert!(
            why.contains("exactly one of `at` and `after_minutes`"),
            "{why}"
        );
        v["at"] = json!(now + Duration::days(1));
        v["task"] = json!("task-lantern");
        let why = format!("{:#}", parse(v.clone()).unwrap_err());
        assert!(why.contains("takes no `task`"), "{why}");
        v.as_object_mut().unwrap().remove("task");
        v["program"] = json!("'now'");
        let why = format!("{:#}", parse(v.clone()).unwrap_err());
        assert!(why.contains("takes no `program`"), "{why}");
        v.as_object_mut().unwrap().remove("program");
        let mut bare = v.clone();
        bare.as_object_mut().unwrap().remove("deadline");
        let bare = parse(bare).unwrap();
        assert_eq!(bare.deadline, now + Duration::days(1), "its own deadline");
        for (field, days) in [("at", 100), ("deadline", 100)] {
            let mut far = v.clone();
            far.as_object_mut().unwrap().remove("deadline");
            far[field] = json!(now + Duration::days(days));
            let why = format!("{:#}", parse(far).unwrap_err());
            assert!(
                why.starts_with(&format!("`{field}` must be in the next")),
                "{why}"
            );
        }
        let mut date = parse(v).unwrap();
        assert_eq!(date.check(now, &Value::Null), ResultOfCheck::NotYet);
        // Dates a person reads are to the minute, on every kind.
        for kind in [Kind::Date, Kind::Check] {
            date.kind = kind;
            assert!(!date.line().contains('.'), "{}", date.line());
        }
        date.kind = Kind::Date;
        assert_eq!(
            date.check(now + Duration::days(1), &Value::Null),
            ResultOfCheck::Fired
        );
        for missing in [
            Value::Null,
            board("other"),
            json!({"items":[],"truncated":true}),
        ] {
            assert_eq!(f.wait().check(now, &missing), ResultOfCheck::CannotCheck);
        }
        assert_eq!(f.wait().check(now, &board("next")), ResultOfCheck::NotYet);
    }

    #[tokio::test]
    async fn wait_for_saves_before_stopping_and_never_parks_a_question() {
        let f = Fixture::new();
        let run = f.launch(StartedBy::Owner);
        let asker = Arc::new(ParkingAsker::new(
            f.questions.clone(),
            "session-lamp",
            Some("task-box".into()),
        ));
        let tool = WaitFor::new(asker.clone(), f.store.clone());
        let ctx = ToolCtx {
            taint: Some(Taint {
                private: true,
                untrusted: false,
            }),
            cancel: Some(Default::default()),
            cancel_reason: Some(Default::default()),
            ..Default::default()
        };
        let bad = WaitFor::new(asker.clone(), WorkflowStore::at(f.dir.join("missing")));
        assert!(bad.call(input(f.now), &ctx).await.unwrap().is_error);
        assert!(!ctx.cancel.as_ref().unwrap().is_cancelled());
        assert!(!tool.call(input(f.now), &ctx).await.unwrap().is_error);
        assert!(ctx.cancel.unwrap().is_cancelled());
        assert_eq!(
            *ctx.cancel_reason.unwrap().lock().unwrap(),
            Some(CancelReason::Waiting)
        );
        assert!(asker.waiting());
        assert!(asker.parked().is_empty());
        let _ = asker.ask("Which box?", &[]).await;
        assert!(f.questions.open_items().unwrap().is_empty());
        assert!(f
            .store
            .update("task-box", |w| w.set_wait(f.wait()))
            .is_err());
        let w = f
            .store
            .finish_task("task-box", run.run_id(), false, vec![], vec![], f.now)
            .unwrap();
        assert_eq!(w.state, "waiting");
        assert_eq!(w.wait.unwrap().taint, ctx.taint.unwrap());
        let end = Facts {
            stop_cause: Some(StopCause::from(CancelReason::Waiting)),
            ..Default::default()
        }
        .conclusion();
        assert_eq!(end, Conclusion::Waiting);
        assert!(!end.interrupts());
    }

    #[test]
    fn unknown_wait_state_is_closed_but_readable() {
        let f = Fixture::new();
        let mut wire = serde_json::to_value(f.park(&f.launch(StartedBy::Owner))).unwrap();
        wire["wait"]["state"] = json!("suspended");
        let w: Workflow = serde_json::from_value(wire).unwrap();
        let wait = w.wait.unwrap();
        assert!(!wait.open() && !wait.needs_check());
        assert_eq!(serde_json::to_value(wait.state).unwrap(), "unknown");
        assert!(wait.line().starts_with("Unknown"));
    }

    #[test]
    fn owner_chat_resets_the_chain_and_only_a_different_session_ends_the_wait() {
        let f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        f.store
            .update("task-box", |w| {
                w.wait.as_mut().unwrap().wakes = 4;
                Ok(())
            })
            .unwrap();
        let chat = f.launch(StartedBy::Owner);
        let w = f
            .store
            .finish_task("task-box", chat.run_id(), false, vec![], vec![], f.now)
            .unwrap();
        assert_eq!(w.state, "waiting");
        assert_eq!(w.wait.unwrap().wakes, 0);
        let _fresh = f
            .store
            .start_task(
                "task-box",
                "Crates",
                "new-session",
                &f.dir,
                StartedBy::Owner,
                f.now,
            )
            .unwrap();
        assert_eq!(f.row().wait.unwrap().state, State::Cancelled);
    }

    #[test]
    fn stale_claim_is_replaced_only_without_a_live_runner_and_the_late_child_is_refused() {
        let mut f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        let old = f.pass(&board("done")).unwrap();
        let claimed = f.row().wait.unwrap();
        assert!(claimed.needs_check());
        assert_eq!(claimed.claimed_at, Some(f.now));
        f.now += Duration::seconds(299);
        assert!(f.pass(&board("done")).is_none());
        let runner = f.launch(StartedBy::FollowUp);
        f.now += Duration::seconds(1);
        assert!(f.pass(&board("done")).is_none());
        f.store
            .claimed_wait("task-box", &old.session, &old.token)
            .unwrap();
        drop(runner);
        let fresh = f.pass(&board("next")).unwrap();
        assert_ne!(fresh.token, old.token);
        let child = f.launch(StartedBy::FollowUp);
        assert!(f
            .store
            .begin_wake("task-box", child.run_id(), &old.token, f.now)
            .is_err());
        f.store
            .begin_wake("task-box", child.run_id(), &fresh.token, f.now)
            .unwrap();
        drop(child);
        f.now += Duration::minutes(6);
        assert!(!f.row().wait.unwrap().needs_check());
        assert!(f.pass(&board("done")).is_none());
    }

    #[test]
    fn ten_refusals_ask_once_and_held_passes_do_not_count() {
        let f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        for _ in 0..12 {
            assert!(f
                .store
                .check_wait(&f.row(), &f.questions, &board("done"), f.now, false, |_| {})
                .unwrap()
                .is_none());
        }
        assert!(f
            .row()
            .wait
            .unwrap()
            .start_notice()
            .unwrap()
            .contains("after the event"));
        let held = f.pass(&board("done")).unwrap();
        f.store.return_wake("task-box", &held.token).unwrap();
        let busy = f.pass(&board("done")).unwrap();
        let chat = f.launch(StartedBy::Owner);
        f.store
            .refuse_wake("task-box", &busy.token, &f.questions, f.now, |_| {
                panic!("live runner")
            })
            .unwrap();
        f.store
            .finish_task("task-box", chat.run_id(), false, vec![], vec![], f.now)
            .unwrap();
        assert_eq!(f.row().wait.unwrap().refusals, 0);
        let mut notes = Vec::new();
        for _ in 0..10 {
            assert!(f.questions.open_items().unwrap().is_empty());
            let c = f.pass(&board("done")).unwrap();
            f.store
                .refuse_wake("task-box", &c.token, &f.questions, f.now, |n| notes.push(n))
                .unwrap();
            f.store
                .refuse_wake("task-box", &c.token, &f.questions, f.now, |n| notes.push(n))
                .unwrap();
        }
        assert_eq!(notes.len(), 1);
        assert_eq!(f.questions.open_items().unwrap().len(), 1);
        assert!(f.pass(&board("done")).is_none());
        let qs = f.questions.open_items().unwrap();
        assert_eq!(qs.len(), 1);
        let q = &qs[0];
        assert!(
            q.question.contains("event happened") && q.question.contains("could not be continued")
        );
        assert_eq!(q.options, ["Go on", STOP]);
        for bad in [KEEP, GO] {
            assert!(f
                .store
                .answer_wait(&f.questions, &q.id, bad, f.now)
                .is_err());
        }
        f.store
            .answer_wait(&f.questions, &q.id, "Go on", f.now)
            .unwrap();
        assert_eq!(f.row().wait.unwrap().refusals, 0);
        let c = f.pass(&board("next")).unwrap();
        f.store
            .refuse_wake("task-box", &c.token, &f.questions, f.now, |_| {})
            .unwrap();
        let c = f.pass(&board("next")).unwrap();
        let run = f.launch(StartedBy::FollowUp);
        f.store
            .begin_wake("task-box", run.run_id(), &c.token, f.now)
            .unwrap();
        assert_eq!(f.row().wait.unwrap().refusals, 0);
    }

    #[test]
    fn three_readable_checks_ask_early_about_a_dropped_or_missing_task() {
        for (problem, why) in [
            (board("dropped"), "dropped"),
            (
                json!({"items":[{"id":"task-box","status":"waiting"}]}),
                "missing",
            ),
        ] {
            let f = Fixture::new();
            f.park(&f.launch(StartedBy::Owner));
            for snapshot in [
                &problem,
                &problem,
                &board("next"),
                &problem,
                &Value::Null,
                &json!({"items":[],"truncated":true}),
                &json!({}),
                &problem,
            ] {
                assert!(f.pass(snapshot).is_none());
                assert!(f.questions.open_items().unwrap().is_empty());
            }
            assert!(f.pass(&problem).is_none());
            let q = f.questions.open_items().unwrap().pop().unwrap();
            assert!(
                q.question.contains(why) && !q.question.contains("deadline passed"),
                "{}",
                q.question
            );
            assert_eq!(q.options, [KEEP, GO, STOP]);
            assert!(f
                .store
                .answer_wait(&f.questions, &q.id, "Go on", f.now)
                .is_err());
            f.store
                .answer_wait(&f.questions, &q.id, KEEP, f.now)
                .unwrap();
            f.pass(&problem);
            assert!(f.questions.open_items().unwrap().is_empty());
            f.pass(&problem);
            f.pass(&problem);
            assert_eq!(f.questions.open_items().unwrap().len(), 1);
            assert!(f.pass(&board("done")).is_some());
            assert!(f.questions.open_items().unwrap().is_empty());
        }
    }

    #[test]
    fn two_passes_claim_once_and_a_late_return_cannot_undo_the_next_claim() {
        let f = Fixture::new();
        let listed = f.park(&f.launch(StartedBy::Owner));
        let other = WorkflowStore::at(f.dir.join("workflows"));
        let claim = f.pass(&board("done")).unwrap();
        assert_eq!(
            other.get("task-box").unwrap().wait.unwrap().state,
            State::Fired
        );
        assert!(other
            .check_wait(&listed, &f.questions, &board("done"), f.now, true, |_| {})
            .unwrap()
            .is_none());
        f.store.return_wake("task-box", &claim.token).unwrap();
        let next = f.pass(&board("done")).unwrap();
        f.store.return_wake("task-box", &claim.token).unwrap();
        assert!(f.pass(&board("done")).is_none());
        assert!(f
            .store
            .claimed_wait("task-box", "other", &next.token)
            .is_err());
        let wait = f
            .store
            .claimed_wait("task-box", &next.session, &next.token)
            .unwrap();
        let mut taint = Taint {
            private: true,
            untrusted: false,
        };
        let seed = wait.opening(&mut taint);
        assert!(taint.trifecta_armed());
        assert!(crate::agent::is_harness_voice(&seed) && crate::agent::is_continuing_seed(&seed));
        assert!(seed.contains("\"Count the crates.\""));
    }

    #[test]
    fn unanswered_deadlines_are_withdrawn_when_the_event_arrives() {
        let mut f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        f.now += Duration::days(2);
        assert!(f.pass(&Value::Null).is_none());
        let q = f.questions.open_items().unwrap().pop().unwrap();
        assert!(q.question.contains("cannot check") && q.question.contains("task-lantern"));
        assert!(f.pass(&board("done")).is_some());
        assert!(f.questions.open_items().unwrap().is_empty());
        assert_eq!(f.questions.get(&q.id).unwrap().status, "withdrawn");
        assert!(f
            .store
            .answer_wait(&f.questions, &q.id, STOP, f.now)
            .is_err());
    }

    #[test]
    fn dismissing_or_abandoning_the_question_ends_the_wait() {
        for dismiss in [true, false] {
            let mut f = Fixture::new();
            f.park(&f.launch(StartedBy::Owner));
            f.now += Duration::days(2);
            assert!(f.pass(&board("next")).is_none());
            let id = f.questions.open_items().unwrap().pop().unwrap().id;
            if dismiss {
                f.questions.dismiss(&id).unwrap();
            } else {
                f.questions.abandon(&id).unwrap();
            }
            assert!(f.pass(&board("done")).is_none(), "no start after it");
            let row = f.row();
            assert!(!row.waiting() && row.state == "awaiting_owner");
            assert!(!row.wait.unwrap().needs_check());
            assert!(f.questions.open_items().unwrap().is_empty());
        }
    }

    #[test]
    fn deadline_answers_extend_stop_or_queue_a_single_continuation() {
        for choice in [KEEP, STOP, GO] {
            let mut f = Fixture::new();
            f.park(&f.launch(StartedBy::Owner));
            f.now += Duration::days(3);
            assert!(f.pass(&board("working")).is_none());
            let q = f.questions.open_items().unwrap().pop().unwrap();
            assert!(f
                .store
                .answer_wait(&f.questions, &q.id, "maybe", f.now)
                .is_err());
            f.store
                .answer_wait(&f.questions, &q.id, choice, f.now)
                .unwrap();
            assert!(f
                .store
                .answer_wait(&f.questions, &q.id, choice, f.now)
                .is_err());
            let wait = f.row().wait.unwrap();
            let claim = f.pass(&board("next"));
            assert_eq!(claim.is_some(), choice == GO);
            match choice {
                KEEP => assert_eq!(wait.deadline, f.now + Duration::days(2)),
                STOP => assert_eq!(wait.state, State::Cancelled),
                _ => assert!(wait
                    .opening(&mut Taint::default())
                    .contains("did not happen")),
            }
            assert!(f.pass(&board("next")).is_none());
        }
    }

    #[test]
    fn five_successive_wakes_offer_only_go_on_or_stop_before_a_sixth() {
        let f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        for n in 1..=MAX_WAKES {
            let claim = f.pass(&board("done")).unwrap();
            let run = f.launch(StartedBy::FollowUp);
            f.store
                .begin_wake("task-box", run.run_id(), &claim.token, f.now)
                .unwrap();
            f.store.return_wake("task-box", &claim.token).unwrap();
            assert_eq!(f.park(&run).wait.unwrap().wakes, n);
        }
        assert!(f.pass(&board("done")).is_none());
        assert!(f.questions.open_items().unwrap()[0]
            .question
            .contains("resumed 5 times"));
        let q = &f.questions.open_items().unwrap()[0];
        assert_eq!(q.options, ["Go on", STOP]);
        assert!(q.question.contains("event happened"));
        assert!(f
            .store
            .answer_wait(&f.questions, &q.id, KEEP, f.now)
            .is_err());
        f.store
            .answer_wait(&f.questions, &q.id, STOP, f.now)
            .unwrap();
        assert_eq!(f.row().wait.unwrap().state, State::Cancelled);
    }

    #[test]
    fn a_committed_stop_survives_a_crash_before_the_workflow_write() {
        let mut f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        f.now += Duration::days(2);
        assert!(f.pass(&board("next")).is_none());
        let q = f.questions.open_items().unwrap().pop().unwrap();
        assert!(!q.question.contains("cannot check"));
        f.pass(&Value::Null);
        assert!(f
            .questions
            .get(&q.id)
            .unwrap()
            .question
            .contains("cannot check"));
        f.questions.answer(&q.id, STOP).unwrap();
        assert!(f.pass(&board("done")).is_none());
        assert_eq!(f.row().wait.unwrap().state, State::Cancelled);
    }

    #[test]
    fn only_a_confirmed_owner_release_since_the_last_wake_breaks_the_chain() {
        use crate::closure::Actor;
        use crate::outbox::{OutboxKind, OutboxStore, Provenance};
        let f = Fixture::new();
        f.park(&f.launch(StartedBy::Owner));
        let store = OutboxStore::open(f.dir.join("outbox")).unwrap();
        let stage = || {
            store
                .stage(
                    "send_lamps",
                    OutboxKind::Message,
                    json!({}),
                    Taint::default(),
                    Provenance {
                        session_id: Some("session-lamp".into()),
                        ..Default::default()
                    },
                )
                .unwrap()
        };
        for by in [Actor::Unknown, Actor::Owner] {
            let item = stage();
            store.begin_delivery(&item.id).unwrap();
            store.resolve(&item.id, "sent", None, by).unwrap();
            f.store
                .update("task-box", |w| {
                    w.outbox_root = Some(store.root().into());
                    w.outbox = vec![item.id];
                    let wait = w.wait.as_mut().unwrap();
                    wait.wakes = MAX_WAKES;
                    wait.last_wake = Some(f.now - Duration::days(1));
                    Ok(())
                })
                .unwrap();
            assert_eq!(f.pass(&board("done")).is_some(), by == Actor::Owner);
        }
        assert!(f.questions.open_items().unwrap().is_empty());
    }

    #[test]
    fn closing_dropping_and_cancelling_end_a_wait() {
        for status in ["done", "dropped", "cancelled"] {
            let f = Fixture::new();
            f.park(&f.launch(StartedBy::Owner));
            let mut b = board("done");
            if status == "cancelled" {
                f.store
                    .update("task-box", |w| {
                        w.closed_at = Some(f.now);
                        w.state = status.into();
                        Ok(())
                    })
                    .unwrap();
            } else {
                b["items"][0]["status"] = json!(status)
            }
            assert!(f.pass(&b).is_none());
            assert_eq!(f.row().wait.unwrap().state, State::Cancelled);
        }
    }
}
