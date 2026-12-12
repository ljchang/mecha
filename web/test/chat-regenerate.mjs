// Regenerate in the assistant's chat (IMAGE-DESIGN.md §5.4; owner,
// 2026-10-10): the picture showing goes out as `regenerate` beside the line
// the owner sees, and the harness draws it before the model replies. And
// Continue (owner, 2026-12-08): the typed words go out as `continue`, the
// change to the picture pressed on.
//
// `npm test` in web/. Same rig as `edit-send.mjs`: `send` and `regenerate`
// are read OUT of Chat.svelte, so this exercises the text that ships.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseGrantCommand } from '../src/lib/grants.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const src = fs.readFileSync(path.join(here, '..', 'src', 'lib', 'Chat.svelte'), 'utf8');
const readOut = (marker) => {
  const start = src.indexOf(marker);
  if (start < 0) throw new Error(`Chat.svelte no longer defines ${marker.trim()}`);
  return src.slice(start, src.indexOf('\n  }\n', start) + 4);
};
const fns = [
  '  async function send({ text: fixed = null, regenerate = null, regions = null, onFail = null } = {}) {',
  '  async function regenerate(root, picture, redraw = undefined) {',
  '  async function grantCommand(command) {',
].map(readOut).join('\n');

let passed = 0;
let failed = 0;
function is(actual, expected, what) {
  const a = JSON.stringify(actual);
  const b = JSON.stringify(expected);
  if (a === b) {
    passed++;
    console.log(`  ok    ${what}`);
  } else {
    failed++;
    console.log(`  FAIL  ${what}\n        expected ${b}\n        got      ${a}`);
  }
}

// A page with a half-typed draft and a file in the composer.
function page({ running = false, status = 200, continuingHere = null } = {}) {
  return new Function(
    'running',
    'status',
    'continuingHere',
    'parseGrantCommand',
    `'use strict';
     const bodies = [], notes = [], urls = [];
     let grants = [], grantsOpen = false;
     const memoryIntent = false;
     let key = 'chat-ab', draft = 'half a thought', attachments = ['inbox/notes.pdf'];
     let chosenVersion = new Map([['images/a.png', 'images/a.png']]);
     const withAttachments = (typed, files) => [typed, ...files].join(' ');
     const composeRegenerateMessage = (p) => 'Regenerate ' + p;
     const composeContinueMessage = (p, w) => 'Continue ' + p + ': ' + w;
     let continuing = continuingHere ? { key, path: continuingHere } : null;
     const closeIncognito = () => {};
     const receiveInput = () => {};
     const pushEntry = (e) => notes.push(e.text);
     // What the card tells the server the owner did with a picture
     // (IMAGE-LEARNING-DESIGN.md §4.2): a Continue is the version built on.
     const built = [];
     const versions = { groups: new Map() };
     const verdicts = { builtOn: (path, kind) => built.push([path, kind]) };
     const fetch = async (url, opts) => {
       urls.push(url);
       bodies.push(JSON.parse(opts.body));
       return {
         status,
         ok: status === 200,
         json: async () => ({ started: true }),
         text: async () => 'a reply is running; Regenerate waits for it to finish',
       };
     };
     ${fns}
     return {
       regen: () => regenerate('images/a.png', 'images/b.png'),
       typed: (t) => { draft = t; return send(); },
       state: () => ({ bodies, notes, urls, draft, attachments, grantsOpen, continuing, built, chosen: [...chosenVersion.keys()] }),
     };`,
  )(running, status, continuingHere, parseGrantCommand);
}

{
  const p = page();
  await p.regen();
  const s = p.state();
  is(s.bodies.length, 1, 'Regenerate sends one turn');
  const { request_id, ...body } = s.bodies[0];
  is(body, { text: 'Regenerate images/b.png', attachments: [], regenerate: 'images/b.png' }, 'of the version showing, as `regenerate`, with no files');
  is([s.draft, s.attachments], ['half a thought', ['inbox/notes.pdf']], "the owner's draft and files stay in the composer");
  is(s.chosen, [], 'the card goes back to the newest, so the new version is what lands');
  // Step 2's Redraw records a redraw with its reason; until then a
  // Regenerate cannot be told from "show me another", so it says nothing.
  is(s.built, [], 'and a Regenerate reports no verdict on the picture');
}

{
  const p = page({ running: true });
  await p.regen();
  is(p.state().bodies.length, 0, 'nothing is sent while a reply runs');
}

{
  // The server refuses a Regenerate into a running turn (a steer is text only).
  const p = page({ status: 409 });
  await p.regen();
  const s = p.state();
  is(s.notes.length, 1, 'a refusal is said');
  is(s.chosen, ['images/a.png'], 'and the card stays where it was');
}

{
  const p = page();
  await p.typed('hello');
  const body = p.state().bodies[0];
  is('regenerate' in body, false, 'a typed turn sends no regenerate field');
  is('regions' in body, false, 'nor any regions');
  is('continue' in body, false, 'nor a continue');
}

{
  // Typed under a Continue: the words are the change to that picture.
  const p = page({ continuingHere: 'images/a.png' });
  await p.typed('make it golden hour');
  const s = p.state();
  is(s.bodies.length, 1, 'a Continue sends one turn');
  const { request_id, ...body } = s.bodies[0];
  is(
    body,
    {
      text: 'Continue images/a.png: make it golden hour inbox/notes.pdf',
      attachments: ['inbox/notes.pdf'],
      continue: { picture: 'images/a.png', words: 'make it golden hour' },
    },
    'as `continue`, with the words alone and the line the owner sees',
  );
  is(s.continuing, null, 'and the Continue is spent');
  is(s.built, [['images/a.png', 'continue']], 'and the picture is reported as built on, once the turn started');
  is(s.notes, [], 'with nothing said about it in the chat');
}

{
  const p = page({ continuingHere: 'images/a.png' });
  await p.typed('   ');
  is(p.state().bodies.length, 0, 'a Continue with nothing said sends nothing');
  is(p.state().notes.length, 1, 'and says why, since files were waiting');
}

{
  // A reply started between the press and the send: the server refuses the
  // Continue (409) rather than steering, and the words come back.
  const p = page({ continuingHere: 'images/a.png', status: 409 });
  await p.typed('make it night');
  const s = p.state();
  is(s.bodies.length, 1, 'the refused Continue was sent once');
  is(
    [s.draft, s.attachments, s.continuing?.path],
    ['make it night', ['inbox/notes.pdf'], 'images/a.png'],
    'its words, its files and the Continue are given back',
  );
  is(s.built, [], 'and nothing is reported: the picture was not built on');
}

{
  const p = page({ continuingHere: 'images/a.png', running: true });
  await p.typed('make it night');
  const s = p.state();
  is(s.bodies.length, 0, 'a Continue never steers a running reply');
  is([s.draft, s.continuing?.path], ['make it night', 'images/a.png'], 'the words and the Continue wait');
}

{
  // The owner's `/grant` is a command, not a turn: it goes to the grants
  // endpoint, never to `/send` and so never to the model, and the files in
  // the composer wait for the next message.
  const p = page();
  await p.typed('/grant /srv/papers write');
  const s = p.state();
  is(s.urls, ['/api/chat/chat-ab/grants'], 'a typed /grant reaches the grants endpoint only');
  is(s.bodies[0], { action: 'grant', path: '/srv/papers', access: 'write' }, 'as the parsed request');
  is([s.draft, s.attachments], ['', ['inbox/notes.pdf']], 'the line is taken, the files stay');
  const list = page();
  await list.typed('/grants');
  is([list.state().urls, list.state().grantsOpen], [[], true], 'a bare /grants opens the list and sends nothing');
}

console.log(`\n${passed} passed, ${failed} failed`);
if (failed) process.exit(1);
