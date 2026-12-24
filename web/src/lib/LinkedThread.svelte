<script>
  import { onMount } from 'svelte';
  import { apiFetch } from './api.js';
  import { parseThread } from './mail-thread.js';
  import MailBody from './MailBody.svelte';
  import WorkRow from './WorkRow.svelte';

  let { pointer, phone } = $props();
  let row = $state(null);
  let text = $state('');
  let error = $state('');
  const messages = $derived(text && parseThread(text)?.messages);
  onMount(async () => {
    try {
      const [account, thread] = JSON.parse(decodeURIComponent(pointer));
      if (!account || !thread) throw new Error('Missing thread.');
      const res = await apiFetch('/api/mail/read?' + new URLSearchParams({thread, account}));
      if (!res.ok) throw new Error(await res.text());
      text = await res.text();
      row = {account, thread_id:thread};
    } catch(e) { error = e.message; }
  });
</script>

<section>
  <a href="#mail">Mail</a>
  <div class="thread">
    {#if error}<p role="alert">{error}</p>
    {:else if !row}Reading thread…
    {:else if messages?.length}
      {#each messages as message}
        <article>
          <strong>{message.subject ?? ''}</strong>
          <p>{message.meta}</p>
          <MailBody text={message.body} />
        </article>
      {/each}
    {:else}<article>{text}</article>{/if}
  </div>
  {#if row}<WorkRow {row} {phone} />{/if}
</section>

<style>
  section { display:flex; flex:1; flex-direction:column; min-height:0; min-width:0; }
  .thread { flex:1; overflow:auto; overflow-wrap:anywhere; }
  a, article { display:block; padding:16px; max-width:800px; margin:auto; }
  article { border-left:3px solid var(--accent-700); margin-bottom:18px; }
</style>
