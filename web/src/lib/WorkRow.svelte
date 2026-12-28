<script>
  import { onMount, tick, untrack } from 'svelte';
  import { apiFetch } from './api.js';
  import { commentAction } from './task-view.js';
  import { progressLabel, runHref } from './work-brief.js';
  import { reconcilePlanned } from './draft-card.js';
  import FileViewer from './FileViewer.svelte';
  import WorkBrief from './WorkBrief.svelte';
  import CommentBox from './CommentBox.svelte';

  let { row, phone = false, initial = null, opened = false } = $props();
  const thread = untrack(() => ({account:row.account, thread_id:row.thread_id}));
  let data = $state(untrack(() => initial));
  let open = $state(untrack(() => opened));
  let height = $state(410);
  let report = $state('');
  let dragging;
  let busy = $state(false);
  let error = $state('');
  let comment = $state('');
  let sending = $state('');
  let editing = $state(false);
  let filling = $state(null);
  let warned = $state(false);
  const progress = $derived(data?.progress);
  const requestCount = $derived(data?.brief?.people_to_ask.length ?? 0);
  const sendingWhat = $derived(requestCount === 1 ? 'the listed request'
    : requestCount === 2 ? 'both requests' : 'all ' + requestCount + ' requests');
  function start(anyway = false) {
    const blank = data.brief.preview.blanks.find(b => b.source.kind === 'owner');
    if (blank && !anyway) {
      warned = true;
      filling = blank;
      return;
    }
    act('start',{version:data.version});
  }
  let showing = $state(false);
  let manualOpen = $state(false);
  let polling = false;
  let startingUntil = 0;
  const changing = $derived(editing || !!filling);
  function focusPhone(node) { if (phone) node.focus({preventScroll:true}); }
  let transcript = $state(null);
  let alive = true;
  let generation = 0;
  const ended = $derived(data?.status === 'dropped' || progress?.state === 'done');
  const agreed = $derived((ended && data?.agreed) || data?.status === 'approved');
  const planning = $derived(agreed || ['planning','proposed'].includes(data?.status));
  const waiting = $derived(busy || showing || data?.busy);
  const fields = names => names.map(n => n.replaceAll('_',' ')).join(', ');
  const action = commentAction(null, [], { planning: true });

  async function request(act, extra = {}) {
    const res = await apiFetch('/api/mail/work', {
      method:'POST', headers:{'content-type':'application/json'},
      body:JSON.stringify({thread,act,...extra}),
    });
    if (!res.ok) throw new Error((await res.text()).trim() || 'Could not open this plan.');
    return res.json();
  }

  async function reconcile(outcome) {
    if (waiting || progress?.request !== 'uncertain') return;
    busy = true;
    generation++;
    error = '';
    try {
      const {url,request} = reconcilePlanned(progress.draft,outcome);
      const response = await apiFetch(url,request);
      if (!response.ok) throw new Error((await response.text()).trim() || 'Could not record the delivery.');
      await refresh();
    } catch(e) { error = e.message; }
    finally { busy = false; }
  }

  async function scrollChat() {
    await tick();
    if (transcript) transcript.scrollTop = transcript.scrollHeight;
  }

  async function refresh() {
    const seq = ++generation;
    try {
      const next = await request('view');
      if (!alive || seq !== generation) return;
      if (!data && next.run) open = true;
      const changed = next.messages?.length !== data?.messages?.length || (data?.busy && !next.busy);
      if (!data && next.height) resize(next.height);
      data = next;
      if (!planning) open = false;
      if (changed) scrollChat();
      if (data.offer) {
        // Only an actual mounted offer counts. Read-ahead never mounts a row.
        showing = true;
        await tick();
        if (alive && generation === seq) {
          const shown = await request('shown');
          if (alive && generation === seq) data = shown;
        }
      }
    } catch(e) { if (seq === generation) error = e.message; }
    finally { if (seq === generation) showing = false; }
  }

  onMount(() => {
    refresh();
    const timer = setInterval(async () => {
      if (polling || changing || busy || ended || (!data?.busy && !progress && Date.now() >= startingUntil)) return;
      polling = true;
      try { await refresh(); } finally { polling = false; }
    },1000);
    return () => { alive = false; generation++; clearInterval(timer); };
  });

  async function act(verb, extra = {}) {
    if (busy || (waiting && verb !== 'stop')) return;
    generation++;
    busy = true;
    error = '';
    if (['plan','take'].includes(verb)) manualOpen = open = true;
    try {
      const result = await request(verb,extra);
      if (!alive) return;
      data = result;
      editing = false;
      filling = null;
      if (verb === 'start' && !result.progress) startingUntil = Date.now() + 60000;
      if (verb === 'revise') comment = '';
      warned = false;
      if (['decline','start','drop'].includes(verb)) open = false;
    } catch(e) {
      error = e.message;
      if (verb !== 'edit') await refresh();
      if (!planning) open = false;
    } finally {
      busy = false;
      sending = '';
      scrollChat();
    }
  }

  function send(text = comment) {
    if (action !== 'plan' || !text.trim() || waiting || changing) return;
    sending = text.trim();
    act('revise',{version:data.version, text:sending});
  }

  function resize(h) { height = Math.round(Math.max(240,Math.min(h,window.innerHeight * .8))); }
  function remember() { request('height',{height}).catch(e => error = e.message); }
  function finish() { if (dragging) { dragging = null; remember(); } }
</script>

{#snippet planProgress()}
  <span role="status">{data.stopping ? 'Stopping…' : data.activity ?? 'Planning…'}</span>
  {#if data.run}<button disabled={busy || data.stopping} onclick={() => act('stop',{run:data.run})}>Stop</button>{/if}
{/snippet}

<div class="work-row" class:phone class:open style:--row-height={height+'px'}>
  {#if !open}
    <div class="bar">
      {#if progress}
        <a href={runHref(progress)}>{progressLabel(progress)}</a>
        {#if progress.state === 'done' && progress.report}
          <button onclick={() => report = `/api/chat/${encodeURIComponent(progress.report)}/file?path=report.md&report=${encodeURIComponent(progress.session)}`}>Open report</button>
        {/if}
        {#if progress.draft}<a href={'#mail/drafts/'+encodeURIComponent(progress.draft)}>{progress.reminder ? 'Review reminder' : 'Review'}</a>{/if}
        <a href={'#chat/'+encodeURIComponent(progress.session)}>Transcript</a>
        {#if ended}
          <button disabled={waiting} onclick={() => act('plan')}>Plan this</button>
        {:else if progress.request === 'retry'}
          <span>Request to <bdi>{progress.person}</bdi> failed. Try again to send only to <bdi>{progress.address}</bdi>.</span>
          <button class="primary" disabled={waiting} onclick={() => act('start',{version:progress.version})}>Try again</button>
        {:else if progress.request === 'uncertain'}
          <span>Check Sent for <bdi>{progress.person}</bdi> at <bdi>{progress.address}</bdi>.</span>
          <button disabled={waiting} onclick={() => reconcile('delivered')}>It was sent</button>
          <button disabled={waiting} onclick={() => reconcile('not-delivered')}>It wasn't sent</button>
        {:else if progress.request === 'sent'}
          <span>Sent to <bdi>{progress.person}</bdi> without a trackable receipt. Continue when you have the answer and fill it on the draft.</span>
          <button disabled={waiting} onclick={() => act('continue',{version:progress.version})}>Continue</button>
        {/if}
      {:else if data?.broken}
        <span>{data.notice}</span>
        {#if data.status !== 'started'}<button disabled={waiting} onclick={() => act('drop',{version:data.version})}>Drop plan</button>{/if}
      {:else if planning}
        {#if ended}<button disabled={waiting} onclick={() => act('plan')}>Plan this</button>{/if}
        {#if data.busy}{@render planProgress()}{:else}<span>{agreed ? 'Brief agreed' : data.notice ?? 'Your plan'}</span>{/if}
        <button onclick={() => { manualOpen = open = true; scrollChat(); if (!busy) refresh(); }}>{agreed ? 'View brief' : 'Open plan'}</button>
      {:else if data}
        {#if data.offer}<span>{data.offer}</span>{/if}
        <button class="primary" disabled={waiting} onclick={() => act(data.offer ? 'take' : 'plan')}>Plan this</button>
        {#if data.offer}<button disabled={waiting} onclick={() => act('decline')}>Not now</button>{/if}
      {/if}
    </div>
  {:else}
    {#if !phone}
      <button class="grip" aria-label="Resize plan" title="Drag or use arrow keys to resize"
        onpointerdown={e => { dragging = {y:e.clientY,h:e.currentTarget.parentElement.offsetHeight}; e.currentTarget.setPointerCapture(e.pointerId); }}
        onpointermove={e => { if (dragging) resize(dragging.h + dragging.y - e.clientY); }}
        onpointerup={finish} onlostpointercapture={finish}
        onkeydown={e => {
          if (['ArrowUp','ArrowDown'].includes(e.key)) {
            e.stopPropagation(); e.preventDefault(); resize(height + (e.key === 'ArrowUp' ? 30 : -30)); remember();
          }
        }}></button>
    {/if}
    <div class="bar heading">
      <strong>{agreed ? 'Agreed' : 'Work plan'}</strong>
      <span class="state" role="status">{ended ? 'Work ended' : requestCount ? 'Start sends ' + sendingWhat + ' from ' + thread.account + '.' : data?.brief?.deliverable === 'report' ? 'mecha saves a report.' : data?.brief?.deliverable === 'decision' ? 'Your answer ends the job.' : 'You send the finished draft.'}</span>
      {#if data?.busy}{@render planProgress()}{/if}
      {#if data?.brief && !agreed}
        <button disabled={waiting || !!filling} onclick={() => { editing = !editing; error = ''; }}>{editing ? 'Cancel edits' : 'Edit'}</button>
      {/if}
      {#if data?.broken}
        <button disabled={waiting} onclick={() => act('drop',{version:data.version})}>Drop plan</button>
      {:else if data?.brief && !ended && !changing}
        <button class="primary" disabled={waiting || !!comment.trim()} onclick={() => start()}>Start</button>
      {/if}
      <button use:focusPhone disabled={changing} onclick={() => open = false}>{phone ? 'Thread' : 'Close'}</button>
    </div>
    <div class="panels">
      <div class="brief">
        {#if data?.brief}
          {#if data.kept?.length}<p role="status">Kept your edits to {fields(data.kept)}.</p>{/if}
          {#if agreed && data.changed?.length}<p>Your changes · {fields(data.changed)}</p>{/if}
          {#key [data.version,editing].join(':')}
            <WorkBrief brief={data.brief} thread={thread.thread_id} {editing} approved={agreed}
              bind:filling bind:warned anyway={() => start(true)} {ended}
              supply={(name,value) => act('fill',{version:data.version,name,value})} save={brief => act('edit',{version:data.version,brief})} busy={waiting} />
          {/key}
        {:else if waiting}
          <p role="status">Preparing the preview…</p>
        {:else}
          <p>No brief yet. Tell mecha what to work out.</p>
        {/if}
      </div>
      <div class="chat">
        <strong>Talk it through</strong>
        <div class="turns" aria-live="polite" bind:this={transcript}>
          {#each data?.messages ?? [] as m}
            <div class:owner={m.owner}><small>{m.owner ? 'You' : 'mecha · from mail'}</small><bdi>{m.text}</bdi></div>
          {/each}
          {#if sending}<div class="owner"><small>You</small><bdi>{sending}</bdi></div>{/if}
          {#if data?.notice && !waiting}<span role="status">{data.notice}</span>{/if}
          {#if !agreed && !waiting && data?.options?.length}
            <small>Suggested replies · tap to send in chat</small>
            <div class="answers">
              {#each data.options as answer}
                <button disabled={changing || !!comment.trim()} onclick={() => send(answer)}><bdi>{answer}</bdi></button>
              {/each}
            </div>
          {/if}
        </div>
        {#if !agreed}
          <div class="comment">
            <CommentBox {action} value={comment} edit={text => comment = text} {send} disabled={changing || !!sending} focus={!phone && manualOpen} />
            <button disabled={!comment.trim() || waiting || changing} onclick={() => send()}>Send</button>
          </div>
        {/if}
      </div>
    </div>
  {/if}
  {#if error}<div role="alert">{error} <button onclick={() => { error = ''; editing = false; filling = null; refresh(); }}>Reload plan</button></div>{/if}
</div>

{#if report}
  <FileViewer url={report} name="report.md" onclose={() => report = ''} />
{/if}

<style>
  .work-row { background:var(--surface); border-top:1px solid var(--accent-700); color:var(--text); font:14px/1.45 var(--sans); overflow-wrap:anywhere; flex:none; }
  .open { display:flex; flex-direction:column; height:min(var(--row-height),80dvh); }
  .bar,.comment { display:flex; align-items:center; gap:8px; }
  .bar { padding:7px 18px; flex-wrap:wrap; }
  .bar a { color: var(--accent-300); padding:6px 0; }
  .bar a:first-child { margin-right:auto; }
  .bar:empty { display:none; }
  .bar span { margin-right:auto; }
  .state,small { color:var(--text-muted); font-size:13px; }
  .heading { border-bottom:1px solid var(--accent-700); flex-wrap:wrap; }
  button { cursor:pointer; color:var(--text); background:var(--bg); font:inherit; border:1px solid var(--accent-700); padding:6px 12px; border-radius:8px; flex:none; }
  button:hover { border-color:var(--accent-400); }
  button:disabled { opacity:.55; cursor:default; }
  .primary { background:var(--accent-400); color:var(--bg); font-weight:600; }
  .grip { width:100%; height:13px; padding:0; border:0; background:transparent; cursor:ns-resize; touch-action:none; }
  .grip::after { content:''; display:block; margin:auto; width:60px; height:3px; background:var(--accent-700); }
  .panels { display:grid; grid-template-columns:minmax(0,1.45fr) minmax(0,1fr); min-height:0; flex:1; }
  .brief,.chat { padding:14px 22px; min-height:0; overflow:auto; }
  .brief { background:var(--bg); }
  .chat { display:flex; flex-direction:column; gap:12px; }
  .turns { flex:1; overflow:auto; }
  .turns div { margin-bottom:14px; white-space:pre-wrap; }
  .answers { display:flex; flex-wrap:wrap; gap:6px; }
  .answers button { max-width:100%; text-align:start; }
  .turns small { display:block; margin-bottom:4px; }
  .owner { padding-left:14px; border-left:2px solid var(--accent-400); }
  [role=alert] { color:var(--hazard); }
  [role=alert] { padding:8px 16px; max-height:100px; overflow:auto; }
  .open.phone { position:fixed; inset:0; z-index:120; height:100dvh; padding-top:env(safe-area-inset-top); padding-bottom:env(safe-area-inset-bottom); box-sizing:border-box; }
  .phone .bar { padding:6px 10px; gap:6px; }
  .phone .bar span { font-size:13px; }
  .phone .state { order:1; flex-basis:100%; }
  .phone .heading strong { margin-right:auto; }
  .phone button { min-height:42px; padding:6px 10px; }
  .phone .panels { display:block; overflow:auto; }
  .phone .brief,.phone .chat { padding:14px; }
  .phone .turns { overflow:visible; }
</style>
