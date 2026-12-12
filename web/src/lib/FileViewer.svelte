<script>
  // One file, shown in the page: a picture, a PDF's pages, or text. See
  // `file-view.js` for what is shown how, and why nothing is opened by the
  // browser as a document.
  //
  // A native modal dialog: while it is open the browser itself makes the
  // rest of the page inert and keeps focus inside, so nothing behind it can
  // be reached to open a second file under this one's name. One mount shows
  // one file; the pages that mount this key it on the file's address, so
  // another file is another viewer.
  import { onMount } from 'svelte';
  import { apiFetch as fetch } from './api.js';
  import { viewKind, pageScale, pageArea, MAX_VIEW_BYTES, MAX_TEXT_CHARS, MAX_PAGES } from './file-view.js';
  import { openPdf } from './pdf-pages.js';

  // `view` names the kind when the caller knows it better than the name
  // does (a picture in mail, typed by the mailbox).
  let { url, name, view = null, onclose } = $props();

  const kind = $derived(view ?? viewKind(name));
  let state = $state('loading'); // loading | shown | failed
  let why = $state('');
  let text = $state('');
  let pages = $state(0);
  let painted = $state(0);
  let sheet = $state(null);
  let column = $state(null);
  let task = null;
  let closed = false;

  async function bytesOf() {
    const res = await fetch(url);
    if (!res.ok) {
      // The server's own sentence when it gave a short one.
      const said = (await res.text().catch(() => '')).trim();
      const line = said && said.length < 200 && !said.includes('\n') ? said : '';
      throw new Error(res.status === 404 ? 'the file is no longer there' : line || `the server answered ${res.status}`);
    }
    const size = Number(res.headers.get('content-length'));
    if (size > MAX_VIEW_BYTES) throw new Error('it is too large to show here');
    const bytes = await res.arrayBuffer();
    if (bytes.byteLength > MAX_VIEW_BYTES) throw new Error('it is too large to show here');
    return bytes;
  }

  async function showPdf() {
    const opened = await openPdf(await bytesOf());
    // Closed while the file was still arriving: the cleanup has run and
    // did not have this to destroy.
    if (closed) return void opened.destroy();
    task = opened;
    const doc = await task.promise;
    if (closed) return;
    pages = doc.numPages;
    state = 'shown';
    const width = Math.max(column.clientWidth - 2, 200);
    // Every page stays painted until the viewer closes, so each one's
    // share of the canvas allowance is settled before the first.
    const area = pageArea(pages);
    for (let n = 1; n <= Math.min(pages, MAX_PAGES) && !closed; n++) {
      const page = await doc.getPage(n);
      const flat = page.getViewport({ scale: 1 });
      const viewport = page.getViewport({ scale: pageScale(flat.width, flat.height, width, window.devicePixelRatio, area) });
      const canvas = document.createElement('canvas');
      canvas.width = Math.floor(viewport.width);
      canvas.height = Math.floor(viewport.height);
      canvas.className = 'page';
      canvas.setAttribute('role', 'img');
      canvas.setAttribute('aria-label', `page ${n} of ${pages}`);
      await page.render({ canvas, canvasContext: canvas.getContext('2d'), viewport }).promise;
      if (closed) return;
      column.appendChild(canvas);
      painted = n;
      page.cleanup();
    }
  }

  async function showText() {
    const decoded = new TextDecoder('utf-8', { fatal: false }).decode(await bytesOf());
    text = decoded.length > MAX_TEXT_CHARS ? `${decoded.slice(0, MAX_TEXT_CHARS)}\n… the rest is in the download` : decoded;
    state = 'shown';
  }

  function close() {
    closed = true;
    task?.destroy?.();
    onclose?.();
  }

  // Every key ends here while the viewer is open. A modal dialog makes the
  // page behind it inert for the pointer and for focus, not for the page's
  // own window key listeners: the Outbox's would still send the draft on
  // Enter, and the mail desk's archive on `a`, under a file being read.
  // Stopping the event keeps a key's own effect (Tab, a button's Enter,
  // scrolling) and only keeps it from those listeners.
  function onkey(e) {
    e.stopPropagation();
    if (e.key === 'Escape') close();
  }

  onMount(() => {
    sheet?.showModal();
    const show = kind === 'pdf' ? showPdf : kind === 'text' ? showText : null;
    if (!show) {
      state = 'shown';
    } else {
      show().catch((e) => {
        if (closed) return;
        why = e?.name === 'PasswordException' ? 'it needs a password' : e?.message || 'it could not be read';
        // Pages already painted are not Svelte's to remove.
        column?.querySelectorAll('canvas.page').forEach((c) => c.remove());
        state = 'failed';
      });
    }
    return () => {
      closed = true;
      task?.destroy?.();
    };
  });
</script>

<svelte:window onkeydowncapture={onkey} onkeyupcapture={(e) => e.stopPropagation()} onkeypresscapture={(e) => e.stopPropagation()} />

<!-- A click on the dialog itself is a click on its backdrop: the frame
     inside covers all of it. `cancel` is Escape and a phone's back. -->
<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
<dialog
  class="viewer"
  aria-label={name}
  bind:this={sheet}
  onclick={(e) => e.target === sheet && close()}
  oncancel={(e) => {
    e.preventDefault();
    close();
  }}
>
  <div class="frame">
    <header>
      <span class="name">{name}</span>
      {#if kind === 'pdf' && pages}<span class="count">{pages === 1 ? '1 page' : pages > MAX_PAGES ? `first ${MAX_PAGES} of ${pages} pages` : `${pages} pages`}</span>{/if}
      <a class="act" href={url} download={name}>Download</a>
      <button class="act" type="button" onclick={close} aria-label="Close">Close</button>
    </header>
    <div class="body" bind:this={column}>
      {#if state === 'failed'}
        <p class="note">This file could not be shown: {why}. The download still has it.</p>
      {:else if kind === 'image'}
        <img src={url} alt={name} onerror={() => { why = 'the picture did not load'; state = 'failed'; }} />
      {:else if kind === 'text'}
        {#if state === 'loading'}<p class="note">Reading…</p>{:else}<pre>{text}</pre>{/if}
      {:else if kind === 'pdf'}
        {#if state === 'loading'}<p class="note">Reading…</p>{:else if painted < Math.min(pages, MAX_PAGES)}<p class="note progress">page {painted + 1}…</p>{/if}
      {:else}
        <p class="note">There is no preview for this kind of file. Download it to open it.</p>
      {/if}
    </div>
  </div>
</dialog>

<style>
  .viewer {
    width: min(920px, calc(100% - 24px));
    height: calc(100% - max(12px, env(safe-area-inset-top)) - max(12px, env(safe-area-inset-bottom)));
    max-width: none;
    max-height: none;
    margin: auto;
    padding: 0;
    color: inherit;
    background: var(--bg);
    border: 1px solid var(--accent-900);
    border-radius: 10px;
    overflow: hidden;
    outline: none;
  }
  .viewer::backdrop {
    background: rgba(8, 9, 16, 0.78);
  }
  .frame {
    display: flex;
    flex-direction: column;
    width: 100%;
    height: 100%;
  }
  header {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--accent-900);
    font-family: var(--mono);
    font-size: 12px;
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .count {
    opacity: 0.7;
    white-space: nowrap;
  }
  .act {
    font: inherit;
    color: var(--accent-400);
    background: none;
    border: 1px solid var(--accent-900);
    border-radius: var(--radius-chip);
    padding: 4px 10px;
    text-decoration: none;
    cursor: pointer;
    white-space: nowrap;
  }
  .act:hover {
    border-color: var(--accent-400);
  }
  .body {
    flex: 1;
    overflow: auto;
    padding: 12px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 12px;
  }
  .body :global(canvas.page) {
    width: 100%;
    height: auto;
    background: #fff;
    border-radius: 2px;
  }
  .progress {
    order: 1;
  }
  img {
    max-width: 100%;
    height: auto;
  }
  pre {
    align-self: stretch;
    margin: 0;
    font-family: var(--mono);
    font-size: 12px;
    line-height: 1.5;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .note {
    font-size: 13px;
    opacity: 0.8;
  }
</style>
