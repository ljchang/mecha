// The calendar page's place, for the life of the page: the day it is on and
// the view around it (day, week or month), kept across tab switches, and
// the owner's choices about calendars. The choices
// are the server's (`calendar-choices.json`) and are taken from the first
// answer that carries them (`adopted`); after that the page's own taps lead
// and each is sent back. Nothing is stored on the device (no-storage.mjs).
// `view` is null until the owner picks one: the page then opens on the week
// on a wide screen and the day on a phone.
export const calendarView = $state({ day: null, view: null, hidden: {}, excluded: {}, adopted: false });
