<script>
  // The bell. Held by the shell, not by a view, so a notification arrives
  // whatever page is open (AUTOPILOT-DESIGN.md §6): one event stream for the
  // page's lifetime, a toast when something arrives, a count on the bell and
  // in the tab's title, and the list behind the bell.
  //
  // It never leaves the web app: no service worker, no system notification.
  // With no tab open nothing interrupts, and what arrived is waiting here on
  // the next visit, because a notification is a record and this only reads it.
  import { apiFetch } from './api.js';
  import { ago, badge, clearBody, fresh, hrefOf, kindOf, sentence, shown, startedBy, titleWith } from './notifications.js';

  let { navigate, listing = $bindable(null) } = $props();
  let open = $state(false);
  let toasts = $state([]);
  let now = $state(Date.now());
  // Which ids this page has already seen, for `fresh`. Not state: nothing
  // draws from it.
  let known = null;

  const view = $derived(shown(listing));
  const mark = $derived(badge(view));

  const TOAST_MS = 8000;
  const BASE_TITLE = typeof document === 'undefined' ? 'mecha' : document.title;

  function take(next) {
    listing = next;
    if (next.waiting) toasts = [];
    const seen = fresh(known, shown(next));
    known = seen.known;
    for (const item of seen.toasts) {
      toasts = [...toasts, item];
      setTimeout(() => {
        toasts = toasts.filter((t) => t.id !== item.id);
      }, TOAST_MS);
    }
  }

  // One read, then one stream. The read is the first paint, and all there
  // is where no stream delivers (a browser without `EventSource`, the docs
  // demo); a frame from the stream is newer and the read never replaces
  // one. `EventSource` reconnects by itself after a drop, and the server's
  // first event on a new connection is the whole listing, so a reconnect
  // needs no catch-up of its own.
  $effect(() => {
    let heard = false;
    apiFetch('/api/notifications')
      .then((res) => (res.ok ? res.json() : { error: `HTTP ${res.status}` }))
      .then((first) => {
        if (first && !heard) take(first);
      })
      .catch(() => { if (!heard) take({ error: 'No response' }); });
    if (typeof EventSource !== 'function') return;
    const source = new EventSource('/api/notifications/events');
    source.onmessage = (event) => {
      try {
        const next = JSON.parse(event.data);
        heard = true;
        take(next);
      } catch {
        // A frame that is not JSON says nothing; the next one will.
      }
    };
    return () => source.close();
  });

  $effect(() => {
    if (typeof document !== 'undefined') document.title = titleWith(BASE_TITLE, view);
  });

  // The list's "2 min ago" is read when the list opens, and kept fresh
  // while it is open.
  $effect(() => {
    if (!open) return;
    now = Date.now();
    const tick = setInterval(() => (now = Date.now()), 30_000);
    return () => clearInterval(tick);
  });

  export async function markRead(body) {
    try {
      const res = await apiFetch('/api/notifications/read', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      });
      if (res.ok) take(await res.json());
    } catch {
      // The stream is the source of truth; a failed write leaves it unread.
    }
  }

  function go(item) {
    open = false;
    toasts = toasts.filter((t) => t.id !== item.id);
    if (!item.read) markRead({ id: item.id });
    navigate(hrefOf(item).slice(1));
  }

  function onKey(event) {
    if (event.key === 'Escape') open = false;
  }
</script>

<svelte:window onkeydown={onKey} />

<button
  class="bell"
  class:active={open}
  class:unread={mark !== ''}
  title="notifications"
  aria-label={view.state === 'error' ? 'notifications, could not be read' : mark === '?' ? 'notifications, some could not be read' : mark ? `notifications, ${mark} unread` : 'notifications'}
  aria-expanded={open}
  onclick={() => (open = !open)}
>
  <svg viewBox="0 0 24 24" width="19" height="19" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
    <path d="M6 16V11a6 6 0 0112 0v5l2 2H4zM10 21h4" />
  </svg>
  {#if mark}<span class="count" class:error={view.state === 'error'}>{mark}</span>{/if}
</button>

{#if open}
  <button class="scrim" aria-label="close notifications" onclick={() => (open = false)}></button>
  <section class="panel" aria-label="notifications">
    <header>
      <h2>Notifications</h2>
      {#if view.unread || view.waiting}
        <button class="clear" onclick={() => markRead(clearBody(view))}>mark all read</button>
      {/if}
    </header>
    {#if view.state === 'pending'}
      <p class="empty">Listening…</p>
    {:else if view.state === 'error'}
      <p class="empty warn">The notification log could not be read: {view.error}</p>
    {:else if view.atLeast && view.items.length === 0}
      <p class="empty warn">Some lines of the log could not be read, so whether anything needs you is not known.</p>
    {:else if view.items.length === 0}
      <p class="empty">Nothing needs you.</p>
    {:else}
      {#if view.atLeast}
        <p class="empty warn">Some lines of the log could not be read, so this list may be short.</p>
      {/if}
      <ul>
        {#each view.items as item (item.id)}
          <li>
            <button class="item" class:read={item.read} onclick={() => go(item)}>
              <span class="dot" aria-hidden="true"></span>
              <span class="what">{sentence(item)}</span>
              <span class="meta">
                {#if item.held}waiting for active hours · {/if}
                {kindOf(item.source)}{#if item.source === 'task'} · {startedBy(item.started_by)}{/if} · {ago(item.at, now)}
              </span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </section>
{/if}

<!-- Not over the open list: what a toast would say is the list's first row. -->
{#if toasts.length && !open}
  <div class="toasts" role="status" aria-live="polite">
    {#each toasts as item (item.id)}
      <button class="toast" onclick={() => go(item)}>
        <span class="what">{sentence(item)}</span>
        <span class="meta">{kindOf(item.source)} · open</span>
      </button>
    {/each}
  </div>
{/if}

<style>
  /* Beside the shell's gear, in the same corner and the same size. Every
     view header already leaves that corner clear (`--gutter-gear`). */
  .bell {
    position: absolute;
    top: 17px;
    right: 50px;
    z-index: 3;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 34px;
    height: 34px;
    padding: 0;
    background: none;
    border: none;
    color: var(--text-muted);
    cursor: pointer;
  }
  .bell:hover,
  .bell.active {
    color: var(--accent-400);
  }
  .bell.unread {
    color: var(--text);
  }
  .count {
    position: absolute;
    top: 0;
    right: -2px;
    min-width: 15px;
    height: 15px;
    padding: 0 4px;
    border-radius: 8px;
    background: var(--accent-500);
    color: var(--void);
    font-family: var(--mono);
    font-size: 9px;
    font-weight: 700;
    line-height: 15px;
    text-align: center;
  }
  .count.error {
    background: var(--hazard);
  }

  .scrim {
    position: fixed;
    inset: 0;
    z-index: 4;
    background: none;
    border: none;
    padding: 0;
    cursor: default;
  }
  .panel {
    position: absolute;
    top: 58px;
    right: 10px;
    z-index: 5;
    width: min(360px, calc(100% - 20px));
    max-height: min(70dvh, 520px);
    display: flex;
    flex-direction: column;
    background: var(--surface);
    border: 1px solid var(--accent-900);
    border-radius: var(--radius);
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.45);
    overflow: hidden;
  }
  .panel header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 12px 14px;
    border-bottom: 1px solid var(--accent-900);
  }
  .panel h2 {
    margin: 0;
    font-size: 13px;
    font-weight: 600;
  }
  .clear {
    background: none;
    border: none;
    padding: 0;
    color: var(--accent-400);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }
  .empty {
    margin: 0;
    padding: 18px 14px;
    font-size: 13px;
    color: var(--text-muted);
  }
  .empty.warn {
    color: var(--hazard);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    overflow-y: auto;
  }
  .item,
  .toast {
    display: grid;
    grid-template-columns: 10px 1fr;
    column-gap: 8px;
    row-gap: 2px;
    width: 100%;
    padding: 11px 14px;
    background: none;
    border: none;
    border-bottom: 1px solid var(--accent-900);
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .item:hover {
    background: var(--bg);
  }
  .dot {
    grid-row: 1 / span 2;
    align-self: center;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--accent-400);
  }
  .item.read .dot {
    background: none;
  }
  .item.read .what {
    color: var(--text-muted);
  }
  .what {
    grid-column: 2;
    font-size: 13px;
    overflow-wrap: anywhere;
  }
  .meta {
    grid-column: 2;
    font-family: var(--mono);
    font-size: 10px;
    color: var(--text-muted);
  }

  /* Above everything, at the top of the frame, where the eye already is on
     a phone and where it does not cover a composer at the foot. */
  .toasts {
    position: absolute;
    top: 58px;
    right: 10px;
    z-index: 6;
    display: flex;
    flex-direction: column;
    gap: 8px;
    width: min(320px, calc(100% - 20px));
  }
  .toast {
    grid-template-columns: 1fr;
    border: 1px solid var(--accent-700);
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.45);
  }
  .toast .what,
  .toast .meta {
    grid-column: 1;
  }

  /* The wide window: the bell docks to the foot of the rail above the gear,
     and its list and toasts open from there. */
  @media (min-width: 900px) {
    .bell {
      top: auto;
      right: auto;
      bottom: 62px;
      left: 21px;
      border-radius: var(--radius);
    }
    .bell:hover {
      background: var(--bg);
    }
    .panel {
      top: auto;
      right: auto;
      bottom: 20px;
      left: calc(var(--rail) + 10px);
    }
    .toasts {
      top: 16px;
      right: 16px;
    }
  }
</style>
