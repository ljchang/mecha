<script>
  import { apiFetch as fetch } from './api.js';
  import { scheduleWords } from './jobs.js';
  import { watchDecision } from './watch-proposal.js';
  import { untrack } from 'svelte';

  let { card, ondecide = () => {} } = $props();
  let fields = $state(untrack(() => structuredClone($state.snapshot(card.edit))));
  let editing = $state(false);
  let rejecting = $state(false);
  let reason = $state('');
  let error = $state('');
  let busy = $state(false);
  let result = $state('');
  const changed = $derived(JSON.stringify(fields) !== JSON.stringify(card.edit));

  async function decide(accepting) {
    if (busy || !card.pending) return;
    busy = true;
    error = '';
    try {
      const { url, body } = watchDecision(card, fields, accepting, reason);
      const res = await fetch(url, {
        method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body),
      });
      if (!res.ok) throw new Error((await res.text()).trim());
      result = (await res.json()).said || (accepting ? 'Watch accepted.' : 'Watch rejected.');
      ondecide(result);
    } catch (e) {
      error = e.message;
    } finally {
      busy = false;
    }
  }
</script>

{#if result}
  <div role="status">{result}</div>
{:else}
  <article>
    {#if card.armed}
      <p class="warning">This conversation read outside content. Check what mecha will watch, the prompt and every line of the program before accepting.</p>
    {/if}
    {#if editing}
      <fieldset disabled={busy}>
        <label>Watching<input bind:value={fields.watching} maxlength="300" /></label>
        <label>Schedule (cron)<input bind:value={fields.schedule} /></label>
        <label>Time zone<input bind:value={fields.timezone} /></label>
        <label>When it changes<textarea rows="4" bind:value={fields.prompt}></textarea></label>
        <label>Program<textarea class="code" rows="6" spellcheck="false" bind:value={fields.program}></textarea></label>
        <label>Name<input bind:value={fields.name} /></label>
        <label>Description<input bind:value={fields.description} maxlength="200" /></label>
        <strong>Allowed reads</strong>
        {#each card.edit.tools as tool}
          <label class="choice"><input type="checkbox" value={tool} bind:group={fields.tools} />{tool}</label>
        {/each}
      </fieldset>
    {:else}
      <div><strong>Watching</strong><h3>{fields.watching}</h3></div>
      <div><strong>How often</strong>{scheduleWords(fields.schedule)} · {fields.timezone}</div>
      <div><strong>When it changes</strong><p>{fields.prompt}</p></div>
      <div><strong>Reading at proposal{card.outside ? ' · outside content' : ''}</strong><pre class:outside={card.outside}>{card.reading}</pre></div>
      <details><summary>Show the check</summary><pre>{fields.program}</pre></details>
      <div>{card.reads}<p class="code">{fields.tools.join(', ')}</p></div>
      <small>{fields.name} · {fields.description}</small>
    {/if}
    <small>{changed ? 'The edited schedule starts a run at its first check.' : 'Equal readings skip the run.'} If the check fails, the job runs anyway. The job is read-only.</small>
    {#if error}<p class="warning" role="alert">{error}</p>{/if}
    {#if !card.pending}
      <p>Already decided.</p>
    {:else if rejecting}
      <label>Reason for declining<textarea rows="2" bind:value={reason}></textarea></label>
      <div class="actions">
        <button disabled={busy} onclick={() => rejecting = false}>Back</button>
        <button disabled={busy || !reason.trim()} onclick={() => decide(false)}>Reject</button>
      </div>
    {:else}
      <div class="actions">
        <button class="primary" disabled={busy || !fields.tools.length} onclick={() => decide(true)}>
          {busy ? 'Saving…' : editing ? 'Accept edits' : 'Accept'}
        </button>
        {#if editing}
          <button disabled={busy} onclick={() => { fields = structuredClone($state.snapshot(card.edit)); editing = false; error = ''; }}>Cancel edits</button>
        {:else}
          <button disabled={busy} onclick={() => editing = true}>Edit</button>
          <button disabled={busy} onclick={() => rejecting = true}>Reject…</button>
        {/if}
      </div>
    {/if}
  </article>
{/if}

<style>
  article, fieldset { display: grid; gap: 14px; min-width: 0; grid-template-columns: minmax(0,1fr); }
  article { padding: 16px; background: var(--bg); border: 1px solid var(--accent-700); border-radius: 14px; font-size: 14px; line-height: 1.5; overflow-wrap: anywhere; }
  strong, small { display: block; color: var(--text-muted); font-size: 12px; }
  p, pre, h3 { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; unicode-bidi: isolate; }
  pre, .code { font: 12px/1.55 var(--mono); }
  pre { margin-top: 5px; padding: 10px; background: var(--accent-900); }
  .outside { border-left: 3px solid var(--hazard); }
  summary { cursor: pointer; color: var(--accent-400); }
  .warning { color: var(--hazard); }
  fieldset { margin: 0; padding: 0; border: 0; }
  input:not([type=checkbox]), textarea { display: block; width: 100%; box-sizing: border-box; padding: 9px; background: var(--bg); color: inherit; border: 1px solid var(--accent-700); border-radius: 6px; }
  .choice, .actions { display: flex; align-items: center; gap: 8px; }
  .actions { flex-wrap: wrap; }
  button { font: inherit; padding: 8px 15px; min-height: 44px; border: 1px solid var(--accent-700); color: inherit; border-radius: 10px; background: transparent; cursor: pointer; }
  .primary { background: var(--accent-400); color: var(--bg); font-weight: 600; }
  button:disabled { opacity: .55; }
</style>
