// node test/skills.mjs
import assert from 'node:assert/strict';
import {
  EFFECT_NOTE,
  skillsLine,
  carriedLine,
  needsLines,
  sizeLine,
  fileNote,
  installBlocked,
  dirty,
  nameProblem,
  starterSkill,
} from '../src/lib/skills.js';

let n = 0;
function test(name, fn) {
  fn();
  n += 1;
  console.log(`ok   ${name}`);
}

test('the index line counts skills, failures and drafts', () => {
  assert.deepEqual(skillsLine(null), { text: '—' });
  assert.deepEqual(skillsLine({ skills: [], errors: [], drafts: [] }), { text: 'no skills', bad: false });
  assert.deepEqual(skillsLine({ skills: [{}], errors: [], drafts: [{}, {}] }), {
    text: '1 skill · 2 drafts waiting',
    bad: false,
  });
  assert.deepEqual(skillsLine({ skills: [{}, {}], errors: [{}], drafts: [{}] }), {
    text: '2 skills · 1 did not load · 1 draft waiting',
    bad: true,
  });
});

test('unreadable drafts are said, never counted as none', () => {
  const line = skillsLine({ skills: [{}], errors: [], drafts: [], drafts_error: 'permission denied' });
  assert.equal(line.text, '1 skill · drafts unreadable');
  assert.equal(line.bad, true);
});

test('a cut list of drafts says there are more', () => {
  const drafts = Array.from({ length: 50 }, () => ({}));
  assert.equal(skillsLine({ skills: [], errors: [], drafts, drafts_more: true }).text, 'no skills · 50+ drafts waiting');
});

test('a withheld skill is said to be withheld, and by what', () => {
  assert.equal(carriedLine({ carried: true }), 'runs carry it');
  assert.equal(carriedLine({ carried: false }), 'withheld by [skills] in config.toml');
});

test('needs are requests, one line each', () => {
  assert.deepEqual(needsLines(null), []);
  assert.deepEqual(
    needsLines({
      mode: 'read_only',
      folders: [
        { path: '~/notes', access: 'write' },
        { path: '/srv/papers', access: 'read' },
      ],
    }),
    ['asks for the chat setting "read-only"', 'asks to read and write ~/notes', 'asks to read /srv/papers'],
  );
  assert.deepEqual(needsLines({ mode: null, folders: [] }), []);
});

test('sizes read as sizes, and unknown is a dash', () => {
  assert.equal(sizeLine(1), '1 byte');
  assert.equal(sizeLine(812), '812 bytes');
  assert.equal(sizeLine(32768), '32.0 KB');
  assert.equal(sizeLine(3 * 1024 * 1024), '3.0 MB');
  assert.equal(sizeLine(undefined), '—');
});

test('a file not shown whole says so, with the size that was sent', () => {
  assert.equal(fileNote({ shown: 'text', size: 10, text: 'x' }), null);
  assert.equal(
    fileNote({ shown: 'cut', size: 65536, text: 'x'.repeat(32768) }),
    'Cut: the first 32.0 KB of 64.0 KB is shown. The rest installs unread.',
  );
  // Shorter than the per-file limit when the draft's total ran out, and
  // counted in bytes, not characters.
  assert.equal(
    fileNote({ shown: 'cut', size: 65536, text: 'é'.repeat(600) }),
    'Cut: the first 1.2 KB of 64.0 KB is shown. The rest installs unread.',
  );
  assert.match(fileNote({ shown: 'binary', size: 3 }), /Not text/);
  assert.match(fileNote({ shown: 'not_shown', size: 3 }), /Not shown/);
});

test('a store that could not be read is not "no skills", and drafts are still counted', () => {
  const line = skillsLine({ skills: [], errors: [], drafts: [], dir_error: '/x is not a directory' });
  assert.deepEqual(line, { text: 'the skill store could not be read', bad: true });
  assert.equal(
    skillsLine({ skills: [], errors: [], drafts: [{}, {}], dir_error: 'x' }).text,
    'the skill store could not be read · 2 drafts waiting',
  );
  assert.equal(
    skillsLine({ skills: [], errors: [], drafts: [], dir_error: 'x', drafts_error: 'y' }).text,
    'the skill store could not be read · drafts unreadable',
  );
});

test('a new skill\'s name is checked before the tap', () => {
  const state = { skills: [{ name: 'weekly-notes' }], errors: [{ name: 'broken-notes' }] };
  assert.equal(nameProblem('daily-notes', state), null);
  assert.equal(nameProblem('  daily-notes ', state), null);
  assert.equal(nameProblem('', state), 'a skill needs a name');
  assert.match(nameProblem('Daily Notes', state), /lowercase/);
  assert.match(nameProblem('../x', state), /lowercase/);
  assert.match(nameProblem('a'.repeat(65), state), /64/);
  assert.match(nameProblem('claude-notes', state), /vendor/);
  assert.match(nameProblem('weekly-notes', state), /already installed/);
  assert.match(nameProblem('broken-notes', state), /already installed/);
  assert.equal(nameProblem('daily-notes', null), null);
});

test('the starter carries the name and the placeholder a create refuses', () => {
  const text = starterSkill('daily-notes', 'Replace this line.');
  assert.ok(text.startsWith('---\nname: daily-notes\ndescription: Replace this line.\n---\n'));
  assert.match(text, /# Steps/);
});

test('install is blocked by a problem or a draft not read whole', () => {
  assert.equal(installBlocked(null), 'the draft has not been read');
  assert.equal(installBlocked({ problem: '`x` is a symlink', digest: null }), '`x` is a symlink');
  assert.equal(installBlocked({ problem: null, digest: null }), 'the draft could not be read whole');
  assert.equal(installBlocked({ problem: null, digest: 'abc' }), null);
});

test('the editor is dirty only when its text differs from what was read', () => {
  assert.equal(dirty(null), false);
  assert.equal(dirty({ raw: 'a', draft: 'a' }), false);
  assert.equal(dirty({ raw: 'a', draft: 'b' }), true);
});

test('the effect note names both kinds of run', () => {
  assert.match(EFFECT_NOTE, /Terminal runs/);
  assert.match(EFFECT_NOTE, /mecha serve/);
});

console.log(`${n} passed`);
