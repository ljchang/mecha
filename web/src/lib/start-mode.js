// The setting a chat the owner starts is given, as Settings words it. The
// modes and their meaning are the chat chip's (`Chat.svelte`); the server
// holds the choice (`GET /api/settings/chats`).
export const START_MODES = [
  {
    mode: 'read_only',
    name: 'Read-only',
    what: 'It can read and search. Anything that writes is refused, and a send is staged in the outbox.',
  },
  {
    mode: 'ask',
    name: 'Ask',
    what: 'It can act, and shows you a card before anything that writes. The card waits for you.',
  },
  {
    mode: 'allow',
    name: 'Allow',
    what: 'It acts without cards. A send is still staged in the outbox for you to release.',
  },
];

// The one line the Settings index shows. Unknown is a dash, and a choice
// that could not be read is said as what happens because of it.
export function startModeLine(chats) {
  if (!chats) return '—';
  if (chats.error || !chats.new_chat_mode) return 'unreadable, so a new chat starts read-only';
  const m = START_MODES.find((m) => m.mode === chats.new_chat_mode);
  return m ? `a new chat starts in ${m.name.toLowerCase()}` : '—';
}
