// Only an explicit owner edit sends fields. The reading, provenance and
// bindings always come from the proposal store.
// Unticking and reticking a read moves it to the end of the list. That is not
// an edit, and must not cost the reading the card showed.
export function watchEdit(card, fields) {
  const edit = { ...fields, tools: card.edit.tools.filter((t) => fields.tools.includes(t)) };
  return JSON.stringify(edit) === JSON.stringify(card.edit) ? null : edit;
}

export function watchDecision(card, fields, accepting, reason) {
  if (!card.pending || !card.edit || !card.id) throw new Error('Read the pending watch first.');
  const body = { read: true };
  if (!accepting) body.reason = reason.trim();
  else {
    const edit = watchEdit(card, fields);
    if (edit) body.edit = edit;
  }
  return {
    url: `/api/proposals/proposedjobs/${encodeURIComponent(card.id)}/${accepting ? 'accept' : 'reject'}`,
    body,
  };
}
