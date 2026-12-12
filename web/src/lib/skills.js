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
  const parts = [n ? `${n} skill${n === 1 ? '' : 's'}` : 'no skills'];
  if (broken) parts.push(`${broken} did not load`);
  if (state.drafts_error) parts.push('drafts unreadable');
  else if (drafts) parts.push(`${drafts}${state.drafts_more ? '+' : ''} draft${drafts === 1 ? '' : 's'} waiting`);
  return { text: parts.join(' · '), bad: broken > 0 || !!state.drafts_error };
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

// What the page says under a draft's bundled file when it is not shown
// whole. `null` when the whole text is there.
export function fileNote(file, limits) {
  if (file.shown === 'cut') {
    return `Cut: the first ${sizeLine(limits?.shown_bytes)} of ${sizeLine(file.size)} is shown. The rest installs unread.`;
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
