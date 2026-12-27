//! Owner decisions, read through the stores that can actually settle them.
//! No ask ledger, no expiry, and no dependency on what the owner marked read.
use crate::{
    browse_proposal::BrowseProposalStore,
    followup::FollowUpStore,
    job_proposal::JobProposalStore,
    notification::{NotificationStore, Source as RunSource},
    outbox::{Author, OutboxItem, OutboxStore},
    questions::{Question, QuestionKind, QuestionStore, Resume},
    trigger::{RunRecord, TriggerStore},
    workflow::{
        Workflow, WorkflowStore, FOLLOW_UP_ANSWERED, FOLLOW_UP_ASKED, FOLLOW_UP_FAILED,
        FOLLOW_UP_WOKEN,
    },
};
use anyhow::Result;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Decide,
    Tell,
    Approve,
    /// Reserved for an act only the owner can perform. No source yet.
    Do,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Self::Decide => "decide",
            Self::Tell => "tell",
            Self::Approve => "approve",
            Self::Do => "do",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Question,
    Draft,
    Job,
    FollowUp,
    Browse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    Answer,
    AnswerInChat,
    ApprovePlan,
    AnswerWait,
    ReviewDraft,
    ReviewProposal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Blocks {
    Overdue,
    Due,
    Stopped,
    Other,
}

#[derive(Debug, Serialize)]
pub struct Ask {
    pub kind: Kind,
    pub source: Source,
    pub id: String,
    pub action: Action,
    pub session: String,
    pub task: Option<String>,
    pub schedule: Option<String>,
    pub name: Option<String>,
    pub since: Option<DateTime<Utc>>,
    /// A proposed schedule's short name: a model chose it, from lowercase
    /// letters, digits, `-` and `_`. For a row only, never the briefing, a
    /// title or a count.
    pub handle: Option<String>,
    /// Harness wording for the board and CLI. Never part of a briefing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
    pub blocks: Blocks,
    pub due_at: Option<NaiveDate>,
    pub tainted: bool,
    /// The web card projects only its existing public fields. Never serialize
    /// a full question (including its workspace) or re-read after sorting.
    #[serde(skip)]
    pub question: Option<Box<Question>>,
}

impl Ask {
    fn new(
        source: Source,
        id: String,
        session: String,
        since: Option<DateTime<Utc>>,
        tainted: bool,
    ) -> Self {
        Self {
            kind: Kind::Approve,
            source,
            id,
            session,
            since,
            tainted,
            action: Action::ReviewProposal,
            task: None,
            schedule: None,
            name: None,
            handle: None,
            waiting: None,
            blocks: Blocks::Other,
            due_at: None,
            question: None,
        }
    }

    fn parked(q: Question) -> Self {
        let mut a = Self::new(
            Source::Question,
            q.id.clone(),
            q.session_id.clone(),
            q.asked_at.parse().ok(),
            q.taint.untrusted,
        );
        a.task.clone_from(&q.task_id);
        a.schedule.clone_from(&q.trigger);
        if a.task.is_some() || a.schedule.is_some() {
            a.blocks = Blocks::Stopped;
        }
        (a.kind, a.action) = match q.kind {
            QuestionKind::Plan => (Kind::Approve, Action::ApprovePlan),
            QuestionKind::Wait => (Kind::Decide, Action::AnswerWait),
            QuestionKind::Ask => (
                if q.options.is_empty() {
                    Kind::Tell
                } else {
                    Kind::Decide
                },
                if q.resume == Resume::Chat {
                    Action::AnswerInChat
                } else {
                    Action::Answer
                },
            ),
        };
        a.question = Some(Box::new(q));
        a
    }

    pub fn label(&self) -> &str {
        self.name
            .as_deref()
            .or(self.schedule.as_deref())
            .unwrap_or(match self.source {
                _ if self.task.is_some() => "Task",
                Source::Job => "A schedule proposed in chat",
                Source::FollowUp => "A follow-up proposed in chat",
                Source::Browse => "A web visit proposed in chat",
                Source::Draft => "A draft",
                Source::Question => "Chat",
            })
    }
}

/// The task board, as the caller found it. Off is the owner's setting and is
/// no gap; unread is.
pub enum Board<'a> {
    Off,
    Unread,
    Read(&'a Value),
}

#[derive(Debug, Default, Serialize)]
pub struct Listing {
    pub items: Vec<Ask>,
    pub gaps: BTreeSet<&'static str>,
}

/// A count of closed decisions only. A missing close time is not a fast answer.
#[derive(Debug, Default, Serialize)]
pub struct Count {
    pub over_three_days: usize,
    pub gaps: BTreeSet<&'static str>,
}

#[derive(Default)]
struct Survey {
    list: Listing,
    over_three_days: usize,
    history: bool,
}

impl Survey {
    fn rows<T>(&mut self, name: &'static str, result: Result<(Vec<T>, usize)>) -> Vec<T> {
        let (rows, skipped) = result.unwrap_or_else(|_| (vec![], 1));
        if skipped > 0 {
            self.list.gaps.insert(name);
        }
        rows
    }

    fn record(&mut self, ask: Ask, open: bool, end: Option<DateTime<Utc>>) {
        if open && !self.history {
            if ask.since.is_none() {
                self.list.gaps.insert("opening times");
            }
            self.list.items.push(ask);
        } else if !open && self.history {
            match ask.since.zip(end) {
                Some((start, end)) if start <= end => {
                    self.over_three_days += usize::from(end - start > Duration::days(3));
                }
                _ => {
                    self.list.gaps.insert("decision times");
                }
            }
        }
    }

    fn read(outbox: Result<PathBuf>, current: Option<&RunRecord>, history: bool) -> Self {
        let mut s = Self {
            history,
            ..Self::default()
        };
        for q in s.rows(
            "questions",
            QuestionStore::default_root().and_then(|root| QuestionStore::at(root).items_counting()),
        ) {
            let end = q
                .dismissed_at
                .as_ref()
                .or(q.answered_at.as_ref())
                .and_then(|t| t.parse().ok());
            let open = q.is_open();
            s.record(Ask::parked(q), open, end);
        }
        for p in s.rows(
            "jobs",
            JobProposalStore::default_root()
                .and_then(|root| JobProposalStore::open_unchecked(root).items_counting()),
        ) {
            let (open, tainted) = (p.is_proposed(), p.armed());
            s.record(
                Ask {
                    handle: Some(p.name),
                    ..Ask::new(
                        Source::Job,
                        p.id,
                        p.session_id,
                        Some(p.proposed_at),
                        tainted,
                    )
                },
                open,
                p.decided_at,
            );
        }
        for p in s.rows(
            "follow-ups",
            FollowUpStore::default_root()
                .and_then(|root| FollowUpStore::open_unchecked(root).items_counting()),
        ) {
            let (open, tainted) = (p.is_proposed(), p.armed());
            s.record(
                Ask::new(
                    Source::FollowUp,
                    p.id,
                    p.session_id,
                    Some(p.proposed_at),
                    tainted,
                ),
                open,
                p.decided_at,
            );
        }
        for p in s.rows(
            "browses",
            BrowseProposalStore::default_root()
                .and_then(|root| BrowseProposalStore::open_unchecked(root).items_counting()),
        ) {
            let (open, tainted) = (p.is_proposed(), p.read_outside());
            s.record(
                Ask::new(
                    Source::Browse,
                    p.id,
                    p.session_id,
                    Some(p.proposed_at),
                    tainted,
                ),
                open,
                p.decided_at,
            );
        }
        let drafts = s.rows(
            "drafts",
            outbox.and_then(|root| {
                if !root.try_exists()? {
                    return Ok((vec![], 0));
                }
                OutboxStore::at(root).items_counting()
            }),
        );
        let drafts: Vec<_> = drafts
            .into_iter()
            .filter(|d| {
                (d.author() == Author::Model
                    || (d.author() == Author::Harness
                        && d.work_review().is_some_and(|r| r.reminder.is_some())))
                    && (d.status == "pending") != history
                    && (d.session_id.is_some() || d.task_mail.is_some())
            })
            .collect();
        if drafts.is_empty()
            && !s
                .list
                .items
                .iter()
                .any(|a| a.source != Source::Question || a.action == Action::AnswerWait)
        {
            return s;
        }
        let workflows = s.rows(
            "workflows",
            WorkflowStore::default_store()
                .and_then(|store| store.readable().map(|(rows, errors)| (rows, errors.len()))),
        );
        let mut runs = Runs::default();
        runs.index(&workflows);
        for ask in &mut s.list.items {
            if ask.action == Action::AnswerWait {
                ask.waiting = workflows
                    .iter()
                    .find(|w| Some(&w.id) == ask.task.as_ref())
                    .and_then(|w| w.wait.as_ref())
                    .filter(|wait| wait.open())
                    .and_then(crate::wait::Wait::people);
            }
        }
        // Only sessions with a candidate matter. The firing schedule's row
        // has not reached runs.jsonl when delivery is assembled.
        let sessions: BTreeSet<_> = drafts
            .iter()
            .filter_map(|d| d.session_id.as_deref())
            .chain(
                s.list
                    .items
                    .iter()
                    .filter(|a| a.source != Source::Question)
                    .map(|a| a.session.as_str()),
            )
            .collect();
        let scan = TriggerStore::default_root().and_then(|root| {
            if !root.try_exists()? {
                return Ok(0);
            }
            let store = TriggerStore::existing_at(&root)
                .ok_or_else(|| anyhow::anyhow!("missing trigger directory"))?;
            store.scan_runs_rev(|r| {
                if r.session_id
                    .as_deref()
                    .is_some_and(|id| sessions.contains(id))
                {
                    runs.schedule(&r);
                }
                true
            })
        });
        if !matches!(scan, Ok(0)) {
            s.list.gaps.insert("schedule runs");
        }
        if let Some(row) = current {
            runs.schedule(row);
        }
        if drafts.iter().any(|d| {
            d.session_id
                .as_ref()
                .is_some_and(|id| runs.tasks.contains_key(id))
                && d.task_mail.is_none()
        }) {
            let posts = NotificationStore::default_root()
                .and_then(|dir| NotificationStore::at(dir).list(usize::MAX));
            for item in s.rows("run notices", posts.map(|p| (p.items, p.unreadable))) {
                let n = item.notification;
                if n.source == RunSource::Task && n.staged {
                    if let Some(session) = n.session {
                        runs.posts.entry((session, n.name)).or_default().push(n.at);
                    }
                }
            }
        }
        for a in &mut s.list.items {
            if a.source == Source::Question {
                continue;
            }
            a.schedule = runs.schedule_at(a);
            if a.schedule.is_none() {
                a.task = runs.task_at(a);
            }
        }
        for draft in drafts {
            if draft.created_at.parse::<Time>().is_err() {
                s.list.gaps.insert("draft times");
            }
            if let Some(a) = runs.draft(&draft) {
                s.record(
                    a,
                    draft.status == "pending",
                    draft.resolved_at.and_then(|t| t.parse().ok()),
                );
            }
        }
        s
    }
}

type Time = DateTime<Utc>;

#[derive(Default)]
struct Runs {
    schedules: HashMap<String, (Time, Option<Time>, String)>,
    tasks: HashMap<String, Vec<(Time, Time, String)>>,
    wakes: HashMap<String, Vec<(Time, Time)>>,
    posts: HashMap<(String, String), Vec<Time>>,
    awaiting_release: HashMap<String, String>,
}

impl Runs {
    fn index(&mut self, workflows: &[Workflow]) {
        for w in workflows {
            // A reply watch cannot begin until this particular draft goes out.
            if let (Some(task), Some(wait)) = (&w.task_id, &w.wait) {
                if wait.open()
                    && wait
                        .reply
                        .as_ref()
                        .is_some_and(crate::wait::Reply::awaiting_send)
                {
                    self.awaiting_release
                        .insert(wait.what.clone(), task.clone());
                }
            }
            let mut start = None;
            let mut wake = None;
            for event in &w.events {
                match event.kind.as_str() {
                    "started" => start = Some(event),
                    "run_finished" | "failed" => {
                        if let Some((s, task)) = start.take().zip(w.task_id.as_ref()) {
                            self.tasks.entry(s.detail.clone()).or_default().push((
                                s.at,
                                event.at,
                                task.clone(),
                            ));
                        }
                    }
                    FOLLOW_UP_WOKEN => wake = Some(event),
                    FOLLOW_UP_ASKED | FOLLOW_UP_ANSWERED | FOLLOW_UP_FAILED => {
                        if let Some(s) = wake.take() {
                            let session = if s.detail.is_empty() {
                                w.session_id.as_deref()
                            } else {
                                Some(s.detail.as_str())
                            };
                            if let Some(id) = session {
                                self.wakes
                                    .entry(id.to_owned())
                                    .or_default()
                                    .push((s.at, event.at));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn schedule(&mut self, row: &RunRecord) {
        if let Some(id) = &row.session_id {
            self.schedules.insert(
                id.clone(),
                (row.started_at, row.finished_at, row.trigger.clone()),
            );
        }
    }

    fn schedule_at(&self, a: &Ask) -> Option<String> {
        let (start, end, name) = self.schedules.get(&a.session)?;
        let at = a.since?;
        (*start <= at && end.is_none_or(|t| at <= t)).then(|| name.clone())
    }

    fn task_at(&self, a: &Ask) -> Option<String> {
        let at = a.since?;
        self.tasks
            .get(&a.session)?
            .iter()
            .find(|(start, end, _)| (*start..=*end).contains(&at))
            .map(|(_, _, id)| id.clone())
    }

    fn draft(&self, d: &OutboxItem) -> Option<Ask> {
        let mut a = Ask::new(
            Source::Draft,
            d.id.clone(),
            d.session_id.clone().unwrap_or_default(),
            d.created_at.parse().ok(),
            d.taint.untrusted,
        );
        a.action = Action::ReviewDraft;
        if let Some(mail) = &d.task_mail {
            a.task = Some(mail.task.clone());
            if self.awaiting_release.get(&d.id) == Some(&mail.task) {
                a.blocks = Blocks::Stopped;
            }
        } else if let Some(name) = self.schedule_at(&a) {
            a.schedule = Some(name);
        } else {
            let at = a.since?;
            let woke = self.wakes.get(&a.session).is_some_and(|windows| {
                windows
                    .iter()
                    .any(|(start, end)| (*start..=*end).contains(&at))
            });
            // Owner chat also claims a task workflow, and finish_task links
            // *all* drafts from its session. Only an unattended task posts.
            a.task = self.task_at(&a);
            if !woke {
                let task = a.task.as_ref()?;
                let posts = self.posts.get(&(a.session.clone(), task.clone()))?;
                self.tasks
                    .get(&a.session)?
                    .iter()
                    .find(|(start, end, id)| {
                        id == task
                            && *start <= at
                            && posts.iter().any(|post| (at..=*end).contains(post))
                    })?;
            }
        }
        Some(a)
    }
}

/// Resolve the same outbox as the owner's Drafts view.
pub fn outbox_root() -> Result<PathBuf> {
    match crate::config::Config::load_global()?.outbox.dir {
        Some(dir) => Ok(dir),
        None => OutboxStore::default_root(),
    }
}

pub fn closed_over_three_days() -> Count {
    let s = Survey::read(outbox_root(), None, true);
    Count {
        over_three_days: s.over_three_days,
        gaps: s.list.gaps,
    }
}

impl Listing {
    pub fn read(outbox: Result<PathBuf>, current: Option<&RunRecord>) -> Self {
        Survey::read(outbox, current, false).list
    }

    pub fn needs_board(&self) -> bool {
        self.items.iter().any(|a| {
            a.task.is_some() || (a.action == Action::ReviewProposal && a.schedule.is_none())
        })
    }

    /// The host alone knows how to reach kg_task_list. Keep the direct
    /// pointers even if it is unavailable. A shared chat is not a task id.
    pub fn ordered(mut self, board: Board) -> Self {
        let off = matches!(board, Board::Off);
        let board = match board {
            Board::Read(rows) => Some(rows),
            Board::Off | Board::Unread => None,
        };
        let rows = board.and_then(|b| b["items"].as_array());
        let today = board.and_then(|b| b["today"].as_str()?.parse::<NaiveDate>().ok());
        if !off
            && self.needs_board()
            && (rows.is_none() || board.is_some_and(|b| b["truncated"] == true))
        {
            self.gaps.insert("tasks");
        }
        let mut by_id = HashMap::new();
        let mut by_session = HashMap::new();
        for t in rows.into_iter().flatten() {
            let Some(id) = t["id"].as_str() else {
                self.gaps.insert("tasks");
                continue;
            };
            by_id.insert(id, t);
            if let Some(session) = t["session"].as_str().filter(|s| !s.is_empty()) {
                by_session
                    .entry(session)
                    .and_modify(|id| *id = None)
                    .or_insert(Some(id));
            }
        }
        let mut stopped = BTreeSet::new();
        for a in &mut self.items {
            if a.task.is_none() && a.schedule.is_none() && a.action == Action::ReviewProposal {
                a.task = by_session
                    .get(a.session.as_str())
                    .copied()
                    .flatten()
                    .map(str::to_owned);
            }
            let Some(id) = &a.task else {
                continue;
            };
            if a.blocks == Blocks::Stopped {
                stopped.insert(id.clone());
            }
            let Some(t) = by_id.get(id.as_str()) else {
                continue;
            };
            a.name = t["name"].as_str().map(str::to_owned);
            if t["status"]
                .as_str()
                .is_some_and(crate::closure::is_closed_status)
            {
                continue;
            }
            a.due_at = t["due_at"].as_str().and_then(|s| s.parse().ok());
            if !t["due_at"].is_null() && a.due_at.is_none() {
                self.gaps.insert("task dates");
            }
            if t["overdue"] == true || a.due_at.zip(today).is_some_and(|(due, today)| due < today) {
                a.blocks = Blocks::Overdue;
            } else if a.due_at.is_some() {
                a.blocks = Blocks::Due;
            }
        }
        // The first row in each task sets its place. Sort equal priorities by
        // oldest ask, then extract each group in that same chronological order.
        for a in &mut self.items {
            if a.blocks == Blocks::Other && a.task.as_ref().is_some_and(|id| stopped.contains(id)) {
                a.blocks = Blocks::Stopped;
            }
        }
        self.items.sort_by(|a, b| {
            let rank = |a: &Ask| {
                (
                    a.blocks,
                    (a.blocks == Blocks::Due).then_some(a.due_at),
                    a.since.is_none(),
                    a.since,
                    a.source,
                )
            };
            rank(a).cmp(&rank(b)).then_with(|| a.id.cmp(&b.id))
        });
        let mut groups = HashMap::new();
        for (i, a) in self.items.iter().enumerate() {
            if let Some(task) = &a.task {
                groups.entry(task.clone()).or_insert(i);
            }
        }
        let mut rows: Vec<_> = self.items.into_iter().enumerate().collect();
        rows.sort_by_key(|(i, a)| {
            a.task
                .as_ref()
                .and_then(|id| groups.get(id))
                .copied()
                .unwrap_or(*i)
        });
        self.items = rows.into_iter().map(|(_, a)| a).collect();
        self
    }

    /// Delivery text only. Never render question, option, draft or proposal
    /// text. Keep even a multi-line board name inside one short line.
    pub fn briefing(&self, now: Time) -> Option<String> {
        let n = self.items.len();
        if n == 0 {
            return None;
        }
        let mut lines = vec![format!(
            "{}{} thing{} waiting on you",
            // The board only names and dates a row. It never adds one, so not
            // reading it leaves the count whole.
            if self.gaps.iter().all(|gap| *gap == "tasks") {
                ""
            } else {
                "At least "
            },
            n,
            if n == 1 { "" } else { "s" }
        )];
        for a in self.items.iter().take(10) {
            let label = briefing_name(a.label());
            let age = match a.since.map(|start| (now - start).num_minutes()) {
                Some(m) if m >= 1440 => format!("{}d", m / 1440),
                Some(m) if m >= 60 => format!("{}h", m / 60),
                Some(m) if m >= 0 => format!("{m}m"),
                _ => "unknown".into(),
            };
            lines.push(format!("{} · {} · waiting {age}", a.kind.word(), label));
        }
        if n > 10 {
            lines.push(format!("and {} more", n - 10));
        }
        Some(lines.join("\n"))
    }
}

/// One short line for an owner delivery, even for a name copied from mail.
pub(crate) fn briefing_name(name: &str) -> String {
    let label: String = name
        .chars()
        .take(72)
        .map(|c| {
            if c.is_control()
                || crate::title::is_format_char(c)
                || matches!(c, '\u{2028}' | '\u{2029}')
            {
                ' '
            } else {
                c
            }
        })
        .collect();
    label.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use serde_json::json;

    fn at(day: i64) -> Time {
        "2032-03-01T12:00:00Z".parse::<Time>().unwrap() + Duration::days(day)
    }

    fn question(id: &str, task: Option<&str>, day: i64) -> Question {
        serde_json::from_value(json!({
            "id":id,"status":"open","question":"Private question text","session_id":"fog",
            "task_id":task,"asked_at": at(day)
        }))
        .unwrap()
    }

    #[test]
    fn kind_action_and_warning_come_from_the_question_record() {
        let mut q = question("lamp", None, 0);
        q.resume = Resume::Chat;
        let a = Ask::parked(q.clone());
        assert_eq!(
            (a.kind, a.action, a.tainted),
            (Kind::Tell, Action::AnswerInChat, true)
        );
        assert!(!serde_json::to_string(&a)
            .unwrap()
            .contains("Private question"));
        q.taint.untrusted = false;
        q.options.push("Blue".into());
        q.resume = Resume::Background;
        let a = Ask::parked(q.clone());
        assert_eq!(
            (a.kind, a.action, a.tainted),
            (Kind::Decide, Action::Answer, false)
        );
        q.kind = QuestionKind::Plan;
        let a = Ask::parked(q.clone());
        assert_eq!((a.kind, a.action), (Kind::Approve, Action::ApprovePlan));
        q.kind = QuestionKind::Wait;
        q.options.clear();
        let a = Ask::parked(q);
        assert_eq!((a.kind, a.action), (Kind::Decide, Action::AnswerWait));
        assert_eq!(serde_json::to_string(&Kind::Do).unwrap(), "\"do\"");
    }

    #[test]
    fn ordered_by_block_then_age_with_adjacent_task_rows() {
        let mut s = Listing::default();
        for (id, task, day) in [
            ("late", Some("shore"), 5),
            ("other", None, 0),
            ("next", Some("cloud"), 4),
            ("first", Some("shore"), 1),
            ("stopped", Some("road"), 0),
            ("sooner", Some("wind"), 6),
            ("also", Some("mist"), 2),
        ] {
            s.items.push(Ask::parked(question(id, task, day)));
        }
        let mut q = question("morning", None, 1);
        q.trigger = Some("brief".into());
        s.items.push(Ask::parked(q));
        let board = json!({"today":"2032-03-07","items":[
            {"name":"Blue","id":"shore","due_at":"2032-03-05"},
            {"name":"Blue","id":"mist","overdue":true},
            {"name":"Blue","id":"wind","due_at":"2032-03-08"},
            {"name":"Red","id":"cloud","due_at":"2032-03-09"},
            {"name":"Red","id":"road"}
        ]});
        let s = s.ordered(Board::Read(&board));
        assert_eq!(
            s.items.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["first", "late", "also", "sooner", "next", "stopped", "morning", "other"]
        );
        assert!(s.gaps.is_empty());
        assert_eq!(s.items[0].name.as_deref(), Some("Blue"));
    }

    #[test]
    fn a_board_that_is_off_is_no_gap_and_an_unread_one_leaves_the_count_whole() {
        let waiting = |gap: Option<&'static str>| Listing {
            items: vec![Ask::new(
                Source::Job,
                "j".into(),
                "mist".into(),
                Some(at(0)),
                true,
            )],
            gaps: gap.into_iter().collect(),
        };
        let off = waiting(None).ordered(Board::Off);
        assert!(off.gaps.is_empty());
        let unread = waiting(None).ordered(Board::Unread);
        assert!(unread.gaps.contains("tasks"));
        for list in [off, unread] {
            assert!(list.briefing(at(1)).unwrap().starts_with("1 thing "));
        }
        let short = waiting(Some("drafts")).ordered(Board::Off);
        assert!(short
            .briefing(at(1))
            .unwrap()
            .starts_with("At least 1 thing "));
    }

    #[test]
    fn briefing_is_bounded_single_line_metadata_only() {
        let mut s = Listing::default();
        assert!(s.briefing(at(2)).is_none());
        for i in 0..12 {
            let mut a = Ask::parked(question(&format!("item-{i}"), Some("task"), 0));
            a.name = Some(format!("Box\n{i}"));
            a.handle = Some("model-chosen".into());
            s.items.push(a);
        }
        let footer = s.briefing(at(2)).unwrap();
        assert!(footer.starts_with("12 things waiting on you\ntell · Box 0 · waiting 2d\n"));
        assert!(footer.ends_with("Box 9 · waiting 2d\nand 2 more"));
        assert_eq!(footer.lines().count(), 12);
        assert!(!footer.contains("Private") && !footer.contains("item-"));
        assert!(!footer.contains("model-chosen"));
    }

    #[test]
    fn a_task_chat_is_not_a_delegation_and_only_the_watched_draft_blocks_release() {
        let dir = TestDir::new("ask-task");
        let mut d = OutboxStore::open(dir.join("box"))
            .unwrap()
            .stage(
                "post",
                crate::outbox::OutboxKind::Message,
                json!({}),
                Default::default(),
                crate::outbox::Provenance {
                    session_id: Some("sky".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let mut w = Workflow::new(
            "lamps".into(),
            "Review lamps".into(),
            dir.to_path_buf(),
            at(0),
        );
        w.task_id = Some("lamps".into());
        w.outbox.push(d.id.clone());
        w.record("started", "sky", at(0));
        w.record("run_finished", "", at(2));
        w.record("started", "sky", at(3));
        w.record("run_finished", "", at(5));
        w.wait = Some(serde_json::from_value(json!({
            "id":"rain","kind":"reply","what":d.id,"then":"Check lamps.","wakes":0,
            "since":at(4),"deadline":at(9),"session":"sky","state":"waiting",
            "reply":{"from":"rain@example.com","days":3,"root":dir.join("box"),"server":"post","release":"pending"}
        })).unwrap());
        let mut runs = Runs::default();
        runs.index(&[w]);
        runs.posts
            .insert(("sky".into(), "lamps".into()), vec![at(5)]);
        d.created_at = at(1).to_rfc3339();
        assert!(runs.draft(&d).is_none());
        d.created_at = at(4).to_rfc3339();
        assert_eq!(runs.draft(&d).unwrap().task.as_deref(), Some("lamps"));
        d.task_mail = Some(crate::outbox::TaskMail {
            work: None,
            task: "lamps".into(),
            server: "post".into(),
        });
        assert_eq!(runs.draft(&d).unwrap().blocks, Blocks::Stopped);
        d.id = "other".into();
        assert_eq!(runs.draft(&d).unwrap().blocks, Blocks::Other);
    }

    #[test]
    fn a_session_join_does_not_claim_the_owners_turn_before_or_after_the_run() {
        let dir = TestDir::new("ask-runs");
        let mut d = OutboxStore::open(dir.join("box"))
            .unwrap()
            .stage(
                "post",
                crate::outbox::OutboxKind::Message,
                json!({"body":"private draft"}),
                Default::default(),
                crate::outbox::Provenance {
                    session_id: Some("fog".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let mut w = Workflow::new(
            "tide".into(),
            "Do not quote".into(),
            dir.to_path_buf(),
            at(0),
        );
        w.record(FOLLOW_UP_WOKEN, "fog", at(1));
        w.record(FOLLOW_UP_ANSWERED, "fog", at(2));
        let mut runs = Runs::default();
        runs.index(&[w]);
        let mut row = RunRecord::started("clouds", None, true);
        row.started_at = at(3);
        row.finished_at = Some(at(4));
        row.session_id = Some("fog".into());
        runs.schedule(&row);
        for day in [0, 5] {
            d.created_at = at(day).to_rfc3339();
            assert!(runs.draft(&d).is_none());
        }
        d.created_at = at(1).to_rfc3339();
        let a = runs.draft(&d).unwrap();
        assert!(a.schedule.is_none());
        assert_eq!((a.kind, a.action), (Kind::Approve, Action::ReviewDraft));
        d.created_at = at(4).to_rfc3339();
        let a = runs.draft(&d).unwrap();
        assert_eq!(a.label(), "clouds");
        assert!(!serde_json::to_string(&a).unwrap().contains("private draft"));
        d.session_id = Some("mist".into());
        assert!(runs.draft(&d).is_none());
    }
}
