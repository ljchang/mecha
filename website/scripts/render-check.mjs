// Load every page of the embedded demo in a real browser and fail if one of
// them breaks.
//
// **Why this exists.** `check-demo.mjs` proves every endpoint has a fixture and
// `docusaurus build` proves the prose compiles, and a page can still be broken
// with both of them green — because neither executes the app's JavaScript.
// That is not hypothetical: `web/src/lib/Tasks.svelte` shipped in v0.1.16
// calling `stalled(t)`, a function nothing defines, where the server stamps a
// `stalled` *field*. `stateOf` runs on every card, so a board with any task at
// all rendered its header and no tasks, with a `ReferenceError` on the console.
// Nothing in the Rust suite covers it — the defect is entirely in the Svelte —
// and it was found by loading the page and looking at it. This is that, as a
// step that runs every time.
//
// **What counts as broken**, in three kinds, because they fail differently:
//
//   - An uncaught error or a console error. The `stalled` class.
//   - A page that drew almost nothing. A component that throws during render
//     leaves the shell and the nav behind, which looks like a page rather than
//     a crash — so a byte floor is what separates them.
//   - A page showing one of the app's own failure affordances. A fixture with
//     the wrong shape does not throw; it renders "could not reach the box", or
//     an empty pane, which reads to a docs reader as a feature that does
//     nothing.
//
// It also drives one scripted turn, because the docs claim a reader can watch a
// run happen and a static load does not check that claim.
//
// **Skipping is loud.** With no browser installed this warns and exits 0, so a
// docs-only checkout still builds — but `MECHA_DOCS_REQUIRE_BROWSER=1` turns
// that into a failure, and CI sets it. Same rule as the Rust integration tests
// and `MECHA_TEST_REQUIRE_BACKENDS=1`: in CI a silently skipped check reads
// exactly like a passing one.

import {createServer} from 'node:http';
import {readFile, stat} from 'node:fs/promises';
import {readFileSync, existsSync} from 'node:fs';
import {dirname, extname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const demo = resolve(here, '../static/demo');
const app = resolve(here, '../../web/src/App.svelte');
const REQUIRED = process.env.MECHA_DOCS_REQUIRE_BROWSER === '1';

function bail(message) {
  if (REQUIRED) {
    console.error(`render-check: ${message}`);
    process.exit(1);
  }
  console.warn(`render-check: ${message} — skipping (set MECHA_DOCS_REQUIRE_BROWSER=1 to fail)`);
  process.exit(0);
}

if (!existsSync(join(demo, 'index.html'))) {
  bail('static/demo is not built; run `npm run build-demo`');
}

let chromium;
try {
  ({chromium} = await import('playwright'));
} catch {
  bail('playwright is not installed');
}

// The routes come from the app itself, so a page added to `App.svelte` is
// checked without anyone remembering to add it here. The review sub-panes are
// listed separately because they are hash suffixes the view interprets rather
// than entries in that array, and the docs link straight into them.
const source = readFileSync(app, 'utf8');
const declared = /const views = \[([^\]]*)\]/.exec(source);
if (!declared) {
  bail('could not read the view list out of App.svelte');
}
const ROUTES = [
  ...[...declared[1].matchAll(/'([^']+)'/g)].map((m) => (m[1] === 'home' ? '' : m[1])),
  'mail/drafts',
  'review/outbox', // saved address before Drafts moved into Mail
  'review/graph',
  'review/frontdoor',
  'autopilot/schedules',
  'autopilot/followups',
  // The Jobs sub-tab's old addresses, which land in Autopilot.
  'jobs',
  'tasks/background',
  'tasks/workflows',
  // The board's views are hash suffixes as well; home links into this one
  // (Review's agent jobs, where run questions live).
  'tasks/jobs',
  // Settings' panes are hash suffixes too, and they hold nearly all of the
  // settings code — a gate that visits only `#settings` checks three rows and
  // a chevron.
  'settings/charter',
  'settings/learning',
  'settings/skills',
  'settings/voice',
  // A dashboard is a hash suffix too, and it is where the renderer lives;
  // `#hud` alone draws only the list.
  'hud/lab_week',
];

// Enough that a shell-plus-nav crash cannot clear it. The nav alone is about
// thirty characters; the thinnest real page (the front door, holding one
// request) came in at 153.
const FLOOR = 120;

// The app's own ways of saying it could not read something.
const DISTRESS = [
  'Could not reach the box',
  'demo: no fixture',
  'The live demo is not built',
  'could not look',
  'could not be read',
];

const TYPES = {
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.css': 'text/css',
  '.svg': 'image/svg+xml',
  '.woff': 'font/woff',
  '.woff2': 'font/woff2',
  '.json': 'application/json',
};

const server = createServer(async (request, response) => {
  const path = decodeURIComponent(new URL(request.url, 'http://x').pathname);
  const file = join(demo, path === '/' ? 'index.html' : path);
  // Containment, on the same rule every model-supplied path in this project
  // follows: resolve, then prove the result is still inside.
  if (!resolve(file).startsWith(demo)) {
    response.writeHead(403).end();
    return;
  }
  try {
    await stat(file);
    response.writeHead(200, {'content-type': TYPES[extname(file)] ?? 'application/octet-stream'});
    response.end(await readFile(file));
  } catch {
    response.writeHead(404).end();
  }
});

await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const base = `http://127.0.0.1:${server.address().port}/index.html`;

let browser;
try {
  browser = await chromium.launch();
} catch (error) {
  server.close();
  bail(`could not launch chromium (${String(error.message).split('\n')[0]}) — \`npx playwright install chromium\``);
}

const failures = [];
let checked = 0;

for (const route of ROUTES) {
  const context = await browser.newContext({viewport: {width: 420, height: 900}});
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text());
  });

  await page.goto(base + (route ? `#${route}` : ''), {waitUntil: 'networkidle'});
  await page.waitForTimeout(700);
  const body = await page.innerText('body');
  const name = route || 'home';

  if (errors.length) failures.push(`${name}: ${errors[0].split('\n')[0]}`);
  if (body.length < FLOOR) failures.push(`${name}: drew only ${body.length} characters`);
  for (const needle of DISTRESS) {
    if (body.includes(needle)) failures.push(`${name}: shows "${needle}"`);
  }

  checked += 1;
  await context.close();
}

// Keep both actions reachable as the keyboard takes the bottom of the screen.
// Scroll the fields to the last input and check that the board stays put.
{
  const context = await browser.newContext({viewport: {width: 390, height: 844}, hasTouch: true});
  const page = await context.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.goto(`${base}#tasks`, {waitUntil: 'networkidle'});
    await page.getByRole('button', {name: 'New project', exact: true}).waitFor();
    await page.getByRole('button', {name: 'New task', exact: true}).tap();
    const dialog = page.getByRole('dialog', {name: 'New task'});
    await dialog.waitFor();
    if (!await dialog.getByLabel('Task', {exact: true}).evaluate(el => el === document.activeElement)) {
      throw new Error('name did not get focus');
    }
    await dialog.getByLabel('Task', {exact: true}).fill('Fold indigo sails');
    for (const height of [844, 420]) {
      await page.setViewportSize({width: 390, height});
      await page.waitForFunction(() => document.querySelector('dialog.sheet').offsetHeight === visualViewport.height);
      const ok = await dialog.evaluate((sheet, height) => {
        const pane = sheet.querySelector('.fields');
        const board = sheet.closest('[data-work-scroll]');
        const before = board.scrollTop;
        pane.scrollTop = pane.scrollHeight;
        const notes = pane.querySelector('textarea').getBoundingClientRect();
        const actions = [...sheet.querySelectorAll('footer button')];
        return (height > 420 || pane.scrollTop > 0) && notes.bottom <= pane.getBoundingClientRect().bottom + 1
          && board.scrollTop === before && getComputedStyle(board).overflowY === 'hidden'
          && actions.length === 2 && actions.every(button => {
            const box = button.getBoundingClientRect();
            return box.top >= notes.bottom && box.bottom <= height && box.height >= 44;
          });
      }, height);
      if (!ok) failures.push(`tasks: fields or footer unreachable at 390x${height}`);
    }
    await dialog.getByRole('button', {name: 'Add task', exact: true}).tap();
    await page.getByText('Fold indigo sails', {exact: true}).first().waitFor();
  } catch (e) {
    failures.push(`task sheet: ${String(e.message).split('\n')[0]}`);
  }
  checked += 1;
  await context.close();
}

// The page rereads what is waiting every few seconds. A schedule card being
// rejected must keep its reason through that, then send it and say so in view.
{
  const context = await browser.newContext({viewport: {width: 360, height: 844}, hasTouch: true});
  const page = await context.newPage();
  page.setDefaultTimeout(5000);
  try {
    await page.clock.install();
    await page.goto(`${base}#home`, {waitUntil: 'networkidle'});
    await page.evaluate(() => {
      const id = 'job-demo-watch';
      const real = globalThis.fetch;
      const edit = {name: 'tide-watch', description: 'Watch the tide table', watching: 'The tide table', address: '',
        schedule: '0 * * * *', timezone: 'UTC', prompt: 'Say what changed.\n'.repeat(40), program: 'print(1)', tools: ['fs_read']};
      window.reads = {asks: 0, card: 0, sent: [], pending: true};
      globalThis.fetch = async (url, init) => {
        const answer = (body) => new Response(JSON.stringify(body), {headers: {'content-type': 'application/json'}});
        const path = String(url).split('?')[0];
        if (path === '/api/asks') {
          window.reads.asks += 1;
          return answer({gaps: [], items: !window.reads.pending ? [] : [{source: 'job', id, kind: 'accept', name: 'tide-watch', schedule: 'tide-watch', tainted: false}]});
        }
        if (path === `/api/proposals/proposedjobs/${id}`) {
          window.reads.card += 1;
          return answer({id, text: 'tide-watch', pending: true, edit, reads: 'Files', reading: 'high at noon'});
        }
        if (path === `/api/proposals/proposedjobs/${id}/reject`) {
          window.reads.sent.push(JSON.parse(init.body));
          window.reads.pending = false;
          return answer({ok: true, said: 'Rejected tide-watch.'});
        }
        return real(url, init);
      };
      location.hash = '#tasks';
    });
    const row = page.locator('.needs article').filter({hasText: 'tide-watch'}).first();
    const press = name => row.getByRole('button', {name, exact: true}).tap();
    async function refresh() {
      const before = await page.evaluate(() => window.reads.asks);
      await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
      await page.waitForFunction(n => window.reads.asks > n, before);
    }
    async function start() {
      await page.evaluate(() => window.reads.pending = true);
      await refresh();
      const summary = row.locator('.summary');
      if (await summary.getAttribute('aria-expanded') !== 'true') await summary.tap();
      await press('Review proposal');
      await press('Reject');
      await row.getByText('Rejecting in 5 seconds.', {exact: true}).waitFor();
      if (await row.evaluate(el => el.scrollWidth > el.clientWidth)) throw new Error('hold overflows the phone');
    }
    async function check(...reasons) {
      const sent = await page.evaluate(() => window.reads.sent);
      if (sent.length !== reasons.length || sent.some((b, i) => b.reason !== reasons[i] || b.read !== true || b.edit)) {
        throw new Error('unexpected decisions ' + JSON.stringify(sent));
      }
    }
    await start();
    await page.clock.fastForward(3000);
    await refresh();
    await check();
    await page.clock.fastForward(2100);
    await row.waitFor({state: 'detached'});
    await check('');

    await start();
    await press('Undo');
    await page.clock.fastForward(5100);
    await check('');
    await press('Reject');
    await press('Say why');
    const reason = row.getByLabel('Reason for declining');
    if (!await reason.evaluate(el => el === document.activeElement)) throw new Error('reason did not get focus');
    await reason.fill('Not needed');
    await refresh();
    await page.clock.fastForward(5100);
    if (await reason.inputValue() !== 'Not needed' || await page.evaluate(() => window.reads.card) !== 2) {
      throw new Error('a refresh replaced the open card');
    }
    await check('');
    await press('Reject');
    const said = page.getByText('Rejected tide-watch.', {exact: true});
    await said.waitFor();
    await row.waitFor({state: 'detached'});
    const box = await said.boundingBox();
    if (!box || box.y < 0 || box.y > 700) throw new Error('the result of the reject is out of view');
    await check('', 'Not needed');

    await start();
    await page.evaluate(() => location.hash = '#home');
    await row.waitFor({state: 'detached'});
    await check('', 'Not needed', '');
    await page.clock.fastForward(5100);
    await check('', 'Not needed', '');

    // Leaving while saying why is still the reject, with the words typed.
    await page.evaluate(() => location.hash = '#tasks');
    await start();
    await press('Say why');
    await reason.fill('Too often');
    await page.evaluate(() => location.hash = '#home');
    await row.waitFor({state: 'detached'});
    await check('', 'Not needed', '', 'Too often');
  } catch (e) {
    failures.push(`reject a schedule: ${String(e.message).split('\n')[0]}`);
  }
  checked += 1;
  await context.close();
}

// The interactive claim: the docs say a reader can send a message and watch a
// turn run. A page that loads but whose scripted run never arrives would pass
// every check above.
{
  const context = await browser.newContext({viewport: {width: 420, height: 900}});
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  await page.goto(`${base}#chat`, {waitUntil: 'networkidle'});
  await page.locator('textarea').last().fill('does the scripted run arrive?');
  await page.keyboard.press('Enter');
  await page.waitForTimeout(5000);
  const body = await page.innerText('body');
  for (const [what, ok] of [
    ['the typed turn', body.includes('does the scripted run arrive?')],
    ['a tool call', body.includes('recall')],
    ['the staging notice', body.includes('staged, not executed')],
    ['the draft card', body.includes('Thank you for thinking of me')],
  ]) {
    if (!ok) failures.push(`chat run: ${what} never appeared`);
  }
  if (errors.length) failures.push(`chat run: ${errors[0].split('\n')[0]}`);
  checked += 1;
  await context.close();
}

// Every check above runs at phone width, where App.svelte mounts Mail.svelte.
// A desktop reader of the docs gets MailDesk.svelte instead, so load it at a
// desk's width and drive the keys the page is built around: the list and the
// open thread draw, Enter takes a row off the list, and z brings it back.
{
  const context = await browser.newContext({viewport: {width: 1440, height: 900}});
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text());
  });
  try {
    await page.goto(`${base}#mail`, {waitUntil: 'networkidle'});
    await page.waitForSelector('.desk .row', {timeout: 5000});
    await page.waitForSelector('.reader article', {timeout: 5000});
    const before = await page.locator('.desk .row').count();
    await page.keyboard.press('j');
    await page.keyboard.press('Enter');
    const held = await page.locator('.desk .row').count();
    await page.keyboard.press('z');
    const undone = await page.locator('.desk .row').count();
    for (const [what, ok] of [
      ['a list of threads', before > 0],
      ['Enter taking the row off the list', held === before - 1],
      ['z bringing it back', undone === before],
    ]) {
      if (!ok) failures.push(`mail desk: ${what} did not happen`);
    }
  } catch (error) {
    failures.push(`mail desk: ${String(error.message).split('\n')[0]}`);
  }
  if (errors.length) failures.push(`mail desk: ${errors[0].split('\n')[0]}`);
  checked += 1;
  await context.close();
}

// The phone page's gestures, at the width every check above uses: a row
// swiped right leaves the list and Undo brings it back, a drag that starts
// vertical does nothing, a left swipe archives, and accepting from the
// thread view opens the next thread in place rather than the list.
{
  const context = await browser.newContext({viewport: {width: 420, height: 900}});
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text());
  });
  try {
    await page.goto(`${base}#mail`, {waitUntil: 'networkidle'});
    await page.waitForSelector('.page .row', {timeout: 5000});
    const before = await page.locator('.page .row').count();
    const box = await page.locator('.page .row').first().boundingBox();
    const y = box.y + box.height / 2;
    await page.mouse.move(box.x + 60, y);
    await page.mouse.down();
    for (let s = 1; s <= 10; s++) await page.mouse.move(box.x + 60 + 16 * s, y);
    await page.mouse.up();
    const swiped = await page.locator('.page .row').count();
    // Only a swipe that acted leaves an Undo; a missed one is the finding
    // below, not a 30 s wait for a button that will never appear.
    if (swiped < before) await page.locator('.toast .undo').click({timeout: 3000});
    const undone = await page.locator('.page .row').count();
    // A drag that starts vertical is a scroll, never an archive: the one
    // accidental-destructive path on this page. This one ends 120px left,
    // past the archive threshold, so only the vertical abandon stops it.
    await page.mouse.move(box.x + 250, y);
    await page.mouse.down();
    for (let s = 1; s <= 10; s++) await page.mouse.move(box.x + 250 - 12 * s, y + 20 * s);
    await page.mouse.up();
    const scrolled = await page.locator('.page .row').count();
    // A left swipe archives.
    await page.mouse.move(box.x + 250, y);
    await page.mouse.down();
    for (let s = 1; s <= 10; s++) await page.mouse.move(box.x + 250 - 16 * s, y);
    await page.mouse.up();
    const archived = await page.locator('.page .row').count();
    if (archived < before) await page.locator('.toast .undo').click({timeout: 3000});
    await page.locator('.page .row').first().click();
    await page.waitForSelector('.threadhead', {timeout: 5000});
    const first = await page.locator('.reader h1').innerText();
    await page.locator('.bigaccept').click();
    const next = await page.locator('.reader h1').innerText();
    for (const [what, ok] of [
      ['a list of threads', before > 0],
      ['a right swipe taking the row off the list', swiped === before - 1],
      ['Undo bringing it back', undone === before],
      ['a mostly vertical drag leaving the list alone', scrolled === before],
      ['a left swipe taking the row off the list', archived === before - 1],
      ['Accept opening the next thread in place', next !== first],
    ]) {
      if (!ok) failures.push(`mail phone: ${what} did not happen`);
    }
  } catch (error) {
    failures.push(`mail phone: ${String(error.message).split('\n')[0]}`);
  }
  if (errors.length) failures.push(`mail phone: ${errors[0].split('\n')[0]}`);
  checked += 1;
  await context.close();
}

// Drafts is one page on both sides of Mail's breakpoint. The old address
// must open the requested event even though the default filter is Mail.
for (const width of [420, 1440]) {
  const context = await browser.newContext({viewport: {width, height: 900}});
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  page.setDefaultTimeout(5000);
  try {
    await page.goto(`${base}#mail`, {waitUntil: 'networkidle'});
    await page.getByRole('button', {name: 'Drafts', exact: true}).click();
    await page.waitForURL(`${base}#mail/drafts`);
    await page.locator('.ob .fchip.on').filter({hasText: 'Mail'}).waitFor();
    await page.locator('.nav-item.active .badge').waitFor();
    if (await page.locator('.ob .row').count() !== 3) failures.push(`drafts ${width}: expected three mail drafts`);
    if (width === 1440) {
      await page.keyboard.press('?');
      await page.getByRole('dialog', {name: 'Drafts keyboard shortcuts'}).waitFor();
      await page.keyboard.press('Escape');
    }
    await page.evaluate(() => { location.hash = 'review/outbox/ob-4419'; });
    await page.waitForURL(`${base}#mail/drafts/ob-4419`);
    await page.locator('.ob .pane .kpill.k-event').waitFor();
  } catch (error) {
    failures.push(`drafts ${width}: ${String(error.message).split('\n')[0]}`);
  }
  if (errors.length) failures.push(`drafts ${width}: ${errors[0].split('\n')[0]}`);
  checked++;
  await context.close();
}

// Chat creation is a POST, before either transcript GET or EventSource.
// Delay the opening response, leave the view, then simulate a server restart:
// this measures cancellation and reconnects in the actual compiled component.
{
  const context = await browser.newContext({viewport: {width: 420, height: 900}});
  const page = await context.newPage();
  try {
    await page.goto(`${base}#home`, {waitUntil: 'networkidle'});
    await page.evaluate(() => {
      const originalFetch = globalThis.fetch;
      const OriginalSource = globalThis.EventSource;
      const probe = window.chatProbe = {opens: 0, reads: 0, streams: [], violations: [], opened: false};
      globalThis.fetch = async (url, options) => {
        if (/^\/api\/chat\/[^/]+$/.test(url)) {
          if (options?.method === 'POST') {
            probe.opens++;
            if (new Headers(options.headers).get('x-mecha-request') !== '1') probe.violations.push('unguarded open');
            if (probe.opens === 1) await new Promise(resolve => { probe.release = resolve; });
            probe.opened = true;
          } else {
            probe.reads++;
            if (!probe.opened) probe.violations.push('read before open');
          }
        }
        return originalFetch(url, options);
      };
      globalThis.EventSource = class extends OriginalSource {
        constructor(url) {
          super(url);
          if (!probe.opened) probe.violations.push('stream before open');
          probe.streams.push(this);
        }
      };
      location.hash = 'chat';
    });
    await page.waitForFunction(() => window.chatProbe.release, null, {timeout: 5000});
    await page.evaluate(() => { location.hash = 'home'; });
    await page.waitForTimeout(100);
    await page.evaluate(() => window.chatProbe.release());
    await page.waitForTimeout(100);
    const abandoned = await page.evaluate(() => window.chatProbe.reads + window.chatProbe.streams.length);
    if (abandoned !== 0) failures.push('chat connection: an abandoned open loaded or subscribed');
    await page.evaluate(() => { location.hash = 'chat'; });
    await page.waitForFunction(() => window.chatProbe.reads >= 1 && window.chatProbe.streams.length >= 1, null, {timeout: 5000});
    await page.evaluate(() => {
      window.chatProbe.opened = false; // the restarted server lost its session map
      window.chatProbe.streams.at(-1).onerror();
    });
    await page.waitForFunction(() => window.chatProbe.opens >= 3 && window.chatProbe.reads >= 2 && window.chatProbe.streams.length >= 2, null, {timeout: 5000});
    const violations = await page.evaluate(() => window.chatProbe.violations);
    if (violations.length) failures.push(`chat connection: ${violations.join(', ')}`);
  } catch (e) {
    failures.push(`chat connection: ${String(e.message).split('\n')[0]}`);
  }
  checked++;
  await context.close();
}

// Permanent opening refusals stop; transient failures back off. Exercise
// the compiled component with real timers so the retry policy is observable.
{
  const context = await browser.newContext({viewport: {width: 420, height: 900}});
  const page = await context.newPage();
  try {
    await page.goto(`${base}#home`, {waitUntil: 'networkidle'});
    await page.evaluate(() => {
      const originalFetch = globalThis.fetch;
      const probe = window.retryProbe = {mode: 'forbidden', attempts: []};
      globalThis.fetch = async (url, options) => {
        if (/^\/api\/chat\/[^/]+$/.test(url) && options?.method === 'POST') {
          probe.attempts.push(Date.now());
          if (probe.mode === 'forbidden') return new Response('not the owner', {status: 403});
          if (probe.attempts.length <= 2) return new Response('unavailable', {status: 503});
        }
        return originalFetch(url, options);
      };
      location.hash = 'chat';
    });
    await page.waitForFunction(() => window.retryProbe.attempts.length > 0);
    await page.waitForTimeout(1800);
    if (await page.evaluate(() => window.retryProbe.attempts.length !== 1)) {
      failures.push('chat retry: repeated a permanent opening refusal');
    }
    await page.evaluate(() => { location.hash = 'home'; });
    await page.waitForTimeout(100);
    await page.evaluate(() => {
      window.retryProbe.mode = 'transient';
      window.retryProbe.attempts = [];
      location.hash = 'chat';
    });
    await page.waitForFunction(() => window.retryProbe.attempts.length >= 3, null, {timeout: 8000});
    const times = await page.evaluate(() => window.retryProbe.attempts);
    if (times[1] - times[0] < 1400 || times[2] - times[1] < 2900) {
      failures.push('chat retry: transient opening failures did not back off');
    }
  } catch (e) {
    failures.push(`chat retry: ${String(e.message).split('\n')[0]}`);
  }
  checked++;
  await context.close();
}

// Two independent pages receive the same broadcast. Equal text from two
// requests must remain two messages, whichever arrives first: POST or SSE.
{
  const contexts = await Promise.all([browser.newContext(), browser.newContext()]);
  const pages = await Promise.all(contexts.map(context => context.newPage()));
  let order = 'event-first';
  let steered = false;
  let reject = false;
  let discard = false;
  const steeringIds = [];
  const deferred = [];
  const broadcast = async (event) => Promise.all(pages.map(page => page.evaluate(ev => {
    window.syncProbe.source.onmessage({data: JSON.stringify(ev)});
  }, event)));
  try {
    for (const page of pages) {
      await page.exposeBinding('sendInput', async (_source, body) => {
        if (reject) return {error: 'server is shutting down'};
        const event = {type: steered ? 'queued' : 'user', text: body.text, request_id: body.request_id, spoken: false};
        if (steered) steeringIds.push(body.request_id);
        if (order === 'event-first') {
          await broadcast(event);
          if (discard) await broadcast({type: 'queued_discarded', request_ids: [body.request_id]});
          if (!steered) await broadcast({type: 'done', ok: true, stop: 'Completed'});
        } else deferred.push(event);
        return steered ? {steered: true} : {started: true};
      });
      await page.goto(`${base}#home`, {waitUntil: 'networkidle'});
      await page.evaluate(() => {
        const originalFetch = globalThis.fetch;
        const OriginalSource = globalThis.EventSource;
        window.syncProbe = {};
        // Plain HTTP origins expose crypto but not its secure-context UUID
        // method. Reproduce that capability boundary on the local test page.
        Object.defineProperty(globalThis.crypto, 'randomUUID', {value: undefined, configurable: true});
        globalThis.EventSource = class extends OriginalSource {
          constructor(url) { super(url); window.syncProbe.source = this; }
        };
        globalThis.fetch = async (url, options) => {
          if (/^\/api\/chat\/[^/]+\/send$/.test(url)) {
            const result = await window.sendInput(JSON.parse(options.body));
            return new Response(JSON.stringify(result), {status: result.error ? 503 : 200});
          }
          return originalFetch(url, options);
        };
        location.hash = 'chat';
      });
      await page.waitForFunction(() => window.syncProbe.source);
      await page.waitForTimeout(100);
    }
    const submit = async (page, text) => {
      await page.locator('textarea').last().fill(text);
      await page.keyboard.press('Enter');
    };
    const count = (page, text) => page.locator('.bubble').filter({hasText: text}).count();
    await submit(pages[0], 'cross-device identical input');
    await pages[0].waitForTimeout(150);
    for (const page of pages) {
      if (await count(page, 'cross-device identical input') !== 1) throw new Error('event-first input was missing or duplicated');
      if (await page.locator('textarea').last().getAttribute('placeholder') !== 'Ask mecha…') throw new Error('late POST response restarted a completed turn');
    }
    order = 'response-first';
    await submit(pages[1], 'cross-device identical input');
    await pages[1].waitForTimeout(150);
    for (const ev of deferred.splice(0)) await broadcast(ev);
    for (const page of pages) {
      if (await count(page, 'cross-device identical input') !== 2) throw new Error('equal inputs from different devices were merged or duplicated');
    }
    steered = true;
    order = 'event-first';
    await submit(pages[0], 'cross-device steering');
    await pages[0].waitForTimeout(150);
    for (const page of pages) {
      if (await count(page, 'cross-device steering') !== 1) throw new Error('steering was missing or duplicated');
      if (await page.locator('.bubble').filter({hasText: 'cross-device steering'}).locator('.queued-tag').innerText() !== 'queued') throw new Error('acceptance claimed delivery');
    }
    await broadcast({type: 'queued_delivered', request_id: steeringIds.at(-1)});
    for (const page of pages) {
      if (await count(page, 'cross-device steering') !== 1) throw new Error('delivery duplicated the bubble');
      if (await page.locator('.bubble').filter({hasText: 'cross-device steering'}).locator('.queued-tag').innerText() !== 'steered') throw new Error('delivery receipt was ignored');
    }
    discard = true;
    await submit(pages[0], 'too-late steering');
    await pages[0].waitForTimeout(150);
    for (const page of pages) {
      if (await count(page, 'too-late steering') !== 1) throw new Error('retraction duplicated the bubble');
      if (await page.locator('.bubble').filter({hasText: 'too-late steering'}).locator('.queued-tag').innerText() !== 'not sent — send again') throw new Error('an undelivered input still claimed delivery');
      if (await page.locator('.bubble').filter({hasText: 'too-late steering'}).locator('button.resend').count() !== 1) throw new Error('an undelivered input offered no Send again button');
    }
    reject = true;
    await submit(pages[0], 'rejected input');
    await pages[0].waitForTimeout(150);
    for (const page of pages) {
      if (await count(page, 'rejected input')) throw new Error('a rejected send appeared as accepted');
    }
  } catch (e) {
    failures.push(`chat synchronization: ${String(e.message).split('\n')[0]}`);
  }
  checked++;
  await Promise.all(contexts.map(context => context.close()));
}

// The compiled mobile UI must recover a finished workflow through guarded POSTs.
{
  const context = await browser.newContext({viewport: {width: 420, height: 900}});
  const page = await context.newPage();
  try {
    await page.goto(`${base}#tasks`, {waitUntil: 'networkidle'});
    await page.evaluate(() => {
      const originalFetch = globalThis.fetch;
      const item = {id: 'browser-workflow', title: 'Recover a finished task', section: 'ready', state: 'awaiting_owner', workflow: true};
      const data = {items: [item], closed: []};
      const probe = window.workflowProbe = {actions: []};
      globalThis.fetch = async (url, options) => {
        if (url === '/api/today') return Response.json(data);
        if (url.startsWith('/api/workflows/browser-workflow/')) {
          const action = url.split('/').at(-1);
          probe.actions.push({action, method: options?.method, header: new Headers(options?.headers).get('x-mecha-request')});
          if (action === 'close') {
            data.items = [];
            data.closed = [{...item, state: 'closed', closed_at: new Date().toISOString()}];
          } else if (action === 'reopen') {
            data.closed = [];
            data.items = [{...item, section: 'waiting', state: 'idle'}];
          }
          return Response.json({ok: true});
        }
        return originalFetch(url, options);
      };
      // Workflows are Autopilot's Follow-ups view (they left home on
      // 2026-09-28 and the task board on 2026-12-21); the hash change is
      // what mounts it under the probe.
      location.hash = 'autopilot/followups';
    });
    await page.getByRole('button', {name: 'Finish workflow', exact: true}).click({timeout: 5000});
    await page.locator('summary').filter({hasText: 'Finished workflows'}).click({timeout: 5000});
    await page.getByRole('button', {name: 'Reopen workflow', exact: true}).click({timeout: 5000});
    await page.getByRole('region', {name: 'In progress and waiting', exact: true})
      .getByRole('heading', {name: 'Recover a finished task', exact: true}).waitFor({timeout: 5000});
    const actions = await page.evaluate(() => window.workflowProbe.actions);
    if (actions.map(a => a.action).join(',') !== 'close,reopen' || actions.some(a => a.method !== 'POST' || a.header !== '1')) {
      failures.push(`workflow recovery: wrong mutation requests ${JSON.stringify(actions)}`);
    }
  } catch (e) {
    failures.push(`workflow recovery: ${String(e.message).split('\n')[0]}`);
  }
  checked++;
  await context.close();
}

await browser.close();
server.close();

// An empty denominator is a finding, not a pass. A regex that stopped matching
// `App.svelte` would otherwise report success having checked nothing.
if (checked === 0) {
  console.error('render-check: checked no pages at all — the route list came back empty');
  process.exit(1);
}

if (failures.length) {
  console.error(`render-check: ${failures.length} problem(s) across ${checked} checks:\n`);
  for (const failure of failures) console.error(`  ${failure}`);
  console.error('\nThe demo embeds the real app, so this is usually a bug in web/src — not in the fixtures.');
  process.exit(1);
}

console.log(`render-check: ${checked} checks, every page drew and none errored`);
