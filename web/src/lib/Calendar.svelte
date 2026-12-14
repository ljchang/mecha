<script>
  // The calendar (docs/CALENDAR-DESIGN.md), step 1: every account's events
  // for a week, read without a model, with a layer per account calendar.
  // The page paints what the server's cache holds and says when it was
  // read, then asks for a live read behind it; an account or a calendar
  // that could not be read is named, and is never drawn as an empty week.
  import { untrack } from 'svelte';
  import { apiFetch as fetch } from './api.js';
  import { calendarView } from './calendar-view.svelte.js';
  import {
    addDays, weekStart, weekDates, monthFor, addMonths, nowIn, layers, eventsOf, placeWeek, clock, choicesFrom,
    weekLabel, dayLabel, whenLine, asOf, ageSeconds, troubles, layerHues, DAY_NAMES, MIN_DRAWN,
    STALE_AFTER, REFRESH_EVERY, SETTLE_MS, mayRefresh,
  } from './calendar.js';

  // Pixels an hour is tall in the grid.
  const HOUR = 48;
  const HOURS = Array.from({ length: 24 }, (_, h) => h);

  // Month → the server's answer for it. A week reads one month (`monthFor`).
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
  if (!calendarView.monday) calendarView.monday = weekStart(localToday());
  let settled = calendarView.monday !== weekStart(localToday());

  const monday = $derived(calendarView.monday);
  const month = $derived(monthFor(monday));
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
  const week = $derived(answer ? placeWeek(eventsOf(answer, hidden), monday, zone) : null);
  const dates = $derived(weekDates(monday));
  const now = $derived.by(() => {
    minute;
    return zone ? nowIn(zone) : null;
  });
  const notes = $derived(answer ? troubles(answer) : []);
  const allDayRows = $derived(week ? Math.max(0, ...week.allDay.map((b) => b.row + 1)) : 0);

  // The week grid needs room for seven columns; under that, the same week
  // is a list. One route, two layouts, as Mail has.
  const WIDE = '(min-width: 900px)';
  let wide = $state(typeof matchMedia === 'function' && matchMedia(WIDE).matches);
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
  // Choosing which calendars are included at all, in place of the list.
  let choosing = $state(false);
  // Whether a calendar was put in or left out since choosing began: the
  // month is read again on Done, once, not on every tick.
  let reread = false;

  async function read(m, refresh = false) {
    const res = await fetch(`/api/calendar/events?month=${m}${refresh ? '&refresh=1' : ''}`);
    if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
    const answer = await res.json();
    // The first answer that carries the choices sets them; after that the
    // page's own taps lead, so a slow answer never undoes one.
    const kept = choicesFrom(answer);
    if (kept && !calendarView.adopted) {
      calendarView.hidden = kept.hidden;
      calendarView.excluded = kept.excluded;
      calendarView.adopted = true;
    }
    readChoiceError = answer.choices_error ? `Your calendar choices could not be read, so every calendar is being read: ${answer.choices_error}` : '';
    return answer;
  }

  // One calendar's choice, drawn at once and sent to be kept. A choice that
  // could not be kept is put back and said.
  async function choose(c, state) {
    const was = { hidden: !!calendarView.hidden[c.key], excluded: !!calendarView.excluded[c.key] };
    calendarView.hidden[c.key] = state === 'hidden';
    calendarView.excluded[c.key] = state === 'excluded';
    if (was.excluded !== (state === 'excluded')) reread = true;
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
    }
  }

  async function doneChoosing() {
    choosing = false;
    if (!reread) return;
    const m = month;
    // The server dropped its months with the change; the other months here
    // were read under the old choice, so they go too.
    answers = answers[m] ? { [m]: answers[m] } : {};
    // A refresh already out was asked for under the old choice, and
    // `refresh` would take it for this one. Wait it out, then read.
    while (!mayRefresh(inFlight, m)) await new Promise((r) => setTimeout(r, 150));
    reread = false;
    if (answers[m]) await refresh(m);
    else await show(m);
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
      const theirs = weekStart(nowIn(answers[m].zone).date);
      if (theirs !== calendarView.monday) {
        calendarView.monday = theirs;
        return;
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
      if (document.visibilityState === 'visible') refresh(month);
    }, REFRESH_EVERY);
    const tick = setInterval(() => minute++, 60_000);
    const seen = () => {
      if (document.visibilityState === 'visible' && answers[month] && ageSeconds(answers[month]) > STALE_AFTER) refresh(month);
    };
    document.addEventListener('visibilitychange', seen);
    return () => {
      clearInterval(again);
      clearInterval(tick);
      document.removeEventListener('visibilitychange', seen);
    };
  });

  // Open on the working day, not on midnight.
  let scrolled = false;
  $effect(() => {
    if (scroller && week && !scrolled) {
      scrolled = true;
      scroller.scrollTop = 7 * HOUR - 10;
    }
  });

  const page = (n) => {
    picked = null;
    calendarView.monday = addDays(monday, 7 * n);
  };
  const today = () => {
    picked = null;
    calendarView.monday = weekStart(zone ? nowIn(zone).date : localToday());
  };

  function onkey(e) {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const el = e.target;
    if (el instanceof HTMLElement && (el.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName))) return;
    if (e.key === 'Escape' && picked) picked = null;
    else if (e.key === 'ArrowLeft') page(-1);
    else if (e.key === 'ArrowRight') page(1);
    else if (e.key === 't') today();
    else return;
    e.preventDefault();
  }

  const hues = $derived(layerHues(answer));
  const tint = (layer) => `--h: ${hues.get(layer) ?? 258}`;
  const span = (s) =>
    `top: ${(s.start / 60) * HOUR}px; height: ${(Math.max(s.end - s.start, MIN_DRAWN) / 60) * HOUR - 2}px; left: calc(${(s.col / s.cols) * 100}% + 1px); width: calc(${100 / s.cols}% - 3px);`;
  const stale = (e) => groups.some((g) => g.calendars.some((c) => c.key === e.layer && c.stale_since));
  // The two states worth a word in the detail. The field is Google's event
  // status on one provider and Graph's show-as on the other, so naming what
  // is not `confirmed` put "busy" on every ordinary Outlook event.
  const NOTED = ['cancelled', 'tentative'];
  // Only an https link the provider gave is offered as a link.
  const link = (e) => (typeof e.html_link === 'string' && e.html_link.startsWith('https://') ? e.html_link : null);
</script>

<svelte:window onkeydown={onkey} />

<div class="page">
  <div class="head">
    <span class="title">calendar</span>
    <div class="pager">
      <button class="pg" onclick={() => page(-1)} aria-label="Previous week" title="Previous week (←)">‹</button>
      <button class="pg word" onclick={today} title="This week (t)">Today</button>
      <button class="pg" onclick={() => page(1)} aria-label="Next week" title="Next week (→)">›</button>
    </div>
    <span class="range">{weekLabel(monday)}</span>
    <span class="grow"></span>
    <span class="asof" aria-live="polite">
      {#if loading}reading your calendars…{:else if refreshing}{asOf(answer)} · refreshing…{:else}{asOf(answer)}{/if}{#if zone} · {zone}{/if}
    </span>
    {#if answer}
      <button class="pg" onclick={() => refresh(month)} disabled={refreshing} aria-label="Read again" title="Read again">↻</button>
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
  {#if week?.unplaced.length}
    <div class="warnline">
      {week.unplaced.length === 1 ? 'One event has' : `${week.unplaced.length} events have`} a time this page could not read, and {week.unplaced.length === 1 ? 'is' : 'are'} not drawn: {week.unplaced.map((e) => e.title || 'untitled').join(', ')}.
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
              {#if choosing}
                <label class="layer" style={tint(c.key)} title={c.name}>
                  <input
                    type="checkbox"
                    checked={!calendarView.excluded[c.key]}
                    onchange={(e) => choose(c, e.currentTarget.checked ? 'shown' : 'excluded')}
                  />
                  <span class="dot"></span>
                  <span class="lname">{c.name}</span>
                </label>
              {:else if !calendarView.excluded[c.key]}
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
            {#if !choosing && g.calendars.length && g.calendars.every((c) => calendarView.excluded[c.key])}<div class="sub">none included</div>{/if}
          </div>
        {/each}
        {#if choosing}
          <div class="choose">
            <p class="sub">Tick the calendars to include. The rest are not read, and stay off this page until you tick them here again.</p>
            <button class="pg word" onclick={doneChoosing}>Done</button>
          </div>
        {:else}
          <button class="chooselink" onclick={() => (choosing = true)}>Choose calendars…</button>
        {/if}
      {/snippet}

      {#if wide}
        <aside class="layers">{@render layerList()}</aside>
        <div class="grid">
          <div class="dayhead">
            <div class="gutter"></div>
            {#each dates as d, i}
              <div class="dh" class:today={now?.date === d}>
                <span class="dn">{DAY_NAMES[i]}</span><span class="dd">{Number(d.slice(8))}</span>
              </div>
            {/each}
          </div>
          {#if allDayRows}
            <div class="allday">
              <div class="gutter small">all day</div>
              <div class="bars" style="height: {allDayRows * 22 + 4}px">
                {#each week.allDay as b (b.event.key)}
                  <button
                    class="bar"
                    class:faint={b.event.status === 'cancelled'}
                    class:stale={stale(b.event)}
                    class:before={b.before}
                    class:after={b.after}
                    style="{tint(b.event.layer)}; left: calc({(b.from / 7) * 100}% + 1px); width: calc({((b.to - b.from + 1) / 7) * 100}% - 3px); top: {b.row * 22 + 2}px"
                    onclick={() => (picked = b.event)}
                  >{b.event.title || 'untitled'}</button>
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
                <div class="col" class:today={now?.date === day.date}>
                  {#each HOURS as h}
                    <div class="line" style="top: {h * HOUR}px"></div>
                  {/each}
                  {#if now?.date === day.date}
                    <div class="now" style="top: {(now.minutes / 60) * HOUR}px"></div>
                  {/if}
                  {#each day.timed as s (s.event.key + day.date)}
                    <button
                      class="ev"
                      class:faint={s.event.status === 'cancelled'}
                      class:stale={stale(s.event)}
                      class:short={s.end - s.start < 45}
                      class:on={picked?.key === s.event.key}
                      style="{tint(s.event.layer)}; {span(s)}"
                      onclick={() => (picked = s.event)}
                    >
                      <span class="et">{s.event.title || 'untitled'}</span>
                      <span class="ew">{s.continued ? '' : clock(s.start)}{s.continues ? ' →' : ''}</span>
                    </button>
                  {/each}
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
            <div class="lday" class:today={now?.date === day.date}>
              <div class="lhead">{dayLabel(day.date)}</div>
              {#each bars as b (b.event.key)}
                <button class="lrow" style={tint(b.event.layer)} class:faint={b.event.status === 'cancelled'} onclick={() => (picked = b.event)}>
                  <span class="dot"></span><span class="lw">all day</span><span class="lt">{b.event.title || 'untitled'}</span>
                </button>
              {/each}
              {#each day.timed as s (s.event.key + day.date)}
                <button class="lrow" style={tint(s.event.layer)} class:faint={s.event.status === 'cancelled'} onclick={() => (picked = s.event)}>
                  <span class="dot"></span><span class="lw">{s.continued ? '…' : clock(s.start)} – {s.continues ? '…' : clock(s.end)}</span><span class="lt">{s.event.title || 'untitled'}</span>
                </button>
              {/each}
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
      <div class="dline">{whenLine(picked, zone)}</div>
      <div class="dline muted">{picked.account} · {picked.calendar_name}{#if NOTED.includes(picked.status)} · {picked.status}{/if}</div>
      {#if picked.location}<div class="dline">{picked.location}</div>{/if}
      {#if picked.attendees?.length}
        <div class="dline muted">{picked.attendees.length === 1 ? '1 person' : `${picked.attendees.length} people`}: {picked.attendees.slice(0, 8).join(', ')}{picked.attendees.length > 8 ? ', …' : ''}</div>
      {/if}
      <!-- Written by whoever sent the invitation: text, never markup. -->
      {#if picked.description}<div class="ddesc">{picked.description}</div>{/if}
      {#if link(picked)}<a class="dlink" href={link(picked)} target="_blank" rel="noopener noreferrer">Open in {picked.account}'s calendar</a>{/if}
    </div>
  {/if}
</div>

<style>
  .page { flex: 1; display: flex; flex-direction: column; min-height: 0; position: relative; color: var(--text); font-family: var(--sans); }
  .head { display: flex; align-items: center; gap: 10px; min-height: 32px; padding: 14px var(--gutter-gear) 8px 20px; flex-wrap: wrap; }
  .title { font-family: var(--mono); font-size: 13px; color: var(--accent-400); }
  .pager { display: flex; align-items: center; gap: 2px; }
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
  .choose { display: flex; flex-direction: column; gap: 8px; align-items: flex-start; }
  .choose p { margin: 0; line-height: 1.4; }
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
  .dh { flex: 1; min-width: 0; padding: 8px 6px; display: flex; align-items: baseline; gap: 6px; border-left: 1px solid var(--accent-900); }
  .dn { font-family: var(--mono); font-size: 10px; text-transform: uppercase; letter-spacing: 0.04em; color: var(--text-muted); }
  .dd { font-size: 16px; font-weight: 500; }
  .dh.today .dn, .dh.today .dd { color: var(--accent-400); }
  .allday { display: flex; border-bottom: 1px solid var(--accent-900); }
  .bars { flex: 1; position: relative; }
  .bar { position: absolute; height: 20px; border: none; border-radius: 4px; background: hsl(var(--h) 35% 26%); color: var(--text); font: inherit; font-size: 11px; text-align: left; padding: 0 6px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; cursor: pointer; }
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
  .ev.short { flex-direction: row; gap: 6px; align-items: baseline; padding-top: 1px; padding-bottom: 1px; }
  .ev:hover, .ev.on, .bar:hover { background: hsl(var(--h) 38% 34%); }
  .et { font-size: 11px; font-weight: 500; line-height: 1.25; overflow: hidden; overflow-wrap: anywhere; }
  .ev.short .et { white-space: nowrap; text-overflow: ellipsis; }
  .ew { font-family: var(--mono); font-size: 9px; color: hsl(var(--h) 40% 80%); white-space: nowrap; }
  .faint { opacity: 0.45; text-decoration: line-through; }
  /* Rows from an earlier read: outlined, so they read as not current. */
  .stale { outline: 1px dashed hsl(var(--h) 45% 60%); outline-offset: -1px; background: hsl(var(--h) 25% 20%); }

  .list { flex: 1; overflow-y: auto; padding: 0 var(--gutter) 24px; display: flex; flex-direction: column; gap: 12px; }
  .fold { font-size: 13px; }
  .fold summary { cursor: pointer; color: var(--text-muted); min-height: 32px; display: flex; align-items: center; gap: 6px; list-style: none; }
  .fold summary::-webkit-details-marker { display: none; }
  .tri { display: inline-block; transition: transform 0.12s; }
  .fold[open] .tri { transform: rotate(90deg); }
  .fold[open] summary { margin-bottom: 8px; }
  .fold .group { margin-bottom: 10px; }
  .lday { display: flex; flex-direction: column; gap: 4px; }
  .lhead { font-family: var(--mono); font-size: 11px; text-transform: uppercase; letter-spacing: 0.04em; color: var(--text-muted); }
  .lday.today .lhead { color: var(--accent-400); }
  .lrow { display: flex; align-items: baseline; gap: 8px; min-height: 40px; background: var(--surface); border: none; border-radius: var(--radius-chip); color: var(--text); font: inherit; font-size: 13px; text-align: left; padding: 8px 10px; cursor: pointer; }
  .lw { font-family: var(--mono); font-size: 11px; color: var(--text-muted); white-space: nowrap; }
  .lt { flex: 1; min-width: 0; overflow-wrap: anywhere; }
  .none { font-size: 12px; color: var(--text-muted); font-style: italic; }

  .detail { position: absolute; right: 20px; bottom: 20px; width: min(360px, calc(100% - 40px)); max-height: 60%; overflow-y: auto; background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius); padding: 12px 14px; display: flex; flex-direction: column; gap: 6px; z-index: 5; box-shadow: 0 8px 30px rgb(0 0 0 / 0.45); }
  .dtop { display: flex; align-items: center; gap: 8px; }
  .dtitle { flex: 1; min-width: 0; font-size: 14px; font-weight: 500; overflow-wrap: anywhere; }
  .dline { font-size: 12px; line-height: 1.45; overflow-wrap: anywhere; }
  .muted { color: var(--text-muted); }
  .ddesc { font-size: 12px; line-height: 1.5; color: var(--text-muted); white-space: pre-wrap; overflow-wrap: anywhere; border-top: 1px solid var(--accent-900); padding-top: 6px; max-height: 180px; overflow-y: auto; }
  .dlink { font-size: 12px; color: var(--accent-400); }
</style>
