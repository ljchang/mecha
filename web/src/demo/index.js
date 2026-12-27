// The demo transport: `fetch` and `EventSource`, answered from fixtures.
//
// This exists so the documentation site can embed the *real* web app rather
// than a screenshot of it. What a reader clicks on docs.mecha-factory.ai is
// this bundle, built from `web/src/` by the same Vite config, with the same
// components and the same stylesheet — only the bytes coming back over `/api`
// are invented (`./fixtures.js` says why they have to be).
//
// **Why a transport shim and not a demo mode inside the components.** The app
// reaches the server through exactly two primitives: 57 bare `fetch('/api/…')`
// calls and one `EventSource`. Replacing those two is one file that no
// component knows about, so a page cannot drift into rendering differently
// under the demo — there is no `if (demo)` anywhere for it to drift through.
// A flag threaded through twelve components would have twelve chances to lie.
//
// **Why it is not in the shipped build.** `installDemo` is called behind
// `import.meta.env.VITE_MECHA_DEMO` in `main.js`, which Vite replaces with a
// literal at build time, so Rollup drops both the branch and this module from
// a normal `npm run build`. `npm run check-demo` in the docs site greps the
// production bundle for a fixture string, because "tree-shaking should have
// handled it" is exactly the class of belief this project makes a test out of.
//
// **Fail loudly, not blankly.** An unmatched route returns a 501 naming the
// path it could not answer. The alternative — an empty 200 — renders as a page
// with nothing on it, which reads to a docs reader as "this feature does
// nothing". `website/scripts/check-demo.mjs` is what stops one shipping: it
// asks the ROUTES table below whether every endpoint the app reaches is
// answered, and fails the docs build when one is not.

import { work } from './work.js';
import * as fx from './fixtures.js';
import { dateChoice } from '../lib/projects.js';
import { canOffer, defaultLane } from '../lib/task-view.js';

// Who a staged reply goes to, as `mecha-mail reply-recipients` answers:
// the newest sender, who wrote after the draft was staged.
const threadRecipients = {
  account: 'work',
  to: ['ines@example.edu'],
  cc: [],
  answers: { id: 'AAMkADFiNjVk…', from: 'ines@example.edu', own: false },
  reply_to: [],
  follows_reply_to: false,
};

const json = (value) =>
  new Response(JSON.stringify(value), {
    status: 200,
    headers: { 'content-type': 'application/json' },
  });

const text = (value) => new Response(value, { status: 200 });

// The live event stream, when the page has one open. A scripted run pushes
// through here; there is at most one because the app opens one per session
// key and the demo only ever shows one key.
let stream = null;

function emit(event) {
  stream?.push(event);
}

/** Replay a persona's scripted answer, the way `replay` does the assistant's. */
function replayPersona(userText) {
  emit({ type: 'user', text: userText, request_id: null, spoken: false });
  let at = 0;
  for (const [delay, event] of fx.personaScript) {
    at += delay;
    setTimeout(() => emit(event), at);
  }
}

/** Replay `fixtures.script` into the open stream, on its own clock. */
function replay(userText, request_id) {
  emit({ type: 'user', text: userText, request_id, spoken: false });
  let at = 0;
  for (const [delay, event] of fx.script) {
    at += delay;
    setTimeout(() => emit(event), at);
  }
}

const bell = fx.notifications();
const auto = { 'look-up': null, 'reach-someone': null, 'assemble-and-draft': null };

// Like the bell, demo read marks last until reload.
const runResults = new Map();
const feed = fx.background();
feed.pause = null;
const unread = new Set(fx.results().cards.flatMap((card) => [card.id, ...card.earlier]));
for (const section of [feed.triggers, feed.follow_ups]) {
  for (const row of section.rows) {
    if (!['done', 'failed'].includes(row.state)) continue;
    const id = row.workflow ? `followup:${row.workflow}` : row.session;
    row.result = { id, unread: unread.has(id) };
    runResults.set(id, row.result);
  }
}

// Routes are matched in order, first match wins. A function may return a
// value (sent as JSON) or a `Response`.
// Exported so `website/scripts/check-demo.mjs` can ask this table directly
// rather than scraping it: a guard that reads the real object cannot drift
// from it, and a regex over source can.
export const ROUTES = [
  ['GET', /^\/api\/ping$/, () => ({ ok: true })],
  ['GET', /^\/api\/hud$/, () => fx.hudBoards],
  // Any id, as the server takes any: the one board the demo has is
  // `lab_week`, and any other is the server's 404.
  [
    'GET',
    /^\/api\/hud\/([^/]+)$/,
    (_url, [id]) =>
      id === fx.hudBoard.id ? fx.hudBoard : new Response(`no dashboard "${id}"`, { status: 404 }),
  ],
  [
    'GET',
    /^\/api\/hud\/([^/]+)\/data\/([^/]+)$/,
    (_url, [id, name]) =>
      id === fx.hudBoard.id && fx.hudData[name]
        ? fx.hudData[name]
        : new Response(`"${name}" has not been produced yet`, { status: 404 }),
  ],
  // Proposed boards (`hud_propose`): the demo has none, and keeps no accept.
  ['GET', /^\/api\/hud-proposals\/([^/]+)(\/data\/[^/]+)?$/, (_url, [id]) => new Response(`no proposal "${id}"`, { status: 404 })],
  ['POST', /^\/api\/hud-proposals\/[^/]+\/[^/]+$/, () => new Response('the demo installs no dashboards', { status: 501 })],
  ['GET', /^\/api\/summary$/, () => fx.summary],
  ['GET', /^\/api\/today$/, () => ({
    as_of: new Date().toISOString(),
    closed: [{ id: 'demo-finished', title: 'Prepare the conference travel summary', state: 'closed', closed_at: '2026-09-07T16:00:00Z' }],
    items: [
      { id: 'demo-reply', title: 'Review the reply about the grant meeting', section: 'decisions', state: 'draft ready for review', outbox: ['demo-reply'] },
      { id: 'demo-waiting', title: 'Prepare for the lab meeting', section: 'waiting', state: 'awaiting_owner', task_id: 'demo-task', workflow: true, waiting_for: ['A question needs your answer'] },
      // A loose draft whose send may not have landed, titled with the store's
      // terminal one-liner as the server does. The workflows view must leave
      // it out (it is the outbox's), which is what this fixture exercises.
      { id: 'ob-4416', title: 'mail__mail_reply {"body_markdown":"Happy to — Thursday at two works…', section: 'urgent', state: 'delivery uncertain', outbox: ['ob-4416'] },
    ],
  })],

  ['GET', /^\/api\/mail$/, () => fx.mail],
  ['POST', /^\/api\/mail\/work$/, (_url, _matches, init) => work(JSON.parse(init.body))],
  ['GET', /^\/api\/mail\/inbox$/, () => fx.mailInbox],
  ['GET', /^\/api\/mail\/calendars$/, () => fx.mailCalendars],
  // Any month: the demo's events are in the reader's current week.
  ['GET', /^\/api\/calendar\/events$/, (url) => fx.calendarMonth(url.searchParams.get('month') ?? '')],
  ['GET', /^\/api\/calendar\/jobs$/, () => feed.pause ? { jobs: [], pause: feed.pause } : fx.calendarJobs()],
  // A tick is drawn by the page at once; the demo has no home to keep it in.
  ['POST', /^\/api\/calendar\/choice$/, () => ({ choices: [] })],
  // Accepted and not kept: the demo's month is the same on the next read.
  ['POST', /^\/api\/calendar\/event$/, () => ({ op: 'update' })],
  // Recipient suggestions, matched as `mecha-graph contacts` matches: a prefix
  // of the address or of any word of the name, busiest correspondent first.
  [
    'GET',
    /^\/api\/mail\/contacts$/,
    (url) => {
      const q = (url.searchParams.get('q') ?? '').trim().toLowerCase();
      if (!q) return [];
      return fx.mailContacts
        .filter((c) => c.email.startsWith(q) || c.name.toLowerCase().split(/[\s-]+/).some((w) => w.startsWith(q)))
        .sort((a, b) => b.interaction_count - a.interaction_count);
    },
  ],
  ['POST', /^\/api\/mail\/write$/, () => new Response('the demo runs no model, so it writes no drafts', { status: 501 })],
  // #mail/rules: reads from fixtures; every change, and a test (which would
  // read a mailbox), is declined — the demo keeps no rules.
  ['GET', /^\/api\/mail\/rules$/, () => fx.mailRules],
  ['GET', /^\/api\/mail\/rules\/ledger$/, (url) => fx.mailRulesLedger[url.searchParams.get('rule')] ?? []],
  [
    'GET',
    /^\/api\/mail\/rules\/([^/]+)$/,
    (_url, [name]) => fx.mailRule[decodeURIComponent(name)] ?? new Response('unknown rule', { status: 502 }),
  ],
  ['POST', /^\/api\/mail\/rules\/(add|pause-all|undo|wrong-match)$/, () => new Response('the demo keeps no mail rules', { status: 501 })],
  ['POST', /^\/api\/mail\/rules\/[^/]+\/(edit|mode|pause|test)$/, () => new Response('the demo keeps no mail rules and reads no mailbox', { status: 501 })],
  // The reader's files: the demo's threads carry none.
  ['GET', /^\/api\/mail\/files$/, () => ({ account: 'demo', messages: [] })],
  ['GET', /^\/api\/mail\/file$/, () => new Response('the demo keeps no files', { status: 404 })],
  // Marking a card statement: the demo has no vault and no mailbox to read.
  ['GET', /^\/api\/invoices\/statement$/, (url) => ({ month: url.searchParams.get('month') ?? '', need: [], marks: [] })],
  ['POST', /^\/api\/invoices\/statement\/(read|mark|unmark)$/, () => new Response('the demo has no vault and reads no mailbox', { status: 501 })],
  [
    'GET',
    /^\/api\/mail\/read$/,
    // `/api/mail/read` answers with `mecha mail show`'s text, not JSON — the
    // header block, then `--- ` message blocks — so render the fixture that way.
    (url) => {
      const t = fx.mailRead[url.searchParams.get('thread')] ?? fx.mailRead.fallback;
      // A thread the outbox rereads is served as mecha-mail writes it.
      if (t.raw) return new Response(`account:   work\nthread:   ${url.searchParams.get('thread')}\n\n${t.raw}`, { headers: { 'content-type': 'text/plain' } });
      return new Response(`subject:   ${t.subject}\n\n--- ${t.meta}\nSubject: ${t.subject}\nMessage id (for mail_reply): ${url.searchParams.get('thread') ?? 'thr-8812'}\n\n${t.body}\n`, {
        headers: { 'content-type': 'text/plain' },
      });
    },
  ],

  ['GET', /^\/api\/outbox$/, () => fx.outbox],
  // A draft's carried file: built into a URL and fetched by the viewer, so
  // `check-demo`'s scanner does not see it. Named here by hand.
  ['GET', /^\/api\/outbox\/([^/]+)\/file$/, (url, [id]) =>
    id === 'ob-4417' && url.searchParams.get('name') === 'schedule.txt'
      ? text(fx.reviewSchedule)
      : new Response('no such file', { status: 404 })],
  ['GET', /^\/api\/outbox\/[^/]+\/recipients$/, () => threadRecipients],
  [
    'POST',
    /^\/api\/outbox\/([^/]+)\/recipients$/,
    (_url, [id], init) => {
      const draft = fx.outboxDetail[id];
      if (!draft || draft.delivery_uncertain || draft.tool !== 'mail__mail_reply') {
        return new Response('This draft cannot be re-addressed.', { status: 400 });
      }
      const { to = [], cc = [], answers_id: shown } = JSON.parse(init?.body ?? '{}');
      if (!to.length || [...to, ...cc].some((a) => !/^[^@<>,\s]+@[^@<>,\s]+$/.test(a))) {
        return new Response('Enter one address per entry and at least one in To.', { status: 400 });
      }
      const { id: message, from } = threadRecipients.answers;
      if (shown !== message) {
        return new Response('This reply would now answer a different message from the one this card showed.', { status: 409 });
      }
      const changed = cc.length > 0 || to.some((a) => a.trim().toLowerCase() !== from);
      if (changed) draft.args.recipients = { to, cc, answers: { id: message, from } };
      else delete draft.args.recipients;
      draft.edited = changed;
      draft.edited_by = 'owner';
      return { ok: true, output: 'edited' };
    },
  ],
  ['GET', /^\/api\/outbox\/([^/]+)$/, (_url, [id]) => fx.outboxDetail[id] ?? fx.outboxDetail['ob-4417']],

  ['GET', /^\/api\/queue$/, () => fx.queue],
  ['GET', /^\/api\/queue\/classes$/, () => fx.queueClasses],
  // Review-on-use: facts the graph served to a run that nobody has ruled on.
  ['GET', /^\/api\/queue\/shadow$/, () => fx.shadow],

  ['GET', /^\/api\/frontdoor$/, () => fx.frontdoor],
  // Plain text, not JSON — `mecha frontdoor show <seq>`, which is what the
  // reader pane renders. Answering this with an object would have been a
  // silent `[object Object]` in the pane.
  ['GET', /^\/api\/frontdoor\/read$/, () => text(fx.frontdoorShow)],

  // The Factory view: one booking page and one form. A preview answers with
  // the page's own slots — the demo computes nothing — and a save declines.
  ['GET', /^\/api\/factory$/, () => fx.factory],
  ['GET', /^\/api\/factory\/instrument$/, (url) => fx.factoryInstrument(url.searchParams.get('id'))],
  ['POST', /^\/api\/factory\/preview$/, () => ({ preview: fx.factoryInstrument('book').preview })],
  ['POST', /^\/api\/factory\/hours$/, () => new Response('the demo does not keep hours', { status: 501 })],
  // Forms: the demo shows a form and its preview; it keeps and publishes nothing.
  ['GET', /^\/api\/factory\/starters$/, () => ({ starters: [{ name: 'meeting', title: 'Request a meeting' }, { name: 'speaking', title: 'Invite me to speak' }] })],
  ['GET', /^\/api\/factory\/form$/, () => fx.factoryForm],
  ['POST', /^\/api\/factory\/form\/render$/, () => ({ kind: 'request', html: fx.factoryFormPreview })],
  ['POST', /^\/api\/factory\/form\/(save|new|publish|discard)$/, () => new Response('the demo does not keep or publish forms', { status: 501 })],

  // The Proposals pane: the store chips, one store's listing, one item's
  // `show`. Every store answers with the same demo listing — the pane is
  // what is being demonstrated, not the stores' distinct contents.
  ['GET', /^\/api\/library$/, () => fx.library],
  ['GET', /^\/api\/library\/source$/, () => ({ seed: 4002, suggest_locked: false, has_password: true })],
  // The demo sets no password, so the lock is the plain toggle.
  ['POST', /^\/api\/library\/unlock$/, () => ({ token: 'demo', idle_secs: 900 })],
  ['POST', /^\/api\/library\/(relock|save|add|edit)$/, () => ({ ok: true, output: '' })],
  ['POST', /^\/api\/library\/reference(\/remove)?$/, () => new Response('the demo keeps no new references', { status: 501 })],
  ['POST', /^\/api\/library\/pending\/[^/]+\/(approve|reject)$/, () => new Response('the demo has no staged reference changes', { status: 501 })],
  // `{kind}/{name}/{action}`: approve, reject, lock, unlock, remove.
  ['POST', /^\/api\/library\/[^/]+\/[^/]+\/[^/]+$/, () => ({ ok: true, output: '' })],
  ['GET', /^\/api\/proposals$/, () => fx.proposalStores],
  ['GET', /^\/api\/proposals\/[^/]+$/, () => fx.proposalList],
  ['GET', /^\/api\/proposals\/[^/]+\/[^/]+$/, () => fx.proposalDetail],

  ['GET', /^\/api\/notes$/, () => fx.notes],
  ['GET', /^\/api\/find$/, () => fx.find],
  // The graph tab's neighborhood and history reads. One entity's worth,
  // matching the /api/entity fixture — the demo has one person in it.
  ['GET', /^\/api\/related$/, () => fx.related],
  ['GET', /^\/api\/timeline$/, () => fx.timeline],

  // One entity, everything the graph knows about it. The page always asks by
  // name, and the demo has one person to answer with — a lookup for anyone
  // else honestly reports not-found rather than pretending the graph is full.
  [
    'GET',
    /^\/api\/entity$/,
    (url) => {
      const asked = (url.searchParams.get('name') ?? '').trim().toLowerCase();
      if (!asked || fx.entity.query.toLowerCase().includes(asked) || asked.includes('priya')) {
        return fx.entity;
      }
      return { found: false, query: url.searchParams.get('name') };
    },
  ],

  ['GET', /^\/api\/tasks$/, url => ({
    ...fx.tasks,
    projects_supported: true,
    items: fx.tasks.items.filter(t => !t.parked_at || url.searchParams.has('projects'))
      .map(t => t.project_listed ? { ...t, ...fx.projectFields(t.project_id) } : t),
  })],
  ['GET', /^\/api\/tasks\/projects$/, () => fx.projects],
  ['POST', /^\/api\/tasks\/projects\/(create|adopt|pin|unpin|rename|archive|restore|layout)$/, (_, [verb], init) => {
    const { id, name, insist, layout } = JSON.parse(init.body);
    let p = fx.projects.find(p => p.node_id === id);
    if (verb === 'create') {
      const matches = fx.projects.filter(p => p.name.toLowerCase() === name.toLowerCase());
      if (!insist && matches.length) return { matches };
      p = { node_id: 'p-demo-' + fx.projects.length, name, status: 'active', layout: 'list', node_type: 'project' };
      fx.projects.push(p);
    }
    if (!p) return new Response('No such project.', { status: 404 });
    if (verb === 'archive') p.status = 'archived';
    if (verb === 'restore') p.status = 'active';
    if (verb === 'rename') p.name = name;
    if (verb === 'layout') p.layout = layout;
    if (verb === 'pin') {
      for (const row of fx.projects) row.rank = null;
      p.rank = 1;
    }
    if (verb === 'unpin') p.rank = null;
    if (!['pin', 'unpin'].includes(verb)) p.last_activity_at = new Date().toISOString();
    fx.projects.sort((a, b) => (b.rank || 0) - (a.rank || 0) || b.last_activity_at.localeCompare(a.last_activity_at));
    fx.projects.forEach((row, i) => row.position = i + 1);
    return p;
  }],
  ['POST', /^\/api\/tasks\/order$/, (_, __, init) => {
    const { moves } = JSON.parse(init.body);
    for (const m of moves) fx.tasks.items.find(t => t.id === m.task).position = m.position;
    return { placed: moves.length };
  }],
  ['POST', /^\/api\/tasks\/(project|bring-back|rename)$/, (_, [verb], init) => {
    const { id, task, name, project } = JSON.parse(init.body);
    const t = fx.tasks.items.find(t => t.id === (task || id));
    if (verb === 'project') Object.assign(t, fx.projectFields(project), { project_by_mecha: false, list_offer: null });
    if (verb === 'rename') t.name = name;
    if (verb === 'bring-back') t.parked_at = null;
    return { ok: true };
  }],
  ['GET', /^\/api\/tasks\/auto$/, () => auto],
  ['POST', /^\/api\/tasks\/auto$/, (_, __, init) => {
    const { shape, on } = JSON.parse(init.body);
    if (Object.hasOwn(auto, shape)) auto[shape] = on ? new Date().toISOString() : null;
    return auto;
  }],
  // Like the bell, edits last until reload. Runs still stop at the demo boundary.
  ['POST', /^\/api\/tasks\/(set|shape|lane)$/, (_url, _, init) => {
    const { task, notes, now, status, shape, lane, due, context } = JSON.parse(init.body);
    const row = fx.tasks.items.find((t) => t.id === task);
    if (!row) return new Response('No such task.', { status: 404 });
    if (typeof notes === 'string') row.notes = notes || null;
    if (typeof now === 'boolean') row.now = now;
    if (status) row.status = status;
    if (shape) {
      row.shape = shape;
      row.lane = defaultLane(row);
    }
    if (due !== undefined) row.due_at = due || null;
    if (context !== undefined) row.context = context || null;
    if (row.captured_from?.kind === 'mail' && lane && lane !== 'yours' && lane !== defaultLane(row)) {
      return new Response('You can’t choose that option for this kind of task.', { status: 400 });
    }
    if (lane) row.lane = lane;
    row.offer = canOffer(row) ? fx.taskOffers[row.shape] : null;
    return { ok: true, closure: null };
  }],
  ['POST', /^\/api\/tasks\/parse$/, (_, __, init) => {
    const match = /\b(tomorrow|today)\b/i.exec(JSON.parse(init.body).text);
    return json(match && { text: match[0], due: dateChoice(match[0].toLowerCase() === 'today' ? 0 : 1) });
  }],
  ['POST', /^\/api\/tasks\/add$/, (_, __, init) => {
    const { name, due, context, lane, notes, project } = JSON.parse(init.body);
    const id = 'tsk-demo-' + (fx.tasks.items.length + 1);
    fx.tasks.items.push({ id, name, status: 'inbox', due_at: due || null, lane, notes, context, ...fx.projectFields(project) });
    return { ok: true, id, warning: lane && lane !== 'yours' ? 'Task added. The demo does not start runs.' : null };
  }],
  ['POST', /^\/api\/tasks\/plan$/, (_url, _, init) => fx.taskPlan(JSON.parse(init.body))],
  ['GET', /^\/api\/asks$/, () => ({
    gaps: [],
    items: [...fx.questions.items.map(q => ({
      source: 'question', id: q.id, task: q.task, session: q.session, since: q.asked_at,
      kind: q.kind === 'plan' ? 'approve' : q.options?.length ? 'decide' : 'tell',
      name: fx.tasks.items.find(t => t.id === q.task)?.name, schedule: q.schedule, question: q,
    })), {
      source: 'draft', id: 'ob-4417', session: 'demo-draft', schedule: 'morning',
      kind: 'approve', tainted: true, since: feed.triggers.rows.find(r => r.session === 'demo-draft').finished_at,
    }],
  })],
  ['GET', /^\/api\/questions$/, () => fx.questions],
  ['GET', /^\/api\/background$/, () => feed],
  ['POST', /^\/api\/autopilot\/pause$/, (_url, _, init) => {
    const { paused } = JSON.parse(init.body);
    feed.pause = paused ? feed.pause ?? { since: new Date().toISOString() } : null;
    return { pause: feed.pause };
  }],
  ['GET', /^\/api\/results$/, (url) => {
    const body = fx.results();
    const run = url.searchParams.get('schedule_run');
    body.cards = body.cards.filter((c) => run ? c.id === run : runResults.get(c.id)?.unread);
    for (const card of body.cards) card.earlier = card.earlier.filter((id) => runResults.get(id)?.unread);
    return url.searchParams.get('count') ? { count: body.cards.length, unreadable: 0 } : body;
  }],
  ['POST', /^\/api\/results\/read$/, (_url, _, init) => {
    const { id } = JSON.parse(init.body);
    const result = runResults.get(id);
    if (!result) return new Response('No finished run.', { status: 409 });
    result.unread = false;
    const card = fx.results().cards.find((c) => c.id === id);
    for (const earlier of card?.earlier ?? []) {
      const run = runResults.get(earlier);
      if (run) run.unread = false;
    }
    return { ok: true };
  }],
  ['GET', /^\/api\/jobs$/, () => {
    const body = fx.jobs();
    if (feed.pause) {
      body.pause = feed.pause;
      body.jobs = body.jobs.map((job) => ({ ...job, next: null, paused: true }));
    }
    return body;
  }],
  // Browses: the demo drives no browser, so it has none on record.
  ['GET', /^\/api\/browser-runs$/, () => ({ rows: [], unreadable: 0 })],
  ['GET', /^\/api\/browser-runs\/.+$/, () => new Response('the demo has no such browse', { status: 404 })],
  ['POST', /^\/api\/browser-runs\/[^/]+\/live$/, () => new Response('the demo runs no browser', { status: 501 })],
  ['GET', /^\/api\/jobs\/preview$/, (url) => fx.jobPreview(url)],
  ['POST', /^\/api\/jobs\/[^/]+$/, () => new Response('the demo keeps no jobs', { status: 501 })],

  ['GET', /^\/api\/settings\/charter$/, () => fx.charter],
  ['GET', /^\/api\/settings\/rules$/, () => fx.rules],
  ['GET', /^\/api\/settings\/reflections$/, () => fx.reflections],
  [
    'GET',
    /^\/api\/settings\/learning-report$/,
    () => fx.learningReport,
  ],
  [
    'GET',
    /^\/api\/settings\/reflections\/show$/,
    (url) =>
      fx.reflectionDetail[url.searchParams.get('id')] ??
      fx.reflectionDetail['20260826T143000-7f21a9c4'],
  ],
  ['GET', /^\/api\/settings\/voice$/, () => fx.voice],
  ['GET', /^\/api\/library\/voices$/, () => fx.voices],
  // Settings → LoRAs, made up: the demo's registry names no real LoRA.
  ['GET', /^\/api\/loras\/image$/, (url) => (url.searchParams.get('unlock') ? fx.lorasImage : { locked: true })],
  ['GET', /^\/api\/loras\/video$/, (url) => (url.searchParams.get('unlock') ? fx.lorasVideo : { locked: true })],
  ['GET', /^\/api\/loras\/image\/layer\/(chat|persona\/[^/]+)$/, (url) =>
    url.searchParams.get('unlock') ? (url.pathname.endsWith('/chat') ? fx.loraLayerChat : fx.loraLayerPersona) : { locked: true }],
  ['*', /^\/api\/loras\/image\/layer\//, () => new Response('the demo keeps no LoRAs', { status: 501 })],
  ['*', /^\/api\/loras\/(image|video)(\/[^/]+)?$/, () => new Response('the demo keeps no LoRAs', { status: 501 })],
  ['GET', /^\/api\/settings\/lock$/, () => fx.lockSettings],
  // The demo has no vault, so Settings shows no row for one.
  ['GET', /^\/api\/settings\/vault$/, () => ({ installed: false })],
  ['GET', /^\/api\/settings\/chats$/, () => fx.chatsSettings],
  // Settings → Skills, made up: the demo's store holds no real procedure.
  ['GET', /^\/api\/settings\/skills$/, () => fx.skillsSettings],
  ['GET', /^\/api\/settings\/skills\/show$/, (url) => fx.skillText(url.searchParams.get('name'))],
  ['GET', /^\/api\/settings\/skills\/drafts\/show$/, () => fx.skillDraft],
  ['GET', /^\/api\/github\/picker$/, () => fx.githubPicker],
  ['GET', /^\/api\/settings\/images$/, () => fx.chatImages],

  // Personas: their own door, as on the server (`persona_chat.rs`).
  ['GET', /^\/api\/personas$/, () => fx.personas],
  // Authoring: shown, not kept — the demo has no store to write to.
  ['GET', /^\/api\/personas\/authoring$/, () => fx.personaAuthoring],
  ['POST', /^\/api\/personas\/(relationships|groups)$/, () => new Response('the demo does not keep new relationships or groups', { status: 501 })],
  ['POST', /^\/api\/personas$/, () => new Response('the demo does not keep new personas', { status: 501 })],
  ['POST', /^\/api\/persona-chat\/[^/]+\/jobs\/order$/, () => new Response('the demo has no pictures in line', { status: 501 })],
  ['POST', /^\/api\/chat\/[^/]+\/jobs\/order$/, () => new Response('the demo has no pictures in line', { status: 501 })],
  ['GET', /^\/api\/personas\/[^/]+\/files$/, () => fx.personaFiles],
  ['POST', /^\/api\/personas\/[^/]+\/files$/, () => new Response('the demo does not save', { status: 501 })],
  ['GET', /^\/api\/personas\/[^/]+\/sources$/, () => fx.personaSources],
  ['POST', /^\/api\/personas\/[^/]+\/sources$/, () => new Response('the demo does not keep files', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/sources\/remove$/, () => new Response('the demo does not remove files', { status: 501 })],
  ['GET', /^\/api\/personas\/[^/]+\/sources\/file$/, () => new Response('the demo keeps no files', { status: 404 })],
  ['GET', /^\/api\/personas\/[^/]+\/sources\/text$/, () => ({ file: 'field-guide.md', text: 'document: field-guide.md · text\n\nA field guide to the kelp forest.' })],
  ['POST', /^\/api\/personas\/[^/]+\/lock$/, () => new Response('the demo does not lock', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/frame$/, () => new Response('the demo does not keep framing', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/image-touching$/, () => new Response('the demo does not keep image settings', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/image-settings$/, () => new Response('the demo does not keep image settings', { status: 501 })],
  ['GET', /^\/api\/personas\/[^/]+\/chats$/, () => fx.personaHistory],
  ['GET', /^\/api\/personas\/[^/]+\/memory$/, () => fx.personaMemory],
  ['GET', /^\/api\/personas\/[^/]+\/week$/, (url) => fx.personaWeek(url.searchParams.get('date')) ?? new Response('not a date', { status: 400 })],
  ['POST', /^\/api\/personas\/[^/]+\/routine\/cell$/, () => new Response('the demo does not change routines', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/routine\/draft$/, () => new Response('the demo does not draft routines', { status: 501 })],
  ['PUT', /^\/api\/personas\/[^/]+\/routine\/draft$/, () => new Response('the demo does not change routines', { status: 501 })],
  ['DELETE', /^\/api\/personas\/[^/]+\/routine\/draft$/, () => new Response('the demo does not change routines', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/routine\/draft\/approve$/, () => new Response('the demo does not change routines', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/life\/draft$/, () => new Response('the demo does not draft life profiles', { status: 501 })],
  ['PUT', /^\/api\/personas\/[^/]+\/life\/draft$/, () => new Response('the demo does not change life profiles', { status: 501 })],
  ['DELETE', /^\/api\/personas\/[^/]+\/life\/draft$/, () => new Response('the demo does not change life profiles', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/life\/draft\/approve$/, () => new Response('the demo does not change life profiles', { status: 501 })],
  ['GET', /^\/api\/personas\/[^/]+\/people$/, (url) => fx.personaPeopleAsOf(url.searchParams.get('as_of'))],
  ['POST', /^\/api\/personas\/[^/]+\/people\/proposal$/, () => new Response('the demo does not read identity.md', { status: 501 })],
  ['DELETE', /^\/api\/personas\/[^/]+\/people\/proposal$/, () => new Response('the demo does not change their people', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/people\/proposal\/accept$/, () => new Response('the demo does not change their people', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/people$/, () => new Response('the demo does not change their people', { status: 501 })],
  ['PUT', /^\/api\/personas\/[^/]+\/people\/[^/]+$/, () => new Response('the demo does not change their people', { status: 501 })],
  ['DELETE', /^\/api\/personas\/[^/]+\/people\/[^/]+$/, () => new Response('the demo does not change their people', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/people\/[^/]+\/events$/, () => new Response('the demo does not change their people', { status: 501 })],
  ['DELETE', /^\/api\/personas\/[^/]+\/people\/[^/]+\/events\/[^/]+$/, () => new Response('the demo does not change their people', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/memory$/, () => new Response('the demo does not change memories', { status: 501 })],
  ['GET', /^\/api\/personas\/[^/]+\/review$/, () => fx.personaReview],
  ['POST', /^\/api\/personas\/[^/]+\/(approve|reject)$/, () => new Response('the demo does not approve or reject personas', { status: 501 })],
  ['POST', /^\/api\/personas\/[^/]+\/chats$/, () => ({ key: 'p-0123456789ab', session: 'demo', refused: [] })],
  ['POST', /^\/api\/personas\/[^/]+\/resume$/, () => ({ key: 'p-0123456789ab', refused: [] })],
  ['GET', /^\/api\/persona-chat\/[^/]+$/, () => fx.personaTranscript],
  // Never reached through `fetch` — `EventSource` is replaced below — and
  // listed for `check-demo`, as the assistant's stream is.
  ['GET', /^\/api\/persona-chat\/[^/]+\/events$/, () => text('')],
  [
    'POST',
    /^\/api\/persona-chat\/[^/]+\/send$/,
    async (_url, _params, init) => {
      let typed = '';
      try {
        typed = JSON.parse(init?.body ?? '{}').text ?? '';
      } catch {
        /* still a send */
      }
      replayPersona(typed);
      return { started: true };
    },
  ],
  ['POST', /^\/api\/persona-chat\/[^/]+\/cancel$/, () => ({ cancelled: false })],
  ['POST', /^\/api\/persona-chat\/[^/]+\/call$/, () => ({ counted: true })],
  ['POST', /^\/api\/persona-chat\/[^/]+\/call-regenerate$/, () => new Response('the demo has no calls', { status: 501 })],
  // The demo's persona draws nothing, so there is no picture to show or edit.
  ['GET', /^\/api\/persona-chat\/[^/]+\/file$/, () => new Response('no such file', { status: 404 })],
  // Nor does its assistant chat: a picture's Download (`downloadPicture`, a
  // fetch `check-demo` cannot read the path of) would find nothing either.
  ['GET', /^\/api\/chat\/[^/]+\/file$/, () => new Response('no such file', { status: 404 })],
  // The picture cards' verdicts, on both chats: the demo draws no picture
  // to have one on, keeps none, and says no tap stands.
  ['POST', /^\/api\/(chat|persona-chat)\/[^/]+\/picture\/act$/, () => new Response('the demo keeps no verdicts', { status: 501 })],
  ['POST', /^\/api\/(chat|persona-chat)\/[^/]+\/picture\/taps$/, () => ({ taps: {} })],
  ['GET', /^\/api\/persona-chat\/[^/]+\/cited$/, () => fx.personaCited],
  ['POST', /^\/api\/persona-chat\/[^/]+\/save$/, () => ({ name: 'study-guide.md' })],
  ['POST', /^\/api\/persona-chat\/[^/]+\/upload$/, () => new Response('the demo does not keep uploads', { status: 501 })],

  ['GET', /^\/api\/sessions$/, () => fx.sessions],
  // The drawer's archive: nothing is filed away in the demo, and saying so
  // beats showing the earlier list a second time under another heading.
  ['GET', /^\/api\/history$/, (url) =>
    url.searchParams.get('archived') === 'true' ? { sessions: [] } : fx.history],
  // An incognito chat reads back as one, empty, so the demo shows its banner
  // and End rather than the fixture conversation under an incognito key.
  ['GET', /^\/api\/chat\/([^/]+)$/, (_url, [key]) =>
    key.startsWith('incognito-')
      ? { ...fx.transcript, entries: [], drafts: [], todo: [], taint: { private: false, untrusted: false }, usage: null, incognito: true }
      : fx.transcript],
  // The plan alone, as the transcript read above carries it — an incognito
  // chat's is empty, like the rest of it.
  ['GET', /^\/api\/chat\/([^/]+)\/todo$/, (_url, [key]) =>
    ({ todo: key.startsWith('incognito-') ? [] : fx.transcript.todo ?? [] })],
  ['POST', /^\/api\/chat\/[^/]+$/, () => text('')],
  // The chip's picker reads the router; switching is on the demo boundary.
  ['GET', /^\/api\/features$/, () => fx.features],
  ['GET', /^\/api\/model$/, () => fx.modelList],
  ['POST', /^\/api\/incognito$/, () => ({ key: 'incognito-demo' })],
  ['POST', /^\/api\/incognito\/[^/]+\/(end|alive)$/, () => text('')],
  // The fixture bell remembers reads until the demo is reloaded.
  ['GET', /^\/api\/notifications$/, () => bell],
  ['POST', /^\/api\/notifications\/read$/, (_url, _, init) => {
    const { all, id } = JSON.parse(init.body);
    for (const item of bell.items) if (all || item.id === id) item.read = true;
    bell.unread = bell.items.filter((n) => !n.read).length;
    return bell;
  }],
  ['GET', /^\/api\/notifications\/events$/, () => text('')],
  // Never reached: `EventSource` is replaced wholesale below, so the stream
  // does not go through `fetch` at all. Listed anyway, because `check-demo`
  // asks this table whether every endpoint the app reaches is accounted for,
  // and "it is handled somewhere else" is exactly the answer a guard should
  // be told explicitly rather than left to infer.
  ['GET', /^\/api\/chat\/[^/]+\/events$/, () => text('')],

  // The one interactive path. Whatever is typed, the scripted run replays:
  // the demo has no model behind it and should not pretend to, which is what
  // the frame's caption on the docs site says out loud.
  [
    'POST',
    /^\/api\/chat\/[^/]+\/send$/,
    async (_url, _params, init) => {
      let typed = '';
      let request_id;
      try {
        const body = JSON.parse(init?.body ?? '{}');
        typed = body.text ?? '';
        request_id = body.request_id;
      } catch {
        // A body that will not parse is still a send; the script does not
        // depend on it.
      }
      replay(typed, request_id);
      return { started: true };
    },
  ],
  ['POST', /^\/api\/chat\/[^/]+\/cancel$/, () => text('')],
  [
    'POST',
    /^\/api\/chat\/[^/]+\/mode$/,
    async (_url, _params, init) => {
      // The mode chip tracks the *server*, not the tap — the real one echoes
      // the change back over the stream, so the demo does too. Getting this
      // wrong would make the chip look local, which is the opposite of the
      // property the docs describe.
      let mode = 'read_only';
      try {
        mode = JSON.parse(init?.body ?? '{}').mode ?? mode;
      } catch {
        /* keep the default */
      }
      setTimeout(() => emit({ type: 'mode', mode }), 60);
      return text('');
    },
  ],
  [
    'POST',
    /^\/api\/chat\/[^/]+\/auto$/,
    async (_url, _params, init) => {
      // The auto chip tracks the server too, for the same reason as the mode
      // chip: the real one echoes the change back over the stream.
      let on = false;
      try {
        on = JSON.parse(init?.body ?? '{}').on === true;
      } catch {
        /* keep it off */
      }
      setTimeout(() => emit({ type: 'auto', on }), 60);
      return json({ ok: true, auto: on });
    },
  ],

  // The demo boundary: everything that would change something outside the
  // browser, plus the queue panes deep enough to need a real store behind
  // them. Each answers with a sentence naming itself as the demo, because
  // every one of these paths surfaces its error text in the pane that called
  // it — so the alternative is a page that reads as a broken feature.
  //
  // Deliberately enumerated rather than a trailing catch-all. A catch-all
  // would also swallow the next endpoint somebody adds, and `check-demo`
  // would go green on a page the demo cannot actually draw.
  //
  // The five `settings/(reflections|rules)/…` verbs are the one group here
  // that `check-demo` cannot see: `SettingsLearning.svelte` reaches them
  // through its one `act(path, body, fallback)` helper, so the path is a
  // variable at the `fetch` call and the guard's regex — which reads
  // literals — never learns of them. They are listed anyway, and this
  // paragraph is why: without an entry each one falls through to "demo: no
  // fixture for POST /api/…", which the learning pane renders in its own
  // error card, and a docs reader sees a broken feature rather than a
  // declined one.
  [
    '*',
    new RegExp(
      '^/api/(' +
        [
          'chat/[^/]+/(answer|upload|grants)',
          'outbox/[^/]+/[^/]+',
          'workflows/[^/]+/[^/]+',
          'mail/(act|compose)',
          'notes(/edit)?',
          'entity/(alias|unalias)',
          'entity/merge',
          'entity/create',
          'proposals/[^/]+/[^/]+/[^/]+',
          'tasks/[a-z]+',
          'questions/[a-z]+',
          'frontdoor/act',
          'queue/(groups|items|verdict|bind|sample)',
          'queue/shadow/verdict',
          'settings/charter',
          'settings/reflections/(edit|drop|restore)',
          'settings/rules/(retire|restore)',
          'settings/voice/clone(/delete)?',
          'library/voices/(sample|lock)',
          'speak',
          'settings/lock',
          'settings/chats',
          'settings/skills/(save|create)',
          'settings/skills/drafts/(install|discard|save)',
          'github/picker/(selection|packages)',
          'settings/images',
          'model/(use|cancel)',
          'resume',
          'sessions/[^/]+(/(archive|unarchive))?',
          'dictate',
          'offer',
          'facts(/retract)?',
        ].join('|') +
        ')$',
    ),
    () =>
      new Response(
        'This is the documentation demo — it has fixtures behind it, not a mecha. ' +
          'Run `mecha serve` on your own machine to do this for real.',
        { status: 501 },
      ),
  ],
];

function route(method, url, init) {
  for (const [verb, pattern, handler] of ROUTES) {
    if (verb !== '*' && verb !== method) continue;
    const match = pattern.exec(url.pathname);
    if (match) return handler(url, match.slice(1), init);
  }
  return null;
}

export function installDemo() {
  const realFetch = globalThis.fetch.bind(globalThis);

  globalThis.fetch = async (input, init) => {
    const raw = typeof input === 'string' ? input : input.url;
    const url = new URL(raw, location.href);
    if (!url.pathname.startsWith('/api/')) return realFetch(input, init);

    const method = (init?.method ?? 'GET').toUpperCase();
    const answer = await route(method, url, init);
    if (answer === null) {
      return new Response(`demo: no fixture for ${method} ${url.pathname}`, { status: 501 });
    }
    return answer instanceof Response ? answer : json(answer);
  };

  // EventSource, minus the network. The demo emits messages; render-check
  // also invokes the page's onerror handler to exercise reconnect ordering.
  // This is a fixture, not a general EventSource polyfill.
  class DemoEventSource {
    constructor(url) {
      this.url = url;
      this.onmessage = null;
      this.readyState = 1;
      // `stream` is the chat's, which a scripted run pushes to. The shell's
      // bell opens a stream of its own for the page's whole life, and must
      // not take the chat's place.
      if (!String(url).startsWith('/api/notifications/')) stream = this;
    }

    push(event) {
      if (this.readyState !== 1) return;
      this.onmessage?.({ data: JSON.stringify(event) });
    }

    close() {
      this.readyState = 2;
      if (stream === this) stream = null;
    }
  }

  globalThis.EventSource = DemoEventSource;
}
