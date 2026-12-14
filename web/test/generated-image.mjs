// Behaviour checks for the chat's inline picture under an `image_generate` or
// `image_view` row.
//
// `npm test` in web/. Plain node, same rig as `tool-digest.mjs`. The matcher
// lives in `picture.js`, which both chats import, so this exercises the text
// that ships in each.
//
// **Why it needs a test.** The page turns text into a URL it fetches. The
// text is the tool's own first line, but a preview is whatever came back, so
// the match has to be strict: only `image_generate` (`images/<plain name>.png`)
// or `image_view` (a workspace-relative path of plain segments, none starting
// with a dot, with an image extension), only a finished call — never a `..`,
// a leading `/`, or anything a different tool happened to print.
import { pictureOf as generatedImage, repeatedPictures, picturesSince } from '../src/lib/picture.js';

let passed = 0;
let failed = 0;

function is(actual, expected, what) {
  if (actual === expected) {
    passed++;
    console.log(`  ok    ${what}`);
  } else {
    failed++;
    console.log(`  FAIL  ${what}\n        expected ${JSON.stringify(expected)}`);
    console.log(`        got      ${JSON.stringify(actual)}`);
  }
}

const done = (preview, extra = {}) => ({
  kind: 'tool',
  name: 'image_generate',
  pending: false,
  is_error: false,
  preview,
  ...extra,
});
const ok = 'image: images/20260925-153000-7.png\nGenerated a 1024×1024 image in 43 s';

is(generatedImage(done(ok)), 'images/20260925-153000-7.png', 'a finished call shows its file');
is(generatedImage(done(ok, { pending: true })), null, 'a running call shows nothing yet');
is(generatedImage(done(ok, { is_error: true })), null, 'a failed call has no picture');
is(generatedImage(done(ok, { blocked: true })), null, 'nor does a refused one');
is(generatedImage(done(ok, { name: 'shell' })), null, 'another tool printing the same line is ignored');
is(generatedImage(done(undefined)), null, 'a result with no preview has no picture');
is(
  generatedImage(done('Generated…\nimage: images/a.png')),
  null,
  'only the first line counts'
);
for (const bad of [
  'image: images/../secrets.png',
  'image: images/sub/x.png',
  'image: /etc/passwd.png',
  'image: images/x.png.html',
  'image: images/x.png extra',
]) {
  is(generatedImage(done(bad)), null, `refuses ${bad}`);
}

// `image_view`: what the model looked at, wherever in the workspace it is.
const viewed = (preview, extra = {}) => done(preview, { name: 'image_view', ...extra });
for (const [line, path] of [
  ['image: images/20260925-153000-7.png', 'images/20260925-153000-7.png'],
  ['image: inbox/Screenshot 2026-09-27 at 10.02.jpg', 'inbox/Screenshot 2026-09-27 at 10.02.jpg'],
  ['image: uploads/a.WEBP', 'uploads/a.WEBP'],
]) {
  is(generatedImage(viewed(line)), path, `a look shows ${path}`);
}
is(generatedImage(viewed('image: images/a.png', { is_error: true })), null, 'a failed look has none');
for (const bad of [
  'image: ../secrets.png',
  'image: images/../../x.png',
  'image: .hidden/x.png',
  'image: /etc/passwd.png',
  'image: notes.txt',
  'image: images/x.png.html',
]) {
  is(generatedImage(viewed(bad)), null, `a look refuses ${bad}`);
}
is(generatedImage(done('x', { name: 'constructor' })), null, 'a prototype key is no tool');

// A tool that defers (an MCP server's picture tool) shows its picture as a
// clip plays: only on a row the server marked, held to `image_generate`'s path.
const mcp = (preview, extra = {}) => done(preview, { name: 'moss_draw', deferred: true, ...extra });
const mossLine = 'image: images/moss-20261018-183730-5.png\nA new picture';
is(generatedImage(mcp(mossLine)), 'images/moss-20261018-183730-5.png', 'a deferred tool shows its picture');
is(generatedImage(mcp(mossLine, { deferred: undefined })), null, 'not on a row the server did not mark');
is(generatedImage(mcp(mossLine, { kind: 'assistant' })), null, 'only on a tool row');
is(generatedImage(mcp(mossLine, { pending: true })), null, 'not while it is being made');
is(generatedImage(mcp(mossLine, { is_error: true })), null, 'not on a failed call');
for (const bad of [
  'image: inbox/x.png',
  'image: images/../x.png',
  'image: images/sub/x.png',
  'image: /etc/passwd.png',
  'image: images/x.jpg',
]) {
  is(generatedImage(mcp(bad)), null, `a deferred tool refuses ${bad}`);
}
{
  // The settled result in the transcript is wrapped in the loop's envelope
  // (`jobs::settle`), so a reload reads the line inside it, as `clipOf` does.
  const { readFileSync } = await import('node:fs');
  const cases = JSON.parse(readFileSync(new URL('./deferred-clip-cases.json', import.meta.url), 'utf8'));
  const wrapped = cases.wrapped.replace(cases.result, mossLine);
  is(wrapped !== cases.wrapped, true, 'the envelope case holds the result verbatim');
  is(generatedImage(mcp(wrapped)), 'images/moss-20261018-183730-5.png', 'the settled, wrapped result shows as the live one did');
  is(generatedImage(done(wrapped)), null, "image_generate's own result is never unwrapped");
  is(generatedImage(mcp(wrapped, { name: 'shell', deferred: undefined })), null, 'the unwrap is reached only through the deferred mark');
}
is(generatedImage(mcp(mossLine, { blocked: true })), null, 'nor on a refused deferred call');

// Regenerate draws again through `image_generate`, so it is offered only on
// the chat's own image tools' pictures, never on a deferring tool's (review of
// #715): the redraw would come from a different model.
{
  const { redrawable, redrawablePictures } = await import('../src/lib/picture.js');
  is(redrawable(done(ok)), true, "image_generate's picture can be drawn again");
  is(redrawable(viewed('image: images/a.png')), true, 'as can a look, as before');
  is(redrawable(mcp(mossLine)), false, "a deferring tool's picture cannot");
  is(redrawable({ kind: 'assistant', name: 'image_generate' }), false, 'only a tool row');
  is(
    JSON.stringify([...redrawablePictures([done(ok), mcp(mossLine)])]),
    '["images/20260925-153000-7.png"]',
    'the call screen is offered only the redrawable ones'
  );
  const { readFileSync } = await import('node:fs');
  const src = (f) => readFileSync(new URL(`../src/lib/${f}`, import.meta.url), 'utf8');
  for (const f of ['Chat.svelte', 'Personas.svelte']) {
    const s = src(f);
    // Redraw (image learning on) and Regenerate (off) are the one button in
    // two forms, each behind the same gate.
    is(/\{:else if redrawable\(entry\)\}<button class="genedit"[^\n]*>Regenerate<\/button>\{\/if\}/.test(s), true, `${f}: the card's Regenerate is gated`);
    is((s.match(/>Regenerate<\/button>/g) ?? []).length, 1, `${f}: no other Regenerate button on a card`);
    is(/\{#if redrawable\(entry\) && learning\}<PictureRedraw /.test(s), true, `${f}: the card's Redraw is gated the same way`);
    is((s.match(/<PictureRedraw /g) ?? []).length, 1, `${f}: no other Redraw on a card`);
    // The wiring nothing else drives: the reason reaches `regenerate`, on
    // the version showing, and the row is bound to that version.
    is(/<PictureRedraw of=\{shown\} [^\n]*onredraw=\{\(reason\) => regenerate\(picture, shown, reason\)\} \/>/.test(s), true, `${f}: a Redraw's reason goes out with the version showing`);
  }
  is(/\{#if onregenerate && \(!redrawable \|\| redrawable\.has\(viewing\)\)\}/.test(src('PersonaCall.svelte')), true, "the call screen's Regenerate is gated");
  is(/redrawable=\{callRedrawable\}/.test(src('Personas.svelte')), true, 'and the persona chat hands it the set');
  is(/redrawWord=\{learning \? 'Redraw' : 'Regenerate'\}/.test(src('Personas.svelte')), true, "the call's button is named as the card's is");
  is(/onclick=\{regenerate\} disabled=\{!linked\}>\{redrawWord\}<\/button>/.test(src('PersonaCall.svelte')), true, 'and says the word it was handed');
  // The Redraw row (PictureRedraw.svelte): each chip draws with its own
  // reason, "no reason" with none and never as `another`, the ✕ draws
  // nothing, and the row is open only on the version it was opened on.
  const row = src('PictureRedraw.svelte');
  is(/\{#each REDRAW_REASONS as \[id, label\] \(id\)\}\s*<button class="reason" onclick=\{\(\) => draw\(id\)\}>\{label\}<\/button>/.test(row), true, 'a chip draws with its reason');
  is(/onclick=\{\(\) => draw\(null\)\}>no reason<\/button>/.test(row), true, '"no reason" draws with none');
  is(/aria-label="Do not redraw"[^\n]*onclick=\{\(\) => \(askedOf = null\)\}/.test(row), true, 'the ✕ closes the row and draws nothing');
  is((row.match(/\bdraw\(/g) ?? []).length, 3, 'nothing else draws: the function, the chips, and "no reason"');
  is(/const asking = \$derived\(askedOf !== null && askedOf === of && !disabled\);/.test(row), true, 'the row is open only on the version it was opened on, and never under a running reply');
  is(/\$effect\(\(\) => \{\s*if \(disabled \|\| \(askedOf !== null && askedOf !== of\)\) askedOf = null;\s*\}\);/.test(row), true, 'and a row left that way is closed, so it does not come back by itself');
}

// A picture drawn once is not drawn inline again: the `image_view` of the file
// `image_generate` just saved keeps its row, with the picture behind the tap.
const indices = (entries) => JSON.stringify([...repeatedPictures(entries)]);
is(indices([done(ok), viewed(ok)]), '[1]', 'a look at the picture just made is a repeat');
is(indices([viewed(ok), viewed(ok), done(ok)]), '[1,2]', 'the first to show it keeps it inline');
is(
  indices([done(ok), viewed('image: images/other.png')]),
  '[]',
  'a look at a different picture is not'
);
is(
  indices([done(ok, { is_error: true }), viewed(ok)]),
  '[]',
  'a failed call drew nothing, so the look after it is the first'
);
is(
  indices([{ kind: 'user', text: ok }, { kind: 'assistant', text: ok }, viewed(ok)]),
  '[]',
  'only tool rows draw pictures'
);

// A call shows the pictures made since it was placed (the call screen covers
// the chat, so a picture drawn only in the chat is out of sight until the
// owner hangs up). Keyed on the picture, so a transcript reloaded mid-call —
// every entry rebuilt, every index moved — shows the same ones.
const a = 'image: images/a.png';
const b = 'image: images/b.png';
const c = 'image: images/c.png';
const since = (entries, before) => JSON.stringify(picturesSince(entries, new Set(before)));
is(since([done(a), done(b), done(c)], ['images/a.png']), '["images/b.png","images/c.png"]', 'the pictures since the call began, oldest first');
is(since([done(a)], ['images/a.png']), '[]', 'none yet');
is(
  since([{ kind: 'notice', text: 'x' }, done(a), done(b)], ['images/a.png']),
  since([done(a), done(b)], ['images/a.png']),
  'a reload that moves every index shows the same pictures'
);
is(since([done(b), viewed(b)], []), '["images/b.png"]', 'a look at the picture just made is one picture');
is(since([done(b, { is_error: true }), done(b, { pending: true })], []), '[]', 'a failed or running call shows nothing');

// The call screen never opens a picture in a new tab or window: on a phone
// that sends the call page to the background, its microphone stream dies and
// the call drops (three of seven drops on 2026-10-04). It opens in place,
// with the chat's Download and Edit.
{
  const fs = await import('node:fs');
  const call = fs.readFileSync(new URL('../src/lib/PersonaCall.svelte', import.meta.url), 'utf8');
  const markup = call.slice(call.indexOf('</script>'));
  // Any link, not only a new tab: a same-tab link navigates the call page away
  // and drops the call just as dead (review of #552).
  is(/target=["']_blank|window\.open\(|href=/.test(markup), false, 'the call screen opens nothing outside its page');
  is(/onclick=\{download\}/.test(markup) && /onclick=\{edit\}/.test(markup), true, 'the in-call viewer offers Download and Edit');
  // The hang-up stays reachable while a picture is open, and a dropped line
  // closes the picture so the redial shows (review of #552).
  const bar = markup.slice(markup.indexOf('class="viewbar"'));
  is(/onclick=\{end\}/.test(bar.slice(0, bar.indexOf('</div>'))), true, 'the viewer has the hang-up');
  const onLink = call.slice(call.indexOf('onLink: (live) => {'), call.indexOf('onBotTurnEnd'));
  is(/viewing = null/.test(onLink), true, 'a dropped line closes the picture');
  is(/onclick=\{edit\} disabled=\{!linked\}/.test(markup), true, 'Edit waits for a live line, as the typing box does');
  // Modal for focus too: the typing box behind it is inert while it is open,
  // so Tab cannot pause the mic under a hint the viewer hides (review of #552).
  is(/class="viewer"[^>]*aria-modal="true"/.test(markup), true, 'the viewer is modal');
  is(/<form class="typerow" inert=\{!!viewing\}/.test(markup), true, "the call's typing box is inert behind the viewer");
}

console.log(`\n${passed} passed, ${failed} failed`);
if (failed) process.exit(1);
