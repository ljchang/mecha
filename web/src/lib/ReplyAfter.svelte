<script>
  import { apiFetch } from './api.js';
  import { replyLabel } from './mail-desk.js';
  import { openTaskCard } from './question-resume.js';

  let { row, reload, desk = false } = $props();
  function focusField(node) { node.focus(); }
  const reply = $derived(row.reply_owed);
  let editing = $state(false);
  let line = $state('');
  let who = $state('me');
  let due = $state('');
  let busy = $state(false);
  let error = $state('');

  export function open() {
    if (editing || busy || reply) return;
    line = row.reply_line;
    editing = true;
  }

  async function act(verb) {
    if (busy) return;
    busy = true;
    error = '';
    try {
      const fields = reply ? { task: reply.task } : { text: line.trim(), who, due: due || null };
      const res = await apiFetch('/api/mail/act', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ verb, account: row.account, thread: row.thread_id, ...fields }),
      });
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      editing = false;
      await reload();
    } catch (e) {
      error = e.message;
    } finally {
      busy = false;
    }
  }
</script>

{#if !desk || reply || editing}
<div class="after" data-own-keys>
  {#if reply}
    <div><strong>{replyLabel(reply)}</strong>{#if reply.due} · due {reply.due}{/if}</div>
    {#if reply.unreadable || reply.closing === 'unknown'}
      <button disabled={busy} onclick={() => act('drop-reply')}>Drop reply</button>
    {:else if reply.task && reply.linked}
      <button onclick={() => openTaskCard(reply.task)}>Open task</button>
      {#if !reply.ready && (!reply.returned || reply.returned === 'late')}
        <button disabled={busy} onclick={() => act('work-done')}>Work done</button>
      {/if}
      <button disabled={busy} onclick={() => act('replied-elsewhere')}>I replied elsewhere</button>
      <button disabled={busy} onclick={() => act('drop-reply')}>Drop task</button>
    {:else}
      <span>Task link incomplete. Refresh to retry.</span>
    {/if}
  {:else if editing}
    <form onsubmit={(e) => { e.preventDefault(); act('reply-after'); }}>
      <label class="line">What needs to happen first?
        <input use:focusField bind:value={line} maxlength="240" required />
      </label>
      <label>Who
        <select bind:value={who}>
          <option value="me">Me</option>
          <option value="mecha">mecha</option>
          <option value="both">Both</option>
        </select>
      </label>
      <label>Due (optional)<input type="date" bind:value={due} /></label>
      <button type="submit" disabled={busy || !line.trim()}>Save</button>
      <button type="button" disabled={busy} onclick={() => { editing = false; error = ''; }}>Cancel</button>
    </form>
  {:else if !desk}
    <button onclick={open}>Reply after…</button>
  {/if}
  {#if error}<div role="alert">{error}</div>{/if}
</div>
{/if}

<style>
  .after { margin-block: 10px; overflow-wrap: anywhere; }
  form { display: flex; align-items: end; flex-wrap: wrap; gap: 8px; }
  label { display: grid; gap: 4px; max-width: 100%; font-size: 14px; }
  .line { flex-basis: 100%; }
  input, select, button { font: inherit; min-width: 0; padding: 6px 10px; min-height: 42px; border: 1px solid var(--accent-700); background: var(--bg); color: var(--text); border-radius: 8px; }
  input, select { font-size: 16px; }
  button { cursor: pointer; margin: 3px 0; }
  button:hover, button[type=submit] { background: var(--accent-900); }
  [role=alert] { color: var(--hazard); }
</style>
