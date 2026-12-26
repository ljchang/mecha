<script>
  import { untrack } from 'svelte';
  import { apiFetch as fetch } from './api.js';
  import { readDrafts, refreshDraftCount } from './draft-count.svelte.js';
  import DraftCard from './DraftCard.svelte';
  import { liveThread, threadOf, toolSuffix } from './outbox-view.js';
  import { threadDrafts, placeDrafts, AFTER_THREAD } from './thread-drafts.js';

  // Key this reader by account and thread. Only a new drafting session
  // matters on a queue refresh: the queue gets new objects every minute.
  let { thread, messages, read, live, session, children, onSent } = $props();
  let details = $state.raw([]);
  let pending = new Set();
  let error = $state('');
  let notice = $state('');
  const places = $derived(placeDrafts(details, thread, messages));
  let request;

  async function load() {
    request?.abort();
    request = new AbortController();
    const { signal } = request;
    error = '';
    try {
      const list = threadDrafts(await readDrafts(signal), thread);
      if (signal.aborted) return;
      if (list.error) {
        error = list.error;
        return;
      }
      pending = new Set(list.rows.map(row => row.id));
      const results = await Promise.allSettled(list.rows.map(async ({ id }) => {
        const res = await fetch(`/api/outbox/${encodeURIComponent(id)}`, { signal });
        if (!res.ok) throw new Error();
        const detail = await res.json();
        if (detail.id !== id || !detail.args) throw new Error();
        return detail;
      }));
      if (signal.aborted) return;
      if (results.some((r) => r.status === 'rejected')) error = 'Could not read a draft.';
      details = results.filter((r) => r.status === 'fulfilled').map((r) => r.value);
      // The reader already paid for a mailbox read. Give each card that
      // read with its real age, so an old cached thread still gets checked.
      if (places.size && read.status === 'ok') {
        const current = liveThread(read.text, thread.account);
        for (const d of details) {
          if (toolSuffix(d.tool) !== 'mail_reply' || d.args.message_id) continue;
          if (d.args.thread_id !== thread.thread_id || (d.args.account ?? threadOf(d.sources)?.account) !== thread.account) continue;
          if (current?.verified && read.at > (live.get(d.id)?.at ?? 0)) {
            live.set(d.id, { status: 'ok', thread: current, at: read.at });
          }
        }
      }
    } catch {
      if (!signal.aborted) error = 'Could not read the draft list.';
    }
  }

  $effect(() => {
    session;
    // A new drafting session brings a new card. "Sent." above it would be
    // about the last one.
    notice = '';
    untrack(load);
    return () => request.abort();
  });

  function changed(updated, note) {
    if (request.signal.aborted) return refreshDraftCount();
    // Never leave the old copy sendable while the list is in flight, or
    // if the read fails. Keep other cards mounted through their edits.
    details = details.map((d) => d.id === updated.id ? updated : d);
    notice = note || (updated.status === 'sent' ? 'Sent.' : updated.status === 'rejected' ? 'Discarded.' : '');
    load();
    if (updated.status === 'sent' && thread.reply_owed) onSent?.();
  }
</script>

{#snippet cards(at)}
  {#each places.get(at) ?? [] as detail (detail.id)}
    <div data-own-keys>
      <DraftCard {detail} {live} onchange={changed}
        pending={d => pending.has(d.id) && !details.some(item => item.id === d.id && (item.status !== 'pending' || item.delivery_uncertain))} />
    </div>
  {/each}
{/snippet}

{#if error}
  <div class="trouble" role="alert">{error} <button onclick={load}>Try again</button></div>
{/if}
{#if notice}<div role="status">{notice}</div>{/if}
{#each messages as message, i}
  {@render children(message, i)}
  {@render cards(i)}
{:else}
  {@render children(null, -1)}
{/each}
<!-- A draft whose message is not on the page, or cannot be told: after
     the thread, under no message. -->
{@render cards(AFTER_THREAD)}

<style>
  .trouble { color: var(--hazard); font-size: 13px; }
  button { background: none; border: none; color: var(--accent-400); font: inherit; cursor: pointer; text-decoration: underline; }
</style>
