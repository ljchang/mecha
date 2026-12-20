//! The calendar page's read (`docs/CALENDAR-DESIGN.md` §4): every account's
//! calendars and their events for one month, from `mecha-mail events` — a
//! deterministic child, no model and no MCP server — and a cache of what it
//! last said.
//!
//! **The cache is this process's memory and nothing else.** Event titles are
//! the owner's, so nothing here is written to disk, and a restart costs one
//! slow load. It is the page's cache: a model's `calendar_list_events` never
//! reads it, so `mecha-mail`'s "no local cache" still holds where it was
//! decided.
//!
//! **The owner's choices are the one thing kept on disk**
//! (`calendar-choices.json` in the mecha home): account names, calendar ids
//! and one of two words, never a title; a shared calendar's id can be its
//! owner's address, so the file is 0600. The page stores nothing on the
//! device, so without the file a reload showed every calendar again. A
//! calendar is *hidden* (read, and unticked in the list) or *excluded* (not
//! read at all, and listed only where the owner chooses calendars). The
//! file's one writer is the owner's own tap.
//!
//! Three rules the page leans on:
//!
//! - **A month is stored whole, padded a week each side**, so a week or a
//!   month grid that crosses the month's edge is one read, not two.
//! - **Stale is served and said.** A plain `GET` answers from the cache with
//!   the time it was read; `?refresh=1` reads live. The page paints the
//!   first and asks for the second.
//! - **A failed read never empties anything.** An account or a calendar the
//!   new read could not reach keeps the rows the last read had, with the
//!   `error` and a `stale_since`; a read that failed outright answers with
//!   the whole cached month and a `refresh_error`.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Datelike, Duration, NaiveDate, SecondsFormat, TimeZone, Utc};
use chrono_tz::Tz;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

type St = State<super::WebState>;

/// Days read either side of the month, so the weeks at its edges are whole.
const PAD_DAYS: i64 = 7;
/// Months held. Paging far in either direction drops the one read longest
/// ago; the owner's titles are not kept for every month ever opened.
const MONTHS_KEPT: usize = 12;
/// A read this recent answers a refresh that queued behind it: two tabs, or
/// the focus refresh landing on the timer's, cost one provider read.
const FRESH_SECS: i64 = 5;

/// Whether a request that waited behind another's read is answered by a
/// cached month read `age_secs` ago. One that only wanted the month takes
/// whatever is there now, however long the read it waited on took: on a cold
/// start a second tab used to wait out a slow first read and then read every
/// calendar again. A refresh asked for a live read, and takes only one made
/// while it waited.
fn answered_after_the_wait(refresh: bool, age_secs: i64) -> bool {
    !refresh || age_secs < FRESH_SECS
}

struct Entry {
    read_at: DateTime<Utc>,
    /// The zone the window was cut in. A changed `[agent] timezone` makes the
    /// entry a miss: its month starts at a different instant.
    zone: Tz,
    time_min: String,
    time_max: String,
    accounts: Vec<Value>,
}

impl Entry {
    fn body(&self, month: &str) -> Value {
        json!({
            "month": month,
            "zone": self.zone.name(),
            "time_min": self.time_min,
            "time_max": self.time_max,
            "read_at": stamp(self.read_at),
            "accounts": self.accounts,
        })
    }
}

#[derive(Default)]
struct Cache {
    months: HashMap<String, Entry>,
}

impl Cache {
    fn get(&self, month: &str, zone: Tz) -> Option<&Entry> {
        self.months.get(month).filter(|e| e.zone == zone)
    }

    fn put(&mut self, month: &str, entry: Entry) {
        self.months.insert(month.to_string(), entry);
        while self.months.len() > MONTHS_KEPT {
            let Some(oldest) = self
                .months
                .iter()
                .min_by_key(|(_, e)| e.read_at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.months.remove(&oldest);
        }
    }
}

/// The owner's choices about calendars, in the mecha home.
const CHOICES_FILE: &str = "calendar-choices.json";
/// Entries the file may hold, and the length of one field: the body is the
/// owner's own, but a route that writes a file takes a bound.
const CHOICES_MAX: usize = 500;
const CHOICE_FIELD_MAX: usize = 512;
/// One change at a time: each is a read, a change and a write of the file.
static CHOOSING: Mutex<()> = Mutex::new(());
/// Counts the changes to which calendars are read. A read that began before
/// one is answered and not kept: it asked the providers under the old
/// choice, and `set_choice` has already dropped the months read that way.
static READ_SET: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn read_set() -> u64 {
    READ_SET.load(std::sync::atomic::Ordering::SeqCst)
}

const HIDDEN: &str = "hidden";
const EXCLUDED: &str = "excluded";
const SHOWN: &str = "shown";

/// One calendar of one account, and what the owner chose for it. Ids repeat
/// across accounts. A calendar with no entry is shown. `state` is a word on
/// disk: one this build does not know reads as hidden, the choice that
/// neither puts back a calendar the owner removed nor stops reading one.
#[derive(serde::Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
struct Choice {
    account: String,
    id: String,
    state: String,
}

impl Choice {
    fn excluded(&self) -> bool {
        self.state == EXCLUDED
    }
}

fn choices_path() -> Result<std::path::PathBuf, String> {
    mecha_core::work::mecha_home()
        .map(|h| h.join(CHOICES_FILE))
        .map_err(|e| format!("{e:#}"))
}

/// The owner's choices. No file is every calendar shown. A file that cannot
/// be read, or does not hold a list, is an `Err` in words for the page,
/// which then shows and reads every calendar and says why: never a guess.
fn read_choices(path: &std::path::Path) -> Result<Vec<Choice>, String> {
    match std::fs::read_to_string(path) {
        Ok(raw) => {
            let list: Vec<Choice> =
                serde_json::from_str(&raw).map_err(|e| format!("{}: {e}", path.display()))?;
            // The route never writes more; a file edited past the bound
            // would become an argument list no read could be started with.
            if list.len() > CHOICES_MAX {
                return Err(format!(
                    "{}: {} entries, more than the {CHOICES_MAX} it may hold",
                    path.display(),
                    list.len()
                ));
            }
            // As the route bounds a field on the way in: one edited past
            // it fails the same way, an argument no read can be started with.
            let fits = |f: &str| !f.is_empty() && f.len() <= CHOICE_FIELD_MAX && !f.contains('\0');
            if let Some(n) = list.iter().position(|c| !fits(&c.account) || !fits(&c.id)) {
                return Err(format!(
                    "{}: entry {} does not name a calendar",
                    path.display(),
                    n + 1
                ));
            }
            Ok(list)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The list with one calendar's choice set; `shown` takes its entry out.
/// `Err` when one more entry would pass `CHOICES_MAX`.
fn with_choice(
    mut list: Vec<Choice>,
    account: &str,
    id: &str,
    state: &str,
) -> Result<Vec<Choice>, String> {
    list.retain(|c| !(c.account == account && c.id == id));
    if state != SHOWN {
        if list.len() >= CHOICES_MAX {
            return Err(format!("{CHOICES_MAX} calendars have a choice already"));
        }
        list.push(Choice {
            account: account.to_string(),
            id: id.to_string(),
            state: state.to_string(),
        });
    }
    Ok(list)
}

/// Written beside itself and renamed, so a reader never sees half a list.
fn write_choices(path: &std::path::Path, list: &[Choice]) -> std::io::Result<()> {
    // A fresh name, created and never opened: a fixed `.tmp` reopened with
    // `create(true)` keeps a leftover's mode and writes through a symlink
    // planted there, which the rename then installs as the file itself
    // (`imagelib`'s `write_atomic_mode` names the reviews).
    let text = serde_json::to_string_pretty(list).map_err(std::io::Error::other)?;
    let tmp = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let written = open.open(&tmp).and_then(|mut f| {
        std::io::Write::write_all(&mut f, text.as_bytes())?;
        // On disk before it takes the name, or a crash leaves an empty
        // file that reads as "choices unreadable" and excludes nothing.
        f.sync_all()
    });
    let done = written.and_then(|()| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// The `--skip` arguments for a read: each excluded calendar, as its account
/// then its id. Choices that could not be read skip nothing.
fn skip_args(choices: &Result<Vec<Choice>, String>) -> Vec<String> {
    choices
        .iter()
        .flatten()
        .filter(|c| c.excluded())
        .flat_map(|c| ["--skip".to_string(), c.account.clone(), c.id.clone()])
        .collect()
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);
/// One live read at a time. The providers are asked for twenty calendars per
/// read; a second reader waits and then finds the answer there
/// (`answered_after_the_wait`).
static READING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn cache() -> std::sync::MutexGuard<'static, Cache> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Midnight starting `day` in `tz`, as an instant. Where a clock change
/// skips midnight the day starts at the first moment that exists, and where
/// it repeats, at the first of the two.
fn local_midnight(day: NaiveDate, tz: Tz) -> Option<DateTime<Utc>> {
    let naive = day.and_hms_opt(0, 0, 0)?;
    tz.from_local_datetime(&naive)
        .earliest()
        .or_else(|| {
            tz.from_local_datetime(&(naive + Duration::hours(1)))
                .earliest()
        })
        .map(|t| t.with_timezone(&Utc))
}

/// `YYYY-MM` to the instants its padded window runs between, in `tz`. `None`
/// for anything that is not a month written exactly that way: the string is
/// the cache key, so `2026-1` and `2026-01` must not both be accepted.
fn month_window(month: &str, tz: Tz) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    if month.len() != 7 {
        return None;
    }
    let first = NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d").ok()?;
    let next = if first.month() == 12 {
        NaiveDate::from_ymd_opt(first.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(first.year(), first.month() + 1, 1)
    }?;
    Some((
        local_midnight(first - Duration::days(PAD_DAYS), tz)?,
        local_midnight(next + Duration::days(PAD_DAYS), tz)?,
    ))
}

/// What the last read knew, carried into a read that could not reach it.
///
/// An account whose new row is an `error` keeps the calendars the prior read
/// had; a calendar whose new entry is an `error` keeps its prior `events`.
/// Each carries a `stale_since` — the read the rows are really from, kept
/// across any number of failed reads, never advanced by one. What was never
/// read stays as the new read has it: an `error` and nothing to draw.
fn carry_forward(prior: &Entry, mut fresh: Vec<Value>) -> Vec<Value> {
    let since = |old: &Value| {
        old["stale_since"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| stamp(prior.read_at))
    };
    for row in &mut fresh {
        let Some(old) = prior
            .accounts
            .iter()
            .find(|a| a["account"] == row["account"])
        else {
            continue;
        };
        let old_cals = old["calendars"].as_array().cloned().unwrap_or_default();
        if row.get("error").is_some() {
            if !old_cals.is_empty() {
                row["calendars"] = json!(old_cals);
                row["stale_since"] = json!(since(old));
            }
            continue;
        }
        // The account read; a calendar in it may not have. An account-wide
        // `stale_since` on the old row dates every calendar under it.
        let account_since = old["stale_since"].as_str().map(str::to_string);
        for cal in row["calendars"].as_array_mut().into_iter().flatten() {
            if cal.get("error").is_none() {
                continue;
            }
            let Some(old_cal) = old_cals.iter().find(|c| c["id"] == cal["id"]) else {
                continue;
            };
            if let Some(events) = old_cal.get("events") {
                cal["events"] = events.clone();
                cal["stale_since"] = json!(old_cal["stale_since"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| account_since.clone())
                    .unwrap_or_else(|| stamp(prior.read_at)));
            }
        }
    }
    fresh
}

/// One live read: the accounts in the child's JSON, or why there are none.
/// The child's refusal is passed on as it wrote it — "no accounts
/// configured" is the owner's next step, and "failed" is not.
///
/// The second half of the answer is `Some` when the excluded calendars were
/// read all the same (`skew_hint`): the read was asked again without
/// `--skip`, because a refusal of every month would leave the page no
/// calendar list to take the exclusion back from.
async fn read_live(
    time_min: &str,
    time_max: &str,
    skip: &[String],
) -> Result<(Vec<Value>, Option<String>), String> {
    let base: [&std::ffi::OsStr; 5] = [
        "events".as_ref(),
        "--from".as_ref(),
        time_min.as_ref(),
        "--to".as_ref(),
        time_max.as_ref(),
    ];
    let mut args = base.to_vec();
    args.extend(skip.iter().map(|a| a.as_ref() as &std::ffi::OsStr));
    async fn run(args: &[&std::ffi::OsStr]) -> Result<Vec<Value>, String> {
        let text = super::factory::run("mecha-mail", args, None, super::factory::Child::Read)
            .await
            .map_err(|e| format!("{e:#}"))?;
        serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v["accounts"].as_array().cloned())
            .ok_or_else(|| "`mecha-mail events` did not answer with accounts".to_string())
    }
    match run(&args).await {
        Ok(accounts) => Ok((accounts, None)),
        Err(e) => match skew_hint(&e, skip) {
            None => Err(e),
            Some(hint) => match run(&base).await {
                Ok(accounts) => Ok((accounts, Some(hint))),
                Err(_) => Err(hint),
            },
        },
    }
}

/// `mecha-mail` is installed apart from `mecha`, and one that predates
/// `--skip` refuses the whole read once a calendar is excluded. Its refusal
/// names the flag; this is what the page is told to do about it, and `None`
/// for any other failure.
fn skew_hint(error: &str, skip: &[String]) -> Option<String> {
    (!skip.is_empty() && error.contains("--skip")).then(|| {
        format!(
            "the installed mecha-mail does not know `--skip`, which excluded calendars need: \
             install mecha-mail from the same build as mecha ({error})"
        )
    })
}

fn config_tz() -> Tz {
    mecha_core::config::Config::load_global()
        .ok()
        .and_then(|c| c.agent.timezone())
        .unwrap_or(chrono_tz::UTC)
}

/// Fires one job may put on a month's page. Past it the job is `dense`
/// and draws nothing: a job that runs every few minutes is not a thing to
/// see on a calendar, and it would bury what is.
const JOB_FIRES_MAX: usize = 120;

/// When `schedule` fires in `[min, max)`, read in `tz`: every fire, or
/// `None` once there are more than `cap`.
fn fires_in(
    schedule: &mecha_core::cron::Schedule,
    tz: Tz,
    min: DateTime<Utc>,
    max: DateTime<Utc>,
    cap: usize,
) -> Option<Vec<DateTime<Utc>>> {
    let mut out = Vec::new();
    // `next_after` is strictly after, and a fire on `min` itself counts.
    let mut at = min - Duration::seconds(1);
    while let Some(next) = schedule.next_after(at, tz) {
        if next >= max {
            break;
        }
        if out.len() == cap {
            return None;
        }
        out.push(next);
        at = next;
    }
    Some(out)
}

/// The month's scheduled jobs, from the trigger store: each enabled job's
/// name, its one line, and its fires in the month's window. Never a
/// prompt. A job file that does not load is counted in `problems`.
fn read_job_fires(
    root: &std::path::Path,
    min: DateTime<Utc>,
    max: DateTime<Utc>,
    fallback: Tz,
) -> Result<Value, String> {
    use mecha_core::trigger::TriggerStore;
    // No store is no jobs; opening it here would create it.
    let Some(store) = TriggerStore::existing_at(root) else {
        return Ok(json!({ "jobs": [], "problems": 0 }));
    };
    let (triggers, problems) = store.list().map_err(|e| format!("{e:#}"))?;
    if let Some(pause) = store.paused() {
        return Ok(json!({ "jobs": [], "problems": problems.len(), "pause": pause }));
    }
    let jobs: Vec<Value> = triggers
        .iter()
        .filter(|t| t.enabled)
        .map(|t| {
            let fires = fires_in(&t.schedule, t.tz(Some(fallback)), min, max, JOB_FIRES_MAX);
            json!({
                "name": t.name,
                "description": t.description,
                "dense": fires.is_none(),
                "fires": fires.unwrap_or_default().iter()
                    .map(|at| at.to_rfc3339_opts(SecondsFormat::Secs, true))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({ "jobs": jobs, "problems": problems.len() }))
}

#[derive(Deserialize)]
pub struct JobsQuery {
    /// `YYYY-MM`, in the owner's zone.
    month: String,
}

/// GET /api/calendar/jobs?month=YYYY-MM
///
/// The scheduled jobs' fires across the month the events route would read
/// (`month_window`), for the page's *Scheduled jobs* layer. Read from the
/// trigger files each time: no provider, no cache. A store that cannot be
/// read answers 200 with an `error`, which the layer says on its toggle;
/// it is not the calendar's failure.
pub async fn job_fires(State(_state): St, Query(q): Query<JobsQuery>) -> Response {
    let month = q.month.clone();
    let read = tokio::task::spawn_blocking(move || {
        let tz = config_tz();
        let (min, max) = month_window(&month, tz).ok_or(None)?;
        let root = mecha_core::trigger::TriggerStore::default_root()
            .map_err(|e| Some(format!("{e:#}")))?;
        read_job_fires(&root, min, max, tz).map_err(Some)
    });
    match read.await {
        Ok(Ok(body)) => Json(body).into_response(),
        Ok(Err(None)) => (
            StatusCode::BAD_REQUEST,
            format!("`month` must be YYYY-MM, got `{}`\n", q.month),
        )
            .into_response(),
        Ok(Err(Some(e))) => Json(json!({ "jobs": [], "problems": 0, "error": e })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    }
}

#[derive(Deserialize)]
pub struct EventsQuery {
    /// `YYYY-MM`, in the owner's zone.
    month: String,
    /// Present (any value) to read live rather than answer from the cache.
    refresh: Option<String>,
}

/// GET /api/calendar/events?month=YYYY-MM[&refresh=1]
///
/// Without `refresh`, the cached month if there is one, else a live read.
/// With it, a live read; one that fails answers 200 with the cached month
/// and a `refresh_error`, and 502 only when there is nothing cached to show.
pub async fn events(State(_state): St, Query(q): Query<EventsQuery>) -> Response {
    let read = tokio::task::spawn_blocking(|| {
        (
            config_tz(),
            // Before the choices, so a change between the two is seen.
            read_set(),
            choices_path().and_then(|p| read_choices(&p)),
        )
    });
    let (tz, read_under, choices) = match read.await {
        Ok(read) => read,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    };
    let skip = skip_args(&choices);
    // Said with every month and never cached with one: the choices are the
    // owner's as they are now, whatever the month's age.
    let answer = move |mut body: Value| {
        match choices {
            Ok(list) => body["choices"] = json!(list),
            Err(e) => body["choices_error"] = json!(e),
        }
        Json(body).into_response()
    };
    let Some((min, max)) = month_window(&q.month, tz) else {
        return (
            StatusCode::BAD_REQUEST,
            format!("`month` must be YYYY-MM, got `{}`\n", q.month),
        )
            .into_response();
    };
    if q.refresh.is_none() {
        if let Some(hit) = cache().get(&q.month, tz).map(|e| e.body(&q.month)) {
            return answer(hit);
        }
    }
    let _reading = READING.lock().await;
    // Another request's read may have landed while this one waited.
    if let Some(hit) = cache()
        .get(&q.month, tz)
        .filter(|e| {
            answered_after_the_wait(q.refresh.is_some(), (Utc::now() - e.read_at).num_seconds())
        })
        .map(|e| e.body(&q.month))
    {
        return answer(hit);
    }
    let (time_min, time_max) = (stamp(min), stamp(max));
    match read_live(&time_min, &time_max, &skip).await {
        Ok((accounts, unskipped)) => {
            let mut cache = cache();
            let accounts = match cache.get(&q.month, tz) {
                Some(prior) => carry_forward(prior, accounts),
                None => accounts,
            };
            let entry = Entry {
                read_at: Utc::now(),
                zone: tz,
                time_min,
                time_max,
                accounts,
            };
            let mut body = entry.body(&q.month);
            match unskipped {
                // Not cached: the month holds calendars the owner left out,
                // and the cached copy would be answered without saying so.
                Some(why) => body["skip_error"] = json!(why),
                None if read_set() == read_under => cache.put(&q.month, entry),
                None => {}
            }
            answer(body)
        }
        Err(e) => match cache().get(&q.month, tz).map(|e| e.body(&q.month)) {
            Some(mut hit) => {
                hit["refresh_error"] = json!(e);
                answer(hit)
            }
            None => (StatusCode::BAD_GATEWAY, format!("{e}\n")).into_response(),
        },
    }
}

#[derive(Deserialize)]
pub struct ChoiceBody {
    account: String,
    id: String,
    /// `shown`, `hidden` or `excluded`.
    state: String,
}

/// POST /api/calendar/choice — what the owner chose for one calendar, and
/// the file's one writer. Answers with the list as it now stands. A list
/// that cannot be read is not written over: the answer says why, and the
/// file is the owner's to mend or remove.
///
/// A change into or out of `excluded` changes what a read asks the
/// providers for, so every cached month is dropped: a month read while a
/// calendar was left out has no rows for it to show.
pub async fn set_choice(State(_state): St, Json(body): Json<ChoiceBody>) -> Response {
    let named = |f: &str| !f.is_empty() && f.len() <= CHOICE_FIELD_MAX && !f.contains('\0');
    if !named(&body.account) || !named(&body.id) {
        return (
            StatusCode::BAD_REQUEST,
            "`account` and `id` name one calendar\n",
        )
            .into_response();
    }
    if ![SHOWN, HIDDEN, EXCLUDED].contains(&body.state.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            format!(
                "`state` is shown, hidden or excluded, got `{}`\n",
                body.state
            ),
        )
            .into_response();
    }
    let done = tokio::task::spawn_blocking(move || {
        let _one = CHOOSING.lock().unwrap_or_else(|e| e.into_inner());
        let path = choices_path()?;
        let before = read_choices(&path)?;
        let was_excluded = before
            .iter()
            .any(|c| c.account == body.account && c.id == body.id && c.excluded());
        let list = with_choice(before, &body.account, &body.id, &body.state)?;
        write_choices(&path, &list).map_err(|e| format!("{}: {e}", path.display()))?;
        if was_excluded != (body.state == EXCLUDED) {
            // Counted first: a read that lands after the clear sees the
            // count moved and does not put its month back.
            READ_SET.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            cache().months.clear();
        }
        Ok::<_, String>(list)
    })
    .await;
    match done {
        Ok(Ok(list)) => Json(json!({ "choices": list })).into_response(),
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the choice could not be kept, so it is unchanged: {e}\n"),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    }
}

/// The owner's edits as made from the page, one line each
/// (`calendar-edits.jsonl` in the mecha home, 0600): when, which act, which
/// event on which calendar, and whether guests were told. Never a title or
/// a time of the event's: it answers "what changed this event", not what
/// the event is.
const EDITS_FILE: &str = "calendar-edits.jsonl";

/// The longest request the page may send: a title, a description and a
/// location, with room to spare. A child's stdin is not a place to pour.
const EDIT_MAX: usize = 64 * 1024;

/// One line of `EDITS_FILE` for a write the provider accepted.
fn edit_record(at: DateTime<Utc>, request: &Value, answer: &Value) -> Value {
    let mut record = json!({
        "at": stamp(at),
        "op": request["op"],
        "account": request["account"],
        "calendar_id": request["calendar_id"],
        // A create's id is the provider's, from the answer.
        "event_id": match request["event_id"].as_str() {
            Some(id) => json!(id),
            None => answer["event"]["event_id"].clone(),
        },
        "notify": request["notify"].as_bool().unwrap_or(true),
    });
    // How far it reached, when it was more than the one event.
    if request["scope"] == "following" {
        record["scope"] = json!("following");
    }
    // The new series was not made (`mecha_mail::series::half_done`): the
    // old one was put back as it was, or is ended with nothing in its
    // place, which is the one write most worth finding.
    if answer["warning"].is_string() {
        let mark = match answer["put_back"].as_bool() {
            Some(true) => "put_back",
            _ => "ended_only",
        };
        record[mark] = json!(true);
    }
    // How many guests the list it sent named; never who.
    if let Some(list) = request["attendees"].as_array() {
        record["guests"] = json!(list.len());
    }
    record
}

fn append_edit(path: &std::path::Path, record: &Value) -> std::io::Result<()> {
    let mut open = std::fs::OpenOptions::new();
    open.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    std::io::Write::write_all(&mut open.open(path)?, format!("{record}\n").as_bytes())
}

/// The request as `mecha-mail event` is given it: the page's fields, with
/// the zone its wall-clock times are in set here from `[agent] timezone`.
/// The page does not get to say what zone the owner is in.
fn edit_request(mut body: Value, zone: Tz) -> Result<Value, String> {
    let Some(fields) = body.as_object_mut() else {
        return Err("the request is one event's fields".into());
    };
    fields.insert("timezone".into(), json!(zone.name()));
    Ok(body)
}

/// `POST /api/calendar/event`: the owner's own create, change or delete of
/// one event (`CALENDAR-DESIGN.md` §3.4). Body: `mecha_mail`'s `OwnerEdit`
/// as JSON, without `timezone`.
///
/// **The owner's door, and no tool's**: nothing wraps this route, as
/// nothing wraps the outbox's approve. The write goes to the provider
/// through `mecha-mail event`. It may name guests, who are invited at once:
/// the owner's own page is the review (`CALENDAR-DESIGN.md` §6, C10). A
/// model's invitation is still drafted through the outbox.
///
/// Every cached month is dropped after a write the provider accepted, since
/// an event may have moved between months, and the answer says whether the
/// edit was recorded. A write the provider accepted is never reported as
/// failed because the record could not be kept.
pub async fn write_event(State(_state): St, Json(body): Json<Value>) -> Response {
    let zone = match tokio::task::spawn_blocking(config_tz).await {
        Ok(zone) => zone,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    };
    let request = match edit_request(body, zone) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("{e}\n")).into_response(),
    };
    let bytes = request.to_string().into_bytes();
    if bytes.len() > EDIT_MAX {
        return (StatusCode::PAYLOAD_TOO_LARGE, "the event is too long\n").into_response();
    }
    // Not killed if the request goes away: a write half made is worse than
    // one finished that nobody is waiting for.
    let done = super::factory::run(
        "mecha-mail",
        &["event".as_ref()],
        Some(bytes),
        super::factory::Child::Publish,
    )
    .await;
    let text = match done {
        Ok(text) => text,
        Err(e) => {
            // A `mecha-mail` from before this verb refuses it as clap does.
            let said = format!("{e:#}");
            let said = if said.contains("unrecognized subcommand") {
                format!(
                    "the installed mecha-mail has no `event` command, which changing a calendar \
                     needs: install mecha-mail from the same build as mecha ({said})"
                )
            } else {
                said
            };
            return (StatusCode::BAD_GATEWAY, format!("{said}\n")).into_response();
        }
    };
    // From here the provider has the change, whatever else goes wrong.
    READ_SET.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    cache().months.clear();
    let mut answer = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({}));
    let record = edit_record(Utc::now(), &request, &answer);
    let kept = tokio::task::spawn_blocking(move || {
        let path = mecha_core::work::mecha_home()
            .map_err(|e| format!("{e:#}"))?
            .join(EDITS_FILE);
        append_edit(&path, &record).map_err(|e| format!("{EDITS_FILE}: {e}"))
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    if let Err(e) = kept {
        answer["record_error"] = json!(e);
    }
    Json(answer).into_response()
}

#[cfg(test)]
pub(super) fn forget_all() {
    cache().months.clear();
}

/// Every cached read made `secs` older, so a test can ask for a refresh
/// without waiting out `FRESH_SECS`.
#[cfg(test)]
pub(super) fn age_all(secs: i64) {
    for e in cache().months.values_mut() {
        e.read_at -= Duration::seconds(secs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::America::New_York;

    #[test]
    fn the_jobs_read_keeps_enabled_jobs_and_counts_a_file_that_does_not_load() {
        use mecha_core::trigger::{Trigger, TriggerStore};
        let utc = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        let (min, max) = (utc("2031-05-05T04:00:00Z"), utc("2031-05-08T04:00:00Z"));
        let dir = std::env::temp_dir().join(format!("mecha-cal-jobs-{}", uuid::Uuid::new_v4()));
        let root = dir.join("triggers");
        // No store is no jobs, and the read does not make one.
        let none = read_job_fires(&root, min, max, New_York).unwrap();
        assert_eq!(none, json!({ "jobs": [], "problems": 0 }));
        assert!(!root.exists());

        let store = TriggerStore::open(&root).unwrap();
        let job = |name: &str, cron: &str| {
            Trigger::new(
                name,
                mecha_core::cron::Schedule::parse(cron).unwrap(),
                "a prompt nobody is shown",
            )
        };
        let mut brief = job("brief", "30 7 * * *");
        brief.description = Some("Morning brief".into());
        store.save(&brief, false).unwrap();
        let mut off = job("off", "0 9 * * *");
        off.enabled = false;
        store.save(&off, false).unwrap();
        store.save(&job("sweep", "* * * * *"), false).unwrap();
        std::fs::write(root.join("broken.toml"), "schedule = [").unwrap();

        let read = read_job_fires(&root, min, max, New_York).unwrap();
        assert_eq!(read["problems"], 1);
        let jobs = read["jobs"].as_array().unwrap();
        let names: Vec<&str> = jobs.iter().map(|j| j["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            ["brief", "sweep"],
            "a job that is off has no fires to draw"
        );
        assert_eq!(jobs[0]["description"], "Morning brief");
        assert_eq!(jobs[0]["dense"], false);
        assert_eq!(jobs[0]["fires"].as_array().unwrap().len(), 3);
        assert_eq!(jobs[0]["fires"][0], "2031-05-05T11:30:00Z");
        assert_eq!(jobs[1]["dense"], true);
        assert_eq!(jobs[1]["fires"].as_array().unwrap().len(), 0);
        assert!(
            !read.to_string().contains("nobody is shown"),
            "never a prompt"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_jobs_fires_are_the_windows_own_and_a_dense_job_has_none() {
        let utc = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        let (min, max) = (utc("2031-05-05T04:00:00Z"), utc("2031-05-08T04:00:00Z"));
        // 07:30 on weekdays, in the owner's zone: three mornings, each at
        // 11:30Z, and none from the days either side.
        let mornings = mecha_core::cron::Schedule::parse("30 7 * * 1-5").unwrap();
        let fires = fires_in(&mornings, New_York, min, max, 10).unwrap();
        assert_eq!(
            fires,
            [
                utc("2031-05-05T11:30:00Z"),
                utc("2031-05-06T11:30:00Z"),
                utc("2031-05-07T11:30:00Z")
            ]
        );
        // A fire on the window's first second is in it; one on its last is not.
        let midnight = mecha_core::cron::Schedule::parse("0 0 * * *").unwrap();
        let at_edge = fires_in(&midnight, New_York, min, max, 10).unwrap();
        assert_eq!(at_edge.first(), Some(&min));
        assert_eq!(at_edge.len(), 3);
        // More than the cap is none at all, never the first few.
        let often = mecha_core::cron::Schedule::parse("*/5 * * * *").unwrap();
        assert_eq!(fires_in(&often, New_York, min, max, 120), None);
        assert_eq!(
            fires_in(&mornings, New_York, min, max, 3).map(|f| f.len()),
            Some(3)
        );
        assert_eq!(fires_in(&mornings, New_York, min, max, 2), None);
    }

    fn entry(read_at: &str, accounts: Value) -> Entry {
        Entry {
            read_at: DateTime::parse_from_rfc3339(read_at).unwrap().to_utc(),
            zone: New_York,
            time_min: String::new(),
            time_max: String::new(),
            accounts: accounts.as_array().cloned().unwrap(),
        }
    }

    #[test]
    fn a_month_window_is_the_owners_month_padded_a_week() {
        // December in New York starts at 05:00Z; a week before is still EST.
        let (min, max) = month_window("2026-12", New_York).unwrap();
        assert_eq!(stamp(min), "2026-11-24T05:00:00Z");
        // The year turns, and the far pad is a week into January.
        assert_eq!(stamp(max), "2027-01-08T05:00:00Z");
        // March's window spans the spring change: EST before, EDT after.
        let (min, max) = month_window("2026-03", New_York).unwrap();
        assert_eq!(stamp(min), "2026-02-22T05:00:00Z");
        assert_eq!(stamp(max), "2026-04-08T04:00:00Z");
    }

    #[test]
    fn a_month_is_written_one_way_or_refused() {
        for bad in ["2026-1", "2026-13", "2026-12-01", "december", ""] {
            assert!(month_window(bad, New_York).is_none(), "{bad}");
        }
    }

    #[test]
    fn midnight_that_a_clock_change_skips_is_the_first_moment_after() {
        // Sao Paulo's 2018 spring change skipped 00:00 on 4 November.
        let day = NaiveDate::from_ymd_opt(2018, 11, 4).unwrap();
        let t = local_midnight(day, chrono_tz::America::Sao_Paulo).unwrap();
        assert_eq!(stamp(t), "2018-11-04T03:00:00Z");
    }

    #[test]
    fn an_account_that_fails_keeps_what_the_last_read_had() {
        let prior = entry(
            "2026-12-11T10:00:00Z",
            json!([{"account": "work", "calendars": [{"id": "c", "events": [{"event_id": "e"}]}]}]),
        );
        let fresh = vec![json!({"account": "work", "calendars": [], "error": "token revoked"})];
        let out = carry_forward(&prior, fresh);
        assert_eq!(out[0]["error"], "token revoked");
        assert_eq!(out[0]["calendars"][0]["events"][0]["event_id"], "e");
        assert_eq!(out[0]["stale_since"], "2026-12-11T10:00:00Z");

        // A second failed read, an hour on: the rows are still from 10:00.
        let prior = entry("2026-12-11T11:00:00Z", json!(out));
        let again = carry_forward(
            &prior,
            vec![json!({"account": "work", "calendars": [], "error": "token revoked"})],
        );
        assert_eq!(again[0]["stale_since"], "2026-12-11T10:00:00Z");
    }

    #[test]
    fn a_calendar_that_fails_keeps_its_events_and_the_rest_are_new() {
        let prior = entry(
            "2026-12-11T10:00:00Z",
            json!([{"account": "work", "calendars": [
                {"id": "a", "events": [{"event_id": "old-a"}]},
                {"id": "b", "events": [{"event_id": "old-b"}]},
            ]}]),
        );
        let fresh = vec![json!({"account": "work", "calendars": [
            {"id": "a", "error": "503"},
            {"id": "b", "events": [{"event_id": "new-b"}]},
            {"id": "c", "error": "403"},
        ]})];
        let out = carry_forward(&prior, fresh);
        let cals = out[0]["calendars"].as_array().unwrap();
        assert_eq!(cals[0]["events"][0]["event_id"], "old-a");
        assert_eq!(cals[0]["stale_since"], "2026-12-11T10:00:00Z");
        assert_eq!(cals[0]["error"], "503");
        assert_eq!(cals[1]["events"][0]["event_id"], "new-b");
        assert!(cals[1].get("stale_since").is_none());
        // Never read: an error and nothing to draw, not an empty week.
        assert!(cals[2].get("events").is_none());
        assert!(out[0].get("stale_since").is_none());
    }

    #[test]
    fn an_account_never_read_has_nothing_carried() {
        let prior = entry("2026-12-11T10:00:00Z", json!([]));
        let out = carry_forward(
            &prior,
            vec![json!({"account": "home", "calendars": [], "error": "down"})],
        );
        assert_eq!(out[0]["calendars"], json!([]));
        assert!(out[0].get("stale_since").is_none());
    }

    #[test]
    fn the_cache_holds_a_year_and_drops_the_read_longest_ago() {
        let mut cache = Cache::default();
        for m in 1..=13 {
            let month = format!("2026-{m:02}");
            // Read in order, a minute apart: January is the oldest.
            cache.put(
                &month,
                entry(&format!("2026-12-11T10:{m:02}:00Z"), json!([])),
            );
        }
        assert_eq!(cache.months.len(), MONTHS_KEPT);
        assert!(cache.get("2026-01", New_York).is_none());
        assert!(cache.get("2026-13", New_York).is_some());
    }

    fn choice(account: &str, id: &str, state: &str) -> Choice {
        Choice {
            account: account.into(),
            id: id.into(),
            state: state.into(),
        }
    }

    #[test]
    fn a_choice_is_one_calendar_of_one_account_and_shown_takes_it_back() {
        let list = with_choice(Vec::new(), "work", "c", HIDDEN).unwrap();
        // Chosen twice is one entry, and the later word is the one kept.
        let list = with_choice(list, "work", "c", EXCLUDED).unwrap();
        assert_eq!(list, vec![choice("work", "c", EXCLUDED)]);
        // The same id on another account is another calendar.
        let list = with_choice(list, "home", "c", HIDDEN).unwrap();
        let list = with_choice(list, "work", "c", SHOWN).unwrap();
        assert_eq!(list, vec![choice("home", "c", HIDDEN)]);
        // Showing one that never had a choice changes nothing.
        assert_eq!(with_choice(list.clone(), "work", "z", SHOWN).unwrap(), list);
    }

    #[test]
    fn the_choices_are_bounded_and_one_can_still_be_changed_at_the_bound() {
        let full: Vec<Choice> = (0..CHOICES_MAX)
            .map(|n| choice("a", &n.to_string(), HIDDEN))
            .collect();
        assert!(with_choice(full.clone(), "a", "one more", HIDDEN).is_err());
        assert_eq!(
            with_choice(full.clone(), "a", "3", EXCLUDED).unwrap().len(),
            CHOICES_MAX
        );
        assert_eq!(
            with_choice(full, "a", "3", SHOWN).unwrap().len(),
            CHOICES_MAX - 1
        );
    }

    #[test]
    fn an_edit_is_recorded_without_a_title_and_the_zone_is_the_servers() {
        let asked = json!({"op": "create", "account": "work", "calendar_id": "c",
            "title": "Lunch", "timezone": "Pacific/Auckland", "notify": true});
        let request = edit_request(asked, New_York).unwrap();
        assert_eq!(request["timezone"], "America/New_York");
        assert!(edit_request(json!(["not", "fields"]), New_York).is_err());

        let at = DateTime::parse_from_rfc3339("2031-05-06T12:00:00Z")
            .unwrap()
            .to_utc();
        let answer = json!({"op": "create", "event": {"event_id": "new1", "title": "Lunch"}});
        let record = edit_record(at, &request, &answer);
        assert_eq!(
            record,
            json!({"at": "2031-05-06T12:00:00Z", "op": "create", "account": "work",
                "calendar_id": "c", "event_id": "new1", "notify": true})
        );
        assert!(!record.to_string().contains("Lunch"));
        // Guests are a count on the line, never who.
        let mut invited = request.clone();
        invited["attendees"] = json!(["wen@lab.example.edu", "ito@example.org"]);
        let line = edit_record(at, &invited, &answer);
        assert_eq!(line["guests"], 2);
        assert!(!line.to_string().contains("example"));
        // A change or a delete is recorded under the id it named.
        let gone = json!({"op": "delete", "account": "work", "calendar_id": "c", "event_id": "e9"});
        assert_eq!(
            edit_record(at, &gone, &json!({"op": "delete"}))["event_id"],
            "e9"
        );
        // How far it reached, and whether a series was ended with nothing
        // made in its place, are on the line; a one-event edit has neither.
        assert!(edit_record(at, &gone, &json!({})).get("scope").is_none());
        let mut onward = gone.clone();
        onward["scope"] = json!("following");
        let half = edit_record(at, &onward, &json!({"op": "update", "warning": "gone"}));
        assert_eq!(half["scope"], "following");
        assert_eq!(half["ended_only"], true);
        let back = edit_record(
            at,
            &onward,
            &json!({"op": "update", "warning": "put back", "put_back": true}),
        );
        assert_eq!(back["put_back"], true);
        assert!(back.get("ended_only").is_none());
        assert!(edit_record(at, &onward, &json!({}))
            .get("ended_only")
            .is_none());

        let dir = std::env::temp_dir().join(format!("mecha-cal-edits-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(EDITS_FILE);
        append_edit(&path, &record).unwrap();
        append_edit(&path, &record).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn choices_that_cannot_be_read_are_said_and_skip_nothing() {
        let dir = std::env::temp_dir().join(format!("mecha-cal-choices-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(CHOICES_FILE);
        // No file: every calendar shown, and nothing wrong.
        assert_eq!(read_choices(&path).unwrap(), Vec::new());
        let list = vec![choice("work", "c", EXCLUDED), choice("work", "d", HIDDEN)];
        write_choices(&path, &list).unwrap();
        assert_eq!(read_choices(&path).unwrap(), list);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // A file edited past the bound is unreadable, not an argument list.
        let many: Vec<Choice> = (0..=CHOICES_MAX)
            .map(|n| choice("a", &n.to_string(), EXCLUDED))
            .collect();
        std::fs::write(&path, serde_json::to_string(&many).unwrap()).unwrap();
        assert!(read_choices(&path).unwrap_err().contains("more than"));
        // So is one with a field no argument could carry.
        for bad in [
            choice("a", "", HIDDEN),
            choice("a", &"x".repeat(CHOICE_FIELD_MAX + 1), HIDDEN),
            choice("a\0b", "c", HIDDEN),
        ] {
            std::fs::write(&path, serde_json::to_string(&vec![bad]).unwrap()).unwrap();
            assert!(read_choices(&path).unwrap_err().contains("entry 1"));
        }
        write_choices(&path, &list).unwrap();
        // A file left at the old fixed temp name, or a link planted there,
        // is neither written through nor what the choices file becomes.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let decoy = dir.join("decoy");
            std::fs::write(&decoy, "untouched").unwrap();
            let old_tmp = path.with_extension("json.tmp");
            std::os::unix::fs::symlink(&decoy, &old_tmp).unwrap();
            write_choices(&path, &list).unwrap();
            assert_eq!(std::fs::read_to_string(&decoy).unwrap(), "untouched");
            let meta = std::fs::symlink_metadata(&path).unwrap();
            assert!(meta.file_type().is_file());
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            // And a write leaves no temp file of its own behind.
            let left: Vec<_> = std::fs::read_dir(&dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".tmp") && n != "calendar-choices.json.tmp")
                .collect();
            assert!(left.is_empty(), "{left:?}");
        }
        // An older mecha-mail's refusal of the flag is said as what it is,
        // and only when the flag was sent.
        // (The router test drives clap's real three lines through `run`.)
        let refusal = "error: unexpected argument '--skip' found".to_string();
        let args = skip_args(&Ok(list.clone()));
        assert!(skew_hint(&refusal, &args).unwrap().contains("same build"));
        assert_eq!(skew_hint(&refusal, &[]), None);
        assert_eq!(skew_hint("the provider is down", &args), None);
        // Only an excluded calendar is left unread; a hidden one is read.
        assert_eq!(skip_args(&Ok(list)), ["--skip", "work", "c"]);
        std::fs::write(&path, "{ not a list").unwrap();
        let unread = read_choices(&path);
        // Named by its whole path: the page is where this is read.
        assert!(unread
            .as_ref()
            .unwrap_err()
            .contains(&path.display().to_string()));
        assert!(skip_args(&unread).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_word_this_build_does_not_know_is_not_excluded() {
        // A later build's state: read, kept in the list, and still read.
        let list: Vec<Choice> =
            serde_json::from_str(r#"[{"account":"work","id":"c","state":"dimmed"}]"#).unwrap();
        assert!(!list[0].excluded());
        assert!(skip_args(&Ok(list)).is_empty());
    }

    #[test]
    fn a_request_that_waited_reads_again_only_for_a_refresh_grown_old() {
        // A plain ask takes the month the read it waited on left, at any age.
        assert!(answered_after_the_wait(false, 0));
        assert!(answered_after_the_wait(false, FRESH_SECS + 30));
        // A refresh takes a read made while it waited, and no older one.
        assert!(answered_after_the_wait(true, FRESH_SECS - 1));
        assert!(!answered_after_the_wait(true, FRESH_SECS));
    }

    #[test]
    fn a_month_cut_in_another_zone_is_a_miss() {
        let mut cache = Cache::default();
        cache.put("2026-12", entry("2026-12-11T10:00:00Z", json!([])));
        assert!(cache.get("2026-12", New_York).is_some());
        assert!(cache.get("2026-12", chrono_tz::Europe::London).is_none());
    }
}
