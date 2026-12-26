<script>
  import { closed, running, taskTitle } from './task-view.js';
  import { dropIndex } from './projects.js';
  import ProjectName from './ProjectName.svelte';

  let { columns, card, move, projects = null, add, quick, fold, file, editProject, reorder, canOrder, layout = true } = $props();
  let board;
  let drag = $state(null);
  let target = $state(null);
  let frame;
  let menu = $state(null);
  let naming = $state(null);
  let drafts = $state({});
  let saving = $state({});

  function hit(x, y) {
    const el = document.elementFromPoint(x, y);
    const under = el?.closest('[data-column]');
    if (!board.contains(under)) return null;
    const key = under.dataset.column;
    const group = columns.find(c => c.key === key);
    if (!group || (!group.status && !group.filing)) return null;
    if (key !== drag.from) return { key };
    if (!canOrder || !group.filing) return null;
    const row = el.closest('[data-index]');
    if (!row) return null;
    const over = Number(row.dataset.index);
    if (closed(group.rows[over])) return null;
    const box = row.getBoundingClientRect();
    const after = y > box.top + box.height / 2;
    const to = dropIndex(group.rows.findIndex(t => t.id === drag.id), over, after);
    return to === null ? null : { key, to, over, after };
  }

  // The grip owns the pointer. Keep scrolling even when a finger holds still.
  function scroll() {
    const pane = board.closest('[data-work-scroll]');
    const { top, bottom } = pane.getBoundingClientRect();
    const dy = drag.y < top + 48 ? -10 : drag.y > bottom - 48 ? 10 : 0;
    if (dy) {
      pane.scrollTop += dy;
      target = hit(drag.x, drag.y);
    }
    frame = requestAnimationFrame(scroll);
  }

  function start(e, t) {
    if (!e.isPrimary || e.button !== 0 || drag || (layout && running(t))) return;
    const from = e.currentTarget.closest('[data-column]').dataset.column;
    board.setPointerCapture(e.pointerId);
    drag = { id: t.id, ...taskTitle(t), from, pointer: e.pointerId, x: e.clientX, y: e.clientY };
  }

  function track(e) {
    if (drag?.pointer !== e.pointerId) return;
    drag.x = e.clientX;
    drag.y = e.clientY;
    target = hit(drag.x, drag.y);
    frame ??= requestAnimationFrame(scroll);
  }

  function cancel() {
    cancelAnimationFrame(frame);
    frame = drag = target = null;
  }

  function drop(e) {
    if (drag?.pointer !== e.pointerId) return;
    const dest = hit(e.clientX, e.clientY);
    const task = columns.find(c => c.key === drag.from)?.rows.find(t => t.id === drag.id);
    const group = columns.find(c => c.key === dest?.key);
    cancel();
    if (!task || !group) return;
    if (group.status) {
      if (!running(task) && !task.parked_at) move(task, group.status);
    } else if (dest.to != null) reorder(task.id, dest.to);
    else file(task, group.project ?? null);
  }

  async function enter(e, p) {
    const id = p.node_id;
    const name = drafts[id]?.trim();
    if (e.key !== 'Enter' || e.isComposing || !name || saving[id]) return;
    e.preventDefault();
    saving[id] = true;
    const box = e.currentTarget;
    try {
      if (await quick(name, id) && name === drafts[id]?.trim()) drafts[id] = '';
      if (document.activeElement === document.body && box.isConnected) box.focus();
    } finally {
      saving[id] = false;
    }
  }
  function option(verb, project, extra) {
    menu = null;
    editProject(verb, project, extra);
  }
  $effect(() => () => cancelAnimationFrame(frame));
</script>

<div class="board" class:layout bind:this={board} role="group" aria-label={layout ? 'Task board' : 'Projects'}
  onpointermove={track} onpointerup={drop} onpointercancel={cancel} onlostpointercapture={cancel}>
  {#each columns as group (group.key)}
    {@const p = group.project}
    {@const list = p?.layout === 'checklist'}
    {@const lit = target?.key === group.key}
    <section aria-label={group.label} data-column={group.key} class:more={group.more} class:target={lit}>
      {#if group.status}
        <h2>{group.label} <span>{group.total > group.rows.length ? 'Latest 10' : group.rows.length}</span></h2>
      {:else}
        <div class="heading">
          <button class="bare fold" aria-expanded={group.open} onclick={() => fold(group.key)}>
            {#if group.more}
              {group.open ? 'Hide' : 'Show'} {group.key === 'someday' ? group.label : group.label.toLowerCase()}
            {:else}
              <svg width="12" height="12" aria-hidden="true"><path d="M4 2l4 4-4 4" fill="none" stroke="currentColor" stroke-width="1.6" /></svg>
              {group.label}
            {/if}
            {#if group.count}<span>{group.count}</span>{/if}
          </button>
          {#if p}
            <button class="bare" aria-label={'Options for ' + p.name} aria-expanded={menu === group.key}
              onclick={() => { naming = null; menu = menu === group.key ? null : group.key; }}>Options</button>
          {/if}
        </div>
        {#if p && menu === group.key}
          <div class="options">
            {#if naming === group.key}
              <ProjectName {projects} rename={p} cancel={() => naming = null} choose={() => option('refresh', p)} />
            {:else}
              <button onclick={() => naming = group.key}>Rename</button>
              <button onclick={() => option(p.rank == null ? 'pin' : 'unpin', p)}>{p.rank == null ? 'Keep at top' : 'Stop keeping at top'}</button>
              <button onclick={() => option('layout', p, { layout: list ? 'list' : 'checklist' })}>{list ? 'Show as tasks' : 'Show as checklist'}</button>
              <button onclick={() => option('archive', p)}>Archive</button>
            {/if}
          </div>
        {/if}
      {/if}
      {#if group.open}
        {#each group.rows as task, i (task.id)}
          <div class="item" data-index={i} class:dragging={drag?.id === task.id}
            class:before={lit && target.over === i && !target.after} class:after={lit && target.over === i && target.after}>
            {@render card(task, start)}
          </div>
        {:else}
          {#if !group.more && !list}<p>{layout ? 'No tasks' : 'Drag a task here.'}</p>{/if}
        {/each}
        {#if list}
          <input aria-label={'Add a task to ' + group.label} placeholder="Add an item"
            bind:value={drafts[p.node_id]} onkeydown={e => enter(e, p)} />
        {:else if group.filing}
          <button class="bare add" aria-label={'Add a task to ' + group.label} onclick={() => add(p)}>Add task</button>
        {:else if group.key === 'archive'}
          {#each projects.filter(p => p.status === 'archived') as archived}
            <div class="heading"><bdi>{archived.name}</bdi><button onclick={() => option('restore', archived)}>Restore</button></div>
          {/each}
        {/if}
      {/if}
    </section>
  {/each}
  {#if drag}
    <div class="ghost" aria-hidden="true" style:left={drag.x + 'px'} style:top={drag.y + 'px'}>{drag.title}</div>
  {/if}
</div>

<style>
  .board { display: grid; grid-template-columns: minmax(0,1fr); gap: 12px; align-items: start; }
  section { background: color-mix(in srgb, var(--surface) 55%, var(--bg)); padding: 4px 8px 6px 14px; border: 1px solid transparent; border-radius: 12px; overflow-wrap: anywhere; }
  .layout section:not(.more) { min-height: 120px; padding: 6px; }
  .more { grid-column: 1 / -1; background: none; padding: 0; }
  .heading, h2 { display: flex; justify-content: space-between; align-items: center; gap: 6px; }
  h2 { font: 600 16px var(--sans); margin: 0; padding: 10px; }
  .options { display: flex; flex-wrap: wrap; gap: 8px; padding: 4px 0 12px; }
  .heading .fold { flex: 1; min-width: 0; text-align: left; }
  section:not(.more) .heading .fold { color: var(--text); font-size: 16px; font-weight: 600; padding-left: 0; }
  svg { margin-right: 6px; }
  [aria-expanded=true] svg { transform: rotate(90deg); }
  span, p { color: var(--text-muted); font-weight: 400; margin-left: 6px; }
  p { font-size: 13px; }
  .item { border-top: 1px solid var(--accent-900); }
  .add { margin-left: 36px; }
  input { margin: 6px 0; }
  .target { background: var(--accent-900); border-color: var(--accent-400); }
  .dragging { opacity: 0.45; }
  .before { box-shadow: 0 -2px var(--accent-400); }
  .after { box-shadow: 0 2px var(--accent-400); }
  .ghost { position: fixed; z-index: 6; pointer-events: none; transform: translate(-60%, -110%); font-size: 14px; padding: 10px; border-radius: var(--radius); color: var(--void); background: var(--accent-300); max-width: 200px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  @media (min-width: 900px) { .layout { grid-template-columns: repeat(3, minmax(0, 1fr)); } }
</style>
