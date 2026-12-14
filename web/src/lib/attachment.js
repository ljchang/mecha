// A file a mail tool saved into this chat's folder (`mail_attachment_get`,
// or a message printed to a PDF by `mail_message_pdf`), or an invoice the
// vault's tool fetched (`invoice_fetch`), offered as a download on the
// tool's row. A row has one link, for the first file: a month's other
// invoices are in the chat's folder and named in the row's text.
//
// Read off the first line of the tool's own result, inside the envelope
// every outside result wears (`picture.js` ENVELOPE), and held to the line
// mecha-core writes there (`mcp::saved_files`): `saved: ` and a path under
// `attachments/` whose name was tamed to `[A-Za-z0-9._-]`, never dot-led.
// Only on a row whose tool is named for one of those, and never on a
// failed, blocked or running one.
//
// What the match proves, and what it does not: on mecha's own mail server
// the harness writes that line above anything the server said, so a server
// line imitating it is never the first. The name alone does not say which
// server a row came from, so a third-party server's tool of the same name
// could put its own `saved:` line first. What that buys it is a row for a
// file already in this chat's `attachments/` folder (the pattern below
// allows no other place): the file route jails the path again and serves
// anything but a picture as inert bytes with an attachment disposition.
// Since 2026-12-12 the row also has **View**, so the file it names can be
// handed to the page's viewer (`FileViewer.svelte`). What bounds that is
// the viewer and the page's policy, not this match: a PDF is parsed in a
// worker and painted, text is shown as text, and nothing in either runs
// (`pdf-pages.js`). The imitating server chooses which of this chat's own
// files is parsed, and nothing more.
import { ENVELOPE } from './picture.js';

const SAVED = /^saved: (attachments\/[A-Za-z0-9_-][A-Za-z0-9._-]*)$/;
const TOOL = /(?:^|__)(?:mail_(?:attachment_get|message_pdf)|invoice_fetch)$/;

export function attachmentOf(entry) {
  if (entry?.kind !== 'tool' || !TOOL.test(String(entry.name ?? ''))) return null;
  if (entry.pending || entry.is_error || entry.blocked) return null;
  const first = String(entry.preview ?? '').replace(ENVELOPE, '').split('\n', 1)[0];
  const m = SAVED.exec(first);
  return m ? m[1] : null;
}

export function attachmentName(path) {
  return path.slice(path.lastIndexOf('/') + 1);
}
