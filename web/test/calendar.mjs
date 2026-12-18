// The calendar page's pure logic, imported from the shipped module.
import assert from 'node:assert/strict';
import {
  addDays, weekday, weekStart, weekDates, monthFor, addMonths, inZone, layerKey, layers, eventsOf,
  placeWeek, pack, clock, weekLabel, dayLabel, whenLine, asOf, ageSeconds, troubles, layerHues, DAY_MINUTES, mayRefresh, choicesFrom, mayAdopt,
  placeDays, placeMonth, monthGrid, monthOf, viewOf, pageBy, rangeLabel, monthLabel, dayTitle,
} from '../src/lib/calendar.js';
import { VIEW_FEATURE } from '../src/lib/features.js';

const NY = 'America/New_York';

// The tab rides the mail switch: no feature of its own (CALENDAR-DESIGN §5).
assert.equal(VIEW_FEATURE.calendar, 'mail');

// A refresh is one per month, and another month's never holds it back.
assert.equal(mayRefresh({}, '2026-12'), true);
assert.equal(mayRefresh({ '2026-12': true }, '2026-12'), false);
assert.equal(mayRefresh({ '2026-12': true }, '2027-01'), true);

// The owner's choices: excluded and hidden are kept apart, a word this page
// does not know is hidden, and no list is no opinion (never "show all").
{
  const kept = choicesFrom({ choices: [
    { account: 'work', id: 'a', state: 'excluded' },
    { account: 'work', id: 'b', state: 'hidden' },
    { account: 'home', id: 'a', state: 'dimmed' },
    { id: 'no account', state: 'excluded' },
  ] });
  assert.deepEqual(kept.excluded, { [layerKey('work', 'a')]: true });
  assert.deepEqual(kept.hidden, { [layerKey('work', 'b')]: true, [layerKey('home', 'a')]: true });
  assert.deepEqual(choicesFrom({ choices: [] }), { hidden: {}, excluded: {} });
  assert.equal(choicesFrom({ choices_error: 'unreadable' }), null);
  assert.equal(choicesFrom(null), null);
  // A calendar left unread is listed, with nothing counted and no events.
  const skipped = { accounts: [{ account: 'work', calendars: [{ id: 'a', name: 'A', skipped: true }] }] };
  assert.equal(layers(skipped)[0].calendars[0].count, null);
  assert.equal(layers(skipped)[0].calendars[0].id, 'a');
  assert.deepEqual(eventsOf(skipped), []);
  assert.deepEqual(troubles(skipped), []);
}

// Day, week and month: what is asked for, where a page lands, what it says.
{
  // A week is read from the month its Monday is in; a day and a month from their own.
  assert.equal(monthOf('week', '2026-12-02'), '2026-11');
  assert.equal(monthOf('day', '2026-12-02'), '2026-12');
  assert.equal(monthOf('month', '2026-12-02'), '2026-12');
  assert.equal(pageBy('day', '2026-12-31', 1), '2027-01-01');
  assert.equal(pageBy('week', '2026-12-14', -1), '2026-12-07');
  // A month's page lands on the first, so the 31st does not skip February.
  assert.equal(pageBy('month', '2027-01-31', 1), '2027-02-01');
  assert.equal(pageBy('month', '2027-01-15', -1), '2026-12-01');
  assert.equal(rangeLabel('day', '2026-12-14'), 'Mon, Dec 14, 2026');
  assert.equal(rangeLabel('week', '2026-12-16'), 'Dec 14 – 20, 2026');
  assert.equal(rangeLabel('month', '2026-12-16'), 'December 2026');
  assert.equal(monthLabel('2027-01'), 'January 2027');
  assert.equal(dayTitle('2027-01-03'), 'Sun, Jan 3, 2027');

  // The grid is every week that holds a day of the month, Monday first.
  const dec = monthGrid('2026-12');
  assert.equal(dec.length, 5);
  assert.equal(dec[0][0], '2026-11-30');
  assert.equal(dec[4][6], '2027-01-03');
  assert.equal(monthGrid('2026-08').length, 6); // starts on a Saturday
  assert.equal(monthGrid('2027-02').length, 4); // twenty-eight days from a Monday
  // No grid reaches past the week the server pads each side.
  for (let m = 1; m <= 12; m++) {
    const month = `2026-${String(m).padStart(2, '0')}`;
    const g = monthGrid(month).flat();
    assert.ok(g[0] >= addDays(`${month}-01`, -6), month);
    assert.ok(g.at(-1) <= addDays(`${addMonths(month, 1)}-01`, 5), month);
    assert.equal(g.length % 7, 0);
  }

  const evs = [
    { event_id: 'late', title: 'Late', start_time: '2026-12-15T22:00:00Z', end_time: '2026-12-15T23:00:00Z' },
    { event_id: 'early', title: 'Early', start_time: '2026-12-15T14:00:00Z', end_time: '2026-12-15T15:00:00Z' },
    { event_id: 'trip', title: 'Trip', is_all_day: true, start_time: '2026-12-15', end_time: '2026-12-17' },
    // 11pm to 1am New York: on both days, at the top of the second.
    { event_id: 'night', title: 'Night', start_time: '2026-12-16T04:00:00Z', end_time: '2026-12-16T06:00:00Z' },
    { event_id: 'bad', title: 'Bad', start_time: 'next tuesday', end_time: '' },
  ].map((e) => ({ ...e, key: e.event_id, layer: 'l' }));

  // One day is one column, and a bar is clipped to it.
  const one = placeDays(evs, ['2026-12-16'], NY);
  assert.equal(one.days.length, 1);
  assert.deepEqual(one.days[0].timed.map((s) => [s.event.event_id, s.start, s.continued]), [['night', 0, true]]);
  assert.deepEqual(one.allDay.map((b) => [b.event.event_id, b.from, b.to, b.before, b.after]), [['trip', 0, 0, true, false]]);
  assert.equal(one.unplaced.length, 1);

  const m = placeMonth(evs, '2026-12', NY);
  assert.equal(m.weeks.length, 5);
  const cell = (date) => m.weeks.flat().find((c) => c.date === date);
  // All-day first, then by the minute it starts.
  assert.deepEqual(cell('2026-12-15').items.map((i) => i.event.event_id), ['trip', 'early', 'late', 'night']);
  // The trip's exclusive end leaves the 17th alone; the night runs into the 16th at 0.
  assert.deepEqual(cell('2026-12-16').items.map((i) => [i.event.event_id, i.allDay, i.start, i.continued]), [['trip', true, 0, false], ['night', false, 0, true]]);
  // On the day it starts it has a time, and is not marked as running in.
  assert.equal(cell('2026-12-15').items.find((i) => i.event.event_id === 'night').continued, false);
  assert.deepEqual(cell('2026-12-17').items, []);
  assert.equal(cell('2026-11-30').inMonth, false);
  assert.equal(cell('2026-12-01').inMonth, true);
  assert.deepEqual(m.unplaced.map((e) => e.event_id), ['bad']);
}

// Dates are strings, and the arithmetic does not care what zone node is in.
assert.equal(addDays('2026-12-31', 1), '2027-01-01');
assert.equal(addDays('2026-03-01', -1), '2026-02-28');
assert.equal(weekday('2026-12-07'), 0); // a Monday
assert.equal(weekday('2026-12-13'), 6); // the Sunday after
assert.equal(weekStart('2026-12-11'), '2026-12-07');
assert.equal(weekStart('2026-12-07'), '2026-12-07');
assert.equal(weekStart('2026-12-13'), '2026-12-07');
assert.deepEqual(weekDates('2026-12-28').slice(-3), ['2027-01-01', '2027-01-02', '2027-01-03']);
// One month answers a week: the server pads a week each side.
assert.equal(monthFor('2026-11-30'), '2026-11');
assert.equal(addMonths('2026-12', 1), '2027-01');
assert.equal(addMonths('2026-01', -1), '2025-12');
assert.equal(addMonths('2026-06', 0), '2026-06');

// An instant lands on the owner's day, whatever the browser's is.
assert.deepEqual(inZone('2026-12-11T14:30:00Z', NY), { date: '2026-12-11', minutes: 9 * 60 + 30 });
// 03:00Z is the evening before in New York.
assert.deepEqual(inZone('2026-12-11T03:00:00Z', NY), { date: '2026-12-10', minutes: 22 * 60 });
// Midnight is minute 0, never hour 24.
assert.deepEqual(inZone('2026-12-11T05:00:00Z', NY), { date: '2026-12-11', minutes: 0 });
// A stamp that is not an instant is null: a bare date, and nonsense.
assert.equal(inZone('2026-12-11', NY), null);
assert.equal(inZone('next tuesday', NY), null);
assert.equal(inZone(undefined, NY), null);

const answer = {
  zone: NY,
  read_at: '2026-12-11T19:14:00Z',
  accounts: [
    {
      account: 'work',
      calendars: [
        { id: 'primary', name: 'Work', is_primary: true, can_edit: true, events: [
          { event_id: 'a', title: 'Standup', start_time: '2026-12-08T14:00:00Z', end_time: '2026-12-08T14:30:00Z', is_all_day: false },
          { event_id: 'b', title: 'Review', start_time: '2026-12-08T14:15:00Z', end_time: '2026-12-08T15:00:00Z', is_all_day: false },
          { event_id: 'c', title: 'Late dinner', start_time: '2026-12-10T02:00:00Z', end_time: '2026-12-10T06:30:00Z', is_all_day: false },
          { event_id: 'd', title: 'Retreat', start_time: '2026-12-05', end_time: '2026-12-09', is_all_day: true },
          { event_id: 'e', title: 'Broken', start_time: 'soon', end_time: 'later', is_all_day: false },
        ] },
        { id: 'team', name: 'Team', is_primary: false, can_edit: false, error: '503', events: [
          { event_id: 'f', title: 'Holiday', start_time: '2026-12-11', end_time: '2026-12-12', is_all_day: true },
        ], stale_since: '2026-12-11T15:00:00Z' },
        { id: 'gone', name: 'Gone', error: '403' },
      ],
    },
    { account: 'home', calendars: [], error: 'token revoked' },
  ],
};

// Layers keep every account and calendar, read or not, and count only what was read.
const ls = layers(answer);
assert.equal(ls.length, 2);
assert.equal(ls[0].calendars[0].count, 5);
assert.equal(ls[0].calendars[1].stale_since, '2026-12-11T15:00:00Z');
assert.equal(ls[0].calendars[2].count, null, 'unread is not zero');
assert.equal(ls[0].calendars[2].error, '403');
assert.equal(ls[1].error, 'token revoked');
assert.deepEqual(ls[1].calendars, []);
// The same calendar id in two accounts is two layers.
assert.notEqual(layerKey('work', 'primary'), layerKey('home', 'primary'));

// Events carry their layer; a hidden layer's are left out.
assert.equal(eventsOf(answer).length, 6);
const hidden = new Set([layerKey('work', 'team')]);
assert.equal(eventsOf(answer, hidden).length, 5);
assert.ok(eventsOf(answer).every((e) => e.account === 'work' && e.layer && e.key));
assert.deepEqual(eventsOf(null), []);

// The week of Mon 7 Dec.
const week = placeWeek(eventsOf(answer), '2026-12-07', NY);
assert.equal(week.days.length, 7);
// Tue 8: two overlapping meetings share the day's width.
const tue = week.days[1].timed;
assert.equal(tue.length, 2);
assert.deepEqual(tue.map((s) => [s.event.event_id, s.start, s.end, s.col, s.cols]), [['a', 540, 570, 0, 2], ['b', 555, 600, 1, 2]]);
// The dinner starts 9pm Wed and ends 1:30am Thu: one segment on each day.
const wed = week.days[2].timed;
const thu = week.days[3].timed;
assert.deepEqual([wed[0].start, wed[0].end, wed[0].continues], [21 * 60, DAY_MINUTES, true]);
assert.deepEqual([thu[0].start, thu[0].end, thu[0].continued], [0, 90, true]);
// The retreat began the Saturday before and its exclusive end is Wed: Mon–Tue here.
const retreat = week.allDay.find((b) => b.event.event_id === 'd');
assert.deepEqual([retreat.from, retreat.to, retreat.before, retreat.after], [0, 1, true, false]);
const holiday = week.allDay.find((b) => b.event.event_id === 'f');
assert.deepEqual([holiday.from, holiday.to, holiday.row], [4, 4, 0]);
// The one whose stamps could not be read is counted, not dropped.
assert.deepEqual(week.unplaced.map((e) => e.event_id), ['e']);

// An event ending exactly at midnight is the day before's, not a sliver on the next.
const midnight = placeWeek([{ event_id: 'm', start_time: '2026-12-08T03:00:00Z', end_time: '2026-12-08T05:00:00Z', is_all_day: false }], '2026-12-07', NY);
assert.equal(midnight.days[0].timed.length, 1);
assert.deepEqual([midnight.days[0].timed[0].start, midnight.days[0].timed[0].end], [22 * 60, DAY_MINUTES]);
assert.equal(midnight.days[1].timed.length, 0);

// A week the event is not in draws nothing of it, and an all-day running past Sunday is clipped.
assert.equal(placeWeek(eventsOf(answer), '2026-12-14', NY).allDay.length, 0);
const long = placeWeek([{ event_id: 'l', start_time: '2026-12-12', end_time: '2026-12-20', is_all_day: true }], '2026-12-07', NY);
assert.deepEqual([long.allDay[0].from, long.allDay[0].to, long.allDay[0].after], [5, 6, true]);
// An all-day with no usable end is one day; one with no usable start is unplaced.
assert.deepEqual(placeWeek([{ event_id: 'n', start_time: '2026-12-09', end_time: '', is_all_day: true }], '2026-12-07', NY).allDay.map((b) => [b.from, b.to]), [[2, 2]]);
assert.equal(placeWeek([{ event_id: 'x', start_time: 'soon', end_time: '', is_all_day: true }], '2026-12-07', NY).unplaced.length, 1);
// Overlapping all-day bars stack.
const stack = placeWeek([
  { event_id: '1', title: 'a', start_time: '2026-12-07', end_time: '2026-12-10', is_all_day: true },
  { event_id: '2', title: 'b', start_time: '2026-12-08', end_time: '2026-12-09', is_all_day: true },
  { event_id: '3', title: 'c', start_time: '2026-12-11', end_time: '2026-12-12', is_all_day: true },
], '2026-12-07', NY).allDay;
assert.deepEqual(stack.map((b) => b.row), [0, 1, 0]);

// An all-day event whose end is not a date is drawn as one day, and its
// detail line agrees rather than throwing (review of #998): the server
// passes ten bytes of an unreadable stamp through on purpose.
const badEnd = { event_id: 'q', is_all_day: true, start_time: '2026-12-09', end_time: 'next tuesd' };
assert.deepEqual(placeWeek([badEnd], '2026-12-07', NY).allDay.map((b) => [b.from, b.to]), [[2, 2]]);
assert.equal(whenLine(badEnd, NY), 'Wed 9 · all day');
assert.equal(whenLine({ is_all_day: true, start_time: 'soon', end_time: '' }, NY), 'time could not be read');
// A date that is shaped like one and is not one is unplaced, not a thrown
// render or a bar at NaN% (review of #998).
for (const bad of ['2026-13-01', '2026-02-30']) {
  const w = placeWeek([{ event_id: 'z', is_all_day: true, start_time: bad, end_time: '' }], '2026-12-07', NY);
  assert.equal(w.unplaced.length, 1, bad);
  assert.equal(whenLine({ is_all_day: true, start_time: bad, end_time: '' }, NY), 'time could not be read');
}
// A timed event that ends before it starts is counted as not drawn, never dropped.
const inverted = placeWeek([{ event_id: 'r', start_time: '2026-12-09T15:00:00Z', end_time: '2026-12-08T15:00:00Z' }], '2026-12-07', NY);
assert.deepEqual(inverted.unplaced.map((e) => e.event_id), ['r']);
assert.ok(inverted.days.every((d) => d.timed.length === 0));
const sameDay = placeWeek([{ event_id: 's', start_time: '2026-12-09T15:00:00Z', end_time: '2026-12-09T14:00:00Z' }], '2026-12-07', NY);
assert.equal(sameDay.unplaced.length, 1);

// Packing: three in a chain where the third fits back under the first.
const chain = pack([{ start: 0, end: 60 }, { start: 30, end: 90 }, { start: 60, end: 120 }]);
assert.deepEqual(chain.map((s) => [s.col, s.cols]), [[0, 2], [1, 2], [0, 2]]);
// Apart, each has the day's width.
assert.deepEqual(pack([{ start: 0, end: 60 }, { start: 60, end: 120 }]).map((s) => s.cols), [1, 1]);
// Two five-minute events a minute apart would print over each other: side by side.
assert.deepEqual(pack([{ start: 600, end: 605 }, { start: 606, end: 610 }]).map((s) => s.col), [0, 1]);

// The grid folds before it counts columns, holds or all-day rows. Opening
// the block must still give the very event that can be edited.
{
  const date = '2031-05-05';
  const event = (key, layer, start, end) => ({
    key, layer, title: 'Tour', start_time: `${date}T${start}:00Z`, end_time: `${date}T${end}:00Z`,
  });
  const partner = event('a', 'shared', '09:30', '10:00');
  const mine = event('b', 'work', '09:30', '10:00');
  const long = event('c', 'work', '09:00', '12:00');
  const bar = { ...partner, key: 'd', is_all_day: true, start_time: date, end_time: '2031-05-07' };
  const ownBar = { ...bar, key: 'e', layer: 'work' };
  const editable = (e) => e.layer === 'work';
  const grid = placeDays([partner, mine, long, bar, ownBar], [date], 'UTC', editable);
  const timed = grid.days[0].timed;
  assert.equal(timed.length, 2);
  assert.equal(timed[0].hold, false); // one meeting inside, held twice
  assert.equal(timed[1].event, mine);
  assert.deepEqual(timed[1].layers, ['shared', 'work']);
  assert.equal(timed[1].cols, 2);
  assert.equal(grid.allDay.length, 1);
  assert.equal(grid.allDay[0].event, ownBar);
  assert.deepEqual(grid.allDay[0].layers, ['shared', 'work']);
  const { agendaRows } = await import('../src/lib/calendar.js');
  const agenda = agendaRows(timed, grid.allDay);
  assert.deepEqual(agenda.rows.map((r) => r.event.key), ['e', 'c', 'b']);
  assert.deepEqual(agenda.rows.map((r) => r.layers), [['shared', 'work'], ['work'], ['shared', 'work']]);
  const place = (...events) => placeDays(events, [date], 'UTC').days[0].timed;
  assert.equal(place(partner, mine)[0].event, partner);
  assert.equal(placeMonth([partner, mine], '2031-05', 'UTC').weeks.flat().find((c) => c.date === date).items.length, 2);
  assert.equal(place(mine, { ...partner, layer: 'work' }).length, 2);
  assert.equal(place(mine, { ...partner, status: 'cancelled' }).length, 2);
  assert.equal(place(mine, { ...partner, kind: 'pending' }).length, 2);
  assert.equal(place({ ...mine, title: '' }, { ...partner, title: '' }).length, 2);
  // Both draw from midnight, but only one started yesterday.
  assert.equal(place({ ...mine, start_time: '2031-05-04T23:00:00Z' }, { ...partner, start_time: '2031-05-05T00:00:00Z' }).length, 2);
  assert.equal(place({ ...mine, end_time: '2031-05-06T00:00:00Z' }, { ...partner, end_time: '2031-05-06T01:00:00Z' }).length, 2);
  // The previous evening doesn't count towards today's threshold.
  const night = { ...long, start_time: '2031-05-04T22:00:00Z' };
  const early = [event('f', 'work', '00:30', '01:00'), event('g', 'work', '01:30', '02:00')];
  assert.equal(place({ ...night, end_time: '2031-05-05T02:59:00Z' }, ...early)[0].hold, false);
  assert.equal(place({ ...night, end_time: '2031-05-05T03:00:00Z' }, ...early)[0].hold, true);
}

{
  const seg = (start, end) => ({ start, end });
  const holds = (...segments) => pack(segments).filter((s) => s.hold);
  assert.equal(holds(seg(0, 179), seg(0, 60), seg(90, 120)).length, 0);
  assert.equal(holds(seg(0, 180), seg(0, 60), seg(90, 180)).length, 1);
  assert.equal(holds(seg(0, 180), seg(30, 90)).length, 0);
  assert.equal(holds(seg(0, 180), seg(30, 90), seg(100, 181)).length, 0);
  const inside = [seg(45, 90), seg(60, 120), seg(135, 180)];
  const columns = (ss) => ss.map((s) => [s.col, s.cols, s.wide]);
  const alone = columns(pack(inside));
  assert.deepEqual(inside, [seg(45, 90), seg(60, 120), seg(135, 180)]);
  const together = pack([seg(0, 180), seg(30, 240), ...inside]);
  assert.deepEqual(columns(together.filter((s) => s.hold)), [[0, 2, 1], [1, 2, 1]]);
  assert.deepEqual(columns(together.filter((s) => !s.hold)), alone);
  // Two equal long spans with two shorter bookings are both bands.
  assert.equal(holds(seg(0, 180), seg(0, 180), seg(20, 40), seg(50, 80)).length, 2);

  // An early three-way clash leaves column 2 empty beside the late event.
  const late = (...more) => pack([seg(0, 150), seg(0, 45), seg(0, 30), seg(60, 100), ...more]).find((s) => s.start === 60);
  assert.deepEqual(columns([late()]), [[1, 3, 2]]);
  assert.equal(late(seg(0, 25)).wide, 3);
  assert.equal(late(seg(95, 120)).wide, 1);
  assert.equal(late(seg(100, 120)).wide, 2);
  // A later neighbour in the last five minutes of the minimum drawn height.
  assert.equal(pack([seg(0, 120), seg(30, 35), seg(45, 60)])[1].wide, 1);
}

assert.equal(clock(0), '12am');
assert.equal(clock(9 * 60), '9am');
assert.equal(clock(12 * 60), '12pm');
assert.equal(clock(13 * 60 + 5), '1:05pm');
assert.equal(clock(DAY_MINUTES), '12am');

assert.equal(weekLabel('2026-12-07'), 'Dec 7 – 13, 2026');
assert.equal(weekLabel('2026-11-30'), 'Nov 30 – Dec 6, 2026');
assert.equal(weekLabel('2026-12-28'), 'Dec 28, 2026 – Jan 3, 2027');
assert.equal(dayLabel('2026-12-07'), 'Mon 7');

const [a, , c, d] = answer.accounts[0].calendars[0].events;
assert.equal(whenLine(a, NY), 'Tue 8 · 9am – 9:30am');
assert.equal(whenLine(c, NY), 'Wed 9 9pm – Thu 10 1:30am');
assert.equal(whenLine(d, NY), 'Sat 5 – Tue 8 · all day');
assert.equal(whenLine({ is_all_day: true, start_time: '2026-12-11', end_time: '2026-12-12' }, NY), 'Fri 11 · all day');
assert.equal(whenLine({ start_time: 'soon', end_time: 'later' }, NY), 'time could not be read');

// The header says when the rows were read, in the owner's zone.
const sameDay2 = new Date('2026-12-11T22:00:00Z');
assert.equal(asOf(answer, sameDay2), 'as of 2:14pm');
// A read from another day says which day: `serve` runs for weeks, and a
// three-day-old read shown as "2:14pm" reads as this afternoon (review of #998).
const later = new Date('2026-12-14T15:00:00Z');
assert.equal(asOf(answer, later), 'as of Fri 11, 2:14pm');
// Evening in New York is already tomorrow in UTC: still the owner's same day.
assert.equal(asOf(answer, new Date('2026-12-12T03:00:00Z')), 'as of 2:14pm');
assert.equal(asOf(null), '');
assert.equal(ageSeconds(answer, Date.parse('2026-12-11T19:15:30Z')), 90);
assert.equal(ageSeconds({}), Infinity);

// What could not be read says whether anything older is on the page.
const t = troubles({ ...answer, refresh_error: 'the provider is down' }, sameDay2);
assert.equal(t.length, 4);
assert.equal(t[0], 'Could not refresh: the provider is down — showing what was read at 2:14pm.');
assert.equal(t[1], 'work · Team could not be read: 503 — showing what was read at 10am.');
assert.equal(t[2], 'work · Gone could not be read: 403 — nothing to show for it.');
assert.equal(t[3], 'home could not be read: token revoked — nothing to show for it.');
assert.deepEqual(troubles({ zone: NY, accounts: [] }), []);
assert.equal(mayAdopt(0, 0, 2, 2), true);
assert.equal(mayAdopt(0, 1, 2, 2), false, 'a tap is out');
assert.equal(mayAdopt(1, 0, 2, 2), false, 'a tap was out when the read began, answered since');
assert.equal(mayAdopt(0, 0, 2, 3), false, 'a tap was made while this was read');
assert.deepEqual(troubles({ zone: NY, accounts: [], skip_error: 'install both' }), ['The calendars you left out are still being read: install both.']);
const old = troubles({ ...answer, refresh_error: 'the provider is down' }, later);
assert.equal(old[0], 'Could not refresh: the provider is down — showing what was read on Fri 11 at 2:14pm.');
assert.equal(old[1], 'work · Team could not be read: 503 — showing what was read on Fri 11 at 10am.');

// Every layer has its own hue, steady across reads of the same list.
const hues = layerHues(answer);
assert.equal(hues.size, 3);
assert.equal(new Set(hues.values()).size, 3);
assert.deepEqual([...layerHues(answer)], [...hues]);
assert.equal(hues.get(layerKey('work', 'primary')), 258);
// Twenty calendars stay at least a few degrees apart.
const many = layerHues({ accounts: [{ account: 'a', calendars: Array.from({ length: 20 }, (_, i) => ({ id: `c${i}` })) }] });
const sorted = [...many.values()].sort((x, y) => x - y);
assert.ok(sorted.every((h, i) => i === 0 || h - sorted[i - 1] >= 8), String(sorted));
assert.equal(layerHues(null).size, 0);


// The view before the owner picks one, and after.
{
  assert.equal(viewOf(null, true), 'week');
  assert.equal(viewOf(null, false), 'day');
  assert.equal(viewOf('month', false), 'month');
  assert.equal(viewOf('agenda', true), 'week');
}

// The owner's edits: forms in wall clock, and only what changed is sent.
{
  const { draftAt, draftOf, editBody, deleteBody, guestLine, guestsOf, reached, shifted } = await import('../src/lib/calendar.js');
  const cal = { account: 'work', id: 'c' };
  const fresh = draftAt('2026-12-15', 9 * 60 + 40, cal);
  assert.deepEqual([fresh.date, fresh.start, fresh.end_date, fresh.end], ['2026-12-15', '09:30', '2026-12-15', '10:30']);
  // The last half hour of a day ends on the next one.
  const late = draftAt('2026-12-31', 1439, cal);
  assert.deepEqual([late.start, late.end_date, late.end], ['23:30', '2027-01-01', '00:30']);

  assert.equal(editBody(fresh).error, 'Give it a title.');
  assert.deepEqual(editBody({ ...fresh, title: ' Lunch ', location: ' ' }).body, {
    op: 'create', account: 'work', calendar_id: 'c', title: 'Lunch',
    all_day: false, start_time: '2026-12-15T09:30:00', end_time: '2026-12-15T10:30:00',
  });
  // A rule rides a create: once sends none, and what the server would
  // refuse is said while the form is open. 15 December 2026 is a Tuesday.
  assert.equal(fresh.repeat, 'none');
  assert.equal(editBody({ ...fresh, title: 'x' }).body.repeat, undefined);
  assert.deepEqual(editBody({ ...fresh, title: 'x', repeat: 'weekly', until: '2027-01-31' }).body.repeat, { every: 'weekly', until: '2027-01-31' });
  assert.deepEqual(editBody({ ...fresh, title: 'x', repeat: 'weekdays' }).body.repeat, { every: 'weekdays', until: null });
  assert.ok(editBody({ ...fresh, title: 'x', repeat: 'daily', until: '2026-12-14' }).error);
  assert.ok(editBody({ ...fresh, title: 'x', repeat: 'fortnightly' }).error);
  assert.ok(editBody({ ...fresh, title: 'x', date: '2026-12-29', end_date: '2026-12-29', repeat: 'monthly' }).error);
  assert.ok(editBody({ ...fresh, title: 'x', date: '2028-02-29', end_date: '2028-02-29', repeat: 'yearly' }).error);
  assert.ok(editBody({ ...fresh, title: 'x', date: '2026-12-28', end_date: '2026-12-28', repeat: 'monthly' }).body);
  assert.ok(editBody({ ...fresh, title: 'x', date: '2026-12-19', end_date: '2026-12-19', repeat: 'weekdays' }).error);
  assert.ok(editBody({ ...fresh, title: 'x', end: '09:30' }).error);
  assert.ok(editBody({ ...fresh, title: 'x', date: '2026-02-30' }).error);
  assert.ok(editBody({ ...fresh, title: 'x', start: '25:00' }).error);
  // All day: the last day is inclusive in the form and exclusive on the wire.
  const days = editBody({ ...fresh, title: 'Trip', all_day: true, end_date: '2026-12-17' }).body;
  assert.deepEqual([days.all_day, days.start_time, days.end_time], [true, '2026-12-15', '2026-12-18']);
  assert.ok(editBody({ ...fresh, title: 'Trip', all_day: true, end_date: '2026-12-14' }).error);

  // A change: the form opens in the owner's zone, and sends only the delta.
  const ev = {
    account: 'work', calendar_id: 'c', event_id: 'e1', title: 'Review', description: 'a preview of a longer bo',
    start_time: '2026-12-15T19:00:00Z', end_time: '2026-12-15T20:00:00Z', is_all_day: false,
  };
  const was = draftOf(ev, 'America/New_York');
  assert.deepEqual([was.date, was.start, was.end], ['2026-12-15', '14:00', '15:00']);
  assert.deepEqual(editBody({ ...was }, was), { same: true });
  assert.deepEqual(editBody({ ...was, title: 'Review 2' }, was).body, { op: 'update', account: 'work', calendar_id: 'c', event_id: 'e1', title: 'Review 2' });
  // Guests are typed as addresses and sent as the whole list: on a create
  // when there are any, on a change only when the list is another list.
  assert.deepEqual(guestsOf(' wen@lab.example.edu, ito@example.org;WEN@lab.example.edu ').list, ['wen@lab.example.edu', 'ito@example.org']);
  assert.deepEqual(guestsOf('').list, []);
  assert.ok(guestsOf(Array(101).fill('a@x.org').join(' ')).error);
  assert.ok(guestsOf(`${'a'.repeat(250)}@x.org`).error);
  for (const bad of ['wen', 'wen@lab', '@example.org', 'a@b@example.org', 'wen@.org', 'wen@lab.']) assert.ok(guestsOf(bad).error, bad);
  assert.deepEqual(editBody({ ...fresh, title: 'x', guests_text: 'wen@lab.example.edu' }).body.attendees, ['wen@lab.example.edu']);
  assert.equal(editBody({ ...fresh, title: 'x' }).body.attendees, undefined);
  assert.ok(editBody({ ...fresh, title: 'x', guests_text: 'wen' }).error);
  const withGuests = { ...was, guests_text: 'wen@lab.example.edu, ito@example.org' };
  assert.deepEqual(editBody({ ...withGuests, guests_text: 'ito@example.org  Wen@lab.example.edu' }, withGuests), { same: true });
  assert.deepEqual(editBody({ ...withGuests, guests_text: 'ito@example.org' }, withGuests).body.attendees, ['ito@example.org']);
  assert.deepEqual(editBody({ ...withGuests, guests_text: '' }, withGuests).body.attendees, []);
  assert.ok(editBody({ ...withGuests, guests_text: '', scope: 'following' }, withGuests).error);
  // A guest the provider reported and the form would not take is left
  // alone by a change that does not touch the field.
  const room = { ...was, guests_text: 'room@localhost' };
  assert.equal(editBody({ ...room, title: 'Review 2' }, room).body.title, 'Review 2');
  assert.equal(editBody({ ...room, title: 'Review 2' }, room).body.attendees, undefined);
  assert.ok(editBody({ ...room, guests_text: 'room@localhost, wen' }, room).error);
  // Everyone a save reaches: who is dropped as well as who is added.
  assert.equal(reached('a@x.org, b@x.org, c@x.org', ['d@x.org']), 4);
  assert.equal(reached('a@x.org, b@x.org', undefined), 2);
  assert.equal(reached('A@x.org', ['a@x.org']), 1);
  assert.equal(reached('', []), 0);
  // A drag is the form with other times: a move keeps the length and
  // snaps to a quarter hour, a pull on the end changes the end alone.
  const base = { ...was, date: '2031-05-06', start: '09:00', end_date: '2031-05-06', end: '10:00' };
  const at = (f) => [f.date, f.start, f.end_date, f.end];
  assert.deepEqual(at(shifted(base, 'move', 2, 97)), ['2031-05-08', '10:30', '2031-05-08', '11:30']);
  assert.deepEqual(at(shifted(base, 'move', -1, -7)), ['2031-05-05', '09:00', '2031-05-05', '10:00']);
  // The start stays in its day, and a late one ends the next morning.
  assert.deepEqual(at(shifted(base, 'move', 0, -2000)), ['2031-05-06', '00:00', '2031-05-06', '01:00']);
  assert.deepEqual(at(shifted(base, 'move', 0, 2000)), ['2031-05-06', '23:45', '2031-05-07', '00:45']);
  assert.deepEqual(at(shifted(base, 'end', 5, 40)), ['2031-05-06', '09:00', '2031-05-06', '10:45']);
  // Never shorter than a step, never past midnight.
  assert.deepEqual(at(shifted(base, 'end', 0, -600)), ['2031-05-06', '09:00', '2031-05-06', '09:15']);
  assert.deepEqual(at(shifted(base, 'end', 0, 6000)), ['2031-05-06', '09:00', '2031-05-07', '00:00']);
  // It lands on the quarter hour, wherever it began.
  const odd = { ...base, start: '09:07', end: '09:37' };
  assert.deepEqual(at(shifted(odd, 'move', 0, 60)), ['2031-05-06', '10:00', '2031-05-06', '10:30']);
  assert.deepEqual(at(shifted(odd, 'end', 0, 40)), ['2031-05-06', '09:07', '2031-05-06', '10:15']);
  // An untitled event moves; the form still asks for a title.
  const bare = { ...base, title: '' };
  assert.ok(editBody(shifted(bare, 'move', 0, 60), bare).error);
  assert.equal(editBody(shifted(bare, 'move', 0, 60), bare, true).body.start_time, '2031-05-06T10:00:00');
  const dragged = shifted(base, 'move', 0, 30);
  assert.equal(dragged.startMin, 570);
  assert.equal(dragged.endMin, 630);
  // It saves as any change does: only the times, and nothing when let go where it began.
  assert.deepEqual(Object.keys(editBody(dragged, base).body).sort(), ['account', 'all_day', 'calendar_id', 'end_time', 'event_id', 'op', 'start_time']);
  assert.deepEqual(editBody(shifted(base, 'move', 0, 4), base), { same: true });
  // One of a series, from this one on: said in the request, never for a
  // change that changes nothing, and not for one that moves the day.
  assert.equal(editBody({ ...was, title: 'Review 2', scope: 'following' }, was).body.scope, 'following');
  assert.equal(editBody({ ...was, title: 'Review 2', scope: 'one' }, was).body.scope, undefined);
  assert.deepEqual(editBody({ ...was, scope: 'following' }, was), { same: true });
  assert.ok(editBody({ ...was, date: '2026-12-25', end_date: '2026-12-25', scope: 'following' }, was).error);
  assert.equal(deleteBody({ account: 'work', calendar_id: 'c', event_id: 'e1' }, true).scope, 'following');
  assert.equal(deleteBody({ account: 'work', calendar_id: 'c', event_id: 'e1' }).scope, undefined);
  // Notes that are a preview of a longer body are never sent back.
  assert.deepEqual(editBody({ ...was, description: 'a preview, edited', notes_locked: true }, was), { same: true });
  assert.equal(editBody({ ...was, description: 'new notes' }, was).body.description, 'new notes');
  const moved = editBody({ ...was, start: '15:00', end: '16:00' }, was).body;
  assert.deepEqual([moved.start_time, moved.end_time, moved.all_day, 'title' in moved, 'description' in moved], ['2026-12-15T15:00:00', '2026-12-15T16:00:00', false, false, false]);
  // An all-day event opens on its inclusive last day.
  const trip = draftOf({ ...ev, is_all_day: true, start_time: '2026-12-15', end_time: '2026-12-18' }, 'America/New_York');
  assert.deepEqual([trip.all_day, trip.date, trip.end_date], [true, '2026-12-15', '2026-12-17']);
  assert.deepEqual(editBody({ ...trip }, trip), { same: true });
  assert.equal(draftOf({ ...ev, start_time: 'soon' }, 'America/New_York'), null);

  assert.deepEqual(deleteBody(ev), { op: 'delete', account: 'work', calendar_id: 'c', event_id: 'e1' });
  assert.equal(guestLine(0, true, true), '');
  assert.equal(guestLine(1, true, true), '1 person will be told.');
  assert.equal(guestLine(3, true, false), '3 people will not be told.');
  // A calendar that cannot stay silent says so whatever was asked.
  assert.equal(guestLine(3, false, false), '3 people will be told.');
}


// Mecha's own layers: a due task is an all-day row, a job's fire a moment.
{
  const { taskEvents, jobEvents, placeDays, TASKS_LAYER, JOBS_LAYER, layerKey } = await import('../src/lib/calendar.js');
  const board = { items: [
    { id: 7, name: 'Send the review', due_at: '2031-05-06', status: 'next', overdue: false },
    { id: 8, name: 'Closed', due_at: '2031-05-06', status: 'done' },
    { id: 9, name: 'No date', due_at: null, status: 'inbox' },
    { id: 10, name: 'Odd date', due_at: 'soon', status: 'next' },
  ] };
  const tasks = taskEvents(board);
  assert.equal(tasks.events.length, 1);
  assert.equal(tasks.unread, 1);
  assert.deepEqual([tasks.events[0].start_time, tasks.events[0].end_time, tasks.events[0].is_all_day, tasks.events[0].kind], ['2031-05-06', '2031-05-07', true, 'task']);
  assert.equal(tasks.events[0].layer, TASKS_LAYER);
  assert.deepEqual(taskEvents(null), { events: [], unread: 0 });
  const jobs = jobEvents({ jobs: [
    { name: 'brief', description: 'Morning brief', dense: false, fires: ['2031-05-06T11:30:00Z', '2031-05-07T11:30:00Z'] },
    { name: 'sweep', description: null, dense: true, fires: [] },
  ], problems: 2 });
  assert.equal(jobs.problems, 2);
  assert.equal(jobEvents(null).problems, 0);
  assert.equal(jobs.events.length, 2);
  assert.deepEqual(jobs.dense, ['sweep']);
  assert.equal(jobs.events[0].title, 'Morning brief');
  assert.equal(jobs.events[0].start_time, jobs.events[0].end_time);
  assert.notEqual(jobs.events[0].key, jobs.events[1].key);
  // No mail account's layer can be one of these.
  assert.notEqual(layerKey('mecha', 'tasks'), TASKS_LAYER);
  assert.notEqual(layerKey('mecha', 'jobs'), JOBS_LAYER);
  // They are placed as events are: the task in the all-day strip, the fire in its day.
  const week = placeDays([...tasks.events, ...jobs.events], ['2031-05-05', '2031-05-06', '2031-05-07'], 'America/New_York');
  assert.equal(week.allDay.length, 1);
  assert.equal(week.days[1].timed.length, 1);
  assert.equal(week.days[1].timed[0].start, 7 * 60 + 30);
  assert.equal(week.unplaced.length, 0);
}

// The pending layer: a staged new event, drawn only when its times can be placed.
{
  const { pendingEvents, placeDays, PENDING_LAYER } = await import('../src/lib/calendar.js');
  const d = (id, tool, start_time, end_time, more = {}) => ({ id, tool, headline: `Draft ${id}`, start_time, end_time, account: 'work', ...more });
  const out = pendingEvents({ pending: [
    d('a', 'mail__calendar_create_event', '2031-05-06T15:00:00+02:00', '2031-05-06T16:30:00+02:00'),
    d('b', 'calendar_create_event', '2031-05-07', null),
    d('c', 'mail__calendar_create_event', '2031-05-07', '2031-05-09'),
    // No offset and a zone Intl does not know leaves nothing to place it by
    // but UTC, which is what the provider would be sent.
    d('e', 'mail__calendar_create_event', '2031-05-06T15:00:00', 'at four'),
    // Ends before it starts, and no end at all.
    d('f', 'mail__calendar_create_event', '2031-05-06T15:00:00Z', '2031-05-06T14:00:00Z'),
    d('g', 'mail__calendar_create_event', '2031-05-06T15:00:00Z', null),
    // Not a create: an update names no whole event.
    d('h', 'mail__calendar_update_event', '2031-05-06T15:00:00Z', '2031-05-06T16:00:00Z'),
    d('i', 'mail__mail_reply', null, null),
  ] });
  assert.deepEqual(out.events.map((e) => e.draft), ['a', 'b', 'c']);
  assert.equal(out.unread, 3);
  assert.deepEqual([out.events[1].start_time, out.events[1].end_time, out.events[1].is_all_day], ['2031-05-07', null, true]);
  // The draft's own all_day wins over the stamps' shape: midnight stamps
  // are the days they name, not an evening block in the owner's zone.
  const flagged = pendingEvents({ pending: [
    d('z', 'mail__calendar_create_event', '2031-05-06T00:00:00Z', '2031-05-07T00:00:00Z', { all_day: true, tainted: true }),
    // The provider takes the date part whether or not there is an offset.
    d('y', 'mail__calendar_create_event', '2031-05-06T00:00:00', '2031-05-07T00:00:00', { all_day: true }),
    d('x', 'mail__calendar_create_event', 'tomorrow', '2031-05-07', { all_day: true }),
  ] });
  assert.deepEqual(flagged.events.map((e) => [e.draft, e.is_all_day, e.start_time, e.end_time, e.tainted]), [['z', true, '2031-05-06', '2031-05-07', true], ['y', true, '2031-05-06', '2031-05-07', false]]);
  assert.equal(flagged.unread, 1);
  // A wall clock with the draft's own zone is an instant: 15:00 in
  // Johannesburg is 9am in New York. With no zone it is UTC, as sent.
  const naive = pendingEvents({ pending: [
    d('n', 'mail__calendar_create_event', '2031-05-06T15:00:00', '2031-05-06T16:30:00', { timezone: 'Africa/Johannesburg' }),
    d('u', 'calendar_create', '2031-05-06T15:00', '2031-05-06T16:00'),
  ] });
  assert.deepEqual(naive.events.map((e) => e.start_time), ['2031-05-06T15:00:00+02:00', '2031-05-06T15:00:00+00:00']);
  assert.equal(naive.unread, 0);
  const placed = placeDays(naive.events, ['2031-05-06'], 'America/New_York').days[0].timed.map((x) => x.start);
  assert.deepEqual(placed.sort((a, b) => a - b), [9 * 60, 11 * 60]);
  const west = placeDays(flagged.events, ['2031-05-05', '2031-05-06'], 'America/New_York');
  assert.deepEqual([west.allDay.length, west.allDay[0].from, west.days[0].timed.length, west.days[1].timed.length], [2, 1, 0, 0]);
  assert.equal(out.events[0].tainted, false);
  assert.equal(out.events[2].end_time, '2031-05-09');
  assert.ok(out.events.every((e) => e.kind === 'pending' && e.layer === PENDING_LAYER));
  assert.deepEqual(pendingEvents(null), { events: [], unread: 0 });
  const week = placeDays(out.events, ['2031-05-06', '2031-05-07'], 'America/New_York');
  assert.equal(week.days[0].timed[0].start, 9 * 60);
  assert.equal(week.allDay.length, 2);
  assert.equal(week.unplaced.length, 0);
}

// Settings → Calendars: the count is over what is listed, and an account
// with a carried-forward list is in it, not beside it.
{
  const { countIncluded } = await import('../src/lib/calendar.js');
  const groups = [
    { account: 'work', calendars: [{ key: 'a' }, { key: 'b' }] },
    { account: 'home', error: 'timed out', calendars: [{ key: 'c' }] },
    { account: 'old', error: 'expired', calendars: [] },
  ];
  assert.deepEqual(countIncluded(groups, { b: true }), { included: 2, total: 3, unread: 1 });
  assert.deepEqual(countIncluded(undefined), { included: 0, total: 0, unread: 0 });
}


// The narrow agenda: an event held on two calendars is one row with both
// layers, mecha's own rows and untitled ones are never folded, and "now"
// marks what is over, what is running and where the line goes.
{
  const { agendaRows } = await import('../src/lib/calendar.js');
  const ev = (key, title, layer, more = {}) => ({ key, title, layer, ...more });
  const at = (event, start, end, more = {}) => ({ event, start, end, continued: false, continues: false, ...more });
  const timed = [
    at(ev('c', 'Lab meeting', 'work'), 720, 780),
    at(ev('a', 'Drop off', 'home'), 495, 525),
    at(ev('b', 'Drop off', 'shared'), 495, 525),
    at(ev('d', 'Lab meeting', 'shared'), 720, 780),
    at(ev('e', 'Lab meeting', 'work'), 780, 840),
    at(ev('f', '', 'home'), 495, 525),
    at(ev('g', '', 'shared'), 495, 525),
    at(ev('h', 'Drop off', 'tasks', { kind: 'task' }), 495, 525),
    at(ev('i', 'Drop off', 'home', { status: 'cancelled' }), 495, 525),
  ];
  const bars = [
    { event: ev('x', 'Conference', 'work', { start_time: '2031-05-05', end_time: '2031-05-07' }) },
    { event: ev('y', 'Conference', 'shared', { start_time: '2031-05-05', end_time: '2031-05-07' }) },
    { event: ev('z', 'Conference', 'home', { start_time: '2031-05-06', end_time: '2031-05-07' }) },
  ];
  const { rows, nowAt } = agendaRows(timed, bars, null);
  assert.equal(nowAt, null);
  assert.deepEqual(rows.map((r) => r.event.key), ['x', 'z', 'a', 'f', 'g', 'h', 'i', 'c', 'e']);
  assert.deepEqual(rows[0].layers, ['work', 'shared']);
  assert.deepEqual(rows[2].layers, ['home', 'shared']);
  assert.deepEqual(rows[7].layers, ['work', 'shared']);
  assert.ok(rows.every((r) => !r.past && !r.current));
  assert.equal(rows[0].allDay, true);

  // 12:30: the morning is over, the noon meeting is running, and the line
  // sits above the first row that has not started.
  const live = agendaRows(timed, bars, 750);
  const by = Object.fromEntries(live.rows.map((r) => [r.event.key, r]));
  assert.equal(by.a.past, true);
  assert.equal(by.c.current, true);
  assert.equal(by.e.past || by.e.current, false);
  assert.equal(by.x.past, false);
  assert.equal(live.rows[live.nowAt].event.key, 'e');
  // After the last one starts, the line goes below everything.
  assert.equal(agendaRows(timed, bars, 1000).nowAt, live.rows.length);
  // Before the first, above the first timed row and below the all-day ones.
  assert.equal(agendaRows(timed, bars, 60).nowAt, 2);
  // A day of all-day events only has no line: it would point at nothing.
  assert.equal(agendaRows([], bars, 750).nowAt, null);
  assert.equal(agendaRows([], [], 750).nowAt, null);
  // Two alike on one calendar are a double booking: both rows stay.
  assert.deepEqual(agendaRows([at(ev('p', 'Twice', 'work'), 60, 120), at(ev('q', 'Twice', 'work'), 60, 120)], [], null).rows.map((r) => r.event.key), ['p', 'q']);
  // The row opens the copy the owner can change, whichever came first, and
  // keeps the first when neither or both can be.
  {
    const pair = [at(ev('ro', 'Review', 'shared'), 60, 120), at(ev('rw', 'Review', 'mine'), 60, 120)];
    const canEdit = (e) => e.layer === 'mine';
    const [row] = agendaRows(pair, [], null, canEdit).rows;
    assert.equal(row.event.key, 'rw');
    assert.deepEqual(row.layers, ['shared', 'mine']);
    assert.equal(agendaRows([...pair].reverse(), [], null, canEdit).rows[0].event.key, 'rw');
    assert.equal(agendaRows(pair, [], null).rows[0].event.key, 'ro');
    assert.equal(agendaRows(pair, [], null, () => true).rows[0].event.key, 'ro');
  }
  // A zero-length event (a reminder) is over once its minute has come, and is never "running".
  {
    const [r] = agendaRows([at(ev('r', 'Reminder', 'work'), 420, 420)], [], 750).rows;
    assert.equal(r.past, true);
    assert.equal(r.current, false);
    assert.equal(agendaRows([at(ev('r', 'Reminder', 'work'), 420, 420)], [], 400).rows[0].past, false);
  }
  {
    const item = (key, start, end) => at(ev(key, key, 'work'), start, end);
    const agenda = (...items) => agendaRows(items, []).rows;
    const touching = agenda(item('a', 0, 5), item('b', 5, 10), item('c', 6, 6));
    assert.ok(touching.every((r) => !r.clash));
    const chain = agenda(item('a', 0, 60), item('b', 30, 90), item('c', 60, 120));
    assert.deepEqual(chain.map((r) => r.clash), [
      { first: true, last: false, atOnce: 2 },
      { first: false, last: false, atOnce: 2 },
      { first: false, last: true, atOnce: 2 },
    ]);
    const triple = agenda(item('a', 0, 60), item('b', 30, 90), item('c', 45, 120));
    assert.equal(triple[0].clash.atOnce, 3);
    // The first event bridges two bookings that do not touch one another.
    const bridge = agenda(item('a', 0, 120), item('b', 30, 60), item('c', 90, 120));
    assert.ok(bridge.every((r) => r.clash.atOnce === 2));
    assert.ok(agendaRows([], bars).rows.every((r) => !r.clash && !r.hold && !r.inside));
    const { rows, nowAt } = agendaRows([
      item('a', 0, 60), item('band', 0, 180), item('b', 30, 90),
      item('out', 150, 200), item('next', 180, 210),
    ], [], 15);
    assert.equal(rows[0].event.key, 'band');
    assert.ok(rows[0].hold && !rows[0].clash && rows[0].current);
    // `next` starts as the band ends, but is joined to `out`, which began inside it.
    assert.deepEqual(rows.map((r) => r.inside), [null, 'band', 'band', 'band', 'band']);
    assert.equal(rows[1].clash.atOnce, 2);
    assert.equal(nowAt, 2);
    // The later hold ends first. The earlier one still covers the next start.
    const nested = agenda(item('outer', 0, 300), item('inner', 30, 210), item('a', 60, 90), item('b', 120, 150), item('c', 210, 240));
    assert.deepEqual(nested.map((r) => r.inside), [null, null, 'inner', 'inner', 'outer']);
  }
}

// Copies fold only when both day-crossing marks agree.
{
  const { agendaRows } = await import('../src/lib/calendar.js');
  const seg = (key, layer, more) => ({ event: { key, title: 'Retreat', layer }, start: 600, end: 1440, continued: false, continues: false, ...more });
  assert.equal(agendaRows([seg('a', 'work', {}), seg('b', 'home', { continues: true })], [], null).rows.length, 2);
  assert.equal(agendaRows([seg('a', 'work', {}), seg('b', 'home', { continued: true })], [], null).rows.length, 2);
  assert.equal(agendaRows([seg('a', 'work', { continues: true }), seg('b', 'home', { continues: true })], [], null).rows.length, 1);
}

// Mecha's own rows and zero-length marks neither make a hold nor end a clash.
{
  const { agendaRows, pack } = await import('../src/lib/calendar.js');
  const seg = (key, start, end, more = {}) => ({ event: { key, title: key, layer: 'work', ...more }, start, end, continued: false, continues: false });
  // Two job fires inside a long event: it is still an ordinary block.
  const long = pack([seg('writing', 840, 1020), seg('fire1', 900, 900, { kind: 'job' }), seg('fire2', 960, 960, { kind: 'job' })]);
  assert.equal(long.find((s) => s.event.key === 'writing').hold, false);
  // A due task with a length does not count either, nor a zero-length reminder.
  assert.equal(pack([seg('writing', 840, 1020), seg('task', 900, 930, { kind: 'task' }), seg('ping', 960, 960)]).find((s) => s.event.key === 'writing').hold, false);
  // One of mecha's own rows is never a hold, whatever it contains.
  assert.equal(pack([seg('job', 0, 240, { kind: 'job' }), seg('a', 30, 60), seg('b', 90, 120)]).find((s) => s.event.key === 'job').hold, false);
  // Two alike with one event inside agree: neither is a band.
  assert.deepEqual(pack([seg('offsite', 0, 240), seg('workshop', 0, 240), seg('talk', 30, 60)]).map((s) => s.hold), [false, false, false]);
  // With two inside, both are.
  assert.deepEqual(pack([seg('offsite', 0, 240), seg('workshop', 0, 240), seg('talk', 30, 60), seg('lunch', 120, 150)]).filter((s) => s.hold).map((s) => s.event.key).sort(), ['offsite', 'workshop']);

  // A job's fire between two overlapping meetings: the clash stands, the
  // fire sits in the run of rows and is not counted.
  const { rows } = agendaRows([seg('standup', 540, 600), seg('digest', 555, 555, { kind: 'job' }), seg('review', 570, 630)], [], null);
  assert.deepEqual(rows.map((r) => r.event.key), ['standup', 'digest', 'review']);
  assert.deepEqual(rows.map((r) => r.clash?.atOnce), [2, 2, 2]);
  assert.deepEqual(rows.map((r) => [r.clash.first, r.clash.last]), [[true, false], [false, false], [false, true]]);
  // A mark after the last member, or between events that do not overlap, joins nothing.
  const after = agendaRows([seg('standup', 540, 600), seg('review', 570, 630), seg('digest', 620, 620, { kind: 'job' }), seg('later', 700, 730)], [], null).rows;
  assert.deepEqual(after.map((r) => r.clash?.atOnce ?? null), [2, 2, null, null]);
  assert.deepEqual(agendaRows([seg('one', 540, 600), seg('digest', 610, 610, { kind: 'job' }), seg('two', 620, 680)], [], null).rows.map((r) => r.clash ?? null), [null, null, null]);
}

// A clash group that runs past a hold's end is drawn at one indent.
{
  const { agendaRows } = await import('../src/lib/calendar.js');
  const seg = (key, start, end) => ({ event: { key, title: key, layer: 'work' }, start, end, continued: false, continues: false });
  const { rows } = agendaRows([seg('H', 540, 720), seg('A', 570, 600), seg('B', 630, 660), seg('C', 700, 760), seg('D', 740, 800), seg('E', 900, 930)], [], null);
  const by = Object.fromEntries(rows.map((r) => [r.event.key, r]));
  assert.equal(by.H.hold, true);
  assert.equal(by.C.inside, 'H');
  assert.equal(by.D.inside, 'H');
  assert.equal(by.D.clash.last, true);
  assert.equal(by.E.inside, null);
}

// Copies fold across what providers spell differently: a status other than
// cancelled, and a title's spacing and capitals.
{
  const { agendaRows } = await import('../src/lib/calendar.js');
  const seg = (key, title, layer, more = {}) => ({ event: { key, title, layer, ...more }, start: 720, end: 780, continued: false, continues: false });
  const rows = (...segs) => agendaRows(segs, [], null).rows;
  assert.equal(rows(seg('a', 'Group meeting', 'work', { status: 'confirmed' }), seg('b', 'Group meeting', 'home', { status: 'tentative' })).length, 1);
  assert.equal(rows(seg('a', 'Group meeting', 'work'), seg('b', 'Group  Meeting ', 'home', { location: 'Room 4' })).length, 1);
  assert.equal(rows(seg('a', 'Group meeting', 'work'), seg('b', 'Group meeting', 'home', { status: 'cancelled' })).length, 2);
  assert.equal(rows(seg('a', 'Group meeting', 'work'), seg('b', 'Group seminar', 'home')).length, 2);
}

console.log('ok   calendar');
