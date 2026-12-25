// One review, from the same outbox detail wherever it is opened. The
// release belongs here too: no caller can ask for Send without the list
// the card showed, even from a keyboard or after a body edit.
import {
  kindOf, toolSuffix, editsAsEvent, attendeesOf, MAIL_HEADERS, EVENT_CARD_KEYS, DOC_EDIT_KEYS,
  threadOf, ROUTING_KEYS, forwardedFiles, carriedFiles, takesFiles, unpinnedFiles, forwardSubject,
  forwardedMessage, answeredMessage, rowSummary, docEdit, replySubject, readOf,
} from './outbox-view.js';
import { mayRelease, approveRequest, hasSavedRecipients, recipientReview } from './reply-recipients.js';
import { forRequest } from './compose-files.js';

function action(detail, verb, request) {
  return { url: `/api/outbox/${encodeURIComponent(detail.id)}/${verb}`, request };
}

function post(detail, verb, body) {
  return action(detail, verb, {
    method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body),
  });
}

const waiting = (d) => d.status === 'pending' && !d.delivery_uncertain;

export function discardRequest(detail, reason) {
  return waiting(detail) && reason.trim() ? post(detail, 'reject', { reason: reason.trim() }) : null;
}

export function editRequest(detail, value) {
  if (!waiting(detail) || detail.kind === 'publish') return null;
  return post(detail, 'edit', editsAsEvent(detail.tool) ? { args: value } : { body: value });
}

export function attachRequest(detail, files) {
  if (!waiting(detail) || !takesFiles(detail.tool)) return null;
  return post(detail, 'attach', typeof files === 'string' ? { remove: [files] } : { files: forRequest(files) });
}

export function reconcilePlanned(id, outcome) {
  if (!id || !['delivered', 'not-delivered'].includes(outcome)) return null;
  const evidence = outcome === 'delivered'
    ? 'Owner found the request in Sent.'
    : 'Owner checked Sent and confirmed the request did not go.';
  return post({id}, 'reconcile', {outcome, evidence});
}

export function reconcileRequest(detail, outcome, evidence) {
  if (detail.status !== 'pending' || !detail.delivery_uncertain) return null;
  if (detail.work?.request) return reconcilePlanned(detail.id, outcome);
  if (!evidence.trim()) return null;
  return post(detail, 'reconcile', { outcome, evidence: evidence.trim() });
}

// Work-brief names are ASCII tokens. Match the release guard even after
// someone has edited the spelling or spacing in the draft.
function visibleBlank(name) {
  return new RegExp('\\{\\{\\s*' + name + '\\s*\\}\\}', 'gi');
}

export function fillRequest(detail, name, value) {
  if (!waiting(detail) || !detail.work?.blanks.includes(name) || !value?.trim()) return null;
  const args = {...detail.args};
  for (const key of ['subject','body_markdown']) {
    if (args[key]) args[key] = args[key].replace(visibleBlank(name), () => value);
  }
  return post(detail, 'edit', {args});
}

// /api/asks binds the draft to the task run. A session alone can span tasks.
export function reviewTask(items, id) {
  return items?.find(a => a.source === 'draft' && a.id === id && a.task && a.name) ?? null;
}

export function documentOrigin(detail, wanted, from) {
  if (!from || !wanted || detail?.id !== wanted || !docEdit(detail.tool, detail.args)) return null;
  const view = from.split('/')[0];
  return ['mail', 'drafts'].includes(view) ? null : view;
}

export function draftCard(detail, read = null, accepted = []) {
  // The taint warning sits above everything: it is the one thing that
  // changes how the rest should be read. Outside text alone matters here,
  // even before the conversation has also seen private data.
  const warning = !!(detail.taint?.untrusted || detail.taint?.armed);
  const { tool, headers = [], other = [] } = detail;
  const kind = kindOf(tool);
  // The event card is for a create only; see `editsAsEvent`.
  const asEvent = editsAsEvent(tool);
  const args = detail.args ?? {};
  const mailHeaders = headers.filter(([k]) => MAIL_HEADERS.includes(k));
  // Routing arguments (a thread id, `reply_all: false`) are not rows: they
  // live under "exact arguments", and a reply-all is a chip on the letter.
  const addressed = hasSavedRecipients(tool, args);
  const shown = ([k]) => !ROUTING_KEYS.includes(k) && !(k === 'recipients' && addressed);
  const restHeaders = headers.filter(([k]) => !MAIL_HEADERS.includes(k)).filter(shown);
  const replyAll = args.reply_all === true && !addressed;
  // The store prefixes an uncertain attempt's reason with what the heading
  // already says; the pane shows the heading and the reason once each.
  const failWhy = (detail.error ?? '').replace(/^Delivery outcome unknown[^.;]*[.;]\s*((inspect the destination|reconcile) before retrying\.\s*)?/i, '').trim();
  const thread = kind === 'mail' ? threadOf(detail.sources) : null;
  // The thread the run read, as messages: the one a reply answers is shown
  // as mail — who, when, what they said — and the rest one click away.
  const readThread = readOf(detail);
  // A forward's files, shown as their own card rather than as JSON in the
  // arguments grid; null for every other draft.
  const isForward = toolSuffix(tool) === 'mail_forward';
  const forwarded = forwardedFiles(tool, args);
  const carried = carriedFiles(tool, args);
  // A forward sends the message its files come from, not the newest one.
  const answered = !readThread ? null : isForward ? forwardedMessage(readThread, args) : answeredMessage(readThread, args);
  const doc = docEdit(tool, args);
  const warningText = doc
    ? 'Written after reading outside content. Check the new text is what you want.'
    : 'Written after reading outside content. Check the recipients, links and times are yours.';
  const otherSources = (detail.sources ?? []).filter((x) => x !== readThread?.source &&
    !(doc && ['docs_create','sheets_create'].includes(toolSuffix(x.tool))));
  // A reply's sender is the thread's account, looked up at send time; say so
  // when the draft does not name one itself.
  const fromThread = thread && !mailHeaders.some(([k]) => k === 'account') ? thread.account : null;
  // A reply's arguments are a thread id and prose: say who and what
  // from the thread it read, a sender only from a verified read.
  const summary = rowSummary(detail);
  const replyingTo = !headers.some(([k]) => k === 'to') && summary?.who;
  const title = doc ? 'Edit ' + (detail.document_name?.trim() || 'a document') : asEvent
    ? (args.title ?? detail.headline)
    : // A forward's own headline is its recipients (`to` is its only
      // header), so the forwarded subject, when the run read the thread,
      // goes first (review of #973).
      (isForward && thread?.subject ? forwardSubject(thread.subject) : null) ||
      detail.headline || summary?.subject || replySubject(thread?.subject);
  const invited = attendeesOf(args);
  const unshown = asEvent
    ? [...headers, ...other].filter(([k]) => !EVENT_CARD_KEYS.includes(k))
    : other.filter(shown)
        .filter(([k]) => !(doc && DOC_EDIT_KEYS.includes(k)))
        .filter(([k]) => !((forwarded || carried) && k === 'attachments'));
  // Every argument stays reachable (DraftView's guarantee), even when the
  // card gave it a rendering of its own, including the saved recipients.
  const exact = JSON.stringify(detail.args, null, 2);
  const approveLabel = kind === 'mail' ? 'Send'
    : asEvent ? (invited.length ? 'Add and send invites' : 'Add to calendar')
    : kind === 'doc' ? 'Apply the edit'
    : 'Approve';
  const pending = waiting(detail) && !read?.editing;
  const canEdit = pending && detail.kind !== 'publish' && (asEvent || detail.body != null);
  // A reply goes with the recipients this card showed, the thread's
  // or the ones the owner saved, and is held to them. A card that
  // showed neither cannot send it.
  const work = detail.work;
  const blanks = work?.blanks.filter(name => ['subject','body_markdown'].some(k => visibleBlank(name).test(args[k] ?? ''))) ?? [];
  const extras = work ? [...new Set([...work.outside, ...[...(read?.to ?? []), ...(read?.cc ?? [])]
    .map(a => a.trim().toLowerCase()).filter(a => !work.allowed.includes(a))])] : [];
  const reached = read?.status === 'ok' ? [...read.to,...(read.cc ?? [])].map(a => a.trim().toLowerCase()) : null;
  const missing = work && reached && toolSuffix(tool) === 'mail_reply'
    ? work.allowed.filter(a => !reached.includes(a.toLowerCase())) : [];
  const unattached = (work?.located ?? []).filter(name => !carried?.some(file => file.name === name));
  let send = null;
  if (pending && mayRelease(tool,args,read) && !work?.request && !blanks.length && extras.every(a => accepted.includes(a))) {
    const request = approveRequest(tool,args,read);
    send = extras.length ? post(detail,'approve',{...JSON.parse(request.body ?? '{}'),accepted:extras}) : action(detail,'approve',request);
  }

  // A keyboard press can still ask why the button is unavailable.
  const sendRefusal = !pending || send ? null : work?.request ? 'Only Start can send this request.'
    : blanks.length ? 'Fill the blank ' + blanks[0] + ' before sending.'
    : extras.some(a => !accepted.includes(a)) ? 'Accept each extra address before sending.'
    : recipientReview(args, read).warning ?? (
    read?.status === 'error'
      ? 'Who this reply goes to could not be read, so it cannot be sent. Try again on the card.'
      : 'Who this reply goes to has not been read yet, so it cannot be sent.'
  );

  return {
    blanks, extras, missing, unattached, warning, warningText, kind, asEvent, args, mailHeaders, restHeaders, replyAll, failWhy, readThread,
    answered, otherSources, fromThread, replyingTo, isForward, forwarded, carried, title, invited, doc,
    unshown, exact, approveLabel, canEdit, canDiscard: pending, send, sendRefusal,
    canAttach: pending && takesFiles(tool), unpinned: unpinnedFiles(tool, args),
    checkThread: toolSuffix(tool) === 'mail_reply' && !args.message_id && !!args.thread_id,
  };
}
