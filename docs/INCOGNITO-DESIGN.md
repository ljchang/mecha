# Incognito chat — design

> **Status (2026-09-25):** step 0 merged as #313; steps 1–3 (the server side:
> the session with no transcript, the room in RAM, the allowlist, local only)
> merged as #321; the page (step 5) built in the PR after it, with two owner
> rulings of the same evening — an open page counts as use (it pings), and
> `shell` registers in the room rather than the mecha home. The image
> server's cleanup (step 4) and step 6's remaining canary legs (an image
> against a fake server, `$TMPDIR`, the default log level) are built in the
> PR after that — §6.3 says how — and mecha-graph's unrecorded reads (step 7)
> are next. The key is 82 random bits (a v4 UUID's 22 hex digits), not §4.2's
> 128 — `chat::valid_key`'s 32 characters are the bound, and 82 is ample for
> an unguessable address on a single-owner tailnet. Three
> deliberate differences from the text below: §6.1's "own provider" is a
> refusal at the door when the provider is not a loopback server without
> fallbacks (this machine has none, and a refusal cannot silently degrade);
> rooms sit one level deeper, per mecha home, so a second `serve` cannot
> sweep this one's; and `image_generate` is offered only where the server's
> temp directory is named and on tmpfs (§6.3).
> `ARCHITECTURE.md` §Incognito chat describes what is built.
>
> **Amended 2026-09-28 (owner): voice calls are in.** The v1 exclusion was
> the voice worker's logging, and the worker now holds a log silence for the
> length of an incognito call and vouches for it; the server admits a spoken
> turn only on that word. §6.4 is the mechanism; §3.4, §7, §9 and §10 are
> amended to match.

**2026-09-25.** One question: *how does a web chat leave no trace once it is
closed — not the transcript, not a title, not a count, not a file, not a log
line — while still being able to read the owner's data and search the web?*

The owner's words: "session information is invisible and there is no trace of
it after it is closed." Everything below is what that sentence costs in this
codebase. The rulings are §2; the audit that found every trace is §3; the
build order is §9.

---

## 0. The short answer

| Question | Answer | Section |
|---|---|---|
| What is kept after close? | Nothing mecha writes. The conversation lives in `mecha serve`'s memory and a tmpfs folder, and both go when it closes | §1, §4 |
| When does it close? | The **End** button, **30 idle minutes**, or `mecha serve` stopping for any reason. A closed tab cannot be seen, so the timeout covers it | §4.2 |
| What can it do? | Read the owner's mail and calendar, search the web (with a notice), generate and edit images, work with files in its own folder. **Never write anywhere else** | §5 |
| Which model? | **Local only.** A cloud provider keeps the text on someone else's servers | §6.1 |
| Can it be replayed or learned from? | No. Nothing to replay, by design — the nightly loops never see it | §2 R1 |
| What is out of mecha's reach? | Swap, the search engine seeing a query, the mail provider seeing a read, a file the owner saves on purpose | §10 |
| How do we know it works? | A canary string through text, an upload and an image; after close, a scan of every store and log finds nothing | §8 |

---

## 1. The promise, stated exactly

**After an incognito chat closes, no file, record, log line or process on this
machine holds anything derived from it** — its text, its tool inputs or
outputs, its uploads, its images, its title, or the fact that it happened.

Its limits, stated because a promise that overreaches is the
silently-degrading guard in another costume:

- **Other parties see what they see.** A web search reaches the search engine;
  a mail read reaches the mail provider's API. That is the private-browsing
  bargain, and the chat says so before the first search (R4).
- **The kernel can page memory to disk.** tmpfs and process memory are both
  swappable. §10 names the fix; software alone cannot promise it.
- **The owner's own acts are theirs.** A picture downloaded to the phone, text
  copied out, a reply downloaded as a file, a screenshot.
- **llama-server's cache holds the conversation in RAM** until its slot is
  reused or the server restarts — a process, not a file (§6.2).
- **What the owner keeps on purpose under R3 outlives the chat.** A persona
  proposed from the room, and an image-library character or style proposed
  or saved from it, are written to the mecha home, always locked — a
  character with its portrait, so that picture's bytes survive the close.
  Unlike a download this is a server-side write, which is why each door is
  named in R3 and §3.3 and nothing else is.

---

## 2. Rulings (owner, 2026-09-25)

| | Ruling |
|---|---|
| **R1** | Strictly invisible: no transcript, **no content-free counts**, no replay, no learning. Invisibility to `reflect`, `distill`, `runlog`, `harness ruminate` and the rest is the point, not a gap |
| **R2** | No "save this conversation" escape hatch. Live-only affordances (retry, branch) are fine; they die with the session. *Refined 2026-10-01 (owner): a reply's Download is allowed — "there just won't be a trace on the server". The file is made in the browser from the reply on the page, never fetched, so it is the owner's act on the device (§1), not a server-side save* |
| **R3** | **Local + read my data:** mail, calendar and graph reads are allowed; writes of any kind outside the chat's own folder are refused. *One exception, ruled 2026-10-01 (owner): `persona_propose` may stage a persona — "these will likely be locked profiles". It is staged behind the library lock (`ToolCtx::stage_locked`) and reaches no prompt until the owner approves it on the Personas page, so it is a write the owner keeps on purpose, not a trace of the chat. A second, ruled 2026-10-12 (owner): the image library, both doors always locked whatever the model or the box says. `image_library_propose` stages a candidate on exactly persona_propose's terms — hidden until unlocked, in no prompt until approved — so a persona proposed here can have a portrait. A third, ruled 2026-10-14 (owner): `image_library_reference` stages a character's reference change the same way — never direct from here, always a locked change in `pending/` that reaches no picture until the owner approves it. The chat card's Save to library is the owner's own act and, as from any chat, approved on creation: the lock hides it while browsing, but the lock is a browse filter (IMAGE-COMPILER-DESIGN §1), so the saved character's name and description are in the next chat's `image_library` and its portrait in generation. A character carries its portrait, so the picture's bytes leave the room with it, kept on purpose. A canary scan of the whole mecha home after an incognito run (§8) has these legitimate paths out of the room* |
| **R4** | **Web search allowed, with a notice** shown before the first search |
| **R5** | **Idle timeout: 30 minutes** |
| **R6** | Images are deleted from disk when the session closes — including the image server's copies and the browser's cache. *Except a portrait the owner keeps in the image library under R3's second exception (2026-10-12), which is the library's from then on, locked (§1's limits)* |

---

## 3. The audit: every trace a web chat leaves today

Taken against the tree on 2026-09-25. Each row is closed by a mechanism in §4–§6
or named in §10. Symbols, not line numbers. **The image rows are the exception:**
`image_generate`, `[image]` and the ComfyUI adapter are in #303 and #306, not
yet on `main` when this was written, so §3.4's ComfyUI row, §5.1's
`image_generate`, §6.3 and §9 step 4 depend on that stack landing first.

### 3.1 Written by the web chat path itself

| Trace | Where | Incognito |
|---|---|---|
| Transcript: meta, the full system prompt (`Record::Config`), every message and tool result, rewrites (rolled-back text survives: `Session::messages_ever`), `Outcome`, `Taint`, `GoalAnchor`, `Title` | `sessions/<id>.jsonl`, created on *open* by `serve/chat.rs::ensure_session_as` — before anything is typed; never pruned | **No `Session` at all** (§4.1) |
| Uploads | `work/web/<key>/inbox/` via `files::upload`. The default key `main` is **reused across restarts**, so old uploads accumulate and later chats can read them | tmpfs folder, random key (§4.3) |
| Model-written files (`fs_write`, `shell`) | `work/web/<key>/` | Same tmpfs folder |
| Oversized tool output | `$TMPDIR/mecha-spill-<uuid>/`, **one directory for the whole serve process**, never deleted, readable by any session through the jail — 88 of them on disk on 2026-09-25 | A spill directory inside the session's tmpfs folder (§4.3). Fix the shared one for everyone (§9, step 0) |
| Title | `title::summarise` sends the owner's first turns to the model; stored as `Record::Title` | Titler off |
| Situation brief (#305, merged the same day) | Assembled per run by reading the board through the graph server (`setup::read_board_for_brief` → `kg_task_list`) and other stores, recorded on `RunStats::brief` in the transcript's outcome | Not assembled: there is no outcome to put it on, and the board read is itself a graph call that says a run happened |
| "Earlier" drawer | `chat::history` scans the transcript directory | Nothing to scan; the live list marks incognito and drops it on close |
| Browser cache | `/api/*` sends no `Cache-Control` — deliberately (`serve/mod.rs::cache_headers`: a blanket header would be the middleware deciding policy for every handler) | `no-store` on every incognito response and file (§4.4) |
| Browser storage | None: `web/src` uses no localStorage, sessionStorage, IndexedDB or service worker | Nothing to do — kept that way by a test |
| A picture's Download | The owner's device, and one GET of the picture through the chat's own file route — the route its `<img>` already reads, so no new server trace. `picture.js::downloadPicture` saves the bytes from a blob, never by pointing the browser at the URL, so no address lands in the history | Offered, on R2's refinement: the owner's act on the device (§1) |
| A reply's Download | The owner's device only: `reply-export.js::downloadText` makes a blob in the browser from the reply on the page; nothing is fetched, sent or logged on the server | Offered, since the owner's refinement of R2 on 2026-10-01: a file the owner saves is the owner's act (§1). `web/test/reply-export.mjs` pins that the download path reaches no server |

### 3.2 Derived later from session files

`reflect` (writes `learning/reflections.jsonl` — a **git repository** until
2026-09-28, when the store stopped using git; a store created before then keeps
its `.git`, and a deleted line survives in that history until it is removed),
`distill` (sends the transcript to the model
and **writes an episode into the knowledge graph**), `learn`, `validate`,
`gossip`, `runlog::Corpus`, `harness_probe::draw_episodes`,
`planning::examples` (copies plan text from recent sessions into later runs),
`outbox_source`. **All read transcripts, so none can see a session that never
wrote one.** Note for elsewhere: `reflect` and `distill` ignore
`SessionKind::Test`, which `runlog::Scan::admits` honours — a gap in the test
mark, not in this design.

### 3.3 Written only when a tool runs

| Tool path | Trace | Incognito |
|---|---|---|
| Outbox-routed tools (mail send/reply, calendar create/update/delete, docs append/replace, sheets, factory) | `outbox/<id>.json` with the full body — **staged in every permission mode, read-only included** | Refused (§5) |
| Graph writes (`kg_upsert`, `kg_task_create`, `kg_verdict`, …) | The graph DB | Refused (§5) |
| **Graph reads** (`kg_search`, `kg_entity`, …) | **`query_log` stores the query text**; `retrieval_touch` counts what was returned (mecha-graph `ledger.rs`) | Refused until mecha-graph has an unrecorded read path (§5.2) |
| Docs create, `calendar_hold` | A new Google file or calendar hold | Refused |
| Mail and calendar reads | `mecha-mail` keeps nothing on reads; the provider's API sees the request | Allowed (R3; §1 limit) |
| `web_search`, `web_open` | The query reaches SearXNG (which forwards upstream), Exa or Tavily | Allowed with notice (R4) |
| `http_fetch` | The request reaches whatever host the model named | Allowed, and refused by the interlock once the chat holds private and untrusted content (§5.1) |
| `persona_propose` | A candidate persona under `~/.mecha/personas/<name>/`: the model's `identity.md`, `motivation.md` and `persona.toml`, and its `state.toml` | Allowed, staged locked (R3's exception, 2026-10-01): nothing reaches a prompt before the owner approves it as shown |
| `image_library_propose` | A candidate under `~/.mecha/imagelib/`: its entry file, and a character's portrait blob | Allowed, staged locked (R3's second exception, 2026-10-12): a candidate is never compiled into a prompt nor listed to the model, and the Library tab hides it until unlocked |
| `image_library_reference` | A staged change under `~/.mecha/imagelib/pending/`, and its picture's blob | Allowed, staged locked (R3's third exception, 2026-10-14): never applied from here, sent to no generator until approved, and the Waiting pane hides it until unlocked |
| Save to library (the chat card) | An approved character under `~/.mecha/imagelib/`, with the picture as its portrait | Allowed, always locked (R3's second exception, 2026-10-12): the owner's own act, so approved on creation; `serve/library.rs::save_locked` locks it whatever the box sends. The copy the save stages for its child goes in the room, never the host temp directory (`/tmp` may be a disk), and a room that is not tmpfs refuses the save (`scratch_parent`) |
| Hooks | `pre_tool`/`post_tool` receive tool input and output; `session_end` runs `distill` | Not run — and a configured `pre_tool` hook refuses the chat, since skipping a deny gate would widen it |

### 3.4 Other processes

| Process | Trace | Incognito |
|---|---|---|
| llama-server | The conversation's KV cache, **in RAM only** (no `--slot-save-path`); logs timings, not text | Accepted: RAM, gone on reuse or restart (§6.2) |
| A cloud provider | The text, on the provider's servers | Refused: local only (§6.1) |
| journald (`mecha serve`'s stderr) | `provider/openai.rs::log_dropped_reasoning` logs the **last ~400 characters of the model's reasoning at `warn`** when a local turn comes back empty | Content moves to `debug` for everyone (§9, step 0) |
| ComfyUI | Job history (prompt text, file names) in memory; the preview PNG and uploaded references in its temp folder until it restarts | History deleted per job (#306 already); temp files deleted (§6.3) |
| Voice worker | Pipecat logs both sides of a call at its default `DEBUG` — `Transcription: …` and every sentence handed to the TTS — and the worker's own `late turn` line carries words at `info`; all into a journal kept on disk | Silenced for the call, and vouched for (§6.4, amended 2026-09-28). Dictation was always fine: parakeet logs no text, nor does the TTS server (text rides a POST body) |

---

## 4. The mechanism

### 4.1 A conversation with no `Session`

The precedent exists: `mecha chat --no-session` and `mecha tui --no-session`
skip `Session::create` and every record, attach no mailbox ("stays anonymous:
no identity, no mailbox, no return address"), stamp no session id on the
outbox route, and fire no `session_end` hook. Web chat has no equivalent —
`serve::Args` has no such flag and `ensure_session_as` always creates one.

An incognito web session is a `WebSession` whose `session` is **absent by
type**, not a session marked "don't read me". Every path that would record
goes through the `Option`, so the compiler finds each one — `begin_turn`'s
fail-closed "an unrecorded run is invisible to distill…" guard is exactly the
code that must now accept `None` for this kind and only this kind. A mark read
by the readers would be the wrong shape: §3.2 shows two readers already ignore
the one mark that exists.

### 4.2 Lifecycle

- **Open.** A distinct door (`POST /api/incognito`), never a flag on the
  ordinary open — the ordinary path must not be one parameter away from
  incognito, or the reverse. The key is random (128 bits), never `main`, never
  reused.
- **Live.** In `ChatState.sessions` with its kind, so the page can show it.
- **Close**, on the first of: the **End** button; **30 minutes** since the last
  owner turn or tool completion (R5); `mecha serve` exiting. Closing cancels a
  run in flight, drops the `Conversation`, removes the tmpfs folder, and
  deletes the image server's copies (§6.3).
- **Crash.** A `SIGKILL`, an OOM kill or a power loss never runs the close
  path. tmpfs does not survive a reboot, so power loss is covered there. For a
  `serve` that died while the machine stayed up, the incognito folder is the
  marker: it also holds a manifest of the image server's file names this
  session created (tmpfs, so the manifest is no trace of its own). On the next
  `serve` start, before the door opens, every leftover folder is swept —
  its manifest's files deleted from the image server's temp directory and its
  folder removed — and, if any were found, the image server's history is
  cleared outright (`POST /history {"clear": true}`), since which entries were
  incognito's is exactly what was not written down. If the image server is
  down at sweep time, `serve` says so; its own restart empties both.

### 4.3 One folder, in RAM

`$XDG_RUNTIME_DIR/mecha-incognito/<key>/` (tmpfs, per-user, 0700), holding the
jail (`inbox/`, `images/`, model-written files) **and the session's spill
directory**. Nothing incognito touches the SSD, so "deleted" means gone rather
than unlinked. `serve` refuses to open incognito if the runtime directory is
not tmpfs — measured with `statfs`, not assumed.

### 4.4 The page

`Cache-Control: no-store` on every incognito API response and file. The page
already stores nothing locally; a web test pins that `web/src` never calls a
storage API, so a later convenience cannot quietly add one.

---

## 5. What an incognito chat can reach

### 5.1 The rule

Incognito narrows the tool surface through the per-session **`withheld`** list
that task chats already use — it reaches subagents too, so delegation cannot
widen it.

**But the set is computed as a complement, never written down.** `withheld` is
a denylist on purpose — its doc comment: the harness names what must never be
called, and a denylist that forgets a tool leaves it reachable. That suits
`kg_task_update`. It does not suit R3, whose never-call set grows every time an
MCP server or an `[outbox] tools` entry is added. So incognito states an
**allowlist**, and at session open `withheld` is filled with *every tool on the
live registry that is not on it* (found on review of #307). A tool incognito
has never heard of is withheld by default.

Allowed:

- mail and calendar reads — MCP tools marked `readOnlyHint` from the mail
  server, and only if not outbox-routed (routed tools stage in every mode, so
  the permission mode cannot stop them);
- `web_search` / `web_open` / `http_fetch` (R4);
- `image_generate` (§6.3);
- `skill` (the owner's ruling, 2026-12-12): it reads a procedure the owner
  installed and writes nothing, and which skills the chat loaded is kept in
  memory under its key and dropped when the room closes;
- the builtins, with `fs_*` and `shell` jailed to the tmpfs folder and still
  subject to the chat's read-only / ask / allow toggle — `shell` only in a
  sealed sandbox (`bwrap` or `docker`, no extra `writable` or `readable`
  path, no network); elsewhere it is withheld.

Everything else is withheld — which today means outbox-routed tools, every
MCP tool without `readOnlyHint`, the graph's tools (reads included, until §5.2
lands), document creation, calendar holds and `message_send`.

**`http_fetch` will usually be refused, and that is correct.** It is
`Egress::Chosen` — the model names the host — while `web_search` and
`web_open` are `Blind`. Incognito's typical conversation reads the owner's
mail (private) and then searches (untrusted), which is exactly the shape the
trifecta interlock arms; from then on it refuses `http_fetch` ahead of the
approver. That is the interlock working, not incognito broken — there is no
switch to look for, and `web_open` reads a search result's page without it.

### 5.2 Graph reads need an unrecorded path

R3 allows graph reads, but mecha-graph records every read's query text
(`query_log`) and demand (`retrieval_touch`). Until it can read without
recording, graph tools stay withheld in incognito. The shape to build there: an
unrecorded mode **fixed per server process** (an environment variable at
spawn), not a per-call flag — so an incognito session gets its own graph server
instance, spawned at open and dropped at close, and a forgotten flag cannot
turn one call into a record. This fits the direction that the graph converges
into mecha core.

### 5.3 The search notice

Before the first search in an incognito chat, the page shows one line: the
search engine sees the query, even though mecha keeps nothing. Shown once per
session, in the page — not in the model's context, where it would cost prefix
bytes and change nothing.

---

## 6. Other processes

### 6.1 Local model only

An incognito session is refused on a cloud provider, and the model chip is
locked. A cloud provider's retention is the provider's; "no trace" cannot be
promised about someone else's servers.

*Amended 2026-09-28 (owner's ruling):* the chip is no longer locked. Since
the router (REMOTE-SURFACE-DESIGN §14), the chip's picker lists only the
models of routers a `follow_loaded` entry names, and `router::follows_here`
admits those only as `kind = "local"` on a loopback address. Every model it
offers is on this machine by construction. An incognito chat binds through
the same `Follower`, and `incognito_gates` re-checks local-only on every
turn. So the picker changes nothing about where the text goes, and an
incognito chat offers it like any other, saying in the menu that every
model listed is local. As the next paragraph says, the lock was never the
mechanism.

**The chip lock is not the mechanism — `fallbacks` would bypass it.**
`setup::build_agent` wraps the primary in `provider::Failover` whenever
`[provider] fallbacks` is non-empty, and `serve` builds one agent for the
process. A `RateLimit`, `Overloaded`, `ServerError` or `Transport` failure on
the local server would then re-issue the whole incognito conversation to
whatever `fallbacks` names — on this machine, a cloud provider — and nothing
would notice. So incognito runs get **their own provider, built with
`no_fallback`** (the flag exists), and the door refuses to open if even that
provider is not local. §8's test asserts the incognito provider has no
failover, not just that the chip is locked (found on review of #307).

### 6.2 llama-server's cache

The KV cache holds the conversation in RAM until the slot is reused or the
server restarts; nothing is written to disk. llama-server can erase a slot, but
the session does not know which slot served it and erasing idle slots costs
other sessions their cache. Accepted as RAM-only; revisit if slot affinity
becomes visible.

### 6.3 Images

History entries are already deleted on every exit (#306). The temp files — the
preview PNG and uploaded references — have no delete endpoint in ComfyUI, so:

- `[image] server_temp_dir` (global-only, like the rest of `[image]`) names
  ComfyUI's temp directory. After a job, the tool deletes the preview and the
  uploads **by the names the server returned**, each checked to be one plain
  path component inside that directory.
- ComfyUI should run with `--temp-directory` on tmpfs, so even the brief copy
  stays in RAM.
- With `server_temp_dir` unset, `image_generate` is withheld from incognito:
  a promise that cannot be kept is not made.

**As built.** The deletion runs on every exit — finished, failed, cancelled,
timed out — for every chat, not only incognito ones, and only names the
server confirmed it holds are expected: a copy it named and the directory
lacks is reported in the result, because a wrong `server_temp_dir` is
otherwise a deletion that quietly never happens. For ComfyUI the directory
is the `--temp-directory` path *with `temp` appended* — the server adds it.
An incognito chat is offered the tool only where `server_temp_dir` is set,
absolute, and on tmpfs (judged by its nearest existing ancestor, since the
server makes it at its own start).

The crash case (§4.2) rides on a trail rather than a manifest written after
the fact: the tool mints the job's id itself — ComfyUI takes a client's
`prompt_id` in canonical UUID form — and appends `job <id>` and each
`file <name>` to `<room>/image-trail` *before* the server has them, so a
`serve` that dies at any point leaves a trail naming everything it left
there. A trail that cannot be written stops the job before anything is sent.
The next `serve` reads the trails of the rooms its sweep removes and, once
its config is loaded, takes each job off the queue and out of the history
with the files its record names, and deletes each recorded file
(`imagegen::forget_trail`). That makes the history clear the text above
proposed unnecessary: which entries were incognito's is exactly what the
trail writes down. A server that is down at sweep time is said at `warn`;
its own restart empties both.

The close paths (End, the idle reaper, shutdown) never read their own trail:
the tool deletes per job and says in its result what it could not, so the
residue is bounded and announced; only a `serve` that died leaves a trail for
the next one to act on. An output the server files anywhere but its temp
directory is said the same way rather than skipped.

One copy is accepted rather than removed: ComfyUI's executor cache keeps the
last job's node inputs — the prompt among them — in memory until the next job
replaces them or the idle unload (`unload_after_secs`) frees them. RAM only,
gone on reuse or restart: the footing §6.2 accepts for llama-server's KV
cache.

---

### 6.4 Voice calls (amended 2026-09-28)

The v1 table said the worker logged transcripts at `info`; measured, the
larger trace was pipecat's own logging. The worker never configured loguru,
and `pipecat.runner.run` re-adds a `DEBUG` sink on start, so every call's
transcription and every spoken sentence reached the journal — 235 such lines
in the fourteen days before the change. The mecha side already fit: a call
that names a chat is a hosted turn in it (`VoiceHost::speak`), an incognito
conversation has no `Session` to record into, and a closed key comes back
`Closed` rather than as a new, recorded chat. What was missing was the worker.

- **The silence** (`worker.py`'s `Unlogged`). While any incognito call is
  live, the `pipecat` namespace is disabled at loguru's core —
  `logger.disable`, not a sink filter, because the runner's `logger.remove()`
  would discard a filter silently. Counted, so the first of two overlapping
  calls to end does not lift the second's silence. Process-wide on purpose:
  an ordinary call alongside loses all of pipecat's lines for the overlap —
  its warnings and errors as well as its words — and a
  filter keyed on the call's context leaks on the first task started outside
  it. The worker's own lines that carry words keep their measurements and
  lose the words (`journal.withheld`, which since 2026-10-04 holds for every
  call, incognito or not, as does a sink that drops pipecat's text-bearing
  DEBUG lines; `scripts/voice/journal.py`). Since then a line keeps the
  length of what was said (`<N chars>`) where it used to say
  `<withheld: an incognito call is live>`. That was a constant, and it
  announced the very fact this section promises no line says. No line says
  an incognito chat was spoken into, redacted or not: the worker's call-start line reads as a
  call that named no chat (`session_line`), its affect latch — once per
  answer, `worker.py`'s own record and so outside the silence — is not
  written for such a call, and the facade's refusal path logs nothing for
  an incognito key, since its message names the kind of chat.
- **The voice stamp** (`brief::VoicePresence`, `~/.mecha/runs/voice.json`)
  is not written for a turn into an incognito chat (`stamp_presence`),
  decided by the key before the gate, so a refused call leaves none either.
  It outlives the chat on disk, and every ordinary run started within the
  call window records it in its own situation brief — the fact of the call,
  written into another chat's transcript.
- **The door** (`serve::forward_offer`). A worker logs a call from the
  moment it holds the offer, so a vouch checked at the facade would come
  after an old worker had already written the words. `mecha serve` therefore
  asks the runner `GET /mecha/unlogged` before it forwards an offer naming
  an incognito chat; anything but `{"unlogged": true}` is a `409` and the
  worker never sees the offer — not the chat's key, not a word. With the
  vouch, serve adds `"unlogged": true` to the answer, and the page
  (`voice-core.js`'s `refusesAnswer`) sets no remote description, so lets no
  media flow, without it — so a `mecha serve` too old to ask is refused too.
  The worker's `OfferSilence` holds the silence while the runner handles the
  offer, whose error path logs the whole request at DEBUG. An answered offer
  whose browser never connects ends at `CONNECT_DEADLINE_SECS` (90 s) rather
  than the fifteen-minute idle timeout, so the silence it holds is released
  with it (measured on the deploy, 2026-09-28: a synthetic offer held it for
  the full fifteen minutes). Both sides call a
  name incognito on its prefix, before validating it (`offers_incognito`):
  serve refuses a prefixed name `valid_key` rejects, and the worker holds the
  silence for one and ends the call rather than answer it in the facade's
  recorded slot — so the two can never disagree in the direction that logs.
- **The claim** (`X-Voice-Unlogged: 1`), per turn. Sent only from inside the
  silence, and checked there with a raise rather than an `assert`. The
  facade's gate (`spoken_turn_may_enter`) admits a spoken turn into an
  incognito chat only with it, reading anything but exactly `1` as no claim.
  Behind the door it is the second line, not the first; `VoiceHost::speak`
  applies it before its barge-in, so an unvouched turn does not stop the
  chat's run in flight on its way to being refused.
- **The page** hangs up the call when the chat ends, clears the overlay's
  words, and drops the uplink ring (`voice-core.js`'s `dropRing`) — the
  ring is audio of what was said, and it outlives calls on purpose. A switch
  into or out of an incognito chat ends a live call too, since a call is
  bound to the chat it was opened in, and the overlay's "nothing is kept"
  reads the call's own kind, captured at connect, never the page's.
- **What it does not change.** `--voice-yes` travels with a spoken turn here
  as in any hosted chat — the owner's ruling of 2026-09-28: the owner is
  speaking, and the interlock and the outbox sit ahead of the approver
  either way. Audio crosses the tailnet to
  the worker and the STT and TTS servers and is kept by none of them.

## 7. The page

- **New incognito chat**, beside **+**, with its own icon.
- A banner that does not scroll away: *Incognito — nothing from this chat is
  kept. It ends when you tap End, or after 30 minutes idle.*
- **End** in the header; after it, the page shows that the chat is gone and
  offers a new one. There is no "earlier" entry to reopen.
- The model chip offers only local models (amended 2026-09-28, §6.1); the voice-call button is present
  (amended 2026-09-28, §6.4) and its overlay says the call keeps nothing; dictation stays.
- An edit's **Edit** button works as in any chat — inside the tmpfs folder.

---

## 8. How we know

A test drives an incognito session through the real `serve` routes, with a
unique **canary string** in the prompt, in an uploaded file's name and bytes,
and in an image prompt against a fake image server. After close, it scans:

- the whole test `MECHA_HOME` (sessions, work, learning, outbox, rules);
- `$TMPDIR` and `$XDG_RUNTIME_DIR`;
- the fake image server's recorded requests for a history delete and temp
  deletions;
- captured stderr, at the default log level.

Any hit fails. The negative is checked for vacuity the same way: the same run
as an *ordinary* chat must find the canary in the transcript, or the scan is
looking in the wrong place.

Unit tests beside each mechanism: the withheld set (an outbox route and a
non-read-only MCP tool are absent; a subagent inherits the absence; **a tool
registered under a name incognito has never heard of is withheld** — the test
that fails against a hand-written list); the
cloud-provider refusal **and the absence of a failover wrapper on the
incognito provider**; the tmpfs check; the crash sweep, including the image
server's history clear; `no-store` on every incognito route.

R3's exceptions are the scan's only sanctioned hits under the mecha home: a
persona under `personas/` and a library entry under `imagelib/`, each locked,
and each only where the run called the tool or pressed the button. The scan
must not exempt those directories wholesale — the canary text in any other
file there is still a failure.

---

## 9. Build order

0. **Fixes worth having in every chat** (independent, first; built in the PR
   after #307): each served session spills into its own directory under
   the mecha home (`tool::session_spill_dir` — not "removed at run end", as
   this line first said: a spill is re-read on later turns of the same
   conversation, so its lifetime is the session's; and not inside the
   workspace, which review found turns the jail's spill exception into an
   escape through a planted symlink), and `mecha work clean` ages spilled
   output out after a week; `log_dropped_reasoning` keeps its
   content-free fields (`reasoning_chars`, `looks_like_tool_call`,
   `finish_reason`) at `warn` — an empty turn is in no transcript, so that line
   is the only default-level record it happened — and moves the 400-character
   `tail` to `debug`, where the full reasoning already is;
   `reflect` and `distill` honour
   `SessionKind::Test` for *admission* (the situation stamp must still not
   read `meta.kind` — `the_miner_reads_the_matched_keys_and_never_the_jail_or_the_kind`).
1. **The session with no `Session`**: the incognito door, the `Option` through
   `begin_turn`, the titler and the situation brief, the lifecycle and the
   30-minute timeout, the crash sweep.
2. **The tmpfs folder** with its spill directory, and the `statfs` check.
3. **The withheld set**, the local-only refusal, and the search notice.
4. **Images**: `server_temp_dir` and temp-file deletion; ComfyUI on a tmpfs
   temp directory.
5. **The page**: door, banner, End, local-only chip (amended 2026-09-28, §6.1), and — amended
   the same day — a voice call (§6.4).
6. **The canary test** — written with step 1, green only when step 5 lands.
7. **mecha-graph's unrecorded read path** (other repository), then graph reads
   come off the withheld list.

---

## 10. What incognito does not promise

- **Swap.** 15 GB of swap is configured on this box. RAM pages, tmpfs
  included, can be written there under memory pressure. The fix is zram or
  encrypted swap; `mecha doctor` should say which this machine has.
- **What leaves on purpose.** A search reaches the engine; a mail read reaches
  the provider; a downloaded picture is the owner's.
- **A `debug` log level.** `MECHA_LOG=debug` logs content by design, for
  diagnosis; incognito's promise is made at the default level, and the page
  says so if `serve` runs at `debug`.
- **The voice worker at a raised level.** Its silence covers pipecat and its
  own words at every level, but a debugging patch that logs words from a new
  line in `worker.py` is outside it until it goes through `journal.withheld`.
- **That a voice call happened.** The worker's journal still has a call's
  connect and disconnect lines, as for any call, and pipecat's lines are
  absent for as long as it lasts — a gap a careful reader could take for an
  incognito call. No line names the chat, says it was incognito, or carries
  a word. Closing the gap would mean silencing pipecat for every call.
