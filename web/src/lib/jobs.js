// Autopilot → Schedules: the scheduled jobs (ASSISTANT-FOLLOW-THROUGH-DESIGN.md
// §Jobs from the web, step 2). Pure helpers for Jobs.svelte and
// JobForm.svelte, tested in test/jobs.mjs.
//
// A job is a trigger: a prompt on a five-field cron schedule
// (`minute hour day-of-month month day-of-week`) read in an IANA zone. The
// form offers the four shapes people mean and keeps the cron line for
// everything else, so no schedule a file can hold is ever unrepresentable.

// Unchanged projects stay on disk even when the graph cannot be read.
export function jobRequest(job, fields) {
  const request = { ...fields, create: !job, version: job?.version };
  if (fields.project === (job?.project_id ?? '')) delete request.project;
  return request;
}

/** Day-of-week numbers as cron reads them, Sunday first. */
export const DAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];

/** The schedule shapes the form offers, as [kind, label]. */
export const KINDS = [
  ['daily', 'Every day'],
  ['weekdays', 'Weekdays'],
  ['weekly', 'Once a week'],
  ['hourly', 'Every hour'],
  ['custom', 'Custom (cron)'],
];

const NUM = /^\d{1,2}$/;
const pad = (n) => String(n).padStart(2, '0');

/** A cron line as a form shape: `{kind, time, day, minute, cron}`. Anything
 *  the four shapes do not say exactly is `custom`, holding the line as is. */
export function presetOf(cron) {
  const text = (cron ?? '').trim();
  const base = { kind: 'custom', time: '07:00', day: 1, minute: 0, cron: text };
  const f = text.split(/\s+/);
  if (f.length !== 5 || f[2] !== '*' || f[3] !== '*' || !NUM.test(f[0])) return base;
  const m = Number(f[0]);
  if (m > 59) return base;
  if (f[1] === '*' && f[4] === '*') return { ...base, kind: 'hourly', minute: m };
  if (!NUM.test(f[1]) || Number(f[1]) > 23) return base;
  const time = `${pad(Number(f[1]))}:${pad(m)}`;
  if (f[4] === '*') return { ...base, kind: 'daily', time };
  if (f[4] === '1-5') return { ...base, kind: 'weekdays', time };
  if (/^[0-6]$/.test(f[4])) return { ...base, kind: 'weekly', time, day: Number(f[4]) };
  return base;
}

/** The cron line for a form shape, or null while it is incomplete. */
export function cronOf(p) {
  if (!p) return null;
  if (p.kind === 'custom') return (p.cron ?? '').trim() || null;
  if (p.kind === 'hourly') {
    // A cleared number box binds null, and Number(null) is 0: empty is
    // incomplete, never ":00".
    const m = p.minute === '' || p.minute == null ? NaN : Number(p.minute);
    return Number.isInteger(m) && m >= 0 && m <= 59 ? `${m} * * * *` : null;
  }
  const hm = /^(\d{1,2}):(\d{2})$/.exec(p.time ?? '');
  if (!hm || Number(hm[1]) > 23 || Number(hm[2]) > 59) return null;
  const head = `${Number(hm[2])} ${Number(hm[1])} * *`;
  if (p.kind === 'daily') return `${head} *`;
  if (p.kind === 'weekdays') return `${head} 1-5`;
  if (p.kind === 'weekly') {
    const d = Number(p.day);
    return Number.isInteger(d) && d >= 0 && d <= 6 ? `${head} ${d}` : null;
  }
  return null;
}

/** A schedule in words, for the list. A line the shapes do not cover is
 *  shown as written: a paraphrase of cron that is wrong is worse than cron. */
export function scheduleWords(cron) {
  const p = presetOf(cron);
  switch (p.kind) {
    case 'daily': return `every day at ${p.time}`;
    case 'weekdays': return `weekdays at ${p.time}`;
    case 'weekly': return `${DAYS[p.day]}s at ${p.time}`;
    case 'hourly': return `every hour at :${pad(p.minute)}`;
    default: return everyWords(p.cron) ?? `cron ${p.cron}`;
  }
}

// `*/N` restarts at the top of the hour or the day, so it is "every N" only
// where N divides it: `*/7` leaves a four-minute gap and is shown as written.
function everyWords(cron) {
  const [minute, hour, ...rest] = (cron ?? '').trim().split(/\s+/);
  if (rest.join(' ') !== '* * *') return null;
  const step = (field, whole) => {
    const n = Number(/^\*\/(\d{1,2})$/.exec(field)?.[1]);
    return n > 1 && n < whole && whole % n === 0 ? n : null;
  };
  if (hour === '*') {
    if (minute === '*' || minute === '*/1') return 'every minute';
    const n = step(minute, 60);
    return n && `every ${n} minutes`;
  }
  const n = /^\d{1,2}$/.test(minute) && Number(minute) < 60 ? step(hour, 24) : null;
  return n && `every ${n} hours at :${pad(minute)}`;
}

/** A job name from a description's first few words: the file's stem, so
 *  lowercase letters, digits, `-` and `_`, at most 64. Short, because it is
 *  what the list leads with and what `mecha trigger run` takes. */
export function slugFrom(text, words = 4) {
  return (text ?? '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, ' ')
    .trim()
    .split(' ')
    .filter(Boolean)
    .slice(0, words)
    .join('-')
    .slice(0, 64)
    .replace(/-+$/, '');
}

/** Is this a name the server will accept (`Trigger::valid_name`)? */
export function validName(name) {
  return /^[a-z0-9_-]{1,64}$/.test(name ?? '');
}

/** A time in the job's own zone, e.g. "Fri 4 Dec 07:00". */
export function atIn(iso, timeZone) {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  try {
    return new Intl.DateTimeFormat('en-GB', {
      timeZone, weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit', hourCycle: 'h23',
    }).format(d).replace(',', '');
  } catch {
    return d.toISOString().slice(0, 16).replace('T', ' ') + ' UTC';
  }
}

/** When a job runs next, in words. */
export function nextWords(job, paused = job?.paused) {
  if (paused) return 'paused';
  if (!job?.enabled) return 'paused — runs only when you start it';
  if (!job.next) return 'this schedule never runs';
  return `next ${atIn(job.next, job.timezone)}`;
}

/**
 * Where a job a conversation proposed came from, for the row's chip: who
 * accepted it, as the server's `proposed` says (`owner`, `auto`, `unknown`).
 * Null for a job the owner wrote, which has no chip.
 */
export function proposedWords(by, outside = false) {
  if (!by) return null;
  const tail = outside ? ` ${OUTSIDE_WORDS}` : '';
  if (by === 'auto') return `Proposed by a conversation, and accepted automatically by its chat's auto setting. Its prompt began as that conversation's words.${tail}`;
  if (by === 'owner') return `Proposed by a conversation, and accepted by you. Its prompt began as that conversation's words.${tail}`;
  return `Proposed by a conversation; who accepted it is not recorded. Its prompt began as that conversation's words.${tail}`;
}

/**
 * What a job pays for a prompt nobody read (the server's `outside`): the
 * conversation that proposed it had read outside content, so every run
 * starts as one that has.
 */
export const OUTSIDE_WORDS = 'The conversation that proposed it had read outside content and nobody read the prompt first, so every run counts as having read outside content: it cannot send to an address a model chooses once your private data is in the run, and what it drafts waits for you.';

/** The proposed chip's label: who accepted, and the outside-content mark. */
export function proposedChip(by, outside = false) {
  if (!by) return null;
  return `${by === 'auto' ? 'proposed · auto' : 'proposed'}${outside ? ' · read outside content' : ''}`;
}

/** The permission a job's file grants, in words. */
export function permissionWords(p) {
  if (p === 'read_only') return 'reads and drafts — anything it would send waits in Drafts';
  if (p === 'allow') return 'may write files and run commands unattended (set in its file)';
  if (p === 'ask') return 'asks before writing — unattended, that means writes are refused';
  return `permission ${p ?? 'unknown'}`;
}

/** Starter jobs, so New job never opens on a blank page. Made up, and
 *  ordinary: what a person might schedule in their first week. */
export const STARTERS = [
  {
    label: 'Draft replies overnight',
    description: 'draft replies to mail that needs me',
    name: 'draft-replies',
    preset: { kind: 'weekdays', time: '06:30', day: 1, minute: 0, cron: '' },
    prompt:
      'Look at the mail that arrived since yesterday morning. For each message that needs a reply from me, ' +
      'draft one in my voice — short, and only what I would actually say. Skip newsletters, notifications and ' +
      'anything automated. Leave the replies in Drafts. List what you drafted and why, one line each.',
  },
  {
    label: 'Friday task sweep',
    description: 'what is overdue or due next week',
    name: 'friday-sweep',
    preset: { kind: 'weekly', time: '15:00', day: 5, minute: 0, cron: '' },
    prompt:
      'Go through my task board. List anything overdue, then anything due next week, with its date. ' +
      'For each overdue task, suggest one concrete next step. Keep it under 200 words.',
  },
  {
    label: 'Tomorrow’s meetings',
    description: 'prep for tomorrow’s meetings',
    name: 'meeting-prep',
    preset: { kind: 'weekdays', time: '17:30', day: 1, minute: 0, cron: '' },
    prompt:
      'Look at tomorrow’s calendar. For each meeting with other people, say who it is with and find the ' +
      'most recent mail thread with them, in one line. Flag anything I said I would send before it.',
  },
];
