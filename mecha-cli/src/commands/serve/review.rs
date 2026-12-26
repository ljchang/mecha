//! Phase 3 of `mecha serve`: the outbox on the phone.
//!
//! The TUI-modal split, unchanged: **store reads for display, every mutation
//! a `mecha …` child process** — `outbox approve --yes` (the page owns the
//! confirmation, exactly as the TUI modal does before it shells out),
//! `outbox reject [--reason TEXT]`, `outbox edit --body-file`. One implementation
//! per verb; nothing reachable from a browser that a script cannot do.
//!
//! The reviewable-object rules travel with the surface: the detail endpoint
//! returns the whole `DraftView` (headers, prose, everything-else — nothing
//! dropped), the source reads the draft answers (third-party text, marked as
//! such), the taint snapshot, and the exact arguments — because approving
//! without reading is the failure this queue exists to prevent, now on the
//! device where people read least carefully.

use std::path::PathBuf;

use anyhow::{Context as _, Result};
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;
use serde_json::Value;

use mecha_core::outbox::{DraftView, OutboxItem, OutboxKind, OutboxStore};
use mecha_core::{outbox_source, session::Session};

pub struct ReviewState {
    pub outbox_root: PathBuf,
    pub sessions_dir: Option<PathBuf>,
}

type St = State<super::WebState>;

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    id: String,
    tool: String,
    kind: String,
    /// A verb a person reads ("Reply", "Doc edit"), never the registry name.
    label: String,
    /// The addressing line — subject, title, or recipient — from `DraftView`.
    headline: String,
    /// The prose head, word-safe; for prose-less drafts, the short arguments
    /// rendered readably. Never raw JSON: the store's `summary` field is a
    /// terminal one-liner, and putting it on a card was the wrong bytes for
    /// the surface (found by a person reading the phone, not the code).
    snippet: String,
    status: String,
    created_at: String,
    tainted: bool,
    edited: bool,
    /// Who edited it (`owner`, `owner-approved`, `unknown`), `None` when
    /// nobody did — so the page says "edited by you" only when it was
    /// (ruling D3 carried to edits).
    edited_by: Option<&'static str>,
    /// Which mailbox or calendar account the draft acts as, when it names one.
    account: Option<String>,
    /// Only a reply or forward belongs on a mail thread. These are the
    /// draft's own ids, never a guess from the subject or a source read.
    thread_id: Option<String>,
    message_id: Option<String>,
    /// An event's start, verbatim (RFC 3339 or a date) — the list shows when
    /// an event is without opening it. `None` for everything that is not one.
    start_time: Option<String>,
    /// Its end, verbatim, for the calendar page's pending layer, which
    /// draws a staged event where it would land.
    end_time: Option<String>,
    /// The event's own zone and all-day flag, so the list renders its start
    /// the way the draft pane does rather than in the browser's zone.
    timezone: Option<String>,
    all_day: bool,
}

/// The registry name, made into a verb. Curated for the tools that exist,
/// with a humanized fallback so an unanticipated tool reads as words too.
fn label_for(tool: &str) -> String {
    let suffix = tool.rsplit("__").next().unwrap_or(tool);
    match suffix {
        "mail_reply" => "Reply".into(),
        "mail_send" => "New mail".into(),
        "mail_forward" => "Forward".into(),
        "docs_replace" => "Doc edit".into(),
        "docs_create" => "New doc".into(),
        "sheets_write" => "Sheet write".into(),
        "slides_write" => "Slides edit".into(),
        // The registry names are `calendar_create_event` and friends; the
        // short spellings stay for whatever still stages under them.
        "calendar_create_event" | "calendar_create" => "Calendar event".into(),
        "calendar_update_event" => "Event change".into(),
        "calendar_delete_event" => "Event cancellation".into(),
        "calendar_respond" => "RSVP".into(),
        "poll_meeting_create" => "Meeting poll".into(),
        other => {
            let words = other.replace('_', " ");
            let mut c = words.chars();
            match c.next() {
                Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
                None => tool.to_string(),
            }
        }
    }
}

/// Cut at a word boundary with an ellipsis — never mid-identifier, never a
/// wall of base64-shaped id.
fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max).collect();
    let cut = match cut.rfind(char::is_whitespace) {
        Some(i) if i > max / 2 => &cut[..i],
        _ => cut.as_str(),
    };
    format!("{}…", cut.trim_end())
}

/// An id-shaped value tells a reviewer nothing on a card.
fn id_like(key: &str, value: &str) -> bool {
    key.ends_with("_id") || key == "id" || (value.len() > 24 && !value.contains(' '))
}

fn headline_and_snippet(args: &serde_json::Value) -> (String, String) {
    let view = DraftView::of(args);
    let get = |k: &str| {
        view.headers
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
    };
    let headline = get("subject")
        .or_else(|| get("title"))
        .or_else(|| get("to").map(|to| format!("To {to}")))
        .or_else(|| get("channel").map(|c| format!("To #{c}")))
        .unwrap_or_default();
    let snippet = match &view.body {
        Some(body) => clip(body, 140),
        None => {
            // No prose: the short, non-id arguments, readably.
            let pairs: Vec<String> = view
                .other
                .iter()
                .filter(|(k, v)| !id_like(k, v))
                .take(2)
                .map(|(k, v)| format!("{k}: {}", clip(v, 60)))
                .collect();
            pairs.join(" · ")
        }
    };
    (headline, snippet)
}

fn row(item: &OutboxItem) -> Row {
    let (headline, snippet) = headline_and_snippet(&item.args);
    // A harness-staged reply names no subject in its arguments; what it
    // answers does (review of #856).
    let headline = match &item.answering {
        Some(a) if headline.is_empty() => a.subject.clone(),
        _ => headline,
    };
    let suffix = item.tool.rsplit("__").next().unwrap_or(&item.tool);
    let is_calendar = suffix.starts_with("calendar_");
    let on_thread =
        item.kind == OutboxKind::Message && (held_reply(item) || suffix == "mail_forward");
    Row {
        id: item.id.clone(),
        tool: item.tool.clone(),
        kind: format!("{:?}", item.kind).to_lowercase(),
        label: label_for(&item.tool),
        headline,
        snippet,
        status: item.status.clone(),
        created_at: item.created_at.clone(),
        tainted: item.taint.trifecta_armed(),
        edited: item.edited(),
        edited_by: item.edited_by().map(|a| a.as_str()),
        account: item.args["account"].as_str().map(str::to_string),
        thread_id: on_thread
            .then(|| item.args["thread_id"].as_str().map(str::to_string))
            .flatten(),
        message_id: on_thread
            .then(|| item.args["message_id"].as_str().map(str::to_string))
            .flatten(),
        // Calendar calls only: another tool's `start_time` is not an event's.
        start_time: is_calendar
            .then(|| item.args["start_time"].as_str().map(str::to_string))
            .flatten(),
        end_time: is_calendar
            .then(|| item.args["end_time"].as_str().map(str::to_string))
            .flatten(),
        timezone: is_calendar
            .then(|| item.args["timezone"].as_str().map(str::to_string))
            .flatten(),
        all_day: is_calendar && item.args["all_day"].as_bool().unwrap_or(false),
    }
}

/// One of a chat's own drafts as the outbox holds it now, for the chat page
/// to show under the call that staged it.
///
/// The page used to learn of a draft from one live event at the end of the
/// run and nowhere else, so a reload lost the card and the "sent" line that
/// replaced it, and the only thing left in the transcript was the model's
/// sentence saying the draft was waiting. The owner could not tell from a
/// chat whether its mail had gone (2026-12-14). The store is what knows, so
/// the store is what the page is told: ids and states here, and the
/// reviewable object still from `/api/outbox/{id}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChatDraft {
    id: String,
    /// The `tool_use` id of the call that staged it, which the transcript's
    /// tool row carries too: where the page puts it.
    call_id: Option<String>,
    /// `pending` | `sent` | `rejected`, as the store has it.
    status: String,
    resolved_at: Option<String>,
    label: String,
    headline: String,
    /// The last release has no known outcome: it may have gone. The page
    /// must not offer Send on it, as the outbox pane does not.
    delivery_uncertain: bool,
    /// What the store recorded of a release that failed, which leaves the
    /// draft waiting.
    error: Option<String>,
}

/// The drafts `session` staged, oldest first: the model's own, never one the
/// harness staged into the same store (`review_policy::staged_since` draws
/// the same line). `None` when the store cannot be read, which is not the
/// same finding as a chat with no drafts.
///
/// A file the store could not parse is skipped by its read, into a log line
/// nobody reads, and a short list would then say this chat staged nothing.
/// So the skipped files are looked at again, loosely: one that names this
/// session, or cannot be read at all, makes the answer `None` too.
pub(super) fn chat_drafts(outbox_root: &std::path::Path, session: &str) -> Option<Vec<ChatDraft>> {
    // A read must not create the store (`OutboxStore::open` does): no
    // directory yet is a chat with no drafts.
    if !outbox_root.exists() {
        return Some(Vec::new());
    }
    if !outbox_root.is_dir() {
        return None;
    }
    let (items, skipped) = OutboxStore::open(outbox_root).ok()?.items_counting().ok()?;
    if skipped > 0 && a_skipped_file_may_be(outbox_root, &items, session) {
        return None;
    }
    Some(drafts_of(items, session))
}

/// Whether a `.json` in the store that is not one of `items` could be a
/// draft of `session`: it names the session, or it cannot be read as JSON
/// at all, and unknown is never "not ours".
fn a_skipped_file_may_be(root: &std::path::Path, items: &[OutboxItem], session: &str) -> bool {
    let known: std::collections::HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
    let Ok(dir) = std::fs::read_dir(root) else {
        return true;
    };
    dir.flatten().any(|entry| {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            return false;
        }
        if path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|stem| known.contains(stem))
        {
            return false;
        }
        match std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        {
            Some(value) => value.get("session_id").and_then(|s| s.as_str()) == Some(session),
            None => true,
        }
    })
}

fn drafts_of(mut items: Vec<OutboxItem>, session: &str) -> Vec<ChatDraft> {
    items.retain(|i| {
        i.session_id.as_deref() == Some(session) && i.author() == mecha_core::outbox::Author::Model
    });
    items.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
    items
        .iter()
        .map(|item| {
            let row = row(item);
            ChatDraft {
                id: row.id,
                call_id: item.call_id.clone(),
                status: row.status,
                resolved_at: item.resolved_at.clone(),
                label: row.label,
                headline: row.headline,
                delivery_uncertain: item.delivery_uncertain(),
                error: item.error.clone(),
            }
        })
        .collect()
}

/// Pending first, newest within each group — the modal's ordering.
fn rows(mut items: Vec<OutboxItem>) -> (Vec<Row>, usize) {
    items.sort_by(|a, b| {
        let rank = |i: &OutboxItem| (i.status != "pending") as u8;
        rank(a).cmp(&rank(b)).then(b.created_at.cmp(&a.created_at))
    });
    let resolved = items.iter().filter(|i| i.status != "pending").count();
    (items.iter().map(row).collect(), resolved)
}

/// GET /api/outbox — pending drafts, with the resolved count so the filter
/// is visible rather than the list silently looking shorter than it is.
pub async fn list(State(state): St) -> Response {
    let store = match OutboxStore::open(&state.review.outbox_root) {
        Ok(s) => s,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}\n")).into_response(),
    };
    let items = match store.items() {
        Ok(items) => items,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}\n")).into_response(),
    };
    let (all, resolved) = rows(items);
    let pending: Vec<&Row> = all.iter().filter(|r| r.status == "pending").collect();
    Json(serde_json::json!({ "pending": pending, "resolved": resolved })).into_response()
}

#[derive(serde::Deserialize)]
pub struct FileQuery {
    name: String,
}

/// The entry of a draft's arguments that carries the file named `name`.
/// The request names a file; which bytes that is comes out of the draft.
fn carried_entry<'a>(args: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
    args[mecha_core::carried::ARG]
        .as_array()?
        .iter()
        .find(|e| e["name"].as_str() == Some(name))
}

/// GET /api/outbox/{id}/file?name= — one file a draft carries, for the
/// owner to look at before releasing it: the kept copy, read and checked
/// against its pin as a release checks it (`carried::kept`), so a copy a
/// release would refuse is refused here and never shown as the file.
pub async fn file(
    State(state): St,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<FileQuery>,
) -> Response {
    let store = match OutboxStore::open(&state.review.outbox_root) {
        Ok(s) => s,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}\n")).into_response(),
    };
    let missing = || (StatusCode::NOT_FOUND, "no such file\n").into_response();
    // The page holds the whole id, and one draft's file is one read.
    let Ok(Some(item)) = store.item_exact(&id) else {
        return missing();
    };
    let Some(entry) = carried_entry(&item.args, &q.name).cloned() else {
        return missing();
    };
    let dir = mecha_core::carried::store_dir(&state.review.outbox_root);
    match tokio::task::spawn_blocking(move || mecha_core::carried::kept(&dir, &entry)).await {
        Ok(Ok(bytes)) => super::files::stored(bytes, &q.name),
        Ok(Err(why)) => (StatusCode::CONFLICT, format!("{why}\n")).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    }
}

/// GET /api/outbox/{id} — the whole reviewable object.
pub async fn detail(State(state): St, UrlPath(id): UrlPath<String>) -> Response {
    let store = match OutboxStore::open(&state.review.outbox_root) {
        Ok(s) => s,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}\n")).into_response(),
    };
    let item = match store.item(&id) {
        Ok(item) => item,
        Err(e) => return (StatusCode::NOT_FOUND, format!("{e:#}\n")).into_response(),
    };
    // One read of the drafting transcript feeds both pure halves.
    let drafting = state
        .review
        .sessions_dir
        .as_ref()
        .map(|dir| outbox_source::drafting(&item, dir))
        .unwrap_or_default();
    let (sources, document_name) = match item.kind {
        OutboxKind::Message => {
            outbox_source::review_context(&item, &drafting.messages, &drafting.programs)
        }
        // A publish's reviewable object is the rendered page, not a thread.
        OutboxKind::Publish => (Vec::new(), None),
    };
    // The goal note rides on every kind: a published page serves a line as
    // much as a message does, and releasing either confirms it. Resolved
    // here, where the other store reads live, so `detail_json` stays pure.
    let serves = outbox_source::serves_at_staging(&item, &drafting.messages)
        .map(crate::commands::outbox::serves_note);
    let mut body = detail_json(&item, &sources, serves.as_ref());
    if let Some(name) = document_name {
        body["document_name"] = name.into();
    }
    // A pending dashboard publish is reviewed as its rendered page, on the
    // preview origin (`preview.rs`, R17).
    // A dashboard publish is reviewed beside each query it releases, whether
    // or not a preview origin is configured; the framed page needs one
    // (`preview.rs`, R17).
    if super::preview::is_dashboard_publish(&item) {
        body["loaders"] = dashboard_loaders(&item);
        if let Some(why) = super::preview::problem() {
            body["preview_unavailable"] = why.into();
        }
    }
    if let Some(url) = super::preview::url_for(super::preview::origin(), &item) {
        body["preview"] = url.into();
    }
    Json(body).into_response()
}

/// A dashboard publish's queries, shown beside its page: releasing approves
/// both (`LIVE-DASHBOARD-DESIGN.md` §6.3). Read from the installed board and
/// checked against what the staged bundle declared, so a loader edited since
/// staging is said rather than shown as what was staged.
pub(crate) fn dashboard_loaders(item: &mecha_core::outbox::OutboxItem) -> serde_json::Value {
    match mecha_core::hud::store::Store::open() {
        Ok(store) => dashboard_loaders_in(&store, item),
        Err(_) => serde_json::Value::Null,
    }
}

/// [`dashboard_loaders`] against `store` — a parameter, so the mark the
/// review rests on (TRIFECTA.md, "Scheduled pushes") is tested, not asserted.
fn dashboard_loaders_in(
    store: &mecha_core::hud::store::Store,
    item: &mecha_core::outbox::OutboxItem,
) -> serde_json::Value {
    let Some(board) = item.args["id"]
        .as_str()
        .and_then(|i| i.strip_prefix("hud-"))
    else {
        return serde_json::Value::Null;
    };
    // The staged bundle, proved inside the HUD store's staging directory as
    // the preview proves it, before anything reads it.
    let root = mecha_core::hud::publish::staged_root(store.root());
    let staged: mecha_core::hud::publish::Declared = item.args["bundle"]
        .as_str()
        .and_then(|b| super::preview::within(&root, std::path::Path::new(b)))
        .map(|b| b.join(mecha_core::hud::publish::DATASETS_FILE))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let Ok(Ok(installed)) = store.load(board) else {
        return serde_json::Value::Null;
    };
    // Whether each source's rows are someone else's text: what a release
    // would publish under the owner's name with no second look. Unknown —
    // a source that does not load — is third-party (TRIFECTA.md).
    let sources = store.sources().ok().and_then(Result::ok);
    installed
        .loaders()
        .iter()
        .map(|(name, l)| {
            let declared = staged.datasets.get(name);
            serde_json::json!({
                "name": name,
                "source": l.source(),
                "schedule": l.schedule().to_string(),
                "query": l.query(),
                "external": sources
                    .as_ref()
                    .and_then(|s| s.get(l.source()))
                    .is_none_or(|s| s.external()),
                "columns": l.columns(),
                "changed_since_staged": declared.is_none_or(|d| d.loader_digest != l.digest()),
            })
        })
        .collect()
}

/// Pure, so the nothing-is-dropped property is a unit test rather than a
/// hope: every argument lands in headers, body, or other — and the exact
/// bytes ride along for the confirm sheet, which is the check, not the read.
fn detail_json(
    item: &OutboxItem,
    sources: &[outbox_source::SourceRead],
    serves: Option<&crate::commands::outbox::ServesNote>,
) -> serde_json::Value {
    let view = DraftView::of(&item.args);
    let (headline, _) = headline_and_snippet(&item.args);
    let headline = match &item.answering {
        Some(a) if headline.is_empty() => a.subject.clone(),
        _ => headline,
    };
    serde_json::json!({
        "id": item.id,
        // What a harness-staged reply answers: the address `from_only`
        // sends to and the reply's subject, the sender's words.
        "answering": item.answering,
        // What the drafting run's plan served when it staged this (§17.7
        // item 3's note on the artifact): the pointer, and for a charter
        // line the owner's own text beside it, both resolved by the caller
        // so this stays pure. `null` when the run named nothing — absence,
        // not a claim.
        "serves": serves.map(|n| serde_json::json!({
            "ref": n.goal.to_string(),
            "kind": n.goal.kind(),
            "id": n.goal.id(),
            "text": n.text,
            "line": n.line(),
        })),
        "tool": item.tool,
        "label": label_for(&item.tool),
        "headline": headline,
        "kind": format!("{:?}", item.kind).to_lowercase(),
        "status": item.status,
        "created_at": item.created_at,
        "summary": item.summary,
        "taint": {
            "private": item.taint.private,
            "untrusted": item.taint.untrusted,
            "armed": item.taint.trifecta_armed(),
        },
        "headers": view.headers,
        "body": view.body,
        "other": view.other,
        "edited": item.edited(),
        "edited_by": item.edited_by().map(|a| a.as_str()),
        // Why the last release attempt failed, when one did. The store has
        // carried this since failed sends started surviving as pending, and
        // the page could only ever say "1 of 1 item(s) did not send" — a
        // reviewer looking straight at an item that cannot succeed, with the
        // reason on disk two fields away. A queue that cannot say why it is
        // stuck is a queue that grows.
        "error": item.error,
        "delivery_uncertain": item.delivery_uncertain(),
        "delivery_attempts": item.delivery_attempts,
        "args": item.args,
        "work":item.work_review(),
        "session_id": item.session_id,
        "sources": sources.iter().map(|s| serde_json::json!({
            "tool": s.tool,
            "keys": s.keys,
            // The rendered line and the raw discriminant both: the pane shows
            // the first and can style on the second, and neither is rebuilt
            // from `keys` on the far side of a JSON boundary.
            "heading": s.heading(),
            "join": match s.join {
                outbox_source::Join::Asked => "asked",
                outbox_source::Join::Returned => "returned",
            },
            "text": s.text,
            // Cut at `outbox_source::MAX_CHARS`: the page must not read a
            // clipped thread's surviving messages as the whole thread.
            "clipped": s.text.ends_with(outbox_source::CLIPPED_NOTE),
        })).collect::<Vec<_>>(),
    })
}

// ---------------------------------------------------------------------------
// The graph queue: proposers rollup and the sample deck. The sampling rules
// are the CLI's (`mecha review sample`): the seed is chosen here and
// *returned*, so the sample a phone verdicts is redrawable and quotable; a
// verdict never resamples (the page drops the card locally, seed unchanged);
// a new draw is an explicit button and a new seed.

/// GET /api/queue — the queue rolled up by proposing mechanism, each row
/// stamped with its evidence tier (see `classes` for why the stamp is
/// computed here and never in page script).
pub async fn queue(State(state): St) -> Response {
    match self_json(&state, &["review", "proposers", "--json"]).await {
        Ok(mut v) => {
            if let Some(rows) = v.as_array_mut() {
                for row in rows {
                    let judged = row["accepted_hist"].as_i64().unwrap_or(0)
                        + row["rejected_hist"].as_i64().unwrap_or(0);
                    row["tier"] = serde_json::json!(crate::tui::queues::Tier::of(judged).as_str());
                }
            }
            Json(v).into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct ClassQuery {
    pub proposer: Option<String>,
}

/// GET /api/queue/classes — one proposer's pending classes, each stamped
/// with its evidence tier.
///
/// **The tier is computed here, from `tui::queues::Tier::of`** — the single
/// definition behind the TUI's label and filter — and never re-derived in
/// page script. The page shipped with its own `n < 10 ? 'thin' : …` copy of
/// the thresholds, which is exactly the drift the one-definition rule
/// exists to prevent: a filter disagreeing with the word beside it is worse
/// than no filter, because you verdict a class believing it sits in a tier
/// it does not.
pub async fn classes(State(state): St, Query(q): Query<ClassQuery>) -> Response {
    let mut args: Vec<&str> = vec!["review", "list", "--json"];
    if let Some(proposer) = &q.proposer {
        args.push("--proposer");
        args.push(proposer);
    }
    match self_json(&state, &args).await {
        Ok(mut v) => {
            if let Some(rows) = v.as_array_mut() {
                for row in rows {
                    let judged = row["accepted_hist"].as_i64().unwrap_or(0)
                        + row["rejected_hist"].as_i64().unwrap_or(0);
                    row["tier"] = serde_json::json!(crate::tui::queues::Tier::of(judged).as_str());
                }
            }
            Json(v).into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct GroupsQuery {
    pub proposer: Option<String>,
    pub predicate: Option<String>,
    /// The top layer: group the whole pending queue across classes.
    #[serde(default)]
    pub all: bool,
    /// Cosine floor override — the page's looser/stricter stepper, always
    /// stepping from the threshold the last envelope reported ran.
    pub threshold: Option<f64>,
}

/// GET /api/queue/groups — one class's pending candidates grouped by
/// semantic similarity, largest first: where one verdict fans out furthest.
/// The envelope (`{threshold, groups}`) is the CLI's, passed through — a
/// group's face is a real member statement, never a paraphrase, on the
/// outbox's rule that approving a summary is approving unread. Both class
/// keys are required because a group never crosses a class; the CLI child
/// enforces that too, but a route that *could* ask for cross-class groups
/// would document a thing the system refuses to mean.
pub async fn groups(State(state): St, Query(q): Query<GroupsQuery>) -> Response {
    if q.all {
        // The global layer embeds every pending statement, which is minutes,
        // not seconds — a deliberate button on the page, priced accordingly.
        let mut args: Vec<&str> = vec!["review", "groups", "--all", "--json"];
        if let Some(p) = &q.proposer {
            args.push("--proposer");
            args.push(p);
        }
        let t_s = q.threshold.map(|t| format!("{t:.2}"));
        if let Some(t) = &t_s {
            args.push("--threshold");
            args.push(t);
        }
        return match self_json_within(&state, &args, 360).await {
            Ok(v) => Json(v).into_response(),
            Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
        };
    }
    let (Some(proposer), Some(predicate)) = (&q.proposer, &q.predicate) else {
        return (
            StatusCode::BAD_REQUEST,
            "class groups need proposer and predicate; all=true is the cross-class layer\n",
        )
            .into_response();
    };
    let args = [
        "review",
        "groups",
        "--proposer",
        proposer,
        "--predicate",
        predicate,
        "--json",
    ];
    // A class grouping embeds that class, which is seconds on a thousand-item
    // class and more on the big ones — the same kind of work as the global
    // layer, one class wide. It used to go through the default 30-second
    // budget, so a class large enough to be worth grouping was the one that
    // answered `502 timed out` on the phone while the identical `mecha review
    // groups` in a terminal, which has no cap, printed it. Same work, same
    // order of magnitude, so it gets the stated budget too — smaller than the
    // whole queue's, because it is a fraction of the queue.
    match self_json_within(&state, &args, 180).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct ItemsQuery {
    /// Candidate ids, comma-separated, in the order to show them — a
    /// similarity group's members, leader first.
    pub ids: String,
}

/// GET /api/queue/items?ids=… — the named candidates, in full.
///
/// The way into a group without covering it: a group verdict is one
/// keystroke over every member, which is right when they repeat and wrong
/// when they merely *rhyme* — seven near-repeats naming three different
/// children are contradictory facts a single Accept would assert together.
/// So the members are readable one at a time, and each verdict there is a
/// plain verdict on one candidate: no cascade, nothing labeled, one human
/// decision per fact.
///
/// **A named set, re-fetched by id — never a redraw.** The set is what the
/// sitting is about (the TUI's rule at the same depth), so this route takes
/// ids and has deliberately no sampling parameter: a second draw here would
/// answer a question nobody asked and quietly change which items a person
/// believes they have judged.
pub async fn items(State(state): St, Query(q): Query<ItemsQuery>) -> Response {
    let ids = q.ids.trim();
    // An empty list would reach the CLI as `--ids ""` and come back as the
    // whole class head — a listing where the caller asked for a named set.
    if ids.is_empty() || !ids.split(',').all(|p| p.trim().parse::<i64>().is_ok()) {
        return (
            StatusCode::BAD_REQUEST,
            "ids must be a comma-separated list of candidate ids\n",
        )
            .into_response();
    }
    match self_json(&state, &["review", "items", "--ids", ids, "--json"]).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct SampleBody {
    pub proposer: Option<String>,
    pub predicate: Option<String>,
    pub seed: Option<u64>,
}

/// POST /api/queue/sample — twelve at random; the seed rides back with them.
pub async fn sample(State(state): St, Json(body): Json<SampleBody>) -> Response {
    let seed = body.seed.unwrap_or_else(|| {
        // Uncorrelated with the content is all the draw needs; the *record*
        // of which seed was drawn is what makes it checkable.
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64 ^ (d.as_secs() << 20))
            .unwrap_or(1)
    });
    let seed_s = seed.to_string();
    let mut args: Vec<&str> = vec!["review", "sample", "-n", "12", "--seed", &seed_s, "--json"];
    if let Some(proposer) = &body.proposer {
        args.push("--proposer");
        args.push(proposer);
    }
    if let Some(predicate) = &body.predicate {
        args.push("--predicate");
        args.push(predicate);
    }
    match self_json(&state, &args).await {
        Ok(items) => Json(serde_json::json!({ "seed": seed, "items": items })).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct VerdictBody {
    pub id: i64,
    pub accept: bool,
    pub reason: Option<String>,
    /// Explicit member ids from a groups listing: the named id is the
    /// owner's verdict, these follow as a labeled machine cascade the
    /// ladder never counts. Always the ids the page *showed*, never a
    /// re-derived similarity — what a person saw is what the verdict covers.
    pub cascade: Option<Vec<i64>>,
    /// The cascade came from the cross-class layer (`groups?all=true`), so
    /// its ids may sit in other classes. Meaningless without `cascade`.
    #[serde(default)]
    pub across: bool,
    /// `accept --create-subjects`: a subject the graph does not know becomes
    /// a new topic node instead of the verdict failing. The second way
    /// through `cannot resolve subject`, and the one that does not need a
    /// target to bind to.
    #[serde(default)]
    pub create_subjects: bool,
}

/// POST /api/queue/verdict — one candidate, one verdict, through the CLI.
/// With `cascade`, one *human* verdict still: the members ride `--cascade`
/// and land labeled `cascade:<seed>`, invisible to the autonomy ladder.
///
/// **A verdict that landed on nothing is a failure, whatever the exit code
/// says.** `mecha-graph accept <id>` prints `#id FAILED: …` and exits *zero*
/// — right for a bulk run where one candidate of five hundred cannot
/// resolve, and a lie here, because the page drops the card it just sent and
/// reports success. The child's own report is the only account of what
/// happened, so it is tallied with `review::tally_report` — the same
/// function the TUI reads, so the two surfaces cannot come to different
/// conclusions about one line of output — and a zero tally answers 409 with
/// the reason. Only the *cascade* arm exits non-zero today, which is why the
/// bug was invisible on the group cards and live on the sample deck.
pub async fn verdict(State(state): St, Json(body): Json<VerdictBody>) -> Response {
    let id = body.id.to_string();
    let members = body
        .cascade
        .as_ref()
        .filter(|ids| !ids.is_empty())
        .map(|ids| {
            ids.iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",")
        });
    let mut args: Vec<&str> = vec!["review"];
    if body.accept {
        args.extend(["accept", &id]);
        if body.create_subjects {
            args.push("--create-subjects");
        }
    } else {
        args.extend(["reject", &id]);
        if let Some(reason) = body.reason.as_deref().filter(|r| !r.trim().is_empty()) {
            args.extend(["--reason", reason]);
        }
    }
    if let Some(members) = &members {
        args.extend(["--cascade", members]);
        if body.across {
            args.push("--across-classes");
        }
    }
    let report = match verb_output(&state, &args).await {
        Ok(out) => out,
        Err(refusal) => return *refusal,
    };
    let (landed, _failed) = crate::commands::review::tally_report(&report);
    if landed == 0 {
        return (
            StatusCode::CONFLICT,
            format!("{}\n", crate::commands::review::why_nothing_landed(&report)),
        )
            .into_response();
    }
    // `None` when the report carried no `cascade:` line at all — an older
    // graph binary, a changed line, a cascade that died before printing. It
    // rides out as `null` rather than being flattened to zero, because a
    // reader cannot tell a real zero from a failure to look, and this one
    // acts on the difference: the page marks a fan-out's members judged when
    // none were left pending, and hiding still-pending candidates is the
    // worse of the two ways it can be wrong. A dash is never zero, on the
    // wire as much as in a column.
    let cascade = crate::commands::review::cascade_tally(&report);
    Json(serde_json::json!({
        "ok": true,
        "landed": landed,
        "cascaded": cascade.map(|(c, _)| c),
        "left_pending": cascade.map(|(_, left)| left),
        "output": report.trim(),
    }))
    .into_response()
}

#[derive(serde::Deserialize)]
pub struct ShadowQuery {
    pub limit: Option<usize>,
}

/// GET /api/queue/shadow — the graph's surfaced-verdict queue: live shadow
/// facts that are about to matter, each with the reasons it surfaced.
/// Passed through from `mecha review shadow --json` (which runs the
/// owner's `mecha-graph` binary), so the page shows the graph's own
/// account — counts included: `shadow_live` and `shadow_served` ride the
/// envelope beside `surfaced`.
pub async fn shadow(State(state): St, Query(q): Query<ShadowQuery>) -> Response {
    let limit = q.limit.unwrap_or(10).min(50).to_string();
    match self_json(&state, &["review", "shadow", "--json", "--limit", &limit]).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            format!(
                "{e:#}
"
            ),
        )
            .into_response(),
    }
}

#[derive(serde::Deserialize)]
pub struct ShadowVerdictBody {
    pub uid: String,
    /// true = confirm (a human stands behind it, tier → reviewed);
    /// false = refute (never true; retracted, and the reason feeds the
    /// graph's rejection memory).
    pub confirm: bool,
    pub reason: Option<String>,
}

/// POST /api/queue/shadow/verdict — decide one surfaced shadow fact.
///
/// This is a human surface: the request rides the owner's authenticated
/// web session and lands in the owner's own `mecha-graph` binary. The
/// verdict verbs are deliberately absent from the MCP tool surface
/// (`kg_shadow_queue` is read-only) — the model can show the queue, but
/// only a hand on an owner surface can settle it.
pub async fn shadow_verdict(State(state): St, Json(body): Json<ShadowVerdictBody>) -> Response {
    let mut args: Vec<&str> = vec!["review", "shadow"];
    if body.confirm {
        args.extend(["--confirm", &body.uid]);
    } else {
        args.extend(["--refute", &body.uid]);
        if let Some(r) = body.reason.as_deref().filter(|r| !r.trim().is_empty()) {
            args.extend(["--reason", r]);
        }
    }
    verb(&state, &args).await
}

#[derive(serde::Deserialize)]
pub struct BindBody {
    pub id: i64,
    /// Exact display name of the entity to bind to; omitted, the graph takes
    /// its own top suggestion.
    pub to: Option<String>,
}

/// POST /api/queue/bind — rebind a candidate's unresolvable subject.
///
/// The way through `cannot resolve subject 'X'` without leaving the surface
/// that reported it, and the reason this exists on the phone at all: the
/// error was already arriving here, with the two keys that answer it
/// (`b` and `A`) reachable only from the TUI. The old spelling is learned as
/// an alias graph-side, so the fix outlives this one candidate — and on a
/// *group*, binding the leader unblocks the whole cascade, because sharing a
/// subject is most of what made it a group.
///
/// The candidate stays pending: a bound subject is a candidate that can now
/// be accepted, not one that has been.
pub async fn bind(State(state): St, Json(body): Json<BindBody>) -> Response {
    let id = body.id.to_string();
    let mut args: Vec<&str> = vec!["review", "bind", &id];
    if let Some(to) = body.to.as_deref().filter(|t| !t.trim().is_empty()) {
        args.extend(["--to", to]);
    }
    verb(&state, &args).await
}

/// Like `verb`, but the child's stdout is JSON to pass through.
pub(super) async fn self_json(
    state: &super::WebState,
    args: &[&str],
) -> anyhow::Result<serde_json::Value> {
    self_json_within(state, args, 30).await
}

/// `self_json` with the budget stated, for the one child that legitimately
/// runs minutes (the global grouping embeds the whole queue).
pub(super) async fn self_json_within(
    state: &super::WebState,
    args: &[&str],
    secs: u64,
) -> anyhow::Result<serde_json::Value> {
    self_json_input_within(state, args, secs, None).await
}

#[derive(Debug)]
pub(super) struct JsonChildFailure {
    pub message: String,
    pub output: Option<serde_json::Value>,
}

impl std::fmt::Display for JsonChildFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for JsonChildFailure {}

#[cfg(test)]
tokio::task_local! { pub(crate) static JSON_CHILD_EXE: std::path::PathBuf; }

pub(crate) fn json_child_exe() -> std::path::PathBuf {
    #[cfg(test)]
    let executable = JSON_CHILD_EXE
        .try_with(Clone::clone)
        .unwrap_or_else(|_| crate::exe::self_exe());
    #[cfg(not(test))]
    let executable = crate::exe::self_exe();
    executable
}

/// The same CLI boundary, with private text on stdin rather than a disk draft.
pub(super) async fn self_json_input_within(
    state: &super::WebState,
    args: &[&str],
    secs: u64,
    input: Option<&str>,
) -> anyhow::Result<serde_json::Value> {
    let _ = state;
    let mut cmd = tokio::process::Command::new(json_child_exe());
    if let Some(dir) = super::child_cwd() {
        cmd.current_dir(dir);
    }
    cmd.args(args);
    json_child_within(cmd, secs, input).await
}

pub(crate) async fn json_child_within(
    cmd: tokio::process::Command,
    secs: u64,
    input: Option<&str>,
) -> anyhow::Result<serde_json::Value> {
    json_child_reply(cmd, secs, input, None).await
}

/// Read a large, typed reply without building an intermediate JSON tree.
/// For bounded replies discard diagnostics and stop the group on overflow.
pub(crate) async fn json_child_reply<T: serde::de::DeserializeOwned>(
    mut cmd: tokio::process::Command,
    secs: u64,
    input: Option<&str>,
    limit: Option<usize>,
) -> anyhow::Result<T> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    cmd.stdin(if input.is_some() {
        std::process::Stdio::piped()
    } else {
        std::process::Stdio::null()
    })
    .stdout(std::process::Stdio::piped())
    .stderr(if limit.is_some() {
        std::process::Stdio::null()
    } else {
        std::process::Stdio::piped()
    })
    .kill_on_drop(true)
    .process_group(0);
    let mut child = cmd.spawn()?;
    struct Group(Option<u32>);
    impl Drop for Group {
        fn drop(&mut self) {
            // SAFETY: only the group started for this child and its descendants.
            if let Some(pid) = self.0 {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
            }
        }
    }
    let mut group = Group(Some(
        child
            .id()
            .ok_or_else(|| anyhow::anyhow!("child pid unavailable"))?,
    ));
    let stdin = child.stdin.take();
    let output = tokio::time::timeout(std::time::Duration::from_secs(secs), async {
        let write = async move {
            if let (Some(mut stdin), Some(text)) = (stdin, input) {
                stdin.write_all(text.as_bytes()).await?;
                stdin.shutdown().await?;
            }
            Ok::<_, std::io::Error>(())
        };
        if let Some(limit) = limit {
            let mut stdout = child
                .stdout
                .take()
                .expect("piped stdout")
                .take(limit as u64 + 1);
            let read = async {
                let mut bytes = Vec::new();
                if stdout.read_to_end(&mut bytes).await? > limit {
                    return Err(std::io::Error::other("child reply exceeds the limit"));
                }
                Ok(bytes)
            };
            let ((), stdout, status) = tokio::try_join!(write, read, child.wait())?;
            return Ok(std::process::Output {
                stdout,
                status,
                stderr: Vec::new(),
            });
        }
        let (written, output) = tokio::join!(write, child.wait_with_output());
        let output = output?;
        if output.status.success() {
            written?;
        }
        Ok::<_, std::io::Error>(output)
    })
    .await
    .map_err(|e| anyhow::Error::new(e).context("timed out"))??;
    group.0 = None;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(JsonChildFailure {
            message: stderr.lines().last().unwrap_or("failed").into(),
            output: serde_json::from_slice(&output.stdout).ok(),
        }
        .into());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[derive(serde::Deserialize)]
pub struct RejectBody {
    #[serde(default)]
    pub reason: String,
}

/// Exactly one of the two: the prose (`outbox edit --body-file`), or the
/// whole arguments as an object (`outbox edit --args-file`) — the second is
/// how the event editor changes a time or a calendar, which are not prose.
#[derive(serde::Deserialize)]
pub struct EditBody {
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub args: Option<serde_json::Value>,
}

/// What the review's attach control sends: files to add (as the compose
/// form sends them) and names to take off.
#[derive(serde::Deserialize)]
pub struct AttachBody {
    #[serde(default)]
    pub files: Vec<super::mail::ComposeFile>,
    #[serde(default)]
    pub remove: Vec<String>,
}

/// POST /api/outbox/{id}/attach — the owner's files onto a pending draft,
/// through `outbox attach`, so the pinning, the caps and the refusal for a
/// draft that carries no files stay in one place. The uploads sit in a
/// private scratch directory for as long as the CLI runs and no longer;
/// the outbox keeps its own copy.
pub async fn attach(
    State(state): St,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<AttachBody>,
) -> Response {
    let mut args = vec!["outbox".to_string(), "attach".to_string(), id];
    for name in body.remove {
        // One word, so a name that begins with a hyphen is a value and
        // never read as a flag (review of #1000).
        args.push(format!("--remove={name}"));
    }
    let uploads = if body.files.is_empty() {
        None
    } else {
        match super::mail::compose_uploads(&body.files) {
            Ok((dir, paths)) => {
                for p in paths {
                    args.push("--attach-upload".to_string());
                    args.push(p);
                }
                Some(dir)
            }
            Err(e) => return (StatusCode::BAD_REQUEST, format!("{e}\n")).into_response(),
        }
    };
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let response = verb(&state, &argv).await;
    drop(uploads);
    response
}

/// POST /api/outbox/{id}/approve — the page confirmed (tainted drafts with
/// the exact arguments on screen); `--yes` hands that confirmation to the
/// CLI, exactly as the TUI modal does.
///
/// **A reply is released only with the recipients its review showed**
/// (`recipients`: the answer of [`recipients`], or the owner's saved list
/// when the card showed that): the release is held to that list and
/// refused when the thread, or the draft, now gives another
/// (`DRAFTS-HOME-DESIGN.md` §3.5). A reply approved here without one was
/// approved on a page that could not say who it goes to, which is how a
/// reply reached its own writer on 2026-12-13, so it is refused and not
/// sent unheld. The terminal, Slack and the call release as they did.
pub async fn approve(
    State(state): St,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<ApproveBody>>,
) -> Response {
    let ApproveBody {
        recipients: list,
        accepted,
    } = body.map(|Json(b)| b).unwrap_or_default();
    // Unknown is not "not a reply": nothing is released unread.
    let item = match staged(&state, &id) {
        Ok(item) => item,
        Err(refusal) => return *refusal,
    };
    if let Some(review) = item.work_review() {
        if let Err(e) = review.check(&item, list.as_ref(), &accepted) {
            return (StatusCode::CONFLICT, e.to_string()).into_response();
        }
    }
    match release_command(&id, &item, list) {
        Ok(mut command) => {
            command.extend(
                accepted
                    .into_iter()
                    .map(|a| format!("--accept-address={a}")),
            );
            let command: Vec<&str> = command.iter().map(String::as_str).collect();
            verb(&state, &command).await
        }
        Err(why) => (StatusCode::BAD_REQUEST, format!("{why}\n")).into_response(),
    }
}

/// The release a page's approve becomes, or why there is none. A reply
/// whose recipients mecha can read is held to the list its page showed,
/// the owner's own list included: the page shows that one from the draft
/// and sends it back, and the release compares the two
/// (`outbox::release_args`). So a page still showing the thread's list
/// after another card saved the owner's cannot send to a list it did not
/// show (review of #1109). This is the half of the rule that does not
/// depend on the page: a page that showed no list, an old one or one
/// rewritten, is refused here and nothing is sent unheld. A list sent
/// with anything else is refused too, since nothing would hold that send
/// to it.
fn release_command(
    id: &str,
    item: &OutboxItem,
    list: Option<Value>,
) -> Result<Vec<String>, &'static str> {
    let mut command: Vec<String> = ["outbox", "approve", id, "--yes"].map(String::from).into();
    match (held_reply(item), list) {
        (false, None) => {}
        // One token: the value is a flag's and never read as another flag.
        (true, Some(list)) => command.push(format!("--expect-recipients={list}")),
        (true, None) => {
            return Err(
                "this reply's recipients were not read, so it was not sent. Reload the page \
                 and open it again.",
            )
        }
        (false, Some(_)) => return Err("only a reply is held to recipients; nothing was sent"),
    }
    Ok(command)
}

/// What a release from the page may carry.
#[derive(serde::Deserialize, Default)]
pub struct ApproveBody {
    #[serde(default)]
    pub accepted: Vec<String>,
    /// `{"to": [..], "cc": [..]}`, as [`recipients`] answered it.
    #[serde(default)]
    pub recipients: Option<serde_json::Value>,
}

/// Is this a reply whose recipients mecha can work out: the unified mail
/// server's `mail_reply`, on a thread it names. Its web release is held to
/// the list its review showed. Any other tool that replies is released as
/// it always was, because nothing here can say who it would reach.
fn held_reply(item: &OutboxItem) -> bool {
    item.tool.rsplit("__").next() == Some("mail_reply") && item.args["thread_id"].is_string()
}

/// `mecha-mail reply-recipients` for a staged reply, from the reply's own
/// arguments, so the read applies the rule the send will. The thread id
/// goes after `--`: it is the provider's text and may begin with a dash.
fn reply_recipients_args(item: &OutboxItem) -> Option<Vec<String>> {
    if !held_reply(item) {
        return None;
    }
    let args = &item.args;
    let mut out = vec!["reply-recipients".to_string()];
    for (flag, key) in [("--account", "account"), ("--message", "message_id")] {
        // One token each: an Outlook message id is from the same id space
        // as a thread id and may begin with a hyphen, which as a token of
        // its own the program would read as a flag.
        if let Some(v) = args[key].as_str().filter(|v| !v.trim().is_empty()) {
            out.push(format!("{flag}={v}"));
        }
    }
    for (flag, key) in [("--reply-all", "reply_all"), ("--from-only", "from_only")] {
        if args[key].as_bool() == Some(true) {
            out.push(flag.to_string());
        }
    }
    out.push("--".to_string());
    out.push(args["thread_id"].as_str()?.to_string());
    Some(out)
}

/// GET /api/outbox/{id}/recipients — who a staged reply would reach if it
/// were sent now: the mail program's own answer, read from the mailbox
/// (`mecha-mail reply-recipients`), with no agent, tool or model in the
/// path. `404` for a draft that is not a reply this can read. A failed
/// read is an error and never an empty list: the page offers no Send for a
/// reply it could not read unless the owner saved a list.
pub async fn recipients(State(state): St, UrlPath(id): UrlPath<String>) -> Response {
    let item = match staged(&state, &id) {
        Ok(item) => item,
        Err(refusal) => return *refusal,
    };
    match read_recipients(&item).await {
        Ok(answer) => Json(answer).into_response(),
        Err(refusal) => *refusal,
    }
}

async fn read_recipients(item: &OutboxItem) -> Result<Value, Box<Response>> {
    let Some(args) = reply_recipients_args(item) else {
        return Err(Box::new(
            (
                StatusCode::NOT_FOUND,
                "not a reply whose recipients can be read\n",
            )
                .into_response(),
        ));
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = super::mail::mail_program(&args)
        .await
        .map_err(|e| Box::new(e.into_response()))?;
    serde_json::from_slice(&out).map_err(|e| {
        Box::new(
            (
                StatusCode::BAD_GATEWAY,
                format!("unreadable recipients: {e}\n"),
            )
                .into_response(),
        )
    })
}

/// One staged draft, for a route that acts on it, by its whole id: the
/// page holds it, so this is one file read (`OutboxStore::item_exact`) and
/// never the prefix lookup's parse of every draft, and the draft this
/// decides on is the one the release then names. A store that will not
/// open, or a draft that will not read, is its own finding (500) and never
/// "no such draft" (404).
fn staged(state: &super::WebState, id: &str) -> Result<OutboxItem, Box<Response>> {
    let failed = |e: anyhow::Error| {
        Box::new((StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}\n")).into_response())
    };
    let absent = || Box::new((StatusCode::NOT_FOUND, format!("no draft `{id}`\n")).into_response());
    if !mecha_core::outbox::is_item_id(id) {
        return Err(absent());
    }
    let store = OutboxStore::open(&state.review.outbox_root).map_err(failed)?;
    store.item_exact(id).map_err(failed)?.ok_or_else(absent)
}

#[derive(serde::Deserialize)]
pub struct ReconcileBody {
    pub outcome: String,
    pub evidence: String,
}

/// Record the owner's delivery finding. This never invokes the send tool.
pub async fn reconcile(
    State(state): St,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<ReconcileBody>,
) -> Response {
    if !matches!(body.outcome.as_str(), "delivered" | "not-delivered")
        || body.evidence.trim().is_empty()
    {
        return (
            StatusCode::BAD_REQUEST,
            "choose delivered or not-delivered and record evidence",
        )
            .into_response();
    }
    verb(
        &state,
        &[
            "outbox",
            "reconcile",
            &id,
            "--outcome",
            &body.outcome,
            "--evidence",
            &body.evidence,
        ],
    )
    .await
}

fn reject_argv<'a>(id: &'a str, reason: &'a str) -> Vec<&'a str> {
    let mut args = vec!["outbox", "reject"];
    let reason = reason.trim();
    if !reason.is_empty() {
        args.extend(["--reason", reason]);
    }
    args.extend(["--", id]);
    args
}

pub async fn reject(
    State(state): St,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<RejectBody>,
) -> Response {
    verb(&state, &reject_argv(&id, &body.reason)).await
}

/// The list the page names. The mail server checks each mailbox again at
/// release with the same check (`parsed_address`), so one entry cannot
/// turn into two recipients in a header. A Cc left out is no Cc, as the
/// mail server reads it.
fn recipient_list(list: &Value) -> Result<(Vec<String>, Vec<String>), &'static str> {
    let field = |key: &str, what: &'static str| {
        let entries = match &list[key] {
            Value::Null if key == "cc" => return Ok(Vec::new()),
            Value::Array(entries) => entries,
            _ => return Err(what),
        };
        entries
            .iter()
            .map(|entry| {
                entry
                    .as_str()
                    .map(str::trim)
                    .filter(|s| mecha_core::mail_rules::engine::parsed_address(s).is_some())
                    .map(str::to_owned)
                    .ok_or("use one bare address per To or Cc entry")
            })
            .collect::<Result<Vec<_>, _>>()
    };
    if list["to"].as_array().is_none_or(Vec::is_empty) {
        return Err("a reply needs at least one To address");
    }
    Ok((
        field("to", "To must be a list of addresses")?,
        field("cc", "Cc must be a list of addresses")?,
    ))
}

/// The list the mailbox read gave, as text to compare with: the mail
/// server's own answer, so both fields are lists and To names someone, or
/// the read is short. Its addresses are not put through the page's check.
/// They are compared and never sent from here, and a thread whose own list
/// holds an address that check would refuse can still be re-addressed
/// (review of #1109).
fn read_list(answer: &Value) -> Option<(Vec<String>, Vec<String>)> {
    let field = |key: &str| {
        answer[key]
            .as_array()?
            .iter()
            .map(|e| e.as_str().map(str::trim).filter(|s| !s.is_empty()))
            .map(|e| e.map(str::to_owned))
            .collect::<Option<Vec<_>>>()
    };
    let to = field("to")?;
    (!to.is_empty()).then_some(())?;
    Some((to, field("cc")?))
}

/// The whole arguments to pass to the ordinary edit, or None when there
/// is nothing to write. Saving the rule's own answer as an owner's list
/// would turn off the comparison with the thread for an unchanged reply.
async fn recipient_edit(
    item: &OutboxItem,
    page: &Value,
    read: impl std::future::Future<Output = Result<Value, Box<Response>>>,
) -> Result<Option<Value>, Box<Response>> {
    let refuse =
        |status: StatusCode, why: &str| Box::new((status, format!("{why}\n")).into_response());
    if !held_reply(item) {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "not a reply whose recipients can be read",
        ));
    }
    if item.status != "pending" || item.delivery_uncertain() {
        return Err(refuse(
            StatusCode::CONFLICT,
            "this reply is not waiting for edits",
        ));
    }
    let (to, cc) = recipient_list(page).map_err(|why| refuse(StatusCode::BAD_REQUEST, why))?;
    // The message the card showed this reply answering. A precondition and
    // never the stamp: with it the page can cause a refusal, nothing else.
    let shown = page["answers_id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| {
            refuse(
                StatusCode::BAD_REQUEST,
                "the page did not say which message its recipients were read for",
            )
        })?;
    let answer = read.await?;
    let unreadable = || {
        refuse(
            StatusCode::BAD_GATEWAY,
            "could not read the recipients and the message this reply answers",
        )
    };
    let (rule_to, rule_cc) = read_list(&answer).ok_or_else(unreadable)?;
    let id = answer["answers"]["id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(unreadable)?;
    let from = answer["answers"]["from"].as_str().ok_or_else(unreadable)?;
    // This read is a second one: the card's list came from an earlier read.
    // A message that arrived between them would be recorded as the one the
    // owner reviewed, and every later check would compare it with itself.
    if id != shown {
        return Err(refuse(
            StatusCode::CONFLICT,
            "this reply would now answer a different message from the one this card showed. \
             Nothing was saved. Read the thread again before changing who it goes to.",
        ));
    }
    let set = |list: &[String]| {
        list.iter()
            .map(|s| s.to_ascii_lowercase())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let mut args = item.args.clone();
    if set(&to) == set(&rule_to) && set(&cc) == set(&rule_cc) {
        if args.get("recipients").is_none() {
            return Ok(None);
        }
        args.as_object_mut()
            .expect("held reply has a thread_id")
            .remove("recipients");
    } else {
        args["recipients"] = serde_json::json!({
            "to": to, "cc": cc, "answers": {"id": id, "from": from}
        });
    }
    Ok(Some(args))
}

/// POST /api/outbox/{id}/recipients — the page names To and Cc, and the
/// message its card showed the reply answering (`answers_id`). What is
/// recorded comes from the mailbox read made here, and nothing is saved
/// when that read finds another message than the card's.
pub async fn save_recipients(
    State(state): St,
    UrlPath(id): UrlPath<String>,
    Json(page): Json<Value>,
) -> Response {
    let item = match staged(&state, &id) {
        Ok(item) => item,
        Err(refusal) => return *refusal,
    };
    let args = match recipient_edit(&item, &page, read_recipients(&item)).await {
        Ok(Some(args)) => args,
        Ok(None) => {
            return Json(serde_json::json!({"ok": true, "output": "no change"})).into_response()
        }
        Err(refusal) => return *refusal,
    };
    // The mailbox may take a minute. Do not put back a body or files
    // another edit changed while we waited for it.
    match staged(&state, &id) {
        Ok(now) if now.args != item.args => {
            return (
                StatusCode::CONFLICT,
                "the draft changed. Review it again.\n",
            )
                .into_response()
        }
        Err(refusal) => return *refusal,
        _ => {}
    }
    edit_file(&state, &id, "--args-file", "json", &args.to_string()).await
}

/// POST /api/outbox/{id}/edit — the prose through `--body-file`, so the one
/// implementation of "edit" (guards, learning capture, no-prose refusal)
/// stays in the CLI.
pub async fn edit(
    State(state): St,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<EditBody>,
) -> Response {
    let (flag, ext, content) = match (body.body, body.args) {
        (Some(text), None) => ("--body-file", "md", text),
        (None, Some(args)) if args.is_object() => {
            // The event editor sends whole arguments. It must not be a
            // second way for the page to supply a reply's answers.id.
            let item = match staged(&state, &id) {
                Ok(item) => item,
                Err(refusal) => return *refusal,
            };
            if item.tool.rsplit("__").next() == Some("mail_reply")
                && args.get("recipients") != item.args.get("recipients")
            {
                return (
                    StatusCode::BAD_REQUEST,
                    "change To and Cc on the reply card\n",
                )
                    .into_response();
            }
            ("--args-file", "json", args.to_string())
        }
        (None, Some(_)) => {
            return (StatusCode::BAD_REQUEST, "`args` must be a JSON object\n").into_response()
        }
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                "send exactly one of `body` (the prose) or `args` (the whole arguments)\n",
            )
                .into_response()
        }
    };
    edit_file(&state, &id, flag, ext, &content).await
}

async fn edit_file(
    state: &super::WebState,
    id: &str,
    flag: &str,
    ext: &str,
    content: &str,
) -> Response {
    let path = match write_private_temp(ext, content) {
        Ok(path) => path,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}\n")).into_response(),
    };
    let path_str = path.to_string_lossy().to_string();
    let result = verb(state, &["outbox", "edit", id, flag, &path_str]).await;
    let _ = std::fs::remove_file(&path);
    result
}

/// Write `content` to a fresh file in the temp dir, for a CLI child to read.
///
/// Three properties, each for a reason. **No request bytes in the name** —
/// the item id arrives percent-decoded from the URL, and `%2e%2e%2f` walked
/// out of the temp dir before the CLI ever checked it. **Created, never
/// opened** (`create_new`): a path another local user planted first — a
/// symlink to something of the owner's — is refused rather than written
/// through, which a plain `fs::write` would do. **Owner-only** (0600): the
/// draft is private text. The name's random part is what makes planting
/// impractical in the first place; `create_new` is what makes it harmless.
fn write_private_temp(ext: &str, content: &str) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write as _;
    let dir = std::env::temp_dir();
    let tag = mecha_core::session::Session::new_id();
    let path = dir.join(format!("mecha-web-edit-{tag}.{ext}"));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut f = opts.open(&path)?;
    f.write_all(content.as_bytes())?;
    Ok(path)
}

/// Run our own binary and hand back its stdout, or the response a refusal
/// deserves — the first stderr line with a 409, the CLI's error *being* the
/// API's.
///
/// Split out of [`verb`] rather than duplicated because a caller sometimes
/// has to *read* what the child said (a verdict's own report is the only
/// account of how many candidates it landed on) and every such caller must
/// still refuse a spawn failure, a timeout and a non-zero exit identically.
/// Two spellings of that is two places for the statuses to drift.
/// The refusal is boxed because an axum `Response` is 128 bytes, and a
/// `Result` whose error dwarfs its success value is paid for by every call
/// that never fails — `clippy::result_large_err`, which the CI toolchain
/// enforces and this box's older clippy does not yet know about. Worth the
/// noise at three call sites: the alternative found the repo through a red
/// main rather than through a local run.
pub(super) async fn verb_output(
    state: &super::WebState,
    args: &[&str],
) -> Result<String, Box<Response>> {
    let _ = state; // state carries nothing the child needs; the store is the meeting point
    let mut cmd = tokio::process::Command::new(crate::exe::self_exe());
    if let Some(dir) = super::child_cwd() {
        cmd.current_dir(dir);
    }
    let output =
        match tokio::time::timeout(std::time::Duration::from_secs(120), cmd.args(args).output())
            .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(e)) => {
                return Err(Box::new(
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("spawning: {e:#}\n"),
                    )
                        .into_response(),
                ))
            }
            Err(_) => {
                return Err(Box::new(
                    (StatusCode::GATEWAY_TIMEOUT, "the verb timed out\n").into_response(),
                ))
            }
        };
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(Box::new(
            (
                StatusCode::CONFLICT,
                format!("{}\n", stderr.lines().last().unwrap_or("failed")),
            )
                .into_response(),
        ))
    }
}

/// Run our own binary and relay the outcome, for the verbs whose whole
/// answer is "it worked".
pub(super) async fn verb(state: &super::WebState, args: &[&str]) -> Response {
    match verb_output(state, args).await {
        Ok(out) => Json(serde_json::json!({ "ok": true, "output": out.trim() })).into_response(),
        Err(refusal) => *refusal,
    }
}

pub fn review_state(config: &mecha_core::config::Config) -> Result<ReviewState> {
    let outbox_root = match config.outbox.dir.clone() {
        Some(dir) => dir,
        None => OutboxStore::default_root().context("resolving the outbox root")?,
    };
    Ok(ReviewState {
        outbox_root,
        sessions_dir: Session::default_dir().ok(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_discard_keeps_an_optional_reason() {
        let body: super::RejectBody = serde_json::from_str("{}").unwrap();
        for reason in [body.reason.as_str(), "  "] {
            assert_eq!(
                super::reject_argv("--all", reason),
                ["outbox", "reject", "--", "--all"]
            );
        }
        assert_eq!(
            super::reject_argv("id", " no "),
            ["outbox", "reject", "--reason", "no", "--", "id"]
        );
    }

    /// The web edit's temp file: a fresh random name every call, owner-only,
    /// and never written through a path that already exists — which is what
    /// a planted symlink is (found on #258's review, pass 7).
    #[test]
    fn the_edit_temp_file_is_fresh_private_and_never_written_through() {
        let a = super::write_private_temp("md", "one").unwrap();
        let b = super::write_private_temp("md", "two").unwrap();
        assert_ne!(a, b, "two calls, two files");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "one");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&a).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "owner-only, got {mode:o}");
        }
        // `create_new` is the property: an existing path is refused, not
        // truncated and written through.
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        assert!(opts.open(&a).is_err());
        let _ = std::fs::remove_file(&a);
        let _ = std::fs::remove_file(&b);
    }

    use super::*;

    #[test]
    fn a_drafts_file_is_its_entry_by_name_and_shown_only_if_it_is_the_pinned_bytes() {
        use mecha_core::carried::kept;
        let dir = std::env::temp_dir().join(format!("mecha-outbox-file-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // sha256 of "%PDF".
        let sha = "315d429b7714cedb6ad04ac31240145257692630457f3c88253c5beceac76027";
        std::fs::write(dir.join(sha), b"%PDF").unwrap();
        let args = json!({"attachments": [
            {"name": "receipt.pdf", "sha256": sha, "size": 4},
            {"name": "loose.pdf", "path": "attachments/loose.pdf"},
            {"name": "odd.pdf", "sha256": "../../etc/passwd", "size": 4},
            {"name": "resized.pdf", "sha256": sha, "size": 5},
        ]});
        let entry = carried_entry(&args, "receipt.pdf").unwrap();
        assert_eq!(kept(&dir, entry).unwrap(), b"%PDF");
        // Not in the draft: the request's text is a name and nothing else.
        for name in ["absent.pdf", sha, "../files/x"] {
            assert!(carried_entry(&args, name).is_none(), "{name}");
        }
        assert!(carried_entry(&json!({}), "receipt.pdf").is_none());
        // In the draft and not a pin, or not the pinned bytes: refused.
        for name in ["loose.pdf", "odd.pdf", "resized.pdf"] {
            assert!(
                kept(&dir, carried_entry(&args, name).unwrap()).is_err(),
                "{name}"
            );
        }
        std::fs::write(dir.join(sha), b"%PDX").unwrap();
        let swapped = kept(&dir, entry).unwrap_err();
        assert!(
            swapped.contains("not the file that was reviewed"),
            "{swapped}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    use mecha_core::agent::Taint;
    use serde_json::json;

    const QUEUE_SVELTE: &str = include_str!("../../../../web/src/lib/Queue.svelte");

    /// The body of a top-level function in the queue pane's script block,
    /// from its opening line to the `\n  }` that closes it at script indent.
    fn queue_fn(name: &str) -> &'static str {
        let after = QUEUE_SVELTE
            .split_once(&format!("function {name}("))
            .unwrap_or_else(|| panic!("Queue.svelte must still define `{name}`"))
            .1;
        after
            .split_once("\n  }")
            .expect("the function must still close at script indent")
            .0
    }

    /// **Leaving a similarity group must cost nothing.**
    ///
    /// The whole-queue layer embeds every pending statement, which the route
    /// below budgets three hundred and sixty seconds for. `closeItems` used
    /// to answer the Back arrow by re-running exactly that query whenever a
    /// verdict had been filed inside the group — so a glance was free and the
    /// actual work was not, and the ordinary loop of a sitting (open a group,
    /// reject a few, step back) paid minutes each time round. It was reported
    /// as the thing that ended the desire to clear the queue, which is the
    /// real cost of a slow surface: not the wait, the abandonment.
    ///
    /// Nothing needs re-deriving. The page knows which ids it judged, and the
    /// TUI has rebuilt the group from its survivors since the level existed.
    ///
    /// Asserted against the source because this pane has no JS test rig, and
    /// checked as an *absence*: any call out of either function — `fetch`, or
    /// an open helper — reintroduces the wait. With the old body in place this
    /// fails on `openGlobal`.
    #[test]
    fn leaving_a_similarity_group_makes_no_request() {
        for name in ["closeItems", "reconcileGroup"] {
            let body = queue_fn(name);
            for forbidden in ["fetch(", "openGlobal(", "openGroups(", "loadGroups("] {
                assert!(
                    !body.contains(forbidden),
                    "{name} must not call `{forbidden}` — leaving a group would re-embed \
                     the queue. Prune the listing from the survivors instead.\n{body}"
                );
            }
        }
        // And the pruning must still happen, or "costs nothing" is bought by
        // leaving the card describing members the reviewer just judged away.
        let reconcile = queue_fn("reconcileGroup");
        assert!(
            reconcile.contains("survivors"),
            "reconcileGroup must rebuild the group from its survivors:\n{reconcile}"
        );
    }

    /// **The listing is brought into step by the verdict, not by the exit.**
    ///
    /// Back is not the only way off the group screen — the Review tabs are one
    /// tap away and unmount the pane, while the cached listing outlives it. So
    /// a prune that only ran on the way out could be walked around: reject
    /// three members, tap Outbox, tap back, reopen the grouping, and the cache
    /// serves a card still offering all seven. Worse than a wrong count if the
    /// leader was among them — a verdict seeded on a candidate that is gone
    /// fails, a fan-out from a failed verdict cascades nothing by the graph's
    /// own rule, and the card cannot be cleared at all, only regrouped.
    ///
    /// So the write-back belongs where the verdict lands, which no navigation
    /// can route around.
    #[test]
    fn a_member_verdict_writes_the_group_back_itself() {
        assert!(
            queue_fn("itemVerdict").contains("reconcileGroup()"),
            "itemVerdict must reconcile the group as the verdict lands"
        );
        assert!(
            queue_fn("openItems").contains("reconcileGroup()"),
            "openItems must reconcile away members judged before it was opened"
        );
    }

    /// One listing, one cache key.
    ///
    /// The cross-class layer can be asked with no threshold, or with the floor
    /// the server would have picked anyway — the same listing under two names.
    /// Filing it under both made the entries alias, and a write-back then had
    /// to find its own siblings; it could not, because a cached open re-keyed
    /// the listing to whichever name it was looked up under. A group emptied
    /// from inside came back offering to accept candidates already verdicted:
    /// the exact staleness the write-back exists to prevent.
    ///
    /// Resolving the name instead of duplicating the entry removes the class,
    /// so `cacheGroups` writes one key and a regroup overwrites the row it
    /// read.
    #[test]
    fn a_grouping_is_cached_under_exactly_one_key() {
        let body = queue_fn("cacheGroups");
        assert_eq!(
            body.matches("groupCache.set").count(),
            1,
            "cacheGroups must write one key, not a key and its aliases:\n{body}"
        );
        assert!(
            QUEUE_SVELTE.contains("defaultGlobalThreshold"),
            "the default cross-class floor must be resolved to the floor it means, \
             so one listing cannot be filed under two names"
        );
    }

    /// **A verdict reaches every cached listing, not just the one on screen.**
    ///
    /// A pending candidate sits in several cache entries at once: the stepper
    /// makes an entry per floor and a pair above the stricter one is in both,
    /// and a within-class near-repeat is in its class listing *and* the global
    /// one. A write-back that only touched `groups.key` left the others
    /// offering a candidate already verdicted — and a whole-group verdict
    /// seeded on one that is gone fails, cascades nothing, and leaves a card
    /// that only a Regroup can clear, which is the wait this branch exists to
    /// remove. Verdicts from the Sample-12 deck reached no listing at all.
    ///
    /// Every entry into the groups screen used to be a fresh fetch, so none of
    /// this was reachable: the cache is what makes it reachable. So the ids
    /// are recorded where verdicts are SENT — one place, no caller able to
    /// miss it — and every listing is filtered on the way out of the cache.
    #[test]
    fn a_verdict_reaches_listings_other_than_the_one_on_screen() {
        assert!(
            queue_fn("sendVerdict").contains("judgedIds.add"),
            "the one place a verdict is sent must record it, or a caller can file \
             a verdict no cached listing hears about"
        );
        // Every way a listing reaches the screen, or the gap reopens on
        // whichever one was left unfiltered. Deliberately not an equality on
        // the call count: the first spelling of this pinned it at two and so
        // would have *blocked* the fix for the third install path — the
        // error-restore — instead of catching that it was missing. A test
        // that forbids a correct change is worse than the one it replaced.
        let load = queue_fn("loadGroups");
        assert!(
            load.matches("withoutJudged(").count() >= 3,
            "every listing that reaches the screen must be filtered — the cache hit, \
             the fresh fetch, and the restore after a failed regroup:\n{load}"
        );
    }

    /// **A number nobody has is not zero.**
    ///
    /// `cascade_tally` answers `None` when the child's report carries no
    /// `cascade:` line — an older graph binary, a changed line, a cascade that
    /// died before printing. Flattening that to `(0, 0)` on the way out told
    /// the page "nothing was left pending" on the strength of a tally that had
    /// not been read, and the page acts on exactly that: it marks a fan-out's
    /// members judged, which hides still-pending candidates for the session.
    ///
    /// So the field is nullable, and the page tests `=== 0` rather than
    /// falsiness. This is the wire half; the reader half is asserted below it.
    #[test]
    fn an_unreadable_cascade_is_null_not_zero() {
        use crate::commands::review::cascade_tally;
        assert_eq!(
            cascade_tally("#12 rejected\ncascade: 4 rejected, 2 left pending"),
            Some((4, 2))
        );
        assert_eq!(
            cascade_tally("#12 rejected\ncascade: 6 rejected"),
            Some((6, 0))
        );
        // The case the flattening erased: a landed seed whose cascade arm said
        // nothing this can parse.
        assert_eq!(
            cascade_tally("#12 rejected\n(cascade arm produced no line)"),
            None
        );

        // And the page must not treat that `null` as "none left pending".
        let send = queue_fn("sendVerdict");
        assert!(
            send.contains("out?.left_pending === 0"),
            "a falsy test cannot tell `null` from a real zero:\n{send}"
        );
    }

    /// A count that has stopped being true is worse than an absent one.
    ///
    /// `classes` renders as per-class chips directly under a kicker reading
    /// "N near-repeats". Carrying it through a reconcile leaves the two
    /// disagreeing on the same card — reject four of seven and the kicker says
    /// three while the chips still sum to seven. Re-deriving it is not the
    /// alternative (the key is the graph's `cluster_key` and this page must
    /// not own a second copy of that rule); dropping it is. The page-level
    /// cross-class caution is not on the chips and survives without them.
    #[test]
    fn a_shrunken_group_stops_showing_its_old_class_spans() {
        assert!(
            queue_fn("reconcileGroup").contains("g.classes = null"),
            "a group that lost members must drop its class chips"
        );
        assert!(
            queue_fn("withoutJudged").contains("classes: null"),
            "a group rebuilt out of the cache must drop its class chips too"
        );
    }

    /// **A partial fan-out must not hide the members it left behind.**
    ///
    /// Between the two ways this page can be wrong about a cached listing —
    /// showing a candidate that is gone, or hiding one that is still there —
    /// the second is much the worse, because it is silent and a Regroup does
    /// not undo it. A first pass recorded every cascade id as judged on the
    /// belief that vetting only drops ids already decided. This route
    /// contradicts that on the same response: members are vetted per-id
    /// against the seed's class, an unresolvable subject fails the same way,
    /// and `left_pending` says how many stayed. Marking those judged removed
    /// them from every cached listing AND from the next fetch, which is
    /// filtered through the same set — invisible for the rest of the session.
    ///
    /// The route reports the number, so the page must read it, and the pane
    /// must say so out loud the way the TUI does.
    #[test]
    fn a_partial_cascade_leaves_its_survivors_visible() {
        let send = queue_fn("sendVerdict");
        assert!(
            send.contains("left_pending"),
            "the cascade may only be recorded as judged when all of it landed:\n{send}"
        );
        assert!(
            queue_fn("groupVerdict").contains("left_pending"),
            "a group verdict that swept less than it offered must say so"
        );
        // The number exists to be read: this is the field the page depends on.
        assert!(
            QUEUE_SVELTE.contains("left_pending"),
            "the page must consume the route's `left_pending`"
        );
    }

    /// The TUI's row has the same two numbers on it as the web card.
    ///
    /// `queues.rs` renders `×{g.size()}` with `spans: {c} ×{n}, …` directly
    /// underneath, so a group that lost members to a verdict reads `×3` above
    /// spans summing to seven — the same disagreement the web pane drops the
    /// chips to avoid. Both surfaces show a partially-judged group the same
    /// way, or the claim that they do is the thing that is wrong.
    #[test]
    fn the_tui_drops_its_spans_when_a_group_shrinks() {
        let src = include_str!("../../tui/mod.rs");
        let arm = src
            .split_once("// Back to the groups, updated LOCALLY")
            .expect("the local group rebuild must still be there")
            .1;
        let arm = &arm[..arm
            .find("modal.level = queues::Level::Groups")
            .unwrap_or(arm.len())];
        assert!(
            arm.contains("g.classes.clear()"),
            "a shrunken group must drop its spans line:\n{arm}"
        );
    }

    /// **A leader with nobody behind it is not a group, on all three paths.**
    ///
    /// A pair is the commonest group size there is, so judging one member is
    /// the ordinary case rather than an edge: it leaves a lone leader, and a
    /// card reading "1 near-repeats" over *Reject all 1* covers exactly one
    /// candidate the item list is already showing. Tapping it sends an empty
    /// cascade, which reaches the child as no `--cascade` at all and comes
    /// back with no `cascade:` line — so the pane announced that the fan-out
    /// could not be measured, about a group with nothing to fan out to.
    ///
    /// Two rebuild paths in this pane and one in the TUI, and they disagreed:
    /// `withoutJudged` dropped at one survivor while `reconcileGroup` dropped
    /// only at zero, and `split_first` kept the case in the modal. Nor did it
    /// self-heal — `reconcileGroup` had already written the emptied members
    /// to the cache, so the cached path saw a count that had not changed.
    #[test]
    fn a_group_of_one_is_dropped_wherever_a_group_is_rebuilt() {
        assert!(
            queue_fn("reconcileGroup").contains("survivors.length < 2"),
            "the live rebuild must drop a group that is down to its leader"
        );
        assert!(
            queue_fn("withoutJudged").contains("members.length === 0"),
            "the cached rebuild must drop a group that is down to its leader"
        );
        let src = include_str!("../../tui/mod.rs");
        let arm = src
            .split_once("// Back to the groups, updated LOCALLY")
            .expect("the local group rebuild must still be there")
            .1;
        assert!(
            arm[..arm
                .find("modal.level = queues::Level::Groups")
                .unwrap_or(arm.len())]
                .contains("!rest.is_empty()"),
            "the modal's rebuild must drop one too, or `both surfaces, one rule` is false"
        );
    }

    /// A notice about one group verdict must not outlive the screen it was
    /// about.
    ///
    /// It renders at the top of the pane at every depth, and the fan-out it
    /// describes belongs to a card that has just been removed. Left standing,
    /// it follows the reviewer into the class list and the sample deck and
    /// survives a Regroup that contradicts it — the failure the header's clock
    /// time is written to avoid, on a different field.
    ///
    /// **Scoped, not swept.** The first version cleared it by hand at each
    /// navigation point, and the one exit it missed was the only exit from the
    /// screen that writes it: the groups back arrow is an inline
    /// `() => { groups = null }` and cleared nothing. Counting clear sites
    /// could not find that — the missing one is a handler, not a function —
    /// and a test that counts would have gone on passing while any future
    /// handler reintroduced it. So the message carries the listing instance it
    /// belongs to and the render decides, which no new handler can get wrong.
    #[test]
    fn a_fan_out_notice_does_not_outlive_its_screen() {
        assert!(
            QUEUE_SVELTE.contains("notice.on === listingInstance"),
            "the notice must be scoped to the listing it describes, not cleared by hand \
             at each navigation point — the exits are handlers, and one was missed"
        );
        // `groups` gone is the back arrow, and it must hide the message too.
        assert!(
            QUEUE_SVELTE.contains("notice && groups && notice.on === listingInstance"),
            "leaving the groups screen must take the notice with it"
        );
        // Every install of a listing is a new instance, or a Regroup would
        // keep a message that contradicts what it just fetched.
        assert_eq!(
            queue_fn("loadGroups")
                .matches("listingInstance += 1")
                .count(),
            3,
            "each of the three ways a listing reaches the screen is a new instance"
        );
    }

    /// One door to the expensive query, so the cache cannot be walked around.
    ///
    /// A grouping is kept for the life of the page (`groupCache`), which is
    /// what makes the Back arrow and a tab switch free rather than a fresh
    /// two minutes. That only holds while every path to a listing goes
    /// through the one loader — a second `fetch` of this route added beside
    /// it would be a listing nobody cached and nobody could regroup.
    #[test]
    fn the_grouping_query_has_exactly_one_caller_in_the_page() {
        assert_eq!(
            QUEUE_SVELTE.matches("/api/queue/groups").count(),
            1,
            "every grouping must go through the cached loader in Queue.svelte"
        );
        assert!(
            QUEUE_SVELTE.contains("const groupCache"),
            "Queue.svelte must keep the listing across an unmount"
        );
    }

    fn item(id: &str, status: &str, created: &str) -> OutboxItem {
        OutboxItem {
            task_mail: None,
            mail_receipt: None,
            answering: None,
            predictions: Vec::new(),
            outcomes: Vec::new(),
            delivery_attempts: Vec::new(),
            output: None,
            author: Default::default(),
            filled_defaults: Vec::new(),
            call_id: None,
            id: id.into(),
            status: status.into(),
            tool: "mail__mail_reply".into(),
            kind: OutboxKind::Message,
            args_before: json!({"thread_id": "t", "body_markdown": "hi"}),
            args: json!({"thread_id": "t", "body_markdown": "hi", "account": "a"}),
            summary: "re: something".into(),
            session_id: None,
            workspace: None,
            taint: Taint {
                private: true,
                untrusted: true,
            },
            created_at: created.into(),
            resolved_at: None,
            reason: None,
            edited_by: None,
            resolved_by: None,
            error: None,
        }
    }

    /// The route itself, over the router: the reply is recognised from the
    /// store, and the page's list is read from the request. Both legs are
    /// refusals, so nothing is released and no program is started. A reply
    /// with no list is refused as unread; a draft that is not a reply,
    /// sent with a list, is refused with the other sentence, which it
    /// could not be unless the body had been read.
    #[tokio::test]
    async fn the_approve_route_reads_the_draft_and_the_pages_list() {
        use axum::{body::Body, http::Request};
        use mecha_core::outbox::Provenance;
        use tower::ServiceExt;
        let root = std::env::temp_dir().join(format!("mecha-approve-{}", uuid::Uuid::new_v4()));
        let store = OutboxStore::open(&root).unwrap();
        let stage = |tool: &str, args: serde_json::Value| {
            store
                .stage(
                    tool,
                    OutboxKind::Message,
                    args,
                    Taint::default(),
                    Provenance::default(),
                )
                .unwrap()
                .id
        };
        let reply = stage(
            "mail__mail_reply",
            json!({"thread_id": "t", "body_markdown": "hi"}),
        );
        let send = stage(
            "mail__mail_send",
            json!({"to": "priya@example.edu", "subject": "s", "body_markdown": "hi"}),
        );
        let post = |id: &str, action: &str, body: Option<serde_json::Value>| {
            let mut state = super::super::tests::test_state();
            state.review = std::sync::Arc::new(ReviewState {
                outbox_root: root.clone(),
                sessions_dir: None,
            });
            let mut request = Request::builder()
                .method("POST")
                .uri(format!("/api/outbox/{id}/{action}"))
                .header("Tailscale-User-Login", "owner@example.com")
                .header("x-mecha-request", "1");
            let body = match body {
                Some(json) => {
                    request = request.header("content-type", "application/json");
                    Body::from(json.to_string())
                }
                None => Body::empty(),
            };
            async move {
                let response = super::super::router(state, None)
                    .oneshot(request.body(body).unwrap())
                    .await
                    .unwrap();
                let status = response.status();
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                (status, String::from_utf8_lossy(&bytes).into_owned())
            }
        };

        let ask = |id: &str, body| post(id, "approve", body);
        let (status, said) = ask(&reply, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
        assert!(said.contains("recipients were not read"), "{said}");
        // An empty object is a body with no list, which is still no list.
        let (status, said) = ask(&reply, Some(json!({}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
        assert!(said.contains("recipients were not read"), "{said}");

        let list = json!({"recipients": {"to": ["priya@example.edu"]}});
        let (status, said) = ask(&send, Some(list.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
        assert!(said.contains("only a reply is held"), "{said}");

        // A draft that is not there is not a store that would not open.
        let (status, _) = ask("no-such-draft", Some(list)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        // The save route refuses before a mailbox read, and the whole
        // arguments edit cannot be used to choose the message from the page.
        let empty = json!({"to": [], "cc": []});
        let (status, said) = post(&reply, "recipients", Some(empty)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
        assert!(said.contains("at least one To"), "{said}");
        let forged = json!({"args": {"thread_id": "t", "recipients": thread_list()}});
        let (status, said) = post(&reply, "edit", Some(forged)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
        assert!(said.contains("change To and Cc"), "{said}");
        assert!(!store.item(&reply).unwrap().edited());
        assert_eq!(store.item(&reply).unwrap().status, "pending");
        assert_eq!(store.item(&send).unwrap().status, "pending");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The route's own rule, which holds whatever page is asking: a reply
    /// mecha can read recipients for is released with the list its page
    /// showed, or not at all.
    #[test]
    fn a_reply_is_released_from_the_page_only_with_the_list_it_showed() {
        let reply = item("d1", "pending", "2026-01-01T00:00:00Z");
        let mut other = reply.clone();
        other.tool = "mail__mail_send".into();
        let list = json!({"to": ["priya@example.edu"], "cc": []});
        assert_eq!(
            release_command("d1", &other, None).unwrap(),
            ["outbox", "approve", "d1", "--yes"]
        );
        assert_eq!(
            release_command("d1", &reply, Some(list.clone())).unwrap(),
            [
                "outbox",
                "approve",
                "d1",
                "--yes",
                r#"--expect-recipients={"to":["priya@example.edu"],"cc":[]}"#
            ]
        );
        // The page that showed no list: nothing is released, held or not.
        let why = release_command("d1", &reply, None).unwrap_err();
        assert!(
            why.contains("were not read") && why.contains("not sent"),
            "{why}"
        );
        // And a list nothing would hold the send to is not dropped quietly.
        let why = release_command("d1", &other, Some(list)).unwrap_err();
        assert!(why.contains("nothing was sent"), "{why}");
    }

    #[test]
    fn a_reply_with_saved_recipients_is_still_held_to_the_list_its_card_showed() {
        let mut reply = item("d1", "pending", "2026-01-01T00:00:00Z");
        assert!(release_command("d1", &reply, None).is_err());
        let list = json!({"to": ["desk@example.edu"], "cc": []});
        assert!(
            release_command("d1", &reply, Some(list.clone())).unwrap()[4]
                .starts_with("--expect-recipients=")
        );
        reply.args["recipients"] = json!({
            "to": ["other@example.com"], "cc": [],
            "answers": {"id": "m1", "from": "desk@example.edu"}
        });
        // Review of #1109: the pin was dropped here for such a draft, so a
        // page that showed the thread's list sent to the owner's. It is
        // passed on, whichever list it names, for the release to compare;
        // and a page that showed none still sends nothing.
        assert_eq!(
            release_command("d1", &reply, Some(list.clone())).unwrap()[4],
            format!("--expect-recipients={list}")
        );
        assert!(release_command("d1", &reply, None).is_err());
    }

    fn thread_list() -> Value {
        json!({
            "to": ["desk@example.edu", "Office@example.com"], "cc": ["team@example.edu"],
            "answers": {"id": "m1", "from": "desk@example.edu", "own": false}
        })
    }

    #[tokio::test]
    async fn matching_the_thread_writes_nothing_or_removes_the_saved_list() {
        let mut reply = item("d1", "pending", "2026-01-01T00:00:00Z");
        let page = json!({"to": [" office@example.com ", "DESK@example.edu", "desk@example.edu"],
            "cc": [" Team@example.edu "], "answers_id": "m1"});
        let read = || async { Ok(thread_list()) };
        assert_eq!(recipient_edit(&reply, &page, read()).await.unwrap(), None);
        let before = reply.args.clone();
        reply.args["recipients"] = json!({"to": ["another@example.com"], "cc": []});
        assert_eq!(
            recipient_edit(&reply, &page, read()).await.unwrap(),
            Some(before)
        );
    }

    #[tokio::test]
    async fn changing_to_and_cc_records_only_the_message_the_mailbox_read() {
        let reply = item("d1", "pending", "2026-01-01T00:00:00Z");
        // Same addresses, different fields. A page cannot name the message.
        let page = json!({
            "to": [" team@example.edu "], "cc": ["desk@example.edu", "Office@example.com"],
            "answers": {"id": "other", "from": "another@example.com"},
            "answers_id": "m1",
            "body_markdown": "different"
        });
        let mut expected = reply.args.clone();
        expected["recipients"] = json!({
            "to": ["team@example.edu"], "cc": ["desk@example.edu", "Office@example.com"],
            "answers": {"id": "m1", "from": "desk@example.edu"}
        });
        assert_eq!(
            recipient_edit(&reply, &page, async { Ok(thread_list()) })
                .await
                .unwrap(),
            Some(expected)
        );
    }

    #[tokio::test]
    async fn a_failed_or_incomplete_read_cannot_save_recipients() {
        let reply = item("d1", "pending", "2026-01-01T00:00:00Z");
        let page = json!({"to": ["other@example.com"], "cc": [], "answers_id": "m1"});
        let failed = async { Err(Box::new(StatusCode::SERVICE_UNAVAILABLE.into_response())) };
        assert_eq!(
            recipient_edit(&reply, &page, failed)
                .await
                .unwrap_err()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        for key in ["id", "from", "to", "cc"] {
            let mut incomplete = thread_list();
            if matches!(key, "id" | "from") {
                incomplete["answers"][key] = Value::Null;
            } else {
                incomplete[key] = Value::Null;
            }
            let refusal = recipient_edit(&reply, &page, async { Ok(incomplete) })
                .await
                .unwrap_err();
            assert_eq!(refusal.status(), StatusCode::BAD_GATEWAY);
        }
    }

    /// Review of #1109: the stamp came from the read made when Save was
    /// pressed, so a message that arrived while the owner typed was recorded
    /// as the one reviewed. The page says which message its card showed, and
    /// a save for any other writes nothing; a page that says none is refused
    /// before the mailbox is read.
    #[tokio::test]
    async fn a_save_for_a_message_the_card_did_not_show_writes_nothing() {
        let mut reply = item("d1", "pending", "2026-01-01T00:00:00Z");
        let mut page = json!({"to": ["other@example.com"], "cc": [], "answers_id": "m0"});
        let moved = |reply: &OutboxItem, page: &Value| {
            let (reply, page) = (reply.clone(), page.clone());
            async move {
                recipient_edit(&reply, &page, async { Ok(thread_list()) })
                    .await
                    .unwrap_err()
                    .status()
            }
        };
        assert_eq!(moved(&reply, &page).await, StatusCode::CONFLICT);
        // Going back to the thread's list is a save too.
        reply.args["recipients"] = json!({"to": ["another@example.com"], "cc": []});
        page["to"] = thread_list()["to"].clone();
        page["cc"] = thread_list()["cc"].clone();
        assert_eq!(moved(&reply, &page).await, StatusCode::CONFLICT);
        for unsaid in [Value::Null, json!(""), json!("  "), json!(7)] {
            page["answers_id"] = unsaid;
            let refusal = recipient_edit(&reply, &page, async {
                panic!("read mail for a page that named no message")
            })
            .await
            .unwrap_err();
            assert_eq!(refusal.status(), StatusCode::BAD_REQUEST);
        }
    }

    /// Review of #1109: the thread's own list is compared and never sent
    /// from here, so an address the page's check would refuse does not make
    /// a good read a failed one; and a page that names no Cc names none.
    #[tokio::test]
    async fn a_thread_with_an_unusual_address_can_still_be_readdressed() {
        let reply = item("d1", "pending", "2026-01-01T00:00:00Z");
        let mut thread = thread_list();
        thread["to"] = json!(["\"front desk\"@example.edu"]);
        thread["cc"] = json!([]);
        let page = json!({"to": ["desk@example.com"], "answers_id": "m1"});
        let saved = recipient_edit(&reply, &page, async { Ok(thread.clone()) })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            saved["recipients"],
            json!({"to": ["desk@example.com"], "cc": [],
                "answers": {"id": "m1", "from": "desk@example.edu"}})
        );
        // The page still cannot name such an address itself.
        let page = json!({"to": ["\"front desk\"@example.edu"], "cc": [], "answers_id": "m1"});
        let refusal = recipient_edit(&reply, &page, async { Ok(thread) })
            .await
            .unwrap_err();
        assert_eq!(refusal.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn only_a_pending_reply_with_a_to_and_bare_addresses_can_change_recipients() {
        let mut reply = item("d1", "pending", "2026-01-01T00:00:00Z");
        let mut page = json!({"to": ["desk@example.com"], "cc": [], "answers_id": "m1"});
        for (field, value, why) in [
            ("to", json!([]), "at least one To"),
            ("to", json!(["Desk <desk@example.com>"]), "one bare address"),
            (
                "cc",
                json!(["desk@example.com,other@example.com"]),
                "one bare address",
            ),
            ("cc", json!([12]), "one bare address"),
            ("to", json!(["nobody"]), "one bare address"),
        ] {
            page[field] = value;
            let refusal = recipient_edit(&reply, &page, async { panic!("invalid edit read mail") })
                .await
                .unwrap_err();
            let body = axum::body::to_bytes(refusal.into_body(), usize::MAX)
                .await
                .unwrap();
            assert!(String::from_utf8_lossy(&body).contains(why));
            page = json!({"to": ["desk@example.com"], "cc": [], "answers_id": "m1"});
        }
        reply.status = "sent".into();
        assert_eq!(
            recipient_edit(&reply, &page, async { Ok(thread_list()) })
                .await
                .unwrap_err()
                .status(),
            StatusCode::CONFLICT
        );
        reply.status = "pending".into();
        reply.tool = "mail__mail_send".into();
        let refusal = recipient_edit(&reply, &page, async { Ok(thread_list()) })
            .await
            .unwrap_err();
        let body = axum::body::to_bytes(refusal.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&body).contains("not a reply"));
    }

    /// The read behind a reply's review is asked with the reply's own
    /// arguments, so it applies the rule the send will. Only the unified
    /// server's reply is read; anything else has no list to hold it to.
    #[test]
    fn a_staged_replys_recipients_are_read_with_its_own_arguments() {
        let mut reply = item("a", "pending", "2026-01-01T00:00:00Z");
        assert!(held_reply(&reply));
        assert_eq!(
            reply_recipients_args(&reply).unwrap(),
            ["reply-recipients", "--account=a", "--", "t"]
        );
        reply.args = json!({
            "thread_id": "-AAMk=", "body_markdown": "hi", "message_id": "-AAMk7=",
            "reply_all": true, "from_only": false, "account": " ",
        });
        assert_eq!(
            reply_recipients_args(&reply).unwrap(),
            [
                "reply-recipients",
                "--message=-AAMk7=",
                "--reply-all",
                "--",
                "-AAMk="
            ]
        );
        reply.args = json!({"thread_id": "t", "from_only": true});
        assert_eq!(
            reply_recipients_args(&reply).unwrap(),
            ["reply-recipients", "--from-only", "--", "t"]
        );

        // No thread named, or another tool: nothing to read, nothing held.
        let mut other = item("b", "pending", "2026-01-01T00:00:00Z");
        other.args = json!({"body_markdown": "hi"});
        assert!(!held_reply(&other) && reply_recipients_args(&other).is_none());
        for tool in [
            "mail__mail_send",
            "mail__mail_forward",
            "outlook__outlook_reply",
        ] {
            let mut other = item("c", "pending", "2026-01-01T00:00:00Z");
            other.tool = tool.into();
            assert!(!held_reply(&other), "{tool}");
            assert!(reply_recipients_args(&other).is_none(), "{tool}");
        }
        // The bare name, as a server wired without a prefix gives it.
        let mut bare = item("d", "pending", "2026-01-01T00:00:00Z");
        bare.tool = "mail_reply".into();
        assert!(held_reply(&bare));
    }

    /// What a chat is told about its drafts: its own session's, the model's
    /// and never one the harness staged into the same store, oldest first,
    /// each with the call that staged it and the state the store has now.
    /// A sent draft is still listed, which is the point: the chat can say
    /// it went.
    #[test]
    fn a_chat_is_told_its_own_drafts_and_what_became_of_each() {
        let of = |id: &str, status: &str, created: &str, session: &str, call: &str| {
            let mut i = item(id, status, created);
            i.session_id = Some(session.into());
            i.call_id = Some(call.into());
            i
        };
        let mut sent = of("d-2", "sent", "2026-01-02T00:00:00Z", "s-1", "call-b");
        sent.resolved_at = Some("2026-01-02T00:01:00Z".into());
        let mut harness = of("d-4", "pending", "2026-01-04T00:00:00Z", "s-1", "call-d");
        harness.author = "harness".into();
        // Released once with no known outcome: still `pending` in the store,
        // and possibly in somebody's inbox.
        let mut unsure = of("d-3", "pending", "2026-01-03T00:00:00Z", "s-1", "call-c");
        unsure.error = Some("the send timed out".into());
        unsure.delivery_attempts = vec![mecha_core::outbox::DeliveryAttempt {
            prediction_id: None,
            id: "a-1".into(),
            started_at: "2026-01-03T00:05:00Z".into(),
            outcome: mecha_core::outbox::DeliveryOutcome::Unknown,
            resolved_at: None,
            evidence: None,
        }];
        let drafts = drafts_of(
            vec![
                unsure,
                sent,
                of("d-1", "rejected", "2026-01-01T00:00:00Z", "s-1", "call-a"),
                of("d-9", "pending", "2026-01-01T12:00:00Z", "s-2", "call-z"),
                harness,
                item("d-0", "pending", "2026-01-01T00:00:00Z"),
            ],
            "s-1",
        );
        let seen: Vec<(&str, Option<&str>, &str)> = drafts
            .iter()
            .map(|d| (d.id.as_str(), d.call_id.as_deref(), d.status.as_str()))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("d-1", Some("call-a"), "rejected"),
                ("d-2", Some("call-b"), "sent"),
                ("d-3", Some("call-c"), "pending"),
            ]
        );
        assert_eq!(
            drafts[1].resolved_at.as_deref(),
            Some("2026-01-02T00:01:00Z")
        );
        assert_eq!(drafts[1].label, "Reply");
        let unsure: Vec<(bool, Option<&str>)> = drafts
            .iter()
            .map(|d| (d.delivery_uncertain, d.error.as_deref()))
            .collect();
        assert_eq!(
            unsure,
            vec![
                (false, None),
                (false, None),
                (true, Some("the send timed out"))
            ],
            "a release nobody could confirm is told apart from a draft that waits"
        );

        // A store that cannot be read is not a chat with no drafts.
        let file = std::env::temp_dir().join(format!("mecha-not-a-store-{}", uuid::Uuid::new_v4()));
        std::fs::write(&file, "x").unwrap();
        assert_eq!(chat_drafts(&file, "s-1"), None);
        let _ = std::fs::remove_file(&file);
    }

    /// The store's read skips a file it cannot parse and returns a short
    /// list. For this reader that would be "this chat staged nothing", said
    /// about a draft that is waiting.
    #[test]
    fn a_draft_the_store_cannot_parse_is_not_a_chat_with_no_drafts() {
        let dir = std::env::temp_dir().join(format!("mecha-chat-drafts-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.join("outbox");

        // No store yet: no drafts, and the read does not create one.
        assert_eq!(chat_drafts(&root, "s-1"), Some(Vec::new()));
        assert!(!root.exists(), "a read created the store");

        std::fs::create_dir(&root).unwrap();
        let mut mine = item("d-1", "pending", "2026-01-01T00:00:00Z");
        mine.session_id = Some("s-1".into());
        std::fs::write(root.join("d-1.json"), serde_json::to_vec(&mine).unwrap()).unwrap();
        assert_eq!(chat_drafts(&root, "s-1").map(|d| d.len()), Some(1));

        // Another chat's draft from a build this one cannot read: not this
        // chat's finding, and it must not make every chat say so.
        std::fs::write(
            root.join("d-2.json"),
            r#"{"id":"d-2","session_id":"s-2","status":{"new":"shape"}}"#,
        )
        .unwrap();
        assert_eq!(chat_drafts(&root, "s-1").map(|d| d.len()), Some(1));
        assert_eq!(chat_drafts(&root, "s-3"), Some(Vec::new()));

        // This chat's own: the list would be one short, so it is not given.
        assert_eq!(chat_drafts(&root, "s-2"), None);

        // A file that is not JSON at all could be anyone's.
        std::fs::write(root.join("d-3.json"), "{ torn").unwrap();
        assert_eq!(chat_drafts(&root, "s-1"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The bug this endpoint was carrying: `mecha-graph accept <id>` reports
    /// a per-candidate failure on *stdout* and exits zero, so a page that
    /// keyed on the exit code dropped the card it had just sent and told the
    /// owner it had landed. Nothing had; the candidate is still pending.
    #[test]
    fn a_verdict_that_landed_on_nothing_is_not_a_success() {
        // A neutral subject on purpose: this repo is public, and the string
        // a resolve failure carries is a *name out of the owner's graph*.
        // The test is about the reporting, never about whose name it was.
        let report = "#9286 FAILED: cannot resolve subject 'Ada and Grace Fixture'\n";
        let (landed, failed) = crate::commands::review::tally_report(report);
        assert_eq!((landed, failed), (0, 1));
        assert!(
            crate::commands::review::why_nothing_landed(report).contains("cannot resolve subject"),
            "the reason is the child's own words — it is what the owner acts on"
        );
    }

    /// And the other half: a cascade that worked must not be mistaken for a
    /// failure by the same rule. The seed's line is the human verdict; the
    /// members are summarised on the graph's own `cascade:` line.
    #[test]
    fn a_cascade_that_landed_reports_its_two_numbers() {
        let report = "#601 accepted -> fact 3f2a (your verdict)\n\
                      cascade: 6 accepted, 0 left pending — one human verdict on the ladder\n";
        let (landed, _) = crate::commands::review::tally_report(report);
        assert_eq!(landed, 1, "one human verdict, whatever the fan-out");
        assert_eq!(crate::commands::review::cascade_tally(report), Some((6, 0)));
    }

    /// A report with no `FAILED` line and nothing accepted says *something*
    /// rather than an empty string: a refusal a person cannot read is a
    /// refusal they will retry forever.
    #[test]
    fn a_silent_report_still_names_itself() {
        assert!(!crate::commands::review::why_nothing_landed("").is_empty());
    }

    #[test]
    fn a_reply_row_reads_as_words_never_json() {
        let mut it = item("x", "pending", "2026-08-24T10:00:00Z");
        it.args = json!({
            "account": "campus",
            "thread_id": "f8a2c1d9e0aa9b",
            "subject": "Re: R01 resubmission",
            "body_markdown": "Dear Dirk,\n\nThank you for reaching out and for your interest in our work on the neural signature of trust and everything after it."
        });
        let row = row(&it);
        assert_eq!(row.label, "Reply");
        assert_eq!(row.headline, "Re: R01 resubmission");
        assert!(row.snippet.starts_with("Dear Dirk,"));
        assert!(row.snippet.chars().count() <= 145);
        assert!(!row.snippet.contains('{'), "raw JSON on a card was the bug");
        assert!(
            !row.snippet.contains("f8a2c1"),
            "ids tell a reviewer nothing"
        );
    }

    #[test]
    fn a_prose_less_draft_shows_short_args_and_hides_id_shaped_ones() {
        let mut it = item("y", "pending", "2026-08-24T10:00:00Z");
        it.tool = "docs__docs_replace".into();
        it.args = json!({
            "file_id": "110RA0YIgljxkaZXZcfnp7hKFLqeZtfnlnJRiBBn",
            "find": "Office hours Tu 2-4",
            "replace": "Office hours Th 1-3"
        });
        let row = row(&it);
        assert_eq!(row.label, "Doc edit");
        assert!(
            !row.snippet.contains("110RA0"),
            "the file id is noise on a card"
        );
        assert!(row.snippet.contains("Office hours"));
    }

    #[test]
    fn only_replies_and_forwards_carry_thread_and_message_ids_on_the_list() {
        let mut draft = item("a", "pending", "2026-08-24T10:00:00Z");
        let r = row(&draft);
        assert_eq!(r.status, "pending");
        assert_eq!(r.account.as_deref(), Some("a"));
        assert_eq!(r.thread_id.as_deref(), Some("t"));
        assert_eq!(r.message_id, None);

        draft.args["message_id"] = json!("m");
        for tool in ["mail__mail_reply", "mail_forward", "mail__mail_forward"] {
            draft.tool = tool.into();
            let r = row(&draft);
            assert_eq!(r.thread_id.as_deref(), Some("t"));
            assert_eq!(r.message_id.as_deref(), Some("m"));
        }
        // The very same arguments on another tool give it no place in Mail.
        for tool in [
            "mail__mail_send",
            "mail__calendar_create_event",
            "other_reply",
        ] {
            draft.tool = tool.into();
            let r = row(&draft);
            assert_eq!((r.thread_id, r.message_id), (None, None));
        }
        draft.kind = OutboxKind::Publish;
        draft.tool = "mail__mail_reply".into();
        let r = row(&draft);
        assert_eq!((r.thread_id, r.message_id), (None, None));

        let mut bad = item("b", "pending", "2026-08-24T10:00:00Z");
        bad.args["message_id"] = json!({"id": "m"});
        assert_eq!(row(&bad).message_id, None);
        bad.args = json!({"thread_id": 7, "message_id": {"id": "m"}});
        let (listed, resolved) = rows(vec![bad]);
        assert_eq!((listed.len(), resolved), (1, 0));
        let r = &listed[0];
        assert!(r.thread_id.is_none() && r.message_id.is_none());
    }

    #[test]
    fn an_events_row_carries_its_times_and_another_tools_are_not_an_events() {
        let mut it = item("c", "pending", "2026-08-24T10:00:00Z");
        it.tool = "mail__calendar_create_event".into();
        it.args = serde_json::json!({
            "start_time": "2031-05-06T15:00:00+02:00",
            "end_time": "2031-05-06T16:30:00+02:00",
            "all_day": false,
        });
        let r = row(&it);
        assert_eq!(r.start_time.as_deref(), Some("2031-05-06T15:00:00+02:00"));
        assert_eq!(r.end_time.as_deref(), Some("2031-05-06T16:30:00+02:00"));
        // Another tool's `end_time` is not an event's.
        it.tool = "mail__mail_send".into();
        let r = row(&it);
        assert_eq!((r.start_time, r.end_time), (None, None));
    }

    /// Ruling D3 carried to edits: the card carries who edited, so the page
    /// says "edited by you" only for the owner's edit (review of #348). The
    /// fixture's `args` already differ from `args_before`, with no stamp:
    /// an edit from before the field, which is nobody's in particular.
    #[test]
    fn a_card_says_who_edited_it() {
        let mut it = item("e", "pending", "2026-08-24T10:00:00Z");
        assert_eq!(row(&it).edited_by, Some("unknown"));
        it.edited_by = Some(mecha_core::closure::Actor::OwnerApproved);
        assert_eq!(row(&it).edited_by, Some("owner-approved"));
        it.edited_by = Some(mecha_core::closure::Actor::Owner);
        assert_eq!(row(&it).edited_by, Some("owner"));
        it.args = it.args_before.clone();
        it.edited_by = None;
        assert_eq!(row(&it).edited_by, None, "nobody edited it");
    }

    #[test]
    fn an_unknown_tool_still_reads_as_words() {
        let mut it = item("z", "pending", "2026-08-24T10:00:00Z");
        it.tool = "factory__bundle_publish".into();
        assert_eq!(row(&it).label, "Bundle publish");
    }

    #[test]
    fn pending_sorts_before_resolved_and_newest_first() {
        let (rows, resolved) = rows(vec![
            item("a", "sent", "2026-08-24T10:00:00Z"),
            item("b", "pending", "2026-08-20T10:00:00Z"),
            item("c", "pending", "2026-08-23T10:00:00Z"),
        ]);
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["c", "b", "a"]
        );
        assert_eq!(resolved, 1);
    }

    /// A read cut at `MAX_CHARS` says so, and one that was not says that: a
    /// thread clipped after its first message is otherwise indistinguishable
    /// from a one-message thread, and the page names a reply's recipient
    /// from how many messages it finds.
    #[test]
    fn a_clipped_source_read_is_marked_clipped() {
        let item = item("x", "pending", "2026-08-24T10:00:00Z");
        let read = |text: String| outbox_source::SourceRead {
            tool: "mail__mail_get_thread".into(),
            keys: vec!["thread_id".into()],
            join: outbox_source::Join::Asked,
            text,
        };
        let sources = [
            read(format!(
                "--- [work] From: A <a@x> · T\n\nlong…\n\n{}",
                outbox_source::CLIPPED_NOTE
            )),
            read("--- [work] From: A <a@x> · T\n\nshort".into()),
        ];
        let detail = detail_json(&item, &sources, None);
        assert_eq!(detail["sources"][0]["clipped"], true);
        assert_eq!(detail["sources"][1]["clipped"], false);
    }

    /// The goal note is rendered from a note the caller resolved, so this
    /// stays pure, and its absence is `null` rather than a claim.
    #[test]
    fn the_serves_note_rides_on_the_detail_and_is_null_when_absent() {
        let item = item("x", "pending", "2026-08-24T10:00:00Z");
        assert!(detail_json(&item, &[], None)["serves"].is_null());
        let note = crate::commands::outbox::ServesNote {
            goal: mecha_core::goal::GoalRef::Charter("answer-what-waits-on-me".into()),
            text: Some("Keep what waits on me short.".into()),
        };
        let serves = &detail_json(&item, &[], Some(&note))["serves"];
        assert_eq!(serves["ref"], "charter:answer-what-waits-on-me");
        assert_eq!(serves["kind"], "charter");
        assert_eq!(serves["text"], "Keep what waits on me short.");
        assert_eq!(
            serves["line"],
            "serves charter:answer-what-waits-on-me — Keep what waits on me short."
        );
        let bare = crate::commands::outbox::ServesNote {
            goal: mecha_core::goal::GoalRef::Task("t1".into()),
            text: None,
        };
        let serves = &detail_json(&item, &[], Some(&bare))["serves"];
        assert!(serves["text"].is_null());
        assert_eq!(serves["line"], "serves task:t1");
    }

    #[test]
    fn detail_drops_nothing_every_arg_key_is_visible() {
        let item = item("x", "pending", "2026-08-24T10:00:00Z");
        let detail = detail_json(&item, &[], None);
        let shown: Vec<String> = detail["headers"]
            .as_array()
            .unwrap()
            .iter()
            .chain(detail["other"].as_array().unwrap())
            .map(|pair| pair[0].as_str().unwrap().to_string())
            .collect();
        let mut covered = shown;
        if let Some(field) = DraftView::of(&item.args).body_field {
            covered.push(field);
        }
        for key in item.args.as_object().unwrap().keys() {
            assert!(
                covered.contains(key),
                "argument {key} is invisible to the reviewer"
            );
        }
        assert!(detail["taint"]["armed"].as_bool().unwrap());
        assert_eq!(detail["args"], item.args, "the exact bytes must ride along");
    }

    #[test]
    fn a_failed_send_tells_the_reviewer_why() {
        // A failed release leaves the item pending with the reason recorded,
        // and the page used to receive everything about that item except the
        // reason — so a draft that could never succeed looked identical to
        // one nobody had tried yet, and the only signal was a summary count
        // in a notice. The field is the whole fix; the test is here because
        // dropping one key from a payload is invisible in review.
        let mut item = item("x", "pending", "2026-08-24T10:00:00Z");
        assert_eq!(
            detail_json(&item, &[], None)["error"],
            serde_json::Value::Null,
            "an untried item has no failure to report"
        );
        item.error = Some("no default account is set".into());
        assert_eq!(
            detail_json(&item, &[], None)["error"],
            "no default account is set"
        );
    }

    /// The mark the review rests on: a loader whose source's content is
    /// third-party — or unset — is marked, an owner's is not; and a loader
    /// edited since the bundle was staged says so.
    #[test]
    fn a_dashboard_publish_marks_third_party_loaders_and_ones_changed_since_staging() {
        use mecha_core::hud::publish;
        let root = std::env::temp_dir().join(format!("mecha-review-hud-{}", uuid::Uuid::new_v4()));
        let hud = root.join("hud");
        let draft = root.join("draft").join("lab");
        std::fs::create_dir_all(draft.join("loaders")).unwrap();
        std::fs::create_dir_all(&hud).unwrap();
        std::fs::write(
            hud.join("sources.toml"),
            format!(
                "[source.mine]\nkind = \"sqlite\"\npath = \"{0}\"\ncontent = \"owner\"\n\
                 [source.theirs]\nkind = \"sqlite\"\npath = \"{0}\"\n",
                root.join("x.sqlite").display()
            ),
        )
        .unwrap();
        std::fs::write(
            draft.join("hud.json"),
            r#"{"version":1,"title":"Lab","datasets":["notes","posts"],
                "panels":[{"type":"table","title":"Notes","dataset":"notes","columns":["n"]},
                          {"type":"table","title":"Posts","dataset":"posts","columns":["n"]}]}"#,
        )
        .unwrap();
        for (name, source) in [("notes", "mine"), ("posts", "theirs")] {
            std::fs::write(
                draft.join("loaders").join(format!("{name}.toml")),
                format!(
                    "source = \"{source}\"\nschedule = \"0 * * * *\"\nmax_rows = 10\n\
                     query = \"SELECT n FROM t\"\n[[column]]\nname = \"n\"\ntype = \"integer\"\n"
                ),
            )
            .unwrap();
        }
        let store = mecha_core::hud::store::Store::at(&hud);
        let installed = store
            .install(&draft, Some("lab"), chrono::Utc::now())
            .unwrap()
            .unwrap();
        // The staged bundle declares `notes` as installed and `posts` from a
        // different loader: edited since staging.
        let bundle = publish::staged_root(&hud).join("lab-1");
        std::fs::create_dir_all(&bundle).unwrap();
        let mut declared = publish::declared(&installed);
        declared.datasets.get_mut("posts").unwrap().loader_digest = "sha256:other".into();
        std::fs::write(
            bundle.join(publish::DATASETS_FILE),
            serde_json::to_string(&declared).unwrap(),
        )
        .unwrap();
        let outbox = OutboxStore::open(root.join("outbox")).unwrap();
        let item = outbox
            .stage_publish_by_harness(
                "factory__bundle_publish",
                serde_json::json!({"id": "hud-lab", "bundle": bundle.display().to_string()}),
                &root,
            )
            .unwrap();

        let loaders = dashboard_loaders_in(&store, &item);
        let by = |n: &str| {
            loaders
                .as_array()
                .unwrap()
                .iter()
                .find(|l| l["name"] == n)
                .cloned()
                .unwrap()
        };
        assert_eq!(by("notes")["external"], false, "the owner's own content");
        assert_eq!(
            by("posts")["external"],
            true,
            "content unset is third-party"
        );
        assert_eq!(by("notes")["changed_since_staged"], false);
        assert_eq!(by("posts")["changed_since_staged"], true);
        assert_eq!(by("posts")["query"], "SELECT n FROM t");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod mail_rule_child_tests {
    use super::*;

    #[tokio::test]
    async fn mail_rule_stdin_is_private_data_not_shell_code_and_errors_keep_reports() {
        let mut command = tokio::process::Command::new("python3");
        command.args([
            "-c",
            "import json,sys; print(json.dumps({'text':sys.stdin.read(),'argv':sys.argv[1:]}))",
            "--",
            "literal;name",
        ]);
        let draft = "description='$(must stay literal)'\n";
        let result = json_child_within(command, 5, Some(draft)).await.unwrap();
        assert_eq!(result["text"], draft);
        assert_eq!(result["argv"][1], "literal;name");
        let mut failed = tokio::process::Command::new("sh");
        failed.args(["-c", "printf '%s\\n' '{\"accounts\":[{\"status\":\"held\"}]}'; printf '%s\\n' 'earlier' 'last diagnostic' >&2; exit 17"]);
        let error = json_child_within(failed, 5, None).await.unwrap_err();
        let error = error.downcast_ref::<JsonChildFailure>().unwrap();
        assert_eq!(error.message, "last diagnostic");
        assert_eq!(
            error.output.as_ref().unwrap()["accounts"][0]["status"],
            "held"
        );
    }

    #[tokio::test]
    async fn mail_rule_child_timeout_covers_a_blocked_stdin_write() {
        let mut command = tokio::process::Command::new("sh");
        command.args(["-c", "sleep 30"]);
        let input = "x".repeat(1024 * 1024);
        assert_eq!(
            json_child_within(command, 1, Some(&input))
                .await
                .unwrap_err()
                .to_string(),
            "timed out"
        );
    }
}
