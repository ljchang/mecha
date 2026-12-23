<script>
  import { apiFetch as fetch } from './api.js';
  import { vaultPage } from './vault.js';

  // A way in to the vault's own page, and nothing that is in it: that page
  // is on an origin of its own so that this app can neither read what is
  // typed there nor stand in for it (docs/VAULT-DESIGN.md §3).
  let vault = $state(null);
  let error = $state(null);
  const page = $derived(vaultPage(vault, location.origin));

  async function load() {
    try {
      const res = await fetch('/api/settings/vault');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      vault = await res.json();
      error = null;
    } catch (e) {
      error = String(e?.message ?? e);
    }
  }
  load();
</script>

<section class="card">
  <p>
    The vault keeps the passwords and keys mecha uses for you. mecha never sees them, and neither
    does this app: the vault has a page of its own, which opens with your passkey.
  </p>
  {#if error}
    <p class="bad">Could not ask about the vault: {error}</p>
  {:else if vault === null}
    <p class="quiet">Asking the vault…</p>
  {:else if !vault.installed}
    <p class="quiet">The vault is not installed on this machine.</p>
  {:else if vault.error}
    <p class="bad">The vault needs looking at: {vault.error}</p>
  {:else if page}
    <!-- A tab of its own, so this app is still here to come back to, and
         `noopener`, so neither page can reach the other. -->
    <a class="open" href={page} target="_blank" rel="noopener noreferrer">
      Open the vault
      <svg
        viewBox="0 0 24 24"
        width="16"
        height="16"
        fill="none"
        stroke="currentColor"
        stroke-width="1.8"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"><path d="M14 5h5v5M19 5l-8 8M17 14v5H5V7h5" /></svg
      >
      <span class="sr">(opens in a new tab)</span>
    </a>
    <p class="mono addr">{page}</p>
    <p class="quiet">
      Check that address before you type a password there. A new device is set up with a code from
      one that already is, or from <span class="mono">sudo mecha-vault passkey invite</span>.
    </p>
  {:else}
    <p class="quiet">
      The vault is running and has no page. Its installer's <span class="mono">--page</span> gives it
      one.
    </p>
  {/if}
</section>

<style>
  section {
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  p {
    margin: 0;
    font-size: 14px;
    line-height: 1.5;
  }
  .quiet {
    font-size: 12px;
    color: var(--text-muted);
  }
  .bad {
    font-size: 13px;
    color: var(--hazard);
  }
  .mono {
    font-size: 12px;
    overflow-wrap: anywhere;
  }
  .open {
    align-self: flex-start;
    display: inline-flex;
    align-items: center;
    gap: 8px;
    min-height: 44px;
    padding: 0 18px;
    border-radius: var(--radius);
    background: var(--accent-400);
    color: var(--void);
    font-size: 14px;
    font-weight: 500;
  }
  .open:hover {
    background: var(--accent-300);
    color: var(--void);
  }
  .open:focus-visible {
    outline: 2px solid var(--accent-300);
    outline-offset: 2px;
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
</style>
