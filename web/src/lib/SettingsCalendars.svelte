<script>
  import { apiFetch as fetch } from './api.js';
  import { layers, choicesFrom, mayAdopt, countIncluded } from './calendar.js';
  import { calendarView, calendarTaps } from './calendar-view.svelte.js';

  // Which calendars the Calendar tab reads. Decided here, once, and kept by
  // the server (`/api/calendar/choice`), so it holds on every device and
  // across restarts. One left out is not read at all; one included shows on
  // the tab, where its tick only hides and shows it.
  let groups = $state(undefined);
  let error = $state(null);
  let tapError = $state('');
  let skipError = $state('');

  // The owner's month, not UTC's: the tab's own day when it has one, else
  // the browser's local date. The month only decides which read lists the
  // calendars, and the tab's is the one the server most likely holds.
  const localMonth = () => {
    const d = new Date();
    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}`;
  };
  async function load() {
    const tapsBefore = calendarTaps.n;
    const outBefore = calendarTaps.out;
    try {
      const month = calendarView.day?.slice(0, 7) || localMonth();
      const res = await fetch(`/api/calendar/events?month=${month}`);
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      const answer = await res.json();
      const kept = choicesFrom(answer);
      // A tap made since this read began (here, or on the tab after
      // backing out of a slow read) leads: the answer may predate it.
      if (kept && mayAdopt(outBefore, calendarTaps.out, tapsBefore, calendarTaps.n)) {
        calendarView.hidden = kept.hidden;
        calendarView.excluded = kept.excluded;
      }
      groups = layers(answer);
      // The two ways a choice is not in force, said where the choice is
      // made: the list could not be read (so nothing can be kept either),
      // or the installed reader does not take exclusions.
      error = answer.choices_error
        ? `Your calendar choices could not be read, so every calendar is being read and a tick here cannot be kept: ${answer.choices_error}. Mend or remove that file on the machine mecha runs on.`
        : kept
          ? null
          : 'Your choices could not be read, so what is ticked here may be out of date.';
      skipError = answer.skip_error ? `The calendars you left out are still being read: ${answer.skip_error}.` : '';
    } catch (e) {
      error = String(e?.message ?? e);
    }
  }
  load();

  const counts = $derived(countIncluded(groups, calendarView.excluded));

  // Drawn at once and sent to be kept; one that could not be kept is put
  // back and said.
  async function include(c, on) {
    const was = { hidden: !!calendarView.hidden[c.key], excluded: !!calendarView.excluded[c.key] };
    calendarView.excluded[c.key] = !on;
    const state = on ? 'shown' : 'excluded';
    if (on) calendarView.hidden[c.key] = false;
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
</script>

<p class="hint">
  Tick the calendars the Calendar tab should include. One left out is not read at all, and stays off the tab until
  you tick it here again. On the tab, each included calendar has its own tick to hide or show it.
</p>

{#if error}
  <div class="card notice">{error}{#if groups === undefined} <button class="again" onclick={() => { error = null; load(); }}>Try again</button>{/if}</div>
{/if}
{#if skipError}
  <div class="card notice">{skipError}</div>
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
      {#if !g.calendars.length && !g.error}<div class="cal sub">no calendars</div>{/if}
    </div>
  {/each}
  <p class="hint after">{counts.included} of {counts.total} included{#if counts.unread}, not counting {counts.unread === 1 ? 'the account' : `the ${counts.unread} accounts`} that could not be read{/if}.</p>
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
  .again { margin-left: 8px; background: none; border: none; padding: 0; color: var(--accent-400); font: inherit; cursor: pointer; text-decoration: underline; }
</style>
