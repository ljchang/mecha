//! Autopilot → Schedules: the scheduled jobs, set up and run from the web
//! (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Jobs from the web, step 2).
//!
//! **A thin layer over the trigger store.** A job *is* a trigger — a file in
//! `~/.mecha/triggers/` the daemon re-reads on every tick — so nothing here
//! schedules, runs or records anything the CLI does not: a save is
//! [`TriggerStore::save`], run now is `mecha trigger run` in a detached child,
//! stop is the run marker's cancel request, delete removes the file and
//! leaves the ledger as the record.
//!
//! **The form edits only its own fields.** Everything else a trigger file can say
//! (its tool allowlist, a `notify` command, skills, a provider, a model, a
//! workspace, `allow` permission) is kept exactly as the file has it on every
//! save, and listed on the job so it is never invisible. A shell command and a
//! permission level are not things a web form should write.
//!
//! **New jobs are read-only**, the CLI's default: a read-only run can still
//! draft, because staging to the Outbox executes nothing (ruling J1).
//!
//! **A save names the file it was read from** (`version`, the file's length
//! and mtime), so an edit made in the file — or in another tab — since the
//! form opened is a conflict to reload, never silently overwritten.

use std::collections::HashMap;
use std::path::Path;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use mecha_core::config::PermissionMode;
use mecha_core::cron::Schedule;
use mecha_core::trigger::{RunRecord, RunStatus, ScheduleCheck, Trigger, TriggerStore};

type St = State<super::WebState>;

/// The job's newest ledger row, in words.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub(super) struct Last {
    pub status: &'static str,
    pub at: DateTime<Utc>,
    pub manual: bool,
    pub session: Option<String>,
    /// A failed run's error, as the harness recorded it.
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub(super) struct Running {
    pub checking: bool,
    pub started_at: DateTime<Utc>,
    pub manual: bool,
    pub session: Option<String>,
}

/// One job as the page shows it.
#[derive(Debug, Clone, Serialize)]
pub(super) struct Job {
    pub name: String,
    pub project_id: Option<String>,
    pub description: Option<String>,
    pub prompt: String,
    pub schedule: String,
    /// The zone the schedule is read in: the file's, or `[agent] timezone`
    /// when the file names none.
    pub timezone: String,
    pub enabled: bool,
    pub carry_last_answer: bool,
    pub list_asks: bool,
    pub check: Option<ScheduleCheck>,
    pub check_status: Option<String>,
    pub unchanged: Option<CheckSummary>,
    /// `read_only`, `allow` or `ask` — shown, never set here.
    pub permission: &'static str,
    pub tools: Vec<String>,
    /// The file's tool profile, which narrows the tools as `tools` does.
    pub tool_profile: Option<String>,
    /// What the file says that this form keeps but does not edit.
    pub kept: Vec<String>,
    /// Set on a job a conversation proposed: who accepted it — `owner`,
    /// `auto` or `unknown`. Absent on a job the owner wrote.
    pub proposed: Option<&'static str>,
    /// Its prompt was proposed after reading outside content and accepted
    /// with nobody reading it, so every run starts as one that has read
    /// outside content (`Trigger::prompt_taint`).
    pub outside: bool,
    pub paused: bool,
    pub next: Option<DateTime<Utc>>,
    pub running: Option<Running>,
    /// Why the run marker could not be read: whether it is running is
    /// unknown, which is never "not running".
    pub running_unknown: Option<String>,
    pub last: Option<Last>,
    pub version: String,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct CheckSummary {
    count: u64,
    since: DateTime<Utc>,
    last: DateTime<Utc>,
}

fn permission_word(p: PermissionMode) -> &'static str {
    match p {
        PermissionMode::ReadOnly => "read_only",
        PermissionMode::Allow => "allow",
        PermissionMode::Ask => "ask",
    }
}

fn status_word(s: RunStatus) -> &'static str {
    match s {
        RunStatus::Unchanged => "unchanged",
        RunStatus::Stopped => "stopped while checking",
        RunStatus::Ok => "finished",
        RunStatus::Error => "failed",
        RunStatus::Waiting => "asked you a question",
        RunStatus::SkippedOverlap => "skipped — the run before was still going",
        RunStatus::SkippedStale => "skipped — too late to catch up",
        RunStatus::Unknown => "unknown",
    }
}

/// What the file says that the form neither shows as a field nor changes.
///
/// **Every field of [`Trigger`] is named here**, destructured without `..`,
/// so a field added to it does not compile until it is placed: owned by the
/// form, shown on the job, or listed as kept. A kept field nobody lists is a
/// field the owner cannot see (review of #938).
pub(super) fn kept_fields(t: &Trigger) -> Vec<String> {
    let Trigger {
        // The form's own.
        name: _,
        schedule: _,
        prompt: _,
        description: _,
        project: _,
        timezone: _,
        enabled: _,
        carry_last_answer: _,
        list_asks: _,
        check: _,
        // Shown on the job in their own words (`permission`, `tools`).
        permission_mode: _,
        tools: _,
        // Bookkeeping, not a setting.
        created_at: _,
        // Kept, and listed:
        provider,
        model,
        workspace,
        tool_profile,
        skills,
        no_mcp,
        max_turns,
        max_output_tokens,
        max_cost_usd,
        timeout,
        catch_up,
        notify,
        serves,
        proposal,
        accepted_by,
        prompt_taint,
    } = t;
    let mut out = Vec::new();
    // First: whose words the prompt began as is the thing to know before
    // reading the rest. Kept through an edit made here, like every line
    // below — the form changes the prompt, never where the job came from.
    if proposal.is_some() {
        use mecha_core::followup::Acceptance;
        out.push(
            match accepted_by {
                Some(Acceptance::Auto) => {
                    "proposed by a conversation, and accepted automatically by its chat's auto \
                     setting"
                }
                Some(Acceptance::Owner) => "proposed by a conversation, and accepted by you",
                Some(Acceptance::Unknown) | None => {
                    "proposed by a conversation; who accepted it is not recorded"
                }
            }
            .to_string(),
        );
    }
    // Beside where it came from: what that costs every run. Read off the
    // file, so it is said for a job whose `proposal` line was lost too.
    if prompt_taint.is_some_and(|t| t.untrusted) {
        out.push(
            "its prompt was written after reading outside content and nobody read it first, so \
             every run counts as having read outside content"
                .to_string(),
        );
    }
    if notify.is_some() {
        out.push("a notify command".to_string());
    }
    if let Some(p) = tool_profile {
        out.push(format!("tool profile: {}", profile_word(*p)));
    }
    if !skills.is_empty() {
        out.push(format!("skills: {}", skills.join(", ")));
    }
    if let Some(p) = provider {
        out.push(format!("provider: {p}"));
    }
    if let Some(m) = model {
        out.push(format!("model: {m}"));
    }
    if *no_mcp {
        out.push("no MCP servers".to_string());
    }
    if let Some(s) = serves {
        out.push(format!("serves {s}"));
    }
    if let Some(n) = max_turns {
        out.push(format!("at most {n} turns"));
    }
    if let Some(n) = max_output_tokens {
        out.push(format!("at most {n} output tokens"));
    }
    if let Some(c) = max_cost_usd {
        out.push(format!("at most ${c}"));
    }
    if let Some(d) = timeout {
        out.push(format!("timeout {d}"));
    }
    if *catch_up != Default::default() {
        out.push(format!("catch up {catch_up}"));
    }
    match workspace {
        Some(w) => out.push(format!("works in {}", w.display())),
        None => out.push(
            "no workspace set — so the run is jailed wherever the scheduler was started, \
             which is rarely what you want"
                .into(),
        ),
    }
    out
}

/// A tool profile's name as its file spells it.
fn profile_word(p: mecha_core::tool::profile::ToolProfile) -> String {
    serde_json::to_value(p)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{p:?}").to_lowercase())
}

/// The file's identity for a save to check against: length and mtime.
pub(super) fn version_of(path: &Path) -> String {
    match std::fs::metadata(path) {
        Ok(m) => {
            let at = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            format!("{}-{at}", m.len())
        }
        Err(_) => "missing".to_string(),
    }
}

fn config_tz() -> Option<Tz> {
    mecha_core::config::Config::load_global()
        .ok()
        .and_then(|c| c.agent.timezone())
}

fn job_of(
    store: &TriggerStore,
    t: &Trigger,
    last: Option<&RunRecord>,
    scheduled: Option<&RunRecord>,
    fallback: Option<Tz>,
    now: DateTime<Utc>,
    paused: bool,
) -> Job {
    let (running, running_unknown) = match store.live_marker(&t.name) {
        Ok(m) => (
            m.map(|m| Running {
                checking: m.checking,
                started_at: m.started_at,
                manual: m.slot.is_none(),
                session: m.session.clone(),
            }),
            None,
        ),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    Job {
        name: t.name.clone(),
        description: t.description.clone(),
        project_id: t.project.clone(),
        prompt: t.prompt.clone(),
        schedule: t.schedule.to_string(),
        timezone: t.tz(fallback).to_string(),
        enabled: t.enabled,
        carry_last_answer: t.carry_last_answer,
        list_asks: t.list_asks,
        check: t.check.clone(),
        check_status: crate::commands::trigger::check_status(store, t, t.tz(fallback)),
        unchanged: scheduled.and_then(|r| {
            let span = r
                .unchanged
                .as_ref()
                .filter(|s| r.status == RunStatus::Unchanged && s.applies_to(t, t.tz(fallback)))?;
            Some(CheckSummary {
                count: span.count,
                since: span.since,
                last: r.finished_at?,
            })
        }),
        permission: permission_word(t.permission_mode),
        tools: t.tools.clone(),
        tool_profile: t.tool_profile.map(profile_word),
        kept: kept_fields(t),
        proposed: t
            .proposal
            .as_ref()
            .map(|_| t.accepted_by.map_or("unknown", |by| by.as_str())),
        outside: t.prompt_taint.is_some_and(|t| t.untrusted),
        paused,
        // What the scheduler itself would do next, so a pending retry shows
        // as it does on Autopilot. Read from the last *scheduled* row: a
        // manual run between attempts carries no retry. Due now is not a
        // time, so it falls back to the next regular slot.
        next: (t.enabled && !paused)
            .then(|| match store.scheduled(t, scheduled, now, fallback).due {
                mecha_core::trigger::Due::Not { next } => next,
                _ => t.next_fire(now, fallback),
            })
            .flatten(),
        running,
        running_unknown,
        last: last.map(|r| Last {
            status: if r.said_nothing() {
                "nothing to report"
            } else {
                status_word(r.status)
            },
            at: r.finished_at.unwrap_or(r.started_at),
            manual: r.manual,
            session: r.session_id.clone(),
            // The harness's error only, never the run's own words: a job row
            // carries no taint badge, so it carries no run prose.
            detail: r.error.clone(),
        }),
        version: version_of(&store.path_of(&t.name)),
    }
}

/// GET /api/jobs lists the last and next run of each job. Files that
/// fail to load are listed as problems.
pub async fn list(State(_): St) -> Response {
    match tokio::task::spawn_blocking(read_jobs).await {
        Ok(Ok(body)) => Json(body).into_response(),
        Ok(Err(e)) => Json(serde_json::json!({ "error": e })).into_response(),
        Err(e) => Json(serde_json::json!({ "error": format!("{e}") })).into_response(),
    }
}

fn read_jobs() -> Result<serde_json::Value, String> {
    let now = Utc::now();
    let fallback = config_tz();
    let default_timezone = fallback.map(|t| t.to_string()).unwrap_or("UTC".into());
    let root = TriggerStore::default_root().map_err(|e| format!("{e:#}"))?;
    // No store is no jobs, truly: nothing has ever been set up. Opening it
    // here would create it, and a read path must not.
    let Some(store) = TriggerStore::existing_at(&root) else {
        return Ok(serde_json::json!({
            "jobs": [], "problems": [], "default_timezone": default_timezone,
            "scheduler": null,
            "unreadable_runs": 0,
        }));
    };
    let (triggers, problems) = store.list().map_err(|e| format!("{e:#}"))?;
    // Stop as soon as we have the newest ledger row for every job.
    let mut missing: std::collections::HashSet<_> =
        triggers.iter().map(|t| t.name.as_str()).collect();
    let mut last = HashMap::new();
    let skipped = store
        .scan_runs_rev(|row| {
            if row.status != RunStatus::Unchanged && missing.remove(row.trigger.as_str()) {
                last.insert(row.trigger.clone(), row);
            }
            !missing.is_empty()
        })
        .map_err(|e| format!("reading the run ledger: {e:#}"))?;
    let pause = store.paused();
    // The strict read the scheduler uses. If it fails, no retry is shown
    // and the page still lists the regular times.
    let scheduled = store.last_scheduled().unwrap_or_default();
    let jobs: Vec<Job> = triggers
        .iter()
        .map(|t| {
            job_of(
                &store,
                t,
                last.get(&t.name),
                scheduled.get(&t.name),
                fallback,
                now,
                pause.is_some(),
            )
        })
        .collect();
    Ok(serde_json::json!({
        // Asked only when there is a job it would matter to: it forks
        // `pgrep` and `crontab -l`, and the page polls. Null is "not asked".
        "scheduler": (!jobs.is_empty()).then(crate::commands::setup::scheduler_installed),
        "pause": pause,
        "jobs": jobs,
        "problems": problems,
        "default_timezone": default_timezone,
        "unreadable_runs": skipped,
    }))
}

#[derive(Deserialize)]
pub struct PreviewQuery {
    pub schedule: String,
    #[serde(default)]
    pub timezone: Option<String>,
}

/// The next `n` times `schedule` fires in `tz`, or why it cannot be read.
pub(super) fn next_times(
    schedule: &str,
    tz: &str,
    after: DateTime<Utc>,
    n: usize,
) -> Result<Vec<DateTime<Utc>>, String> {
    let s: Schedule = schedule.trim().parse().map_err(|e| format!("{e:#}"))?;
    let tz: Tz = tz
        .trim()
        .parse()
        .map_err(|_| format!("unknown timezone `{}`", tz.trim()))?;
    let mut out = Vec::new();
    let mut at = after;
    while out.len() < n {
        match s.next_after(at, tz) {
            Some(next) => {
                out.push(next);
                at = next;
            }
            None => break,
        }
    }
    Ok(out)
}

/// GET /api/jobs/preview?schedule=…&timezone=… — when a schedule would run,
/// as the form is filled in, so "0 7 * * 1-5" is read as dates before it
/// is saved.
pub async fn preview(Query(q): Query<PreviewQuery>) -> Response {
    blocking(move || preview_blocking(q)).await
}

fn preview_blocking(q: PreviewQuery) -> Response {
    let tz = q
        .timezone
        .filter(|s| !s.trim().is_empty())
        .or_else(|| config_tz().map(|t| t.to_string()))
        .unwrap_or_else(|| "UTC".into());
    match next_times(&q.schedule, &tz, Utc::now(), 3) {
        Ok(next) if next.is_empty() => Json(serde_json::json!({
            "next": [], "timezone": tz, "error": "this schedule never runs",
        }))
        .into_response(),
        Ok(next) => Json(serde_json::json!({ "next": next, "timezone": tz })).into_response(),
        Err(e) => {
            Json(serde_json::json!({ "next": [], "timezone": tz, "error": e })).into_response()
        }
    }
}

/// What the form sends. Every field the form owns; nothing else.
#[derive(Debug, Clone, Deserialize)]
pub struct SaveBody {
    pub name: String,
    /// True for New job: refuse a name already taken rather than replace it.
    #[serde(default)]
    pub create: bool,
    /// The `version` the form was opened from; required to edit.
    #[serde(default)]
    pub version: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Omission keeps the saved id. An empty string clears it.
    pub project: Option<String>,
    pub schedule: String,
    #[serde(default)]
    pub timezone: Option<String>,
    /// Absent means "as the file has it": a save must not resume a paused
    /// job by omission (review of #938). `/api/jobs/enabled` is the switch.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Absent keeps the file's, as `enabled` does.
    #[serde(default)]
    pub carry_last_answer: Option<bool>,
    pub list_asks: Option<bool>,
    // Older clients omit both. Only explicit removal clears a check.
    pub check: Option<ScheduleCheck>,
    #[serde(default)]
    pub clear_check: bool,
}

/// The form's fields onto `t`, leaving every other field as it was.
pub(super) fn apply(t: &mut Trigger, body: &SaveBody, fallback: Option<Tz>) -> Result<(), String> {
    t.schedule = body
        .schedule
        .trim()
        .parse()
        .map_err(|e| format!("schedule: {e:#}"))?;
    t.prompt = body.prompt.trim().to_string();
    if let Some(id) = &body.project {
        t.project = (!id.is_empty()).then(|| id.clone());
    }
    t.description = body
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    // The zone is always written down, as `trigger add` does: "07:00" must
    // not move under a later edit to `[agent] timezone`.
    let tz = match body
        .timezone
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(name) => name
            .parse::<Tz>()
            .map_err(|_| format!("unknown timezone `{name}`"))?,
        None => t.tz(fallback),
    };
    t.timezone = Some(tz.to_string());
    if let Some(on) = body.enabled {
        t.enabled = on;
    }
    if let Some(on) = body.list_asks {
        t.list_asks = on;
    }
    if let Some(carry) = body.carry_last_answer {
        t.carry_last_answer = carry;
    }
    if body.clear_check || body.check.is_some() {
        t.check = body.check.clone();
        if let Some(check) = &mut t.check {
            check.normalize_address().map_err(|e| e.to_string())?;
        }
    }
    t.validate().map_err(|e| format!("{e:#}"))
}

/// Store and config reads are blocking file work: off the async executor.
async fn blocking(f: impl FnOnce() -> Response + Send + 'static) -> Response {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| refuse(StatusCode::INTERNAL_SERVER_ERROR, e))
}

/// A refusal not yet rendered: small enough to travel in a `Result`.
type Refusal = (StatusCode, String);

fn refuse(code: StatusCode, why: impl std::fmt::Display) -> Response {
    (code, format!("{why}\n")).into_response()
}

/// Is `version` still the file's? A missing version on an edit is refused:
/// without it an edit could not tell it was about to overwrite one made since.
fn check_version(store: &TriggerStore, name: &str, version: Option<&str>) -> Result<(), Refusal> {
    let now = version_of(&store.path_of(name));
    match version {
        Some(v) if v == now => Ok(()),
        Some(_) => Err((
            StatusCode::CONFLICT,
            format!(
                "`{name}` changed since you opened it — reload to see the change, then edit again"
            ),
        )),
        None => Err((
            StatusCode::BAD_REQUEST,
            "an edit names the version it was opened from".into(),
        )),
    }
}

/// POST /api/jobs/save — create a job, or edit the form's fields of one.
pub async fn save(State(state): St, Json(body): Json<SaveBody>) -> Response {
    if body.project.as_ref().is_some_and(|id| !id.is_empty()) {
        if let Some(off) = state
            .gate
            .refusal(mecha_core::feature::Feature::Tasks)
            .await
        {
            return refuse(StatusCode::BAD_REQUEST, off.sentence());
        }
    }
    submit(body, false).await
}

pub async fn try_check(State(_): St, Json(body): Json<SaveBody>) -> Response {
    submit(body, true).await
}

async fn submit(body: SaveBody, preview: bool) -> Response {
    let checked = move || {
        let found = candidate(body)?;
        // Before the check below, which runs the program and reads the page.
        if !preview {
            crate::commands::trigger::check_new_project(&found.0, &found.1)
                .map_err(|e| (StatusCode::BAD_REQUEST, format!("{e:#}")))?;
        }
        Ok(found)
    };
    let (store, mut t, body) = match tokio::task::spawn_blocking(checked).await {
        Ok(Ok(candidate)) => candidate,
        Ok(Err((code, why))) => return refuse(code, why),
        Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    if preview && t.check.is_none() {
        return refuse(StatusCode::BAD_REQUEST, "Supply a check to try.");
    }
    // A candidate with no schedule yet has nothing to exclude. Never
    // create a durable run lock for a preview or refused creation.
    let claim = if !body.create && t.check.is_some() {
        match store.try_claim(&t.name) {
            Ok(Some(lock)) => Some(lock),
            Ok(None) => return refuse(StatusCode::CONFLICT, crate::commands::trigger::CHECK_BUSY),
            Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
        }
    } else {
        None
    };
    if t.check.is_some() {
        let result =
            crate::commands::trigger::validate_schedule_check(&t, claim.as_ref(), preview).await;
        match result {
            Err(e) => return refuse(StatusCode::BAD_REQUEST, e),
            Ok(first) if preview => {
                return Json(
                    serde_json::json!({"result":first.text, "outside":first.taint.untrusted}),
                )
                .into_response()
            }
            Ok(_) => {}
        }
    }
    blocking(move || {
        let _claim = claim;
        let _lock = match store.lock() {
            Ok(l) => l,
            Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
        };
        if let Err((code, why)) = check_target(&store, &t.name, &body) {
            return refuse(code, why);
        }
        let saved = if body.create {
            crate::commands::trigger::save_new_trigger(&store, &mut t)
        } else {
            crate::commands::trigger::save_trigger(&store, &t)
        };
        if let Err(e) = saved {
            return refuse(StatusCode::BAD_REQUEST, format!("{e:#}"));
        }
        let now = Utc::now();
        Json(serde_json::json!({
            "ok": true,
            "version": version_of(&store.path_of(&t.name)),
            "next": (t.enabled && store.paused().is_none()).then(|| t.next_fire(now, config_tz())).flatten(),
        }))
        .into_response()
    })
    .await
}

// Verify both on opening and again under the writer lock after sampling.
fn check_target(store: &TriggerStore, name: &str, body: &SaveBody) -> Result<(), Refusal> {
    if body.create {
        if store.exists(name) {
            return Err((
                StatusCode::CONFLICT,
                format!(
                    "a job named `{name}` already exists — pick another name, or edit that one"
                ),
            ));
        }
    } else {
        if !store.exists(name) {
            return Err((StatusCode::NOT_FOUND, format!("no job named `{name}`")));
        }
        check_version(store, name, body.version.as_deref())?;
    }
    Ok(())
}

fn candidate(body: SaveBody) -> Result<(TriggerStore, Trigger, SaveBody), Refusal> {
    let name = body.name.trim().to_string();
    let bad = |e: anyhow::Error| (StatusCode::BAD_REQUEST, format!("{e:#}"));
    let internal = |e: anyhow::Error| (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"));
    Trigger::valid_name(&name).map_err(bad)?;
    let store = TriggerStore::open_default().map_err(internal)?;
    let _lock = store.lock().map_err(internal)?;
    check_target(&store, &name, &body)?;
    let fallback = config_tz();
    let mut t = if body.create {
        let mut t = Trigger::new(&name, "@daily".parse().expect("a fixed schedule"), "");
        t.timezone = Some(fallback.map(|z| z.to_string()).unwrap_or("UTC".into()));
        t
    } else {
        store.get(&name).map_err(|e| {
            (
                StatusCode::CONFLICT,
                format!("`{name}`'s file does not load, so it is not edited here: {e:#}"),
            )
        })?
    };
    apply(&mut t, &body, fallback).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    Ok((store, t, body))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauseBody {
    paused: bool,
}

/// POST /api/autopilot/pause changes only the owner's store switch.
pub async fn pause(Json(body): Json<PauseBody>) -> Response {
    blocking(move || {
        match TriggerStore::open_default().and_then(|store| {
            if body.paused {
                store.pause().map(Some)
            } else {
                store.resume().map(|()| None)
            }
        }) {
            Ok(pause) => Json(serde_json::json!({ "pause": pause })).into_response(),
            Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
        }
    })
    .await
}

#[derive(Deserialize)]
pub struct NameBody {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// The store, and the job's file proven to exist — for the verbs that act
/// on one job. A name that is not a valid job name is never joined to a path.
fn store_with(name: &str) -> Result<TriggerStore, Refusal> {
    if Trigger::valid_name(name).is_err() {
        return Err((StatusCode::BAD_REQUEST, "that is not a job name".into()));
    }
    let Some(store) = TriggerStore::open_existing_default() else {
        return Err((StatusCode::NOT_FOUND, format!("no job named `{name}`")));
    };
    if !store.exists(name) {
        return Err((StatusCode::NOT_FOUND, format!("no job named `{name}`")));
    }
    Ok(store)
}

/// POST /api/jobs/enabled — pause a job or let it run on its schedule again.
pub async fn set_enabled(State(_): St, Json(body): Json<NameBody>) -> Response {
    tokio::task::spawn_blocking(move || {
        let name = body.name.trim();
        let Some(enabled) = body.enabled else {
            return refuse(StatusCode::BAD_REQUEST, "on or off?");
        };
        let store = match store_with(name) {
            Ok(s) => s,
            Err((code, why)) => return refuse(code, why),
        };
        let _lock = match store.lock() {
            Ok(l) => l,
            Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
        };
        if let Err((code, why)) = check_version(&store, name, body.version.as_deref()) {
            return refuse(code, why);
        }
        let mut t = match store.get(name) {
            Ok(t) => t,
            Err(e) => return refuse(StatusCode::CONFLICT, format!("{e:#}")),
        };
        t.enabled = enabled;
        // Not a change of reach: an older carrying schedule must still
        // switch off. A fire withholds `browse` from it either way.
        match store.save(&t, false) {
            Ok(()) => Json(serde_json::json!({
                "ok": true,
                "version": version_of(&store.path_of(name)),
            }))
            .into_response(),
            Err(e) => refuse(StatusCode::BAD_REQUEST, format!("{e:#}")),
        }
    })
    .await
    .unwrap_or_else(|e| refuse(StatusCode::INTERNAL_SERVER_ERROR, e))
}

/// POST /api/jobs/run — run a job now, whatever its schedule says, in a
/// detached `mecha trigger run`. Recorded with no slot, so it never stands in
/// for the scheduled run. Refused while a run of it is in flight; the child's
/// own claim enforces one at a time. Wait for that child to announce itself.
pub async fn run_now(State(_): St, Json(body): Json<NameBody>) -> Response {
    let name = body.name.trim().to_string();
    let store = match store_with(&name) {
        Ok(s) => s,
        Err((code, why)) => return refuse(code, why),
    };
    match store.live_marker(&name) {
        Ok(Some(_)) => return refuse(StatusCode::CONFLICT, format!("`{name}` is already running")),
        Ok(None) => {}
        // Unknown is not "not running": say so rather than start a second.
        Err(e) => {
            return refuse(
                StatusCode::CONFLICT,
                format!("could not tell whether `{name}` is running: {e:#}"),
            )
        }
    }
    // An explicit action may test the lock. Passive readers never do.
    // A web sample or an orphaned check child can hold it without a marker.
    match store.try_claim(&name) {
        Ok(Some(_)) => {}
        Ok(None) => return refuse(StatusCode::CONFLICT, crate::commands::trigger::CHECK_BUSY),
        Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
    // The lock may change hands before dispatch. Only this child's
    // announcement or a clean exit warrants saying it started.
    let args = ["trigger".into(), "run".into(), "--".into(), name.clone()];
    let start = super::mail::spawn_announced(&args, |pid| {
        store
            .live_marker(&name)
            .is_ok_and(|m| m.is_some_and(|m| m.pid == pid))
    })
    .await;
    super::mail::start_response(
        start,
        "started — it runs in the background, and what it comes back with lands in Review",
    )
}

/// POST /api/jobs/stop — ask the run in flight to stop at its next safe
/// point, keeping its partial answer: `mecha trigger cancel`.
pub async fn stop(State(_): St, Json(body): Json<NameBody>) -> Response {
    blocking(move || stop_blocking(body)).await
}

fn stop_blocking(body: NameBody) -> Response {
    let name = body.name.trim();
    let store = match store_with(name) {
        Ok(s) => s,
        Err((code, why)) => return refuse(code, why),
    };
    // The marker first, by the reader that says when it cannot tell — as
    // run now and delete do. `request_cancel` reads it through `running`,
    // which reads unknown as idle (and clears a dead marker from what should
    // be a read). Review of #938.
    match store.live_marker(name) {
        Ok(Some(_)) => {}
        Ok(None) => return refuse(StatusCode::CONFLICT, format!("`{name}` is not running")),
        Err(e) => {
            return refuse(
                StatusCode::CONFLICT,
                format!("could not tell whether `{name}` is running: {e:#}"),
            )
        }
    }
    match store.request_cancel(name) {
        Ok(true) => Json(serde_json::json!({
            "ok": true,
            "note": "asked to stop — it ends at its next safe point and keeps what it had",
        }))
        .into_response(),
        Ok(false) => refuse(StatusCode::CONFLICT, format!("`{name}` just stopped")),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

/// POST /api/jobs/delete — remove a job's file. Its ledger rows and its
/// runs' transcripts stay as the record. Refused while it runs: stop first.
pub async fn delete(State(_): St, Json(body): Json<NameBody>) -> Response {
    tokio::task::spawn_blocking(move || {
        let name = body.name.trim();
        let store = match store_with(name) {
            Ok(s) => s,
            Err((code, why)) => return refuse(code, why),
        };
        let _lock = match store.lock() {
            Ok(l) => l,
            Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
        };
        if let Err((code, why)) = check_version(&store, name, body.version.as_deref()) {
            return refuse(code, why);
        }
        match store.live_marker(name) {
            Ok(None) => {}
            Ok(Some(_)) => {
                return refuse(
                    StatusCode::CONFLICT,
                    format!("`{name}` is running — stop it first"),
                )
            }
            Err(e) => {
                return refuse(
                    StatusCode::CONFLICT,
                    format!("could not tell whether `{name}` is running: {e:#}"),
                )
            }
        }
        let _claim = match store.try_claim(name) {
            Ok(Some(lock)) => lock,
            Ok(None) => return refuse(StatusCode::CONFLICT, crate::commands::trigger::CHECK_BUSY),
            Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
        };
        match store.remove(name) {
            Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
            Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
        }
    })
    .await
    .unwrap_or_else(|e| refuse(StatusCode::INTERNAL_SERVER_ERROR, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(schedule: &str) -> SaveBody {
        SaveBody {
            name: "brief".into(),
            create: false,
            version: None,
            prompt: "  what changed overnight?  ".into(),
            description: Some("   ".into()),
            project: None,
            schedule: schedule.into(),
            timezone: Some("Europe/London".into()),
            enabled: Some(false),
            carry_last_answer: Some(true),
            list_asks: Some(true),
            check: None,
            clear_check: false,
        }
    }

    #[test]
    fn a_jobs_next_run_is_its_pending_retry_when_that_comes_first() {
        let home = crate::testenv::HomeGuard::new("jobs-next-retry");
        let store = TriggerStore::open(TriggerStore::root_under(&home.dir)).unwrap();
        let at = |m: i64| {
            "2031-04-17T07:00:00Z".parse::<DateTime<Utc>>().unwrap() + chrono::Duration::minutes(m)
        };
        let mut t = Trigger::new("sweep", "0 * * * *".parse().unwrap(), "check the queue");
        t.timezone = Some("UTC".into());
        t.created_at = Some(at(-30));
        store.save(&t, false).unwrap();
        let regular = job_of(&store, &t, None, None, None, at(1), false).next;
        assert_eq!(regular, Some(at(60)));
        // The 07:00 slot fails before the model answers.
        let mut fire = store
            .scheduled(&t, None, at(0), None)
            .claim(&store, &t, at(0), None)
            .unwrap()
            .unwrap();
        fire.record.status = mecha_core::trigger::RunStatus::Error;
        fire.finish(&store, at(1));
        store.append_run(&fire.record).unwrap();
        let failed = fire.record.clone();
        drop(fire);
        // Five minutes after the failure, which ended at 07:01.
        let next = |last: &RunRecord, t: &Trigger, m| {
            job_of(&store, t, Some(last), Some(&failed), None, at(m), false).next
        };
        assert_eq!(next(&failed, &t, 2), Some(at(6)));
        // A failed run by hand between attempts is the newest row and
        // carries no retry. The pending retry still shows.
        let mut manual = RunRecord::started("sweep", None, true);
        manual.started_at = at(3);
        manual.status = mecha_core::trigger::RunStatus::Error;
        store.append_run(&manual).unwrap();
        assert_eq!(next(&manual, &t, 4), Some(at(6)));
        // Overdue is not a time in the past: the next regular slot.
        assert_eq!(next(&manual, &t, 7), Some(at(60)));
        // Paused: no next run at all, retry or not.
        t.enabled = false;
        assert_eq!(next(&manual, &t, 4), None);
    }

    #[test]
    fn a_save_changes_the_forms_fields_and_keeps_every_other() {
        let mut t = Trigger::new("brief", "0 7 * * *".parse().unwrap(), "old");
        t.notify = Some("notify-send".into());
        t.tools = vec!["mail__mail_recent".into()];
        t.skills = vec!["triage".into()];
        t.permission_mode = PermissionMode::Allow;
        t.timeout = Some("10m".into());
        t.model = Some("local".into());
        apply(&mut t, &body("30 6 * * 1-5"), None).unwrap();
        assert_eq!(t.schedule.to_string(), "30 6 * * 1-5");
        assert_eq!(t.prompt, "what changed overnight?");
        assert_eq!(t.description, None, "a blank line is no description");
        assert_eq!(t.timezone.as_deref(), Some("Europe/London"));
        assert!(!t.enabled);
        assert!(t.carry_last_answer);
        assert!(t.list_asks);
        // Kept as the file had them:
        assert_eq!(t.notify.as_deref(), Some("notify-send"));
        assert_eq!(t.tools, ["mail__mail_recent"]);
        assert_eq!(t.skills, ["triage"]);
        assert_eq!(t.permission_mode, PermissionMode::Allow);
        assert_eq!(t.timeout.as_deref(), Some("10m"));
        assert_eq!(t.model.as_deref(), Some("local"));
        t.workspace = Some("/scratch/brief".into());
        t.tool_profile = Some(mecha_core::tool::profile::ToolProfile::Research);
        // A save that omits on/off or carrying keeps the file's: it never
        // resumes a paused job, nor disarms carrying, by omission.
        let mut b = body("0 7 * * *");
        b.enabled = None;
        b.carry_last_answer = None;
        b.list_asks = None;
        let mut paused = Trigger::new("brief", "0 7 * * *".parse().unwrap(), "old");
        paused.enabled = false;
        paused.carry_last_answer = true;
        paused.list_asks = true;
        apply(&mut paused, &b, None).unwrap();
        assert!(
            !paused.enabled,
            "a save does not resume a paused job by omission"
        );
        assert!(
            paused.carry_last_answer,
            "nor turn off carrying by omission"
        );

        assert!(paused.list_asks);
        let kept = kept_fields(&t);
        for want in [
            "a notify command",
            "skills: triage",
            "model: local",
            "timeout 10m",
            "works in /scratch/brief",
            "tool profile: research",
        ] {
            assert!(kept.iter().any(|k| k == want), "{want} in {kept:?}");
        }
        assert!(
            !kept.iter().any(|k| k.contains("proposed")),
            "a job the owner wrote is not called proposed: {kept:?}"
        );
    }

    /// A job a conversation proposed says so first on its form, with who
    /// accepted it, and an edit made here keeps both: the form changes the
    /// prompt, never where the job came from.
    #[test]
    fn a_proposed_jobs_origin_is_shown_and_survives_an_edit() {
        use mecha_core::followup::Acceptance;
        let mut t = Trigger::new("brief", "0 7 * * *".parse().unwrap(), "the model's brief");
        t.proposal = Some("20261207T120000-0a1b2c3d".into());
        for (by, said) in [
            (Some(Acceptance::Auto), "accepted automatically"),
            (Some(Acceptance::Owner), "accepted by you"),
            (Some(Acceptance::Unknown), "not recorded"),
            (None, "not recorded"),
        ] {
            t.accepted_by = by;
            let kept = kept_fields(&t);
            assert!(
                kept[0].starts_with("proposed by a conversation") && kept[0].contains(said),
                "{by:?}: {kept:?}"
            );
        }
        t.accepted_by = Some(Acceptance::Auto);
        // A prompt nobody read: said on the form, and kept by an edit made
        // here, which changes the words and not what wrote the first ones.
        assert!(!kept_fields(&t)
            .iter()
            .any(|k| k.contains("outside content")));
        let carried = mecha_core::agent::Taint {
            private: true,
            untrusted: true,
        };
        t.prompt_taint = Some(carried);
        assert!(kept_fields(&t)[1].contains("every run counts as having read outside content"));
        apply(&mut t, &body("0 8 * * *"), None).unwrap();
        assert_eq!(t.prompt, "what changed overnight?");
        assert_eq!(t.proposal.as_deref(), Some("20261207T120000-0a1b2c3d"));
        assert_eq!(t.accepted_by, Some(Acceptance::Auto));
        assert_eq!(t.prompt_taint, Some(carried));
    }

    #[test]
    fn a_bad_schedule_zone_or_empty_prompt_is_refused_and_says_which() {
        let mut t = Trigger::new("brief", "0 7 * * *".parse().unwrap(), "old");
        assert!(apply(&mut t, &body("every morning"), None)
            .unwrap_err()
            .starts_with("schedule:"));
        let mut b = body("0 7 * * *");
        b.timezone = Some("Mars/Olympus".into());
        assert!(apply(&mut t, &b, None)
            .unwrap_err()
            .contains("Mars/Olympus"));
        let mut b = body("0 7 * * *");
        b.prompt = "   ".into();
        assert!(apply(&mut t, &b, None)
            .unwrap_err()
            .contains("empty prompt"));
    }

    #[test]
    fn the_preview_reads_a_schedule_in_its_zone() {
        // Monday 2026-11-30 12:00 UTC is 07:00 in New York.
        let at: DateTime<Utc> = "2026-11-30T11:00:00Z".parse().unwrap();
        let next = next_times("0 7 * * 1-5", "America/New_York", at, 3).unwrap();
        let want: Vec<DateTime<Utc>> = [
            "2026-11-30T12:00:00Z",
            "2026-12-01T12:00:00Z",
            "2026-12-02T12:00:00Z",
        ]
        .iter()
        .map(|s| s.parse().unwrap())
        .collect();
        assert_eq!(next, want);
        assert!(next_times("0 7 * *", "UTC", at, 3).is_err());
        assert!(next_times("0 7 * * *", "Nowhere/Here", at, 3).is_err());
    }

    async fn get(path: &str) -> serde_json::Value {
        use axum::body::Body;
        use axum::http::Request;
        use tower::util::ServiceExt;
        let response = super::super::tests::test_router()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("Tailscale-User-Login", "owner@example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn post(path: &str, json: serde_json::Value) -> (StatusCode, String) {
        use axum::body::Body;
        use axum::http::Request;
        use tower::util::ServiceExt;
        let response = super::super::tests::test_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(path)
                    .header("Tailscale-User-Login", "owner@example.com")
                    .header("x-mecha-request", "1")
                    .header("content-type", "application/json")
                    .body(Body::from(json.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test]
    async fn try_once_and_save_twice_without_recording_a_baseline() {
        use std::os::unix::fs::PermissionsExt;
        let home = crate::testenv::HomeGuard::new("schedule-preview");
        let store = TriggerStore::open_default().unwrap();
        let fake = home.dir.join("sample");
        std::fs::write(
            &fake,
            r#"#!/bin/sh
set -eu
test "$*" = "trigger check"
test . -ef "$MECHA_HOME/work/web"
cat >/dev/null
echo called >> "$0.calls"
n=$(wc -l < "$0.calls")
if test "$n" -eq 3; then value=eight; else value=seven; fi
echo '{"Ok":[{"text":"'"$value"'","tools":[],"taint":{"private":true,"untrusted":true}},{}]}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let log = fake.with_extension("calls");
        let count = || std::fs::read_to_string(&log).unwrap().lines().count();
        let untouched = || {
            assert!(!store.exists("basket"));
            assert!(!home.dir.join("work/basket").exists());
            assert!(!store.root().join("locks/basket.lock").exists());
        };
        let mut body = serde_json::json!({"name":"basket","create":true,"schedule":"@hourly","prompt":"Count","check":{"program":"tally()","watching":"the count"}});
        super::super::review::JSON_CHILD_EXE
            .scope(fake, async {
                let (status, text) = post("/api/jobs/check", body.clone()).await;
                assert_eq!(status, StatusCode::OK, "{text}");
                let response: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(response["outside"], true);
                assert_eq!(response["result"], "seven");
                assert_eq!(count(), 1);
                untouched();
                let (status, text) = post("/api/jobs/save", body.clone()).await;
                assert_eq!(status, StatusCode::BAD_REQUEST);
                assert_eq!(text.trim(), mecha_core::wait::UNSTABLE_CHECK);
                assert_eq!(count(), 3);
                untouched();
                let (status, text) = post("/api/jobs/save", body.clone()).await;
                assert_eq!(status, StatusCode::OK, "{text}");
                assert_eq!(count(), 5);
                assert!(home.dir.join("work/basket").is_dir());
                body["create"] = false.into();
                body["version"] = version_of(&store.path_of("basket")).into();
                body["prompt"] = "Recount".into();
                let (status, text) = post("/api/jobs/save", body).await;
                assert_eq!(status, StatusCode::OK, "{text}");
                assert_eq!(count(), 7);
                assert!(store.get("basket").unwrap().check.is_some());
                assert!(store.runs().unwrap().is_empty());
                assert!(!store.root().join("locks/basket.check.json").exists());
            })
            .await;
    }

    fn fixture_child(dir: &std::path::Path, script: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("sample");
        std::fs::write(
            &path,
            format!("#!/bin/sh\nset -eu\ncat >/dev/null\n{script}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[tokio::test]
    async fn stop_during_a_check_kills_the_child_and_closes_only_the_slot() {
        use crate::commands::trigger::{execute, Args, Cmd};
        use mecha_core::conclusion::Conclusion;
        let home = crate::testenv::HomeGuard::new("clock-stop");
        // Even if dispatch regresses, setup cannot reach a provider.
        std::fs::write(home.dir.join("config.toml"), "[invalid").unwrap();
        let store = TriggerStore::open_default().unwrap();
        let mut t = Trigger::new("basket", "* * * * *".parse().unwrap(), "Count");
        t.created_at = Some(Utc::now() - chrono::Duration::minutes(5));
        t.check = Some(ScheduleCheck {
            address: None,
            watching: "the count".into(),
            program: "'six'".into(),
        });
        store.save(&t, false).unwrap();
        let fake = fixture_child(
            &home.dir,
            r#"test -n "$MECHA_CHECK_LOCK"
echo $$ > "$0.pid"
exec sleep 30"#,
        );
        let pid_file = fake.with_extension("pid");
        let body =
            serde_json::json!({"name":"basket","version":version_of(&store.path_of("basket"))});
        let run = async {
            execute(
                &crate::GlobalOpts::default(),
                Args {
                    cmd: Some(Cmd::Tick { dry_run: false }),
                },
            )
            .await
            .unwrap();
        };
        let stop = async {
            let pid = loop {
                if let Some(pid) = std::fs::read_to_string(&pid_file)
                    .ok()
                    .and_then(|s| s.trim().parse::<u32>().ok())
                {
                    break pid;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            };
            assert!(mecha_core::process_alive(pid));
            let live = store.live_marker("basket").unwrap().unwrap();
            assert!(live.checking && live.session.is_none());
            assert_eq!(
                get("/api/jobs").await["jobs"][0]["running"]["checking"],
                true
            );
            let feed = super::super::review::JSON_CHILD_EXE
                .scope("/bin/false".into(), get("/api/background"))
                .await;
            assert_eq!(feed["triggers"]["rows"][0]["checking"], true);
            for path in ["/api/jobs/run", "/api/jobs/delete"] {
                assert_eq!(post(path, body.clone()).await.0, StatusCode::CONFLICT);
            }
            assert_eq!(post("/api/jobs/stop", body).await.0, StatusCode::OK);
            // The child inherits the claim. Its release proves the sleeper
            // exited even when Tokio hasn't reaped the zombie yet (signal
            // zero still succeeds then, especially under parallel tests).
            while store.try_claim("basket").unwrap().is_none() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            live.slot.unwrap()
        };
        let (_, slot) = tokio::time::timeout(
            std::time::Duration::from_secs(8),
            super::super::review::JSON_CHILD_EXE.scope(fake, async { tokio::join!(run, stop) }),
        )
        .await
        .unwrap();
        assert!(store.exists("basket"));
        assert!(
            store.live_marker("basket").unwrap().is_none() && !store.cancel_requested("basket")
        );
        assert!(!store.root().join("locks/basket.check.json").exists());
        let rows = store.runs().unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.conclusion(), Conclusion::Stopped);
        assert!(!row.status.ran() && row.session_id.is_none());
        assert!(store.retry_at(row, Utc::now()).is_none());
        assert_eq!(store.last_slots().unwrap()["basket"], slot);
        assert_eq!(
            store
                .tally(slot, chrono::Duration::seconds(1), None)
                .unwrap()
                .missed,
            0
        );
    }

    #[tokio::test]
    async fn a_preview_or_save_refuses_run_again_and_delete_without_a_run_marker() {
        let home = crate::testenv::HomeGuard::new("clock-preview");
        let store = TriggerStore::open_default().unwrap();
        let mut t = Trigger::new("basket", "@hourly".parse().unwrap(), "Count");
        t.check = Some(ScheduleCheck {
            address: None,
            watching: "the count".into(),
            program: "'six'".into(),
        });
        store.save(&t, false).unwrap();
        let fake = fixture_child(
            &home.dir,
            r#"test "$*" = "trigger check"
touch "$0.ready"
while test ! -e "$0.go"; do sleep 0.02; done
echo '{"Err":"code_off"}'"#,
        );
        let body = serde_json::json!({"name":"basket","version":version_of(&store.path_of("basket")),
            "create":false,"prompt":"Count","schedule":"@hourly","check":t.check});
        for path in ["/api/jobs/check", "/api/jobs/save"] {
            let concurrent = async {
                while !fake.with_extension("ready").exists() {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                assert!(store.live_marker("basket").unwrap().is_none());
                for action in ["/api/jobs/run", "/api/jobs/delete"] {
                    let (status, text) = post(action, body.clone()).await;
                    assert_eq!(status, StatusCode::CONFLICT, "{text}");
                    assert!(text.contains("busy"));
                }
                std::fs::write(fake.with_extension("go"), "").unwrap();
            };
            let ((status, text), ()) = tokio::time::timeout(
                std::time::Duration::from_secs(8),
                super::super::review::JSON_CHILD_EXE.scope(fake.clone(), async {
                    tokio::join!(post(path, body.clone()), concurrent)
                }),
            )
            .await
            .unwrap();
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(text.trim(), "Code mode is off.");
            std::fs::remove_file(fake.with_extension("ready")).unwrap();
            std::fs::remove_file(fake.with_extension("go")).unwrap();
        }
    }

    #[tokio::test]
    async fn run_again_reports_a_lost_race_after_the_marker_check() {
        let home = crate::testenv::HomeGuard::new("clock-start");
        let store = TriggerStore::open_default().unwrap();
        store
            .save(
                &Trigger::new("basket", "@hourly".parse().unwrap(), "Count"),
                false,
            )
            .unwrap();
        let fake = fixture_child(
            &home.dir,
            r#"test "$*" = "trigger run -- basket"
echo "mecha: already running" >&2
exit 1"#,
        );
        let (status, text) = super::super::review::JSON_CHILD_EXE
            .scope(
                fake,
                post("/api/jobs/run", serde_json::json!({"name":"basket"})),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(text.trim(), "already running");
    }

    #[tokio::test]
    async fn page_form_and_cli_refuse_fast_clocks_before_sampling() {
        use clap::Parser;
        let _home = crate::testenv::HomeGuard::new("web-check-clock");
        let dir = mecha_core::testdir::TestDir::new("page-form");
        let program = dir.join("program");
        std::fs::write(&program, "page").unwrap();
        let address = "https://EXAMPLE.org/status";
        let body = serde_json::json!({"name":"basket","create":true,"schedule":"*/10 * * * *","prompt":"Report",
            "check":{"program":"page","watching":"status","address":address}});
        let (status, text) = post("/api/jobs/save", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(text.contains("15 minutes"), "{text}");
        let cli = crate::Cli::try_parse_from([
            "mecha",
            "trigger",
            "add",
            "basket",
            "--schedule",
            "*/10 * * * *",
            "--prompt",
            "Report",
            "--address",
            address,
            "--watching",
            "status",
            "--program-file",
            program.to_str().unwrap(),
        ])
        .unwrap();
        let crate::Command::Trigger(args) = cli.command else {
            panic!()
        };
        let err = crate::commands::trigger::execute(&cli.global, args)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("15 minutes"), "{err}");
    }

    #[tokio::test]
    async fn trigger_add_refuses_the_same_unstable_pair_without_installing_anything() {
        use clap::Parser;
        let home = crate::testenv::HomeGuard::new("clock-add");
        let fake = fixture_child(
            &home.dir,
            r#"test "$*" = "trigger check"
echo called >> "$0.calls"
n=$(wc -l < "$0.calls")
echo '{"Ok":[{"text":"'"$n"'","tools":[],"taint":{"private":false,"untrusted":false}},{}]}'"#,
        );
        let source = home.dir.join("count.py");
        std::fs::write(&source, "'six'").unwrap();
        let cli = crate::Cli::try_parse_from([
            "mecha",
            "trigger",
            "add",
            "basket",
            "--schedule",
            "@hourly",
            "--prompt",
            "Count",
            "--watching",
            "the count",
            "--program-file",
            source.to_str().unwrap(),
        ])
        .unwrap();
        let crate::Command::Trigger(args) = cli.command else {
            panic!()
        };
        let start = std::time::Instant::now();
        let err = super::super::review::JSON_CHILD_EXE
            .scope(
                fake.clone(),
                crate::commands::trigger::execute(&cli.global, args),
            )
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), mecha_core::wait::UNSTABLE_CHECK);
        assert!(start.elapsed() >= std::time::Duration::from_secs(1));
        assert_eq!(
            std::fs::read_to_string(fake.with_extension("calls"))
                .unwrap()
                .lines()
                .count(),
            2
        );
        assert!(!home.dir.join("work/basket").exists());
        assert!(!home.dir.join("triggers/locks/basket.lock").exists());
        assert!(!home.dir.join("triggers/basket.toml").exists());
    }

    #[tokio::test]
    async fn check_health_is_visible_on_the_card_after_the_bell_and_on_the_cli() {
        use mecha_core::{trigger::CheckPlan, wait::Failure};
        let _home = crate::testenv::HomeGuard::new("clock-health");
        let store = TriggerStore::open_default().unwrap();
        let mut t = Trigger::new("basket", "@hourly".parse().unwrap(), "Count");
        t.check = Some(ScheduleCheck {
            address: None,
            watching: "the count".into(),
            program: "'six'".into(),
        });
        store.save(&t, false).unwrap();
        let _claim = store.try_claim(&t.name).unwrap().unwrap();
        for n in 0..4 {
            let r = RunRecord::started(
                &t.name,
                Some(Utc::now() + chrono::Duration::hours(n)),
                false,
            );
            let mut plan = CheckPlan::load(&store, &t, &r, chrono_tz::UTC)
                .unwrap()
                .unwrap();
            let bell = plan.sample(&store, &t, Err(Failure::Timeout)).unwrap();
            assert_eq!(bell.is_some(), n == 2);
        }
        let line = crate::commands::trigger::check_status(&store, &t, chrono_tz::UTC).unwrap();
        assert!(
            line.contains("failed 4 times in a row since ") && line.contains("30 seconds"),
            "{line}"
        );
        assert_eq!(get("/api/jobs").await["jobs"][0]["check_status"], line);
        // Another prompt does not mend the check. Another program may.
        t.prompt = "Recount".into();
        store.save(&t, false).unwrap();
        assert_eq!(get("/api/jobs").await["jobs"][0]["check_status"], line);
        t.check.as_mut().unwrap().program = "'seven'".into();
        store.save(&t, false).unwrap();
        assert!(get("/api/jobs").await["jobs"][0]["check_status"].is_null());
    }

    #[tokio::test]
    async fn a_quiet_answer_delivered_with_the_asks_still_said_nothing_on_its_job() {
        let _home = crate::testenv::HomeGuard::new("jobs-quiet-asks");
        let store = TriggerStore::open_default().unwrap();
        let t = Trigger::new("sweep", "@daily".parse().unwrap(), "Look");
        store.save(&t, false).unwrap();
        let mut r = RunRecord::started("sweep", Some(Utc::now()), false);
        r.tool_denied = Some(0);
        r.session_id = Some("quiet".into());
        r.record_quiet_token(mecha_core::conclusion::QUIET_TOKEN);
        assert!(r.is_quiet(), "the fixture is a quiet run");
        r.ask_briefing = Some("1 thing waiting on you".into());
        assert!(!r.is_quiet(), "and is delivered with the asks");
        store.append_run(&r).unwrap();
        let jobs = get("/api/jobs").await;
        assert_eq!(jobs["jobs"][0]["last"]["status"], "nothing to report");
    }

    #[tokio::test]
    async fn unchanged_counts_on_the_job_and_never_becomes_a_run_or_result() {
        let _home = crate::testenv::HomeGuard::new("schedule-count");
        let store = TriggerStore::open_default().unwrap();
        let mut t = Trigger::new("basket", "@hourly".parse().unwrap(), "Count");
        t.timezone = Some("UTC".into());
        t.check = Some(ScheduleCheck {
            address: None,
            watching: "the count".into(),
            program: "'six'".into(),
        });
        store.save(&t, false).unwrap();
        let now = Utc::now();
        let mut r = RunRecord::started(&t.name, Some(now), false);
        r.session_id = Some("earlier".into());
        r.tool_denied = Some(0);
        store.append_run(&r).unwrap();
        let mut r = RunRecord::started(&t.name, Some(now + chrono::Duration::hours(1)), false);
        store
            .record_unchanged(&t, &mut r, chrono_tz::UTC, now)
            .unwrap();
        let jobs = get("/api/jobs").await;
        let job = &jobs["jobs"][0];
        assert_eq!(job["last"]["session"], "earlier");
        assert_eq!(job["unchanged"]["count"], 1);
        assert_eq!(job["check"]["program"], "'six'");
        let feed = super::super::review::JSON_CHILD_EXE
            .scope("/bin/false".into(), get("/api/background"))
            .await;
        assert_eq!(feed["triggers"]["rows"].as_array().unwrap().len(), 1);
        assert_eq!(get("/api/results?count=1").await["count"], 1);
        let mut edit = body("@hourly");
        apply(&mut t, &edit, None).unwrap();
        assert!(t.check.is_some());
        edit.clear_check = true;
        apply(&mut t, &edit, None).unwrap();
        assert!(t.check.is_none());
    }

    #[tokio::test]
    async fn quiet_rows_are_read_without_clearing_an_earlier_result() {
        let _home = crate::testenv::HomeGuard::new("jobs-quiet");
        let store = TriggerStore::open_default().unwrap();
        let mut r = RunRecord::started("sweep", Some(Utc::now()), false);
        r.tool_denied = Some(0);
        r.session_id = Some("earlier".into());
        store.append_run(&r).unwrap();
        r.session_id = Some("quiet".into());
        r.record_quiet_token(mecha_core::conclusion::QUIET_TOKEN);
        store.append_run(&r).unwrap();
        store.pause().unwrap();
        let feed = super::super::review::JSON_CHILD_EXE
            .scope("/bin/false".into(), get("/api/background"))
            .await;
        assert!(feed["pause"]["since"].is_string());
        let rows = &feed["triggers"]["rows"];
        assert_eq!(rows[0]["quiet"], true);
        assert_eq!(rows[0]["result"]["unread"], false);
        assert_eq!(rows[1]["result"]["unread"], true);
        let results = get("/api/results").await;
        assert_eq!(results["cards"][0]["id"], "earlier");
        assert_eq!(
            post("/api/results/read", serde_json::json!({"id":"quiet"}))
                .await
                .0,
            StatusCode::CONFLICT
        );
        assert_eq!(get("/api/results?count=1").await["count"], 1);
        assert_eq!(
            get("/api/results?schedule_run=quiet").await["cards"],
            serde_json::json!([])
        );
    }

    #[tokio::test]
    async fn only_the_owner_can_pause_and_resume_schedules() {
        use axum::{body::Body, http::Request};
        use tower::util::ServiceExt;
        let _home = crate::testenv::HomeGuard::new("jobs-pause");
        let store = TriggerStore::open_default().unwrap();
        store
            .save(
                &Trigger::new("sweep", "@hourly".parse().unwrap(), "check"),
                false,
            )
            .unwrap();
        let path = "/api/autopilot/pause";
        for paused in [true, false] {
            let body = serde_json::json!({ "paused": paused });
            let res = super::super::tests::test_router()
                .oneshot(
                    Request::post(path)
                        .header("Tailscale-User-Login", "other@example.invalid")
                        .header("x-mecha-request", "1")
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::FORBIDDEN);
            assert_ne!(store.paused().is_some(), paused);
            assert_eq!(post(path, body).await.0, StatusCode::OK);
            assert_eq!(store.paused().is_some(), paused);
            let jobs = get("/api/jobs").await;
            assert_eq!(jobs["jobs"][0]["paused"], paused);
            assert_eq!(jobs["jobs"][0]["next"].is_null(), paused);
            assert_eq!(jobs["jobs"][0]["enabled"], true);
            assert_eq!(jobs["pause"]["since"].is_string(), paused);
        }
    }

    #[tokio::test]
    async fn jobs_form_refuses_carry_with_browse_on_create_and_edit() {
        let home = crate::testenv::HomeGuard::new("jobs-browse");
        std::fs::write(home.dir.join("config.toml"), "[features]\nbrowser = true\n").unwrap();
        let mut job = serde_json::json!({
            "name": "brief", "create": true, "prompt": "anything new?",
            "schedule": "0 7 * * *", "carry_last_answer": true,
        });
        let (status, why) = post("/api/jobs/save", job.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{why}");
        assert!(
            why.contains("browse") && why.contains("carry_last_answer"),
            "{why}"
        );

        assert!(!home.dir.join("work/brief").exists());
        job["carry_last_answer"] = false.into();
        let (status, body) = post("/api/jobs/save", job.clone()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        job["create"] = false.into();
        job["version"] =
            serde_json::from_str::<serde_json::Value>(&body).unwrap()["version"].clone();
        job["carry_last_answer"] = true.into();
        let (status, why) = post("/api/jobs/save", job).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{why}");
        assert!(why.contains("browse"), "{why}");
    }

    #[tokio::test]
    async fn schedule_projects_are_checked_on_save_and_read_from_the_current_file() {
        use crate::testenv::{GraphBin, HomeGuard};
        use serde_json::json;
        let home = HomeGuard::new("schedule-project");
        let _graph = GraphBin::new(
            &home,
            r#"test "$*" = "--json projects list" && cat "$MECHA_HOME/projects""#,
        );
        let list = home.dir.join("projects");
        std::fs::write(
            &list,
            json!([
                {"node_id":"p1","name":"Basket","status":"active","layout":"list"},
                {"node_id":"p2","name":"Kites","status":"archived","layout":"list"}
            ])
            .to_string(),
        )
        .unwrap();
        let mut form = json!({"name":"brief","create":true,"prompt":"Report","schedule":"@daily"});
        for id in ["p2", "unknown"] {
            form["project"] = json!(id);
            assert_eq!(
                post("/api/jobs/save", form.clone()).await.0,
                StatusCode::BAD_REQUEST
            );
        }
        form["project"] = json!("p1");
        let (status, text) = post("/api/jobs/save", form.clone()).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let store = TriggerStore::open_default().unwrap();
        let path = store.path_of("brief");
        assert!(!std::fs::read_to_string(&path).unwrap().contains("Basket"));

        std::fs::write(
            &list,
            r#"[{"node_id":"p1","name":"Basket","status":"archived","layout":"list"}]"#,
        )
        .unwrap();
        let t = store.get("brief").unwrap();
        let next = t.next_fire(Utc::now(), None).unwrap();
        let scheduled = store.scheduled(&t, None, next, None);
        assert!(scheduled.claim(&store, &t, next, None).unwrap().is_some());
        let now = Utc::now();
        store
            .append_run(&RunRecord::started("brief", Some(now), false))
            .unwrap();
        assert!(!std::fs::read_to_string(store.ledger_path())
            .unwrap()
            .contains("project"));

        std::fs::remove_file(list).unwrap();
        form["create"] = json!(false);
        form["version"] = json!(version_of(&path));
        form["prompt"] = json!("Report briefly");
        form["project"] = json!("p3");
        assert_eq!(
            post("/api/jobs/save", form.clone()).await.0,
            StatusCode::BAD_REQUEST
        );
        // The saved id stands with no graph to ask, sent again or left out.
        form["project"] = json!("p1");
        assert_eq!(post("/api/jobs/save", form.clone()).await.0, StatusCode::OK);
        form["version"] = json!(version_of(&path));
        form.as_object_mut().unwrap().remove("project");
        assert_eq!(post("/api/jobs/save", form.clone()).await.0, StatusCode::OK);
        let jobs = get("/api/jobs").await;
        assert_eq!(jobs["jobs"][0]["project_id"], "p1");
        let feed = super::super::review::JSON_CHILD_EXE
            .scope("/bin/false".into(), get("/api/background"))
            .await;
        assert_eq!(feed["triggers"]["rows"][0]["project_id"], "p1");
        form["version"] = jobs["jobs"][0]["version"].clone();
        form["project"] = json!("");
        assert_eq!(post("/api/jobs/save", form).await.0, StatusCode::OK);
        assert_eq!(store.get("brief").unwrap().project, None);
    }

    /// Through the router over a scratch home: create, a duplicate refused,
    /// an edit from a stale version refused, an edit from the right one
    /// written, and the file still holding what the form never showed.
    #[tokio::test]
    async fn create_edit_and_conflict_through_the_router() {
        let home = crate::testenv::HomeGuard::new("serve-jobs");
        let new = serde_json::json!({
            "name": "brief", "create": true, "prompt": "anything new?",
            "schedule": "0 7 * * *", "timezone": "America/New_York",
        });
        let (s, b) = post("/api/jobs/save", new.clone()).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let (s, b) = post("/api/jobs/save", new).await;
        assert_eq!(s, StatusCode::CONFLICT, "{b}");

        let store = TriggerStore::open(TriggerStore::root_under(&home.dir)).unwrap();
        let mut t = store.get("brief").unwrap();
        assert_eq!(
            t.permission_mode,
            PermissionMode::ReadOnly,
            "new jobs are read-only"
        );
        assert!(t.workspace.is_some(), "and get their own work directory");
        // Someone edits the file by hand after the form opened.
        let opened = version_of(&store.path_of("brief"));
        std::thread::sleep(std::time::Duration::from_millis(20));
        t.notify = Some("cat >/dev/null".into());
        store.save(&t, false).unwrap();

        let edit = |version: &str| {
            serde_json::json!({
                "name": "brief", "version": version, "prompt": "anything new today?",
                "schedule": "0 8 * * *", "timezone": "America/New_York", "enabled": true,
            })
        };
        let (s, b) = post("/api/jobs/save", edit(&opened)).await;
        assert_eq!(s, StatusCode::CONFLICT, "{b}");
        let (s, b) = post("/api/jobs/save", edit(&version_of(&store.path_of("brief")))).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let t = store.get("brief").unwrap();
        assert_eq!(t.schedule.to_string(), "0 8 * * *");
        assert_eq!(t.notify.as_deref(), Some("cat >/dev/null"), "kept");

        let (s, _) = post(
            "/api/jobs/save",
            serde_json::json!({
                "name": "../etc", "create": true, "prompt": "x", "schedule": "@daily",
            }),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        // A create refused for its schedule leaves no work directory behind.
        let (s, _) = post(
            "/api/jobs/save",
            serde_json::json!({
                "name": "halfway", "create": true, "prompt": "x", "schedule": "0 7 * *",
            }),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(!home.dir.join("work").join("halfway").exists());
        assert!(
            home.dir.join("work").join("brief").is_dir(),
            "a made job has one"
        );
        let (s, _) = post("/api/jobs/stop", serde_json::json!({ "name": "brief" })).await;
        assert_eq!(s, StatusCode::CONFLICT, "nothing is running");
        let (s, _) = post("/api/jobs/delete", serde_json::json!({ "name": "brief" })).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "a delete names its version");
        let v = version_of(&store.path_of("brief"));
        let (s, b) = post(
            "/api/jobs/delete",
            serde_json::json!({ "name": "brief", "version": v }),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        assert!(!store.exists("brief"));
    }

    /// A run marker that cannot be read is unknown, and unknown is never
    /// "not running": the list says so, and run now and delete refuse.
    #[tokio::test]
    async fn an_unreadable_run_marker_is_said_and_refuses_run_and_delete() {
        let home = crate::testenv::HomeGuard::new("serve-jobs-marker");
        let store = TriggerStore::open(TriggerStore::root_under(&home.dir)).unwrap();
        store
            .save(
                &Trigger::new("brief", "0 7 * * *".parse().unwrap(), "anything new?"),
                false,
            )
            .unwrap();
        let locks = TriggerStore::locks_dir_under(&home.dir);
        std::fs::create_dir_all(&locks).unwrap();
        std::fs::write(locks.join("brief.running"), "{ not a marker").unwrap();

        let v = get("/api/jobs").await;
        let job = &v["jobs"][0];
        assert!(job["running_unknown"].is_string(), "{v}");
        assert!(job["running"].is_null(), "{v}");
        let (s, b) = post("/api/jobs/run", serde_json::json!({ "name": "brief" })).await;
        assert_eq!(s, StatusCode::CONFLICT, "{b}");
        assert!(b.contains("could not tell"), "{b}");
        let version = version_of(&store.path_of("brief"));
        let (s, b) = post(
            "/api/jobs/delete",
            serde_json::json!({ "name": "brief", "version": version }),
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT, "{b}");
        assert!(store.exists("brief"));
        let (s, b) = post("/api/jobs/stop", serde_json::json!({ "name": "brief" })).await;
        assert_eq!(s, StatusCode::CONFLICT, "{b}");
        assert!(
            b.contains("could not tell"),
            "stop never reads unknown as idle: {b}"
        );
    }

    #[tokio::test]
    async fn each_job_shows_its_latest_run_even_if_it_was_long_ago() {
        let home = crate::testenv::HomeGuard::new("serve-jobs-ledger");
        let store = TriggerStore::open(TriggerStore::root_under(&home.dir)).unwrap();
        for name in ["brief", "sweep", "never"] {
            store
                .save(
                    &Trigger::new(name, "0 7 * * *".parse().unwrap(), "x"),
                    false,
                )
                .unwrap();
        }
        let at = |days: i64, name: &str, session: &str| {
            let mut r = RunRecord::started(name, None, false);
            r.status = RunStatus::Ok;
            r.session_id = Some(session.into());
            r.started_at = Utc::now() - chrono::Duration::days(days);
            r.finished_at = Some(r.started_at);
            r
        };
        // Oldest first, as the ledger is written.
        store.append_run(&at(40, "sweep", "s-old")).unwrap();
        store.append_run(&at(35, "brief", "b-old")).unwrap();
        store.append_run(&at(2, "brief", "b-new")).unwrap();

        let v = get("/api/jobs").await;
        let job = |n: &str| {
            v["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|j| j["name"] == n)
                .unwrap()
                .clone()
        };
        assert_eq!(job("brief")["last"]["session"], "b-new", "{v}");
        assert_eq!(job("sweep")["last"]["session"], "s-old");
        assert!(job("never")["last"].is_null());
        assert_eq!(v["unreadable_runs"], 0);
    }
}
