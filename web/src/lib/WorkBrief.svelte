<script>
  import { untrack } from 'svelte';
  import { changeKind, fill, kinds, parts, removePerson, sourceOf } from './work-brief.js';
  let { brief, thread, editing, approved, save, busy, revealed = $bindable(false), filling = $bindable(null) } = $props();
  let draft = $state(untrack(() => $state.snapshot(brief)));
  let value = $state('');
  function focus(node) { node.focus(); }
  function applyBlank() {
    const next = $state.snapshot(draft);
    fill(next, filling, value);
    save(next);
  }
  function source(blank, kind) {
    blank.source = kind === 'outreach' ? { kind, request_id: draft.people_to_ask[0]?.id ?? '' }
      : kind === 'read' ? { kind, tool: 'mail_search' } : { kind };
  }
</script>

{#snippet address(to)}
  <div class="address">
    <span class="warn">Check address · outside content</span>
    <bdi dir="ltr">{to.address}</bdi>
    {#if editing}
      <label>Address<input bind:value={to.address} autocapitalize="off" spellcheck="false" /></label>
      <label>Name (optional)<input value={to.display_name ?? ''} oninput={e => to.display_name = e.currentTarget.value || null} /></label>
    {:else if to.display_name}<bdi>{to.display_name}</bdi>{/if}
  </div>
{/snippet}

{#snippet mail(text)}
  <div class="prose">{#each parts(text, draft.preview.blanks) as part}{#if typeof part === 'string'}{part}{:else if part.source.kind === 'owner' && !approved}<button class="blank mine" disabled={busy || !!filling} onclick={() => { filling = part; value = ''; }}>{part.name.replaceAll('_',' ')} · you</button>{:else}<span class="blank">{part.name.replaceAll('_',' ')} · <bdi>{sourceOf(part, draft.people_to_ask)}</bdi></span>{/if}{/each}</div>
{/snippet}

<fieldset disabled={busy}>
  {#if editing}
    <label>Deliverable<select use:focus value={draft.deliverable} onchange={e => changeKind(draft, e.currentTarget.value, thread)}>
      {#each Object.entries(kinds) as [kind, names]}<option value={kind}>{names[0]}</option>{/each}
    </select></label>
  {:else}<strong>{kinds[draft.deliverable][0]}</strong>{/if}
  {#if !revealed}
    <div class="warn">This conversation read outside content. A sender could have suggested instructions or recipients. Check each address and message.</div>
    <button onclick={() => revealed = true}>Show preview and addresses</button>
  {:else}
    {#if draft.goes_to}
      <div class="to">Goes to</div>
      {#each draft.goes_to.addresses as to, i}
        {@render address(to)}
        {#if editing}<button onclick={() => draft.goes_to.addresses.splice(i, 1)}>Remove address</button>{/if}
      {/each}
      {#if editing}<button onclick={() => draft.goes_to.addresses.push({address:''})}>Add address</button>{/if}
    {/if}
    <div class="warn">Check preview · The sender may have influenced these words.</div>
    {#if editing}
      {#if draft.goes_to?.subject != null}<label>Subject<input bind:value={draft.goes_to.subject} /></label>{/if}
      <label>Preview<textarea rows="6" bind:value={draft.preview.text}></textarea></label>
      {#each draft.preview.blanks as blank, i}
        <div class="line">
          <label>Blank name<input bind:value={blank.name} /></label>
          <label>Filled by<select value={blank.source.kind} onchange={e => source(blank, e.currentTarget.value)}>
            <option value="owner">you</option><option value="read">mecha will look</option>
            <option value="outreach">Someone’s answer</option>
            {#if blank.source.kind === 'tool'}<option value="tool">Recorded result</option>{/if}
          </select></label>
          {#if blank.source.kind === 'read'}<label>Tool<input bind:value={blank.source.tool} /></label>
          {:else if blank.source.kind === 'outreach'}
            <label>Request<select bind:value={blank.source.request_id}>{#each draft.people_to_ask as p}<option value={p.id}>{p.to.address}</option>{/each}</select></label>
          {/if}
          <button onclick={() => draft.preview.blanks.splice(i,1)}>Remove blank</button>
        </div>
      {/each}
      <small>Use {'{{name}}'} in the preview or subject for each blank.</small>
      <button onclick={() => draft.preview.blanks.push({name:'', source:{kind:'owner'}})}>Add blank</button>
    {:else}
      {#if draft.goes_to?.subject}<strong>Subject</strong>{@render mail(draft.goes_to.subject)}{/if}
      {@render mail(draft.preview.text)}
      {#if filling}
        <form class="line" onsubmit={e => { e.preventDefault(); applyBlank(); }}>
          <label>{filling.name.replaceAll('_',' ')}<input use:focus bind:value /></label>
          <button disabled={!value.trim()}>Fill blank</button>
          <button type="button" onclick={() => filling = null}>Cancel</button>
        </form>
      {/if}
    {/if}
    {#if draft.people_to_ask.length || editing}
      <strong>People to ask</strong>
      {#each draft.people_to_ask as person, i}
        <section>
          {@render address(person.to)}
          <div class="warn">Check message · outside content</div>
          {#if editing}
            <label>Request ID<input bind:value={person.id} /></label>
            <label>Subject<input bind:value={person.subject} /></label>
            <label>Message<textarea rows="4" bind:value={person.body}></textarea></label>
          {:else}
            <strong><bdi>{person.subject}</bdi></strong>
            <div class="prose">{person.body}</div>
          {/if}
          {#each person.attachments as file, j}
            {#each ['path','name','mime_type','size','sha256'] as key}
              <label>{key === 'size' ? 'Bytes' : key.replaceAll('_',' ')}
                {#if editing}
                  {#if key === 'size'}<input type="number" bind:value={file.size} />
                  {:else}<input bind:value={file[key]} />{/if}
                {:else}<bdi>{file[key]}</bdi>{/if}
              </label>
            {/each}
            {#if editing}<button onclick={() => person.attachments.splice(j,1)}>Remove file</button>{/if}
          {/each}
          {#if editing}
            <button onclick={() => person.attachments.push({path:'',name:'',size:0,mime_type:'',sha256:''})}>Add file details</button>
            <button onclick={() => removePerson(draft,i)}>Remove person</button>
          {/if}
        </section>
      {/each}
      {#if editing}<button onclick={() => draft.people_to_ask.push({id:'',to:{address:''},subject:'',body:'',attachments:[]})}>Add person</button>{/if}
    {/if}
  {/if}
  <details open={editing}>
    <summary>Steps ({draft.steps.length}) <small>· mecha from mail</small></summary>
    {#each draft.steps as step, i}
      {#if editing}
        <div class="line">
          <label>Who<select bind:value={step.by}><option value="mecha">mecha</option><option value="owner">you</option><option value="wait">wait</option></select></label>
          <label>Step {i+1}<textarea rows="2" bind:value={step.text}></textarea></label>
          <button onclick={() => draft.steps.splice(i,1)}>Remove step</button>
        </div>
      {:else}
        <p>{i+1}. <strong>{step.by === 'owner' ? 'you' : step.by}</strong> · <bdi>{step.text}</bdi></p>
      {/if}
    {/each}
    {#if editing}<button onclick={() => draft.steps.push({by:'mecha', text:''})}>Add step</button>{/if}
  </details>
  <div>Done when <small>· mecha from mail</small></div>
  <div>{draft.done_when.kind.replaceAll('_',' ')} · <bdi>{draft.done_when.id}</bdi></div>
  {#if editing}
    <label>Completion ID<input bind:value={draft.done_when.id} /></label>
    <button class="save" onclick={() => save($state.snapshot(draft))}>Save changes</button>
  {/if}
</fieldset>

<style>
  fieldset, section, .address, label { display: grid; gap: 6px; min-width: 0; grid-template-columns: minmax(0,1fr); }
  fieldset { margin: 0; border: 0; padding: 0; gap: 10px; }
  section { border-left: 2px solid var(--accent-700); padding-left: 12px; }
  .to, label, small { font-size: 13px; color: var(--text-muted); }
  .warn { color: var(--hazard); font-size: 13px; }
  .prose { white-space: pre-wrap; unicode-bidi: isolate; line-height: 1.85; }
  bdi[dir=ltr] { font: 14px var(--mono); color: var(--text); overflow-wrap: anywhere; }
  .line { display:flex; align-items:end; flex-wrap:wrap; gap:8px; margin-block:8px; }
  label { flex:1 1 115px; }
  summary, button { cursor: pointer; }
  details { border-block: 1px solid var(--accent-700); padding-block: 10px; }
  button, input, textarea, select, .blank { min-width:0; font:inherit; color:var(--text); background:var(--bg); border:1px solid var(--accent-700); border-radius:7px; padding:7px 10px; }
  button { justify-self:start; }
  input, textarea, select { font-size:16px; }
  .blank { display:inline; padding:3px 6px; background:var(--accent-900); color:var(--accent-300); font-size:14px; }
  .mine, .save { color:var(--bg); background:var(--accent-400); font-weight:600; }
  @media(max-width:1199px) { button { min-height:42px; } .mine { display:inline-block; } }
</style>
