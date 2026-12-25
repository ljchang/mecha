// The outbox page's logic, kept out of Outbox.svelte so node can test it
// (web/test/outbox-view.mjs).
//
// Two jobs. **What kind of draft is this** — a mail, a calendar event, a doc
// edit — read from the tool's registry name, so the page can show each as
// the thing it is: an email as an email, an event as a time and a place.
// And **the event editor's round trip**: arguments to form fields and back,
// without losing a key the form does not know about and without moving the
// event by an hour when the date it lands on is on the other side of a DST
// change.

/** The registry name's last segment: `mail__mail_reply` → `mail_reply`. */
export const toolSuffix = (tool) => (tool ?? '').split('__').pop();

/** `mail` | `event` | `doc` | `poll` | `other`. */
export function kindOf(tool) {
  const t = toolSuffix(tool);
  if (t === 'mail_reply' || t === 'mail_send' || t === 'mail_forward') return 'mail';
  if (t.startsWith('calendar_')) return 'event';
  if (t.startsWith('docs_') || t.startsWith('sheets_') || t.startsWith('slides_')) return 'doc';
  if (t.startsWith('poll_')) return 'poll';
  return 'other';
}

// Count what the filters show. A publish belongs to Other, but the
// non-mail total must also include events, documents and polls.
export function draftCounts(rows) {
  if (!Array.isArray(rows)) return null;
  const counts = { all: rows.length, mail: 0 };
  for (const row of rows) {
    const kind = kindOf(row.tool);
    counts[kind] = (counts[kind] ?? 0) + 1;
  }
  counts.nonMail = counts.all - counts.mail;
  return counts;
}

// A card another page asked for comes before the desk's first one.
// Never use a hash as a detail URL. Only a still waiting row can open.
export function draftSelection(rows, wanted) {
  const row = rows.find((r) => r.id === wanted);
  return row ? { filter: kindOf(row.tool), id: row.id } : { filter: 'mail', id: null };
}

export const KINDS = [
  { id: 'mail', label: 'Mail' },
  { id: 'event', label: 'Calendar' },
  { id: 'doc', label: 'Docs' },
  { id: 'poll', label: 'Polls' },
  { id: 'other', label: 'Other' },
];

/**
 * Whether a draft is shown as an event card and edited as event fields: a
 * create only. The other calendar calls are `event` for the list's filter and
 * icon, but an update carries only the fields it changes and a delete only an
 * id — a card would render them as a new event with no date ("add to
 * calendar", on a cancellation), and the editor would write a full start and
 * end into an update that had none, turning a location fix into a reschedule
 * that notifies everyone. Those two keep the generic view, every field shown.
 */
export const editsAsEvent = (tool) => toolSuffix(tool) === 'calendar_create_event';

/** The browser's IANA zone, else UTC. */
export function localZone() {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
  } catch {
    return 'UTC';
  }
}

/** Whether `zone` is a zone Intl knows. The tool's `timezone` is free text. */
export function isZone(zone) {
  if (!zone) return false;
  try {
    new Intl.DateTimeFormat('en-US', { timeZone: zone });
    return true;
  } catch {
    return false;
  }
}

/** Minutes east of UTC that `zone` is at the instant `ms`. */
function offsetMinutesAt(zone, ms) {
  const parts = new Intl.DateTimeFormat('en-US', {
    timeZone: zone,
    hourCycle: 'h23',
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  }).formatToParts(new Date(ms));
  const get = (t) => Number(parts.find((p) => p.type === t)?.value);
  const wall = Date.UTC(get('year'), get('month') - 1, get('day'), get('hour') % 24, get('minute'), get('second'));
  return Math.round((wall - Math.floor(ms / 1000) * 1000) / 60000);
}

const pad = (n) => String(Math.abs(n)).padStart(2, '0');
const fmtOffset = (mins) => `${mins < 0 ? '-' : '+'}${pad(Math.trunc(mins / 60))}:${pad(mins % 60)}`;

/**
 * The RFC 3339 stamp for a wall-clock `date` (YYYY-MM-DD) and `time` (HH:MM)
 * in `zone` — the offset that zone has *on that date*, not today's. Two
 * passes, because the offset depends on the instant and the instant on the
 * offset; the second pass settles it everywhere but inside a DST gap, where
 * the wall time does not exist and the later offset is as good as any.
 */
export function stampIn(zone, date, time) {
  const [y, mo, d] = date.split('-').map(Number);
  const [h, mi] = time.split(':').map(Number);
  const wall = Date.UTC(y, mo - 1, d, h, mi);
  let off = offsetMinutesAt(zone, wall);
  off = offsetMinutesAt(zone, wall - off * 60000);
  return `${date}T${pad(h)}:${pad(mi)}:00${fmtOffset(off)}`;
}

/** `{date, time}` of an RFC 3339 stamp, as the wall clock reads in `zone`. */
export function wallIn(zone, stamp) {
  const ms = Date.parse(stamp ?? '');
  if (Number.isNaN(ms)) return null;
  const parts = new Intl.DateTimeFormat('en-US', {
    timeZone: zone,
    hourCycle: 'h23',
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  }).formatToParts(new Date(ms));
  const get = (t) => parts.find((p) => p.type === t)?.value;
  return { date: `${get('year')}-${get('month')}-${get('day')}`, time: `${get('hour') === '24' ? '00' : get('hour')}:${get('minute')}` };
}

const DATE_ONLY = /^\d{4}-\d{2}-\d{2}$/;

/** The zone an event is edited and shown in: its own when it names a real one. */
export const eventZone = (args) => (isZone(args?.timezone) ? args.timezone : localZone());

/** Attendees, whatever shape the model gave them in. */
export function attendeesOf(args) {
  const a = args?.attendees;
  if (Array.isArray(a)) return a.map((x) => String(typeof x === 'object' && x ? x.email ?? '' : x).trim()).filter(Boolean);
  if (typeof a === 'string') return a.split(/[,;\s]+/).map((x) => x.trim()).filter(Boolean);
  return [];
}

/** Arguments → the editor's fields. */
export function eventFields(args) {
  const zone = eventZone(args);
  const allDay = !!args?.all_day || DATE_ONLY.test(args?.start_time ?? '');
  const start = allDay ? { date: (args?.start_time ?? '').slice(0, 10), time: '' } : wallIn(zone, args?.start_time) ?? { date: '', time: '' };
  const end = allDay ? { date: (args?.end_time ?? '').slice(0, 10), time: '' } : wallIn(zone, args?.end_time) ?? { date: '', time: '' };
  return {
    title: args?.title ?? '',
    allDay,
    date: start.date,
    start: start.time,
    endDate: end.date,
    end: end.time,
    location: args?.location ?? '',
    description: args?.description ?? '',
    attendees: attendeesOf(args).join(', '),
    account: args?.account ?? '',
    calendar_id: args?.calendar_id ?? 'primary',
    zone,
  };
}

/**
 * The editor's fields → arguments, **writing only what the owner changed**.
 * Every field left as it was keeps its original bytes: the staged arguments
 * carry pinned schema defaults (`calendar_id: "primary"`, from
 * `with_schema_defaults`) and the model's own stamp spellings, and an
 * untouched Save that re-rendered them would make `args != args_before` —
 * an "edit" the writing miner would learn from, and the end of the goal
 * system's only sent-unchanged signal (found on review). Keys the form does
 * not show ride through untouched; a cleared optional field is removed
 * rather than sent blank.
 *
 * Returns `{ args }` or `{ error }` — an end before its start is refused here
 * rather than by the provider after the owner pressed Approve.
 */
export function eventArgs(original, f) {
  const base = inclusiveEnd(eventFields(original));
  const out = { ...original };
  const title = f.title.trim();
  if (!title) return { error: 'The event needs a title' };
  if (!DATE_ONLY.test(f.date)) return { error: 'Pick a date' };
  const endDate = DATE_ONLY.test(f.endDate) ? f.endDate : f.date;
  if (title !== base.title) out.title = title;

  const whenChanged = f.allDay !== base.allDay || f.date !== base.date || endDate !== base.endDate
    || (!f.allDay && (f.start !== base.start || f.end !== base.end || f.zone !== base.zone));
  if (f.allDay) {
    if (endDate < f.date) return { error: 'The event ends before it starts' };
    if (whenChanged) {
      out.all_day = true;
      out.start_time = f.date;
      // All-day ends are exclusive in both providers; a one-day event ends
      // the next day. The form shows the last day, inclusive.
      const next = new Date(`${endDate}T00:00:00Z`);
      next.setUTCDate(next.getUTCDate() + 1);
      out.end_time = next.toISOString().slice(0, 10);
    }
  } else {
    if (!/^\d{2}:\d{2}$/.test(f.start) || !/^\d{2}:\d{2}$/.test(f.end)) return { error: 'Pick a start and an end time' };
    const start = stampIn(f.zone, f.date, f.start);
    const end = stampIn(f.zone, endDate, f.end);
    if (Date.parse(end) <= Date.parse(start)) return { error: 'The event ends before it starts' };
    if (whenChanged) {
      if (f.allDay !== base.allDay || 'all_day' in original) out.all_day = false;
      out.start_time = start;
      out.end_time = end;
      // The stamps carry their offset; the zone is named only where it was
      // named before or has just changed.
      if ('timezone' in original || f.zone !== base.zone) out.timezone = f.zone;
    }
  }
  const text = (k, now, was) => {
    if (now === was) return;
    if (now) out[k] = now;
    else delete out[k];
  };
  text('location', f.location.trim(), base.location.trim());
  text('description', f.description.trim(), base.description.trim());
  const people = f.attendees.split(/[,;\s]+/).map((x) => x.trim()).filter(Boolean);
  if (people.join(',') !== attendeesOf(original).join(',')) {
    if (people.length) out.attendees = people;
    else delete out.attendees;
  }
  text('account', f.account.trim(), base.account.trim());
  if (f.calendar_id !== base.calendar_id) {
    if (f.calendar_id) out.calendar_id = f.calendar_id;
    else delete out.calendar_id;
  }
  return { args: out };
}

/** The editor's all-day end is inclusive: undo the exclusive end on the way in. */
export function inclusiveEnd(fields) {
  if (!fields.allDay || !DATE_ONLY.test(fields.endDate)) return fields;
  const d = new Date(`${fields.endDate}T00:00:00Z`);
  d.setUTCDate(d.getUTCDate() - 1);
  const last = d.toISOString().slice(0, 10);
  return { ...fields, endDate: last < fields.date ? fields.date : last };
}

/** "Wed, Sep 30 · 3:30 – 5:00 PM EDT", in `zone`. */
export function whenLabel(args, zone = eventZone(args)) {
  const s = args?.start_time;
  if (!s) return '';
  if (args?.all_day || DATE_ONLY.test(s)) {
    const day = (iso) => new Date(`${iso}T12:00:00Z`).toLocaleDateString('en-US', { weekday: 'short', month: 'short', day: 'numeric', timeZone: 'UTC' });
    // The end is exclusive: the last day is the one before it. A span of
    // more than one day must say so — the card is the reviewable object.
    const e = (args?.end_time ?? '').slice(0, 10);
    if (DATE_ONLY.test(e)) {
      const last = new Date(`${e}T00:00:00Z`);
      last.setUTCDate(last.getUTCDate() - 1);
      const lastIso = last.toISOString().slice(0, 10);
      if (lastIso > s.slice(0, 10)) return `${day(s.slice(0, 10))} – ${day(lastIso)} · all day`;
    }
    return `${day(s.slice(0, 10))} · all day`;
  }
  const a = Date.parse(s);
  const b = Date.parse(args?.end_time ?? '');
  if (Number.isNaN(a)) return s;
  const day = new Date(a).toLocaleDateString('en-US', { weekday: 'short', month: 'short', day: 'numeric', timeZone: zone });
  const t = (ms, withZone) => new Date(ms).toLocaleTimeString('en-US', { hour: 'numeric', minute: '2-digit', timeZone: zone, ...(withZone ? { timeZoneName: 'short' } : {}) });
  if (Number.isNaN(b)) return `${day} · ${t(a, true)}`;
  const sameDay = new Date(b).toLocaleDateString('en-US', { timeZone: zone }) === new Date(a).toLocaleDateString('en-US', { timeZone: zone });
  return sameDay ? `${day} · ${t(a, false)} – ${t(b, true)}` : `${day} ${t(a, false)} → ${new Date(b).toLocaleDateString('en-US', { month: 'short', day: 'numeric', timeZone: zone })} ${t(b, true)}`;
}

/** The arguments the event card renders itself; any other is listed beside it. */
export const EVENT_CARD_KEYS = [
  'title', 'start_time', 'end_time', 'timezone', 'all_day', 'account',
  'location', 'attendees', 'description', 'calendar_id',
];

/** The accounts `calendar_list` could not read (rows carrying an `error`). */
export const unreadableAccounts = (calendars) =>
  Array.isArray(calendars) ? calendars.filter((a) => a?.error).map((a) => a.account) : [];

/**
 * The picker's warning for unreadable accounts, or null when there are none.
 * Missing, not empty: an unreadable account has calendars nobody could list.
 */
export function unreadableNote(names) {
  if (!names.length) return null;
  const list = names.length === 1 ? names[0] : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
  return names.length === 1
    ? `${list} could not be read — its calendars are missing from this list, not empty.`
    : `${list} could not be read — their calendars are missing from this list, not empty.`;
}

/** The mail headers worth a row each, in reading order. */
export const MAIL_HEADERS = ['to', 'cc', 'bcc', 'subject', 'account'];

/** "3m ago", "2h ago", "5d ago". */
export function ago(iso, now = Date.now()) {
  const ms = now - Date.parse(iso ?? '');
  if (Number.isNaN(ms)) return '';
  const m = Math.max(0, Math.floor(ms / 60000));
  if (m < 1) return 'just now';
  if (m < 60) return `${m}m ago`;
  const h = Math.floor(m / 60);
  if (h < 48) return `${h}h ago`;
  return `${Math.floor(h / 24)}d ago`;
}

/**
 * The conversation a reply answers — `{ account, subject }` — from the thread
 * read the drafting run made, or null.
 *
 * A reply's arguments are an opaque thread id and a body, so the pane used
 * to title it "Reply" and never say which conversation, or which mailbox it
 * leaves from — the account is looked up from the thread at send time now,
 * so it is often not an argument at all. Only the **first** message's header
 * is read: mecha-mail writes it (`--- [account] From: …`) at the very start
 * of the text, while every later header follows a stranger's body, where a
 * line shaped like one can be typed by anybody.
 */
export function threadOf(sources) {
  const read = (sources ?? []).find((s) => toolSuffix(s.tool) === 'mail_get_thread');
  const lines = (read?.text ?? '').split('\n', 4);
  const head = /^--- \[([^\]]+)\] From: /.exec(lines[0] ?? '');
  if (!head) return null;
  const subject = lines.slice(1, 3).find((l) => l.startsWith('Subject: '));
  return { account: head[1], subject: subject ? subject.slice('Subject: '.length).trim() : '' };
}

/**
 * Arguments that are routing, not content: shown under "exact arguments",
 * never as a row of their own. A 150-character thread id is nothing a
 * reviewer can check by eye, and `reply_all: false` is the default saying
 * nothing — `reply_all: true` is shown, as a chip, because it widens who
 * gets the mail.
 */
export const ROUTING_KEYS = ['thread_id', 'message_id', 'reply_all'];

const MSG_HEAD = /^--- \[([^\]]+)\] From: (.*) <([^<>]*)> · (\S+)$/;
const CLIPPED_LINE = /^… truncated; `mecha sessions show` has the whole result\.$/;

/**
 * The thread a drafting run read, as messages — `{ account, messages: [{
 * name, address, date, subject, replyId, body }] }`, oldest first — or null
 * when the text is not one `mail_get_thread` wrote.
 *
 * Presentation only, like `mail-thread.js`'s parse for the Mail tab, and
 * stricter than it: a message starts only at a line that is a whole header
 * mecha-mail writes — after a blank line, naming the thread's own account,
 * followed by its `Calendar date:` (or, in older reads, `Subject:`) line — so a signature's `---`, or an
 * "-----Original Message-----" block quoted in a body, never splits one. A
 * body that forges all of it can still split; the verbatim text stays one
 * click away. **Nothing here decides where a reply goes, but the pane names
 * who it goes back to from this split** — so it names nobody unless the
 * split is `verified` (review of #272 found a body forging all of the above).
 */
export function threadMessages(text, clipped = false) {
  const lines = (text ?? '').replace(/\s+$/, '').split('\n');
  // A read cut at the source's length cap ends on the cap's note
  // (`outbox_source::CLIPPED_NOTE`), not on the count, and is missing whatever
  // came after. The detail's `clipped` says so; the note is also recognised
  // here, so a missing flag — an older server behind a newer page — is not
  // read as "whole" (review of #272). A body typing the note only costs a
  // verification, which is the safe direction.
  if (clipped || CLIPPED_LINE.test(lines[lines.length - 1] ?? '')) {
    clipped = true;
    lines.pop();
  }
  // mecha-mail's closing count (`thread_footer`): the one line after every
  // body, so a body cannot forge it. Reads staged before it existed have none.
  const foot = /^--- end of thread · (\d+) messages?$/.exec(lines[lines.length - 1] ?? '');
  if (foot) lines.pop();
  const first = MSG_HEAD.exec(lines[0] ?? '');
  if (!first) return null;
  const account = first[1];
  const starts = [];
  lines.forEach((l, i) => {
    const m = MSG_HEAD.exec(l);
    // `Calendar date:` since mecha-mail started writing one; `Subject:`
    // straight after the header in the reads drafts staged before that hold.
    const nextLine = lines[i + 1] ?? '';
    const ours = nextLine.startsWith('Calendar date: ') || nextLine.startsWith('Subject: ');
    if (m && m[1] === account && (i === 0 || lines[i - 1] === '') && ours) starts.push(i);
  });
  const messages = starts.map((s, k) => {
    const [, , name, address, date] = MSG_HEAD.exec(lines[s]);
    const end = k + 1 < starts.length ? starts[k + 1] : lines.length;
    let i = s + 1;
    let subject = '';
    let replyId = null;
    for (; i < end && lines[i] !== ''; i++) {
      if (lines[i].startsWith('Subject: ')) subject = lines[i].slice('Subject: '.length).trim();
      else if (lines[i].startsWith('Message id (for mail_reply): ')) replyId = lines[i].slice('Message id (for mail_reply): '.length).trim();
    }
    return { name: name.trim(), address, date, subject, replyId, body: lines.slice(i, end).join('\n').trim() };
  });
  // Whether the split can be trusted to say who wrote what — and so who a
  // reply goes back to. A forged header in a body adds a split: the count
  // catches it, and with no count a single message is the only split that
  // cannot hide one (a forgery would have made a second).
  // A clipped read is never verified: cut after its first message, a long
  // thread looks exactly like a one-message one (found on review).
  const verified = !clipped && (foot ? Number(foot[1]) === messages.length : messages.length === 1);
  return { account, messages, verified, clipped };
}

/**
 * The message a reply answers: the one `message_id` names, else the newest —
 * `mail_reply`'s own rule. Null when `message_id` names none the run read.
 */
export function answeredMessage(thread, args) {
  const msgs = thread?.messages ?? [];
  if (!msgs.length) return null;
  if (args?.message_id) return msgs.find((m) => m.replyId === args.message_id) ?? null;
  return msgs[msgs.length - 1];
}

/**
 * The message a forward sends: the one `message_id` names, else the one whose
 * attachment listing carries every file the forward names. That listing is
 * the last block the mail server appends to a message, after its body, so a
 * body cannot change it; a body that types a fake one into a message with no
 * files of its own can only make a second match, and two matches name
 * nothing. Null unless exactly one message matches in a verified split: the
 * page then says it cannot tell, never guesses the newest (`mail_reply`'s
 * rule, which a forward does not follow; review of #973, pass 3).
 */
export function forwardedMessage(thread, args) {
  const msgs = thread?.messages ?? [];
  if (!msgs.length) return null;
  if (args?.message_id) return msgs.find((m) => m.replyId === args.message_id) ?? null;
  const files = Array.isArray(args?.attachments) ? args.attachments : [];
  if (!files.length || !thread.verified) return null;
  const carries = (m) => {
    const lines = (m.body ?? '').split('\n');
    const at = lines.findLastIndex((l) => l.startsWith('Attachments (fetch one by its number'));
    if (at < 0) return false;
    const listed = lines.slice(at + 1);
    return files.every((f) => listed.some((l) => l.trimStart().startsWith(`[${f?.number}] ${f?.name} `) || l.trim() === `[${f?.number}] ${f?.name}`));
  };
  const hits = msgs.filter(carries);
  return hits.length === 1 ? hits[0] : null;
}

/** "Tue, Sep 15, 12:56 PM", in the viewer's zone. */
export function msgWhen(iso) {
  const ms = Date.parse(iso ?? '');
  if (Number.isNaN(ms)) return iso ?? '';
  return new Date(ms).toLocaleString('en-US', { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
}

/**
 * Who a mail draft is to and what it is about, for a list row — `{ who,
 * subject }` — from a detail (`/api/outbox/{id}`), or null for anything
 * else. A staged reply carries no recipient and no subject (both follow from
 * its thread), so its row used to read "REPLY" over the first line of
 * prose, and a queue of those is a queue nobody can triage. `who` for a
 * reply is the sender of the message it answers — who the reply is
 * addressed back to by default.
 */
export function rowSummary(detail) {
  if (!detail) return null;
  const tool = toolSuffix(detail.tool);
  const args = detail.args ?? {};
  if (tool === 'mail_send') return { who: args.to ?? '', subject: args.subject ?? detail.headline ?? '' };
  if (tool !== 'mail_reply') return null;
  // A rule's reply is staged by the harness, with no session to join: the
  // item itself says whom it answers and about what (review of #856).
  if (detail.answering) return { who: detail.answering.to ?? '', subject: detail.answering.subject ?? detail.headline ?? '' };
  const read = (detail.sources ?? []).find((s) => toolSuffix(s.tool) === 'mail_get_thread');
  const thread = read ? threadMessages(read.text, read.clipped) : null;
  const answered = answeredMessage(thread, args);
  const subject = detail.headline || replySubject(thread?.messages[0]?.subject);
  return { who: answered && thread.verified ? answered.name || answered.address : '', subject };
}

// Keep equal words and whitespace once. Strip common ends first, then
// align the middle by longest common subsequence. Bound the table for
// large pastes. Even the fallback reconstructs both inputs exactly.
function changedWords(before, after) {
  const whole = [{ before, after }];
  if (before === after || Math.max(before.length, after.length) < 48) return whole;
  const a = before.match(/[\p{L}\p{N}\p{M}]+|\s+|./gu) ?? [];
  const b = after.match(/[\p{L}\p{N}\p{M}]+|\s+|./gu) ?? [];
  let start = 0, end = 0;
  const min = Math.min(a.length, b.length);
  while (start < min && a[start] === b[start]) start++;
  while (start + end < min && a.at(-1-end) === b.at(-1-end)) end++;
  const m = a.length - end, n = b.length - end;
  const out = [];
  if (start) out.push({ same: a.slice(0, start).join('') });
  let i = start, j = start;
  if ((m-start+1) * (n-start+1) <= 100000) {
    const rows = Array.from({length: m-start+1}, () => new Uint32Array(n-start+1));
    for (let x = m-1; x >= start; x--) {
      const row = rows[x-start], next = rows[x-start+1];
      for (let y = n-1; y >= start; y--) {
        const k = y-start;
        row[k] = a[x] === b[y] ? 1+next[k+1] : Math.max(row[k+1], next[k]);
      }
    }
    // Align on words, not just a run of spaces between unrelated texts.
    while (i < m && j < n) {
      const x = i, y = j;
      while (i < m && j < n && a[i] !== b[j]) {
        if (rows[i-start+1][j-start] >= rows[i-start][j-start+1]) i++;
        else j++;
      }
      if (i === m || j === n) { i = m; j = n; }
      if (x !== i || y !== j) out.push({before:a.slice(x,i).join(''),after:b.slice(y,j).join('')});
      const same = i;
      while (i < m && j < n && a[i] === b[j]) { i++; j++; }
      if (same !== i) out.push({same:a.slice(same,i).join('')});
    }
  }
  if (i < m || j < n) out.push({before:a.slice(i,m).join(''),after:b.slice(j,n).join('')});
  if (end) out.push({same:a.slice(m).join('')});
  const shared = out.reduce((sum, part) => sum + (part.same?.trim().length ?? 0), 0);
  return shared * 2 >= Math.max(before.length, after.length) ? out : whole;
}

export function docEdit(tool, args) {
  const verb = toolSuffix(tool);
  if (!args || !['docs_replace','docs_append','sheets_write'].includes(verb)) return null;
  const id = typeof args.file_id === 'string' && /^[A-Za-z0-9_-]{20,}$/.test(args.file_id) ? args.file_id : null;
  const path = verb === 'sheets_write' ? 'spreadsheets' : 'document';
  const url = id ? `https://docs.google.com/${path}/d/${id}/edit` : null;
  if (verb === 'docs_append') return typeof args.text === 'string' ? { url, text: args.text } : null;
  if (verb === 'sheets_write') return Array.isArray(args.values) && args.values.every(Array.isArray)
    ? { url, range: args.range, values: args.values } : null;
  if (typeof args.find !== 'string') return null;
  const replace = typeof args.replace === 'string' ? args.replace : '';
  return { url, find: args.find, replace, matchCase: args.match_case !== false, changes: changedWords(args.find, replace) };
}

/** The keys a doc-edit card renders itself. */
export const DOC_EDIT_KEYS = ['find', 'replace', 'match_case', 'file_id', 'text', 'range', 'values'];

/**
 * One-press reasons for a reject. A reason is still recorded — the learning
 * miner reads it — but most drafts in a clogged queue are refused for one
 * of these, and typing it was the step that left them sitting there.
 */
export const REJECT_REASONS = ['Already handled', 'No longer needed', "Not right — I'll write it myself"];

/**
 * A press that lands before a draft has been on screen this long is refused.
 * After a send the next draft opens in the same place, instantly from the
 * cache, so a second press — key or click — would send it unread. This is
 * the safety that replaced the armed confirm sheet, so it lives here, where a
 * test can hold it.
 */
export const JUST_OPENED_MS = 800;
export const tooSoon = (openedAt, now = Date.now()) => now - openedAt < JUST_OPENED_MS;

/** A reply's subject from its thread's: "Re: " once, never "Re: RE: ". */
export function replySubject(subject) {
  const s = (subject ?? '').trim();
  if (!s) return '';
  return /^re:/i.test(s) ? s : `Re: ${s}`;
}

/** A forward's subject, as Gmail and Outlook each give it one `Fwd:`/`FW:`. */
export function forwardSubject(subject) {
  const s = (subject ?? '').trim();
  if (!s) return '';
  return /^(fwd?|fw):/i.test(s) ? s : `Fwd: ${s}`;
}

/**
 * A staged `mail_forward`'s files, as the reviewer reads them: each number and
 * the name it is pinned to, which the send checks again. Null for any other
 * tool and for an `attachments` that is not a list; `[]` for a forward that
 * carries none. An entry the tool would refuse
 * (no name, no number) is still listed as written: the review shows the
 * arguments, it does not repair them.
 */
export function forwardedFiles(tool, args) {
  if (toolSuffix(tool) !== 'mail_forward') return null;
  // Not a list: the tool refuses it, and the page shows the value as staged
  // in the arguments grid rather than a card claiming "without its files"
  // (review of #973, pass 3).
  if (!Array.isArray(args?.attachments)) return null;
  const list = args.attachments;
  return list.map((a) => ({ number: a?.number ?? '?', name: typeof a?.name === 'string' ? a.name : String(a?.name ?? '') }));
}

/** `1.2 MB`, `340 KB`, `12 B`: a file's size as a reviewer reads it. */
export function sizeLabel(bytes) {
  if (!Number.isFinite(bytes) || bytes < 0) return '';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/**
 * The files a staged `mail_send` or `mail_reply` carries from the chat's
 * folder, as the harness pinned them when the draft was staged
 * (`mecha-core`, `carried::pin`): the name the recipient sees, the size, and
 * the path it came from. Null for any other tool, for no files, and for a
 * list holding anything that is not a pin: that draft cannot be sent, and
 * the page then shows the value as staged in the arguments grid instead of
 * a card that looks reviewed.
 */
export function carriedFiles(tool, args) {
  if (!['mail_send', 'mail_reply'].includes(toolSuffix(tool))) return null;
  const list = args?.attachments;
  if (!Array.isArray(list) || !list.length) return null;
  const pinned = (a) => a && typeof a.name === 'string' && typeof a.sha256 === 'string' && /^[0-9a-f]{64}$/.test(a.sha256) && Number.isFinite(a.size);
  if (!list.every(pinned)) return null;
  return list.map((a) => ({ name: a.name, size: sizeLabel(a.size), path: typeof a.path === 'string' ? a.path : '' }));
}

/**
 * Whether the owner may add files to this draft: a new email or a reply,
 * the two tools whose files the outbox keeps (`carried::staged_arg` is the
 * server's own answer; a draft it refuses says so).
 */
export const takesFiles = (tool) => ['mail_send', 'mail_reply'].includes(toolSuffix(tool));

/**
 * Whether the draft's file list holds something that is not a pin (a path
 * a run wrote before files were pinned, or a hand edit). Such a draft
 * cannot be sent and takes no more files until the entry is taken out.
 */
export const unpinnedFiles = (tool, args) =>
  takesFiles(tool) && Array.isArray(args?.attachments) && args.attachments.length > 0 && carriedFiles(tool, args) === null;

/**
 * The files a draft already has, as `{name, size}` with the size in bytes:
 * what a newly picked file is checked against before it is uploaded.
 */
export function heldFiles(args) {
  const list = Array.isArray(args?.attachments) ? args.attachments : [];
  return list
    .filter((a) => a && typeof a.name === 'string' && Number.isFinite(a.size))
    .map((a) => ({ name: a.name, size: a.size }));
}

/**
 * The thread as it is **now**, from `/api/mail/read` — `mecha mail show`,
 * whose text is an optional block of the triage record's `key: value` lines
 * and then mail_get_thread's own read, ending on its count. Parsed from the
 * first header naming `account` — **the account the page asked about, never
 * one read out of the text**. The block ahead of the thread carries the
 * classifier's reasoning, model prose over a stranger's mail: a header there
 * naming another account would otherwise become the anchor and hide every
 * real message, and a one-message thread would verify under the forged
 * sender (review of #275). Naming the asked account instead, it adds a
 * split, and the count catches it.
 */
export function liveThread(text, account) {
  const lines = (text ?? '').split('\n');
  const at = lines.findIndex((l) => MSG_HEAD.exec(l)?.[1] === account);
  return at < 0 ? null : threadMessages(lines.slice(at).join('\n'));
}

/**
 * What arrived in a thread after the draft was written — `{ added, grew,
 * newest }` — or null when nothing can be said. With both reads verified,
 * `added` is the new messages, matched by the provider's own ids (which a
 * stranger cannot predict). With the recorded read unverified, only `grew`
 * — how many more the live thread holds — and only when it is positive.
 * The live read must be verified either way: it names the newest sender.
 */
export function sinceDrafted(recorded, live) {
  if (!recorded || !live?.verified) return null;
  const newest = live.messages[live.messages.length - 1] ?? null;
  // Matching by id needs every message on both sides to carry one; a read in
  // the older format can lack them, and a missing id would mark every live
  // message new. Without ids, only the count is said (review of #275).
  const idless = (t) => t.messages.some((m) => !m.replyId);
  if (!recorded.verified || idless(recorded) || idless(live)) {
    // A *clipped* read runs the other way: the cap dropped whatever came
    // after it, so its count undercounts what the run read, and a live count
    // above it would invent new mail (review of #275). It says nothing.
    if (recorded.clipped) return null;
    // Which messages are new cannot be said, but *that* the thread grew can:
    // a forged header only ever adds to the recorded count, so a live count
    // above it is never an overstatement. `added: null` — the count, not the
    // messages.
    const grew = live.messages.length - recorded.messages.length;
    return grew > 0 ? { added: null, grew, newest } : null;
  }
  const seen = new Set(recorded.messages.map((m) => m.replyId));
  const added = live.messages.filter((m) => !seen.has(m.replyId));
  return { added, grew: added.length, newest };
}

/**
 * The thread read a mail draft shows as messages — `{ source, ...parsed }` —
 * or null. The **first** mail_get_thread read, the same one `threadOf` names
 * the account from and `rowSummary` names the sender from, so the card, the
 * from line and the row never describe two different reads (review of #272).
 */
export function readOf(detail) {
  if (kindOf(detail?.tool) !== 'mail') return null;
  const source = (detail?.sources ?? []).find((s) => toolSuffix(s.tool) === 'mail_get_thread');
  const parsed = source ? threadMessages(source.text, source.clipped) : null;
  return parsed?.messages.length ? { source, ...parsed } : null;
}

/**
 * How often an open reply's thread is reread. Each reread is a `mecha mail
 * show` subprocess and a provider round-trip under a 120 s timeout, so the
 * cadence is a cost, and it lives here where a test holds it — the component
 * once let a failing read retry on every 30 s poll, forever (review of #275).
 */
export const LIVE_FRESH_MS = 120_000; // a good read is reused this long
export const LIVE_RETRY_MS = 60_000; // a failed one waits this long to retry
export const LIVE_STUCK_MS = 180_000; // a read in flight longer than this is given up on

/** Whether the thread should be reread now, given the last attempt `had`. */
export function shouldReread(had, now = Date.now()) {
  if (!had) return true;
  const age = now - had.at;
  if (had.status === 'loading') return age >= LIVE_STUCK_MS; // never double a read in flight
  if (had.status === 'error') return age >= LIVE_RETRY_MS;
  return age >= LIVE_FRESH_MS;
}

/** How `mecha outbox reject` / `edit` / `approve` begin the line that says the
 *  words are not recorded as yours — `DEMOTION_PREFIX` and
 *  `EDIT_DEMOTION_PREFIX` in mecha-cli's commands/outbox.rs, where a test
 *  reads this file so the two cannot part. */
export const DEMOTION_PREFIXES = ['note: the reason is recorded as', 'note: the edit is recorded as'];

/** That line, out of a verb's `{ ok, output }` response text; `null` when the
 *  words are yours or the text is not such a response. */
export function demotionLine(text) {
  try {
    const out = JSON.parse(text)?.output ?? '';
    return (
      String(out)
        .split('\n')
        .map((l) => l.trim())
        .find((l) => DEMOTION_PREFIXES.some((p) => l.startsWith(p))) ?? null
    );
  } catch {
    return null;
  }
}

/** A notice and the demotion notes that ride with it, in order, each once. */
export function withNotes(sentence, ...notes) {
  const seen = new Set();
  const kept = notes.filter((n) => n && !seen.has(n) && seen.add(n));
  return [sentence, ...kept].join(' ');
}

/** Who edited a draft, as the page says it: "edited by you" only when the
 *  harness stamped the edit as yours. `null` for a draft nobody edited. */
export function editedLabel(edited, editedBy) {
  if (!edited) return null;
  if (editedBy === 'owner') return 'edited by you';
  if (editedBy === 'owner-approved') return 'edited by the assistant';
  return 'edited — not recorded as yours';
}
