<script>
  import { untrack } from 'svelte';
  import Dictate from './Dictate.svelte';
  import ProjectName from './ProjectName.svelte';
  import { captureDue, sheetAction, tagChoices } from './task-view.js';
  import { taskForm, dateChoice, fitSheet } from './projects.js';
  import { post } from './run-actions.js';

  let { row, draft, projects, items, save, cancel, created } = $props();
  const original = untrack(() => taskForm(row));
  let name = $state(original.name);
  let addDue = $state(original.due);
  let addContext = $state(original.context);
  let lane = $state(original.lane);
  let project = $state(original.project);
  let notes = $state(untrack(() => draft ?? original.notes));
  let pick = $state(false);
  let busy = $state(false);
  let error = $state('');
  let tagBox = $state(), projectButton = $state();
  const parent = $derived(projects?.find(p => p.node_id === project));
  const list = $derived(parent?.layout === 'checklist');
  const tagChips = $derived(tagChoices(items, addContext));
  function pickTag(tag) {
    addContext = tag;
    tagBox?.focus();
  }

  let when = $state(null);
  let whenDismissed = $state(false);
  let explicit = $state(!!original.due);
  let parseSeq = 0;
  let parsing;
  function parseWhen(text) {
    const seq = ++parseSeq;
    parsing = post('/api/tasks/parse', { text }).catch(() => null).then(w => {
      if (seq !== parseSeq) return;
      if (!w || when?.text !== w?.text) whenDismissed = false;
      when = w;
    });
  }

  function choose(p, fresh) {
    if (fresh) created(p);
    project = p?.node_id ?? null;
    pick = false;
    projectButton.focus();
  }

  async function submit() {
    if (busy || pick || !name.trim()) return;
    busy = true;
    try {
      if (!explicit) await parsing;
      const form = {
        name: name.trim(), lane: !projects || list ? null : lane, project,
        due: captureDue(addDue, when, whenDismissed || explicit) ?? '',
        context: addContext.trim(), notes,
      };
      await save(form);
    } catch (e) {
      error = e.message;
      busy = false;
    }
  }

  function sheetKey(event) {
    const action = sheetAction(event, busy);
    if (!action) return;
    event.preventDefault();
    if (action === 'close' && !busy) cancel();
    if (action === 'capture') submit();
  }

  function show(node) {
    const stop = fitSheet(node, window.visualViewport);
    node.showModal();
    // A form tall enough to scroll takes the first focus itself. Put it on the name.
    node.querySelector('.name').focus();
    window.addEventListener('keydown', sheetKey);
    return { destroy() {
      stop();
      window.removeEventListener('keydown', sheetKey);
      node.close();
    }};
  }
</script>

<dialog use:show class="sheet" aria-label={row?.id ? 'Edit task' : 'New task'}
  oncancel={e => { e.preventDefault(); if (!busy) cancel(); }}>
  <div class="panel">
    <div class="fields">
      <div class="line">
        <input class="name" aria-label="Task" placeholder="What needs doing?"
          bind:value={name} oninput={e => parseWhen(e.currentTarget.value)} />
        <Dictate onText={(text, err) => {
          if (text) { name = name ? name + ' ' + text : text; parseWhen(name); }
          if (err) error = err;
        }} />
      </div>
      {#if when && !whenDismissed && !explicit}
        <button onclick={() => whenDismissed = true} title="Ignore this date">Due {when.due} · from “{when.text}” ✕</button>
      {/if}
      {#if projects && !list && !row?.reply_owed}
        <div role="group" aria-label="Who does it">
          <span>Who does it</span>
          <div class="line">
            {#each [['yours','Me'], ['mecha','mecha'], ['shared','Together']] as [key, label]}
              <button aria-pressed={lane === key} onclick={() => lane = key}>{label}</button>
            {/each}
          </div>
          {#if !row?.id && lane !== 'yours'}<span>Adding this task starts mecha. Sends wait for your review.</span>{/if}
        </div>
      {/if}
      <div role="group" aria-label="Due">
        <span>Due <i>optional</i></span>
        <div class="line">
          {#each [[null,'No date'], [0,'Today'], [1,'Tomorrow'], [7,'Next week']] as [days, label]}
            {@const date = dateChoice(days)}
            <button aria-pressed={(captureDue(addDue, when, explicit || whenDismissed) ?? '') === date}
              onclick={() => { explicit = true; addDue = date; }}>{label}</button>
          {/each}
          <input type="date" aria-label="Pick a date" bind:value={addDue} onchange={() => explicit = true} />
        </div>
      </div>
      {#if projects}
        <div>
          <span>Project</span>
          <button class="project" bind:this={projectButton} aria-expanded={pick} onclick={() => pick = !pick}>
            {parent?.name ?? (project && row?.project ? 'No project · ' + row.project : 'No project')}
          </button>
          {#if pick}
            <ProjectName {projects} picker {choose} cancel={() => pick = false} />
          {/if}
        </div>
      {/if}
      <label><span>Tag <i>optional</i></span>
        <input placeholder="@phone, @errands" autocomplete="off" bind:this={tagBox} bind:value={addContext} />
      </label>
      {#if tagChips.length}
        <div class="line" role="group" aria-label="Tags on the board">
          {#each tagChips as tag (tag)}
            <button class="tagchip" onclick={() => pickTag(tag)}>{tag}</button>
          {/each}
        </div>
      {/if}
      <span>Notes · mecha reads these when it takes the task.</span>
      <textarea rows="3" aria-label="Notes" placeholder="Notes" bind:value={notes}></textarea>
    </div>
    {#if error}<div role="alert">{error}</div>{/if}
    <footer>
      <button disabled={busy} onclick={cancel}>Cancel</button>
      <button class="primary" disabled={busy || pick || !name.trim()} onclick={submit}>{row?.id ? 'Save' : 'Add task'}</button>
    </footer>
  </div>
</dialog>

<style>
  dialog { position: fixed; inset: 0; margin: 0 auto; padding: 0; background: transparent; color: var(--text); border: 0; width: min(100%, 560px); max-width: 100%; height: var(--height, 100dvh); max-height: none; overflow: hidden; overscroll-behavior: none; }
  dialog[open] { display: flex; align-items: flex-end; }
  dialog::backdrop { background: color-mix(in srgb, var(--void) 75%, transparent); }
  .panel { min-width: 0; width: 100%; max-height: min(96dvh, 100%); display: flex; flex-direction: column; border-radius: 16px 16px 0 0; background: var(--surface); }
  .fields { min-height: 0; overflow-y: auto; overscroll-behavior: contain; display: grid; grid-auto-rows: max-content; grid-template-columns: minmax(0,1fr); gap: 18px; padding: 20px 18px; }
  .line, footer { display: flex; gap: 6px; flex-wrap: wrap; }
  .name { flex: 1; }
  input[type=date] { flex: 1 1 150px; color-scheme: dark; }
  .project { text-align: left; width: 100%; overflow-wrap: anywhere; }
  span { display: block; margin: 4px 0 6px; font-size: 13px; color: var(--text-muted); }
  i { font-style: normal; }
  footer { justify-content: flex-end; flex: none; border-top: 1px solid var(--accent-900); padding: 10px 18px max(12px, env(safe-area-inset-bottom)); }
  [role=alert] { padding: 8px 18px; max-height: 20dvh; overflow: auto; }
</style>
