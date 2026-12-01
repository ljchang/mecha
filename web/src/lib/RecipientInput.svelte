<script>
  import { apiFetch as fetch } from './api.js';
  import { tokenAt, wantsLookup, pick, freshSuggestions } from './recipients.js';

  // A recipient field with address-book suggestions from the knowledge graph
  // (`/api/mail/contacts`, `mecha-graph contacts`). The field holds bare
  // addresses, comma-separated — recipients.js says why a name never goes in.
  //
  // `names` collects the name each address was picked by, for the one reader
  // that wants it (the write prompt's greeting). With the graph off the route
  // refuses, and the field stays a plain input until the compose window is
  // closed (the latch lives on this component, which closes with it).

  let {
    value = $bindable(''),
    names = $bindable(new Map()),
    inputEl = $bindable(null),
    placeholder = '',
    label = 'To',
    inputClass = '',
    above = false, // open upward: a field in a bar at the bottom of the screen
  } = $props();

  const uid = `rcpt-${Math.random().toString(36).slice(2, 8)}`;
  let rows = $state([]);
  let active = $state(0);
  let open = $state(false);
  let off = false; // the address book refused, or kept failing: stop asking
  let failures = 0; // in a row — a graph without `contacts` answers 502 every time
  let seq = 0;
  let timer;

  async function lookup(text) {
    const mine = ++seq;
    try {
      const res = await fetch(`/api/mail/contacts?${new URLSearchParams({ q: text })}`);
      if (res.status === 403 || res.status === 404 || res.status === 503) {
        off = true;
        return;
      }
      if (!res.ok) {
        if (++failures >= 2) off = true;
        return;
      }
      failures = 0;
      const got = await res.json();
      if (mine !== seq) return; // a later keystroke already asked
      rows = freshSuggestions(got, value);
      active = 0;
      open = rows.length > 0;
    } catch {
      // A failed suggestion is no suggestion; the field still works.
    }
  }

  function oninput() {
    clearTimeout(timer);
    const { text } = tokenAt(value, inputEl?.selectionStart ?? value.length);
    if (off || !wantsLookup(text)) {
      seq++;
      open = false;
      return;
    }
    timer = setTimeout(() => lookup(text), 120);
  }

  function choose(r) {
    // A lookup armed by the last keystroke would reopen a list for a token
    // the pick just replaced, and the next Enter would pick from it.
    clearTimeout(timer);
    const next = pick(value, inputEl?.selectionStart ?? value.length, r.email);
    value = next.value;
    if (r.name) names.set(r.email, r.name);
    open = false;
    seq++;
    queueMicrotask(() => inputEl?.setSelectionRange(next.caret, next.caret));
  }

  function onkeydown(e) {
    if (!open) return;
    // Every key handled here is the list's, not the page's: Escape must
    // close the list, not the compose window around it, and Enter must pick,
    // not submit the form.
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      const n = rows.length;
      active = (active + (e.key === 'ArrowDown' ? 1 : n - 1)) % n;
    } else if (e.key === 'Enter' || e.key === 'Tab') {
      choose(rows[active]);
    } else if (e.key === 'Escape') {
      open = false;
    } else {
      return;
    }
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<div class="rcpt" class:above>
  <input
    bind:this={inputEl}
    bind:value
    class={inputClass}
    {placeholder}
    aria-label={label}
    role="combobox"
    aria-autocomplete="list"
    aria-expanded={open}
    aria-controls={uid}
    aria-activedescendant={open ? `${uid}-${active}` : undefined}
    autocomplete="off"
    spellcheck="false"
    {oninput}
    {onkeydown}
    onblur={() => (open = false)}
  />
  {#if open}
    <ul class="list" id={uid} role="listbox">
      {#each rows as r, i (r.email)}
        <!-- mousedown, not click: a click lands after the input's blur has
             already closed the list. -->
        <li
          id={`${uid}-${i}`}
          role="option"
          aria-selected={i === active}
          class:on={i === active}
          onmousedown={(e) => { e.preventDefault(); choose(r); }}
          onmouseenter={() => (active = i)}
        >
          {#if r.name && r.name.toLowerCase() !== r.email}<span class="name">{r.name}</span>{/if}
          <span class="addr">{r.email}</span>
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .rcpt { position: relative; display: flex; flex: 1; min-width: 0; }
  .rcpt > input { flex: 1; min-width: 0; }
  .list {
    position: absolute; z-index: 20; left: 0; right: 0; top: calc(100% + 4px);
    margin: 0; padding: 4px; list-style: none;
    background: var(--bg); border: 1px solid var(--accent-700); border-radius: var(--radius-chip, 8px);
    box-shadow: 0 8px 24px rgb(0 0 0 / 0.35);
    max-height: 260px; overflow-y: auto;
  }
  .above .list { top: auto; bottom: calc(100% + 4px); }
  li {
    display: flex; align-items: baseline; gap: 10px; padding: 7px 10px;
    border-radius: 6px; cursor: pointer; font-size: 13px; color: var(--text);
  }
  li.on { background: var(--accent-900); }
  .name { font-weight: 500; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .addr { color: var(--text-muted); font-family: var(--mono); font-size: 12px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
</style>
