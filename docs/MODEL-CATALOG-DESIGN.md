# The chat model catalog — designed 2026-10-19

The model chip (`REMOTE-SURFACE-DESIGN.md` §14, D12) switches between the
models the router already serves. On a fresh install that is one: `mecha
setup chat` writes a presets file with a single section, so the chip says
*"no provider follows a router, so there is nothing to switch"* and there is
no way from mecha to get a second model. The four-model router on the GB10
was built by hand — `scripts/start-router.sh`, a hand-kept `[providers.*]`
entry per model, `follow_loaded = true` typed into the config, and one graft
run from a terminal. A second machine (the owner's Mac, 2026-10-19) got the
same set by copying that box's notes over a cross-session message: eleven
files fetched by hand, a graft built from a script, five preset sections
appended to a file that `mecha setup chat` rewrites, and six provider tables
written in one edit. Every step was reviewable; none was mecha's.

This document is the design for making that a choice on the chip: **a short,
reviewed list of chat models compiled into mecha, each installed only when
the owner approves its download.**

## 1. What the owner sees

- `mecha model catalog` lists the chat models this build knows: for each,
  whether it is installed, what it would download (less what the cache
  already holds), what it holds in memory at this machine's tier, and
  whether it fits. A model that does not fit is shown with the reason, never
  hidden — "offered at the 64, 128 GB tiers" is an answer; a missing row is not.
- `mecha model add <id>` prints that plan and asks. Approved, it fetches,
  assembles, installs the preset, restarts the router under the same switch
  `mecha model use` takes, and writes the provider entry. `--use` then
  switches to it; `--yes` is the approval already given.
- `mecha model remove <id>` takes a catalog model back off the router. The
  files stay in the Hugging Face cache, which is the owner's (`hf` reads it
  too); the line says how much they hold and where.
- The chip lists catalog models it does not serve yet under **Available to
  download**, with the same three figures. Tapping one shows the plan and an
  **Install and switch** button — the approval — and the menu then shows the
  install's progress until the model is loaded.

## 2. Decisions

**C1 — The catalog is compiled in, never fetched.** Every entry is a pin a
reviewer committed: repository, revision, path, sha256 and size per file
(`recommend::Source::HuggingFace`, the shape every other model already
uses). A list fetched at run time would be a second supply chain with no
review, and an entry's preset lines are flags handed to llama-server. A new
model is a pull request.

**C2 — One entry is a whole serving decision.** An entry carries what the
GB10's router and config hold for that model, so nothing is left for the
owner to type: the preset section (its name is the alias, and the provider's
`model`), the files, the per-tier geometry (`ctx-size` and `parallel`, or
the production row's own geometry for a variant of it), the sampling and
draft lines, the provider fields (`context_window` = `ctx / parallel`,
`vision`, `temperature` only where the preset sets one — R4 refuses a
mismatch, so an entry whose preset has no `temp` has no `temperature`
either), and the memory arithmetic with its source.

**C3 — Offered by tier, with the figure said.** Each entry's geometry is per
tier, and a tier with no geometry is not offered. No entry asks more of a
tier than the production model already does there (a test holds it to a
tenth over): at 64 GB the 27B models get a 128k window, since the GB10's
256k would hold 34 GiB against production's 28. Its memory is a `recommend::Peak::Arithmetic` from the pinned
files plus the KV cache at that geometry, never measured on a machine it was
not run on (`recommend.rs`'s evidence rule). The router holds one chat model
at a time (`--models-max 1`), so "fits" means fits *in place of* the chat
model, beside the other slots — not beside another chat model.

**C4 — Installing is the owner's act, from a surface the owner holds.** The
CLI, and the chip through `mecha serve`'s owner door. There is no tool: a
model never chooses the model (§14), and it never chooses what is fetched
onto the machine either. The web route runs `mecha model add --yes` as a
child, as the chip's switch already runs `model use` (D4), so the page can
do nothing the terminal cannot.

**C5 — The catalog survives `mecha setup chat`.** Today `presets_text`
writes one section and the file says `setup chat` rewrites it. The installed
catalog models are recorded under the router's directory
(`~/.mecha/sidecars/router/catalog`, one id per line, written through
`write_owned`), and the presets file is always rendered as the base section
followed by one section per recorded id. `setup chat` changing the base
model keeps the catalog; `features enable --reinstall` keeps it.

**C6 — The router restart is the router install's.** Adding a section means
restarting the router, which stops the resident model — a switch, by D13.
`model add` therefore goes through `router_unit::install` with the installed
choice, after the downloads and after waiting for every run holding the
router to finish (the plan says it will). The install itself still declines
rather than waits (the gate's §10.3) for a run that starts in the instant
between, and the line says to run `add` again, the files kept. It takes
the switch across the restart, waits for `/health`, and checks the base
model loads. The model that was resident before is loaded back after unless
`--use` names the new one. Nothing is fetched while the switch is held:
downloads happen first, so hours of fetching never hold every run.

**C7 — A grafted file is hosted, not assembled on each machine.** One
entry, the uncensored Qwen3.6-35B-A3B, ships upstream without its MTP head;
the GB10 serves it with the production model's head grafted on
(`scripts/mtp-graft.py`, #516). Both inputs are pinned, so the output is
deterministic: built on the owner's Mac on 2026-10-19 it was byte-identical
to the GB10's (`8290c5ba…`). (The Qwen4 graft of §4 is hosted without
that second build; its pin is the only record of its bytes.) All three sources — Qwen's original, HauhauCS's
uncensored weights, unsloth's MTP conversion — are Apache 2.0, which permits
redistributing a modified file with the license and a statement of what
changed. So the graft is hosted at
`mecha-factory/Qwen3.6-35B-A3B-Uncensored-MTP-GGUF` (the owner's decision,
2026-10-19), its card naming both inputs by revision and sha256, the script,
and the credits, with Qwen's LICENSE beside it; the entry pins that file like
any other. The alternative — a hash-locked Python environment on every
machine that installs it, a second 22 GB download for the donor, and a
minute's assembly checked against the same sha256 — bought nothing the pin
does not already guarantee. There is no "serve it without the head"
fallback: the preset's draft lines would fail the child's start.

**C8 — The default entry follows the router once there is a choice.**
`follow_loaded = true` is what lets a default run take whichever model is
resident. `model add` writes it on the owner's table that names this router
(shown, and in the same confirmation) when there was none, because the
second model is the moment the flag starts to mean something. A table
naming the router that the owner has pinned some other way is left alone
and the line says what a switch will not reach.

**C9 — Provider entries come from the pin, not from `/props`.** `setup chat`
reads its provider back from the router because the model it installs is
loaded at that moment. A catalog model is not: asking `/props?model=<alias>`
for an unloaded model loads it (CLAUDE.md, the local model server), which is
a switch nobody asked for. The entry's own fields are written, and the
mismatch checks that already run at a switch (R4's sampling, the preflight
on the first run) read them against the server.

## 3. Not in scope

- A catalog fetched from a server, or entries the owner adds to it. A model
  outside the catalog is still `mecha setup chat`'s *a GGUF you already
  have*, or a hand-written preset on a router mecha did not install.
- Two chat models resident at once. `--models-max 1` stays; sizing a pair
  is by hand (§14).
- Deleting the downloaded files. They are in the shared Hugging Face cache;
  `remove` says how much they hold.
- Engine compatibility checks per entry, past one floor. Every catalog file
  is a plain GGUF the pinned llama.cpp loads; the first five entries' draft
  lines were checked on Metal and on the GB10's CUDA before they were added
  (§4). The later entries were measured on the GB10 only, so
  `qwen4-35b-a3b`'s MTP draft has never run on Metal, though a Mac at
  128 GB is offered it; its entry says so. The floor is
  `Entry::min_engine_build`, for an entry newer than an engine mecha has
  shipped (`inkling-2-mini`, b12611; `qwen4-35b-a3b`, b12977;
  `muse-glimmer-1.5-30b`, b13523). `add` asks
  the router's engine its `--version` before anything is fetched
  (`catalog::engine_refusal`) and refuses an older build, or one whose
  build it cannot read.
- Hand-built routers. A router mecha did not install is the owner's: `model
  add` prints the section and the provider table to paste, and changes
  nothing.

## 4. The first five entries

All from the GB10's router (`mecha-b5`, 2026-10-19), and each loaded,
answered and drafted on the owner's M-series Mac the same day:

| id | files | tiers | ctx × slots | draft acceptance on Metal |
|---|---|---|---|---|
| `qwen3.6-35b-a3b-uncensored` | HauhauCS Q4_K_M with the MTP head grafted on (`mecha-factory`) + HauhauCS f16 projector | production's | production's | 0.86 |
| `qwen3.8-27b` | unsloth UD-Q4_K_XL + BF16 projector (two revisions) | 64, 128 | 131072 × 1 at 64, 262144 × 1 at 128 | 0.51 |
| `qwen3.8-27b-uncensored` | HauhauCS Q4_K_P (head in file) + BF16 projector | 64, 128 | as `qwen3.8-27b` | 0.51 |
| `qwen3.8-27b-abliterated` | huihui-ai UD-Q4_K_XL + BF16 projector | 64, 128 | as `qwen3.8-27b` | 0.64 |
| `gemma-4-26b-a4b` | unsloth UD-Q4_K_M + BF16 projector + MTP draft file, one revision | 32, 64, 128 | 131072 × 1 at 32, 262144 × 1 at 64 and 128 (production's per-slot window) | 0.73 |

Three of the five are uncensored or abliterated builds. They are in the
catalog because the owner runs them; the catalog says so in each entry's
note, and nothing installs one without its name on the confirmation.

### Later entries

Measured on the GB10 only, not on a Mac:

| id | files | tiers | ctx × slots | draft |
|---|---|---|---|---|
| `inkling-2-mini` (2026-11-22) | unsloth's `Mainline_Support` UD-Q4_K_XL + BF16 projector, one revision | 32, 64, 128 | 73728 × 1 at 32, 98304 × 1 at 64, 245760 × 1 at 128 | none |
| `qwen4-35b-a3b` (2026-12-05) | unsloth's UD-Q4_K_XL in two parts + BF16 projector, one revision; Q8_0 MTP draft at its own (2026-12-07) | 128 | 524288 × 2 (262144 a slot) | MTP, 2 tokens |
| `qwen4-35b-a3b-uncensored` (2026-12-10) | OpenUncensored's refusal edit re-encoded onto unsloth's UD-Q4_K_XL part 1 (`scripts/qwen4-uncensor-graft.py`), hosted with unsloth's part 2 at `mecha-factory/Qwen4-35B-A3B-Uncensored-GGUF`; unsloth's projector and Q8_0 MTP draft | 128 | 524288 × 2 (262144 a slot) | MTP, 2 tokens |
| `muse-glimmer-1.5-30b` (2026-12-20) | Meta's INT4 Q4_K + its projector + its DFlash-2 drafter, one revision | 128 | 262144 × 1 | DFlash-2, 7 tokens |

**Inkling 2 Mini** needs engine b12611 or newer: that is the first release
with the `inkling2_loop` fix (llama.cpp #32704; without it the output is
gibberish), and `engine::PIN` moved to b12627 with this entry. Its window is
short for its size because llama.cpp gives each of its 48 layer passes a
full-length cache: 131 KiB a token, against Gemma's 22. Its own drafter
(DSpark) is not in llama.cpp yet. It samples as its model card says —
temperature 1.0, nothing truncated — except for min-p 0.05: the card's
setting is the one its evaluations ran at, and untruncated, its long prose
drew enough tail tokens to come apart (`catalog.rs` has the measurement).

Its uncensored twin is **not** in the catalog. OpenUncensored's checkpoint
changes only the 20 attention-output tensors of layers 4–23. On the GB10,
`scripts/inkling-uncensor-graft.py` grafts them onto unsloth's file, and
`start-router.sh` serves the result as `inkling-2-mini-uncensored`. It
becomes a catalog entry only if it is published, like the Qwen3.6 graft. The
owner ruled on 2026-11-22 that it is used here first.

**Muse Glimmer 1.5 30B** needs engine b13523 or newer, the build it was
measured on, so `engine::PIN` moved to b13523 with this entry (its projector
reached llama.cpp in b13489, #35153). It is dense: every token reads all
15.7 GB of weights, so on the GB10 it decodes at 14 tok/s without its
drafter and at 33–36 with it, about half Qwen4's rate on prose and chat. Its
preset names a reasoning level, `medium`, because its template has no off
and defaults to its highest (`catalog.rs` has the measurements). Meta's own
GGUF is pinned; unsloth's UD-Q4_K_XL holds the same weights to 1 part in
10,000. llama.cpp publishes no macOS build for Intel processors after b13171
(#34402), so from this pin an Intel Mac is refused an engine, with the
reason (the owner's ruling, 2026-12-20).

**Qwen4-35B-A3B** needs engine b12977 or newer. Its `qwen4exp` architecture
reached llama.cpp in b12969 (#33626), and b12977 (v1.1.1) is the build it
was measured on, so `engine::PIN` moved to b12977 with this entry. The
engine was gated against b12847 on every unit the GB10 runs first, with no
regression found. It is the first split entry: every quantization in its
revision comes in two parts, and the second part is the same 11.5 GB of
per-layer embeddings in each. So the catalog gained `Role::Shard`. That table
(10,986 MiB) is read from disk a row at a time (`Entry::lazy`, `load-mode =
mmap` and `lazy-mode = on`): measured on the GB10, the server held 1.7 GB
after the load against 11.5, at most 2.1 GB of the table was ever resident,
and prefill and decode were the resident server's. The arithmetic charges
that 2.1 GB in place of the table, so the fit rule would now allow 664k at
128 GB and 72k at 64 GB. It is still offered at 128 GB only, as two slots of 256k
(one of 384k until 2026-12-10; a second request no longer waits for the
first): its needles were measured to 360k, and it has never run on a 64 GB
machine or on Metal. Against
the production model on the same build, it scored 32/32 needles at 60k and
16/16 tool calls, and passed the vision check. Decode was 20–30% slower.

Its draft is the one pin at another revision. On 2026-12-07 Qwen re-released
the MTP head alone, the main weights unchanged, and unsloth's revision of that
day re-uploads every part 1 for the head built into it, which the separate
draft makes unused. So only the draft moved, to `252c8a4e`, and
`start-router.sh` reads it from that pinned revision rather than from the
weights' snapshot or the newest one: a draft is measured beside the weights it
runs with. Against the previous draft beside these weights on the GB10
(b13034; two drafted tokens, temperature 1.0, 24 paired prompts and seeds),
decode was 3.4% faster (22 of 24 pairs) and 8.4% on the uncensored graft (24
of 24), with code gaining most and prose and chat least; needles, tool calls
and vision were unchanged. Unsloth's published 1.34× to 1.63× was measured
greedy, where a draft's top guess is the token far more often, and three
drafted tokens still lost to two here.

The uncensored Qwen4 is a graft, in the catalog since 2026-12-10. As of
2026-12-06 neither HauhauCS nor huihui-ai, the two authors the catalog takes
uncensored builds from, had published one, so the GB10 built one the way it
builds Inkling's:
OpenUncensored's checkpoint (pinned at `0b86787a`) changes 78 tensors, the
residual writers of layers 8–33, by a rank-2 edit it also publishes on its
own. Unlike Inkling's, some of those tensors are K-quants (the routed
experts' `down_proj`, Q5_K and Q6_K), which gguf cannot encode and which take
an importance matrix. So `scripts/qwen4-uncensor-graft.py` re-encodes each
through the engine's own ggml quantizer with unsloth's published imatrix,
after proving the method on untouched twins: Q8_0 twins give unsloth's bytes
exactly, and K-quant twins round some blocks differently at the same
weighted error. `start-router.sh` serves the result as
`qwen4-35b-a3b-uncensored` with the base's own draft and projector, which the
checkpoint leaves alone. On 32 borderline requests (adult and violent
fiction, crude humour, drug safety, opening one's own locks, one-sided
opinion), matched for refusal phrases, the stock model refused 19 with
thinking off and 6 with it on; the graft refused none.

It is hosted under C7 at `mecha-factory/Qwen4-35B-A3B-Uncensored-GGUF`
(Apache 2.0, the card naming its inputs by revision and sha256), and
`qwen4-35b-a3b-uncensored` pins it: a K-quant re-encode that fetches 14 GB
is not something to run on each machine. Unlike the Qwen3.6 graft it was
built on one machine only, through the ggml library beside that machine's
engine, so no second build has shown the bytes reproduce: the pinned sha256
is the record of them. unsloth's part 2 is hosted beside it unchanged, since
a split file's parts share one repository and revision here, so installing
both Qwen4 entries downloads those 11.5 GB twice. Inkling's twin is still
served from a local graft only.
