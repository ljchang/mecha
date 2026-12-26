<script>
  import { getContext } from 'svelte';
  import RunQuestion from './RunQuestion.svelte';
  import Proposals from './Proposals.svelte';
  import { approvalLabel, planAnswers, proposalGate } from './task-view.js';
  import { when } from './background.js';
  import { chatHref } from './question-resume.js';

  let { ask, actions, refresh, now = Date.now(), more = 0, onTask = false, titled = false, draftShown = false, ondecided } = $props();
  const review = getContext('askReview');
  const stores = { job: 'proposedjobs', browse: 'browses', 'follow-up': 'followups' };
  const names = { job: 'schedule', browse: 'browse', 'follow-up': 'follow-up', draft: 'draft' };
  const q = $derived(ask.question);
  const plan = $derived(q?.kind === 'plan' && q.plan?.steps?.length ? q.plan : null);
  const gate = $derived(plan && proposalGate(q));
  const replies = $derived(actions.state);
  const busy = $derived(q && (replies.sending[q.id] || q.id in replies.resuming || q.id in replies.dismissing));
  const answers = $derived(gate?.show ? planAnswers(q, replies.planAnswers) : []);
  let reading = $state(false);
</script>

<div class="ask">
  <div class="line">
    <!-- A row that opened this already says what it is. -->
    {#if !titled}
      <strong>{ask.kind}</strong>
      {#if names[ask.source]}<span>{names[ask.source]}</span>{/if}
      {#if ask.schedule || ask.handle}<bdi class="name">{ask.schedule || ask.handle}</bdi>{/if}
    {/if}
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
        {#each plan.questions as question, index}
          <label>
            <bdi>{question}</bdi>
            <textarea rows="2" maxlength="1000" disabled={busy} value={answers[index]}
              placeholder="Leave blank for mecha to decide"
              oninput={e => {
                replies.planAnswers[q.id] ??= [];
                replies.planAnswers[q.id][index] = e.currentTarget.value;
              }}></textarea>
          </label>
        {/each}
        <button disabled={busy} onclick={() => actions.approve(q)}>{approvalLabel(answers)}</button>
      {:else}
        <span>Waiting for the full plan.</span>
      {/if}
      <strong>Change the plan</strong>
    {/if}
    <RunQuestion {q} {actions} {more} onCard onRun={onTask} />
  {:else}
    {#if ask.tainted !== false}<div class="warn">This may contain instructions from outside the conversation.</div>{/if}
    <div class="line">
      {#if ask.source === 'draft'}
        {#if !draftShown}<a class="open" href={'#drafts/' + encodeURIComponent(ask.id)}>Open draft</a>{/if}
      {:else if stores[ask.source]}
        <button class="open" aria-expanded={reading} onclick={() => reading = !reading}>{reading ? 'Close' : 'Review proposal'}</button>
      {/if}
      {#if ask.session && !onTask}<a href={chatHref(ask.session)}>Open chat</a>{/if}
    </div>
    {#if reading}
      <Proposals store={stores[ask.source]} single={ask.id} active={review.active} pending={() => review.pending(ask)} onclose={() => reading = false}
        ondecide={(line) => { reading = false; ondecided?.(line); refresh(); }} />
    {/if}
  {/if}
</div>

<style>
  .ask { display: flex; flex-direction: column; gap: 9px; min-width: 0; font-size: 14px; line-height: 1.45; overflow-wrap: anywhere; }
  .line { display: flex; align-items: center; gap: 6px 12px; flex-wrap: wrap; color: var(--text-muted); font-size: 12px; }
  .line strong { text-transform: capitalize; color: var(--text); font-size: 14px; }
  .name { color: var(--text); font-size: 14px; }
  .warn { color: var(--hazard); }
  label { display: grid; gap: 4px; min-width: 0; }
  textarea { box-sizing: border-box; width: 100%; min-height: 44px; padding: 9px; border: 1px solid var(--accent-700); border-radius: var(--radius); background: var(--surface); color: var(--text); font: inherit; font-size: 16px; }
  ol { margin: 0; padding-left: 22px; }
  button, a { display: inline-flex; align-items: center; align-self: flex-start; box-sizing: border-box; padding: 8px 12px; min-height: 44px; font: inherit; color: var(--accent-400); background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius); cursor: pointer; }
  button:disabled { opacity: 0.5; cursor: default; }
</style>
