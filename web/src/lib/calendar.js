// The calendar page's pure half (docs/CALENDAR-DESIGN.md), kept out of the
// component so node can test it (web/test/calendar.mjs).
//
// **Days are the owner's, not the browser's.** `/api/calendar/events` names
// the zone the server cut the month in (`[agent] timezone`), and every
// instant is placed on a day and a minute in that zone. A laptop carried to
// another zone still draws the owner's week; only "now" moves.
//
// **A date here is a `YYYY-MM-DD` string, and arithmetic on it goes through
// UTC noon.** A `Date` built from a bare date is midnight UTC, which is the
// day before in half the world, and the persona week view already paid for
// that once.

import { CLOSED_STATUSES } from './background.js';
import { stampIn, isZone, toolSuffix } from './outbox-view.js';

export const DAY_MINUTES = 24 * 60;

const pad = (n) => String(n).padStart(2, '0');

/** `date` moved by `n` days. */
export function addDays(date, n) {
  const d = new Date(`${date}T12:00:00Z`);
  d.setUTCDate(d.getUTCDate() + n);
  return d.toISOString().slice(0, 10);
}

/** 0 for Monday … 6 for Sunday. */
export function weekday(date) {
  return (new Date(`${date}T12:00:00Z`).getUTCDay() + 6) % 7;
}

/** The Monday of `date`'s week. */
export function weekStart(date) {
  return addDays(date, -weekday(date));
}

/** The seven dates of the week starting `monday`. */
export function weekDates(monday) {
  return Array.from({ length: 7 }, (_, i) => addDays(monday, i));
}

/**
 * The month to ask the server for to draw the week starting `monday`. One is
 * enough: the server pads a month by a week each side, and a week reaches at
 * most six days past the month its Monday is in.
 */
export function monthFor(monday) {
  return monday.slice(0, 7);
}

/** `YYYY-MM` moved by `n` months. */
export function addMonths(month, n) {
  const [y, m] = month.split('-').map(Number);
  const i = y * 12 + (m - 1) + n;
  return `${Math.floor(i / 12)}-${pad((i % 12) + 1)}`;
}

const formatters = new Map();
function partsFormatter(zone) {
  if (!formatters.has(zone)) {
    formatters.set(
      zone,
      new Intl.DateTimeFormat('en-CA', {
        timeZone: zone,
        hourCycle: 'h23',
        year: 'numeric',
        month: '2-digit',
        day: '2-digit',
        hour: '2-digit',
        minute: '2-digit',
      }),
    );
  }
  return formatters.get(zone);
}

/**
 * An instant as the owner's wall clock reads it: `{ date, minutes }`, or
 * null for a stamp that is not an instant. The server passes an unparseable
 * stamp through rather than dropping the event, and this is where the page
 * finds out.
 */
export function inZone(iso, zone) {
  const t = Date.parse(iso);
  if (Number.isNaN(t) || typeof iso !== 'string' || !iso.includes('T')) return null;
  const p = Object.fromEntries(partsFormatter(zone).formatToParts(new Date(t)).map((x) => [x.type, x.value]));
  return { date: `${p.year}-${p.month}-${p.day}`, minutes: Number(p.hour) * 60 + Number(p.minute) };
}

/** Today's date and the minute of the day, in the owner's zone. */
export function nowIn(zone, now = new Date()) {
  return inZone(now.toISOString(), zone);
}

// A real day, not only the shape of one: `2026-02-30` has the shape, and
// date arithmetic on it throws or lands on a column that does not exist.
function isDate(s) {
  if (typeof s !== 'string' || !/^\d{4}-\d{2}-\d{2}$/.test(s)) return false;
  const t = Date.parse(`${s}T12:00:00Z`);
  return !Number.isNaN(t) && new Date(t).toISOString().slice(0, 10) === s;
}

/**
 * The last day an all-day event covers. Its `end_time` is the provider's
 * exclusive end; one that is missing, not a date, or not after the start
 * means a single day. The start must already be a date.
 */
function lastDay(event) {
  const end = isDate(event.end_time) && event.end_time > event.start_time ? event.end_time : addDays(event.start_time, 1);
  return addDays(end, -1);
}

/** A layer's id: an account's calendar. Ids repeat across accounts. */
export const layerKey = (account, calendarId) => `${account}\u0000${calendarId}`;

/**
 * The toggles, as the answer gives them: one group per account, one entry
 * per calendar. An account or a calendar that could not be read keeps its
 * place and carries the `error`; `stale_since` says its rows are from an
 * earlier read. `count` is null where nothing was read — never 0.
 */
export function layers(answer) {
  return (answer?.accounts ?? []).map((a) => ({
    account: a.account,
    error: a.error ?? null,
    stale_since: a.stale_since ?? null,
    calendars: (a.calendars ?? []).map((c) => ({
      key: layerKey(a.account, c.id),
      account: a.account,
      id: c.id,
      name: c.name || c.id,
      primary: !!c.is_primary,
      can_edit: !!c.can_edit,
      // Whether a change here can be made without mailing its guests.
      quiet: !!c.quiet_edits,
      // Whether an event's description here is the whole of it. Where it
      // is a preview, the page shows it and never sends it back.
      notes: !!c.whole_notes,
      error: c.error ?? null,
      stale_since: c.stale_since ?? a.stale_since ?? null,
      count: Array.isArray(c.events) ? c.events.length : null,
    })),
  }));
}

/**
 * The owner's choices as the server keeps them (`answer.choices`), as two
 * maps of layer key → true: `excluded` calendars are not read and are
 * listed only where calendars are chosen; `hidden` ones are read and
 * unticked. A state this page does not know is hidden, as the server reads
 * it. `null` when the answer carries no list (the choices could not be
 * read): the page then keeps what it has rather than showing everything
 * over the owner's own taps.
 */
export function choicesFrom(answer) {
  if (!Array.isArray(answer?.choices)) return null;
  const out = { hidden: {}, excluded: {} };
  for (const c of answer.choices) {
    if (typeof c?.account !== 'string' || typeof c?.id !== 'string') continue;
    (c.state === 'excluded' ? out.excluded : out.hidden)[layerKey(c.account, c.id)] = true;
  }
  return out;
}

/**
 * Whether an answer's choices may replace the page's. Not when a tap was
 * unanswered as the read began (`outBefore`) or is now (`out`), and not
 * when one was made in between (`before` against `now`): in each case the
 * answer may have been cut before the tap was kept.
 */
export function mayAdopt(outBefore, out, before, now) {
  return outBefore === 0 && out === 0 && before === now;
}

/**
 * Every event of every shown layer, each tagged with its layer. `hidden` is
 * a Set of layer keys. An event's identity on the page is its layer plus its
 * id. Copies stay distinct here, even when drawn as one block later.
 */
export function eventsOf(answer, hidden = new Set()) {
  const out = [];
  for (const a of answer?.accounts ?? []) {
    for (const c of a.calendars ?? []) {
      const layer = layerKey(a.account, c.id);
      if (hidden.has(layer) || !Array.isArray(c.events)) continue;
      for (const e of c.events) {
        // The calendar it was read from is the one a change is sent to.
        out.push({ ...e, account: a.account, calendar_id: c.id, layer, calendar_name: c.name || c.id, key: `${layer}\u0000${e.event_id}\u0000${e.start_time}` });
      }
    }
  }
  return out;
}

/**
 * The week's events, placed. Returns
 * `{ days: [{ date, timed: [...] }], allDay: [...], unplaced: [...] }`.
 *
 * - A timed event becomes one segment per day it touches, in minutes of the
 *   owner's day, so a dinner past midnight is drawn on both days.
 * - An all-day event becomes one bar: `from`/`to` are column indexes in the
 *   week (inclusive), clipped to it, with `before`/`after` saying it runs
 *   past the edge. Its `end_time` is the provider's exclusive end.
 * - An event whose stamps could not be read is in `unplaced`, to be counted
 *   on the page: a week that silently lacks one is the wrong week.
 */
// The tests' spelling of one week. The page calls `placeDays` for day and week.
export function placeWeek(events, monday, zone) {
  return placeDays(events, weekDates(monday), zone);
}

/**
 * `placeWeek` over any run of consecutive `dates`: seven for a week, one for
 * a day. An all-day bar's `from`/`to` index into `dates`. Both timed
 * segments and bars carry all their `layers` and one retained `event`.
 */
export function placeDays(events, dates, zone, writable = () => false) {
  const { days, allDay, unplaced } = splitDays(events, dates, zone);
  for (const day of days) day.timed = pack(foldCopies(day.timed, writable));
  const bars = foldCopies(allDay, writable);
  bars.sort((a, b) => a.from - b.from || b.to - a.to || a.event.title?.localeCompare(b.event.title ?? '') || 0);
  return { days, allDay: rows(bars), unplaced };
}

// The month counts every provider event. Share the date cuts and unplaced
// list with it before folding copies or allocating any grid space.
function splitDays(events, dates, zone) {
  const monday = dates[0];
  const days = dates.map((date) => ({ date, timed: [] }));
  const index = new Map(dates.map((d, i) => [d, i]));
  const last = dates[dates.length - 1];
  const allDay = [];
  const unplaced = [];

  for (const e of events) {
    if (e.is_all_day) {
      const start = e.start_time;
      if (!isDate(start)) {
        unplaced.push(e);
        continue;
      }
      const end = lastDay(e);
      if (end < monday || start > last) continue;
      allDay.push({
        event: e,
        from: start < monday ? 0 : index.get(start),
        to: end > last ? dates.length - 1 : index.get(end),
        before: start < monday,
        after: end > last,
      });
      continue;
    }
    const s = inZone(e.start_time, zone);
    const f = inZone(e.end_time, zone);
    // Unreadable, or ending before it starts (an imported file can say so):
    // either way there is nowhere honest to draw it.
    if (!s || !f || f.date < s.date || (f.date === s.date && f.minutes < s.minutes)) {
      unplaced.push(e);
      continue;
    }
    // An end at exactly midnight belongs to the day before.
    const endDate = f.minutes === 0 && f.date > s.date ? addDays(f.date, -1) : f.date;
    const endMin = f.minutes === 0 && f.date > s.date ? DAY_MINUTES : f.minutes;
    for (let d = s.date; d <= endDate; d = addDays(d, 1)) {
      const i = index.get(d);
      if (i === undefined) {
        if (d > last) break;
        continue;
      }
      const start = d === s.date ? s.minutes : 0;
      const end = d === endDate ? endMin : DAY_MINUTES;
      days[i].timed.push({
        event: e,
        start,
        // A zero-length event still needs a row to be clicked on.
        end: Math.max(end, start),
        continues: d !== endDate,
        continued: d !== s.date,
      });
    }
  }

  return { days, allDay, unplaced };
}

/**
 * One block per meeting across calendars. Compare the actual dates of
 * all-day bars (they may be clipped), and the minutes and both crossing
 * marks of timed segments. Never fold a mecha layer, an untitled event or
 * two bookings on one calendar. Keep the first writable copy if possible.
 */
function foldCopies(items, writable) {
  const seen = new Map();
  const out = [];
  for (const item of items) {
    const e = item.event;
    // The agenda also accepts already placed blocks, with their layers.
    if (item.layers) {
      out.push({ ...item });
      continue;
    }
    const foldable = !e.kind && !!e.title?.trim();
    const times = item.start === undefined
      ? [e.start_time, e.end_time]
      : [item.start, item.end, item.continued, item.continues];
    // The same meeting reads a little differently on each calendar: one
    // provider says `confirmed` where another says `tentative`, and a
    // copied title gains a space or a capital. Only what the page draws
    // differently keeps copies apart: the words, the times, and cancelled.
    const title = (e.title ?? '').trim().replace(/\s+/g, ' ').toLowerCase();
    const key = JSON.stringify([title, e.status === 'cancelled', ...times]);
    const had = foldable && seen.get(key);
    if (had && !had.layers.includes(e.layer)) {
      had.layers.push(e.layer);
      if (!writable(had.event) && writable(e)) had.event = e;
      continue;
    }
    const block = { ...item, layers: [e.layer] };
    if (foldable) seen.set(key, block);
    out.push(block);
  }
  return out;
}

// Provisional until we have seen how real calendars use long bookings.
const HOLD_MINUTES = 180;

// A hold is judged against the calendar's own events only: mecha's rows (a
// job's fire, a due task, a staged draft) and zero-length marks are not
// something it contains, and are never holds themselves. A shorter hold
// cannot count towards a longer one, so work from the shortest up. An event
// spanning exactly the candidate's time is beside it, not inside it, which
// keeps two alike from splitting into a band and a block.
function markHolds(segments) {
  const duration = (s) => s.end - s.start;
  const real = (s) => !s.event?.kind && duration(s) > 0;
  const ordinary = [];
  for (const s of [...segments].sort((a, b) => duration(a) - duration(b))) {
    s.hold = real(s) && duration(s) >= HOLD_MINUTES &&
      ordinary.filter((o) => o.start >= s.start && o.end <= s.end &&
        !(o.start === s.start && o.end === s.end)).length >= 2;
    if (!s.hold && real(s)) ordinary.push(s);
  }
}

/**
 * All-day bars first, then timed rows in start order. A hold precedes
 * events starting with it. `inside` names the most recently started hold
 * still running, by event key. The ends of a clash group and its peak
 * simultaneous count are on each member's `clash`.
 *
 * `nowMinutes` is the minute of this day it is now, or null on any other
 * day. With it each timed row is `past`, `current` or neither, and `nowAt`
 * is the index of the first row that has not started (rows.length when all
 * have, null on a day with no timed event).
 */
export function agendaRows(timed, bars, nowMinutes = null, writable = () => false) {
  const rows = foldCopies(bars, writable).map(({ event, layers }) => ({
    event, layers, allDay: true, past: false, current: false, hold: false, inside: null,
  }));
  const ordered = foldCopies(timed, writable);
  if (ordered.some((s) => s.hold === undefined)) markHolds(ordered);
  ordered.sort((a, b) => a.start - b.start || Number(b.hold) - Number(a.hold) || a.end - b.end);
  const holds = [];
  for (const s of ordered) {
    if (s.hold) holds.push(s);
    const parent = s.hold ? null : holds.findLast((h) => s.start < h.end);
    rows.push({
      ...s, allDay: false, inside: parent?.event.key ?? null,
      past: nowMinutes !== null && s.end <= nowMinutes,
      current: nowMinutes !== null && s.start <= nowMinutes && nowMinutes < s.end,
    });
  }
  markClashes(rows);
  // A joined group is drawn at one indent: its first member's, since that
  // is where the group began, even when a later member starts after the
  // hold has ended.
  let lead = null;
  for (const r of rows) {
    if (r.clash?.first) lead = r;
    else if (r.clash && lead) r.inside = lead.inside;
    if (!r.clash || r.clash.last) lead = null;
  }
  let nowAt = null;
  if (nowMinutes !== null) {
    nowAt = rows.findIndex((r) => !r.allDay && r.start > nowMinutes);
    // Below everything once the last has started; nowhere on a day with
    // no timed event, where a line would point at nothing.
    if (nowAt < 0) nowAt = rows.some((r) => !r.allDay) ? rows.length : null;
  }
  return { rows, nowAt };
}

// At each start, count only intervals still running. A chain stays
// together while any member is active, even if the first has finished.
function markClashes(rows) {
  let group = [];
  let ends = [];
  let atOnce = 0;
  const close = () => {
    if (atOnce > 1) {
      group.forEach((r, i) => {
        r.clash = { first: i === 0, last: i === group.length - 1, atOnce };
      });
    }
    group = [];
    ends = [];
    atOnce = 0;
  };
  // A mark (zero length, or one of mecha's own rows) is no clash and ends
  // none: it waits, and joins the group only if a member follows it while
  // the group is still running, so the group stays one run of rows.
  let marks = [];
  for (const r of rows) {
    if (r.allDay || r.hold) {
      close();
      marks = [];
      continue;
    }
    if (r.start === r.end || r.event?.kind) {
      marks.push(r);
      continue;
    }
    ends = ends.filter((end) => end > r.start);
    if (!ends.length) close();
    else group.push(...marks);
    marks = [];
    group.push(r);
    ends.push(r.end);
    atOnce = Math.max(atOnce, ends.length);
  }
  close();
}

/** The views, in the order the header offers them. The page opens on `week`
 *  on a wide screen and `day` on a phone, until the owner picks one. */
export const VIEWS = ['day', 'week', 'month'];

/** The view to draw: the owner's pick, or the week where there is room for
 *  it and the day where there is not. A pick this build does not know (a
 *  later build's, a typo) is no pick. */
export function viewOf(picked, wide) {
  return VIEWS.includes(picked) ? picked : wide ? 'week' : 'day';
}

/** The month to ask the server for, to draw `view` around `day`. */
export function monthOf(view, day) {
  return view === 'week' ? monthFor(weekStart(day)) : day.slice(0, 7);
}

/**
 * `day` moved by `n` pages of `view`: a day, a week, or a month. A month's
 * page lands on its first, so the 31st never skips a short month.
 */
export function pageBy(view, day, n) {
  if (view === 'day') return addDays(day, n);
  if (view === 'month') return `${addMonths(day.slice(0, 7), n)}-01`;
  return addDays(day, 7 * n);
}

/**
 * The weeks a month's grid shows, Monday first: every week that holds a day
 * of the month, so five or six rows (four for a February that starts on a
 * Monday). The days outside the month are within the week the server pads
 * each side, so the grid is one read.
 */
export function monthGrid(month) {
  const first = `${month}-01`;
  const next = `${addMonths(month, 1)}-01`;
  const weeks = [];
  for (let monday = weekStart(first); monday < next; monday = addDays(monday, 7)) weeks.push(weekDates(monday));
  return weeks;
}

/**
 * A month's events by day. Returns
 * `{ weeks: [[{ date, inMonth, items: [...] }]], unplaced: [...] }`, where an
 * item is `{ event, allDay, start, continued }`: an event is on every day it
 * touches, all-day ones first, then by the minute it starts on that day. On
 * a day it runs into, `start` is 0 and `continued` says that is not a time
 * it starts at. The rules for what can be placed are `placeDays`'.
 */
export function placeMonth(events, month, zone) {
  const grid = monthGrid(month);
  const dates = grid.flat();
  const placed = splitDays(events, dates, zone);
  const cells = dates.map((date) => ({ date, inMonth: date.slice(0, 7) === month, items: [] }));
  for (const bar of placed.allDay) {
    for (let i = bar.from; i <= bar.to; i++) cells[i].items.push({ event: bar.event, allDay: true, start: 0, continued: false });
  }
  placed.days.forEach((day, i) => {
    for (const s of day.timed) cells[i].items.push({ event: s.event, allDay: false, start: s.start, continued: s.continued });
  });
  for (const cell of cells) {
    cell.items.sort(
      (a, b) => Number(b.allDay) - Number(a.allDay) || a.start - b.start || (a.event.title ?? '').localeCompare(b.event.title ?? ''),
    );
  }
  return { weeks: grid.map((_, w) => cells.slice(w * 7, w * 7 + 7)), unplaced: placed.unplaced };
}

/** The shortest a segment is drawn, so a five-minute event is a line of text. */
export const MIN_DRAWN = 20;

/**
 * Keep the day's buttons in time order, but pack holds and ordinary
 * events independently. Each gets its starting column `col`, cluster
 * width `cols` and number of adjacent columns it can cover, `wide`.
 */
export function pack(segments) {
  const placed = segments.map((s) => ({ ...s }));
  markHolds(placed);
  placed.sort((a, b) => a.start - b.start || b.end - a.end);
  packColumns(placed.filter((s) => s.hold));
  packColumns(placed.filter((s) => !s.hold));
  return placed;
}

function packColumns(segments) {
  const drawnEnd = (s) => Math.max(s.end, s.start + MIN_DRAWN);
  let columns = [];
  let clusterEnd = -1;
  const close = () => {
    for (const column of columns) {
      for (const s of column) {
        s.cols = columns.length;
        s.wide = 1;
        // Check the whole drawn span, including neighbours starting later.
        for (let i = s.col + 1; i < s.cols; i++) {
          if (columns[i].some((o) => o.start < drawnEnd(s) && drawnEnd(o) > s.start)) break;
          s.wide++;
        }
      }
    }
    columns = [];
  };
  for (const s of segments) {
    if (s.start >= clusterEnd) close();
    let col = 0;
    while (columns[col] && drawnEnd(columns[col].at(-1)) > s.start) col++;
    s.col = col;
    (columns[col] ??= []).push(s);
    clusterEnd = Math.max(clusterEnd, drawnEnd(s));
  }
  close();
}

/** Stack all-day bars: each gets the first `row` free across its columns. */
function rows(bars) {
  const ends = [];
  for (const b of bars) {
    let r = 0;
    while (ends[r] !== undefined && ends[r] >= b.from) r++;
    ends[r] = b.to;
    b.row = r;
  }
  return bars;
}

/** `13:05` → `1:05pm`, `9:00` → `9am`. */
export function clock(minutes) {
  const m = ((minutes % DAY_MINUTES) + DAY_MINUTES) % DAY_MINUTES;
  const h = Math.floor(m / 60);
  const mm = m % 60;
  const h12 = h % 12 === 0 ? 12 : h % 12;
  return `${h12}${mm ? `:${pad(mm)}` : ''}${h < 12 ? 'am' : 'pm'}`;
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
export const DAY_NAMES = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

/** `Dec 7 – 13, 2026`, `Nov 30 – Dec 6, 2026`, `Dec 28, 2026 – Jan 3, 2027`. */
export function weekLabel(monday) {
  const end = addDays(monday, 6);
  const [y1, m1, d1] = monday.split('-').map(Number);
  const [y2, m2, d2] = end.split('-').map(Number);
  if (y1 !== y2) return `${MONTHS[m1 - 1]} ${d1}, ${y1} – ${MONTHS[m2 - 1]} ${d2}, ${y2}`;
  if (m1 !== m2) return `${MONTHS[m1 - 1]} ${d1} – ${MONTHS[m2 - 1]} ${d2}, ${y1}`;
  return `${MONTHS[m1 - 1]} ${d1} – ${d2}, ${y1}`;
}

const MONTH_NAMES = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];

/** `December 2026`. */
export function monthLabel(month) {
  const [y, m] = month.split('-').map(Number);
  return `${MONTH_NAMES[m - 1]} ${y}`;
}

/** `Mon, Dec 14, 2026`. */
export function dayTitle(date) {
  const [y, m, d] = date.split('-').map(Number);
  return `${DAY_NAMES[weekday(date)]}, ${MONTHS[m - 1]} ${d}, ${y}`;
}

/** What the header says is shown: the day, the week, or the month. */
export function rangeLabel(view, day) {
  if (view === 'day') return dayTitle(day);
  if (view === 'month') return monthLabel(day.slice(0, 7));
  return weekLabel(weekStart(day));
}

/** `Mon 7`. */
export function dayLabel(date) {
  return `${DAY_NAMES[weekday(date)]} ${Number(date.slice(8))}`;
}

/**
 * When an event is, in words, for its detail: `Mon 7 · 1 – 2:30pm`, an
 * all-day `Mon 7 · all day`, or across days `Mon 7 9pm – Tue 8 1am`.
 */
export function whenLine(event, zone) {
  if (event.is_all_day) {
    // The same two questions `placeWeek` asks, so a bar that is drawn has a
    // line that can be read.
    if (!isDate(event.start_time)) return 'time could not be read';
    const last = lastDay(event);
    return last === event.start_time ? `${dayLabel(event.start_time)} · all day` : `${dayLabel(event.start_time)} – ${dayLabel(last)} · all day`;
  }
  const s = inZone(event.start_time, zone);
  const f = inZone(event.end_time, zone);
  if (!s || !f) return 'time could not be read';
  if (s.date === f.date) return `${dayLabel(s.date)} · ${clock(s.minutes)} – ${clock(f.minutes)}`;
  return `${dayLabel(s.date)} ${clock(s.minutes)} – ${dayLabel(f.date)} ${clock(f.minutes)}`;
}

/**
 * A read's stamp as the owner reads it: the time alone when it was today in
 * their zone, the day with it when it was not. `serve` runs for weeks and a
 * failed account's rows are never re-dated, so a bare `10am` could be this
 * morning or last Monday. Null for a stamp that is not an instant.
 */
function readAt(stamp, zone, now) {
  const at = stamp && inZone(stamp, zone);
  if (!at) return null;
  const today = nowIn(zone, now)?.date;
  return { time: clock(at.minutes), day: at.date === today ? null : dayLabel(at.date) };
}

/**
 * How old the read is, for the header: `as of 2:14pm`, or `as of Fri 11,
 * 2:14pm` for a read from another day. The page shows what the cache held
 * before the live read returns, and this is what says so.
 */
export function asOf(answer, now = new Date()) {
  const at = answer && readAt(answer.read_at, answer.zone, now);
  return at ? `as of ${at.day ? `${at.day}, ` : ''}${at.time}` : '';
}

/** Seconds since the answer was read. Infinity when it carries no stamp. */
export function ageSeconds(answer, now = Date.now()) {
  const t = Date.parse(answer?.read_at ?? '');
  return Number.isNaN(t) ? Infinity : (now - t) / 1000;
}

/** A read older than this is refreshed when the page shows it. */
export const STALE_AFTER = 60;
/** How often an open, visible page reads again, in milliseconds. */
export const REFRESH_EVERY = 5 * 60 * 1000;
/** How long a stale month must stay on screen before it is read again, ms:
 *  each refresh is a read of every calendar, and a month paged straight past
 *  is not worth one. */
export const SETTLE_MS = 400;

/**
 * Whether a refresh of month `m` may start, given the months being read
 * (month → true). One per month at a time; a read of another month never
 * holds this one back, or paging across a month's edge mid-refresh would
 * leave the new month unrefreshed until the timer.
 */
export const mayRefresh = (inFlight, m) => !inFlight[m];

/**
 * What could not be read, as lines for the page: the whole refresh, an
 * account, or one calendar. Each says whether older rows are still shown,
 * because "could not refresh, showing 2:14pm" and "could not read, nothing
 * shown" ask different things of the owner.
 */
export function troubles(answer, now = new Date()) {
  const out = [];
  const since = (stamp) => {
    const at = readAt(stamp, answer.zone, now);
    return at ? `showing what was read ${at.day ? `on ${at.day} ` : ''}at ${at.time}` : 'nothing to show for it';
  };
  if (answer?.skip_error) out.push(`The calendars you left out are still being read: ${answer.skip_error}.`);
  if (answer?.refresh_error) out.push(`Could not refresh: ${answer.refresh_error} — ${since(answer.read_at)}.`);
  for (const a of answer?.accounts ?? []) {
    if (a.error) {
      out.push(`${a.account} could not be read: ${a.error} — ${since(a.stale_since)}.`);
      continue;
    }
    for (const c of a.calendars ?? []) {
      if (c.error) out.push(`${a.account} · ${c.name || c.id} could not be read: ${c.error} — ${since(c.stale_since)}.`);
    }
  }
  return out;
}

/**
 * What Settings → Calendars counts, over the calendars it lists:
 * `included` of `total`, and `unread`, the accounts that could not be read
 * and have no calendars listed (one whose earlier list was carried forward
 * is listed and counted, so it is not among them).
 */
export function countIncluded(groups, excluded = {}) {
  const all = (groups ?? []).flatMap((g) => g.calendars ?? []);
  return {
    included: all.filter((c) => !excluded[c.key]).length,
    total: all.length,
    unread: (groups ?? []).filter((g) => g.error && !(g.calendars ?? []).length).length,
  };
}

/**
 * A hue per layer, by its place in the answer: the golden angle keeps each
 * new calendar far from the ones before it, so twenty of them stay apart
 * where a hash onto a short palette put three on the same pink. The
 * providers list calendars in a steady order, so a calendar keeps its colour
 * across reads with nothing stored; an account added later shifts only the
 * ones after it.
 */
export function layerHues(answer) {
  const hues = new Map();
  let i = 0;
  for (const a of answer?.accounts ?? []) {
    for (const c of a.calendars ?? []) hues.set(layerKey(a.account, c.id), Math.round((258 + i++ * 137.508) % 360));
  }
  return hues;
}

// ---------------------------------------------------------- mecha's own
//
// Due tasks and scheduled jobs beside the provider's events
// (docs/CALENDAR-DESIGN.md §3.2). Each is given the shape of an event so
// one placement draws all three views: a task is an all-day row on its due
// date, a job's fire is a time with no length. Neither is an event: `kind`
// says which, nothing writes one, and the detail links to its own page.

/** The account name the two layers are grouped under. No mail account is
 *  called this: `layerKey` of a real one holds its own name. */
export const MECHA = '\u0000mecha';
export const TASKS_LAYER = layerKey(MECHA, 'tasks');
export const JOBS_LAYER = layerKey(MECHA, 'jobs');
export const PENDING_LAYER = layerKey(MECHA, 'pending');
/** Their colours, fixed, so they do not move as calendars come and go. */
export const MECHA_HUES = { [TASKS_LAYER]: 42, [JOBS_LAYER]: 195, [PENDING_LAYER]: 300 };

// An instant that says its own offset, and a wall clock that does not. A
// staged event's stamp is the model's text, and `Date.parse` would read the
// second in the browser's zone.
const NAIVE_STAMP = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(:\d{2}(\.\d+)?)?$/;
const OFFSET_STAMP = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:\d{2})$/;

/**
 * Staged new events waiting in the outbox (`/api/outbox`), drawn where
 * they would land. Only a create is one: an update or a delete names no
 * whole event (the reason `outbox-view.js` `editsAsEvent` gives; the short
 * spelling of a create is drawn here too, though its card is the generic one). A draft whose times cannot
 * be placed is counted in `unread`, never guessed at.
 */
export function pendingEvents(outbox) {
  const events = [];
  let unread = 0;
  for (const d of outbox?.pending ?? []) {
    // Both spellings a create is staged under (`review.rs` `label_for`).
    if (!['calendar_create_event', 'calendar_create'].includes(toolSuffix(d?.tool))) continue;
    // The draft's own `all_day` decides, as it does for the provider, which
    // takes the date part of either stamp (`create_body`): an all-day event
    // sent as midnight stamps keeps the days the stamps name, and is never
    // moved into the owner's zone (a Tuesday would start on Monday evening
    // anywhere west of the stamp).
    const day = (x) => (typeof x === 'string' && (isDate(x) || OFFSET_STAMP.test(x) || NAIVE_STAMP.test(x)) ? x.slice(0, 10) : x);
    // A stamp with no offset is a wall clock in the draft's `timezone`,
    // UTC when it names none: what the provider is sent.
    const zone = isZone(d.timezone) ? d.timezone : 'UTC';
    const instant = (x) => (NAIVE_STAMP.test(x ?? '') ? stampIn(zone, x.slice(0, 10), x.slice(11, 16)) : x);
    const s = d.all_day === true ? day(d.start_time) : instant(d.start_time);
    const f = d.all_day === true ? day(d.end_time) : instant(d.end_time);
    const allDay = isDate(s) && (f == null || isDate(f));
    const timed = !d.all_day && OFFSET_STAMP.test(s ?? '') && OFFSET_STAMP.test(f ?? '') && Date.parse(f) >= Date.parse(s);
    if (!allDay && !timed) {
      unread += 1;
      continue;
    }
    events.push({
      kind: 'pending', event_id: String(d.id), title: d.headline ?? '', draft: d.id, for_account: d.account ?? null, tainted: d.tainted === true,
      // `lastDay` reads a missing or same-day end as one day.
      start_time: s, end_time: f ?? null, is_all_day: allDay, status: 'tentative', attendees: [],
      account: MECHA, calendar_id: 'pending', calendar_name: 'Waiting in Drafts', layer: PENDING_LAYER,
      key: `${PENDING_LAYER}\u0000${d.id}`,
    });
  }
  return { events, unread };
}

/**
 * Open tasks with a due date (`/api/tasks`), as all-day rows. A closed task
 * is left out; a due date that is not a date is counted in `unread`.
 */
export function taskEvents(board) {
  const events = [];
  let unread = 0;
  for (const t of board?.items ?? []) {
    if (!t?.due_at || CLOSED_STATUSES.includes(t.status)) continue;
    const due = String(t.due_at).slice(0, 10);
    if (!isDate(due)) {
      unread += 1;
      continue;
    }
    events.push({
      kind: 'task', event_id: String(t.id), title: t.name ?? '', overdue: !!t.overdue, project: t.project ?? null,
      start_time: due, end_time: addDays(due, 1), is_all_day: true, status: 'confirmed', attendees: [],
      account: MECHA, calendar_id: 'tasks', calendar_name: 'Due tasks', layer: TASKS_LAYER,
      key: `${TASKS_LAYER}\u0000${t.id}`,
    });
  }
  return { events, unread };
}

/**
 * Each scheduled job's fires in the month (`/api/calendar/jobs`), as times
 * with no length. `dense` names the jobs that fire too often to draw, and
 * `problems` counts the job files that did not load: a layer missing one is
 * partly unread, not empty.
 */
export function jobEvents(answer) {
  const events = [];
  const dense = [];
  for (const j of answer?.jobs ?? []) {
    if (j.dense) dense.push(j.name);
    for (const at of j.fires ?? []) {
      events.push({
        kind: 'job', event_id: j.name, title: j.description || j.name, job: j.name,
        start_time: at, end_time: at, is_all_day: false, status: 'confirmed', attendees: [],
        account: MECHA, calendar_id: 'jobs', calendar_name: 'Scheduled jobs', layer: JOBS_LAYER,
        key: `${JOBS_LAYER}\u0000${j.name}\u0000${at}`,
      });
    }
  }
  return { events, dense, problems: Number(answer?.problems) || 0 };
}

// ---------------------------------------------------------------- edits
//
// The owner's own create, change and delete (docs/CALENDAR-DESIGN.md §3.4).
// A form is plain fields in the owner's wall clock; the server says what
// zone that is. What is sent is only what changed: a provider's event has
// fields this page never saw whole (Graph's description is a preview), and
// sending one back unchanged would write the preview over the original.

const hhmm = (minutes) => `${pad(Math.floor(minutes / 60))}:${pad(minutes % 60)}`;
const isClock = (s) => /^([01]\d|2[0-3]):[0-5]\d$/.test(s ?? '');

/** The form for a new event starting at `minutes` on `date`, an hour long,
 *  on calendar `cal` (a `layers()` row). The start snaps to the half hour. */
export function draftAt(date, minutes, cal) {
  const start = Math.max(0, Math.min(23 * 60 + 30, Math.round(minutes / 30) * 30));
  const end = start + 60;
  return {
    op: 'create', account: cal.account, calendar_id: cal.id, event_id: null,
    title: '', location: '', description: '', all_day: false,
    repeat: 'none', until: '', guests_text: '',
    date, start: hhmm(start),
    end_date: end >= 1440 ? addDays(date, 1) : date, end: hhmm(end % 1440),
  };
}

/** The form for changing `event`, or null when its times cannot be read. */
export function draftOf(event, zone) {
  const base = {
    op: 'update', account: event.account, calendar_id: event.calendar_id, event_id: event.event_id,
    title: event.title ?? '', location: event.location ?? '', description: event.description ?? '',
    guests_text: (event.attendees ?? []).join(', '),
  };
  if (event.is_all_day) {
    if (!isDate(event.start_time)) return null;
    return { ...base, all_day: true, date: event.start_time, start: '09:00', end_date: lastDay(event), end: '10:00' };
  }
  const s = inZone(event.start_time, zone);
  const e = inZone(event.end_time, zone);
  if (!s || !e) return null;
  return { ...base, all_day: false, date: s.date, start: hhmm(s.minutes), end_date: e.date, end: hhmm(e.minutes) };
}

/** A form's two stamps as the server takes them, or `{ error }`. An all-day
 *  event's end is sent exclusive: the day after its last day. */
function stamps(form) {
  if (!isDate(form.date) || !isDate(form.end_date)) return { error: 'Pick a day.' };
  if (form.all_day) {
    if (form.end_date < form.date) return { error: 'The last day is before the first.' };
    return { start_time: form.date, end_time: addDays(form.end_date, 1) };
  }
  if (!isClock(form.start) || !isClock(form.end)) return { error: 'Pick a start and an end time.' };
  const start_time = `${form.date}T${form.start}:00`;
  const end_time = `${form.end_date}T${form.end}:00`;
  if (end_time <= start_time) return { error: 'The event must end after it starts.' };
  return { start_time, end_time };
}

/**
 * What a saved form sends: `{ body }`, `{ error }` to show in the form, or
 * `{ same: true }` when a change changes nothing. `was` is the form as it
 * opened (`draftOf`), for a change; a field left as it was is not sent.
 */
export function editBody(form, was = null, untitled = false) {
  const title = (form.title ?? '').trim();
  // `untitled`: a change that is not the form's (a drag) leaves a missing
  // title as it found it.
  if (!title && !(untitled && form.op === 'update')) return { error: 'Give it a title.' };
  const when = stamps(form);
  if (when.error) return when;
  const head = { op: form.op, account: form.account, calendar_id: form.calendar_id };
  const times = { all_day: !!form.all_day, start_time: when.start_time, end_time: when.end_time };
  if (form.op === 'create') {
    const body = { ...head, title, ...times };
    for (const key of ['location', 'description']) if ((form[key] ?? '').trim()) body[key] = form[key].trim();
    const rule = repeatOf(form);
    if (rule.error) return rule;
    if (rule.repeat) body.repeat = rule.repeat;
    const invited = guestsOf(form.guests_text);
    if (invited.error) return invited;
    if (invited.list.length) body.attendees = invited.list;
    return { body };
  }
  const body = { ...head, event_id: form.event_id };
  if (title !== (was?.title ?? '').trim()) body.title = title;
  // Notes that are only a preview are never sent: a change to one would
  // write the preview, edited, over the whole of the original.
  for (const key of form.notes_locked ? ['location'] : ['location', 'description']) if ((form[key] ?? '') !== (was?.[key] ?? '')) body[key] = form[key] ?? '';
  const before = was ? stamps(was) : {};
  if (!was || !!was.all_day !== times.all_day || before.start_time !== times.start_time || before.end_time !== times.end_time) Object.assign(body, times);
  // The whole list, and only when it is not the list the event had. An
  // address the event already carried is the provider's, not something
  // typed here: a change that never touched the field is not refused
  // for it.
  let guestsChanged = false;
  if ((form.guests_text ?? '') !== (was?.guests_text ?? '')) {
    const invited = guestsOf(form.guests_text);
    if (invited.error) return invited;
    const lower = (list) => list.map((a) => a.toLowerCase()).sort().join('\n');
    guestsChanged = lower(invited.list) !== lower(guestWords(was?.guests_text));
    if (guestsChanged) body.attendees = invited.list;
  }
  if (Object.keys(body).length === 4) return { same: true };
  if (guestsChanged && form.scope === 'following') return { error: 'Guests are changed on this one only, or in the calendar itself.' };
  // How far a change to one of a series reaches. From this one on, the
  // day and the kind stay: the series' rule names both (the server
  // refuses the same, after reading the series).
  if (form.scope === 'following') {
    if (was && (form.date !== was.date || !!form.all_day !== !!was.all_day)) {
      return { error: 'A change to this and all following keeps its day and stays all-day or timed. Move the day on this one only.' };
    }
    body.scope = 'following';
  }
  return { body };
}

/** A guests field's entries as typed, unjudged. */
export const guestWords = (text) => String(text ?? '').split(/[\s,;]+/).filter(Boolean);

/**
 * How many people a save reaches: everyone the event had and everyone
 * `now` names (an invitation or a cancellation each), or those it had
 * when the list is not changed (`now` undefined).
 */
export function reached(hadText, now) {
  const all = new Set(guestWords(hadText).map((a) => a.toLowerCase()));
  for (const a of now ?? []) all.add(a.toLowerCase());
  return all.size;
}

/** What a drag snaps to, in minutes. */
export const DRAG_STEP = 15;
const minutesOf = (clock) => Number(clock.slice(0, 2)) * 60 + Number(clock.slice(3, 5));

/**
 * A timed event's form (`draftOf`) after a drag: moved by `days` and
 * `minutes` with its length kept (`edge` 'move'), or its end alone moved
 * by `minutes` (`edge` 'end'). The time it lands on snaps to `DRAG_STEP`,
 * so an event that began off the quarter hour is put on it. A move keeps
 * the start inside its day; a new end is at least one step after the
 * start and no later than midnight. Also `startMin` and `endMin`, from
 * the start day's midnight, for drawing it.
 */
export function shifted(was, edge, days, minutes) {
  const snap = (m) => Math.round(m / DRAG_STEP) * DRAG_STEP;
  const first = minutesOf(was.start);
  const apart = Math.round((Date.parse(`${was.end_date}T00:00:00Z`) - Date.parse(`${was.date}T00:00:00Z`)) / 86400000);
  const length = apart * DAY_MINUTES + minutesOf(was.end) - first;
  let date = was.date;
  let start = first;
  let end = first + length;
  if (edge === 'end') {
    end = Math.max(start + DRAG_STEP, Math.min(Math.max(DAY_MINUTES, end), snap(end + minutes)));
  } else {
    date = addDays(was.date, days);
    start = Math.max(0, Math.min(DAY_MINUTES - DRAG_STEP, snap(first + minutes)));
    end = start + length;
  }
  return {
    ...was, date, start: hhmm(start),
    end_date: addDays(date, Math.floor(end / DAY_MINUTES)), end: hhmm(end % DAY_MINUTES),
    startMin: start, endMin: end,
  };
}

/** Most guests one event takes from the form, as the server bounds it. */
export const GUESTS_MAX = 100;

/**
 * The addresses typed into the form's guests field, split on commas,
 * semicolons and spaces, each once: `{ list }` or `{ error }`. The count
 * is taken before repeats are folded and an address is bounded, as the
 * server does both (`mecha_mail::guests::parse`).
 */
export function guestsOf(text) {
  const list = [];
  const words = guestWords(text);
  if (words.length > GUESTS_MAX) return { error: `An event takes at most ${GUESTS_MAX} guests from here.` };
  for (const word of words) {
    if (word.length > 254 || !/^[^\s@]+@[^\s@.][^\s@]*\.[^\s@]*[^\s@.]$/.test(word)) return { error: `“${word}” is not an address.` };
    if (!list.some((a) => a.toLowerCase() === word.toLowerCase())) list.push(word);
  }
  return { list };
}

/** How a new event may repeat, in the order the form lists them. */
export const REPEATS = [
  ['none', 'Does not repeat'],
  ['daily', 'Every day'],
  ['weekdays', 'Every weekday (Mon to Fri)'],
  ['weekly', 'Every week'],
  ['monthly', 'Every month'],
  ['yearly', 'Every year'],
];

/** A form's rule as the server takes it: `{}` for once, `{ repeat }`, or
 *  `{ error }`. The server refuses the same things; said here first so the
 *  form is still open to mend. */
function repeatOf(form) {
  const every = form.repeat ?? 'none';
  if (every === 'none') return {};
  if (!REPEATS.some(([word]) => word === every)) return { error: 'Pick how it repeats.' };
  if (every === 'weekdays' && weekday(form.date) > 4) return { error: 'An event that repeats on weekdays starts on one.' };
  // A day some months or years lack: the calendars disagree about those.
  const [, month, dayOfMonth] = String(form.date).split('-').map(Number);
  if (every === 'monthly' && dayOfMonth > 28) return { error: 'An event that repeats monthly starts on the 1st to the 28th.' };
  if (every === 'yearly' && month === 2 && dayOfMonth === 29) return { error: 'An event that repeats yearly cannot start on 29 February.' };
  const until = form.until || null;
  if (until && (!isDate(until) || until < form.date)) return { error: 'It cannot stop repeating before it starts.' };
  return { repeat: { every, until } };
}

/** What deleting `event` sends; `following` for it and every one after. */
export const deleteBody = (event, following = false) => ({
  op: 'delete', account: event.account, calendar_id: event.calendar_id, event_id: event.event_id,
  ...(following ? { scope: 'following' } : {}),
});

/** How long a save or a delete waits before it is sent, so it can be taken
 *  back: the same delay the triage surfaces hold an action for. */
export { HOLD_MS } from './keymap.js';

/**
 * What the held action says about the event's guests, or '' when it has
 * none.
 * `quiet` is whether this calendar can stay silent at all.
 */
export function guestLine(count, quiet, notify) {
  if (!count) return '';
  const people = count === 1 ? '1 person' : `${count} people`;
  if (!quiet) return `${people} will be told.`;
  return notify ? `${people} will be told.` : `${people} will not be told.`;
}
