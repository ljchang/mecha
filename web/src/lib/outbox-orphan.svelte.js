// A held send that failed after its Outbox was left (the leave commits it,
// and the request answers into a page that is gone). Reactive, so an Outbox
// mounted while that request was still in flight hears the failure when it
// lands — a plain object was read once at mount and missed it (found in
// review of #932).
export const orphaned = $state({ unsent: null });
