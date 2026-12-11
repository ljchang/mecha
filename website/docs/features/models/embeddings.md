---
title: Embedding models
sidebar_position: 2.7
description: Which embedder serves the knowledge graph, document search, persona search and recall — the three mecha keeps, what each costs, and the measurements behind the choice.
---

# Embedding models

The embedder turns a passage into a vector so the passage can be found by
meaning rather than by its exact words. One embedder serves four features:
the [knowledge graph](/docs/features/memory/graph), document search, persona
file search, and recall of earlier sessions. Image learning will add
pictures. It runs as its own llama-server on `127.0.0.1:8081`, on demand: it
loads on the first request and stops after ten idle minutes. The chat
model's port never answers embedding requests.

mecha keeps three embedders, each best at something different:

| Model | Best for | Text MRR | Pictures | Episodes/s | GPU memory (GiB) | Download (GB) | Licence |
|---|---|---|---|---|---|---|---|
| **EmbeddingGemma 2** | the chosen default, not yet shipped: text and pictures, fast and small | 0.529 | yes | **108** | 2.7 (1.6 text only) | 1.5 | Apache-2.0 |
| WeMM-Embedding-Omni-5B | the best text retrieval, if you can wait for it | **0.579** | yes | 14 | 8.3 | 7.0 | Apache-2.0 |
| harrier-oss-v1-0.6b | text only; the embedder since August 2026 | 0.501 | no | 70 | 5.6 | 1.2 | MIT |

:::note
On 2026-12-11 EmbeddingGemma 2 was chosen to replace harrier: level with it
on text, best on pictures, and seven times faster than WeMM-5B. Until that
switch ships, `:8081` serves harrier, and this page records the measurements
the choice was made on. There is no setting yet that picks among the three:
the embedder is the one mecha's launcher pins. Running another means more
than the [files](#files) table. The model file and its flags come from the
launcher mecha ships and rewrites on every install, so changing them means
rebuilding mecha, or running your own server on `:8081`, which mecha leaves
alone. The name and vector length the graph is told are separate: mecha
writes them into the graph's `[[mcp]]` entry when it first creates it, and
never edits it again, so they are config and have to be changed there to
match. Change only the model and the graph refuses every search.
:::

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
new query gives a number that means nothing. Document search and persona
file search drop their stored vectors when the vector length changes, and
embed passages again as files are next read. Recall of earlier sessions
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
similar and unrelated text differently. The graph's duplicate and similarity
thresholds and the recall cut-off were set on harrier, and are measured again
as part of any change.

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
| WeMM-Embedding-Omni-5B | `tencent/WeMM-Embedding-Omni-5B-GGUF` | `language-Q8_0.gguf`, `mmproj.gguf` | `--pooling last --embd-normalize 2 -c 16384 -ub 4096` |
| harrier-oss-v1-0.6b | `mradermacher/harrier-oss-v1-0.6b-GGUF` | `harrier-oss-v1-0.6b.f16.gguf` | `--pooling last --embd-normalize 2 -c 32768` (the bench added `-ub 8192 -b 8192`) |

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
