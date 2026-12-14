// The calendar page's place, for the life of the page: the week shown, kept
// across tab switches, and the owner's choices about calendars. The choices
// are the server's (`calendar-choices.json`) and are taken from the first
// answer that carries them (`adopted`); after that the page's own taps lead
// and each is sent back. Nothing is stored on the device (no-storage.mjs).
export const calendarView = $state({ monday: null, hidden: {}, excluded: {}, adopted: false });
