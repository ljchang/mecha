// Marking a mail as a month's card statement (`VAULT-DESIGN.md` V19).
//
// Two steps, and the page only carries them. **Read** asks the server what
// one message says about a month: the vendors it shows a charge from. The
// server reads the message again itself and answers who it is from and
// when, so what is shown is the server's reading and never the page's own
// label for the message. **Mark** is the owner's yes to that, and carries
// the body hash the read answered: a message that changed in between is
// refused there.
//
// Nothing of a row or an amount reaches the page: the server answers
// counts.

const BASE = '/api/invoices/statement';

/**
 * The paths this module reaches, for the docs' `check-demo.mjs`, whose
 * literal scan cannot see a path built here and fetched through an injected
 * `fetcher`. `web/test/statement.mjs` checks every URL built here is on it.
 */
export const STATEMENT_ENDPOINTS = [BASE, `${BASE}/read`, `${BASE}/mark`, `${BASE}/unmark`];

const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
const MONTH = /^(\d{4})-(0[1-9]|1[0-2])$/;

/** Whether text is a month as the server takes one: `YYYY-MM`. */
export const isMonth = (text) => MONTH.test(text ?? '');

/**
 * The month a mail was sent in, as `YYYY-MM` in the reader's own zone: the
 * month the picker starts on. `''` when the date is not one, so the owner
 * picks.
 */
export function monthOf(date) {
  if (!date) return '';
  const d = new Date(date);
  if (Number.isNaN(d.getTime())) return '';
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}`;
}

/** `2026-12` as `December 2026`; anything else as it stands. */
export function monthName(month) {
  const m = MONTH.exec(month ?? '');
  return m ? `${MONTHS[Number(m[2]) - 1]} ${m[1]}` : (month ?? '');
}

/**
 * The server's own sentence when it gave a short one (a refusal says what
 * is wrong and what to do), else the status.
 */
async function refusal(res) {
  const said = (await res.text().catch(() => '')).trim();
  return new Error(said && said.length < 400 && !said.includes('\n') ? said : `the server answered ${res.status}`);
}

async function post(fetcher, path, body) {
  const res = await fetcher(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw await refusal(res);
  return res.json();
}

/** Which message: `message` left out when the reader has no id for it. */
const which = ({ account, thread, message, month }) => ({
  account,
  thread,
  ...(message ? { message } : {}),
  month,
});

/** What a message says about a month. Changes nothing. */
export const readStatement = (fetcher, asked) => post(fetcher, `${BASE}/read`, which(asked));

/**
 * Marks what a read showed. Everything comes from the read's own answer,
 * the message id and hash included, so the mark names the message the
 * server read and not the one the page asked for. **The list is what the
 * owner looked at**, so it goes back too, with how much of the vault's
 * files the read said did not read: the server reads again and refuses a
 * mark whose list is no longer the one drawn here.
 */
export const markStatement = (fetcher, shown) =>
  post(fetcher, `${BASE}/mark`, {
    account: shown.account,
    thread: shown.thread,
    message: shown.message,
    month: shown.month,
    sha256: shown.sha256,
    need: shown.need_after ?? [],
    unreadable: shown.unreadable ?? 0,
  });

/** Takes a mark back. */
export const unmarkStatement = (fetcher, mark, month) =>
  post(fetcher, `${BASE}/unmark`, { account: mark.account, thread: mark.thread, message: mark.message, month });

/** The mails marked for a month and the list they add up to. */
export async function monthMarks(fetcher, month) {
  const res = await fetcher(`${BASE}?${new URLSearchParams({ month })}`);
  if (!res.ok) throw await refusal(res);
  return res.json();
}

/**
 * This message's mark among a month's, or `null`. A message with no id
 * has none: a thread's mark is never taken for it, since that would let
 * something that is not the marked message take the mark back.
 */
export function markOf(marked, { account, thread, message }) {
  if (!message) return null;
  return (marked?.marks ?? []).find((m) => m.account === account && m.thread === thread && m.message === message) ?? null;
}

const listed = (need) => (need?.length ? need.join(', ') : 'no vendor');

/** What a mark's answer says, in the page's words. */
export const markedLine = (done) => `Marked. The vault's list for ${monthName(done?.month)}: ${listed(done?.need)}.`;

/**
 * What taking a mark back did. With no mark left the vault was told
 * nothing (an empty list would say the month needs no invoice), and that
 * is said, since its list is then not what the page shows.
 */
export const takenBackLine = (done) =>
  done?.vault === 'kept'
    ? `Taken back. No mail is marked for ${monthName(done?.month)} now, and the vault still holds the list it had.`
    : `Taken back. The vault's list for ${monthName(done?.month)}: ${listed(done?.need)}.`;

/** The list as it would stand after a mark, as one line. */
export const wouldBeLine = (month, d) =>
  `The vault's list for ${monthName(month)} would be: ${listed(d.need)}` +
  (d.marksBefore ? ` (with the ${d.marksBefore === 1 ? 'other mail' : `${d.marksBefore} other mails`} marked for the month).` : '.');

/**
 * What this mail adds to a list other marked mails already made, or `''`
 * when no other mail is marked: then the whole list is its own.
 */
export const addsLine = (d) => {
  if (!d?.marksBefore) return '';
  return d.adds.length ? `This mail adds: ${d.adds.join(', ')}.` : 'This mail adds nothing to it.';
};

const count = (n, one, many) => `${n} ${n === 1 ? one : many}`;

/**
 * A read, as the lines the page draws.
 *
 * - `vendors`: each approved vendor the mail shows a charge from.
 * - `notes`: what was left out and why, and what may make the list short.
 * - `need`: the month's list as it would stand after a mark; `adds` is
 *   what this mail adds to the list the month's *other* marked mails
 *   make. The server answers `marked` without this mail's own mark, so a
 *   mail read again after it was marked is not counted against itself.
 * - `nothing`: the mail shows no charge from any approved vendor.
 */
export function describe(shown) {
  const name = new Map();
  const vendors = (shown?.vendors ?? []).map((v) => {
    name.set(v.vendor, v.name || v.vendor);
    const parts = [];
    if (v.in_month) parts.push(count(v.in_month, 'charge', 'charges') + ' in the month');
    if (v.undated) parts.push(count(v.undated, 'charge', 'charges') + ' with no date that could be read, counted as needed');
    return { vendor: v.vendor, name: v.name || v.vendor, text: parts.join('; ') };
  });
  const notes = [];
  if (shown?.unreadable) {
    notes.push(`${count(shown.unreadable, "of the vault's files", "of the vault's files")} could not be read, so the list may be short.`);
  }
  if (shown?.not_approved?.length) {
    notes.push(`Defined but not approved, so not looked for: ${shown.not_approved.join(', ')}.`);
  }
  if (shown?.unmatched_in_month) {
    notes.push(`${count(shown.unmatched_in_month, 'row', 'rows')} dated in the month ${shown.unmatched_in_month === 1 ? 'matches' : 'match'} no approved vendor.`);
  }
  if (shown?.other_months) {
    notes.push(`${count(shown.other_months, 'row', 'rows')} dated in another month ${shown.other_months === 1 ? 'was' : 'were'} left out.`);
  }
  const before = new Set(shown?.marked?.need ?? []);
  const need = shown?.need_after ?? [];
  const label = (v) => name.get(v) ?? v;
  return {
    vendors,
    notes,
    need: need.map(label),
    adds: need.filter((v) => !before.has(v)).map(label),
    marksBefore: shown?.marked?.marks ?? 0,
    nothing: vendors.length === 0,
  };
}
