# Which document holds what

This project keeps several kinds of writing, and they have different jobs.
Putting something in the wrong one is how a document becomes too long to
trust — the handoff reached 1,965 lines mostly by absorbing material that
belonged in three other places.

## The map

| Document | Holds | Tense | Grows? |
|---|---|---|---|
| [`README.md`](../README.md) | The front door: what mecha is, how to run it | present | slowly |
| [`CLAUDE.md`](../CLAUDE.md) | The cross-cutting invariants any session may need on any run — the expensive file, loaded into every agent's context | present | slowly |
| [`ARCHITECTURE.md`](ARCHITECTURE.md) | The per-subsystem invariants and the incident behind each — read a section before changing that subsystem | present | with subsystems |
| [`AGENTS.md`](../AGENTS.md) | Orientation for an AI agent working here; points at CLAUDE.md rather than restating it | present | rarely |
| [`CONTRIBUTING.md`](../CONTRIBUTING.md) | Build, test, review expectations | present | rarely |
| [`SECURITY.md`](../SECURITY.md) | Reporting a vulnerability; the threat model and accepted limitations | present | rarely |
| [`OPERATIONS.md`](OPERATIONS.md) | This deployment's specifics — hosts, keys, mailboxes, timers. **Gitignored**; the transferable lesson goes in `HISTORY.md` instead | present | with the machines |
| `MAIL-CORPUS-RESEARCH.md` | What a year of the user's own mail measured. **Gitignored** for the same reason as `OPERATIONS.md`: no correspondence, but aggregates of one mailbox are still its owner's. The decisions it produced are in `MAIL-UX-DESIGN.md` without the figures | past | once |
| [`HANDOFF.md`](HANDOFF.md) | Current state and **only the open work** | present | **only with open work — completed items leave** |
| [`HISTORY.md`](HISTORY.md) | What shipped and when; what was learned the hard way | past | append-only |
| [`TRIFECTA.md`](TRIFECTA.md) | The ways a session assembles the lethal trifecta, which mechanism owns each, and every opt-in switch with its cost. Read before loosening anything | present | rarely |
| [`EGRESS-DESIGN.md`](EGRESS-DESIGN.md) | Why the third leg is a class rather than a bool, and which control owns each class. `TRIFECTA.md` channel 2b is its map entry | present | once |
| [`LLAMA-SERVER.md`](LLAMA-SERVER.md) | The local model server: slot geometry, the KV arithmetic, the measured `-np` table, and what each flag cost to learn | present | with the server |
| `*-RESEARCH.md` | One question, researched once, with evidence and a date. One exception: `APPLE-CONTAINER-RESEARCH.md`'s §1 release row and §8 measured blocks are the reference for Apple's `container` itself, and are edited, each reading with its date, when a later `container` changes them | past | one per question |
| `*-DESIGN.md` | One thing, designed before it is built — the decisions, and what is deliberately not in scope | present, then past | one per thing |
| [`LEARNING-AUTONOMY-DESIGN.md`](LEARNING-AUTONOMY-DESIGN.md) | Why learning is ungated in every domain, what replaces the gate, and the cost of that in `behavior`. Read §3 before loosening anything further | present | once |
| [`GOAL-SYSTEM-DESIGN.md`](GOAL-SYSTEM-DESIGN.md) | The goal representation, the signed error signal it produces, and its three consumers. Read §7 before letting any disposition stand in for a structural check | present | once |
| [`CHANGELOG.md`](../CHANGELOG.md) | User-visible changes per release | past | append-only |
| [`website/docs/`](../website/docs) | User-facing documentation for the published site | present | with features |

## The index

Every research and design document, and the one question each answers. The
pattern rows above say what *kind* of thing these are; this says which one to
open. **Status is deliberately not repeated here** — each document carries its
own, and a second copy is how two documents start disagreeing about whether
something shipped.

### `*-RESEARCH.md` — one question, researched once

| Document | The question it went and answered |
|---|---|
| [`AGENT-MEMORY-SYSTEMS-RESEARCH.md`](AGENT-MEMORY-SYSTEMS-RESEARCH.md) | Agent-memory systems for SQLite evidence retrieval and concept learning; Anthropic memory-component review and reuse priorities (2026-11-04, updated 2026-11-08) |
| [`APPLE-CONTAINER-RESEARCH.md`](APPLE-CONTAINER-RESEARCH.md) | Whether Apple's `container` (a Linux VM per container) is a better or a second macOS confinement for code mode's monty worker beside Seatbelt, what fits `monty-pool`'s launcher contract, whether `sandbox-exec` is deprecated, and what to measure on a Mac (2026-10-30, measurements added 2026-12-15 to 2026-12-18). Now also the reference for `container` that the open browser on a Mac rests on (`BROWSER-DESIGN.md` §12). |
| [`APPRAISAL-RESEARCH.md`](APPRAISAL-RESEARCH.md) | Why the appraisal label is still degenerate a week after it shipped, what the live corpus actually holds, and what appraisal theory and the harness literature say to change first |
| [`APPRAISAL-INVENTORY-RESEARCH.md`](APPRAISAL-INVENTORY-RESEARCH.md) | What appraisal-related functionality exists across mecha and its sibling repos, what reads each signal, which owner verdicts go unread, the full measured record, every interpretive model pass, the context supply, the local-model budget, and counterfactual policy evaluation (2026-09-24); §11 lists the run endings no appraiser sees (2026-12-17) |
| [`ARMED-READING-RESEARCH.md`](ARMED-READING-RESEARCH.md) | What an armed conversation can still read, which refusals protect something, and how to open a search result without a destination |
| [`AUDIT-RESEARCH.md`](AUDIT-RESEARCH.md) | Where the harness was weakest on 2026-09-02, what was fixed that day, and what to build next — ranked |
| [`BENCHMARK-RESEARCH.md`](BENCHMARK-RESEARCH.md) | How to measure this harness against public agent benchmarks, and what separates harness from model |
| [`CANVAS-RESEARCH.md`](CANVAS-RESEARCH.md) | Can mecha reach Canvas LMS — and what the university's token policy makes impossible |
| [`CLASSIFIER-RESEARCH.md`](CLASSIFIER-RESEARCH.md) | Whether a learned classifier (a detector, a monitor, Jev or Laya) can decide when the interlock's restriction is unnecessary — and the roles it may and may not play |
| [`CLOUD-HOSTING-RESEARCH.md`](CLOUD-HOSTING-RESEARCH.md) | What it would cost to run the model somewhere other than this box |
| [`CODE-MODE-RESEARCH.md`](CODE-MODE-RESEARCH.md) | Which embeddable interpreter should run the model's tool-calling programs, and what contract the model sees |
| [`CONTEXT-RESEARCH.md`](CONTEXT-RESEARCH.md) | What is actually established about context management, compaction and distractors |
| [`DOCS-RESEARCH.md`](DOCS-RESEARCH.md) | Which Google scope buys document access, and what each one costs in review |
| [`GRAPH-UX-RESEARCH.md`](GRAPH-UX-RESEARCH.md) | What user interfaces work for a personal knowledge graph, and which features are worth exposing |
| [`HARNESS-RESEARCH.md`](HARNESS-RESEARCH.md) | Where agent performance actually comes from — planning, the loop, or the tools |
| [`IMAGE-COMPILER-RESEARCH.md`](IMAGE-COMPILER-RESEARCH.md) | How a library of characters and scenes compiles a narrative into consistent generations, and what local runs measured |
| [`IMAGE-REGION-EDIT-RESEARCH.md`](IMAGE-REGION-EDIT-RESEARCH.md) | Whether Qwen-Image 2.1 can be told where to edit (a painted area, a box, a mask), which way keeps the rest of the picture, and what the Edit modal needs; §7, several coloured regions each with its own instruction |
| [`LEARNING-LOOP-RESEARCH.md`](LEARNING-LOOP-RESEARCH.md) | How the learning loop runs without the owner, what flowmail's two loops actually do, and how anyone would know it is improving |
| [`LEARNING-STORE-RESEARCH.md`](LEARNING-STORE-RESEARCH.md) | Where the learning store should live — files, a mecha-owned database, or the graph — and when that changes |
| [`LIVE-DASHBOARD-RESEARCH.md`](LIVE-DASHBOARD-RESEARCH.md) | How mecha should author a page attached to changing data and publish it on the factory — what Claude, OpenAI and the field ship, what a 27B model can author, and the dataset channel the trifecta argues for |
| `MAIL-CORPUS-RESEARCH.md` | What a year of this mailbox actually contains. **Gitignored** |
| [`MAIL-UX-RESEARCH.md`](MAIL-UX-RESEARCH.md) | What the field has converged on for agent-driven email |
| [`MEMORY-RESEARCH.md`](MEMORY-RESEARCH.md) | Whether agent memory should accumulate or be curated, and what the evidence says |
| [`MESSAGING-RESEARCH.md`](MESSAGING-RESEARCH.md) | How separate mecha sessions should message each other, and what travels with a message |
| [`PERSONA-MEMORY-TIMESCALES-RESEARCH.md`](PERSONA-MEMORY-TIMESCALES-RESEARCH.md) | What a persona's "fact" should be: lasting facts vs states vs episodes, whether memory should decay, and what the evidence says about each (2026-10-02) |
| [`POLL-RESEARCH.md`](POLL-RESEARCH.md) | What polling products ship, and which parts are worth copying |
| [`POST-TRAINING-RESEARCH.md`](POST-TRAINING-RESEARCH.md) | Whether and how to post-train the local model (SFT, RL) to work better in this harness, what the run corpus says to fix first, and what the box can train (2026-10-30) |
| [`PRIOR-ART-RESEARCH.md`](PRIOR-ART-RESEARCH.md) | What openclaw, codex and the other harnesses do that this one does not |
| [`PUBLIC-SURFACE-RESEARCH.md`](PUBLIC-SURFACE-RESEARCH.md) | How an agent should meet the world: artifacts, reports, a booking page |
| [`REMOTE-SURFACE-RESEARCH.md`](REMOTE-SURFACE-RESEARCH.md) | Once voice is a browser page, is Slack still the right remote surface |
| [`RLM-RESEARCH.md`](RLM-RESEARCH.md) | What recursive language models and the harnesses built on them offer mecha, and which parts the security model can take (2026-10-30) |
| [`SANDBOX-RESEARCH.md`](SANDBOX-RESEARCH.md) | Which confinement backend to use, and what each one cannot close |
| [`SELF-IMPROVEMENT-RESEARCH.md`](SELF-IMPROVEMENT-RESEARCH.md) | Whether a harness can measure and improve itself, and where that goes wrong |
| [`SKILLS-RESEARCH.md`](SKILLS-RESEARCH.md) | What the Agent Skills standard is, and what published skills measured as carrying |
| [`SLACK-RESEARCH.md`](SLACK-RESEARCH.md) | How mecha should be driven from Slack, and which trust tiers that needs |
| [`SLIDES-RESEARCH.md`](SLIDES-RESEARCH.md) | What a presentation integration would have to reach, per platform |
| [`TASK-RESEARCH.md`](TASK-RESEARCH.md) | What a day of real use said about delegation and the task tier |
| [`TUI-RESEARCH.md`](TUI-RESEARCH.md) | What the good agent TUIs do that this one does not |
| [`VERIFICATION-RESEARCH.md`](VERIFICATION-RESEARCH.md) | What verification loops other agents run, and what mecha has instead |
| [`VOICE-APPROVAL-RESEARCH.md`](VOICE-APPROVAL-RESEARCH.md) | Why the first real spoken yes to a draft fell through (2026-09-13), what fixes the door that exists, and how approvals for everything else would be staged |
| [`VOICE-RESEARCH.md`](VOICE-RESEARCH.md) | How the owner talks to mecha out loud, and from where |

### `*-DESIGN.md` — one thing, decided before it was built

| Document | What it decides |
|---|---|
| [`APPRAISAL-WIRING-DESIGN.md`](APPRAISAL-WIRING-DESIGN.md) | What the appraisal system is for — the agent's own interpretation of meaning, serving self-learning, goal alignment and multi-goal planning — and the five phases that wire it in: foundation, one interpretation, meaning in the run, alignment and the scheduler, guardrails and mid-run policy change. §6 holds the rulings |
| [`ASSISTANT-FOLLOW-THROUGH-DESIGN.md`](ASSISTANT-FOLLOW-THROUGH-DESIGN.md) | Durable delegated work, delivery recovery, verification, commitments, the daily assistant view, and model-proposed follow-ups |
| [`AUTOPILOT-DESIGN.md`](AUTOPILOT-DESIGN.md) | One page for unattended work: a typed outcome the harness derives for every run, one list of runs whatever started them, in-app notifications for the outcomes that need the owner, and what of the Tasks tab it replaces. §9 holds the rulings. §8 shares a build order with `WORK-MANAGER-DESIGN.md` §13 |
| [`BACKGROUND-JOBS-DESIGN.md`](BACKGROUND-JOBS-DESIGN.md) | How a slow side effect (a picture first) outlives the turn: the call answers at once, a job owned by the conversation does the work, and the same call's result arrives late — talking never kills it, Stop does, one at a time (PERSONA-CONTEXT-DESIGN §5.4, R3; 2026-10-05) |
| [`BRANCHING-DESIGN.md`](BRANCHING-DESIGN.md) | Branching a conversation, and why the TUI batch deliberately left it out |
| [`BROWSER-DESIGN.md`](BROWSER-DESIGN.md) | General, model-driven browsing: an open browser that is never signed in and a separate session per site the owner enrolled, the vault filling sign-ins the model never reads, writes on a signed-in site held for the owner, and where a browsing run may start so the interlock holds. Reopens `VAULT-DESIGN.md` V4. Step 1 is in `main` behind `[features] browser`, off by default, and nothing later is built; §0 holds the owner's rulings BR0 to BR6 (2026-12-14), §10 the build order; §12 the open browser on macOS, in a Linux VM, and one inside program for both systems (BRM1, BRM2, 2026-12-15; BRM3, the browser build, and BRM4, a stale image skips `browse` rather than the start, 2026-12-16; BRM5 to BRM7, the stale image's lever, the sweep's own VMs and `serve`'s chat, 2026-12-17; BRM8 and BRM9, another `container` version skips `browse` and a scheduled run given it is refused, 2026-12-18) |
| [`CALENDAR-DESIGN.md`](CALENDAR-DESIGN.md) | A calendar tab for the web app: week, day and month over every account's events, hideable layers for due tasks, scheduled jobs and pending items, the owner's own edits made directly after an undo window, and a cache in the server's memory |
| [`CODE-MODE-DESIGN.md`](CODE-MODE-DESIGN.md) | The `code` tool redesigned around RLM: a read-only first slice, tool results as text with the guard on what a program prints (opaque handles until R11), a typed `llm_query` that is a quarantined pass with a shape, and the budget and gates that keep it honest; supersedes the shape of `AUDIT-RESEARCH.md` §3.12 (2026-10-30) |
| [`CONCEPT-CENSUS-DESIGN.md`](CONCEPT-CENSUS-DESIGN.md) | What the concept census may count, frozen before it reads a record: which sessions are eligible (one completed single-run session, as thirteen checks on the record), what counts as one origin, the measures, and the thresholds that decide between building the miner and recording more first |
| [`CONCEPT-EVAL-DESIGN.md`](CONCEPT-EVAL-DESIGN.md) | How a mined concept is tested, frozen before the miner exists: the split manifest and how it survives a forget, the forecast and the paired score, every threshold declared in advance (the author's proposals), what the test can and cannot detect at the sizes the census found, the shadow rate that admits a concept, and what counts as inconclusive |
| [`CONCEPT-GRAPH-DESIGN.md`](CONCEPT-GRAPH-DESIGN.md) | One graph of episodes, tool calls, roles, entities, outcomes and concepts for the agent's own work: what a session record can and cannot show, the edges and how each is known, the pattern language and the search over it, how a concept is tested and admitted without waiting on the owner, the build order, the owner's rulings (§14) and the contracts for steps 0 and 1 (§17); replaces the working concept design in `MEMORY-RETENTION-DESIGN.md` §9 (2026-12-15) |
| [`CONCEPT-POINT-DESIGN.md`](CONCEPT-POINT-DESIGN.md) | Proposed, not built: the next version of the census and evaluation contracts. The forecast becomes one every batch can supply, a run inside a multi-run session becomes an episode, a scheduled firing becomes its own unit with a family scope on what is learned from it, and what each change trades |
| [`DOCUMENT-EXTRACTION-DESIGN.md`](DOCUMENT-EXTRACTION-DESIGN.md) | PDFs as two outputs per page — the text layer (exact, what a quote is checked against) and a local OCR model's transcript — with the parser confined, the cache by content hash, the OCR server on demand behind a socket, and what whole-page OCR measured as not good enough for (tables) |
| [`DRAFTS-HOME-DESIGN.md`](DRAFTS-HOME-DESIGN.md) | Staged drafts shown where their thing lives: mail drafts in the Mail tab and on their thread, a reply's real recipients on its review, a revised draft replacing the one it revises; §5 holds the decisions and §6 the build order |
| [`DRIVER-DESIGN.md`](DRIVER-DESIGN.md) | A stronger agent drives mecha on mecha's own merged history: graded by the artifact, each failure attributed to the harness or the model by a panel rerun (three local models and a ceiling), a `driven` session kind the corpus never counts, its own learning store (never opened by the owner's runs) validated against hidden tests and promoted only by the owner, and the external grade appraisal can be calibrated against (2026-11-06) |
| [`EGRESS-DESIGN.md`](EGRESS-DESIGN.md) | Why the send axis is a class (`None < Blind < Chosen`) rather than a bool, which of the two security controls owns each class, and what a blind send does not close. Read §6 before treating `Blind` as safety rather than risk reduction |
| [`EXPERIMENT-DESIGN.md`](EXPERIMENT-DESIGN.md) | The instrument that states, from artifacts alone, what differed between two runs and what it cost. §5 depends on `BRANCHING-DESIGN.md`; issue #60 holds the communication policy question. Part II (§13–§21): ablation as a closed lever set, the lifetime trial for cross-session subsystems, the principal simulator, and the datasets for grading the appraisal system |
| [`FACTORY-DOCS-DESIGN.md`](FACTORY-DOCS-DESIGN.md) | The published documentation site and what belongs on it |
| [`FEATURES-DESIGN.md`](FEATURES-DESIGN.md) | Which parts of mecha a new user can leave out, how one closed registry makes setup, the web app, the CLI, the API and the tool list agree about what is on, and per-feature model recommendations that say whether they were measured. §2 is how Hermes, OpenClaw, Codex and five others handle it; §7 holds the rulings |
| [`GITHUB-DASHBOARD-DESIGN.md`](GITHUB-DASHBOARD-DESIGN.md) | A HUD board over the repositories the owner chooses: failing CI, new issues and outside pull requests with a quarantined summary and a typed reference that opens them, and usage as GitHub and the package registries count it; a collector with no agent loop and no credential in mecha's hands. Step 1 (the collector) built; §0 holds the owner's rulings G1–G10 (2026-11-17 to 11-19), §7 the build order, and nothing is left open |
| [`GOAL-SYSTEM-DESIGN.md`](GOAL-SYSTEM-DESIGN.md) | What a run is *for*, the signed error signal that follows, and its three consumers. Read §7 before letting a disposition stand in for a structural check |
| [`HARNESS-EVOLUTION-DESIGN.md`](HARNESS-EVOLUTION-DESIGN.md) | Why harness rumination has never had a suggestion accepted while the learning loop works (§5.0, measured), and what Google's Harness², Nous's Hermes Agent and the 2026 harness-evolution and self-curated-memory literature offer, read in source where there is source. Tier 1 makes harness improvement effective (a proposer that sees failures, an instrument that sees behaviour, a structural surface measured before the owner decides); Tier 2 keeps the learning loop honest. §6 is what it refuses; §7 holds the rulings, made (§7.1) and owed (2026-10-18) |
| [`IDLE-CACHE-DESIGN.md`](IDLE-CACHE-DESIGN.md) | Saving an idle chat's server state to disk and restoring it on the next message: what save/restore, q8_0 KV and a unified pool measured on 2026-10-27, the sensor that tells an eviction from a prompt mecha changed (`RunStats::resume_cache`, built), and the cache itself — designed, not built, until the sensor's readout says it would pay (§5) |
| [`IMAGE-COMPILER-DESIGN.md`](IMAGE-COMPILER-DESIGN.md) | The image library and scene compiler: the owner's rulings, the store, the compile rules, and what phase 1 leaves out |
| [`IMAGE-DESIGN.md`](IMAGE-DESIGN.md) | Image generation redesigned from scratch: one scene schema the model fills, a planner that picks the render (new, place, restage, edit, retouch, redraw), one picture per run, the panel through a one-shot extraction, the scene recorded per chat for the assistant and personas alike, and the gates each build step passes (2026-10-07; supersedes `IMAGE-SCENE-DESIGN.md`'s mechanism); §15, layers for touching scenes behind a per-persona switch (2026-10-10) |
| [`IMAGE-LEARNING-DESIGN.md`](IMAGE-LEARNING-DESIGN.md) | How pictures get better from the owner's use: verdicts read off taps and acts, routed by reason to the layer that caused them; a taste model, per-character reference banks anchored to the portrait, scene-writing lessons and LoRAs from liked pictures; a nightly loop that redoes misses and a morning contact sheet where the owner picks. §9 says which steps are built; §10 holds the decisions |
| [`IMAGE-SCENE-DESIGN.md`](IMAGE-SCENE-DESIGN.md) | Why library identity was decided by the call's shape and lost on every edit, measured by the owner's eye: people declared on every render (head crop plus description), the canvas chosen by what changed, nothing chained, and the scene as the record (2026-10-07; its mechanism superseded by `IMAGE-DESIGN.md` the same day, its measurements kept) |
| [`INCOGNITO-DESIGN.md`](INCOGNITO-DESIGN.md) | A web chat that leaves no trace once closed: the owner's rulings, the audit of every place a chat writes today, and what closes each. §8 is how "no trace" is measured |
| [`LEARNING-AUTONOMY-DESIGN.md`](LEARNING-AUTONOMY-DESIGN.md) | Why learning is ungated per domain, what replaces the gate, and the cost in `behavior`. Read §3 before loosening anything |
| [`LIVE-DASHBOARD-DESIGN.md`](LIVE-DASHBOARD-DESIGN.md) | Dashboards as a model-written spec, a Svelte renderer and loaders reviewed once: the owner's rulings, the Vega-Lite subset with no destinations, the tailnet rung, and the factory's dataset channel |
| [`LORA-DESIGN.md`](LORA-DESIGN.md) | The owner's LoRAs for pictures and clips: one registry whose model family is read from each file's keys, the owner choosing picture LoRAs per chat and persona, the model picking clip LoRAs from the owner's list, and the web pane that edits both. Not built; §8 holds the rulings of 2026-10-26, with L4 following measurement M2 |
| [`MAIL-RULES-DESIGN.md`](MAIL-RULES-DESIGN.md) | Rules over incoming mail — a matcher, actions and a mode — that archive, digest, forward and reply on the owner's behalf: installed in shadow, automatic only by the owner's per-rule approval bound to a hash of the rule's files, with RFC 3834 guards, a ledger the web page shows, and drafted replies graduating from the outbox. P0/store and P1b engine implemented; P1c integration and later phases remain. §0 holds the rulings, including R10 (2026-11-03) |
| [`MAIL-UX-DESIGN.md`](MAIL-UX-DESIGN.md) | Mail as a surface you work: the phases, and what each settled |
| [`MEMORY-RETENTION-DESIGN.md`](MEMORY-RETENTION-DESIGN.md) | Agent memory as appraisal-gated retention: what a run keeps and why, episodes, relational concepts, context-conditioned recall, the owner's rulings, and what is built so far; its §9 concept design replaced by `CONCEPT-GRAPH-DESIGN.md` (2026-12-15) |
| [`MEMORY-BENCHMARK-DESIGN.md`](MEMORY-BENCHMARK-DESIGN.md) | The memory benchmark: lifetimes of experience tasks then probes, the arms compared, task families, controls and stop rules |
| [`MECHA-MEMORY-DESIGN.md`](MECHA-MEMORY-DESIGN.md) | SQLite-backed evidence and experience memory: schemas, secure operations, appraisal/planning/rumination integration, scenario overlays, forgetting, and hybrid migration from mecha-graph |
| [`Memory prototype`](../prototypes/memory/README.md) | Runnable synthetic SQLite slice, commands, verification, and explicit limits before private-data or live-graph integration |
| [`Budget-notice implementation plan`](superpowers/plans/2026-11-07-budget-finalization-notice.md) | Opt-in turn-budget advice, provenance boundaries, and a separately frozen comparison of completion and premature abstention |
| [`Situated-interpretation implementation plan`](superpowers/plans/2026-11-07-situated-interpretation.md) | Shared interpretation generation, guarded v7 hypothesis records, private needs assessment and context-specific planning reads |
| [`Atomic-evidence appraisal implementation plan`](superpowers/plans/2026-11-08-atomic-evidence-appraisal.md) | Separate extraction, factual checks and current-criterion appraisal; paired comparison with direct reasoning |
| [`Compact-appraisal recall implementation plan`](superpowers/plans/2026-11-08-compact-appraisal-recall.md) | Explicit compact reader presentation, separate storage/recall diagnostics and immutable development replay |
| [`Native-evidence and concept-rumination plan`](superpowers/plans/2026-11-08-native-evidence-concept-rumination.md) | Complete typed evidence, read-only appraisal and evidence-preserving provisional concept revision |
| [`Native vector-recall implementation plan`](superpowers/plans/2026-11-09-native-vector-recall.md) | Controlled semantic recall in native sessions and a paired, source-audited decision comparison |
| [`Native completion-feedback implementation plan`](superpowers/plans/2026-11-09-native-completion-feedback.md) | One bounded operational reminder inside native sessions and a separate action-completion comparison; recurring evaluation program in memory design §31.21 |
| [`Ordinary-run memory implementation plan`](superpowers/plans/2026-11-09-ordinary-run-memory.md) | Explicit encrypted memory for fresh ordinary CLI sessions, authenticated observations, source-checked recall and capture-only recovery |
| [`Selected graph memory-chat plan`](superpowers/plans/2026-11-10-readonly-graph-memory-chat.md) | Bounded owner-graph queries in encrypted CLI chat, immutable selected launch/tool binding, historical snapshots and recovery |
| [`Authenticated web-memory plan`](superpowers/plans/2026-11-10-authenticated-web-memory-chat.md) | Explicit web ingress, owned per-conversation runtimes, durable retention status and authenticated restart |
| [`Durable task-planning plan`](superpowers/plans/2026-11-10-durable-task-planning.md) | Mecha-owned CLI task plans, staged todo effects, durable native audit and storage-only restart recovery |
| [`MESSAGING-TAILNET-DESIGN.md`](MESSAGING-TAILNET-DESIGN.md) | Messages between mecha on the owner's own machines over their tailnet: peers found automatically from the tailnet, each machine listing its agents, the one route, why a send to one is not egress. Not built; §6 holds the owner's rulings, §7 what is open |
| [`MODEL-CATALOG-DESIGN.md`](MODEL-CATALOG-DESIGN.md) | A short, reviewed list of chat models compiled into mecha and installed onto its router only when the owner approves the download: pins per file, a graft checked against its own pin, a record that survives `setup chat`, and the chip's *Install and switch* |
| [`NOTES-GRAPH-DESIGN.md`](NOTES-GRAPH-DESIGN.md) | One web surface over the graph: capture, find, edit — the consolidation of the notes and graph tabs |
| [`MEETING-POLL-UX-DESIGN.md`](MEETING-POLL-UX-DESIGN.md) | The meeting poll from the owner's chair: one call, one card, a deterministic sweep, and the stated decision policy. §6 holds the rulings the build waits on |
| [`PERSONA-CONTEXT-DESIGN.md`](PERSONA-CONTEXT-DESIGN.md) | Why a persona follows its own past and the harness instead of the owner — the context it reads, measured — and the root fixes: run notes in core, factual tool results, history as what happened, pictures as jobs, edits only on the owner's initiative (2026-10-05) |
| [`PERSONA-DESIGN.md`](PERSONA-DESIGN.md) | Characters the owner authors and talks to — relationship templates, memory, files they can read and cite, voice, self-portraits — kept in their own sessions, apart from the assistant's reach. §3 is the boundary; §16 holds every ruling |
| [`PERSONA-LIFE-DESIGN.md`](PERSONA-LIFE-DESIGN.md) | How a persona comes to have something new to say: a world beside its memory — a simulated day from time-use data, paced events, its own social network, a model of the owner's people learned only from chat, and news through owner-registered feeds sorted by how much a value can carry — with only what was discussed becoming memory. Every part opt-in per persona; all decisions ruled (2026-10-31) |
| [`POLL-DESIGN.md`](POLL-DESIGN.md) | Polls as a general-purpose instrument — the six kinds and the lecture mode |
| [`PROVENANCE-DESIGN.md`](PROVENANCE-DESIGN.md) | Why nearly every conversation arms, and four ways to label by provenance instead of by server — self-writes, field labels, grounded destinations, re-derivation — without any classifier lowering a label |
| [`PUBLIC-SURFACE-DESIGN.md`](PUBLIC-SURFACE-DESIGN.md) | The public surface: what mecha may publish, and under what review |
| [`REMOTE-CONTROL-DESIGN.md`](REMOTE-CONTROL-DESIGN.md) | One live TUI session and a named Slack thread as the same conversation |
| [`REMOTE-SURFACE-DESIGN.md`](REMOTE-SURFACE-DESIGN.md) | How the tailnet web surface gets built, and what it replaces |
| [`ROLLOUT-DESIGN.md`](ROLLOUT-DESIGN.md) | Continuing a branch past the recording and scoring how it went: why every branch instrument today stops at the first call the recording cannot answer and grades reproduction, the dry world (live reads, sunk writes, a closed effect class per tool, halts for anything irreversible), two controls for the noise floor, structural scoring, gain × need point selection, and the same engine online as preplay at decisions with a structural validator. §8 is the build in phases, §1.1 a live-replay defect, §11 the rulings owed (2026-10-18) |
| [`SCHEDULING-DESIGN.md`](SCHEDULING-DESIGN.md) | The scheduling instrument: booking, the admin door, the frontend |
| [`SEGMENTATION-DESIGN.md`](SEGMENTATION-DESIGN.md) | Masks for picture edits from SAM 3 (3.1) in the image server: words to mask, face and hair edges first, why Sapiens2 is out on its licence, and failure said, never silent. §6 holds the owner's rulings (2026-10-16) |
| [`SITE-SESSIONS-DESIGN.md`](SITE-SESSIONS-DESIGN.md) | Signed-in sites on both systems: the wall that holds a site's browser on a Mac (the vault's own Linux VM, with what was measured), and one order of build steps for Linux and the Mac |
| [`SITUATED-APPRAISAL-DESIGN.md`](SITUATED-APPRAISAL-DESIGN.md) | Appraisal as the harness's own reading, in language, of what a run's events mean for the goals in force: one record for both appraisers, when the harness makes one during a run, what a shadow round measured, and what it may and may not do; §8 holds the rulings, §9 the pull requests it became (all five merged, 2026-12-13) |
| [`SLACK-ACTIONS-DESIGN.md`](SLACK-ACTIONS-DESIGN.md) | Executable actions from a phone: the closed `Action` enum and the tainted two-step |
| [`SLACK-DESIGN.md`](SLACK-DESIGN.md) | How mecha is driven from Slack: the transport, the allowlist, the thread state machine |
| [`SPOKEN-OVERRIDE-DESIGN.md`](SPOKEN-OVERRIDE-DESIGN.md) | Changing a harness-supplied parameter by ear: state the default, accept an override, read the result back |
| [`SYSTEM-STATE-DESIGN.md`](SYSTEM-STATE-DESIGN.md) | `mecha system`: one layer through which mecha reads the machine and its services — a closed list of specifically named measurements, a probe that keeps unknown apart from zero, and a per-minute series with no names in it — read by the homeostat, the HUD, the doctor, the brief and the gates instead of each probing for itself; and why the charter's sensors stay a different thing. §9 holds the rulings |
| [`SWITCHBOARD-DESIGN.md`](SWITCHBOARD-DESIGN.md) | The switchboard over the public surface |
| [`TASK-AGENT-DESIGN.md`](TASK-AGENT-DESIGN.md) | The medium tier: delegated tasks, the resource model, and who holds the ball |
| [`TASK-WAITS-DESIGN.md`](TASK-WAITS-DESIGN.md) | How a task stops until something happens (a reply, a date, another task, or a check a run wrote) and is woken once by the harness with no model running in between |
| [`VAULT-DESIGN.md`](VAULT-DESIGN.md) | Signing in to a vendor's API or website to fetch an invoice: a vault that uses a secret and never returns it, one browser profile per vendor reaching only its recipe's hosts, recipes of closed steps the owner approves by hash, the sign-in ladder (session, vault fill, emailed link, the owner by live view), and `invoice_fetch`, a blind sender that takes a month while the owner's marked card statement names the vendors. §0 holds the rulings, §9 the build steps and their gates, §12 the vault on a Mac (measured, its layout, the key under V21, its gate) |
| [`VOICE-BREEZE-DESIGN.md`](VOICE-BREEZE-DESIGN.md) | Breeze TTS 2 on a qwentts.cpp fork replaces Chatterbox: why this engine (measured against four alternatives), the adapter that keeps the worker's surface, the director that writes each spoken sentence's delivery, the default voice (`default.wav`) and transcripts, and the gates the switch left open. §6 holds the rulings |
| [`VOICE-LINK-DESIGN.md`](VOICE-LINK-DESIGN.md) | Speech is captured and buffered on the phone and delivered over a reliable channel, so an unstable link delays the owner's words instead of losing them: input is never paused, output waits; two honest limits (the page dies, the outage outlasts the conversation) and the downlink as the mirror to build second |
| [`WORK-MANAGER-DESIGN.md`](WORK-MANAGER-DESIGN.md) | mecha as the owner's project manager: a capture sorted into the owner's lane, mecha's or shared; one list of asks; one card, and list, board and checklist views over one set of items; projects as light labels on any work; a mail thread that stays with its task until the reply is sent, and the row beside it where the plan and the deliverable are agreed first (§9.1); and a log of every state change to measure it by. §12 holds the rulings. §13 gives the shared build order with Autopilot |
| [`WORK-NOTES-DESIGN.md`](WORK-NOTES-DESIGN.md) | Notes mecha writes about its own work without review: typed entries with checked sources, edited one at a time, a short topic index each session sees, and notes ranked above passages in recall. Step 1, the shadow writer, is built; also a review of agent memory as it stands (§11) |

## Where does this go?

Ask in this order; the first match wins.

1. **Would a user of mecha need it to operate a feature?** → `website/docs/`
2. **Does it explain why the code resists an obvious change?** → `docs/ARCHITECTURE.md`, in that subsystem's section — or `CLAUDE.md` only if any session could trip over it on any run
3. **Is it a completed thing, or a lesson from a mistake?** → `HISTORY.md`
4. **Does a reader need it to decide what to build next?** → `HANDOFF.md`
5. **Is it the answer to one question you went and researched?** → a new
   `docs/<TOPIC>-RESEARCH.md`
6. **Is it a thing you are about to build, worked out before writing code?** →
   a new `docs/<TOPIC>-DESIGN.md`
7. **Is it a user-visible change in this release?** → `CHANGELOG.md`

If two of these match, it usually belongs in the *later* one, with a one-line
pointer from the earlier. Duplication across documents is how they drift into
disagreeing, and the reader has no way to tell which is current.

## Conventions per document

### `CLAUDE.md` — the expensive one

It rides in every agent's context on every run, so length there is a running
cost paid forever. Add to it only when a change would otherwise look like an
improvement to the next reader: an invariant that is not obvious from the
code, and the bug that would come back if it were undone.

State the rule, then the incident in one sentence. Not the other way round.

Since 2026-08-28 the per-subsystem sections live in `ARCHITECTURE.md` (same
writing convention, one section per subsystem) and `CLAUDE.md` keeps only
what cuts across subsystems, plus pointers. The routing test for a new
invariant: could a session hit this *without* working on that subsystem? If
not, it goes in `ARCHITECTURE.md`.

### `HANDOFF.md` — bounded by what it holds, not by how long it is

Current state and open work only.

**There is no line limit.** There used to be one, and it was the wrong
instrument: the file reached 1,965 lines by absorbing completed work and
material that belonged in three other documents, and a number cannot tell
those apart from a project that genuinely has a lot open. Trimming to hit a
target deletes real items instead of finishing them.

What keeps it trustworthy is the two rules underneath. Every open item must
have been verified unbuilt, against source, cited by symbol — a `file:line`
rots silently across merges, so name the function or type, and the commit
where a line is genuinely needed. Every completed
item **leaves** — moved to `HISTORY.md`, never struck through, because
strikethrough keeps finished work in the reader's way forever and that is
what actually produced the 1,965 lines. See the `handoff` skill
(`.claude/skills/handoff/`), which is the procedure for that pass.

Length is then a symptom to read rather than a rule to enforce: if the file
grew, ask what grew. More open work is honest. A section that has quietly
become an essay belongs somewhere else.

Do not add a "future ideas" section. Ideas with no verified gap behind them
are what research docs are for.

### `HISTORY.md` — append-only

Two things go here: what shipped (grouped by date, as prose) and what was
learned the hard way (grouped by area).

A trap entry is worth keeping only if it carries a **general lesson**. "The
hook timeout did not cover the stdin write" is a changelog line; "audit what
sits outside every timeout, not just what is inside it" is why the entry
exists.

Never edit a recorded measurement to match a later result. If a finding is
superseded, say so beside it and keep both — a retracted measurement is
evidence about how much to trust the next one. The compaction record does this
in place, and it should stay that way.

### `*-RESEARCH.md` — one question, dated

Name the file after the question, not the answer:
`MEMORY-RESEARCH.md`, `SANDBOX-RESEARCH.md`.

Open with the date, the question, and how it was researched. Mark the strength
of each claim — peer-reviewed, preprint, vendor blog, folklore — because the
whole point is to be able to tell later how much weight a finding can carry.

End with what it means *for this project* specifically, and be explicit about
what you are recommending against as well as for.

When something from a research doc ships, add an addendum saying so rather
than silently leaving the proposal in the present tense. A research doc that
describes shipped behaviour as unbuilt is worse than one that says nothing,
because it is the file someone reads before deciding what to build next.

### `*-DESIGN.md` — one thing, decided before it is built

Open with the date and one sentence on what is being designed. Record the
decisions and, just as importantly, **what is deliberately out of scope** —
that is the half a reader cannot reconstruct later, and the half that stops
the same argument being had twice.

Written in the present tense, and it stays that way while the thing is
unbuilt. When it ships, add a line at the top saying so and pointing at
`HISTORY.md`, rather than rewriting the body: the design as proposed is
evidence about how the built thing came to be shaped that way. A design doc
that describes shipped behaviour as unbuilt is the same failure as a research
doc that does, and for the same reason — someone reads it to decide what to
build next.

### `website/docs/` — the published site

Plain Markdown, front matter with `title`, `sidebar_position`, `description`.
Links are checked at build time (`onBrokenLinks: 'throw'`), so a stale
cross-reference fails CI rather than shipping.

Feature pages live in a section folder under `website/docs/features/`
(interfaces, models, tools, security, automation, memory, learning,
appraisal, experiments, public-surface), never at the top of `features/`.
A section's `index.md` is its landing page, and its `_category_.json` sets
the label and position. **Moving a page changes its URL**: add the old path to
the `client-redirects` list in `docusaurus.config.ts` in the same change,
because the link checker sees only links inside the site.

Explain what a thing does *and* why it is that way — the rationale is what
makes the reference usable. Keep it accurate over complete: the reference
pages are verified against the binary's own `--help` and against
`ConfigLayer`, and they should stay that way.

**The overview layer is a separate job from the feature pages, and it rots
differently.** `intro.mdx` answers *what this is for*; the feature pages answer
*how one subsystem works*, and each states the rules its subsystem keeps.
Writing a good page for a new subsystem does not update the overview, so the
overview drifts by omission rather than by becoming wrong — which is exactly
what happened by 2026-08-10, when the whole site described a reusable harness
library and no page anywhere said the project exists to make a local
open-weight model into a personal assistant. When a feature changes what mecha
is *for*, the overview is part of the change.

## Facts that go stale

These appear in more than one document and rot silently. When you touch a doc
that states one, re-verify it:

| Fact | Check |
|---|---|
| Test counts | `cargo test --workspace` |
| Eval case and tag counts | count `eval/cases.jsonl` — do not trust a prose number |
| Command surface | `mecha-cli/src/main.rs`, or `mecha <cmd> --help` |
| Config surface | `mecha-core/src/config.rs` (and `ConfigLayer` — a field on one and not the other is a startup parse error) |
| Machine state (ports, timers) | `curl localhost:8080/props`, `systemctl --user list-unit-files` |
| Model IDs and prices | the provider's own documentation, not memory |

Anything you could not verify should say it is unverified rather than carrying
an old claim forward with confidence.

## Starting a new document

Before creating one, check the map above — most new writing belongs in a file
that already exists. A new document is justified when it answers a question
that is genuinely its own, and when you can say in one sentence what belongs
in it and what does not.

Add it to **the index** in the same commit — the map's `*-RESEARCH.md` and
`*-DESIGN.md` rows say what kind of thing it is, and only the index says which
one to open. A document nobody can find from here will be rewritten by the next
person who needs it, and 32 of them were unreachable from `CLAUDE.md` on
2026-08-26 for exactly that reason.
