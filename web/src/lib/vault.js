// What Settings says about the vault. Its page is on an origin of its own,
// and this app shows nothing that is in it (docs/VAULT-DESIGN.md §3).

// The page's address, if it is one to open: https, with a port of its own,
// and not this app's origin.
export function vaultPage(vault, here) {
  let url;
  try {
    url = new URL(vault?.page);
  } catch {
    return null;
  }
  if (url.protocol !== 'https:' || !url.port || url.origin === here) return null;
  return url.origin;
}

export function vaultLine(vault) {
  if (!vault) return { text: '—' };
  if (vault.error) return { text: `needs looking at: ${vault.error}`, bad: true };
  if (!vault.page) return { text: 'running · no page set up' };
  return { text: 'passwords and sites · opens with your passkey' };
}
