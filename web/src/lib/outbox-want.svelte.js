// The one outbox card another page asked for: the calendar's pending layer
// sets `id` and goes to the outbox, which opens that card once its list has
// loaded and clears this. A card that is no longer waiting is not opened.
export const outboxWant = $state({ id: null });
