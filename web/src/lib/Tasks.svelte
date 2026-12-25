<script>
  import { onDestroy } from 'svelte';
  import { apiFetch as fetch } from './api.js';
  import { SvelteSet } from 'svelte/reactivity';
  import TaskForm from './TaskForm.svelte';
  import ProjectName from './ProjectName.svelte';
  import AskRow from './AskRow.svelte';
  import { checklist, revealTask, sections, readFolds, writeFolds, pendingRows, taskChanges, heldProjects } from './projects.js';
  import { features } from './features.svelte.js';
  import { featureOff, opens } from './features.js';
  import { isActionable, isJob, placeMove } from './home-view.js';
  import { taskSort } from './task-sort.svelte.js';
  import { verbOf, isHeldRepeat } from './keymap.js';
  import { HOLD_MS } from './mail-queue.svelte.js';
  import { boardColumns, cachedPlan, capturesTask, closed, commentAction, filterTasks, orderTasks, running, taskRoute, taskTitle, taskView, waitOf } from './task-view.js';
  import TaskControls from './TaskControls.svelte';
  import TaskBoard from './TaskBoard.svelte';
  import TaskCard from './TaskCard.svelte';
  import { handedLine, notRunningLine, takeBoardNote } from './job-handoff.js';
  import Results from './Results.svelte';
  import { chatHref, PLAN_VIEW, watchTaskPlans } from './question-resume.js';
  import { askKey, askGaps, questionsOf, readAsks } from './asks.js';
  import { post, questionActions, questionState, RESUME_GRACE_POLLS, startTask, steerTask, stopTask, writeTask } from './run-actions.js';
  import RunQuestion from './RunQuestion.svelte';
  // The graph owns the board. Only the pending change and form drafts
  // live here so reloading always picks up edits from other surfaces.
  let data = $state(null);
  let error = $state(null);
  // The appraisal of the task just closed, when there was one (S8).
  let closureNote = $state(null);
  // The view comes from the route (`#tasks/waiting`, `#tasks/jobs`),
  // so home can land on one and Back returns to the last. Derived, never
  // copied into state: App does not remount this component on a hash change
  // (Review.svelte records the trap), and every view chip navigates.
  // `scope` splits the board between the merged tab's two halves (owner's
  // ruling, 2026-12-01): `todo` opens on projects, `jobs` the delegated runs
  // still open (`isJob`) and the questions runs asked (Work.svelte).
  let { initial = null, navigate = () => {}, scope = 'todo' } = $props();
  let selected = $state(null);
  let preferredQuestion = $state(null);
  let form = $state(null);
  let naming = $state(false);
  let projects = $state(null);
  let projectWarning = $state('');
  let folds = $state(readFolds());
  let openAsk = $state(null);
  const grouped = $derived(todo && projects !== null);
  const whose = $derived(view.whoseChosen ? view.whose : 'both');
  const listings = $derived(projects?.map(p => heldTask?.path === 'projects/archive' && heldTask.body.id === p.node_id
    ? { ...p, status: 'archived' } : p));
  function fold(key) {
    folds[key] = !folds[key];
    writeFolds(folds);
  }

  function newTask(p) {
    form = { project_id: p?.node_id };
  }

  function created(p) {
    projects = [p, ...(projects ?? []).filter(other => other.node_id !== p.node_id)];
    load();
  }

  async function capture(fields) {
    const answer = await post('/api/tasks/add', fields);
    if (answer?.warning) arrived = { warn: true, text: answer.warning };
    if (answer?.run) handed = handedLine(fields.name, answer.run);
    generation++;
    await load();
    if (fields.lane != null || !projects) watch();
  }

  async function quick(name, project) {
    try {
      await capture({ name, project });
      return true;
    } catch (e) {
      arrived = { warn: true, text: e.message };
      return false;
    }
  }

  async function saveForm(fields) {
    if (!form.id) {
      if (!fields.notes) delete fields.notes;
      await capture(fields);
    } else {
      const t = form;
      const { name, lane, project, ...rest } = taskChanges(t, fields);
      const destination = projects?.find(p => p.node_id === project);
      if (project && !destination) throw new Error('That project is unavailable. Choose another project.');
      // Changing lanes on an existing task must never call Start.
      if (Object.keys(rest).length) {
        await writeTask(t.id, rest);
        if ('notes' in rest) delete notes[t.id];
      }
      if (name) await post('/api/tasks/rename', { id: t.id, name });
      if (lane) await writeTask(t.id, { lane });
      generation++;
      await load();
      if (project !== undefined) file(t, destination);
    }
    form = null;
  }

  function holdCommand(command) {
    if (heldTask) commitHeldTask();
    heldTask = { ...command, timer: setTimeout(commitHeldTask, HOLD_MS) };
  }

  function file(t, p) {
    if ((t.project_id ?? null) === (p?.node_id ?? null)) {
      if (t.parked_at) bringBack(t);
      return;
    }
    holdCommand({ path: 'project', body: { task: t.id, project: p?.node_id ?? '' }, id: t.id,
      bringBack: !!t.parked_at, message: p ? 'Moved to ' + p.name : 'Moved out of its project' });
  }

  function bringBack(t) {
    holdCommand({ path: 'bring-back', body: { task: t.id }, id: t.id, message: 'Brought back from Someday' });
  }

  async function editProject(verb, p, fields) {
    if (verb === 'archive') {
      holdCommand({ path: 'projects/archive', body: { id: p.node_id }, message: 'Archived. Its tasks are kept.' });
      return;
    }
    try {
      if (verb !== 'refresh') await post('/api/tasks/projects/' + verb, { id: p.node_id, ...fields });
      generation++;
      await load();
    } catch (e) {
      arrived = { warn: true, text: e.message };
    }
  }
  let busy = $state(false);

  // While an order is being written, the run watcher's 5 s poll must not
  // replace the optimistic list with a half-written one and snap it back
  // mid-save (found in review of #935). Only the poll waits: a deliberate
  // reload — after closing a task, adding one, answering a question — is
  // never skipped, or a task just completed reappears as open (review).
  let ordering = 0;
  let generation = 0;
  async function load({ poll = false, planId } = {}) {
    const before = generation;
    try {
      const withProjects = todo;
      const res = await fetch(withProjects ? '/api/tasks?projects=true' : '/api/tasks');
      if (!res.ok) {
        // Results is also the landing for #review with the board off.
        // Its runs and questions still load even when this read refuses.
        const text = (await res.text()).trim();
        throw new Error(featureOff(res.status, text) ? 'The task board is off.' : text);
      }
      const next = await res.json();
      let list = null, warning = '', failed = false;
      if (withProjects) {
        if (next.projects_supported === false) warning = 'Update mecha-graph to use projects.';
        else {
          try {
            const response = await fetch('/api/tasks/projects');
            if (!response.ok) throw new Error();
            list = await response.json();
            if (!Array.isArray(list)) throw new Error();
          } catch {
            failed = true;
          }
        }
      }
      // A poll started before a note or flag save may still hold its old value.
      if (poll && (ordering || before !== generation)) return;
      const listed = heldProjects(projects, list, failed);
      projects = listed.projects;
      projectWarning = listed.warning ?? warning;
      data = next;
      error = null;
    } catch (e) {
      error = String(e?.message ?? e);
    }
    await loadQuestions();
    if (planId && !left && initial === PLAN_VIEW && data && (planId.task || (questions && !error))) {
      const q = questions?.find((q) => q.id === planId && q.kind === 'plan');
      const task = data.items.find((t) => t.id === (planId.task ?? q?.task));
      if (task) {
        // A task can have moved since the run parked.
        const list = filters.find(([, matches]) => matches(task))?.[0] ?? 'waiting';
        if (grouped) folds = revealTask(task, projects, folds);
        else if (filter !== list) change({ list, whose: 'both' }, true);
        preferredQuestion = q?.id ?? null;
        selected = task.id;
        cursor = { id: task.id, index: 0 };
        loadPlan(task);
        if (planId.task) {
          requestAnimationFrame(() => document.querySelector('.cardhead[aria-expanded="true"]')?.scrollIntoView({ block: 'start' }));
        }
      }
    }
  }
  // **What a delegated run got stuck on** (D13). A run that needed a decision
  // ended rather than waiting, and until this the only place to answer was a
  // terminal — so the phone could start a delegation and never finish one.
  //
  // Read beside the board rather than folded into it: the board is the
  // graph's store reached over MCP and this one is mecha's own, so they are
  // two reads that happen to be drawn on one card. `null` until the first
  // answers, because "no questions" and "have not looked" are different
  // things and only one of them should quiet the card.
  let asks = $state();
  const questions = $derived(questionsOf(asks));
  const uncertain = $derived(!asks || asks.gaps.includes('questions'));
  // **All of them, not the first.** A run can park more than one — several
  // `ask_user` calls in one turn all park — and rendering `find` left the
  // rest reachable from nowhere, which is the shape a queue grows in. The
  // seed asks for one question covering everything; nothing enforces it, so
  // the card does not assume it.
  const questionsFor = (t) => (questions ?? []).filter((q) => q.task === t.id);

  // Open questions whose task is not on this board at all — a run that asked
  // without a task, or one whose task was dropped underneath it. They would
  // otherwise be reachable from nowhere, which is how a queue reaches 6,434
  // items, so they get their own cards in the view for blocked work.
  const orphanQuestions = $derived.by(() => {
    const known = new Set((data?.items ?? []).map((t) => t.id));
    return (questions ?? []).filter((q) => !q.task || !known.has(q.task));
  });

  let asksRequest = 0;
  async function loadQuestions() {
    const mine = ++asksRequest;
    const next = await readAsks().catch(() => null);
    if (mine !== asksRequest) return;
    asks = next;
    if (!uncertain) actions.reconcile(questions);
  }

  // A decision can also land through Autopilot or another tab.
  $effect(() => {
    if (!selected && filter !== JOBS) return;
    const refresh = () => {
      if (!watching && document.visibilityState === 'visible') loadQuestions();
    };
    const timer = setInterval(refresh, 15000);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', refresh);
    };
  });

  const replies = $state(questionState());
  $effect(() => actions.attach());
  const actions = questionActions(replies, {
    load, watch,
    report: (why, q) => {
      if (q?.task && tasks.some((t) => t.id === q.task)) problems[q.task] = why;
      else error = why;
    },
  });
  const continued = $derived(replies.continued);

  // Drafts belong to the task. Moving between layouts or polling a new
  // board must not discard the words left behind by a refusal.
  let comments = $state({});
  let notes = $state({});
  let saving = $state({});
  let problems = $state({});
  let feedback = $state({});

  async function save(id, fields) {
    if (saving[id]) return;
    saving[id] = true;
    delete problems[id];
    try {
      await writeTask(id, fields);
      generation++;
      if ('notes' in fields && notes[id] === fields.notes) delete notes[id];
      // Re-read the offer or the confirmation of the owner's exact notes.
      if ('shape' in fields || 'lane' in fields || 'notes' in fields) {
        await load();
        return;
      }
      const row = data.items.find((t) => t.id === id);
      if (row) Object.assign(row, fields);
    } catch (e) {
      problems[id] = String(e?.message ?? e);
    } finally {
      delete saving[id];
    }
  }

  function sendComment(t) {
    const text = comments[t.id]?.trim();
    if (!text || busy) return;
    const action = commentAction(t, uncertain ? null : questionsFor(t));
    if (action === 'steer') steer(t.id, text);
    if (action === 'start') runInBackground(t, text);
  }

  async function steer(id, text) {
    busy = true;
    delete feedback[id];
    try {
      await steerTask(id, text);
      delete comments[id];
      feedback[id] = 'Queued for the next tool results.';
    } catch (e) {
      // The refusal worth wording carefully: a run that ended between the
      // page's last poll and this tap. The words stay in the box.
      feedback[id] = String(e?.message ?? e);
    } finally {
      busy = false;
    }
  }

  // The GTD views. Each carries what it MEANS (the chip's title), because
  // 'waiting' as a bare word explained nothing.
  const filters = [
    // Shared with home's Tasks card, which counts what this view shows.
    ['actionable', isActionable, 'do next, or newly captured'],
    ['working', (t) => t.status === 'working', 'work you have started'],
    ['scheduled', (t) => t.status === 'scheduled', 'has a date; surfaces then'],
    ['waiting', (t) => t.status === 'waiting', 'blocked on someone else'],
    ['done', (t) => t.status === 'done' || t.status === 'dropped', 'finished or dropped'],
  ];
  // Review's agent jobs: every open delegated task, whatever its status,
  // and the questions runs asked (`#tasks/jobs`).
  const JOBS = 'jobs';
  // How many results are unread (Results.svelte); null until
  // that list has answered.
  let resultCount = $state(null);
  const LABEL = { actionable: 'Next', working: 'Working', scheduled: 'Scheduled', waiting: 'Waiting', done: 'Done' };
  const view = $derived(taskView(initial, taskSort.by));
  const filter = $derived(scope === 'jobs' || initial === JOBS ? JOBS : view.list);
  const todo = $derived(filter !== JOBS);
  const board = $derived(todo && view.board);

  function change(patch, replace = false) {
    if (!todo) return;
    const next = { ...view, ...patch };
    if (patch.order) taskSort.by = patch.order;
    // Bare #tasks is Home's own Next list. The board starts with both
    // owners until the reader has chosen whose tasks to see.
    if (patch.whose) next.whoseChosen = true;
    if (!grouped && !next.board && next.whose === 'mecha' && (patch.whose || patch.board === false)) next.list = 'waiting';
    navigate(taskRoute(next), { replace });
  }
  const planView = $derived(initial === PLAN_VIEW);
  $effect(() => {
    scope;
    if (planView) return watchTaskPlans((planId) => load({ planId }));
    load();
  });
  const visible = $derived(pendingRows(data?.items ?? [], heldTask, projects ?? []).filter(t => !closing.has(t.id) && (grouped || !t.parked_at)));
  const filtered = $derived(filterTasks(visible, view));
  const columns = $derived(grouped ? sections(listings, visible, { folds, whose, board })
    : boardColumns(filtered, view.order).map(c => ({ ...c, key: c.status, open: true })));
  function siblings(t) {
    if (!grouped) return tasks;
    const group = columns.find(c => c.filing && c.rows.some(row => row.id === t.id));
    return group?.rows.filter(row => !closed(row)) ?? [];
  }
  function listFor(name) {
    const pred = filters.find(([n]) => n === name)[1];
    return filtered.filter(pred);
  }
  const tasks = $derived.by(() => {
    if (!todo) return filter === JOBS ? visible.filter(isJob) : [];
    if (board || grouped) return columns.flatMap((c) => c.rows);
    const rows = listFor(filter);
    return filter === 'done' ? rows : orderTasks(rows, view.order);
  });
  // Renumber only a full list. A filtered subset would overwrite the
  // positions of tasks hidden by Now or mix them with delegated work.
  const canOrder = $derived(todo && !board && !data?.truncated && (grouped ? whose === 'both' : filter !== 'done' && !view.now && view.whose === 'mine'));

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
    const row = tasks.find(t => t.id === id);
    if (!row) return;
    const { order, moves } = placeMove(siblings(row), id, to);
    if (!moves.length) return;
    if (grouped) {
      holdCommand({ moves, message: 'Moved ' + taskTitle(row).title });
      cursor = { id, index: 0 };
      return;
    }
    const at = new Map(moves.map((m) => [m.task, m.position]));
    // Shown at once: the board answers in a moment, the hand has moved on.
    for (const t of data?.items ?? []) if (at.has(t.id)) t.position = at.get(t.id);
    // The sort the owner was on before this run of moves began, restored if
    // a save is refused: a failed first drag must not leave the view on "My
    // order" with nothing stored under it (found in review of #935). Taken
    // only when no save is in flight, or a second quick move would read the
    // "mine" the first one just set.
    if (ordering === 0) sortBeforeOrdering = view.order;
    change({ order: 'mine' }, true);
    pointAt(order.findIndex((t) => t.id === id));
    await writeOrder(moves);
  }
  async function writeOrder(moves) {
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
      if (grouped) await load();
    } catch (e) {
      ordering -= 1;
      // Reload first, then say why: `load` clears `error` on success, so the
      // refusal set before it never painted (found in review of #935).
      // "May not have been saved in full": the server writes one move at a
      // time and stops at the first refusal, and a timed-out request may
      // have finished anyway — so some of it can have landed. The reload
      // below shows what the board holds now.
      const why = `The new order may not have been saved in full: ${String(e?.message ?? e)}`;
      if (taskSort.by === 'mine') taskSort.by = sortBeforeOrdering;
      if (view.order === 'mine') change({ order: sortBeforeOrdering }, true);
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
  // ---- keys and held changes (keymap.js) ----
  //
  // ↵ and `a` mark the task under the cursor done, ⌫ drops it, `e` opens it,
  // `z` takes back the last change. Every change is held HOLD_MS before it
  // reaches the board — the row leaves at once, and `z` or Undo cancels —
  // and the circle goes through the same hold, so there is one way to close
  // a task. Leaving the page commits a held change; nothing is lost.
  // Marking Now can reorder the card just opened. Keep the keys on that
  // task and use its old place only when it leaves the view.
  const places = $derived(new Map(tasks.map((t, i) => [t.id, i])));
  let cursor = $state(null);
  function pointAt(i) {
    cursor = { id: tasks[i]?.id, index: i };
  }
  let refusal = $state(null); // a press the board would not take, and why
  let refusalTimer;
  // A new list (another view, To do ↔ Review) starts the cursor at the top:
  // the old index would point at an unrelated row, and the scroll effect
  // cannot notice an index that did not change (found in review of #934).
  const selection = $derived([filter, board, view.whose, view.now].join('/'));
  $effect(() => {
    selection;
    cursor = null;
  });
  let heldTask = $state(null); // { id, name, status, timer }
  const cursorAt = $derived(places.get(cursor?.id) ?? Math.max(0, Math.min(cursor?.index ?? 0, tasks.length - 1)));
  function holdStatus(t, status) {
    // Not under a run still working it: closing its task would take the
    // board out from under the agent mid-turn (found in review of #934).
    // Stop the run first — the card's own *stop* — then rule on it.
    // A stalled run is already gone, and moving its task is the remedy the
    // card names — so it is not refused (found in review of #934).
    if (t.parked_at) return;
    if (running(t) || starting === t.id) {
      // Its own line, not `closureNote`: the hold banner shadows that, and a
      // reload clears it — a refused press must always say so (found in
      // review of #934).
      refusal = `${taskTitle(t).title}: mecha is still working on it — stop the run first, then mark it.`;
      clearTimeout(refusalTimer);
      refusalTimer = setTimeout(() => (refusal = null), 6000);
      return;
    }
    delete problems[t.id];
    if (!grouped && t.reply_owed && status === 'done') {
      setStatus(t.id, status);
      return;
    }
    holdCommand({ id: t.id, name: taskTitle(t).title, status, tick: grouped && checklist(t) && status !== 'dropped' });
    if (selected === t.id && !(t.reply_owed && status === 'done')) selected = null;
  }
  // Past the hold and on its way: still hidden until the reload that
  // `setStatus` ends with, or the row comes back for a round trip with its
  // old status (found in review of #934).
  const closing = new SvelteSet();
  async function commitHeldTask() {
    const h = heldTask;
    if (!h) return;
    clearTimeout(h.timer);
    heldTask = null;
    if (h.moves) {
      data.items = pendingRows(data.items, h, projects);
      return writeOrder(h.moves);
    }
    if (h.path) {
      if (h.id) data.items = pendingRows(data.items, h, projects ?? []);
      else if (projects) projects = projects.map(p => p.node_id === h.body.id ? { ...p, status: 'archived' } : p);
      ordering++;
      try {
        await post('/api/tasks/' + h.path, h.body, true);
        if (h.bringBack) {
          try {
            await post('/api/tasks/bring-back', { task: h.id }, true);
          } catch (e) {
            arrived = { warn: true, text: 'Project saved. Could not bring this task back from Someday. ' + e.message };
          }
        }
      } catch (e) {
        arrived = { warn: true, text: e.message };
      } finally {
        ordering--;
        generation++;
        await load();
      }
      return;
    }
    if (h.tick) data.items = pendingRows(data.items, h, projects);
    else closing.add(h.id);
    try {
      await setStatus(h.id, h.status);
      if (h.tick && problems[h.id]) {
        arrived = { warn: true, text: problems[h.id] };
        await load();
      }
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
    if (h.moves) post('/api/tasks/order', { moves: h.moves }, true).catch(() => {});
    else if (h.path) {
      post('/api/tasks/' + h.path, h.body, true).catch(() => {});
      if (h.bringBack) post('/api/tasks/bring-back', { task: h.id }, true).catch(() => {});
    } else writeTask(h.id, { status: h.status }, true).catch(() => {});
  }
  $effect(() => {
    window.addEventListener('pagehide', flushOnLeave);
    return () => window.removeEventListener('pagehide', flushOnLeave);
  });
  function onKey(e) {
    // Not while the capture sheet is open: a key that leaves its box (a
    // click on the sheet takes the focus off it) must not reach the board,
    // where `a` or ⌫ would close a task hidden behind the scrim (found in
    // review of #934; the Outbox and the desk gate their modes the same way).
    if (form || e.defaultPrevented) return;
    const tg = e.target;
    const typing = tg && (tg.tagName === 'INPUT' || tg.tagName === 'TEXTAREA' || tg.tagName === 'SELECT' || tg.isContentEditable);
    // `n` opens capture wherever the + button is shown. ⌘N is bound too, but
    // a browser keeps it for a new window and rarely hands it to the page.
    if (todo && capturesTask(e, !!typing)) {
      e.preventDefault();
      newTask();
      return;
    }
    if (typing) return;
    if (isHeldRepeat(e)) {
      e.preventDefault();
      return;
    }
    // Grouped rows open on Enter. The older list keeps its done shortcut.
    if ((e.key === 'Enter' || e.key === ' ') && tg?.closest?.('button, a, select, label') && (grouped || !tg.closest('.cardhead'))) return;
    // ⌥↑ / ⌥↓ carry the task under the cursor up or down — the keyboard's
    // drag, on the keys editors use to move a line. Not ⇧J/⇧K: ⇧J already
    // extends the selection on the mail desk, and Ctrl+⇧J is a browser's
    // console (found in review of #935). Alt alone, no other modifier, and a
    // held key moves once (each move is a write).
    if (e.altKey && !e.metaKey && !e.ctrlKey && !e.shiftKey && (e.key === 'ArrowUp' || e.key === 'ArrowDown') && canOrder && tasks[cursorAt]) {
      e.preventDefault();
      if (e.repeat) return;
      const list = siblings(tasks[cursorAt]);
      const to = list.indexOf(tasks[cursorAt]) + (e.key === 'ArrowDown' ? 1 : -1);
      if (to >= 0 && to < list.length) reorder(tasks[cursorAt].id, to);
      return;
    }
    const verb = verbOf(e);
    const t = tasks[cursorAt];
    switch (verb) {
      case 'next': pointAt(Math.min(tasks.length - 1, cursorAt + 1)); break;
      case 'prev': pointAt(Math.max(0, cursorAt - 1)); break;
      case 'primary': case 'done': if (t && !closed(t)) holdStatus(t, 'done'); else return; break;
      case 'remove': if (t && !closed(t)) holdStatus(t, 'dropped'); else return; break;
      case 'edit':
        if (!t) return;
        toggle(t, cursorAt);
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
    if (!form && (!grouped || cursor)) document.querySelector('.cardwrap.cursor')?.scrollIntoView({ block: 'nearest' });
  });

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
    delete problems[task];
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
      problems[task] = String(e?.message ?? e);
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

  // What a chat's hand-over left for this page on its way here: still
  // starting, or refused after its conversation was released.
  let arrived = $state(takeBoardNote());
  async function runInBackground(t, note) {
    if (starting) return;
    starting = t.id;
    delete problems[t.id];
    try {
      const answer = await startTask(t.id, note);
      if (note) delete comments[t.id];
      delete feedback[t.id];
      handed = handedLine(taskTitle(t).title, answer);
      await load();
      watch();
    } catch (e) {
      // On the card it was asked of — or, if that card was closed while
      // it started, at the top of the board, where it is still seen.
      const why = notRunningLine(e?.message ?? e);
      if (selected === t.id && tasks.some((item) => item.id === t.id)) problems[t.id] = why;
      else arrived = { warn: true, text: `“${taskTitle(t).title}”: ${why}` };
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
  // Never show an earlier conversation's steps under this one's warning.
  const planFor = (t) => cachedPlan(plans, t);

  async function loadPlan({ id, session }) {
    if (!session) return;
    try {
      const res = await fetch('/api/tasks/plan', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ session, task: id }),
      });
      if (!res.ok) return;
      const { todo, source = 'transcript', taint, earlier, generation, revision, plan_revision } = await res.json();
      plans[id] = { session, items: todo ?? [], source, taint, earlier, generation, revision, plan_revision };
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
    delete problems[task];
    busy = true;
    try {
      const waiting = waitOf(data?.items?.find((t) => t.id === task));
      await stopTask(task);
      error = null;
      // Ending a wait stops no run, so nothing else would redraw the card.
      if (waiting) await load();
      // Not reloaded immediately: the run stops at its next safe point, so
      // the board still says the agent has it for a moment. The watcher
      // already running will see the change when it happens, and a reload
      // here would only show the same thing and read as "nothing happened".
    } catch (e) {
      problems[task] = String(e?.message ?? e);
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
  let left = false;
  onDestroy(() => { left = true; });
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
        if (left) break;
        await load({ poll: true });
        // An open card follows the steps. A collapsed card uses only
        // the presence of a plan to tell planning from working.
        for (const t of (data?.items ?? []).filter(running)) {
          await loadPlan(t);
        }
        if ((data?.items ?? []).some(running)) {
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
    const live = (data?.items ?? []).filter(running);
    if (!live.length) return;
    for (const t of live) if (!planFor(t)) loadPlan(t);
    watch();
  });

  async function setStatus(task, status) {
    busy = true;
    // The note belongs to at most one tap: a refused move must not sit
    // under another task's earlier readout.
    closureNote = null;
    try {
      delete problems[task];
      const answer = await writeTask(task, { status });
      const c = answer?.closure;
      // Whichever parts the record carries: a project's reading stands on its
      // own when the closed task had no appraisal of its own.
      const parts = [
        c?.readout,
        c?.follow_up_staged ? 'a follow-up was staged' : null,
        c?.project,
      ].filter(Boolean);
      closureNote = parts.length ? `${task}: ${parts.join(' · ')}` : null;
      if (selected === task && !(status === 'done' && data?.items?.find(t => t.id === task)?.reply_owed)) selected = null;
      await load();
    } catch (e) {
      problems[task] = String(e?.message ?? e);
    } finally {
      busy = false;
    }
  }

  function toggle(t, i) {
    pointAt(i);
    selected = selected === t.id ? null : t.id;
    if (selected) {
      loadPlan(t);
      loadQuestions();
    }
  }
</script>

{#snippet questionCard(q, taskName, more = 0)}
  <div class="qcard">
    <div class="qhead">
      <span class="qlabel">waiting on you</span>
      <span class="qhandle">{q.handle}</span>
    </div>
    {#if taskName}<div class="qtask">{taskName}</div>{/if}
    <RunQuestion {q} {actions} {more} />
  </div>
{/snippet}

{#snippet hazardGlyph(size = 12)}
  <svg viewBox="0 0 24 24" width={size} height={size} style="flex-shrink: 0" fill="none" stroke="var(--hazard)" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
    <path d="M12 4l9 16H3z" /><path d="M12 11v4M12 17.5v.5" />
  </svg>
{/snippet}

{#snippet card(t, drag = null)}
  {@const i = places.get(t.id)}
  {@const list = canOrder ? siblings(t) : []}
  {@const index = list.indexOf(t)}
  <div class="cardwrap" class:cursor={i === cursorAt} onfocusin={() => { if (grouped) pointAt(i); }} role="group" aria-label={taskTitle(t).title}>
    <TaskCard {t} {board} {drag} {grouped} {bringBack}
      edit={grouped ? (row) => form = { ...row } : null} open={selected === t.id} toggle={() => toggle(t, i)}
      move={(task, status) => { pointAt(i); holdStatus(task, status); }}
      up={index > 0 ? () => reorder(t.id, index - 1) : undefined}
      down={index >= 0 && index < list.length - 1 ? () => reorder(t.id, index + 1) : undefined}
      {setStatus} {busy} {starting} plan={planFor(t)} questions={questions && questionsFor(t)}
      asks={asks?.items.filter(a => a.task === t.id)} refresh={loadQuestions} {uncertain}
      {actions} {preferredQuestion} review={filter === JOBS} {stopMecha} {askMecha} {runInBackground}
      source={openSource === t.id ? sources[t.id] : null} toggleSource={() => toggleSource(t)}
      draft={notes[t.id]} editNote={(text) => notes[t.id] = text}
      comment={comments[t.id] ?? ''} editComment={(text) => comments[t.id] = text}
      send={() => sendComment(t)} {save} saving={saving[t.id]} problem={problems[t.id]} feedback={feedback[t.id]} />
  </div>
{/snippet}

<div class="page">
  {#if !grouped && (data || !todo)}
  <header class="views">
    {#if filter === JOBS}
      <span class="lede">Runs mecha is working on, has finished, or stopped on a question — <kbd>↵</kbd> accepts a finished one as done, <kbd>⌫</kbd> drops, <kbd>e</kbd> opens.</span>
    {:else}
      <TaskControls {view} {change} />
      {#if !board}
        {#each filters.filter(([n]) => opens(features.rows, 'tasks', n === 'actionable' ? null : n)) as [name, _, blurb]}
          {@const count = listFor(name).length}
          <button class="vchip" class:on={filter === name} title={blurb} onclick={() => { change({ list: name }); closureNote = null; cursor = null; }}>
            {LABEL[name]}{#if name !== 'done' && count}<span class="vcount">{count}</span>{/if}
          </button>
        {/each}
      {/if}
      <span class="keyhint"><kbd>n</kbd> new · <kbd>↵</kbd> done · <kbd>⌫</kbd> drop · <kbd>z</kbd> undo{#if canOrder} · drag or <kbd>⌥↑</kbd><kbd>⌥↓</kbd> to reorder{/if}</span>
    {/if}
  </header>
  {/if}
  <div class="scroll" class:locked={!!form}>
    {#if todo}
      <header class="task-ui">
        <h1>Tasks</h1>
        {#if grouped}<button onclick={() => naming = true}>New project</button>{/if}
        <button class="primary" onclick={() => newTask()}>New task</button>
      </header>
      {#if naming && grouped}
        <div class="task-ui">
          <ProjectName {projects} choose={p => { naming = false; created(p); }} cancel={() => naming = false} />
        </div>
      {/if}
      {#if projectWarning}<div class="lede">{projectWarning}</div>{/if}
      {#if grouped && asks?.items.length}
        <section class="needs task-ui" aria-label="Needs you">
          <h2>Needs you</h2>
          {#each asks.items as ask (askKey(ask))}
            {@const shown = openAsk === askKey(ask)}
            {@const project = data.items.find(t => t.id === ask.task)?.project}
            <div class="ask">
              <button class="bare" aria-expanded={shown} onclick={() => openAsk = shown ? null : askKey(ask)}>
                <span class="grow"><bdi>{ask.name || ask.schedule || ask.handle || ask.kind || 'Question'}</bdi>
                  <small>{ask.question?.kind === 'plan' ? 'Plan ready' : ask.source === 'draft' ? 'Draft to release' : ask.question ? 'Question' : ask.kind}{project ? ' · ' + project : ''}</small>
                </span>
                {shown ? 'Close' : ask.question?.kind === 'plan' ? 'Read plan' : ask.source === 'draft' ? 'Read draft' : 'Open'}
              </button>
              {#if shown}<AskRow {ask} {actions} refresh={loadQuestions} />{/if}
            </div>
          {/each}
        </section>
      {/if}
      {#if grouped}
        <div class="filters task-ui">
          <div role="group" aria-label="Whose">
            {#each [['both','All'],['mine','Mine'],['mecha','mecha’s']] as [key, label]}
              <button aria-pressed={whose === key} onclick={() => change({ whose: key })}>{label}</button>
            {/each}
          </div>
          <div role="group" aria-label="Layout">
            <button aria-pressed={!board} onclick={() => change({ board: false })}>Projects</button>
            <button aria-pressed={board} onclick={() => change({ board: true })}>Board</button>
          </div>
        </div>
      {/if}
    {/if}

    {#if error}<div class="warnline">{@render hazardGlyph()}<span>{error}</span></div>{/if}
    {#if refusal}<div class="warnline" role="alert">{@render hazardGlyph()}<span>{refusal}</span></div>{/if}
    {#if heldTask}
      <div class="noteline holding pending" role="status">
        <span class="grow">{heldTask.message ?? `“${heldTask.name}” → ${heldTask.status} in ${HOLD_MS / 1000} s`}</span>
        <button class="undo" onclick={undoHeldTask}>Undo <kbd>z</kbd></button>
      </div>
    {:else if closureNote}<div class="noteline">{closureNote}</div>{/if}
    {#if arrived}
      <div class:pending={arrived.warn && !heldTask} class={arrived.warn ? 'warnline' : 'noteline holding'} role={arrived.warn ? 'alert' : 'status'}>
        {#if arrived.warn}{@render hazardGlyph()}{/if}
        <span class="grow">{arrived.text}</span>
        {#if arrived.go}<button class="undo" onclick={() => navigate(arrived.go)}>Autopilot</button>{/if}
        <button class="undo" onclick={() => (arrived = null)} aria-label="dismiss">✕</button>
      </div>
    {/if}
    {#if handed}
      <!-- The run can leave the list it started in. Keep the way back. -->
      <div class="noteline holding" role="status">
        <span class="grow">{handed}</span>
        <button class="undo" onclick={() => navigate('autopilot')}>Autopilot</button>
        <button class="undo" onclick={() => (handed = null)} aria-label="dismiss">✕</button>
      </div>
    {/if}
    {#if asks !== undefined}
      {#each askGaps(asks) as gap}<div class="warnline">{gap}</div>{/each}
    {/if}
    {#if data === null && !error}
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
      {#if data !== null && asks === undefined}
        <div class="empty">reading the runs' questions…</div>
      {:else if data !== null && !uncertain && resultCount === 0 && !tasks.length && !orphanQuestions.length && !continued.length}
        <div class="empty">Nothing waiting for you.</div>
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
    {#if grouped || board}
      {#if data}<TaskBoard {columns} {card} layout={board} move={holdStatus} {projects} add={newTask}
        {file} {fold} {quick} {editProject} {canOrder} {reorder} />{/if}
    {:else}
      {#if data !== null && !tasks.length && filter !== JOBS}
        <div class="empty">{filter === 'actionable' ? 'Nothing to do next.' : `Nothing ${LABEL[filter]?.toLowerCase() ?? filter}.`}</div>
      {/if}
      {#each tasks as t, i (t.id)}
        <div
          class="listitem"
          class:dragging={dragId === t.id}
          class:dropbefore={dropBefore === i && dragId !== t.id}
          role="presentation"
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
          {@render card(t)}
        </div>
      {/each}
    {/if}
  </div>

  {#if form}
    <TaskForm row={form} draft={notes[form.id]} {projects} items={data?.items} save={saveForm} {created} cancel={() => form = null} />
  {/if}
</div>

<style>
  .page { flex: 1; display: flex; flex-direction: column; min-height: 0; position: relative; }
  header { display: flex; align-items: center; justify-content: space-between; padding: 14px var(--gutter) 12px; }
  header.views { justify-content: flex-start; gap: 6px; flex-wrap: wrap; }
  .vchip { min-height: 40px; font: inherit; font-size: 13px; color: var(--text-muted); background: none; border: 1px solid var(--accent-900); border-radius: 999px; padding: 5px 12px; cursor: pointer; display: inline-flex; gap: 6px; align-items: center; }
  .vchip.on { color: var(--text); border-color: var(--accent-500); background: var(--accent-900); }
  .vcount { font-family: var(--mono); font-size: 11px; color: var(--accent-400); }
  .keyhint, .lede { font-size: 12px; color: var(--text-muted); }
  .grow { flex: 1; }
  .cardwrap.cursor :global(.grouped:focus-within) { box-shadow: inset 2px 0 var(--accent-500); }
  .cardwrap.cursor :global(.row) { border-color: var(--accent-500); }
  .listitem[draggable='true'] :global(.cardhead) { cursor: grab; }
  .listitem.dragging { opacity: 0.45; }
  .listitem.dropbefore { box-shadow: 0 -3px 0 0 var(--accent-400); }
  @media (max-width: 899px) {
    .keyhint { display: none; }
    .vchip { font-size: 12px; padding: 4px 6px; gap: 3px; }
  }
  .pending { position: fixed; bottom: max(16px, env(safe-area-inset-bottom)); left: 16px; right: 16px; margin: auto; max-width: 480px; z-index: 5; border: 1px solid var(--accent-500); background: var(--surface); padding: 4px 10px; border-radius: var(--radius); }
  .noteline.holding { display: flex; align-items: center; gap: 10px; }
  .undo { min-width: 44px; font: inherit; font-size: 11px; color: var(--text); background: none; border: 1px solid var(--accent-700); border-radius: var(--radius-chip); padding: 3px 10px; min-height: 44px; cursor: pointer; }
  .scroll { flex: 1; overflow-y: auto; padding: 2px var(--gutter) 90px; display: flex; flex-direction: column; gap: 10px; }
  .statusrow { display: flex; gap: 6px; flex-wrap: wrap; align-items: center; border-top: 1px solid var(--accent-900); padding-top: 10px; }
  .statusbtn { font-family: var(--mono); font-size: 11px; color: var(--text-muted); background: none; border: 1px solid transparent; border-radius: var(--radius-chip); padding: 6px 8px; min-height: 40px; cursor: pointer; text-decoration: none; display: inline-flex; align-items: center; }
  .statusbtn:hover, .statusbtn:focus-visible { color: var(--text); border-color: var(--accent-700); }
  .qcard { background: var(--surface); border: 1px solid var(--accent-400); border-radius: var(--radius); padding: 13px 14px; display: flex; flex-direction: column; gap: 10px; }
  .qhead { display: flex; align-items: baseline; justify-content: space-between; gap: 10px; }
  .qlabel { font-size: 12px; font-weight: 500; color: var(--accent-400); letter-spacing: -0.01em; }
  /* The handle the CLI prints, so `mecha questions show <handle>` reaches the
     same question from a terminal. */
  .qhandle { font-family: var(--mono); font-size: 10px; color: var(--text-muted); }
  .qtask { font-size: 12px; color: var(--text-muted); }
  .qtext { font-size: 14px; line-height: 1.5; }
  .qnote { font-size: 11.5px; color: var(--text-muted); line-height: 1.45; }
  .warnline { display: flex; gap: 8px; font-size: 12px; color: var(--hazard); line-height: 1.45; }
  .noteline { font-family: var(--mono); font-size: 11px; color: var(--text-muted); line-height: 1.45; }
  .empty { color: var(--text-muted); font-size: 14px; padding: 20px 0; text-align: center; }
  .scroll.locked { overflow: hidden; }
  header.task-ui { padding: 12px 0; gap: 8px; flex-wrap: wrap; }
  h1 { margin: 0 auto 0 0; font-size: 26px; font-weight: 600; }
  h2 { margin: 0 0 8px; font-size: 17px; }
  .needs { border-radius: 12px; background: var(--surface); padding: 16px; }
  .ask + .ask { border-top: 1px solid var(--accent-900); }
  .ask button.bare { width: 100%; display: flex; align-items: center; gap: 8px; text-align: left; padding: 12px 0; }
  .ask span { color: var(--text); overflow-wrap: anywhere; }
  small { display: block; margin-top: 4px; color: var(--text-muted); font-weight: 400; }
  .filters, .filters div { display: flex; gap: 6px; flex-wrap: wrap; }
  .filters { justify-content: space-between; padding: 10px 0; }
  .scroll > :global(*) { flex-shrink: 0; }
  .scroll :global(:focus-visible), .page :global(dialog :focus-visible) { outline: 2px solid var(--accent-400); outline-offset: 2px; }
  .page :global(:where(.task-ui, .sheet, .board) button:where(:not(.tick,.cardhead,.handle,.statusbtn))) {
    background: none; color: var(--text); font: 500 14px var(--sans); border: 1px solid var(--accent-700); border-radius: var(--radius); padding: 8px 12px; min-height: 44px; cursor: pointer;
  }
  .page :global(button.bare) { border-color: transparent; color: var(--text-muted); padding: 6px 8px; }
  .page :global(button.primary) { background: var(--accent-300); color: var(--bg); font-weight: 600; }
  .page :global(button[aria-pressed=true]) { border-color: var(--accent-500); background: var(--accent-900); }
  .page :global(button:hover) { border-color: var(--accent-500); }
  .page :global(button:disabled) { opacity: .55; cursor: default; }
  .page :global(.sheet input), .page :global(.project-name input), .page :global(.board section > input), .page :global(.sheet textarea) {
    font: 16px var(--sans); background: var(--bg); color: var(--text); border: 1px solid var(--accent-700); border-radius: var(--radius); padding: 12px; min-height: 48px; min-width: 0; width: 100%;
  }
  .page :global([role=alert]) { color: var(--hazard); overflow-wrap: anywhere; }
</style>
