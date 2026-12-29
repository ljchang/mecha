#!/bin/bash
# The chat models, behind one llama-server in router mode on :8080 — the
# authority on every chat model's flags (REMOTE-SURFACE-DESIGN §14, D12).
#
# One router process; one child llama-server per *loaded* model; the request's
# `model` field picks the child. `--models-max 1` because memory decides it:
# production alone is ~53 GB of a 121 GB pool shared with embeddings and
# ComfyUI, so a pick swaps (≈9 s warm) rather than stacking. Only an idle
# model is ever evicted, so a switch never cuts a reply off.
#
# **The section name IS the model name.** The router overwrites --alias with
# it, and mecha's `[providers.*] model` must equal it — that string is what
# routes a request, so it is also, by construction, what answered.
#
# The INI is generated rather than tracked because a preset cannot glob:
# snapshot directories are content hashes that change on re-download, and the
# paths are this machine's. The flags below are the only copy of the router's
# flags; the reasoning behind each is docs/LLAMA-SERVER.md's and the comments
# in the single-model scripts, which stay as the fallback. Change both.
#
# The embedding server is NOT here and must never be: an embedding request
# must not be able to evict the chat model, nor a chat pick the embedder.
set -euo pipefail
HUB="${HF_HUB:-${HF_HUB_CACHE:-${HF_HOME:-${XDG_CACHE_HOME:-$HOME/.cache}/huggingface}/hub}}"
source "$(dirname "$0")/mmproj.sh"
PORT="${MECHA_ROUTER_PORT:-8080}"
OUT="${XDG_RUNTIME_DIR:?no XDG_RUNTIME_DIR}/mecha-router/models.ini"
mkdir -p "$(dirname "$OUT")"

# A file of a Hugging Face repo, from whichever snapshot holds it — newest
# first. **Not "the first snapshot, then the file":** a repo gains a snapshot
# every time a new file is fetched from a newer revision, and a file already
# on disk stays in the old one. Found 2026-09-26, when fetching unsloth's
# UD-Q4_K_XL put it in a second snapshot and the first-snapshot lookup lost
# the Q4_K_M and its projector beside it (the qwen3.8-27b preset vanished).
#
# Prints nothing — and **still succeeds** — when no snapshot holds the file:
# every caller is a bare `F=$(hub_file …)` under `set -euo pipefail`, where a
# non-zero helper would end the script silently, before any `warn` could say
# why (found on review). The explicit `return 0` is what guards it: the loop
# below ends on a failed `read`, and the first version's `ls | head` pipeline
# carried ls's exit 2 on an unmatched glob. And only a file that is really
# there counts: snapshot entries are symlinks into blobs/, and a pruned blob
# leaves one dangling, which `ls` still lists.
#
# Newest-first also means a repo that re-uploads a file under the same name
# (a re-quant) is served at the next restart under an unchanged alias, with
# nothing said — for production as for the rest. The served file is in each
# model's `/props` (`model_path`) when a run needs to know which.
hub_file() {
  local f
  # Read line by line rather than word-split, so a space in HF_HUB is a path,
  # not two (found on review).
  while IFS= read -r f; do
    [ -f "$f" ] && { echo "$f"; return 0; }
  done < <(ls -t "$HUB"/models--"$1"/snapshots/*/"$2" 2>/dev/null)
  return 0
}

# The newest snapshot holding BOTH files, as real files — for a pair that must
# come from one revision (Gemma's weights and their MTP draft). Not "the
# newest weights, then the draft beside them": weights re-fetched into a newer
# snapshot would orphan a matched pair still sitting in an older one (found on
# review). Prints the snapshot directory, or nothing; always succeeds.
hub_pair() {
  local d
  while IFS= read -r d; do
    [ -f "$d$2" ] && [ -f "$d$3" ] && { echo "$d"; return 0; }
  done < <(ls -dt "$HUB"/models--"$1"/snapshots/*/ 2>/dev/null)
  return 0
}

# The newest snapshot holding EVERY named file, as real files: llama-server
# opens a later part of a split model by name beside the first, so the parts
# must come from one revision. (A draft found this way would come from it too,
# hub_pair's rule; Qwen4's is pinned to its own revision instead.)
# Each snapshot is tried whole, so a newer one missing a part does not hide an
# older one that has them all (found on review of #942). Prints the snapshot
# directory, or nothing; always succeeds.
hub_all() {
  local d f repo=$1
  shift
  while IFS= read -r d; do
    for f in "$@"; do [ -f "$d$f" ] || continue 2; done
    echo "$d"
    return 0
  done < <(ls -dt "$HUB"/models--"$repo"/snapshots/*/ 2>/dev/null)
  return 0
}

# A repo's vision projector, as mmproj.sh names them (BF16 first); when none is
# on disk, mmproj_or_die's message — with the download line — and a failure.
#
# Searched across snapshots independently of the weights, **on purpose**: a
# repo re-uploads its weights without re-uploading an unchanged projector, so
# pinning the projector to the weights' snapshot would lose vision on exactly
# the upgrade it should survive. unsloth's Qwen3.8 is that case: the
# UD-Q4_K_XL sits in the newer snapshot, the projector (unchanged since
# 2026-08-14) only in the older one. A draft is never found this loosely,
# because a draft from an unmeasured revision mis-drafts silently: Gemma's is
# paired with its weights by hub_pair, and Qwen4's is read from the revision
# it was measured at (QWEN4_DRAFT_REV).
hub_mmproj() {
  local d
  while IFS= read -r d; do
    mmproj_in "$d" && return 0
  done < <(ls -dt "$HUB"/models--"$1"/snapshots/*/ 2>/dev/null)
  # The newest snapshot is where the fetch line it prints should write; a
  # caller only gets here after finding the weights, so there is one.
  mmproj_or_die "$(ls -dt "$HUB/models--$1"/snapshots/*/ 2>/dev/null | head -1 || true)" "${1/--//}"
}
warn() { echo "$(basename "$0"): $*" >&2; }

# Where a grafted file lives, named for all three of its inputs: the two blobs
# and scripts/mtp-graft.py itself. A graft is *derived*, not downloaded:
# without them in its name, a re-upload of either input — or a fix to the
# script — would leave the old graft served under an unchanged alias. Keyed
# this way, any change names a file not built yet, and the preset falls back
# with the line that builds it. Prints nothing when an input has no content
# hash to pin it to (not a blob symlink, or the script missing).
# Always succeeds, like hub_file.
GRAFT_SCRIPT="$(cd "$(dirname "$0")" && pwd)/mtp-graft.py"
graft_path() {
  local b d s
  b=$(readlink "$1" 2>/dev/null || true)
  d=$(readlink "$2" 2>/dev/null || true)
  case "$b" in */blobs/*) ;; *) return 0 ;; esac
  case "$d" in */blobs/*) ;; *) return 0 ;; esac
  s=$(sha256sum "$GRAFT_SCRIPT" 2>/dev/null || shasum -a 256 "$GRAFT_SCRIPT" 2>/dev/null || true)
  [ -n "$s" ] || return 0
  b=$(basename "$b")
  d=$(basename "$d")
  echo "${MECHA_GRAFT_DIR:-$HOME/models/mtp-graft}/$(basename "$1" .gguf)+mtp-${b:0:12}-${d:0:12}-g${s:0:8}.gguf"
  return 0
}

# Every Qwen preset's sampling, as the Qwen model cards give it; temp differs.
# Deliberately not in [*]: Gemma runs on llama-server's defaults, and a shared
# line would silently retune it.
qwen_sampling() {
  printf '%s\n' "temp = $1" "top-p = 0.95" "top-k = 20" "min-p = 0.0" \
    "presence-penalty = 0.0" "repeat-penalty = 1.0" "reasoning-budget = 4096" \
    "reasoning-preserve = true"
}
# **reasoning-preserve is set, never left to the build** (owner's ruling,
# 2026-09-26). It decides whether earlier turns' thinking stays in the prompt,
# and llama.cpp flipped its default under us: at c841aee it deferred to the
# template, from #28174 on it is enabled. Qwen3.6's template drops old thinking
# unless told otherwise (`preserve_thinking is defined and … true`), so the
# flip would have changed production's prompts silently at the install; the
# Qwen3.8 templates keep it by default (`is undefined or … true`), so this
# changes nothing there. Kept: mecha sends reasoning_content back, and keeping
# it makes each prompt a prefix of the next — the cached prefix survives a new
# user turn instead of re-reading from the first dropped block — at the cost
# of context that fills sooner. Gemma's template has no such rule. Persona
# chats send back no earlier *reply's* reasoning (`PriorThinking::Drop`); a
# turn that called a tool keeps its own, so this flag still renders those.
# They pay the re-read above, but only for the last reply: the slot holds the
# reasoning it generated, the next request presents that reply without it,
# and the server re-processes from there — one reply's tokens a turn, never
# the history, since every older reply was already sent without its own.
#
# A Qwen projector's image-token floor. Qwen's own default lets an image
# shrink to 8 tokens (clip.cpp `set_limit_image_tokens(8, 4096)`), and the
# build warns at every load that grounding — bounding boxes — needs at least
# 1024: with small images Qwen3-VL placed boxes wrongly, and raising the floor
# "significantly improves the results" (llama.cpp #16842, fixed by #16878's
# smart resize). mecha's own cap (image.rs, 1568 px long edge) already puts a
# full screenshot at ~1100–2400 tokens, so the floor only lifts images under
# about a megapixel — at most ~+1000 tokens each, 0.4% of a 262,144-token
# slot. No max: mecha's largest image is under the default 4096. Gemma sizes
# its own images (70–1120 tokens) and never warns, so it gets neither line.
# Both builds take the flag (asked of `--help` on 95887577 and c841aee).
qwen_vision() {
  printf '%s\n' "image-min-tokens = 1024"
}

# Both builds take the flag — asked of the binaries, not the changelog, on
# 2026-09-26: the installed c841aee's `--help` lists `--reasoning-preserve,
# --no-reasoning-preserve … (default: template default)`, 95887577's the same
# with "(default: enabled)". So it is safe in the single-model rollbacks
# (start-moe-mtp.sh, start-qwen38.sh) on either build.

printf '%s\n' "version = 1" "" "[*]" "n-gpu-layers = 999" "jinja = true" >"$OUT"

# Every projector is resolved into a variable before its heredoc, never inside
# it: a failing $(...) in a heredoc does not trip `set -e`, and would write an
# empty `mmproj =` — a text-only server that looks like a model limitation.

# Production. Required: a router without it answers nothing the triggers ask
# for. -c is DIVIDED across -np (four slots of 262,144), and
# `[providers.local] context_window` must equal c / np.
F=$(hub_file unsloth--Qwen3.6-35B-A3B-MTP-GGUF Qwen3.6-35B-A3B-UD-Q4_K_M.gguf)
[ -n "$F" ] || { warn "production model missing: hf download unsloth/Qwen3.6-35B-A3B-MTP-GGUF Qwen3.6-35B-A3B-UD-Q4_K_M.gguf"; exit 1; }
MP=$(hub_mmproj unsloth--Qwen3.6-35B-A3B-MTP-GGUF)
PROD_MODEL=$F
cat >>"$OUT" <<EOF

[qwen3.6-35b-a3b]
model = $F
mmproj = $MP
$(qwen_vision)
ctx-size = ${MECHA_LLAMA_CTX:-1048576}
parallel = ${MECHA_LLAMA_NP:-4}
cache-ram = ${MECHA_LLAMA_CRAM:-16384}
spec-type = draft-mtp
load-on-startup = true
$(qwen_sampling 0.6)
EOF

# The HauhauCS abliteration: production's geometry and sampling. Its GGUF
# dropped the MTP head (block_count 40, no nextn), so spec-type on the file as
# downloaded fails the child's start; the head is grafted back from
# production's own file (scripts/mtp-graft.py — blk.40.* is the only
# difference). Its projector ships under its own name.
#
# Measured 2026-10-02 on 95887577, single stream, -c 32768, thinking off,
# warm, temp 0.6: no speculation 69.9 tok/s; draft-mtp n-max 3 98.9 at 0.74
# acceptance; n-max 2 99.8 at 0.81 — prose +15%, code and reasoning +50%.
# n-max 2 drafts less into the abliterated model's prose, where the stock head
# guesses worst (0.47–0.52 at 3, 0.58–0.66 at 2).
#
# No graft, or one built from other inputs: the plain file, no speculation,
# and the line that builds it — slower, never wrong. **A bad graft is not
# slower, it is broken**: the graft *is* the weights here, not a side-car
# draft, so a damaged file under the expected name fails the child's start.
# mtp-graft.py renames into place only when complete, and an empty file (a
# hand-made placeholder) is refused here; anything subtler is not checked.
# Four slots with MTP were not measured cleanly; if they regress, drop the
# two SPEC lines and the router serves the graft without speculation.
R=HauhauCS--Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive
F=$(hub_file "$R" Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive-Q4_K_M.gguf)
MP=$(hub_file "$R" mmproj-Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive-f16.gguf)
if [ -n "$F" ] && [ -n "$MP" ]; then
  G=$(graft_path "$F" "$PROD_MODEL")
  SPEC=""
  if [ -n "$G" ] && [ -s "$G" ]; then
    F=$G
    # Newline first, appended to the line above it in the heredoc: empty, it
    # adds nothing, where a line of its own would leave a blank inside the
    # section for the preset parser to read.
    SPEC=$'\nspec-type = draft-mtp\nspec-draft-n-max = 2'
  elif [ -n "$G" ]; then
    warn "qwen3.6-35b-a3b-uncensored: serving without MTP; to graft its head: mkdir -p '$(dirname "$G")' && uv run '$GRAFT_SCRIPT' '$F' '$PROD_MODEL' '$G'"
  else
    warn "qwen3.6-35b-a3b-uncensored: serving without MTP; no graft can be pinned — its weights or production's are not blob symlinks, or $GRAFT_SCRIPT is missing"
  fi
  cat >>"$OUT" <<EOF

[qwen3.6-35b-a3b-uncensored]
model = $F
mmproj = $MP
$(qwen_vision)
ctx-size = ${MECHA_LLAMA_CTX:-1048576}
parallel = ${MECHA_LLAMA_NP:-4}
cache-ram = ${MECHA_LLAMA_CRAM:-16384}$SPEC
$(qwen_sampling 0.6)
EOF
else
  warn "skipping qwen3.6-35b-a3b-uncensored: weights or projector not on disk"
fi

# Dense 27B: the whole trained window in one slot; MTP is in the file itself.
# Every Qwen3.8-27B preset shares this geometry, the thinking-mode sampling and
# the in-file MTP head (block_count 65, blk.64.nextn.*, checked in each GGUF's
# header before it was added). `qwen38 NAME FILE PROJECTOR` writes one.
qwen38() {
  cat >>"$OUT" <<EOF

[$1]
model = $2
mmproj = $3
$(qwen_vision)
ctx-size = 262144
parallel = 1
spec-type = draft-mtp
spec-draft-n-max = 4
$(qwen_sampling 1.0)
EOF
}

# Measured 2026-09-26 on llama.cpp 95887577, through a test router, one
# stream, 400 tokens, same prompt and flags for all four rows below
# (docs/LLAMA-SERVER.md §Router mode):
#
#   file                          decode       MTP draft acceptance
#   unsloth Q4_K_M (withdrawn)    21.1 tok/s   0.38
#   unsloth UD-Q4_K_XL            22.9 tok/s   0.45
#   HauhauCS Q4_K_P (uncensored)  26.8 tok/s   0.57
#   huihui UD-Q4_K_XL (abliter.)  22.1 tok/s   0.42
#
# All four read an image and answered a reasoning check correctly.
#
# The official model: unsloth's "Dynamic 3.0" UD-Q4_K_XL — the same chat
# template, MTP in the file, a 1251-chunk imatrix against the Q4_K_M's 45.
# unsloth deleted the plain Q4_K_M upstream on 2026-08-19, so it is only a
# fallback for a machine that still has it; the projector is unchanged since
# 2026-08-14 and serves both.
R=unsloth--Qwen3.8-27B-GGUF
F=$(hub_file "$R" Qwen3.8-27B-UD-Q4_K_XL.gguf)
FALLBACK=""
if [ -z "$F" ]; then
  F=$(hub_file "$R" Qwen3.8-27B-Q4_K_M.gguf)
  [ -n "$F" ] && FALLBACK=1
fi
if [ -n "$F" ] && MP=$(hub_mmproj "$R"); then
  qwen38 qwen3.8-27b "$F" "$MP"
  # Said only once the preset is really written, so a missing projector
  # never reads as "served" and "skipped" in one run (found on review).
  if [ -n "$FALLBACK" ]; then
    warn "qwen3.8-27b: UD-Q4_K_XL not on disk, serving the withdrawn Q4_K_M — hf download unsloth/Qwen3.8-27B-GGUF Qwen3.8-27B-UD-Q4_K_XL.gguf"
  fi
else
  warn "skipping qwen3.8-27b: weights or projector not on disk"
fi

# Two uncensored builds of the same model, kept side by side to compare
# (owner's call, 2026-09-26). Both keep the MTP head and ship a projector.
#
# HauhauCS "Aggressive": method undisclosed (the maker of the Qwen3.6
# uncensored arm above); users report its reasoning forced into English.
R=HauhauCS--Qwen3.8-27B-Uncensored-HauhauCS-Aggressive-MTP-GGUF
F=$(hub_file "$R" Qwen3.8-27B-Uncensored-HauhauCS-Aggressive-Q4_K_P.gguf)
MP=$(hub_file "$R" mmproj-Qwen3.8-27B-Uncensored-HauhauCS-Aggressive-BF16.gguf)
if [ -n "$F" ] && [ -n "$MP" ]; then
  qwen38 qwen3.8-27b-uncensored "$F" "$MP"
else
  warn "skipping qwen3.8-27b-uncensored: weights or projector not on disk"
fi

# huihui-ai: abliteration (refusal-direction ablation, layers 17-52) over
# unsloth's UD quant; MTP and vision untouched, per its README and its header.
R=huihui-ai--Huihui-Qwen3.8-27B-abliterated-GGUF
F=$(hub_file "$R" Huihui-Qwen3.8-27B-abliterated-UD-Q4_K_XL.gguf)
MP=$(hub_file "$R" mmproj-model-bf16.gguf)
if [ -n "$F" ] && [ -n "$MP" ]; then
  qwen38 qwen3.8-27b-abliterated "$F" "$MP"
else
  warn "skipping qwen3.8-27b-abliterated: weights or projector not on disk"
fi

# Gemma's MTP head ships as a separate draft file.
R=unsloth--gemma-4-26B-A4B-it-GGUF
# Weights and MTP draft from one snapshot, never two revisions: a draft head
# from a different revision than its weights is a worse mismatch than a
# projector (found on review).
P=$(hub_pair "$R" gemma-4-26B-A4B-it-UD-Q4_K_M.gguf mtp-gemma-4-26B-A4B-it.gguf)
F="${P:+${P}gemma-4-26B-A4B-it-UD-Q4_K_M.gguf}"
D="${P:+${P}mtp-gemma-4-26B-A4B-it.gguf}"
if [ -n "$F" ] && [ -n "$D" ] && MP=$(hub_mmproj "$R"); then
  cat >>"$OUT" <<EOF

[gemma-4-26b-a4b]
model = $F
mmproj = $MP
ctx-size = 262144
parallel = 1
spec-type = draft-mtp
model-draft = $D
n-gpu-layers-draft = 999
EOF
else
  warn "skipping gemma-4-26b-a4b: weights, MTP draft or projector not on disk"
fi

# Inkling 2 Mini, the catalog's `inkling-2-mini` (catalog.rs says why each
# line): unsloth's mainline-layout file — the repository's root GGUFs are in
# unsloth's fork's layout — and the model card's sampling with one change,
# min-p 0.05 (catalog.rs says why: untruncated, its long prose came apart),
# with reasoning-preserve set as every Qwen preset's is (its template keeps
# every reasoning_content it is handed). 240k in one slot: its KV is 131 KiB a
# token. No draft: its DSpark drafter is not in llama.cpp yet. Needs b12611 or newer; on an older engine the child fails
# its start when the model is picked, and only then.
#
# Its uncensored twin is OpenUncensored's checkpoint, whose only change is
# the 20 attention-output tensors of layers 4-23, grafted onto this file by
# scripts/inkling-uncensor-graft.py — the graft is the weights, so with no
# graft there is no preset. The graft is named for the base blob, the
# checkpoint's revision and the script, as graft_path names the Qwen one.
INKLING_GRAFT_SCRIPT="$(cd "$(dirname "$0")" && pwd)/inkling-uncensor-graft.py"
INKLING_UNC_REV=4e5f06d72b5a70c9dcd5e8046aea576eb3ee8487
inkling() {
  cat >>"$OUT" <<EOF

[$1]
model = $2
mmproj = $3
ctx-size = 245760
parallel = 1
temp = 1.0
top-p = 1.0
top-k = 0
min-p = 0.05
reasoning-preserve = true
reasoning-effort = low
EOF
}
R=unsloth--Inkling-2-Mini-GGUF
F=$(hub_file "$R" Mainline_Support/Inkling-2-Mini-UD-Q4_K_XL.gguf_file)
if [ -n "$F" ] && MP=$(hub_mmproj "$R"); then
  inkling inkling-2-mini "$F" "$MP"
  b=$(readlink "$F" 2>/dev/null || true)
  s=$(sha256sum "$INKLING_GRAFT_SCRIPT" 2>/dev/null || shasum -a 256 "$INKLING_GRAFT_SCRIPT" 2>/dev/null || true)
  case "$b" in */blobs/*) b=$(basename "$b") ;; *) b="" ;; esac
  if [ -n "$b" ] && [ -n "$s" ]; then
    G="${MECHA_GRAFT_DIR:-$HOME/models/inkling-graft}/Inkling-2-Mini-Uncensored-UD-Q4_K_XL-${b:0:12}-ou${INKLING_UNC_REV:0:8}-g${s:0:8}.gguf"
    if [ -s "$G" ]; then
      inkling inkling-2-mini-uncensored "$G" "$MP"
    else
      warn "skipping inkling-2-mini-uncensored: no graft at $G; to build it: hf download OpenUncensored/Inkling-2-Mini-Uncensored model-00001-of-00001.safetensors --revision $INKLING_UNC_REV, then mkdir -p '$(dirname "$G")' && uv run '$INKLING_GRAFT_SCRIPT' '$F' <that file> '$G'"
    fi
  else
    warn "skipping inkling-2-mini-uncensored: no graft can be pinned — its base is not a blob symlink, or $INKLING_GRAFT_SCRIPT is missing"
  fi
else
  warn "skipping inkling-2-mini: weights or projector not on disk"
fi

# Qwen4-35B-A3B, the catalog's `qwen4-35b-a3b` (catalog.rs has the
# measurements: two slots of 256k fit the 128 GB tier, MTP at n-max 2 against 1 and 3).
# Split in two parts: the preset names the first, and llama-server opens the
# second beside it, so both parts must sit in one snapshot (`hub_all`). The
# MTP draft is read from its own pinned revision instead: Qwen re-released the
# MTP head alone on 2026-12-07 (the main weights unchanged), and unsloth's new
# revision re-uploads every part 1 for the built-in head we never load. So the
# draft is named by revision, never "the newest", because a draft is measured
# against the weights it runs beside (catalog.rs has the measurement), and one
# from an unmeasured upload would mis-draft silently. Written out line by
# line rather than through `qwen_sampling`, so `catalog.rs`'s agreement test
# reads every line the section has; a function because its uncensored twin
# below shares every line but the weights.
# `load-mode` and `lazy-mode` keep the second part (the 11 GB per-layer
# embeddings) on disk, read a row at a time: 1.7 GB held after the load
# against 11.5, speed unchanged (catalog.rs's `lazy` has the measurement).
# Needs b12977 or newer (`qwen4exp`): an older engine still starts the router
# with this section, since every key here predates it, but fails the load
# (the newest key, `spec-draft-sampling`, is in b12723's --help).
# No `reasoning-effort`: the template raises on any level beside a declined
# thinking but `off`, and on `off` beside the thinking llama-server enables by
# default (docs/LLAMA-SERVER.md), so its own default `high` stands.
#
# Its uncensored twin is OpenUncensored's checkpoint, which changes 78
# residual writers of layers 8-33 by a rank-2 edit, re-encoded onto this file
# by scripts/qwen4-uncensor-graft.py (its docstring has the checks and the
# measurements). Only the first part changes: the graft links the second
# beside it, and the MTP draft and projector are the base's own, since the
# checkpoint leaves both untouched. The graft is named for both base blobs, the
# checkpoint's revision and the script, as Inkling's is, so a change to any of
# them names a file not built yet; with no graft there is no preset.
QWEN4_GRAFT_SCRIPT="$(cd "$(dirname "$0")" && pwd)/qwen4-uncensor-graft.py"
QWEN4_UNC_REV=0b86787a3396095bc19ab2746ac58040ee53cc01
QWEN4_IMATRIX_REV=85a51187d937d87d799be9a10fa30732ee31432c
QWEN4_DRAFT_REV=252c8a4e6592fd0e6e9a603f0230eb55eddcbe5c
qwen4() {
  cat >>"$OUT" <<EOF

[$1]
model = $2
mmproj = $3
model-draft = $4
ctx-size = 524288
parallel = 2
load-mode = mmap
lazy-mode = on
image-min-tokens = 1024
spec-type = draft-mtp
n-gpu-layers-draft = 999
spec-draft-n-max = 2
spec-draft-sampling = probabilistic
temp = 1.0
top-p = 0.95
top-k = 20
min-p = 0.0
presence-penalty = 0.0
repeat-penalty = 1.0
reasoning-budget = 4096
reasoning-preserve = true
EOF
}
R=unsloth--Qwen4-35B-A3B-GGUF
QW=UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf
QW2=UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00002-of-00002.gguf
QD=MTP/mtp-Qwen4-35B-A3B-Q8_0.gguf
S=$(hub_all "$R" "$QW" "$QW2")
D="$HUB/models--$R/snapshots/$QWEN4_DRAFT_REV/$QD"
if [ -n "$S" ] && [ ! -f "$D" ]; then
  warn "skipping qwen4-35b-a3b: its MTP draft is not on disk at its pinned revision: hf download unsloth/Qwen4-35B-A3B-GGUF $QD --revision $QWEN4_DRAFT_REV"
elif [ -n "$S" ] && MP=$(hub_mmproj "$R"); then
  qwen4 qwen4-35b-a3b "${S}${QW}" "$MP" "$D"
  b=$(readlink "${S}${QW}" 2>/dev/null || true)
  b2=$(readlink "${S}${QW2}" 2>/dev/null || true)
  s=$(sha256sum "$QWEN4_GRAFT_SCRIPT" 2>/dev/null || shasum -a 256 "$QWEN4_GRAFT_SCRIPT" 2>/dev/null || true)
  case "$b" in */blobs/*) b=$(basename "$b") ;; *) b="" ;; esac
  case "$b2" in */blobs/*) b2=$(basename "$b2") ;; *) b2="" ;; esac
  if [ -n "$b" ] && [ -n "$b2" ] && [ -n "$s" ]; then
    # Both parts' blobs: the graft links part 2 as it was at build time, so a
    # re-upload of either must name a graft not built yet.
    G="${MECHA_GRAFT_DIR:-$HOME/models/qwen4-graft}/Qwen4-35B-A3B-Uncensored-UD-Q4_K_XL-${b:0:12}+${b2:0:12}-ou${QWEN4_UNC_REV:0:8}-g${s:0:8}-00001-of-00002.gguf"
    G2="${G%-00001-of-00002.gguf}-00002-of-00002.gguf"
    if [ -s "$G" ] && [ -s "$G2" ]; then
      qwen4 qwen4-35b-a3b-uncensored "$G" "$MP" "$D"
    elif [ -s "$G" ]; then
      # hub_all found the base's part 2, and the graft's name carries its blob, so the file
      # part 2 linked at build time is still here: the link alone was lost, and re-linking
      # restores exactly what the build left (graft()'s last step), with no rebuild.
      warn "skipping qwen4-35b-a3b-uncensored: its graft's part 2 ($G2) is missing or dangling; restore it: ln -sfn '$(readlink -f "${S}${QW2}")' '$G2'"
    else
      warn "skipping qwen4-35b-a3b-uncensored: no graft at $G; to build it (fetches about 14 GB into .qwen4-uncensor-stage beside it, removable once built): hf download unsloth/Qwen4-35B-A3B-GGUF imatrix_unsloth.gguf_file --revision $QWEN4_IMATRIX_REV, then mkdir -p '$(dirname "$G")' && uv run '$QWEN4_GRAFT_SCRIPT' '${S}${QW}' <that file> '$G'"
    fi
  else
    warn "skipping qwen4-35b-a3b-uncensored: no graft can be pinned — a part of its base is not a blob symlink, or $QWEN4_GRAFT_SCRIPT is missing"
  fi
else
  warn "skipping qwen4-35b-a3b: weights (both parts) or projector not on disk in one snapshot: hf download unsloth/Qwen4-35B-A3B-GGUF $QW $QW2 mmproj-BF16.gguf, and its draft: hf download unsloth/Qwen4-35B-A3B-GGUF $QD --revision $QWEN4_DRAFT_REV"
fi

# Muse Glimmer 1.5 30B, the catalog's `muse-glimmer-1.5-30b` (catalog.rs says
# why each line, with the measurements): Meta's own INT4 GGUF, its projector
# and its DFlash-2 drafter, all three read from the one revision they were
# measured at, never "the newest" — a drafter from another upload mis-drafts
# silently, and this repository names its projector for the model, which
# `hub_mmproj` does not look for. 256k in one slot. The effort is in the
# preset because the template has no off and defaults to its highest level.
# Needs b13523 or newer: an older engine still starts the router with this
# section, and fails the load when the model is picked.
GLIMMER_REV=916bf4e6737f6e99751310a7d4c569f21da516aa
glimmer() {
  cat >>"$OUT" <<EOF

[$1]
model = $2
mmproj = $3
model-draft = $4
ctx-size = 262144
parallel = 1
spec-type = draft-dflash2
n-gpu-layers-draft = 999
spec-draft-n-max = 7
temp = 1.0
top-p = 0.95
top-k = 64
reasoning-preserve = true
reasoning-effort = medium
EOF
}
R=meta-models--Muse-Glimmer-1.5-30B-GGUF
GW=Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf
GP=mmproj-Muse-Glimmer-1.5-30B-INT4.gguf
GD=dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf
S="$HUB/models--$R/snapshots/$GLIMMER_REV/"
if [ -f "$S$GW" ] && [ -f "$S$GP" ] && [ -f "$S$GD" ]; then
  glimmer muse-glimmer-1.5-30b "$S$GW" "$S$GP" "$S$GD"
else
  warn "skipping muse-glimmer-1.5-30b: weights, projector or drafter not on disk at the pinned revision: hf download meta-models/Muse-Glimmer-1.5-30B-GGUF $GW $GP $GD --revision $GLIMMER_REV"
fi

# Which model a restart comes back on. Production, unless the owner names
# another section in a drop-in: `mecha model use` lasts only as long as the
# process, and the 2026-12-29 crash put production back over the owner's pick
# with nothing said. The line is moved, never added, so exactly one section
# has it. A name with no section here, or none installed, keeps production
# and says so: a router with nothing loaded at boot answers no better.
STARTUP="${MECHA_ROUTER_STARTUP_MODEL:-}"
if [ -n "$STARTUP" ]; then
  if grep -qxF "[$STARTUP]" "$OUT"; then
    awk -v want="[$STARTUP]" '
      $0 == "load-on-startup = true" { next }
      { print }
      $0 == want { print "load-on-startup = true" }' "$OUT" >"$OUT.startup"
    mv "$OUT.startup" "$OUT"
  else
    warn "MECHA_ROUTER_STARTUP_MODEL names $STARTUP, which has no preset here; loading production at start"
  fi
fi

# **An empty cache, or the router offers every GGUF on the machine.** Presets
# are one of three sources; the Hugging Face cache is another and is always
# on. Measured 2026-09-26: without this, GET /models listed sixteen models —
# the embedders and an MTP-only draft file among them — each loadable by name
# with bare flags (no projector, default context). The children load by
# absolute path and never read the cache, so emptying it costs nothing.
mkdir -p "$(dirname "$OUT")/no-cache"
LLAMA_CACHE="$(dirname "$OUT")/no-cache" \
  exec ${LLAMA_SERVER:-llama-server} --host 127.0.0.1 --port "$PORT" \
  --models-preset "$OUT" --models-max 1
