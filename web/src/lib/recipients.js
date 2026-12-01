// A recipient field's text logic, kept out of the component so plain node can
// test it (test/recipients.mjs).
//
// The field holds **bare addresses, comma-separated** — never `Name <addr>`.
// That is not a style choice: the Outlook path splits `to` on commas and sends
// each piece verbatim as an address (`mecha-mail` `graph_mail::recipients`),
// so a display name like "Petrova, Nadia" would become two bogus recipients.
// Names are shown in the suggestion list, and remembered beside the field for
// the one place they help (the write prompt's greeting), never typed into it.

/**
 * The field as an address list for the wire: pieces trimmed, empty ones
 * dropped. A pick leaves `"a@x.org, "` so the next name can be typed, and
 * that trailing separator must not reach Gmail's raw `To:` header, which
 * writes the string verbatim (found in review of #931; the Outlook path
 * happened to filter empty pieces).
 */
export function addressList(value) {
  return String(value ?? '')
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean)
    .join(', ');
}

/** The comma-separated piece the caret is in: `{ start, end, text }`. */
export function tokenAt(value, caret = value.length) {
  const at = Math.max(0, Math.min(caret, value.length));
  const start = value.lastIndexOf(',', at - 1) + 1;
  const next = value.indexOf(',', at);
  const end = next === -1 ? value.length : next;
  return { start, end, text: value.slice(start, end).trim() };
}

/** Whether a token is worth asking the address book about. */
export function wantsLookup(text) {
  return text.length >= 2 && text.length <= 120;
}

/** Every address already in the field, lowercased. */
export function addressesIn(value) {
  return new Set(
    value
      .split(',')
      .map((s) => s.trim().toLowerCase())
      .filter((s) => s.includes('@')),
  );
}

/**
 * Put `email` where the token at `caret` was, followed by ", " so the next
 * name can be typed straight away. Returns `{ value, caret }`.
 */
export function pick(value, caret, email) {
  const { start, end } = tokenAt(value, caret);
  const before = value.slice(0, start).replace(/\s*$/, '');
  const after = value.slice(end).replace(/^,?\s*/, '');
  const lead = before ? `${before} ` : '';
  const head = `${lead}${email}, `;
  return { value: head + after, caret: head.length };
}

/** Suggestions minus those already in the field (one row per address). */
export function freshSuggestions(rows, value) {
  const have = addressesIn(value);
  const seen = new Set();
  const out = [];
  for (const r of Array.isArray(rows) ? rows : []) {
    const email = String(r?.email ?? '').toLowerCase();
    if (!email || have.has(email) || seen.has(email)) continue;
    seen.add(email);
    out.push({ name: String(r?.name ?? ''), email });
  }
  return out;
}

/**
 * The recipient line the write prompt sees: each address, with the name the
 * owner picked it by where one is known — so the draft can greet by name.
 * Context for the model only; the field itself keeps bare addresses.
 */
export function recipientLine(value, names) {
  return value
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean)
    .map((a) => {
      const n = names?.get?.(a.toLowerCase());
      return n && n.toLowerCase() !== a.toLowerCase() ? `${n} <${a}>` : a;
    })
    .join(', ');
}
