<script>
  import { apiFetch as fetch } from './api.js';
  import {
    EFFECT_NOTE,
    carriedLine,
    needsLines,
    sizeLine,
    fileNote,
    installBlocked,
    dirty,
    nameProblem,
    starterSkill,
  } from './skills.js';

  // The skill store and the drafts beside it (`serve/skills.rs`). Every
  // write here is your own request: no model can create, install, edit or
  // discard a skill, and nothing loads from the drafts folder. A draft
  // becomes a skill when you install it, and at no other time.
  let skills = $state(undefined);
  let error = $state(null);
  // What the last act did, and when it takes effect.
  let done = $state(null);

  // The editor, on one of three things: an installed skill's SKILL.md
  // (`skill`), a skill being made (`new`), or an opened draft's SKILL.md
  // (`draft`). `raw` is what was read and `draft` is the text being typed.
  let editor = $state(null); // { kind, name, raw, draft, digest, problem }
  let draft = $state(null); // the opened draft's view, as the server read it
  // The name being typed for a new skill, before its editor opens.
  let naming = $state(null);
  let opening = $state(null);
  let busy = $state(false);
  let actError = $state(null);
  // Two taps for the acts that change what runs load, or delete.
  let confirming = $state(null); // 'save' | 'install' | 'discard'

  async function load() {
    try {
      const res = await fetch('/api/settings/skills');
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      skills = await res.json();
      error = null;
    } catch (e) {
      error = String(e?.message ?? e);
    }
  }
  load();

  function close() {
    editor = null;
    draft = null;
    naming = null;
    actError = null;
    confirming = null;
  }

  // Leaving the editor. A draft's editor closes back to the draft.
  function closeEditor() {
    if (editor?.kind !== 'draft') return close();
    editor = null;
    actError = null;
    confirming = null;
  }

  const editing = (kind, name) => editor?.kind === kind && editor.name === name;

  async function openSkill(name) {
    close();
    opening = name;
    done = null;
    try {
      const res = await fetch(`/api/settings/skills/show?name=${encodeURIComponent(name)}`);
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      const body = await res.json();
      editor = { kind: 'skill', name, raw: body.raw, draft: body.raw, digest: body.digest, problem: body.problem };
    } catch (e) {
      actError = `${name}: ${String(e?.message ?? e)}`;
    } finally {
      opening = null;
    }
  }

  async function openDraft(name) {
    close();
    opening = name;
    done = null;
    try {
      const res = await fetch(`/api/settings/skills/drafts/show?name=${encodeURIComponent(name)}`);
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      draft = await res.json();
    } catch (e) {
      actError = `${name}: ${String(e?.message ?? e)}`;
    } finally {
      opening = null;
    }
  }

  function startNaming() {
    close();
    done = null;
    naming = '';
  }

  const namingProblem = $derived(naming === null ? null : nameProblem(naming, skills));

  // The name is settled: open the editor on the starter. `raw` is empty, so
  // the starter itself counts as unsaved text.
  function startNew() {
    if (namingProblem) return;
    const name = naming.trim();
    naming = null;
    editor = {
      kind: 'new',
      name,
      raw: '',
      draft: starterSkill(name, skills.placeholder_description),
      digest: null,
      problem: null,
    };
  }

  function editDraft() {
    actError = null;
    confirming = null;
    editor = { kind: 'draft', name: draft.name, raw: draft.raw, draft: draft.raw, digest: draft.digest, problem: null };
  }

  // The first tap arms, the second sends. Returns whether to go on.
  function armed(what) {
    if (confirming !== what) {
      confirming = what;
      return false;
    }
    confirming = null;
    return true;
  }

  async function post(path, body) {
    busy = true;
    actError = null;
    try {
      const res = await fetch(path, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      });
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      const out = await res.json();
      if (out.state) skills = out.state;
      return out;
    } catch (e) {
      actError = String(e?.message ?? e);
      return null;
    } finally {
      busy = false;
    }
  }

  async function save() {
    if (!armed('save')) return;
    const { kind, name, draft: text, digest } = editor;
    if (kind === 'new') {
      const out = await post('/api/settings/skills/create', { name, text });
      if (!out) return;
      close();
      done = `Created ${name}. ${EFFECT_NOTE}`;
    } else if (kind === 'draft') {
      const out = await post('/api/settings/skills/drafts/save', { name, text, base: digest });
      if (!out) return;
      // Read the draft again: an install carries the digest of what is
      // there now, and what is shown is what was written.
      await openDraft(name);
      done = `Saved the draft ${name}. Nothing is installed until you install it.`;
    } else {
      const out = await post('/api/settings/skills/save', { name, raw: text, base: digest });
      if (!out) return;
      close();
      done = `Saved ${name}. ${EFFECT_NOTE}`;
    }
  }

  async function install() {
    if (!armed('install')) return;
    const name = draft.name;
    const out = await post('/api/settings/skills/drafts/install', { name, base: draft.digest });
    if (!out) return;
    close();
    done = `Installed ${name}. ${EFFECT_NOTE}${out.draft_left ? ` The skill is installed, but ${out.draft_left}` : ''}`;
  }

  async function discard(name) {
    if (!armed('discard')) return;
    const out = await post('/api/settings/skills/drafts/discard', { name });
    if (!out) return;
    close();
    done = `Discarded the draft ${name}. Nothing was installed.`;
  }

  const blocked = $derived(draft ? installBlocked(draft) : null);
  // An unsaved edit is not thrown away by opening something else.
  const locked = $derived(busy || dirty(editor));
</script>

<p class="hint">
  A skill is a procedure you wrote, kept in a folder with a <code>SKILL.md</code>. A run sees each skill's name and
  description, and loads the rest when it decides one fits. Only you can change what is here: you write a skill, you
  edit one, and a draft is installed by your tap and by nothing else.
</p>

{#if error}
  <div class="card notice">{error}</div>
{/if}
{#if done}
  <div class="card ok-note">{done}</div>
{/if}
{#if actError && !editor && !draft}
  <div class="card notice">{actError}</div>
{/if}

{#if skills === undefined && !error}
  <p class="hint">reading…</p>
{:else if skills}
  <h3>Installed</h3>
  <p class="hint">In <code>{skills.dir}</code>.</p>
  {#if skills.dir_error}
    <div class="card notice">
      The skill store could not be read, so what is installed is unknown: {skills.dir_error}
    </div>
  {:else if editor?.kind === 'new'}
    <div class="card item open">
      <div class="top">
        <span class="iname">{editor.name}</span>
        <span class="meta">new, not saved yet</span>
      </div>
      <div class="sub">
        Replace the description with what the skill does and when to use it. The name and the description are all a run
        sees before it loads the skill.
      </div>
      {@render edit()}
    </div>
  {:else if naming !== null}
    <form
      class="card item open"
      onsubmit={(e) => {
        e.preventDefault();
        startNew();
      }}
    >
      <label class="label" for="new-skill-name">Name of the new skill</label>
      <input
        id="new-skill-name"
        class="namefield"
        bind:value={naming}
        placeholder="weekly-notes"
        autocapitalize="none"
        autocomplete="off"
        autocorrect="off"
        spellcheck="false"
      />
      <div class="sub" class:bad={naming && namingProblem}>
        {naming && namingProblem ? namingProblem : 'Lowercase letters, digits and hyphens. It is also the folder name.'}
      </div>
      <div class="row-actions">
        <button class="btn primary" type="submit" disabled={!!namingProblem}>Write it</button>
        <button class="btn ghost" type="button" onclick={close}>Cancel</button>
      </div>
    </form>
  {:else}
    <div class="row-actions">
      <button class="btn" disabled={locked} onclick={startNaming}>New skill</button>
    </div>
  {/if}
  {#if !skills.dir_error && !skills.skills.length && !skills.errors.length}
    <div class="card"><div class="sub">No skills are installed.</div></div>
  {/if}
  {#each skills.skills as s (s.name)}
    <div class="card item" class:open={editing('skill', s.name)}>
      <div class="top">
        <span class="iname">{s.name}</span>
        <span class="meta" class:bad={!s.carried}>{carriedLine(s)}</span>
      </div>
      <div class="sub">{s.description}</div>
      {#if s.triggers.length}<div class="sub">Keywords: {s.triggers.join(', ')}</div>{/if}
      {#if s.tools}<div class="sub">While loaded, narrows the tools to: {s.tools.join(', ')}</div>{/if}
      {#each needsLines(s.needs) as line}
        <div class="sub">{line}</div>
      {/each}
      {#if s.files.length || s.files_more}
        <div class="sub">
          Files beside it: {s.files.map((f) => f.path).join(', ')}{s.files_more
            ? `${s.files.length ? ', and ' : ''}more that are not listed`
            : ''}
        </div>
      {/if}
      {#if s.linked}
        <div class="sub">This skill is a link to a folder outside the store. Read and edit it where it lives.</div>
      {:else if editing('skill', s.name)}
        {@render edit()}
      {:else}
        <div class="row-actions">
          <button class="btn small" disabled={locked || opening === s.name} onclick={() => openSkill(s.name)}>
            {opening === s.name ? 'reading…' : 'Read or edit'}
          </button>
        </div>
      {/if}
    </div>
  {/each}

  {#if skills.errors.length}
    <h3>Did not load</h3>
    <p class="hint">No run carries these until they are fixed.</p>
    {#each skills.errors as e}
      <div class="card item" class:open={editing('skill', e.name)}>
        <div class="top"><span class="iname">{e.name ?? '?'}</span></div>
        <div class="sub bad">{e.error}</div>
        {#if e.linked}
          <div class="sub">This skill is a link to a folder outside the store. Fix it where it lives.</div>
        {:else if !e.openable}
          <div class="sub">Its folder name is not a skill name, so it is not opened here. Rename or fix it at a terminal.</div>
        {:else if editing('skill', e.name)}
          {@render edit()}
        {:else}
          <div class="row-actions">
            <button class="btn small" disabled={locked || opening === e.name} onclick={() => openSkill(e.name)}>
              {opening === e.name ? 'reading…' : 'Read or edit'}
            </button>
          </div>
        {/if}
      </div>
    {/each}
  {/if}

  {#if skills.drafts_error}
    <div class="card notice">The drafts folder could not be read, so drafts are unknown: {skills.drafts_error}</div>
  {/if}

  {#if skills.drafts.length}
    <h3>Drafts waiting</h3>
    <p class="hint">
      Text in <code>{skills.drafts_dir}</code>. Nothing loads from there. Read a draft before you install it: once
      installed, runs treat it as your own words.
    </p>
    {#each skills.drafts as d (d.name)}
      <div class="card item" class:open={draft?.name === d.name}>
        <div class="top">
          <span class="iname">{d.name}</span>
          <span class="meta">{d.files} file{d.files === 1 ? '' : 's'} · {sizeLine(d.bytes)}</span>
        </div>
        {#if d.description}<div class="sub">{d.description}</div>{/if}
        {#if d.problem}<div class="sub bad">Cannot be installed as it stands: {d.problem}</div>{/if}

        {#if draft?.name === d.name}
          {#if editing('draft', d.name)}
            <div class="label">SKILL.md</div>
            {@render edit()}
          {:else if draft.raw !== null}
            <div class="label">SKILL.md</div>
            <pre class="text">{draft.raw}</pre>
          {/if}
          {#if draft.skill}
            {#if draft.skill.tools}
              <div class="sub">While loaded, narrows the tools to: {draft.skill.tools.join(', ')}</div>
            {/if}
            {#each needsLines(draft.skill.needs) as line}
              <div class="sub">{line}</div>
            {/each}
          {/if}
          {#each draft.files as f (f.path)}
            <details class="file">
              <summary><span class="fname">{f.path}</span> <span class="meta">{sizeLine(f.size)}</span></summary>
              {#if f.text !== null}<pre class="text">{f.text}</pre>{/if}
              {#if fileNote(f)}<div class="sub bad">{fileNote(f)}</div>{/if}
            </details>
          {/each}
          {#if !editing('draft', d.name)}
            {#if blocked}
              <div class="sub bad">Cannot be installed as it stands: {blocked}</div>
            {/if}
            {#if actError}<div class="card notice">not done: {actError}</div>{/if}
            <div class="row-actions">
              <button
                class="btn primary"
                class:confirm={confirming === 'install'}
                disabled={busy || !!blocked}
                onclick={install}
              >
                {confirming === 'install' ? 'Runs will treat this as your own words. Confirm install' : 'Install'}
              </button>
              <!-- Only its SKILL.md, and only when the draft was read whole:
                   the save carries the digest of what was read. -->
              {#if draft.raw !== null && draft.digest}
                <button class="btn" disabled={busy} onclick={editDraft}>Edit</button>
              {/if}
              <button class="btn danger" disabled={busy} onclick={() => discard(d.name)}>
                {confirming === 'discard' ? 'This deletes the draft. Confirm discard' : 'Discard'}
              </button>
              <button class="btn ghost" disabled={busy} onclick={close}>Close</button>
            </div>
          {/if}
        {:else if d.openable}
          <div class="row-actions">
            <button class="btn small" disabled={locked || opening === d.name} onclick={() => openDraft(d.name)}>
              {opening === d.name ? 'reading…' : 'Read'}
            </button>
          </div>
        {/if}
      </div>
    {/each}
    {#if skills.drafts_more}
      <p class="hint">More drafts are waiting than are listed here.</p>
    {/if}
  {/if}
{/if}

{#snippet edit()}
  {#if editor.problem}
    <div class="sub bad">As it stands it does not load: {editor.problem}</div>
  {/if}
  <textarea
    class="editor"
    bind:value={editor.draft}
    spellcheck="false"
    rows="16"
    aria-label={`SKILL.md of ${editor.name}`}
    oninput={() => (confirming = null)}
  ></textarea>
  {#if actError}<div class="card notice">not saved: {actError}</div>{/if}
  <div class="row-actions">
    <button class="btn primary" class:confirm={confirming === 'save'} disabled={busy || !dirty(editor)} onclick={save}>
      {#if confirming === 'save'}
        {editor.kind === 'draft' ? 'This changes the draft, not a skill. Confirm save' : 'Runs load this as your own words. Confirm save'}
      {:else}
        {editor.kind === 'new' ? 'Create' : 'Save'}
      {/if}
    </button>
    <button class="btn" disabled={busy} onclick={closeEditor}>{dirty(editor) ? 'Discard changes' : 'Close'}</button>
  </div>
  <div class="sub">
    {editor.kind === 'draft'
      ? 'A save is checked first, as an install would be. Only SKILL.md is edited here; the other files are not.'
      : 'A save is checked first. One that would not load is refused and nothing is written.'}
  </div>
{/snippet}

<style>
  .hint {
    margin: 0;
    color: var(--text-muted);
    font-size: 12.5px;
    line-height: 1.45;
  }
  .hint code {
    font-family: var(--mono);
    font-size: 11.5px;
    overflow-wrap: anywhere;
  }
  h3 {
    margin: 8px 0 0;
    font-size: 13px;
    font-weight: 500;
    color: var(--text);
  }
  .card {
    padding: 10px 12px;
  }
  .notice {
    color: var(--hazard);
    font-size: 12.5px;
    white-space: pre-wrap;
  }
  .ok-note {
    color: var(--accent-300);
    font-size: 12.5px;
    line-height: 1.45;
  }
  .item {
    display: flex;
    flex-direction: column;
    gap: 6px;
    border: 1px solid transparent;
  }
  .item.open {
    border-color: var(--accent-700);
  }
  .top {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }
  .iname,
  .fname {
    font-family: var(--mono);
    font-size: 12.5px;
    color: var(--accent-400);
    overflow-wrap: anywhere;
  }
  .meta {
    font-size: 11.5px;
    color: var(--text-muted);
  }
  .sub {
    color: var(--text-muted);
    font-size: 12px;
    line-height: 1.4;
    overflow-wrap: anywhere;
  }
  .bad {
    color: var(--hazard);
  }
  .label {
    font-family: var(--mono);
    font-size: 11px;
    color: var(--text-muted);
  }
  .text {
    margin: 0;
    max-height: 50vh;
    overflow: auto;
    background: var(--bg);
    border: 1px solid var(--accent-900);
    border-radius: var(--radius-chip);
    padding: 8px 10px;
    font-family: var(--mono);
    font-size: 12px;
    line-height: 1.5;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .file summary {
    cursor: pointer;
    min-height: 32px;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .file[open] summary {
    margin-bottom: 4px;
  }
  .namefield {
    width: 100%;
    min-height: 40px;
    background: var(--bg);
    color: var(--text);
    border: 1px solid var(--accent-900);
    border-radius: var(--radius-chip);
    font-family: var(--mono);
    font-size: 13px;
    padding: 6px 8px;
  }
  .editor {
    width: 100%;
    background: var(--bg);
    color: var(--text);
    border: 1px solid var(--accent-900);
    border-radius: var(--radius);
    font-family: var(--mono);
    font-size: 12px;
    line-height: 1.5;
    padding: 10px;
    resize: vertical;
  }
  .row-actions {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
  }
  .btn {
    background: var(--surface);
    color: var(--text);
    border: 1px solid var(--accent-700);
    border-radius: var(--radius-chip);
    padding: 7px 14px;
    font: inherit;
    font-size: 13px;
    min-height: 40px;
    cursor: pointer;
  }
  .btn:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .btn.small {
    min-height: 32px;
    padding: 4px 10px;
    font-size: 12px;
  }
  .btn.primary {
    border-color: var(--accent-400);
    color: var(--accent-300);
  }
  .btn.primary.confirm {
    background: var(--accent-900);
  }
  .btn.danger {
    border-color: var(--hazard);
    color: var(--hazard);
  }
  .btn.ghost {
    border-color: transparent;
    background: none;
    color: var(--text-muted);
    padding: 7px 4px;
    min-height: 32px;
  }
</style>
