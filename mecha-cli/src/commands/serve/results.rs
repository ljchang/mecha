//! Autopilot and Review share one optional owner verdict per finished run.
//! Review groups unread scheduled runs and shows woken follow-ups. Each
//! action names only one run. The board still owns task completion.
//!
//! **What a card carries is the run's own.** A trigger card shows the answer
//! of the trigger's own run — the last assistant text before the session's
//! first outcome record (`Session::first_run_answer`) — never the
//! transcript's last words, which become the owner's once they open the
//! run's chat and carry on; and the drafts its session staged up to the run's
//! end. A run that parked a question went on as the owner's turn in its chat,
//! and a woken follow-up runs inside the chat it was proposed in: a message
//! has no time of its own, so neither card guesses at an answer — each points
//! at its chat.
//!
//! **Unknown is not unread.** A verdict store that cannot be read is the
//! endpoint's error, never every run shown as new.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use mecha_core::agent::Taint;
use mecha_core::results::{Kind as VerdictKind, Record, Verdict, VerdictStore};

use super::background::{self, Kind, RunRow, RunState, Section};

type St = State<super::WebState>;

/// How much of an answer one card carries. A briefing is a few hundred
/// words; a run that wrote more is read in its chat.
pub(super) const ANSWER_MAX: usize = 12_000;

/// One draft a run staged, as the card lists it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub(super) struct Draft {
    pub id: String,
    pub tool: String,
    pub summary: String,
    pub status: String,
}

/// One unread result.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub(super) struct Card {
    /// The run: what a verdict names, and the page's key for the card.
    pub id: String,
    pub kind: Kind,
    /// The trigger's name, or the follow-up's workflow id: the job.
    pub job: String,
    /// What the card is titled: the trigger's name or the follow-up's words.
    pub name: String,
    pub state: RunState,
    pub finished_at: Option<DateTime<Utc>>,
    /// The run's session — what *Open chat* opens.
    pub session: String,
    /// The run parked a question and went on as the owner's turn in its
    /// chat, so its answer is the chat's.
    pub resumed: bool,
    pub taint: Option<Taint>,
    /// Why it failed, or what became of its question.
    pub detail: Option<String>,
    /// Earlier unread runs of the same trigger, by run id, newest first.
    pub earlier: Vec<String>,
    /// The trigger run's own answer; `None` when it has none or it was not
    /// read.
    pub answer: Option<String>,
    /// The answer was cut at [`ANSWER_MAX`].
    pub answer_cut: bool,
    /// The drafts the run staged (trigger runs only).
    pub drafts: Vec<Draft>,
    /// The outbox could not be read, so `drafts` says nothing.
    pub drafts_error: Option<String>,
}

/// The result on a finished Autopilot card. The id is opaque to the page.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub(super) struct RunResult {
    id: String,
    verdict: Option<Verdict>,
    unread: bool,
}

/// Preserve both historical keys. A task can reuse a session on each
/// delegation, and a follow-up can wake inside either kind of chat.
pub(super) fn run_id(r: &RunRow) -> Option<String> {
    if !matches!(r.state, RunState::Done | RunState::Failed) {
        return None;
    }
    match r.kind {
        Kind::Trigger => Some(schedule_id(&r.name, r.session.as_deref(), r.started_at?)),
        Kind::FollowUp => Some(format!("followup:{}", r.workflow.as_deref()?)),
        Kind::Task => Some(match &r.run_id {
            Some(id) => format!("task:{id}"),
            // Older board rows can have a transcript without a workflow.
            None => format!(
                "task:legacy:{}:{}:{}",
                r.task.as_deref()?,
                r.session.as_deref()?,
                r.finished_at.map(|at| at.to_rfc3339()).unwrap_or_default()
            ),
        }),
    }
}

/// A schedule can fail before creating a transcript.
pub(super) fn schedule_id(name: &str, session: Option<&str>, start: DateTime<Utc>) -> String {
    session
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("schedule:{name}:{}", start.to_rfc3339()))
}

#[derive(Default)]
pub(super) struct History {
    judged: HashMap<String, Verdict>,
    read: HashSet<String>,
    pub unreadable: usize,
}

impl History {
    pub(super) fn result(&self, row: &RunRow) -> Option<RunResult> {
        let id = run_id(row)?;
        let verdict = self.judged.get(&id).copied();
        // Only these two sources have a Results inbox. Task alerts live in the bell.
        let unread = row.kind != Kind::Task
            && row.session.as_deref().is_some_and(|s| !s.trim().is_empty())
            && verdict.is_none()
            && !self.read.contains(&id);
        Some(RunResult {
            id,
            verdict,
            unread,
        })
    }
}

pub(super) fn history() -> anyhow::Result<History> {
    let root = VerdictStore::default_root()?;
    let Some(store) = VerdictStore::existing_at(&root) else {
        return Ok(History::default());
    };
    let (judged, skipped) = store.latest()?;
    let (read, torn) = store.read_ids()?;
    Ok(History {
        judged,
        read,
        unreadable: skipped + torn,
    })
}

/// One card per schedule, newest unread run first, and one per follow-up.
fn cards(triggers: &[RunRow], follow_ups: &[RunRow], history: &History) -> Vec<Card> {
    let unread_id = |r: &RunRow| {
        history
            .result(r)
            .filter(|result| result.unread)
            .map(|result| result.id)
    };
    let mut out: Vec<Card> = Vec::new();
    let mut by_trigger: HashMap<String, usize> = HashMap::new();
    for r in triggers {
        let Some(id) = unread_id(r) else { continue };
        if let Some(&i) = by_trigger.get(&r.name) {
            out[i].earlier.push(id);
            continue;
        }
        by_trigger.insert(r.name.clone(), out.len());
        out.push(card_of(r, id, r.name.clone()));
    }
    for r in follow_ups {
        let Some(id) = unread_id(r) else { continue };
        let job = r.workflow.clone().unwrap_or_else(|| r.name.clone());
        out.push(card_of(r, id, job));
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.finished_at));
    out
}

fn card_of(r: &RunRow, id: String, job: String) -> Card {
    Card {
        id,
        kind: r.kind,
        job,
        name: r.name.clone(),
        state: r.state,
        finished_at: r.finished_at,
        session: r.session.clone().unwrap_or_default(),
        resumed: r.question.is_some(),
        taint: r.taint,
        detail: r.detail.clone(),
        earlier: Vec::new(),
        answer: None,
        answer_cut: false,
        drafts: Vec::new(),
        drafts_error: None,
    }
}

/// What [`read_cards`] found.
pub(super) struct Read {
    pub cards: Vec<Card>,
    /// Ledger, marker and verdict lines that could not be read.
    pub unreadable: usize,
    /// The trigger ledger stopped at its row cap: older runs exist, and an
    /// `earlier` count may be short.
    pub truncated: bool,
}

/// The rows and verdicts behind the cards, or the one reason they cannot be
/// read. Either store section's error is the whole answer's: a card list
/// missing a store reads exactly like a store with nothing finished.
fn read_cards(schedule_run: Option<&str>) -> Result<Read, String> {
    // Background's own store reads, so the two views cannot disagree about
    // which runs exist or how a run ended.
    let (triggers, follow_ups) = background::default_stores(Utc::now());
    let (triggers, t_unreadable, truncated) = rows_or_err("scheduled runs", triggers)?;
    if let Some(id) = schedule_run {
        let cards = triggers
            .iter()
            .find(|r| run_id(r).as_deref() == Some(id) && r.session.as_deref() == Some(id))
            .map(|r| card_of(r, id.into(), r.name.clone()))
            .into_iter()
            .collect();
        return Ok(Read {
            cards,
            unreadable: t_unreadable,
            truncated,
        });
    }
    let (follow_ups, f_unreadable, _) = rows_or_err("follow-ups", follow_ups)?;
    let history = history().map_err(|e| format!("reading your results: {e:#}"))?;
    Ok(Read {
        cards: cards(&triggers, &follow_ups, &history),
        unreadable: t_unreadable + f_unreadable + history.unreadable,
        truncated,
    })
}

/// The Results pane as one row of `mecha review queues`: how many cards
/// wait, a line of detail, and when the oldest card's run ended.
pub(crate) struct Waiting {
    /// `None` when the count cannot be claimed: a store could not be read,
    /// or a line in one could not. An unreadable verdict may hide a card
    /// the owner already judged and an unreadable run may hide a card, so
    /// neither direction is a floor.
    pub depth: Option<usize>,
    pub detail: String,
    /// A card is its trigger's newest unread run, so this is the oldest
    /// card, never the oldest run riding on one.
    pub oldest: Option<DateTime<Utc>>,
}

/// What waits in Results, from the read the pane itself makes, so the queue
/// row and the pane cannot count differently.
pub(crate) fn waiting() -> Waiting {
    waiting_of(read_cards(None))
}

fn waiting_of(read: Result<Read, String>) -> Waiting {
    let read = match read {
        Ok(read) => read,
        Err(error) => {
            return Waiting {
                depth: None,
                detail: error,
                oldest: None,
            }
        }
    };
    if read.unreadable > 0 {
        // No age beside a count that is not claimed, as the other rows do.
        return Waiting {
            depth: None,
            detail: format!("{} line(s) could not be read", read.unreadable),
            oldest: None,
        };
    }
    let oldest = read.cards.iter().filter_map(|c| c.finished_at).min();
    let failed = read
        .cards
        .iter()
        .filter(|c| c.state == RunState::Failed)
        .count();
    let mut detail = match (read.cards.len(), failed) {
        (0, _) => "nothing finished and unread in the past seven days".to_string(),
        (_, 0) => "finished runs to read in the web app's Results".to_string(),
        (n, failed) => {
            format!("{failed} of {n} failed; finished runs to read in the web app's Results")
        }
    };
    if read.truncated {
        detail.push_str("; older runs exist past the ledger's row cap");
    }
    Waiting {
        depth: Some(read.cards.len()),
        detail,
        oldest,
    }
}

fn rows_or_err(what: &str, s: Section<RunRow>) -> Result<(Vec<RunRow>, usize, bool), String> {
    match s {
        Section::Rows {
            rows,
            unreadable,
            truncated,
        } => Ok((rows, unreadable, truncated)),
        Section::Error { error } => Err(format!("{what}: {error}")),
        Section::Unavailable { unavailable } => Err(format!("{what}: {unavailable}")),
    }
}

/// The answer of the first run in transcript `id`, bounded. `None` when the
/// id is not a bare file name, the transcript is gone, or that run said
/// nothing.
fn run_answer(dir: &Path, id: &str) -> Option<(String, bool)> {
    if !super::board::is_bare_path_component(id) {
        return None;
    }
    let path = dir.join(format!("{id}.jsonl"));
    let text = mecha_core::session::Session::first_run_answer(&path).ok()??;
    Some(bounded(text))
}

/// How long after a run's recorded end a draft still counts as its own: the
/// ledger row is written after the loop returns, so a draft staged on the
/// last turn can be stamped a moment later than nothing — never a minute.
const DRAFT_SLACK: chrono::Duration = chrono::Duration::seconds(60);

/// Whether a draft stamped `created_at` belongs to a run that ended at
/// `finished`. A draft the owner's later turns in the run's chat staged is
/// not the run's; one whose time cannot be read is kept, since its session
/// is the run's and dropping it would hide a draft waiting in the Outbox.
pub(super) fn drafted_by_run(created_at: &str, finished: Option<DateTime<Utc>>) -> bool {
    let (Some(end), Ok(at)) = (finished, DateTime::parse_from_rfc3339(created_at)) else {
        return true;
    };
    at.with_timezone(&Utc) <= end + DRAFT_SLACK
}

pub(super) fn bounded(text: String) -> (String, bool) {
    if text.chars().count() <= ANSWER_MAX {
        return (text, false);
    }
    let mut cut: String = text.chars().take(ANSWER_MAX).collect();
    cut.push('…');
    (cut, true)
}

/// Fill each trigger card's answer and drafts. One transcript read per
/// card, and one outbox listing for all of them. A run that parked a
/// question went on in its chat, so it gets neither (module doc).
fn fill(cards: &mut [Card], outbox_root: &Path) {
    let own = |c: &Card| c.kind == Kind::Trigger && !c.resumed;
    let sessions = mecha_core::session::Session::default_dir().ok();
    let ends: HashMap<&str, Option<DateTime<Utc>>> = cards
        .iter()
        .filter(|c| own(c))
        .map(|c| (c.session.as_str(), c.finished_at))
        .collect();
    let mut drafts: HashMap<String, Vec<Draft>> = HashMap::new();
    // An outbox that cannot be read is said on every card it would have
    // filled, never shown as "no drafts"; one that does not exist yet has
    // staged nothing.
    let mut outbox_error: Option<String> = None;
    if !ends.is_empty() && outbox_root.is_dir() {
        match mecha_core::outbox::OutboxStore::open(outbox_root).and_then(|s| s.items()) {
            Ok(items) => {
                for item in items {
                    let Some(s) = item.session_id.as_deref() else {
                        continue;
                    };
                    if ends
                        .get(s)
                        .is_some_and(|end| drafted_by_run(&item.created_at, *end))
                    {
                        drafts.entry(s.to_string()).or_default().push(Draft {
                            id: item.id.clone(),
                            tool: item.tool.clone(),
                            summary: item.summary.clone(),
                            status: item.status.clone(),
                        });
                    }
                }
            }
            Err(e) => outbox_error = Some(format!("{e:#}")),
        }
    }
    for c in cards.iter_mut().filter(|c| own(c)) {
        if let Some(dir) = &sessions {
            if let Some((text, cut)) = run_answer(dir, &c.session) {
                c.answer = Some(text);
                c.answer_cut = cut;
            }
        }
        c.drafts = drafts.remove(&c.session).unwrap_or_default();
        c.drafts_error = outbox_error.clone();
    }
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    /// Only how many — Home's line, which skips reading answers and the
    /// outbox (the rows themselves still read a failed run's taint).
    count: Option<u8>,
    /// Drafts on Autopilot remain accessible after a result leaves Review.
    schedule_run: Option<String>,
}

/// GET /api/results — the cards, or `?count=1` for how many.
pub async fn list(State(state): St, Query(q): Query<ListQuery>) -> Response {
    let outbox_root = state.review.outbox_root.clone();
    let count_only = q.count.unwrap_or(0) != 0;
    let read = tokio::task::spawn_blocking(move || {
        let mut read = read_cards(q.schedule_run.as_deref())?;
        if !count_only {
            fill(&mut read.cards, &outbox_root);
        }
        Ok::<_, String>(read)
    })
    .await;
    match read {
        Ok(Ok(r)) if count_only => Json(serde_json::json!({
            "count": r.cards.len(),
            "unreadable": r.unreadable,
            "truncated": r.truncated,
        }))
        .into_response(),
        Ok(Ok(r)) => Json(serde_json::json!({
            "cards": r.cards,
            "unreadable": r.unreadable,
            "truncated": r.truncated,
        }))
        .into_response(),
        Ok(Err(e)) => Json(serde_json::json!({ "error": e })).into_response(),
        Err(e) => {
            Json(serde_json::json!({ "error": format!("reading the stores: {e}") })).into_response()
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerdictBody {
    id: String,
    verdict: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadBody {
    id: String,
}

pub async fn verdict(State(state): St, Json(body): Json<VerdictBody>) -> Response {
    let Some(verdict) = Verdict::from_owner(&body.verdict) else {
        return (
            StatusCode::BAD_REQUEST,
            "a verdict is useful or not_useful\n",
        )
            .into_response();
    };
    save(state, body.id, Some(verdict)).await
}

pub async fn mark_read(State(state): St, Json(body): Json<ReadBody>) -> Response {
    save(state, body.id, None).await
}

/// The unread runs of `row`'s schedule that started before it.
fn earlier_unread(rows: &[RunRow], row: &RunRow, history: &History) -> Vec<String> {
    rows.iter()
        .filter(|r| r.kind == Kind::Trigger && r.name == row.name && r.started_at < row.started_at)
        .filter_map(|r| history.result(r))
        .filter(|result| result.unread)
        .map(|result| result.id)
        .collect()
}

/// Recheck the same bounded feed as Autopilot, including the task gate.
/// An unread-only lookup would reject corrections and earlier runs.
async fn save(state: super::WebState, id: String, verdict: Option<Verdict>) -> Response {
    let now = Utc::now();
    let tasks = if id.starts_with("task:") {
        Some(background::task_section(&state, now).await)
    } else {
        None
    };
    let write = tokio::task::spawn_blocking(move || -> anyhow::Result<bool> {
        let section = tasks.unwrap_or_else(|| {
            let (triggers, follow_ups) = background::default_stores(now);
            if id.starts_with("followup:") {
                follow_ups
            } else {
                triggers
            }
        });
        let (rows, _, _) = rows_or_err("runs", section).map_err(anyhow::Error::msg)?;
        let Some(row) = rows.iter().find(|r| run_id(r).as_ref() == Some(&id)) else {
            return Ok(false);
        };
        let (kind, job) = match row.kind {
            Kind::Task => (VerdictKind::Task, row.task.as_ref()),
            Kind::Trigger => (VerdictKind::Trigger, Some(&row.name)),
            Kind::FollowUp => (VerdictKind::FollowUp, row.workflow.as_ref()),
        };
        let Some(job) = job else { return Ok(false) };
        // Acting on a schedule's run sets its earlier unread runs aside as
        // read, never as judged: five unread mornings are one act, not five.
        let earlier = match row.kind {
            Kind::Trigger => earlier_unread(&rows, row, &history()?),
            _ => Vec::new(),
        };
        // The owner's own act first: if the second write fails, the earlier
        // runs stay unread and visible, and a retry marks them.
        let store = VerdictStore::open(VerdictStore::default_root()?)?;
        if let Some(verdict) = verdict {
            store.append(&[Record {
                run: id,
                kind,
                job: job.clone(),
                verdict,
                at: Utc::now(),
            }])?;
        } else {
            store.mark_read(&[id], Utc::now())?;
        }
        if !earlier.is_empty() {
            store.mark_read(&earlier, Utc::now())?;
        }
        Ok(true)
    })
    .await;
    match write {
        Ok(Ok(true)) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(Ok(false)) => (StatusCode::CONFLICT, "no matching finished run\n").into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}\n")).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: Kind, name: &str, state: RunState, session: &str, mins_ago: i64) -> RunRow {
        let mut r = RunRow::new(kind, name.into(), state);
        r.session = Some(session.into());
        r.finished_at = Some(Utc::now() - chrono::Duration::minutes(mins_ago));
        r.started_at = r.finished_at;
        if kind == Kind::FollowUp {
            r.workflow = Some(format!("wf-{session}"));
        }
        r
    }

    fn read_of(cards: Vec<Card>, unreadable: usize, truncated: bool) -> Result<Read, String> {
        Ok(Read {
            cards,
            unreadable,
            truncated,
        })
    }

    /// The queue row counts cards, as the pane does, and ages the oldest
    /// card. A failed run is named, because it is the one worth opening.
    #[test]
    fn acting_on_a_schedules_run_names_its_earlier_unread_runs_and_no_others() {
        let rows = vec![
            row(Kind::Trigger, "morning", RunState::Done, "s4", 10),
            row(Kind::Trigger, "morning", RunState::Done, "s3", 20),
            row(Kind::Trigger, "evening", RunState::Done, "e1", 25),
            row(Kind::Trigger, "morning", RunState::Failed, "s2", 30),
            row(Kind::Trigger, "morning", RunState::Done, "s1", 40),
        ];
        let mut history = History::default();
        history.judged.insert("s1".into(), Verdict::Useful);
        // From the newest: the two unread before it, not the judged one,
        // not another schedule's, not itself.
        assert_eq!(earlier_unread(&rows, &rows[0], &history), ["s3", "s2"]);
        // From the middle: nothing newer is touched.
        assert_eq!(earlier_unread(&rows, &rows[1], &history), ["s2"]);
        history.read.insert("s2".into());
        assert!(earlier_unread(&rows, &rows[1], &history).is_empty());
    }

    #[test]
    fn the_queue_row_counts_cards_and_names_the_failed_ones() {
        let triggers = vec![
            row(Kind::Trigger, "morning", RunState::Done, "m2", 10),
            row(Kind::Trigger, "morning", RunState::Done, "m1", 1440),
            row(Kind::Trigger, "inbox", RunState::Failed, "i1", 300),
        ];
        let cards = cards(&triggers, &[], &History::default());
        let oldest = cards.iter().filter_map(|c| c.finished_at).min();
        let w = waiting_of(read_of(cards, 0, false));
        assert_eq!(w.depth, Some(2), "two cards, not three runs");
        assert!(w.detail.starts_with("1 of 2 failed"), "{}", w.detail);
        assert_eq!(w.oldest, oldest);

        let none = waiting_of(read_of(Vec::new(), 0, true));
        assert_eq!(none.depth, Some(0));
        assert!(none.oldest.is_none());
        assert!(none.detail.contains("row cap"), "{}", none.detail);
    }

    /// A store or a line that cannot be read is a dash with its reason, never
    /// a zero and never a count that might be short or long.
    #[test]
    fn the_queue_row_claims_no_count_it_cannot_read() {
        let w = waiting_of(Err("scheduled runs: the ledger is torn".into()));
        assert_eq!(w.depth, None);
        assert_eq!(w.detail, "scheduled runs: the ledger is torn");

        let triggers = vec![row(Kind::Trigger, "morning", RunState::Done, "m1", 10)];
        let w = waiting_of(read_of(
            cards(&triggers, &[], &History::default()),
            2,
            false,
        ));
        assert_eq!(w.depth, None);
        assert_eq!(w.detail, "2 line(s) could not be read");
        assert!(w.oldest.is_none(), "no age beside an unclaimed count");
    }

    /// A week away comes back as one card per trigger, not seven: the
    /// newest unread run is the card and the rest ride on it.
    #[test]
    fn one_card_per_trigger_with_its_earlier_unread_runs() {
        let triggers = vec![
            row(Kind::Trigger, "morning", RunState::Done, "m3", 10),
            row(Kind::Trigger, "inbox", RunState::Failed, "i1", 20),
            row(Kind::Trigger, "morning", RunState::Done, "m2", 1440),
            row(Kind::Trigger, "morning", RunState::Failed, "m1", 2880),
        ];
        let cards = cards(&triggers, &[], &History::default());
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].session, "m3");
        assert_eq!(cards[0].earlier, vec!["m2", "m1"]);
        assert_eq!(cards[1].session, "i1");
        assert!(cards[1].earlier.is_empty());
    }

    /// A judged run is not a card, whatever the verdict — an unknown word
    /// from a newer build included — and the next unread run of the
    /// trigger becomes the card.
    #[test]
    fn a_judged_run_is_never_a_card() {
        let triggers = vec![
            row(Kind::Trigger, "morning", RunState::Done, "m2", 10),
            row(Kind::Trigger, "morning", RunState::Done, "m1", 1440),
        ];
        let judged = HashMap::from([("m2".to_string(), Verdict::Unknown)]);
        let cards = cards(
            &triggers,
            &[],
            &History {
                judged,
                ..Default::default()
            },
        );
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].session, "m1");
        let judged = HashMap::from([
            ("m2".to_string(), Verdict::Useful),
            ("m1".to_string(), Verdict::Superseded),
        ]);
        assert!(super::cards(
            &triggers,
            &[],
            &History {
                judged,
                ..Default::default()
            }
        )
        .is_empty());
    }

    /// Running, waiting and unknown runs are not results: Running now and
    /// the question card own them, and unknown is never shown as finished.
    #[test]
    fn only_finished_runs_are_results() {
        let triggers = vec![
            row(Kind::Trigger, "a", RunState::Running, "s1", 1),
            row(Kind::Trigger, "b", RunState::Waiting, "s2", 2),
            row(Kind::Trigger, "c", RunState::Unknown, "s3", 3),
        ];
        let follow_ups = vec![
            row(Kind::FollowUp, "call the bank", RunState::Running, "f1", 1),
            row(Kind::FollowUp, "check the reply", RunState::Done, "f2", 4),
        ];
        let cards = cards(&triggers, &follow_ups, &History::default());
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].job, "wf-f2");
        assert_eq!(cards[0].id, "followup:wf-f2");
        assert_eq!(cards[0].name, "check the reply");
    }

    /// Two follow-ups are two cards even when their words match: each is
    /// its own job.
    #[test]
    fn follow_ups_are_never_grouped() {
        let follow_ups = vec![
            row(Kind::FollowUp, "check in", RunState::Done, "f1", 1),
            row(Kind::FollowUp, "check in", RunState::Done, "f2", 2),
        ];
        assert_eq!(cards(&[], &follow_ups, &History::default()).len(), 2);
    }

    #[test]
    fn a_read_result_is_still_unjudged_and_a_legacy_verdict_stays_visible() {
        let mut history = History::default();
        let newest = row(Kind::Trigger, "brief", RunState::Done, "new", 1);
        let older = row(Kind::Trigger, "brief", RunState::Done, "old", 2);
        history.read.insert("new".into());
        assert_eq!(
            history.result(&newest).unwrap(),
            RunResult {
                id: "new".into(),
                verdict: None,
                unread: false
            }
        );
        assert_eq!(cards(&[newest, older.clone()], &[], &history)[0].id, "old");
        for word in [Verdict::Dismissed, Verdict::Superseded, Verdict::Unknown] {
            history.judged.insert("old".into(), word);
            let result = history.result(&older).unwrap();
            assert_eq!((result.verdict, result.unread), (Some(word), false));
        }
    }

    /// Follow-ups wake inside the chat they were proposed in, so two from one
    /// conversation share a session. They are two cards with two ids, and a
    /// verdict on one leaves the other a card (review of #937).
    #[test]
    fn two_follow_ups_woken_in_one_chat_are_two_runs() {
        let mut a = row(Kind::FollowUp, "check in", RunState::Done, "chat-1", 1);
        let mut b = row(Kind::FollowUp, "call back", RunState::Done, "chat-1", 2);
        a.workflow = Some("wf-a".into());
        b.workflow = Some("wf-b".into());
        let both = cards(&[], &[a.clone(), b.clone()], &History::default());
        let ids: Vec<_> = both.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["followup:wf-a", "followup:wf-b"]);
        assert!(both.iter().all(|c| c.session == "chat-1"));
        let judged = HashMap::from([("followup:wf-a".to_string(), Verdict::Useful)]);
        let left = cards(
            &[],
            &[a, b],
            &History {
                judged,
                ..Default::default()
            },
        );
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, "followup:wf-b");
    }

    /// A trigger run that parked a question went on as the owner's turn in
    /// its chat: its card says so rather than show an answer.
    #[test]
    fn a_run_that_asked_and_was_answered_is_marked_resumed() {
        let mut asked = row(Kind::Trigger, "morning", RunState::Done, "m1", 5);
        asked.question = Some("q-1".into());
        let plain = row(Kind::Trigger, "inbox", RunState::Done, "i1", 6);
        let got = cards(&[asked, plain], &[], &History::default());
        assert!(got[0].resumed);
        assert!(!got[1].resumed);
    }

    /// A draft staged after the run ended came from the owner's later turns
    /// in the run's chat, not the run; one whose time cannot be read is kept.
    #[test]
    fn a_draft_counts_as_the_runs_only_up_to_its_end() {
        let end = DateTime::parse_from_rfc3339("2026-12-02T12:01:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert!(drafted_by_run("2026-12-02T12:00:30Z", Some(end)));
        assert!(
            drafted_by_run("2026-12-02T12:01:45Z", Some(end)),
            "inside the slack"
        );
        assert!(!drafted_by_run("2026-12-02T15:00:00Z", Some(end)));
        assert!(drafted_by_run("not a time", Some(end)));
        assert!(drafted_by_run("2026-12-02T15:00:00Z", None));
    }

    #[test]
    fn a_long_answer_is_cut_and_says_so() {
        let (short, cut) = bounded("brief".into());
        assert_eq!((short.as_str(), cut), ("brief", false));
        let (long, cut) = bounded("x".repeat(ANSWER_MAX + 5));
        assert!(cut);
        assert_eq!(long.chars().count(), ANSWER_MAX + 1);
    }
}
