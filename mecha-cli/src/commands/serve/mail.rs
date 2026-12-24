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
    #[serde(skip_serializing_if = "Option::is_none")]
    work: Option<serde_json::Value>,
    reply_owed: Option<serde_json::Value>,
    reply_line: Option<&'static str>,
    /// A detached run can stage another reply on an already drafted
    /// thread. Its session changes even when the state stays the same.
    draft_session: Option<String>,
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
        work: None,
        reply_owed: match r.reply() {
            Ok(link) => link.map(|link| serde_json::json!(link)),
            Err(_) => {
                Some(serde_json::json!({"unreadable":true,"task":r.reply_task_id().unwrap_or("*")}))
            }
        },
        reply_line: r
            .can_reply_after()
            .then(|| mecha_core::mail_triage::reply::suggestion(r)),
        draft_session: r
            .rest
            .get(mecha_core::mail_triage::DRAFT_SESSION)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        needs_me: r.dropped_reply()
            || r.state == CLASSIFIED && v.is_some_and(|v| v.bucket == Bucket::Respond)
            || r.state == FAILED
            || (r.state == mecha_core::mail_triage::reply::OWED && r.needs_me()),
        bucket: if r.dropped_reply() {
            Some("respond".into())
        } else {
            v.map(|v| v.bucket.as_str().to_string())
        },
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
pub async fn list(State(_): St) -> Response {
    let Some(store) = TriageStore::open_existing_default() else {
        return Json(Vec::<Row>::new()).into_response();
    };
    match store.list() {
        Ok(mut records) => {
            if records.iter().any(Record::needs_reply_check) {
                if let Err(e) = self_text_within(
                    &["mail", "sync-replies"],
                    std::time::Duration::from_secs(30),
                    true,
                )
                .await
                {
                    tracing::warn!("Could not refresh replies: {e:#}");
                }
                if let Ok(fresh) = store.list() {
                    records = fresh;
                }
            }
            let mut rows: Vec<Row> = records.iter().map(row).collect();
            if let (Ok(home), Ok(dir)) = (
                mecha_core::work::mecha_home(),
                mecha_core::session::Session::default_dir(),
            ) {
                let items = mecha_core::work_brief::Store::in_home(&home);
                for row in &mut rows {
                    let key = mecha_core::work_brief::Thread {
                        account: row.account.clone(),
                        thread_id: row.thread_id.clone(),
                    };
                    match items.get(&key) {
                        Ok(Some(item)) if !item.runs.is_empty() => {
                            match super::work_row::progress(&item, &dir) {
                                Ok(p) => row.work = Some(p),
                                Err(e) => tracing::warn!("Cannot read work status: {e:#}"),
                            }
                        }
                        Err(e) => tracing::warn!("Cannot read work item: {e:#}"),
                        _ => {}
                    }
                }
            }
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
    /// Files the owner picked in the form.
    #[serde(default)]
    pub files: Vec<ComposeFile>,
}

#[derive(Deserialize)]
pub struct ComposeFile {
    pub name: String,
    /// The file's bytes, base64.
    pub data: String,
}

/// The largest compose request: 25 MB of files as base64, and the words.
pub const MAX_COMPOSE_BODY: usize = 36 * 1024 * 1024;

/// The picked files written under a fresh private directory, for
/// `mail compose --attach` to pin. The caller removes the directory when the
/// CLI has returned (the outbox keeps its own copy); on any refusal here it
/// is removed before returning, so no path leaves a file behind.
pub(super) fn compose_uploads(files: &[ComposeFile]) -> Result<(Uploads, Vec<String>), String> {
    // The guard exists before anything is written, so a refusal here, a
    // handler dropped by a disconnect, and the ordinary return all remove
    // the directory the same way.
    let dir = Uploads(std::env::temp_dir().join(format!("mecha-compose-{}", uuid::Uuid::new_v4())));
    let paths = write_uploads(&dir.0, files)?;
    Ok((dir, paths))
}

/// The upload directory, removed when this is dropped.
pub(super) struct Uploads(std::path::PathBuf);

impl Drop for Uploads {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_uploads(dir: &std::path::Path, files: &[ComposeFile]) -> Result<Vec<String>, String> {
    use base64::Engine as _;
    std::fs::create_dir_all(dir).map_err(|e| format!("{e}"))?;
    // Private before anything is written into it, or not used at all.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("could not make the upload directory private: {e}"))?;
    }
    let mut paths = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&f.data)
            .map_err(|_| format!("`{}` did not arrive whole", f.name))?;
        // Each in its own numbered folder, so two files keep their names
        // and the CLI's own same-name refusal is the one that speaks.
        let name = mecha_core::workspace_files::tame_filename(&f.name, "attachment");
        let at = dir.join(i.to_string());
        std::fs::create_dir_all(&at).map_err(|e| format!("{e}"))?;
        let path = at.join(name);
        std::fs::write(&path, bytes).map_err(|e| format!("{e}"))?;
        paths.push(path.display().to_string());
    }
    Ok(paths)
}

/// POST /api/mail/compose — stage a new email for review. Nothing sends:
/// the CLI stages under the routed send tool and Drafts is where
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
    let uploads = if b.files.is_empty() {
        None
    } else {
        match compose_uploads(&b.files) {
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
    let response = verb_now_named(&state, &argv).await;
    drop(uploads);
    response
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

/// Why the mail program gave the reader nothing. Each is one short line the
/// page shows as it stands, so it says what is wrong and, where a command
/// fixes it, the command.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum MailProgramError {
    /// Not there, or older than the command asked of it: nothing the
    /// mailbox said, and asking again changes nothing until it is installed.
    Install(String),
    /// The program ran and failed, or did not answer.
    Failed(String),
}

impl MailProgramError {
    pub(super) fn into_response(self) -> Response {
        match self {
            Self::Install(why) => (StatusCode::SERVICE_UNAVAILABLE, format!("{why}\n")),
            Self::Failed(why) => (StatusCode::BAD_GATEWAY, format!("{why}\n")),
        }
        .into_response()
    }
}

const INSTALL_MAIL: &str = "cargo install --path mecha-mail";

/// Where `mecha-mail` is: beside this program, by the rule `mecha mail
/// rule` spawns it under (`mail_rules::child_path`), and never by
/// its bare name. A service manager starts `mecha serve` by its full path
/// and with its own `PATH`, so a bare name can be missing there while
/// every other mail route works; that cost a day once, one program over
/// (the graph's, 2026-09-05).
///
/// `executable` is `std::env::current_exe()`, not `exe::self_exe()`: on
/// Linux that one is `/proc/self/exe`, whose directory is `/proc/self`.
pub(super) fn mail_program_path(
    executable: &std::path::Path,
) -> Result<std::path::PathBuf, MailProgramError> {
    use mecha_core::mail_rules;
    match mail_rules::child_path(executable) {
        Ok(path) if mail_rules::is_executable_file(&path) => Ok(path),
        _ => Err(MailProgramError::Install(format!(
            "The mail program `mecha-mail` is not installed beside `mecha`; install it with `{INSTALL_MAIL}`."
        ))),
    }
}

/// What a failed `mecha-mail <verb>` says to the page. An installed program
/// from before the verb existed fails in clap, whose last line is a pointer
/// to `--help`; that is named for what it is. Anything else is the
/// program's own last line, which is its error.
fn mail_program_failure(verb: &str, stderr: &str) -> MailProgramError {
    if stderr.contains("unrecognized subcommand") {
        return MailProgramError::Install(format!(
            "The installed `mecha-mail` is older than this server and has no `{verb}` command; update it with `{INSTALL_MAIL}`."
        ));
    }
    let last = stderr.lines().rev().find(|l| !l.trim().is_empty());
    MailProgramError::Failed(
        last.unwrap_or("`mecha-mail` failed and said nothing")
            .trim()
            .to_string(),
    )
}

/// `mecha-mail <args>`, its standard output as bytes. Its callers are the
/// owner looking at their own mailbox (the reader's two routes below, and
/// `review::recipients` for who a staged reply reaches), so they ask the
/// mail program itself and no agent, tool or model is in the path.
pub(super) async fn mail_program(args: &[&str]) -> Result<Vec<u8>, MailProgramError> {
    let executable = std::env::current_exe().map_err(|e| {
        MailProgramError::Failed(format!("this server could not find its own program: {e}"))
    })?;
    mail_program_at(&mail_program_path(&executable)?, args).await
}

pub(super) async fn mail_program_at(
    program: &std::path::Path,
    args: &[&str],
) -> Result<Vec<u8>, MailProgramError> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        // A request that gave up must not leave its child reading a mailbox.
        .kill_on_drop(true);
    if let Some(dir) = super::child_cwd() {
        cmd.current_dir(dir);
    }
    let output = tokio::time::timeout(std::time::Duration::from_secs(90), cmd.output())
        .await
        .map_err(|_| MailProgramError::Failed("the mailbox did not answer in time".into()))?
        .map_err(|e| match e.kind() {
            // Gone between the check and the spawn.
            std::io::ErrorKind::NotFound => MailProgramError::Install(format!(
                "The mail program `mecha-mail` is not installed beside `mecha`; install it with `{INSTALL_MAIL}`."
            )),
            _ => MailProgramError::Failed(format!("`mecha-mail` could not be started: {e}")),
        })?;
    if !output.status.success() {
        return Err(mail_program_failure(
            args.first().copied().unwrap_or_default(),
            &String::from_utf8_lossy(&output.stderr),
        ));
    }
    Ok(output.stdout)
}

/// GET /api/mail/files — what a thread's messages carry (`mecha-mail
/// files`): per message, oldest first, its attachments and the pictures its
/// body shows from inside it.
pub async fn files(Query(q): Query<ReadQuery>) -> Response {
    // The id goes after `--`: it is the provider's text, and one that
    // starts with a dash must not be read as a flag.
    let listed = mail_program(&["files", "--account", &q.account, "--", &q.thread]).await;
    match listed.map(|out| serde_json::from_slice::<serde_json::Value>(&out)) {
        Ok(Ok(listing)) => Json(listing).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_GATEWAY,
            format!("unreadable listing: {e}\n"),
        )
            .into_response(),
        Err(e) => e.into_response(),
    }
}

#[derive(Deserialize)]
pub struct FileQuery {
    pub thread: String,
    pub account: String,
    /// An attachment, by its number in the thread.
    pub number: Option<usize>,
    /// A picture inside a message: the message and the picture, by place.
    pub message: Option<usize>,
    pub picture: Option<usize>,
}

/// The type a mail file is served with: its own for a picture of a kind a
/// page may show, by what the mailbox calls it, and `None` (inert bytes to
/// download) for anything else. Not SVG, which is markup.
fn shown_picture_type(mime_type: &str) -> Option<&'static str> {
    match mime_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        _ => None,
    }
}

/// `mecha-mail file`'s output, split: the line of JSON, then the bytes.
fn split_file(out: &[u8]) -> Option<(String, String, &[u8])> {
    let end = out.iter().position(|b| *b == b'\n')?;
    let head: serde_json::Value = serde_json::from_slice(&out[..end]).ok()?;
    Some((
        head["name"].as_str()?.to_string(),
        head["mime_type"].as_str()?.to_string(),
        &out[end + 1..],
    ))
}

/// GET /api/mail/file — one attachment (`number`) or one picture inside a
/// message (`message` and `picture`), read from the mailbox now. A picture
/// is served as one so the reader can show it; everything else is inert
/// bytes under a tamed name, which the page's viewer reads or the owner
/// downloads (`serve::files` has the rule and its reason).
pub async fn file(Query(q): Query<FileQuery>) -> Response {
    use axum::http::header;
    let (a, b);
    let mut args = vec!["file", "--account", q.account.as_str()];
    match (q.number, q.message, q.picture) {
        (Some(number), None, None) => {
            a = number.to_string();
            args.extend(["--number", a.as_str()]);
        }
        (None, Some(message), Some(picture)) => {
            a = message.to_string();
            b = picture.to_string();
            args.extend(["--message", a.as_str(), "--picture", b.as_str()]);
        }
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                "pass `number`, or `message` and `picture`\n",
            )
                .into_response()
        }
    }
    args.extend(["--", q.thread.as_str()]);
    let out = match mail_program(&args).await {
        Ok(out) => out,
        Err(e) => return e.into_response(),
    };
    let Some((name, mime_type, bytes)) = split_file(&out) else {
        return (StatusCode::BAD_GATEWAY, "unreadable file\n").into_response();
    };
    let nosniff = (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string());
    // The owner's own mail, and a spawn and a mailbox read to get: kept by
    // the browser for a while, and by nothing between.
    let kept = (header::CACHE_CONTROL, "private, max-age=600".to_string());
    match shown_picture_type(&mime_type) {
        Some(mime) => (
            [(header::CONTENT_TYPE, mime.to_string()), nosniff, kept],
            bytes.to_vec(),
        )
            .into_response(),
        None => (
            [
                (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!(
                        "attachment; filename=\"{}\"",
                        mecha_core::workspace_files::tame_filename(&name, "file")
                    ),
                ),
                nosniff,
                kept,
            ],
            bytes.to_vec(),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub struct ActBody {
    pub verb: String,
    pub thread: String,
    pub account: String,
    /// needs-info's `--missing`, reply/forward/schedule's `--note`.
    pub text: Option<String>,
    pub who: Option<String>,
    pub due: Option<String>,
    pub task: Option<String>,
    pub latest: Option<chrono::DateTime<chrono::Utc>>,
    /// forward's comma-separated `--to`.
    pub to: Option<String>,
}

/// POST /api/mail/act — one triage verb through the CLI.
///
/// **The verb set is a closed match, never an interpolation.** A body field
/// that reached the argv as a verb would make this route `mecha <anything>`
/// with extra steps; unknown verbs are refused by name. The drafting verbs
/// (`reply`, `forward`, `schedule`) are whole agent runs, so they spawn
/// detached exactly as the TUI spawns them. The draft lands in the outbox,
/// the one approval path, and the response reports the start rather than
/// waiting minutes on an HTTP request.
pub async fn act(State(state): St, Json(body): Json<ActBody>) -> Response {
    let thread = body.thread.as_str();
    let account = body.account.as_str();
    match body.verb.as_str() {
        "archive" | "trash" | "spam" | "dismiss" => {
            let response = verb_now(&state, &[&body.verb, thread, "--account", account]).await;
            if response.status().is_success() {
                super::work_row::flush(&state, account, thread).await;
            }
            response
        }
        "reply-after" => {
            let mut args = vec![
                "mail",
                "reply-after",
                "--first-stdin",
                "--account",
                account,
                "--who",
                body.who.as_deref().unwrap_or("me"),
            ];
            if let Some(date) = body.due.as_deref() {
                args.extend(["--due", date]);
            }
            args.extend(["--", thread]);
            match super::review::self_json_input_within(
                &state,
                &args,
                120,
                Some(body.text.as_deref().unwrap_or("")),
            )
            .await
            {
                Ok(v) => Json(v).into_response(),
                Err(e) => (StatusCode::CONFLICT, format!("{e:#}")).into_response(),
            }
        }
        "reply-seen" => {
            let (Some(id), Some(latest)) = (body.task.as_deref(), body.latest) else {
                return (StatusCode::BAD_REQUEST, "Missing task or arrival").into_response();
            };
            verb_now(
                &state,
                &[
                    "reply-seen",
                    "--latest",
                    &latest.to_rfc3339(),
                    "--account",
                    account,
                    "--task",
                    id,
                    "--",
                    thread,
                ],
            )
            .await
        }
        "work-done" | "replied-elsewhere" | "drop-reply" => {
            let Some(id) = body.task.as_deref().filter(|id| !id.is_empty()) else {
                return (StatusCode::BAD_REQUEST, "A linked task is required").into_response();
            };
            verb_now(
                &state,
                &[&body.verb, "--account", account, "--task", id, "--", thread],
            )
            .await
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
            let response = verb_now(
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
            .await;
            if response.status().is_success() {
                super::work_row::flush(&state, account, thread).await;
            }
            response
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
                    "adding to your calendar — a private hold is made directly. Invitations wait in Drafts for review",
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

const DRAFT_NOTE: &str = "drafting — review the draft on its thread or in Drafts";

/// The child stages a draft for review on its thread or in Drafts.
/// A forward that falls back to `mail_send` has no thread and appears only
/// in Drafts. The store records how the run went. Polling the child here
/// would tie a phone's request timeout to a model's writing speed.
fn spawn_detached(args: &[&str]) -> Response {
    let mut argv = vec!["mail".to_string()];
    argv.extend(args.iter().map(|s| s.to_string()));
    spawn_detached_note(&argv, DRAFT_NOTE)
}

/// What every drafting caller said before the note became an argument.
pub(super) fn spawn_detached_named(argv: &[String]) -> Response {
    spawn_detached_note(argv, "drafting — the result lands in Drafts for review")
}

/// The whole-argv detached spawn, shared with the frontdoor and board pages.
///
/// The note is the caller's because the callers do different things. Mail and
/// the front door draft, so "the result lands in Drafts" is true of them;
/// a task run may write files, ask a question, or simply report, and telling
/// its owner to go and look in Drafts sends them to an empty queue.
///
/// **Detached from the request, and from the service too.** Left in
/// `mecha-serve`'s cgroup the child would be killed when serve stops (the
/// shipped unit's `KillMode=mixed`), so it is launched in a scope of its
/// own where there is a service to outlive ([`super::detach`]). Its output
/// goes nowhere, so a child that refuses at once (a run already claimed, no
/// provider) leaves no trace the page can read.
pub(super) fn spawn_detached_note(argv: &[String], note: &str) -> Response {
    match spawn_detached_child(argv) {
        Ok(()) => Json(serde_json::json!({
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

pub(super) fn spawn_detached_child(argv: &[String]) -> std::io::Result<()> {
    let (program, argv) = super::detach::launcher().command(&crate::exe::self_exe(), argv);
    let mut cmd = tokio::process::Command::new(program);
    if let Some(dir) = super::child_cwd() {
        cmd.current_dir(dir);
    }
    let mut child = cmd
        .args(argv)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    // A long-lived daemon must reap the children it starts every minute.
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok(())
}

/// How long a detached run is given to say it started, or why it did not.
/// Sized for what stands between the spawn and the run marker: provider
/// preflight, every MCP server's startup, one board read.
pub(super) const START_WINDOW: std::time::Duration = std::time::Duration::from_secs(20);

/// What became of a detached child inside its start window.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Start {
    /// The run announced itself (or ran to a clean end already).
    Started,
    /// The child exited unsuccessfully; its last line is why.
    Refused(String),
    /// Neither fact inside the window: still loading, as far as anyone knows.
    StillStarting,
}

/// Spawn a detached child and wait for one of two facts: `announced(pid)`
/// turns true, or the child exits.
///
/// **So a tap is answered with what happened.** [`spawn_detached_note`]
/// answers "ok" for a child whose output goes nowhere, and a run that refuses
/// at once — the model busy, no outbox route, a closed task — then reads on
/// the page as a run that started. Here the child's stderr goes to a file
/// this process reads back, and the answer waits for the run's own marker.
///
/// **A file, never a pipe.** The child outlives this request, and a pipe
/// whose reader has gone turns its next `eprintln!` into a panic mid-run. The
/// file is private (0600), unlinked as soon as both ends hold it, and so
/// leaves nothing behind whatever happens to either process.
pub(super) async fn spawn_watched(
    mut cmd: tokio::process::Command,
    window: std::time::Duration,
    announced: impl Fn(u32) -> bool,
) -> std::io::Result<Start> {
    let (err_write, mut err_read) = private_scratch()?;
    // A second hold on the write end, to empty the file once the start is
    // decided and nobody reads it any more ([`tend`]).
    let sweep = err_write.try_clone()?;
    let mut child = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::from(err_write))
        .spawn()?;
    let pid = child.id();
    let deadline = tokio::time::Instant::now() + window;
    loop {
        // The announcement is asked first: where it can still vouch for a
        // child that has since exited, started is the stronger claim. (A
        // task run's marker vouches only for a live process, so a run that
        // starts and dies between two looks still reads as refused, with
        // its reason — which is why the page says "not running", never
        // "did not start".)
        let gone = child.try_wait()?;
        if pid.is_some_and(&announced) {
            tend(child, sweep, STDERR_SWEEP);
            return Ok(Start::Started);
        }
        if let Some(status) = gone {
            if status.success() {
                return Ok(Start::Started);
            }
            return Ok(Start::Refused(last_words(&tail(&mut err_read), status)));
        }
        if tokio::time::Instant::now() >= deadline {
            tend(child, sweep, STDERR_SWEEP);
            return Ok(Start::StillStarting);
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

/// The end of what a child wrote, and no more than [`TAIL`] of it: the
/// reason is its last line, and a child that traced loudly before refusing
/// is not read into memory whole.
fn tail(file: &mut std::fs::File) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(len.saturating_sub(TAIL)));
    let mut said = Vec::new();
    let _ = file.take(TAIL).read_to_end(&mut said);
    String::from_utf8_lossy(&said).into_owned()
}

/// How much of a refusing child's stderr is read for its reason.
const TAIL: u64 = 64 * 1024;

/// How often a running child's stderr file is emptied.
const STDERR_SWEEP: std::time::Duration = std::time::Duration::from_secs(30);

/// Wait on a child left running, emptying its stderr file as it goes.
///
/// The file is for the start window. Past it nothing reads it, and the run
/// goes on writing for as long as it lasts — unbounded under
/// `MECHA_LOG=debug`, where the `/dev/null` this replaced kept nothing
/// (review of #940). Emptied on a timer rather than closed, because the
/// write end is the child's: it appends, so after a truncation its next
/// line starts the file again. Reaps the child as well. The task ends with
/// this process and takes nothing with it — a dropped child is not killed.
/// A run that outlives this process ([`super::detach`]) is then swept by
/// nobody: its file grows for the rest of that one run and goes with it,
/// being unlinked already.
fn tend(mut child: tokio::process::Child, scratch: std::fs::File, every: std::time::Duration) {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = child.wait() => break,
                _ = tokio::time::sleep(every) => {
                    let _ = scratch.set_len(0);
                }
            }
        }
    });
}

/// A scratch file as two handles — one to hand a child, one to read back —
/// already unlinked. Two opens, not a `try_clone`: a cloned handle shares
/// its offset, and reading it would move where the child writes next.
fn private_scratch() -> std::io::Result<(std::fs::File, std::fs::File)> {
    // A name nobody can have made first: `create_new` refuses one that
    // exists, and a guessable name would let another local user turn every
    // start into an error.
    let path = std::env::temp_dir().join(format!("mecha-start-{}.err", uuid::Uuid::new_v4()));
    let mut open = std::fs::OpenOptions::new();
    open.append(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let write = open.open(&path)?;
    let read = std::fs::File::open(&path);
    let _ = std::fs::remove_file(&path);
    Ok((write, read?))
}

/// The reason a child gave for exiting: the last line it wrote, without the
/// binary's own `mecha: ` prefix, bounded. A child that said nothing is
/// reported by how it ended, never as an empty reason.
fn last_words(stderr: &str, status: std::process::ExitStatus) -> String {
    const MOST: usize = 600;
    let line = stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.strip_prefix("mecha: ").unwrap_or(l));
    match line {
        Some(l) if l.chars().count() > MOST => {
            format!("{}…", l.chars().take(MOST).collect::<String>())
        }
        Some(l) => l.to_string(),
        None => format!("it ended without saying why ({status})"),
    }
}

/// [`spawn_watched`] over this binary: what became of a detached `mecha`
/// child inside its start window.
pub(super) async fn spawn_announced(
    argv: &[String],
    announced: impl Fn(u32) -> bool,
) -> std::io::Result<Start> {
    // The same stand-in `self_json` takes, so a test drives an endpoint's
    // board read and its run through one fake binary.
    #[cfg(test)]
    let executable = super::review::JSON_CHILD_EXE
        .try_with(Clone::clone)
        .unwrap_or_else(|_| crate::exe::self_exe());
    #[cfg(not(test))]
    let executable = crate::exe::self_exe();
    // In a scope of its own where there is a service to outlive: the pid
    // spawned here is still the run's, because `systemd-run` execs in place.
    let (program, argv) = super::detach::launcher().command(&executable, argv);
    let mut cmd = tokio::process::Command::new(program);
    if let Some(dir) = super::child_cwd() {
        cmd.current_dir(dir);
    }
    cmd.args(argv);
    spawn_watched(cmd, START_WINDOW, announced).await
}

/// A start as a response: `started` says which of the two acknowledgements
/// it is, and a refusal is a 409 carrying the child's own reason.
pub(super) fn start_response(start: std::io::Result<Start>, note: &str) -> Response {
    match start {
        Ok(Start::Started) => Json(serde_json::json!({
            "ok": true,
            "detached": true,
            "started": true,
            "note": note,
        }))
        .into_response(),
        Ok(Start::StillStarting) => Json(serde_json::json!({
            "ok": true,
            "detached": true,
            "started": false,
            "note": STILL_STARTING,
        }))
        .into_response(),
        Ok(Start::Refused(why)) => (StatusCode::CONFLICT, format!("{why}\n")).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("spawning: {e:#}\n"),
        )
            .into_response(),
    }
}

/// What the page is told when the window closes on a child that has neither
/// announced a run nor exited: where the truth will show, and what its
/// absence there means.
const STILL_STARTING: &str = "still starting — it is taking longer than usual. Autopilot shows it \
     under Running once it is going; if it never appears there, it did not start";

/// Like review's `self_json`, but the child's stdout is prose to pass
/// through. Mail verbs reach a provider (MCP startup, OAuth refresh), so the
/// budget is minutes where review's is seconds.
pub(super) async fn self_text(state: &super::WebState, args: &[&str]) -> anyhow::Result<String> {
    let _ = state;
    self_text_within(args, std::time::Duration::from_secs(120), false).await
}

/// `leave_none`: a read's own upkeep, whose child must not outlive the
/// request still holding the mail store's lock. Never for the owner's act: a
/// closed tab must not stop one half way.
async fn self_text_within(
    args: &[&str],
    budget: std::time::Duration,
    leave_none: bool,
) -> anyhow::Result<String> {
    let mut cmd = tokio::process::Command::new(crate::exe::self_exe());
    if let Some(dir) = super::child_cwd() {
        cmd.current_dir(dir);
    }
    cmd.kill_on_drop(leave_none);
    let output = tokio::time::timeout(budget, cmd.args(args).output())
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

    /// The mail program is found beside this one and nowhere else: a bare
    /// name resolves on the service manager's `PATH`, where it can be
    /// missing while the rest of the Mail tab works.
    #[test]
    fn the_mail_program_is_the_one_beside_this_one_or_a_sentence_saying_so() {
        use super::{mail_program_path, MailProgramError};
        use std::os::unix::fs::PermissionsExt;
        let home = crate::testenv::HomeGuard::new("serve-mail-beside");
        let dir = home.dir.join("bin");
        std::fs::create_dir_all(&dir).unwrap();
        let me = dir.join("mecha");
        std::fs::write(&me, "").unwrap();
        let said = |r: Result<std::path::PathBuf, MailProgramError>| match r {
            Err(MailProgramError::Install(why)) => why,
            other => panic!("{other:?}"),
        };
        // Missing: what is wrong, and the one command that fixes it.
        let why = said(mail_program_path(&me));
        assert!(why.contains("not installed beside `mecha`"), "{why}");
        assert!(why.contains("`cargo install --path mecha-mail`"), "{why}");
        assert!(why.len() < 200 && !why.contains('\n'), "{why}");
        // There but not a program.
        let mail = dir.join("mecha-mail");
        std::fs::write(&mail, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&mail, std::fs::Permissions::from_mode(0o644)).unwrap();
        said(mail_program_path(&me));
        std::fs::set_permissions(&mail, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            mail_program_path(&me).unwrap(),
            dir.canonicalize().unwrap().join("mecha-mail")
        );
        // `/proc/self/exe` is not an input: its directory holds no programs.
        said(mail_program_path(std::path::Path::new("/proc/self/exe")));
    }

    /// An installed `mecha-mail` from before `files` existed fails in clap.
    /// The page is told that, and the command, not clap's pointer to
    /// `--help`; a failure the mailbox caused keeps its own last line.
    #[test]
    fn an_older_mail_program_is_named_and_a_real_failure_keeps_its_line() {
        use super::{mail_program_failure, MailProgramError};
        let clap = "error: unrecognized subcommand 'files'\n\nUsage: mecha-mail [COMMAND]\n\nFor more information, try '--help'.\n";
        let MailProgramError::Install(why) = mail_program_failure("files", clap) else {
            panic!("an old program is an install to make");
        };
        assert!(why.contains("older than this server"), "{why}");
        assert!(why.contains("no `files` command"), "{why}");
        assert!(why.contains("`cargo install --path mecha-mail`"), "{why}");
        assert!(why.len() < 200 && !why.contains('\n'), "{why}");
        assert_eq!(
            mail_program_failure(
                "file",
                "warning: x\nError: the thread has no attachment 9\n\n"
            ),
            MailProgramError::Failed("Error: the thread has no attachment 9".into())
        );
        assert_eq!(
            mail_program_failure("file", ""),
            MailProgramError::Failed("`mecha-mail` failed and said nothing".into())
        );
    }

    /// The same two through a real spawn: a stand-in program that answers
    /// as clap does, and one that is not there.
    #[tokio::test]
    async fn a_spawned_mail_program_that_is_old_or_gone_answers_503_with_the_fix() {
        use super::{mail_program_at, MailProgramError};
        use std::os::unix::fs::PermissionsExt;
        // A home of its own: the child's working directory is made under it.
        let home = crate::testenv::HomeGuard::new("serve-mail-spawn");
        let dir = home.dir.join("bin");
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("mecha-mail");
        std::fs::write(
            &old,
            "#!/bin/sh\necho \"error: unrecognized subcommand '$1'\" >&2\necho >&2\necho \"For more information, try '--help'.\" >&2\nexit 2\n",
        )
        .unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
        let failed = mail_program_at(&old, &["files", "--", "t"])
            .await
            .unwrap_err();
        assert!(
            matches!(&failed, MailProgramError::Install(why) if why.contains("no `files` command")),
            "{failed:?}"
        );
        assert_eq!(
            failed.into_response().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );

        let gone = mail_program_at(&dir.join("absent"), &["files"])
            .await
            .unwrap_err();
        assert!(
            matches!(&gone, MailProgramError::Install(why) if why.contains("not installed")),
            "{gone:?}"
        );

        let works = dir.join("works");
        std::fs::write(&works, "#!/bin/sh\nprintf '{\"ok\":true}'\n").unwrap();
        std::fs::set_permissions(&works, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            mail_program_at(&works, &["files"]).await.unwrap(),
            b"{\"ok\":true}"
        );
    }

    #[test]
    fn a_mail_file_is_a_picture_by_its_kind_and_inert_otherwise() {
        for (said, served) in [
            ("image/png", Some("image/png")),
            ("IMAGE/JPG; name=x", Some("image/jpeg")),
            ("image/gif", Some("image/gif")),
            ("image/webp", Some("image/webp")),
            ("image/svg+xml", None),
            ("text/html", None),
            ("application/pdf", None),
            ("", None),
        ] {
            assert_eq!(super::shown_picture_type(said), served, "{said}");
        }
    }

    #[test]
    fn the_mail_programs_file_is_a_line_then_the_bytes() {
        let out = b"{\"name\":\"a.png\",\"mime_type\":\"image/png\",\"size\":3}\n\x89\n\x00";
        let (name, mime, bytes) = super::split_file(out).unwrap();
        assert_eq!((name.as_str(), mime.as_str()), ("a.png", "image/png"));
        assert_eq!(bytes, b"\x89\n\x00", "a newline in the bytes is the file's");
        assert!(super::split_file(b"no line").is_none());
        assert!(super::split_file(b"not json\nbytes").is_none());
        assert!(super::split_file(b"{\"name\":\"a\"}\nbytes").is_none());
    }

    /// An upload directory goes when its guard does, on a refusal and on
    /// success alike: the earlier files of a request whose last one is
    /// malformed are the owner's documents (review of #993).
    #[test]
    fn an_upload_directory_is_removed_with_its_guard() {
        let file = |name: &str, data: &str| super::ComposeFile {
            name: name.into(),
            data: data.into(),
        };
        // The refusal path: what was written before the bad file is gone.
        let guard = super::Uploads(
            std::env::temp_dir().join(format!("mecha-compose-{}", uuid::Uuid::new_v4())),
        );
        let dir = guard.0.clone();
        let bad = [file("budget.csv", "YSxi"), file("torn.pdf", "not base64!")];
        let why = super::write_uploads(&dir, &bad).unwrap_err();
        assert!(why.contains("torn.pdf"), "{why}");
        assert!(dir.join("0/budget.csv").is_file());
        drop(guard);
        assert!(
            !dir.exists(),
            "a refused upload left the owner's file behind"
        );
        assert!(super::compose_uploads(&bad).is_err());

        // A good one: names tamed, each in its own numbered folder.
        let good = [file("../../budget.csv", "YSxi"), file("budget.csv", "YQ==")];
        let (guard, paths) = super::compose_uploads(&good).unwrap();
        assert!(paths[0].ends_with("/0/budget.csv") && paths[1].ends_with("/1/budget.csv"));
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"a,b");
        let dir = guard.0.clone();
        drop(guard);
        assert!(!dir.exists());
    }

    fn sh(script: &str) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new("/bin/sh");
        cmd.arg("-c").arg(script);
        cmd
    }

    const SOON: std::time::Duration = std::time::Duration::from_millis(600);
    const LONG: std::time::Duration = std::time::Duration::from_secs(30);

    /// A child that refuses is answered with its own last line — the reason
    /// a detached spawn used to send to `/dev/null`.
    #[tokio::test]
    async fn a_child_that_refuses_is_answered_with_its_reason() {
        let start = super::spawn_watched(
            sh("echo 'working it out' >&2; echo 'mecha: the model is busy with 2 background run(s)' >&2; exit 1"),
            LONG,
            |_| false,
        )
        .await
        .unwrap();
        assert_eq!(
            start,
            super::Start::Refused("the model is busy with 2 background run(s)".into())
        );
    }

    /// Silence is not an empty reason: how it ended is said instead.
    #[tokio::test]
    async fn a_child_that_dies_silently_is_not_an_empty_reason() {
        let start = super::spawn_watched(sh("exit 3"), LONG, |_| false)
            .await
            .unwrap();
        let super::Start::Refused(why) = start else {
            panic!("a failed exit read as {start:?}");
        };
        assert!(why.contains("without saying why"), "{why}");
    }

    /// Started is the run's own announcement, asked of the child's pid; the
    /// child is left running.
    #[tokio::test]
    async fn a_child_that_announces_itself_has_started() {
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let pid = std::sync::Arc::clone(&seen);
        let start = super::spawn_watched(sh("sleep 2"), LONG, move |p| {
            pid.store(p, std::sync::atomic::Ordering::SeqCst);
            true
        })
        .await
        .unwrap();
        assert_eq!(start, super::Start::Started);
        let pid = seen.load(std::sync::atomic::Ordering::SeqCst);
        assert!(
            mecha_core::process_alive(pid),
            "the announced child was not left running"
        );
    }

    /// Neither fact inside the window is its own answer, never "started".
    #[tokio::test]
    async fn a_window_that_closes_on_nothing_is_still_starting() {
        let start = super::spawn_watched(sh("sleep 2"), SOON, |_| false)
            .await
            .unwrap();
        assert_eq!(start, super::Start::StillStarting);
    }

    /// The child goes on writing after this process stopped reading: a file
    /// takes it, where a pipe with no reader would end the run on its next
    /// line.
    #[tokio::test]
    async fn a_started_child_can_still_write_its_stderr() {
        let dir = std::env::temp_dir().join(format!("mecha-watched-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let done = dir.join("done");
        let script = format!(
            "sleep 0.5; echo later >&2 && echo still here >&2 && : > '{}'",
            done.display()
        );
        let start = super::spawn_watched(sh(&script), LONG, |_| true)
            .await
            .unwrap();
        assert_eq!(start, super::Start::Started);
        for _ in 0..50 {
            if done.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(done.exists(), "the child did not survive writing to stderr");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A run left going does not keep every line it ever wrote: the file
    /// was for the start, and it is emptied behind the child from then on.
    #[tokio::test]
    async fn a_running_childs_stderr_is_emptied_behind_it() {
        let (write, read) = super::private_scratch().unwrap();
        let sweep = write.try_clone().unwrap();
        // About two seconds of steady writing, then it ends by itself.
        let child = sh("i=0; while [ $i -lt 100 ]; do echo 0123456789012345678901234567890123456789 >&2; sleep 0.02; i=$((i+1)); done")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::from(write))
            .spawn()
            .unwrap();
        super::tend(child, sweep, std::time::Duration::from_millis(150));
        let (mut most, mut last, mut emptied) = (0, 0, false);
        for _ in 0..40 {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let len = read.metadata().unwrap().len();
            emptied |= len < last;
            most = most.max(len);
            last = len;
        }
        assert!(most > 0, "the child wrote nothing, so nothing was shown");
        assert!(emptied, "the file only ever grew (to {most} bytes)");
        assert!(most < 4100, "nothing was emptied: all 100 lines were kept");
    }

    /// The reason is read from the end of what the child wrote, bounded.
    #[test]
    fn a_loud_child_is_read_from_its_end() {
        use std::io::Write;
        let (mut write, mut read) = super::private_scratch().unwrap();
        let noise = "trace: nothing of interest here\n".repeat(4096);
        assert!(noise.len() as u64 > super::TAIL);
        write.write_all(noise.as_bytes()).unwrap();
        write
            .write_all("mecha: no outbox route\n".as_bytes())
            .unwrap();
        let said = super::tail(&mut read);
        assert!(said.len() as u64 <= super::TAIL, "{}", said.len());
        assert!(said.ends_with("mecha: no outbox route\n"));
    }

    #[test]
    fn last_words_are_the_last_line_said_bounded() {
        use std::os::unix::process::ExitStatusExt;
        let failed = std::process::ExitStatus::from_raw(256);
        assert_eq!(
            super::last_words("taking over s1\nmecha: no such task: task-9\n\n", failed),
            "no such task: task-9"
        );
        let long = "x".repeat(2000);
        let said = super::last_words(&long, failed);
        assert_eq!(said.chars().count(), 601);
        assert!(said.ends_with('…'));
    }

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

    #[test]
    fn reply_after_offer_tracks_the_write_guard() {
        let mut r: super::Record = serde_json::from_value(serde_json::json!({
            "thread_id":"ash","account":"desk","state":"classified",
            "verdict":{"bucket":"respond","urgency":"week","proposed":"reply"}
        }))
        .unwrap();
        for state in ["classified", "parked", "drafted", "acted", "dismissed"] {
            r.state = state.into();
            assert_eq!(
                super::row(&r).reply_line.is_some(),
                matches!(state, "classified" | "parked" | "drafted"),
                "{state}"
            );
        }
        r.state = "classified".into();
        r.verdict.as_mut().unwrap().bucket = super::Bucket::Ignore;
        assert!(super::row(&r).reply_line.is_none());
    }

    #[test]
    fn unreadable_reply_keeps_a_drop_target() {
        let r = serde_json::from_value(serde_json::json!({
            "thread_id": "ash", "account": "desk",
            "state": "reply_owed", "reply_owed": {"task": "birch"}
        }))
        .unwrap();
        let row = super::row(&r);
        assert_eq!(
            row.reply_owed.unwrap(),
            serde_json::json!({"unreadable":true,"task":"birch"})
        );
        assert!(row.reply_line.is_none());
    }

    /// The verb set is closed: the strings `act` will pass to the CLI, and
    /// nothing else. A new verb is added here *and* in the match, and a body
    /// naming anything outside it must be refused before an argv exists.
    #[test]
    fn the_verb_set_is_closed_and_spam_is_the_only_outward_one() {
        // The match arms in `act`, written down once more so a widening is a
        // conscious edit to a test that explains the stakes.
        let quick = [
            "archive",
            "trash",
            "spam",
            "dismiss",
            "task",
            "needs-info",
            "reply-after",
            "replied-elsewhere",
            "work-done",
            "drop-reply",
            "reply-seen",
        ];
        let detached = ["reply", "forward", "schedule"];
        assert_eq!(quick.len() + detached.len(), 14);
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
