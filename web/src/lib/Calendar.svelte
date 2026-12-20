<script>
  // The calendar (docs/CALENDAR-DESIGN.md), steps 1 and 2: every account's
  // events for a day, a week or a month, read without a model, with a layer
  // per account calendar.
  // The page paints what the server's cache holds and says when it was
  // read, then asks for a live read behind it; an account or a calendar
  // that could not be read is named, and is never drawn as an empty week.
  import { untrack } from 'svelte';
  import { apiFetch as fetch } from './api.js';
  import { calendarView, calendarTaps } from './calendar-view.svelte.js';
  import {
    weekStart, weekDates, weekday, addMonths, nowIn, layers, eventsOf, placeDays, placeMonth, clock, choicesFrom, mayAdopt,
    dayLabel, whenLine, asOf, agendaRows, ageSeconds, troubles, layerHues, DAY_NAMES, MIN_DRAWN, VIEWS, viewOf, monthOf, pageBy, rangeLabel,
    draftAt, draftOf, editBody, deleteBody, guestLine, reached, HOLD_MS, REPEATS, shifted, DAY_MINUTES,
    STALE_AFTER, REFRESH_EVERY, SETTLE_MS, mayRefresh,
    taskEvents, jobEvents, pendingEvents, TASKS_LAYER, JOBS_LAYER, PENDING_LAYER, MECHA_HUES,
  } from './calendar.js';
  import { features } from './features.svelte.js';
  import { isShown } from './features.js';
  import { readDrafts } from './draft-count.svelte.js';

  // Pixels an hour is tall in the grid.
  const HOUR = 48;
  const HOURS = Array.from({ length: 24 }, (_, h) => h);

  // Month → the server's answer for it. Each view reads one month (`monthOf`).
  let answers = $state({});
  // Why the month shown has nothing to show, when it has nothing.
  let error = $state('');
  let loading = $state(false);
  // Months a refresh is in flight for.
  let inFlight = $state({});
  let picked = $state(null);
  // Bumped each minute so "now" moves without a read.
  let minute = $state(0);
  let scroller = $state(null);

  // Before the first answer the owner's zone is not known, so the first
  // week is the browser's; it is corrected once, below, if the two differ.
  const localToday = () => {
    const d = new Date();
    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
  };
  if (!calendarView.day) calendarView.day = localToday();
  let settled = calendarView.day !== localToday();

  const WIDE = '(min-width: 900px)';
  let wide = $state(typeof matchMedia === 'function' && matchMedia(WIDE).matches);
  // Above everything that reads it: the owner's pick, or the screen's default.
  const view = $derived(viewOf(calendarView.view, wide));

  const day = $derived(calendarView.day);
  const monday = $derived(weekStart(day));
  const month = $derived(monthOf(view, day));
  const answer = $derived(answers[month] ?? null);
  const refreshing = $derived(!mayRefresh(inFlight, month));
  const zone = $derived(answer?.zone ?? null);
  // Not drawn: hidden by a tick, or left out altogether.
  const hidden = $derived(
    new Set([
      ...Object.keys(calendarView.hidden).filter((k) => calendarView.hidden[k]),
      ...Object.keys(calendarView.excluded).filter((k) => calendarView.excluded[k]),
    ]),
  );
  const hiddenCount = $derived(Object.keys(calendarView.hidden).filter((k) => calendarView.hidden[k] && !calendarView.excluded[k]).length);
  const groups = $derived(layers(answer));
  const calendarOf = (ev) => groups.flatMap((g) => g.calendars).find((c) => c.key === ev.layer);
  const canEdit = (event) => !!calendarOf(event)?.can_edit;
  // The columns of the hour grid: one day, or the week.
  const dates = $derived(view === 'day' ? [day] : weekDates(monday));
  // Mecha's own layers (§3.2): due tasks and the scheduled jobs' fires.
  // Each is read apart from the calendars, so one that cannot be read says
  // so on its own tick and takes nothing else off the page. The reverse
  // does not hold: they are drawn on the calendars' grid, so with no
  // calendar answer at all (the page's "could not be read" state) there
  // is no grid and they are not shown either. Tasks are offered only
  // while their feature shows.
  let tasksBoard = $state(null);
  let tasksError = $state('');
  let jobsByMonth = $state({});
  let jobsError = $state('');
  const tasksOn = $derived(isShown(features.rows, 'tasks'));
  const tasks = $derived(taskEvents(tasksBoard));
  const eventTitle = (ev) => ev.secondary ? `${ev.title}\n${ev.secondary}` : ev.title || 'untitled';
  const jobs = $derived(jobEvents(jobsByMonth[month]));
  // Staged new events waiting in Drafts, drawn where they would land.
  let outbox = $state(null);
  let pendingError = $state('');
  const waiting = $derived(pendingEvents(outbox));
  const own = $derived([
    ...(tasksOn && !calendarView.off[TASKS_LAYER] ? tasks.events : []),
    ...(!calendarView.off[JOBS_LAYER] ? jobs.events : []),
    ...(!calendarView.off[PENDING_LAYER] ? waiting.events : []),
  ]);
  async function readOutbox() {
    try {
      outbox = await readDrafts();
      pendingError = '';
    } catch (e) {
      pendingError = String(e?.message ?? e);
    }
  }
  function openDraft(id) {
    navigate(`drafts/${encodeURIComponent(id)}`);
  }
  async function readTasks() {
    try {
      const res = await fetch('/api/tasks');
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      tasksBoard = await res.json();
      tasksError = '';
    } catch (e) {
      tasksError = String(e?.message ?? e);
    }
  }
  async function readJobs(m) {
    try {
      const res = await fetch(`/api/calendar/jobs?month=${m}`);
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      const body = await res.json();
      jobsByMonth[m] = body;
      if (m === month) jobsError = body.error ?? '';
    } catch (e) {
      if (m === month) jobsError = String(e?.message ?? e);
    }
  }
  $effect(() => {
    if (tasksOn) untrack(readTasks);
  });
  $effect(() => {
    untrack(readOutbox);
  });
  $effect(() => {
    const m = month;
    untrack(() => readJobs(m));
  });
  // A job's fires are moments, and the month's cells hold three lines: a
  // job that runs daily would take one in every cell, so the month view
  // leaves the fires out and the tick says so.
  const shown = $derived(answer ? [...eventsOf(answer, hidden), ...(view === 'month' ? own.filter((e) => e.kind !== 'job') : own)] : null);
  // Read again on the page's timer, on coming back to it, and on Read
  // again, so a task ticked off or a job switched off elsewhere does not
  // sit beside events read since. A calendar write does not re-read them.
  function readOwn() {
    if (tasksOn) readTasks();
    readJobs(month);
    readOutbox();
  }
  const week = $derived(shown && view !== 'month' ? placeDays(shown, dates, zone, canEdit) : null);
  const monthly = $derived(shown && view === 'month' ? placeMonth(shown, month, zone) : null);
  const unplaced = $derived(week?.unplaced ?? monthly?.unplaced ?? []);
  // Events a month's cell lists before "+n more".
  const CELL_SHOWN = 3;
  const now = $derived.by(() => {
    minute;
    return zone ? nowIn(zone) : null;
  });
  const notes = $derived(answer ? troubles(answer) : []);

  // The week grid needs room for seven columns; under that, the same week
  // is a list. One route, two layouts, as Mail has.
  $effect(() => {
    if (typeof matchMedia !== 'function') return;
    const mq = matchMedia(WIDE);
    const follow = (e) => (wide = e.matches);
    mq.addEventListener('change', follow);
    return () => mq.removeEventListener('change', follow);
  });

  // Why the owner's choices are not in force, as the last answer said; and
  // why a tap was not kept. Two things, so a good read does not take a
  // failed tap's line off the page, nor a tap an unreadable file's.
  let readChoiceError = $state('');
  let tapError = $state('');
  // Which calendars are included at all is chosen in Settings.
  let { navigate } = $props();
  // An answer sets the choices unless a tap leads it (`calendarTaps`).

  async function read(m, refresh = false) {
    const tapsBefore = calendarTaps.n;
    const outBefore = calendarTaps.out;
    const res = await fetch(`/api/calendar/events?month=${m}${refresh ? '&refresh=1' : ''}`);
    if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
    const answer = await res.json();
    const kept = choicesFrom(answer);
    if (kept && mayAdopt(outBefore, calendarTaps.out, tapsBefore, calendarTaps.n)) {
      calendarView.hidden = kept.hidden;
      calendarView.excluded = kept.excluded;
    }
    readChoiceError = answer.choices_error ? `Your calendar choices could not be read, so every calendar is being read: ${answer.choices_error}. Mend or remove that file on the machine mecha runs on.` : '';
    return answer;
  }

  // ------------------------------------------------------------- edits
  // The owner's own create, change and delete (§3.4). A save or a delete
  // is held for HOLD_MS, where Undo (or z) takes it back; then it is sent,
  // and the month is read again from the provider.
  let form = $state(null);
  let formWas = null;
  let formError = $state('');
  let held = $state(null);
  let writeError = $state('');
  let titleField = $state(null);

  // Calendars an event can be made on: writable, and not removed.
  const writable = $derived(groups.flatMap((g) => g.calendars).filter((c) => c.can_edit && !calendarView.excluded[c.key]));

  function openNew(date, minutes) {
    // One that is drawn first: an event added to a hidden calendar would
    // not appear on the page it was added from.
    const drawn = writable.filter((c) => !calendarView.hidden[c.key]);
    const cal = drawn.find((c) => c.primary) ?? drawn[0] ?? writable.find((c) => c.primary) ?? writable[0];
    if (!cal) return;
    picked = null;
    formWas = null;
    formError = '';
    form = draftAt(date, minutes, cal);
  }
  function newNow() {
    const at = now && dates.includes(now.date) ? now : { date: day, minutes: 9 * 60 };
    openNew(at.date, at.minutes + 30);
  }
  function openEdit(ev) {
    const draft = draftOf(ev, zone);
    if (!draft) return;
    formWas = { ...draft };
    formError = '';
    form = { ...draft, guests: ev.attendees?.length ?? 0, quiet: !!calendarOf(ev)?.quiet, notes_locked: !calendarOf(ev)?.notes, one_of_many: !!ev.series_id, scope: 'one' };
    picked = null;
  }
  // A click on an empty part of a day's column starts an event there.
  function slotClick(e, date) {
    // A drag let go over an empty part of a day is a click there too.
    if (dragged || (e.target !== e.currentTarget && !e.target.classList.contains('line'))) return;
    const top = e.clientY - e.currentTarget.getBoundingClientRect().top;
    openNew(date, (top / HOUR) * 60 - 15);
  }
  function save() {
    const out = editBody(form, formWas);
    if (out.error) return (formError = out.error);
    const { quiet = false, title, one_of_many } = form;
    // Everyone the act reaches: who was invited, or who now is.
    const guests = reached(formWas?.guests_text, out.body?.attendees);
    const quietNow = form.op === 'create' ? !!writable.find((c) => c.account === form.account && c.id === form.calendar_id)?.quiet : quiet;
    form = null;
    if (out.same) return;
    const act = out.body.op !== 'create' ? 'Changing' : out.body.repeat ? 'Adding a repeating' : 'Adding';
    hold(out.body, `${act} “${title.trim()}”${reach(one_of_many, out.body.scope === 'following')}`, guests, quietNow);
  }
  // How far an act on one of a series reaches, as the held bar says it.
  const reach = (oneOfMany, following) => (!oneOfMany ? '' : following ? ', this and all following' : ', this one only');
  // An occurrence of a series is deleted by its own id, which leaves the
  // rest of the series as it was; from this one on, the series is ended
  // before it.
  function remove(ev, following = false) {
    picked = null;
    hold(deleteBody(ev, following), `Deleting “${ev.title || 'untitled'}”${reach(!!ev.series_id, following)}. It cannot be brought back once this closes`, ev.attendees?.length ?? 0, !!calendarOf(ev)?.quiet);
  }

  // A drag on the hour grid: an event pulled to another time or day, or
  // its lower edge pulled to another end. It is the form's change with
  // other times, held and undone the same way. Mouse and pen only: a
  // finger on the grid scrolls it. One of a series moves alone.
  let drag = $state(null);
  let dragged = false;
  const mayDrag = (s) =>
    !s.hold && !s.continued && !s.continues && s.event.status !== 'cancelled' && canEdit(s.event);
  function dragStart(e, s, edge) {
    if (e.button !== 0 || e.pointerType === 'touch' || !mayDrag(s)) return;
    const was = draftOf(s.event, zone);
    if (!was || was.all_day) return;
    // An event with no length is given one by its lower edge, not moved:
    // a move would send an end that is its start.
    if (edge === 'move' && was.date === was.end_date && was.start === was.end) return;
    e.stopPropagation();
    // So the release is heard wherever it happens, the window's edge included.
    try {
      e.currentTarget.setPointerCapture?.(e.pointerId);
    } catch {
      // A pointer already gone: the drag ends on the next move.
    }
    drag = { event: s.event, was, edge, x: e.clientX, y: e.clientY, moved: false, form: null };
    window.addEventListener('pointermove', dragMove);
    window.addEventListener('pointerup', dragEnd);
    window.addEventListener('pointercancel', dragDrop);
  }
  function dragMove(e) {
    if (!drag) return;
    // Let go where no `pointerup` was heard (a pen lifted out of range):
    // the drag is dropped, never finished by a later click.
    if (!(e.buttons & 1)) return dragStop(true);
    if (!drag.moved && Math.abs(e.clientX - drag.x) + Math.abs(e.clientY - drag.y) < 5) return;
    const over = document.elementsFromPoint(e.clientX, e.clientY).find((el) => el.classList?.contains('col'))?.dataset.date;
    const from = dates.indexOf(drag.was.date);
    const days = over && from >= 0 && drag.edge === 'move' ? dates.indexOf(over) - from : (drag.days ?? 0);
    drag.moved = true;
    drag.days = days;
    drag.form = shifted(drag.was, drag.edge, days, ((e.clientY - drag.y) / HOUR) * 60);
  }
  const dragDrop = () => dragStop(true);
  // `released`: the button is already up. Escape drops a drag with it
  // still down, and the click comes when it is let go.
  function dragStop(released = false) {
    window.removeEventListener('pointermove', dragMove);
    window.removeEventListener('pointerup', dragEnd);
    window.removeEventListener('pointercancel', dragDrop);
    const d = drag;
    drag = null;
    // The click that ends a drag, finished or dropped, is not a click on
    // the event or on the day under it.
    if (d?.moved) {
      dragged = true;
      const clear = () => setTimeout(() => (dragged = false), 0);
      if (released) clear();
      else window.addEventListener('pointerup', clear, { once: true });
    }
    return d;
  }
  function dragEnd() {
    const d = dragStop(true);
    if (!d?.moved) return;
    // A title is the form's to ask for: an untitled event still moves.
    const out = editBody(d.form, d.was, true);
    if (out.error) return (writeError = `“${d.event.title || 'untitled'}” was not moved: ${out.error}`);
    if (!out.body) return;
    const ev = d.event;
    const name = `“${ev.title || 'untitled'}”`;
    const what = d.edge === 'end' ? `Ending ${name} at ${d.form.end}` : `Moving ${name} to ${dayLabel(d.form.date)}, ${d.form.start}`;
    picked = null;
    hold(out.body, `${what}${reach(!!ev.series_id, false)}`, ev.attendees?.length ?? 0, !!calendarOf(ev)?.quiet);
  }

  function hold(body, label, guests, quiet) {
    // One at a time: a second act sends the first rather than dropping it.
    if (held) send();
    writeError = '';
    held = { body, label, guests, quiet, notify: guests > 0, timer: setTimeout(send, HOLD_MS) };
  }
  function undo() {
    if (!held) return;
    clearTimeout(held.timer);
    held = null;
  }
  async function send(leaving = false) {
    const h = held;
    if (!h) return;
    clearTimeout(h.timer);
    held = null;
    try {
      const res = await fetch('/api/calendar/event', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ...h.body, notify: h.notify }),
        keepalive: leaving,
      });
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      const done = await res.json();
      // A change that went half way is said first: it is the bigger news.
      writeError = done.warning ? `${h.label.split('.')[0]}: ${done.warning}.` : done.record_error ? `The change was made, but could not be recorded: ${done.record_error}` : '';
    } catch (e) {
      if (!leaving) writeError = `${h.label.split('.')[0]} did not go through: ${e.message}`;
      return;
    }
    if (leaving) return;
    // The server dropped every month with the write; so does the page.
    const m = month;
    answers = answers[m] ? { [m]: answers[m] } : {};
    while (!mayRefresh(inFlight, m)) await new Promise((r) => setTimeout(r, 150));
    if (answers[m]) await refresh(m);
    else await show(m);
  }
  // Leaving is not Undo: what was saved is sent, whether the tab is left
  // for another or the page is closed or reloaded under it. Either way
  // nothing here is left to say a refusal on: `writeError` goes with the
  // component, so a write refused after leaving is not reported.
  $effect(() => () => untrack(() => send(true)));
  $effect(() => {
    if (form && titleField) untrack(() => titleField.focus());
  });

  // One calendar's choice, drawn at once and sent to be kept. A choice that
  // could not be kept is put back and said.
  async function choose(c, state) {
    const was = { hidden: !!calendarView.hidden[c.key], excluded: !!calendarView.excluded[c.key] };
    calendarView.hidden[c.key] = state === 'hidden';
    calendarView.excluded[c.key] = state === 'excluded';
    calendarTaps.out += 1;
    calendarTaps.n += 1;
    try {
      const res = await fetch('/api/calendar/choice', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ account: c.account, id: c.id, state }),
      });
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      tapError = '';
    } catch (e) {
      calendarView.hidden[c.key] = was.hidden;
      calendarView.excluded[c.key] = was.excluded;
      tapError = `${c.name}: ${e.message}`;
    } finally {
      calendarTaps.out -= 1;
    }
  }

  async function refresh(m) {
    if (!mayRefresh(inFlight, m)) return;
    inFlight[m] = true;
    try {
      answers[m] = await read(m, true);
      if (m === month) error = '';
    } catch (e) {
      // The route answers 200 with the cached month when a live read fails;
      // reaching here means the request itself did not get through.
      if (answers[m]) answers[m] = { ...answers[m], refresh_error: e.message };
      else if (m === month) error = e.message;
    } finally {
      delete inFlight[m];
    }
  }

  async function show(m) {
    error = '';
    if (!answers[m]) {
      loading = true;
      try {
        answers[m] = await read(m);
      } catch (e) {
        if (m === month) error = e.message;
        return;
      } finally {
        loading = false;
      }
    }
    if (!settled && answers[m]?.zone) {
      // The owner's today, now that the zone is known.
      settled = true;
      const theirs = nowIn(answers[m].zone).date;
      if (theirs !== calendarView.day) {
        calendarView.day = theirs;
        if (monthOf(view, theirs) !== m) return;
      }
    }
    if (ageSeconds(answers[m]) > STALE_AFTER) {
      // Paging back through cached months would otherwise start a refresh
      // for each one passed, and the server reads them one after another.
      await new Promise((r) => setTimeout(r, SETTLE_MS));
      if (m !== month) return;
      await refresh(m);
    }
    // The months either side, so paging does not wait. Quietly: a failure
    // here is found again, and said, when that month is opened.
    for (const near of [addMonths(m, 1), addMonths(m, -1)]) {
      if (m !== month) break;
      if (!answers[near]) {
        try {
          answers[near] = await read(near);
        } catch {
          break;
        }
      }
    }
  }

  $effect(() => {
    const m = month;
    untrack(() => show(m));
  });

  $effect(() => {
    const again = setInterval(() => {
      if (document.visibilityState === 'visible') {
        refresh(month);
        readOwn();
      }
    }, REFRESH_EVERY);
    const tick = setInterval(() => minute++, 60_000);
    const seen = () => {
      if (document.visibilityState === 'visible' && answers[month] && ageSeconds(answers[month]) > STALE_AFTER) {
        refresh(month);
        readOwn();
      }
    };
    document.addEventListener('visibilitychange', seen);
    return () => {
      clearInterval(again);
      clearInterval(tick);
      document.removeEventListener('visibilitychange', seen);
    };
  });

  // Open on the working day, not on midnight.
  // Each time the hour grid is drawn anew: coming back from the month view
  // makes a new one, and it too should open on the morning.
  let scrolled = null;
  $effect(() => {
    if (scroller && week && scrolled !== scroller) {
      scrolled = scroller;
      scroller.scrollTop = 7 * HOUR - 10;
    }
  });

  const page = (n) => {
    picked = null;
    calendarView.day = pageBy(view, day, n);
  };
  const today = () => {
    picked = null;
    calendarView.day = zone ? nowIn(zone).date : localToday();
  };
  const look = (v, at = day) => {
    picked = null;
    calendarView.day = at;
    calendarView.view = v;
  };

  function onkey(e) {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const el = e.target;
    if (el instanceof HTMLElement && (el.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName))) return;
    if (drag) {
      // Nothing else is done from the keyboard with an event in hand.
      if (e.key === 'Escape') dragStop();
      return;
    }
    if (e.key === 'Escape' && form) form = null;
    else if (e.key === 'Escape' && picked) picked = null;
    else if (e.key === 'z' && held) undo();
    else if (e.key === 'ArrowLeft') page(-1);
    else if (e.key === 'ArrowRight') page(1);
    else if (e.key === 't') today();
    else if (e.key === 'd') look('day');
    else if (e.key === 'w') look('week');
    else if (e.key === 'm') look('month');
    else return;
    e.preventDefault();
  }

  const hues = $derived(layerHues(answer));
  const tint = (layer) => `--h: ${MECHA_HUES[layer] ?? hues.get(layer) ?? 258}`;
  // What an event over a hold leaves showing of the band, at the right.
  const BAND_STRIP = 12;
  const span = (s) =>
    `top: ${(s.start / 60) * HOUR}px; height: ${(Math.max(s.end - s.start, MIN_DRAWN) / 60) * HOUR - 2}px; left: calc(${(s.col / s.cols) * 100}% + 1px); width: calc(${(s.wide / s.cols) * 100}% - ${s.banded && s.col + s.wide === s.cols ? BAND_STRIP + 1 : 1}px);`;
  const stale = (e) => groups.some((g) => g.calendars.some((c) => c.key === e.layer && c.stale_since));
  // The two states worth a word in the detail. The field is Google's event
  // status on one provider and Graph's show-as on the other, so naming what
  // is not `confirmed` put "busy" on every ordinary Outlook event.
  const NOTED = ['cancelled', 'tentative'];
  // Only an https link the provider gave is offered as a link.
  const link = (e) => (typeof e.html_link === 'string' && e.html_link.startsWith('https://') ? e.html_link : null);
</script>

<svelte:window onkeydown={onkey} onpagehide={() => send(true)} />

<div class="page">
  <div class="head">
    <span class="title">calendar</span>
    <div class="pager">
      <button class="pg" onclick={() => page(-1)} aria-label="Previous {view}" title="Previous {view} (←)">‹</button>
      <button class="pg word" onclick={today} title="Today (t)">Today</button>
      <button class="pg" onclick={() => page(1)} aria-label="Next {view}" title="Next {view} (→)">›</button>
    </div>
    <div class="views" role="group" aria-label="View">
      {#each VIEWS as v}
        <button class="pg word" class:on={view === v} aria-pressed={view === v} onclick={() => look(v)} title="{v[0].toUpperCase() + v.slice(1)} ({v[0]})">{v[0].toUpperCase() + v.slice(1)}</button>
      {/each}
    </div>
    <span class="range">{rangeLabel(view, day)}</span>
    <span class="grow"></span>
    <span class="asof" aria-live="polite">
      {#if loading}reading your calendars…{:else if refreshing}{asOf(answer)} · refreshing…{:else}{asOf(answer)}{/if}{#if zone} · {zone}{/if}
    </span>
    {#if writable.length}
      <button class="pg word act" onclick={newNow} title="New event">+ New</button>
    {/if}
    {#if answer}
      <button class="pg act" onclick={() => { refresh(month); readOwn(); }} disabled={refreshing} aria-label="Read again" title="Read again">↻</button>
    {/if}
  </div>

  {#each notes as line}
    <div class="warnline">{line}</div>
  {/each}
  {#if readChoiceError}
    <div class="warnline">{readChoiceError}</div>
  {/if}
  {#if tapError}
    <div class="warnline">{tapError}</div>
  {/if}
  {#if writeError}
    <div class="warnline">{writeError} <button class="inline" onclick={() => (writeError = '')}>Dismiss</button></div>
  {/if}
  {#if unplaced.length}
    <div class="warnline">
      {unplaced.length === 1 ? 'One event has' : `${unplaced.length} events have`} a time this page could not read, and {unplaced.length === 1 ? 'is' : 'are'} not drawn: {unplaced.map((e) => e.title || 'untitled').join(', ')}.
    </div>
  {/if}

  {#if error && !answer}
    <div class="empty">
      <p>Your calendars could not be read.</p>
      <p class="why">{error}</p>
      <button class="pg word" onclick={() => show(month)}>Try again</button>
    </div>
  {:else if !answer}
    <div class="empty"><p>Reading your calendars…</p></div>
  {:else}
    <div class="body" class:wide>
      {#snippet layerList()}
        {#each groups as g (g.account)}
          <div class="group">
            <div class="acct" class:hazardtext={g.error}>{g.account}{#if g.error}<span class="sub"> · could not be read</span>{/if}</div>
            {#each g.calendars as c (c.key)}
              {#if !calendarView.excluded[c.key]}
                <label class="layer" style={tint(c.key)} title={c.error ? `Could not be read: ${c.error}` : c.name}>
                  <input
                    type="checkbox"
                    checked={!hidden.has(c.key)}
                    onchange={(e) => choose(c, e.currentTarget.checked ? 'shown' : 'hidden')}
                  />
                  <span class="dot"></span>
                  <span class="lname" class:hazardtext={c.error}>{c.name}</span>
                  <span class="count">{c.count === null ? 'unread' : c.stale_since ? `${c.count} · old` : ''}</span>
                </label>
              {/if}
            {/each}
            {#if !g.calendars.length && !g.error}<div class="sub">no calendars</div>{/if}
            {#if g.calendars.length && g.calendars.every((c) => calendarView.excluded[c.key])}<div class="sub">none included</div>{/if}
          </div>
        {/each}
        <div class="group">
          <div class="acct">mecha</div>
          {#if tasksOn}
            <label class="layer" style={tint(TASKS_LAYER)} title={tasksError ? `Could not be read: ${tasksError}` : 'Open tasks with a due date'}>
              <input type="checkbox" checked={!calendarView.off[TASKS_LAYER]} onchange={(e) => (calendarView.off[TASKS_LAYER] = !e.currentTarget.checked)} />
              <span class="dot"></span>
              <span class="lname" class:hazardtext={tasksError}>Due tasks</span>
              <span class="count">{tasksError ? 'unread' : tasks.unread ? `${tasks.unread} date${tasks.unread === 1 ? '' : 's'} not read` : ''}</span>
            </label>
          {/if}
          <label class="layer" style={tint(JOBS_LAYER)} title={jobsError ? `Could not be read: ${jobsError}` : jobs.problems ? `${jobs.problems} job file${jobs.problems === 1 ? '' : 's'} could not be read; Scheduled jobs names them` : jobs.dense.length ? `Not drawn, as they run too often: ${jobs.dense.join(', ')}` : view === 'month' ? 'Drawn in the day and the week, not in the month' : 'When each scheduled job runs'}>
            <input type="checkbox" checked={!calendarView.off[JOBS_LAYER]} onchange={(e) => (calendarView.off[JOBS_LAYER] = !e.currentTarget.checked)} />
            <span class="dot"></span>
            <span class="lname" class:hazardtext={jobsError || jobs.problems}>Scheduled jobs{jobsByMonth[month]?.pause ? ' (paused)' : ''}</span>
            <span class="count">{jobsError ? 'unread' : jobs.problems ? `${jobs.problems} unread` : jobs.dense.length ? `${jobs.dense.length} too often` : view === 'month' ? 'day and week' : ''}</span>
          </label>
          <label class="layer" style={tint(PENDING_LAYER)} title={pendingError ? `Could not be read: ${pendingError}` : waiting.unread ? 'Some staged events have times that could not be placed; they are in Drafts' : 'New events waiting for you in Drafts'}>
            <input type="checkbox" checked={!calendarView.off[PENDING_LAYER]} onchange={(e) => (calendarView.off[PENDING_LAYER] = !e.currentTarget.checked)} />
            <span class="dot"></span>
            <span class="lname" class:hazardtext={pendingError}>Waiting in Drafts</span>
            <span class="count">{pendingError ? 'unread' : waiting.unread ? `${waiting.unread} not placed` : ''}</span>
          </label>
        </div>
        <button class="chooselink" onclick={() => navigate('settings/calendars')} title="Which calendars are included is set in Settings">Choose calendars…</button>
      {/snippet}

      {#snippet layerDots(item, grid)}
        {#if item.layers.length > 1}
          <span class="lalso" title="On {item.layers.length} calendars">
            {#each item.layers as layer (layer)}
              {#if !grid || layer !== item.event.layer}
                <span class="ldot" style={tint(layer)} aria-hidden="true"></span>
              {/if}
            {/each}
            <span class="sr">On {item.layers.length} calendars</span>
          </span>
        {/if}
      {/snippet}

      {#snippet calendarTitle(event)}
        <span class="mt">{event.title || 'untitled'}{#if event.secondary}<small>{event.secondary}</small>{/if}</span>
      {/snippet}

      {#snippet monthGridView()}
        <div class="month">
          <div class="mhead">
            {#each DAY_NAMES as n}<div class="mh">{n}</div>{/each}
          </div>
          {#each monthly.weeks as cells (cells[0].date)}
            <div class="mweek">
              {#each cells as cell (cell.date)}
                {@const more = cell.items.length - (wide ? Math.min(cell.items.length, CELL_SHOWN) : 0)}
                <div class="mcell" class:out={!cell.inMonth} class:today={now?.date === cell.date}>
                  <button class="mnum" onclick={() => look('day', cell.date)} title="Open {dayLabel(cell.date)}">{Number(cell.date.slice(8))}</button>
                  {#if wide}
                    {#each cell.items.slice(0, CELL_SHOWN) as it (it.event.key)}
                      <button
                        class="mchip"
                        class:solid={it.allDay}
                        class:faint={it.event.status === 'cancelled'}
                        class:stale={stale(it.event)}
                        style={tint(it.event.layer)}
                        title={eventTitle(it.event)}
                        onclick={() => (picked = it.event)}
                      >{#if !it.allDay}<span class="mdot"></span><span class="mw">{it.continued ? '…' : clock(it.start)}</span>{/if}{@render calendarTitle(it.event)}</button>
                    {/each}
                  {/if}
                  {#if more > 0}
                    <button class="mmore" onclick={() => look('day', cell.date)} aria-label="{more} {wide ? 'more ' : ''}{more === 1 ? 'event' : 'events'} on {dayLabel(cell.date)}" title="Open {dayLabel(cell.date)}">{wide ? `+${more} more` : more}</button>
                  {/if}
                </div>
              {/each}
            </div>
          {/each}
        </div>
      {/snippet}

      {#if view === 'month'}
        {#if wide}
          <aside class="layers">{@render layerList()}</aside>
          {@render monthGridView()}
        {:else}
          <div class="list">
            <details class="fold">
              <summary><span class="tri" aria-hidden="true">▸</span> Calendars{#if hiddenCount} · {hiddenCount} hidden{/if}</summary>
              {@render layerList()}
            </details>
            {@render monthGridView()}
          </div>
        {/if}
      {:else if wide || view === 'day'}
        {#if wide}
          <aside class="layers">{@render layerList()}</aside>
        {:else}
          <details class="fold above">
            <summary><span class="tri" aria-hidden="true">▸</span> Calendars{#if hiddenCount} · {hiddenCount} hidden{/if}</summary>
            {@render layerList()}
          </details>
        {/if}
        <div class="grid" class:phone={!wide} style:--band-strip="{BAND_STRIP}px">
          <div class="dayhead">
            <div class="gutter"></div>
            {#each dates as d (d)}
              <button class="dh" class:today={now?.date === d} onclick={() => look('day', d)} disabled={view === 'day'} title={view === 'day' ? '' : `Open ${dayLabel(d)}`}>
                <span class="dn">{DAY_NAMES[weekday(d)]}</span><span class="dd">{Number(d.slice(8))}</span>
              </button>
            {/each}
          </div>
          {#if week.allDay.length}
            <div class="allday">
              <div class="gutter small">all day</div>
              <div class="bars" style:grid-template-columns={`repeat(${dates.length}, minmax(0, 1fr))`}>
                {#each week.allDay as b (b.event.key)}
                  <button
                    class="bar"
                    title={eventTitle(b.event)}
                    class:pend={b.event.kind === 'pending'}
                    class:faint={b.event.status === 'cancelled'}
                    class:stale={stale(b.event)}
                    class:before={b.before}
                    class:after={b.after}
                    style:--extras={b.layers.length - 1}
                    style={tint(b.event.layer)}
                    style:grid-row={b.row + 1}
                    style:grid-column={`${b.from + 1} / ${b.to + 2}`}
                    onclick={() => (picked = b.event)}
                  >{@render calendarTitle(b.event)}{@render layerDots(b, true)}</button>
                {/each}
              </div>
            </div>
          {/if}
          <div class="scroll" bind:this={scroller}>
            <div class="hours" style="height: {24 * HOUR}px">
              <div class="gutter">
                {#each HOURS as h}
                  <div class="hl" style="top: {h * HOUR}px">{h ? clock(h * 60) : ''}</div>
                {/each}
              </div>
              {#each week.days as day (day.date)}
                <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
                <div class="col" data-date={day.date} class:today={now?.date === day.date} class:canadd={writable.length > 0} onclick={(e) => slotClick(e, day.date)}>
                  {#each HOURS as h}
                    <div class="line" style="top: {h * HOUR}px"></div>
                  {/each}
                  {#if now?.date === day.date}
                    <div class="now" style="top: {(now.minutes / 60) * HOUR}px"></div>
                  {/if}
                  {#each day.timed as s (s.event.key + day.date)}
                    <button
                      class="ev"
                      class:hold={s.hold}
                      class:pend={s.event.kind === 'pending'}
                      class:faint={s.event.status === 'cancelled'}
                      class:stale={stale(s.event)}
                      class:short={s.hold || s.end - s.start < 45}
                      class:on={picked?.key === s.event.key}
                      class:lifted={drag?.moved && drag.event.key === s.event.key}
                      style:--extras={s.layers.length - 1}
                      style="{tint(s.event.layer)}; {span(s)}"
                      onpointerdown={(e) => dragStart(e, s, 'move')}
                      onclick={() => !dragged && (picked = s.event)}
                    >
                      <span class="et">{s.event.title || 'untitled'}</span>
                      <span class="ew">{s.continued ? '' : clock(s.start)}{s.continues ? ' →' : ''}</span>
                      {@render layerDots(s, true)}
                      {#if mayDrag(s)}
                        <span class="grip" onpointerdown={(e) => dragStart(e, s, 'end')} aria-hidden="true"></span>
                      {/if}
                    </button>
                  {/each}
                  {#if drag?.form?.date === day.date}
                    <div class="ev ghost" style="{tint(drag.event.layer)}; top: {(drag.form.startMin / 60) * HOUR}px; height: {((Math.min(drag.form.endMin, DAY_MINUTES) - drag.form.startMin) / 60) * HOUR - 2}px; left: 1px; right: 1px">
                      <span class="et">{drag.event.title || 'untitled'}</span>
                      <span class="ew">{drag.form.start} – {drag.form.end}</span>
                    </div>
                  {/if}
                </div>
              {/each}
            </div>
          </div>
        </div>
      {:else}
        <div class="list">
          <details class="fold">
            <summary><span class="tri" aria-hidden="true">▸</span> Calendars{#if hiddenCount} · {hiddenCount} hidden{/if}</summary>
            {@render layerList()}
          </details>
          {#each week.days as day, i (day.date)}
            {@const bars = week.allDay.filter((b) => b.from <= i && b.to >= i)}
            {@const agenda = agendaRows(day.timed, bars, now?.date === day.date ? now.minutes : null)}
            <div class="lday" class:today={now?.date === day.date}>
              <div class="lhead">{dayLabel(day.date)}</div>
              {#each agenda.rows as r, n (r.event.key + day.date)}
                {#if agenda.nowAt === n}<div class="lnow"><span class="sr">Now, </span><span>{clock(now.minutes)}</span></div>{/if}
                <button
                  class="lrow"
                  class:allday={r.allDay}
                  class:cur={r.current}
                  class:pend={r.event.kind === 'pending'}
                  class:faint={r.event.status === 'cancelled'}
                  class:stale={stale(r.event)}
                  style={tint(r.event.layer)}
                  onclick={() => (picked = r.event)}
                >
                  {#if r.allDay}
                    <span class="lw"><span class="ls">all day</span></span>
                  {:else}
                    <span class="lw"><span class="ls">{r.continued ? '…' : clock(r.start)}</span>{#if r.continues || r.end > r.start}<span class="le">{r.continues ? '…' : clock(r.end)}</span>{/if}</span>
                  {/if}
                  <span class="lb">
                    <span class="lt">{r.event.title || 'untitled'}</span>
                    {#if r.event.secondary}<span class="lsub">{r.event.secondary}</span>{/if}
                    {#if !r.allDay && r.event.location}<span class="lsub">{r.event.location}</span>{/if}
                  </span>
                  {@render layerDots(r, false)}
                </button>
              {/each}
              {#if agenda.nowAt !== null && agenda.nowAt === agenda.rows.length && agenda.rows.length}<div class="lnow"><span class="sr">Now, </span><span>{clock(now.minutes)}</span></div>{/if}
              {#if !bars.length && !day.timed.length}<div class="none">nothing</div>{/if}
            </div>
          {/each}
        </div>
      {/if}
    </div>
  {/if}

  {#if picked}
    <div class="detail" role="dialog" aria-label="Event">
      <div class="dtop">
        <span class="dot" style={tint(picked.layer)}></span>
        <span class="dtitle">{picked.title || 'untitled'}</span>
        <button class="pg" onclick={() => (picked = null)} aria-label="Close">×</button>
      </div>
      {#if picked.kind === 'task'}
        {#if picked.secondary}<div class="dline muted">{picked.secondary}</div>{/if}
        <div class="dline">Due {dayLabel(picked.start_time)}{picked.overdue ? ' · overdue' : ''}</div>
        <div class="dline muted">A task{picked.project ? ` in ${picked.project}` : ''}, not an event.</div>
        <div class="dacts"><button class="pg word" onclick={() => navigate('tasks')}>Open Tasks</button></div>
      {:else if picked.kind === 'pending'}
        <div class="dline">{whenLine(picked, zone)}</div>
        <div class="dline muted">Not on a calendar yet: a draft waiting in Drafts{picked.for_account ? ` for ${picked.for_account}` : ''}.{picked.tainted ? ' Written after reading outside content.' : ''}</div>
        <div class="dacts"><button class="pg word" onclick={() => openDraft(picked.draft)}>Open in Drafts</button></div>
      {:else if picked.kind === 'job'}
        <div class="dline">Runs {whenLine(picked, zone).replace(/ – .*$/, '')}</div>
        <div class="dline muted">The scheduled job “{picked.job}”, not an event.</div>
        <div class="dacts"><button class="pg word" onclick={() => navigate('jobs')}>Open Scheduled jobs</button></div>
      {:else}
      <div class="dline">{whenLine(picked, zone)}</div>
      <div class="dline muted">{picked.account} · {picked.calendar_name}{#if NOTED.includes(picked.status)} · {picked.status}{/if}</div>
      {#if picked.location}<div class="dline">{picked.location}</div>{/if}
      {#if picked.attendees?.length}
        <div class="dline muted">{picked.attendees.length === 1 ? '1 person' : `${picked.attendees.length} people`}: {picked.attendees.slice(0, 8).join(', ')}{picked.attendees.length > 8 ? ', …' : ''}</div>
      {/if}
      <!-- Written by whoever sent the invitation: text, never markup. -->
      {#if picked.description}<div class="ddesc">{picked.description}</div>{/if}
      {#if link(picked)}<a class="dlink" href={link(picked)} target="_blank" rel="noopener noreferrer">Open in {picked.account}'s calendar</a>{/if}
      {#if calendarOf(picked)?.can_edit}
        {#if picked.series_id}
          <div class="dline muted">This event repeats. A change or a delete is for this one, or for this and all following.</div>
        {/if}
        {#if !draftOf(picked, zone)}
          <div class="dline muted">Its times could not be read, so it cannot be changed here.</div>
        {:else}
          <div class="dacts">
            <button class="pg word" onclick={() => openEdit(picked)}>Edit</button>
            <button class="pg word danger" onclick={() => remove(picked)}>{picked.series_id ? 'Delete this one' : 'Delete'}</button>
            {#if picked.series_id}<button class="pg word danger" onclick={() => remove(picked, true)}>Delete this and all following</button>{/if}
          </div>
        {/if}
      {/if}
      {/if}
    </div>
  {/if}

  {#if form}
    <form class="detail form" aria-label={form.op === 'create' ? 'New event' : 'Change event'} onsubmit={(e) => { e.preventDefault(); save(); }}>
      <div class="dtop">
        <span class="dtitle">{form.op === 'create' ? 'New event' : 'Change event'}</span>
        <button type="button" class="pg" onclick={() => (form = null)} aria-label="Close">×</button>
      </div>
      <input class="fin" bind:this={titleField} bind:value={form.title} placeholder="Title" aria-label="Title" maxlength="300" />
      {#if form.op === 'create'}
        <label class="frow"><span>Calendar</span>
          <select class="fin" value={`${form.account}\u0000${form.calendar_id}`} onchange={(e) => { const c = writable.find((w) => w.key === e.currentTarget.value); if (c) { form.account = c.account; form.calendar_id = c.id; } }}>
            {#each writable as c (c.key)}
              <option value={c.key}>{c.account} · {c.name}{calendarView.hidden[c.key] ? ' (hidden)' : ''}</option>
            {/each}
          </select>
        </label>
      {/if}
      <label class="fcheck"><input type="checkbox" bind:checked={form.all_day} /> All day</label>
      <div class="frow2">
        <input class="fin" type="date" bind:value={form.date} aria-label="Start day" onchange={() => { if (form.end_date < form.date) form.end_date = form.date; }} />
        {#if !form.all_day}<input class="fin" type="time" step="300" bind:value={form.start} aria-label="Start time" />{/if}
      </div>
      <div class="frow2">
        <input class="fin" type="date" bind:value={form.end_date} aria-label={form.all_day ? 'Last day' : 'End day'} />
        {#if !form.all_day}<input class="fin" type="time" step="300" bind:value={form.end} aria-label="End time" />{/if}
      </div>
      {#if form.op === 'create'}
        <label class="frow"><span>Repeats</span>
          <select class="fin" bind:value={form.repeat}>
            {#each REPEATS as [word, label] (word)}
              <option value={word}>{label}</option>
            {/each}
          </select>
        </label>
        {#if form.repeat !== 'none'}
          <label class="frow"><span>Until</span>
            <input class="fin" type="date" bind:value={form.until} min={form.date} aria-label="Last day it repeats" />
          </label>
          <div class="dline muted">{form.until ? '' : 'With no last day it repeats for good. '}Later, each one is changed or deleted on its own here.</div>
        {/if}
      {/if}
      {#if form.one_of_many}
        <fieldset class="fscope">
          <legend>This event repeats. Change</legend>
          <label class="fcheck"><input type="radio" bind:group={form.scope} value="one" /> Only this one</label>
          <label class="fcheck"><input type="radio" bind:group={form.scope} value="following" /> This and all following</label>
          {#if form.scope === 'following'}
            <div class="dline muted">The series ends before this one and a new one starts here with the change. One-off changes to later ones are not carried over{form.guests ? ', and guests are invited again' : ''}.</div>
          {/if}
        </fieldset>
      {/if}
      <input class="fin" bind:value={form.location} placeholder="Location" aria-label="Location" maxlength="500" />
      {#if form.notes_locked}
        {#if form.description}<div class="ddesc">{form.description}</div>{/if}
        <div class="dline muted">This calendar gives only the start of an event's notes, so they are changed in {form.account}'s own calendar.</div>
      {:else}
        <textarea class="fin" rows="3" bind:value={form.description} placeholder="Notes" aria-label="Notes"></textarea>
      {/if}
      <label class="frow"><span>Guests</span>
        <input class="fin" bind:value={form.guests_text} placeholder="Addresses, separated by commas" aria-label="Guests" autocapitalize="off" autocomplete="off" spellcheck="false" />
      </label>
      {#if (form.guests_text ?? '').trim()}
        <div class="dline muted">{form.op === 'create' ? 'They are invited when this is saved, after the five seconds in which you can undo.' : 'Anyone added is invited, and anyone removed is dropped, when this is saved.'}</div>
      {/if}
      {#if formError}<div class="warnline">{formError}</div>{/if}
      <div class="dacts">
        <button type="submit" class="pg word on">Save</button>
        <button type="button" class="pg word" onclick={() => (form = null)}>Cancel</button>
      </div>
    </form>
  {/if}

  {#if held}
    <div class="held" role="status">
      <div class="hbar" style="animation-duration: {HOLD_MS}ms"></div>
      <span class="hl2">{held.label}.</span>
      {#if held.guests}
        <span class="muted">{guestLine(held.guests, held.quiet, held.notify)}</span>
        {#if held.quiet}
          <button class="pg word" onclick={() => (held.notify = !held.notify)}>{held.notify ? "Don't tell them" : 'Tell them'}</button>
        {/if}
      {/if}
      <span class="grow"></span>
      <button class="pg word" onclick={undo} title="Undo (z)">Undo</button>
    </div>
  {/if}
</div>

<style>
  .page { flex: 1; display: flex; flex-direction: column; min-height: 0; position: relative; color: var(--text); font-family: var(--sans); }
  .head { display: flex; align-items: center; gap: 10px; min-height: 32px; padding: 14px var(--gutter-gear) 8px 20px; flex-wrap: wrap; }
  .title { font-family: var(--mono); font-size: 13px; color: var(--accent-400); }
  .pager { display: flex; align-items: center; gap: 2px; }
  .views { display: flex; align-items: center; gap: 2px; }
  .views .pg.on { background: var(--accent-900); border-color: var(--accent-700); }
  .pg { background: none; border: 1px solid var(--accent-900); border-radius: var(--radius-chip); color: var(--text); font: inherit; font-size: 15px; min-width: 32px; min-height: 32px; cursor: pointer; }
  .pg.word { font-size: 12px; padding: 0 10px; }
  .pg:hover:not(:disabled) { border-color: var(--accent-700); }
  .pg:disabled { opacity: 0.5; cursor: default; }
  .range { font-size: 14px; font-weight: 500; }
  .grow { flex: 1; }
  .asof { font-family: var(--mono); font-size: 11px; color: var(--text-muted); }
  .warnline { margin: 0 20px 6px; font-size: 12px; line-height: 1.45; color: var(--hazard); overflow-wrap: anywhere; }
  .hazardtext { color: var(--hazard); }
  .empty { padding: 40px 20px; text-align: center; color: var(--text-muted); font-size: 14px; }
  .empty .why { font-family: var(--mono); font-size: 12px; color: var(--hazard); overflow-wrap: anywhere; }

  .body { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .body.wide { flex-direction: row; padding: 0 20px 14px; gap: 14px; }

  .layers { width: 210px; flex-shrink: 0; overflow-y: auto; display: flex; flex-direction: column; gap: 14px; padding-top: 4px; }
  .group { display: flex; flex-direction: column; gap: 2px; }
  .acct { font-family: var(--mono); font-size: 11px; letter-spacing: 0.04em; text-transform: uppercase; color: var(--accent-500); margin-bottom: 4px; }
  .sub { text-transform: none; letter-spacing: 0; color: var(--text-muted); font-size: 11px; }
  .chooselink { align-self: flex-start; background: none; border: 0; padding: 2px 0; color: var(--text-muted); font-size: 12px; cursor: pointer; text-decoration: underline; text-underline-offset: 3px; }
  .chooselink:hover { color: var(--text); }
  .layer { display: flex; align-items: center; gap: 7px; min-height: 26px; font-size: 12px; cursor: pointer; }
  .layer input { accent-color: hsl(var(--h) 55% 62%); margin: 0; }
  .dot { width: 8px; height: 8px; border-radius: 50%; background: hsl(var(--h) 55% 62%); flex-shrink: 0; }
  .lname { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .count { font-family: var(--mono); font-size: 10px; color: var(--text-muted); }

  .grid { flex: 1; min-width: 0; display: flex; flex-direction: column; border: 1px solid var(--accent-900); border-radius: var(--radius); background: var(--bg); overflow: hidden; }
  .gutter { width: 52px; flex-shrink: 0; position: relative; }
  .gutter.small { font-family: var(--mono); font-size: 9px; color: var(--text-muted); text-align: right; padding: 6px 6px 0 0; }
  .dayhead { display: flex; border-bottom: 1px solid var(--accent-900); }
  .dh { flex: 1; min-width: 0; padding: 8px 6px; display: flex; align-items: baseline; gap: 6px; border: 0; border-left: 1px solid var(--accent-900); background: none; color: inherit; font: inherit; text-align: left; cursor: pointer; }
  .dh:disabled { cursor: default; }
  .dh:hover:not(:disabled) { background: color-mix(in srgb, var(--accent-900) 35%, transparent); }
  .month { flex: 1; min-width: 0; min-height: 0; display: flex; flex-direction: column; border: 1px solid var(--accent-900); border-radius: var(--radius); background: var(--bg); overflow-x: hidden; overflow-y: auto; }
  .mhead { display: flex; flex-shrink: 0; position: sticky; top: 0; z-index: 1; background: var(--bg); border-bottom: 1px solid var(--accent-900); }
  .mh { flex: 1; min-width: 0; padding: 6px; font-family: var(--mono); font-size: 11px; letter-spacing: 0.04em; text-transform: uppercase; color: var(--text-muted); }
  .mweek { flex: 1 0 auto; min-height: 84px; display: flex; border-bottom: 1px solid var(--accent-900); }
  .mweek:last-child { border-bottom: 0; }
  .mcell { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; padding: 3px; border-left: 1px solid var(--accent-900); overflow: hidden; }
  .mcell:first-child { border-left: 0; }
  .mcell.out { background: color-mix(in srgb, var(--accent-900) 18%, transparent); }
  .mcell.out .mnum { color: var(--text-muted); }
  .mcell.today { background: color-mix(in srgb, var(--accent-900) 35%, transparent); }
  .mcell.today .mnum { color: var(--accent-400); font-weight: 600; }
  .mnum { align-self: flex-start; background: none; border: 0; padding: 1px 4px; border-radius: var(--radius-chip); color: var(--text); font: inherit; font-size: 13px; cursor: pointer; }
  .mnum:hover { background: var(--accent-900); }
  .mchip { display: flex; align-items: center; gap: 4px; min-width: 0; background: none; border: 0; padding: 1px 4px; border-radius: 4px; color: var(--text); font: inherit; font-size: 11.5px; line-height: 1.35; text-align: left; cursor: pointer; }
  .mchip:hover { background: hsl(var(--h) 35% 26% / 0.6); }
  .mchip.solid { background: hsl(var(--h) 35% 26%); }
  .mchip.faint { opacity: 0.5; text-decoration: line-through; }
  .mchip.stale { opacity: 0.7; }
  .mdot { width: 6px; height: 6px; border-radius: 50%; flex-shrink: 0; background: hsl(var(--h) 55% 62%); }
  .mw { flex-shrink: 0; font-family: var(--mono); font-size: 10.5px; color: var(--text-muted); }
  .mt small { display: block; opacity: 0.8; overflow: hidden; text-overflow: ellipsis; }
  .mt { display: block; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .mmore { align-self: flex-start; background: none; border: 0; padding: 0 4px; color: var(--text-muted); font: inherit; font-size: 11px; cursor: pointer; }
  .mmore:hover { color: var(--text); }
  .dn { font-family: var(--mono); font-size: 10px; text-transform: uppercase; letter-spacing: 0.04em; color: var(--text-muted); }
  .dd { font-size: 16px; font-weight: 500; }
  .dh.today .dn, .dh.today .dd { color: var(--accent-400); }
  .allday { display: flex; border-bottom: 1px solid var(--accent-900); }
  .bars { flex: 1; min-width: 0; display: grid; row-gap: 2px; padding: 2px 0; }
  .bar { position: relative; min-height: 20px; margin: 0 2px 0 1px; border: none; border-radius: 4px; background: hsl(var(--h) 35% 26%); color: var(--text); font: inherit; font-size: 11px; text-align: left; padding: 0 6px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; cursor: pointer; }
  .bar.before { border-top-left-radius: 0; border-bottom-left-radius: 0; }
  .bar.after { border-top-right-radius: 0; border-bottom-right-radius: 0; }
  .scroll { flex: 1; min-height: 0; overflow-y: auto; }
  .hours { display: flex; position: relative; }
  .hl { position: absolute; right: 6px; transform: translateY(-50%); font-family: var(--mono); font-size: 10px; color: var(--text-muted); }
  .col { flex: 1; min-width: 0; position: relative; border-left: 1px solid var(--accent-900); }
  .col.today { background: color-mix(in srgb, var(--accent-900) 35%, transparent); }
  .line { position: absolute; left: 0; right: 0; border-top: 1px solid var(--accent-900); opacity: 0.6; }
  .now { position: absolute; left: 0; right: 0; border-top: 2px solid var(--hazard); z-index: 2; pointer-events: none; }
  .ev { position: absolute; box-sizing: border-box; border: none; border-radius: 4px; background: hsl(var(--h) 35% 26%); color: var(--text); font: inherit; text-align: left; padding: 3px 6px; overflow: hidden; display: flex; flex-direction: column; gap: 1px; cursor: pointer; z-index: 1; }
  /* The lower edge, pulled to change when it ends. */
  .grip { position: absolute; left: 0; right: 0; bottom: 0; height: 5px; cursor: ns-resize; }
  .ev.lifted { opacity: 0.35; }
  .ev.ghost { pointer-events: none; z-index: 3; outline: 1px solid hsl(var(--h) 55% 70%); background: hsl(var(--h) 40% 36%); cursor: grabbing; }
  .ev.pend, .bar.pend, .lrow.pend, .lrow.cur.pend { background: hsl(var(--h) 30% 20% / 0.55); outline: 1px dashed hsl(var(--h) 50% 62%); outline-offset: -1px; }
  .ev.short { flex-direction: row; gap: 6px; align-items: baseline; padding-top: 1px; padding-bottom: 1px; }
  .ev:hover, .ev.on, .bar:hover { background: hsl(var(--h) 38% 34%); }
  /* Only a band's label takes the pointer: the rest of it lets a click
     through to the column, so a day under a long hold can still be clicked
     to make an event. */
  .ev.hold { z-index: 0; background: hsl(var(--h) 45% 48% / 0.2); pointer-events: none; }
  .ev.hold .et, .ev.hold .ew { pointer-events: auto; }
  /* The strip an event over the band leaves showing takes the pointer too,
     so a band whose label is covered can still be opened. */
  .ev.hold::after { content: ''; position: absolute; top: 0; bottom: 0; right: 0; width: var(--band-strip); pointer-events: auto; }
  .ev.hold:hover, .ev.hold.on { background: hsl(var(--h) 45% 48% / 0.32); }
  .ev.hold:focus-visible { outline: 2px solid hsl(var(--h) 60% 75%); }
  .ev.hold .et { font-size: 10px; color: hsl(var(--h) 40% 80%); }
  .ev, .bar { padding-right: calc(6px + var(--extras, 0) * 10px); }
  .ev .lalso, .bar .lalso { position: absolute; right: 5px; top: 4px; }
  .et { font-size: 11px; font-weight: 500; line-height: 1.25; overflow: hidden; overflow-wrap: anywhere; }
  .ev.short .et { white-space: nowrap; text-overflow: ellipsis; }
  .ew { font-family: var(--mono); font-size: 9px; color: hsl(var(--h) 40% 80%); white-space: nowrap; }
  .faint { opacity: 0.45; text-decoration: line-through; }
  /* Rows from an earlier read: outlined, so they read as not current. */
  .stale { outline: 1px dashed hsl(var(--h) 45% 60%); outline-offset: -1px; background: hsl(var(--h) 25% 20%); }

  .list { flex: 1; overflow-y: auto; padding: 0 var(--gutter) 24px; display: flex; flex-direction: column; gap: 12px; }
  /* A phone's day is the same hour grid as a wide screen's, one column
     wide: a block's height is its length, and events at once sit side by
     side, narrower. */
  .fold.above { padding: 0 var(--gutter); flex-shrink: 0; }
  /* Open, the list scrolls in its own space and never takes the grid's. */
  .fold.above[open] { max-height: 40vh; overflow-y: auto; }
  .grid.phone { margin: 0 var(--gutter) 10px; }
  .grid.phone .gutter { width: 44px; }
  .grid.phone .ev { padding: 4px calc(6px + var(--extras, 0) * 10px) 4px 6px; }
  .grid.phone .ev .et { font-size: 13.5px; font-weight: 500; }
  .grid.phone .ev.short { padding-top: 1px; padding-bottom: 1px; }
  .grid.phone .ev.short .et { font-size: 12px; }
  .fold { font-size: 13px; }
  .fold summary { cursor: pointer; color: var(--text-muted); min-height: 32px; display: flex; align-items: center; gap: 6px; list-style: none; }
  .fold summary::-webkit-details-marker { display: none; }
  .tri { display: inline-block; transition: transform 0.12s; }
  .fold[open] .tri { transform: rotate(90deg); }
  .fold[open] summary { margin-bottom: 8px; }
  .fold .group { margin-bottom: 10px; }
  .lday { display: flex; flex-direction: column; gap: 5px; }
  .lhead { font-family: var(--mono); font-size: 11px; text-transform: uppercase; letter-spacing: 0.04em; color: var(--text-muted); padding-top: 2px; }
  .lday.today .lhead { color: var(--accent-400); }
  /* The agenda's rows are the grid's blocks laid flat: the calendar's hue
     fills the row, the time sits in one column to run an eye
     down, and the title is the largest thing on it. */
  .lrow { display: flex; align-items: flex-start; gap: 10px; min-height: 46px; box-sizing: border-box; background: hsl(var(--h) 35% 26%); border: none; border-radius: 6px; color: var(--text); font: inherit; text-align: left; padding: 7px 10px 8px; cursor: pointer; }
  .lrow.allday { min-height: 44px; padding-top: 5px; padding-bottom: 5px; align-items: center; }
  .lrow.cur { background: hsl(var(--h) 40% 34%); box-shadow: inset 0 0 0 1px hsl(var(--h) 55% 66%); }
  .lw { flex: 0 0 60px; display: flex; flex-direction: column; gap: 1px; font-family: var(--mono); white-space: nowrap; padding-top: 1px; }
  .ls { font-size: 12.5px; color: var(--text); }
  .le { font-size: 11px; color: hsl(var(--h) 40% 80%); }
  .lb { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .lt { font-size: 14.5px; font-weight: 500; line-height: 1.3; overflow-wrap: anywhere; }
  .lsub { font-size: 11.5px; line-height: 1.3; color: hsl(var(--h) 40% 80%); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .lalso { display: flex; gap: 3px; align-self: center; flex-shrink: 0; }
  /* Said, not shown. */
  .sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  .ldot { width: 7px; height: 7px; border-radius: 50%; background: hsl(var(--h) 55% 62%); }
  /* Where the day has got to: the grid's red line, with the time on it. */
  .lnow { display: flex; align-items: center; gap: 6px; height: 12px; font-family: var(--mono); font-size: 10px; color: var(--hazard); }
  .lnow::after { content: ''; flex: 1; border-top: 2px solid var(--hazard); }
  .none { font-size: 12px; color: var(--text-muted); font-style: italic; }

  .detail { position: absolute; right: 20px; bottom: 20px; width: min(360px, calc(100% - 40px)); max-height: 60%; overflow-y: auto; background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius); padding: 12px 14px; display: flex; flex-direction: column; gap: 6px; z-index: 5; box-shadow: 0 8px 30px rgb(0 0 0 / 0.45); }
  .dtop { display: flex; align-items: center; gap: 8px; }
  .dtitle { flex: 1; min-width: 0; font-size: 14px; font-weight: 500; overflow-wrap: anywhere; }
  .dline { font-size: 12px; line-height: 1.45; overflow-wrap: anywhere; }
  .muted { color: var(--text-muted); }
  .ddesc { font-size: 12px; line-height: 1.5; color: var(--text-muted); white-space: pre-wrap; overflow-wrap: anywhere; border-top: 1px solid var(--accent-900); padding-top: 6px; max-height: 180px; overflow-y: auto; }
  .dlink { font-size: 12px; color: var(--accent-400); }
  .dacts { display: flex; gap: 8px; margin-top: 4px; }
  .pg.danger { border-color: var(--hazard); color: var(--hazard); }
  .col.canadd { cursor: cell; }
  /* Taller than a detail, and its rows keep their height: it scrolls. */
  .form { gap: 8px; max-height: calc(100% - 40px); }
  .form > :global(*) { flex-shrink: 0; }
  .fin { background: var(--bg); color: var(--text); border: 1px solid var(--accent-900); border-radius: var(--radius-chip); font: inherit; font-size: 13px; padding: 6px 8px; min-width: 0; width: 100%; box-sizing: border-box; color-scheme: dark light; }
  .fin:focus { outline: 1px solid var(--accent-400); }
  .frow { display: flex; flex-direction: column; gap: 3px; font-size: 11px; color: var(--text-muted); }
  .frow2 { display: flex; gap: 8px; }
  .fscope { border: 1px solid var(--accent-900); border-radius: var(--radius-chip); padding: 6px 8px; margin: 0; display: flex; flex-direction: column; gap: 4px; }
  .fscope legend { font-size: 11px; color: var(--text-muted); padding: 0 4px; }
  .dacts { flex-wrap: wrap; }
  .fcheck { display: flex; align-items: center; gap: 6px; font-size: 13px; }
  .inline { background: none; border: none; color: var(--accent-400); font: inherit; cursor: pointer; text-decoration: underline; padding: 0; }
  .held { position: absolute; left: 50%; transform: translateX(-50%); bottom: 20px; width: min(560px, calc(100% - 40px)); display: flex; align-items: center; gap: 10px; flex-wrap: wrap; background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius); padding: 10px 12px; font-size: 13px; z-index: 6; box-shadow: 0 8px 30px rgb(0 0 0 / 0.45); overflow: hidden; }
  .hbar { position: absolute; left: 0; top: 0; height: 2px; width: 100%; background: var(--accent-400); transform-origin: left; animation: drain linear forwards; }
  @keyframes drain { from { transform: scaleX(1); } to { transform: scaleX(0); } }
  @media (prefers-reduced-motion: reduce) { .hbar { animation: none; } }
  /* A phone's header in three short rows: the pager with the date, the
     views with the two actions, then when it was read. The tab bar already
     says "calendar". */
  @media (max-width: 899.98px) {
    .head { gap: 8px; padding-top: 10px; padding-bottom: 6px; }
    .head .title, .head .grow { display: none; }
    .range { order: 1; flex: 1 1 120px; min-width: 0; font-size: 15px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .views { order: 2; margin-right: auto; }
    .act { order: 3; }
    .asof { order: 9; flex-basis: 100%; font-size: 10px; }
  }
</style>
