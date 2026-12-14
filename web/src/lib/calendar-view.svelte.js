// The calendar page's place, for the life of the page: the week shown and
// the layers hidden, kept across tab switches. Not stored on the device —
// the page stores nothing (no-storage.mjs) — so a reload starts on this
// week with every layer shown.
export const calendarView = $state({ monday: null, hidden: {} });
