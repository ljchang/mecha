<script>
  import RunQuestion from './RunQuestion.svelte';
  import Proposals from './Proposals.svelte';
  import { proposalGate } from './task-view.js';
  import { when } from './background.js';
  import { chatHref } from './question-resume.js';

  let { ask, actions, refresh, now = Date.now(), more = 0, onTask = false } = $props();
  const stores = { job: 'proposedjobs', browse: 'browses', 'follow-up': 'followups' };
  const names = { job: 'schedule', browse: 'browse', 'follow-up': 'follow-up', draft: 'draft' };
  const q = $derived(ask.question);
  const plan = $derived(q?.kind === 'plan' && q.plan?.steps?.length ? q.plan : null);
  let revealed = $state(null);
  const gate = $derived(plan && proposalGate(q, revealed));
  const replies = $derived(actions.state);
  let reading = $state(false);
</script>

<div class="ask">
  <div class="line">
    <strong>{ask.kind}</strong>
    {#if names[ask.source]}<span>{names[ask.source]}</span>{/if}
    {#if ask.schedule || ask.handle}<bdi class="name">{ask.schedule || ask.handle}</bdi>{/if}
    {#if ask.blocks === 'overdue'}<span class="warn">Overdue</span>
    {:else if ask.due_at}<span>Due {ask.due_at}</span>
    {:else if ask.blocks === 'stopped'}<span>Run stopped</span>{/if}
    {#if ask.since}<span>{when(ask.since, now)}</span>{/if}
  </div>
  {#if q}
    {#if plan}
      <strong>What mecha wrote</strong>
      <span>Plan to approve</span>
      {#if gate.warning}<div class="warn">{gate.warning}</div>{/if}
      {#if gate.show}
        <ol>
          {#each plan.steps as step}
            <li><strong>{step.by === 'owner' ? 'you' : step.by === 'mecha' ? 'mecha' : 'unassigned'}</strong> · <bdi>{step.text}</bdi></li>
          {/each}
        </ol>
        {#if plan.questions?.length}
          <div>mecha could not answer:</div>
          <ul>{#each plan.questions as text}<li><bdi>{text}</bdi></li>{/each}</ul>
        {/if}
      {:else}
        <button onclick={() => revealed = { id: q.id, badge: gate.badge }}>Show plan</button>
      {/if}
      <button disabled={!gate.show || replies.sending[q.id] || q.id in replies.resuming || q.id in replies.dismissing}
        onclick={() => actions.answer(q, 'Approve')}>Approve plan</button>
      <span>Change the plan or answer its questions</span>
    {/if}
    <RunQuestion {q} {actions} {more} onCard planShown={gate?.show === true} onRun={onTask} />
  {:else}
    {#if ask.tainted !== false}<div class="warn">This may contain instructions from outside the conversation.</div>{/if}
    <div class="line">
      {#if ask.source === 'draft'}
        <a class="open" href={'#drafts/' + encodeURIComponent(ask.id)}>Open draft</a>
      {:else if stores[ask.source]}
        <button class="open" aria-expanded={reading} onclick={() => reading = !reading}>{reading ? 'Close' : 'Review proposal'}</button>
      {/if}
      {#if ask.session && !onTask}<a href={chatHref(ask.session)}>Open chat</a>{/if}
    </div>
    {#if reading}
      <Proposals store={stores[ask.source]} single={ask.id} onclose={() => reading = false}
        ondecide={() => { reading = false; refresh(); }} />
    {/if}
  {/if}
</div>

<style>
  .ask { display: flex; flex-direction: column; gap: 9px; min-width: 0; font-size: 14px; line-height: 1.45; overflow-wrap: anywhere; }
  .line { display: flex; align-items: center; gap: 6px 12px; flex-wrap: wrap; color: var(--text-muted); font-size: 12px; }
  .line strong { text-transform: capitalize; color: var(--text); font-size: 14px; }
  .name { color: var(--text); font-size: 14px; }
  .warn { color: var(--hazard); }
  ol, ul { margin: 0; padding-left: 22px; }
  button, a { display: inline-flex; align-items: center; align-self: flex-start; box-sizing: border-box; padding: 8px 12px; min-height: 44px; font: inherit; color: var(--accent-400); background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius); cursor: pointer; }
  button:disabled { opacity: 0.5; cursor: default; }
</style>
