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

/// One live read: the child's JSON, or why there is none. The child's
/// refusal is passed on as it wrote it — "no accounts configured" is the
/// owner's next step, and "failed" is not.
async fn read_live(time_min: &str, time_max: &str) -> Result<Vec<Value>, String> {
    let text = super::factory::run(
        "mecha-mail",
        &[
            "events".as_ref(),
            "--from".as_ref(),
            time_min.as_ref(),
            "--to".as_ref(),
            time_max.as_ref(),
        ],
        None,
        super::factory::Child::Read,
    )
    .await
    .map_err(|e| format!("{e:#}"))?;
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v["accounts"].as_array().cloned())
        .ok_or_else(|| "`mecha-mail events` did not answer with accounts".to_string())
}

fn config_tz() -> Tz {
    mecha_core::config::Config::load_global()
        .ok()
        .and_then(|c| c.agent.timezone())
        .unwrap_or(chrono_tz::UTC)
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
    let tz = match tokio::task::spawn_blocking(config_tz).await {
        Ok(tz) => tz,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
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
            return Json(hit).into_response();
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
        return Json(hit).into_response();
    }
    let (time_min, time_max) = (stamp(min), stamp(max));
    match read_live(&time_min, &time_max).await {
        Ok(accounts) => {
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
            let body = entry.body(&q.month);
            cache.put(&q.month, entry);
            Json(body).into_response()
        }
        Err(e) => match cache().get(&q.month, tz).map(|e| e.body(&q.month)) {
            Some(mut hit) => {
                hit["refresh_error"] = json!(e);
                Json(hit).into_response()
            }
            None => (StatusCode::BAD_GATEWAY, format!("{e}\n")).into_response(),
        },
    }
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
