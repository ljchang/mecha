<script>
  import { ORDERS, WHO } from './task-view.js';

  let { view, change } = $props();
</script>

<div class="controls">
  <div class="layouts" role="group" aria-label="Layout">
    {#each [false, true] as board}
      <button aria-pressed={view.board === board} onclick={() => change({ board })}>{board ? 'Board' : 'List'}</button>
    {/each}
  </div>
  <button aria-pressed={view.now} onclick={() => change({ now: !view.now })}>Now only</button>
  <select aria-label="Whose tasks" value={view.whose} onchange={(e) => change({ whose: e.currentTarget.value })}>
    {#each WHO as [key, name]}<option value={key}>{name}</option>{/each}
  </select>
  <select aria-label="Order by" value={view.order} onchange={(e) => change({ order: e.currentTarget.value })}>
    {#each ORDERS as [key, name]}<option value={key}>{name}</option>{/each}
  </select>
</div>

<style>
  .controls, .layouts { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
  .controls { width: 100%; }
  button, select { font: 13px var(--sans); color: var(--text-muted); background: var(--bg); border: 1px solid var(--accent-900); border-radius: var(--radius); min-height: 40px; padding: 6px 10px; cursor: pointer; }
  .layouts { gap: 0; }
  .layouts button:first-child { border-radius: var(--radius) 0 0 var(--radius); }
  .layouts button:last-child { border-radius: 0 var(--radius) var(--radius) 0; }
  button[aria-pressed=true], button:hover, select:hover { color: var(--text); border-color: var(--accent-500); background: var(--accent-900); }
  @media (max-width: 899px) {
    .controls { display: grid; grid-template-columns: 1fr 1fr; }
    .layouts button { flex: 1; }
  }
</style>
