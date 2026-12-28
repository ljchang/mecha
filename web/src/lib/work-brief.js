export function runHref(p) {
  return '#autopilot/' + (p.run ? 'run/' + encodeURIComponent(p.run) : 'session/' + encodeURIComponent(p.session));
}

export function progressLabel(p) {
  if (p.state === 'person') return p.line || 'Waiting on ' + p.person + ' since ' + new Date(p.since).toLocaleString();
  return ({
    working:'Working', no_report:'No report was saved', draft_ready:'Draft ready', done:'Done', failed:'Failed', stopped:'Stopped',
    approve:'Waiting on you · approve', tell:'Waiting on you · answer', decide:'Waiting on you · decide', do:'Waiting on you · act',
  })[p.state] ?? 'Status unavailable';
}

export function threadHref(source) {
  if (source?.kind !== 'mail' || !source.account || !source.id) return null;
  return '#mail/thread/' + encodeURIComponent(JSON.stringify([source.account,source.id]));
}

export const kinds = {
  reply: ['Reply', 'reply_sent', 'your reply on this thread is sent'],
  new_message: ['New message', 'message_sent', 'your message is sent'],
  report: ['Report', 'report_saved', 'your report is saved'],
  decision: ['Decision', 'decision_recorded', 'your decision is recorded'],
};

export function parts(text, blanks) {
  return text.split(/(\{\{[a-zA-Z0-9_-]+\}\})/g).map((part, i) =>
    i % 2 ? blanks.find(b => b.name === part.slice(2, -2)) ?? part : part);
}

export function sourceOf(blank, people) {
  const source = blank.source;
  if (source.kind === 'owner') return 'you';
  if (source.kind === 'read') return 'mecha will look';
  if (source.kind === 'tool') return 'recorded result';
  const to = people.find(p => p.id === source.request_id)?.to;
  return (to?.display_name || to?.address || 'Someone') + '’s answer';
}

export function fill(brief, blank, value) {
  if (!value.trim() || blank.source.kind !== 'owner') return;
  const replace = s => s.replaceAll('{{' + blank.name + '}}', () => value);
  brief.preview.text = replace(brief.preview.text);
  if (brief.goes_to?.subject) brief.goes_to.subject = replace(brief.goes_to.subject);
  brief.preview.blanks = brief.preview.blanks.filter(b => b.name !== blank.name);
}

export function changeKind(brief, kind, thread) {
  brief.deliverable = kind;
  brief.done_when = { kind: kinds[kind][1], id: kind === 'reply' ? thread : kind };
  brief.goes_to = ['reply', 'new_message'].includes(kind)
    ? { addresses: brief.goes_to?.addresses ?? [{ address: '' }], subject: kind === 'reply' ? null : '' }
    : null;
}

export function removePerson(brief, i) {
  const [removed] = brief.people_to_ask.splice(i, 1);
  for (const blank of brief.preview.blanks) {
    if (blank.source.request_id === removed.id) blank.source = { kind: 'owner' };
  }
}
