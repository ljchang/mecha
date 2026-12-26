---
title: Overview
sidebar_position: 1
description: What mecha-graph is, how to install it, and how it becomes mecha's memory.
---

# mecha-graph

A personal knowledge graph that turns your own data — mail, calendar, notes,
messages — into context any agent can use. It is mecha's
[memory](/docs/features/memory), and it is deliberately its own project:
[github.com/ljchang/mecha-graph](https://github.com/ljchang/mecha-graph),
three crates on crates.io, served over MCP to any client, usable without
mecha at all.

**The deliverable is not a database, it's a context pack**: every interface
returns a token-bounded, provenance-carrying, freshness-stamped slice.

Data imports as **episodes** (append-only evidence, idempotent by source
id); linkers wire episodes to **entities** through mentions; and **facts** —
bi-temporal interpreted claims, each with episode provenance — are either
asserted directly by high-trust sources or staged as candidates that your
review promotes. *Episodes are evidence, nodes are things, facts are
beliefs, the context pack is the product.* The full mental model is in
[Architecture](/docs/features/memory/graph/architecture).

## Install

```bash
mecha features enable graph        # builds the MCP server, sets up embeddings, wires both
cargo install mecha-graph --locked # optional: the graph's own CLI
```

`enable graph` builds `mecha-graph-mcp` from a pinned commit of
`ljchang/mecha-graph` into `~/.mecha/sidecars/graph-mcp/` — never the
registry's latest — when no `mecha-graph-mcp` is on your `PATH`; one that is
there is yours and is used as it is. The build takes a few minutes and needs
cargo and a C compiler. If it fails, `graph` is not switched on and enable
says why. The `[[mcp]]` entry names the binary by its absolute path, so a
service with a short `PATH` still finds it.

When an update of mecha moves the pinned commit, `mecha features plan graph`
says so and `mecha features enable graph` builds the new server. That one upgrades
your graph database in place when it first opens it, and that cannot be undone,
so copy `~/.mecha-graph/graph.db` before you run it.

Embeddings come from a second llama-server on `127.0.0.1:8081`, serving
the model `mecha embedder` chose (EmbeddingGemma 2 on a new install; the
choices and what each costs are on [Embedding models](/docs/features/models/embeddings))
— its own port, because one llama-server holds one model and the chat
model's port must not answer embedding requests.

**`mecha features enable graph` sets that server up from nothing**
and writes the `graph` switch in [`[features]`](/docs/reference/configuration#features)
— an absent switch is off, and with it off mecha starts no graph server and
the graph verbs refuse. It shows the plan and, on one yes, installs what this
machine lacks: the llama.cpp engine if none is here, the pinned model, a
launcher under `~/.mecha/sidecars/bin/`, and the service that holds the port
from boot, loads the model on the first request and stops it after ten idle
minutes (systemd user units on Linux, a launchd agent on a Mac); the install
starts it once to check it answers. An embeddings server this machine already
runs is left alone and used. `mecha setup` offers the same step. It writes the
`[[mcp]]` entry below where none runs `mecha-graph-mcp` or is called `graph`.

By hand — a server you would rather run yourself — the
launcher's source is `scripts/llama/mecha-embed-server` in a mecha checkout.
It serves what `~/.mecha/embedder.choice` names (`mecha embedder use`
writes it), and harrier-oss-v1-0.6b when there is no record. First fetch the
model — for EmbeddingGemma 2, `hf download ggml-org/embeddinggemma-2-GGUF
embeddinggemma-2-BF16.gguf` — since the script looks for it in the Hugging
Face cache and refuses to start if it is missing; then run the script with
`MECHA_EMBED_PORT=8081` — it takes no arguments, and otherwise listens on
:18081, the port the on-demand proxy forwards to — or run `llama-server`
yourself with the flags in the [Files table](/docs/features/models/embeddings#files),
`--alias` the name mecha-graph asks for, and `--host 127.0.0.1 --port 8081
-ngl 999 --embeddings --embd-normalize 2`. The pooling flag follows the
model: `--pooling last` for the decoders (harrier, WeMM), where the default
returns plausible vectors that retrieve worse with nothing to say so, and
none for EmbeddingGemma, which pools by mean on its own.
What it costs is under [Beside the chat
model](/docs/getting-started/hardware#beside-the-chat-model).
To point it elsewhere, set `[llm] embed_url` in mecha-graph's config or
`MECHA_GRAPH_EMBED_URL` (mecha-graph 0.1.5); everything else is
self-contained. To see it work with no
personal data at all, a checkout's `eval/synthetic/run.sh` builds a
throwaway graph from a fictional corpus and grades 24 retrieval queries
against it.

## Feed it

```bash
mecha-graph source add ics --url '<secret-ical-url>' --me you@example.edu
mecha-graph source add mbox --path ~/Takeout/mail.mbox --me you@example.edu --retention capture_delete
mecha-graph source sync            # cursored, idempotent — re-runs are no-ops
mecha-graph link --auto
mecha-graph embed
mecha-graph query "what did we discuss about the pilot data?"
```

Per-source auth and configuration live in [Integrations](/docs/features/memory/graph/integrations).
The store is SQLCipher-encrypted at `~/.mecha-graph/graph.db`, with the key
beside it (mode 0600 — back it up separately); sends nothing anywhere, and
`redact` is a true delete. The full privacy story is in the
[repository README](https://github.com/ljchang/mecha-graph#your-data-stays-yours).

## Wire it into mecha

```toml
[[mcp]]
name = "graph"
command = "mecha-graph-mcp"
# The kg_* tools carry their own namespace; skip the graph__ prefix.
prefix_tools = false

# Which embedder the store is built for: mecha's on-demand embeddings
# server and the model it serves. `mecha embedder use` rewrites them on a
# switch; a width the store was not built for is refused.
[mcp.env]
MECHA_GRAPH_EMBED_URL = "http://127.0.0.1:8081"
MECHA_GRAPH_EMBED_MODEL = "embeddinggemma-2"
MECHA_GRAPH_EMBED_DIMS = "768"
MECHA_GRAPH_EMBED_MAX_CHARS = "8000"

# The graph holds other people's words, so reading it must arm the
# trifecta interlock. No MCP annotation can declare that; config forces it.
[mcp.capabilities]
untrusted_input = true
```

`mecha features enable graph` writes this entry for you, including the
embedder. Point it at another embedding server by changing the three
`MECHA_GRAPH_EMBED_*` lines together: the width must be what that model
returns.

Why the override matters — and how episodes, corrections, and review move
between the two projects — is the [Memory](/docs/features/memory) page's
story. Any other MCP client wires the same binary with none of this:
`claude mcp add graph -- mecha-graph-mcp`.

## Where you review what it proposes

The graph stages candidates rather than asserting them, which means there is
always a queue with your name on it. Several surfaces open onto the same store,
and none of them is the privileged one:

- **`mecha review sample`** — the command line, and what the others drive
  underneath.
- **`/queues` in the TUI** — the graph's merge queue in the same list as every
  other store waiting on you. See [the unified queue](/docs/features/automation/queues).
- **Review queues → Graph queue in [the web surface](/docs/features/interfaces/web)** — the same
  deck on a phone.
- **The graph page itself**, which is the interesting one. Opening an entity
  shows every fact the graph holds about it, and a fact the graph has *served
  to a run* but nobody has ruled on carries `Confirm` / `Refute` right there.
  That is **review-on-use**: the queue comes to you at the moment you are
  looking at the thing anyway, rather than waiting for you to visit a queue.
  A refuted fact stays visible, dimmed and marked — a recorded no, not a weak
  yes, because "we decided against this" and "we never looked" are opposite
  findings.

There is a live, clickable copy of both pages in
[the web surface](/docs/features/interfaces/web) — the `graph` and `review` tabs.

This is the half of the design that does not live in the graph repository: the
graph decides what to propose, and **a model never accepts its own candidate**
— acceptance crosses a human, structurally, which is why the queue exists at
all rather than a confidence threshold.

## How it improves itself

The graph is designed to get better with minimal oversight: an autonomy
ladder for extracted claims, a mechanical error contract for corrections,
and adversarial "gossip" sessions that surface gaps and contradictions —
the whole design, with its settled decisions and build order, is in
[Self-improvement](/docs/features/memory/graph/self-improvement).
