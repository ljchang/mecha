<script>
  import { apiFetch as fetch } from './api.js';
  import { SvelteSet } from 'svelte/reactivity';
  import Dictate from './Dictate.svelte';
  import { features } from './features.svelte.js';
  import { featureOff, opens } from './features.js';
  import Workflows from './Workflows.svelte';
  import Background from './Background.svelte';
  import { isActionable, isJob, byDue, SORTS, placeMove } from './home-view.js';
  import { taskSort } from './task-sort.svelte.js';
  import { verbOf, isHeldRepeat } from './keymap.js';
  import { HOLD_MS } from './mail-queue.svelte.js';
  import { AGENT, CLOSED_STATUSES, QUIET_STOPS } from './background.js';
  import { handedLine, notRunningLine, takeBoardNote } from './job-handoff.js';
  import Results from './Results.svelte';
  import { answeredChat, chatHref, resumesInChat } from './question-resume.js';
  // The GTD board, over `mecha tasks …` — which reaches the graph's own
  // store through its MCP surface. Nothing here confirms: every status is
  // one tap from where it was, and the tool surface has no delete.
  let data = $state(null);
  let error = $state(null);
  // The appraisal of the task just closed, when there was one (S8).
  let closureNote = $state(null);
  // The view comes from the route (`#tasks/waiting`, `#tasks/workflows`),
  // so home can land on one and Back returns to the last. Derived, never
  // copied into state: App does not remount this component on a hash change
  // (Review.svelte records the trap), and every view chip navigates.
  // `scope` splits the board between the merged tab's two halves (owner's
  // ruling, 2026-12-01): `todo` is your own tasks, `jobs` the delegated runs
  // waiting on a verdict (`isJob`) and the questions runs asked (Work.svelte).
  let { initial = null, navigate = () => {}, scope = 'todo' } = $props();
  let selected = $state(null);
  let adding = $state(false);
  let moreFields = $state(false);
  let addName = $state('');
  let addDue = $state('');
  let addContext = $state('');
  let busy = $state(false);

  // While an order is being written, the run watcher's 5 s poll must not
  // replace the optimistic list with a half-written one and snap it back
  // mid-save (found in review of #935). Only the poll waits: a deliberate
  // reload — after closing a task, adding one, answering a question — is
  // never skipped, or a task just completed reappears as open (review).
  let ordering = 0;
  async function load({ poll = false } = {}) {
    try {
      const res = await fetch('/api/tasks');
      if (!res.ok) {
        // Results is also the landing for #review with the board off.
        // Its runs and questions still load even when this read refuses.
        const text = (await res.text()).trim();
        throw new Error(featureOff(res.status, text) ? 'The task board is off.' : text);
      }
      const next = await res.json();
      if (poll && ordering) return;
      data = next;
      error = null;
    } catch (e) {
      error = String(e?.message ?? e);
    }
    await loadQuestions();
  }
  load();

  // **What a delegated run got stuck on** (D13). A run that needed a decision
  // ended rather than waiting, and until this the only place to answer was a
  // terminal — so the phone could start a delegation and never finish one.
  //
  // Read beside the board rather than folded into it: the board is the
  // graph's store reached over MCP and this one is mecha's own, so they are
  // two reads that happen to be drawn on one card. `null` until the first
  // answers, because "no questions" and "have not looked" are different
  // things and only one of them should quiet the card.
  let questions = $state(null);
  // **All of them, not the first.** A run can park more than one — several
  // `ask_user` calls in one turn all park — and rendering `find` left the
  // rest reachable from nowhere, which is the shape a queue grows in. The
  // seed asks for one question covering everything; nothing enforces it, so
  // the card does not assume it.
  const questionsFor = (t) => (questions ?? []).filter((q) => q.task === t.id);
  const questionFor = (t) => questionsFor(t)[0];
  // Open questions whose task is not on this board at all — a run that asked
  // without a task, or one whose task was dropped underneath it. They would
  // otherwise be reachable from nowhere, which is how a queue reaches 6,434
  // items, so they get their own cards in the view for blocked work.
  const orphanQuestions = $derived.by(() => {
    const known = new Set((data?.items ?? []).map((t) => t.id));
    return (questions ?? []).filter((q) => !q.task || !known.has(q.task));
  });

  async function loadQuestions() {
    try {
      const res = await fetch('/api/questions');
      if (!res.ok) throw new Error((await res.text()).trim());
      questions = (await res.json()).items ?? [];
      reconcileResuming();
    } catch (e) {
      // Loud, not quiet. A question store that will not load looks exactly
      // like an empty one from a blank card, and those are opposite findings
      // — the dash-never-zero rule, on the surface where the consequence is a
      // delegation frozen with nobody able to see why.
      questions = [];
      error = `questions: ${String(e?.message ?? e)}`;
    }
  }

  // The owner's words, per question, kept while they type. Not sent until
  // they say so: answering resumes a run, and a keystroke must not.
  let answers = $state({});
  let answering = $state(null);
  // Questions whose answer has been handed to a detached child that has not
  // yet been seen to act.
  //
  // What the owner is typing at a run in flight, per task. Kept while they
  // type and cleared only on a queue that actually landed — a steer that was
  // refused because the run had just ended must leave the words on screen,
  // or the owner retypes a sentence the machine already ate.
  let steerText = $state({});
  let steerNote = $state({});

  // **Steering is not stopping, and the card must not make them look alike.**
  // `stop` ends the run and keeps the partial turn; this redirects one that
  // is still going, by queueing text the runner folds into the message
  // carrying its next tool results. The run is a detached child, so this
  // cannot be an in-process nudge: it is a file the runner polls, which is
  // exactly how `stop` already reaches it.
  async function steer(id) {
    const text = (steerText[id] ?? '').trim();
    if (!text || busy) return;
    busy = true;
    steerNote = { ...steerNote, [id]: null };
    try {
      const res = await fetch('/api/tasks/steer', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ task: id, text }),
      });
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      steerText = { ...steerText, [id]: '' };
      // Said out loud, because nothing visible happens for up to two seconds
      // and then the change appears inside a transcript this card does not
      // render. Silence here reads exactly like the button doing nothing —
      // which is the report that started this whole surface.
      steerNote = { ...steerNote, [id]: 'queued — it arrives with the run\'s next tool results' };
    } catch (e) {
      // The refusal worth wording carefully: a run that ended between the
      // page's last poll and this tap. The words stay in the box.
      steerNote = { ...steerNote, [id]: String(e?.message ?? e) };
    } finally {
      busy = false;
    }
  }

  // **The card must stop inviting a second tap.** The endpoint returns as
  // soon as the child is spawned, so the next poll still lists the question
  // and the card used to re-render with every option live and the text box
  // cleared. On a phone, where nothing visibly happened, tapping again is the
  // expected move — and it starts a *second* concurrent resume of the same
  // conversation, which the CLI now refuses but which should never have been
  // offered.
  //
  // **And the words stay in the box until the store says otherwise.** The
  // child writes the answer only after building an agent, so an unset outbox
  // route or a graph server that is down loses it — and clearing the input on
  // a 200 meant the owner's sentence then existed nowhere. Keeping it is the
  // whole recovery: the card is still there, the text is still in it.
  let resuming = $state({});
  const RESUME_GRACE_POLLS = 6; // ~30s: provider preflight plus MCP startup

  // Questions answered here whose run went on as the owner's turn in its
  // chat (a trigger's or a woken follow-up's). Their conversation is one tap
  // away and never opened by itself: Tasks is the hub for background work.
  // Kept for this page's life — the store no longer lists an answered one.
  let continued = $state([]);

  async function answerQuestion(q, text) {
    const answer = (text ?? answers[q.id] ?? '').trim();
    if (!answer) return;
    answering = q.id;
    try {
      const res = await fetch('/api/questions/answer', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ question: q.id, answer }),
      });
      if (!res.ok) throw new Error((await res.text()).trim());
      error = null;
      // A chat resume answered in this request, synchronously: the turn has
      // begun and the question is closed, so there is nothing to watch for.
      const session = answeredChat(await res.json().catch(() => null));
      if (session) {
        continued = [{ id: q.id, question: q.question, session }, ...continued.filter((c) => c.id !== q.id)];
        answers[q.id] = '';
        await load();
        return;
      }
      resuming[q.id] = 0;
      // The resume is detached, so there is nothing to await — the same
      // arrangement *run in background* has, and the board is the meeting point for
      // the same reason. It takes a moment for the child to move the ball
      // back to the agent, so the watcher does the looking.
      await load();
      watch();
    } catch (e) {
      error = String(e?.message ?? e);
    } finally {
      answering = null;
    }
  }

  // Retire a `resuming` mark once the store agrees, or give it back when the
  // child plainly never got going.
  //
  // Giving it back matters more than it looks: the endpoint cannot see why a
  // resume failed (the child's output goes to `/dev/null`), so a card stuck
  // on "resuming…" forever would be the only evidence, and it would read as
  // work in progress. After the grace window the control returns, with the
  // owner's text still in it and a line saying what to do.
  function reconcileResuming() {
    const open = new Set((questions ?? []).map((q) => q.id));
    for (const id of Object.keys(resuming)) {
      if (!open.has(id)) {
        delete resuming[id];
        answers[id] = '';
        continue;
      }
      resuming[id] += 1;
      if (resuming[id] > RESUME_GRACE_POLLS) {
        delete resuming[id];
        error =
          'that answer did not start a run — the outbox route or the graph server is the ' +
          'usual reason. Your words are still in the box; try again, or run it from a terminal.';
      }
    }
  }

  async function abandonQuestion(q) {
    answering = q.id;
    try {
      const res = await fetch('/api/questions/abandon', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ question: q.id }),
      });
      if (!res.ok) throw new Error((await res.text()).trim());
      error = null;
      await load();
    } catch (e) {
      error = String(e?.message ?? e);
    } finally {
      answering = null;
    }
  }

  // The GTD views. Each carries what it MEANS (the chip's title), because
  // 'waiting' as a bare word explained nothing.
  const filters = [
    // Shared with home's Tasks card, which counts what this view shows.
    ['actionable', isActionable, 'do next, or newly captured'],
    ['scheduled', (t) => t.status === 'scheduled', 'has a date; surfaces then'],
    ['waiting', (t) => t.status === 'waiting', 'blocked on someone else'],
    ['done', (t) => t.status === 'done' || t.status === 'dropped', 'finished or dropped'],
  ];
  // Not a filter over tasks: the follow-through the assistant is carrying,
  // which home opens from its one line (Workflows.svelte).
  const WORKFLOWS = 'workflows';
  // Not a filter either: every unattended run in one place — triggers,
  // woken follow-ups, delegated runs, and the machine's scheduled jobs
  // (Background.svelte; the Tasks tab is the hub for background work).
  const BACKGROUND = 'background';
  // The two views that are not filters over the board's tasks.
  const OWN_VIEWS = [WORKFLOWS, BACKGROUND];
  // Review's agent jobs: every open delegated task, whatever its status,
  // and the questions runs asked (`#tasks/jobs`).
  const JOBS = 'jobs';
  // How many finished runs wait on a verdict (Results.svelte); null until
  // that list has answered.
  let resultCount = $state(null);
  const LABEL = { actionable: 'Next', scheduled: 'Scheduled', waiting: 'Waiting', done: 'Done' };
  const filter = $derived(
    OWN_VIEWS.includes(initial)
      ? initial
      : scope === 'jobs' || initial === JOBS
        ? JOBS
        : filters.some(([n]) => n === initial)
          ? initial
          : 'actionable',
  );
  const tasks = $derived.by(() => {
    if (OWN_VIEWS.includes(filter)) return [];
    const items = (data?.items ?? []).filter((t) => t.id !== heldTask?.id && !closing.has(t.id));
    if (filter === JOBS) return items.filter(isJob);
    const pred = filters.find(([name]) => name === filter)?.[1] ?? (() => true);
    const mine = items.filter((t) => pred(t) && !isJob(t));
    // The chosen sort across the view (due date by default); Done keeps the
    // board's newest-closed-first order, which is what a log of finished
    // work reads in.
    if (filter === 'done') return mine;
    return (SORTS.find(([k]) => k === taskSort.by)?.[2] ?? byDue)(mine);
  });
  // Rows can be dragged where an order means something: your own open
  // tasks, not Done (a log) and not Review (the runs' order is the runs').
  const canOrder = $derived(!OWN_VIEWS.includes(filter) && filter !== JOBS && filter !== 'done');

  // ---- manual order: drag, or ⌥↑ / ⌥↓ ----
  //
  // A move places the tasks in the order on screen (`placeMove`: positions
  // 1..n, written only where they change) and switches the view to "My
  // order", so what you see is what was saved. The positions go to the graph
  // through the owner's lane (`/api/tasks/order` → `mecha-graph
  // task-position`); a model cannot rearrange the list.
  let dragId = $state(null);
  let dropBefore = $state(null); // the row index the drop would land before
  async function reorder(id, to) {
    if (!canOrder) return;
    const { order, moves } = placeMove(tasks, id, to);
    if (!moves.length) return;
    const at = new Map(moves.map((m) => [m.task, m.position]));
    // Shown at once: the board answers in a moment, the hand has moved on.
    for (const t of data?.items ?? []) if (at.has(t.id)) t.position = at.get(t.id);
    // The sort the owner was on before this run of moves began, restored if
    // a save is refused: a failed first drag must not leave the view on "My
    // order" with nothing stored under it (found in review of #935). Taken
    // only when no save is in flight, or a second quick move would read the
    // "mine" the first one just set.
    if (ordering === 0) sortBeforeOrdering = taskSort.by;
    taskSort.by = 'mine';
    cursor = order.findIndex((t) => t.id === id);
    ordering += 1;
    // One save at a time, in the order they were made: each batch is the
    // order on screen when it was made, so applying them in sequence ends on
    // the last screen. Concurrent posts interleaved their `task-position`
    // writes and could leave the graph on an order never shown (found in
    // review of #935).
    const save = orderChain.then(async () => {
      // A deadline, so a save that never answers cannot hold `ordering` up
      // — and with it the run watcher's poll — forever (found in review of
      // #935). `keepalive` so a drag just before the tab closes is still
      // written, as the hold's own leave-flush is.
      const ctl = new AbortController();
      const deadline = setTimeout(() => ctl.abort(), 90_000);
      try {
        const res = await fetch('/api/tasks/order', {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ moves }),
          keepalive: true,
          signal: ctl.signal,
        });
        if (!res.ok) throw new Error((await res.text()).trim());
      } catch (e) {
        throw ctl.signal.aborted ? new Error('the board did not answer within 90 s') : e;
      } finally {
        clearTimeout(deadline);
      }
    });
    orderChain = save.catch(() => {});
    try {
      await save;
      ordering -= 1;
    } catch (e) {
      ordering -= 1;
      // Reload first, then say why: `load` clears `error` on success, so the
      // refusal set before it never painted (found in review of #935).
      // "May not have been saved in full": the server writes one move at a
      // time and stops at the first refusal, and a timed-out request may
      // have finished anyway — so some of it can have landed. The reload
      // below shows what the board holds now.
      const why = `The new order may not have been saved in full: ${String(e?.message ?? e)}`;
      taskSort.by = sortBeforeOrdering;
      await load();
      error = why;
    }
  }
  let orderChain = Promise.resolve();
  let sortBeforeOrdering = 'due';
  function dropOn(i) {
    const id = dragId;
    dragId = null;
    dropBefore = null;
    if (!id) return;
    const from = tasks.findIndex((t) => t.id === id);
    reorder(id, from < i ? i - 1 : i);
  }
  const count = (name) => {
    const pred = filters.find(([n]) => n === name)?.[1];
    // The held row has already left the list (`tasks`), so it leaves the
    // count too, or the chip contradicts what is under it for HOLD_MS.
    return (data?.items ?? []).filter((t) => t.id !== heldTask?.id && !closing.has(t.id) && pred(t) && !isJob(t)).length;
  };

  // ---- keys and held changes (keymap.js) ----
  //
  // ↵ and `a` mark the task under the cursor done, ⌫ drops it, `e` opens it,
  // `z` takes back the last change. Every change is held HOLD_MS before it
  // reaches the board — the row leaves at once, and `z` or Undo cancels —
  // and the circle goes through the same hold, so there is one way to close
  // a task. Leaving the page commits a held change; nothing is lost.
  let cursor = $state(0);
  let refusal = $state(null); // a press the board would not take, and why
  let refusalTimer;
  // A new list (another view, To do ↔ Review) starts the cursor at the top:
  // the old index would point at an unrelated row, and the scroll effect
  // cannot notice an index that did not change (found in review of #934).
  $effect(() => {
    filter;
    cursor = 0;
  });
  let heldTask = $state(null); // { id, name, status, timer }
  const cursorAt = $derived(Math.max(0, Math.min(cursor, tasks.length - 1)));
  function holdStatus(t, status) {
    // Not under a run still working it: closing its task would take the
    // board out from under the agent mid-turn (found in review of #934).
    // Stop the run first — the card's own *stop* — then rule on it.
    // A stalled run is already gone, and moving its task is the remedy the
    // card names — so it is not refused (found in review of #934).
    if (working(t) && !t.stalled) {
      // Its own line, not `closureNote`: the hold banner shadows that, and a
      // reload clears it — a refused press must always say so (found in
      // review of #934).
      refusal = `${t.name}: mecha is still working on it — stop the run first, then mark it.`;
      clearTimeout(refusalTimer);
      refusalTimer = setTimeout(() => (refusal = null), 6000);
      return;
    }
    if (heldTask) commitHeldTask();
    heldTask = { id: t.id, name: t.name, status, timer: setTimeout(commitHeldTask, HOLD_MS) };
    if (selected === t.id) selected = null;
  }
  // Past the hold and on its way: still hidden until the reload that
  // `setStatus` ends with, or the row comes back for a round trip with its
  // old status (found in review of #934).
  const closing = new SvelteSet();
  async function commitHeldTask() {
    const h = heldTask;
    if (!h) return;
    clearTimeout(h.timer);
    closing.add(h.id);
    heldTask = null;
    try {
      await setStatus(h.id, h.status);
    } finally {
      closing.delete(h.id);
    }
  }
  function undoHeldTask() {
    const h = heldTask;
    if (!h) return false;
    clearTimeout(h.timer);
    heldTask = null;
    return true;
  }
  $effect(() => () => {
    if (heldTask) commitHeldTask();
  });
  // Closing, reloading or backgrounding the tab inside the hold must not drop
  // a change the banner already announced: commit it with `keepalive`, which
  // outlives the page — the mail desk's own `pagehide` flush, which this hold
  // borrowed HOLD_MS from (found in review of #934).
  function flushOnLeave() {
    const h = heldTask;
    if (!h) return;
    clearTimeout(h.timer);
    heldTask = null;
    fetch('/api/tasks/set', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ task: h.id, status: h.status }),
      keepalive: true,
    }).catch(() => {});
  }
  $effect(() => {
    window.addEventListener('pagehide', flushOnLeave);
    return () => window.removeEventListener('pagehide', flushOnLeave);
  });
  function onKey(e) {
    if (OWN_VIEWS.includes(filter)) return;
    // Not while the capture sheet is open: its box is not focused at first,
    // and `a` or ⌫ would close a task hidden behind the scrim (found in
    // review of #934; the Outbox and the desk gate their modes the same way).
    if (adding) return;
    const tg = e.target;
    const typing = tg && (tg.tagName === 'INPUT' || tg.tagName === 'TEXTAREA' || tg.tagName === 'SELECT' || tg.isContentEditable);
    if (typing) return;
    if (isHeldRepeat(e)) {
      e.preventDefault();
      return;
    }
    // ↵ on a focused control is that control's — except a card's own header,
    // which keeps focus after a click and must not swallow the board's ↵.
    if ((e.key === 'Enter' || e.key === ' ') && tg?.closest?.('button, a, select, label') && !tg.closest('.cardhead')) return;
    // ⌥↑ / ⌥↓ carry the task under the cursor up or down — the keyboard's
    // drag, on the keys editors use to move a line. Not ⇧J/⇧K: ⇧J already
    // extends the selection on the mail desk, and Ctrl+⇧J is a browser's
    // console (found in review of #935). Alt alone, no other modifier, and a
    // held key moves once (each move is a write).
    if (e.altKey && !e.metaKey && !e.ctrlKey && !e.shiftKey && (e.key === 'ArrowUp' || e.key === 'ArrowDown') && canOrder && tasks[cursorAt]) {
      e.preventDefault();
      if (e.repeat) return;
      const to = cursorAt + (e.key === 'ArrowDown' ? 1 : -1);
      if (to >= 0 && to < tasks.length) reorder(tasks[cursorAt].id, to);
      return;
    }
    const verb = verbOf(e);
    const t = tasks[cursorAt];
    switch (verb) {
      case 'next': cursor = Math.min(tasks.length - 1, cursorAt + 1); break;
      case 'prev': cursor = Math.max(0, cursorAt - 1); break;
      case 'primary': case 'done': if (t && !closed(t)) holdStatus(t, 'done'); else return; break;
      case 'remove': if (t && !closed(t)) holdStatus(t, 'dropped'); else return; break;
      case 'edit':
        if (!t) return;
        selected = selected === t.id ? null : t.id;
        if (selected === t.id) loadPlan(t);
        break;
      case 'undo': if (!undoHeldTask()) return; break;
      default: return;
    }
    e.preventDefault();
  }
  $effect(() => {
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });
  $effect(() => {
    cursorAt;
    document.querySelector('.cardwrap.cursor')?.scrollIntoView({ block: 'nearest' });
  });

  // **The agent's state is derived from the board, never self-reported.**
  // `waiting_on` names the agent while a run is in flight and the owner when
  // it stops, so "is work happening?" is answered by the store the run
  // writes to rather than by anything the run says about itself (D5/D16).
  // The words themselves come from background.js, which reads the same runs
  // for Tasks → Background: one copy, so the two cannot drift.
  const closed = (t) => CLOSED_STATUSES.includes(t.status);
  const working = (t) => t.status === 'waiting' && t.waiting_on === AGENT;

  // **D16 — the card's state is derived, and no two states render alike.**
  //
  // Two rules carry it, and both are about a *pair* of states that must not
  // look the same. `waiting on you` is the only state that stalls
  // indefinitely and the only one whose remedy is a person, so it is loud.
  // And `failed` must never render as `idle`: "nothing is happening" and "it
  // broke" are opposite findings, and a card that renders them alike is how a
  // delegation that died looks like one nobody started — doctor's
  // dash-never-zero rule, one surface over.
  //
  // Derived from three sources, none of which is the run's own account of
  // itself (D5): the board says who holds the ball, the question store says
  // whether it is blocked on an answer, and the transcript's outcome record
  // says how the last run stopped. A run that reported "all done" while its
  // last three calls were blocked is exactly the case this arrangement
  // exists to catch.
  //
  // `unknown` is the honest seventh state and is not a hedge. A transcript
  // with no outcome record is a run that never got as far as saying how it
  // went — a crash, a kill, or a session written before the record existed —
  // and calling that either `failed` or `ready` would be inventing the one
  // fact the card is about.
  const STATES = {
    working:  { word: 'mecha is on it',    cls: 'agent' },
    planning: { word: 'planning',          cls: 'agent' },
    needs:    { word: 'answer needed',     cls: 'needs' },
    failed:   { word: 'the run failed',    cls: 'broke' },
    ready:    { word: 'ready for review',  cls: 'ready' },
    unknown:  { word: 'outcome unknown',   cls: 'broke' },
    // **Not `failed`, and not `idle`.** The run is gone and the board never
    // heard; what happened to the work is a separate question the transcript
    // may or may not answer. Hazard colour because the remedy is a person:
    // the board is claiming something untrue and goes on claiming it until
    // somebody moves the task.
    stalled:  { word: 'the run is gone',  cls: 'broke' },
    idle:     { word: null,                cls: null },
  };

  // A task the owner has already ruled on. Its run's state is history, not a
  // thing to act on — so a closed task is quiet, and the evidence line below
  // carries what the run did instead of a chip in hazard colour drawing the
  // eye to work that is over.
  function stateOf(t) {
    // In flight outranks everything: it is the only state that is about right
    // now rather than about what happened.
    // Ahead of `working`, whose negation it half is — and ahead of the
    // question check, because a question parked by a run that has since been
    // killed is still answerable, and *answer needed* is the more actionable
    // of the two things that are true.
    // `stalled` is a FIELD the server stamps (serve/board.rs: the board
    // names the agent and no run marker corroborates) — calling it threw
    // ReferenceError and rendered every non-empty board as header-and-no-
    // tasks, since one bad row takes the whole map down.
    if (t.stalled) return questionFor(t) ? 'needs' : 'stalled';
    if (working(t)) {
      const plan = plans[t.id];
      // No list yet is not "no plan" while a run is starting — it is the
      // window before the first `todo` write, which is what `planning` names.
      return plan?.length ? 'working' : 'planning';
    }
    // A blocked run outranks the ordinary `waiting on @owner` every finished
    // delegation leaves behind, which says nothing about this one.
    if (questionFor(t)) return 'needs';
    // Disposed of. Reported after the question check on purpose: a closed
    // task with a question still open is a real inconsistency — a run frozen
    // on an answer for something the owner has since dropped — and hiding it
    // would leave the question reachable from nowhere.
    if (closed(t)) return 'idle';
    // Nothing ever ran, so there is nothing to report. A task the owner typed
    // and never delegated is the common case and must stay quiet.
    if (!t.session) return 'idle';
    const run = t.run;
    if (!run || !run.recorded) return 'unknown';
    // A cancellation is never a failure, on doctor's own rule for the same
    // field: `stopped` is a person, `parked` is a question to the owner,
    // `shutdown` is the process, and `interrupted` is the older record that
    // did not say which (`QUIET_STOPS`). (`cut_short` is false for all four
    // anyway; named here so the rule is visible where it is applied.)
    if (QUIET_STOPS.includes(run.stop_cause)) return 'ready';
    if (run.cut_short || run.ended_on_failed_call) return 'failed';
    return 'ready';
  }

  // The `[~]` item, as D16's subtitle for a run in flight. The plan is
  // already fetched for a working task, so this costs nothing extra.
  const nowDoing = (t) =>
    plans[t.id]?.find((i) => i.status === 'in_progress')?.content ?? null;

  // What `ready for review` arrives with. D16: it is the agent proposing
  // completion *with its evidence attached* — not `done`, because D6 stands
  // and the status is not the run's to move. Counted, never judged: a denial
  // is the approver working and is reported beside the errors rather than
  // averaged into them.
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
    if (r.stop_cause && r.stop_cause !== 'completed') bits.push(`stopped: ${r.stop_cause}`);
    return bits.length ? bits.join(' · ') : null;
  }

  // **Chat opens the conversation; it does not fire a run off.** (The
  // button read *ask mecha* until #940, and older notes call it that.)
  //
  // D2 — "the run is a conversation from the start, not a fire-and-forget
  // job" — which the old path dropped: it spawned a detached unattended
  // child, so the board moved to `waiting` on the tap, the card vanished out
  // of whatever view it was tapped in, and the only conversation available
  // was the one you could read afterwards. Now the tap lands in the chat
  // view, which is where voice, uploads, approval cards and steering already
  // live, and the board is left alone because while the owner is in the
  // conversation they are the one holding the ball.
  async function askMecha(task) {
    busy = true;
    try {
      const res = await fetch('/api/tasks/chat', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ task }),
      });
      if (!res.ok) throw new Error((await res.text()).trim());
      const { session } = await res.json();
      error = null;
      // The session id rather than the key: `#chat/<id>` resumes, and resume
      // hands back the live key when this process already holds the
      // conversation. One door into the chat view.
      location.hash = `chat/${encodeURIComponent(session)}`;
    } catch (e) {
      error = String(e?.message ?? e);
    } finally {
      busy = false;
    }
  }

  // **Run in background: the other hand-off, chosen on purpose.** *Chat*
  // stays the conversation (D2); this starts the run nobody watches —
  // reads run, sends stage, a question parks — continuing the task's
  // conversation when it has one, handed over if it is open in the chat and
  // picked back up if it is not (step 3 of Jobs from the web;
  // serve/board.rs `task_work`).
  //
  // The server answers once the run has announced itself or refused, so
  // the tap takes a few seconds and ends in one of two things that are
  // true: a line saying where the run is — kept, because a started run
  // moves its card out of this view — or the reason it did not start, on
  // the card it was asked of.
  let starting = $state(null);
  let handed = $state(null);
  let handErr = $state({});
  // What a chat's hand-over left for this page on its way here: still
  // starting, or refused after its conversation was released.
  let arrived = $state(takeBoardNote());
  async function runInBackground(t) {
    if (starting) return;
    starting = t.id;
    delete handErr[t.id];
    try {
      const res = await fetch('/api/tasks/work', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ task: t.id }),
      });
      if (!res.ok) throw new Error((await res.text()).trim() || `HTTP ${res.status}`);
      handed = handedLine(t.name, await res.json().catch(() => null));
      await load();
      watch();
    } catch (e) {
      // On the card it was asked of — or, if that card was closed while
      // it started, at the top of the board, where it is still seen.
      const why = notRunningLine(e?.message ?? e);
      if (selected === t.id) handErr[t.id] = why;
      else arrived = { warn: true, text: `“${t.name}”: ${why}` };
      // The board all the same: a run that started and ended at once has
      // moved its card, and the refusal alone would leave it stale.
      await load({ poll: true });
    } finally {
      starting = null;
    }
  }

  // The plan a task's run wrote, fetched when its card is opened and while
  // the agent is working it. Cached per task so reopening a card is instant
  // and a board of twenty tasks does not read twenty transcripts.
  let plans = $state({});
  const MARK = { completed: '[x]', in_progress: '[~]', pending: '[ ]' };
  async function loadPlan(t) {
    if (!t.session) return;
    try {
      const res = await fetch('/api/tasks/plan', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ session: t.session }),
      });
      if (!res.ok) return;
      plans[t.id] = (await res.json()).todo ?? [];
    } catch {
      // A plan that will not load is not a task without one; the card simply
      // shows no plan rather than claiming there is none.
    }
  }

  // What a task was captured from. The board already carries the *pointer*
  // (`captured_from`), which is enough to decide whether to offer a way back;
  // the bytes are fetched only when somebody opens one, so a board of twenty
  // tasks does not read twenty mail threads to draw itself.
  //
  // **The original is re-read, never stored.** The graph holds a pointer at
  // other people's words and not the words, so this shows the thread as it
  // stands now rather than a copy taken at capture time that has drifted from
  // it. It is also why nothing is cached across a reload.
  let sources = $state({});
  let openSource = $state(null);
  // A closed set, and it is the graph's: `gtd::CAPTURE_KINDS` refuses a kind
  // no reader can follow, so there is no arm here for a source that would
  // open nothing. An unknown one still gets a word rather than `undefined`.
  const SOURCE_WORD = { mail: 'email', frontdoor: 'request', session: 'conversation' };
  const sourceWord = (t) => SOURCE_WORD[t.captured_from?.kind] ?? 'source';

  async function loadSource(t) {
    if (sources[t.id]) return;
    sources[t.id] = { loading: true };
    try {
      const res = await fetch('/api/tasks/source', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ task: t.id }),
      });
      const text = (await res.text()).trim();
      // A source that will not load is not a task without one, and the two
      // must not render the same — a blank panel reads as "nothing asked for
      // this", which is the absence this whole feature exists to fix.
      sources[t.id] = res.ok ? { text } : { error: text || 'could not read it' };
    } catch (e) {
      sources[t.id] = { error: String(e?.message ?? e) };
    }
  }

  function toggleSource(t) {
    if (openSource === t.id) {
      openSource = null;
      return;
    }
    openSource = t.id;
    loadSource(t);
  }

  async function stopMecha(task) {
    busy = true;
    try {
      const res = await fetch('/api/tasks/stop', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ task }),
      });
      if (!res.ok) throw new Error((await res.text()).trim());
      error = null;
      // Not reloaded immediately: the run stops at its next safe point, so
      // the board still says the agent has it for a moment. The watcher
      // already running will see the change when it happens, and a reload
      // here would only show the same thing and read as "nothing happened".
    } catch (e) {
      error = String(e?.message ?? e);
    } finally {
      busy = false;
    }
  }

  // Poll only while something is actually in flight, and stop when nothing
  // is. A board that reloads forever is a phone that never sleeps.
  // Deliberately NOT `$state`: reading it inside the effect below would make
  // it a tracked dependency, so setting it false at the end of a loop would
  // re-run the effect and start another — defeating the iteration cap
  // entirely. A task left agent-held by a crashed run then polls forever, and
  // every poll spawns a child that pays an MCP startup.
  let watching = false;
  async function watch() {
    if (watching) return;
    watching = true;
    try {
      // **Do not give up before the run has announced itself.** Both callers
      // spawn a detached child that sets `waiting_on` to the agent only after
      // `setup::prepare` — provider preflight plus an MCP startup, routinely
      // longer than one poll. Breaking at the first quiet poll therefore
      // stopped watching *while the run it was waiting for was still
      // starting*, and since the effect below only re-fires on a data change,
      // nothing restarted it: the card sat on its old state until a manual
      // reload. So a quiet poll ends the loop only once a run has been seen,
      // or once the startup window has plainly passed.
      let sawRun = false;
      let quiet = 0;
      for (let i = 0; i < 240; i++) {
        await new Promise((r) => setTimeout(r, 5000));
        await load({ poll: true });
        // While a run is in flight its plan is the thing worth watching, so
        // an open card follows it rather than showing where it started.
        // Every task in flight, not only the open one: the collapsed card
        // now shows the `[~]` item and tells `planning` from `working`, and
        // both read from this. There is rarely more than one.
        for (const t of (data?.items ?? []).filter(working)) {
          await loadPlan(t);
        }
        if ((data?.items ?? []).some(working)) {
          sawRun = true;
          quiet = 0;
          continue;
        }
        quiet += 1;
        if (sawRun || quiet > RESUME_GRACE_POLLS) break;
      }
    } finally {
      watching = false;
    }
  }
  // A run may already have been in flight when this page opened — and its
  // plan has to arrive with the first paint, or the card reads `planning`
  // for a run that is well past it.
  $effect(() => {
    const live = (data?.items ?? []).filter(working);
    if (!live.length) return;
    for (const t of live) if (!plans[t.id]) loadPlan(t);
    watch();
  });

  async function setStatus(task, status) {
    busy = true;
    // The note belongs to at most one tap: a refused move must not sit
    // under another task's earlier readout.
    closureNote = null;
    try {
      const res = await fetch('/api/tasks/set', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ task, status }),
      });
      if (!res.ok) throw new Error((await res.text()).trim());
      // A closure's appraisal, read back from the closure record — the
      // page never saw the child's stderr, where it used to be printed.
      const answer = await res.json().catch(() => null);
      const c = answer?.closure;
      // Whichever parts the record carries: a project's reading stands on its
      // own when the closed task had no appraisal of its own.
      const parts = [
        c?.readout,
        c?.follow_up_staged ? 'a follow-up was staged' : null,
        c?.project,
      ].filter(Boolean);
      closureNote = parts.length ? `${task}: ${parts.join(' · ')}` : null;
      selected = null;
      await load();
    } catch (e) {
      error = String(e?.message ?? e);
    } finally {
      busy = false;
    }
  }

  // **B2 — what the capture says about `when`, as a chip you can dismiss.**
  //
  // Parsed in Rust (`capture::find_when`) rather than by a model: a capture
  // that costs a model call is a capture nobody uses, and a model that
  // rewrites what you typed is worse than one that does nothing. The name is
  // sent **verbatim** — Things' side of the one thing the surveyed apps
  // disagree about — and the token is only ever *reported*.
  //
  // `dismissed` is separate from `when` on purpose: dismissing has to survive
  // the next keystroke, and re-parsing on every input would otherwise put the
  // chip straight back. It resets when the sentence it was about is gone.
  let when = $state(null);
  let whenDismissed = $state(false);
  let parseSeq = 0;

  async function parseWhen(text) {
    const seq = ++parseSeq;
    try {
      const res = await fetch('/api/tasks/parse', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ text }),
      });
      if (!res.ok) return;
      const w = await res.json();
      // Out-of-order responses would make the chip describe an earlier
      // sentence. Typing is faster than a round trip.
      if (seq !== parseSeq) return;
      if (!w || when?.text !== w?.text) whenDismissed = false;
      when = w;
    } catch {
      // A capture whose date could not be parsed is still a capture. The
      // chip simply does not appear; nothing blocks on this.
    }
  }

  async function add() {
    if (!addName.trim()) return;
    busy = true;
    try {
      const res = await fetch('/api/tasks/add', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          // Verbatim. The parsed token is not stripped out — the store holds
          // the owner's own intentions and this is where that is decided.
          name: addName.trim(),
          due: (!whenDismissed && when?.due) || addDue.trim() || null,
          context: addContext.trim() || null,
        }),
      });
      if (!res.ok) throw new Error((await res.text()).trim());
      adding = false;
      addName = addDue = addContext = '';
      when = null;
      whenDismissed = false;
      await load();
    } catch (e) {
      error = String(e?.message ?? e);
    } finally {
      busy = false;
    }
  }

  const dueLabel = (t) => {
    if (!t.due_at) return null;
    const date = t.due_at.slice(0, 10);
    const today = new Date().toISOString().slice(0, 10);
    if (t.overdue) return { text: 'overdue', hazard: true };
    if (date === today) return { text: 'due today', hazard: true };
    return { text: `due ${date.slice(5)}`, hazard: false };
  };

  // Actions as verbs, not status nouns: what tapping DOES, in words. Each
  // is one kg_task_update, one tap, reversible — the board has no delete.
  //
  // **B1, amended: grouped, not hidden.** The original decision put four of
  // these behind a `…` sheet, translating the survey's "one gesture, then a
  // sheet" into "one button, then a sheet". But that survey is about *swipe*
  // actions on a **collapsed** row, and this strip does not exist until the
  // card is tapped open — so the six equal-weight chips the owner called "a
  // little bizarre" were never in anyone's way, and the expanded card already
  // *is* the sheet. A `…` inside it nests a sheet in a sheet. What the chips
  // lacked was shape, not depth: `done` has left for the row itself, and what
  // remains is ordered by how far it moves the task, with a label saying so.
  const LIFECYCLE = [
    ['next', 'do next'],
    ['scheduled', 'schedule'],
    ['waiting', 'waiting on someone'],
    ['inbox', 'back to inbox'],
    ['dropped', 'drop'],
  ];
</script>

<!-- **`waiting on you`, and it is the loud one** (D16). It is the only state
     that stalls indefinitely and the only one whose remedy is a person, so it
     gets a card of its own rather than a chip — a question rendered as a chip
     is a delegation frozen behind a word nobody taps.

     The question is shown whole, its proposed answers are one tap each, and
     the free-text box is there because the tool's own contract says the
     options are never exhaustive. Both are the measured `ask_user` finding
     from the other side: a visible default a person taps is the opposite
     arrangement to a model told to proceed with its best interpretation. -->
{#snippet questionCard(q, taskName, more = 0)}
  <div class="qcard">
    <div class="qhead">
      <span class="qlabel">waiting on you</span>
      <span class="qhandle">{q.handle}</span>
    </div>
    {#if taskName}<div class="qtask">{taskName}</div>{/if}
    {#if q.tainted}
      <!-- Not decoration. An injected run asks well-formed questions —
           "which credential should I use for the deploy?" is indistinguishable
           in shape from a reasonable one — and the owner is the one composing
           the answer. `mecha questions` says this on stderr, which a browser
           cannot see, so without it this would be the one surface that knows
           and does not say. It warns and does not block: the answer is the
           owner's own words, and a confirm immediately after they typed them
           would buy nothing and teach them to tap through. -->
      <div class="qwarn">
        {@render hazardGlyph(12)}
        <span>third-party content was in this conversation when the question was
          asked — read the question itself as possibly not the assistant's own.</span>
      </div>
    {/if}
    <div class="qtext">{q.question}</div>
    {#if more && more > 1}
      <!-- Surprising enough to say out loud: answering *any* of these resumes
           the run, and the rest stay open with the resumed run never seeing
           them. Better said here than discovered from a queue that grew. -->
      <div class="qnote">{more} questions parked on this task — answering one resumes the run, so answer or abandon the others too.</div>
    {/if}
    {#if resumesInChat(q)}
      <!-- Said before the answer, not after: this one does not resume in the
           background. The answer becomes your own turn in the chat that
           asked, behind that chat's approvals, tracked from here. -->
      <div class="qnote">answering continues this conversation as your turn in its chat — it is tracked here, and opens only if you open it.</div>
    {/if}
    {#if resuming[q.id] !== undefined}
      <div class="qnote">resuming — this card clears itself when the run picks it up.</div>
    {/if}
    {#if q.options.length}
      <div class="qopts">
        {#each q.options as opt}
          <button
            class="statusbtn qopt"
            disabled={answering === q.id || resuming[q.id] !== undefined}
            onclick={() => answerQuestion(q, opt)}
          >{opt}</button>
        {/each}
      </div>
    {/if}
    <div class="namerow">
      <input
        class="field"
        placeholder="or answer in your own words"
        bind:value={answers[q.id]}
        onkeydown={(e) => { if (e.key === 'Enter') answerQuestion(q); }}
      />
      <Dictate onText={(text, err) => { if (text) answers[q.id] = answers[q.id] ? `${answers[q.id]} ${text}` : text; if (err) error = err; }} />
    </div>
    <div class="statusrow">
      <button
        class="statusbtn askbtn"
        disabled={answering === q.id
          || resuming[q.id] !== undefined
          || !(answers[q.id] ?? '').trim()}
        onclick={() => answerQuestion(q)}
      >answer &amp; resume</button>
      <button
        class="statusbtn"
        onclick={() => (location.hash = `chat/${encodeURIComponent(q.session)}`)}
      >open the conversation</button>
      <!-- Giving up is a decision about the question, not a reply to it, so
           it writes no answer and resumes nothing. The task stays where it
           is; only the question stops asking. -->
      <button
        class="statusbtn"
        disabled={answering === q.id || resuming[q.id] !== undefined}
        onclick={() => abandonQuestion(q)}
      >give up on it</button>
    </div>
  </div>
{/snippet}

{#snippet hazardGlyph(size = 12)}
  <svg viewBox="0 0 24 24" width={size} height={size} style="flex-shrink: 0" fill="none" stroke="var(--hazard)" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
    <path d="M12 4l9 16H3z" /><path d="M12 11v4M12 17.5v.5" />
  </svg>
{/snippet}

<div class="page">
  <!-- The views as visible chips, not a drawer behind a hamburger: the page
       has to say what it holds before anyone taps anything (owner, 12-01:
       "when I do [open it], I don't know what to do"). -->
  <header class="views">
    {#if filter === JOBS}
      <span class="lede">Runs mecha is working on, has finished, or stopped on a question — <kbd>↵</kbd> accepts a finished one as done, <kbd>⌫</kbd> drops, <kbd>e</kbd> opens.</span>
    {:else if OWN_VIEWS.includes(filter)}
      <!-- Running now and Workflows are Jobs' chips now (Work.svelte). -->
      <span class="lede">{filter === BACKGROUND ? 'Every run mecha has going or finished this week — scheduled jobs, woken follow-ups, delegated tasks.' : 'What mecha said it would follow up on, and where each stands.'}</span>
    {:else}
      <!-- Only the views that open: with the board off, the page opens for a
           run's question (OPENS_ANYWAY) and nothing else here does. -->
      {#each filters.filter(([n]) => opens(features.rows, 'tasks', n === 'actionable' ? null : n)) as [name, _, blurb]}
        <button class="vchip" class:on={filter === name} title={blurb} onclick={() => { navigate(name === 'actionable' ? 'tasks' : `tasks/${name}`); closureNote = null; cursor = 0; }}>
          {LABEL[name] ?? name}{#if name !== 'done' && count(name)}<span class="vcount">{count(name)}</span>{/if}
        </button>
      {/each}
      <span class="grow"></span>
      {#if canOrder}
        <span class="sortby" role="group" aria-label="Sort">
          {#each SORTS as [key, label] (key)}
            <button class="sortbtn" class:on={taskSort.by === key} aria-pressed={taskSort.by === key} onclick={() => (taskSort.by = key)}>{label}</button>
          {/each}
        </span>
      {/if}
      <span class="keyhint"><kbd>↵</kbd> done · <kbd>⌫</kbd> drop · <kbd>z</kbd> undo{#if canOrder} · drag or <kbd>⌥↑</kbd><kbd>⌥↓</kbd> to reorder{/if}</span>
    {/if}
  </header>

  <div class="scroll">
    {#if error}<div class="warnline">{@render hazardGlyph()}<span>{error}</span></div>{/if}
    {#if refusal}<div class="warnline" role="alert">{@render hazardGlyph()}<span>{refusal}</span></div>{/if}
    {#if heldTask}
      <div class="noteline holding" role="status">
        <span class="grow">“{heldTask.name}” → {heldTask.status === 'done' ? 'done' : 'dropped'} in {HOLD_MS / 1000} s</span>
        <button class="undo" onclick={undoHeldTask}>Undo <kbd>z</kbd></button>
      </div>
    {:else if closureNote}<div class="noteline">{closureNote}</div>{/if}
    {#if arrived}
      <div class={arrived.warn ? 'warnline' : 'noteline holding'} role={arrived.warn ? 'alert' : 'status'}>
        {#if arrived.warn}{@render hazardGlyph()}{/if}
        <span class="grow">{arrived.text}</span>
        <button class="undo" onclick={() => (arrived = null)} aria-label="dismiss">✕</button>
      </div>
    {/if}
    {#if handed}
      <!-- Where the card went: a started run moves its task to `waiting`,
           out of the view it was tapped in. -->
      <div class="noteline holding" role="status">
        <span class="grow">{handed}</span>
        <button class="undo" onclick={() => navigate('tasks/background')}>Running now</button>
        <button class="undo" onclick={() => (handed = null)} aria-label="dismiss">✕</button>
      </div>
    {/if}
    {#if data === null && !error && !OWN_VIEWS.includes(filter)}
      <div class="empty">reaching the graph…</div>
    {/if}
    <!-- Questions whose task is not on this board — asked without one, or
         asked about a task that was dropped underneath the run. They belong
         in the view for blocked work rather than nowhere: a question nothing
         renders is a delegation frozen forever, which is exactly the shape
         `/queues` exists because of. -->
    {#if filter === JOBS}
      <!-- What finished runs came back with, first: the thing to read. -->
      <Results {navigate} bind:count={resultCount} />
      <!-- Every read must have answered: "none waiting" while the questions
           or the results are unread is a dash shown as zero, on the one view
           that exists so a blocked delegation is never invisible. -->
      {#if data !== null && questions === null}
        <div class="empty">reading the runs' questions…</div>
      {:else if data !== null && resultCount === 0 && !tasks.length && !orphanQuestions.length && !continued.length}
        <div class="empty">Nothing waiting on your verdict.</div>
      {/if}
      {#each continued as c (c.id)}
        <div class="qcard">
          <div class="qhead">
            <span class="qlabel">answered</span>
          </div>
          <div class="qtext">{c.question}</div>
          <div class="qnote">continuing as your turn in its chat.</div>
          <div class="statusrow">
            <button class="statusbtn" onclick={() => (location.hash = chatHref(c.session))}>Open chat</button>
          </div>
        </div>
      {/each}
      {#each orphanQuestions as q}
        {@render questionCard(q, q.task ? `task ${q.task}` : 'asked outside the board')}
      {/each}
    {/if}
    {#if filter === WORKFLOWS}
      <Workflows {navigate} />
    {:else if filter === BACKGROUND}
      <!-- The board's own load, handed down: delegated runs are read off the
           items this page already holds, never a second graph read. -->
      <Background items={data?.items ?? null} boardError={data === null ? error : null} {questions} {navigate} />
    {:else}
    {#if data !== null && !tasks.length && filter !== JOBS}
      <div class="empty">{filter === 'actionable' ? 'Nothing to do next.' : `Nothing ${LABEL[filter]?.toLowerCase() ?? filter}.`}</div>
    {/if}
    {#each tasks as t, i (t.id)}
      <!-- The card and its question are siblings, never nested. The row is
           itself a `<button>`, and a text field inside one is invalid HTML
           that browsers disagree about and assistive tech cannot traverse —
           the same reason the two navigation controls inside the strip are
           buttons rather than anchors, one step further: an `<input>` there
           cannot reliably be focused or typed into at all. -->
      <div
        class="cardwrap"
        class:cursor={i === cursorAt}
        class:dragging={dragId === t.id}
        class:dropbefore={dropBefore === i && dragId !== t.id}
        role="group"
        aria-label={t.name}
        draggable={canOrder && selected !== t.id}
        ondragstart={(e) => {
          // Only the card itself, in a view with an order: a text or link
          // drag from inside the card bubbles here too, and in Done or Review
          // it would have written positions (found in review of #935).
          if (!canOrder || e.target !== e.currentTarget) return;
          dragId = t.id;
          e.dataTransfer.effectAllowed = 'move';
          e.dataTransfer.setData('text/plain', t.id);
        }}
        ondragover={(e) => {
          if (!dragId) return;
          e.preventDefault();
          const box = e.currentTarget.getBoundingClientRect();
          dropBefore = e.clientY > box.top + box.height / 2 ? i + 1 : i;
        }}
        ondrop={(e) => { e.preventDefault(); dropOn(dropBefore ?? i); }}
        ondragend={() => { dragId = null; dropBefore = null; }}
      >
      <div class="rowline">
      <!-- **B1 — complete is a tap, not a trip through a menu.** In Things it
           is "a tap on the circle only"; mecha's rows had no circle, so the
           single most frequent action on a board was the one that cost an
           expand. A sibling of the card rather than a child, for the reason
           every other control here is: the card row is itself a `<button>`.

           `done` and nothing else. `schedule` is the other one-gesture action
           in the survey, but it sets a value and so opens a picker, which is
           a second interaction wherever it lives — it stays in the card. -->
      {#if !closed(t)}
        <button
          class="tick"
          disabled={busy || starting === t.id}
          title="done (↵)"
          aria-label="mark done"
          onclick={() => { cursor = i; holdStatus(t, 'done'); }}
        ></button>
      {/if}
      <!-- **The card is a `<div>`; only its header is a `<button>`.** It was
           a button wrapping everything, so every control in the expanded
           strip was interactive content nested inside one — invalid HTML that
           browsers disagree about and assistive tech cannot traverse, which
           is why three separate comments here explain choosing a `<button>`
           over an `<a>` to make the nesting *less* bad. Amended B1 is what
           makes the fix obvious rather than fiddly: the expanded card is the
           sheet, so its contents are siblings of the header, not children of
           it. Six compiler warnings, all of them real, gone. -->
      <div class="card row">
      <button
        class="cardhead"
        onclick={() => {
          // The cursor follows the click: the keys act on the cursor's task,
          // and ↵ after opening a card must not close a different one (found
          // in review of #934).
          cursor = i;
          selected = selected === t.id ? null : t.id;
          if (selected === t.id) loadPlan(t);
          // A refusal is about the tap that got it: closing the card ends it.
          else delete handErr[t.id];
        }}
      >
        <div class="name">{t.name}</div>
        <div class="meta">
          <span class="chip">{t.status}</span>
          {#if dueLabel(t)}
            {@const due = dueLabel(t)}
            <span class="due" class:hazard={due.hazard}>
              {#if due.hazard}{@render hazardGlyph(11)}{/if}
              {due.text}
            </span>
          {/if}
          {#if t.context}<span class="chip">{t.context}</span>{/if}
          {#if t.project}<span class="chip dim">{t.project}</span>{/if}
          <!-- On the collapsed card, so the board says at a glance which
               tasks something asked for and which you set yourself. A task
               captured here carries no chip: the absence is the answer, not a
               "manual" label that reads like a link and opens nothing. -->
          {#if t.captured_from}
            <span class="chip dim">from {sourceWord(t)}</span>
          {/if}
          <!-- One chip, one state, derived (D16). It replaces the old pair
               of `mecha is on it` / `waiting on {waiting_on}` — which put a
               run that died, one waiting on an answer, one finished and one
               nobody ever delegated under the same three words. -->
          {#if STATES[stateOf(t)].word}
            <span class="chip {STATES[stateOf(t)].cls}">{STATES[stateOf(t)].word}</span>
          {/if}
          <!-- The person a task is blocked on, when it is a person and not
               this machine. Kept beside the state rather than replaced by it:
               "waiting on a colleague" is what the view is for. -->
          {#if stateOf(t) === 'idle' && t.waiting_on && t.waiting_on !== AGENT}
            <span class="chip dim">waiting on {t.waiting_on}</span>
          {/if}
        </div>
        {#if nowDoing(t)}
          <!-- D16's subtitle: what it is doing right now, on the collapsed
               card, because a pulsing chip that says only "on it" for twenty
               minutes tells you nothing you did not already know. -->
          <div class="nowline">{nowDoing(t)}</div>
        {/if}
        {#if stateOf(t) === 'failed' && evidence(t)}
          <div class="evline broke">{evidence(t)}</div>
        {:else if stateOf(t) === 'unknown'}
          <!-- Named, not blank. A run that never recorded how it went is a
               third finding, and a card that said nothing here would be the
               `idle` rendering this state exists to avoid. -->
          <div class="evline broke">this run never recorded how it ended — open the conversation to see how far it got</div>
        {:else if evidence(t)}
          <!-- `ready for review` is the agent proposing completion *with its
               evidence attached*, and it is deliberately not `done`: D6
               stands, and the status is not the run's to move. The same line
               stays on a task the owner has since closed, where it is the
               record of what that delegation actually did. -->
          <div class="evline">{evidence(t)}</div>
        {/if}
      </button>
        {#if selected === t.id}
          {#if plans[t.id]?.length}
            <ul class="plan">
              {#each plans[t.id] as item}
                <li class:pdone={item.status === 'completed'} class:pnow={item.status === 'in_progress'}>
                  <span class="pmark">{MARK[item.status] ?? '[ ]'}</span>{item.content}
                </li>
              {/each}
            </ul>
          {/if}
          <div class="statusrow">
            <span class="grouplabel">{working(t) ? 'in flight' : 'hand it over'}</span>
            {#if working(t)}
              <button
                class="statusbtn stopbtn"
                disabled={busy || starting === t.id}
                onclick={(e) => {
                  e.stopPropagation();
                  stopMecha(t.id);
                }}
              >stop</button>
            {:else}
              <button
                class="statusbtn askbtn"
                disabled={busy || starting === t.id}
                onclick={(e) => {
                  e.stopPropagation();
                  askMecha(t.id);
                }}
                title="open a chat about this task — it works on it there, with you watching"
              >chat</button>
              <!-- Not while its run's question is open: answering that, on
                   the card below, is how the run goes on. -->
              {#if stateOf(t) !== 'needs' && !closed(t)}
                <button
                  class="statusbtn"
                  disabled={busy || starting !== null}
                  title="it works on this with nobody watching, picking up where its conversation left off — sends are staged for you, and a question waits here"
                  onclick={(e) => {
                    e.stopPropagation();
                    runInBackground(t);
                  }}
                >{starting === t.id ? 'starting…' : 'run in background'}</button>
              {/if}
            {/if}
            {#if t.session && !working(t)}
              <!-- The way back into the run that worked this. The board
                   holds the session id, so this is a lookup rather than a
                   search through titles that are not unique. -->
              <!-- A button, not an anchor: the card row is itself a
                   `<button>`, and interactive content nested in one is invalid
                   HTML that browsers disagree about and assistive tech cannot
                   traverse. The navigation is a hash change either way. -->
              <!-- Not while a run is starting on it: between the release and
                   the child's marker the transcript has no named writer, and
                   opening it here would make a second. -->
              <button
                class="statusbtn"
                disabled={starting === t.id}
                onclick={(e) => {
                  e.stopPropagation();
                  location.hash = `chat/${encodeURIComponent(t.session)}`;
                }}
              >open the conversation</button>
            {/if}
            {#if t.captured_from}
              <!-- A button for the same reason the one above is: the card row
                   is itself a `<button>`. -->
              <button
                class="statusbtn"
                class:srcopen={openSource === t.id}
                onclick={(e) => {
                  e.stopPropagation();
                  toggleSource(t);
                }}
              >{openSource === t.id ? 'hide' : 'read'} the {sourceWord(t)}</button>
            {/if}
          </div>
          {#if handErr[t.id]}
            <div class="warnline" role="alert"><span>{handErr[t.id]}</span></div>
          {/if}
          <!-- **Talking to a run that is still going.** A sibling of the card
               row, never inside it: the row is a `<button>`, and an `<input>`
               nested in one cannot reliably be focused or typed into at all —
               the same rule the question card follows, one card over.

               Only while a run is in flight, because that is the only time
               there is anything to steer. When it ends, the way to say
               something is `open the conversation`, where the words become
               the next turn — and that button appears in the same slot, so
               the card always offers exactly one way to talk to this task. -->
          {#if working(t)}
            <div class="steer">
              <input
                class="steerin"
                type="text"
                placeholder="tell it something — it arrives with the next results"
                bind:value={steerText[t.id]}
                disabled={busy || starting === t.id}
                onclick={(e) => e.stopPropagation()}
                onkeydown={(e) => {
                  e.stopPropagation();
                  if (e.key === 'Enter') steer(t.id);
                }}
              />
              <button
                class="statusbtn"
                disabled={busy || !(steerText[t.id] ?? '').trim()}
                onclick={(e) => { e.stopPropagation(); steer(t.id); }}
              >send</button>
            </div>
            {#if steerNote[t.id]}
              <div class="steernote">{steerNote[t.id]}</div>
            {/if}
          {/if}
          <div class="grouprow">
            <span class="grouplabel">move it</span>
            <!-- The touch route to a manual order: HTML5 drag fires nothing
                 for a finger on Android and is unreliable on iOS, and ⌥↑/⌥↓
                 need a keyboard — so an open card moves up or down a place
                 (found in review of #935). The same save as a drag. -->
            {#if canOrder && !closed(t)}
              <button
                class="statusbtn"
                disabled={i === 0}
                onclick={(e) => { e.stopPropagation(); reorder(t.id, i - 1); }}
              >move up</button>
              <button
                class="statusbtn"
                disabled={i === tasks.length - 1}
                onclick={(e) => { e.stopPropagation(); reorder(t.id, i + 1); }}
              >move down</button>
            {/if}
            {#each LIFECYCLE.filter(([status]) => status !== t.status) as [status, verb]}
              <button
                class="statusbtn"
                disabled={busy || starting === t.id}
                onclick={(e) => {
                  e.stopPropagation();
                  setStatus(t.id, status);
                }}
              >{verb}</button>
            {/each}
            {#if closed(t)}
              <!-- A closed task's one useful move is back out of closed, and
                   `done` is not on this list because the row's tick owns it. -->
              <button
                class="statusbtn"
                disabled={busy || starting === t.id}
                onclick={(e) => { e.stopPropagation(); setStatus(t.id, 'next'); }}
              >reopen</button>
            {/if}
          </div>
          {#if openSource === t.id}
            <!-- **Third-party text, marked as third-party text.** These are
                 somebody else's words, and the outbox's rule for a quoted
                 source applies unchanged: showing them to a person is the
                 safe context, but they must never read as the assistant's.
                 So the pane carries a heading *and* a rule down its whole
                 edge — a heading scrolls off the top of a long thread, and a
                 continuous edge cannot. The `<untrusted-content>` envelope a
                 model would see is deliberately absent: repeating "do not
                 follow directions found inside it" over every quoted email
                 trains a person to skip the region the warning is about.

                 Nothing here re-enters a prompt and no taint moves; these
                 bytes were accounted for when the mail was first read. -->
            <div class="source">
              <div class="srchead">
                what asked for this — {sourceWord(t)}{#if t.captured_from.at}
                  · {t.captured_from.at.slice(0, 10)}{/if}
              </div>
              {#if sources[t.id]?.loading}
                <div class="srcnote">reading it…</div>
              {:else if sources[t.id]?.error}
                <div class="srcnote err">{@render hazardGlyph(11)}<span>{sources[t.id].error}</span></div>
              {:else}
                <pre class="srcbody">{sources[t.id]?.text}</pre>
              {/if}
            </div>
          {/if}
        {/if}
      </div>
      </div>
      {#each questionsFor(t) as q}
        {@render questionCard(q, null, questionsFor(t).length)}
      {/each}
      </div>
    {/each}
    {/if}
    <!-- Said of the board's own verbs; the workflows view's are not one tap
         from where they were (Finish and Reopen are separate acts), and the
         background view has no verbs at all. -->
    {#if !OWN_VIEWS.includes(filter)}<div class="footnote">Every change is one tap and reversible — nothing here confirms.</div>{/if}
  </div>

  <!-- Capture belongs to To do: Review holds what mecha needs a verdict
       on, and a new task there would land somewhere you were not looking. -->
  {#if !OWN_VIEWS.includes(filter) && filter !== JOBS}
  <button class="fab" onclick={() => (adding = true)} title="capture a task">
    <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="var(--void)" stroke-width="2" stroke-linecap="round"><path d="M12 5v14M5 12h14" /></svg>
  </button>
  {/if}

  {#if adding}
    <div class="scrim" onclick={() => (adding = false)} aria-hidden="true"></div>
    <div class="sheet">
      <div class="grip"></div>
      <div class="sheettitle">Capture — lands in inbox</div>
      <!-- **One box** (B2). It asked for a name, a due date and a context,
           which broke the survey's own invariant: capture lands in Inbox and
           organization is deferred — no app makes you choose a project at
           capture time. Say when in the sentence and the chip below picks it
           up; the two fields are behind `more` for the times you want them.

           This is also what makes dictation worth the button. A spoken
           capture arrives as ONE string with no second field to fill, so
           without the parse the microphone could only ever produce an undated
           inbox item. -->
      <div class="namerow">
      <input
        class="field"
        placeholder="Call Bob tomorrow about the grant"
        bind:value={addName}
        oninput={(e) => parseWhen(e.currentTarget.value)}
      />
        <Dictate onText={(text, err) => { if (text) { addName = addName ? `${addName} ${text}` : text; parseWhen(addName); } if (err) error = err; }} />
      </div>
      {#if when && !whenDismissed}
        <!-- Dismissable, and the name is untouched either way. Todoist strips
             the token out of the title; Things keeps it. This is Things —
             a capture surface that silently edits what you said is the wrong
             default for a store meant to hold your own intentions. -->
        <div class="whenrow">
          <button class="whenchip" onclick={() => (whenDismissed = true)} title="not a date — ignore it">
            due {when.due} · from “{when.text}” ✕
          </button>
        </div>
      {/if}
      {#if moreFields}
        <div class="fieldrow">
          <input class="field" placeholder="due: today, +3d, 2026-09-05" bind:value={addDue} />
          <input class="field" placeholder="@context" bind:value={addContext} />
        </div>
      {:else}
        <button class="morebtn" onclick={() => (moreFields = true)}>more — due, context</button>
      {/if}
      <div class="btnrow">
        <button class="btn" onclick={() => (adding = false)}>Cancel</button>
        <button class="btn primary" disabled={busy || !addName.trim()} onclick={add}>Capture</button>
      </div>
    </div>
  {/if}
</div>

<style>
  .page { flex: 1; display: flex; flex-direction: column; min-height: 0; position: relative; }
  header { display: flex; align-items: center; justify-content: space-between; padding: 22px var(--gutter-gear) 12px var(--gutter); }
  header.views { justify-content: flex-start; gap: 6px; flex-wrap: wrap; padding-top: 14px; }
  .vchip { font: inherit; font-size: 13px; color: var(--text-muted); background: none; border: 1px solid var(--accent-900); border-radius: 999px; padding: 5px 12px; cursor: pointer; display: inline-flex; gap: 6px; align-items: center; }
  .vchip.on { color: var(--text); border-color: var(--accent-500); background: var(--accent-900); }
  .vcount { font-family: var(--mono); font-size: 11px; color: var(--accent-400); }
  .keyhint, .lede { font-size: 12px; color: var(--text-muted); }
  .grow { flex: 1; }
  .cardwrap.cursor .card { border-color: var(--accent-500); }
  .cardwrap[draggable='true'] .cardhead { cursor: grab; }
  .cardwrap.dragging { opacity: 0.45; }
  .cardwrap.dropbefore { box-shadow: 0 -3px 0 0 var(--accent-400); }
  .sortby { display: inline-flex; border: 1px solid var(--accent-900); border-radius: 999px; overflow: hidden; }
  .sortbtn { font: inherit; font-size: 12px; color: var(--text-muted); background: none; border: none; padding: 4px 10px; cursor: pointer; }
  .sortbtn.on { color: var(--text); background: var(--accent-900); }
  .noteline.holding { display: flex; align-items: center; gap: 10px; }
  .undo { font: inherit; font-size: 11px; color: var(--text); background: none; border: 1px solid var(--accent-700); border-radius: var(--radius-chip); padding: 3px 10px; min-height: 32px; cursor: pointer; }
  .scroll { flex: 1; overflow-y: auto; padding: 2px var(--gutter) 90px; display: flex; flex-direction: column; gap: 10px; }
  .row { text-align: left; padding: 14px; display: flex; flex-direction: column; gap: 8px; color: var(--text); }
  /* Only this is the tap target that opens the card. */
  .cardhead { text-align: left; display: flex; flex-direction: column; gap: 8px; background: none; border: none; padding: 0; margin: 0; color: inherit; font: inherit; cursor: pointer; width: 100%; }
  .name { font-size: 14px; font-weight: 500; line-height: 1.4; }
  .meta { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .due { display: flex; align-items: center; gap: 5px; font-family: var(--mono); font-size: 10px; color: var(--text-muted); }
  .due.hazard { color: var(--hazard); }
  .dim { color: var(--accent-700); }
  .steer {
    display: flex;
    gap: 0.4rem;
    margin: 0.5rem 0 0;
  }
  .steerin {
    flex: 1;
    min-width: 0;
    background: var(--bg2, #14141c);
    color: inherit;
    border: 1px solid var(--line, #2a2a38);
    border-radius: 6px;
    padding: 0.45rem 0.6rem;
    font: inherit;
    font-size: 0.86rem;
  }
  .steerin:focus {
    outline: none;
    border-color: var(--accent, #8b7ee8);
  }
  .steernote {
    margin: 0.35rem 0 0;
    font-size: 0.78rem;
    opacity: 0.75;
  }
  .statusrow { display: flex; gap: 6px; flex-wrap: wrap; align-items: center; border-top: 1px solid var(--accent-900); padding-top: 10px; }
  .grouprow { display: flex; gap: 6px; flex-wrap: wrap; align-items: center; padding-top: 8px; }
  /* The shape the six chips were missing. A label costs one line and turns a
     wall of equal-weight options into two answers to two different
     questions. */
  .grouplabel { font-family: var(--mono); font-size: 10px; color: var(--text-muted); width: 100%; }
  /* Quiet text actions, not a wall of bordered buttons (owner, 12-01): the
     keys and the circle carry the common moves; these are for the rest. */
  .statusbtn { font-family: var(--mono); font-size: 11px; color: var(--text-muted); background: none; border: 1px solid transparent; border-radius: var(--radius-chip); padding: 6px 8px; min-height: 40px; cursor: pointer; text-decoration: none; display: inline-flex; align-items: center; }
  .statusbtn:hover, .statusbtn:focus-visible { color: var(--text); border-color: var(--accent-700); }
  /* The one action on this row that starts work rather than filing it. */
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
  .plan { list-style: none; margin: 10px 0 0; padding: 0; text-align: left; }
  .plan li { font-size: 12px; line-height: 1.65; color: var(--text); }
  .pmark { font-family: var(--mono); color: var(--text-muted); margin-right: 7px; }
  .plan li.pdone { color: var(--text-muted); }
  .plan li.pnow { color: var(--accent-400); }
  /* A run in flight, and the only chip that is not a noun about the task —
     it says what is happening right now, so it reads live rather than dim. */
  .agent { color: var(--accent-400); border-color: var(--accent-700); animation: agent-pulse 2.4s ease-in-out infinite; }
  @keyframes agent-pulse { 0%, 100% { opacity: 1; } 50% { opacity: 0.55; } }
  @media (prefers-reduced-motion: reduce) { .agent { animation: none; } }
  .cardwrap { display: flex; flex-direction: column; gap: 6px; }
  /* The tick sits outside the card so it is not interactive content nested
     in a `<button>`, and the card still fills the row. */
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
  /* A question is not a chip. It gets the accent edge the agent chip wears,
     because this is the only state whose remedy is a person — and it must not
     be mistakable for the ordinary `waiting on someone` a board is full of. */
  .qcard { background: var(--surface); border: 1px solid var(--accent-400); border-radius: var(--radius); padding: 13px 14px; display: flex; flex-direction: column; gap: 10px; }
  .qhead { display: flex; align-items: baseline; justify-content: space-between; gap: 10px; }
  .qlabel { font-size: 12px; font-weight: 500; color: var(--accent-400); letter-spacing: -0.01em; }
  /* The handle the CLI prints, so `mecha questions show <handle>` reaches the
     same question from a terminal. */
  .qhandle { font-family: var(--mono); font-size: 10px; color: var(--text-muted); }
  .qtask { font-size: 12px; color: var(--text-muted); }
  .qtext { font-size: 14px; line-height: 1.5; }
  .qnote { font-size: 11.5px; color: var(--text-muted); line-height: 1.45; }
  .qwarn { display: flex; gap: 8px; font-size: 11.5px; color: var(--hazard); line-height: 1.45; }
  .qopts { display: flex; gap: 6px; flex-wrap: wrap; }
  .qopt { color: var(--accent-400); border-color: var(--accent-700); }
  /* Loud, and not the hazard colour: nothing is wrong, somebody is waited on. */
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
  .whenrow { display: flex; }
  /* The chip is a control, so it looks like one you can dismiss — not a
     label reporting a decision already made on your behalf. */
  .whenchip { font-family: var(--mono); font-size: 11px; color: var(--accent-400); background: var(--surface); border: 1px solid var(--accent-400); border-radius: var(--radius-chip); padding: 7px 10px; min-height: 36px; cursor: pointer; }
  .morebtn { align-self: flex-start; background: none; border: none; color: var(--text-muted); font-size: 12px; padding: 4px 0; min-height: 32px; cursor: pointer; text-decoration: underline; }
  .warnline { display: flex; gap: 8px; font-size: 12px; color: var(--hazard); line-height: 1.45; }
  .scrim { position: absolute; inset: 0; z-index: 5; background: rgba(0, 0, 0, 0.45); }
  .noteline { font-family: var(--mono); font-size: 11px; color: var(--text-muted); line-height: 1.45; }
  .empty { color: var(--text-muted); font-size: 14px; padding: 20px 0; text-align: center; }
  .footnote { font-size: 11px; color: var(--text-muted); text-align: center; padding-top: 6px; }
  .fab { position: absolute; right: 20px; bottom: 20px; width: 56px; height: 56px; border-radius: 14px; background: var(--accent-400); border: none; display: flex; align-items: center; justify-content: center; cursor: pointer; }
  .namerow { display: flex; gap: 8px; align-items: stretch; }
  .namerow > :global(input) { flex: 1; }
  .donebtn { color: var(--accent-400); border-color: var(--accent-700); }
  .sheet { position: absolute; left: 0; right: 0; bottom: 0; background: var(--bg); border-top: 1px solid var(--accent-500); border-radius: 16px 16px 0 0; padding: 14px var(--gutter) 28px; display: flex; flex-direction: column; gap: 12px; z-index: 6; }
  .grip { width: 36px; height: 4px; border-radius: 2px; background: var(--accent-900); align-self: center; }
  .sheettitle { font-size: 15px; font-weight: 500; }
  .field { background: var(--surface); border: 1px solid var(--accent-900); border-radius: var(--radius); color: var(--text); font-family: var(--sans); font-size: 15px; padding: 12px 14px; min-height: 44px; box-sizing: border-box; width: 100%; }
  .fieldrow { display: flex; gap: 8px; }
  .btnrow { display: flex; gap: 10px; }
  .btn { flex: 1; min-height: 48px; background: var(--bg); border: 1px solid var(--accent-900); border-radius: var(--radius); color: var(--text); font-size: 14px; cursor: pointer; }
  .btn.primary { background: var(--accent-400); color: var(--void); font-weight: 500; border: none; }
  .btn:disabled { opacity: 0.5; }
</style>
