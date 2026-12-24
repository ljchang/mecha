<script>
  import { progressLabel } from "./work-brief.js";
  import { pickRefusal, read as readFile, forRequest } from './compose-files.js';
  import { refreshDraftCount } from './draft-count.svelte.js';
  import { sizeLabel } from './outbox-view.js';
  import { onDestroy, untrack } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { apiFetch as fetch } from './api.js';
  import { parseThread } from './mail-thread.js';
  import WorkRow from './WorkRow.svelte';
  import ReplyAfter from './ReplyAfter.svelte';
  import { replyLabel, LANES, laneOf, sortRows, acceptVerb, keyOf, senderOf, sweepGroups, ageOf, tickedGroups, batchKeyVerb, askIsEmpty, askRefusal, askKey, isTyping } from './mail-desk.js';
  import { MailQueue, HOLD_MS, VERB_PAST, VERB_LABEL, UNSEEN, DRAFT_NOTE } from './mail-queue.svelte.js';
  import MailFiles from './MailFiles.svelte';
  import ThreadDrafts from './ThreadDrafts.svelte';
  import MailStatement from './MailStatement.svelte';
  import MailBody from './MailBody.svelte';
  import RecipientInput from './RecipientInput.svelte';
  import { recipientLine, addressList } from './recipients.js';
  import { features } from './features.svelte.js';
  import { isShown } from './features.js';
  import { offerRuleFrom } from './mail-rules-handoff.svelte.js';

  // Mail triage at a desk: lanes, a dense list and the open thread side by
  // side, driven from the keyboard. The phone keeps Mail.svelte; App.svelte
  // picks between them at 1200px (see the comment there).
  //
  // Same contract as the phone: the list is a store read, the reader is
  // `mecha mail show`'s text, every triage action is a `mecha mail …` verb through
  // /api/mail/act, and drafting verbs stage into the outbox — except a
  // schedule with no invitees, which makes a private hold directly. Only Send
  // on a draft releases it. Spam still confirms, for the phone's reason: it is the one
  // verb whose effect leaves the mailbox.
  //
  // What is new is timing. Each verb is a CLI child that starts the mail
  // provider, which is what made the phone page feel slow when every action
  // waited on it. Here a triage action takes the row off the list at once
  // and is held for a few seconds (`PendingActions`), so `z` can take it back, then
  // commits in the background. And the next threads are read ahead, so
  // moving the cursor opens a thread that is already loaded.
  //
  // Leaving the view commits anything still held (dropping it would be
  // worse), and a fresh mount starts with no memory of it: come straight
  // back and a row whose CLI child has not finished yet shows again for a
  // moment. The phone page has the same window.

  const INBOX = { id: 'inbox', label: 'Plain inbox', key: '5' };

  // The rules page (#mail/rules) and its *Make a rule from this thread*:
  // offered only while the feature is on (PANE_FEATURE sends a link home
  // otherwise). The draft carries the row's headers; nothing installs
  // until the owner presses Install there.
  let { navigate = () => {} } = $props();
  const rulesOn = $derived(isShown(features.rows, 'mail_rules'));
  // Marking a mail as a month's card statement is the vault's feature. The
  // panel is drawn only under a message with an id of its own: the reader's
  // last "message" is the thread's footer, and a panel there could name
  // nothing, or take the thread's only mark for its own.
  const invoicesOn = $derived(isShown(features.rows, 'invoices'));
  function makeRule(row) {
    offerRuleFrom(row);
    navigate('mail/rules');
  }

  let lane = $state('respond');
  let cursor = $state(0);
  let search = $state('');
  let searchEl = $state(null);
  let listEl = $state(null);
  let mode = $state('list'); // list | sweep
  let help = $state(false);
  let asking = $state(null); // { verb, label, placeholder, wantTo, required, targets }
  let askText = $state('');
  let askTo = $state('');
  let askEl = $state(null);
  let confirmSpam = $state(null); // the row awaiting a second `!`
  let composing = $state(false);
  let cTo = $state('');
  let cSubject = $state('');
  let cBody = $state('');
  let cNames = $state(new Map()); // address → the name it was picked by
  let cPrompt = $state(''); // the owner's instruction for *Write it*
  let writing = $state(false);
  let writeNote = $state('');
  let toast = $state(null); // { text, undo, note }
  let toastTimer;
  let gPrefix = 0; // timestamp of a bare `g`, for `g s`

  const selected = new SvelteSet();
  // Where a shift-click range starts: the last row clicked without shift.
  let anchor = $state(null);

  // The queue, its timing and its reads are shared with the phone page
  // (mail-queue.svelte.js); this file is the desk's layout and keymap.
  const q = new MailQueue({ say, keepKey: () => (cur ? keyOf(cur) : null) });
  q.attach({ inboxOpen: () => lane === 'inbox' });
  const rows = $derived(q.rows);
  const inbox = $derived(q.inbox);
  const inboxNote = $derived(q.inboxNote);
  const error = $derived(q.error);
  const hidden = $derived(q.hidden);
  const heldCount = $derived(q.heldCount);
  const sendingCount = $derived(q.sendingCount);
  const openRows = $derived(q.openRows);
  const laneCounts = $derived(q.laneCounts);
  const { failed, reads, load, loadInbox } = q;

  // Sweep state.
  let sweepVerb = $state('archive');
  let sweepCursor = $state(0);
  const sweepMarks = new SvelteSet(); // groups toggled; what that means is `tickedGroups`'s
  const sweepOpen = new SvelteSet();

  onDestroy(() => clearTimeout(toastTimer));

  function say(text, undo = false, note = '') {
    toast = { text, undo, note };
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (toast = null), undo ? HOLD_MS : 5000);
  }

  // ---- what is on screen ----


  const matches = (r) => {
    const needle = search.trim().toLowerCase();
    if (!needle) return true;
    return [r.subject, r.summary, r.from, r.from_name, ...(r.tags ?? [])]
      .some((f) => (f ?? '').toLowerCase().includes(needle));
  };

  const laneRows = $derived(q.laneRows(lane));
  const visible = $derived((lane === 'inbox' ? laneRows : sortRows(laneRows)).filter(matches));

  const at = $derived(Math.max(0, Math.min(cursor, visible.length - 1)));
  let replyAfter = $state(null);
  const cur = $derived(visible[at] ?? null);
  // The selection, not what the filter currently shows: typing into `/` after
  // selecting must not quietly narrow what "applies to all" applies to.
  const targets = $derived(selected.size ? laneRows.filter((r) => selected.has(keyOf(r))) : cur ? [cur] : []);
  // The reader shows the selection, not the cursor thread, whenever the two
  // differ: an action applies to what is selected, so that is what must be
  // on screen when the owner presses a key.
  const bulk = $derived(selected.size > 1 || (selected.size === 1 && !(cur && selected.has(keyOf(cur)))));
  const allSelected = $derived(visible.length > 0 && visible.every((r) => selected.has(keyOf(r))));
  const bulkAccept = $derived.by(() => {
    const c = {};
    for (const r of targets) {
      const v = acceptVerb(r);
      if (v && v !== 'spam') c[v] = (c[v] ?? 0) + 1;
    }
    return c;
  });
  const curRead = $derived(cur ? reads.get(keyOf(cur)) : null);
  $effect(() => {
    if (mode === 'list' && !bulk && cur) void q.seen(cur, curRead);
  });
  const parsed = $derived(curRead?.status === 'ok' ? parseThread(curRead.text) : null);

  // ---- read-ahead ----

  $effect(() => {
    if (mode !== 'list' || !cur) return;
    const here = cur;
    const ahead = [visible[at + 1], visible[at + 2]];
    // Depends on the cursor only; the cache writes below must not re-run it.
    untrack(() => q.readAround(here, ahead));
  });

  // Keep the cursor row in view as it moves.
  $effect(() => {
    at;
    visible.length;
    const el = listEl?.querySelector('[data-cursor="true"]');
    el?.scrollIntoView({ block: 'nearest' });
  });

  // ---- acting ----

  /** Hold one keystroke's actions; false when it was refused. */
  function hold(items, label) {
    const ok = q.hold(items, label, 'z to undo');
    if (ok) selected.clear();
    return ok;
  }

  function run(verb, extra = {}, list = targets) {
    if (!list.length) return;
    const items = list.map((row) => ({ row, verb, extra }));
    const label = list.length === 1
      ? `${VERB_PAST[verb]} · ${list[0].subject || list[0].summary}`
      : `${VERB_PAST[verb]} ${list.length} threads`;
    hold(items, label);
  }

  function accept() {
    const list = targets;
    const items = [];
    let skipped = 0;
    for (const row of list) {
      const verb = acceptVerb(row);
      if (verb && verb !== 'spam') items.push({ row, verb, extra: {} });
      else skipped++;
    }
    // Spam is never accepted in passing: it confirms, one thread at a time.
    if (list.length === 1 && acceptVerb(list[0]) === 'spam') return askSpam();
    if (!items.length) {
      say(list.length === 1 ? 'No suggestion to accept — pick an action' : 'None of these has a suggestion to accept');
      return;
    }
    const label = items.length === 1
      ? `${VERB_PAST[items[0].verb]} · ${items[0].row.subject || items[0].row.summary}`
      : `Accepted ${items.length} suggestions`;
    hold(items, skipped ? `${label} (${skipped} without one left in place)` : label);
  }

  const undo = () => q.undo();

  function ask(verb, label, placeholder, { wantTo = false, required = false } = {}) {
    if (!targets.length) return;
    // Before the owner writes a steer, not after: none of the asking verbs
    // works on a thread the store has never seen.
    if (!q.canAct(verb, targets)) {
      say(UNSEEN);
      return;
    }
    if (targets.length > 1 && (wantTo || verb === 'needs-info')) {
      say('That one works on a single thread');
      return;
    }
    // The threads are fixed now, as `askSpam` fixes its row: a click or the
    // background reload must not retarget a reply that is being written.
    asking = { verb, label, placeholder, wantTo, required, rows: [...targets] };
    askText = '';
    askTo = '';
    queueMicrotask(() => askEl?.focus());
  }

  function submitAsk() {
    const a = asking;
    if (!a) return;
    const why = askRefusal(a, askText, askTo);
    if (why) {
      say(why);
      return;
    }
    const extra = {};
    if (askText.trim()) extra.text = askText.trim();
    if (a.wantTo) extra.to = addressList(askTo);
    asking = null;
    run(a.verb, extra, a.rows);
  }

  function askSpam() {
    if (targets.length !== 1) {
      say('Spam is marked one thread at a time');
      return;
    }
    confirmSpam = targets[0];
  }

  function move(d, extend = false) {
    if (!visible.length) return;
    if (extend && cur) selected.add(keyOf(cur));
    cursor = Math.max(0, Math.min(visible.length - 1, at + d));
    if (extend && visible[cursor]) selected.add(keyOf(visible[cursor]));
  }

  /**
   * A click on a row, the way every mail client reads one: plain opens it and
   * drops the selection, ⌘/Ctrl toggles it into the selection (with the open
   * thread, so the first ⌘-click makes two), and Shift selects the range from
   * the last plain or ⌘ click.
   */
  function clickRow(e, i) {
    const row = visible[i];
    if (!row) return;
    const k = keyOf(row);
    if (e.shiftKey) {
      const from = anchor ?? at;
      const [a, b] = from < i ? [from, i] : [i, from];
      for (let j = a; j <= b; j++) if (visible[j]) selected.add(keyOf(visible[j]));
    } else if (e.metaKey || e.ctrlKey) {
      if (!selected.size && cur && i !== at) selected.add(keyOf(cur));
      selected.has(k) ? selected.delete(k) : selected.add(k);
      anchor = i;
    } else {
      selected.clear();
      anchor = i;
    }
    cursor = i;
    // An empty reply/park bar gives way to any click on a thread, its own
    // included: nothing was typed, so nothing is lost. Left open it swallowed every triage key
    // while showing a different thread's name (owner, 2026-12-11). One with
    // words in it stays, pinned to its own thread.
    if (asking && askIsEmpty(askText, askTo)) asking = null;
  }

  function toggleRow(e, i) {
    e.stopPropagation();
    const row = visible[i];
    if (!row) return;
    const k = keyOf(row);
    if (e.shiftKey && anchor !== null) {
      const [a, b] = anchor < i ? [anchor, i] : [i, anchor];
      for (let j = a; j <= b; j++) if (visible[j]) selected.add(keyOf(visible[j]));
    } else {
      selected.has(k) ? selected.delete(k) : selected.add(k);
      anchor = i;
    }
  }

  function selectAll() {
    if (allSelected) selected.clear();
    else for (const r of visible) selected.add(keyOf(r));
  }

  function pickLane(id) {
    lane = id;
    cursor = 0;
    anchor = null;
    selected.clear();
    if (id === 'inbox' && inbox === null) loadInbox();
  }

  // *Write it*: the instruction (and any draft already in the boxes) to a
  // quarantined pass that proposes a subject and body. The words land in the
  // form for the owner to read and edit; nothing stages until *Stage it*.
  async function writeDraft() {
    if (!cPrompt.trim() || writing) return;
    writing = true;
    writeNote = '';
    try {
      const res = await fetch('/api/mail/write', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ prompt: cPrompt.trim(), to: recipientLine(cTo, cNames), subject: cSubject, body: cBody }),
      });
      const text = await res.text();
      if (!res.ok) throw new Error(text.trim() || `HTTP ${res.status}`);
      const w = JSON.parse(text);
      if (w.subject) cSubject = w.subject;
      cBody = w.body;
      cPrompt = '';
      writeNote = 'Written — read it over and edit before staging.';
    } catch (e) {
      writeNote = `Could not write it: ${String(e?.message ?? e)}`;
    } finally {
      writing = false;
    }
  }

  let cFiles = $state([]);
  let cFileNote = $state('');
  let cFilePicker = $state(null);
  async function pickFiles(e) {
    const picked = [...(e.target.files ?? [])];
    e.target.value = '';
    cFileNote = pickRefusal(cFiles, picked) ?? '';
    if (cFileNote) return;
    try {
      cFiles = [...cFiles, ...(await Promise.all(picked.map(readFile)))];
    } catch (err) {
      cFileNote = `Could not read it: ${String(err?.message ?? err)}`;
    }
  }

  async function stageCompose() {
    if (!cTo.trim() || !cSubject.trim() || !cBody.trim()) return;
    try {
      const res = await fetch('/api/mail/compose', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ to: addressList(cTo), subject: cSubject.trim(), body: cBody, account: null, files: forRequest(cFiles) }),
      });
      const text = await res.text();
      if (!res.ok) throw new Error(text.trim());
      composing = false;
      cTo = cSubject = cBody = cPrompt = writeNote = '';
      cNames = new Map();
      cFiles = [];
      cFileNote = '';
      refreshDraftCount();
      say('Staged — review it in Drafts before it sends');
    } catch (e) {
      q.error = String(e?.message ?? e);
    }
  }

  // ---- sweep ----

  const SWEEP_VERBS = ['archive', 'reply', 'task', 'schedule'];
  const sweepRows = $derived(openRows.filter((r) => laneOf(r) === 'respond' || laneOf(r) === 'notify'));
  const groups = $derived(sweepGroups(sweepRows, sweepVerb));
  const sweepCounts = $derived(
    Object.fromEntries(SWEEP_VERBS.map((v) => [v, sweepRows.filter((r) => r.proposed === v).length])),
  );
  let sweepSeen = $state(new Set()); // groups on screen when the sweep opened, for `tickedGroups`
  let sweepSeenRows = $state(new Set()); // and the threads, so a late arrival cannot join a ticked group
  let sweepBodyEl = $state(null);
  const ticked = $derived(new Set(tickedGroups(groups, sweepVerb, sweepMarks, sweepSeen).map((g) => g.key)));
  // Only threads that were there when the sweep opened: the minute's reload
  // can add one to a sender group already ticked, and the owner read the
  // screen, not the reload — the count under the button must not move.
  const checkedRows = $derived(
    groups.filter((g) => ticked.has(g.key)).flatMap((g) => g.rows).filter((r) => sweepSeenRows.has(keyOf(r))),
  );
  const sweepAt = $derived(Math.max(0, Math.min(sweepCursor, groups.length - 1)));

  function openSweep() {
    // The reply/park bar and the spam confirm render only in the list, while
    // the keymap tests them first: left open, `!` would mark spam from inside
    // the sweep with the confirm off screen.
    asking = null;
    confirmSpam = null;
    mode = 'sweep';
    sweepOpen.clear();
    setSweepVerb(sweepVerb);
  }

  // Archive and task sweeps start with every group on screen ticked,
  // drafting sweeps with none; a group that arrives while the sweep is open
  // starts unticked either way (`tickedGroups`).
  function setSweepVerb(v) {
    sweepVerb = v;
    sweepCursor = 0;
    sweepMarks.clear();
    sweepSeen = new Set(sweepGroups(sweepRows, v).map((g) => g.key));
    sweepSeenRows = new Set(sweepRows.map(keyOf));
  }

  // Keep the sweep's cursor group in view, as the list keeps its row.
  $effect(() => {
    sweepAt;
    if (mode === 'sweep') sweepBodyEl?.querySelector('.group.cur')?.scrollIntoView({ block: 'nearest' });
  });

  function applySweep() {
    const n = checkedRows.length;
    if (!n) return;
    const verb = sweepVerb;
    if (hold(checkedRows.map((row) => ({ row, verb, extra: {} })), `${VERB_PAST[verb]} ${n} threads from the sweep`)) {
      mode = 'list';
    }
  }

  function toggleGroup(g) {
    if (sweepMarks.has(g.key)) sweepMarks.delete(g.key);
    else sweepMarks.add(g.key);
  }

  // ---- the keyboard ----

  function sweepKey(e) {
    const g = groups[sweepAt];
    switch (e.key) {
      case 'Escape': mode = 'list'; break;
      case 'ArrowDown': case 'j': sweepCursor = Math.min(groups.length - 1, sweepAt + 1); break;
      case 'ArrowUp': case 'k': sweepCursor = Math.max(0, sweepAt - 1); break;
      case ' ': if (g) toggleGroup(g); break;
      case 'ArrowRight': case 'l': if (g) sweepOpen.add(g.key); break;
      case 'ArrowLeft': case 'h': if (g) sweepOpen.delete(g.key); break;
      case '1': case '2': case '3': case '4':
        setSweepVerb(SWEEP_VERBS[Number(e.key) - 1]);
        break;
      case 'Enter': if (e.shiftKey) applySweep(); else return; break;
      case 'z': undo(); break;
      default: return;
    }
    e.preventDefault();
  }

  function onKey(e) {
    const t = e.target;
    // A key in a text field is the field's, and one inside a panel that
    // takes its own keys is that panel's (`isTyping`, mail-desk.js).
    const typing = isTyping(t);
    // **An empty bar that lost focus gives way before any key is read**
    // (`askKey`, mail-desk.js), as it does to a click on another thread. Here
    // and not beside the other bar keys below: ⌘A and the batch keys (⇧E,
    // ⌘E, …) are decided first and stand down while a bar is open, so an
    // empty one released any later still swallowed them (review of #989).
    if (asking && !typing && askKey(e.key, askIsEmpty(askText, askTo)) === 'release') asking = null;
    // ⌘A / Ctrl-A selects the lane rather than the page's text — the one
    // modified key the desk takes, and only outside a text field.
    if ((e.metaKey || e.ctrlKey) && !e.altKey && (e.key ?? '').toLowerCase() === 'a' && !typing && mode === 'list' && !composing && !asking && !help) {
      selectAll();
      e.preventDefault();
      return;
    }
    // **A held key acts once.** Only movement repeats: a held `s` started a
    // drafting run per repeat, and a held `a`, `d`, `t` or ⇧E walked down the
    // lane acting on every thread it passed, while `z` takes back one action
    // (found in review). Wider than keymap.js's `isHeldRepeat`, which knows
    // only the shared verbs. Before the batch keys, which repeat too.
    // Navigation keys repeat as the browser's, and so does any key with a
    // command modifier (a held ⌘R still reloads).
    if (!typing && e.repeat && !e.metaKey && !e.ctrlKey && !e.altKey && !['j', 'k', 'J', 'K', 'ArrowDown', 'ArrowUp', 'PageDown', 'PageUp', 'Home', 'End', 'Tab', ' ', 'ArrowLeft', 'ArrowRight'].includes(e.key)) {
      e.preventDefault();
      return;
    }
    // The batch keys with the selecting modifier still held — ⇧ from a range,
    // ⌘/Ctrl from a toggle (`batchKeyVerb`). Only where a triage key would
    // act at all: never in a text field, a bar, the help or the sweep.
    const held = batchKeyVerb(e.key, { shift: e.shiftKey, meta: e.metaKey, ctrl: e.ctrlKey, alt: e.altKey }, selected.size);
    if (held && !typing && mode === 'list' && !composing && !asking && !help && !confirmSpam) {
      gPrefix = 0; // as the plain path: `g` then ⇧E archives, and leaves no `g` armed
      run(held);
      e.preventDefault();
      return;
    }
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (typing) {
      if (e.key === 'Escape') {
        if (asking) asking = null;
        else if (composing) composing = false;
        else if (t === searchEl && search) search = '';
        t.blur();
        e.preventDefault();
      }
      return;
    }
    // Enter and Space on a focused control are that control's (Refresh,
    // Compose, a lane) — not a triage key aimed at the cursor thread. The
    // thread rows are buttons too, and after a click on one the keys must
    // still triage, so they are the exception.
    if ((e.key === 'Enter' || e.key === ' ') && t?.closest?.('button, a, select, label, summary') && !t.closest('.row')) return;
    if (composing) {
      if (e.key === 'Escape') composing = false;
      return;
    }
    // The reply/park bar is open but lost focus (a click in the reader):
    // keys must not act on the thread underneath it.
    if (asking) {
      // Esc or Enter, or a bar holding words (an empty one was released
      // above): the key is the bar's, never the thread's underneath, and a
      // printable one says how to leave rather than vanishing.
      const what = askKey(e.key, askIsEmpty(askText, askTo));
      if (what === 'cancel') asking = null;
      else if (what === 'focus') askEl?.focus();
      else if (what === 'refuse') say('Finish the bar first — Enter returns to it, Esc cancels it');
      if (what !== 'ignore') e.preventDefault();
      return;
    }
    if (help) {
      if (e.key === 'Escape' || e.key === '?') help = false;
      e.preventDefault();
      return;
    }
    if (confirmSpam) {
      if (e.key === '!' || e.key === 'y') {
        const row = confirmSpam;
        confirmSpam = null;
        hold([{ row, verb: 'spam', extra: {} }], `Marked spam · ${row.subject || row.summary}`);
      } else if (e.key === 'Escape' || e.key === 'n') {
        confirmSpam = null;
      }
      e.preventDefault();
      return;
    }
    if (mode === 'sweep') return sweepKey(e);

    if (Date.now() - gPrefix < 1000) {
      gPrefix = 0;
      if (e.key === 's') { openSweep(); e.preventDefault(); return; }
      if (e.key === 'i') { pickLane('inbox'); e.preventDefault(); return; }
      // Any other key is itself, as if `g` had not been pressed: `g` then `a`
      // archives rather than being dropped.
    }

    const lanes = [...LANES, INBOX];
    const byKey = lanes.find((l) => l.key === e.key);
    switch (e.key) {
      case 'ArrowDown': case 'j': move(1, e.shiftKey); break;
      case 'ArrowUp': case 'k': move(-1, e.shiftKey); break;
      case 'J': move(1, true); break;
      case 'K': move(-1, true); break;
      case 'Enter': accept(); break;
      // The shared keymap (keymap.js): `a` is done-with-it, which on mail is
      // archive. Plain `e` no longer archives — it is edit everywhere, and
      // there is nothing on a thread to edit. ⇧E / ⌘E still batch-archive
      // (`batchKeyVerb`), because ⇧A is select-all.
      case 'a': run('archive'); break;
      // ⌫ / Delete: the provider's Trash, held like every action here so
      // `z` takes it back; recoverable from Trash after that. A text field
      // never reaches this switch (`typing` returns above).
      // Not with ⇧: ⇧ is the desk's selection modifier, and the shared
      // keymap holds ⇧⌫ to be no verb (found in review of #933).
      case 'Delete': case 'Backspace': if (!e.shiftKey) run('trash'); else return; break;
      case 'd': run('dismiss'); break;
      case 't': run('task'); break;
      case 'w':
        if (bulk || !cur?.reply_line || cur.reply_owed) return;
        replyAfter?.open();
        break;
      case 'r': ask('reply', 'Steer the reply (optional) — Enter to draft', 'decline politely; ask for the deadline'); break;
      case 's': run('schedule'); break;
      case 'S': ask('schedule', 'Add to calendar — anything to change? Enter to draft', 'invite Priya too; make it 30 minutes'); break;
      case 'A': selectAll(); break;
      case 'f': ask('forward', 'Forward to, and a covering line', 'FYI — the one I mentioned', { wantTo: true }); break;
      case 'p': ask('needs-info', 'What are you waiting for?', 'their dates, before I can book', { required: true }); break;
      case '!': askSpam(); break;
      case 'x': if (cur) { const k = keyOf(cur); selected.has(k) ? selected.delete(k) : selected.add(k); anchor = at; } break;
      case 'z': undo(); break;
      case '/': searchEl?.focus(); break;
      case '?': help = true; break;
      case 'c': composing = true; break;
      case 'g': gPrefix = Date.now(); break;
      case ' ': break; // the list scrolls itself with the cursor; not the page
      case 'Escape': selected.clear(); anchor = null; search = ''; break;
      default:
        if (byKey) { pickLane(byKey.id); break; }
        return;
    }
    e.preventDefault();
  }

  $effect(() => {
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  const urgencyClass = (u) => (u === 'now' || u === 'today' || u === 'week' ? `u-${u}` : '');
  const sweepVerbLabel = { archive: 'Archive', reply: 'Draft replies', task: 'Make tasks', schedule: 'Add to calendar' };
  // The list's proposal chip: shorter than the button's label.
  const CHIP = { schedule: 'calendar', reply: 'reply' };
</script>

<div class="desk">
  <header class="top">
    <span class="brand">mail</span>
    <label class="search">
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="11" cy="11" r="7" /><path d="M20 20l-3.5-3.5" /></svg>
      <input bind:this={searchEl} bind:value={search} placeholder="Filter this lane — sender, subject, tag" aria-label="Filter" />
      <kbd>/</kbd>
    </label>
    <span class="grow"></span>
    {#if heldCount || sendingCount}
      <span class="sending">
        {#if heldCount}{heldCount} held{/if}{#if heldCount && sendingCount} · {/if}{#if sendingCount}{sendingCount} sending{/if}
      </span>
    {/if}
    <button class="ghost" onclick={() => navigate('mail/drafts')}>Drafts</button>
    {#if rulesOn}<button class="ghost" onclick={() => navigate('mail/rules')}>Rules</button>{/if}
    <button class="ghost" onclick={() => (composing = true)}>Compose <kbd>c</kbd></button>
    <button class="ghost" onclick={() => (lane === 'inbox' ? loadInbox() : load())}>Refresh</button>
  </header>

  {#if error}<div class="warn">{error}</div>{/if}

  {#if mode === 'list'}
    <div class="panes">
      <nav class="lanes" aria-label="Lanes">
        <div class="kicker">Lanes</div>
        {#each LANES as l}
          <button class="lane" class:on={lane === l.id} onclick={() => pickLane(l.id)}>
            <kbd>{l.key}</kbd><span class="grow">{l.label}</span><span class="n">{laneCounts[l.id] ?? 0}</span>
          </button>
        {/each}
        <button class="lane" class:on={lane === 'inbox'} onclick={() => pickLane('inbox')}>
          <kbd>{INBOX.key}</kbd><span class="grow">{INBOX.label}</span><span class="n">{inbox ? inbox.filter((r) => !hidden.has(keyOf(r))).length : ''}</span>
        </button>
        <span class="grow"></span>
        <button class="sweepcard" onclick={openSweep}>
          <strong>Sweep {sweepCounts.archive} suggested archives</strong>
          <span>Clear by sender group · <kbd>g</kbd> <kbd>s</kbd></span>
        </button>
      </nav>

      <section class="list" aria-label="Threads">
        <div class="listhead">
          <button
            class="check all"
            class:on={allSelected}
            class:some={selected.size > 0 && !allSelected}
            disabled={!visible.length}
            onclick={selectAll}
            aria-label={allSelected ? 'Clear the selection' : 'Select every thread in this lane'}
            title={allSelected ? 'Clear the selection' : 'Select all (⌘A)'}
          ></button>
          {#if selected.size}
            <strong>{selected.size} selected</strong>
            <span class="grow"></span>
            <button class="ghost small" onclick={() => run('archive')}>Archive</button>
            {#if lane !== 'inbox'}<button class="ghost small" onclick={() => run('dismiss')}>Dismiss</button>{/if}
            <button class="ghost small" onclick={() => { selected.clear(); anchor = null; }}>Clear <kbd>esc</kbd></button>
          {:else}
            <strong>{lane === 'inbox' ? INBOX.label : LANES.find((l) => l.id === lane)?.label}</strong>
            <span class="n">{visible.length}{search ? ' matching' : ''}</span>
            <span class="grow"></span>
            {#if visible.length > 1}<button class="linkish selall" onclick={selectAll}>Select all {visible.length}</button>{/if}
          {/if}
        </div>
        <div class="rows" bind:this={listEl}>
          {#if rows === null && lane !== 'inbox'}
            <div class="empty">reading the queue…</div>
          {:else if lane === 'inbox' && inbox === null}
            <div class="empty">reading the inbox…</div>
          {:else}
            {#each visible as r, i (keyOf(r))}
              {@const k = keyOf(r)}
              <button
                class="row"
                class:cur={i === at}
                class:sel={selected.has(k)}
                data-cursor={i === at}
                onmousedown={(e) => { if (e.shiftKey) e.preventDefault(); }}
                onclick={(e) => clickRow(e, i)}
              >
                <span class="urg {urgencyClass(r.urgency)}"></span>
                <!-- A span, not an input: a control inside a button is not
                     valid HTML. The row's own click handles ⌘ and Shift. -->
                <span
                  class="check"
                  class:on={selected.has(k)}
                  role="checkbox"
                  aria-checked={selected.has(k)}
                  aria-label="Select"
                  tabindex="-1"
                  onclick={(e) => toggleRow(e, i)}
                  onkeydown={() => {}}
                ></span>
                <span class="rowbody">
                  <span class="line1">
                    <span class="from">{senderOf(r)}</span>
                    {#if failed.has(k)}<span class="chip bad" title={failed.get(k)}>failed</span>{/if}
                    {#if r.state === 'failed'}<span class="chip bad">not classified</span>{/if}
                    {#if r.deadline}<span class="chip due">due {r.deadline}</span>{/if}
                    <span class="grow"></span>
                    <span class="age">{ageOf(r.date)}</span>
                  </span>
                  <span class="subject">{r.subject || r.summary}</span>
                  {#if r.work}<span class="owed">{progressLabel(r.work)}</span>{/if}
                  {#if r.reply_owed}<span class="owed">{replyLabel(r.reply_owed)}</span>{/if}
                  <span class="line3">
                    <span class="summary">{r.subject && r.summary !== r.subject ? r.summary : ''}</span>
                    {#if !r.reply_owed && r.proposed && r.proposed !== 'none'}
                      <span class="prop p-{r.proposed}">{i === at && !bulk ? '⏎ ' : ''}{(CHIP[r.proposed] ?? VERB_LABEL[r.proposed] ?? r.proposed).toLowerCase()}</span>
                    {/if}
                  </span>
                </span>
              </button>
            {:else}
              <div class="empty">
                {#if search}Nothing here matches “{search}”.{:else if lane === 'inbox'}{inboxNote ?? 'The inbox is empty.'}{:else}Lane clear.{/if}
              </div>
            {/each}
          {/if}
        </div>
      </section>

      <section class="reader" aria-label="Thread">
        {#if bulk}
          <div class="readscroll">
            <div class="kicker">Selection</div>
            <h1>{targets.length} thread{targets.length === 1 ? '' : 's'} selected</h1>
            <p class="bulknote">
              From {new Set(targets.map((r) => r.from)).size} sender{new Set(targets.map((r) => r.from)).size === 1 ? '' : 's'}.
              Every action below applies to all of them at once, and one <kbd>z</kbd> brings the whole batch back within {HOLD_MS / 1000} seconds.
            </p>
            <div class="bulkgrid">
              <button class="bulkbtn primary" onclick={() => run('archive')}>
                <span class="bl">Archive {targets.length}</span><span class="bs">Out of the inbox, nobody notified</span><kbd>a</kbd>
              </button>
              <!-- ⌫ acts on the selection like every key here, so the pane
                   that says "every action below applies to all of them" lists
                   it (found in review of #933). -->
              <button class="bulkbtn" onclick={() => run('trash')}>
                <span class="bl">Trash {targets.length}</span><span class="bs">Whole conversations, your replies too — recoverable from Trash</span><kbd>⌫</kbd>
              </button>
              <button class="bulkbtn" disabled={!Object.keys(bulkAccept).length} onclick={accept}>
                <span class="bl">Accept suggestions</span>
                <span class="bs">{Object.keys(bulkAccept).length ? Object.entries(bulkAccept).map(([v, n]) => `${n} ${(CHIP[v] ?? VERB_LABEL[v]).toLowerCase()}`).join(' · ') : 'None of these has one'}</span><kbd>⏎</kbd>
              </button>
              {#if lane !== 'inbox'}
                <button class="bulkbtn" onclick={() => run('dismiss')}><span class="bl">Dismiss {targets.length}</span><span class="bs">Leave them in the inbox, off this list</span><kbd>d</kbd></button>
                <button class="bulkbtn" onclick={() => run('task')}><span class="bl">Make {targets.length} tasks</span><span class="bs">One board task per thread</span><kbd>t</kbd></button>
              {/if}
            </div>
            <div class="bulklist">
              {#each targets as r (keyOf(r))}
                <div class="bulkrow">
                  <span class="from">{senderOf(r)}</span>
                  <span class="grow subj">{r.subject || r.summary}</span>
                  <span class="age">{ageOf(r.date)}</span>
                  <button class="linkish" aria-label="Remove from the selection" onclick={() => selected.delete(keyOf(r))}>✕</button>
                </div>
              {/each}
            </div>
          </div>
          <div class="actions">
            <span class="grow selnote">{targets.length} selected · <kbd>⌘</kbd>-click to add or remove · <kbd>⇧</kbd>-click for a range</span>
            <button onclick={() => { selected.clear(); anchor = null; }}><kbd>esc</kbd>Clear selection</button>
          </div>
        {:else if cur}
          <div class="readscroll">
            <h1>{cur.subject || cur.summary}</h1>
            <div class="meta">
              <span class="who">{senderOf(cur)}</span>
              {#if cur.from_name && cur.from}<span>&lt;{cur.from}&gt;</span>{/if}
              <span>· {cur.account}</span>
              {#if cur.date}<span>· {ageOf(cur.date)} ago</span>{/if}
              {#if cur.deadline}<span class="chip due">due {cur.deadline}</span>{/if}
              {#each cur.tags ?? [] as tag}<span class="chip">#{tag}</span>{/each}
              {#if rulesOn}<button class="ghost small makerule" onclick={() => makeRule(cur)}>Make a rule…</button>{/if}
            </div>
            {#key keyOf(cur)}
              {#if cur.reply_owed || cur.reply_line}<ReplyAfter row={cur} reload={q.load} desk bind:this={replyAfter} />{/if}
            {/key}
            {#if failed.has(keyOf(cur))}
              <div class="warn">The last action on this thread failed: {failed.get(keyOf(cur))}</div>
            {/if}
            {#if acceptVerb(cur)}
              <div class="suggest">
                <div class="grow">
                  <div class="kicker">Suggested</div>
                  <div><strong>{VERB_LABEL[acceptVerb(cur)]}</strong>{#if cur.subject && cur.summary && cur.summary !== cur.subject}<span>{' — '}{cur.summary}</span>{/if}</div>
                </div>
                <button class="primary" onclick={accept}>Accept <kbd>⏎</kbd></button>
              </div>
            {/if}
            <!-- Third-party text: rendered as text nodes only, never markup. -->
            {#if !curRead || curRead.status === 'loading'}
              <div class="empty">reading the thread…</div>
            {:else}
              {#key keyOf(cur)}
                <ThreadDrafts thread={cur} messages={parsed?.messages ?? []} read={curRead} live={q.draftThreads} session={q.draftSession(cur)} onSent={q.load}>
                  {#snippet children(m, mi)}
                    {#if m}
                      <article>
                        <div class="msgmeta">{m.meta}</div>
                        {#if m.subject && m.subject !== cur.subject}<div class="msgsubj">{m.subject}</div>{/if}
                        <MailBody text={m.body} />
                        <MailFiles account={cur.account} thread={cur.thread_id} id={m.id} first={mi === 0} />
                        {#if invoicesOn && m.id}<MailStatement account={cur.account} thread={cur.thread_id} id={m.id} date={cur.date} />{/if}
                      </article>
                    {:else if curRead.status === 'error'}
                      <div class="warn">Could not read this thread: {curRead.text}</div>
                    {:else}
                      <pre class="raw">{curRead.text}</pre>
                    {/if}
                  {/snippet}
                </ThreadDrafts>
              {/key}
            {/if}
          </div>

          {#if asking}
            <form class="askbar" onsubmit={(e) => { e.preventDefault(); submitAsk(); }}>
              <div class="asklabel">{asking.label} · {asking.rows.length > 1 ? `${asking.rows.length} threads` : (asking.rows[0].subject || asking.rows[0].summary)}</div>
              {#if asking.wantTo}
                <RecipientInput bind:inputEl={askEl} bind:value={askTo} placeholder="name or address, …" label="Forward to" above />
                <input bind:value={askText} placeholder={asking.placeholder} aria-label="Covering note" />
              {:else}
                <input bind:this={askEl} bind:value={askText} placeholder={asking.placeholder} aria-label={asking.label} />
              {/if}
              <button class="primary" type="submit">Go <kbd>⏎</kbd></button>
              <button class="ghost" type="button" onclick={() => (asking = null)}>Cancel <kbd>esc</kbd></button>
            </form>
          {:else if confirmSpam}
            <div class="askbar">
              <div class="asklabel">Mark “{confirmSpam.subject || confirmSpam.summary}” as spam? This trains the provider's filter.</div>
              <button class="primary" onclick={() => { const row = confirmSpam; confirmSpam = null; hold([{ row, verb: 'spam', extra: {} }], `Marked spam · ${row.subject || row.summary}`); }}>Mark spam <kbd>!</kbd></button>
              <button class="ghost" onclick={() => (confirmSpam = null)}>Cancel <kbd>esc</kbd></button>
            </div>
          {:else}
            <div class="actions">
              {#if cur.reply_owed}
              <button onclick={() => ask('reply', 'Steer the reply (optional) — Enter to draft', 'decline politely; ask for the deadline')}><kbd>r</kbd>Reply</button>
              {:else}
                <button onclick={accept} disabled={!acceptVerb(cur) && targets.length < 2}><kbd>⏎</kbd>{acceptVerb(cur) ? VERB_LABEL[acceptVerb(cur)] : 'Accept'}</button>
                <button onclick={() => run('archive')}><kbd>a</kbd>Archive</button>
                <button onclick={() => run('trash')}><kbd>⌫</kbd>Trash</button>
                <button onclick={() => ask('reply', 'Steer the reply (optional) — Enter to draft', 'decline politely; ask for the deadline')}><kbd>r</kbd>Reply</button>
                {#if cur.reply_line}<button aria-keyshortcuts="w" onclick={() => replyAfter?.open()}><kbd>w</kbd>Reply after…</button>{/if}
                <button onclick={() => run('task')}><kbd>t</kbd>Task</button>
                <button onclick={() => run('schedule')} title="Adds the thread's date and time to your calendar as a private hold, made directly; name people with ⇧S and it drafts an invitation for review instead"><kbd>s</kbd>Add to calendar</button>
                <button onclick={() => ask('forward', 'Forward to, and a covering line', 'FYI — the one I mentioned', { wantTo: true })}><kbd>f</kbd>Forward</button>
                <button onclick={() => ask('needs-info', 'What are you waiting for?', 'their dates, before I can book', { required: true })}><kbd>p</kbd>Park</button>
                <button onclick={() => run('dismiss')}><kbd>d</kbd>Dismiss</button>
                <button onclick={askSpam}><kbd>!</kbd>Spam</button>
              {/if}
            </div>
          {/if}
        {:else}
          <div class="empty">Nothing selected.</div>
        {/if}
      </section>
    </div>
    {#if cur && !bulk && curRead?.status === 'ok'}
      {#key keyOf(cur)}<WorkRow row={cur} />{/key}
    {/if}
  {:else}
    <div class="sweep">
      <div class="sweephead">
        <button class="ghost" onclick={() => (mode = 'list')}><kbd>esc</kbd> back to triage</button>
        <span class="grow"></span>
        {#each SWEEP_VERBS as v, i}
          <button class="tab" class:on={sweepVerb === v} onclick={() => setSweepVerb(v)}>
            <kbd>{i + 1}</kbd>{sweepVerbLabel[v]} <span class="n">{sweepCounts[v]}</span>
          </button>
        {/each}
      </div>
      <div class="sweepbody" bind:this={sweepBodyEl}>
        <div class="sweeptitle">
          <div class="grow">
            <h1>{sweepVerbLabel[sweepVerb]} {sweepCounts[sweepVerb]} thread{sweepCounts[sweepVerb] === 1 ? '' : 's'}?</h1>
            <p>The classifier suggested this for each one. Grouped by sender. Untick anything that deserves a look; the rest go in one keystroke, and one <kbd>z</kbd> brings the whole batch back within {HOLD_MS / 1000} seconds.</p>
          </div>
          <button class="primary" disabled={!checkedRows.length} onclick={applySweep}>{sweepVerbLabel[sweepVerb]} {checkedRows.length} checked <kbd>⇧⏎</kbd></button>
        </div>
        {#each groups as g, i (g.key)}
          <section class="group" class:cur={i === sweepAt}>
            <div class="grouphead">
              <label class="grow">
                <input type="checkbox" checked={ticked.has(g.key)} onchange={() => toggleGroup(g)} />
                <strong>{g.name}</strong>
                {#if g.name !== g.key}<span class="addr">{g.key}</span>{/if}
              </label>
              <button class="ghost small" onclick={() => (sweepOpen.has(g.key) ? sweepOpen.delete(g.key) : sweepOpen.add(g.key))}>
                {g.rows.length} {sweepOpen.has(g.key) ? '▾' : '▸'}
              </button>
            </div>
            {#each sweepOpen.has(g.key) ? g.rows : g.rows.slice(0, 2) as r (keyOf(r))}
              <div class="grouprow"><span class="grow">{r.subject || r.summary}</span><span class="age">{ageOf(r.date)}</span></div>
            {/each}
            {#if !sweepOpen.has(g.key) && g.rows.length > 2}<div class="more">+ {g.rows.length - 2} more</div>{/if}
          </section>
        {:else}
          <div class="empty">Nothing to sweep for this action.</div>
        {/each}
      </div>
    </div>
  {/if}

  <footer class="bar">
    {#if mode === 'list'}
      <span><kbd>↑↓</kbd><kbd>j</kbd><kbd>k</kbd> move</span>
      <span><kbd>⏎</kbd> accept</span>
      <span><kbd>x</kbd> select · <kbd>⇧↓</kbd> extend · <kbd>⌘A</kbd> all</span>
      <span><kbd>z</kbd> undo</span>
      <button class="linkish" onclick={() => (help = true)}><kbd>?</kbd> all keys</button>
    {:else}
      <span><kbd>↑↓</kbd> group</span>
      <span><kbd>space</kbd> tick</span>
      <span><kbd>→</kbd> open</span>
      <span><kbd>⇧⏎</kbd> apply</span>
    {/if}
    <span class="grow"></span>
    {#if toast}
      <span class="toast">
        <span class="toasttext"><span class="toastlabel">{toast.text}</span>{toast.note}</span>
        {#if toast.undo}<button class="linkish" onclick={undo}>undo <kbd>z</kbd></button>{/if}
      </span>
    {/if}
  </footer>

  {#if help}
    <div class="scrim" onclick={() => (help = false)} aria-hidden="true"></div>
    <div class="help" role="dialog" aria-label="Keyboard shortcuts">
      <div class="helphead"><h2>Keyboard shortcuts</h2><span class="grow"></span><button class="ghost" onclick={() => (help = false)}><kbd>esc</kbd> close</button></div>
      <div class="helpgrid">
        <div><div class="kicker">Move</div>
          <p><kbd>↑↓</kbd> <kbd>j</kbd> <kbd>k</kbd> previous / next</p>
          <p><kbd>1</kbd>–<kbd>6</kbd> lanes</p>
          <p><kbd>/</kbd> filter · <kbd>g</kbd> <kbd>s</kbd> sweep · <kbd>g</kbd> <kbd>i</kbd> plain inbox</p></div>
        <div><div class="kicker">Decide</div>
          <p><kbd>⏎</kbd> accept the suggestion</p>
          <p><kbd>a</kbd> archive · <kbd>⌫</kbd> trash · <kbd>d</kbd> dismiss</p>
          <p><kbd>p</kbd> park until someone replies</p>
          <p><kbd>t</kbd> make a task on the board</p>
          <p><kbd>⇧E</kbd> <kbd>⇧D</kbd> <kbd>⇧T</kbd> also work — and <kbd>⌘E</kbd> <kbd>⌘D</kbd> once more than one thread is selected</p></div>
        <div><div class="kicker">Draft and schedule</div>
          <p><kbd>r</kbd> reply · <kbd>w</kbd> reply after · <kbd>f</kbd> forward · <kbd>c</kbd> compose new</p>
          <p><kbd>s</kbd> add to calendar — a private hold, made directly</p>
          <p><kbd>⇧S</kbd> add to calendar, with instructions; naming people drafts an invitation</p></div>
        <div><div class="kicker">Batch and recover</div>
          <p><kbd>x</kbd> select · <kbd>⇧↓</kbd> <kbd>J</kbd> <kbd>K</kbd> extend</p>
          <p><kbd>⌘A</kbd> <kbd>A</kbd> select the lane · <kbd>⌘</kbd>/<kbd>⇧</kbd>-click</p>
          <p><kbd>z</kbd> undo (within {HOLD_MS / 1000}s)</p>
          <p><kbd>!</kbd> spam — confirms first</p></div>
      </div>
      <p class="helpnote">Triage actions wait {HOLD_MS / 1000} seconds so <kbd>z</kbd> can take one back. {DRAFT_NOTE} Invitations wait in Drafts. A private hold goes straight to your calendar.</p>
    </div>
  {/if}

  {#if composing}
    <div class="scrim" onclick={() => (composing = false)} aria-hidden="true"></div>
    <form class="compose" onsubmit={(e) => { e.preventDefault(); stageCompose(); }}>
      <h2>New email</h2>
      <label>To<RecipientInput bind:value={cTo} bind:names={cNames} placeholder="start typing a name or address" /></label>
      <div class="writerow">
        <input
          bind:value={cPrompt}
          placeholder={cBody.trim() ? 'Revise it — e.g. shorter, warmer, add the Thursday date' : 'Or describe it — e.g. ask Nadia for the slides by Friday'}
          aria-label="Describe the email for mecha to write"
          disabled={writing}
          onkeydown={(e) => { if (e.key === 'Enter') { e.preventDefault(); writeDraft(); } }}
        />
        <button class="ghost" type="button" disabled={!cPrompt.trim() || writing} onclick={writeDraft}>
          {writing ? 'Writing…' : cBody.trim() ? 'Revise' : 'Write it'}
        </button>
      </div>
      {#if writeNote}<p class="writenote">{writeNote}</p>{/if}
      <label>Subject<input bind:value={cSubject} disabled={writing} /></label>
      <label>Body<textarea bind:value={cBody} rows="10" disabled={writing}></textarea></label>
      <div class="cfiles">
        <button class="ghost filepick" type="button" onclick={() => cFilePicker?.click()}>Attach files</button>
        <input type="file" multiple hidden bind:this={cFilePicker} onchange={pickFiles} />
        {#each cFiles as f, i}
          <span class="cfile">{f.name} · {sizeLabel(f.size)}<button type="button" aria-label={`Remove ${f.name}`} onclick={() => (cFiles = cFiles.filter((_, j) => j !== i))}>×</button></span>
        {/each}
      </div>
      {#if cFileNote}<p class="writenote">{cFileNote}</p>{/if}
      <div class="composebar">
        <span class="grow">Staged in Drafts for review — nothing sends from here.</span>
        <button class="ghost" type="button" onclick={() => (composing = false)}>Cancel</button>
        <button class="primary" type="submit" disabled={writing || !cTo.trim() || !cSubject.trim() || !cBody.trim()}>Stage it</button>
      </div>
    </form>
  {/if}
</div>

<style>
  .owed { display: block; font-size: 13px; color: var(--accent-300); white-space: normal; overflow-wrap: anywhere; }
  .desk {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--void);
    color: var(--text);
    font-family: var(--sans);
    position: relative;
  }
  .grow { flex: 1; min-width: 0; }
  kbd {
    font-family: var(--mono);
    font-size: 11px;
    padding: 0 5px;
    min-width: 10px;
    text-align: center;
    border: 1px solid #3a3a4a;
    border-radius: 4px;
    color: var(--accent-400);
    background: none;
  }
  button { font: inherit; color: inherit; cursor: pointer; }
  button:disabled { cursor: default; opacity: 0.5; }
  .ghost { background: none; border: 1px solid #2a2a38; border-radius: var(--radius-chip); padding: 5px 10px; font-size: 13px; display: inline-flex; gap: 6px; align-items: center; }
  .ghost:hover { border-color: var(--accent-700); }
  .ghost.small { padding: 2px 8px; font-family: var(--mono); font-size: 12px; color: var(--text-muted); }
  .primary { background: var(--accent-500); color: var(--void); border: 0; border-radius: var(--radius-chip); padding: 7px 14px; font-weight: 600; font-size: 13px; display: inline-flex; gap: 8px; align-items: center; white-space: nowrap; }
  .primary kbd { color: var(--void); border-color: rgba(18, 20, 31, 0.3); }
  .primary:hover:not(:disabled) { background: var(--accent-400); }
  .linkish { background: none; border: 0; padding: 0; color: var(--text-muted); display: inline-flex; gap: 6px; align-items: center; }
  .kicker { font-family: var(--mono); font-size: 11px; letter-spacing: 0.08em; text-transform: uppercase; color: var(--accent-500); }
  .n { font-family: var(--mono); font-size: 12px; color: var(--text-muted); }
  .empty { padding: 40px 24px; text-align: center; color: var(--text-muted); font-size: 14px; }
  .warn { margin: 8px 16px; padding: 8px 12px; border: 1px solid var(--hazard); border-radius: var(--radius-chip); color: var(--hazard); font-size: 13px; }
  .chip { font-family: var(--mono); font-size: 10px; padding: 1px 6px; border: 1px solid #2a2a38; border-radius: 4px; color: var(--text-muted); white-space: nowrap; }
  .chip.due { border-color: transparent; background: #3a2e1a; color: var(--hazard); }
  .chip.bad { border-color: #d4526e; color: #d4526e; }

  .top { height: 52px; flex-shrink: 0; box-sizing: border-box; padding: 0 20px; display: flex; align-items: center; gap: 14px; border-bottom: 1px solid #2a2a38; background: var(--bg); }
  .brand { font-family: var(--mono); font-size: 13px; font-weight: 500; letter-spacing: 0.04em; color: var(--accent-400); }
  .search { display: flex; align-items: center; gap: 8px; flex: 1; max-width: 520px; height: 32px; box-sizing: border-box; padding: 0 10px; border: 1px solid #2a2a38; border-radius: var(--radius); background: var(--void); color: var(--text-muted); }
  .search input { flex: 1; background: none; border: 0; outline: none; color: var(--text); font: inherit; font-size: 13px; }
  .search:focus-within { border-color: var(--accent-500); }
  .sending { font-size: 12px; color: var(--text-muted); font-family: var(--mono); }

  .panes { flex: 1; min-height: 0; display: flex; }
  .lanes { width: 224px; flex-shrink: 0; box-sizing: border-box; padding: 14px 10px; display: flex; flex-direction: column; gap: 2px; border-right: 1px solid #2a2a38; background: var(--bg); }
  .lanes .kicker { padding: 4px 10px 8px; color: var(--text-muted); }
  .lane { display: flex; align-items: center; gap: 10px; height: 36px; padding: 0 10px; border: 0; border-radius: var(--radius-chip); background: none; font-size: 14px; color: #c9c9d3; text-align: left; }
  .lane kbd { border: 0; color: var(--text-muted); padding: 0; }
  .lane:hover { background: #1d1f2c; }
  .lane.on { background: var(--surface); color: var(--text); font-weight: 600; }
  .sweepcard { display: flex; flex-direction: column; gap: 4px; padding: 12px; border: 1px solid #3a3558; border-radius: var(--radius); background: var(--accent-900); text-align: left; }
  .sweepcard strong { font-size: 13px; color: var(--accent-300); }
  .sweepcard span { font-size: 12px; color: var(--text-muted); }

  .list { width: 520px; flex-shrink: 0; display: flex; flex-direction: column; border-right: 1px solid #2a2a38; min-height: 0; }
  .listhead { height: 44px; flex-shrink: 0; box-sizing: border-box; padding: 0 16px; display: flex; align-items: center; gap: 10px; border-bottom: 1px solid #2a2a38; font-size: 14px; }
  .selnote { font-size: 12px; color: var(--accent-400); }
  .selall { font-size: 12px; }
  .selall:hover { color: var(--accent-300); }
  .check { width: 14px; height: 14px; flex-shrink: 0; box-sizing: border-box; border: 1.5px solid #4a4a5c; border-radius: 4px; background: none; padding: 0; position: relative; align-self: flex-start; margin-top: 2px; opacity: 0.35; transition: opacity 0.1s; }
  .row:hover .check, .rows:has(.check.on) .check, .check.on, .check.all { opacity: 1; }
  .check.on { background: var(--accent-500); border-color: var(--accent-500); }
  .check.on::after { content: ''; position: absolute; left: 3.5px; top: 0.5px; width: 3px; height: 7px; border: solid var(--void); border-width: 0 2px 2px 0; transform: rotate(45deg); }
  .check.some { border-color: var(--accent-500); }
  .check.some::after { content: ''; position: absolute; left: 2px; right: 2px; top: 4.5px; height: 2px; background: var(--accent-500); }
  .check.all { align-self: center; margin: 0; cursor: pointer; }
  .check.all:disabled { opacity: 0.3; }
  .rows { flex: 1; min-height: 0; overflow-y: auto; }
  .row { width: 100%; display: flex; gap: 10px; user-select: none; align-items: stretch; box-sizing: border-box; padding: 11px 16px 11px 0; border: 0; border-bottom: 1px solid #1f2130; background: none; text-align: left; }
  .row:hover { background: #181a27; }
  .row.cur { background: var(--surface); box-shadow: inset 0 0 0 1px var(--accent-500); }
  .row.sel { background: #221f38; }
  .row.sel.cur { background: #2a2644; }
  .urg { width: 3px; flex-shrink: 0; border-radius: 0 2px 2px 0; }
  .u-now { background: #d4526e; }
  .u-today { background: var(--hazard); }
  .u-week { background: var(--accent-500); }
  .rowbody { display: flex; flex-direction: column; gap: 3px; flex: 1; min-width: 0; }
  .line1, .line3 { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .from { font-size: 13px; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .age { font-family: var(--mono); font-size: 11px; color: var(--text-muted); white-space: nowrap; }
  .subject { font-size: 13px; color: #c9c9d3; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .summary { flex: 1; min-width: 0; font-size: 12px; color: var(--text-muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .prop { flex-shrink: 0; font-family: var(--mono); font-size: 11px; padding: 1px 7px; border-radius: 4px; border: 1px solid #2a2a38; color: var(--text-muted); }
  .p-reply, .p-forward { color: var(--accent-400); }
  .p-task { color: #e0a458; }
  .p-schedule { color: #7fc4b8; }
  .p-spam { color: #d4526e; }
  .row.cur .prop { border-color: currentColor; }

  .reader { container-type:inline-size; flex: 1; min-width: 0; min-height: 0; display: flex; flex-direction: column; background: var(--bg); }
  .readscroll { flex: 1; min-height: 0; overflow-y: auto; box-sizing: border-box; padding: 22px 32px; display: flex; flex-direction: column; gap: 16px; }
  .reader h1 { margin: 0; font-size: 20px; font-weight: 600; line-height: 1.3; }
  .meta { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; font-size: 12px; color: var(--text-muted); }
  .makerule { margin-left: auto; cursor: pointer; }
  .meta .who { color: #c9c9d3; }
  .suggest { display: flex; align-items: center; gap: 14px; padding: 12px 16px; border: 1px solid #3a3558; border-radius: var(--radius); background: var(--accent-900); font-size: 14px; }
  .suggest strong { color: var(--accent-300); font-weight: 600; }
  article { display: flex; flex-direction: column; gap: 6px; padding-bottom: 16px; border-bottom: 1px solid #2a2a38; }
  .msgmeta { font-size: 12px; color: var(--text-muted); }
  .msgsubj { font-size: 13px; font-weight: 600; }
  .bulknote { margin: 0; font-size: 13px; line-height: 1.55; color: var(--text-muted); }
  .bulkgrid { display: grid; grid-template-columns: repeat(auto-fill, minmax(220px, 1fr)); gap: 10px; }
  .bulkbtn { display: grid; grid-template-columns: 1fr auto; grid-template-rows: auto auto; gap: 2px 10px; align-items: center; text-align: left; padding: 12px 14px; border: 1px solid #2a2a38; border-radius: var(--radius); background: var(--surface); }
  .bulkbtn:hover:not(:disabled) { border-color: var(--accent-700); }
  .bulkbtn .bl { font-size: 14px; font-weight: 600; }
  .bulkbtn .bs { grid-column: 1; font-size: 12px; color: var(--text-muted); }
  .bulkbtn kbd { grid-column: 2; grid-row: 1 / span 2; }
  .bulkbtn.primary { background: var(--accent-500); color: var(--void); border-color: var(--accent-500); }
  .bulkbtn.primary .bs { color: rgba(18, 20, 31, 0.7); }
  .bulkbtn.primary:hover { background: var(--accent-400); }
  .bulklist { border: 1px solid #2a2a38; border-radius: var(--radius); overflow: hidden; }
  .bulkrow { display: flex; align-items: center; gap: 12px; padding: 8px 14px; border-bottom: 1px solid #1f2130; font-size: 13px; }
  .bulkrow:last-child { border-bottom: 0; }
  .bulkrow .from { width: 180px; flex-shrink: 0; }
  .bulkrow .subj { color: #c9c9d3; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .raw { margin: 0; font-family: var(--mono); font-size: 12px; white-space: pre-wrap; overflow-wrap: anywhere; color: #d6d6de; }
  .actions, .askbar { flex-shrink: 0; box-sizing: border-box; padding: 12px 20px; display: flex; flex-wrap: wrap; gap: 6px; align-items: center; border-top: 1px solid #2a2a38; background: var(--bg); }
  .actions button { display: inline-flex; align-items: center; gap: 8px; height: 32px; padding: 0 10px; border: 1px solid #2a2a38; border-radius: var(--radius-chip); background: var(--surface); font-size: 13px; }
  .actions button:hover:not(:disabled) { border-color: var(--accent-700); }
  .asklabel { width: 100%; font-size: 13px; color: var(--accent-300); }
  .askbar :global(input) { flex: 1; min-width: 200px; height: 34px; box-sizing: border-box; padding: 0 10px; border: 1px solid #2a2a38; border-radius: var(--radius-chip); background: var(--void); color: var(--text); font: inherit; font-size: 13px; }
  .askbar :global(input:focus) { outline: none; border-color: var(--accent-500); }

  .bar { min-height: 36px; flex-shrink: 0; box-sizing: border-box; padding: 0 20px; display: flex; align-items: center; gap: 18px; border-top: 1px solid #2a2a38; font-size: 12px; color: var(--text-muted); }
  .bar kbd { border: 0; padding: 0 2px; }
  .toast { display: inline-flex; align-items: center; gap: 12px; padding: 5px 12px; border-radius: var(--radius-chip); background: var(--surface); color: var(--text); max-width: 560px; min-width: 0; }
  .toasttext { min-width: 0; }
  .toastlabel { display: block; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }

  .sweep { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .sweephead { height: 52px; flex-shrink: 0; box-sizing: border-box; padding: 0 20px; display: flex; align-items: center; gap: 6px; border-bottom: 1px solid #2a2a38; background: var(--bg); }
  .tab { display: inline-flex; gap: 8px; align-items: center; height: 32px; padding: 0 12px; border: 1px solid #2a2a38; border-radius: var(--radius-chip); background: none; font-size: 13px; }
  .tab kbd { border: 0; padding: 0; color: var(--text-muted); }
  .tab.on { border-color: var(--accent-500); background: var(--surface); }
  .sweepbody { flex: 1; min-height: 0; overflow-y: auto; box-sizing: border-box; padding: 28px max(24px, calc((100% - 920px) / 2)) 40px; display: flex; flex-direction: column; gap: 14px; }
  .sweeptitle { display: flex; align-items: flex-end; gap: 16px; }
  .sweeptitle h1 { margin: 0 0 6px; font-size: 24px; font-weight: 600; }
  .sweeptitle p { margin: 0; font-size: 14px; color: var(--text-muted); }
  .group { border: 1px solid #2a2a38; border-radius: var(--radius); background: var(--bg); overflow: hidden; }
  .group.cur { border-color: var(--accent-500); }
  .grouphead { display: flex; align-items: center; gap: 12px; padding: 10px 14px; border-bottom: 1px solid #2a2a38; }
  .grouphead label { display: flex; align-items: center; gap: 12px; cursor: pointer; font-size: 14px; }
  .grouphead input { width: 16px; height: 16px; accent-color: var(--accent-500); }
  .addr { font-family: var(--mono); font-size: 11px; color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .grouprow { display: flex; gap: 12px; padding: 7px 14px 7px 42px; border-bottom: 1px solid #1f2130; font-size: 13px; color: #c9c9d3; }
  .more { padding: 7px 14px 9px 42px; font-size: 12px; color: var(--text-muted); }

  .scrim { position: absolute; inset: 0; background: rgba(8, 9, 14, 0.6); z-index: 10; }
  .help, .compose { position: absolute; z-index: 11; left: 50%; top: 50%; transform: translate(-50%, -50%); width: min(760px, calc(100% - 48px)); box-sizing: border-box; padding: 26px 30px; border: 1px solid #2a2a38; border-radius: 12px; background: var(--bg); display: flex; flex-direction: column; gap: 16px; }
  .helphead { display: flex; align-items: center; }
  .help h2, .compose h2 { margin: 0; font-size: 18px; font-weight: 600; }
  .helpgrid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 20px 36px; }
  .helpgrid p { margin: 6px 0 0; font-size: 13px; color: #c9c9d3; }
  .helpnote { margin: 0; font-size: 12px; line-height: 1.5; color: var(--text-muted); }
  .compose label { display: flex; flex-direction: column; gap: 6px; font-size: 12px; color: var(--text-muted); }
  .compose :global(input), .compose textarea { box-sizing: border-box; padding: 8px 10px; border: 1px solid #2a2a38; border-radius: var(--radius-chip); background: var(--void); color: var(--text); font: inherit; font-size: 14px; }
  .compose textarea { resize: vertical; }
  .writerow { display: flex; gap: 8px; }
  .writerow input { flex: 1; min-width: 0; border-style: dashed; }
  .writenote { margin: -8px 0 0; font-size: 12px; color: var(--text-muted); }
  .cfiles { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; font-size: 12px; }
  .filepick { cursor: pointer; }
  .cfile { display: inline-flex; align-items: center; gap: 4px; padding: 2px 6px; border: 1px solid var(--border); border-radius: 6px; color: var(--text-muted); }
  .cfile button { border: 0; background: none; color: inherit; cursor: pointer; padding: 0 2px; font-size: 14px; line-height: 1; }
  .composebar { display: flex; align-items: center; gap: 10px; font-size: 12px; color: var(--text-muted); }
</style>
