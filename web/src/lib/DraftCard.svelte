<script module>
  export { hazardGlyph, kindGlyph };

  // One thread read at a time, across every card on the page. The outbox
  // shows one card; a chat shows one for each draft it staged, and each
  // read is a `mecha mail show` subprocess and a provider round trip
  // (review of #1114).
  let turn = Promise.resolve();
  const inTurn = (job) => (turn = turn.then(job, job));
</script>

<script>
  import { onMount, untrack } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import { apiFetch as fetch } from './api.js';
  import { features } from './features.svelte.js';
  import { isShown } from './features.js';
  import MailBody from './MailBody.svelte';
  import FileViewer from './FileViewer.svelte';
  import ReplyRecipients from './ReplyRecipients.svelte';
  import { pickRefusal, read as readFile } from './compose-files.js';
  import { readAsks } from './asks.js';
  import { openTaskCard } from './question-resume.js';
  import { reviewTask, fillRequest, draftCard, discardRequest, editRequest, attachRequest, reconcileRequest } from './draft-card.js';
  import {
    eventFields, eventArgs, inclusiveEnd, whenLabel, eventZone, ago, localZone, unreadableAccounts,
    unreadableNote, threadOf, toolSuffix, heldFiles, msgWhen, REJECT_REASONS,
    liveThread, sinceDrafted, shouldReread, demotionLine, withNotes, editedLabel,
  } from './outbox-view.js';

  // Each draft is shown as the thing it is. A mail reads as a mail (headers,
  // then the letter, rendered); an event reads as a time, a place, a calendar
  // and who gets invited, and edits as fields — a start time or a calendar is
  // not prose, and JSON in a terminal was the only way to change one.
  //
  // Mount keyed by detail.id. A new draft must start with its own editor,
  // disclosures, recipients and errors, even in the same place on screen.
  // detail is the whole /api/outbox/{id} read. onchange gives the page a
  // fresh read or a decision, with any note that belongs beside it.
  // onhold lets the outbox delay the very send the card would make here.
  // Its desk supplies the back button, key hints and the error from a held
  // send. Chat adds onlater and its footnote.
  // live is the page's one map of thread reads, by draft id. It outlives
  // a card, so a draft folded and opened again is not read again at once.
  // onwrite tells the page a write to this draft is about to be sent, so
  // a page that keeps a copy can drop it whatever the answer is.
  let { detail, onchange, onhold, desk, live: threads, onwrite, onlater, footnote, active = true, ask } = $props();
  const mailOn = $derived(isShown(features.rows, 'mail'));
  const wide = $derived(desk?.wide);
  const id = untrack(() => detail.id);
  let alive = true;
  let task = $state(null);
  let busy = $state(false);
  let failure = $state(null);
  let notice = $state('');
  let stale = $state(''); // why the stored copy could not be read after a write
  // `||`, not `??`: a write empties `failure` to '', and the page's own
  // error (a reread that failed) must still show under it (review of #1114).
  const error = $derived(withNotes(failure || desk?.error || '', stale).trim());

  // Who the open reply goes to, as `ReplyRecipients` read it. A reply is
  // sent from here only with the list this card showed: that one, or the
  // one the owner saved on the draft.
  // The read is kept with the draft it was made for: the next draft opens
  // in the same place, and must not be sendable on the last one's list.
  let heldRead = $state(null);
  // Bumped by a send that failed, for the draft that failed and no
  // other. The outbox reopens it, which reads the list again by itself.
  // In chat it stays mounted, so it needs to be asked to read again.
  let heldStamp = $state(0);
  const heldNow = $derived(heldRead?.id === id ? heldRead.read : null);
  let accepted = $state([]);
  let values = $state({});
  async function fillOne(name) {
    await act(fillRequest(detail, name, values[name]));
    await reload();
  }
  const {
    blanks, extras, missing, unattached, warning, warningText, kind, asEvent, args, mailHeaders, restHeaders, replyAll, failWhy, readThread,
    answered, otherSources, fromThread, replyingTo, isForward, forwarded, carried, title, invited, doc,
    unshown, exact, approveLabel, canEdit, canDiscard, send, sendRefusal, canAttach, unpinned, checkThread,
  } = $derived(draftCard(detail, heldNow, accepted));

  // What the draft pane is doing.
  let mode = $state('read'); // read | prose | event | reject
  let editDraft = $state('');
  let ev = $state(null); // the event editor's fields
  let evError = $state(null);
  let rejectReason = $state('');
  // The message a draft answers is always shown; the rest of the thread
  // and the verbatim read wait for a click.
  // With no thread to show as mail, the reads are what there is to see.
  // Only a mail draft draws its thread as messages; an event or a doc edit
  // written from a mail has no other rendering of it (found on review).
  let showSources = $state(untrack(() => !readThread));
  let showThread = $state(false); // every message of the thread, not only the one answered
  let showRaw = $state(false); // the thread exactly as the drafting run read it
  let showArgs = $state(false);
  let deliveryEvidence = $state('');
  let calendars = $state(null); // null | 'loading' | 'error' | [{account, calendars}]
  let proseEl = $state(null);
  // The carried file open in the page's viewer, `{url, name}`.
  let viewing = $state(null);

  // The outbox owns the keymap. It asks the same card the buttons do,
  // including when a recipient edit has put the buttons away.
  export function reading() {
    return mode === 'read' && !heldNow?.editing && !busy;
  }
  export function shortcut(verb, reason) {
    if (busy || stale) return false;
    if (verb === 'cancel' && mode !== 'read') mode = 'read';
    else if (verb === 'reject' && mode === 'reject') reject(reason);
    else if (!reading()) return false;
    else if (verb === 'primary' && canDiscard) approve();
    else if (verb === 'edit' && canEdit) startEdit();
    else if ((verb === 'done' || verb === 'remove') && canDiscard) startReject();
    else return false;
    return true;
  }

  // The thread as it is now, for an unpinned reply: `mail_reply` answers the
  // newest message *when it is sent*, and a draft can sit for days. One
  // read-only `mecha mail show` per draft opened, reused for two minutes.
  const live = untrack(() => threads ?? new SvelteMap());
  async function checkLive(d) {
    if (!mailOn || !checkThread || !shouldReread(live.get(id))) return;
    const account = d.args.account ?? threadOf(d.sources)?.account;
    if (!account) return;
    // Marked before the wait for a turn, so a second check does not queue
    // a second read of the same draft.
    live.set(id, { status: 'loading', at: Date.now() });
    await inTurn(async () => {
      // The card went away while it waited: read nothing, and leave no
      // "loading" behind for the next card of this draft to trust.
      if (!alive || !mailOn) {
        live.delete(id);
        return;
      }
      try {
        const q = new URLSearchParams({ thread: d.args.thread_id, account });
        const res = await fetch(`/api/mail/read?${q}`);
        if (!res.ok) throw new Error((await res.text()).trim());
        live.set(id, { status: 'ok', thread: liveThread(await res.text(), account), at: Date.now() });
      } catch {
        live.set(id, { status: 'error', at: Date.now() });
      }
    });
  }
  // Only for a draft that stays selected: `show` runs on every j/k, held
  // keys included, and each reread is a `mecha mail show` subprocess and a
  // provider round-trip (review of #275).
  const LIVE_SETTLE_MS = 300;
  onMount(() => {
    if (doc && ask) task = reviewTask([ask], id);
    else if (doc) readAsks().then(list => {
      if (alive) task = reviewTask(list.items, id);
    }).catch(() => { /* A missing board cannot establish a task link. */ });
    return () => { alive = false; };
  });
  $effect(() => {
    if (!active) return;
    const settleTimer = setTimeout(() => checkLive(detail), LIVE_SETTLE_MS);
    // The open draft's "no new messages" is a claim about now; keep it one.
    // `shouldReread` (outbox-view.js) sets the cadence: a good read every two
    // minutes, a failed one every minute, never two in flight (review of #275).
    const timer = setInterval(() => {
      if (!document.hidden && mode === 'read') checkLive(detail);
    }, 30_000);
    return () => {
      clearInterval(timer);
      clearTimeout(settleTimer); // a reread must not fire for a page that is gone
    };
  });
  const liveNow = $derived(live.get(id));
  const since = $derived(liveNow?.status === 'ok' ? sinceDrafted(readThread, liveNow.thread) : null);

  // Capture the URL and the request together. By the end of a hold this
  // card is gone and a different list of recipients may be on screen.
  async function submit({ url, request }) {
    const res = await fetch(url, request);
    const text = await res.text();
    if (!res.ok) throw new Error(text.trim() || `the server answered ${res.status}`);
    return text;
  }

  async function reload() {
    busy = true;
    try {
      const res = await fetch(`/api/outbox/${encodeURIComponent(id)}`);
      if (!res.ok) throw new Error((await res.text()).trim() || `the server answered ${res.status}`);
      const updated = await res.json();
      onchange(updated);
      stale = '';
      mode = 'read';
    } catch (e) {
      // A write may have succeeded. Never offer to send the old copy.
      stale = `Could not reload this draft. ${e?.message ?? e}`;
    } finally {
      busy = false;
    }
  }

  /** The verb's stdout on success, null on failure (the reason in `error`). */
  async function act(action) {
    if (!action || busy || stale || !alive) return null;
    busy = true;
    failure = '';
    notice = '';
    // Whatever happens, the stored draft may have changed. A reload that
    // fails after a write that landed must not leave the page a copy from
    // before it (review of #1114).
    onwrite?.(id);
    try {
      return await submit(action);
    } catch (e) {
      failure = String(e?.message ?? e);
      return null;
    } finally {
      busy = false;
    }
  }

  // "It was sent" closes the item; "it wasn't" puts the draft back in
  // front of you, ready to send again — so it stays open rather than moving on.
  async function reconcile(outcome) {
    const draft = detail;
    if ((await act(reconcileRequest(draft, outcome, deliveryEvidence))) === null) return;
    deliveryEvidence = '';
    if (outcome === 'delivered') {
      onchange({ ...draft, status: 'sent', delivery_uncertain: false }, 'Recorded as sent.');
    } else {
      notice = draft.work?.request ? 'Recorded as not sent. Use Start on the thread to try again.' : 'Recorded as not sent — the draft can go again.';
      await reload();
    }
  }

  async function approve(note = null) {
    if (busy || stale || !alive) return;
    if (!send) {
      failure = sendRefusal;
      return;
    }
    const draft = detail;
    const action = send;
    if (onhold) {
      const held = onhold({ id, title: title || 'the draft', note, send: () => submit(action) });
      // The guard against a second click can stop even Save & send.
      // The save still went through. Show the words now on file.
      if (!held && mode !== 'read') await reload();
      return;
    }
    const text = await act(action);
    if (text !== null) {
      onchange({ ...draft, status: 'sent' }, withNotes('', note, demotionLine(text)).trim());
      return;
    }
    // The thread may be why: read who the reply goes to again.
    heldStamp += 1;
    // A release that failed may have left the store unsure whether it
    // went. Read the draft again, so the card stops offering Send if so.
    await reload();
  }

  // The reasons are one press each (1, 2, 3 at a desk); the box is for
  // anything else, so it is not focused until you click into it.
  function startReject() {
    mode = 'reject';
  }
  async function reject(reason = rejectReason) {
    // The outbox can select a neighbour before the answer comes back.
    // The decision belongs to the draft that was open at the press.
    const draft = detail;
    const text = await act(discardRequest(draft, reason));
    if (text !== null) {
      rejectReason = '';
      // A reason the harness could not attribute to you is said, never
      // swallowed: it will not be read as your correction.
      onchange({ ...draft, status: 'rejected' }, demotionLine(text));
    }
  }
  function startEdit() {
    if (!canEdit) return;
    if (asEvent) {
      ev = inclusiveEnd(eventFields(detail.args));
      evError = null;
      mode = 'event';
      if (calendars === null || calendars === 'error') loadCalendars();
    } else if (detail.body != null) {
      editDraft = detail.body ?? '';
      mode = 'prose';
      queueMicrotask(() => proseEl?.focus());
    }
  }
  function proseKey(e) {
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      saveProse(true);
    }
  }
  // `andSend`: the edit is saved, then the saved draft goes — one press for
  // the commonest review there is, "fix a word and send it".
  async function save(value, andSend) {
    if (!canEdit || (andSend && !send)) return;
    const text = await act(editRequest(detail, value));
    if (text === null || !alive) return;
    const note = demotionLine(text);
    if (andSend && send) return approve(note);
    notice = withNotes('Saved.', note);
    await reload();
  }
  function saveProse(andSend = false) {
    return save(editDraft, andSend);
  }
  function saveEvent(andSend = false) {
    const out = eventArgs(detail.args, ev);
    if (out.error) {
      evError = out.error;
      return;
    }
    return save(out.args, andSend);
  }

  // The owner's own files onto the draft in front of them, and off it: the
  // words are not touched, and the card shows the files as the outbox now
  // holds them.
  // Files change only on a draft still waiting, and not mid-edit.
  const isPending = $derived(canAttach && mode === 'read' && !stale);
  let filePicker = $state(null);
  let fileNote = $state('');
  async function addFiles(e) {
    const picked = [...(e.target.files ?? [])];
    e.target.value = '';
    if (!picked.length || !isPending || busy) return;
    fileNote = pickRefusal(heldFiles(detail.args), picked) ?? '';
    if (fileNote) return;
    busy = true;
    let files;
    try {
      files = await Promise.all(picked.map(readFile));
    } catch (err) {
      fileNote = `Could not read it: ${String(err?.message ?? err)}`;
      return;
    } finally {
      busy = false;
    }
    // Reading takes a moment: if the owner moved to another draft in it,
    // these files were not picked for that one.
    if (!alive || !isPending) return;
    const text = await act(attachRequest(detail, files));
    if (text === null) return;
    const note = demotionLine(text);
    notice = withNotes(picked.length === 1 ? 'Attached.' : `Attached ${picked.length} files.`, note);
    await reload();
  }
  async function removeFile(name) {
    fileNote = '';
    const text = await act(attachRequest(detail, name));
    if (text === null) return;
    notice = withNotes(`Removed ${name}.`, demotionLine(text));
    await reload();
  }

  async function loadCalendars() {
    if (!mailOn) return;
    calendars = 'loading';
    try {
      const res = await fetch('/api/mail/calendars');
      if (!res.ok) throw new Error((await res.text()).trim());
      const data = await res.json();
      calendars = Array.isArray(data) ? data : [];
    } catch {
      calendars = 'error';
    }
  }
  const writable = (c) => c.can_edit ?? ['owner', 'writer'].includes(c.access_role);
  const calendarName = $derived.by(() => {
    if (!Array.isArray(calendars)) return null;
    const acct = calendars.find((a) => a.account === (args.account ?? ''));
    const id = args.calendar_id ?? 'primary';
    const c = acct?.calendars?.find((c) => c.id === id || (id === 'primary' && c.is_primary));
    return c?.name ?? null;
  });
  // The pane names the calendar an event lands on; ask once, lazily.
  $effect(() => {
    if (mailOn && asEvent && calendars === null) loadCalendars();
  });

  const calKey = (account, id) => `${account}\u0000${id}`;
  function pickCalendar(value) {
    const [account, id] = value.split('\u0000');
    ev.account = account;
    ev.calendar_id = id;
  }
  const evCalKey = $derived.by(() => {
    if (!ev) return '';
    if (!Array.isArray(calendars)) return calKey(ev.account, ev.calendar_id);
    const acct = calendars.find((a) => a.account === ev.account);
    const primary = acct?.calendars?.find((c) => c.is_primary);
    const id = ev.calendar_id === 'primary' && primary ? primary.id : ev.calendar_id;
    return calKey(ev.account, id);
  });
  const evCalListed = $derived(
    Array.isArray(calendars) && calendars.some((a) => (a.calendars ?? []).some((c) => calKey(a.account, c.id) === evCalKey)),
  );

  const monthOf = (a) => {
    const s = a?.start_time ?? '';
    if (/^\d{4}-\d{2}-\d{2}$/.test(s)) return new Date(`${s}T12:00:00Z`).toLocaleDateString('en-US', { month: 'short', timeZone: 'UTC' });
    const ms = Date.parse(s);
    return Number.isNaN(ms) ? '' : new Date(ms).toLocaleDateString('en-US', { month: 'short', timeZone: eventZone(a) });
  };
  const dayOf = (a) => {
    const s = a?.start_time ?? '';
    if (/^\d{4}-\d{2}-\d{2}$/.test(s)) return String(Number(s.slice(8, 10)));
    const ms = Date.parse(s);
    return Number.isNaN(ms) ? '' : new Date(ms).toLocaleDateString('en-US', { day: 'numeric', timeZone: eventZone(a) });
  };
</script>

{#snippet hazardGlyph(size = 13)}
  <svg viewBox="0 0 24 24" width={size} height={size} style="flex-shrink: 0" fill="none" stroke="var(--hazard)" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
    <path d="M12 4l9 16H3z" /><path d="M12 11v4M12 17.5v.5" />
  </svg>
{/snippet}

{#snippet message(m, target)}
  <!-- Third-party text: the left rule marks it, as the gutter did. -->
  <article class="msg" class:target>
    <header class="msghead">
      <span class="who">{m.name || m.address}</span>
      {#if m.name}<span class="addr">{m.address}</span>{/if}
      <span class="grow"></span>
      <span class="when">{msgWhen(m.date)}</span>
    </header>
    <div class="thirdparty">{m.body}</div>
  </article>
{/snippet}

{#snippet kindGlyph(k, size = 16)}
  <svg viewBox="0 0 24 24" width={size} height={size} fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    {#if k === 'mail'}<rect x="3" y="5" width="18" height="14" rx="2" /><path d="M3 7l9 6 9-6" />
    {:else if k === 'event'}<rect x="3" y="5" width="18" height="16" rx="2" /><path d="M3 10h18M8 3v4M16 3v4" />
    {:else if k === 'doc'}<path d="M14 3H7a2 2 0 00-2 2v14a2 2 0 002 2h10a2 2 0 002-2V8z" /><path d="M14 3v5h5M9 13h6M9 17h6" />
    {:else if k === 'poll'}<path d="M5 20V10M12 20V4M19 20v-7" />
    {:else}<circle cx="12" cy="12" r="8" /><path d="M12 8v4l3 2" />{/if}
  </svg>
{/snippet}

{#snippet editor()}
  <textarea class="prosebox" class:card={kind !== 'mail'} bind:this={proseEl} bind:value={editDraft} rows="14" onkeydown={proseKey}></textarea>
  <div class="btnrow" class:pad={kind === 'mail'}>
    {#if kind === 'mail'}
      <span class="hint grow">Markdown — **bold**, [link](https://…), lists.{#if wide} <kbd>⌘/ctrl ↵</kbd> saves and sends.{/if}</span>
    {/if}
    <button class="btn" disabled={busy} onclick={() => (mode = 'read')}>Cancel{#if wide}<kbd>esc</kbd>{/if}</button>
    <button class="btn" disabled={busy || stale} onclick={() => saveProse()}>Save</button>
    <button class="btn primary" disabled={busy || stale || !send} onclick={() => saveProse(true)}>{`Save & ${approveLabel.toLowerCase()}`}</button>
  </div>
{/snippet}

<section class="pane" class:document={!!doc} class:wide class:inline={!desk} aria-label="Draft">
  <div class="scroll">
    {#if warning}
      <!-- One line: nearly every draft carries it, and a banner on every
           draft is one nobody reads. What it asks is specific. -->
      <div class="taint">
        {@render hazardGlyph(13)}
        {#if doc}<span>{warningText}</span>
        {:else}<span><strong>Written after reading outside content.</strong> Check the recipients, links and times are yours.</span>{/if}
      </div>
    {/if}

    {#if detail.work && detail.status === 'pending'}
      {#if detail.work.request}<p role="status">Only Start can send this request.</p>{/if}
      {#each missing as address}
        <p class="check-work" role="status">This reply will miss <bdi dir="ltr">{address}</bdi> from Goes to.</p>
      {/each}
      {#each unattached as file}
        <p class="check-work" role="status">Found <bdi>{file}</bdi> but it isn’t attached.</p>
      {/each}
      {#each extras as address}
        <label class="check-work"><input type="checkbox" bind:group={accepted} value={address} disabled={busy || !!stale} />
          <span>Outside Goes to · allow <bdi dir="ltr">{address}</bdi></span>
        </label>
      {/each}
      {#each blanks as name}
        <div class="check-work">
          <label>Fill {name.replaceAll('_',' ')} <input bind:value={values[name]} disabled={busy || !!stale} /></label>
          <button class="btn" disabled={busy || !!stale || !values[name]?.trim()} onclick={() => fillOne(name)}>Fill blank</button>
        </div>
      {/each}
    {/if}
    <div class="dtop">
      {#if desk && (!wide || desk.origin)}
        <button class="backbtn" onclick={desk.back} aria-label="back">
          <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M15 6l-6 6 6 6" /></svg>
        </button>
      {/if}
      {#if !doc}<span class="kpill k-{kind}">{@render kindGlyph(kind, 13)}{detail.label}</span>{/if}
      <span class="grow"></span>
      <span class="muted mono">{doc ? 'Drafted' : 'staged'} {ago(detail.created_at)}{detail.edited ? ` · ${editedLabel(detail.edited, detail.edited_by)}` : ''}</span>
    </div>
    <!-- The page's heading only where the card is the page. In a chat
         or on a mail thread it sits under one. -->
    {#if title}<svelte:element this={desk ? 'h1' : 'h2'} class="title">{title}</svelte:element>{/if}

    {#if doc && task}
      <button class="tasklink" onclick={() => openTaskCard(task.task)}><bdi>{task.name}</bdi></button>
    {/if}

    <!-- The bar carries an action's error; where there is no bar, here. -->
    {#if error && (stale || detail.delivery_uncertain || mode === 'event' || mode === 'prose')}<div class="warnline">{@render hazardGlyph()}<span>{error}</span></div>{/if}

    {#if notice}<div class="hint ok" role="status">{notice}</div>{/if}
    {#if stale}<button class="btn" disabled={busy} onclick={reload}>Reload draft</button>{/if}
    {#if detail.error || detail.delivery_uncertain}
      <!-- A failed send stays pending: the draft is good, the delivery was
           not. Saying which is the difference between an item somebody
           can fix and an item that sits in the queue being clicked at. -->
      <div class="failline">
        {@render hazardGlyph()}
        <div>
          <div class="failhead">{detail.delivery_uncertain ? 'mecha could not confirm this was sent' : 'The last attempt did not send'}</div>
          {#if failWhy}<div class="failwhy">{failWhy}</div>{/if}
        </div>
      </div>
    {/if}

    {#if detail.delivery_uncertain}
      <!-- Sending again before anyone checks is how a mail goes out twice,
           so the draft cannot be sent from here until you say what the
           destination shows. Neither answer sends anything. -->
      <div class="card pad col">
        {#if detail.kind === 'publish'}
          <!-- A publish has no Sent folder: the place to look is the
               factory, where a release shows as a new version. -->
          <p class="note">Look at the bundle on the factory (<code>factory-publish list</code>, or your hangar) for a new version, then say what you found.</p>
        {:else}
          <p class="note">Look in {fromThread ?? args.account ?? 'the account'}'s Sent folder{kind === 'event' ? ' or calendar' : ''}, then say what you found.</p>
        {/if}
        {#if !detail.work?.request}
        <label class="field">What you checked
          <input bind:value={deliveryEvidence} placeholder={detail.kind === 'publish' ? 'e.g. no new version — or the version you found' : 'e.g. not in Sent — or the message id you found'} />
        </label>
        {/if}
        <div class="btnrow start">
          <button class="btn" disabled={busy || stale || (!detail.work?.request && !deliveryEvidence.trim())} onclick={() => reconcile('not-delivered')}>It wasn't sent</button>
          <button class="btn" disabled={busy || stale || (!detail.work?.request && !deliveryEvidence.trim())} onclick={() => reconcile('delivered')}>It was sent</button>
        </div>
      </div>
    {/if}

    {#if asEvent && mode === 'event' && ev}
      <!-- The event, as fields. What is saved is what Approve sends. -->
      <form class="card pad col" onsubmit={(e) => { e.preventDefault(); saveEvent(); }}>
        <label class="field">Title<input bind:value={ev.title} /></label>
        <label class="check"><input type="checkbox" bind:checked={ev.allDay} /> All day</label>
        <div class="frow">
          <label class="field">{ev.allDay ? 'First day' : 'Date'}<input type="date" bind:value={ev.date} onchange={() => { if (!ev.endDate || ev.endDate < ev.date) ev.endDate = ev.date; }} /></label>
          {#if !ev.allDay}
            <label class="field">Starts<input type="time" bind:value={ev.start} /></label>
            <label class="field">Ends<input type="time" bind:value={ev.end} /></label>
          {/if}
          <label class="field">{ev.allDay ? 'Last day' : 'End date'}<input type="date" bind:value={ev.endDate} /></label>
        </div>
        {#if !ev.allDay}<div class="hint">Times are in {ev.zone}.</div>{/if}
        <div class="field">
          <span>Calendar</span>
          {#if Array.isArray(calendars) && calendars.length}
            <select value={evCalKey} onchange={(e) => pickCalendar(e.currentTarget.value)} aria-label="Calendar">
              {#if !evCalListed}
                <option value={evCalKey}>{ev.account || 'default account'} · {ev.calendar_id}</option>
              {/if}
              {#each calendars as a}
                {#if a.error}
                  <!-- An account the provider would not list is shown as
                       unreadable, never as an account with no calendars. -->
                  <optgroup label={`${a.account} — could not be read`}>
                    <option disabled value="">{a.error}</option>
                  </optgroup>
                {:else}
                  <optgroup label={a.account}>
                    {#each (a.calendars ?? []).filter(writable) as c}
                      <option value={calKey(a.account, c.id)}>{c.name}{c.is_primary ? ' (primary)' : ''}</option>
                    {/each}
                  </optgroup>
                {/if}
              {/each}
            </select>
            {#if unreadableNote(unreadableAccounts(calendars))}
              <span class="hint warntext">{unreadableNote(unreadableAccounts(calendars))}</span>
            {/if}
          {:else}
            <div class="frow">
              <input bind:value={ev.account} placeholder="account" aria-label="Account" />
              <input bind:value={ev.calendar_id} placeholder="primary" aria-label="Calendar id" />
            </div>
            <span class="hint">{calendars === 'loading' ? 'reading your calendars…' : calendars === 'error' ? 'Could not list your calendars — type the account and calendar id.' : Array.isArray(calendars) ? 'No calendars were listed for any account — type the account and calendar id.' : ''}</span>
          {/if}
        </div>
        <label class="field">Location<input bind:value={ev.location} /></label>
        <label class="field">Invite — each address gets an invitation; leave it empty to keep the event on your calendar only
          <input bind:value={ev.attendees} placeholder="nobody" />
        </label>
        <label class="field">Notes<textarea rows="4" bind:value={ev.description}></textarea></label>
        {#if evError}<div class="warnline">{@render hazardGlyph()}<span>{evError}</span></div>{/if}
        <div class="btnrow">
          <button class="btn" type="button" onclick={() => (mode = 'read')}>Cancel{#if wide}<kbd>esc</kbd>{/if}</button>
          <button class="btn" type="submit" disabled={busy || stale}>Save</button>
          <button class="btn primary" type="button" disabled={busy || stale} onclick={() => saveEvent(true)}>{`Save & ${approveLabel.toLowerCase()}`}</button>
        </div>
      </form>
    {:else if asEvent}
      <div class="card event">
        <div class="cal"><span class="cm">{monthOf(args)}</span><span class="cd">{dayOf(args)}</span></div>
        <div class="evbody">
          <div class="evwhen">{whenLabel(args)}</div>
          {#if !args.all_day && eventZone(args) !== localZone()}
            <div class="muted">{whenLabel(args, localZone())} where you are</div>
          {/if}
          {#if args.location}<div class="evline"><span class="lk">where</span><span class="v">{args.location}</span></div>{/if}
          <div class="evline"><span class="lk">calendar</span><span class="v">{args.account ?? 'default account'} · {calendarName ?? (args.calendar_id && args.calendar_id !== 'primary' ? args.calendar_id : 'primary')}</span></div>
          <div class="evline">
            <span class="lk">invites</span>
            {#if invited.length}
              <span class="v">{invited.join(', ')}</span>
              <span class="chip warnchip">{invited.length === 1 ? '1 person gets' : `${invited.length} people get`} an invitation</span>
            {:else}
              <span class="v muted">nobody — on your calendar only</span>
            {/if}
          </div>
        </div>
      </div>
      {#if args.description}
        <div class="card pad"><div class="kicker">notes</div><MailBody text={args.description} compact /></div>
      {/if}
    {:else if kind === 'mail'}
      {#if replyingTo}<div class="hrow"><span class="hkey">drafted in reply to</span><span class="hval">{replyingTo}</span></div>{/if}
      <ReplyRecipients
        draft={detail}
        disabled={busy || stale || mode !== 'read'}
        stamp={heldStamp}
        onread={(read, id) => (heldRead = { id, read })}
        onsaved={(updated) => { failure = ''; notice = ''; onchange(updated); }}
      />
      {#if readThread}
        <section class="answering" aria-label="What this answers">
          <!-- Only a verified split may say who a reply goes back to: a
               body can forge a header, and a staged reply names no one
               else. Unverified, it is what the run read, newest last. -->
          <div class="kicker">{isForward ? (answered ? 'Forwarding' : 'The thread it read') : toolSuffix(detail.tool) !== 'mail_reply' ? 'Written from' : readThread.verified || since?.grew ? 'Replying to' : 'The thread it read'}</div>
          {#if checkThread}
            <!-- The draft answers the newest message *the run read*; the
                 reply goes to the newest one when it is sent, and a draft
                 can wait days (review of #272). The thread is reread when
                 the draft opens — a verified live read, so the page can
                 say who. A reply pinned by message_id has a fixed target. -->
            {#if since?.grew}
              <div class="newmail" role="status">
                {@render hazardGlyph()}
                <span><strong>{since.grew} new {since.grew === 1 ? 'message' : 'messages'} since this was drafted.</strong>
                  The draft was written before {since.grew === 1 ? 'it' : 'them'}. The newest message is from {since.newest.name || since.newest.address}.</span>
              </div>
              {#if since.added}
                {#each since.added as m}{@render message(m, m === since.newest)}{/each}
              {:else}
                {@render message(since.newest, true)}
              {/if}
              <div class="kicker">what the draft was written to</div>
            {:else if since}
              <div class="hint ok">✓ No new messages since this was drafted — checked {ago(new Date(liveNow.at).toISOString())}.</div>
            {:else if liveNow?.status === 'loading'}
              <div class="hint">Checking the thread for new messages…</div>
            {:else if readThread.verified}
              <!-- A reread that failed, or came back unverifiable, is not a
                   reread that found nothing: say which (review of #275). -->
              <div class="hint">The newest message when this was drafted. If anyone has written since, the reply goes to them instead{liveNow?.status === 'error' ? " — the thread couldn't be reread just now" : liveNow?.status === 'ok' ? " — the thread was reread, but mecha couldn't confirm what is new in it" : ''}.</div>
            {/if}
          {/if}
          {#if !readThread.verified}
            <!-- An unproven split is not drawn as messages: a parsed header
                 in bold is a sender the page vouches for, and a forged one
                 would be styled exactly like a real one (review of #272).
                 The read is shown as it was read, headers as plain text. -->
            <div class="hint warntext">
              {readThread.clipped
                ? "The run's read of this thread was cut short, so newer messages may be missing."
                : "mecha can't confirm where each message in this read starts, so it's shown exactly as read."}
              {#if checkThread}The reply goes to the newest message in the real thread.{/if}
            </div>
            <div class="source-head">{readThread.source.heading}</div>
            <div class="quoted"><span class="gutter"></span><div class="qtext">{readThread.source.text}</div></div>
          {/if}
          {#if readThread.verified && showThread}
            {#each readThread.messages as m}{@render message(m, m === answered)}{/each}
          {:else if readThread.verified && answered}
            {@render message(answered, false)}
          {:else if readThread.verified && isForward}
            <div class="muted">mecha can't tell from this read which message the forward sends — show the thread to see what it did read. The send itself takes the message its files come from.</div>
          {:else if readThread.verified}
            <div class="muted">The message this replies to is not in the thread the run read — show the thread to see what it did read.</div>
          {/if}
          <div class="answerlinks">
            {#if readThread.verified && readThread.messages.length > 1}
              <button class="linkish" onclick={() => (showThread = !showThread)}>{showThread ? 'only the message answered' : `whole thread · ${readThread.messages.length} messages`}</button>
            {/if}
            {#if readThread.verified}<button class="linkish" onclick={() => (showRaw = !showRaw)}>{showRaw ? 'hide' : 'exactly what the drafting run read'}</button>{/if}
          </div>
          {#if showRaw && readThread.verified}
            <div class="source-head">{readThread.source.heading}</div>
            <pre class="argdump rawread">{readThread.source.text}</pre>
          {/if}
        </section>
      {/if}
      <div class="card letter">
        {#if mailHeaders.length || fromThread || replyAll}
          <div class="lhead">
            {#if fromThread}
              <div class="hrow"><span class="hkey">from</span><span class="hval">{fromThread} <span class="muted">— the account this thread is in</span></span></div>
            {/if}
            {#each mailHeaders as [key, value]}
              <div class="hrow"><span class="hkey">{key}</span><span class="hval">{value}</span></div>
            {/each}
            {#if replyAll}<div class="hrow"><span class="hkey"></span><span class="chip warnchip">reply all — everyone on the thread gets it</span></div>{/if}
          </div>
        {/if}
        {#if mode === 'prose'}
          {@render editor()}
        {:else if detail.body}
          <div class="lbody"><MailBody text={detail.body} revealLinks /></div>
        {/if}
      </div>
      {#if forwarded}
        <!-- What a forward carries: each file by the number and name the
             send checks again, so a thread that changed since cannot swap
             one. Only files the forwarded message itself holds can go. -->
        <div class="card pad col">
          <div class="kicker">{forwarded.length ? 'forwarded with these files from the message, each checked by name when it is sent' : 'forwarded without its files'}</div>
          {#each forwarded as f}<div class="hrow"><span class="hkey">[{f.number}]</span><span class="hval">{f.name}</span></div>{/each}
        </div>
      {/if}
      {#if carried}
        <!-- Files from the chat's folder: copied and hashed when the
             draft was staged, so these are the bytes that leave, whatever
             the folder holds now. A waiting draft's file opens in the
             viewer; once the draft is sent or rejected its kept copy is
             gone (`carried::settled`), so the name is only a name. -->
        <div class="card pad col">
          <div class="kicker">{carried.length === 1 ? 'sent with this file, as it was when the draft was written' : `sent with these ${carried.length} files, as they were when the draft was written`}</div>
          {#each carried as f}<div class="hrow"><span class="hkey">{f.size}</span><span class="hval">{#if isPending}<button class="openfile" type="button" onclick={() => (viewing = { url: `/api/outbox/${encodeURIComponent(detail.id)}/file?name=${encodeURIComponent(f.name)}`, name: f.name })}>{f.name}</button>{:else}{f.name}{/if}{#if f.path && f.path !== f.name}<span class="muted"> · from {f.path}</span>{/if}{#if isPending}<button class="unfile" type="button" disabled={busy || stale} aria-label={`Remove ${f.name}`} onclick={() => removeFile(f.name)}>×</button>{/if}</span></div>{/each}
        </div>
      {/if}
      {#if isPending && unpinned}
        <p class="muted">This draft names a file that was never copied for review, so it cannot be sent as it is. Remove the <code>attachments</code> entry with <code>mecha outbox edit --json</code>, then attach the file here.</p>
      {:else if isPending}
        <!-- The owner's own files: copied into the outbox as they are
             picked, so the card above then shows what will leave. -->
        <div class="addfile">
          <button class="ghost" type="button" disabled={busy || stale} onclick={() => filePicker?.click()}>Attach files</button>
          <input type="file" multiple hidden bind:this={filePicker} onchange={addFiles} />
          {#if fileNote}<span class="muted">{fileNote}</span>{/if}
        </div>
      {/if}
      {#if restHeaders.length}
        <div class="card pad hgrid">
          {#each restHeaders as [key, value]}<div class="hrow"><span class="hkey">{key}</span><span class="hval">{value}</span></div>{/each}
        </div>
      {/if}
    {:else}
      {#if detail.loaders !== undefined && args.visibility === 'public'}
        <!-- The release's most consequential argument, marked where the
             reviewer is looking rather than left in the arguments grid. -->
        <div class="card pad"><span class="chip warnchip">public — anyone with the link reads it, and every refresh pushes new rows there unreviewed</span></div>
      {/if}
      {#if detail.preview}
        <!-- A dashboard publish is reviewed as its page with real numbers
             in it, on the preview origin — never this one — and beside
             each query it releases (LIVE-DASHBOARD-DESIGN.md §6.3, §6.5). -->
        <div class="card col">
          <div class="kicker pad">the page as it will be released — real numbers, shown only here</div>
          <iframe
            class="previewframe"
            src={detail.preview}
            title="dashboard preview"
            sandbox="allow-scripts allow-same-origin"
            referrerpolicy="no-referrer"
          ></iframe>
        </div>
      {:else if detail.loaders !== undefined}
        <!-- A dashboard publish with no preview origin: the page is not
             shown here, and the review says so rather than releasing on
             the queries alone without a word. -->
        <div class="card pad"><span class="warn">The page itself is not previewed here{#if detail.preview_unavailable}: {detail.preview_unavailable}{:else}: set <code>[web] preview_port</code> and <code>preview_origin</code> to see it with real numbers{/if}. The staged bundle opens with <code>mecha outbox show {detail.id}</code>.</span></div>
      {/if}
      {#if detail.loaders === null}
        <div class="card pad"><span class="warn">The queries this releases could not be read — check the board with <code>mecha hud list</code> before releasing.</span></div>
      {:else if detail.loaders?.length}
        <div class="card pad col">
          <div class="kicker">what each refresh will run and publish, unreviewed, after this release</div>
          {#each detail.loaders as l (l.name)}
            <div class="loader">
              <div class="hrow">
                <span class="hkey">{l.name}</span>
                <span class="hval">from {l.source}, {l.schedule}{#if l.external}<span class="chip warnchip">third-party content: published under your name as is</span>{/if}{#if l.changed_since_staged}<span class="chip warnchip">changed since staged</span>{/if}</span>
              </div>
              <pre class="query">{l.query}</pre>
              <div class="hint">{l.columns.map((c) => `${c.name} (${c.type})`).join(', ')}</div>
            </div>
          {/each}
        </div>
      {/if}
      {#if doc}
        <div class="card pad col">
          {#if doc.changes}
            <!-- Keep whitespace inside the diff exactly as supplied. -->
            <div class="diff">{#each doc.changes as part}{#if part.same != null}{part.same}{:else}{#if part.before}<del>{part.before}</del>{/if}{part.before && part.after ? ' ' : ''}{#if part.after}<ins>{part.after}</ins>{/if}{/if}{/each}</div>
            <div>Changes every match in the document. {doc.matchCase ? 'Matches case.' : 'Ignores case.'}</div>
          {:else if doc.values}
            <div>Writes cells starting at <bdi>{doc.range}</bdi>.</div>
            <div class="cells"><table><tbody>
              {#each doc.values as row}<tr>{#each row as value}<td>{value}</td>{/each}</tr>{/each}
            </tbody></table></div>
          {:else}
            <div>Adds this text at the end of the document.</div>
            {#if mode !== 'prose'}<div class="diff"><ins>{doc.text}</ins></div>{/if}
          {/if}
          {#if doc.url}<a class="openlink" href={doc.url} target="_blank" rel="noopener noreferrer">Open the document ↗</a>{/if}
        </div>
      {/if}
      {#if detail.headers?.length}
        <div class="card pad hgrid">
          {#each detail.headers as [key, value]}<div class="hrow"><span class="hkey">{key}</span><span class="hval">{value}</span></div>{/each}
        </div>
      {/if}
      {#if mode === 'prose'}
        {@render editor()}
      {:else if detail.body && doc?.text == null}
        <div class="card pad"><MailBody text={detail.body} revealLinks /></div>
      {/if}
    {/if}

    <!-- Every argument is shown somewhere (`detail_json`'s nothing-is-
         dropped property): on an event card, whatever the card itself
         does not render — a `recurrence`, a `send_updates` — lands here. -->
    {#if unshown.length}
      <div class="card pad hgrid">
        {#each unshown as [key, value]}<div class="hrow"><span class="hkey">{key}</span><span class="hval">{value}</span></div>{/each}
      </div>
    {/if}

    {#if otherSources.length}
      <div class="sources">
        <button class="disclose" onclick={() => (showSources = !showSources)} aria-expanded={showSources}>
          <span class="chev" class:open={showSources}>▸</span>
          {doc ? 'What mecha read' : readThread ? 'Other things it read' : 'What this answers'}
          {#if doc}
            <span class="muted">In their own words</span>
          {:else}
            <span class="muted mono">{otherSources.length === 1 ? (readThread ? '1 read' : 'the read it made') : `${otherSources.length} reads`} · their words, not your draft</span>
          {/if}
        </button>
        {#if showSources}
          {#each otherSources as source}
            <div class="source">
              <div class="source-head">{source.heading || toolSuffix(source.tool).replace(/_/g, ' ')}</div>
              <!-- Third-party text: the gutter marks every line. -->
              <div class="quoted"><span class="gutter"></span><div class="qtext">{source.text}</div></div>
            </div>
          {/each}
        {/if}
      </div>
    {/if}

    {#if detail.serves}
      <!-- What the drafting run's plan served when it staged this: a
           pointer from the run, the line's text from the owner's own
           charter. Approving the draft is what confirms it. -->
      <div class="serves">serves <span class="mono">{detail.serves.ref}</span>{detail.serves.text ? ` — ${detail.serves.text}` : ''}</div>
    {/if}
    <div class="provenance">
      <button class="linkish" aria-expanded={showArgs} onclick={() => (showArgs = !showArgs)}>{showArgs ? 'hide' : 'show'} the exact arguments</button>
      {#if !doc}<span>· {detail.tool}{detail.session_id ? ` · session ${detail.session_id}` : ''}</span>{/if}
    </div>
    {#if showArgs}<pre class="argdump">{exact}</pre>{/if}
  </div>

  {#if canDiscard && !stale && mode !== 'event' && mode !== 'prose'}
    <div class="bar">
      {#if error}
        <!-- At the button that was pressed: a failure reported at the top
             of a scrolled pane looked like the button doing nothing. -->
        <div class="barerr" role="alert">{@render hazardGlyph()}<span>{error}</span></div>
      {/if}
      {#if mode === 'reject'}
        <div class="rejectbox">
          <div class="reasons">
            {#each REJECT_REASONS as reason, i}
              <button class="btn reason" disabled={busy || stale} onclick={() => reject(reason)}>{reason}{#if wide}<kbd>{i + 1}</kbd>{/if}</button>
            {/each}
          </div>
          <form class="rejectrow" onsubmit={(e) => { e.preventDefault(); reject(); }}>
            <input bind:value={rejectReason} placeholder="Or say why" aria-label="Reason" />
            <button class="btn" type="button" onclick={() => (mode = 'read')}>Cancel{#if wide}<kbd>esc</kbd>{/if}</button>
            <button class="btn danger" type="submit" disabled={busy || !rejectReason.trim()}>Discard</button>
          </form>
        </div>
      {:else if mode === 'read'}
        {#if onlater}<button class="btn" disabled={busy} onclick={onlater}>Later</button>{/if}
        <button class="btn primary big" disabled={busy || stale || !send} onclick={() => approve()}>
          {busy ? 'working…' : approveLabel}{#if wide}<kbd>↵</kbd>{/if}
        </button>
        {#if !doc || canEdit}<button class="btn" disabled={busy || !canEdit} onclick={startEdit}>Edit{#if wide}<kbd>e</kbd>{/if}</button>{/if}
        <button class="btn" disabled={busy} onclick={startReject}>Discard…{#if wide}<kbd>a</kbd>{/if}</button>
      {/if}
    </div>
  {/if}
  {#if mode === 'read' && canDiscard}{@render footnote?.()}{/if}
</section>

{#if viewing}
  <!-- Keyed: another file is another viewer, never this one re-labelled. -->
  {#key viewing.url}
    <FileViewer url={viewing.url} name={viewing.name} onclose={() => (viewing = null)} />
  {/key}
{/if}

<style>
  .check-work { display:flex; align-items:center; flex-wrap:wrap; gap:8px; margin:10px 0; color:var(--hazard); overflow-wrap:anywhere; }
  .check-work input { font:16px var(--sans); max-width:100%; accent-color:var(--accent-400); }
  .check-work input[type=checkbox] { width:20px; height:20px; }
  .grow { flex: 1; min-width: 0; }
  .muted { color: var(--text-muted); font-size: 12px; }
  .mono { font-family: var(--mono); font-size: 11px; }
  .pad { padding: 14px 16px; }
  .col { display: flex; flex-direction: column; gap: 12px; }
  kbd { font-family: var(--mono); font-size: 10px; padding: 0 4px; border: 1px solid #3a3a4a; border-radius: 4px; color: var(--accent-400); margin-left: 8px; }
  button { font: inherit; color: inherit; cursor: pointer; }

  .k-mail { color: var(--accent-400); }
  .k-event { color: #7fc4b8; }
  .k-doc { color: #e0a458; }
  .k-poll { color: #c792ea; }
  .when { font-family: var(--mono); font-size: 11px; color: var(--text-muted); white-space: nowrap; }
  /* ---- the draft ---- */
  .pane { overflow-wrap: anywhere; flex: 1; min-width: 0; display: flex; flex-direction: column; min-height: 0; }
  .pane.inline { flex: none; border: 1px solid var(--accent-500); border-radius: var(--radius); background: var(--surface); }
  /* The Tasks tabs used to keep the top of a phone draft clear of the gear. */
  .pane:not(.inline, .wide) .scroll { padding-top: 54px; }
  .inline .scroll { flex: none; overflow: visible; }
  .inline .bar { background: none; }
  /* Third-party text, marked on every line: a heading scrolls off, a gutter
     cannot. */
  .thirdparty, .qtext { white-space: pre-wrap; font-size: 14px; line-height: 1.55; overflow-wrap: anywhere; }
  .scroll { flex: 1; overflow-y: auto; min-height: 0; padding: 14px var(--gutter) 20px; display: flex; flex-direction: column; gap: 12px; }
  .wide .scroll { padding: 22px max(28px, calc((100% - 820px) / 2)) 28px; }
  .scroll > * { flex-shrink: 0; }
  .dtop { display: flex; align-items: center; gap: 10px; }
  .backbtn { background: none; border: none; color: var(--text-muted); min-width: 40px; min-height: 40px; margin: -8px 0 -8px -12px; display: flex; align-items: center; justify-content: center; }
  .kpill { display: inline-flex; align-items: center; gap: 6px; font-size: 12px; font-weight: 600; padding: 3px 10px 3px 8px; border-radius: 999px; background: #1d1f2c; }
  .title { margin: 0; font-size: 21px; font-weight: 600; line-height: 1.3; letter-spacing: -0.01em; overflow-wrap: anywhere; }
  .card { background: var(--bg); border: 1px solid #2a2a38; border-radius: var(--radius); }
  .kicker { font-family: var(--mono); font-size: 10px; letter-spacing: 0.08em; text-transform: uppercase; color: var(--text-muted); margin-bottom: 6px; }
  .taint { display: flex; gap: 8px; align-items: baseline; font-size: 12px; line-height: 1.45; color: var(--text-muted); }
  .taint strong { color: var(--hazard); font-weight: 600; }
  .warnline { display: flex; align-items: flex-start; gap: 8px; font-size: 12px; color: var(--hazard); line-height: 1.45; }
  .failline { display: flex; gap: 10px; align-items: flex-start; padding: 10px 12px; border: 1px solid var(--hazard); border-radius: var(--radius); }
  .failhead { font-size: 13px; color: var(--hazard); }
  .failwhy { font-size: 13px; line-height: 1.45; overflow-wrap: anywhere; }
  .note { margin: 0; font-size: 13px; color: var(--text-muted); }

  .letter { overflow: hidden; }
  .lhead { padding: 12px 16px; border-bottom: 1px solid #2a2a38; display: flex; flex-direction: column; gap: 6px; background: #161826; }
  .lbody { padding: 18px 20px 22px; }
  .hgrid { display: flex; flex-direction: column; gap: 6px; }
  .hrow { display: flex; gap: 12px; font-size: 13px; }
  .unfile { margin-left: 8px; padding: 0 6px; border: 0; background: none; color: var(--text-muted); cursor: pointer; font-size: 14px; line-height: 1; }
  .unfile:hover:not(:disabled) { color: var(--text); }
  .openfile { padding: 0; border: 0; background: none; font: inherit; color: var(--accent-400); cursor: pointer; text-align: left; overflow-wrap: anywhere; }
  .openfile:hover { text-decoration: underline; }
  .addfile { display: flex; align-items: center; gap: 10px; font-size: 13px; }
  .addfile .ghost { background: none; color: inherit; border: 1px solid #2a2a38; border-radius: var(--radius-chip); padding: 5px 10px; font-size: 13px; cursor: pointer; }
  .addfile .ghost:hover { border-color: var(--accent-700); }
  .addfile .ghost:disabled { opacity: .55; cursor: default; }
  .hkey { font-family: var(--mono); font-size: 11px; color: var(--text-muted); min-width: 64px; padding-top: 1px; }
  .hval { overflow-wrap: anywhere; min-width: 0; }
  .prosebox { display: block; width: 100%; box-sizing: border-box; border: 0; background: var(--void); color: var(--text); font-family: var(--sans); font-size: 14px; line-height: 1.6; padding: 16px 20px; resize: vertical; outline: none; }
  .prosebox.card { border: 1px solid var(--accent-700); }

  .event { display: flex; gap: 18px; padding: 18px; align-items: flex-start; }
  .cal { width: 64px; flex-shrink: 0; border-radius: 10px; overflow: hidden; border: 1px solid #2a2a38; text-align: center; background: var(--void); }
  .cm { display: block; font-family: var(--mono); font-size: 11px; text-transform: uppercase; letter-spacing: 0.08em; padding: 4px 0; background: #7fc4b8; color: var(--void); font-weight: 600; }
  .cd { display: block; font-size: 26px; font-weight: 600; padding: 6px 0 8px; }
  .evbody { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 8px; }
  .evwhen { font-size: 16px; font-weight: 600; }
  .evline { display: flex; gap: 10px; align-items: baseline; flex-wrap: wrap; font-size: 13px; }
  .lk { font-family: var(--mono); font-size: 11px; color: var(--text-muted); min-width: 64px; }
  .v { overflow-wrap: anywhere; min-width: 0; }
  .chip { font-family: var(--mono); font-size: 10px; padding: 1px 7px; border-radius: 4px; }
  .warnchip { background: #3a2e1a; color: var(--hazard); }

  .frow { display: flex; gap: 10px; flex-wrap: wrap; }
  .frow > .field, .frow > input { flex: 1; min-width: 130px; }
  .field { display: flex; flex-direction: column; gap: 5px; font-size: 12px; color: var(--text-muted); }
  .field input, .field select, .field textarea, .frow input, .rejectrow input { box-sizing: border-box; padding: 8px 10px; border: 1px solid #2a2a38; border-radius: var(--radius-chip); background: var(--void); color: var(--text); font: inherit; font-size: 14px; color-scheme: dark; }
  .field input:focus, .field select:focus, .field textarea:focus, .rejectrow input:focus, .frow input:focus { outline: none; border-color: var(--accent-500); }
  .field textarea { resize: vertical; line-height: 1.5; }
  .check { display: flex; gap: 8px; align-items: center; font-size: 13px; color: var(--text); }
  .check input { accent-color: var(--accent-500); }
  .hint { font-size: 12px; color: var(--text-muted); }
  .hint.warntext { color: var(--hazard); }

  .sources { display: flex; flex-direction: column; gap: 10px; }
  .disclose { display: flex; align-items: center; gap: 8px; background: none; border: 0; padding: 4px 0; font-size: 13px; color: var(--text-muted); text-align: left; }
  .disclose:hover { color: var(--text); }
  .chev { display: inline-block; transition: transform 0.12s; font-size: 10px; }
  .chev.open { transform: rotate(90deg); }
  .source-head { font-family: var(--mono); font-size: 11px; color: var(--accent-700); margin-bottom: 6px; }
  .quoted { display: flex; gap: 12px; }
  .gutter { width: 2px; background: var(--hazard); flex-shrink: 0; border-radius: 1px; }
  .qtext { min-width: 0; flex: 1; max-height: 340px; overflow-y: auto; }
  .answering { display: flex; flex-direction: column; gap: 10px; }
  .answering .kicker { margin-bottom: 0; }
  .msg { border-left: 2px solid rgba(224, 164, 88, 0.55); padding: 2px 0 2px 14px; display: flex; flex-direction: column; gap: 8px; max-height: 360px; overflow-y: auto; }
  .msg.target { border-left-color: var(--hazard); }
  .msghead { display: flex; align-items: baseline; gap: 8px; flex-wrap: wrap; }
  .who { font-size: 14px; font-weight: 600; color: var(--text); }
  .addr { font-family: var(--mono); font-size: 11px; color: var(--text-muted); overflow-wrap: anywhere; }
  .answerlinks { display: flex; gap: 14px; flex-wrap: wrap; }
  .answerlinks .linkish { font-size: 11px; }
  .argdump.rawread { border-left: 2px solid var(--hazard); white-space: pre-wrap; overflow-wrap: anywhere; }
  .serves { font-size: 12px; color: var(--text-muted); line-height: 1.45; }
  .provenance { display: flex; gap: 6px; flex-wrap: wrap; font-family: var(--mono); font-size: 10px; color: var(--accent-700); }
  .linkish { background: none; border: 0; padding: 0; color: var(--text-muted); font-family: var(--mono); font-size: 10px; text-decoration: underline; text-underline-offset: 2px; }
  .argdump { background: var(--void); border: 1px solid #2a2a38; border-radius: var(--radius); padding: 12px; font-family: var(--mono); font-size: 11px; line-height: 1.5; overflow: auto; max-height: 260px; margin: 0; color: var(--text); }

  /* ---- the decision bar ---- */
  .bar { flex-shrink: 0; display: flex; gap: 8px; flex-wrap: wrap; align-items: center; padding: 12px var(--gutter) calc(12px + env(safe-area-inset-bottom, 0px)); border-top: 1px solid #2a2a38; background: var(--bg); }
  .wide .bar { padding: 12px max(28px, calc((100% - 820px) / 2)); }
  .btn { min-height: 40px; padding: 0 14px; display: inline-flex; align-items: center; justify-content: center; background: var(--surface); border: 1px solid #2a2a38; border-radius: var(--radius-chip); font-size: 14px; }
  .btn:hover:not(:disabled) { border-color: var(--accent-700); }
  .btn:disabled { opacity: 0.45; cursor: default; }
  .btn.primary { background: var(--accent-500); border-color: var(--accent-500); color: var(--void); font-weight: 600; }
  .btn.primary:hover:not(:disabled) { background: var(--accent-400); }
  .btn.primary kbd { color: var(--void); border-color: rgba(18, 20, 31, 0.3); }
  .btn.big { flex: 1; min-width: 200px; }
  .btn.danger { background: #d4526e; border-color: #d4526e; color: var(--void); font-weight: 600; }
  .btnrow { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; justify-content: flex-end; }
  .barerr { width: 100%; display: flex; gap: 8px; align-items: flex-start; font-size: 13px; line-height: 1.45; color: var(--hazard); overflow-wrap: anywhere; }
  .btnrow.start { justify-content: flex-start; }
  .newmail { display: flex; gap: 8px; align-items: flex-start; padding: 9px 12px; border: 1px solid var(--hazard); border-radius: var(--radius); font-size: 13px; line-height: 1.45; color: var(--text-muted); }
  .newmail strong { color: var(--hazard); font-weight: 600; }
  .hint.ok { color: #7fc4b8; }
  .rejectbox { width: 100%; display: flex; flex-direction: column; gap: 8px; }
  .reasons { display: flex; gap: 8px; flex-wrap: wrap; }
  .reason { flex: 1; min-width: 150px; }
  .rejectrow { width: 100%; display: flex; gap: 8px; flex-wrap: wrap; }
  .document .backbtn { min-width: 44px; min-height: 44px; }
  .document .btn, .document .disclose, .document .linkish { min-height: 44px; border-radius: var(--radius); }
  .document .linkish { font: inherit; font-size: 14px; }
  .document .bar > .btn:not(.big) { flex: 0 0 auto; }
  .document .bar > .btn { white-space: nowrap; padding: 0 10px; min-width: 44px; }
  .document .btnrow { gap: 5px; }
  .document .btnrow .btn { padding: 0 8px; }
  .document .bar { max-height: 55%; overflow-y: auto; }
  .diff, .tasklink { max-width: 100%; overflow-wrap: anywhere; }
  .diff, .cells { white-space: pre-wrap; line-height: 1.55; font-size: 16px; }
  .cells { overflow: auto; }
  .cells td { border: 1px solid var(--text-muted); padding: 6px; min-width: 4em; }
  .tasklink, .openlink { display: inline-flex; align-items: center; min-height: 44px; align-self: start; font-size: 15px; color: var(--accent-400); }
  .tasklink { background: none; padding: 0; border: none; text-align: left; text-decoration: underline; text-underline-offset: 3px; }
  .diff del { color: #d4526e; text-decoration: line-through; overflow-wrap: anywhere; }
  .diff ins { color: #7fc4b8; text-decoration: none; overflow-wrap: anywhere; }

  .rejectrow input { flex: 1; min-width: 220px; }
  .pad.btnrow { padding: 10px 16px 14px; }

  @media (max-width: 999px) {
    .btn { min-height: 46px; }
    .bar .btn:not(.big) { flex: 1; }
  }
  .previewframe { width: 100%; height: 70vh; border: 0; border-radius: 0 0 var(--radius, 8px) var(--radius, 8px); background: #161826; }
  .loader { display: flex; flex-direction: column; gap: 4px; padding: 6px 0; border-top: 1px solid #2a2a38; }
  .loader:first-of-type { border-top: 0; }
  .query { margin: 0; font-family: var(--mono); font-size: 12px; white-space: pre-wrap; padding: 8px 10px; border-radius: var(--radius-chip, 6px); background: var(--void); }
  .warn { color: var(--hazard); }
</style>
