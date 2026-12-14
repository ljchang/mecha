<script>
  // One message, marked as a month's card statement (`statement.js`).
  //
  // Closed, it is one quiet button under the message. Open, the owner
  // picks the month and reads: the server answers which approved vendors
  // the mail shows a charge from, and the vault's list as it would stand.
  // Only then is there a button that marks it. The list is the thing
  // reviewed, shown as itself before anything is sent.
  //
  // The subject, sender and date drawn here are the server's, from its
  // own reading of the message, and are text nodes only.
  import { untrack } from 'svelte';
  import { apiFetch as fetch } from './api.js';
  import { isMonth, monthOf, monthName, readStatement, markStatement, unmarkStatement, monthMarks, markOf, describe, markedLine, takenBackLine, wouldBeLine, addsLine } from './statement.js';

  // `id` is the message's own (`parseThread`), and the reader draws this
  // only for a message that has one. `date` is the thread's, which is only
  // where the month picker starts.
  let { account, thread, id, date = '' } = $props();

  let open = $state(false);
  let month = $state('');
  let shown = $state(null);
  let marked = $state(null);
  let busy = $state('');
  let failed = $state('');
  let said = $state('');

  // Every request takes a number, and an answer to an older one is
  // dropped: another message or another month is another question.
  let asks = 0;

  $effect(() => {
    // Read here, outside `untrack`, so a change to any of the three runs this.
    const watched = [account, thread, id];
    untrack(() => {
      if (!watched.length) return;
      asks++;
      open = false;
      month = '';
      shown = null;
      marked = null;
      busy = '';
      failed = '';
      said = '';
    });
  });

  const here = () => ({ account, thread, message: id });
  const mine = $derived(markOf(marked, { account, thread, message: id }));
  const d = $derived(shown ? describe(shown) : null);

  async function loadMarks(at) {
    if (!isMonth(month)) return;
    try {
      const got = await monthMarks(fetch, month);
      if (at === asks) marked = got;
    } catch {
      // The marks are a courtesy here; the read and the mark say their own failures.
      if (at === asks) marked = null;
    }
  }

  function toggle() {
    open = !open;
    if (!open) return;
    // An answer still owed to a closed panel is dropped by the number
    // taken below, so its `finally` will not clear `busy`: it is cleared
    // here, or opening again mid-read leaves every button disabled.
    busy = '';
    // A read drawn before the panel was closed is still drawn. That is
    // safe to mark from: the server reads again and refuses a list that
    // is no longer this one.
    if (!month) month = monthOf(date);
    loadMarks(++asks);
  }

  function pickMonth() {
    shown = null;
    marked = null;
    failed = '';
    said = '';
    busy = '';
    loadMarks(++asks);
  }

  async function read() {
    if (!isMonth(month) || busy) return;
    const at = ++asks;
    busy = 'read';
    failed = '';
    said = '';
    shown = null;
    try {
      const got = await readStatement(fetch, { ...here(), month });
      if (at !== asks) return;
      shown = got;
    } catch (e) {
      if (at === asks) failed = e?.message || 'the read failed';
    } finally {
      if (at === asks) busy = '';
    }
    loadMarks(at);
  }

  async function mark() {
    if (!shown || busy) return;
    const at = ++asks;
    busy = 'mark';
    failed = '';
    said = '';
    try {
      const done = await markStatement(fetch, shown);
      if (at !== asks) return;
      said = markedLine(done);
      shown = null;
    } catch (e) {
      // A mark the vault was not told of is still on record; the server's
      // sentence says so, and the marks below are asked again either way.
      if (at === asks) failed = e?.message || 'the mark failed';
    } finally {
      if (at === asks) busy = '';
    }
    loadMarks(at);
  }

  async function takeBack() {
    if (!mine || busy) return;
    const at = ++asks;
    busy = 'unmark';
    failed = '';
    said = '';
    try {
      const done = await unmarkStatement(fetch, mine, month);
      if (at !== asks) return;
      said = takenBackLine(done);
      shown = null;
    } catch (e) {
      if (at === asks) failed = e?.message || 'the mark could not be taken back';
    } finally {
      if (at === asks) busy = '';
    }
    loadMarks(at);
  }
</script>

<!-- `data-own-keys`: the desk's shortcuts stand down for a key pressed in
     here (`MailDesk.svelte` `onKey`), so Enter on a focused button below
     does not also act on the thread. -->
<div class="stmt" data-own-keys>
  <button class="toggle" type="button" aria-expanded={open} onclick={toggle}>Card statement…</button>
  {#if open}
    <div class="panel">
      <p class="lead">
        Mark this mail as a month's card statement. Its tables are read for charges from the vendors you approved, and the vault is given that
        list to fetch invoices for. No model reads it.
      </p>
      <form
        class="row"
        onsubmit={(e) => {
          e.preventDefault();
          read();
        }}
      >
        <label>
          Month
          <!-- Held while a request is out, as the buttons are: changing the
               month then would drop the answer on its way back. `oninput`,
               since where the browser draws this as a text field `change`
               waits for the field to lose focus. -->
          <input type="month" placeholder="YYYY-MM" bind:value={month} oninput={pickMonth} disabled={!!busy} />
        </label>
        <button class="go" type="submit" disabled={!isMonth(month) || !!busy}>{busy === 'read' ? 'Reading…' : 'Read it'}</button>
      </form>
      {#if mine}
        <p class="note">
          This mail is marked for {monthName(month)}{mine.vendors?.length ? `: ${mine.vendors.join(', ')}` : ', and showed no approved vendor'}.
          <button class="back" type="button" disabled={!!busy} onclick={takeBack}>{busy === 'unmark' ? 'Taking back…' : 'Take back'}</button>
        </p>
      {/if}
      {#if failed}<p class="fail" role="alert">{failed}</p>{/if}
      {#if said}<p class="done" role="status">{said}</p>{/if}
      {#if shown && d}
        <div class="read">
          <div class="what">{shown.subject || 'no subject'} · {shown.from} · {shown.received}</div>
          {#if d.nothing}
            <p>No charge from an approved vendor in {monthName(shown.month)}.</p>
          {:else}
            <ul>
              {#each d.vendors as v (v.vendor)}
                <li><strong>{v.name}</strong> <span>{v.text}</span></li>
              {/each}
            </ul>
          {/if}
          {#each d.notes as note}<p class="note">{note}</p>{/each}
          <p class="would">{wouldBeLine(shown.month, d)}</p>
          {#if addsLine(d)}<p class="note">{addsLine(d)}</p>{/if}
          <button class="go mark" type="button" disabled={!!busy} onclick={mark}>
            {busy === 'mark' ? 'Marking…' : `${mine ? 'Mark again' : 'Mark'} as ${monthName(shown.month)}'s statement`}
          </button>
        </div>
      {/if}
    </div>
  {/if}
</div>

<style>
  .stmt {
    margin: 8px 0 2px;
    font-size: 13px;
  }
  .toggle,
  .back {
    padding: 0;
    border: 0;
    background: none;
    font-family: var(--mono);
    font-size: 11px;
    color: var(--text-muted);
    cursor: pointer;
  }
  .toggle:hover,
  .back:hover:not(:disabled) {
    color: var(--accent-400);
    text-decoration: underline;
  }
  .back {
    color: var(--accent-400);
    margin-left: 6px;
  }
  .panel {
    margin-top: 6px;
    padding: 10px 12px;
    border: 1px solid var(--accent-900);
    border-radius: var(--radius-chip);
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-width: 640px;
  }
  .panel p {
    margin: 0;
  }
  .lead,
  .note,
  .what {
    color: var(--text-muted);
    font-size: 12px;
  }
  .what {
    font-family: var(--mono);
    font-size: 11px;
    overflow-wrap: anywhere;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
  }
  .row label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-muted);
  }
  .row input {
    font: inherit;
    font-family: var(--mono);
    padding: 3px 6px;
    border: 1px solid #2a2a38;
    border-radius: var(--radius-chip);
    background: none;
    color: inherit;
    color-scheme: dark;
  }
  .go {
    padding: 4px 12px;
    border: 1px solid #2a2a38;
    border-radius: var(--radius-chip);
    background: none;
    font-size: 13px;
    cursor: pointer;
  }
  .go:hover:not(:disabled) {
    border-color: var(--accent-700);
  }
  .go:disabled,
  .back:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .mark {
    align-self: flex-start;
    background: var(--accent-500);
    color: var(--void);
    border: 0;
    font-weight: 600;
    padding: 6px 14px;
  }
  .mark:hover:not(:disabled) {
    background: var(--accent-400);
  }
  .read {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-top: 8px;
    border-top: 1px solid var(--accent-900);
  }
  .read ul {
    margin: 0;
    padding-left: 18px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .read li span {
    color: var(--text-muted);
  }
  .would {
    font-weight: 600;
  }
  .fail {
    color: var(--hazard);
  }
  .done {
    color: var(--accent-300);
  }
</style>
