// A file a mail tool saved into this chat's folder (`mail_attachment_get`,
// or a message printed to a PDF by `mail_message_pdf`),
// offered as a download on the tool's row.
//
// Read off the first line of the tool's own result, inside the envelope
// every outside result wears (`picture.js` ENVELOPE), and held to the line
// mecha-core writes there (`mcp::saved_files`): `saved: ` and a path under
// `attachments/` whose name was tamed to `[A-Za-z0-9._-]`, never dot-led.
// Only on a row whose tool is named for one of those two, and never on a
// failed, blocked or running one.
//
// What the match proves, and what it does not: on mecha's own mail server
// the harness writes that line above anything the server said, so a server
// line imitating it is never the first. The name alone does not say which
// server a row came from, so a third-party server's tool of the same name
// could put its own `saved:` line first. What that buys it is a link to a
// file already in this chat's folder: the file route jails the path again
// and serves it as inert bytes with an attachment disposition — the trust
// `clipOf` already gives a deferred row.
import { ENVELOPE } from './picture.js';

const SAVED = /^saved: (attachments\/[A-Za-z0-9_-][A-Za-z0-9._-]*)$/;
const TOOL = /(?:^|__)mail_(?:attachment_get|message_pdf)$/;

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
