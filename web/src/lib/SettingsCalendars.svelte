<script>
  import { apiFetch as fetch } from './api.js';
  import { layers, choicesFrom } from './calendar.js';
  import { calendarView } from './calendar-view.svelte.js';

  // Which calendars the Calendar tab reads. Decided here, once, and kept by
  // the server (`/api/calendar/choice`), so it holds on every device and
  // across restarts. One left out is not read at all; one included shows on
  // the tab, where its tick only hides and shows it.
  let groups = $state(undefined);
  let error = $state(null);
  let tapError = $state('');

  async function load() {
    try {
      const month = new Date().toISOString().slice(0, 7);
      const res = await fetch(`/api/calendar/events?month=${month}`);
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      const answer = await res.json();
      const kept = choicesFrom(answer);
      if (kept) {
        calendarView.hidden = kept.hidden;
        calendarView.excluded = kept.excluded;
      }
      groups = layers(answer);
      error = kept ? null : 'Your choices could not be read, so what is ticked here may be out of date.';
    } catch (e) {
      error = String(e?.message ?? e);
    }
  }
  load();

  const included = $derived(
    (groups ?? []).flatMap((g) => g.calendars).filter((c) => !calendarView.excluded[c.key]).length,
  );
  const total = $derived((groups ?? []).flatMap((g) => g.calendars).length);

  // Drawn at once and sent to be kept; one that could not be kept is put
  // back and said.
  async function include(c, on) {
    const was = !!calendarView.excluded[c.key];
    calendarView.excluded[c.key] = !on;
    const state = on ? 'shown' : 'excluded';
    if (on) calendarView.hidden[c.key] = false;
    try {
      const res = await fetch('/api/calendar/choice', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ account: c.account, id: c.id, state }),
      });
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      tapError = '';
    } catch (e) {
      calendarView.excluded[c.key] = was;
      tapError = `${c.name}: ${e.message}`;
    }
  }
</script>

<p class="hint">
  Tick the calendars the Calendar tab should include. One left out is not read at all, and stays off the tab until
  you tick it here again. On the tab, each included calendar has its own tick to hide or show it.
</p>

{#if error}
  <div class="card notice">{error}</div>
{/if}
{#if tapError}
  <div class="card notice">That choice was not kept. {tapError}</div>
{/if}

{#if groups === undefined && !error}
  <p class="hint">reading your calendars…</p>
{:else if groups}
  {#each groups as g (g.account)}
    <div class="acct">{g.account}{#if g.error}<span class="sub"> · could not be read: {g.error}</span>{/if}</div>
    <div class="card list">
      {#each g.calendars as c (c.key)}
        <label class="cal">
          <input
            type="checkbox"
            checked={!calendarView.excluded[c.key]}
            onchange={(e) => include(c, e.currentTarget.checked)}
          />
          <span class="name">{c.name}</span>
          {#if c.primary}<span class="sub">primary</span>{/if}
          {#if !calendarView.excluded[c.key] && calendarView.hidden[c.key]}<span class="sub">hidden on the tab</span>{/if}
        </label>
      {/each}
      {#if !g.calendars.length}<div class="cal sub">no calendars</div>{/if}
    </div>
  {/each}
  <p class="hint after">{included} of {total} included.</p>
{/if}

<style>
  .hint {
    margin: 0 0 14px;
    color: var(--text-muted);
    font-size: 12.5px;
    line-height: 1.45;
  }
  .hint.after {
    margin-top: 12px;
  }
  .notice {
    padding: 10px 12px;
    margin-bottom: 12px;
    font-size: 12.5px;
    line-height: 1.45;
    border-left: 2px solid var(--hazard);
  }
  .acct {
    margin: 14px 0 6px;
    font-family: var(--mono);
    font-size: 11px;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--text-muted);
  }
  .list {
    display: flex;
    flex-direction: column;
    padding: 4px 0;
  }
  .cal {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 40px;
    padding: 0 12px;
    font-size: 14px;
    cursor: pointer;
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sub {
    color: var(--text-muted);
    font-size: 12px;
    text-transform: none;
    letter-spacing: 0;
  }
</style>
