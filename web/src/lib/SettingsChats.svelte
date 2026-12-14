<script>
  import { apiFetch as fetch } from './api.js';
  import { START_MODES, startModeLine } from './start-mode.js';

  // The setting a chat you start is given (`serve/chat.rs` `start_mode`).
  // It is kept on the server, so it holds on every device, and this page is
  // its only writer: nothing a model or a message says reaches it. A chat
  // that already exists keeps its own setting.
  let chats = $state(undefined);
  let error = $state(null);
  let saving = $state(false);
  let saved = $state(false);

  async function load() {
    try {
      const res = await fetch('/api/settings/chats');
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      chats = await res.json();
      error = null;
    } catch (e) {
      error = String(e?.message ?? e);
    }
  }
  load();

  async function save(mode) {
    saving = true;
    saved = false;
    try {
      const res = await fetch('/api/settings/chats', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ mode }),
      });
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      await load();
      saved = true;
    } catch (e) {
      error = String(e?.message ?? e);
    } finally {
      saving = false;
    }
  }
</script>

<p class="hint">
  What a chat may do without asking is set per chat, by the chip in its header. This is where a chat you start begins.
  A chat you already have keeps its own setting.
</p>

{#if error}
  <div class="card notice">{error}</div>
{/if}

{#if chats === undefined && !error}
  <p class="hint">reading…</p>
{:else if chats}
  {#if chats.error}
    <!-- Unreadable: a new chat starts read-only until it is set again. -->
    <div class="card notice">
      This setting could not be read, so a new chat starts read-only until you choose again: {chats.error}
    </div>
  {/if}
  <div class="card choices" role="radiogroup" aria-label="a new chat starts in">
    {#each START_MODES as m}
      <label class="choice" class:on={chats.new_chat_mode === m.mode}>
        <input
          type="radio"
          name="new-chat-mode"
          value={m.mode}
          checked={chats.new_chat_mode === m.mode}
          disabled={saving}
          onchange={() => save(m.mode)}
        />
        <span class="words">
          <span class="cname">{m.name}{m.mode === chats.default ? ' (default)' : ''}</span>
          <span class="sub">{m.what}</span>
        </span>
      </label>
    {/each}
  </div>
  <p class="hint after">
    {#if saved}Saved: {startModeLine(chats)}. Applies to the next chat you start.{:else}Applies to the next chat you start.{/if}
    A task's conversation and a chat that wakes with nobody there are not changed by this.
  </p>
{/if}

<style>
  .hint {
    margin: 0 0 14px;
    color: var(--text-muted);
    font-size: 12.5px;
    line-height: 1.45;
  }
  .hint.after {
    margin-top: 12px;
  }
  .notice {
    padding: 10px 12px;
    margin-bottom: 12px;
    font-size: 12.5px;
    line-height: 1.45;
    border-left: 2px solid var(--hazard);
  }
  .choices {
    display: flex;
    flex-direction: column;
    padding: 4px 0;
  }
  .choice {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 10px 12px;
    min-height: 44px;
    cursor: pointer;
  }
  .choice + .choice {
    border-top: 1px solid var(--accent-900);
  }
  .choice input {
    margin-top: 3px;
    accent-color: var(--accent-400);
  }
  .words {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .cname {
    font-size: 13.5px;
  }
  .choice.on .cname {
    color: var(--accent-400);
  }
  .sub {
    color: var(--text-muted);
    font-size: 12px;
    line-height: 1.4;
  }
</style>
