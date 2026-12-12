<script>
  // One message's pictures and attachments, under its body. The pictures
  // come from the owner's own mailbox through this server (`mail-files.js`),
  // so they are shown without asking; a file opens in the page's viewer.
  import { apiFetch as fetch } from './api.js';
  import FileViewer from './FileViewer.svelte';
  import { threadFiles, messageFiles } from './mail-files.js';
  import { sizeLabel } from './outbox-view.js';

  let { account, thread, index } = $props();

  let listing = $state(null);
  let failed = $state('');
  let viewing = $state(null);
  let broken = $state({});

  $effect(() => {
    const [a, t] = [account, thread];
    listing = null;
    failed = '';
    broken = {};
    if (!a || !t) return;
    threadFiles(fetch, a, t).then(
      (got) => {
        if (a === account && t === thread) listing = got;
      },
      (e) => {
        if (a === account && t === thread) failed = e?.message || 'unreadable';
      },
    );
  });

  const mine = $derived(messageFiles(listing, index, account, thread));
</script>

{#if failed && index === 0}
  <p class="filesnote">This thread's attachments could not be listed: {failed}.</p>
{/if}
{#if mine.pictures.length}
  <div class="pictures">
    {#each mine.pictures as p (p.url)}
      {#if broken[p.url]}
        <span class="lost">{p.name} did not load</span>
      {:else}
        <button class="thumb" type="button" aria-label={`Open ${p.name}`} onclick={() => (viewing = { url: p.url, name: p.name, view: 'image' })}>
          <img src={p.url} alt={p.name} loading="lazy" onerror={() => (broken = { ...broken, [p.url]: true })} />
        </button>
      {/if}
    {/each}
    {#if mine.more}<span class="lost">and {mine.more} more</span>{/if}
  </div>
{/if}
{#if mine.files.length}
  <ul class="files">
    {#each mine.files as f (f.number)}
      <li>
        {#if f.url && f.view}
          <button class="file" type="button" onclick={() => (viewing = { url: f.url, name: f.name, view: f.view })}>{f.name}</button>
        {:else if f.url}
          <a class="file" href={f.url} download={f.name}>{f.name}</a>
        {:else}
          <span>{f.name}</span>
        {/if}
        <span class="meta">{f.size === null ? '' : sizeLabel(f.size)}{f.kind === 'link' ? ' a link to a file kept elsewhere' : f.kind === 'unknown' ? ' a kind that cannot be fetched' : ''}</span>
        {#if f.url && f.view}<a class="dl" href={f.url} download={f.name}>Download</a>{/if}
      </li>
    {/each}
  </ul>
{/if}

{#if viewing}
  <!-- Keyed: another file is another viewer, never this one re-labelled. -->
  {#key viewing.url}
    <FileViewer url={viewing.url} name={viewing.name} view={viewing.view} onclose={() => (viewing = null)} />
  {/key}
{/if}

<style>
  .pictures {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin: 10px 0 4px;
    align-items: flex-start;
  }
  .thumb {
    padding: 0;
    border: 1px solid var(--accent-900);
    border-radius: 6px;
    background: #fff;
    cursor: zoom-in;
    overflow: hidden;
    line-height: 0;
  }
  .thumb:hover {
    border-color: var(--accent-400);
  }
  .thumb img {
    display: block;
    max-width: min(320px, 100%);
    max-height: 240px;
    width: auto;
    height: auto;
  }
  .files {
    list-style: none;
    margin: 8px 0 2px;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-family: var(--mono);
    font-size: 12px;
  }
  .files li {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: baseline;
  }
  .file {
    padding: 0;
    border: 0;
    background: none;
    font: inherit;
    color: var(--accent-400);
    cursor: pointer;
    text-align: left;
    text-decoration: none;
    overflow-wrap: anywhere;
  }
  .file:hover,
  .dl:hover {
    text-decoration: underline;
  }
  .meta,
  .lost,
  .filesnote {
    opacity: 0.7;
    font-family: var(--mono);
    font-size: 11px;
  }
  .dl {
    color: var(--accent-400);
    text-decoration: none;
    font-size: 11px;
  }
</style>
