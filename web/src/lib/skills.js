// Settings → Skills, the words. The server holds the store and the drafts
// (`serve/skills.rs`); this is how the page says what it read.

// When an install or a saved edit takes effect. Nothing reloads a running
// agent, so the page says this after each one.
export const EFFECT_NOTE =
  'Terminal runs carry it from their next start. Web chats carry it after `mecha serve` next restarts.';

// The one line the Settings index shows. Unknown is a dash, never a zero.
export function skillsLine(state) {
  if (!state) return { text: '—' };
  const n = state.skills?.length ?? 0;
  const broken = state.errors?.length ?? 0;
  const drafts = state.drafts?.length ?? 0;
  // A store that could not be read is unknown, never "no skills". Drafts
  // are in another folder, so they are still counted beside it.
  const parts = state.dir_error
    ? ['the skill store could not be read']
    : [n ? `${n} skill${n === 1 ? '' : 's'}` : 'no skills'];
  if (broken && !state.dir_error) parts.push(`${broken} did not load`);
  if (state.drafts_error) parts.push('drafts unreadable');
  else if (drafts) parts.push(`${drafts}${state.drafts_more ? '+' : ''} draft${drafts === 1 ? '' : 's'} waiting`);
  return { text: parts.join(' · '), bad: broken > 0 || !!state.drafts_error || !!state.dir_error };
}

// Whether a run carries an installed skill, in words.
export function carriedLine(skill) {
  return skill.carried ? 'runs carry it' : 'withheld by [skills] in config.toml';
}

const MODE = { read_only: 'read-only', ask: 'ask', allow: 'allow' };

// What a skill's `needs:` asks for, one line each. A request the owner is
// shown, never a permission: loading the skill grants none of it.
export function needsLines(needs) {
  if (!needs) return [];
  const out = [];
  if (needs.mode) out.push(`asks for the chat setting "${MODE[needs.mode] ?? needs.mode}"`);
  for (const f of needs.folders ?? []) {
    out.push(`asks to ${f.access === 'write' ? 'read and write' : 'read'} ${f.path}`);
  }
  return out;
}

export function sizeLine(bytes) {
  if (typeof bytes !== 'number' || !Number.isFinite(bytes)) return '—';
  if (bytes < 1024) return `${bytes} byte${bytes === 1 ? '' : 's'}`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

const utf8 = new TextEncoder();

// What the page says under a draft's bundled file when it is not shown
// whole. `null` when the whole text is there. The size said to be shown is
// the size of the text that was sent, which can be less than the per-file
// limit when the draft's total is nearly spent.
export function fileNote(file) {
  if (file.shown === 'cut') {
    const sent = utf8.encode(file.text ?? '').length;
    return `Cut: the first ${sizeLine(sent)} of ${sizeLine(file.size)} is shown. The rest installs unread.`;
  }
  if (file.shown === 'binary') return 'Not text, so it is not shown. It installs unread.';
  if (file.shown === 'not_shown') return 'Not shown: this draft holds more text than the page shows. It installs unread.';
  return null;
}

// Why a draft cannot be installed as it stands, or null when it can.
export function installBlocked(view) {
  if (!view) return 'the draft has not been read';
  if (view.problem) return view.problem;
  if (!view.digest) return 'the draft could not be read whole';
  return null;
}

// Whether the editor holds something a save would change.
export function dirty(editor) {
  return !!editor && editor.draft !== editor.raw;
}

// Why a name typed for a new skill will not do, or null when it will. The
// server decides (`skill::validate_name`); this says it before the tap.
export function nameProblem(typed, state) {
  const name = (typed ?? '').trim();
  if (!name) return 'a skill needs a name';
  if (name.length > 64) return 'a name is at most 64 characters';
  if (!/^[a-z0-9-]+$/.test(name)) return 'lowercase letters, digits and hyphens only';
  if (/anthropic|claude/.test(name)) return 'a name may not contain a vendor name';
  const taken = (list) => (list ?? []).some((s) => s.name === name);
  if (taken(state?.skills) || taken(state?.errors)) return `a skill named ${name} is already installed`;
  return null;
}

// The SKILL.md a new skill's editor opens on. The description is the
// server's placeholder, which a create refuses until it is replaced.
export function starterSkill(name, placeholder) {
  return `---\nname: ${name}\ndescription: ${placeholder}\n---\n# Steps\n\n1. Write the first step here.\n`;
}
