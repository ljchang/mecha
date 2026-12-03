//! Review → Agent jobs: what an unattended run came back with, and the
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
//! **What a card carries.** A trigger run has its own session, so its card
//! carries that transcript's last answer (bounded) and the drafts the run
//! staged (outbox items naming its session). A woken follow-up runs inside
//! the chat it was proposed in, and a message has no time of its own, so its
//! "last answer" could be a later turn of the owner's conversation: its card
//! points at the chat instead of guessing.
//!
//! **Unknown is not unjudged.** A verdict store that cannot be read is the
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
use mecha_core::questions::QuestionStore;
use mecha_core::results::{Kind as VerdictKind, Record, Verdict, VerdictStore};
use mecha_core::trigger::TriggerStore;
use mecha_core::workflow::WorkflowStore;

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
    pub kind: Kind,
    /// The trigger's name, or the follow-up's workflow id: the job.
    pub job: String,
    /// What the card is titled: the trigger's name or the follow-up's words.
    pub name: String,
    pub state: RunState,
    pub finished_at: Option<DateTime<Utc>>,
    /// The run's session — the card's identity, and what *Open chat* opens.
    pub session: String,
    pub taint: Option<Taint>,
    /// Why it failed, or what became of its question.
    pub detail: Option<String>,
    /// Earlier unjudged runs of the same trigger, newest first.
    pub earlier: Vec<String>,
    /// The run's last answer; `None` when it has none or it was not read.
    pub answer: Option<String>,
    /// The answer was cut at [`ANSWER_MAX`].
    pub answer_cut: bool,
    /// The drafts the run staged (trigger runs only).
    pub drafts: Vec<Draft>,
}

/// The cards, newest first, from Background's rows and the latest verdict
/// per session. Pure, so the grouping is tested without a disk.
///
/// A row is a result when it ended (`Done` or `Failed`), has a session, and
/// the session carries no verdict. Trigger rows arrive newest first, so the
/// first unjudged row of a trigger is its card and the rest are `earlier`.
pub(super) fn cards(
    triggers: &[RunRow],
    follow_ups: &[RunRow],
    judged: &HashMap<String, Verdict>,
) -> Vec<Card> {
    let finished = |r: &&RunRow| {
        matches!(r.state, RunState::Done | RunState::Failed)
            && r.session
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty() && !judged.contains_key(s))
    };
    let mut out: Vec<Card> = Vec::new();
    let mut by_trigger: HashMap<String, usize> = HashMap::new();
    for r in triggers.iter().filter(finished) {
        let session = r.session.clone().unwrap_or_default();
        if let Some(&i) = by_trigger.get(&r.name) {
            out[i].earlier.push(session);
            continue;
        }
        by_trigger.insert(r.name.clone(), out.len());
        out.push(card_of(r, r.name.clone(), session));
    }
    for r in follow_ups.iter().filter(finished) {
        let job = r.workflow.clone().unwrap_or_else(|| r.name.clone());
        let session = r.session.clone().unwrap_or_default();
        out.push(card_of(r, job, session));
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.finished_at));
    out
}

fn card_of(r: &RunRow, job: String, session: String) -> Card {
    Card {
        kind: r.kind,
        job,
        name: r.name.clone(),
        state: r.state,
        finished_at: r.finished_at,
        session,
        taint: r.taint,
        detail: r.detail.clone(),
        earlier: Vec::new(),
        answer: None,
        answer_cut: false,
        drafts: Vec::new(),
    }
}

/// The rows and verdicts behind the cards, or the one reason they cannot be
/// read. Either store section's error is the whole answer's: a card list
/// missing a store reads exactly like a store with nothing finished.
fn read_cards() -> Result<(Vec<Card>, usize), String> {
    let now = Utc::now();
    let questions = QuestionStore::open_existing_default();
    let sessions = mecha_core::session::Session::default_dir().ok();
    let triggers = match TriggerStore::default_root() {
        Ok(root) => background::trigger_rows(
            TriggerStore::existing_at(&root).as_ref(),
            sessions.as_deref(),
            questions.as_ref(),
            now,
        ),
        Err(e) => Section::error(format!("{e:#}")),
    };
    let follow_ups = match WorkflowStore::default_store() {
        Ok(store) => {
            background::follow_up_rows(&store, sessions.as_deref(), questions.as_ref(), now)
        }
        Err(e) => Section::error(format!("{e:#}")),
    };
    let (triggers, t_unreadable) = rows_or_err("scheduled runs", triggers)?;
    let (follow_ups, f_unreadable) = rows_or_err("follow-ups", follow_ups)?;
    let (judged, v_unreadable) = match VerdictStore::default_root() {
        Ok(root) => match VerdictStore::existing_at(&root) {
            Some(store) => store
                .latest()
                .map_err(|e| format!("reading your verdicts: {e:#}"))?,
            None => (HashMap::new(), 0),
        },
        Err(e) => return Err(format!("{e:#}")),
    };
    Ok((
        cards(&triggers, &follow_ups, &judged),
        t_unreadable + f_unreadable + v_unreadable,
    ))
}

fn rows_or_err(what: &str, s: Section<RunRow>) -> Result<(Vec<RunRow>, usize), String> {
    match s {
        Section::Rows {
            rows, unreadable, ..
        } => Ok((rows, unreadable)),
        Section::Error { error } => Err(format!("{what}: {error}")),
        Section::Unavailable { unavailable } => Err(format!("{what}: {unavailable}")),
    }
}

/// The last assistant text of the transcript `id`, bounded. `None` when the
/// id is not a bare file name, the transcript is gone, or it has no answer.
fn last_answer(dir: &Path, id: &str) -> Option<(String, bool)> {
    if !super::board::is_bare_path_component(id) {
        return None;
    }
    let path = dir.join(format!("{id}.jsonl"));
    let (_, convo) = mecha_core::session::Session::load(&path).ok()?;
    let text = convo
        .messages
        .iter()
        .rev()
        .find(|m| m.role == mecha_core::Role::Assistant)
        .map(|m| m.text())
        .filter(|t| !t.trim().is_empty())?;
    Some(bounded(text))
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
/// card, and one outbox listing for all of them.
fn fill(cards: &mut [Card], outbox_root: &Path) {
    let sessions = mecha_core::session::Session::default_dir().ok();
    let wanted: HashSet<&str> = cards
        .iter()
        .filter(|c| c.kind == Kind::Trigger)
        .map(|c| c.session.as_str())
        .collect();
    let mut drafts: HashMap<String, Vec<Draft>> = HashMap::new();
    if !wanted.is_empty() && outbox_root.is_dir() {
        if let Ok(items) =
            mecha_core::outbox::OutboxStore::open(outbox_root).and_then(|s| s.items())
        {
            for item in items {
                let Some(s) = item.session_id.as_deref() else {
                    continue;
                };
                if wanted.contains(s) {
                    drafts.entry(s.to_string()).or_default().push(Draft {
                        id: item.id.clone(),
                        tool: item.tool.clone(),
                        summary: item.summary.clone(),
                        status: item.status.clone(),
                    });
                }
            }
        }
    }
    for c in cards.iter_mut().filter(|c| c.kind == Kind::Trigger) {
        if let Some(dir) = &sessions {
            if let Some((text, cut)) = last_answer(dir, &c.session) {
                c.answer = Some(text);
                c.answer_cut = cut;
            }
        }
        c.drafts = drafts.remove(&c.session).unwrap_or_default();
    }
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    /// Only how many — Home's card, which must read no transcripts.
    #[serde(default)]
    count: Option<u8>,
}

/// GET /api/results — the cards, or `?count=1` for how many.
pub async fn list(State(state): St, Query(q): Query<ListQuery>) -> Response {
    let outbox_root = state.review.outbox_root.clone();
    let count_only = q.count.unwrap_or(0) != 0;
    let read = tokio::task::spawn_blocking(move || {
        let (mut cards, unreadable) = read_cards()?;
        if !count_only {
            fill(&mut cards, &outbox_root);
        }
        Ok::<_, String>((cards, unreadable))
    })
    .await;
    match read {
        Ok(Ok((cards, unreadable))) if count_only => {
            Json(serde_json::json!({ "count": cards.len(), "unreadable": unreadable }))
                .into_response()
        }
        Ok(Ok((cards, unreadable))) => {
            Json(serde_json::json!({ "cards": cards, "unreadable": unreadable })).into_response()
        }
        Ok(Err(e)) => Json(serde_json::json!({ "error": e })).into_response(),
        Err(e) => {
            Json(serde_json::json!({ "error": format!("reading the stores: {e}") })).into_response()
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct VerdictBody {
    session: String,
    verdict: String,
}

/// The records one verdict on `card` writes: the owner's word on the card's
/// run, and `superseded` on each earlier unjudged run of the same trigger.
pub(super) fn records_for(card: &Card, verdict: Verdict, at: DateTime<Utc>) -> Vec<Record> {
    let kind = match card.kind {
        Kind::Trigger => VerdictKind::Trigger,
        Kind::FollowUp => VerdictKind::FollowUp,
    };
    let rec = |session: &str, verdict| Record {
        session: session.to_string(),
        kind,
        job: card.job.clone(),
        verdict,
        at,
    };
    let mut out = vec![rec(&card.session, verdict)];
    out.extend(card.earlier.iter().map(|s| rec(s, Verdict::Superseded)));
    out
}

/// POST /api/results/verdict — `{session, verdict}`, where `verdict` is
/// `useful`, `not_useful` or `dismissed`. Accepted only for a session that
/// is a card right now.
pub async fn verdict(Json(body): Json<VerdictBody>) -> Response {
    let Some(verdict) = Verdict::from_owner(body.verdict.trim()) else {
        return (
            StatusCode::BAD_REQUEST,
            "a verdict is useful, not_useful or dismissed\n",
        )
            .into_response();
    };
    let session = body.session.trim().to_string();
    let write = tokio::task::spawn_blocking(move || -> Result<usize, (StatusCode, String)> {
        let (cards, _) = read_cards().map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let card = cards.iter().find(|c| c.session == session).ok_or((
            StatusCode::CONFLICT,
            "that run is not a result waiting on a verdict — it may already be judged\n".into(),
        ))?;
        let records = records_for(card, verdict, Utc::now());
        let store = VerdictStore::default_root()
            .and_then(VerdictStore::open)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        store
            .append(&records)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        Ok(records.len() - 1)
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
    fn a_verdict_supersedes_the_cards_earlier_runs_and_only_those() {
        let triggers = vec![
            row(Kind::Trigger, "morning", RunState::Done, "m3", 10),
            row(Kind::Trigger, "morning", RunState::Done, "m2", 1440),
        ];
        let card = &cards(&triggers, &[], &HashMap::new())[0];
        let recs = records_for(card, Verdict::NotUseful, Utc::now());
        let got: Vec<_> = recs
            .iter()
            .map(|r| (r.session.as_str(), r.verdict))
            .collect();
        assert_eq!(
            got,
            vec![("m3", Verdict::NotUseful), ("m2", Verdict::Superseded)]
        );
        assert!(recs.iter().all(|r| r.job == "morning"));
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
