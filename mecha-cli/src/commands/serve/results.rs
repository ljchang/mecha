//! Review → Results: what an unattended run came back with, and the
//! owner's verdict on it (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Jobs from
//! the web, step 1).
//!
//! **The same runs Background shows.** Cards are built from
//! `background::trigger_rows` and `background::follow_up_rows` over the same
//! seven-day window, so the two views cannot disagree about whether a run
//! finished. A result is a run that ended — `done` or `failed` — and that the
//! owner has not judged; running and waiting runs belong to Running now and
//! the question card.
//!
//! **One card per trigger.** The newest unjudged run is the card; earlier
//! unjudged runs of that trigger are listed on it, and a verdict on the card
//! marks them `superseded` in the same write. Each woken follow-up is its own
//! card.
//!
//! **A card is a run, not a session.** A trigger run's id is its session; a
//! woken follow-up's is `followup:<workflow id>`, because follow-ups wake
//! inside the chat they came from and several can share one session (review
//! of #937).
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
//! **Unknown is not unjudged.** A verdict store that cannot be read is the
//! endpoint's error, never every run shown as new.

use std::collections::HashMap;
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

/// One result awaiting the owner's verdict.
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
    /// Earlier unjudged runs of the same trigger, by run id, newest first.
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

/// A run's id: a trigger run is its session; a follow-up is its workflow.
/// `None` for a row that names neither.
pub(super) fn run_id(r: &RunRow) -> Option<String> {
    match r.kind {
        Kind::Task => None, // Task verdicts still belong to the board.
        Kind::Trigger => r.session.clone().filter(|s| !s.trim().is_empty()),
        Kind::FollowUp => r.workflow.as_ref().map(|w| format!("followup:{w}")),
    }
}

/// The cards, newest first, from Background's rows and the latest verdict
/// per run. Pure, so the grouping is tested without a disk.
///
/// A row is a result when it ended (`Done` or `Failed`), has a run id and a
/// session, and the run carries no verdict. Trigger rows arrive newest first,
/// so the first unjudged row of a trigger is its card and the rest are
/// `earlier`.
pub(super) fn cards(
    triggers: &[RunRow],
    follow_ups: &[RunRow],
    judged: &HashMap<String, Verdict>,
) -> Vec<Card> {
    let finished = |r: &&RunRow| {
        matches!(r.state, RunState::Done | RunState::Failed)
            && r.session.as_deref().is_some_and(|s| !s.trim().is_empty())
            && run_id(r).is_some_and(|id| !judged.contains_key(&id))
    };
    let mut out: Vec<Card> = Vec::new();
    let mut by_trigger: HashMap<String, usize> = HashMap::new();
    for r in triggers.iter().filter(finished) {
        let id = run_id(r).unwrap_or_default();
        if let Some(&i) = by_trigger.get(&r.name) {
            out[i].earlier.push(id);
            continue;
        }
        by_trigger.insert(r.name.clone(), out.len());
        out.push(card_of(r, id, r.name.clone()));
    }
    for r in follow_ups.iter().filter(finished) {
        let job = r.workflow.clone().unwrap_or_else(|| r.name.clone());
        out.push(card_of(r, run_id(r).unwrap_or_default(), job));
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
fn read_cards() -> Result<Read, String> {
    // Background's own store reads, so the two views cannot disagree about
    // which runs exist or how a run ended.
    let (triggers, follow_ups) = background::default_stores(Utc::now());
    let (triggers, t_unreadable, truncated) = rows_or_err("scheduled runs", triggers)?;
    let (follow_ups, f_unreadable, _) = rows_or_err("follow-ups", follow_ups)?;
    let (judged, v_unreadable) = match VerdictStore::default_root() {
        Ok(root) => match VerdictStore::existing_at(&root) {
            Some(store) => store
                .latest()
                .map_err(|e| format!("reading your verdicts: {e:#}"))?,
            None => (HashMap::new(), 0),
        },
        Err(e) => return Err(format!("{e:#}")),
    };
    Ok(Read {
        cards: cards(&triggers, &follow_ups, &judged),
        unreadable: t_unreadable + f_unreadable + v_unreadable,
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
    /// A card is its trigger's newest unjudged run, so this is the oldest
    /// card, never the oldest run riding on one.
    pub oldest: Option<DateTime<Utc>>,
}

/// What waits in Results, from the read the pane itself makes, so the queue
/// row and the pane cannot count differently.
pub(crate) fn waiting() -> Waiting {
    waiting_of(read_cards())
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
        (_, 0) => "finished runs to mark in the web app's Results".to_string(),
        (n, failed) => {
            format!("{failed} of {n} failed; finished runs to mark in the web app's Results")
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
}

/// GET /api/results — the cards, or `?count=1` for how many.
pub async fn list(State(state): St, Query(q): Query<ListQuery>) -> Response {
    let outbox_root = state.review.outbox_root.clone();
    let count_only = q.count.unwrap_or(0) != 0;
    let read = tokio::task::spawn_blocking(move || {
        let mut read = read_cards()?;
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
pub struct VerdictBody {
    /// The card's run id.
    id: String,
    verdict: String,
}

/// The records one verdict on `card` writes: the owner's word on the card's
/// run, and `superseded` on each earlier unjudged run of the same trigger.
pub(super) fn records_for(card: &Card, verdict: Verdict, at: DateTime<Utc>) -> Vec<Record> {
    let kind = match card.kind {
        Kind::Task => return Vec::new(),
        Kind::Trigger => VerdictKind::Trigger,
        Kind::FollowUp => VerdictKind::FollowUp,
    };
    let rec = |run: &str, verdict| Record {
        run: run.to_string(),
        kind,
        job: card.job.clone(),
        verdict,
        at,
    };
    let mut out = vec![rec(&card.id, verdict)];
    out.extend(card.earlier.iter().map(|s| rec(s, Verdict::Superseded)));
    out
}

/// How many earlier runs a verdict's records supersede. No records means the
/// card takes no verdict (a task run), and the route refuses: answering `ok`
/// over an empty write would tell the owner a verdict landed that did not.
fn superseded_by(records: &[Record]) -> Result<usize, (StatusCode, String)> {
    records.len().checked_sub(1).ok_or((
        StatusCode::CONFLICT,
        "that run is not a result waiting on a verdict\n".into(),
    ))
}

/// POST /api/results/verdict — `{id, verdict}`, where `id` is a card's run
/// and `verdict` is `useful`, `not_useful` or `dismissed`. Accepted only for
/// a run that is a card right now.
pub async fn verdict(Json(body): Json<VerdictBody>) -> Response {
    let Some(verdict) = Verdict::from_owner(body.verdict.trim()) else {
        return (
            StatusCode::BAD_REQUEST,
            "a verdict is useful, not_useful or dismissed\n",
        )
            .into_response();
    };
    let id = body.id.trim().to_string();
    let write = tokio::task::spawn_blocking(move || -> Result<usize, (StatusCode, String)> {
        let read = read_cards().map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let card = read.cards.iter().find(|c| c.id == id).ok_or((
            StatusCode::CONFLICT,
            "that run is not a result waiting on a verdict — it may already be judged\n".into(),
        ))?;
        let records = records_for(card, verdict, Utc::now());
        let store = VerdictStore::default_root()
            .and_then(VerdictStore::open)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        let superseded = superseded_by(&records)?;
        store
            .append(&records)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        Ok(superseded)
    })
    .await;
    match write {
        Ok(Ok(superseded)) => {
            Json(serde_json::json!({ "ok": true, "superseded": superseded })).into_response()
        }
        Ok(Err((code, msg))) => (code, msg).into_response(),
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
    fn the_queue_row_counts_cards_and_names_the_failed_ones() {
        let triggers = vec![
            row(Kind::Trigger, "morning", RunState::Done, "m2", 10),
            row(Kind::Trigger, "morning", RunState::Done, "m1", 1440),
            row(Kind::Trigger, "inbox", RunState::Failed, "i1", 300),
        ];
        let cards = cards(&triggers, &[], &HashMap::new());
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
        let w = waiting_of(read_of(cards(&triggers, &[], &HashMap::new()), 2, false));
        assert_eq!(w.depth, None);
        assert_eq!(w.detail, "2 line(s) could not be read");
        assert!(w.oldest.is_none(), "no age beside an unclaimed count");
    }

    /// A week away comes back as one card per trigger, not seven: the
    /// newest unjudged run is the card and the rest ride on it.
    #[test]
    fn one_card_per_trigger_with_its_earlier_unjudged_runs() {
        let triggers = vec![
            row(Kind::Trigger, "morning", RunState::Done, "m3", 10),
            row(Kind::Trigger, "inbox", RunState::Failed, "i1", 20),
            row(Kind::Trigger, "morning", RunState::Done, "m2", 1440),
            row(Kind::Trigger, "morning", RunState::Failed, "m1", 2880),
        ];
        let cards = cards(&triggers, &[], &HashMap::new());
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].session, "m3");
        assert_eq!(cards[0].earlier, vec!["m2", "m1"]);
        assert_eq!(cards[1].session, "i1");
        assert!(cards[1].earlier.is_empty());
    }

    /// A judged run is not a card, whatever the verdict — an unknown word
    /// from a newer build included — and the next unjudged run of the
    /// trigger becomes the card.
    #[test]
    fn a_judged_run_is_never_a_card() {
        let triggers = vec![
            row(Kind::Trigger, "morning", RunState::Done, "m2", 10),
            row(Kind::Trigger, "morning", RunState::Done, "m1", 1440),
        ];
        let judged = HashMap::from([("m2".to_string(), Verdict::Unknown)]);
        let cards = cards(&triggers, &[], &judged);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].session, "m1");
        let judged = HashMap::from([
            ("m2".to_string(), Verdict::Useful),
            ("m1".to_string(), Verdict::Superseded),
        ]);
        assert!(super::cards(&triggers, &[], &judged).is_empty());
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
        let cards = cards(&triggers, &follow_ups, &HashMap::new());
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
        assert_eq!(cards(&[], &follow_ups, &HashMap::new()).len(), 2);
    }

    #[test]
    fn a_verdict_that_writes_nothing_is_refused_and_never_answered_ok() {
        let (code, _) = superseded_by(&[]).unwrap_err();
        assert_eq!(code, StatusCode::CONFLICT);
        let triggers = vec![
            row(Kind::Trigger, "morning", RunState::Done, "m3", 10),
            row(Kind::Trigger, "morning", RunState::Done, "m2", 1440),
        ];
        let card = &cards(&triggers, &[], &HashMap::new())[0];
        let recs = records_for(card, Verdict::Useful, Utc::now());
        assert_eq!(superseded_by(&recs).unwrap(), 1);
    }

    #[test]
    fn a_verdict_supersedes_the_cards_earlier_runs_and_only_those() {
        let triggers = vec![
            row(Kind::Trigger, "morning", RunState::Done, "m3", 10),
            row(Kind::Trigger, "morning", RunState::Done, "m2", 1440),
        ];
        let card = &cards(&triggers, &[], &HashMap::new())[0];
        let recs = records_for(card, Verdict::NotUseful, Utc::now());
        let got: Vec<_> = recs.iter().map(|r| (r.run.as_str(), r.verdict)).collect();
        assert_eq!(
            got,
            vec![("m3", Verdict::NotUseful), ("m2", Verdict::Superseded)]
        );
        assert!(recs.iter().all(|r| r.job == "morning"));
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
        let both = cards(&[], &[a.clone(), b.clone()], &HashMap::new());
        let ids: Vec<_> = both.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["followup:wf-a", "followup:wf-b"]);
        assert!(both.iter().all(|c| c.session == "chat-1"));
        let judged = HashMap::from([("followup:wf-a".to_string(), Verdict::Useful)]);
        let left = cards(&[], &[a, b], &judged);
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
        let got = cards(&[asked, plain], &[], &HashMap::new());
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
