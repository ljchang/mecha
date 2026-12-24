<script>
  import { apiFetch } from './api.js';
  import { AGENT } from './background.js';
  import { conclusionOf } from './notifications.js';
  import { chatHref } from './question-resume.js';
  import { closed, columnOf, commentAction, planGate, planReveal, proposalGate, planSummary, running, stateOf, COLUMNS, taskTitle, readingOf, waitOf, sentDraftText, SHAPES } from './task-view.js';
  import RunQuestion from './RunQuestion.svelte';

  let { t, open, toggle, board = false, drag, move, up, down, setStatus,
    busy, starting, plan, questions, actions, review, preferredQuestion = null, stopMecha, askMecha, runInBackground,
    source, toggleSource, draft, editNote, comment, editComment, send, save, saving, problem, feedback } = $props();
  const note = $derived(draft ?? t.notes ?? '');
  const live = $derived(running(t));
  const heading = $derived(taskTitle(t));
  const reading = $derived(readingOf(t));
  let shownDraft = $state.raw(null);

  // Resolved drafts have left the review queue. Read the outbox on an
  // explicit click only, with the record link still usable in a new tab.
  function showSent(event) {
    if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    const { id, what } = t.wait;
    if (shownDraft?.id === id) {
      shownDraft = null;
      return;
    }
    const text = apiFetch(wait.draft)
      .then(res => res.ok ? res.json() : null)
      .then(detail => sentDraftText(what, detail))
      .catch(() => null);
    shownDraft = { id, text };
  }

  let revealedThen = $state(null);
  let revealedCheck = $state(null);
  const wait = $derived(live || closed(t) ? null : waitOf(t, open ? revealedThen : null));
  $effect(() => {
    if (!open || !wait) {
      shownDraft = null;
      revealedThen = null;
      revealedCheck = null;
    }
  });
  const locked = $derived(busy || starting === t.id);
  const state = $derived(stateOf(t, questions, plan));
  const action = $derived(commentAction(t, questions));
  const outcome = $derived(t.run?.question_dismissed ? 'question dismissed' : conclusionOf(t.run?.conclusion).replaceAll('-', ' '));
  const turn = $derived(t.run?.turn ?? (!t.run?.recorded ? t.run?.turns : null));
  const tool = $derived(t.run?.current_tool ?? t.run?.tool);
  let revealed = $state(null);
  let revealedProposal = $state(null);
  let questionId = $state(null);
  const question = $derived(questions?.find((q) => q.id === (questionId ?? preferredQuestion)) ?? questions?.[0]);
  const proposal = $derived(action === 'answer' && question?.kind === 'plan' ? question.plan : null);
  const approval = $derived(proposal?.steps?.length ? proposalGate(question, revealedProposal) : null);
  const replies = $derived(actions.state);
  const MARK = { completed: '[x]', in_progress: '[~]', pending: '[ ]' };
  const SOURCE_WORD = { mail: 'email', frontdoor: 'request', session: 'conversation' };
  const sourceWord = (t) => SOURCE_WORD[t.captured_from?.kind] ?? 'source';

  const STATES = {
    working:  { word: 'mecha is on it',    cls: 'agent' },
    planning: { word: 'planning',          cls: 'agent' },
    needs:    { word: 'answer needed',     cls: 'needs' },
    waiting:  { word: 'mecha is waiting',  cls: 'agent' },
    failed:   { word: 'the run failed',    cls: 'broke' },
    ready:    { word: 'ready for review',  cls: 'ready' },
    unknown:  { word: 'outcome unknown',   cls: 'broke' },
    // A dead marker cannot say how the work ended.
    stalled:  { word: 'the run is gone',  cls: 'broke' },
    idle:     { word: null,                cls: null },
  };

  function evidence(t) {
    const r = t.run;
    if (!r?.recorded) return null;
    const bits = [];
    if (r.turns) bits.push(`${r.turns} turn${r.turns === 1 ? '' : 's'}`);
    if (r.tool_calls) bits.push(`${r.tool_calls} tool call${r.tool_calls === 1 ? '' : 's'}`);
    if (r.tool_staged) bits.push(`${r.tool_staged} staged`);
    if (r.tool_errors) bits.push(`${r.tool_errors} failed`);
    if (r.tool_denied) bits.push(`${r.tool_denied} refused`);
    if (r.ended_on_failed_call) bits.push('stopped on a failed call');
    if (r.question_dismissed) bits.push('question dismissed');
    else if (r.stop_cause && !['completed', 'waiting'].includes(r.stop_cause)) bits.push(`stopped: ${r.stop_cause}`);
    return bits.length ? bits.join(' · ') : null;
  }

  const dueLabel = (t) => {
    if (!t.due_at) return null;
    const date = t.due_at.slice(0, 10);
    const today = new Date().toISOString().slice(0, 10);
    if (t.overdue) return { text: 'overdue', hazard: true };
    if (date === today) return { text: 'due today', hazard: true };
    return { text: `due ${date.slice(5)}`, hazard: false };
  };

  const LIFECYCLE = [
    ['next', 'do next'],
    ['working', 'work on it'],
    ['scheduled', 'schedule'],
    ['waiting', 'waiting on someone'],
    ['inbox', 'back to inbox'],
    ['dropped', 'drop'],
  ];

  function chooseMove(e) {
    const status = e.currentTarget.value;
    e.currentTarget.value = '';
    if (status && !live) move(t, status);
  }
</script>

{#snippet hazardGlyph(size = 12)}
  <svg viewBox="0 0 24 24" width={size} height={size} style="flex-shrink: 0" fill="none" stroke="var(--hazard)" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
    <path d="M12 4l9 16H3z" /><path d="M12 11v4M12 17.5v.5" />
  </svg>
{/snippet}

{#snippet sourceBadge(badge)}
  {#if badge === 'outside'}
    <span class="chip broke">outside content</span>
  {:else if badge === 'unknown'}
    <span class="chip">source unknown</span>
  {/if}
{/snippet}

<div class="rowline" class:board>
  {#if !board && !closed(t)}
    <button class="tick" disabled={locked} title="done (↵)" aria-label="mark done" onclick={() => move(t, 'done')}></button>
  {/if}
  <div class="card row">
    <button class="cardhead" aria-expanded={open} onclick={toggle}>
      <span class="name">{heading.title}</span>
      {#if t.reply_owed}
        <span class="evline">Reply owed · <bdi>{t.reply_owed.line}</bdi></span>
        <span class="evline thread">Thread · <bdi>{t.captured_from.account} · {t.captured_from.id}</bdi></span>
        {#if t.reply_owed.closing === 'unknown'}
          <span class="evline">closing, outcome unknown</span>
        {:else if t.reply_owed.returned === 'unknown'}
          <span class="evline">returned, reason unknown</span>
        {:else if t.reply_owed.returned}
          <span class="evline">{t.reply_owed.returned === 'late' ? (t.reply_owed.ready ? 'Late · Ready to reply' : 'Late') : 'Ready to reply'} · the reply is still to send</span>
        {/if}
      {:else if t.reply_closed}
        <span class="evline">{t.reply_closed === 'sent' ? 'Closed by mecha · reply sent' : t.reply_closed === 'elsewhere' ? 'You replied elsewhere' : 'Dropped · back in Needs you'}</span>
      {/if}
      {#if heading.secondary}<span class="evline">{heading.secondary}</span>{/if}
      <span class="meta">
        {#if t.now}<span class="chip now">Now</span>{/if}
        <span class="chip">{t.status}</span>
        {#if reading.chip}<span class="chip">{reading.chip}</span>{/if}
        {#if dueLabel(t)}
          {@const due = dueLabel(t)}
          <span class="due" class:hazard={due.hazard}>
            {#if due.hazard}{@render hazardGlyph(11)}{/if}
            {due.text}
          </span>
        {/if}
        {#if t.context}<span class="chip">{t.context}</span>{/if}
        {#if t.project}<span class="chip">{t.project}</span>{/if}
        {#if t.captured_from}<span class="chip">from {sourceWord(t)}</span>{/if}
        {#if STATES[state].word}<span class="chip {STATES[state].cls}">{STATES[state].word}</span>{/if}
        {#if state === 'idle' && t.waiting_on && t.waiting_on !== AGENT}
          <span class="chip">waiting on {t.waiting_on}</span>
        {/if}
      </span>
      {#if !open}
        {#if state === 'waiting'}
          <span class="evline"><bdi>{wait.line}</bdi>{#if wait.when} · {wait.when}{/if}</span>
        {:else if state === 'unknown'}
          <span class="evline broke">This run never recorded how it ended. Open the chat to see how far it got.</span>
        {:else if evidence(t)}
          <span class="evline" class:broke={state === 'failed'}>{evidence(t)}</span>
        {/if}
      {/if}
    </button>
    {#if board}
      <div class="moves">
        {#if live}
          <span class="nowline">mecha’s run · stop it before moving</span>
        {:else}
          <span class="handle" aria-hidden="true" title="Drag to another column"
            onpointerdown={(e) => { if (!locked) drag(e, t); }}>⠿</span>
          <select aria-label={`Move ${heading.title}`} disabled={locked} onchange={chooseMove}>
            <option value="" disabled selected>Move…</option>
            {#each COLUMNS as [status, label]}
              {#if status !== columnOf(t)}<option value={status}>{label}</option>{/if}
            {/each}
          </select>
        {/if}
      </div>
    {/if}
    {#if problem}<div class="warnline" role="alert">{problem}</div>{/if}
    {#if open}
      {#if wait}
        <section>
          <h3>Waiting</h3>
          <div><bdi>{wait.line}</bdi></div>
          {#if wait.when}<div class="evline">{wait.when}</div>{/if}
          {#if wait.draft && wait.pending}
            <a href={wait.draft}>Review draft</a>
          {:else if wait.draft}
            {@const visible = shownDraft && shownDraft.id === t.wait.id}
            <a href={wait.draft} onclick={showSent} aria-expanded={!!visible}>{visible ? 'Hide sent draft' : 'View sent draft'}</a>
            {#if visible}
              {#await shownDraft.text}
                <span role="status">Reading draft…</span>
              {:then text}
                {#if text == null}
                  <div class="warnline">Could not read the sent draft.</div>
                {:else}
                  <div class="warnline">The draft may quote outside content.</div>
                  <pre class="srcbody">{text}</pre>
                {/if}
              {/await}
            {/if}
          {/if}
          {#if wait.trouble}<div class="warnline">{wait.trouble}</div>{/if}
          {#if wait.then || wait.check}
            {#if wait.hidden}
              <div class="meta">{@render sourceBadge(wait.badge)}</div>
              <div class="actions">
                <button class="statusbtn" onclick={() => revealedThen = { id: t.wait.id, badge: wait.badge }}>{wait.check ? 'Show what mecha watches and plans to do next' : 'Show what mecha plans to do next'}</button>
              </div>
            {:else}
              <div class="meta">
                {#if wait.then}<span>What mecha plans to do next: <bdi>{wait.then}</bdi></span>{/if}
                {@render sourceBadge(wait.badge)}
              </div>
            {/if}
          {/if}
          {#if wait.program}
            {@const shown = !!t.wait.id && revealedCheck?.id === t.wait.id && revealedCheck.badge === wait.badge}
            <div class="actions">
              <button class="statusbtn" aria-expanded={shown}
                onclick={() => revealedCheck = shown ? null : { id: t.wait.id, badge: wait.badge }}>
                {shown ? 'Hide the check' : 'Show the check'}
              </button>
              {@render sourceBadge(wait.badge)}
            </div>
            {#if shown}<pre class="srcbody">{wait.program}</pre>{/if}
          {/if}
          {#if state === 'waiting'}
            <div class="actions">
              <button class="statusbtn askbtn" disabled={busy || starting !== null}
                onclick={() => runInBackground(t)}>{starting === t.id ? 'Starting…' : 'Go on now'}</button>
              <button class="statusbtn" disabled={locked} onclick={() => stopMecha(t.id)}>Stop waiting</button>
            </div>
          {/if}
        </section>
      {/if}
      <section>
        {#if reading.offer && action === 'start'}
          <div class="actions">
            <span>{reading.offer}</span>
            <button class="statusbtn askbtn" disabled={busy || saving || starting !== null}
              onclick={() => runInBackground(t)}>{starting === t.id ? 'Starting…' : 'Start'}</button>
          </div>
        {/if}
        {#if !t.reply_owed}
        <div class="actions">
          <select aria-label="Kind of task" value={reading.shape} disabled={locked || saving}
            onchange={(event) => {
              const shape = event.currentTarget.value;
              event.currentTarget.value = reading.shape;
              save(t.id, { shape });
            }}>
            {#if !reading.shape}<option value="" disabled>Kind of task…</option>{/if}
            {#each SHAPES as [value, label]}
              <option {value}>{label}</option>
            {/each}
          </select>
          {#if reading.move}
            <button class="statusbtn" disabled={locked || saving}
              onclick={() => save(t.id, { lane: reading.move.lane })}>{reading.move.label}</button>
          {/if}
        </div>
        {/if}
      </section>
      <section>
        <div class="actions">
          <h3>Notes</h3>
          <button class="statusbtn" aria-pressed={t.now === true} disabled={saving}
            onclick={() => save(t.id, { now: !t.now })}>{t.now ? '✓ Now' : 'Mark now'}</button>
        </div>
        <textarea rows="3" aria-label="Notes" placeholder="For you only" value={note}
          oninput={(e) => editNote(e.currentTarget.value)}></textarea>
        <div class="actions">
          <span>Saving starts no work.</span>
          <button class="statusbtn" disabled={saving || note === (t.notes ?? '')}
            onclick={() => save(t.id, { notes: note })}>Save</button>
        </div>
      </section>
      <section>
        <h3>Activity</h3>
        {#if live}
          <div class="nowline">Running{#if Number.isInteger(turn)} · turn {turn}{/if}{#if tool} · {tool}{/if}</div>
        {:else if state === 'waiting'}
          <div>{t.run?.conclusion && t.run.conclusion !== 'waiting' ? `Outcome · ${outcome}` : 'The run ended to wait.'}</div>
        {:else if state === 'stalled' || state === 'needs'}
          <div>{STATES[state].word}</div>
          {#if t.run?.conclusion}<div>Outcome · {outcome}</div>{/if}
        {:else if t.session}
          <div>Outcome · {outcome}</div>
        {:else}
          <div>No run yet.</div>
        {/if}
        {#if !live && evidence(t)}
          <div class="evline" class:broke={state === 'failed'}>{evidence(t)}</div>
        {/if}
        {#if plan?.items?.length}
          <div>{#if plan.earlier}Earlier run · {/if}{planSummary(plan.items)}</div>
        {/if}
        <div class="actions">
          {#if live}
            <button class="statusbtn stopbtn" disabled={locked} onclick={() => stopMecha(t.id)}>Stop</button>
          {:else}
            <button class="statusbtn askbtn" disabled={locked} onclick={() => askMecha(t.id)}>Chat</button>
          {/if}
          {#if t.session}
            <button class="statusbtn" disabled={live || starting === t.id}
              title={live ? 'Available when the run ends' : ''}
              onclick={() => (location.hash = chatHref(t.session))}>{live ? 'Chat available after the run' : 'Open conversation'}</button>
          {/if}
        </div>
      </section>
      {#if approval || plan?.items?.length}
        <section>
          <h3>What mecha wrote</h3>
          {#if approval}
            <div class="meta">
              <h4>Plan to approve</h4>
              {@render sourceBadge(approval.badge)}
            </div>
            {#if approval.warning}
              <div class="warn">{@render hazardGlyph()}<span>{approval.warning}</span></div>
            {/if}
            {#if approval.show}
              <ol>
                {#each proposal.steps as step}
                  <li><strong>{step.by === 'owner' ? 'you' : step.by === 'mecha' ? 'mecha' : 'unassigned'}</strong> · <bdi>{step.text}</bdi></li>
                {/each}
              </ol>
              {#if proposal.questions?.length}
                <div>mecha could not answer:</div>
                <ul>{#each proposal.questions as text}<li><bdi>{text}</bdi></li>{/each}</ul>
              {/if}
            {:else}
              <div class="actions">
                <button class="statusbtn askbtn" onclick={() => revealedProposal = { id: question.id, badge: approval.badge }}>Show plan</button>
              </div>
            {/if}
            <div class="actions">
              <button class="statusbtn askbtn"
                disabled={!approval.show || replies.sending[question.id] || question.id in replies.resuming || question.id in replies.dismissing}
                onclick={() => actions.answer(question, 'Approve')}>Approve plan</button>
            </div>
          {/if}
          {#if plan?.items?.length}
            {@const gate = planGate(t, revealed, plan)}
            {#if plan.earlier || gate.badge}
              <div class="meta">
                {#if plan.earlier}<span class="evline">From an earlier run</span>{/if}
                {@render sourceBadge(gate.badge)}
              </div>
            {/if}
            <div class="note">A model wrote these steps. Activity shows what mecha recorded.</div>
            {#if gate.warning}
              <div class="warn">{@render hazardGlyph()}<span>{gate.warning}</span></div>
            {/if}
            {#if gate.show}
              <ul class="plan">
                {#each plan.items as item}
                  <li class:pdone={item.status === 'completed'} class:pnow={item.status === 'in_progress'}>
                    <span class="pmark">{MARK[item.status] ?? '[ ]'}</span>{item.content}
                  </li>
                {/each}
              </ul>
            {:else}
              <div class="actions">
                <button class="statusbtn askbtn" onclick={() => revealed = planReveal(t, plan, gate.badge)}>Show steps</button>
              </div>
            {/if}
          {/if}
        </section>
      {/if}
    {/if}
    {#if open || (review && question)}
      <section class:parked={action === 'answer'}>
        <h3>{open && proposal ? 'Change the plan or answer its questions' : 'Comment'}</h3>
        {#if action === 'answer'}
          {#if questions.length > 1}
            <select aria-label="Question to answer" value={question.id} onchange={(e) => questionId = e.currentTarget.value}>
              {#each questions as q, i}<option value={q.id}>Question {i + 1} · {q.handle}</option>{/each}
            </select>
          {:else}
            <span>Answer &amp; resume · {question.handle}</span>
          {/if}
          {#key question.id}
            <RunQuestion q={question} {actions} more={questions.length} onCard={open} openCard={toggle}
              planShown={approval?.show === true} onRun={open && t.session === question.session} />
          {/key}
        {:else if action === 'unavailable'}
          <span>Check for open questions before starting a run.</span>
        {:else if action === 'reopen'}
          <span>Reopen this task to start a run.</span>
        {:else}
          {@const steer = action === 'steer'}
          <label>
            {steer ? 'Steer the live run' : 'Start a background run with this instruction'}
            <textarea aria-label="Comment" rows="2" value={comment} disabled={locked}
              oninput={(e) => editComment(e.currentTarget.value)}
              onkeydown={(e) => {
                if (steer && e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
                  e.preventDefault();
                  if (!e.repeat) send();
                }
              }}></textarea>
          </label>
          <div class="actions">
            {#if !steer && !comment.trim()}
              {#if !reading.offer}
                <button class="statusbtn" disabled={busy || starting !== null} onclick={() => runInBackground(t)}>
                  {starting === t.id ? 'Starting…' : 'Run in background'}
                </button>
              {/if}
            {:else}
              <button class="statusbtn askbtn" disabled={locked || !comment.trim() || (!steer && starting !== null)}
                onclick={send}>{steer ? 'Steer run' : 'Start run'}</button>
            {/if}
          </div>
        {/if}
        {#if feedback}<div role="status">{feedback}</div>{/if}
      </section>
    {/if}
    {#if open}
      {#if !live}
        <div class="actions lifecycle">
          {#if up || down}
            <button class="statusbtn" disabled={!up} onclick={up}>move up</button>
            <button class="statusbtn" disabled={!down} onclick={down}>move down</button>
          {/if}
          {#each LIFECYCLE as [status, verb]}
            {#if status !== t.status && !(board && (status === 'working' || (status === 'next' && columnOf(t) !== 'next')))}
              <button class="statusbtn" disabled={locked}
                onclick={() => (board || status === 'working') ? move(t, status) : setStatus(t.id, status)}>
                {closed(t) && status === 'next' ? 'reopen' : t.reply_owed && status === 'done' ? 'Work done' : verb}
              </button>
            {/if}
          {/each}
        </div>
      {/if}
      {#if t.captured_from}
        <button class="statusbtn" class:srcopen={!!source} onclick={toggleSource}>{source ? 'Hide' : 'Read'} the {sourceWord(t)}</button>
      {/if}
      {#if source}
        <!-- The rule stays beside third-party words after the heading scrolls away. -->
        <div class="source">
          <div class="srchead">
            what asked for this — {sourceWord(t)}{#if t.captured_from.at}
              · {t.captured_from.at.slice(0, 10)}{/if}
          </div>
          {#if source?.loading}
            <div class="srcnote">reading it…</div>
          {:else if source?.error}
            <div class="srcnote err">{@render hazardGlyph(11)}<span>{source.error}</span></div>
          {:else}
            <pre class="srcbody">{source?.text}</pre>
          {/if}
        </div>
      {/if}

    {/if}
  </div>
</div>

<style>
  .thread { overflow-wrap: anywhere; }
  .row { text-align: left; padding: 14px; display: flex; flex-direction: column; gap: 8px; color: var(--text); overflow-wrap: anywhere; }
  .board .row { padding: 12px; }
  .moves, .actions { display: flex; gap: 6px; align-items: center; flex-wrap: wrap; }
  .moves { justify-content: space-between; }
  .handle { width: 44px; height: 44px; display: grid; place-items: center; cursor: grab; touch-action: none; user-select: none; color: var(--text-muted); font-size: 24px; }
  section { display: flex; flex-direction: column; gap: 8px; font-size: 13px; color: var(--text-muted); }
  section, .lifecycle { border-top: 1px solid var(--accent-900); padding-top: 10px; }
  section.parked { border-color: var(--accent-400); }
  ol, ul { margin: 0; padding-left: 22px; }
  h3, h4 { font: 600 13px var(--sans); color: var(--text); margin: 0 auto 0 0; }
  textarea, select { font: 14px var(--sans); color: var(--text); background: var(--surface); border: 1px solid var(--accent-900); border-radius: var(--radius); padding: 8px; min-height: 40px; max-width: 100%; }
  textarea { width: 100%; resize: vertical; line-height: 1.45; }
  label textarea { display: block; margin-top: 8px; }
  .actions span { margin-right: auto; font-size: 12px; }
  .now, .statusbtn[aria-pressed=true] { color: var(--accent-100); background: var(--accent-900); border-color: var(--accent-500); }
  .warnline { font-size: 13px; color: var(--hazard); }
  .cardhead { text-align: left; display: flex; flex-direction: column; gap: 8px; background: none; border: none; padding: 0; margin: 0; color: inherit; font: inherit; cursor: pointer; width: 100%; min-height: 40px; }
  .name { font-size: 14px; font-weight: 500; line-height: 1.4; }
  .meta { max-width: 100%; display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .due { display: flex; align-items: center; gap: 5px; font-family: var(--mono); font-size: 10px; color: var(--text-muted); }
  .due.hazard { color: var(--hazard); }
  .statusbtn { min-width: 40px; font-family: var(--mono); font-size: 11px; color: var(--text-muted); background: none; border: 1px solid transparent; border-radius: var(--radius-chip); padding: 6px 8px; min-height: 40px; cursor: pointer; text-decoration: none; display: inline-flex; align-items: center; }
  .statusbtn:hover, .statusbtn:focus-visible { color: var(--text); border-color: var(--accent-700); }
  .askbtn { color: var(--accent-400); border-color: var(--accent-400); }
  /* Stopping keeps the partial turn, so this is not a destructive action and
     does not wear the hazard colour — it is the ordinary way to end a run. */
  .stopbtn { color: var(--text); border-color: var(--accent-400); }
  /* A disabled control has to look disabled. `.statusbtn` had no
     `:disabled` rule, which was survivable while every one of them was only
     disabled for the instant `busy` was true — and is not, now that
     `answer & resume` sits disabled until there is something to send. A
     button that looks tappable and does nothing is read as broken. */
  .statusbtn:disabled { opacity: 0.45; cursor: default; }
  /* Open, so the control says what pressing it does rather than sitting
     inert while the pane it opened is on screen. */
  .srcopen { color: var(--accent-400); border-color: var(--accent-400); }
  /* The gutter: a rule down the whole edge of somebody else's words, so no
     amount of scrolling puts a line of it on screen unmarked. */
  .source { margin-top: 10px; border-left: 2px solid var(--accent-700); padding-left: 10px; text-align: left; }
  .srchead { font-family: var(--mono); font-size: 10px; color: var(--text-muted); padding-bottom: 6px; }
  .srcbody { font-family: var(--mono); font-size: 11.5px; line-height: 1.6; color: var(--text-muted); margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; max-height: 46vh; overflow-y: auto; }
  .srcnote { display: flex; align-items: center; gap: 6px; font-size: 12px; color: var(--text-muted); }
  .srcnote.err { color: var(--hazard); }
  .note, .warn { font-size: 11.5px; line-height: 1.45; }
  .warn { display: flex; gap: 8px; color: var(--hazard); }
  .plan { list-style: none; margin: 0; padding: 0; text-align: left; }
  .plan li { font-size: 12px; line-height: 1.65; color: var(--text); }
  .pmark { font-family: var(--mono); color: var(--text-muted); margin-right: 7px; }
  .plan li.pdone { color: var(--text-muted); }
  .plan li.pnow { color: var(--accent-400); }
  /* A run in flight, and the only chip that is not a noun about the task —
     it says what is happening right now, so it reads live rather than dim. */
  .agent { color: var(--accent-400); border-color: var(--accent-700); animation: agent-pulse 2.4s ease-in-out infinite; }
  @keyframes agent-pulse { 0%, 100% { opacity: 1; } 50% { opacity: 0.55; } }
  @media (prefers-reduced-motion: reduce) { .agent { animation: none; } }
  .rowline { display: flex; align-items: flex-start; gap: 8px; }
  .rowline > .card { flex: 1; min-width: 0; }
  /* A plain ring, not a check mark: a drawn check read as already done
     (owner, 12-01). It fills as the pointer reaches it. */
  /* A 20px ring drawn inside a 44px target: the ring is what the owner
     asked for, the target is the app's touch convention, on the board's
     most frequent action (found in review of #934). */
  .tick { flex-shrink: 0; margin-top: 4px; width: 44px; height: 44px; border-radius: 50%; background: none; border: none; cursor: pointer; padding: 0; display: flex; align-items: center; justify-content: center; }
  .tick::before { content: ''; width: 20px; height: 20px; border-radius: 50%; border: 1.5px solid var(--accent-700); box-sizing: border-box; }
  .tick:hover::before, .tick:focus-visible::before { border-color: var(--accent-400); background: var(--accent-900); }
  .tick:disabled { opacity: 0.45; cursor: default; }
  .needs { color: var(--accent-400); border-color: var(--accent-400); }
  /* A run that broke, or one that never said how it ended. Not the agent
     accent and not a chip that reads like the others: the whole rule is that
     this cannot be mistaken for "nothing is happening". */
  .broke { color: var(--hazard); border-color: var(--hazard); }
  /* Finished, with evidence — the quiet end of the set, because nothing is
     wrong and nothing is owed until a person looks. */
  .ready { color: var(--text); border-color: var(--accent-400); }
  .nowline { font-size: 12px; color: var(--accent-400); line-height: 1.45; }
  .evline { font-family: var(--mono); font-size: 10.5px; color: var(--text-muted); line-height: 1.5; }
  .evline.broke { color: var(--hazard); border: none; }
</style>
