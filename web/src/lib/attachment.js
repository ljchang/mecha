// A file a mail tool saved into this chat's folder (`mail_attachment_get`),
// offered as a download on the tool's row.
//
// Read off the first line of the tool's own result, inside the envelope
// every outside result wears (`picture.js` ENVELOPE), and held to the line
// mecha-core writes there (`mcp::saved_files`): `saved: ` and a path under
// `attachments/` whose name was tamed to `[A-Za-z0-9._-]`, never dot-led.
// The harness puts that line above anything the server said, so a server
// line imitating it is never the first. Only on this tool's row, and never
// on a failed, blocked or running one. The file route jails the path again
// and serves it as inert bytes with an attachment disposition.
import { ENVELOPE } from './picture.js';

const SAVED = /^saved: (attachments\/[A-Za-z0-9_-][A-Za-z0-9._-]*)$/;
const TOOL = /(?:^|__)mail_attachment_get$/;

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
