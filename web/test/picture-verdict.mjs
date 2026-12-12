// The picture cards' verdicts (IMAGE-LEARNING-DESIGN.md §4, step 1): the
// rules in `verdict.js`, and the state a chat page holds over them
// (`verdicts.svelte.js`, compiled here and run under Svelte's runtime).
// A fake server stands in for `serve/verdicts.rs`: no browser, no network.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  FAULTS, VERDICT_ENDPOINTS, verdictUrl, faultLabel, pressed, allPictures, noteSeen, besideOf,
  recordAct, standingTaps, withTap, noteFor, MAX_BESIDE, MAX_ASKED, REDRAW_REASONS,
} from '../src/lib/verdict.js';

let passed = 0;
function ok(what, fn) {
  return Promise.resolve(fn()).then(() => {
    passed++;
    console.log(`  ok    ${what}`);
  });
}

// --- the rules ------------------------------------------------------------

await ok('the chips are the six faults, and never `another`, which is Redraw\'s', () => {
  assert.deepEqual(FAULTS.map(([id]) => id), ['not_asked', 'not_them', 'extra_person', 'body', 'clothes', 'look']);
  assert.equal(faultLabel('clothes'), 'wrong clothes');
  assert.equal(faultLabel('another'), null);
  assert.equal(faultLabel(undefined), null);
});

await ok('a Redraw offers the faults and then `another`, the one reason that is no verdict', () => {
  assert.deepEqual(REDRAW_REASONS.map(([id]) => id), [...FAULTS.map(([id]) => id), 'another']);
  assert.equal(FAULTS.some(([id]) => id === 'another'), false, 'a 👎 never offers it');
});

await ok('the same thumb again takes the tap back; the other replaces it', () => {
  assert.equal(pressed(undefined, 'up'), 'up');
  assert.equal(pressed({ tap: 'up' }, 'up'), 'clear');
  assert.equal(pressed({ tap: 'up' }, 'down'), 'down');
  assert.equal(pressed({ tap: 'down', reason: 'look' }, 'down'), 'clear');
});

await ok("the assistant chat's doors are a closed list the demo guard reads", () => {
  assert.deepEqual(VERDICT_ENDPOINTS, ['/api/chat/X/picture/act', '/api/chat/X/picture/taps']);
  assert.equal(verdictUrl('main', '/picture/act'), '/api/chat/main/picture/act');
  assert.throws(() => verdictUrl('main', '/send'));
});

const groups = new Map([
  ['images/a.png', ['images/a.png', 'images/a2.png', 'images/a3.png']],
  ['images/b.png', ['images/b.png']],
]);

await ok('a pick names only the versions the owner was shown', () => {
  assert.deepEqual(allPictures(groups), ['images/a.png', 'images/a2.png', 'images/a3.png', 'images/b.png']);
  const seen = new Map();
  // A page opened afresh shows the newest of each card, and nothing else.
  noteSeen(seen, groups, new Map());
  assert.deepEqual(besideOf(groups, seen, 'images/a3.png'), [], 'the others were never shown');
  // Stepped back to the first: two shown, the middle one never.
  noteSeen(seen, groups, new Map([['images/a.png', 'images/a.png']]));
  assert.deepEqual(besideOf(groups, seen, 'images/a.png'), ['images/a3.png']);
  assert.deepEqual(besideOf(groups, seen, 'images/a3.png'), ['images/a.png']);
  assert.deepEqual(besideOf(groups, seen, 'images/b.png'), [], 'one version beats nothing');
  assert.deepEqual(besideOf(groups, seen, 'images/elsewhere.png'), []);
  // A choice no longer among the versions falls to the newest, as the card does.
  noteSeen(seen, groups, new Map([['images/a.png', 'images/gone.png']]));
  assert.deepEqual([...seen.get('images/a.png')].sort(), ['images/a.png', 'images/a3.png']);
});

const json = (status, data) => ({ ok: status >= 200 && status < 300, status, json: async () => data, text: async () => (typeof data === 'string' ? data : JSON.stringify(data)) });

await ok('an act goes as the fields it has, and no others', async () => {
  const asked = [];
  const post = async (url, opts) => { asked.push([url, opts.method, JSON.parse(opts.body)]); return json(200, { recorded: true, kept: true, tap: { tap: 'up' } }); };
  const said = await recordAct(post, '/api/chat/main/picture/act', { path: 'images/a.png', kind: 'up' });
  assert.deepEqual(said, { ok: true, tap: { tap: 'up' }, kept: true, why: '' });
  await recordAct(post, '/u', { path: 'images/a.png', kind: 'down', reason: 'body', unlock: 'tok' });
  await recordAct(post, '/u', { path: 'images/a.png', kind: 'pick', beside: ['images/a2.png'] });
  assert.deepEqual(asked, [
    ['/api/chat/main/picture/act', 'POST', { path: 'images/a.png', kind: 'up' }],
    ['/u', 'POST', { path: 'images/a.png', kind: 'down', reason: 'body', unlock: 'tok' }],
    ['/u', 'POST', { path: 'images/a.png', kind: 'pick', beside: ['images/a2.png'] }],
  ]);
});

await ok('a refusal is said in the server\'s words, and a switched-off feature names its fix', async () => {
  const off = await recordAct(async () => json(404, { error: 'feature_off', why: 'not enabled in [features]', fix: 'mecha features enable image_learning' }), '/u', { path: 'p', kind: 'up' });
  assert.deepEqual(off, { ok: false, why: 'image learning is off (mecha features enable image_learning)' });
  assert.equal(noteFor(off), 'not recorded: image learning is off (mecha features enable image_learning)');
  const refused = await recordAct(async () => json(409, 'an incognito chat keeps no verdict on its pictures'), '/u', { path: 'p', kind: 'up' });
  assert.equal(refused.why, 'an incognito chat keeps no verdict on its pictures');
  const down = await recordAct(async () => { throw new Error('offline'); }, '/u', { path: 'p', kind: 'up' });
  assert.deepEqual(down, { ok: false, why: 'offline' });
});

await ok('a tap that is recorded but not kept says so, and one that is says nothing', async () => {
  const full = await recordAct(async () => json(200, { recorded: true, kept: false, tap: { tap: 'down' } }), '/u', { path: 'p', kind: 'down' });
  assert.equal(full.ok && !full.kept, true);
  assert.match(noteFor(full), /not kept: the pin budget is full/);
  assert.equal(noteFor({ ok: true, kept: true }), '');
  // A development run's verdict pins nothing, and the card says that, not
  // that the budget is full.
  const dev = await recordAct(async () => json(200, { recorded: true, kept: false, unkept: 'not_owner_use', tap: { tap: 'up' } }), '/u', { path: 'p', kind: 'up' });
  assert.equal(dev.unkept, 'not_owner_use');
  assert.match(noteFor(dev), /development run/);
  assert.equal(full.unkept, undefined);
  // A reason from a newer server is not worded as the budget's.
  assert.equal(noteFor({ ok: true, kept: false, unkept: 'something_new' }), 'recorded, but the picture was not kept');
  // An act that is no tap leaves `tap` undefined; a take-back answers null.
  const other = await recordAct(async () => json(200, { recorded: true, kept: true }), '/u', { path: 'p', kind: 'download' });
  assert.equal(other.tap, undefined);
  const cleared = await recordAct(async () => json(200, { recorded: true, kept: true, tap: null }), '/u', { path: 'p', kind: 'clear' });
  assert.equal(cleared.tap, null);
  const taps = new Map([['p', { tap: 'up' }]]);
  assert.deepEqual([...withTap(taps, 'p', null)], []);
  assert.deepEqual([...withTap(taps, 'q', { tap: 'down' }).keys()], ['p', 'q']);
  assert.deepEqual([...taps.keys()], ['p'], 'the old map is untouched');
});

await ok('the standing taps come back by path, and "could not ask" is not "none"', async () => {
  const asked = [];
  const post = async (url, opts) => { asked.push(JSON.parse(opts.body)); return json(200, { taps: { 'images/a.png': { tap: 'down', reason: 'look' } } }); };
  const said = await standingTaps(post, '/u', ['images/a.png', 'images/b.png'], 'tok');
  assert.deepEqual(asked, [{ paths: ['images/a.png', 'images/b.png'], unlock: 'tok' }]);
  assert.deepEqual([...said.taps], [['images/a.png', { tap: 'down', reason: 'look' }]]);
  const failed = await standingTaps(async () => json(500, 'the verdicts could not be read'), '/u', ['p']);
  assert.equal(failed.ok, false);
  assert.equal(failed.taps, undefined);
});

await ok('a pick names at most the server\'s cap beside it, the latest versions', () => {
  const list = Array.from({ length: MAX_BESIDE + 5 }, (_, i) => `images/v${i}.png`);
  const groups = new Map([['images/v0.png', list]]);
  const seen = new Map([['images/v0.png', new Set(list)]]);
  const beside = besideOf(groups, seen, list.at(-1));
  assert.equal(beside.length, MAX_BESIDE);
  assert.equal(beside.at(-1), list.at(-2), 'the latest are the ones kept');
  assert.equal(beside.includes(list[0]), false);
});

await ok('a chat with more pictures than one question may name asks in parts, and one failed part fails the whole', async () => {
  const paths = Array.from({ length: MAX_ASKED * 2 + 3 }, (_, i) => `images/p${i}.png`);
  const sizes = [];
  const post = async (_url, opts) => {
    const asked = JSON.parse(opts.body).paths;
    sizes.push(asked.length);
    // The last picture of each part has a tap standing.
    return json(200, { taps: { [asked.at(-1)]: { tap: 'up' } } });
  };
  const said = await standingTaps(post, '/u', paths);
  assert.deepEqual(sizes, [MAX_ASKED, MAX_ASKED, 3]);
  assert.equal(said.ok, true);
  assert.deepEqual([...said.taps.keys()], [paths[MAX_ASKED - 1], paths[2 * MAX_ASKED - 1], paths.at(-1)]);
  let n = 0;
  const flaky = async (_url, opts) => (++n === 2 ? json(500, 'the verdicts could not be read') : post(_url, opts));
  const half = await standingTaps(flaky, '/u', paths);
  assert.equal(half.ok, false);
  assert.equal(half.taps, undefined, 'a half-answer is never handed back as the taps');
});

// --- the page's state -----------------------------------------------------

const { compileModule } = await import('svelte/compiler');
const client = await import('svelte/internal/client');
const source = fs.readFileSync(new URL('../src/lib/verdicts.svelte.js', import.meta.url), 'utf8')
  .replace("'./verdict.js'", `'${new URL('../src/lib/verdict.js', import.meta.url)}'`);
const compiled = compileModule(source, { filename: 'verdicts.svelte.js', generate: 'client' }).js.code
  .replace(/from (["'])(svelte(?:\/[^"']+)?)\1/g, (_, quote, specifier) => `from ${quote}${import.meta.resolve(specifier === 'svelte' ? 'svelte/internal/client' : specifier)}${quote}`);
const { PictureVerdicts } = await import(`data:text/javascript;base64,${Buffer.from(compiled).toString('base64')}`);

// A server that keeps the last tap per picture, as the store's fold does.
function server() {
  const standing = new Map();
  const acts = [];
  let fail = null;
  let hold = null;
  let stall = null;
  const post = async (url, opts) => {
    const body = JSON.parse(opts.body);
    // A stalled act is one whose line lands late: the slow request of the
    // two, since it hashes and pins a picture before it appends.
    if (stall && !url.endsWith('/picture/taps')) await stall;
    // The store is read, or written, when the request arrives; a held
    // answer is one that was made then and lands late.
    const held = hold;
    const answer = () => {
      if (fail) return json(fail[0], fail[1]);
      if (url.endsWith('/picture/taps')) {
        acts.push(['taps', body.paths]);
        return json(200, { taps: Object.fromEntries([...standing].filter(([p]) => body.paths.includes(p))) });
      }
      acts.push([body.kind, body.path, body.reason ?? body.beside ?? null]);
      const said = { recorded: true, kept: true };
      if (body.kind === 'up') standing.set(body.path, (said.tap = { tap: 'up' }));
      else if (body.kind === 'down') standing.set(body.path, (said.tap = body.reason ? { tap: 'down', reason: body.reason } : { tap: 'down' }));
      else if (body.kind === 'clear') { standing.delete(body.path); said.tap = null; }
      return json(200, said);
    };
    const made = answer();
    if (held) await held;
    return made;
  };
  return { post, acts, standing, failing: (f) => (fail = f), holding: (h) => (hold = h), stalling: (h) => (stall = h) };
}
function page(srv, state = { on: true, chat: 'main' }) {
  const v = new PictureVerdicts({
    post: srv.post,
    on: () => state.on,
    chat: () => state.chat,
    url: (suffix) => `/api/chat/${state.chat}${suffix}`,
    unlock: () => null,
  });
  return { v, state };
}

await ok('a thumb records, the same one again takes it back, and a reason follows a 👎', async () => {
  const srv = server();
  const { v } = page(srv);
  await v.press('images/a.png', 'up');
  assert.deepEqual(v.taps.get('images/a.png'), { tap: 'up' });
  await v.press('images/a.png', 'up');
  assert.equal(v.taps.has('images/a.png'), false);
  await v.press('images/a.png', 'down');
  await v.reason('images/a.png', 'not_them');
  assert.deepEqual(v.taps.get('images/a.png'), { tap: 'down', reason: 'not_them' });
  await v.press('images/a.png', 'up');
  assert.deepEqual(v.taps.get('images/a.png'), { tap: 'up' });
  assert.deepEqual(srv.acts.map(([k]) => k), ['up', 'clear', 'down', 'down', 'up']);
  assert.deepEqual(srv.acts[3], ['down', 'images/a.png', 'not_them']);
  assert.equal(v.notes.size, 0);
});

await ok('a tap the server refused leaves what stood, and says why on its own card', async () => {
  const srv = server();
  const { v } = page(srv);
  await v.press('images/a.png', 'up');
  srv.failing([500, 'the verdict was not recorded: disk full']);
  await v.press('images/a.png', 'down');
  assert.deepEqual(v.taps.get('images/a.png'), { tap: 'up' }, 'no guess at what stands');
  assert.equal(v.notes.get('images/a.png'), 'not recorded: the verdict was not recorded: disk full');
  srv.failing(null);
  await v.press('images/a.png', 'down');
  assert.equal(v.notes.has('images/a.png'), false, 'and the note goes once one lands');
});

await ok('with image learning off, or in an incognito chat, nothing is sent', async () => {
  const srv = server();
  const { v, state } = page(srv, { on: false, chat: 'main' });
  await v.press('images/a.png', 'up');
  await v.did('images/a.png', 'download');
  await v.builtOn('images/a.png', 'continue', groups);
  await v.load(groups);
  assert.deepEqual(srv.acts, []);
  state.on = true;
  state.chat = null;
  await v.press('images/a.png', 'up');
  assert.deepEqual(srv.acts, [], 'nor with no chat open');
});

await ok('an answer that lands after the chat was left changes nothing in the next one', async () => {
  const srv = server();
  const { v, state } = page(srv);
  let release;
  srv.holding(new Promise((r) => (release = r)));
  const pending = v.press('images/a.png', 'up');
  state.chat = 'other';
  v.reset();
  release();
  await pending;
  assert.equal(v.taps.size, 0);
  assert.equal(v.notes.size, 0);
});

await ok('a version built on is reported, and picked over the versions shown beside it', async () => {
  const srv = server();
  const { v } = page(srv);
  v.saw(groups, new Map());
  await v.builtOn('images/a3.png', 'continue', groups);
  assert.deepEqual(srv.acts, [['continue', 'images/a3.png', null]], 'nothing else was shown: no pick');
  v.saw(groups, new Map([['images/a.png', 'images/a2.png']]));
  await v.builtOn('images/a2.png', 'edit', groups);
  assert.deepEqual(srv.acts.slice(1), [
    ['edit', 'images/a2.png', null],
    ['pick', 'images/a2.png', ['images/a3.png']],
  ]);
  // The seen versions are the chat's: a chat left starts over.
  v.reset();
  v.saw(groups, new Map());
  srv.acts.length = 0;
  await v.builtOn('images/a3.png', 'continue', groups);
  assert.deepEqual(srv.acts, [['continue', 'images/a3.png', null]]);
  await v.did('images/b.png', 'download');
  await v.did('images/b.png', 'save');
  assert.deepEqual(srv.acts.slice(1).map(([k, p]) => [k, p]), [['download', 'images/b.png'], ['save', 'images/b.png']]);
  assert.equal(v.taps.size, 0, 'none of these is a tap');
});

await ok('a page opened later is told what stands, and a failed ask keeps what it had', async () => {
  const srv = server();
  srv.standing.set('images/b.png', { tap: 'down', reason: 'clothes' });
  const { v } = page(srv);
  await v.load(groups);
  assert.deepEqual(srv.acts, [['taps', ['images/a.png', 'images/a2.png', 'images/a3.png', 'images/b.png']]]);
  assert.deepEqual([...v.taps], [['images/b.png', { tap: 'down', reason: 'clothes' }]]);
  srv.failing([500, 'the verdicts could not be read']);
  await v.load(groups);
  assert.equal(v.taps.size, 1, '"could not ask" is not "no taps"');
  srv.failing(null);
  await v.load(new Map());
  assert.equal(srv.acts.length, 1, 'no pictures, no question');
});

const settled = () => new Promise((r) => setTimeout(r, 0));

await ok('a second press before the first is answered is not a second line', async () => {
  const srv = server();
  const { v } = page(srv);
  const first = v.press('images/a.png', 'up');
  const second = v.press('images/a.png', 'up');
  const other = v.press('images/b.png', 'down');
  assert.equal(await second, null);
  await first;
  await other;
  assert.deepEqual(srv.acts.map(([k, p]) => [k, p]), [['up', 'images/a.png'], ['down', 'images/b.png']]);
  // Answered, the same thumb takes it back as ever.
  await v.press('images/a.png', 'up');
  assert.equal(v.taps.has('images/a.png'), false);
});

await ok('an ask answered across a tap is stale: it is asked again, and the tap stays', async () => {
  const srv = server();
  srv.standing.set('images/b.png', { tap: 'down' });
  const { v } = page(srv);
  // The ask is read before the tap exists and lands after it.
  let release;
  srv.holding(new Promise((r) => (release = r)));
  const asking = v.load(groups);
  srv.holding(null);
  await v.press('images/a.png', 'up');
  release();
  await asking;
  assert.deepEqual(v.taps.get('images/a.png'), { tap: 'up' });
  assert.deepEqual(v.taps.get('images/b.png'), { tap: 'down' }, 'and the page still learned the rest');
  assert.deepEqual(srv.acts.map(([k]) => k), ['taps', 'up', 'taps'], 'asked again after the tap');
  // And of two asks, only the later one is taken.
  srv.holding(new Promise((r) => (release = r)));
  const first = v.load(new Map([['images/b.png', ['images/b.png']]]));
  srv.holding(null);
  await v.load(groups);
  release();
  await first;
  assert.deepEqual(v.taps.get('images/a.png'), { tap: 'up' }, 'the earlier ask did not replace the later');
});

await ok('an ask made while a tap is out waits for it, whichever the server reads first', async () => {
  // The order the first guard missed: the tap is sent, then the ask; the
  // server reads for the ask before the tap's line lands, and answers the
  // ask last. Taken, that answer would un-press the thumb.
  const srv = server();
  srv.standing.set('images/b.png', { tap: 'down' });
  const { v } = page(srv);
  let land;
  srv.stalling(new Promise((r) => (land = r)));
  const pressing = v.press('images/a.png', 'up');
  const asking = v.load(groups);
  await settled();
  assert.deepEqual(srv.acts, [], 'the ask was not sent across the tap');
  srv.stalling(null);
  land();
  await pressing;
  await asking;
  await settled();
  assert.deepEqual(v.taps.get('images/a.png'), { tap: 'up' });
  assert.deepEqual(v.taps.get('images/b.png'), { tap: 'down' });
  assert.deepEqual(srv.acts.map(([k]) => k), ['up', 'taps']);
  // A chat left with an ask still owed does not ask in the next one.
  srv.acts.length = 0;
  srv.stalling(new Promise((r) => (land = r)));
  const again = v.press('images/a.png', 'down');
  v.load(groups);
  v.reset();
  srv.stalling(null);
  land();
  await again;
  await settled();
  assert.deepEqual(srv.acts.map(([k]) => k), ['down'], 'the owed ask went with the chat');
});

await ok('the chat arrived at still learns what stands, when the tap left behind answers late', async () => {
  const srv = server();
  srv.standing.set('images/b.png', { tap: 'up' });
  const { v, state } = page(srv);
  let land;
  srv.stalling(new Promise((r) => (land = r)));
  const pressing = v.press('images/a.png', 'down');
  // The switch, then the new chat's pictures: its ask waits on the tap.
  // (The fake server keeps one set of taps for every chat, so the new
  // chat is asked about its own picture only.)
  state.chat = 'other';
  v.reset();
  v.load(new Map([['images/b.png', ['images/b.png']]]));
  await settled();
  assert.deepEqual(srv.acts, []);
  srv.stalling(null);
  land();
  await pressing;
  await settled();
  assert.deepEqual(srv.acts.map(([k]) => k), ['down', 'taps'], 'asked once the tap was answered');
  assert.deepEqual([...v.taps], [['images/b.png', { tap: 'up' }]], "the new chat's taps, and not the old chat's tap");
  assert.equal(v.notes.size, 0);
});

// --- the chat page's own report sites -------------------------------------

await ok('a save to the library is the verdict of the chat it was asked in', async () => {
  // The answer may land after a switch, and `images/a.png` is a name every
  // chat's workspace has: reported then, it would be a verdict on the next
  // chat's different picture. Driven over the shipped `saveToLibrary`.
  const src = fs.readFileSync(new URL('../src/lib/Chat.svelte', import.meta.url), 'utf8');
  const marker = '  async function saveToLibrary() {';
  const start = src.indexOf(marker);
  assert.ok(start >= 0, marker);
  const fn = src.slice(start, src.indexOf('\n  }\n', start) + 4);
  const rig = () => {
    let release;
    const slow = new Promise((r) => (release = r));
    const did = [];
    const p = new Function(
      'slow', 'did',
      `'use strict';
       let key = 'main';
       let saving = { path: 'images/a.png', name: 'Rook', description: ' a tall rook ', locked: false };
       const tameName = (n) => n.toLowerCase();
       const verdicts = { did: (path, kind) => did.push([key, path, kind]) };
       const fetch = async () => { await slow; return { ok: true }; };
       ${fn}
       return { saveToLibrary, switchTo: (k) => { key = k; }, saving: () => saving };`,
    )(slow, did);
    return { p, did, release };
  };
  const stayed = rig();
  const a = stayed.p.saveToLibrary();
  stayed.release();
  await a;
  assert.deepEqual(stayed.did, [['main', 'images/a.png', 'save']]);
  assert.equal(stayed.p.saving().done, true);

  const left = rig();
  const b = left.p.saveToLibrary();
  left.p.switchTo('other');
  left.release();
  await b;
  assert.deepEqual(left.did, [], 'nothing is reported into the chat arrived at');
});

await ok('a redraw is reported with its reason or with none, and is never a tap', async () => {
  const srv = server();
  const { v } = page(srv);
  await v.press('images/a.png', 'up');
  await v.redrew('images/a.png', 'not_them');
  await v.redrew('images/a.png', 'another');
  await v.redrew('images/a.png');
  assert.deepEqual(srv.acts.slice(1), [
    ['redraw', 'images/a.png', 'not_them'],
    ['redraw', 'images/a.png', 'another'],
    ['redraw', 'images/a.png', null],
  ]);
  assert.deepEqual(v.taps.get('images/a.png'), { tap: 'up' }, 'the thumb that stood still stands');
  assert.equal(v.notes.size, 0);
  // One the server refused is said on the card, as a tap's is.
  srv.failing([500, 'the verdict was not recorded: disk full']);
  await v.redrew('images/a.png', 'look');
  assert.match(v.notes.get('images/a.png'), /^not recorded: /);
});

await ok('a Redraw is reported once the chat took its turn, to the chat it was pressed in; a Regenerate reports nothing', async () => {
  // Driven over the shipped `regenerate` of both pages: the report must
  // follow the send, never lead it (a redraw the server refused is no
  // verdict), and must not land in a chat arrived at meanwhile.
  for (const [file, running] of [['Chat.svelte', 'running'], ['Personas.svelte', 'run.running']]) {
    const src = fs.readFileSync(new URL(`../src/lib/${file}`, import.meta.url), 'utf8');
    const marker = '  async function regenerate(root, picture, redraw = undefined) {';
    const start = src.indexOf(marker);
    assert.ok(start >= 0, `${file}: ${marker}`);
    const fn = src.slice(start, src.indexOf('\n  }\n', start) + 4);
    assert.ok(fn.includes(`${running}) return;`), `${file}: held back while a reply runs`);
    const rig = (taken) => {
      let release;
      const slow = new Promise((r) => (release = r));
      const redrew = [];
      const p = new Function(
        'slow', 'redrew', 'taken',
        `'use strict';
         let key = 'main';
         let running = false;
         const run = { running: false };
         let chosenVersion = new Map([['images/a.png', 'images/a.png']]);
         const composeRegenerateMessage = (p) => 'again: ' + p;
         const verdicts = { redrew: (path, reason) => redrew.push([key, path, reason]) };
         const send = async () => { await slow; return taken; };
         ${fn}
         return { regenerate, switchTo: (k) => { key = k; }, chosen: () => chosenVersion };`,
      )(slow, redrew, taken);
      return { p, redrew, release };
    };
    const go = async (taken, redraw, leave = false) => {
      const r = rig(taken);
      const done = redraw === 'plain' ? r.p.regenerate('images/a.png', 'images/a2.png') : r.p.regenerate('images/a.png', 'images/a2.png', redraw);
      if (leave) r.p.switchTo('other');
      r.release();
      await done;
      return r;
    };
    assert.deepEqual((await go(true, 'body')).redrew, [['main', 'images/a2.png', 'body']], file);
    assert.deepEqual((await go(true, null)).redrew, [['main', 'images/a2.png', null]], `${file}: no reason is still a redraw`);
    assert.deepEqual((await go(true, 'plain')).redrew, [], `${file}: a Regenerate, image learning off, reports nothing`);
    assert.deepEqual((await go(false, 'body')).redrew, [], `${file}: a redraw the server did not take is no verdict`);
    assert.deepEqual((await go(true, 'body', true)).redrew, [], `${file}: nothing is reported into the chat arrived at`);
    assert.equal((await go(true, 'body')).p.chosen().size, 0, `${file}: the card goes back to the newest`);
  }
});

client.flush?.();
console.log(`\npicture-verdict: ${passed} passed`);
