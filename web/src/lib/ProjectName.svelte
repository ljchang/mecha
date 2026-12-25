<script>
  import { projectChoices } from './projects.js';
  import { post } from './run-actions.js';
  let { projects, choose, cancel, picker = false, rename = null } = $props();
  const label = $derived(picker ? 'Find or create a project' : 'Project name');
  let name = $state('');
  let matches = $state(null);
  let error = $state('');
  let busy = $state(false);
  const focus = node => {
    name = rename?.name ?? '';
    node.focus();
  };

  async function save(verb, fields) {
    if (busy) return;
    busy = true;
    error = '';
    try {
      const result = await post('/api/tasks/projects/' + verb, fields);
      if (result.matches) matches = result.matches;
      else choose(result, true);
    } catch (e) {
      error = e.message;
    } finally {
      busy = false;
    }
  }
  function create(insist = false) {
    const text = name.trim();
    if (!text) return;
    if (rename) save('rename', { id: rename.node_id, name: text });
    else save('create', { name: text, insist });
  }
  function pick(match) {
    const existing = projects.find(p => p.node_id === match.node_id);
    if (existing?.status === 'archived') save('restore', { id: match.node_id });
    else if (existing) choose(existing);
    else save('adopt', { id: match.node_id });
  }
</script>

<div class="project-name" class:picker>
  <input use:focus placeholder={label} aria-label={label} bind:value={name} disabled={busy}
    oninput={() => matches = null} onkeydown={e => {
      if (e.isComposing) return;
      if (e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); create(); }
      if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); cancel(); }
    }} />
  {#if matches}
    <div class="choices">
      {#each matches as m}
        {@const listed = projects.find(p => p.node_id === m.node_id)}
        <button disabled={busy || (!listed && !['project','area','org','topic','goal'].includes(m.node_type))}
          onclick={() => pick(m)}>
          {listed ? listed.status === 'archived' ? 'Restore' : 'Use' : 'Adopt'} {m.name} · {m.node_type} · {m.node_id}
        </button>
      {/each}
      <button disabled={busy} onclick={() => create(true)}>Create a separate project</button>
    </div>
  {:else if picker}
    <div class="choices">
      {#if !name.trim()}<button onclick={() => choose(null)}>No project</button>{/if}
      {#each projectChoices(projects, name) as p (p.node_id)}
        <button disabled={busy} onclick={() => choose(p)}>{p.name}</button>
      {/each}
      {#if name.trim()}<button disabled={busy} onclick={() => create()}>Create “{name.trim()}”</button>{/if}
    </div>
  {:else}
    <button class="primary" disabled={busy || !name.trim()} onclick={() => create()}>{rename ? 'Save' : 'Create'}</button>
  {/if}
  {#if !picker}<button disabled={busy} onclick={cancel}>Cancel</button>{/if}
  {#if error}<div role="alert">{error}</div>{/if}
</div>

<style>
  .project-name { display: flex; flex-wrap: wrap; gap: 8px; width: 100%; }
  input { flex: 1 1 220px; }
  .choices { display: flex; flex-direction: column; flex-basis: 100%; max-height: 220px; overflow: auto; padding: 4px; gap: 4px; }
  .choices button { text-align: left; flex-shrink: 0; overflow-wrap: anywhere; }
  .picker { border: 1px solid var(--accent-700); border-radius: var(--radius); padding: 8px; }
</style>
