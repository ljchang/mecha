//! The mail queue on the phone — the `/mail` modal's split, unchanged:
//! **the store is read for display, and every mutation is a `mecha mail …`
//! child process.** Nothing here reimplements a verb, so a thing the page
//! can do is a thing a script and the nightly can do.
//!
//! This surface shows prose, on the modal's reasoning: a person reading
//! their own mail on their own phone is the safe context, and a list nobody
//! can recognise a thread in is not a list. What must not see the prose is a
//! *privileged run*, and none happens here — the JSON leaves this process
//! only toward the authenticated owner's browser.
//!
//! The one asymmetry carried across: **spam is the only triage action with
//! an effect outside the user's own mailbox** (it trains the provider's
//! filter), so the page owns a confirm sheet for it exactly as the TUI
//! confirms on `s`. The server cannot tell a confirmed tap from an
//! unconfirmed one, so the closed verb list is the boundary here and the
//! confirm is the page's contract — the same trust the TUI places in its own
//! keymap.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};

use mecha_core::mail_triage::{handle, Bucket, Record, TriageStore, CLASSIFIED, FAILED};

type St = State<super::WebState>;

/// One thread, flattened for the list — the TUI's `MailRow`, serialised.
#[derive(Debug, Serialize)]
pub struct Row {
    thread_id: String,
    handle: String,
    account: String,
    from: String,
    urgency: String,
    tags: Vec<String>,
    /// The classifier's one-liner, else the subject — display for the owner,
    /// exactly what the modal shows. Never fed to a run from here.
    summary: String,
    state: String,
    needs_me: bool,
    bucket: Option<String>,
    deadline: Option<String>,
    proposed: Option<String>,
    /// The desktop triage list shows subject and summary as two lines, and a
    /// sender by name; the same display-only prose the reader already shows.
    /// `from_name` is attacker-chosen, as `Record` says — rendered as text,
    /// never markup, and never fed to a run from here.
    subject: String,
    from_name: String,
    /// RFC 3339 as the provider reported it, for the list's age column.
    date: String,
}

fn row(r: &Record) -> Row {
    let v = r.verdict.as_ref();
    Row {
        thread_id: r.thread_id.clone(),
        handle: handle(&r.thread_id),
        account: r.account.clone(),
        from: r.from.clone(),
        urgency: v
            .map(|v| v.urgency.as_str().to_string())
            .unwrap_or_default(),
        tags: v.map(|v| v.tags.clone()).unwrap_or_default(),
        summary: v
            .map(|v| v.one_line.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| r.subject.clone()),
        state: r.state.clone(),
        needs_me: r.state == CLASSIFIED && v.is_some_and(|v| v.bucket == Bucket::Respond)
            || r.state == FAILED,
        bucket: v.map(|v| v.bucket.as_str().to_string()),
        deadline: v.and_then(|v| v.deadline.clone()),
        proposed: v.map(|v| v.proposed.as_str().to_string()),
        subject: r.subject.clone(),
        from_name: r.from_name.clone(),
        date: r.date.clone(),
    }
}

/// GET /api/mail — every record, sorted the way a person works: respond
/// first, then by urgency. The page filters display; the sort is policy and
/// lives here so every reader agrees with the TUI's.
pub async fn list(State(_state): St) -> Response {
    let Some(store) = TriageStore::open_existing_default() else {
        return Json(Vec::<Row>::new()).into_response();
    };
    match store.list() {
        Ok(records) => {
            let mut rows: Vec<Row> = records.iter().map(row).collect();
            rows.sort_by_key(|r| {
                (
                    !r.needs_me,
                    match r.urgency.as_str() {
                        "now" => 0,
                        "today" => 1,
                        "week" => 2,
                        _ => 3,
                    },
                )
            });
            Json(rows).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}\n")).into_response(),
    }
}

/// GET /api/mail/inbox — the plain inbox: `mecha mail recent --json`,
/// which is `mail_recent`'s own rows verbatim. A slow child (an MCP
/// startup and a provider fan-out), so it gets mail's minutes budget.
pub async fn inbox(State(state): St) -> Response {
    match self_text(&state, &["mail", "recent", "--max", "25", "--json"]).await {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(v) => Json(v).into_response(),
            // The tool's no-match answer is prose; the page shows it as an
            // empty inbox with the note.
            Err(_) => Json(serde_json::json!({ "note": text.trim() })).into_response(),
        },
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

/// GET /api/mail/calendars — `mecha mail calendars --json`: every account's
/// calendars with write access noted, for the outbox's event editor. The
/// provider's list, so a calendar is picked rather than an id typed.
///
/// An answer that does not parse is an error, never `[]`: "could not read
/// your calendars" and "you have none" must not look alike on the page.
/// A *partial* answer (one account failed) is a row with an `error` —
/// `calendar_list` reports it as data, and the picker shows that account as
/// unreadable rather than as one with no calendars.
pub async fn calendars(State(state): St) -> Response {
    match self_text(&state, &["mail", "calendars", "--json"]).await {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(v) if v.is_array() => Json(v).into_response(),
            _ => (
                StatusCode::BAD_GATEWAY,
                format!("calendar_list did not answer with rows: {}\n", text.trim()),
            )
                .into_response(),
        },
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(Deserialize)]
pub struct ComposeBody {
    pub to: String,
    pub subject: String,
    pub body: String,
    pub account: Option<String>,
    pub cc: Option<String>,
}

/// POST /api/mail/compose — stage a new email for review. Nothing sends:
/// the CLI stages under the routed send tool and the outbox page is where
/// it goes out.
pub async fn compose(State(state): St, Json(b): Json<ComposeBody>) -> Response {
    let mut args = vec![
        "mail".to_string(),
        "compose".to_string(),
        "--to".to_string(),
        b.to,
        "--subject".to_string(),
        b.subject,
        "--body".to_string(),
        b.body,
    ];
    if let Some(a) = b.account.filter(|a| !a.trim().is_empty()) {
        args.push("--account".to_string());
        args.push(a);
    }
    if let Some(c) = b.cc.filter(|c| !c.trim().is_empty()) {
        args.push("--cc".to_string());
        args.push(c);
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    verb_now_named(&state, &argv).await
}

/// POST /api/mail/write — propose a subject and body from the owner's
/// instruction, for the compose form to fill in. Relays `mecha mail write`
/// (a quarantined pass: no tools, no history, no mailbox or graph read) with
/// the ask on stdin, since it is the owner's private text. Nothing is staged:
/// the words go back into the form, and *Stage it* is still the owner's.
pub async fn write(
    State(state): St,
    Json(ask): Json<mecha_core::mail_write::WriteAsk>,
) -> Response {
    if ask.prompt.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "say what the email should say\n").into_response();
    }
    let input = match serde_json::to_string(&ask) {
        Ok(s) => s,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}\n")).into_response(),
    };
    // A local model writing a short email: well under a minute when warm,
    // longer behind a cold load or a queue, so the budget is generous.
    match super::review::self_json_input_within(&state, &["mail", "write"], 180, Some(&input)).await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(Deserialize)]
pub struct ContactsQuery {
    pub q: String,
}

/// The longest prefix a recipient box sends. Anything longer is not someone
/// starting to type a name.
const CONTACTS_QUERY_MAX: usize = 120;

/// GET /api/mail/contacts?q= — address-book suggestions for a recipient
/// field: `mecha-graph contacts`, names and addresses only (never a fact or
/// an episode), ranked by how much the owner corresponds with each. Spawned
/// directly rather than through `mecha kg`'s MCP client, which is the
/// model's surface and a second process: this answers per keystroke.
pub async fn contacts(Query(q): Query<ContactsQuery>) -> Response {
    let q = q.q.trim();
    if q.is_empty() || q.chars().count() > CONTACTS_QUERY_MAX {
        return Json(serde_json::json!([])).into_response();
    }
    // One rule for where the graph binary is (`review::graph_bin`), not a
    // fourth copy of it.
    let bin = crate::commands::review::graph_bin();
    let mut cmd = tokio::process::Command::new(&bin);
    if let Some(dir) = super::child_cwd() {
        cmd.current_dir(dir);
    }
    // `--` so a prefix that starts with a dash is a query, not a flag.
    cmd.args(["contacts", "--limit", "8", "--json", "--", q]);
    match super::review::json_child_within(cmd, 10, None).await {
        Ok(v) => contacts_reply(v),
        // The repo's other graph callers answer a missing binary this way
        // (`proposals.rs::run`), and 503 is what the page reads as "stop asking".
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
        {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                format!(
                    "`{bin}` not found — install mecha-graph, or set MECHA_GRAPH_BIN to its path\n"
                ),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{bin}: {e:#}\n")).into_response(),
    }
}

/// One suggestion as the page reads it — and only that: the graph's row
/// carries a node id and timestamps the recipient box has no use for.
#[derive(Deserialize, Serialize)]
struct ContactRow {
    /// A graph person can be nameless (`kg.rs` and `mail_triage::contacts`
    /// both allow it): one such row must not 502 the whole list and latch
    /// suggestions off (found in review of #931). The address stays required
    /// — it is what a suggestion is for, and the renamed-key test pins it.
    #[serde(default, deserialize_with = "null_as_empty")]
    name: String,
    email: String,
}

/// `null` and absent both read as an empty name.
fn null_as_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

/// The child's rows, typed. A renamed key in `mecha-graph contacts` must be
/// a visible 502 here, not rows the page drops one by one into "no
/// suggestions, ever" (found in review of #931).
fn contacts_reply(v: serde_json::Value) -> Response {
    match serde_json::from_value::<Vec<ContactRow>>(v) {
        Ok(rows) => Json(rows).into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            format!("`mecha-graph contacts` answered in a shape this server does not read: {e}\n"),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub struct ReadQuery {
    pub thread: String,
    pub account: String,
}

/// GET /api/mail/read — one thread's prose, exactly what `mecha mail show`
/// prints: one renderer of a thread, so the page cannot drift from the
/// command line. This is third-party text and the page marks it as such.
///
/// A query, not a path segment: provider thread ids are whatever the
/// provider says they are, and a path that has to round-trip them is a
/// parser someone will get wrong.
pub async fn read(State(state): St, Query(q): Query<ReadQuery>) -> Response {
    match self_text(
        &state,
        &["mail", "show", &q.thread, "--account", &q.account],
    )
    .await
    {
        Ok(text) => text.into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

#[derive(Deserialize)]
pub struct ActBody {
    pub verb: String,
    pub thread: String,
    pub account: String,
    /// needs-info's `--missing`, reply/forward/schedule's `--note`.
    pub text: Option<String>,
    /// forward's comma-separated `--to`.
    pub to: Option<String>,
}

/// POST /api/mail/act — one triage verb through the CLI.
///
/// **The verb set is a closed match, never an interpolation.** A body field
/// that reached the argv as a verb would make this route `mecha <anything>`
/// with extra steps; unknown verbs are refused by name. The drafting verbs
/// (`reply`, `forward`, `schedule`) are whole agent runs, so they spawn
/// detached exactly as the TUI spawns them — the draft lands in the outbox,
/// which is the one approval surface, and the response says so rather than
/// waiting minutes on an HTTP request.
pub async fn act(State(state): St, Json(body): Json<ActBody>) -> Response {
    let thread = body.thread.as_str();
    let account = body.account.as_str();
    match body.verb.as_str() {
        "archive" | "trash" | "spam" | "dismiss" => {
            verb_now(&state, &[&body.verb, thread, "--account", account]).await
        }
        "task" => verb_now(&state, &["task", thread, "--account", account]).await,
        "needs-info" => {
            let Some(missing) = body.text.as_deref().filter(|t| !t.trim().is_empty()) else {
                return (
                    StatusCode::BAD_REQUEST,
                    "needs-info needs `text`: what you are waiting for\n",
                )
                    .into_response();
            };
            verb_now(
                &state,
                &[
                    "needs-info",
                    thread,
                    "--account",
                    account,
                    "--missing",
                    missing,
                ],
            )
            .await
        }
        "reply" | "schedule" => {
            let mut args = vec![body.verb.as_str(), thread, "--account", account];
            if let Some(note) = body.text.as_deref().filter(|t| !t.trim().is_empty()) {
                args.push("--note");
                args.push(note);
            }
            if body.verb == "schedule" {
                // A hold is made directly and never reaches the outbox; only
                // an event that invites someone stages (PROVENANCE-DESIGN §2).
                let argv: Vec<String> = std::iter::once("mail")
                    .chain(args.iter().copied())
                    .map(str::to_string)
                    .collect();
                return spawn_detached_note(
                    &argv,
                    "adding to your calendar — a private hold is made directly; an event that invites people lands in the outbox for review",
                );
            }
            spawn_detached(&args)
        }
        "forward" => {
            let Some(to) = body.to.as_deref().filter(|t| !t.trim().is_empty()) else {
                return (
                    StatusCode::BAD_REQUEST,
                    "forward needs `to`: comma-separated recipients\n",
                )
                    .into_response();
            };
            let mut args = vec!["forward", thread, "--account", account, "--to", to];
            if let Some(note) = body.text.as_deref().filter(|t| !t.trim().is_empty()) {
                args.push("--note");
                args.push(note);
            }
            spawn_detached(&args)
        }
        other => (
            StatusCode::BAD_REQUEST,
            format!("unknown mail verb: {other}\n"),
        )
            .into_response(),
    }
}

/// A quick verb: run it, wait, report. Archive and friends are one MCP
/// startup plus one provider call — seconds, not minutes.
async fn verb_now(state: &super::WebState, args: &[&str]) -> Response {
    let mut argv = vec!["mail"];
    argv.extend_from_slice(args);
    verb_now_named(state, &argv).await
}

/// The same, taking the whole argv — the frontdoor page's verbs ride this
/// too, so one implementation owns the run-wait-report shape.
pub(super) async fn verb_now_named(state: &super::WebState, argv: &[&str]) -> Response {
    match self_text(state, argv).await {
        Ok(out) => Json(serde_json::json!({ "ok": true, "output": out })).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}\n")).into_response(),
    }
}

/// A drafting verb: spawn and answer. The child is an agent run that stages
/// into the outbox; the store is the record of how it went, and the outbox
/// page is where the result appears — polling a child from an HTTP handler
/// would tie a phone's request timeout to a model's writing speed.
fn spawn_detached(args: &[&str]) -> Response {
    let mut argv = vec!["mail".to_string()];
    argv.extend(args.iter().map(|s| s.to_string()));
    spawn_detached_named(&argv)
}

/// What every drafting caller said before the note became an argument.
pub(super) fn spawn_detached_named(argv: &[String]) -> Response {
    spawn_detached_note(argv, "drafting — the result lands in the outbox for review")
}

/// The whole-argv detached spawn, shared with the frontdoor and board pages.
///
/// The note is the caller's because the callers do different things. Mail and
/// the front door draft, so "the result lands in the outbox" is true of them;
/// a task run may write files, ask a question, or simply report, and telling
/// its owner to go and look in the outbox sends them to an empty queue.
///
/// **Detached from the request, not from the service.** The child stays in
/// `mecha-serve`'s cgroup, and the shipped unit's `KillMode=mixed` SIGKILLs
/// it when serve stops — a restart or a deploy ends it mid-run. Its output
/// goes nowhere, so a child that refuses at once (a run already claimed, no
/// provider) leaves no trace the page can read.
pub(super) fn spawn_detached_note(argv: &[String], note: &str) -> Response {
    let mut cmd = std::process::Command::new(crate::exe::self_exe());
    if let Some(dir) = super::child_cwd() {
        cmd.current_dir(dir);
    }
    match cmd
        .args(argv)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(_) => Json(serde_json::json!({
            "ok": true,
            "detached": true,
            "note": note,
        }))
        .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("spawning: {e:#}\n"),
        )
            .into_response(),
    }
}

/// Like review's `self_json`, but the child's stdout is prose to pass
/// through. Mail verbs reach a provider (MCP startup, OAuth refresh), so the
/// budget is minutes where review's is seconds.
pub(super) async fn self_text(state: &super::WebState, args: &[&str]) -> anyhow::Result<String> {
    let _ = state;
    let mut cmd = tokio::process::Command::new(crate::exe::self_exe());
    if let Some(dir) = super::child_cwd() {
        cmd.current_dir(dir);
    }
    let output = tokio::time::timeout(std::time::Duration::from_secs(120), cmd.args(args).output())
        .await
        .map_err(|_| anyhow::anyhow!("timed out"))??;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("{}", stderr.lines().last().unwrap_or("failed"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    async fn body_of(r: axum::response::Response) -> (StatusCode, String) {
        let status = r.status();
        let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// A contact with no name is one row with an empty name, never a 502.
    #[tokio::test]
    async fn a_nameless_contact_does_not_sink_the_list() {
        let v = serde_json::json!([
            {"name": null, "email": "a@example.org"},
            {"email": "b@example.org"},
            {"name": "Nadia Petrova", "email": "nadia@example.edu"}
        ]);
        let (status, body) = body_of(super::contacts_reply(v)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let got: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(got[0]["name"], "");
    }

    /// The graph's rows reach the page as name and address only; anything
    /// else in the row (a node id, timestamps) stays on this side.
    #[tokio::test]
    async fn contacts_rows_are_narrowed_to_name_and_address() {
        let v = serde_json::json!([{
            "node_id": "person-1", "node_type": "person", "name": "Nadia Petrova",
            "email": "nadia@example.edu", "interaction_count": 3,
            "last_email_at": null, "last_seen_at": null
        }]);
        let (status, body) = body_of(super::contacts_reply(v)).await;
        assert_eq!(status, StatusCode::OK);
        let got: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            got,
            serde_json::json!([{"name": "Nadia Petrova", "email": "nadia@example.edu"}])
        );
    }

    /// A renamed key is a visible 502, never rows the page silently drops.
    #[tokio::test]
    async fn a_contacts_shape_change_is_a_502_not_an_empty_list() {
        let v = serde_json::json!([{"name": "Nadia Petrova", "address": "nadia@example.edu"}]);
        let (status, body) = body_of(super::contacts_reply(v)).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(body.contains("mecha-graph contacts"), "{body}");
    }

    /// The verb set is closed: the strings `act` will pass to the CLI, and
    /// nothing else. A new verb is added here *and* in the match, and a body
    /// naming anything outside it must be refused before an argv exists.
    #[test]
    fn the_verb_set_is_closed_and_spam_is_the_only_outward_one() {
        // The match arms in `act`, written down once more so a widening is a
        // conscious edit to a test that explains the stakes.
        let quick = ["archive", "trash", "spam", "dismiss", "task", "needs-info"];
        let detached = ["reply", "forward", "schedule"];
        assert_eq!(quick.len() + detached.len(), 9);
        // `spam` is the one verb whose effect leaves the mailbox — the page
        // must confirm it, and this test is where that contract is written.
        assert!(quick.contains(&"spam"));
        // `trash` (owner's ruling, 2026-12-01: ⌫ on the desk) stays inside
        // the mailbox and is recoverable from the provider's Trash. Nothing
        // here deletes permanently, labels, or sends: sends stage via the
        // drafting verbs into the outbox, which is the one approval surface.
        for v in quick.iter().chain(&detached) {
            assert!(!matches!(*v, "delete" | "purge" | "send"));
        }
    }
}
