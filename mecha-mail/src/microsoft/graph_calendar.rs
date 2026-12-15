//! Outlook calendar over Microsoft Graph. The rule that matters most:
//!
//! **`calendarView`, not `/events` with a `start/dateTime` filter.** Querying
//! `/events` and filtering on start time returns recurring *series masters*
//! only — so a weekly standup created in 2020 falls outside any 2026 window
//! and **vanishes from the results entirely**, while an event whose master
//! starts inside the window appears once instead of N times. `calendarView`
//! expands occurrences server-side over the window, which is what "what's on
//! my calendar this week" actually means, and it removes any need to convert
//! RRULEs by hand.
//!
//! Deliberately absent: a delta/sync-token branch (`/events` never returns a
//! deltaLink, so it would be dead code), and `account_id` on the constructor.

use serde_json::{json, Value};

use crate::http::send_with_retry;
use crate::microsoft::graph_mail::urlencode;
use crate::types::{Every, MailError, Repeat};

const GRAPH: &str = "https://graph.microsoft.com/v1.0";

#[derive(Debug, Clone, serde::Serialize)]
pub struct Calendar {
    pub id: String,
    pub name: String,
    pub is_primary: bool,
    pub can_edit: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CalendarEvent {
    pub event_id: String,
    pub calendar_id: String,
    pub title: String,
    pub description: Option<String>,
    pub start_time: String,
    pub end_time: String,
    pub location: Option<String>,
    pub status: String,
    pub attendees: Vec<String>,
    pub organizer: Option<String>,
    pub is_all_day: bool,
    pub html_link: Option<String>,
    /// The series an occurrence or an exception belongs to
    /// (`seriesMasterId`). See the Google twin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CreateEventRequest {
    pub title: String,
    pub description: Option<String>,
    pub start_time: String,
    pub end_time: String,
    pub location: Option<String>,
    pub attendees: Vec<String>,
    pub all_day: bool,
    pub timezone: Option<String>,
    /// `sensitivity: private`: hidden from a delegate unless the delegate
    /// was granted "view private items"; full mailbox access is not
    /// filtered by it. See the Google twin.
    pub private: bool,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateEventRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub location: Option<String>,
    pub attendees: Option<Vec<String>>,
    pub all_day: Option<bool>,
    pub timezone: Option<String>,
}

pub struct OutlookCalendarProvider {
    access_token: String,
    client: reqwest::Client,
}

impl OutlookCalendarProvider {
    pub fn new(access_token: String) -> Self {
        Self {
            access_token,
            client: crate::http::client(),
        }
    }

    async fn get_json(&self, url: &str) -> Result<Value, MailError> {
        let resp = send_with_retry(self.client.get(url).bearer_auth(&self.access_token)).await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            return Err(MailError::ApiError {
                status,
                message: super::auth::humanize_aadsts(&body),
            });
        }
        resp.json::<Value>().await.map_err(MailError::from)
    }

    /// One event as Graph holds it, by id: an occurrence's place in its
    /// series, or a series' master with its rule (`crate::series`).
    pub async fn event_raw(&self, event_id: &str) -> Result<Value, MailError> {
        self.get_json(&format!("{GRAPH}/me/events/{}", urlencode(event_id)))
            .await
    }

    /// `event_raw`, with its times in `zone` as Graph names zones
    /// (`Prefer: outlook.timezone`). Graph answers in UTC for a name it
    /// does not know, so the caller checks the zone on what comes back.
    pub async fn event_raw_in(&self, event_id: &str, zone: &str) -> Result<Value, MailError> {
        let url = format!("{GRAPH}/me/events/{}", urlencode(event_id));
        let request = self
            .client
            .get(url)
            .bearer_auth(&self.access_token)
            .header("Prefer", format!("outlook.timezone=\"{zone}\""));
        let resp = send_with_retry(request).await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            return Err(MailError::ApiError {
                status,
                message: super::auth::humanize_aadsts(&body),
            });
        }
        resp.json::<Value>().await.map_err(MailError::from)
    }

    /// A patch of exactly `body`.
    pub async fn patch_raw(&self, event_id: &str, body: &Value) -> Result<Value, MailError> {
        let url = format!("{GRAPH}/me/events/{}", urlencode(event_id));
        self.sent(self.client.patch(url).json(body)).await
    }

    /// A new event of exactly `body`.
    pub async fn insert_raw(
        &self,
        calendar_id: &str,
        body: &Value,
    ) -> Result<CalendarEvent, MailError> {
        let url = if calendar_id.is_empty() || calendar_id == "primary" {
            format!("{GRAPH}/me/events")
        } else {
            format!("{GRAPH}/me/calendars/{}/events", urlencode(calendar_id))
        };
        let made = self.sent(self.client.post(url).json(body)).await?;
        Ok(parse_event(&made, calendar_id))
    }

    /// `patch_raw`, read back as the event it left.
    pub async fn patch_event(
        &self,
        calendar_id: &str,
        event_id: &str,
        body: &Value,
    ) -> Result<CalendarEvent, MailError> {
        let left = self.patch_raw(event_id, body).await?;
        Ok(parse_event(&left, calendar_id))
    }

    async fn sent(&self, request: reqwest::RequestBuilder) -> Result<Value, MailError> {
        let resp = send_with_retry(request.bearer_auth(&self.access_token)).await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            return Err(MailError::ApiError {
                status,
                message: super::auth::humanize_aadsts(&body),
            });
        }
        resp.json::<Value>().await.map_err(MailError::from)
    }

    /// Every calendar, including read-only ones. Filtering out
    /// `canEdit == false` would hide subscribed calendars entirely; the role
    /// is reported instead so the model knows where a write could go.
    pub async fn list_calendars(&self) -> Result<Vec<Calendar>, MailError> {
        let json = self.get_json(&format!("{GRAPH}/me/calendars")).await?;
        Ok(json["value"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|item| Calendar {
                        id: item["id"].as_str().unwrap_or_default().to_string(),
                        name: item["name"].as_str().unwrap_or_default().to_string(),
                        is_primary: item["isDefaultCalendar"].as_bool().unwrap_or(false),
                        can_edit: item["canEdit"].as_bool().unwrap_or(false),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Events in a window, with recurring series expanded into occurrences.
    pub async fn list_events(
        &self,
        calendar_id: &str,
        start: &str,
        end: &str,
    ) -> Result<Vec<CalendarEvent>, MailError> {
        let base = if calendar_id.is_empty() || calendar_id == "primary" {
            format!("{GRAPH}/me/calendarView")
        } else {
            format!(
                "{GRAPH}/me/calendars/{}/calendarView",
                urlencode(calendar_id)
            )
        };

        let mut url = format!(
            "{base}?startDateTime={}&endDateTime={}&$orderby=start/dateTime&$top=100",
            urlencode(start),
            urlencode(end)
        );
        let mut events = Vec::new();
        loop {
            let json = self.get_json(&url).await?;
            for item in json["value"].as_array().cloned().unwrap_or_default() {
                events.push(parse_event(&item, calendar_id));
            }
            match json["@odata.nextLink"].as_str() {
                Some(next) => url = next.to_string(),
                None => break,
            }
        }
        Ok(events)
    }

    pub async fn create_event(
        &self,
        calendar_id: &str,
        event: &CreateEventRequest,
    ) -> Result<CalendarEvent, MailError> {
        self.create_event_repeating(calendar_id, event, None).await
    }

    /// `create_event`, as a series when `repeat` says how.
    pub async fn create_event_repeating(
        &self,
        calendar_id: &str,
        event: &CreateEventRequest,
        repeat: Option<&Repeat>,
    ) -> Result<CalendarEvent, MailError> {
        let mut body = create_body(event);
        if let Some(repeat) = repeat {
            let date = &event.start_time[..event.start_time.len().min(10)];
            let start = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| {
                MailError::ApiError {
                    status: 400,
                    message: format!("a repeating event needs a start day, got `{date}`"),
                }
            })?;
            body["recurrence"] = recurrence(repeat, start);
        }

        let url = if calendar_id.is_empty() || calendar_id == "primary" {
            format!("{GRAPH}/me/events")
        } else {
            format!("{GRAPH}/me/calendars/{}/events", urlencode(calendar_id))
        };
        let resp = send_with_retry(
            self.client
                .post(&url)
                .bearer_auth(&self.access_token)
                .json(&body),
        )
        .await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(MailError::ApiError {
                status,
                message: super::auth::humanize_aadsts(&text),
            });
        }
        Ok(parse_event(&resp.json::<Value>().await?, calendar_id))
    }

    pub async fn update_event(
        &self,
        event_id: &str,
        event: &UpdateEventRequest,
    ) -> Result<CalendarEvent, MailError> {
        let body = update_body(event);

        let resp = send_with_retry(
            self.client
                .patch(format!("{GRAPH}/me/events/{}", urlencode(event_id)))
                .bearer_auth(&self.access_token)
                .json(&body),
        )
        .await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(MailError::ApiError {
                status,
                message: super::auth::humanize_aadsts(&text),
            });
        }
        Ok(parse_event(&resp.json::<Value>().await?, ""))
    }

    /// Busy intervals from `getSchedule` — `(start, end)` stamp pairs in
    /// UTC, no event details. `getSchedule` refuses a window over 62 days,
    /// so a longer span is chunked and the chunks are queried in sequence.
    /// It also wants a mailbox address (it is a query *about* schedules,
    /// even one's own), which is why the caller must pass one.
    pub async fn freebusy(
        &self,
        address: &str,
        time_min: &str,
        time_max: &str,
    ) -> Result<Vec<(String, String)>, MailError> {
        let parse = |raw: &str| {
            crate::freebusy::parse_stamp(raw).ok_or_else(|| {
                MailError::InvalidInput(format!("not an RFC 3339 timestamp: `{raw}`"))
            })
        };
        let (start, end) = (parse(time_min)?, parse(time_max)?);

        let mut busy = Vec::new();
        for (from, to) in crate::freebusy::chunk_windows(start, end, 62) {
            let body = json!({
                "schedules": [address],
                "startTime": {
                    "dateTime": from.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    "timeZone": "UTC"
                },
                "endTime": {
                    "dateTime": to.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    "timeZone": "UTC"
                },
            });
            let resp = send_with_retry(
                self.client
                    .post(format!("{GRAPH}/me/calendar/getSchedule"))
                    .bearer_auth(&self.access_token)
                    .json(&body),
            )
            .await?;
            if !resp.status().is_success() {
                let status = resp.status().as_u16();
                let text = resp.text().await.unwrap_or_default();
                return Err(MailError::ApiError {
                    status,
                    message: super::auth::humanize_aadsts(&text),
                });
            }
            busy.extend(parse_schedule_items(&resp.json::<Value>().await?)?);
        }
        Ok(busy)
    }

    pub async fn delete_event(&self, event_id: &str) -> Result<(), MailError> {
        let resp = send_with_retry(
            self.client
                .delete(format!("{GRAPH}/me/events/{}", urlencode(event_id)))
                .bearer_auth(&self.access_token),
        )
        .await?;
        let status = resp.status().as_u16();
        // 404 means it is already gone, which is the outcome asked for.
        if resp.status().is_success() || status == 404 {
            return Ok(());
        }
        let text = resp.text().await.unwrap_or_default();
        Err(MailError::ApiError {
            status,
            message: super::auth::humanize_aadsts(&text),
        })
    }
}

/// Busy pairs out of a getSchedule response. Everything that is not free
/// counts as busy — `tentative`, `oof` and `workingElsewhere` all block a
/// booking slot, because "probably in a meeting" is not a time to offer
/// strangers. Graph states the zone beside the stamp rather than inside it;
/// we only ever ask in UTC, so a `Z` is appended — and an answer in any
/// other zone is an error rather than a stamp the caller would silently
/// drop, because a dropped busy interval reads as free time. A per-schedule
/// `error` surfaces for the same reason: an unreadable calendar is not a
/// free one.
fn parse_schedule_items(body: &Value) -> Result<Vec<(String, String)>, MailError> {
    let Some(schedule) = body["value"].as_array().and_then(|v| v.first()) else {
        return Err(MailError::ParseError(
            "getSchedule answered with no schedule".into(),
        ));
    };
    if let Some(err) = schedule.get("error").filter(|e| !e.is_null()) {
        let message = err["message"]
            .as_str()
            .unwrap_or("unreadable schedule")
            .to_string();
        return Err(MailError::ApiError {
            status: 200,
            message: format!("getSchedule reported: {message}"),
        });
    }
    let stamp = |item: &Value, side: &str| -> Result<String, MailError> {
        let dt = item[side]["dateTime"]
            .as_str()
            .ok_or_else(|| MailError::ParseError(format!("scheduleItem missing {side} time")))?;
        match item[side]["timeZone"].as_str() {
            Some("UTC") | None => Ok(format!("{dt}Z")),
            Some(tz) => Err(MailError::ParseError(format!(
                "getSchedule answered in `{tz}` though UTC was requested"
            ))),
        }
    };
    schedule["scheduleItems"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|i| i["status"].as_str() != Some("free"))
                .map(|i| Ok((stamp(i, "start")?, stamp(i, "end")?)))
                .collect()
        })
        .unwrap_or_else(|| Ok(Vec::new()))
}

/// Graph wants `{dateTime, timeZone}`; all-day events want midnight local.
/// The JSON body of an event patch: only what the request names. Pure, so
/// what a change sends is testable without a network.
///
/// `isAllDay` goes with the times. Graph holds it apart from them, and a
/// patch of midnight-to-midnight times without it left a timed event a
/// 24-hour block, while timed stamps on an event still marked all-day were
/// refused. It is sent only with a time, because an all-day event's times
/// must be midnight and a flag alone cannot make them so.
pub(crate) fn update_body(event: &UpdateEventRequest) -> Value {
    let all_day = event.all_day.unwrap_or(false);
    let tz = event.timezone.as_deref().unwrap_or("UTC");
    let mut body = json!({});
    if let Some(t) = &event.title {
        body["subject"] = json!(t);
    }
    if let Some(d) = &event.description {
        body["body"] = json!({"contentType": "text", "content": d});
    }
    if let Some(l) = &event.location {
        body["location"] = json!({"displayName": l});
    }
    if let Some(s) = &event.start_time {
        body["start"] = graph_time(s, all_day, tz);
    }
    if let Some(e) = &event.end_time {
        body["end"] = graph_time(e, all_day, tz);
    }
    if event.all_day.is_some() && (event.start_time.is_some() || event.end_time.is_some()) {
        body["isAllDay"] = json!(all_day);
    }
    if let Some(a) = &event.attendees {
        body["attendees"] = json!(a
            .iter()
            .map(|x| json!({"emailAddress": {"address": x}, "type": "required"}))
            .collect::<Vec<_>>());
    }
    body
}

/// The rule of a series as Graph takes it. Graph has no rule that leaves
/// the day unsaid, so each is spelled from the event's own start: its day
/// of the week, of the month, or its day and month. The range begins on the
/// start, as Graph requires, and its `endDate` is inclusive. No
/// `recurrenceTimeZone`: left out, the event's own zone is used.
pub(crate) fn recurrence(repeat: &Repeat, start: chrono::NaiveDate) -> Value {
    use chrono::Datelike;
    const DAYS: [&str; 7] = [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ];
    let weekly = |days: &[&str]| json!({"type": "weekly", "interval": 1, "daysOfWeek": days, "firstDayOfWeek": "sunday"});
    let pattern = match repeat.every {
        Every::Daily => json!({"type": "daily", "interval": 1}),
        Every::Weekdays => weekly(&DAYS[..5]),
        Every::Weekly => weekly(&[DAYS[start.weekday().num_days_from_monday() as usize]]),
        Every::Monthly => {
            json!({"type": "absoluteMonthly", "interval": 1, "dayOfMonth": start.day()})
        }
        Every::Yearly => {
            json!({"type": "absoluteYearly", "interval": 1, "dayOfMonth": start.day(), "month": start.month()})
        }
    };
    let from = start.format("%Y-%m-%d").to_string();
    let range = match repeat.until {
        Some(until) => {
            json!({"type": "endDate", "startDate": from, "endDate": until.format("%Y-%m-%d").to_string()})
        }
        None => json!({"type": "noEnd", "startDate": from}),
    };
    json!({"pattern": pattern, "range": range})
}

fn graph_time(stamp: &str, all_day: bool, tz: &str) -> Value {
    if all_day {
        let date = &stamp[..stamp.len().min(10)];
        json!({"dateTime": format!("{date}T00:00:00"), "timeZone": tz})
    } else {
        json!({"dateTime": stamp, "timeZone": tz})
    }
}

fn parse_event(item: &Value, calendar_id: &str) -> CalendarEvent {
    let attendees = item["attendees"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a["emailAddress"]["address"].as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    // Each end carries its own zone; using the start's for both is wrong
    // across a DST boundary.
    let stamp = |side: &str| -> String {
        let dt = item[side]["dateTime"].as_str().unwrap_or_default();
        match item[side]["timeZone"].as_str() {
            Some("UTC") => format!("{dt}Z"),
            Some(tz) => format!("{dt} {tz}"),
            None => dt.to_string(),
        }
    };

    let status = if item["isCancelled"].as_bool().unwrap_or(false) {
        "cancelled".to_string()
    } else {
        item["showAs"].as_str().unwrap_or("busy").to_string()
    };

    CalendarEvent {
        event_id: item["id"].as_str().unwrap_or_default().to_string(),
        calendar_id: calendar_id.to_string(),
        title: match item["subject"].as_str() {
            Some(s) if !s.trim().is_empty() => s.to_string(),
            _ => "(No title)".to_string(),
        },
        description: item["bodyPreview"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(String::from),
        start_time: stamp("start"),
        end_time: stamp("end"),
        location: item["location"]["displayName"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(String::from),
        status,
        attendees,
        organizer: item["organizer"]["emailAddress"]["address"]
            .as_str()
            .map(String::from),
        is_all_day: item["isAllDay"].as_bool().unwrap_or(false),
        html_link: item["webLink"].as_str().map(String::from),
        series_id: item["seriesMasterId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(String::from),
    }
}

/// The JSON body of an event create. Pure, so what a hold sends is testable:
/// no `attendees` key unless there are attendees — Graph mails every one —
/// and `sensitivity: private` when the request is private.
pub(crate) fn create_body(event: &CreateEventRequest) -> Value {
    let tz = event.timezone.as_deref().unwrap_or("UTC");
    let mut body = json!({
        "subject": event.title,
        "isAllDay": event.all_day,
        "start": graph_time(&event.start_time, event.all_day, tz),
        "end": graph_time(&event.end_time, event.all_day, tz),
    });
    if let Some(desc) = &event.description {
        body["body"] = json!({"contentType": "text", "content": desc});
    }
    if let Some(loc) = &event.location {
        body["location"] = json!({"displayName": loc});
    }
    if !event.attendees.is_empty() {
        body["attendees"] = json!(event
            .attendees
            .iter()
            .map(|a| json!({"emailAddress": {"address": a}, "type": "required"}))
            .collect::<Vec<_>>());
    }
    if event.private {
        body["sensitivity"] = json!("private");
    }
    body
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_rule_names_the_starts_own_day_and_begins_on_it() {
        use super::*;
        let day = |y, m, d| chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap();
        // 6 May 2031 is a Tuesday.
        let start = day(2031, 5, 6);
        let of = |every, until| recurrence(&Repeat { every, until }, start);
        let weekly = of(Every::Weekly, None);
        assert_eq!(weekly["pattern"]["daysOfWeek"], json!(["tuesday"]));
        assert_eq!(weekly["pattern"]["firstDayOfWeek"], "sunday");
        assert_eq!(
            weekly["range"],
            json!({"type": "noEnd", "startDate": "2031-05-06"})
        );
        assert_eq!(
            of(Every::Weekdays, None)["pattern"]["daysOfWeek"],
            json!(["monday", "tuesday", "wednesday", "thursday", "friday"])
        );
        assert_eq!(
            of(Every::Daily, None)["pattern"],
            json!({"type": "daily", "interval": 1})
        );
        assert_eq!(
            of(Every::Monthly, None)["pattern"],
            json!({"type": "absoluteMonthly", "interval": 1, "dayOfMonth": 6})
        );
        let yearly = of(Every::Yearly, Some(day(2035, 5, 6)));
        assert_eq!(
            yearly["pattern"],
            json!({"type": "absoluteYearly", "interval": 1, "dayOfMonth": 6, "month": 5})
        );
        assert_eq!(
            yearly["range"],
            json!({"type": "endDate", "startDate": "2031-05-06", "endDate": "2035-05-06"})
        );
    }

    #[test]
    fn a_patch_says_all_day_with_its_times_and_nothing_it_was_not_asked() {
        let ask =
            |all_day: Option<bool>, start: Option<&str>, end: Option<&str>| UpdateEventRequest {
                title: None,
                description: None,
                start_time: start.map(String::from),
                end_time: end.map(String::from),
                location: None,
                attendees: None,
                all_day,
                timezone: Some("America/New_York".into()),
            };
        // Timed to all day: the flag rides with midnight stamps.
        let to_days = update_body(&ask(Some(true), Some("2031-05-06"), Some("2031-05-07")));
        assert_eq!(to_days["isAllDay"], true);
        assert_eq!(to_days["start"]["dateTime"], "2031-05-06T00:00:00");
        // All day to timed: the flag is cleared with the new times.
        let to_timed = update_body(&ask(
            Some(false),
            Some("2031-05-06T09:00:00"),
            Some("2031-05-06T10:00:00"),
        ));
        assert_eq!(to_timed["isAllDay"], false);
        // No time, no flag; and a retitle touches neither.
        assert!(update_body(&ask(Some(true), None, None))
            .get("isAllDay")
            .is_none());
        let mut retitle = ask(None, None, None);
        retitle.title = Some("Later".into());
        assert_eq!(update_body(&retitle), json!({"subject": "Later"}));
    }

    /// What a hold sends: nobody invited, details private. The provider
    /// half of `docs/PROVENANCE-DESIGN.md` §2's guard.
    #[test]
    fn a_private_request_with_no_attendees_invites_nobody_and_hides_its_details() {
        let hold = CreateEventRequest {
            title: "Focus".into(),
            description: Some("draft the aims".into()),
            start_time: "2026-09-25T09:00:00-04:00".into(),
            end_time: "2026-09-25T10:00:00-04:00".into(),
            location: None,
            attendees: Vec::new(),
            all_day: false,
            timezone: Some("America/New_York".into()),
            private: true,
        };
        let body = create_body(&hold);
        assert!(body.get("attendees").is_none(), "{body}");
        assert_eq!(body["sensitivity"], "private");

        let open = CreateEventRequest {
            private: false,
            ..hold
        };
        assert!(create_body(&open).get("sensitivity").is_none());
    }
    use super::*;
    use serde_json::json;

    #[test]
    fn an_event_parses_with_its_own_zone_per_side() {
        let item = json!({
            "id": "ev1", "subject": "Lab meeting",
            "start": {"dateTime": "2026-08-06T15:00:00.0000000", "timeZone": "UTC"},
            "end": {"dateTime": "2026-08-06T16:00:00.0000000", "timeZone": "UTC"},
            "attendees": [{"emailAddress": {"address": "priya@example.edu"}}],
            "organizer": {"emailAddress": {"address": "robin@example.edu"}},
            "isAllDay": false, "showAs": "busy",
            "webLink": "https://outlook.office.com/x"
        });
        let e = parse_event(&item, "primary");
        assert_eq!(e.title, "Lab meeting");
        assert!(e.start_time.ends_with('Z'));
        assert_eq!(e.attendees, vec!["priya@example.edu"]);
        assert_eq!(e.status, "busy");

        let cancelled = json!({"id": "e2", "subject": "", "isCancelled": true});
        let e = parse_event(&cancelled, "");
        assert_eq!(e.status, "cancelled");
        assert_eq!(
            e.title, "(No title)",
            "an empty subject must not render blank"
        );
    }

    #[test]
    fn schedule_items_yield_busy_pairs_and_skip_free() {
        let body = json!({"value": [{
            "scheduleId": "me@example.edu",
            "scheduleItems": [
                {"status": "busy",
                 "start": {"dateTime": "2026-08-10T14:00:00.0000000", "timeZone": "UTC"},
                 "end":   {"dateTime": "2026-08-10T15:00:00.0000000", "timeZone": "UTC"}},
                {"status": "free",
                 "start": {"dateTime": "2026-08-10T15:00:00.0000000", "timeZone": "UTC"},
                 "end":   {"dateTime": "2026-08-10T16:00:00.0000000", "timeZone": "UTC"}},
                {"status": "tentative",
                 "start": {"dateTime": "2026-08-11T09:00:00.0000000", "timeZone": "UTC"},
                 "end":   {"dateTime": "2026-08-11T10:00:00.0000000", "timeZone": "UTC"}}
            ]
        }]});
        let busy = parse_schedule_items(&body).unwrap();
        assert_eq!(busy.len(), 2, "free is skipped, tentative blocks");
        assert!(
            busy[0].0.ends_with('Z'),
            "UTC stamps gain their Z: {}",
            busy[0].0
        );
        assert!(crate::freebusy::parse_stamp(&busy[0].0).is_some());
    }

    /// An unreadable schedule (or a zone we did not ask for) must be an
    /// error — a dropped busy interval reads as free time.
    #[test]
    fn schedule_errors_and_foreign_zones_are_errors_not_free_time() {
        let errored = json!({"value": [{
            "scheduleId": "me@example.edu",
            "error": {"message": "mailbox not found", "responseCode": "ErrorMailRecipientNotFound"}
        }]});
        let err = parse_schedule_items(&errored).unwrap_err();
        assert!(err.to_string().contains("mailbox not found"), "{err}");

        let foreign = json!({"value": [{
            "scheduleItems": [{"status": "busy",
                "start": {"dateTime": "2026-08-10T10:00:00.0000000", "timeZone": "Eastern Standard Time"},
                "end":   {"dateTime": "2026-08-10T11:00:00.0000000", "timeZone": "Eastern Standard Time"}}]
        }]});
        let err = parse_schedule_items(&foreign).unwrap_err();
        assert!(err.to_string().contains("Eastern Standard Time"), "{err}");

        let empty = json!({"value": []});
        assert!(parse_schedule_items(&empty).is_err());
    }

    #[test]
    fn all_day_events_start_at_local_midnight() {
        let t = graph_time("2026-08-10T09:30:00", true, "America/New_York");
        assert_eq!(t["dateTime"], "2026-08-10T00:00:00");
        let timed = graph_time("2026-08-10T09:30:00", false, "America/New_York");
        assert_eq!(timed["dateTime"], "2026-08-10T09:30:00");
        // Safe on short input, where a fixed slice would panic.
        assert_eq!(graph_time("2026", true, "UTC")["dateTime"], "2026T00:00:00");
    }
}
