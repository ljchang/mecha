// Show the spelling we send for an owner edit. Leave invalid input
// intact for the server to reject, including an empty userinfo marker.
export function reviewAddress(card, fields) {
  const raw = fields.address ?? '';
  if (raw === card.edit.address || !/^https:\/\/[^/?#]+/i.test(raw)
    || /[\\\x00-\x1f\x7f-\x9f#]/.test(raw) || raw.slice(8).split(/[/?]/)[0].includes('@')) return raw;
  try { return new URL(raw).href; } catch { return raw; }
}

// Only an explicit owner edit sends fields. The reading, provenance and
// bindings always come from the proposal store.
// Unticking and reticking a read moves it to the end of the list. That is not
// an edit, and must not cost the reading the card showed.
export function watchEdit(card, fields) {
  const edit = { ...fields, tools: card.edit.tools.filter((t) => fields.tools.includes(t)) };
  if (edit.address) edit.address = reviewAddress(card, fields);
  else if (!card.edit.address) delete edit.address;
  return JSON.stringify(edit) === JSON.stringify(card.edit) ? null : edit;
}

export function watchDecision(card, fields, accepting, reason = '') {
  if (!card.pending || !card.edit || !card.id) throw new Error('Read the pending watch first.');
  const body = { read: true };
  if (!accepting) body.reason = reason.trim();
  else {
    const edit = watchEdit(card, fields);
    // Bind even an unchanged page acceptance to the exact fields displayed.
    if (edit || card.edit.address) body.edit = edit ?? card.edit;
  }
  return {
    url: `/api/proposals/proposedjobs/${encodeURIComponent(card.id)}/${accepting ? 'accept' : 'reject'}`,
    body,
  };
}
