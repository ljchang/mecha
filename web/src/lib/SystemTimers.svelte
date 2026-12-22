<script>
  import { JOB_STATES, jobLine, jobState } from './background.js';
  // The machine's own systemd timers (the `mecha-*` units), under the
  // schedules the owner set up. `jobs` is that section of `/api/background`,
  // or null before the feed has answered.
  let { jobs = null, now = Date.now() } = $props();
</script>

<section class="timers" aria-label="System timers">
  <h2>System timers</h2>
  <p class="lede">Timers this machine runs for mecha itself, apart from the schedules above.</p>
  {#if jobs === null}
    <div class="note">reading the timers…</div>
  {:else if jobs.unavailable}
    <div class="note">{jobs.unavailable}</div>
  {:else if jobs.error}
    <div class="err">the timers could not be read: {jobs.error}</div>
  {:else if jobs.rows}
    {#if !jobs.rows.length}<div class="note">no mecha-* timers are installed on this machine.</div>{/if}
    {#each jobs.rows as j (j.timer)}
      <div class="job" class:hazard={['failed', 'unknown'].includes(jobState(j.state))}>
        <span class="dot {JOB_STATES[jobState(j.state)].cls}"></span>{jobLine(j, now)}
      </div>
    {/each}
  {/if}
</section>

<style>
  .timers { display: flex; flex-direction: column; gap: 8px; margin-top: 26px; }
  h2 { font-size: 13px; font-weight: 600; color: var(--text-muted); margin: 0; }
  .lede { margin: 0; font-size: 13px; color: var(--text-muted); line-height: 1.5; }
  .job { font-family: var(--mono); font-size: 11px; color: var(--text-muted); line-height: 1.5; display: flex; gap: 8px; align-items: baseline; overflow-wrap: anywhere; }
  .job.hazard { color: var(--hazard); }
  .dot { flex-shrink: 0; width: 7px; height: 7px; border-radius: 50%; background: var(--accent-900); transform: translateY(-1px); }
  .dot.agent { background: var(--accent-400); }
  .dot.ready { background: var(--accent-700); }
  .dot.broke { background: var(--hazard); }
  .note { font-family: var(--mono); font-size: 11px; color: var(--text-muted); line-height: 1.45; overflow-wrap: anywhere; }
  .err { color: var(--hazard); font-size: 12.5px; line-height: 1.45; overflow-wrap: anywhere; }
</style>
