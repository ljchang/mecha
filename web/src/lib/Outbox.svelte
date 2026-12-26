<script>
  import { apiFetch as fetch } from './api.js';
  import { untrack } from 'svelte';
  import { SvelteMap, SvelteSet } from 'svelte/reactivity';
  import DraftCard, { hazardGlyph, kindGlyph } from './DraftCard.svelte';
  import {
    kindOf, KINDS, draftCounts, draftSelection, whenLabel, ago, rowSummary, docEdit, REJECT_REASONS, tooSoon,
    sinceDrafted, readOf, demotionLine, withNotes, editedLabel,
  } from './outbox-view.js';
  import { verbOf, isHeldRepeat, HOLD_MS } from './keymap.js';
  import { documentOrigin } from './draft-card.js';
  import { orphaned } from './outbox-orphan.svelte.js';
  import { readDrafts, refreshDraftCount } from './draft-count.svelte.js';

  // The outbox lists every draft waiting on the owner. DraftCard renders
  // the whole reviewable object — taint warning, headers, prose, every
  // other argument and the quoted source the draft answers — because
  // approving without reading is the failure this queue
  // exists to prevent. Every action drives a `mecha outbox …` verb on the
  // box; the owner pressing Send on the open draft is what earns `--yes`.
  //
  // At a desk the list and the open draft sit side by side and the keys
  // move through them, as in Mail. On a phone it is a list, then a draft.
  //
  // What "reviewed" means: the taint notice, every link's destination on the
  // page, the source reads, the exact arguments one click away.
  // Send is one press, held five seconds so `z` can take it back.
  // An armed draft used to take a second press, on a
  // sheet of raw JSON — but every draft the assistant writes is armed (it
  // read your mail to write it), so the second press was on every draft and
  // taught clicking through; the one thing the JSON showed that the page did
  // not, a link's real destination, the page now shows beside the link.

  // `inbox` is the way back to the inbox when the list sits in the Mail
  // tab. With Mail off the page stands alone and there is none to offer.
  let { wanted = null, inbox = null, from = null, origin = $bindable(null) } = $props();
  let pending = $state([]);
  // Every pending draft's detail, fetched once and kept: the rows need a
  // reply's thread to say who and what it answers (its arguments carry
  // neither), and a draft already read opens instantly. A draft's detail
  // only changes when something here acts on it, which drops its entry.
  let cache = $state({});
  let resolved = $state(0);
  let loaded = $state(false);
  let detail = $state(null);
  let error = $state(null); // an action's failure: stays until the next action
  let notice = $state(null); // what the last action did, briefly
  // A send pressed but not yet made: `{ id, title, note, send, timer }`. Every send
  // waits HOLD_MS so `z` (or Undo) can take it back — a send cannot be
  // unsent, so undo is a delay, as on the mail desk (keymap.js).
  let held = $state(null);
  // The send that just left the hold, so a late `z` can say so rather than
  // nothing at all — a `z` that produces nothing reads as an undo that
  // worked (the desk's own rule, `mail-queue.svelte.js`).
  let lastSent = null; // { title, at }
  // Drafts whose send has left the hold and not yet answered. Kept out of the
  // list and refused a second press for the whole request — a CLI child and a
  // provider round trip — or the draft reappears, sendable twice (found in
  // review of #932; `PendingActions.hiddenKeys` guards the desk the same way).
  const sending = new SvelteSet();
  // A held send that failed while the owner was editing another draft: the
  // error box lives in the read-mode bar and the next save clears it, so the
  // failure is kept here, in the list header, until its draft is opened
  // (found in review of #932 — it was otherwise lost silently).
  let unsent = $state(null); // { id, why }
  let noticeTimer = null;
  let openedAt = 0; // when the open draft was shown: ↵ is refused on one not yet seen
  let listError = $state(null); // the list poll's own, cleared by the next poll
  let filter = $state('mail');
  let help = $state(null);
  let selectedId = $state(null);

  let card = $state(null);
  const live = new SvelteMap(); // the open card's thread reads, also shown on its row
  let listEl = $state(null);

  const WIDE = '(min-width: 1000px)';
  let wide = $state(typeof matchMedia === 'function' && matchMedia(WIDE).matches);
  $effect(() => {
    if (typeof matchMedia !== 'function') return;
    const mq = matchMedia(WIDE);
    const on = () => (wide = mq.matches);
    mq.addEventListener('change', on);
    return () => mq.removeEventListener('change', on);
  });

  // The list without a draft whose send is held: it has left the owner's
  // hands, and showing it would invite a second press on it.
  const listed = $derived(pending.filter((p) => p.id !== held?.id && !sending.has(p.id)));
  const counts = $derived(loaded && !listError ? draftCounts(listed) : null);
  const visible = $derived(filter === 'all' ? listed : listed.filter((p) => kindOf(p.tool) === filter));
  // Changing kind opens another card at a desk. Keep an edit in place.
  const canFilter = $derived(!card || card.reading());

  function pickKind(kind, id = null) {
    filter = kind;
    const next = id ?? (wide ? visible[0]?.id : null);
    if (next) open(next);
    else {
      selectedId = null;
      detail = null;
    }
  }

  // The calendar used to pass a card once, in memory. The address now
  // survives a reload and Back. A poll must never reopen it over an edit.
  let followed;
  $effect(() => {
    const id = wanted;
    if (!loaded || id === followed) return;
    followed = id;
    untrack(() => {
      const pick = draftSelection(listed, id);
      pickKind(pick.filter, pick.id);
      if (id && !pick.id) say('That draft is no longer waiting.');
    });
  });

  async function loadList() {
    try {
      const data = await readDrafts();
      // The server orders pending drafts newest first. Filtering keeps it.
      pending = data.pending;
      resolved = data.resolved;
      if (unsent && !pending.some((p) => p.id === unsent.id)) unsent = null;
      const first = !loaded;
      loaded = true;
      listError = null;
      const ids = new Set(pending.map((p) => p.id));
      if (detail && !ids.has(detail.id)) {
        detail = null;
        selectedId = null;
      }
      for (const id of Object.keys(cache)) if (!ids.has(id)) delete cache[id];
      prefetch(pending.map((p) => p.id).filter((id) => !cache[id]));
      // At a desk the pane is never empty while there is something to read.
      if (!first && wide && !selectedId && visible.length) open(visible[0].id);
    } catch (e) {
      listError = String(e?.message ?? e);
    }
  }

  async function fetchDetail(id) {
    const res = await fetch(`/api/outbox/${encodeURIComponent(id)}`);
    if (!res.ok) throw new Error((await res.text()).trim());
    const d = await res.json();
    cache[id] = d;
    return d;
  }
  /** Three at a time, so a long queue does not start with a burst. */
  async function prefetch(ids) {
    const queue = [...ids];
    const worker = async () => {
      while (queue.length) {
        const id = queue.shift();
        try { await fetchDetail(id); } catch { /* the row keeps its plain label */ }
      }
    };
    await Promise.all([worker(), worker(), worker()]);
  }

  /** The banner's "Open it": the draft, with the reason it was not sent. */
  async function openUnsent() {
    const u = unsent;
    if (!u) return;
    unsent = null;
    await open(u.id, { fresh: true });
    // `open` clears the banner; the reason moves to the draft's own error
    // line rather than being lost on the way (found in review of #932).
    if (selectedId === u.id) error = u.why;
    else unsent = u;
  }
  // The unsent banner is not cleared by an open: the page auto-opens the
  // first draft on load, which is often the failed one, and clearing there
  // lost the reason again. It goes when its button is pressed, or when the
  // draft has left the outbox (`loadList`).
  /** The cached detail at once when there is one; the fetched one always. */
  async function open(id, { fresh = false } = {}) {
    // Undo or a failed send can bring a draft back after a filter change.
    const row = pending.find((p) => p.id === id);
    if (row && filter !== 'all') filter = kindOf(row.tool);
    selectedId = id;
    error = null;
    const hit = fresh ? null : cache[id];
    if (!hit) detail = null;
    else show(hit);
    try {
      const d = await fetchDetail(id);
      if (selectedId !== id) return; // a later click won
      if (!hit) show(d);
      else if (card?.reading() || d.status !== 'pending' || d.delivery_uncertain) detail = d;
    } catch (e) {
      if (selectedId !== id) return;
      const why = String(e?.message ?? e);
      if (!hit) error = why;
      else {
        // The copy on screen came from the prefetch; if it cannot be reread
        // it may have been sent or rejected elsewhere since. Say so rather
        // than keep showing it as current (found on review).
        delete cache[id];
        error = `This draft could not be reread — it may have been sent or rejected elsewhere. ${why}`;
        loadList();
      }
    }
  }

  function show(d) {
    detail = d;
    openedAt = Date.now();
  }

  $effect(() => { origin = documentOrigin(detail, wanted, from); });

  function back() {
    if (origin) return history.back();
    detail = null;
    selectedId = null;
    loadList();
  }

  /** After a decision: the next draft at a desk, the list on a phone. */
  /** The draft that should open after `id` leaves the list. */
  function neighbourOf(id) {
    const i = visible.findIndex((p) => p.id === id);
    return visible[i + 1] ?? visible[i - 1] ?? null;
  }
  async function next(after = neighbourOf(selectedId)) {
    detail = null;
    selectedId = after && wide ? after.id : null;
    await loadList();
    if (wide && after && pending.some((p) => p.id === after.id)) open(after.id);
    else if (wide) {
      selectedId = null;
      if (visible.length) open(visible[0].id);
    }
  }

  function say(text) {
    notice = text;
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => (notice = null), 6000);
  }

  // The card is about to write to a draft. Whatever the answer, the
  // stored draft may have changed, and the last action's failure is no
  // longer about what is on screen.
  function written(id) {
    delete cache[id];
    if (selectedId === id) error = null;
  }

  function stillPending({ id }) {
    const latest = cache[id];
    return pending.some(p => p.id === id) && (!latest || (latest.status === 'pending' && !latest.delivery_uncertain));
  }

  function draftChanged(updated, note) {
    if (!alive) return refreshDraftCount();
    if (updated.status !== 'pending') {
      delete cache[updated.id];
      if (updated.status === 'rejected') say(withNotes('Rejected.', note));
      else if (note) say(note);
      if (selectedId === updated.id) next();
      else loadList();
      return;
    }
    cache[updated.id] = updated;
    if (detail?.id === updated.id) detail = updated;
    loadList();
  }

  // Never on a draft that appeared under your finger or pointer: after a
  // send the next draft opens in the same place, instantly from the cache,
  // and a second press or click would send it unread.
  // `note`: a note the save before this send gave, kept through the
  // send's own sentence rather than overwritten by it.
  //
  // The press holds the send for HOLD_MS and moves on; `commitHeld` makes
  // it. The button goes through the same hold as ↵ — one way to send.
  function approve({ id, title, note, send }) {
    if (detail?.id !== id || sending.has(id)) return;
    if (tooSoon(openedAt)) {
      say('This draft just opened — press again to send it.');
      return;
    }
    // One held send at a time: a second press sends the first now.
    if (held) commitHeld();
    const after = neighbourOf(id);
    // The request is made now, from the list on screen at the press: the
    // draft on screen will be another one by the time the hold ends.
    held = { id, title, note, send, timer: setTimeout(commitHeld, HOLD_MS) };
    notice = null;
    error = null; // a retry must not sit under the last failure's reason
    next(after);
    return true;
  }
  /** Make the held send. Its failure is named by the draft, which is no
   *  longer the one on screen, and the list brings the draft back. */
  async function commitHeld() {
    const h = held;
    if (!h) return;
    clearTimeout(h.timer);
    sending.add(h.id);
    held = null;
    delete cache[h.id];
    try {
      const text = await h.send();
      // Only once it went: a late `z` must not claim a failed send was sent.
      lastSent = { title: h.title, at: Date.now() };
      say(withNotes(sentLine(text) ?? `Sent “${h.title}”.`, h.note, demotionLine(text)));
      // Hidden until the list no longer has it, or the sent draft is back
      // and sendable for the length of the reread.
      await loadList();
      sending.delete(h.id);
    } catch (e) {
      sending.delete(h.id);
      // Reread and reopen it with its error kept: a failed send changes the
      // draft, and the plain `open` a list reload does would clear the reason
      // — which is what happened when it was the last draft (found in
      // review of #932; the old path kept it the same way). Not over an edit
      // in progress on another draft, though: that would throw the typing
      // away, so the failure is named and the draft waits in the list.
      const why = `“${h.title}” was not sent: ${String(e?.message ?? e)}`;
      if (!alive) {
        orphaned.unsent = { id: h.id, why };
        return;
      }
      await loadList();
      if ((!card || card.reading()) && pending.some((p) => p.id === h.id)) {
        await open(h.id, { fresh: true });
        if (selectedId === h.id) error = why;
        else unsent = { id: h.id, why };
      } else {
        unsent = { id: h.id, why };
      }
    }
  }
  /** `z` / Undo: the held send never happens, and the draft opens again. */
  function undoHeld() {
    const h = held;
    if (!h) {
      // Past the hold but not yet answered: say so, never nothing — a `z`
      // that produces nothing reads as an undo that worked.
      if (sending.size) {
        say('Already sending — too late to take back.');
        return true;
      }
      if (lastSent && Date.now() - lastSent.at < 30_000) {
        say(`Already sent — “${lastSent.title}” cannot be taken back.`);
        return true;
      }
      return false;
    }
    clearTimeout(h.timer);
    held = null;
    say(`Not sent — “${h.title}” is back.`);
    // Back in front of you — unless you are editing another draft, whose
    // typing the reopen would throw away (found in review of #932).
    if (!card || card.reading()) open(h.id, { fresh: true });
    return true;
  }
  /** The tool's own one-line answer out of the verb's stdout, if it gave one. */
  const sentLine = (out) =>
    out.split('\n').slice(1).map((l) => l.trim()).find((l) => /^(sent|replied|created|added)\b/i.test(l)) ?? null;

  // ---- keys, at a desk ----
  function move(d) {
    if (!visible.length) return;
    const i = visible.findIndex((p) => p.id === selectedId);
    const j = Math.max(0, Math.min(visible.length - 1, i < 0 ? 0 : i + d));
    open(visible[j].id);
  }
  function onKey(e) {
    if (!wide || e.metaKey || e.ctrlKey || e.altKey) return;
    if (help?.open) {
      if (e.key === '?') help.close();
      return; // the dialog owns Escape and every key until it closes
    }
    const t = e.target;
    const typing = t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable);
    // A held key repeats: a held `a` once sent every draft in the list
    // (found on review). The shared rule, plus this page's `x` — and never
    // in a text field, where a held ⌫ deletes a word and a held ↵ makes
    // lines (found in review of #932: the guard ran first and ate both).
    if (!typing && (isHeldRepeat(e) || (e.repeat && e.key === 'x'))) {
      e.preventDefault();
      return;
    }
    if (e.key === 'Escape') {
      if (card?.shortcut('cancel')) e.preventDefault();
      t?.blur?.();
      return;
    }
    if (typing) return;
    if (e.key === '?') {
      help?.showModal();
      e.preventDefault();
      return;
    }
    const reason = REJECT_REASONS[Number(e.key) - 1];
    if (reason && card?.shortcut('reject', reason)) {
      e.preventDefault();
      return;
    }
    // ↵ on a focused control is that control's — except a draft's own row,
    // which keeps focus after a click: click a draft, press ↵, and it must
    // send, not reopen (found in review of #932; the desk's own exception).
    if ((e.key === 'Enter' || e.key === ' ') && t?.closest?.('button, a, select, label') && !t.closest('.row')) return;
    // A discard on the current card is newer than any held send.
    const verb = e.key === 'x' ? 'remove' : verbOf(e);
    if (verb === 'undo') {
      if (!card?.shortcut('undo') && !undoHeld()) return;
      e.preventDefault();
      return;
    }
    if (card && !card.reading() && !(card.holding() && ['next', 'prev'].includes(verb))) return;
    if (verb === 'next') move(1);
    else if (verb === 'prev') move(-1);
    // Not on a draft whose delivery is uncertain: it offers reconciliation
    // only, so reject mode would render nothing and strand every key until
    // Esc (found in review of #932).
    else if (!card?.shortcut(verb)) return;
    e.preventDefault();
  }
  $effect(() => {
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });
  $effect(() => {
    selectedId;
    listEl?.querySelector('.row.on')?.scrollIntoView({ block: 'nearest' });
  });

  loadList();
  const timer = setInterval(() => {
    if (document.hidden) return;
    loadList();
  }, 30_000);
  // Leaving the page makes a held send rather than dropping it: the press was
  // the decision, as the mail desk commits held actions on leave. A closed
  // browser leaves the draft unsent in the outbox, which is the safe side.
  // A send committed by leaving reports into a page that is gone, so its
  // failure is handed to the next Outbox mount (`orphaned`, module scope)
  // rather than announced to nobody (found in review of #932).
  let alive = true;
  $effect(() => () => {
    alive = false;
    if (held) commitHeld();
  });
  $effect(() => {
    if (orphaned.unsent) {
      unsent = orphaned.unsent;
      orphaned.unsent = null;
    }
  });
  $effect(() => () => {
    clearInterval(timer);
  });

  // In the event's own zone, as the pane shows it, so the two agree.
  const rowWhen = (p) => (p.start_time ? whenLabel({ start_time: p.start_time, timezone: p.timezone, all_day: p.all_day }) : '');

</script>

<div class="ob" class:wide>
  {#if wide || !detail}
    <aside class="listpane">
      <header class="listhead">
        {#if inbox}<button class="inbox" onclick={inbox}>‹ Inbox</button>{/if}
        <span class="title">Drafts</span>
        {#if counts}
          <span class="count">{counts.all} waiting</span>
          <span class="grow"></span>
          <span class="muted">{resolved} done</span>
        {/if}
      </header>
      {#if unsent}
        <div class="notice failed" role="alert">
          <span class="grow">{unsent.why}</span>
          <button class="undo" onclick={openUnsent}>Open it</button>
        </div>
      {/if}
      {#if held}
        <div class="notice holding" role="status">
          <span class="grow">Sending “{held.title}” in {HOLD_MS / 1000} s</span>
          <button class="undo" onclick={undoHeld}>Undo</button>
        </div>
      {/if}
      <!-- Not an alternative to the hold bar: "this draft just opened" and
           "already sent" arrive while a send is held, and must show. -->
      {#if notice}<div class="notice" role="status">{notice}</div>{/if}
      {#if counts?.all}
        <div class="filters" aria-label="Kind">
          <button class="fchip" disabled={!canFilter} class:on={filter === 'all'} onclick={() => pickKind('all')}>All <span>{counts.all}</span></button>
          {#each KINDS as k}
            {#if counts[k.id] || k.id === 'mail' || k.id === filter}
              <button class="fchip" disabled={!canFilter} class:on={filter === k.id} onclick={() => pickKind(k.id)}>{k.label} <span>{counts[k.id] ?? 0}</span></button>
            {/if}
          {/each}
          {#if counts.nonMail}<span class="muted">{counts.nonMail} non-mail</span>{/if}
        </div>
      {/if}
      <div class="rows" bind:this={listEl}>
        {#if listError || (error && !detail)}<div class="warnline pad">{@render hazardGlyph()}<span>{listError ?? error}</span></div>{/if}
        {#each visible as item (item.id)}
          {@const sum = rowSummary(cache[item.id])}
          {@const moved = live.get(item.id)?.status === 'ok' ? sinceDrafted(readOf(cache[item.id]), live.get(item.id).thread) : null}
          <button class="row" class:on={item.id === selectedId} onclick={() => open(item.id)}>
            <span class="kicon k-{kindOf(item.tool)}">{@render kindGlyph(kindOf(item.tool))}</span>
            <span class="rbody">
              <span class="rtop">
                {#if moved?.grew}
                  <!-- Reread when the draft was opened: the reply now goes to
                       whoever wrote last, not to who the draft answered. -->
                  <span class="rwho">{moved.newest.name || moved.newest.address}</span>
                {:else if sum?.who}
                  <span class="rwho">{sum.who}</span>
                {:else}
                  <span class="rlabel">{item.label}</span>
                  {#if item.account}<span class="acct">{item.account}</span>{/if}
                {/if}
                <span class="grow"></span>
                {#if moved?.grew}<span class="stuck">{moved.grew} new</span>{/if}
                {#if cache[item.id]?.delivery_uncertain}<span class="stuck">check sent</span>{:else if cache[item.id]?.error}<span class="stuck">failed</span>{/if}
                <span class="when">{ago(item.created_at)}</span>
              </span>
              {#if item.headline || sum?.subject}<span class="rhead">{item.headline || sum.subject}</span>{/if}
              {#if rowWhen(item)}<span class="rsnip strong">{rowWhen(item)}</span>
              {:else if docEdit(item.tool, cache[item.id]?.args)?.find != null}
                {@const d = docEdit(item.tool, cache[item.id]?.args)}
                <span class="rsnip">replace “{d.find}” → “{d.replace}”</span>
              {:else if item.snippet}<span class="rsnip">{item.snippet}</span>{/if}
              {#if item.edited}<span class="edited">{editedLabel(item.edited, item.edited_by)}</span>{/if}
            </span>
          </button>
        {:else}
          {#if !listError}
            <div class="empty">
              {#if !loaded}reading drafts…{:else if listed.length}Nothing of this kind is waiting.{:else}Nothing waiting on you.{/if}
            </div>
          {/if}
        {/each}
      </div>
      {#if wide}
        <footer class="keys"><span><kbd>j</kbd><kbd>k</kbd> move</span><span><kbd>↵</kbd> send</span><span><kbd>z</kbd> undo</span><span><kbd>e</kbd> edit</span><span><kbd>a</kbd>/<kbd>⌫</kbd> discard</span><span><kbd>esc</kbd> cancel</span>
          <button onclick={() => help.showModal()}><kbd>?</kbd> all keys</button>
        </footer>
        <dialog bind:this={help} aria-label="Drafts keyboard shortcuts">
          <strong>Drafts keyboard shortcuts</strong>
          <p>j / ↓ next · k / ↑ previous · e edit</p>
          <p>↵ send · z undo latest send or discard within {HOLD_MS / 1000} seconds</p>
          <p>Ctrl or ⌘ + ↵ save edited text and send</p>
          <p>a / ⌫ / Delete / x discard · 1–{REJECT_REASONS.length} during the hold discard immediately with that reason</p>
          <p>Esc cancel an edit or discard</p>
          <button class="undo" onclick={() => help.close()}>Esc or ? to close</button>
        </dialog>
      {/if}
    </aside>
  {/if}

  {#if detail}
    {#key detail.id}
      <DraftCard bind:this={card} {detail} {live} desk={{ wide, back, error, origin }}
        pending={stillPending}
        onhold={approve} onchange={draftChanged} onwrite={written} />
    {/key}
  {:else if wide}
    <section class="pane empty-pane">
      {#if counts && visible.length}<div class="empty">Pick a draft on the left.</div>{/if}
    </section>
  {/if}
</div>

<style>
  .ob { flex: 1; display: flex; min-height: 0; position: relative; }
  .grow { flex: 1; min-width: 0; }
  .muted { color: var(--text-muted); font-size: 12px; }
  .pad { padding: 14px 16px; }
  kbd { font-family: var(--mono); font-size: 10px; padding: 0 4px; border: 1px solid #3a3a4a; border-radius: 4px; color: var(--accent-400); margin-left: 8px; }
  button { font: inherit; color: inherit; cursor: pointer; }

  /* ---- the list ---- */
  .listpane { flex: 1; min-width: 0; display: flex; flex-direction: column; min-height: 0; }
  .wide .listpane { flex: 0 0 400px; border-right: 1px solid #2a2a38; }
  .listhead { display: flex; align-items: baseline; gap: 10px; padding: 20px var(--gutter-gear) 14px var(--gutter); }
  .wide .listhead { padding: 16px 18px 10px; }
  .title { font-weight: 600; font-size: 17px; letter-spacing: -0.02em; }
  .inbox { background: none; border: none; padding: 0; color: var(--accent-300); font-family: var(--mono); font-size: 12px; cursor: pointer; }
  .count { font-family: var(--mono); font-size: 12px; color: var(--accent-400); }
  .filters { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; padding: 0 var(--gutter) 10px; border-bottom: 1px solid #2a2a38; }
  .wide .filters { padding: 0 18px 12px; }
  .fchip { font-size: 12px; padding: 4px 10px; border-radius: 999px; border: 1px solid #2a2a38; background: none; color: var(--text-muted); }
  .fchip span { font-family: var(--mono); font-size: 11px; margin-left: 4px; opacity: 0.8; }
  .fchip.on { background: var(--accent-900); border-color: var(--accent-700); color: var(--text); }
  .rows { flex: 1; overflow-y: auto; min-height: 0; }
  .row { width: 100%; display: flex; gap: 12px; align-items: flex-start; padding: 12px var(--gutter); border: 0; border-bottom: 1px solid #1f2130; background: none; text-align: left; box-sizing: border-box; }
  .wide .row { padding: 12px 18px; }
  .row:hover { background: #181a27; }
  .row.on { background: var(--surface); box-shadow: inset 3px 0 0 var(--accent-500); }
  .row:focus-visible { outline: 1px solid var(--accent-500); outline-offset: -1px; }
  .kicon { width: 30px; height: 30px; flex-shrink: 0; border-radius: 8px; display: grid; place-items: center; background: #1d1f2c; color: var(--text-muted); }
  .k-mail { color: var(--accent-400); }
  .k-event { color: #7fc4b8; }
  .k-doc { color: #e0a458; }
  .k-poll { color: #c792ea; }
  .rbody { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 3px; }
  .rtop { display: flex; align-items: center; gap: 8px; }
  .rlabel { font-size: 11px; font-weight: 600; color: var(--text-muted); text-transform: uppercase; letter-spacing: 0.05em; }
  .acct { font-family: var(--mono); font-size: 10px; color: var(--accent-700); }
  .when { font-family: var(--mono); font-size: 11px; color: var(--text-muted); white-space: nowrap; }
  .rhead { font-size: 14px; font-weight: 500; line-height: 1.35; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .rsnip { font-size: 12px; line-height: 1.45; color: var(--text-muted); overflow: hidden; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; overflow-wrap: anywhere; }
  .rsnip.strong { color: #7fc4b8; }
  .edited { font-family: var(--mono); font-size: 10px; color: var(--accent-400); }
  .keys { display: flex; gap: 14px; flex-wrap: wrap; padding: 9px 18px; border-top: 1px solid #2a2a38; font-size: 11px; color: var(--text-muted); }
  .keys button { background: none; border: none; padding: 0; }
  dialog { color: var(--text); background: var(--bg); border: 1px solid var(--accent-700); border-radius: var(--radius); padding: 24px; }
  dialog::backdrop { background: rgb(0 0 0 / 55%); }
  .keys kbd { margin: 0 2px 0 0; }
  .empty { color: var(--text-muted); font-size: 14px; padding: 40px 20px; text-align: center; }

  /* ---- the draft ---- */
  .pane { flex: 1; min-width: 0; display: flex; flex-direction: column; min-height: 0; }
  .empty-pane { justify-content: center; }
  .warnline { display: flex; align-items: flex-start; gap: 8px; font-size: 12px; color: var(--hazard); line-height: 1.45; }
  .notice.holding, .notice.failed { display: flex; align-items: center; gap: 10px; }
  .notice.failed { color: var(--hazard); background: rgba(255, 140, 90, 0.1); }
  .undo { border: 1px solid currentColor; background: none; color: inherit; border-radius: var(--radius-chip); padding: 2px 10px; font: inherit; font-size: 12px; cursor: pointer; }
  .notice { margin: 0 18px 10px; padding: 7px 10px; border-radius: var(--radius-chip); background: rgba(127, 196, 184, 0.1); color: #7fc4b8; font-size: 12px; overflow-wrap: anywhere; }
  .rwho { font-size: 14px; font-weight: 600; color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
  .stuck { font-family: var(--mono); font-size: 10px; padding: 1px 6px; border-radius: 4px; background: #3a2e1a; color: var(--hazard); white-space: nowrap; }
</style>
