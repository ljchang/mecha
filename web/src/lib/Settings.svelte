<script>
  import { apiFetch as fetch } from './api.js';
  import SettingsCharter from './SettingsCharter.svelte';
  import SettingsLearning from './SettingsLearning.svelte';
  import SettingsVoice from './SettingsVoice.svelte';
  import SettingsFeatures from './SettingsFeatures.svelte';
  import SettingsLock from './SettingsLock.svelte';
  import SettingsChats from './SettingsChats.svelte';
  import SettingsSkills from './SettingsSkills.svelte';
  import { skillsLine as skillsIndexLine } from './skills.js';
  import { startModeLine } from './start-mode.js';
  import SettingsImages from './SettingsImages.svelte';
  import SettingsLoras from './SettingsLoras.svelte';
  import SettingsGithub from './SettingsGithub.svelte';
  import SettingsCalendars from './SettingsCalendars.svelte';
  import SettingsVault from './SettingsVault.svelte';
  import { vaultLine as vaultIndexLine } from './vault.js';
  import { autolockLine } from './autolock.js';
  import { features } from './features.svelte.js';
  import { isShown, summary } from './features.js';
  import { indexLine } from './github-picker.js';

  // Settings is an index of features, not one long scroll: each row opens a
  // pane at `#settings/<pane>`, so the hash names where you are, reload
  // lands back there, and browser-back is the way out. The panes are
  // separate components for the same reason Review's are — the charter's
  // two-tap save and the voice pane's live microphone have no business
  // sharing a scope.
  let { initial = null, navigate, backTo } = $props();
  const PANES = ['charter', 'learning', 'skills', 'chats', 'calendars', 'voice', 'images', 'loras', 'lock', 'vault', 'github', 'features'];
  // Derived, never copied into state: App re-renders this with a new
  // `initial` on back/forward, and a `$state` snapshot would ignore it.
  const pane = $derived(PANES.includes(initial) ? initial : null);

  const TITLE = {
    charter: 'Charter',
    learning: 'Learning',
    skills: 'Skills',
    chats: 'Chats',
    calendars: 'Calendars',
    voice: 'Voice',
    images: 'Images',
    loras: 'LoRAs',
    lock: 'Lock',
    vault: 'Vault',
    github: 'GitHub',
    features: 'Features',
  };

  // Each pane reads its own data when opened. These are only the one-line
  // summaries the index rows show, re-read on every return so an edit made
  // inside a pane is not still showing its old count out here.
  let charter = $state(null);
  let charterErr = $state(null);
  let rules = $state(null);
  let rulesErr = $state(null);
  let voice = $state(null);
  let images = $state(null);
  let lock = $state(null);
  let chats = $state(null);
  let skills = $state(null);
  let github = $state(null);
  let vault = $state(null);
  let vaultAsked = $state(false);

  async function loadSummary() {
    try {
      const res = await fetch('/api/settings/charter');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      charter = await res.json();
      charterErr = charter.error ?? null;
    } catch (e) {
      charterErr = String(e?.message ?? e);
    }
    try {
      const res = await fetch('/api/settings/rules');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      rules = await res.json();
      rulesErr = null;
    } catch (e) {
      rules = null;
      rulesErr = String(e?.message ?? e);
    }
    try {
      const res = await fetch('/api/settings/voice');
      // A failed re-read is unknown, shown as a dash — never as "down", and
      // never as the previous answer left standing as though it were current.
      voice = res.ok ? await res.json() : null;
    } catch {
      voice = null;
    }
    try {
      const res = await fetch('/api/settings/images');
      images = res.ok ? await res.json() : null;
    } catch {
      images = null;
    }
    try {
      const res = await fetch('/api/settings/lock');
      lock = res.ok ? await res.json() : null;
    } catch {
      lock = null;
    }
    try {
      const res = await fetch('/api/settings/chats');
      chats = res.ok ? await res.json() : null;
    } catch {
      chats = null;
    }
    try {
      const res = await fetch('/api/settings/skills');
      skills = res.ok ? await res.json() : null;
    } catch {
      skills = null;
    }
    // Only while the feature shows: off, its route answers `feature_off`.
    if (isShown(features.rows, 'github')) {
      try {
        const res = await fetch('/api/github/picker');
        github = res.ok ? await res.json() : null;
      } catch {
        github = null;
      }
    }
  }

  // On its own: it asks another program, which may take its time, and no
  // other row waits for it.
  async function loadVault() {
    try {
      const res = await fetch('/api/settings/vault');
      vault = res.ok ? await res.json() : null;
    } catch {
      vault = null;
    }
    vaultAsked = true;
  }

  // Only `pane` is read synchronously, so this re-runs on a return to the
  // index and not on its own writes.
  $effect(() => {
    if (pane === null) {
      loadSummary();
      loadVault();
    }
  });

  // A summary is `{ text, bad }`. Unknown renders as a dash and never as a
  // zero: "nothing went wrong" and "nothing was read" are opposite findings,
  // and an index row is exactly where that distinction gets lost.
  const charterLine = $derived.by(() => {
    if (charterErr) return { text: `could not be read: ${charterErr}`, bad: true };
    if (charter === null) return { text: '—' };
    if (charter.parse_error)
      return { text: 'does not load — every run is starting with none', bad: true };
    const n = charter.lines?.length ?? 0;
    if (!n) return { text: 'not set — nothing rides in any prompt' };
    return {
      text: `${n} ${n === 1 ? 'priority' : 'priorities'}${charter.over_budget ? ' · over budget' : ''}`,
      bad: !!charter.over_budget,
    };
  });

  const learningLine = $derived.by(() => {
    if (rulesErr) return { text: `could not be read: ${rulesErr}`, bad: true };
    if (rules === null) return { text: '—' };
    const active = rules.filter((r) => r.active).length;
    const retired = rules.filter((r) => r.retired).length;
    if (!active && !retired) return { text: 'no rules yet' };
    return { text: `${active} active${retired ? ` · ${retired} retired` : ''}` };
  });

  const voiceLine = $derived.by(() => {
    if (voice === null) return { text: '—' };
    if (voice.offer_target === null) return { text: 'worker not reached ([voice] offer_target is empty)' };
    const worker = voice.worker_reachable ? 'worker up' : 'worker unreachable';
    if (voice.cloned === null || voice.cloned === undefined)
      return { text: `${worker} · cloning not configured`, bad: !voice.worker_reachable };
    if (voice.cloned_error) return { text: `${worker} · voices unreadable`, bad: true };
    // Unreadable voice locks empty the list on purpose (nothing locked may
    // be named): that is "could not tell", never "none" (review of #701).
    if (voice.locks_error) return { text: `${worker} · voice locks unreadable`, bad: true };
    const n = voice.cloned.length;
    return {
      text: `${worker} · ${n} cloned voice${n === 1 ? '' : 's'}`,
      bad: !voice.worker_reachable,
    };
  });

  // What a chat picture is drawn with, in a few words.
  const imagesLine = $derived.by(() => {
    const img = images?.image;
    if (!img) return { text: '—' };
    const model = img.model === 'turbo' ? 'Turbo' : 'Standard';
    return { text: `${model} · ${img.steps} steps · guidance ${img.cfg} · about ${img.estimate_secs} s` };
  });

  const lockLine = $derived.by(() => {
    if (lock === null) return { text: '—' };
    if (lock.error) return { text: 'autolock unreadable — nothing unlocks', bad: true };
    return { text: `locks after ${autolockLine(lock.idle_minutes)} idle` };
  });

  const chatsLine = $derived({ text: startModeLine(chats), bad: !!chats?.error });

  // How many skills are installed, and whether a draft is waiting.
  const skillsLine = $derived(skillsIndexLine(skills));

  const vaultLine = $derived(vaultIndexLine(vault));

  // How many repositories the collector watches now, or why that is unknown.
  const githubLine = $derived(indexLine(github));

  const ICON = {
    // Ranked lines, shortening: the charter's order is its rank.
    charter: 'M5 6h14M5 11h10M5 16h6',
    // A bulb: what the loop worked out and now carries in every prompt.
    learning: 'M9.5 18h5M10.5 21h3M12 3a6 6 0 00-3.5 10.9V16h7v-2.1A6 6 0 0012 3z',
    // An open book: procedures written down, read when one fits.
    skills: 'M12 7v13M12 7C10 5.5 7 5 4 5v13c3 0 6 .5 8 2M12 7c2-1.5 5-2 8-2v13c-3 0-6 .5-8 2',
    // A speech bubble.
    chats: 'M5 5h14v10H10l-5 4z',
    // A month's page: a frame, its binding, and a rule under the header.
    calendars: 'M5 6h14v14H5zM5 10h14M9 4v4M15 4v4',
    // A waveform.
    voice: 'M4 10v4M8 6.5v11M12 9v6M16 4.5v15M20 10v4',
    // A framed picture: a sun over a hill.
    images: 'M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4M15.5 9.5h.01',
    // Stacked layers: what a LoRA adds over the model.
    loras: 'M12 4l8 4-8 4-8-4zM4 12l8 4 8-4M4 16l8 4 8-4',
    // A padlock: the library's, which Personas share.
    lock: 'M7 11V7a5 5 0 0110 0v4M5 11h14v10H5z',
    // A safe: a door with its dial, on two feet.
    vault: 'M4 5h16v13H4zM12 8.5a3 3 0 100 6 3 3 0 000-6M12 11.5h.01M7 18v2M17 18v2',
    // A branch: one line forking off another and joining back.
    github: 'M7 4v16M7 8a5 5 0 005 5h3M17 13a2 2 0 110-4 2 2 0 010 4zM7 20a2 2 0 110-4',
    // Switches.
    features: 'M4 7h9M17 7h3M4 17h3M11 17h9M15 5v4M9 15v4',
  };

  // Every feature, off ones included — the one place a hidden feature is
  // still found, so it is always here.
  const featuresLine = $derived.by(() => {
    if (features.error) return { text: `could not be read: ${features.error}`, bad: true };
    return summary(features.body) ?? { text: '—' };
  });

  // Voice's pane follows the feature, as its tab would.
  const rows = $derived(
    [
      { pane: 'charter', name: 'Charter', line: charterLine },
      { pane: 'learning', name: 'Learning', line: learningLine },
      { pane: 'skills', name: 'Skills', line: skillsLine },
      { pane: 'chats', name: 'Chats', line: chatsLine },
      // The Calendar tab's, and it comes with mail.
      isShown(features.rows, 'mail') && {
        pane: 'calendars',
        name: 'Calendars',
        line: { text: 'which calendars the Calendar tab includes' },
      },
      isShown(features.rows, 'voice') && { pane: 'voice', name: 'Voice', line: voiceLine },
      isShown(features.rows, 'image') && { pane: 'images', name: 'Images', line: imagesLine },
      // Pictures' and clips' LoRAs: shown with either feature on, each
      // section inside with its own; locked, so the index says no more.
      (isShown(features.rows, 'image') || isShown(features.rows, 'video')) && {
        pane: 'loras',
        name: 'LoRAs',
        line: { text: 'your own, for pictures and clips · behind the lock' },
      },
      // The lock guards two tabs; with both off it guards nothing to see.
      (isShown(features.rows, 'personas') || isShown(features.rows, 'library')) && {
        pane: 'lock',
        name: 'Lock',
        line: lockLine,
      },
      // Not where it is known not to be installed: root's installer places
      // it, not this app. One that could not be asked about is a dash.
      (vault ? vault.installed : vaultAsked) && { pane: 'vault', name: 'Vault', line: vaultLine },
      isShown(features.rows, 'github') && { pane: 'github', name: 'GitHub', line: githubLine },
      { pane: 'features', name: 'Features', line: featuresLine },
    ].filter(Boolean),
  );
</script>

{#if pane === null}
  <header>
    <div class="kicker">Settings</div>
  </header>
  <main>
    <div class="index">
      {#each rows as r}
        <button class="row" onclick={() => navigate(`settings/${r.pane}`)}>
          <svg
            class="glyph"
            viewBox="0 0 24 24"
            width="19"
            height="19"
            fill="none"
            stroke="currentColor"
            stroke-width="1.7"
            stroke-linecap="round"
            stroke-linejoin="round"><path d={ICON[r.pane]} /></svg
          >
          <span class="rowtext">
            <span class="name">{r.name}</span>
            <span class="status" class:bad={r.line.bad}>{r.line.text}</span>
          </span>
          <svg
            class="chev"
            viewBox="0 0 24 24"
            width="16"
            height="16"
            fill="none"
            stroke="currentColor"
            stroke-width="1.8"
            stroke-linecap="round"
            stroke-linejoin="round"><path d="M9 6l6 6-6 6" /></svg
          >
        </button>
      {/each}
    </div>
  </main>
{:else}
  <header class="detail">
    <button class="backbtn" onclick={() => backTo('settings')} aria-label="back to settings">
      <svg
        viewBox="0 0 24 24"
        width="18"
        height="18"
        fill="none"
        stroke="currentColor"
        stroke-width="1.8"
        stroke-linecap="round"
        stroke-linejoin="round"><path d="M15 6l-6 6 6 6" /></svg
      >
    </button>
    <span class="title">{TITLE[pane]}</span>
  </header>
  <main>
    {#if pane === 'charter'}
      <SettingsCharter />
    {:else if pane === 'learning'}
      <SettingsLearning />
    {:else if pane === 'features'}
      <SettingsFeatures />
    {:else if pane === 'skills'}
      <SettingsSkills />
    {:else if pane === 'chats'}
      <SettingsChats />
    {:else if pane === 'lock'}
      <SettingsLock />
    {:else if pane === 'images'}
      <SettingsImages />
    {:else if pane === 'loras'}
      <SettingsLoras />
    {:else if pane === 'vault'}
      <SettingsVault />
    {:else if pane === 'github'}
      <SettingsGithub />
    {:else if pane === 'calendars'}
      <SettingsCalendars />
    {:else}
      <SettingsVoice />
    {/if}
  </main>
{/if}

<style>
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    /* Room for the shell's gear, which floats in this corner on every view. */
    padding: 22px var(--gutter-gear) 12px var(--gutter);
  }
  /* Both header states sit on the same 24px row. */
  header .kicker {
    line-height: 24px;
  }
  /* A 44px tap target that occupies a 24px row, the same trick Chat's
     menu button uses so a touch-sized control does not inflate the header. */
  .backbtn {
    display: flex;
    align-items: center;
    justify-content: center;
    min-width: 44px;
    min-height: 44px;
    margin: -10px 4px -10px -12px;
    background: none;
    border: none;
    color: var(--text-muted);
    cursor: pointer;
    padding: 0;
  }
  .backbtn:hover {
    color: var(--accent-400);
  }
  .title {
    font-size: 15px;
    font-weight: 500;
  }
  main {
    flex: 1;
    overflow-y: auto;
    padding: 0 var(--gutter) 24px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  /* The index: one grouped list, hairline-separated. A row is a title, what
     is actually in there, and a chevron — nothing on this screen is a
     control, so nothing on it should look like one. */
  .index {
    display: flex;
    flex-direction: column;
    background: var(--bg);
    border: 1px solid var(--accent-900);
    border-radius: var(--radius);
    overflow: hidden;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    min-height: 62px;
    padding: 12px 14px;
    background: none;
    border: none;
    border-top: 1px solid var(--accent-900);
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .row:first-child {
    border-top: none;
  }
  .row:hover {
    background: var(--surface);
  }
  .glyph {
    flex: none;
    color: var(--accent-400);
  }
  .rowtext {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
    flex: 1;
  }
  .name {
    font-size: 14px;
  }
  .status {
    font-size: 12px;
    line-height: 1.35;
    color: var(--text-muted);
  }
  .status.bad {
    color: var(--hazard);
  }
  .chev {
    flex: none;
    color: var(--accent-700);
  }
</style>
