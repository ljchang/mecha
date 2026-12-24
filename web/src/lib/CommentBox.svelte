<script>
  let { value, edit, send, disabled, action, focus = false } = $props();
  function onOpen(node) { if (focus) node.focus({ preventScroll: true }); }
</script>

<textarea use:onOpen aria-label="Comment" rows="2" {value} {disabled}
  placeholder={action === 'plan' ? 'Tell mecha what to change' : undefined}
  oninput={(e) => edit(e.currentTarget.value)}
  onkeydown={(e) => {
    if ((action === 'steer' || action === 'plan') && e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      if (!e.repeat && value.trim()) send();
    }
  }}></textarea>

<style>
  textarea { display: block; margin-top: 8px; font: inherit; box-sizing: border-box; width: 100%; padding: 9px; border: 1px solid var(--accent-700); border-radius: 8px; background: var(--bg); color: var(--text); resize: vertical; }
  textarea:focus { outline: 2px solid var(--accent-400); }
  @media(max-width: 1199px) { textarea { font-size: 16px; } }
</style>
