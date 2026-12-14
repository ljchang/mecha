//! A change to *this and all following* of a repeating event, as the pure
//! half of it: what to send, worked out from what the provider said.
//!
//! Neither provider has one call for it (`CALENDAR-DESIGN.md` §3.4). The
//! series is cut short before the occurrence, and for a change a new series
//! is made from the occurrence on. Everything here reads the provider's own
//! JSON for the occurrence and for its master, so nothing about the series
//! is taken on the page's word; `unified::MailTools::owner_event_write`
//! makes the calls.
//!
//! What is refused, in words, before anything is written:
//!
//! - a series that ends after a set number of times, since the count left
//!   for the new series is not something either answer states;
//! - a change that moves the occurrence to another day, or between all-day
//!   and timed, since the rule names its days and its last day in the form
//!   the series began with.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde_json::{json, Value};

/// Where an occurrence sits in its series.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub master_id: String,
    pub original: Original,
}

/// The start the rule gave an occurrence, whatever it was moved to since.
#[derive(Debug, Clone, PartialEq)]
pub enum Original {
    Timed(DateTime<Utc>),
    Day(NaiveDate),
}

impl Original {
    /// The day it falls on in `zone`.
    pub fn day(&self, zone: chrono_tz::Tz) -> NaiveDate {
        match self {
            Self::Timed(at) => at.with_timezone(&zone).date_naive(),
            Self::Day(day) => *day,
        }
    }
}

/// What the owner changed. Times move together or not at all.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    pub title: Option<String>,
    pub description: Option<String>,
    pub location: Option<String>,
    /// `(start, end, all_day)`: wall-clock stamps in `zone`, or dates.
    pub times: Option<(String, String, bool)>,
}

const NOT_A_SERIES: &str = "this event is not one of a series";
const COUNTED: &str = "this series ends after a set number of times, so changing it from one \
                       occurrence onward is done in the provider's own calendar";
const OTHER_DAY: &str = "a change to this and all following keeps the occurrence's day: move \
                         the day on this one only, or in the provider's own calendar";
const OTHER_KIND: &str = "a change to this and all following cannot turn an all-day event into \
                          a timed one or back";

fn stamp(value: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

fn day(value: &Value) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.as_str()?, "%Y-%m-%d").ok()
}

fn copy(from: &Value, to: &mut Value, keys: &[&str]) {
    for key in keys {
        if !from[*key].is_null() {
            to[*key] = from[*key].clone();
        }
    }
}

/// The day a changed start names, checked against the occurrence's.
fn same_day(start: &str, on: NaiveDate) -> Result<(), String> {
    match NaiveDate::parse_from_str(start.get(..10).unwrap_or_default(), "%Y-%m-%d") {
        Ok(day) if day == on => Ok(()),
        _ => Err(OTHER_DAY.into()),
    }
}

/// Whether a change leaves the occurrence on its day `on`; one with no
/// change of time does.
pub fn keeps_day(changes: &Changes, on: NaiveDate) -> Result<(), String> {
    match &changes.times {
        Some((start, _, _)) => same_day(start, on),
        None => Ok(()),
    }
}

const MOVED: &str = "this occurrence was moved to another day than its series gives it, so a \
                     change is made to this one only";

const OTHER_ZONE: &str = "this series is kept in another time zone, where this occurrence is on \
                          another day, so a change from it on is made in the provider's own calendar";

/// Whether the occurrence is on one day for the owner (`on`) and for the
/// series (`there`, `graph_range_day`). A new Graph series carries the old
/// pattern, whose weekday or day of the month was counted in the old
/// series' zone, into a range counted in the owner's: where the two days
/// differ the new series would skip the occurrence it was made for.
pub fn graph_one_day(on: NaiveDate, there: NaiveDate) -> Result<(), String> {
    if on == there {
        Ok(())
    } else {
        Err(OTHER_ZONE.into())
    }
}

/// Whether the occurrence is still on the day its series gives it. One
/// moved to another day is refused a change from it on: the series is
/// cut where the rule had it and the new one would begin where it was
/// moved to, and the two days must be one. `Err` too when its start
/// cannot be read.
pub fn google_on_its_day(
    occurrence: &Value,
    original: &Original,
    zone: chrono_tz::Tz,
) -> Result<(), String> {
    let start = &occurrence["start"];
    let now = stamp(&start["dateTime"])
        .map(Original::Timed)
        .or_else(|| day(&start["date"]).map(Original::Day));
    match now {
        Some(now) if now.day(zone) == original.day(zone) => Ok(()),
        _ => Err(MOVED.into()),
    }
}

/// Graph's twin, against `graph_day`.
pub fn graph_on_its_day(
    master: &Value,
    occurrence: &Value,
    on: NaiveDate,
    zone: chrono_tz::Tz,
) -> Result<(), String> {
    let start = &occurrence["start"];
    let now = graph_stamp(start).filter(|_| start["timeZone"] == "UTC");
    let now = match now {
        Some(at) if master["isAllDay"].as_bool().unwrap_or(false) => Some(at.date()),
        Some(at) => Some(at.and_utc().with_timezone(&zone).date_naive()),
        None => None,
    };
    match now {
        Some(now) if now == on => Ok(()),
        _ => Err(MOVED.into()),
    }
}

/// Whether a change leaves the event the kind it was, all-day or timed.
/// Asked before the first occurrence is told from the rest, so the whole
/// series is refused the flip as one of its later occurrences is.
pub fn keeps_kind(changes: &Changes, was_all_day: bool) -> Result<(), String> {
    match &changes.times {
        Some((_, _, all_day)) if *all_day != was_all_day => Err(OTHER_KIND.into()),
        _ => Ok(()),
    }
}

/// What to say when the series was cut short and the new one was refused
/// (`why`): whether the old rule could be put back decides which of two
/// very different things happened.
pub fn half_done(why: &str, put_back: bool) -> String {
    if put_back {
        format!(
            "the change was not made ({why}). The series was put back as it was, though any \
             one-off change to a later occurrence is lost and guests may have been told"
        )
    } else {
        format!(
            "the series was ended before this occurrence and the new one could not be made \
             ({why}): the following occurrences are gone, and putting the series back failed too"
        )
    }
}

// ---------------------------------------------------------------- Google

/// An occurrence's place, from `events.get` on its own id.
pub fn google_place(occurrence: &Value) -> Result<Place, String> {
    let master_id = occurrence["recurringEventId"]
        .as_str()
        .ok_or(NOT_A_SERIES)?
        .to_string();
    let at = &occurrence["originalStartTime"];
    let original = stamp(&at["dateTime"])
        .map(Original::Timed)
        .or_else(|| day(&at["date"]).map(Original::Day))
        .ok_or("the occurrence does not say where in its series it is")?;
    Ok(Place {
        master_id,
        original,
    })
}

/// Whether the occurrence is the series' first: then *this and all
/// following* is the whole series, and the master itself is the target.
pub fn google_is_first(master: &Value, original: &Original) -> bool {
    match original {
        Original::Timed(at) => stamp(&master["start"]["dateTime"]) == Some(*at),
        Original::Day(on) => day(&master["start"]["date"]) == Some(*on),
    }
}

fn rules(master: &Value) -> Result<Vec<&str>, String> {
    let lines: Vec<&str> = master["recurrence"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if lines.iter().any(|l| l.starts_with("RRULE:")) {
        Ok(lines)
    } else {
        Err("the series has no rule to cut short".into())
    }
}

/// The master's `recurrence` cut short before the occurrence: each rule's
/// `COUNT` or `UNTIL` gives way to an `UNTIL` one second (one day, for an
/// all-day series) before the occurrence's original start. `UNTIL` is
/// inclusive, so that is the last moment that is not the occurrence. Lines
/// that are not rules are kept as they are.
pub fn google_cut(master: &Value, original: &Original) -> Result<Vec<String>, String> {
    let until = match original {
        Original::Timed(at) => (*at - Duration::seconds(1))
            .format("%Y%m%dT%H%M%SZ")
            .to_string(),
        Original::Day(on) => (*on - Duration::days(1)).format("%Y%m%d").to_string(),
    };
    Ok(rules(master)?
        .into_iter()
        .map(|line| match line.strip_prefix("RRULE:") {
            None => line.to_string(),
            Some(rule) => {
                let mut parts: Vec<&str> = rule
                    .split(';')
                    .filter(|p| {
                        let p = p.to_ascii_uppercase();
                        !p.is_empty() && !p.starts_with("UNTIL=") && !p.starts_with("COUNT=")
                    })
                    .collect();
                let until = format!("UNTIL={until}");
                parts.push(&until);
                format!("RRULE:{}", parts.join(";"))
            }
        })
        .collect())
}

/// The new series, from the occurrence on: the master's own fields with
/// the owner's changes over them, the occurrence's times unless they were
/// changed, and the master's rules. Exceptions the old series had after
/// this point are not carried: the new series is a new event.
pub fn google_following(
    master: &Value,
    occurrence: &Value,
    changes: &Changes,
    zone: &str,
) -> Result<Value, String> {
    let kept: Vec<&str> = rules(master)?
        .into_iter()
        .filter(|l| l.starts_with("RRULE:"))
        .collect();
    if kept
        .iter()
        .any(|l| l.to_ascii_uppercase().contains("COUNT="))
    {
        return Err(COUNTED.into());
    }
    let was_all_day = occurrence["start"]["date"].is_string();
    let (start, end) = match &changes.times {
        Some((start, end, all_day)) => {
            if *all_day != was_all_day {
                return Err(OTHER_KIND.into());
            }
            let tz: chrono_tz::Tz = zone.parse().map_err(|_| "not an IANA zone".to_string())?;
            let on = match stamp(&occurrence["start"]["dateTime"]) {
                Some(at) => at.with_timezone(&tz).date_naive(),
                None => day(&occurrence["start"]["date"])
                    .ok_or("the occurrence does not say when it starts")?,
            };
            same_day(start, on)?;
            // The rule is counted in the series' own zone (its weekday, its
            // day of the month, its change of clocks), so the owner's new
            // times are said in that zone, and must leave the occurrence
            // on its day there.
            let there = master["start"]["timeZone"]
                .as_str()
                .filter(|named| *named != zone)
                .and_then(|named| Some((named, named.parse::<chrono_tz::Tz>().ok()?)));
            match there {
                _ if *all_day => (json!({"date": start}), json!({"date": end})),
                None => (
                    json!({"dateTime": start, "timeZone": zone}),
                    json!({"dateTime": end, "timeZone": zone}),
                ),
                Some((named, there)) => {
                    use chrono::TimeZone as _;
                    let said = |stamp: &str| {
                        let wall = stamp
                            .get(..19)
                            .and_then(|s| {
                                chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok()
                            })
                            .ok_or("a time is written 2031-05-20T09:00:00")?;
                        tz.from_local_datetime(&wall)
                            .earliest()
                            .map(|at| at.with_timezone(&there).naive_local())
                            .ok_or_else(|| "that time does not exist on that day".to_string())
                    };
                    let (from, to) = (said(start)?, said(end)?);
                    let was = stamp(&occurrence["originalStartTime"]["dateTime"])
                        .or_else(|| stamp(&occurrence["start"]["dateTime"]))
                        .map(|at| at.with_timezone(&there).date_naive());
                    if was != Some(from.date()) {
                        return Err(OTHER_ZONE.into());
                    }
                    let write = |at: chrono::NaiveDateTime| json!({"dateTime": at.format("%Y-%m-%dT%H:%M:%S").to_string(), "timeZone": named});
                    (write(from), write(to))
                }
            }
        }
        None => {
            // A series is expanded in one zone, which an occurrence's own
            // times do not always repeat.
            let mut ends = [occurrence["start"].clone(), occurrence["end"].clone()];
            for (bound, key) in ends.iter_mut().zip(["start", "end"]) {
                if bound["dateTime"].is_string() && !bound["timeZone"].is_string() {
                    bound["timeZone"] = match master[key]["timeZone"].as_str() {
                        Some(named) => json!(named),
                        None => json!(zone),
                    };
                }
            }
            let [start, end] = ends;
            (start, end)
        }
    };
    let mut body = json!({});
    copy(
        master,
        &mut body,
        &[
            "summary",
            "description",
            "location",
            "reminders",
            "visibility",
            "transparency",
            "colorId",
            "guestsCanModify",
            "guestsCanInviteOthers",
            "guestsCanSeeOtherGuests",
        ],
    );
    // Who is invited, not what each answered to the old series.
    if let Some(guests) = master["attendees"].as_array() {
        let guests: Vec<Value> = guests
            .iter()
            .filter(|g| g["email"].is_string())
            .map(|g| {
                let mut guest = json!({"email": g["email"]});
                copy(g, &mut guest, &["displayName", "optional"]);
                guest
            })
            .collect();
        if !guests.is_empty() {
            body["attendees"] = json!(guests);
        }
    }
    if let Some(title) = &changes.title {
        body["summary"] = json!(title);
    }
    if let Some(notes) = &changes.description {
        body["description"] = json!(notes);
    }
    if let Some(place) = &changes.location {
        body["location"] = json!(place);
    }
    body["start"] = start;
    body["end"] = end;
    body["recurrence"] = json!(kept);
    Ok(body)
}

// ----------------------------------------------------------------- Graph

/// An occurrence's place, from a get of its own id. `originalStart` is the
/// rule's start for it in UTC, on an occurrence and on an exception alike.
pub fn graph_place(occurrence: &Value) -> Result<Place, String> {
    let master_id = occurrence["seriesMasterId"]
        .as_str()
        .ok_or(NOT_A_SERIES)?
        .to_string();
    let original = stamp(&occurrence["originalStart"])
        .map(Original::Timed)
        .ok_or("the occurrence does not say where in its series it is")?;
    Ok(Place {
        master_id,
        original,
    })
}

/// The occurrence's day as the owner sees it. An all-day event's start is
/// a midnight with no zone of its own, so its day is read off the stamp as
/// written; a timed one's is its day in `zone`.
pub fn graph_day(master: &Value, original: &Original, zone: chrono_tz::Tz) -> NaiveDate {
    match original {
        Original::Timed(at) if master["isAllDay"].as_bool().unwrap_or(false) => at.date_naive(),
        other => other.day(zone),
    }
}

/// The name of the series' own zone when the occurrence's day there
/// cannot be worked out here: a timed series whose `recurrenceTimeZone`
/// (or, with none, the zone it was made in) is a name only Outlook knows.
/// The caller reads the master again in that zone
/// (`OutlookCalendarProvider::event_raw_in`) for `graph_range_day`.
pub fn graph_foreign_zone(master: &Value) -> Option<String> {
    if master["isAllDay"].as_bool().unwrap_or(false) {
        return None;
    }
    let name = master["recurrence"]["range"]["recurrenceTimeZone"]
        .as_str()
        .filter(|z| !z.is_empty())
        .or_else(|| master["originalStartTimeZone"].as_str())?;
    if name.parse::<chrono_tz::Tz>().is_ok() {
        return None;
    }
    // It rides in a header: nothing but a plain name is sent.
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || " ._-+()/:".contains(c))
        .then(|| name.to_string())
}

fn graph_stamp(time: &Value) -> Option<chrono::NaiveDateTime> {
    chrono::NaiveDateTime::parse_from_str(
        time["dateTime"].as_str()?.get(..19)?,
        "%Y-%m-%dT%H:%M:%S",
    )
    .ok()
}

/// The occurrence's day as the series' own range counts days, which is in
/// the series' `recurrenceTimeZone` and not the owner's: across a midnight
/// between the two, the owner's day would cut the series a day off.
///
/// An IANA zone is read directly. Any other is a name only Outlook knows,
/// and then `local` is the master as Graph gives it in that zone
/// (`graph_foreign_zone`): its start there is the wall-clock time every
/// occurrence keeps, and against the master's UTC start it gives the
/// zone's offset at the first occurrence. This occurrence is at that wall
/// time on the day that puts it within two hours of the same offset,
/// which is as far as a zone's clocks move between seasons. `Err` when
/// that cannot be read, rather than a guess at where to cut.
pub fn graph_range_day(
    master: &Value,
    local: Option<&Value>,
    original: &Original,
) -> Result<NaiveDate, String> {
    const UNREAD: &str = "the series does not say which day this occurrence is in its own time \
                          zone, so it is changed in the provider's own calendar";
    let at = match original {
        Original::Timed(at) => *at,
        Original::Day(day) => return Ok(*day),
    };
    if master["isAllDay"].as_bool().unwrap_or(false) {
        return Ok(at.date_naive());
    }
    let named = master["recurrence"]["range"]["recurrenceTimeZone"]
        .as_str()
        .filter(|z| !z.is_empty())
        .or_else(|| master["originalStartTimeZone"].as_str());
    if let Some(zone) = named.and_then(|z| z.parse::<chrono_tz::Tz>().ok()) {
        return Ok(at.with_timezone(&zone).date_naive());
    }
    let local = local.ok_or(UNREAD)?;
    // Graph answers in UTC when it does not know the zone it was asked for.
    if named.is_none() || local["start"]["timeZone"].as_str() != named {
        return Err(UNREAD.into());
    }
    let first_utc = (master["start"]["timeZone"] == "UTC")
        .then(|| graph_stamp(&master["start"]))
        .flatten()
        .ok_or(UNREAD)?;
    let first_there = graph_stamp(&local["start"]).ok_or(UNREAD)?;
    let about = at.naive_utc() + (first_there - first_utc);
    (-1..=1)
        .map(|n| about.date() + chrono::Duration::days(n))
        .find(|day| {
            (day.and_time(first_there.time()) - about)
                .num_minutes()
                .abs()
                <= 120
        })
        .ok_or_else(|| UNREAD.into())
}

/// One bound of an occurrence as the new series takes it. Graph answers a
/// get in UTC, and a series made from UTC times would drift an hour at
/// each clock change, so a timed bound is turned to the wall clock in
/// `zone`; an all-day bound is its date at midnight.
fn graph_bound(bound: &Value, all_day: bool, zone: &str) -> Result<Value, String> {
    let written = bound["dateTime"].as_str().unwrap_or_default();
    if all_day {
        let date = written
            .get(..10)
            .ok_or("the occurrence does not say when it is")?;
        return Ok(json!({"dateTime": format!("{date}T00:00:00"), "timeZone": zone}));
    }
    if bound["timeZone"] != "UTC" {
        return Ok(bound.clone());
    }
    let tz: chrono_tz::Tz = zone.parse().map_err(|_| "not an IANA zone".to_string())?;
    let naive = chrono::NaiveDateTime::parse_from_str(
        written.get(..19).unwrap_or_default(),
        "%Y-%m-%dT%H:%M:%S",
    )
    .map_err(|_| "the occurrence does not say when it is".to_string())?;
    let local = naive.and_utc().with_timezone(&tz).naive_local();
    Ok(json!({"dateTime": local.format("%Y-%m-%dT%H:%M:%S").to_string(), "timeZone": zone}))
}

/// The master's `recurrence` cut short before `on`, the occurrence's day:
/// the same pattern, ending the day before (Graph's `endDate` is
/// inclusive). `None` when that leaves nothing, which is the occurrence
/// being the first: the master itself is then the target.
pub fn graph_cut(master: &Value, on: NaiveDate) -> Result<Option<Value>, String> {
    let rule = &master["recurrence"];
    let from = day(&rule["range"]["startDate"]).ok_or("the series has no rule to cut short")?;
    let last = on - Duration::days(1);
    if last < from {
        return Ok(None);
    }
    let mut cut = rule.clone();
    let mut range = json!({
        "type": "endDate",
        "startDate": rule["range"]["startDate"],
        "endDate": last.format("%Y-%m-%d").to_string(),
    });
    copy(&rule["range"], &mut range, &["recurrenceTimeZone"]);
    cut["range"] = range;
    Ok(Some(cut))
}

/// Graph's twin of `google_following`. `on` is the occurrence's day as
/// the owner sees it, which a change of time must keep. The new range
/// begins on the new start's own day and names no zone of its own, so it
/// is counted in the new event's zone: a range must begin on its event's
/// start, and the old series' zone may put that on another day.
pub fn graph_following(
    master: &Value,
    occurrence: &Value,
    changes: &Changes,
    on: NaiveDate,
    zone: &str,
) -> Result<Value, String> {
    let mut rule = master["recurrence"].clone();
    if !rule["pattern"].is_object() {
        return Err("the series has no rule to carry on".into());
    }
    if rule["range"]["type"] == "numbered" {
        return Err(COUNTED.into());
    }
    let was_all_day = master["isAllDay"].as_bool().unwrap_or(false);
    let (start, end) = match &changes.times {
        Some((start, end, all_day)) => {
            if *all_day != was_all_day {
                return Err(OTHER_KIND.into());
            }
            same_day(start, on)?;
            let at = |stamp: &str| {
                if *all_day {
                    json!({"dateTime": format!("{}T00:00:00", stamp.get(..10).unwrap_or(stamp)), "timeZone": zone})
                } else {
                    json!({"dateTime": stamp, "timeZone": zone})
                }
            };
            (at(start), at(end))
        }
        None => (
            graph_bound(&occurrence["start"], was_all_day, zone)?,
            graph_bound(&occurrence["end"], was_all_day, zone)?,
        ),
    };
    let mut body = json!({});
    copy(
        master,
        &mut body,
        &[
            "subject",
            "isAllDay",
            "sensitivity",
            "showAs",
            "categories",
            "isReminderOn",
            "reminderMinutesBeforeStart",
        ],
    );
    if master["body"]["content"].is_string() {
        body["body"] = json!({
            "contentType": master["body"]["contentType"],
            "content": master["body"]["content"],
        });
    }
    if let Some(name) = master["location"]["displayName"]
        .as_str()
        .filter(|n| !n.is_empty())
    {
        body["location"] = json!({"displayName": name});
    }
    if let Some(guests) = master["attendees"].as_array() {
        let guests: Vec<Value> = guests
            .iter()
            .filter(|g| g["emailAddress"]["address"].is_string())
            .map(|g| json!({"emailAddress": g["emailAddress"], "type": g["type"]}))
            .collect();
        if !guests.is_empty() {
            body["attendees"] = json!(guests);
        }
    }
    if let Some(title) = &changes.title {
        body["subject"] = json!(title);
    }
    if let Some(notes) = &changes.description {
        body["body"] = json!({"contentType": "text", "content": notes});
    }
    if let Some(place) = &changes.location {
        body["location"] = json!({"displayName": place});
    }
    let begins = start["dateTime"]
        .as_str()
        .and_then(|s| s.get(..10))
        .ok_or("the occurrence does not say when it is")?;
    rule["range"]["startDate"] = json!(begins);
    if let Some(range) = rule["range"].as_object_mut() {
        range.remove("recurrenceTimeZone");
    }
    body["start"] = start;
    body["end"] = end;
    body["recurrence"] = rule;
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn google_master() -> Value {
        json!({
            "id": "m1", "summary": "Standup", "location": "Room 2",
            "start": {"dateTime": "2031-05-06T09:00:00-05:00", "timeZone": "America/Chicago"},
            "end": {"dateTime": "2031-05-06T09:30:00-05:00", "timeZone": "America/Chicago"},
            "recurrence": ["RRULE:FREQ=WEEKLY;BYDAY=TU;UNTIL=20311231T045959Z", "EXDATE;TZID=America/Chicago:20310513T090000"],
            "attendees": [
                {"email": "ada@example.org", "responseStatus": "accepted", "displayName": "Ada"},
                {"email": "sam@example.org", "responseStatus": "declined", "optional": true},
            ],
            "etag": "x", "iCalUID": "u", "htmlLink": "h",
        })
    }

    fn google_occurrence() -> Value {
        json!({
            "id": "m1_20310520T140000Z", "recurringEventId": "m1",
            "originalStartTime": {"dateTime": "2031-05-20T09:00:00-05:00", "timeZone": "America/Chicago"},
            "start": {"dateTime": "2031-05-20T09:00:00-05:00"},
            "end": {"dateTime": "2031-05-20T09:30:00-05:00"},
        })
    }

    #[test]
    fn a_google_series_is_cut_one_second_before_the_occurrence() {
        let place = google_place(&google_occurrence()).unwrap();
        assert_eq!(place.master_id, "m1");
        assert!(!google_is_first(&google_master(), &place.original));
        // The old UNTIL goes; what is not a rule stays.
        assert_eq!(
            google_cut(&google_master(), &place.original).unwrap(),
            [
                "RRULE:FREQ=WEEKLY;BYDAY=TU;UNTIL=20310520T135959Z",
                "EXDATE;TZID=America/Chicago:20310513T090000"
            ]
        );
        // A count gives way to the same UNTIL, and an all-day series is
        // cut by the day.
        let mut counted = google_master();
        counted["recurrence"] = json!(["RRULE:FREQ=DAILY;COUNT=10"]);
        assert_eq!(
            google_cut(
                &counted,
                &Original::Day(NaiveDate::from_ymd_opt(2031, 5, 20).unwrap())
            )
            .unwrap(),
            ["RRULE:FREQ=DAILY;UNTIL=20310519"]
        );

        // The first occurrence is the series itself.
        let mut first = google_occurrence();
        first["originalStartTime"]["dateTime"] = json!("2031-05-06T14:00:00Z");
        assert!(google_is_first(
            &google_master(),
            &google_place(&first).unwrap().original
        ));
        // One that is no part of a series, or a master with no rule, is said.
        assert!(google_place(&json!({"id": "e"}))
            .unwrap_err()
            .contains("series"));
        assert!(google_cut(&json!({}), &place.original).is_err());
    }

    #[test]
    fn a_new_google_series_is_the_masters_with_the_owners_changes() {
        let changes = Changes {
            title: Some("Standup, shorter".into()),
            times: Some((
                "2031-05-20T09:15:00".into(),
                "2031-05-20T09:30:00".into(),
                false,
            )),
            ..Changes::default()
        };
        let body = google_following(
            &google_master(),
            &google_occurrence(),
            &changes,
            "America/Chicago",
        )
        .unwrap();
        assert_eq!(body["summary"], "Standup, shorter");
        assert_eq!(body["location"], "Room 2");
        assert_eq!(
            body["start"],
            json!({"dateTime": "2031-05-20T09:15:00", "timeZone": "America/Chicago"})
        );
        // The rule and its own last day carry on; the old exception does not.
        assert_eq!(
            body["recurrence"],
            json!(["RRULE:FREQ=WEEKLY;BYDAY=TU;UNTIL=20311231T045959Z"])
        );
        // Guests are invited again, with no answers carried and no ids.
        assert_eq!(
            body["attendees"],
            json!([{"email": "ada@example.org", "displayName": "Ada"}, {"email": "sam@example.org", "optional": true}])
        );
        for key in ["id", "etag", "iCalUID", "htmlLink"] {
            assert!(body.get(key).is_none(), "{key}");
        }

        // An owner in another zone: the new times are said in the series'
        // zone, where BYDAY=TU is counted. 16:15 in Berlin is 09:15 there.
        let abroad = google_following(
            &google_master(),
            &google_occurrence(),
            &Changes {
                times: Some((
                    "2031-05-20T16:15:00".into(),
                    "2031-05-20T16:45:00".into(),
                    false,
                )),
                ..Changes::default()
            },
            "Europe/Berlin",
        )
        .unwrap();
        assert_eq!(
            abroad["start"],
            json!({"dateTime": "2031-05-20T09:15:00", "timeZone": "America/Chicago"})
        );
        assert_eq!(
            abroad["end"],
            json!({"dateTime": "2031-05-20T09:45:00", "timeZone": "America/Chicago"})
        );
        // A time that is another day there is refused: the rule's Tuesday
        // would no longer be the occurrence's day. 03:00 in Berlin on the
        // 20th is the evening of the 19th in the series' zone.
        let crossed = google_following(
            &google_master(),
            &google_occurrence(),
            &Changes {
                times: Some((
                    "2031-05-20T03:00:00".into(),
                    "2031-05-20T03:30:00".into(),
                    false,
                )),
                ..Changes::default()
            },
            "Europe/Berlin",
        );
        assert!(crossed.unwrap_err().contains("another time zone"));

        // No time changed: the occurrence's own, with the series' zone.
        let kept = google_following(
            &google_master(),
            &google_occurrence(),
            &Changes::default(),
            "UTC",
        )
        .unwrap();
        assert_eq!(
            kept["start"],
            json!({"dateTime": "2031-05-20T09:00:00-05:00", "timeZone": "America/Chicago"})
        );

        // Refused before anything is sent.
        let moved = Changes {
            times: Some((
                "2031-05-21T09:00:00".into(),
                "2031-05-21T09:30:00".into(),
                false,
            )),
            ..Changes::default()
        };
        assert!(google_following(
            &google_master(),
            &google_occurrence(),
            &moved,
            "America/Chicago"
        )
        .unwrap_err()
        .contains("day"));
        let all_day = Changes {
            times: Some(("2031-05-20".into(), "2031-05-21".into(), true)),
            ..Changes::default()
        };
        assert!(google_following(
            &google_master(),
            &google_occurrence(),
            &all_day,
            "America/Chicago"
        )
        .unwrap_err()
        .contains("all-day"));
        let mut counted = google_master();
        counted["recurrence"] = json!(["RRULE:FREQ=WEEKLY;COUNT=8"]);
        assert!(
            google_following(&counted, &google_occurrence(), &Changes::default(), "UTC")
                .unwrap_err()
                .contains("set number")
        );
    }

    fn graph_master() -> Value {
        json!({
            "id": "M", "subject": "Standup", "isAllDay": false,
            "start": {"dateTime": "2031-05-06T13:00:00.0000000", "timeZone": "UTC"},
            "body": {"contentType": "html", "content": "<p>Agenda</p>"},
            "location": {"displayName": "Room 2", "uniqueId": "x"},
            "attendees": [{"emailAddress": {"address": "ada@example.org", "name": "Ada"}, "type": "required", "status": {"response": "accepted"}}],
            "recurrence": {
                "pattern": {"type": "weekly", "interval": 1, "daysOfWeek": ["tuesday"], "firstDayOfWeek": "sunday"},
                "range": {"type": "noEnd", "startDate": "2031-05-06", "endDate": "0001-01-01", "recurrenceTimeZone": "Eastern Standard Time"},
            },
        })
    }

    fn graph_occurrence() -> Value {
        json!({
            "id": "O", "seriesMasterId": "M", "type": "occurrence",
            "originalStart": "2031-05-20T13:00:00Z",
            "start": {"dateTime": "2031-05-20T13:00:00.0000000", "timeZone": "UTC"},
            "end": {"dateTime": "2031-05-20T13:30:00.0000000", "timeZone": "UTC"},
        })
    }

    #[test]
    fn a_graph_series_ends_the_day_before_and_the_new_one_begins_on_the_day() {
        let zone: chrono_tz::Tz = "America/New_York".parse().unwrap();
        let place = graph_place(&graph_occurrence()).unwrap();
        let on = graph_day(&graph_master(), &place.original, zone);
        assert_eq!(on, NaiveDate::from_ymd_opt(2031, 5, 20).unwrap());
        // An all-day occurrence's midnight is its day as written, not the
        // evening before that the owner's zone would make of it.
        let midnight = Original::Timed("2031-05-20T00:00:00Z".parse().unwrap());
        assert_eq!(graph_day(&json!({"isAllDay": true}), &midnight, zone), on);
        assert_eq!(
            graph_day(&json!({"isAllDay": false}), &midnight, zone),
            NaiveDate::from_ymd_opt(2031, 5, 19).unwrap()
        );
        // The series counts its own days. An IANA zone is read directly.
        let late = Original::Timed("2031-05-19T23:00:00Z".parse().unwrap());
        let d = |m, day| NaiveDate::from_ymd_opt(2031, m, day).unwrap();
        let tokyo = json!({"isAllDay": false, "recurrence": {"range": {"recurrenceTimeZone": "Asia/Tokyo"}}});
        assert_eq!(graph_foreign_zone(&tokyo), None);
        assert_eq!(graph_range_day(&tokyo, None, &late), Ok(d(5, 20)));
        // The owner, an ocean away, would have called it the 19th.
        assert_eq!(graph_day(&tokyo, &late, zone), d(5, 19));
        // A name only Outlook knows: the master is read again in it, and
        // the wall time it keeps places an occurrence in either season. A
        // 19:30 series begun in winter (00:30Z the next day)...
        let evening = json!({
            "isAllDay": false,
            "start": {"dateTime": "2031-01-08T00:30:00.0000000", "timeZone": "UTC"},
            "recurrence": {"range": {"type": "noEnd", "startDate": "2031-01-07", "recurrenceTimeZone": "Eastern Standard Time"}},
        });
        assert_eq!(
            graph_foreign_zone(&evening).as_deref(),
            Some("Eastern Standard Time")
        );
        let there = json!({"start": {"dateTime": "2031-01-07T19:30:00.0000000", "timeZone": "Eastern Standard Time"}});
        let timed = |s: &str| Original::Timed(s.parse().unwrap());
        // ...has its July occurrence at 23:30Z the same day,
        assert_eq!(
            graph_range_day(&evening, Some(&there), &timed("2031-07-08T23:30:00Z")),
            Ok(d(7, 8))
        );
        // and its February one at 00:30Z the day after.
        assert_eq!(
            graph_range_day(&evening, Some(&there), &timed("2031-02-05T00:30:00Z")),
            Ok(d(2, 4))
        );
        // Begun in summer, read in winter: the other way round.
        let summer = json!({
            "isAllDay": false,
            "start": {"dateTime": "2031-07-08T23:30:00.0000000", "timeZone": "UTC"},
            "recurrence": {"range": {"recurrenceTimeZone": "Eastern Standard Time"}},
        });
        let there = json!({"start": {"dateTime": "2031-07-08T19:30:00.0000000", "timeZone": "Eastern Standard Time"}});
        assert_eq!(
            graph_range_day(&summer, Some(&there), &timed("2031-12-10T00:30:00Z")),
            Ok(d(12, 9))
        );
        // Not read, or answered in another zone than asked: said, not guessed.
        assert!(graph_range_day(&summer, None, &late).is_err());
        let utc = json!({"start": {"dateTime": "2031-07-08T23:30:00.0000000", "timeZone": "UTC"}});
        assert!(graph_range_day(&summer, Some(&utc), &late).is_err());
        // A name that is more than a name is not sent in a header.
        let odd = json!({"recurrence": {"range": {"recurrenceTimeZone": "x\"\r\ny"}}});
        assert_eq!(graph_foreign_zone(&odd), None);
        assert!(graph_range_day(&odd, None, &late).is_err());
        assert_eq!(
            graph_range_day(&json!({"isAllDay": true}), None, &midnight),
            Ok(on)
        );
        assert_eq!(
            graph_foreign_zone(
                &json!({"isAllDay": true, "originalStartTimeZone": "Tokyo Standard Time"})
            ),
            None
        );
        // The owner's day and the series' day must be one for a new series.
        assert!(graph_one_day(d(5, 20), d(5, 20)).is_ok());
        assert!(graph_one_day(d(5, 21), d(5, 20))
            .unwrap_err()
            .contains("another time zone"));
        assert!(!MOVED.contains("  ") && !OTHER_ZONE.contains("  "));
        // An occurrence moved to another day is changed alone.
        let moved = |start: &str| json!({"start": {"dateTime": start, "timeZone": "UTC"}});
        let tuesday = timed("2031-05-20T13:00:00Z");
        let on_day = graph_day(&graph_master(), &tuesday, zone);
        assert!(graph_on_its_day(
            &graph_master(),
            &moved("2031-05-20T18:00:00.0000000"),
            on_day,
            zone
        )
        .is_ok());
        assert!(graph_on_its_day(
            &graph_master(),
            &moved("2031-05-22T13:00:00.0000000"),
            on_day,
            zone
        )
        .unwrap_err()
        .contains("moved"));
        assert!(graph_on_its_day(&graph_master(), &json!({}), on_day, zone).is_err());
        let g = |start: Value| json!({"start": start});
        assert!(google_on_its_day(
            &g(json!({"dateTime": "2031-05-20T16:00:00-05:00"})),
            &tuesday,
            zone
        )
        .is_ok());
        assert!(google_on_its_day(
            &g(json!({"dateTime": "2031-05-22T09:00:00-05:00"})),
            &tuesday,
            zone
        )
        .is_err());
        let all_day = Original::Day(d(5, 20));
        assert!(google_on_its_day(&g(json!({"date": "2031-05-20"})), &all_day, zone).is_ok());
        assert!(google_on_its_day(&g(json!({"date": "2031-05-21"})), &all_day, zone).is_err());
        // All-day or timed is what it was, for the whole series too.
        let flip = Changes {
            times: Some(("2031-05-20".into(), "2031-05-21".into(), true)),
            ..Changes::default()
        };
        assert!(keeps_kind(&flip, false).is_err());
        assert!(keeps_kind(&flip, true).is_ok());
        assert!(keeps_kind(&Changes::default(), true).is_ok());
        let cut = graph_cut(&graph_master(), on).unwrap().unwrap();
        assert_eq!(cut["pattern"], graph_master()["recurrence"]["pattern"]);
        assert_eq!(
            cut["range"],
            json!({"type": "endDate", "startDate": "2031-05-06", "endDate": "2031-05-19", "recurrenceTimeZone": "Eastern Standard Time"})
        );
        // The first occurrence leaves nothing before it.
        assert_eq!(
            graph_cut(
                &graph_master(),
                NaiveDate::from_ymd_opt(2031, 5, 6).unwrap()
            )
            .unwrap(),
            None
        );

        let changes = Changes {
            location: Some("Room 5".into()),
            ..Changes::default()
        };
        let body = graph_following(
            &graph_master(),
            &graph_occurrence(),
            &changes,
            on,
            "America/New_York",
        )
        .unwrap();
        assert_eq!(body["subject"], "Standup");
        assert_eq!(body["location"], json!({"displayName": "Room 5"}));
        // The whole body, not a preview of it, and who was invited.
        assert_eq!(
            body["body"],
            json!({"contentType": "html", "content": "<p>Agenda</p>"})
        );
        assert_eq!(
            body["attendees"],
            json!([{"emailAddress": {"address": "ada@example.org", "name": "Ada"}, "type": "required"}])
        );
        assert_eq!(body["recurrence"]["range"]["startDate"], "2031-05-20");
        // Counted in the new event's own zone, not the old series'.
        assert!(body["recurrence"]["range"]
            .get("recurrenceTimeZone")
            .is_none());
        assert_eq!(body["recurrence"]["range"]["type"], "noEnd");
        // Graph answered in UTC; the series is made on the owner's clock.
        assert_eq!(
            body["start"],
            json!({"dateTime": "2031-05-20T09:00:00", "timeZone": "America/New_York"})
        );
        assert_eq!(
            body["end"],
            json!({"dateTime": "2031-05-20T09:30:00", "timeZone": "America/New_York"})
        );
        assert!(body.get("id").is_none());
        assert!(half_done("403", true).contains("put back as it was"));
        assert!(half_done("403", false).contains("are gone"));

        let mut counted = graph_master();
        counted["recurrence"]["range"]["type"] = json!("numbered");
        assert!(graph_following(
            &counted,
            &graph_occurrence(),
            &Changes::default(),
            on,
            "UTC"
        )
        .unwrap_err()
        .contains("set number"));
        let moved = Changes {
            times: Some((
                "2031-05-22T09:00:00".into(),
                "2031-05-22T09:30:00".into(),
                false,
            )),
            ..Changes::default()
        };
        assert!(
            graph_following(&graph_master(), &graph_occurrence(), &moved, on, "UTC")
                .unwrap_err()
                .contains("day")
        );
        assert!(graph_place(&json!({"id": "e"}))
            .unwrap_err()
            .contains("series"));
    }
}
