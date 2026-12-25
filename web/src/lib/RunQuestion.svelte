<script>
  import { HOLD_MS } from './keymap.js';
  import Dictate from './Dictate.svelte';
  import { chatHref, resumesInChat, openTaskPlan } from './question-resume.js';

  let { q, actions, more = 0, onRun = false, onCard = false, openCard } = $props();
  const replies = $derived(actions.state);
  const resuming = $derived(q.id in replies.resuming);
  const dismissing = $derived(q.id in replies.dismissing);
  const busy = $derived(dismissing || resuming || replies.sending[q.id]);
  const plan = $derived(q.kind === 'plan');
  // A wait's question takes one of its own answers and no other words.
  const canReply = $derived(q.kind === 'wait' ? false : !plan || onCard);
  const answer = $derived(replies.answers[q.id] ?? '');
  const canSubmit = $derived(!busy && answer.trim() && (!plan || answer !== 'Approve'));
</script>

{#if q.tainted && !(plan && q.plan?.steps?.length)}
  <!-- A plausible question can be a stranger's instruction. Warn before
       the owner chooses an option or supplies their own words. -->
  <div class="warn">
    <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round">
      <path d="M12 4l9 16H3z" /><path d="M12 11v4M12 17.5v.5" />
    </svg>
    <span>This run read third-party content. Someone else may have suggested this question.</span>
  </div>
{/if}
{#if !(plan && onCard && q.plan?.steps?.length)}<div class="question">{q.question}</div>{/if}
{#if more > 1}
  <div class="note">{more} questions on this {onRun ? 'run' : 'task'}. Answering one resumes the run. You can dismiss the others.</div>
{/if}
{#if resumesInChat(q)}
  <div class="note">Your answer continues the chat. You can open it here.</div>
{/if}
{#if resuming}
  <div class="note" role="status">Resuming. This card closes when the run starts.</div>
{/if}
{#if plan && !onCard}
  <div class="options">
    <button class="option" onclick={() => openCard ? openCard() : openTaskPlan(q)}>Open task card</button>
  </div>
{:else if !plan && q.options?.length}
  <div class="options">
    {#each q.options as opt}
      <button class="option" disabled={busy} onclick={() => actions.answer(q, opt)}>{opt}</button>
    {/each}
  </div>
{/if}
{#if canReply}
  <div class="words">
    <input
      aria-label={plan ? 'Change the plan' : 'Answer in your own words'}
      placeholder={plan ? 'Change the plan' : 'or answer in your own words'}
      bind:value={replies.answers[q.id]}
      disabled={busy}
      onkeydown={(e) => { if (canSubmit && e.key === 'Enter' && !e.isComposing && !e.repeat) actions.answer(q); }}
    />
    <Dictate onText={(text, err) => {
      if (text) replies.answers[q.id] = replies.answers[q.id] ? `${replies.answers[q.id]} ${text}` : text;
      if (err) actions.report(err);
    }} />
  </div>
{/if}
<div class="buttons">
  {#if canReply}
    <button class="answer" disabled={!canSubmit} onclick={() => actions.answer(q)}>{plan ? 'Send changes and start' : 'answer & resume'}</button>
  {/if}
  {#if !onRun && q.session}
    <button onclick={() => (location.hash = chatHref(q.session))}>open the conversation</button>
  {/if}
  {#if dismissing}
    <span class="note" role="status">Dismissing in {HOLD_MS / 1000} seconds. The run stays stopped.</span>
    <button class="answer" onclick={() => actions.undo(q.id)}>Undo</button>
  {:else}
    <button disabled={busy} onclick={() => actions.dismiss(q)}>Dismiss</button>
  {/if}
</div>

<style>
  .question { font-size: 14px; line-height: 1.5; overflow-wrap: anywhere; }
  .note, .warn { font-size: 11.5px; color: var(--text-muted); line-height: 1.45; }
  .warn { display: flex; gap: 8px; color: var(--hazard); }
  svg { flex-shrink: 0; }
  .options, .buttons { display: flex; gap: 6px; flex-wrap: wrap; }
  .buttons { border-top: 1px solid var(--accent-900); padding-top: 10px; }
  .words { display: flex; gap: 8px; }
  input { flex: 1; min-width: 0; background: var(--surface); border: 1px solid var(--accent-900); border-radius: var(--radius); color: var(--text); font-family: var(--sans); font-size: 15px; padding: 12px 14px; min-height: 44px; }
  button { font-family: var(--mono); font-size: 11px; color: var(--text-muted); background: none; border: 1px solid transparent; border-radius: var(--radius); padding: 6px 8px; min-height: 44px; cursor: pointer; overflow-wrap: anywhere; }
  button:hover, button:focus-visible { color: var(--text); border-color: var(--accent-700); }
  .answer { color: var(--accent-400); border-color: var(--accent-400); }
  .option { color: var(--accent-400); border-color: var(--accent-700); }
  button:disabled { opacity: 0.45; cursor: default; }
</style>
