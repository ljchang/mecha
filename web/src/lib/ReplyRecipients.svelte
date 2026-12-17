<script>
  import { apiFetch as fetch } from './api.js';
  import { features } from './features.svelte.js';
  import { featureOff, isShown } from './features.js';
  import { untrack } from 'svelte';
  import { demotionLine } from './outbox-view.js';
  import { isHeldReply, heldEntry, recipientReview, canEditRecipients, recipientFields, saveRecipientsRequest } from './reply-recipients.js';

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
  let { draft, disabled = false, stamp = 0, onread, onsaved } = $props();
  const mailOn = $derived(isShown(features.rows, 'mail'));
  const { id, tool, args } = $derived(draft);
  let read = $state(null);
  let fields = $state(null);
  let saved = $state(false);
  let saving = $state(false);
  let error = $state('');
  let note = $state('');
  const review = $derived(recipientReview(args, read, draft.edited_by));
  const request = $derived(fields && saveRecipientsRequest(fields));
  const editable = $derived(mailOn && canEditRecipients(draft) && !disabled);

  // One read per draft and per set of arguments that decide the list. A
  // key and not the objects: a reloaded draft is a new object with the same
  // answer, and must not read the mailbox again.
  const key = $derived(
    isHeldReply(tool, args)
      ? [id, args.thread_id, args.message_id ?? '', !!args.reply_all, !!args.from_only, args.account ?? '', stamp].join('\n')
      : null,
  );
  let again = $state(0);
  // Not on every draft passed over with a held key: each read is a
  // subprocess and a round trip to the mail provider.
  const SETTLE_MS = 300;

  // Until Save or Cancel the text on screen can differ from the draft.
  // This also guards the outbox's keyboard shortcut.
  $effect(() => {
    const value = fields ? { ...read, editing: true } : read;
    const current = id;
    untrack(() => onread(value, current));
  });

  // The store is core, but this read and save belong to Mail. The
  // server can see a switch change before the next feature refresh.
  function refusal(status, text) {
    if (featureOff(status, text)) return 'Turn on Mail to check recipients.';
    return text.trim() || `the server answered ${status}`;
  }

  function start(list) {
    fields = list ? recipientFields(list, read) : null;
    error = '';
    note = '';
  }

  async function save() {
    if (!editable || saving || !request) return;
    const current = id;
    const path = `/api/outbox/${encodeURIComponent(current)}`;
    saving = true;
    error = '';
    try {
      if (!saved) {
        const res = await fetch(`${path}/recipients`, request);
        const text = await res.text();
        if (!res.ok) {
          // A refused save may mean the thread moved: read it again, so
          // Cancel shows the card as it now is.
          if (current === id) again += 1;
          throw new Error(refusal(res.status, text));
        }
        if (current === id) {
          saved = true;
          note = demotionLine(text) ?? '';
        }
      }
      // The server alone decides whether the key is present. Read the
      // stored draft back, including the edit stamp and the exact arguments.
      const fresh = await fetch(path);
      if (!fresh.ok) throw new Error(`Saved, but the draft could not be read. Reload it. ${await fresh.text()}`);
      const updated = await fresh.json();
      onsaved(updated);
      if (current !== id) return;
      fields = null;
      saved = false;
      again += 1;
    } catch (e) {
      if (current === id) error = String(e?.message ?? e);
    } finally {
      if (current === id) saving = false;
    }
  }

  $effect(() => {
    id; // Never carry an unfinished edit to the next draft in this pane.
    fields = null;
    saved = false;
    saving = false;
    error = '';
    note = '';
  });

  $effect(() => {
    again; // "Try again" runs the read once more
    if (!key || !mailOn) {
      read = null;
      return;
    }
    const current = untrack(() => id);
    let live = true;
    read = { status: 'loading' };
    const timer = setTimeout(async () => {
      try {
        const res = await fetch(`/api/outbox/${encodeURIComponent(current)}/recipients`);
        const text = await res.text();
        if (!res.ok) throw new Error(refusal(res.status, text));
        const entry = heldEntry(JSON.parse(text));
        if (!entry) throw new Error('the answer named no recipient');
        if (live) read = { status: 'ok', ...entry };
      } catch (e) {
        if (live) read = { status: 'error', why: String(e?.message ?? e) };
      }
    }, SETTLE_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  });
</script>

{#if key}
  <div class="rcpt" aria-label="Who this reply goes to">
    {#if fields}
      <label class="rl"><span class="rk">To</span><textarea rows="2" bind:value={fields.to} disabled={saving || saved} spellcheck="false"></textarea></label>
      <label class="rl"><span class="rk">Cc</span><textarea rows="2" bind:value={fields.cc} disabled={saving || saved} spellcheck="false"></textarea></label>
      <div class="rnote">Separate addresses with commas.{#if !fields.answers} The message this reply answers was not read, so a change cannot be saved.{:else if !request} Add at least one To address.{/if}</div>
      <div class="actions">
        {#if saved}
          <!-- After a successful write, Cancel would offer Send on the old list. -->
          <button class="retry" disabled={saving} onclick={save}>{saving ? 'Reading draft…' : 'Reload draft'}</button>
        {:else}
          <button class="retry" disabled={!editable || !request || saving} onclick={save}>{saving ? 'Saving…' : 'Save recipients'}</button>
          <button class="retry" disabled={saving} onclick={() => start(null)}>Cancel</button>
        {/if}
      </div>
    {:else if review.list}
      <div class="rl"><span class="rk">To</span><span class="rv">{review.list.to.join(', ')}</span></div>
      {#if review.list.cc.length}
        <div class="rl"><span class="rk">Cc</span><span class="rv">{review.list.cc.join(', ')}</span></div>
      {/if}
      {#each review.notes as sentence}
        <div class="rnote">{sentence}</div>
      {/each}
    {/if}
    {#if review.warning}<div class="rnote bad" role="alert">{review.warning}</div>{/if}
    {#if editable && !fields}
      <div class="actions">
        {#if review.list}<button class="retry" onclick={() => start(review.list)}>Edit To and Cc</button>{/if}
        {#if review.reset}<button class="retry" onclick={() => start(review.reset)}>Use thread recipients</button>{/if}
      </div>
    {/if}
    {#if !mailOn}
      <div class="rnote">Turn on Mail to check or change this reply’s recipients.</div>
    {:else if read?.status === 'loading' && !review.list}
      <div class="rnote">Reading who this reply goes to…</div>
    {:else if read?.status === 'error'}
      <div class="rnote bad" role="alert">
        {review.list ? 'Could not check the thread. Send will check the message again.' : 'Could not read who this reply goes to, so it cannot be sent from here.'} {read.why}
        <button class="retry" disabled={saving} onclick={() => (again += 1)}>Try again</button>
      </div>
    {/if}
    {#if error}<div class="rnote bad" role="alert">{error}</div>{:else if note}<div class="rnote">{note}</div>{/if}
  </div>
{/if}

<style>
  .rcpt { display: flex; flex-direction: column; gap: 4px; font-size: 13px; }
  .rl { display: flex; gap: 10px; align-items: baseline; }
  .rk { font-family: var(--mono); font-size: 11px; color: var(--text-muted); min-width: 64px; }
  .rv { overflow-wrap: anywhere; min-width: 0; }
  .rnote { font-size: 12px; line-height: 1.45; color: var(--text-muted); }
  .rnote.bad { color: var(--hazard); }
  textarea { flex: 1; min-width: 0; font: inherit; color: inherit; background: transparent; border: 1px solid var(--accent-700); border-radius: var(--radius-chip); padding: 6px; resize: vertical; overflow-wrap: anywhere; }
  .actions { display: flex; flex-wrap: wrap; gap: 6px; }
  .retry:disabled { opacity: .55; cursor: default; }
  .retry { border: 1px solid currentColor; background: none; color: inherit; border-radius: var(--radius-chip); padding: 1px 8px; font-size: 12px; cursor: pointer; }
</style>
