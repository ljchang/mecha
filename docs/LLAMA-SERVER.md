# llama-server: the operational reference

Everything mecha and mecha-graph both depend on about the local inference
server, written down on 2026-08-20 when the two stopped running separate
engines. Most of it was learned by measuring something that had already gone
wrong, so each item carries the measurement rather than the conclusion alone.

The flags themselves live in the start scripts — `scripts/start-router.sh` for
the chat models since the router was installed on 2026-09-27 (§Router mode),
and `scripts/start-moe-mtp.sh` and its siblings as the rollback; this file is
the reasoning and the numbers.

## Three servers, one model each

llama-server holds **one model per process**. So:

```
:8080   qwen3.6-35b-a3b   chat/agent    mecha's [providers.local], mecha-graph's extractor
:8081   an embedding model              mecha-graph's embed + retrieval — on demand since 2026-09-29 (DOCUMENT-EXTRACTION-DESIGN.md §7)
:8085   paddleocr-vl-1.6  document OCR  mecha's document_read — on demand (§Document OCR)
```

Pointing both at one port silently sends embedding requests to the chat model.
There is a test asserting `DEFAULT_EMBED_URL != llm::DEFAULT_BASE_URL`.

Router mode (below) keeps this true — each loaded model is still its own
child process — and keeps the embedder out of the router on purpose.

**Why ollama was removed.** It ran its own `llama-server` underneath, so the
choice was never about the engine — only about who sets the flags. What it
cost: a second 29 GB copy of the same 35B model (57.5 GB of a 121 GB pool for
one model), a *different quantisation*, a **chatml** template override
(`--no-jinja`) that made per-request template controls inert, `--context-shift`
silently mangling transcripts, no `--spec-type` speculation, no
`--reasoning-budget`, and `presence_penalty 1.5` inherited from a Modelfile.
Measured cost of the contention: mecha's interactive generation ran at **28
tok/s against a recorded 79.8 baseline** while the graph's nightly ran, and
nothing anywhere reported it.

## Slots and context

**`-c` is the budget across ALL slots, divided evenly.** `-c 262144 -np 4` is
four slots of 65,536, not four of 262,144. Past the real per-slot limit the
server context-shifts instead of erroring, the model sees a mangled transcript,
and the symptom is empty completions that look like a model failure (found
2026-08-05, the empty-EndTurn deaths in the k=5 compaction runs).

The number `[providers.local] context_window` must equal is **`CTX / NP`**, the
per-slot window — not `CTX`. Before `-np` moved off 1 these were the same
number and the distinction cost nothing to ignore.

Confirm it from the startup line rather than from arithmetic:

```
srv load_model: initializing, n_slots = 4, n_ctx_slot = 262144, kv_unified = 'false'
```

`kv_unified = false` (the default whenever `-np` is passed explicitly) means each
slot owns its own KV cells and no slot can evict another's. Do not pass `-kvu`.

## What the KV cache actually costs

The arithmetic that seemed not to work — "41 layers × 2 KV heads × 512 × 2
bytes = 82 KiB/token, 2.6× more than measured" — was right per layer and wrong
about the layer count. **Qwen3.6-35B-A3B is a hybrid model.** The GGUF carries
`qwen35moe.full_attention_interval = 4` and a family of `qwen35moe.ssm.*` keys,
and counting tensors settles it:

```
layers with attn_k (full attention, KV grows with context):  11   (3,7,11…39, and 40)
layers with ssm_*  (gated DeltaNet, constant-size state):    30
```

Only 11 of 41 layers hold a KV cache. Per token, per full-attention layer:
`n_head_kv(2) × (k_len 256 + v_len 256) × bytes`.

| KV type | per token | 262,144 tokens |
|---|---|---|
| **f16** (default) | **22.0 KiB** | 5.5 GiB |
| q8_0 | 11.7 KiB | 2.9 GiB |
| q4_0 | 6.2 KiB | 1.5 GiB |

Plus a constant **~64 MiB per slot** of SSM recurrent state, flat in context
length — so adding a slot is nearly free and adding *context* to a slot is what
costs.

This also explains a number that looked surprising: generation holds **63 tok/s
at 108k context against 92 at 1k**, where a dense 35B would fall much harder.
Only 11 layers do O(n) attention work per token; the other 30 are O(1)
recurrent updates. **Long context is cheap on this model in a way it is not on
a pure-attention one.**

KV stays at f16 deliberately. q8_0 would halve the growing part, but the memory
is available and the property being protected is exact long-context retrieval —
a needle at 21% depth in a 188,546-token prompt was retrieved exactly. An
embedder's or a retriever's quantisation error has no sampling step to absorb
it.

## Measured: what slots buy

Re-measured 2026-08-20 on a quiet machine, **262,144 per slot in every arm**
(the 2026-08-10 table compared arms at different `-c`, which is where its "12%"
came from), 300 generated tokens, single-stream median of 3:

| | single-stream | 4-stream throughput | memory |
|---|---|---|---|
| `-c 262144 -np 1` | 88.56 | 85.70 | 43 GB |
| `-c 524288 -np 2` | 85.51 | 107.39 | 40 GB |
| `-c 1048576 -np 4` | **83–85** | **135–140** | 53 GB |

The memory column's method is not recorded, so it does not reconcile with
later readings from this page alone. On 2026-10-02 `nvidia-smi` gave
**41.5 GiB** for the `-np 4` server's GPU memory alone; host memory —
including a prompt cache that fills over hours and never shrinks (`-cram`,
below) — is outside that figure. `hardware.md` cites the `nvidia-smi` figure
and says what it leaves out.

Four slots cost **~5% of single-stream speed** and return **~1.6× throughput**.
On a 500-token answer the interactive cost is under a second.

The return is 1.6× and not 4× because generation is bandwidth-bound and
`--spec-type draft-mtp` is exactly what batching dilutes — the speculation that
makes one stream fast (~0.7 draft acceptance, mean accepted length ~3.1) has
less to offer four. That is not a misconfiguration.

**The second reason for `-np 4` is the load-bearing one:** `mecha batch` and
`mecha eval` have both defaulted to `--concurrency 4` since they shipped.
Against one slot that was not merely capped — it was *worse than serial*, four
conversations round-robining through a single KV cache, each evicting the
previous one's prefix on arrival. The 341 "making room for prompt cache entry"
evictions in the journal between Aug 19 and Aug 20 are that. `-np 4` does not
add a capability; it stops defeating one that already shipped.

## How to measure it — two tests, two different things

**`scripts/bench-slots.sh` — throughput.** Uses `/completion` with
`ignore_eos` so every run generates exactly `n_predict` tokens, and reads the
server's own timings so nothing measures curl.

> **Measure throughput by wall clock and nothing else.** llama-server times a
> request only while it is *running*, so summing its per-request rates hides
> queue wait entirely. At `-np 1`, four serialized streams each report their
> full solo rate and the sum reads **350 tok/s** — on the one configuration
> that cannot run them concurrently. That number nearly became evidence that
> slots are unnecessary. The script prints both and labels which is which.

**`scripts/affinity-test.py` — prefix reuse.** A multi-turn conversation with a
large stable prefix. **A throughput benchmark structurally cannot see slot
affinity**, because it sends independent prompts — precisely the workload with
no prefix to lose. The metric here is not tok/s at all; it is
`prompt eval time = … / N tokens` staying small across turns:

```
turn  1:  prompt eval  7728 ms / 14715 tokens    ← cold start, expected
turn  2:  prompt eval   259 ms /    48 tokens    ← only the new tokens
turn 12:  prompt eval   318 ms /    97 tokens
```

And the standing rule from `start-moe-mtp.sh`, which survived its own reversal:
**measure tokens/sec after restarting, not just that the server came back up.**
A server that loads while memory is contended stays slow for its whole life —
whatever placement decision is made at load is never revisited.

## Flags that cost something to learn

- **`/slots` is read by a scheduled job, and by the situation brief.**
  `brief::read_slots` records occupancy on delegated, trigger and web runs
  against a `kind = "local"` provider, unread (never idle) on the same
  shapes the script refuses. `scripts/model-idle.sh` (the
  daytime mail sweep's `ExecCondition=`) asks `GET /slots` whether any slot
  is processing before it lets background work onto the model. llama-server
  serves it by default (`llama-server --help`, the build installed here on
  2026-09-23: `--slots, --no-slots … (default: enabled)` — re-check after an
  upgrade, and pass `--slots` in the start script if that default ever
  flips); a flag change that disables it (`--no-slots`), or a
  release that reshapes the slot JSON (renames `is_processing`), makes that
  unit fail, not skip — deliberately, so `mecha doctor` says so instead of
  the sweep going quiet.

- **`--cache-idle-slots` is deliberately absent. Do not add it.** It saves an
  idle slot to the prompt cache on a new task *and clears it*, so the slot
  holding a live conversation's prefix is wiped, LCP similarity finds nothing,
  and slot selection falls through to LRU — onto a cold slot. Measured over one
  TUI session: 3 of 25 turns re-prefilled the whole transcript, the worst
  costing 20.5 s for 29,570 tokens. Removing it: 1 LRU selection in 44 (the
  cold start), 48–106 tokens re-prefilled per turn instead of 15,000, and
  throughput unchanged (84.92 vs 84.99 single, 135.32 vs 140.33 4-stream). It
  bought nothing and cost the thing slots exist to protect. mecha's own cache
  lens is what caught it.
- **`-cram` (prompt cache) defaults to 8192 MiB.** All in MiB: a full 262k
  slot's KV is 5,632 (22.0 KiB × 262,144 at f16, §What the KV cache actually
  costs), so the default holds one (1.45), and it thrashed: 341 evictions in a
  day, under the single slot §Measured: what slots buy describes. It ran at
  32,768 from August, with zero evictions at first; by 2026-09-28 it sat full,
  evicting (118 in three days; entries: median 536, mean 1,319, p90 3,627, max
  7,855), and a full 32 GiB left image generation no room beside a loaded model.
  **It is 16,384 since that day, the owner's ruling** — about 30 median entries
  (16,384 / 536) or 12 mean ones (/ 1,319), and 2.9 full slots (/ 5,632). The
  cache fills over hours and never shrinks while the model stays loaded, so size
  it against what else must fit, not against a fresh start.
- **`--reasoning-budget` is a server flag; the per-request `reasoning_budget`
  field is silently ignored by this build.** ollama's runner never passes the
  flag, so a model served through it reasons unbounded.

  **Be careful what you attribute to that.** This flag was added on 2026-08-07
  believing it fixed "non-terminating reasoning", and that diagnosis was
  *retired on 2026-08-10*: replay showed the empty turns were tool calls
  emitted before `</think>` closed, with `reasoning_content` unparsed by the
  harness — `finish_reason: "stop"`, no content, no `tool_calls`, and no token
  budget involved at any point (CHANGELOG 0.1.2). The flag is harmless and
  stays. The stale explanation survived in this script's comments for ten days
  and was still being repeated on 2026-08-20, which is the actual lesson:
  a retired diagnosis left in a comment gets re-derived as fact by the next
  reader.

  What mecha-graph's 300 s extraction timeouts under ollama were *actually*
  caused by is **not established**. The measured contributor is contention —
  two copies of the model on one GPU put interactive generation at 28 tok/s
  against a 79.8 baseline, which turns a documented 45 s/episode into minutes.
  Unbounded reasoning is a plausible additional factor and was never isolated.
- **`--load-mode mmap --lazy-mode on` keeps Qwen4's per-layer embeddings on
  disk.** The table is 10,986 MiB, the whole second part of each quantization
  in the pinned revision, and a token reads only its own row. Neither flag's
  default does it here: `load-mode auto` did not map the table's file on the
  GB10's CUDA build, so the table was copied into memory whole (11,547 MiB
  held after the load). With both flags (b12977, 2026-12-05, this preset at
  384k), the server held 1,652 MiB after the load and 11,382 against 19,350
  after the same prompts. At most 2,100 MiB of the table was resident at once,
  over needles at 60k, 131k, 262k and 360k (8/8 each), and 2 MiB after the
  360k run, the kernel having taken the page cache back. Prefill was 2,066
  against 2,052 tok/s at 8k and 1,891 against 1,919 at 64k, decode 58.1
  against 58.9 (medians). Only the Qwen4 preset sets them
  (`catalog::Entry::lazy`); every engine on the GB10 knows both flags, back to
  a build of 2026-10-27. Measured on CUDA only.
- **`--jinja` uses the model's own chat template**, and without it every
  per-request template control is silently inert.
- **`-np 1` is not the defence against the `-c` division trap.** Setting `-c`
  to `slots × window` deliberately is.

## Vision — a model is two files

**Every model this repository serves is multimodal, and on 2026-08-21 every
one of them was being served text-only.** The symptom is a model that answers
"I don't have the ability to view image files directly", which reads as a
limitation of the weights. It is a flag nobody passed.

The weights hold the language model. The vision tower ships beside them as a
separate **`mmproj-*.gguf`** in the same repository, and `--mmproj` must name
it. Three things conspire to hide this:

- **`--mmproj-auto` defaults to enabled**, so the flag list looks handled. It
  only fires for `-hf` downloads. Every script here uses `-m <path>`, so the
  default does nothing exactly where it is needed.
- **`GET /props` answers a different question than the one being asked.**
  `modalities.vision` reports what is *loaded*, never what the architecture
  supports. A multimodal model with no projector reports `false` and is
  indistinguishable from a text-only one.
- **Nothing fails.** The server starts, answers, and serves well. There is no
  error to find.

### How to tell a multimodal GGUF from its metadata

Three independent tells, none of which requires loading the model:

| Key | Multimodal |
|---|---|
| `general.tags` | contains `image-text-to-text` |
| `<arch>.rope.dimension_sections` | present — mRoPE, e.g. `[11, 11, 10, 0]`. A text-only model has none. |
| `tokenizer.chat_template` | handles `image_url` items and emits `<\|vision_start\|><\|image_pad\|><\|vision_end\|>` |

And the confirming absence: **no vision tensors in the file.** Qwen3.6-35B-A3B
carries 750 `blk.*`, `token_embd`, `output`, `output_norm` and nothing else.
All three tells said "multimodal"; the tensor list said "half of it is
missing".

### What it costs, measured

Sending the screenshot that started this (a photo of a laptop screen) through
`/v1/chat/completions` as an `image_url` data URI:

| | raw | resized |
|---|---|---|
| file | 2222x1548, 5.7 MB PNG | 1568x1092, 179 KB JPEG |
| `prompt_tokens` | **294** | **294** |
| wall clock | 9.4 s | 5.9 s |
| text read back | correct, verbatim | correct, verbatim |

*Superseded 2026-09-27; kept because the next reader would re-derive it.*
The table above read as "the server tiles to a fixed count", and on llama.cpp
`95887577` with a Qwen-VL projector (`qwen3vl_merger`, 16 px patches merged
2×2, so one token per 32×32 px) that is not what happens: the count scales
with the image's area, between Qwen's floor and ceiling (8 and 4096 tokens by
default, `clip.cpp` `set_limit_image_tokens`). Measured with
`scripts/vision-probe.py` on `qwen3.8-27b-uncensored` — `prompt_tokens` with
the image minus the same request without it:

| image | image tokens | from the geometry |
|---|---|---|
| 320×240 | **82** | 10×8 = 80 |
| 800×600 | **477** | 25×19 = 475 |
| 1568×980 | **1521** | 49×31 = 1519 |

So a full screenshot costs ~1100–2400 tokens after mecha's cap, not 294, and
resizing *does* buy context — the cap at the door (`mecha_core::image`, 1568
px long edge) bounds it at ~2400. It still pays mostly on the wire and in the
session file, which is why the cap is at the door rather than per turn: the
transcript is append-only and every turn resends the whole history, so the
resize is paid once and the saving is collected on every turn afterwards.
Why the 2026-08-21 measurement read 294 for both is not re-derived.

- **`--image-min-tokens` / `--image-max-tokens`** bound what one image may
  cost. Every Qwen preset sets `image-min-tokens = 1024` (`start-router.sh`
  `qwen_vision`): Qwen's default floor of 8 lets a small image shrink until
  grounding fails, and the build warns so at every load (llama.cpp #16842).
  Measured before the floor, the 320×240 probe grounded 7 of 8 boxes at mean
  IoU 0.76 against 0.93–0.94 for the two larger sizes. No max: mecha's
  largest image is under 4096. Gemma sizes its own (70–1120) and never warns.
- **The `max_tokens` trap above is worse here.** Vision prompts reason
  longer: at `max_tokens: 300` this returned 300 tokens of
  `reasoning_content` and an empty `content`. The rule is unchanged and bites
  sooner.
- **`--mmproj` and `--spec-type draft-mtp` coexist.** Verified on gemma-4-E4B
  with a control: the `[spec] failed to measure draft model memory` warning
  appears with and without `--mmproj`, so it is not caused by the projector.

### The guard

`scripts/mmproj.sh` is sourced by every start script here. It resolves
`mmproj-BF16.gguf` then `mmproj-F16.gguf`, and when neither is present it
**exits with the `curl` that fetches it** rather than starting. Refusing is
the decision: starting anyway is what produced four servers quietly without
eyes. `--no-mmproj` is the explicit way to ask for a text-only arm.

A shared function rather than a line per script, because a line per script is
precisely how gemma-4-26B ended up with its projector sitting on disk, unused,
from the day it was downloaded.

### And config has to agree

`[providers.X] vision = true` is what makes mecha *send* an image; a loaded
projector alone changes nothing. `provider::preflight` reads `/props` once at
startup and warns in **both** directions, because they fail differently:
declared-but-not-served silently degrades every image to a line of text, and
served-but-not-declared means a projector is loaded, paid for in memory, and
never used. Warning rather than refusing — a preflight that can stop a working
machine from starting is one people turn off.

## The request contract

- **`max_tokens` must exceed `--reasoning-budget` (4096), comfortably.** Below
  it, the thinking block consumes the whole allowance and the reply arrives as
  **HTTP 200 with an empty `content`** — which reads as "the model had nothing
  to say". Measured: at `max_tokens` 1024, 1024 tokens of reasoning and no
  answer; at 8192, `finish_reason: stop` and valid output. Any client here
  should refuse an empty completion by name rather than treat it as data.

  **"Comfortably" is 32,768, and it is free.** That is Qwen3.6-35B-A3B's own
  recommended output length for most queries (81,920 for hard ones);
  Qwen3.8-27B budgets the halves separately — 262,144 reasoning, 131,072 final
  response — which is the same split `--reasoning-budget` and `max_tokens`
  make, with numbers two orders of magnitude larger than this repository was
  using. `provider::LOCAL_MAX_TOKENS` is the one place it is written down,
  because four call sites had four different literals and the reflector, the
  distiller and the eval judge all sat at exactly 4,096 — the worst possible
  value, leaving nothing for an answer once thinking has run.

  Measured here 2026-08-29, eight samples on a deliberation-shaped task:

  | `max_tokens` | completion tokens | empty replies |
  |---|---|---|
  | 2048 | 2048, `finish_reason: length` | **1 of 1** |
  | 4096 | 1453–2876 | 0 of 5 |
  | 16384 | 2154–2855 | 0 of 2 |
  | 32768 | 2187–2707 | 0 of 2 |

  **The distribution does not move with the cap**, so raising it buys headroom
  and costs no latency. An early two-sample read suggested reasoning expands to
  fill whatever it is given; eight samples say that was variance, and the
  cheap-to-hold belief would have argued against the fix. What the cap changes
  is only whether a *long* input overflows: a modest task already spent 70% of
  4,096 in its worst sample, and `validate`'s followup probe — which re-asks a
  whole mid-task conversation — overflowed on nearly every call, had its
  silence graded as a bad answer, and manufactured two of three rule
  regressions before anyone looked.

- **An engine mecha installs is self-contained** (`mecha features enable`,
  since 7b-1): the official release under `~/.mecha/sidecars/llama/<tag>/`,
  every ELF's RUNPATH `$ORIGIN`, the CUDA runtime beside it, and a `current`
  link the units will name (7c). The arm64 CUDA release runs on the GB10
  (measured 2026-10-04, `FEATURES-DESIGN.md` §10.3). This box's engine is
  still the hand build below, read as provided and left alone, until the
  owner runs `mecha setup engine --adopt`: that measures the pin against it
  (router stopped for a few minutes), and only if it is no slower writes a
  `mecha-engine.conf` drop-in into each unit setting `LLAMA_SERVER` to the
  `current` link. The hand build below stays as the rollback (`mecha setup
  engine --rollback` removes the drop-ins); the drop-in is then the first
  thing to check when "which engine runs" is the question. After that,
  `mecha setup engine --upgrade` is the way to a newer llama.cpp: measured
  against the current build, `current` moved only on a win, `previous` kept,
  and `--rollback` one build back — the in-place `build/bin.prev` dance below
  is for the hand build only. Ask the router which build serves a model
  with `GET /props?model=<id>&autoload=false` → `build_info` — on
  2026-10-05 it answered `b1193-95887577` for the resident
  `qwen3.6-35b-a3b-uncensored`, the same build and commit the binary's
  `--version` reports (`build 1193, commit 95887577`); that pair is what
  `engine::build_info_is` is tested against.
- **Upgrading llama.cpp: the build tree *is* the deployment.**
  `~/.local/bin/llama-server` is a 72 KB dynamically-linked stub that resolves
  `libllama.so` / `libggml.so` from **the build tree its RUNPATH names**, not
  from `~/.local/lib` — whose copies are stale and load nothing. Ask the
  stub, don't trust this line: `readelf -d ~/.local/bin/llama-server | grep
  RUNPATH`. On 2026-10-02 it named **`~/llama.cpp-next/build/bin`**
  (`95887577`); `~/llama.cpp` (`c841aeeb`) is the tree before it. So `cmake
  --build` in the named tree replaces what a restart will run, and "rebuild"
  and "deploy" are not separable steps here. **Which rollback applies is
  decided by the trees, never by a version string** — a stub's `--version`
  names the commit it was compiled at, not the libraries it loads (on
  2026-10-02 the `.prev` stub reported `a4ce259` while loading `c841aeeb`'s
  libraries). Look in the tree the live stub's RUNPATH names:
  - **it has a `build/bin.prev`** — that tree was last rebuilt in place:
    restore `build/bin.prev` (the whole library set; its `VERSION.txt` names
    the commit it holds). Restoring the `.prev` stub here would go back two
    generations. An in-place rebuild must therefore always leave a
    `build/bin.prev`, and a rollback that consumes it leaves none.
  - **it has none** — the last upgrade swapped the stub to a new tree:
    restore `~/.local/bin/llama-server.prev`, which loads the previous
    tree's `build/bin`. That tree must still be whole; never delete or
    rebuild it while its stub is the rollback.

  On 2026-10-02 `~/llama.cpp-next` had no `build/bin.prev`, so the `.prev`
  stub (onto `~/llama.cpp`, `c841aeeb`) was the rollback. Every upgrade also
  appends one line to **`~/.local/bin/llama-server.upgrades`** — the date,
  the kind, the commits before and after — so the trees can be checked
  against a record; it does not exist yet, and the next upgrade starts it.
  It is the stopgap until FEATURES-DESIGN §10.3's side-by-side directories
  and ledger (step 7b) retire both it and this procedure. Either way a
  rollback has to be a file you restore, not a commit you would have to
  rebuild under pressure.

  **Replace the stub with `mv`, never `cp`.** Every llama-server here —
  `llama-local` (:8080) and the on-demand backends behind :8081 and :8085 —
  runs the same binary path, so while any one is up the file is busy and
  `cp` fails `ETXTBSY`. A rename swaps the directory entry and leaves each
  running process's inode alive, so a server that is up keeps serving old
  code until it next stops, rather than being taken down for an unrelated
  upgrade. The on-demand ones pick up the new binary at their next cold
  start, after at most ten idle minutes.

  Measured on the 2026-08-29 jump, `a4ce259` → `c841aee` (674 commits): all six
  sampling flags plus `--reasoning-budget`, `--spec-type`, `-cram` and
  `--mmproj` survived, `/props` reported the same geometry, and throughput was
  99.4–101.6 tok/s against 95–103 before — no regression. **Check tok/s, not
  that it came back up**, and check `--version` rather than the binary's mtime:
  the stub is byte-identical in size across builds.

- **Sampling is the card's *precise-coding* profile, set explicitly, and
  `/props` is how you know.** `start-moe-mtp.sh` passes all six values (temp
  0.6, top_p 0.95, top_k 20, min_p 0.0, presence 0.0, repeat 1.0) and its
  comment block is the authority on why that profile and not *general*
  (temp 1.0, presence 1.5) — almost everything this server is asked for is
  structured or exacting. Before that, the GGUF's metadata supplied the
  general profile with an off-spec `min_p` 0.05 while
  `[providers.local] temperature = 0.8` overrode the temperature from the
  client — a served-vs-requested blend belonging to neither profile. The
  client override is the part that bites from here: mecha **sends**
  temperature on every request, so `--temp` and the config value must agree
  or the model is silently un-tuned; both say 0.6 now, and only `/props`
  plus a request log can prove it stayed that way.
- **`response_format: json_schema` and thinking coexist.** llama.cpp applies
  the grammar *lazily*, after the thinking block closes — measured at 3,240
  chars of reasoning followed by schema-valid JSON. So a closed vocabulary can
  be an `enum` the sampler cannot violate, without giving up deliberation.
- **`chat_template_kwargs` (e.g. `enable_thinking`) requires `--jinja`.** Under
  a chatml override it is accepted and ignored. Note the corollary: a client
  that sends *no* template kwargs has no dependency on the model's template and
  survives a model swap.
- **`reasoning_effort` is each template's own vocabulary.** Read from the
  embedded templates of every GGUF the router served on 2026-11-23, and
  Qwen4's on 2026-12-05:

  | template | reads it | accepts | default |
  |---|---|---|---|
  | Inkling 2 Mini (base and graft) | yes | `none` `minimal` `low` `medium` `high` `xhigh` `max` (or a float in [0, 0.99], which mecha cannot send: the field is a string, and a quoted number misses the named-level map) | 0.9 |
  | Qwen3.8-27B (all three) | yes | `low` `medium` `xhigh`; `high` becomes `xhigh`; anything else raises | `xhigh` |
  | Qwen4-35B-A3B (2026-12-05) | yes, and `enable_thinking` beside it | `xhigh` `high` `low` `off`; anything else raises, `none` included. Only an entry may name one, never its preset: a preset's level meets every pass that turns thinking off (below), and nothing in mecha checks a preset for it | `high` |
  | Qwen3.6-35B (both), Gemma 4 | no | ignored | — |

  Qwen4's template also raises on a **conflicting pair**: `enable_thinking`
  false with any effort but `off`, or true with `off`. Both halves bite,
  because two sides send `enable_thinking`:
  - **llama-server adds `enable_thinking: true` itself** to a request that
    names none. So a provider whose effort is `off` turns every ordinary
    request into a 500, as measured on b12977 on 2026-12-05.
  - **mecha sends it only when a caller asks, and many ask for false**:
    every quarantined pass (`QuarantinedPass::no_thinking`, which covers
    roles, the camera read, persona asks and edits, GitHub summaries and the
    memory passes), the native memory passes, code mode's default, the voice
    director and the engine gate's probe. So any level but `off` sent
    beside it fails each of those with a 500, as every entry's level did
    until mecha stopped sending one there (2026-12-05). That covers mail
    triage, the front door, camera reads and every code-mode call, not just
    one feature.

  So a level for Qwen4 lives on the **provider entry**, never in its preset:
  llama-server merges a preset's level into every request, declined ones
  included, while mecha leaves an entry's level off any request that turns
  thinking off (`OpenAiCompatible::body`). There `enable_thinking: false`
  goes alone, and that is the template's `off`. A template that ignores the
  switch (Inkling) keeps its preset's level on those passes. On a
  single-model server there is no preset, so Inkling thinks them through at
  its default (0.9), not the entry's `low`: slower, and for the voice
  director, whose pass has a 2.5 s deadline, a timeout (the sentence goes
  out undirected). The drop is for every template, because the provider
  cannot tell which one it is talking to; on such a server, put the level
  on the server's command line instead. On an entry Qwen4 takes `xhigh`,
  `high` or `low`, never `off`: llama-server adds `enable_thinking: true`
  to every ordinary request, and `off` beside it raises.
  That shape, and a request with no kwargs at all, were measured to answer
  on b12977 (2026-12-05). The template sets its `high` default only after
  the conflict check, so a quarantined pass against this model is safe.
  `--reasoning-budget` also ends this template's thinking cleanly: at 64
  tokens it cut the reasoning short and the reply still finished.

  So mecha never translates `[agent] effort` into it: `max` would raise on
  every Qwen3.8 request. **The word belongs to the model, so it lives in the
  model's router preset** (`reasoning-effort = low`; owner, 2026-12-05).
  llama-server merges a preset's effort into every request for that model,
  and a request's own `reasoning_effort` overrides it. A word on a provider
  table reaches only the model that table names: a request the entry sends to
  another model (`--model`, a subagent profile's model, a persona binding)
  carries no effort, and that model's preset governs. On a single-model
  server, which ignores the request's `model`, such a request goes without
  the entry's word too: harmless, and the server's own default applies. A following default
  (`follow_loaded = true`) never carries its word to another model: when a
  different model is resident, the run takes the sibling entry that names it,
  and that entry's own table. The one table whose word could reach any
  template is an entry that names no `model`, since it asks the router what is
  loaded (`router::asks_its_server`), and a word one template accepts another
  rejects (`none` on Qwen4, `max` on Qwen3.8), so mecha refuses
  `reasoning_effort` on such an entry when a run builds it. Where both a preset and the entry naming
  its model carry a level, they must agree: `router::sampling_mismatches`
  refuses the model otherwise, as it does a disagreeing temperature (R4).

  The GB10's presets name `low` for both Inkling arms (`start-router.sh`, and
  the catalog's entry, which must agree with it). On Inkling, `low` halved
  code mode's wall time (M9: 40/40, 60 s against 110 s a run) and shortened
  persona replies from ~730 tokens to ~160. A preset's `low` measured the same
  as the provider's on b12977 (2026-12-05): less thinking than the template's
  default, and the thinking switch still ignored.

  Qwen4 goes the other way: at its default `high` it often judges an agentic
  step too simple to think about, and its model card warns of exactly that.
  On the same code-mode suite (2026-12-05, b12977) it thought on 92 of 195
  turns and scored 36/40 at 13 s a run. With `reasoning_effort = "xhigh"` on
  its entry it thought on 146 of 220 and scored 40/40 at 27 s. The
  difference is four tasks, all lost at `high` (p ≈ 0.13 alone), but the
  thinking it bought was measured. Its longest single thought at `xhigh` was
  about 3,500 characters, well inside the preset's `reasoning-budget = 4096`.

  **A spoken turn may name its own level** (`spoken_reasoning_effort` on the
  entry; `ProviderConfig`). A persona's spoken turn marks its requests
  (`RunContext::spoken`, beside the 1,024-token cap), and the entry's spoken
  word goes in place of its everyday one, under the same rules: only to the
  model the entry names, never beside a declined thinking. Measured on Qwen4
  (2026-12-14, b13129, one slot, 20 spoken turns of two real calls, 80
  samples a level, from the request to the first spoken word): median 2.3 s
  and 5.5 s at the 90th percentile on the default `high`, 1.2 s and 3.2 s on
  `low`, under 0.1 s with thinking off. At `high` it thought on 79 of 80
  turns, a median 548 characters, so the cap did not bind; `low` halved
  that. What `low` costs the reply was not judged. (Of the 80 samples a
  level, a turn answered with a tool call has no first word: 2 at `high`,
  4 at `low`.) Only a persona's spoken turn is marked; the assistant's own
  voice turns are not. No preset check covers this word: a preset's level
  and a spoken level differ by design.

  **Every switch of level re-reads the whole chat.** Qwen4's template
  writes the level as the prompt's first line (`Reasoning effort is set to
  <level>.`, read from the served template on 2026-12-14), so a request at
  another level shares no cached prefix with the one before it. With a
  spoken level set, the first spoken turn after a typed one, and the first
  typed turn after a call, each read the chat from its first token: about
  5 s for a 10,000-token chat at the ~1,900 tokens/s this machine reads a
  prompt, and in proportion for a longer one. Inside a call the level does
  not change and the prefix holds. The timings above were taken after a
  warm-up at the same level, so they do not include that first read; it
  was not timed on a real switch.
  A wrong word is a template
  exception, which the server returns as a 500, which is retried as a server
  error before the turn fails; the server's journal names the value.
- **Ask what is served, do not assert it.** A single-model llama-server
  serves whatever is loaded and ignores the `model` field of a request, so
  naming a model there is not selecting one — it only decides what gets
  written down, and `GET /props` returns the real `model_alias`. **On the
  router (`:8080` since 2026-09-27) both halves invert:** the `model` field
  *selects*, and a bare `/props` is a placeholder (§Router mode) — reading it
  as the served model is what cost the graph nightly on 2026-09-27. Source
  `scripts/served-props.sh` and ask `served_model` / `served_props`.
  mecha-graph records the model that answered in `extract_state.model` for
  exactly this reason.

## Embeddings

The model is the embedder catalog's (`mecha-core/src/embedder.rs`), chosen by
`mecha embedder use` into `~/.mecha/embedder.choice`, which the launcher
reads; each entry carries its own flags. The record names a model's
projector (`--mmproj`) only while image learning is switched on, or when
`embedder use --pictures` asked for it: `mecha features enable` and `disable`
rewrite it and stop the server (`embedder::follow_image_learning`). Every entry gets
`--embeddings --embd-normalize 2`, and then:

```
embeddinggemma-2   -c 8192 -ub 8192 -b 8192
wemm-omni-5b       --pooling last -c 16384 -ub 4096 -b 4096   (+ --mmproj)
harrier            --pooling last -c 32768                    (no record: this)
```

- `--pooling last` for the decoder-only families (Qwen3-Embedding, Harrier,
  WeMM); EmbeddingGemma is an encoder whose GGUF pools by mean on its own,
  and `--pooling last` there returns worse vectors with nothing to say so.
- **An encoder must take a whole input in one physical batch.** A
  non-causal model cannot be fed a long input in pieces, so llama-server
  refuses one longer than `-ub` ("input (N tokens) is too large to process.
  increase the physical batch size"). EmbeddingGemma's `-ub 8192` holds an
  8,000-character passage with room; the graph is told to send no more
  (`MECHA_GRAPH_EMBED_MAX_CHARS`). Measured on the GB10, 2026-12-11: the
  default `-ub 512` refused a 1,354-token passage outright; 4096, 8192 and
  16384 gave the same retrieval and throughput (about 108 passages/s), at
  1.0, 1.6 and 3.2 GiB of GPU memory. 8192 is the smallest that holds the
  8,000-character cap's worst case.
- **The wording is the model's, and the client asks which model is
  served.** Each family wants its own query and passage form; mecha reads
  `GET /v1/models` before its first embedding and words its inputs for that
  alias, and a server that cannot say is an error, never a guess.
- `--embd-normalize 2` (L2) works on this build — vectors come back exactly
  unit-norm, so the "you must normalise manually" advice in older llama.cpp
  discussions does not apply here. Verify with a norm check, not by assuming.
- **A batch is one HTTP request, billed as a whole against `-c`.** A batch of
  ordinarily-sized inputs can overflow a context that every individual input
  fits in comfortably — this killed a full re-embed 348 s in, on a single
  9,292-token request. The client splits and retries on overflow, which
  converges on the one input that genuinely does not fit.
- Measured full re-embed of 27,140 vectors (20,444 episodes + 6,696 facts):
  **0.6B ≈ 9–10 min, 4B ≈ 27 min** and double the storage.

## Document OCR — on demand, behind a socket

`:8085` is PaddleOCR-VL 1.6 for `document_read` and `mecha document`
(`DOCUMENT-EXTRACTION-DESIGN.md`), and — like the embeddings server on :8081
since the same day, and unlike the chat router — it **holds no memory while
unused**: the owner's ruling of 2026-09-29. systemd owns the
port (`llama-ocr.socket`, enabled at boot); the first connection starts
`llama-ocr-proxy.service` (`systemd-socket-proxyd`), which requires
`llama-ocr.service` — the llama-server on `127.0.0.1:18085` — and the proxy
exits after ten idle minutes, taking the unneeded server with it. Units,
launcher and `install.sh` are in `scripts/llama/`; what runs is the copy in
`~/.local/bin` and `~/.config/systemd/user`, for the reason the embed launcher
gives.

- **A listening server is not a ready one.** `/health` is 503 while the model
  loads. The backend's `ExecStartPost` (`mecha-wait-healthy`) waits for 200
  *and* `"status":"ok"`, the unit is active only then, and the proxy is
  ordered after it — a caller's connection waits through the load rather
  than being forwarded into it. Cold start, measured: 2.96 s to `/health` ok
  (1.16 s with the files in the page cache), 3.66 s to a first page.
- **`--sleep-idle-seconds` is in this build and is not "nothing".** A
  sleeping llama-server frees the model and keeps its CUDA context: 189 MiB
  of GPU memory and 352 MB RSS measured on this model. A stopped process
  holds zero.
- **The idle time is the proxy's `MECHA_LLAMA_IDLE`** (default `10min`);
  change it with `systemctl --user edit llama-ocr-proxy.service`. A client
  holding a keep-alive connection holds the model up; mecha's pools for 5 s.
- **Loaded, it costs 2.6 GB of GPU memory** (0.9 + 0.9 GB BF16 weights, 576
  MiB KV for `-c 32768 -np 2`). A page is rendered to the projector's
  1,003,520-pixel budget (~103 dpi for Letter) and costs 1,253 prompt tokens.

## Router mode — one port, the model chosen per request

`scripts/start-router.sh` runs llama-server with no `-m` and a generated
`--models-preset`: one router process on :8080, one child server per loaded
model, and the request's `model` field choosing the child. `--models-max 1`,
because memory decides it. The design and the rulings are
`REMOTE-SURFACE-DESIGN.md` §14 (D12); mecha's side is `provider::router`.
Measured on 2026-09-26 against `c841aee`, unless a bullet names another build:

- **The section name is the model name.** The router overwrites `--alias`
  with it, so `[providers.*] model` must equal it — and in router mode that
  string *selects*, so a record naming it is naming what answered.
- **Swaps evict only an idle model.** A request for another model queues;
  the resident one finishes what it has in flight, is stopped (2.7 s), and
  the new one loads.
- **Load time is the disk.** Cold: Gemma 33 s, Qwen3.8 39 s. With the file
  in the page cache: 9 s (the uncensored arm's 20 GB). `mecha model use`
  measured 22–24 s partly cached.
- **Stopping the router stops the children.** SIGINT runs
  `server_models::unload_all`, which tells each child to exit over stdin and
  waits; a child that hangs is killed after `stop-timeout` (10 s).
- **The router offers every GGUF in the Hugging Face cache** — sixteen
  models here, embedders and an MTP-only draft file among them, each
  loadable by name with bare flags (no projector, default context). The
  script points `LLAMA_CACHE` at an empty directory; the children load by
  absolute path and never read it.
- **Bare `GET /props` is a placeholder:** 200 with `role: "router"`,
  `model_alias: "llama-server"`, `n_ctx: 0`. Every reader asks
  `/props?model=…` instead.
- **A GET naming a model loads it** unless it adds `autoload=false`; then a
  model that is not resident is a 400 `model is not loaded`. Every probe here
  — `preflight::fetch`, the brief's `/slots`, `model-idle.sh` — says
  `autoload=false`, or a health check would be the thing that swaps the model.
- **An unknown model is a loud 400** (`model 'x' not found`), where a
  single-model server silently answers with whatever it has.
- **The router looks a file up across every snapshot of its repo**, newest
  first (`hub_file`). A repo gains a snapshot each time a file is fetched
  from a newer revision, while files already on disk stay in the old one;
  a "first snapshot, then the file" lookup lost the Qwen3.8 Q4_K_M and its
  projector the moment the UD-Q4_K_XL was downloaded beside them.
- **Qwen3.8-27B, four builds, measured 2026-09-26** on llama.cpp `95887577`
  (single stream, 400 tokens, same prompt and flags): unsloth Q4_K_M 21.1
  tok/s at 0.38 MTP draft acceptance, UD-Q4_K_XL 22.9 at 0.45, HauhauCS
  uncensored Q4_K_P 26.8 at 0.57, huihui abliterated UD-Q4_K_XL 22.1 at
  0.42; all four read an image and passed a reasoning check. The same
  Q4_K_M was 18.2 tok/s at 0.36 on `c841aee` against 20.7 on `95887577`,
  both through `start-qwen38.sh` as a single-model server, back to back —
  that pair is the build's +14%; the 21.1 above is the same file on the
  new build through a router, a separate run.
  The router serves the UD-Q4_K_XL and both uncensored builds.
- **The Qwen3.6 uncensored arm speculates from a grafted head.** HauhauCS's
  conversion dropped the MTP head; it differs from production's file by
  exactly `blk.40.*` (20 tensors, 504 MiB), `block_count` and
  `nextn_predict_layers`, so `scripts/mtp-graft.py` copies the head across
  and `start-router.sh` serves the result with `draft-mtp`. Measured
  2026-10-02 on `95887577`, single stream, `-c 32768`, thinking off, warm:
  69.9 tok/s without speculation, 98.9 at n-max 3 (0.74 acceptance), 99.8 at
  n-max 2 (0.81). The stock head guesses the abliterated model's prose worst
  (0.47–0.52 at 3), which is why it drafts 2. Speculation changes speed, never
  output: the target verifies every drafted token. **A graft is derived, not
  downloaded**, so its file name carries all three inputs' hashes — both
  blobs and `mtp-graft.py` itself (`graft_path`): a re-upload or a script fix
  names a file not built yet, and the preset falls back to the plain file
  with the line that builds it, rather than serving the old graft under an
  unchanged alias. Grafts live in `MECHA_GRAFT_DIR` (default
  `~/models/mtp-graft`). A damaged graft does not fall back: the graft *is*
  the weights, so it fails the child's start; only an empty file is refused.
  **After any edit to `mtp-graft.py`, rebuild before restarting the router**
  — the edit retires the graft, and a restart without the rebuild drops the
  arm to ~70 tok/s with only a `warn` in `llama-local`'s journal. Nothing
  prunes retired grafts or `.partial` leftovers (~21 GB each): delete by hand
  every file in `MECHA_GRAFT_DIR` but the one the router's line names.
  Four slots with MTP are unmeasured (two attempts contaminated by a busy
  GPU); if they regress, drop the preset's two `SPEC` lines. **The first request of
  a fresh child is warmup** — 3–4× slower on the same prompts — so discard it
  before reading a rate.
- **`reasoning-preserve` is pinned in every Qwen preset**, because the new
  build flipped its default (#28174: "template default" → enabled) and the
  templates disagree about what unset means. Qwen3.6:
  `preserve_thinking is defined and preserve_thinking is true` — drop unless
  told. Qwen3.8 (all three builds): `is undefined or … is true` — keep unless
  told. Read out of each GGUF's header. Owner's ruling: keep.
- **Sampling is per model, in its preset.** Gemma runs on llama-server's
  defaults; the Qwens carry their model cards' values. Nothing sampling-shaped
  goes in `[*]`, or it silently retunes Gemma.

## Related

- `scripts/start-router.sh` — every chat model's flags, as router presets
- `scripts/start-moe-mtp.sh` — the single-model flags, and the history behind each number
- `provider/router.rs` — which model is resident, and following it
- `scripts/mmproj.sh` — the projector guard every start script sources
- `scripts/llama/` — the on-demand OCR server's units, launcher and installer
- `provider/preflight.rs` — one `GET /props`, checked against config
- `scripts/bench-slots.sh` — throughput
- `scripts/model-idle.sh` — the idle check that reads `/slots` before daytime background work
- `scripts/affinity-test.py` — prefix reuse
- `cache_lens.rs` — the per-run observer that caught the affinity regression
