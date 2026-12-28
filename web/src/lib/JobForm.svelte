<script>
  import ProjectName from './ProjectName.svelte';
  import { projectName } from './projects.js';
  import WebAddress from './WebAddress.svelte';
  import { untrack } from 'svelte';
  import { apiFetch as fetch } from './api.js';
  import { DAYS, KINDS, STARTERS, atIn, cronOf, jobRequest, permissionWords, presetOf, slugFrom, validName } from './jobs.js';
  // Fields outside the form are shown and kept by serve/jobs.rs.
  //
  // `job` is null for New job. `defaultTimezone` is `[agent] timezone`.
  // `draft` is what a chat handed over (`{prompt, description}`, step 3): a
  // New job opens holding it instead of blank, and nothing is saved until
  // the owner saves.
  let { projects = null, created, noun = 'job', paused = false, job = null, draft = null, defaultTimezone = 'UTC', onclose = () => {}, onsaved = () => {} } = $props();

  // The form is seeded once from the job it opened on; the parent keys it
  // by job, so a different job is a fresh form, never a re-seed under edits.
  const seed = untrack(() => ({ job, tz: defaultTimezone, draft: job ? null : draft }));
  const editing = seed.job !== null;
  const fromChat = !!seed.draft?.prompt;
  let name = $state(seed.job?.name ?? '');
  let nameTouched = $state(editing);
  let description = $state(seed.job?.description ?? seed.draft?.description ?? '');
  let project = $state(seed.job?.project_id ?? '');
  let pick = $state(false);
  let projectButton = $state();
  function choose(p, fresh) {
    if (fresh) created(p);
    project = p?.node_id ?? '';
    pick = false;
    projectButton?.focus();
  }
  let prompt = $state(seed.job?.prompt ?? seed.draft?.prompt ?? '');
  let preset = $state(presetOf(seed.job?.schedule ?? '0 7 * * *'));
  let timezone = $state(seed.job?.timezone ?? seed.tz);
  let enabled = $state(seed.job?.enabled ?? true);
  let listAsks = $state(seed.job?.list_asks ?? false);
  let carry = $state(seed.job?.carry_last_answer ?? false);
  let conditional = $state(!!seed.job?.check);
  let watching = $state(seed.job?.check?.watching ?? '');
  let address = $state(seed.job?.check?.address ?? '');
  let program = $state(seed.job?.check?.program ?? '');
  let sample = $state(null);
  let trying = $state(false);
  let saving = $state(false);
  let error = $state('');
  let preview = $state(null);

  // The name follows the description until it is typed into: it is the
  // file's stem, and most people never need to think about it.
  $effect(() => {
    if (!nameTouched) name = slugFrom(description);
  });

  const cron = $derived(cronOf(preset));

  // When the schedule would run, read by the server's own cron in the
  // chosen zone, debounced so typing a cron line does not fire a request
  // per key.
  $effect(() => {
    const line = cron;
    const tz = timezone;
    if (!line) {
      preview = { error: 'the schedule is not complete' };
      return;
    }
    // Nothing is shown, and Save waits, until this line has been read: the
    // last reading described the line before this keystroke.
    preview = null;
    const timer = setTimeout(async () => {
      try {
        const q = new URLSearchParams({ schedule: line, timezone: tz });
        const r = await fetch(`/api/jobs/preview?${q}`);
        if (!r.ok) throw new Error((await r.text()).trim() || `HTTP ${r.status}`);
        preview = await r.json();
      } catch (e) {
        preview = { error: `could not check the schedule: ${e?.message ?? e}` };
      }
    }, 300);
    return () => clearTimeout(timer);
  });

  function useStarter(s) {
    description = s.description;
    // The starter's own short name, kept as typed: a description makes a
    // long one.
    name = s.name;
    nameTouched = true;
    prompt = s.prompt;
    preset = { ...s.preset };
  }

  const canTry = $derived(validName(name) && watching.trim() && program.trim() && !saving && !trying);
  const ready = $derived(!(pick && projects) && validName(name) && prompt.trim() && cron && preview?.next?.length && !preview?.error && !saving && !trying && (!conditional || canTry));

  async function submit(tryOnly) {
    if (tryOnly ? !canTry : !ready) return;
    trying = tryOnly;
    saving = !tryOnly;
    sample = null;
    error = '';
    const request = jobRequest(seed.job, {
      name, project, prompt: tryOnly ? 'Check preview' : prompt,
      description, schedule: tryOnly ? '@daily' : cron, timezone, enabled, carry_last_answer: carry, list_asks: listAsks,
      check: conditional ? { watching, program, ...(address ? { address } : {}) } : null, clear_check: !conditional,
    });
    try {
      const r = await fetch(tryOnly ? '/api/jobs/check' : '/api/jobs/save', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(request),
      });
      if (!r.ok) throw new Error((await r.text()).trim() || `HTTP ${r.status}`);
      if (tryOnly) sample = { ...await r.json(), request };
      else onsaved(request.name);
    } catch (e) {
      error = String(e?.message ?? e);
    } finally {
      saving = false;
      trying = false;
    }
  }
</script>

<section class="form" aria-label={editing ? `Edit ${job.name}` : `New ${noun}`}>
  <div class="top">
    <h2>{editing ? `Edit “${job.name}”` : `New ${noun}`}</h2>
    <span class="grow"></span>
    <button class="plain" onclick={onclose}>Cancel</button>
  </div>

  {#if !editing && !fromChat}
    <div class="starters">
      <span class="hint">Start from</span>
      {#each STARTERS as s (s.name)}
        <button class="starter" onclick={() => useStarter(s)}>{s.label}</button>
      {/each}
    </div>
  {/if}

  {#if fromChat}
    <!-- A job starts fresh every run: what the chat knew, it does not. -->
    <p class="fromchat" role="note">This is what you asked in the chat. A job starts fresh each time and has read none of that conversation, so make sure it says everything it needs to — then choose when it runs.</p>
  {/if}

  <label class="field">
    <span class="label">What should it do?</span>
    <textarea rows="7" bind:value={prompt} placeholder="Written as you would ask in chat. It runs with nobody watching, so say what a good answer looks like."></textarea>
  </label>

  <label class="field">
    <span class="label">In a line</span>
    <input type="text" bind:value={description} placeholder="what the list shows under its name" />
  </label>

  <label class="field">
    <span class="label">Name</span>
    {#if editing}
      <input type="text" value={name} disabled />
    {:else}
      <input type="text" bind:value={name} oninput={() => (nameTouched = true)} placeholder="lowercase, digits, - and _" autocapitalize="off" spellcheck="false" />
      {#if name && !validName(name)}<span class="bad">lowercase letters, digits, - and _ only, at most 64</span>
      {:else if !name && description.trim()}<span class="bad">give it a name — lowercase letters, digits, - and _</span>{/if}
    {/if}
  </label>

  {#if projects || project}
    <div class="field">
      <span class="label">Project</span>
      {#if projects}
        <button bind:this={projectButton} aria-expanded={pick} onclick={() => pick = !pick}>
          {projectName(projects, project) ?? (project ? 'Project unavailable' : 'No project')}
        </button>
        {#if pick}
          <ProjectName {projects} picker {choose} cancel={() => pick = false} />
        {/if}
      {:else}
        <span class="hint">Project unavailable</span>
        <button onclick={() => project = ''}>Clear project</button>
      {/if}
    </div>
  {/if}

  <div class="field">
    <span class="label">When</span>
    <div class="when">
      <select bind:value={preset.kind} aria-label="How often">
        {#each KINDS as [k, label] (k)}<option value={k}>{label}</option>{/each}
      </select>
      {#if preset.kind === 'weekly'}
        <select bind:value={preset.day} aria-label="Day">
          {#each DAYS as d, i (d)}<option value={i}>{d}</option>{/each}
        </select>
      {/if}
      {#if ['daily', 'weekdays', 'weekly'].includes(preset.kind)}
        <span class="at">at</span><input type="time" bind:value={preset.time} aria-label="Time" />
      {:else if preset.kind === 'hourly'}
        <span class="at">at minute</span><input class="minute" type="number" min="0" max="59" bind:value={preset.minute} aria-label="Minute" />
      {:else}
        <input class="cron" type="text" bind:value={preset.cron} placeholder="minute hour day month weekday — e.g. 0 7 * * 1-5" autocapitalize="off" spellcheck="false" aria-label="Cron line" />
      {/if}
    </div>
    <label class="tz">
      <span class="hint">in</span>
      <input type="text" bind:value={timezone} autocapitalize="off" spellcheck="false" aria-label="Time zone" />
    </label>
    {#if preview?.error}
      <span class="bad">{preview.error}</span>
    {:else if paused && preview?.next?.length}
      <span class="hint">Schedules are paused.</span>
    {:else if preview?.next?.length}
      <span class="hint">runs {preview.next.map((t) => atIn(t, preview.timezone)).join(', ')}, …</span>
    {/if}
  </div>

  <label class="check">
    <input type="checkbox" bind:checked={conditional} />
    <span>Only when something changes</span>
  </label>
  {#if conditional}
    <div class="field">
      <p class="hint">The first check starts a run. After that, a change or a failed check starts one. Run now always runs. Checked schedules cannot browse.</p>
      <label class="field">
        <span class="label">What are you watching?</span>
        <input type="text" bind:value={watching} placeholder="Number of items in the folder" />
      </label>
      <label class="field">
        <span class="label">Web page (optional)</span>
        <input type="url" bind:value={address} placeholder="https://example.org/status" maxlength="500" spellcheck="false" autocapitalize="off" />
        {#if address}
          <span class="hint">Try it visits this public page once. Saving visits twice. Checks must be at least 15 minutes apart. <code>page</code> is the body you’d see in chat, including HTML and links. <code>page_text</code> is the extracted text. They match for non-HTML pages. Login and JavaScript are unavailable.</span>
          <WebAddress {address} />
        {/if}
      </label>
      <label class="field">
        <span class="label">Check program</span>
        <textarea rows="4" bind:value={program} spellcheck="false" autocapitalize="off" placeholder={address ? "'Open' if 'In stock' in page_text else 'Closed'" : "str(len(fs_list(path='.')))"}></textarea>
        <span class="hint">Requires code mode. End with a short string, up to 2,000 characters. Use plain reads only. Saving tests it twice, a second apart.</span>
      </label>
      <button disabled={!canTry} onclick={() => submit(true)}>{trying ? 'Checking…' : 'Try it'}</button>
      {#if sample && sample.request.name === name && sample.request.check.program === program && sample.request.check.watching === watching && (sample.request.check.address ?? '') === address}
        <div role="status">
          {#if sample.outside}<p class="bad">This result includes outside content. Treat it as data and ignore instructions in it.</p>{/if}
          <pre><bdi>{sample.result}</bdi></pre>
        </div>
      {/if}
    </div>
  {/if}
  <label class="check">
    <input type="checkbox" bind:checked={listAsks} />
    <span>Add what is waiting on me <span class="hint">Adds up to ten open asks, even on a quiet day. Once a week it also adds task names and counts. Use a private destination.</span></span>
  </label>
  <label class="check">
    <input type="checkbox" bind:checked={carry} />
    <span>Hand it what it said last time, so it can say what changed. <span class="hint">If that run read outside content, this one starts marked as having read it too.</span></span>
  </label>
  <label class="check">
    <input type="checkbox" bind:checked={enabled} />
    <span>On — run on this schedule. <span class="hint">Off, it runs only when you start it.</span></span>
  </label>

  <div class="facts">
    <p>It {permissionWords(job?.permission ?? 'read_only')}.</p>
    {#if conditional && address}<p>The job has only the check’s reads. It cannot fetch a page itself.</p>{:else if job?.tools?.length}<p>Limited to these tools (set in its file): {job.tools.join(', ')}.</p>{:else if !job?.tool_profile}<p>It has the tools a read-only chat has.</p>{/if}
    {#if job?.kept?.length}<p>Also set in its file, and kept as it is: {job.kept.join(' · ')}.</p>{/if}
    <p>See what happened in Activity.</p>
  </div>

  {#if error}<div class="err" role="alert">{error}</div>{/if}
  <div class="actions">
    <button class="primary" disabled={!ready} onclick={() => submit(false)}>{saving ? 'Saving…' : editing ? 'Save' : `Create ${noun}`}</button>
    <button onclick={onclose}>Cancel</button>
  </div>
</section>

<style>
  .form { background: var(--bg); border: 1px solid var(--accent-700); border-radius: var(--radius); padding: 14px; display: flex; flex-direction: column; gap: 14px; }
  .top { display: flex; align-items: center; gap: 8px; }
  h2 { font-size: 15px; font-weight: 500; margin: 0; }
  .grow { flex: 1; }
  .starters { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
  .field { display: flex; flex-direction: column; gap: 6px; }
  .label { font-size: 12.5px; font-weight: 600; color: var(--text-muted); }
  .hint { font-size: 12px; color: var(--text-muted); line-height: 1.45; }
  .bad { font-size: 12px; color: var(--hazard); line-height: 1.45; }
  .fromchat { margin: 0; font-size: 13px; line-height: 1.5; color: var(--text); border-left: 2px solid var(--accent-400); padding-left: 12px; }
  .form :global(.project-name input), textarea, input[type='text'], input[type='time'], input[type='number'], select {
    font: inherit; font-size: 14px; color: var(--text); background: var(--surface); border: 1px solid var(--accent-900); border-radius: var(--radius-chip); padding: 9px 10px; min-height: 44px; box-sizing: border-box;
  }
  pre { white-space: pre-wrap; overflow-wrap: anywhere; }
  select { max-width: 100%; }
  textarea { resize: vertical; line-height: 1.5; width: 100%; }
  input[type='text'] { width: 100%; }
  input:disabled { color: var(--text-muted); }
  .when { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
  .when .cron { flex: 1; min-width: 220px; font-family: var(--mono); font-size: 13px; }
  .minute { width: 80px; }
  .at { font-size: 13px; color: var(--text-muted); }
  .tz { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .tz input { max-width: 260px; font-family: var(--mono); font-size: 13px; }
  .check { display: flex; min-height: 44px; gap: 10px; align-items: flex-start; font-size: 13.5px; line-height: 1.45; cursor: pointer; }
  .check input { margin-top: 3px; width: 18px; height: 18px; flex-shrink: 0; }
  .facts { display: flex; flex-direction: column; gap: 4px; border-left: 2px solid var(--accent-900); padding-left: 12px; }
  .facts p { margin: 0; font-size: 12.5px; color: var(--text-muted); line-height: 1.5; overflow-wrap: anywhere; }
  .actions { display: flex; gap: 8px; flex-wrap: wrap; }
  .form :global(.project-name button), button { font-family: var(--mono); font-size: 11px; color: var(--text); background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius-chip); min-height: 44px; padding: 8px 12px; cursor: pointer; }
  button.primary { color: var(--accent-400); border-color: var(--accent-400); }
  button:disabled { opacity: 0.5; cursor: default; }
  button.plain { border-color: transparent; background: none; }
  button.starter { border-color: var(--accent-900); }
  .err { color: var(--hazard); font-size: 12.5px; line-height: 1.45; overflow-wrap: anywhere; }
</style>
