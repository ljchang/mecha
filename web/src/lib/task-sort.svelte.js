// To do's sort, for the life of the page: due date by default (owner's
// ruling, 2026-12-01), and kept across tab switches. Not stored on the
// device — the page stores nothing (no-storage.mjs) — so a reload starts on
// due date again; the dragged order itself lives in the graph and is one
// click away under "My order".
export const taskSort = $state({ by: 'due' });
