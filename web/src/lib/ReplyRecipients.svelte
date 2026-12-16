<script>
  import { apiFetch as fetch } from './api.js';
  import { untrack } from 'svelte';
  import { isHeldReply, heldEntry, heldNotes } from './reply-recipients.js';

  // Who a staged reply goes to, read from the mailbox when the draft is
  // opened, and the one piece of a reply's review every page shares. A reply
  // went to its own writer because the card it was approved on showed the
  // thread the run had read and nothing about who the send would reach.
  //
  // `onread` is told every state and the draft it is a state of, so the
  // page holding the card can keep Send away until the list is read, hand
  // the list to the release, and never take one draft's list for another's.
  // Addresses are drawn as text and in full: a display name is a sender's
  // choice of words.
  //
  // `stamp` is the page's "read it again": a send that was refused because
  // the thread moved leaves the same draft on screen with a list that is no
  // longer true, and the same list would be refused again.
  let { id, tool, args, stamp = 0, onread = () => {} } = $props();

  // One read per draft and per set of arguments that decide the list. A
  // key and not the objects: a reloaded draft is a new object with the same
  // answer, and must not read the mailbox again.
  const key = $derived(
    isHeldReply(tool, args)
      ? [id, args.thread_id, args.message_id ?? '', !!args.reply_all, !!args.from_only, args.account ?? '', stamp].join('\n')
      : null,
  );
  let read = $state(null);
  let again = $state(0);
  // Not on every draft passed over with a held key: each read is a
  // subprocess and a round trip to the mail provider.
  const SETTLE_MS = 300;

  function set(value) {
    read = value;
    untrack(() => onread(value, id));
  }

  $effect(() => {
    again; // "Try again" runs the read once more
    if (!key) {
      set(null);
      return;
    }
    const draft = untrack(() => id);
    let live = true;
    set({ status: 'loading' });
    const timer = setTimeout(async () => {
      try {
        const res = await fetch(`/api/outbox/${encodeURIComponent(draft)}/recipients`);
        const text = await res.text();
        if (!res.ok) throw new Error(text.trim() || `the server answered ${res.status}`);
        const entry = heldEntry(JSON.parse(text));
        if (!entry) throw new Error('the answer named no recipient');
        if (live) set({ status: 'ok', ...entry });
      } catch (e) {
        if (live) set({ status: 'error', why: String(e?.message ?? e) });
      }
    }, SETTLE_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  });
</script>

{#if read}
  <div class="rcpt" aria-label="Who this reply goes to">
    {#if read.status === 'ok'}
      <div class="rl"><span class="rk">to</span><span class="rv">{read.to.join(', ')}</span></div>
      {#if read.cc.length}
        <div class="rl"><span class="rk">cc</span><span class="rv">{read.cc.join(', ')}</span></div>
      {/if}
      {#each heldNotes(read) as note}
        <div class="rnote">{note}</div>
      {/each}
    {:else if read.status === 'loading'}
      <div class="rnote">Reading who this reply goes to…</div>
    {:else}
      <div class="rnote bad" role="alert">
        Could not read who this reply goes to, so it cannot be sent from here: {read.why}
        <button class="retry" onclick={() => (again += 1)}>Try again</button>
      </div>
    {/if}
  </div>
{/if}

<style>
  .rcpt { display: flex; flex-direction: column; gap: 4px; font-size: 13px; }
  .rl { display: flex; gap: 10px; align-items: baseline; }
  .rk { font-family: var(--mono); font-size: 11px; color: var(--text-muted); min-width: 64px; }
  .rv { overflow-wrap: anywhere; min-width: 0; }
  .rnote { font-size: 12px; line-height: 1.45; color: var(--text-muted); }
  .rnote.bad { color: var(--hazard); }
  .retry { margin-left: 6px; border: 1px solid currentColor; background: none; color: inherit; border-radius: var(--radius-chip); padding: 1px 8px; font-size: 12px; cursor: pointer; }
</style>
