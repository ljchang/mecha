---
title: Embedding models
sidebar_position: 2.7
description: Which embedder serves the knowledge graph, persona file search and recall — the three mecha keeps, what each costs, how to switch, and the measurements behind the choice.
---

# Embedding models

The embedder turns a passage into a vector so the passage can be found by
meaning rather than by its exact words. One embedder serves three indexes:
the [knowledge graph](/docs/features/memory/graph), persona file search
(which the `documents` feature switches on), and recall of earlier sessions.
Image learning will add pictures, and while it is switched on the server loads the model's
picture half too (see [Switching](#switching)). It runs as its own llama-server on `127.0.0.1:8081`, on demand: it
loads on the first request and stops after ten idle minutes. The chat
model's port never answers embedding requests.

mecha keeps three embedders, each best at something different:

| Model | Best for | Text MRR | Pictures | Episodes/s | GPU memory (GiB) | Download (GB) | Licence |
|---|---|---|---|---|---|---|---|
| **EmbeddingGemma 2** | the default on a new install: text and pictures, fast and small | 0.529 | yes | **108** | 2.7 (1.6 text only) | 1.5 | Apache-2.0 |
| WeMM-Embedding-Omni-5B | the best text retrieval, if you can wait for it | **0.579** | yes | 14 | 8.3 | 7.0 | Apache-2.0 |
| harrier-oss-v1-0.6b | text only; the embedder since August 2026 | 0.501 | no | 70 | 5.6 | 1.2 | MIT |

:::note
EmbeddingGemma 2 was chosen on 2026-12-11: level with harrier on text, best
on pictures, and seven times faster than WeMM-5B. A new install serves it.
**An install from before then keeps serving harrier** until you switch:
nothing changes the embedder behind your back, because a switch re-embeds
every store.
:::

## Switching

`mecha embedder list` shows the three, which one this machine serves, and
whether its picture half is loaded.
`mecha embedder use <id>` switches (`embeddinggemma-2`, `wemm-omni-5b` or
`harrier`). It fetches the pinned files, records the choice in
`~/.mecha/embedder.choice`, stops the
running server so the next request starts the new model, points the graph's
settings at it (its `[[mcp]]` entry and `~/.mecha-graph/config.toml`, a copy
of the old one kept beside it), and runs `mecha-graph embed` to re-embed the
graph. The other indexes re-embed as described below.

**The picture half follows image learning.** A model that embeds pictures
keeps that part in a separate projector file, and loading it costs memory:
2.7 GiB instead of 1.6 GiB for EmbeddingGemma 2. So the server loads it only
while [image learning](/docs/features/tools/image-generation) is switched on.
`mecha features enable image_learning` adds it to the record and stops the
server, so the next request starts it with pictures; if the projector is not
downloaded yet it asks before fetching it. `mecha features disable
image_learning` (or `disable image`, which image learning needs) takes it out
again. `mecha embedder use <id>` reads the same switch, and
`mecha embedder use <id> --pictures` loads the picture half with image
learning off (switching image learning on and off again later takes it out).
Text vectors are the same either way, so nothing is re-embedded.
A switch set by editing `config.toml` by hand moves nothing until one of
these commands runs (`mecha doctor` reports it, with the command), and a model with no picture half (`harrier`) stays text
only: switching image learning on says so.

The launcher on `:8081` reads that record and nothing else, so the model and
its flags are always one of the three. To serve something else, run your own
server and point the clients at it: `[documents] embed_url` for persona file
search and recall, and `MECHA_GRAPH_EMBED_URL` in the graph's `[[mcp]]`
entry. mecha's socket unit then stays out of the way, and you take on
telling the graph the model's name and vector length yourself.

## Choosing between them

- **EmbeddingGemma 2** is no worse than harrier on text (its lead is inside
  the noise), finds pictures best of anything tested, is the fastest, and
  loads in 2.7 GiB where harrier on the same bench takes 5.6 GiB (part of that gap is
  harrier's longer context; see the system note below). It is modular:
  a 270M text model plus vision and audio encoders in a separate projector
  file. Text alone needs no projector. Leaving it out gives identical
  vectors and the same speed in 1.6 GiB instead of 2.7 GiB, and the model
  starts in 2.0 s instead of 3.1 s.
- **WeMM-Embedding-Omni-5B** is the only model that clearly beat harrier on
  text (see the confidence intervals below). Against EmbeddingGemma 2 it is
  seven times slower, needs three times the GPU memory, and comes second on
  pictures. It is worth it where retrieval quality matters more than the time a
  rebuild takes: at the rates below, embedding a 22,000-episode graph takes
  about 27 minutes on it against about 3.5 on EmbeddingGemma 2, before the
  graph's own chunking and writes.
- **harrier** does text only. It remains the model to compare against, and
  the fallback for an install that has not switched.

**Changing the embedder means re-embedding everything.** Vectors from
different models live in different spaces, so an old vector compared with a
new query gives a number that means nothing. Persona file search drops its
stored vectors when the vector length changes, and embeds passages again as
files are next read. Persona memory drops them the same way when a recall or
the nightly memory writer first meets the new length, and the writer embeds
them again. Recall of earlier sessions
keeps its own index and drops it the same way, but re-embeds all of it in
one pass, which the first recall after a switch starts. In the web chat that
pass runs in the background and no turn waits for it, so recall finds
nothing by meaning until it finishes; `mecha run --spans-deliver` waits for
it. In each, the
length is the only sign of which model made a vector. Persona file search
also records mecha's query instruction, but that changes only with mecha's
code, never with the model served, so two models of the same length would
mix. The graph server is told the model's
name and vector length by mecha's settings rather than finding them out.
Given a new length it rebuilds its vector tables, and the graph is then
re-embedded by an explicit rebuild. Told the wrong length, it refuses every
search instead of mixing vectors. The three models return different lengths
(768, 2,560 and 1,024), so a switch among them cannot pass unnoticed.

**Similarity thresholds belong to one model.** A cut-off such as "0.97 is a
duplicate" describes one model's spread of scores. Each model spreads
similar and unrelated text differently. Each of the three carries its own,
and a switch takes them with it. harrier's were set on harrier. The other two
were matched to harrier's on a real personal store: each cut-off passes the
same share of pairs that harrier's does, so a switch keeps the volume of
recalls, duplicate flags and links, though not always the same ones.

| Cut-off | harrier | EmbeddingGemma 2 | WeMM-5B |
|---|---|---|---|
| recall of earlier sessions | 0.55 | 0.720 | 0.642 |
| persona memory | 0.50 | 0.645 | 0.592 |
| graph: duplicate | 0.97 | 0.975 | 0.976 |
| graph: restatement, cross-class group | 0.90 | 0.921 | 0.921 |
| graph: similar | 0.83 | 0.875 | 0.858 |
| graph: kNN link (centred) | 0.15 | 0.146 | 0.123 |

## How the models were measured

The tests ran in December 2026 on a DGX Spark (GB10). Each model ran alone
on a private port, under llama.cpp's `llama-server` (build b13129), from the
GGUF named below.

**Text.** 250 questions were written about episodes in a real personal
knowledge graph, each with a known answer. The questions were generated by
a local model, and a filter rejected any that shared too many words with
their answer, so a match had to come from meaning. Each model searched the
same 5,000-episode pool using vectors only. Every model used its own
query wording. The decision rule was written down before the deciding run: a
candidate counts as "no worse than harrier" when the 95% interval of its MRR
difference starts above −0.03 and its recall@10 is no more than 0.03 below
harrier's.

| Model | MRR | Recall@10 | Against harrier (95% interval) | Rule |
|---|---|---|---|---|
| harrier-oss-v1-0.6b | 0.501 | 0.676 | — | — |
| EmbeddingGemma 2 | 0.529 | 0.700 | +0.028 (−0.022 to +0.077) | passes |
| WeMM-Embedding-Omni-5B | **0.579** | **0.744** | +0.078 (+0.024 to +0.134) | better |
| Qwen3-VL-Embedding-2B | 0.448 | 0.592 | −0.052 (−0.100 to −0.004) | fails |
| WeMM-Embedding-Omni-0.9B | 0.437 | 0.620 | −0.064 (−0.118 to −0.009) | fails |

WeMM-5B against EmbeddingGemma 2 is +0.050 (+0.000 to +0.100): a modest
lead at the edge of the noise.

**Pictures.** 543 generated pictures, each with a record of who is in it,
what they are doing and wearing, and where. The query is built from that
record. Recall@10 asks whether the right picture is among the first ten
found. The other two columns ask whether the pictures most like a given one
show the same character (precision@10; chance is 0.31) or the same place
(R-precision).

| Model | Recall@10 | Same character | Same place | Pictures/s |
|---|---|---|---|---|
| EmbeddingGemma 2 | **0.86** | **0.93** | **0.78** | 3.2 |
| WeMM-Embedding-Omni-5B | 0.85 | 0.91 | 0.73 | 1.9 |
| WeMM-Embedding-Omni-0.9B (failed fidelity; for context only) | 0.82 | 0.91 | 0.68 | 4.6 |
| Qwen3-VL-Embedding-2B | 0.79 | 0.89 | 0.74 | 2.2 |

**Fidelity.** A GGUF is a conversion, and a conversion can quietly drift
from the model it came from. Before any picture result counted, each served
model's vectors were compared with the original implementation's on 32
pictures, 16 queries and 16 passages. To pass, the median cosine had to be at
least 0.98, the lowest at least 0.95, and the two rankings of the pictures
had to agree (Spearman ≥ 0.9). EmbeddingGemma 2 (BF16), Qwen3-VL-2B (f16)
and WeMM-5B (Q8_0) passed. WeMM-0.9B's Q8_0 narrowly failed: median 0.969 on
pictures and 0.979 on passages. Small models lose more to 8-bit
quantization.

**System.** Episodes/s is measured from the wall-clock time to embed the
5,000-episode pool over HTTP, each episode cut at 8,000 characters, with no
chunking and no database writes. A real re-embed of the graph runs slower: harrier's full
rebuilds measured about 45–50 vectors a second. GPU memory is the server
process's GPU memory alone, read from `nvidia-smi` once the model had
loaded, at the context
each server was started with (`-c` in the files table): harrier at 32k,
WeMM-5B at 16k, EmbeddingGemma 2 at 8k. A longer context reserves more
memory, so the column compares the servers as run, not the models alone.
Every bench server also ran with an 8,192-token batch (`-ub`, 4,096 for
WeMM), larger than mecha's own launcher uses. That is why harrier's 5.6 GiB
here is above the 5.1 GiB of GPU memory measured for the production server
in October (5.8 GiB with its process memory, as
[Hardware](/docs/getting-started/hardware) lists it). Cold
start is from launch until the server answers its health check: harrier
3.1 s, EmbeddingGemma 2 3.1 s (2.0 s text only), WeMM-5B 8.4 s,
Qwen3-VL-2B 5.3 s.

### Files

| Model | Repository | Files | llama-server flags |
|---|---|---|---|
| EmbeddingGemma 2 | `ggml-org/embeddinggemma-2-GGUF` | `embeddinggemma-2-BF16.gguf`, plus `mmproj-embeddinggemma-2-BF16.gguf` for pictures | `--embd-normalize 2 -c 8192 -ub 8192 -b 8192` |
| WeMM-Embedding-Omni-5B | `tencent/WeMM-Embedding-Omni-5B-GGUF` | `language-Q8_0.gguf`, `mmproj.gguf` | `--embd-normalize 2 --pooling last -c 16384 -ub 4096 -b 4096` |
| harrier-oss-v1-0.6b | `mradermacher/harrier-oss-v1-0.6b-GGUF` | `harrier-oss-v1-0.6b.f16.gguf` | `--embd-normalize 2 --pooling last -c 32768` (the bench added `-ub 8192 -b 8192`) |

Every model also gets `--embeddings`. The WeMM repository ships a Python
front end (`frontend.safetensors`) for Tencent's own runtime. Stock
llama-server does not need it. `--pooling last` matters for harrier and
WeMM: the default pooling returns vectors that look fine and retrieve worse,
and nothing reports it.

### Not kept

- **Qwen3-VL-Embedding-2B and WeMM-Embedding-Omni-0.9B** both fail the text
  rule against harrier, and WeMM-0.9B's 8-bit file also failed the fidelity
  gate.
- **WeMM's 35B-A3B mixture of experts** is too large for a machine that also
  holds the chat model: 39 GB at Q8. Embedding a passage touches every
  expert, so loading experts from disk as they are needed saves no memory.
- **jina-embeddings-v5-omni** was not run. It is licensed CC BY-NC 4.0,
  personal use only, and its published image retrieval scores were well
  behind the others.
- **WeMM-Embedding-Omni-3B** was not tested. Tencent's own text score puts it
  between the 0.9B and the 5B.

### What these numbers do not say

The text results come from one person's graph, with questions written by a
model. They rank these models on that kind of material, not on yours. The
picture set is generated pictures, not photographs. Public leaderboards
predicted the earlier choice badly. In August, Qwen3-Embedding-0.6B scored
far above the incumbent on MTEB and only tied it on the graph
([changelog](/docs/features/memory/graph/changelog)). Measure on your own
data before you switch.
