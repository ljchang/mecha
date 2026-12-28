<script>
  import { apiFetch as fetch } from './api.js';
  import { tick, untrack } from 'svelte';
  import { lastPressed, heldProblem, passkeyProblem, passkeyOptions, passkeyAnswer, keyAct, modeLine, placeOn, siteLine, stepLine, stepsLabel } from './browser-view.js';

  // One browse: the page while it runs, with the controls, and its steps
  // afterwards. Every word and picture is a web page's, shown as text and as
  // an image and never as markup.
  let { run, ended = () => {} } = $props();
  const base = $derived(`/api/browser-runs/${encodeURIComponent(run.id)}`);

  let gone = $state(false);
  let hidden = $state(false);
  let view = $state(null);
  let problem = $state('');
  let typed = $state('');
  let steps = $state(null);
  let open = $state(false);
  const live = $derived(run.running && !gone && !run.site);
  const yours = $derived(view?.mode === 'yours');

  // One request at a time, in the order they were made: an older picture
  // never lands over a newer one, and typing arrives as it was typed.
  let line = Promise.resolve();
  function ask(request) {
    const at = `${base}/live`;
    line = line.then(async () => {
      if (gone) return;
      try {
        const res = request
          ? await fetch(at, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(request) })
          : await fetch(at);
        if (res.status === 410 || res.status === 404) {
          gone = true;
          view = null;
          ended();
          return;
        }
        // Not listening yet: the next look asks again, with nothing to say.
        if (res.status === 503 && !request) return;
        if (!res.ok) throw new Error();
        const next = await res.json();
        view = { ...next, picture: next.picture ?? view?.picture };
        if (request || !next.refused) problem = next.refused ?? (request ? '' : problem);
      } catch {
        problem = 'The browser could not be reached. Trying again.';
      }
    });
    return line;
  }
  const act = (...acts) => ask({ op: 'act', acts });

  $effect(() => {
    if (!live || hidden) return;
    const wait = yours ? 400 : 1200;
    let timer;
    let stopped = false;
    const next = async () => {
      if (document.visibilityState === 'visible') await ask();
      if (!stopped) timer = setTimeout(next, wait);
    };
    next();
    return () => { stopped = true; clearTimeout(timer); };
  });

  function click(e) {
    const at = yours && placeOn(e.currentTarget.getBoundingClientRect(), e.clientX, e.clientY);
    if (at) act({ kind: 'click', ...at });
  }
  function key(e) {
    const press = yours && keyAct(e);
    if (!press) return;
    e.preventDefault();
    act(press);
  }
  const scroll = (dy) => act({ kind: 'scroll', x: 0.5, y: 0.5, dy });
  function type(e) {
    e.preventDefault();
    if (typed) act({ kind: 'text', text: typed });
    typed = '';
  }

  let card = $state(null);
  let notice = $state('');
  let issue = $state('');
  let busy = $state(false);
  let heading = $state();
  let status = $state();
  let session = $state.raw();
  // Whether the request runs past its box, so that no field is approved unseen.
  let contents = $state();
  let hiddenPart = $state(false);
  const measure = () => { hiddenPart = !!contents && contents.scrollHeight > contents.clientHeight + 1; };
  $effect(() => {
    if (!contents) return;
    const watch = new ResizeObserver(measure);
    watch.observe(contents);
    return () => watch.disconnect();
  });
  const waiting = $derived(run.site && run.running && run.waiting ? [run.id, run.steps].join('/') : '');

  async function loadQuestion(signal) {
    try {
      const res = await fetch(base + '/held', { signal, cache: 'no-store' });
      if (!res.ok) throw new Error(heldProblem(res.status));
      const shown = await res.json();
      if (signal.aborted) return;
      card = shown;
      const timer = setTimeout(() => {
        if (card?.question === shown.question) {
          issue = 'The time ran out.';
          card = null;
          session?.abort();
        }
      }, shown.seconds * 1000);
      signal.addEventListener('abort', () => clearTimeout(timer), { once: true });
      await tick();
      if (!signal.aborted) heading?.focus();
    } catch (e) {
      if (!signal.aborted) issue = e.message || heldProblem();
    }
  }

  $effect(() => {
    const active = waiting;
    if (!active) return;
    const controller = new AbortController();
    session = controller;
    notice = issue = '';
    busy = false;
    untrack(() => { readSteps(); loadQuestion(controller.signal); });
    return () => {
      controller.abort();
      if (card && !notice && !issue) issue = heldProblem(410);
      card = null;
    };
  });

  async function decide(offer) {
    if (busy || !card) return;
    busy = true;
    issue = '';
    const signal = session.signal;
    try {
      let answer = { refuse: card.question };
      if (offer) {
        // A browser has no passkeys on a page that is not served over HTTPS.
        if (!navigator.credentials) throw new DOMException('', 'SecurityError');
        const key = await navigator.credentials.get({ signal, publicKey: passkeyOptions(offer) });
        answer = passkeyAnswer(offer.challenge, key);
      }
      const res = await fetch(base + '/held', { method: 'POST', signal, cache: 'no-store',
        headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(answer) });
      if (signal.aborted) return;
      if (!res.ok) {
        issue = heldProblem(res.status);
        card = null;
      } else {
        const result = await res.json();
        if (signal.aborted) return;
        notice = result.done === 'refused' ? 'You declined this request.' : 'The vault confirmed it was ' + result.done + '.';
        card = null;
        ended();
      }
    } catch (e) {
      if (!signal.aborted) issue = passkeyProblem(e.name, offer?.host);
    } finally {
      if (!signal.aborted) {
        busy = false;
        await tick();
        status?.focus();
      }
    }
  }

  async function readSteps() {
    try {
      const res = await fetch(base);
      if (!res.ok) throw new Error();
      steps = (await res.json()).steps;
    } catch {
      steps = undefined;
    }
  }
  $effect(() => {
    // Read again as a running browse adds to them.
    if (open) { void run.steps; void run.running; readSteps(); }
  });
</script>

<section aria-label="Browser">
  {#if run.site && run.running}
    <p class="mode" role="status">{siteLine(run.site)}</p>
  {/if}
  {#if waiting && card}
    <div class="held" data-own-keys>
      <h3 tabindex="-1" bind:this={heading}>The assistant wants to send this to {card.site}</h3>
      <p>Account <bdi>{card.account}</bdi></p>
      {#if lastPressed(steps)}<p>Last pressed <bdi>{lastPressed(steps)}</bdi></p>{/if}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="contents" bind:this={contents} role="group" aria-label="What would be sent" tabindex="0">
        <div><strong>{card.method}</strong> <bdi>{card.address}</bdi></div>
        {#if card.content_type}<div>{card.content_type}</div>{/if}
        {#if card.body?.fields}
          <dl>
            {#each card.body.fields as field}
              <dt>{field[0]}</dt><dd>{field[1]}</dd>
            {/each}
          </dl>
        {:else if card.body}
          <pre>{card.body.text}</pre>
        {:else}
          <p>No body</p>
        {/if}
      </div>
      {#if hiddenPart}<p class="warn">The request is longer than this box. Scroll in it to see all of it.</p>{/if}
      {#if card.send}<button class="main" disabled={busy} onclick={() => decide(card.send)}>Send it once</button>
      {:else}<p>This request already failed. Only future requests can go through.</p>{/if}
      {#if card.allow}
        <p id={'kind-' + run.id}>{card.send ? 'Send this now and allow every matching request' : 'Allow future matching requests'}, even when you are away. <bdi>{card.kind}</bdi></p>
        <button disabled={busy} aria-describedby={'kind-' + run.id} onclick={() => decide(card.allow)}>Always allow this kind</button>
      {:else}<p>{card.cannot}</p>{/if}
      <button disabled={busy} onclick={() => decide(null)}>Don't send</button>
    </div>
  {/if}
  {#if issue}
    <p tabindex="-1" bind:this={status} class="warn" role="alert">{issue}</p>
    {#if waiting && !card && !session?.signal.aborted}
      <button onclick={() => { issue = ''; loadQuestion(session.signal); }}>Review again</button>
    {/if}
  {:else if notice}
    <p tabindex="-1" bind:this={status} role="status">{notice}</p>
  {:else if waiting && !card}<p role="status">Getting the request from the vault…</p>{/if}
  {#if live}
    <p class="mode" role="status">{modeLine(view?.mode)}</p>
    {#if !hidden}
      {#if view?.address}<p class="address">{view.address}</p>{/if}
      {#if view?.picture}
        <button class="screen" class:yours disabled={!yours} onclick={click} onkeydown={key} aria-label={yours ? 'The page. Click or type to use it.' : 'The page the assistant is on'}>
          <img src={`data:image/jpeg;base64,${view.picture}`} alt="" draggable="false" />
        </button>
      {:else if view}
        <p>No page is open yet.</p>
      {/if}
    {/if}
    {#if yours}
      <p class="warn">Do not sign in or type anything private here. The assistant sees this page when you hand it back.</p>
      <form onsubmit={type}>
        <input bind:value={typed} maxlength="2000" autocomplete="off" aria-label="Text to type on the page" placeholder="Text to type on the page" />
        <button>Type</button>
      </form>
      <div class="row">
        <button onclick={() => act({ kind: 'key', key: 'Enter' })}>Enter</button>
        <button onclick={() => act({ kind: 'key', key: 'Tab' })}>Tab</button>
        <button onclick={() => act({ kind: 'key', key: 'Backspace' })}>Delete</button>
        <button onclick={() => scroll(-500)}>Scroll up</button>
        <button onclick={() => scroll(500)}>Scroll down</button>
        <button onclick={() => act({ kind: 'back' })}>Back a page</button>
      </div>
    {/if}
    <div class="row">
      {#if yours}
        <button class="main" onclick={() => ask({ op: 'resume' })}>Hand back</button>
      {:else if view}
        {#if view.mode === 'paused'}
          <button class="main" onclick={() => ask({ op: 'resume' })}>Resume</button>
        {:else}
          <button onclick={() => ask({ op: 'pause' })}>Pause</button>
        {/if}
        <!-- Not before a page is open: there is nothing to use, and the
             assistant would wait to open one until it was handed back. -->
        {#if view.address}<button onclick={() => { hidden = false; ask({ op: 'take' }); }}>Take the controls</button>{/if}
      {/if}
      {#if !yours}<button onclick={() => (hidden = !hidden)}>{hidden ? 'Show the browser' : 'Hide the browser'}</button>{/if}
    </div>
    {#if problem}<p class="warn" role="alert">{problem}</p>{/if}
  {/if}
  {#if run.steps}
    <button class="toggle" aria-expanded={open} onclick={() => (open = !open)}>{open ? 'Hide' : 'Show'} {stepsLabel(run)}</button>
  {/if}
  {#if open && steps === undefined}<p class="warn" role="alert">The steps could not be read.</p>{/if}
  {#if open && steps}
    <ol>
      {#each steps as step (step.n)}
        <li class:failed={step.error}>
          <span>{stepLine(step)}</span>
          {#if step.address}<span class="address">{step.address}</span>{/if}
          {#if step.error}<span class="warn">{step.error}</span>{/if}
          {#if step.shot}
            <details open={!!step.error}>
              <summary>The page after it</summary>
              <img src={`${base}/steps/${step.n}/picture`} alt={`The page after step ${step.n}`} loading="lazy" />
            </details>
          {/if}
        </li>
      {/each}
    </ol>
  {/if}
</section>

<style>
  section { display: flex; flex-direction: column; gap: 8px; overflow-wrap: anywhere; min-width: 0; }
  p, li { margin: 0; font-size: 12.5px; color: var(--text-muted); line-height: 1.5; }
  .held { display: flex; flex-direction: column; gap: 10px; padding: 12px; border: 1px solid var(--accent-400); border-radius: var(--radius-chip); min-width: 0; }
  .held h3 { font-size: 15px; margin: 0; color: var(--text); }
  .held p { max-height: 22vh; overflow: auto; }
  .contents { max-height: 40vh; overflow: auto; font: 12px/1.5 var(--mono); }
  .contents pre, .contents dt, .contents dd { white-space: pre-wrap; overflow-wrap: anywhere; unicode-bidi: plaintext; }
  .contents dt { color: var(--text-muted); }
  .contents dd { margin: 0 0 6px 12px; }
  .held button { white-space: normal; min-width: 40px; }
  .address { font-family: var(--mono); font-size: 10.5px; color: var(--text-muted); }
  .warn { color: var(--hazard); }
  .row, form { display: flex; flex-wrap: wrap; gap: 6px; }
  input { flex: 1 1 180px; min-width: 0; min-height: 40px; padding: 8px 10px; font-size: 16px; color: var(--text); background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius-chip); }
  button { font-family: var(--mono); font-size: 11px; color: var(--text); background: var(--surface); border: 1px solid var(--accent-700); border-radius: var(--radius-chip); min-height: 40px; padding: 8px 12px; cursor: pointer; }
  .main { color: var(--accent-400); border-color: var(--accent-400); }
  .toggle { align-self: flex-start; }
  .screen { padding: 0; min-height: 0; max-width: 900px; overflow: hidden; line-height: 0; cursor: default; }
  .screen.yours { cursor: crosshair; border-color: var(--accent-400); }
  img { display: block; width: 100%; height: auto; }
  details img { max-width: 900px; border: 1px solid var(--accent-900); }
  ol { margin: 0; padding-left: 22px; display: flex; flex-direction: column; gap: 8px; }
  li span { display: block; }
  summary { cursor: pointer; font-family: var(--mono); font-size: 10.5px; padding: 6px 0; }
</style>
