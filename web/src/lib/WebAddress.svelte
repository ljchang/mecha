<script>
  let { address } = $props();
  const parts = $derived(/^(https:\/\/)([^/?#]+)(.*)$/i.exec(address));
</script>

<bdi>{#if parts}{parts[1]}<b>{parts[2]}</b>{parts[3]}{:else}{address}{/if}</bdi>
{#if address.includes('?')}
  <span>This address carries extra text after the ?; make sure none of it is about you.</span>
{/if}

<style>
  bdi, span { display: block; overflow-wrap: anywhere; }
  bdi { font: 12px/1.55 var(--mono); }
  b { color: var(--accent-400); font-weight: bold; }
  span { color: var(--hazard); }
</style>
