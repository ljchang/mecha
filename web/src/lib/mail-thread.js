// Shared by Mail.svelte (the phone) and MailDesk.svelte (the desktop), so the
// two readers of a thread cannot drift apart.
//
// Presentation-only parse of `mecha mail show`'s text: the leading
// `key:   value` block, then messages split on `--- ` separators. The
// CLI's text stays the one renderer of a thread — this shapes it for a
// phone and falls back to the raw text verbatim on any drift, so a
// format change degrades to yesterday's display, never to a wrong one.
//
// A message begins at a `--- ` line whose block of lines carries the
// `Message id (for mail_reply)` line mecha-mail writes for every message.
// A body line that begins with `--- ` (a patch's `--- a/src/lib.rs`, a
// plain-text rule) has none after it, so it stays in the body it is part
// of. It used to open a message of its own, which also moved every later
// message one place along. A body can still spell out a whole header, id
// and all: that is drawn as a message, as the text says, and it is why
// nothing is joined to a message by its place here. A message's `id` is
// what its files are joined by (`mail-files.js`), and an id two entries
// claim is given to neither.
const ID_LINE = 'Message id (for mail_reply): ';
const FOOTER = /^--- end of thread · \d+ messages?$/;

/**
 * The id line on a `--- ` chunk's header lines: `undefined` when there is
 * no such line, `null` when the line is there and says nothing, else the
 * id. **The line is what makes a chunk a message; its value is only what
 * files are joined by.** A sender's empty `Message-ID` is printed as a bare
 * line, and reading that as "no line" dropped the message from the reader
 * (review of #1018).
 */
const ID_STEM = ID_LINE.trimEnd();
function headerId(chunk) {
  const ls = chunk.split('\n');
  for (let j = 1; j < ls.length && ls[j].trim() !== ''; j++) {
    if (ls[j].startsWith(ID_STEM)) return ls[j].slice(ID_STEM.length).trim() || null;
  }
  return undefined;
}

export function parseThread(text) {
  const lines = text.split('\n');
  let i = 0;
  const header = [];
  while (i < lines.length && lines[i].trim() !== '') {
    const m = lines[i].match(/^([a-z]+):\s+(.*)$/);
    if (!m) return null;
    header.push([m[1], m[2]]);
    i++;
  }
  // Each `--- ` line starts a piece; a piece that is not a message's start
  // (or the closing count) is the rest of the message before it.
  const whole = [];
  for (const piece of lines.slice(i).join('\n').split(/\n(?=--- )/)) {
    const c = piece.trim();
    if (c.startsWith('--- ') && (headerId(c) !== undefined || FOOTER.test(c))) whole.push(piece);
    else if (whole.length) whole[whole.length - 1] += `\n${piece}`;
  }
  const messages = [];
  let lined = false;
  for (const piece of whole) {
    const c = piece.trim();
    const ls = c.split('\n');
    const meta = ls[0].replace(/^---\s*/, '');
    let j = 1;
    let subject = null;
    while (j < ls.length && ls[j].trim() !== '') {
      // The message-id line is addressed to the model, not the reader: it
      // is kept as `id` and never drawn.
      if (ls[j].startsWith('Subject: ')) subject = ls[j].slice(9);
      j++;
    }
    const body = ls.slice(j).join('\n').trim();
    const id = headerId(c);
    if (id !== undefined) lined = true;
    // The closing count is drawn too. An empty or duplicated id on a
    // real message must not put its draft under that count instead.
    messages.push({ meta, subject, id: id ?? null, body, footer: id === undefined });
  }
  // No piece with an id line is not this format (or an older one's): the
  // caller shows the text as it came, never the closing count alone.
  if (!lined) return null;
  const claimed = new Map();
  for (const m of messages) if (m.id !== null) claimed.set(m.id, (claimed.get(m.id) ?? 0) + 1);
  for (const m of messages) if (m.id !== null && claimed.get(m.id) > 1) m.id = null;
  return { header, messages };
}
