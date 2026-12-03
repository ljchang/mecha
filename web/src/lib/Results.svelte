<script>
  import { apiFetch as fetch } from './api.js';
  import ChatProse from './ChatProse.svelte';
  import { KIND_WORDS, RUN_STATES, openChatHref, runState, taintBadge, when } from './background.js';
  import { HOLD_MS, VERDICTS, draftLine, earlierLine, heldWords, visibleCards } from './results.js';
  // Review → Agent jobs: what an unattended run came back with
  // (ASSISTANT-FOLLOW-THROUGH-DESIGN.md §Jobs from the web, step 1).
  //
  // One card per scheduled trigger (its newest run nobody has judged) and per
  // woken follow-up. The answer goes through ChatProse, the renderer every
  // reply goes through — a run's answer can carry a page it read, so it is
  // never markup. A verdict waits HOLD_MS here with Undo before it is
  // written, so the store stays append-only and a mis-tap costs nothing.
  //
  // `count` is bound by the Agent jobs view, so "nothing waiting on your
  // verdict" is said only once this list has answered and holds nothing:
  // null while reading or unreadable — never zero for "could not look".
  let { navigate = () => {}, count = $bindable(null) } = $props();

  let body = $state(null);
  let error = $state('');
  let held = $state(null);
  let failed = $state('');
  let now = $state(Date.now());
  let timer = null;

  async function load() {
    try {
      const r = await fetch('/api/results');
      if (!r.ok) throw new Error((await r.text()).trim() || `HTTP ${r.status}`);
      const b = await r.json();
      if (b.error) throw new Error(b.error);
      body = b;
      error = '';
    } catch (e) {
      error = String(e?.message ?? e);
    }
    now = Date.now();
  }

  $effect(() => {
    load();
    const seen = () => document.visibilityState === 'visible';
    const poll = setInterval(() => seen() && !held && load(), 30_000);
    const onShow = () => seen() && !held && load();
    document.addEventListener('visibilitychange', onShow);
    return () => {
      clearInterval(poll);
      document.removeEventListener('visibilitychange', onShow);
      // Leaving the view is not an undo: a held verdict is written now.
      if (held) commit(held);
    };
  });

  const cards = $derived(visibleCards(body?.cards, held));
  $effect(() => {
    count = error || body === null ? null : cards.length + (held ? 1 : 0);
  });

  function hold(card, verdict) {
    // A second tap while one is held writes the first at once: one hold at a
    // time, as the board keeps it.
    if (held) commit(held);
    failed = '';
    held = { id: card.id, name: card.name, verdict };
    const mine = held;
    timer = setTimeout(() => held === mine && commit(mine), HOLD_MS);
  }

  function undo() {
    clearTimeout(timer);
    held = null;
  }

  async function commit(h) {
    clearTimeout(timer);
    if (held?.id === h.id) held = null;
    try {
      const r = await fetch('/api/results/verdict', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ id: h.id, verdict: h.verdict }),
      });
      if (!r.ok) throw new Error((await r.text()).trim() || `HTTP ${r.status}`);
    } catch (e) {
      failed = `“${h.name}” was not ${heldWords(h.verdict)}: ${e?.message ?? e}`;
    }
    await load();
  }

  const stamp = (c) => (c.finished_at ? `ended ${when(c.finished_at, now)}` : 'no time recorded');
</script>

<svelte:window onkeydown={(e) => {
  if (held && e.key === 'z' && !e.metaKey && !e.ctrlKey && !e.altKey && !/^(INPUT|TEXTAREA|SELECT)$/.test(e.target?.tagName ?? '') && !e.target?.isContentEditable) {
    e.preventDefault();
    undo();
  }
}} />

<section class="results">
  {#if error}<div class="err">finished runs could not be read: {error}</div>{/if}
  {#if failed}<div class="err" role="alert">{failed}</div>{/if}
  {#if body?.unreadable}
    <!-- Either way round: a skipped run line may hide a result, and a
         skipped verdict line may bring back one already judged. -->
    <div class="note">{body.unreadable} record{body.unreadable === 1 ? '' : 's'} could not be read — a result may be missing here, or one you already judged may be back.</div>
  {/if}
  {#if body?.truncated}
    <div class="note">only the newest scheduled runs were read — an "earlier runs" count may be short.</div>
  {/if}
  {#if held}
    <div class="holding" role="status">
      <span class="grow">“{held.name}” {heldWords(held.verdict)} in {HOLD_MS / 1000} s</span>
      <button class="undo" onclick={undo}>Undo <kbd>z</kbd></button>
    </div>
  {/if}
  {#if cards.length}<h2>Finished — read and judge</h2>{/if}
  {#each cards as c (c.id)}
    {@const st = RUN_STATES[runState(c.state)]}
    {@const badge = taintBadge(c)}
    {@const href = openChatHref(c)}
    {@const earlier = earlierLine(c)}
    <article class:broke={c.state === 'failed'}>
      <div class="head">
        <span class="chip">{KIND_WORDS[c.kind] ?? c.kind}</span>
        <span class="chip {st.cls}">{st.word}</span>
        {#if badge === 'outside'}
          <span class="chip broke" title="third-party content was in this run's conversation">outside content</span>
        {:else if badge === 'unknown'}
          <span class="chip" title="this run's taint was not recorded — not the same as clean">taint unknown</span>
        {/if}
        <span class="when">{stamp(c)}</span>
      </div>
      <h3>{c.name}</h3>
      {#if c.detail}<p class:hazard={c.state === 'failed'}>{c.detail}</p>{/if}
      {#if c.answer}
        <div class="answer"><ChatProse text={c.answer} actions="mecha" hidePictureRefs download /></div>
        {#if c.answer_cut}<p class="note">the answer is longer than this — the rest is in its chat.</p>{/if}
      {:else if c.kind === 'follow_up'}
        <p>its answer is in the chat it was proposed in.</p>
      {:else if c.resumed}
        <p>it asked you a question and went on as your turn in its chat — the answer and any drafts are there.</p>
      {:else if c.state !== 'failed'}
        <p class="note">no answer could be read from this run's transcript.</p>
      {/if}
      {#if c.drafts_error}
        <p class="hazard">its drafts could not be read: {c.drafts_error}</p>
      {/if}
      {#if c.drafts?.length}
        <div class="drafts">
          <span class="dlabel">drafts it staged</span>
          {#each c.drafts as d (d.id)}<span class="draft">{draftLine(d)}</span>{/each}
        </div>
      {/if}
      {#if earlier}<p class="note">{earlier}</p>{/if}
      <div class="actions">
        {#each VERDICTS as [word, label] (word)}
          <button class="verdict" class:primary={word === 'useful'} onclick={() => hold(c, word)}>{label}</button>
        {/each}
        <span class="grow"></span>
        {#if c.drafts?.some((d) => d.status === 'pending')}
          <button onclick={() => navigate('review/outbox')}>Outbox</button>
        {/if}
        {#if href}<button onclick={() => (location.hash = href)}>Open chat</button>{/if}
      </div>
    </article>
  {/each}
</section>

<style>
  .results { display: flex; flex-direction: column; gap: 8px; margin-bottom: 10px; }
  .results:empty { display: none; }
  h2 { font-size: 13px; font-weight: 600; color: var(--text-muted); margin: 4px 0 2px; }
  article { background: var(--bg); border: 1px solid var(--accent-900); border-radius: var(--radius); padding: 13px 14px; display: flex; flex-direction: column; gap: 8px; }
  article.broke { border-color: var(--hazard); }
  .head { display: flex; gap: 6px; flex-wrap: wrap; align-items: center; }
  .when { font-family: var(--mono); font-size: 10.5px; color: var(--text-muted); margin-left: auto; }
  h3 { font-size: 14px; margin: 0; font-weight: 500; line-height: 1.4; overflow-wrap: anywhere; }
  p { margin: 0; font-size: 12.5px; color: var(--text-muted); line-height: 1.5; overflow-wrap: anywhere; }
  .hazard { color: var(--hazard); }
  .answer { font-size: 14px; line-height: 1.55; border-left: 2px solid var(--accent-900); padding-left: 12px; overflow-wrap: anywhere; }
  .drafts { display: flex; flex-direction: column; gap: 3px; font-family: var(--mono); font-size: 11px; color: var(--text); }
  .dlabel { color: var(--text-muted); }
  .draft { overflow-wrap: anywhere; }
  .actions { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
  .grow { flex: 1; }
  button { font-family: var(--mono); font-size: 11px; color: var(--text); background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius-chip); min-height: 40px; padding: 8px 12px; cursor: pointer; }
  button.primary { color: var(--accent-400); border-color: var(--accent-400); }
  .chip.broke { color: var(--hazard); border-color: var(--hazard); }
  .agent { color: var(--accent-400); border-color: var(--accent-700); }
  .ready { color: var(--text); border-color: var(--accent-700); }
  .holding { display: flex; align-items: center; gap: 10px; font-size: 13px; color: var(--text); background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius); padding: 8px 12px; }
  .note { font-family: var(--mono); font-size: 11px; color: var(--text-muted); line-height: 1.45; overflow-wrap: anywhere; }
  .err { color: var(--hazard); font-size: 12.5px; line-height: 1.45; overflow-wrap: anywhere; }
</style>
