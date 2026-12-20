<script>
  import { columnOf, running, taskTitle } from './task-view.js';

  let { columns, card, move } = $props();
  let board;
  let drag = $state(null);
  let target = $state(null);
  let frame;

  function hit(x, y) {
    const under = document.elementFromPoint(x, y)?.closest('[data-column]');
    const status = board.contains(under) ? under.dataset.column : null;
    return status !== drag.from ? status : null;
  }

  // A finger on the grip cannot scroll the page. Carry it to the next
  // column when it reaches the edge of the scroller.
  function scroll() {
    const pane = board.parentElement;
    const { top, bottom } = pane.getBoundingClientRect();
    const dy = drag.y < top + 48 ? -10 : drag.y > bottom - 48 ? 10 : 0;
    if (dy) {
      pane.scrollTop += dy;
      target = hit(drag.x, drag.y);
    }
    frame = requestAnimationFrame(scroll);
  }

  function start(e, t) {
    if (!e.isPrimary || e.button !== 0 || running(t) || drag) return;
    board.setPointerCapture(e.pointerId);
    drag = { id: t.id, ...taskTitle(t), from: columnOf(t), pointer: e.pointerId, x: e.clientX, y: e.clientY };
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
    const status = hit(e.clientX, e.clientY);
    const task = columns.find((c) => c.status === drag.from)?.rows.find((t) => t.id === drag.id);
    cancel();
    if (task && status && !running(task)) move(task, status);
  }

  $effect(() => () => cancelAnimationFrame(frame));
</script>

<div class="board" bind:this={board} role="group" aria-label="Task board"
  onpointermove={track} onpointerup={drop} onpointercancel={cancel} onlostpointercapture={cancel}>
  {#each columns as column (column.status)}
    <section aria-label={column.label} data-column={column.status} class:target={target === column.status}>
      <h2>{column.label} <span>{column.total > column.rows.length ? 'Latest 10' : column.rows.length}</span></h2>
      {#each column.rows as task (task.id)}
        <div class:dragging={drag?.id === task.id}>
          {@render card(task, start)}
        </div>
      {:else}
        <p>No tasks</p>
      {/each}
    </section>
  {/each}
  {#if drag}
    <div class="ghost card" aria-hidden="true" style:left={drag.x + 'px'} style:top={drag.y + 'px'}>{drag.title}{#if drag.secondary}<br /><small>{drag.secondary}</small>{/if}</div>
  {/if}
</div>

<style>
  .board { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 10px; }
  section { padding: 6px; display: flex; flex-direction: column; gap: 10px; border: 1px solid transparent; border-radius: var(--radius); min-height: 120px; }
  h2 { font: 600 14px var(--sans); display: flex; justify-content: space-between; align-items: center; margin: 0; padding: 6px 4px; }
  span, p { font: 12px var(--mono); color: var(--text-muted); }
  p { text-align: center; }
  .target { background: var(--accent-900); border-color: var(--accent-400); }
  .dragging { opacity: 0.45; }
  .ghost { position: fixed; z-index: 6; pointer-events: none; transform: translate(-50%, -110%); font-size: 13px; padding: 10px; border-color: var(--accent-400); max-width: 200px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  @media (max-width: 899px) {
    .board { grid-template-columns: minmax(0, 1fr); }
  }
</style>
