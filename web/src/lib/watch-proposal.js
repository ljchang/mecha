// Only an explicit owner edit sends fields. The reading, provenance and
// bindings always come from the proposal store.
export function watchDecision(card, fields, accepting, reason) {
  if (!card.pending || !card.edit || !card.id) throw new Error('Read the pending watch first.');
  const body = { read: true };
  if (!accepting) body.reason = reason.trim();
  else if (JSON.stringify(fields) !== JSON.stringify(card.edit)) body.edit = fields;
  return {
    url: `/api/proposals/proposedjobs/${encodeURIComponent(card.id)}/${accepting ? 'accept' : 'reject'}`,
    body,
  };
}
