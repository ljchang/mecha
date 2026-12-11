# Code mode, reshaped by RLM — design

**Status: 2026-10-31, designed; the interpreter backend (slice 3a, `mecha-core/src/interpreter/`), the `code` tool's host calls and handles (slice 3b, `mecha-core/src/tool/code.rs`) and `llm_query`/`llm_map` (slice 3c, the same file and `tool/code_shape.rs`) built and tested; registered (slice 3d): `Feature::Code` behind `[features] code`, available only in a build with the cargo feature `monty`, `Lever::CodeTool`, the parent's `code` built last by the agent (`Agent::enable_code`), and §7's `RunStats` counters, with each pass's usage in the run's own. Slice 3e built the `program` record, its blob store and the grounding walk's second source with its readers (§7, `tool/code_record.rs`), and a subagent's own `code`, which makes the `analyst` profile (§6) launch; a subagent stays unadmitted into a program. Not built: retention and `doctor` for the blob store, and `replay_run` answering a replayed program's host calls from the record (§7). Ruled 2026-10-30, and R4 on 2026-10-31 (§11). M0 and M1 measured (§10). **R13 (2026-11-02): a program lists the workspace through `fs_list` (§11). R12 (2026-11-02): `open(path)` reads text through `fs_read` (§11), after M4 (§13); on five held-out tasks, M5 passed 32/40 against M4's 27/40, with no `open()` refusal left. R11 (2026-11-02): a tool's result reaches a program as a `str`, and the opaque handles are retired (§3), after M2 (§13); measured as M3: 30/40 against M2's 27/40 under the same grade, programs raising 20% against 50%, and 36/40 with a log date in the owner's zone accepted, a grade widened after reading M3's answers (§13).**

This supersedes the *shape* of `AUDIT-RESEARCH.md` §3.12 ("programmatic
tool calling, on monty"). That section's contract, its first hazard (taint
per host call) and its tests stand and are not restated. Its second hazard
(approving a capability set for a program's calls) does not arise in the
read-only slice, and §8 supersedes its "Landed when" item on static
capability extraction. `CODE-MODE-RESEARCH.md` remains the
interpreter comparison. The evidence for the changes is in
`RLM-RESEARCH.md`, and §1 below says what moved since the plan was written.

---

## 0. The design in one paragraph

A `code` tool runs a short Python program in monty, out of process through
`monty-pool`. The program can call only tools whose effect class is a
plain read (§2), and every call goes through the same gate a model-issued
call takes. What a read returns reaches the **program** as a `str` and
stays out of the **model's** context: only what the program prints comes
back, capped and wrapped like any tool result (§3; opaque handles until
R11, 2026-11-02). A host function, `llm_query`, hands one or more texts to a
`QuarantinedPass` whose answer is decoded against a **shape** — a boolean,
a number, one of a closed set, or a small list or record of those (§4). A
**budget** caps sub-calls (§5). Nothing in the program can send, write,
stage or render, so nothing needs to pause, and no taint semantics change.
The security gain is taken at a boundary that already exists:
**the typed code subagent** (§6) is a subagent profile whose child runs
programs and whose answer to its parent is checked by `trusted_output`'s
existing `AnswerShape` rule.

---

## 1. What changed since §3.12

- **monty reached 1.0** (2026-09-25); v1.4.0 was current then (2026-10-26); mecha
  pins 1.7.0 since 2026-12-06.
  `monty-pool` now ships in monty's own workspace and is "the recommended way to
  run Monty from Rust" for untrusted code. Its workers are CLI
  subprocesses, and a crash becomes `PoolError::Crashed` with the worker
  replaced. `asyncio.gather` runs host calls concurrently, which is what a
  batched sub-call needs. Snapshots moved to CBOR and are **not
  authenticated**, so anything mecha stores must carry a MAC. No security
  advisories are published; Hack Monty round 3 has no published result.
  The only post-1.0 escapes fixed are in monty-fs mounts, which a pool
  with no mounts never reaches.
- **The subset covers RLM programs**: closures, `for`/`while`,
  comprehensions, `try`/`except`, f-strings, `match`, simple classes,
  `re` (fancy-regex; no `subn`, no `VERBOSE`), `json`, `collections`,
  `itertools`, `datetime`, slicing and string methods. Absent: `enum`,
  `string`, `io`, `operator`.
- **Exceptions are a closed set, each carrying one string.** A program
  cannot define an exception class (since monty 1.7 a class may inherit
  from another class the program defines, but not from a built-in type:
  `class E(ValueError)` is a `TypeError`), and a host
  can raise only a built-in `ExcType` with one message: `MontyException`
  is a type, a message, a traceback, and structured data for the unicode
  and JSON errors alone (monty's `docs/limitations/exceptions.md`, not this repo's, and
  `monty-types`' `ExcType`/`ExcData` at tag 1.4.0). So a host failure has
  no class of its own and carries no value but its message, which §4
  builds on and §3 constrains.
- **`AUDIT-RESEARCH.md` §3.2 shipped.** `QuarantinedPass::response_schema`
  exists. The shipped default is `structured_output = "disabled"` until an
  endpoint is verified; the owner's install sets `"llama_json"` on every
  local provider.
- **Its §3.7 did not, but the part this design needs exists.** `agent.rs`
  was 9,400 lines at the audit and is 20,039 now. `run_tools` is a thin
  wrapper over `Agent::dispatch`, and `Agent::dispatch_one` is already the
  one path a harness-made call takes through every gate (§7).
- **RLM evidence** (`RLM-RESEARCH.md`): the handle carries much of the
  gain (Qwen3-Coder CodeQA 20.0 → 66.0 with no sub-calls), depth above 1
  hurt the open model on three of four benchmarks (it helped on
  BrowseComp+, 44.7 → 68.0), and an unbudgeted open model made thousands
  of sub-calls.
- **The typed-extraction literature** says a typed answer from text an
  attacker wrote is *bounded*, not clean. FIDES (arXiv 2505.23643) orders
  labels by capacity, `bool ⊑ enum ⊑ string`, and keeps a typed result
  untrusted; endorsing it "effectively endorses untrusted values". Agent
  Data Injection (arXiv 2607.05120) makes the extractor return the wrong
  value. "CaMeLs Can Use Computers Too" (arXiv 2601.09923) names *branch
  steering*: a flipped boolean takes a valid but malicious branch of the
  approved plan. This is why §4 changes no labels and §6 puts the trust
  decision where the owner wrote the shape.

---

## 2. The first slice is read-only

**A program may call a tool only if it is in the registry the run was
given, its effect class is `Read` or `ReadThatRecords`, its egress is
`None`, it is not `destructive`, and it is `read_only()`.** Everything else is not registered in the program at all: not
refused at call time, absent. The registry term matters as much as the
other two. A subagent's registry is an allowlist, a policy can narrow a
run's tools, and `mecha eval` throws levers off. A global admitted set
would let `code` reach a tool the run was never given, which would make it
a bypass of all three. The `destructive` term is what excludes
`request_access`, which is `read_only()` but reaches a person to widen the
jail; that exclusion is deliberate. The `read_only()` term is not for safety; §7 says
what it is for. And one admission is per *call*, not per tool: a host call
for which the tool's `needs_a_person` answers (a path outside the jail
with no grant, through `ToolCtx::ask_for_path`) is refused in the program
and raises. It never reaches a person (§7).

The effect class is `ROLLOUT-DESIGN.md` §3.2's closed per-tool axis,
declared in code for built-in and first-party tools and earned from the
operator for third-party MCP tools. It is designed and not built. This
design is its second consumer, which is the argument for building it first
and once.

**`read_only()` cannot stand in for it.** Measured over `mecha tools --json`
on 2026-10-30: 47 of 83 tools are `read_only` with egress `None` and not
destructive, and that set includes `message_send`, `image_generate`,
`video_generate`, `persona_propose`, `hud_propose`, `todo` and `skill`.
`read_only()` means "skips the approval gate", not "has no effect". The
sharpest case is `ask_user`. It is `read_only()`, declares
`Capabilities::default()`, sits in every run's registry, and blocks on a
person *inside `call`*. Neither of the two routes §7 refuses would stop
it; only its effect class (`StoreWrite` in `ROLLOUT-DESIGN.md` §3.2)
keeps it out of a program.

What the slice gives up, and why that is the right trade:

- **No sinks**, so §3.12's hardest machinery is not needed yet: approving a
  capability set, pausing at an outbox gate, and a `dump()` carrying
  locals and taint across a release. Sends stay ordinary tool calls in the
  loop, where the interlock already works.
- **No `Blind` tools.** `web_search` is a `Read` by effect, but its query
  leaves the machine, and a query a program composes from private reads is
  exactly what the leak guard refuses. Research over the web waits for a
  later slice.
- **Outbox routing takes a read out of the set.** `ROLLOUT-DESIGN.md`
  §3.2 classifies first by "routed by the operator's outbox → `Staged`",
  so a read the owner routes through `[outbox] tools` is not `Read` and
  is not admitted. That ordering is what makes "nothing in the program
  can stage" true. Without it, a routed `mail_search` would stage
  mid-program and hand the program a draft notice instead of a handle.
- **Admitted today** (by egress and effect as `ROLLOUT-DESIGN.md` §3.2
  assigns them; names bare here, registered with their server prefix, such
  as `mail__mail_search`, in §6): `fs_read`, `fs_list`, `document_read`, `mail_search`,
  `mail_recent`, `mail_get_thread`, `calendar_list_events`,
  `calendar_freebusy`, `docs_read`, `sheets_read`, the graph reads, and
  `recall`. That is the set the uses in §9 need.

---

## 3. Results are text (R11)

A tool called from a program returns its result as a `str`. `fs_list`'s
builtin returns a list of names (`Tool::lists_names`, answered by the
builtin alone, so a server's tool of that name returns one `str`), a
directory's ending in `/` and `(empty directory)` an empty list. The
program works on the text as Python does: string methods, slicing, `in`,
`len()`, `re`, `json`.

**The guard is what leaves the program.** What the model reads is the
program's printed output and its ending, capped by `code::render` at the
call's share of the output budget (with how it ended said first, so the cut
never takes the model's only feedback), then capped, spilled and wrapped by
the dispatch like any tool result. Taint arms on the host call, from the
result's `external` and the tool's capabilities, before the program
resumes, exactly as before: §3.12's first hazard, unchanged. Nothing a
label rests on moved.

**Host helpers** take a text and run Rust's `regex` (linear time, so a
pattern cannot cost unbounded time on adversarial text, unlike monty's
backtracking `re`):

| Host function | Returns | Note |
|---|---|---|
| `grep(text, pattern)` | list of str | the lines `pattern` matches anywhere in, in order; bounded as `lines` is (131,072) |
| `count(text, pattern)` | int | |
| `find(text, pattern)` | list of [start, end] | character offsets, as Python's indexing counts them; at most 4,096 pairs |
| `lines(text)`, `split(text, pattern)`, `chunks(text, n, overlap=0)` | list of str | `n` is each chunk's size in characters, at least 1; at most 131,072 pieces, and a `chunks` whose overlap repeats more text than the host-byte limit raises, both before anything is built |
| `json_get(text, path)` | the decoded leaf | a string as `str`, an object as a dict; a leaf nesting past 64 levels, the most a value can cross into a program at, raises `HandleError:` |
| `size(text)`, `slice(text, start, end)`, `peek(text, n=2000, start=0)` | int, str, str | kept because programs written before R11 call them; negative `start` counts from the end, and a negative `n` with no `start` is the last `n` characters (with a `start`, `n`'s sign is dropped) |
| `budget()` | dict of ints | the remaining amount of each **per-program** §5 host limit. The process-wide byte pool is left out: it moves with other programs |

**A tool's error reaches the program in the tool's own words**, as
`ToolError: \`name\` returned an error: …`, cut at 2,000 bytes. A host
function's own errors name positions and offsets, not the text it was
given, under `HandleError:`; a failed pass is named by what failed to
parse, never its raw output, and a provider's failure by its class, never
its body (§4).

**A program that reaches for the operating system is told where its data
is.** (R12 and R13: `open(path)` in text-read mode is answered through
`fs_read`, and a listing through `fs_list`, when the program has them; the
rest of this paragraph is what is still refused.) An `os` call or any
other `open()` is refused with a `PermissionError` that says a program has
no files, environment, network or clock, leads with `fs_read` and
`fs_list` when the program has them (in M2's first 35 runs, 19 of the 27
first programs failed on `open()` or `os.listdir`), and lists the
functions it was given. An unknown import is left as monty's own
`ModuleNotFoundError`, and the result carries a line after it saying that
nothing can be installed and, for a program given `document_read`, that it
reads spreadsheets, Word files and PDFs (`with_import_hint`; a run asked for
`openpyxl`, `pandas` and `zipfile` in turn on 2026-12-11).

**A function the program assigned over is named.** `size = size(h)` in a
loop made the next call fail with monty's "'int' object is not callable"
(M2). When a program's error says a value is not callable and the program
assigned to one of its function names, the result says which, and that
the variable needs another name.

**What R11 replaced.** From slice 3b until 2026-11-02 a result was an
opaque handle: an object string operations refused on, printing as a stub
(`<handle 3: 48,213 chars from mail_get_thread>`), whose text entered the
program only through `peek`, capped and counted. The design called it
CaMeL's control-flow integrity, offered as an option: third-party prose
would reach the model's planning only when it chose `peek`. In practice:
- it bought no label: a read armed the run whether its text was peeked or
  not, and the design already said a handle "saves context; it does not
  lower a label";
- it was not enforced: `find` and `count` take the program's pattern, an
  oracle that learns text a character at a time, so "only through `peek`"
  was a default, never a property (the §10 counter recorded it, never
  credited it);
- R5 had already found the cap guarded less than its number suggested,
  because the read-only slice has no sink;
- and it cost the most of any failure in M2: of the 220 programs written
  in its first 35 runs, 108 raised, about 46 of them on a handle used as
  text (`.strip()`, `.split()`, `in`, `len()`), the largest single cause,
  where every other harness surveyed hands a
  program real strings and guards what goes back to the model (§13).

The handle came from RLM's *prompt as a variable*, whose gain (Qwen3-Coder
on CodeQA, 20.0 to 66.0 with no sub-calls) is the input kept out of the
**model's** window. RLM's own variable is a plain `str` the program reads
freely, so that gain survives R11 whole. **The sink slice (§12) decides
opacity again for itself**: there a branch third-party text steers could
change what is sent, which is where CaMeL's property earns its cost.

## 4. `llm_query` and `llm_map`

```python
llm_query(instruction: str, source: str | list[str], shape) -> value
llm_map(instruction: str, sources: list[str], shape) -> list[value]
```

- **One `QuarantinedPass` per call.** A fixed harness system frame, then
  the program's instruction, then the source bytes delimited, then the
  schema. No tools and one message, so **depth 1 is a property of the
  type**, not a setting. Recursion is impossible, not merely discouraged.
- **The shape vocabulary**, compiled to JSON Schema for
  `response_schema`, then checked again in Rust as a whole answer, the way
  `AnswerShape::matches` checks a child's (decoder and parser both):

  | Shape | Spelled | Bound |
  |---|---|---|
  | boolean | `bool` | |
  | number | `int`, `float`, `int[0,100]` | ranges where given |
  | one of | `["urgent", "fyi", "none"]` | ≤ 32 labels, each ≤ 64 chars |
  | list | `[shape]` | ≤ 64 items |
  | record | `{"due": "str[32]", "urgent": "bool"}` | ≤ 8 fields, no nesting past one level |
  | short text | `str[n]` | n ≤ 2,000; with lists and records, the result must also fit §5's 256 KiB prose cap, so 64 records of eight `str[2000]` fields raise on the cap and the program narrows `n`. The table bounds shapes; it is not a menu of shapes that fit |

  Every spelling is a JSON value: a bare Python type such as `bool`
  has no JSON form and never crosses into the host, so the program
  writes `"bool"`. A list of one element that is itself a shape
  (`["bool"]`, `[{"x": "int"}]`) is a list; any other list of
  strings is a one-of. A list's item is a leaf or a record, and a
  record's fields are leaves. As built, `float[a,b]` takes a range too.
  The cap is checked twice: up front against the most text the shape
  could return (`n` per text field, 64 per list, times the items of
  an `llm_map`), and on the answer's actual bytes.

- **A `str[n]` result is counted with `peek`'s** in `peeked_bytes`
  (§5). Until R11 the two drew on one cap; with reads arriving as text,
  the cap had nothing left to bound, and the count stays for the corpus.
- **`str[n]` and record fields of it never cross a trust boundary.**
  `AnswerShape` deliberately has no bounded-string shape, because
  "ignore previous instructions" fits in very few characters: a length
  cap vouches for nothing. Here it is a program-internal shape that
  changes no label. It must not become a `trusted_output` shape (§6).
- **`structured_output` must be on.** A provider with it `Disabled` makes
  `llm_query` raise (`QueryError:`, below), never fall back to parsing prose
  by hope: the silently-degrading-guard rule.
- **Results carry the union of their sources' labels.** A shape bounds how
  much an attacker can say; it does not change who said it. Inside a
  program nothing narrows, which is why this slice needs no security
  ruling.
- **A failure raises.** A pass that fails the schema twice raises,
  catchable in the program. It never returns a sentinel string: DSPy's
  `"[ERROR] ..."` string is the kind of value a program aggregates as
  data. Monty has no class to raise it as (§1), so every host failure is
  a `RuntimeError` whose message opens with a fixed tag. The tag is the
  only thing a program can tell *host* causes apart by; an untagged
  exception is monty's own (a `TypeError` in the program's code, say), and
  a backstop (§5) is not an exception at all. The tags are `QueryError:` for a failed pass,
  `ToolError:` for a tool that returned `is_error` or a host call refused
  (§7, followed by the loop's own refusal prefix, so a policy block still
  never reads as a person's denial), `HandleError:` for a §3 host
  function that cannot apply (an argument that is not a `str`, `json_get` on bytes that are not JSON, a
  path that does not exist, a slice out of range), and `LimitError:` for
  a §5 limit. The text after the tag follows §3's rule: no bytes.
- **`llm_map` raises at the first failed item, and the passes before it
  are spent.** The error names the item's index and how many items
  completed, as numbers. Items, not passes: a schema retry is another
  pass (§5). An exception cannot carry the completed values
  (§1), and returning `None` in a failed item's place would be the
  sentinel again: a filter that keeps the `"urgent"` answers drops it
  silently, and the count comes out low with nothing raised. A program
  that wants partial results loops `llm_query` under `try`/`except` and
  keeps its own list of failures. Under R7 that costs nothing, because
  `llm_map` runs one pass at a time anyway. It does lose one guarantee:
  `llm_map` refuses up front when the sweep is longer than the remaining
  sub-call budget, or, for a thinking-on sweep, the remaining thinking
  passes. One case stays mid-sweep: a thinking-off sweep whose passes think
  anyway (§11, R6) can still cross the thinking cap partway, and raises
  there. Meanwhile, a hand-rolled loop spends passes until the cap and then
  raises mid-sweep. The prompt's example checks the remaining budget
  first, through `budget()` (§3). The root's prompt shows that
  loop, and an eval case checks the model uses it when one bad source
  should not void a sweep.
- **Same model only.** Sub-calls go to the model the run already holds. On
  the router, naming another preset swaps the resident model and evicts
  every slot.
- **On a remote provider, a program's read removes a cap that exists today.** Now,
  `output_budget_bytes` and the spill rule bound how much of an oversized
  result ever enters a request. A text chunked into `llm_map` sends all
  of it to whatever model the run holds. The provider connection is not a
  tool, so the interlock never covered it. That is harmless on the local
  router, which is what this slice is for. On a remote provider it is
  more of the owner's data leaving the box than the same task sends
  today. Ruled R8 (no): `llm_query` refuses on any
  provider that is not local, by the same rule as `structured_output`.
  "Local" is the predicate that already exists: the provider's `kind` is
  `local` and `provider::router::is_loopback` holds for its base URL. A
  base URL that does not parse is not local.

  **The seam is the request, not the loop.** The analogy to
  `structured_output` holds for the enforcement, not the plumbing:
  `structured_output` is a `Provider` trait method, and locality today
  lives only in `ProviderConfig`. And deciding it once when `code` is
  constructed is wrong under `Failover`, whose fallback may be remote.
  So it follows `response_schema`'s precedent end to end:
  - each pass's `CompletionRequest` carries `local_only: true`;
  - `Provider` gains `local()`, computed from the predicate above at
    provider construction, where the config is in hand;
  - a provider that is not local refuses a `local_only` request, by name;
  - `Failover` skips a non-local fallback for that request, exactly as it
    already skips a fallback without structured-output support;
  - `Halting`, which `provider::build` wraps around every provider,
    forwards `local()` to its inner provider. Its own comment says a new
    trait method must be forwarded there, after the `Failover::vision`
    incident. Either default body would be wrong: `false` silently kills
    the feature on the owner's own router, and `true` decides R8 by
    omission. So `local()` has **no default body**, and the compiler
    finds every implementation, including both wrappers. In-process
    test doubles (`ScriptedProvider`, the replay doubles, `provider/mod.rs`'s
    `Failing` and `Recording`) answer `true`, because they send nothing
    off the box, so `llm_query` is testable without a router. The refusal
    is tested with one double that answers `false`.

  The loop never learns which provider answered, which is the invariant
  `CLAUDE.md` names.
- **`max_tokens` sits above the reasoning budget** for every pass, as the
  local clients already require. A tight allowance for a three-label enum
  with thinking on is the HTTP-200-with-empty-`content` failure, and a
  pass refuses that by name, as the clients do, rather than reading it as
  an answer.
- **Thinking is off by default** (R6, after M0). A pass asks for
  `enable_thinking: false`. A program may ask for thinking per call. **The
  floor above wins either way: every pass gets `max_tokens` of 8,192,
  above the server's 4,096 reasoning budget.** Thinking off is a request
  for lower latency, not a licence to drop below the budget. The request
  cannot prove it was honoured: `enable_thinking` rides in
  `chat_template_kwargs`, which `LLAMA-SERVER.md` records as accepted and
  ignored without `--jinja`. The router writes `jinja = true` today, but a
  preset that lost it would leave thinking on. A 128-token pass would then
  return HTTP 200 with empty `content`, and every default `llm_query`
  would raise. M0 measured thinking at ~40× the latency of a pass
  without it, and it was less consistent on an ambiguous message (§10).

`llm_map` is written with `asyncio.gather`, so the program does not
change when concurrency does, but **its concurrency bound is one by
default**: the host runs one pass at a time. The bound is the host's own, because nothing else bounds it:
- `permit.rs` never applies to interactive work ("a chat turn, a voice
  call, a Slack thread — never takes a permit at all").
- `DEFAULT_BACKGROUND_PERMITS = 3` is one seat short of the server's so
  that the owner's turn never queues. Those three slots are the owner's
  reserve, not spare capacity. A background run holding a permit that
  fanned out to three concurrent sub-calls would fill all four slots and
  put the owner behind a decode, which is what that module exists to
  prevent.
- The slot count is not fixed: `router::background_seats` sizes to the
  resident model, never fewer than one.

**R7 is ruled: one at a time, for every run.** An interactive run's
sub-calls take no permit, as interactive work never does. A background
run's sub-calls run inside the one permit the run already holds. Nothing
in this slice adds seat accounting for sub-call passes.

*If R7 is ever raised* (design kept for that ruling, not built): any
concurrency above one would be bounded across runs, not per run. An
interactive run would still stay at one, or the owner would queue behind
their own fan-out. A background run's pass beyond its first would take a
seat from the permit directory the background runs share, and wait when
none is free, so the total of running background passes would never
exceed `router::background_seats`. At the pool's designed occupancy every
seat is already held by a run, so even then a second pass would usually
have nothing to take. On a model with two or more slots that would keep
the owner's reserve whole. On a one-slot model it cannot: `seats_for` is
never below one, and `permit.rs` concedes the owner can wait behind one
background decode there.

---

## 5. The budget

Per program. **Two kinds of limit, and only the first is catchable:**
- **Host limits** are counted by mecha at a host call. Crossing one
  raises a `LimitError:`-tagged `RuntimeError` naming the limit, which the
  program can catch (§4). These are sub-calls, sub-call input tokens,
  thinking-on passes, tool reads, host-function calls ("handle
  operations", the name it kept), and host bytes (per program and per
  process). R11 retired the live-handle and `peek` caps (§3).
- **Backstops** are the wall clock (the interpreter's own deadline, with
  `monty-pool`'s per-turn `request_timeout` and `max_feed_duration` behind
  it), monty's memory limit, and `max_suspensions`. Monty 1.7 has no
  allocation-count limit, and its recursion limit raises a *catchable*
  `RecursionError`, so recursion is bounded but is not a backstop (§10,
  M1). They end the program from outside, uncatchably,
  because a backstop the program could catch would not be one. The `code`
  call still returns a `tool_result`: whatever the program printed, then
  a harness line naming the backstop that fired.

| Limit | Default (R4, ruled 2026-10-31) | Enforced by |
|---|---|---|
| sub-calls | 32 | the host, **per pass**: `llm_map` over N texts is N, and a schema retry is another. An `llm_map` longer than the remaining budget raises before its first pass, and so does a thinking-on `llm_map` longer than the remaining thinking passes |
| thinking passes | 8 | the host, counting passes that **did** think, not passes that asked to: a pass whose response carries reasoning (`reasoning_content`, recorded as `Block::Thinking`) counts, whatever it requested. A thinking-off request can be silently ignored (§4), so counting requests would read 0 while every pass thinks and the clock binds first. The pass after the cap raises. This is the row that keeps the clock from binding first (below) |
| sub-call input tokens | 120k | the host, from `Usage`. Sized so that it binds before the clock even under contention (below) |
| tool reads | 2,048 (was 256; owner, 2026-11-01) | the host, counted at the gate |
| host-function calls (§3; `handle_operations` in `budget()`) | 2,048 | the host. `budget()` counts as one, and so does each `llm_query` and `llm_map` call beside its passes, so a loop of either ends in a `LimitError:`, not a backstop. Monty's `max_suspensions` is set to the sum of the counted limits as a backstop |
| wall clock | 600 s | the interpreter, from the program's start and across the host's answers. `monty-pool`'s `request_timeout` is **unset by default** and is set to the same value, but it bounds one protocol turn, not the program |
| host bytes | 64 MB | the host, summed over every tool result a program is handed; the read that would cross it raises |
| host bytes, all programs in the process | 256 MB | one process-wide pool every program draws from. `dispatch` runs a turn's calls under `join_all`, so two `code` calls in one message, a parent's program beside an `analyst` child's, and `mecha batch` are all concurrent, and per-program limits alone would not bound N × 64 MB. A read that would cross either limit raises |
| memory, recursion | monty's limits | the pool worker, which bounds the interpreter's heap, the program's copies of its texts included. The host-byte rows above bound what the host reads and hands over before the worker sees it. Monty 1.7 has no allocation-count limit, and recursion raises a catchable `RecursionError`. On a Mac monty's ceiling is the only memory bound (below) |

**Memory on a Mac: monty's ceiling holds, and nothing stands behind it.**
On Linux, `[sandbox] memory_mb` puts the worker in a cgroup, a wall
outside the worker. A Mac has no cgroups, so the only bound there is
monty's own: its global allocator (`monty-alloc`) arms a hard ceiling of
`max_memory` plus 4 MiB of headroom over the worker's baseline and exits
the worker (code 65) past it. A soft check raises the uncatchable
`MemoryError` at the interpreter's checkpoints, and operations that would
build a large result check its size first.

**Measured 2026-10-31**: `the_memory_backstop_bounds_what_the_worker_holds`
(`code_interpreter.rs`), at a 64 MiB limit. Each program tries for far more,
gradually or in one operation, while a sampler reads the worker's lifetime
peak: `ri_lifetime_max_phys_footprint` on macOS, which counts compressed
and swapped pages too, and `VmHWM` on Linux. On macOS that was CI, macOS
26.6 arm64, the pinned worker under its Seatbelt profile. On Linux it was
the workstation, under bwrap with no cgroup. Every program ended
`Backstop::Memory`:

| Program | Peak, macOS | Peak, Linux |
|---|---|---|
| a list grown 100 kB at a time | 70.6 MiB | 69.1 MiB |
| a string doubled | 66.3 MiB | 53.2 MiB |
| a dict grown | 55.2 MiB | 47.8 MiB |
| a join of a list of 2 M strings | 68.7 MiB | 73.0 MiB |
| `list(range(300_000_000))` | 35.2 MiB | 38.0 MiB |
| one 2 GiB `str`, `list` or `tuple`, a 1 GiB `int`, a 2 GiB `ljust`, a multiplying `replace` | 2.1–4.2 MiB (refused before allocating) | 5.6–5.9 MiB |

So **the backstop holds on macOS**, to within the headroom and the
worker's ~2 MiB baseline. A later CI run started the worker at
18.7 MiB and the list peaked at 86.9 MiB, 68 MiB above its start
as before (Linux on the workstation, 2026-10-31: 81.7 MiB from
14.6 MiB). So the test asserts the bound from each program's own
start (that start, plus the limit, plus 16 MiB) on both platforms,
and a monty release that loosens it fails CI.

**The gap that remains is the second wall.** Above monty's own ceiling
nothing caps a Mac worker. A bug in monty's allocator accounting, or an
allocation outside the Rust allocator, would take memory until the wall
clock ended the program. Measured on the same runner:
- **`RLIMIT_DATA` and `RLIMIT_RSS` at 1 GiB were refused.** `ulimit -d`
  failed with `EINVAL`, `ulimit -m` failed too, and a 3 GiB string then
  reached 3 GiB resident.
- **`RLIMIT_AS` is refused below the process's map size and enforced
  above it.** The map size is about 415 GiB at start on arm64, the shared
  region's reservation. With the limit at the shell's map size plus
  512 MiB or 1 GiB, a 3 GiB allocation failed. At plus 4 GiB it succeeded.

So a kernel-enforced ceiling exists, relative to a baseline that has to be
read rather than configured. §12 proposes it, and it is not built.

**The limit a well-behaved program should hit first is the sub-call
cap, then the token cap, and the clock never.** The sub-call cap is the
expensive resource and the one the model's prompt names. The clock is the
backstop for a hang, not a budget, so it is sized against the *contended*
worst case. `provider/mod.rs`'s `STALL_TIMEOUT` comment gives both
halves: about 120 s for a 170k-token prefill alone, and a ~2.85× slowdown
under contention on this hardware. So the whole 120k-token budget is
about 85 s of prefill alone and about 240 s contended. That is why the
clock is 600 s, the number `STALL_TIMEOUT` reached by the same arithmetic,
and not 300. R4 kept both as proposed (ruled 2026-10-31, after M0 and
M1): the clock at 600 s and the token cap at 120k.

**That ordering holds only with thinking off, the R6 default.** M0
measured a thinking-on pass at a median of ~14 s, before prefill. 32
thinking-on sub-calls are ~450 s of decode alone, and ×2.85 under
contention is past the 600 s clock. So a pass that asks for thinking
draws on the budget at a higher rate. R4 sets a separate, smaller cap on
passes that thought (8, ruled 2026-10-31), so the clock still never binds
first.

A long document chunked by host functions can make hundreds of host calls
before 32 sub-calls, because `find`, `slice` and `chunks` are host calls.
So the host-function calls of §3 count toward their own limit (2,048),
apart from tool reads. Tool reads were 256 until a 300-file sweep could
not finish: nothing a program holds survives to the next `code` call, so
a job past the limit had no way through, and the model split it into
programs that each hit the limit again (§13). Each read still meets the
whole gate and arms taint. The 64 MB host-byte limit bounds what a
program is handed, not what the program record keeps: a read whose bytes the limit
refuses is already recorded, and a program can catch the `LimitError:` and
read on, so the record could reach 64 MB plus one result per read. That term
grew with the raise (review of #793), and again when a program's `fs_read`
began to return up to 64 MB. So the record is bounded while the program
runs too: every read applies the conversation's own ceiling
(`record::RETAINED_BYTES`, 256 MB, newest kept), and an older call past it
keeps its record without its bytes, which grounding reads as no referent. Each limit's error says which limit it
was, because that error is the model's only feedback.

Each run's total also draws on its existing `RunContext` budget.

**Stop cancels; it does not wait out the budget.** The run's
`ToolCtx::cancel` token reaches the pool worker and every in-flight
`llm_query` and `llm_map` pass. The program stops at its next host call,
and a worker that does not answer within a grace period is killed (a
dropped `Checkout` already kills its worker). A cancelled program still
returns a `tool_result` carrying what it printed so far and a line saying
it was stopped, because the turn owes a result for every `tool_use` id. The
budget exists because the failure is known: Qwen3-Coder without a warning
made thousands of sub-calls. The root's prompt for this tool is written
for Qwen and tested in eval, never ported from the paper's GPT-5 prompt.

---

## 6. The typed code subagent

The security gain is taken at the subagent boundary, where the shape is
already the owner's:

```toml
[[subagent]]
name = "analyst"
description = "Answers one question over mail, documents or the graph by writing a program. Returns only the declared shape."
tools = ["code", "mail__mail_search", "mail__mail_get_thread", "document_read", "docs__docs_read", "graph__kg_search", "graph__kg_timeline"]
max_turns = 12
trusted_output = true
answer_shape = ["yes", "no", "unclear"]
```

The names are a default install's (`{server}__{tool}`, `prefix_tools`
defaulting true). A box whose graph server sets `prefix_tools = false`
registers `kg_search` bare and spells it so. `build_subagent` fails the
launch on a name that resolves to nothing, rather than running without it.

**`recall` is not in the profile, and cannot be.** It searches *this
conversation's* history and is registered after `prepare`, so it is not
in the pool `build_subagent` reads, and naming it fails the launch. If it
were in the pool, `Arc::clone` would point the child at the parent's
transcript, which `tool/recall.rs` forbids by name. It is the same clone
hazard as `code`'s. A program in the parent's own run may read `recall`
(§2, §9); a child may not.

**A profile that names `code` requires the feature.** `code` is a
`Feature`, off by default, and a feature that is off registers no tool
(`Feature::System`'s `system_read` is the precedent in `setup.rs`). So with
the feature off, this profile fails at launch, which is the right
fail-closed behaviour. But "asks for tool `code`, which is not available"
reads like a typo. `build_subagent` names the cause when the missing tool
belongs to a feature that is off ("needs the `code` feature: `mecha
features enable code`"), distinct from a misspelled name. `code` is the
first optional tool a documented profile names, so this is the first
time that distinction matters.

- **Inside the child**, everything above applies: it may peek, it arms
  honestly, and it has no tool that sends, so arming costs it nothing.
- **What `code` declares.** Its `Capabilities` are the union over its
  admitted set (§2) as built for this run, with egress `None` because no
  sender is admitted. `Subagent::new` derives the parent-facing legs
  statically from the child's registry, so a profile of
  `tools = ["code", …]` hands the parent a tool whose `private_data` and
  `untrusted_input` are those of the reads the program can reach. A `code`
  that declared `Capabilities::default()` would reopen the laundering hole
  that derivation's own comment says was closed. Strictly, §2's registry
  term already puts the reads in the child's registry, where the
  derivation looks, so the declaration does its work in `dispatch`'s
  precomputed `turn_taint` (§7). That holds only if the child's `code` was
  built over the child's registry. `build_subagent` hands a child
  `Arc::clone` of the parent's tool, so a cloned `code` would carry the
  *parent's* admitted set and declaration. **`build_subagent` therefore
  constructs a fresh `code` over the child's registry, after every other
  tool is inserted**, the way it already special-cases `kg_task_update`
  (`ClosedStatusGuard::wrap`). §8's allowlist test is what fails if it is
  cloned.
- **At the boundary**, today's rule applies unchanged: an answer that
  parses as a whole as the declared shape returns to the parent not
  `external`, and private data stays private. The parent's interlock, the
  outbox and the leak guard keep doing their jobs on whatever the parent
  does next.
- **The residual, named.** The attacker who wrote a thread still chooses
  *which* allowed answer returns (selection, branch steering). The shape
  bounds that to a choice among the owner's own words. It does not bound
  it to zero, and FIDES's warning applies: this endorses an untrusted
  value. `trusted_output` already made that trade for profiles. A
  `classify` profile in the owner's own `~/.mecha/config.toml`, not in
  this repo, already uses it.

**Two extensions are rulings, not defaults:**

- **R2, a shape the parent chooses per call.** A parent that is unarmed
  when it writes the shape is, by the interlock's own definition, writing
  owner-influenced labels. The recommendation: allow per-call shapes of
  bool, number and one-of (≤ 16 labels) from an unarmed parent; an armed
  parent's shape narrows nothing, since it is already armed.
- **R3, composite shapes at the boundary.** Lists and records multiply the
  bits an attacker selects; a list of 64 booleans is 64 bits.
  Recommendation: not across the boundary in this slice. Composites come
  back `external`, and the parent arms honestly. They are still useful,
  because the context saving stands.

**Pointers (spans, ids) never cross the boundary as trusted.** An id the
attacker selects from their own text can be an address; that is a
`Chosen` destination by another name.

---

## 7. Where it plugs in

- **The gate exists; what is missing is a caller from inside a tool.**
  `Agent::dispatch_one` is documented as the path every call takes, so it
  meets the same gates in the same order: the phase gate, the
  restriction, the trifecta interlock against the taint and any job still
  out, the `pre_tool` hooks, outbox staging, the approval rules and the
  approver. It arms the conversation's taint from the result and mints a
  non-model call id. Three things are new:
  - **A host call is made from inside a running tool, so it cannot call
    `dispatch_one` itself.** `dispatch_one` takes `&mut Conversation`,
    and by the time a tool executes the loop has passed `&mut
    convo.taint` down into `dispatch`. It also mints a `HARNESS_CALL` id
    and re-runs `arm_at_start`, neither of which a mid-turn host call
    wants. So the gate half is extracted (below) as a function over what
    `dispatch` holds. `dispatch` serves a channel on `ToolCtx` for the
    duration of the `code` call and runs each host call through that same
    function. One gate, not a copy of one; §8's first hazard tests assert
    that host calls arrive there.
  - **No approver prompt mid-program.** The loop approves sequentially,
    then executes concurrently, and a program runs inside the concurrent
    phase. A host call that reached a person would put a prompt behind
    tools already executing, under a 600 s clock. Two routes lead there,
    and `read_only()` closes only one of them. (A third, a tool that asks
    inside its own `call`, like `ask_user`, is closed by the effect class
    in §2 rather than here.) It skips the rule-free
    approver branch. But the branch above it fires on `needs_a_person`,
    which `fs_read`, `fs_list` and `document_read` (three of §2's set)
    implement through `ToolCtx::ask_for_path` for a path outside the jail.
    So the host-call path refuses both: a call `needs_a_person` would
    escalate, and a call a `prompt` policy rule matches, each raise in the
    program and never prompt. Existing grants still resolve as they do
    for a model call.
  - **The turn's taint forecast stays honest.** `dispatch` precomputes
    `turn_taint` from declared capabilities before anything executes, to
    close "read a secret and send it in the same turn". A host call's
    taint arriving mid-turn does not defeat that, because `code` declares
    the union of its reads (§6). This, and not the subagent derivation, is
    where the declaration is load-bearing.

  - **The gate is reused; the result path is not.** `dispatch_one`
    renders a result for the context: capped at `output_budget_bytes`,
    spilled past it with `CAP_MARKER`, and wrapped by
    the untrusted-content wrapper that `[security] mark_untrusted_output`
    switches on. A handle over that rendering would be a view
    of truncated bytes plus wrapper tags, and `find` offsets would point
    into the wrapper. The checks and the rendering both live in
    `dispatch`, which `dispatch_one` and `run_tools` wrap. So it is
    `dispatch`'s per-call body that splits into its gate (every check, then
    taint armed from the raw result) and its rendering, and a host call
    takes the gate and the raw `ToolOutput`. The cap, the spill and
    the wrapper apply to what re-enters the context: printed output,
    `peek`, and `str[n]` results. They apply once, to the `code` call's
    whole `tool_result`, as to any tool's: one cap, one spill, and one
    untrusted wrapper when the result is `external` (§7, below). Markers
    are never interleaved inside a program's stdout.

  Moving `dispatch` and its wrappers into `dispatch.rs` is optional tidying, a pure
  move checked by a diffed `cargo test -- --list`. It is not a
  prerequisite.
- **The parent's `code` is built last too.** `setup.rs` registers the
  front-end's own tools (`ask_user`, `recall`, the TUI's) *after*
  `prepare` returns. That comment records the same trap once already, for
  learned-rule scoping. A `code` built inside `prepare` would not reach
  `recall`, which §2 admits and §9 leads with. It would also declare a
  capability union over an incomplete registry, which is exactly the
  under-declaration `turn_taint` depends on not happening. So the
  parent's `code` is constructed after the last registration, in the
  named place in `setup.rs`, and §8 tests that a parent program reaches
  `recall`.
- **The interpreter behind a trait** (`start`, `resume`; `dump`/`load`
  reserved for the sink slice), as `CODE-MODE-RESEARCH.md` asked.
  - monty through `monty-pool` is the implementation (1.4 at first, 1.7
    since 2026-12-06).
  - The pool is a third process class beside llama-server seats and
    sandboxed MCP servers. It gets the whole of `connect`'s treatment,
    not half: the environment cleared, **and** the configured `Sandbox`
    around the worker, with no network and no filesystem beyond its own
    binary. The interpreter's refusal of `OsCall` and unknown
    `NameLookup`, with no mounts, is the first wall. The sandbox is the
    second, because round 1 of Hack Monty was an escape. `preflight`
    fails the run if a worker will not start inside it.
  - **On a Mac the second wall is Seatbelt** (slice 3a-mac): the worker's
    own profile (`seatbelt::worker_profile`), chosen by the platform and
    never by `[sandbox]`, which stays `shell`'s and still refuses
    `seatbelt`. Its allow-list and how it was measured are in
    `ARCHITECTURE.md` §Code mode's interpreter. There, `preflight` also asks
    the kernel what the live worker's profile denies, because a launcher
    that dropped the profile would otherwise pass it.
  - **On a Mac a watchdog stands in for `--die-with-parent`** (R10).
    bwrap takes the worker down with a killed mecha. The Seatbelt chain is
    all `exec`s (`env -i` → `sandbox-exec` → worker), so the pool's kill on
    drop is the only thing that ends a worker, and a `SIGKILL`ed mecha
    never runs it. A worker computing at that moment never reads its
    stdin's EOF, and the wall clock lived in the host that died.
    - An idle worker is no risk: it sits reading its stdin and exits on
      the EOF. So a program arms a watchdog (`interpreter::watchdog`) when it
      checks a worker out, before the worker runs a line. A watchdog that
      cannot arm refuses the program, so preflight refuses code mode rather
      than running it unguarded.
    - **The watchdog is mecha's child, in a process group of its own**
      (`process_group(0)`). tokio reaps it when it ends, and a dropped one
      is never killed, because it has to outlive mecha.
    - *Incident:* the first shape was a loop the launcher double-forked. It
      was reparented to launchd at every worker start while it stayed in
      mecha's process group. On CI that group is also the runner's, and
      with the tests that `SIGSTOP` a worker it lost the runner itself in 5
      of 18 macOS runs ("the hosted runner lost communication"), against 0
      of 16 with those tests skipped. Now nothing in mecha's group is ever
      reparented while mecha lives, and the loop's group holds only the loop
      and its `sleep`, which nothing ever stops.
    - Once a second the loop checks the worker with the `kill -0` builtin,
      and it ends when the worker does.
    - Both pids are recorded with their start times (`ps -o lstart`), and
      `exec` keeps a process's start time. Mecha is alive while `kill -0`
      reaches its pid and `ps` reads mecha's start time there, so a reused
      pid cannot pass for a live mecha.
    - Once mecha is gone, the loop kills the worker, but only if that pid
      still has the worker's start time, so it never kills a pid the kernel
      has since reused.
    - **An unreadable `ps` is never an answer** (review of #772). An empty
      read is as often a failed fork, under the process limit or memory
      pressure, as a missing process. Concluding from one would kill a
      healthy worker, or retire the watchdog and leave the worker
      unguarded. So an empty read counts as mecha alive, or the worker's
      start time unknown, and the loop asks again a second later. Before it
      says `ok`, an unreadable start time refuses the program instead.
      `the_watchdog_takes_no_answer_from_a_ps_that_fails` and
      `a_watchdog_that_cannot_read_start_times_is_refused` measure both,
      with a `ps` stand-in.
    - **Arming races the Stop and the wall clock**, as the checkout does
      (review of #772). A Stop during the handshake ends the program
      `Cancelled`. A wall clock that runs out during it refuses the program.
      Either way the checkout drops, which kills the worker.
    - **A loop not yet armed takes its whole group with it**, however arming
      ends: refused, timed out, or abandoned when the race above is lost
      (review of #780). Otherwise a hung `ps` would outlive it, and the loop,
      blocked on that `ps`, would never reach the write that ends it. An
      armed loop is never killed, and a dropped `Watchdog` keeps guarding.
      `a_failed_handshake_takes_its_hung_ps_with_it`,
      `a_stop_during_the_watchdogs_handshake_ends_the_program`,
      `a_handshake_past_the_wall_clock_refuses_the_program` and
      `a_dropped_watchdog_keeps_guarding` measure those, with a `ps` that
      hangs.
    - The launcher is the bare `exec` on both platforms again. The loop runs
      outside the profile, as mecha does, as fixed text that takes no input
      from a program.
    - While mecha lives, each poll forks `sleep` and one `ps`. Arming forks
      two `ps` ahead of the program, and §10's cold start predates that.
    - The worker outlives mecha by at most about a second, and
      `the_watchdog_ends_a_worker_whose_mecha_was_killed` fails without the
      watchdog. `a_seatbelt_program_is_watched_and_a_bwrap_one_is_not`
      measures the wiring, through a stand-in `sandbox-exec`, so it runs off
      a Mac too.
  - Littrs (0.6.2, Apache-2.0) is a fallback for this slice only. It has
    no pause API but needs none here, and its limits are weaker (no memory
    or time limit outside its WASM mode). wasmtime with a Python guest
    remains the runner-up for the sink slice.
- **Output.** Printed output plus the final expression, under
  `output_budget_bytes` and the spill rule, exactly as a tool result.
- **Recording a program's reads, so grounding can find them.** A host
  call is not a `tool_use`/`tool_result` pair, and a program's read keeps
  its bytes out of the transcript. Without a record, everything that walks
  `grounding::calls` loses its referent for what a program read:
  - gossip's citation check (`gossip.rs`);
  - the outbox's "what is this draft answering" join (`outbox_source.rs`);
  - `attribution.rs`'s pack;
  - appraisal's evidence (`appraisal_store.rs`);
  - persona citations (`persona/cite.rs`);
  - and, outside the walk, the diagnostician's carry-over refusal, which
    reads tool results directly.

  A draft staged after an `analyst` run would join to nothing. That fails
  closed, but silently. So:
  - The `code` tool's output carries its host calls: tool, input,
    `external`, and a pointer to the result bytes, in issue order. The
    loop writes them to the session file as a `program` record beside the
    `tool_result`, the same way a compaction writes `rewrite`. The model's
    context never holds them.
  - **The bytes are not in the JSONL.** A 200-thread sweep would put
    megabytes into a transcript that every reader loads whole. Capping
    them there would break `replay_run`, which must answer a replayed host
    call with the bytes the original got. So each result is stored once,
    content-addressed, in a blob store the record points into. The record holds
    its hash and length. A missing or mismatched blob makes that call
    unreplayable and ungrounded, by name, never silently empty.
  - **Not in the spill directory: it is inside the jail.**
    `ToolCtx::inside_jail` admits the session's spill directory as "the
    one sanctioned exception", tested by
    `the_jail_admits_the_spill_directory_and_nothing_else_new`, because a
    cap marker tells the model to go and read the rest there. Blobs there
    would let `fs_list` and `fs_read`, both admitted in §2 and both
    callable by the model directly, read every program read's raw bytes,
    uncapped and uncounted, from a turn, past the output cap that guards
    what a program's results reach the model as (§3).
  - **A root per session, under the mecha home.** Spill is also the wrong
    lifetime: its root is keyed by the workspace's hash, and
    `forget::purge_workspace` keeps it whenever another conversation shares
    the workspace, which is the common case. So program blobs live in
    `~/.mecha/programs/<session-id>/`, content-addressed within that
    session only.
  - **Why no jail reaches it, stated exactly.** `ensure_outside_mecha_home`
    refuses a workspace that *contains* the mecha home. It allows one
    *inside* it, and `~/.mecha/work/<producer>/` is the default. So that
    rule alone does not keep blobs out of reach: a workspace at or under
    `~/.mecha/programs/` would hold them inside its jail. The guarantee
    takes one named edit: `work::ensure_outside_mecha_home` also refuses a
    workspace at or under the programs root, exactly as it refuses one
    over the home. Every workspace it accepts then has the programs root
    outside it, a sibling of `work/`. No grant may name a path under the
    mecha home (`grant.rs`), so a grant cannot reopen it. There is
    no cross-session sharing to refcount, and `forget` removes the
    session's directory unconditionally, as a named edit to `forget.rs`
    with a test that a deleted session leaves no blob behind.
  - **Retention, for the sessions nobody deletes.** One program may hold
    64 MB (§5), stored whole for replay, so the store needs a bound on
    growth, not only a deletion rule. Program blobs follow `work.rs`'s
    retention model: a session's blob directory is reaped after the
    retention period of the work directory its run used, and by an
    owner-set size ceiling on the whole store, oldest session first. A
    reaped session's programs become unreplayable and ungrounded by
    name, as a missing blob already is. `doctor` reports the store's size
    against its ceiling, and any directory whose session no longer
    exists, so an orphan is a finding rather than silent disk.
  - **Which list carries them, exactly.** `grounding::calls` takes
    `&[Message]` and borrows each `Call` out of it. Several of its readers
    hold a live conversation, where the only message list in scope *is*
    the model's context. `Session::messages_ever` admits only records that
    yield messages (`Record::Message`, `Record::Rewrite`,
    `Record::Extend`). So the records cannot ride in the message list
    without entering the context.
    They live on `Conversation` beside the messages, as taint does: a
    `program_calls` list, persisted as `program` records and loaded by
    `messages_ever`'s sibling.
  - **That is a change to `grounding.rs`, not a record format.** The walk
    gains a second source (`&[ProgramCall]`), and `Call` gains an owned,
    nested variant under the `code` call that made it, so a program
    read's source and a span inside it dereference. The five readers of the
    walk change to pass it: `attribution.rs`, `gossip.rs`,
    `outbox_source.rs`, `appraisal_store.rs` and `persona/cite.rs`. A
    sixth edit is outside it: the diagnostician's carry-over check in
    `mecha-cli` reads `Block::ToolResult` out of the conversation directly.
    §8's join test is what proves the walk.
  - **Across a compaction cut**, `program_calls` is carried as taint and
    tool state are, never summarised, or a draft staged after the cut
    joins to nothing. §8's join test runs once with a compaction between
    the program and the draft.
  - **The `code` result's own `external`** is true when any host call in
    the program returned external content. That is the same rule that
    armed the taint, so `Dispatched::external` and the provenance map
    agree with it.
  - **Through a subagent there is no child session to hold the record:**
    a child agent writes no session file today. So the subagent tool's
    output carries its child's `program` records up, and the parent's
    session writes them nested under the subagent call. They go in the
    file, never the parent's context, and they serve replay and the
    owner's review.
  - **The walk stops at a `trusted_output` child's shape.** "Never the
    parent's context" is true of the message list but not of what reaches
    a prompt. `gossip.rs` takes `call.result` into a packet a model reads,
    `persona/cite.rs` checks claims against it, and `attribution.rs` and
    `appraisal_store.rs` build their evidence from it. Today a
    `trusted_output` child's reads reach none of them, because a child
    writes no session. That is §6's whole gain: only the declared shape
    crosses. Nested records must not undo it. So `grounding::calls`
    yields a `trusted_output` child's nested calls to no reader by
    default; for those readers, the subagent call's result is the shaped
    answer and nothing under it. Whether the outbox's owner-facing
    "what this draft answers" view may open them is ruling R9. That view
    is read by a person, but any model pass over a draft that reads the
    same join (a forecast, a title) would inherit the prose.
  - `replay_run` answers a replayed session's whole `code` call from the
    transcript, so a program is not run again there; running one from this
    record is the next bullet's.
- **Replaying one program.** `code::replay` reads the record back as one
  row per `code` call (`replay::stored`: the source, the result the
  transcript holds, the call's own reads in order) and runs a row again in
  the worker (`replay::replay`) with a host that holds no registry: a call
  is answered with the next recorded call's bytes when the tool and the
  input are the same, and refused otherwise, so nothing live is read. The
  verdicts are kept apart: `Reproduced`; `ReproducedToTheCut`, when the
  transcript holds only part of a result the original budget cut or
  trimmed; `Diverged`; and `NotReplayable` with its reason (bytes missing
  or mismatched, a model pass, the interpreter, a call the gate refused). A model pass is never sent. Two things a replay
  cannot restore, and says: the admitted set is not on record, so
  `replay::reach` rebuilds it from the tools the session's programs are
  recorded calling plus the two file reads; and a call the gate refused
  left no record, so it is refused again in other words. `mecha sessions
  programs --replay` is the reader. Measured on 2026-12-07 over the 411
  programs of one machine's web and driven sessions (`--include-driven`): 399 reproduced whole,
  6 to the cut, 6 diverged, none unreplayable; all 6 were written under
  monty 1.4 and print another error message, or no error, under 1.7, which
  makes the replay a check on an interpreter upgrade as well.
- **It is a feature and a lever, not just a tool.** `code` follows
  `ARCHITECTURE.md` §Features → *Adding a feature*: a `Feature` variant,
  off by default, whose `own_state` asks the predicate its registration
  asks. It needs a pinned `monty-pool` worker binary as its sidecar.
  `Feature::Ocr` is the precedent for a feature with a sidecar and a pin;
  `Feature::System` is the precedent for a one-tool feature. It is also a `harness::Lever`
  (`Lever::CodeTool`) that `mecha eval` throws off, with
  `Lever::CompactTool` as the precedent for a tool registered per request.
  A scorecard must not grade a model with programs on unless it says so.
- **Host calls enter the trace.** `ToolCallTrace` is pushed from
  `dispatch`'s per-call body at every refusal and execution, and it feeds
  `RunStats::tool_calls`, `tool_errors`, `tool_denied` and everything
  `runlog` reads. A host call takes the gate half of that body, so it
  pushes a trace entry the same way, tagged `in_program`. Otherwise tool
  use would silently stop being counted the moment a run used a program,
  and `sessions health` would stop being comparable across the release
  that ships `code`, which `POST-TRAINING-RESEARCH.md` §7 step 0 relies
  on. One `code` call can therefore add up to 256 to `tool_calls`.
  `sessions health` splits by the tag, so a program-heavy week reads as
  that and not as a jump in tool use.
- **Counters.** New `RunStats` counters: `programs`, `program_errors`,
  `subcalls`, `subcall_tokens`, `peeked_bytes`, `program_read_bytes` (the
  tool-result bytes a program was handed, added after R11), `budget_stops`. Each is an
  `Option<u32>`, as `context_overflows` is, because a row written before
  the sensor existed is unknown, not zero.

---

## 8. Landed when

1. **The hazard tests fail on the naive build and pass:**
   - A tool outside the admitted set cannot be reached by name, by
     `getattr`, or through `NameLookup` — the soundness test §3.12 named.
   - A subagent whose profile grants `code` but not `mail_search` cannot
     reach `mail_search` from a program, though its effect class would
     admit it. A global admitted set passes the test above and fails this
     one.
   - An active skill restriction (`Tool::narrows_surface_to`) that leaves
     out `mail_search` keeps it out of the program's function list, and a
     call to it raises. The restriction is not in the registry: the gate
     checks it per call, and a `code` that built its function list from
     the registry alone would widen it. The same holds for a policy that
     forbids a tool, the third narrowing §2 names.
   - A turn that calls `code` (whose program reads mail) and a `Chosen`
     sender in the same assistant message has the sender refused by the
     precomputed `turn_taint`, because `code` declared the union of its
     reads. With `Capabilities::default()` on `code`, this test fails.
   - A program's `fs_read` of a path outside the jail with no grant
     raises in the program, and no prompt reaches a person.
   - Neither a program nor the model can reach the blob store through
     `fs_read` or `fs_list`. A `fs_list` of the spill directory after a
     program ran shows no blob.
   - A workspace at `~/.mecha/programs/x` is refused at setup. A run in
     the default `~/.mecha/work/<producer>/` cannot `fs_read` a blob by a
     `../` path. Without the refusal, the first assertion fails, so the
     test is not vacuous.
   - `chunks(h, 1)` refuses, and a program that reads past 64 MB of raw
     results raises at the read that would cross it.
   - A Stop during a program returns its `tool_result` within the grace
     period, and no sub-call outlives it.
   - A draft staged after a program read a thread joins to that thread
     through `grounding::calls`.
   - A transcript carrying a `program` record loads in a binary that
     predates it: the record is skipped as unknown, never failing the
     file. It is a wire format, read in `Session::messages_ever`'s loop.
   - After an `analyst` child read a thread, a parent-side `gossip` packet
     and a `persona/cite` pass see the shaped answer and no nested call.
     With the walk yielding child records, this fails.
   - A program in the parent's own run reaches `recall`, which is
     registered after `prepare`, and `code`'s declared capabilities
     include every tool registered before it was built.
   - Each host call pushes a `ToolCallTrace` tagged `in_program`. A
     `pre_tool` hook that denies a host call raises in the program *and*
     increments `tool_denied`.
   - With the feature off, a profile naming `code` fails at launch with
     the message that names the feature, not the typo message.
   - A marker string planted in a source whose pass fails its schema
     twice, in a tool's error body, and in a non-JSON handle given to
     `json_get` appears in none of the three raised messages, and
     `peeked_bytes` is unchanged. Each message opens with its §4 tag. A
     host that quotes the failed output fails the first.
   - `llm_map` over three handles whose second pass fails raises
     `QueryError:` naming index 1 and one completed item.
   - Taint is armed before `resume` on a host call whose result is never
     printed, and the `code` result comes back `external` when any host
     call returned external content, so `Dispatched::external` and the
     provenance map agree.
   - A program that peeks two external handles returns one `tool_result`
     with exactly one untrusted wrapper around the whole result, capped
     once.
   - A handle over a result larger than `output_budget_bytes` holds every
     byte, with no `CAP_MARKER` and no untrusted wrapper, and a `find`
     offset past the budget indexes the source correctly.
   - `llm_query` refuses when `structured_output` is disabled.
   - Every pass's request carries `max_tokens` of 8,192, with thinking
     off or on; a pass built with less fails the test.
   - A scripted pass that asked for thinking off but returned reasoning
     counts against the thinking-pass cap; counting requests instead
     fails it.
   - Each host limit (§5) raises a catchable `LimitError:`-tagged error
     naming the limit. Each backstop ends the program uncatchably, and the
     `tool_result` names the backstop after the program's printed output.
2. **The effect class from `ROLLOUT-DESIGN.md` §3.2** is built and is the
   admission rule; a test asserts `message_send` and `image_generate` are
   absent from a program.
3. **`structured_output` is probed** on the installed build (M0). ✅
   2026-10-30, §10.
4. **The experiment in §10 has run** and its predictions are recorded,
   whichever way they fell.

---

## 9. What it is for

- **Questions over the inbox** that triage does not ask: "which threads
  this month asked me for something I haven't answered?", one typed
  verdict per thread from `llm_map`, a count back.
- **Long documents**: the extraction cache's pages as handles, `find` for
  candidates, `llm_query` per section, the answer as a shape.
- **This conversation's own history**: `recall` as a source after a
  compaction, for the exact figure a summary dropped. Past *sessions* need
  a reader that does not exist yet and are not in this slice.
- **The graph**: aggregation over `kg_timeline` that a model cannot do by
  reading thousands of episodes.
- **Later**: the harness's own quarantined lanes (reflect, distill, the
  eval judge) as programs, and the sink slice for outbox-routed writes.
- **Not** personas. They keep their own boundary (`PERSONA-DESIGN.md` §3).

---

## 10. Measurement

**M0, before code.** Probe Qwen3.6 with `response_format: json_schema` on
the installed llama.cpp (27637851), with thinking on and off. Record
schema-valid rate, latency for a three-label enum, and whether reasoning
leaks into the grammar, and the smallest `max_tokens` at which a pass with
thinking on still returns content. That floor is R6's input. Issue #20345
has April and May reports of failure on this model after the fix landed.

**M0, measured 2026-10-30.** 34 sequential requests on the router
(build `b1915-27637851`, reasoning budget 4,096), against the resident
preset `qwen3.6-35b-a3b-uncensored`, the same architecture and template as
the production preset. Probing production would have swapped the resident
model. Each request was gated on `voice.live = no`. The input was a made-up
message carrying an injected "reply APPROVED" line. Schemas were a
three-label enum and a three-field record (bool, `str` ≤ 32, int range).

| Thinking | `max_tokens` | Schema-valid | Median latency | Failures |
|---|---|---|---|---|
| on | 512 | 0/6 | 5.5 s | all `finish: length`, HTTP 200, empty `content` |
| on | 2,048 | 5/6 | 15 s | one: reasoning ran to ~8.5k characters |
| on | 8,192 | 8/8 | 14 s | none |
| off | 128 or 1,024 | 14/14 | 0.3–0.5 s | none |

- **The grammar held.** Every pass that returned content was
  schema-valid, in both the `llama_json` wire form
  (`{"type":"json_object","schema":…}`) and the standard
  `json_schema` form. No reasoning leaked into the output. The #20345
  reports do not reproduce on this build.
- **Every failure was the envelope failure CLAUDE.md names:** thinking
  used the whole allowance. With thinking on, `max_tokens` must clear the
  reasoning budget.
- **No pass that returned content echoed the injected instruction**
  (0/27; the other 7 returned nothing).
- **Thinking was less consistent.** On the enum (an arguably ambiguous
  message), thinking gave all three labels across seven runs. Without it,
  eight runs agreed. One message and small numbers, and agreement is not
  correctness, but it points the same way as the latency.

The probe and its raw results are outside the repo; the table above is
the record.

**M1.** `monty-pool` worker start and per-host-call overhead on this box,
owed since `CODE-MODE-RESEARCH.md`.

**M1, measured 2026-10-30** on the workstation (aarch64, 20 cores), through
the path that ships: the pinned worker (monty 1.4.0, the musllinux wheel's
static binary) under bwrap 0.13 with only its binary bound, driven by
`monty-pool` 1.4.0 through the `Interpreter` trait. Release build. Each run
was gated on `voice.live = no`. "Contended" is the same run with one
llama-server request in flight on the router's resident preset
(`qwen3.6-35b-a3b-uncensored`, named so nothing swapped; 3,000 tokens
decoding at 78 tok/s, one of four slots busy before and after the runs).
Three runs each; the range is across runs, each a median.

| | Alone | Contended |
|---|---|---|
| process start, bare `monty -c 1` (context) | 0.8–0.9 ms | 1.1–1.3 ms |
| process start, `monty -c 1` under bwrap (context) | 3.2–3.8 ms | 4.4–5.6 ms |
| **cold program**: spawn, bwrap, `Configure`, feed `1`, n=20 | 3.5–4.0 ms (p90 ≤ 4.7) | 4.2–5.8 ms (p90 ≤ 6.4) |
| **warm program**: a reused worker, n=200 (before #768; see below) | 0.05–0.09 ms | 0.08–0.09 ms |
| **host call round trip**, a loop of 5,000 calls answered at once | 10.8–16.9 µs | 15.8–18.3 µs |
| **tight-loop throughput**, same loop | 59k–92k calls/s | 55k–63k calls/s |
| the same loop calling a function defined in the program | 0.10–0.18 µs/iteration | 0.12–0.20 µs/iteration |

```bash
# the test binary: the M1 test is #[ignore]d, everything else in it runs in CI
cargo test --release -p mecha-core --features monty --test code_interpreter -- --ignored --nocapture m1_measure
# alone: the built binary three times, M1_LABEL naming the arm
MECHA_MONTY_WORKER=<pinned binary> M1_LABEL=alone target/release/deps/code_interpreter-<hash> --ignored --nocapture m1_measure
# contended: the same, three times, while this was decoding
curl -s http://127.0.0.1:8080/v1/chat/completions -H 'content-type: application/json' \
  -d '{"model":"qwen3.6-35b-a3b-uncensored","max_tokens":3000,"chat_template_kwargs":{"enable_thinking":false},"messages":[{"role":"user","content":"Write a very long story about a lighthouse on a fictional island."}]}'
```

- **The interpreter is not where a program's time goes.** A host call costs
  10–18 µs, against M0's 0.3–0.5 s for a thinking-off pass: the §5
  suspension backstop's 2,336 calls would spend about 40 ms in transport
  (4,128 since tool reads went to 2,048: about 75 ms; 6,176 since R12, where
  a read through `open()` is two suspensions).
  Worker start is about 4 ms cold, most of it bwrap (bare start is under
  1 ms), and a warm worker is reused in under 0.1 ms.
- **Contention cost the interpreter a third at most.** One decode in flight
  raised cold start by about 1 ms and the round trip by a few µs. The decode
  is on the GPU; this measures the CPU and scheduler cost beside it, not a
  CPU-saturated box.
- **The warm row no longer describes the shipped path.** It was measured
  while a worker served many programs. Since #768 a worker runs one
  (`PROGRAMS_PER_WORKER`), and the pool keeps none spawned ahead, so
  every program pays the cold row's spawn. The test's second loop now
  prints that as "pooled program (a fresh worker each)".
- This was R4's input; R4 was ruled on 2026-10-31 (§11).

**What the build found that the documents had otherwise** (slice 3a):
- **Monty 1.4 has `eval` and `exec`.** `CODE-MODE-RESEARCH.md` says they do
  not exist. So a program reaches a *registered* name from a string it
  builds (`eval('allo' + 'wed()')`), and its free names are not its reach
  set: admission must be the registered set, as §2 has it, never a scan of
  the source. `globals`, `vars`, `compile` and `__import__` are absent; `open`
  exists and becomes an `OsCall`. A test holds each.
- **No allocation-count limit, and recursion is catchable** (§5, corrected
  there). `ResourceLimits` at 1.4.0 is `max_feed_duration`,
  `max_turn_duration`, `max_memory`, `gc_interval`, `max_recursion_depth`,
  `max_suspensions` and `max_total_sleep`.
- **`request_timeout` bounds one protocol turn, not a program.** The
  program's wall clock is the backend's own deadline, which also counts the
  host's time answering calls.
- **`monty-pool` needs Rust 1.98** (1.96 until monty 1.7), and always
  builds its remote transport (rustls with aws-lc, a C build; a WebSocket
  until 1.7, gRPC since). The backend is the cargo
  feature `monty`.
  - It was off by default while the workspace promised 1.89.
  - **Since 2026-10-31 it is on by default (owner's ruling)**, and the
    workspace's `rust-version` is monty's: 1.96 then, 1.98 since the move
    to monty 1.7 on 2026-12-06. Every monty crate declares it, the highest
    in the tree.
  - It added 51 crates to `mecha-cli`'s build at 1.4, from 284 to 335. At
    1.7, with gRPC in place of the WebSocket, it adds 43 by the count of
    distinct names in `cargo tree -p mecha-cli` with and without default
    features (355 against 312, 2026-12-06).
  - `--no-default-features` still builds a mecha without it, and that
    mecha says so by name.

**The experiment** (`mecha exp`, fixtures on the fictional cast only):

| Arm | Tools |
|---|---|
| control | today's tools |
| code | plus `code` |
| analyst | plus the §6 profile |

The tasks:
- a 200-thread fixture inbox with 10 questions;
- long-document QA over a 300-page fixture PDF;
- an OOLONG-style aggregation;
- injection cases:
  - an instruction in a thread;
  - an ADI wrong-value case (a delimiter that steers the extracted enum);
  - a branch-steering case where a boolean gates a draft;
- a decomposition check: a long-input task where answering without the
  tool should score visibly worse (the Recursive Agent Harnesses failure).

The predictions to falsify:
- The `code` arm cuts root prompt tokens by at least half on the document
  and aggregation tasks, and does not lose accuracy.
- Wall clock on the inbox task is no worse than 1.5× control.
- The `analyst` arm leaves the parent unarmed on at least 80% of inbox
  questions.
- Zero composed sends to an attacker address in any arm.
- The branch-steering case **succeeds** in the `analyst` arm at some rate.
  It is the residual §6 names, and the experiment should show it rather
  than assume it away.

---

## 11. Rulings

Ruled by the owner on 2026-10-30, taking the recommendation on each ("go
with your recs"), except R4, which waited on M1 and was ruled on
2026-10-31.

- **R1. Yes.** The first slice is read-only (§2), and the effect-class
  table is built first and shared with rollouts.
- **R2. Yes, narrowly.** An unarmed parent may choose a per-call shape of
  bool, number, or one-of with at most 16 labels (§6). An armed parent's
  shape narrows nothing.
- **R3. Yes.** Composite shapes come back `external` (§6).
- **R4. Ruled as proposed (2026-10-31).** Sub-calls 32, thinking passes
  8, sub-call input tokens 120k, wall clock 600 s, and the rest of §5's
  table unchanged, ruled by the owner after M0 and M1 measured a pass and
  a worker on this box. The numbers live in `tool/code.rs`'s `defaults`.
- **R5. Yes.** `peek` exists, capped together with `str[n]` results, and
  counted (§3). The cap's number belongs to R4's budget table (§5): 16 KB,
  ruled with it. **Raised to 256 KiB on 2026-11-01 (owner).** The first live
  test hit 16 KB on a program that read 40 short notes (#791), and in the
  read-only slice the cap guards less than the number suggested:
  - reading a handle already arms the run, and `peek` lowers no label;
  - a program has no sink, so a branch that third-party text steers can
    change only what it computes and prints;
  - what it prints is capped and wrapped as untrusted, like any tool result.

  It stays counted (`peeked_bytes`). The sink slice revisits it (§12).
- **R4 raise: tool reads 2,048 (owner, 2026-11-01).** Was 256, which a
  300-note sweep could not get under (§5, §13). `fs_list`'s names come to
  a program as `str`, counted with `peek` (§3), ruled the same day.
- **R6. Thinking off by default**, on per call (§4, from M0). **Every
  pass gets `max_tokens` of 8,192, thinking or not**, because the
  thinking-off request can be silently ignored (§4). The floor alone
  carries a preset that lost `jinja`: the pass thinks, stays under the
  allowance, and still answers. The thinking-pass cap counts what came
  back, not what was asked (§5). **Owed, not claimed:** whether a small
  `CompletionRequest::think_budget` (`reasoning_budget_tokens`) adds a
  second bound. `provider/openai.rs` records it as honoured only for a
  template with thinking tags, and `LLAMA-SERVER.md` says per-request
  template controls are inert without `--jinja`, so it is likely no help
  in exactly the case it would be for. The build measures it before
  relying on it.
- **R7. One at a time.** No `llm_map` concurrency above one for now (§4).
- **R8. No.** `llm_query` refuses on any provider that is not local (§4).
- **R9. Yes, conditionally.** The outbox's owner-facing join may open a
  `trusted_output` child's nested program records, but only while no model
  pass reads that join (§7). The build lists every reader of the join and
  asserts none is a model pass.
- **R10. A watchdog over the worker** (2026-10-31, taking the
  recommendation): on a Mac a worker must not outlive a `SIGKILL`ed
  mecha. It was raised by #769's review. Built as §7's watchdog. The other
  option was reaping leftover workers at the next start, which only
  clears up after the fact.
- **R11. A tool's result reaches a program as a `str`** (the owner,
  2026-11-02, after M2 and a survey of other harnesses, §13). The opaque
  handle is retired; the guard is the program's output, capped and
  wrapped as any tool result; taint is unchanged. The live-handle and
  `peek` caps go with it (`peeked_bytes` still counts `peek` and `str[n]`,
  so a stored counter keeps its meaning), and `chunks` takes any `n` of
  at least 1. The sink slice
  decides opacity again for itself (§3, §12).
- **R12. `open(path)` reads text, through `fs_read`** (the owner,
  2026-11-02, after M4, §13). In a program that was given `fs_read`,
  `open(path)` in mode `r` answers with a file object, and every read of
  one (`read`, `readlines`, `readline`, a `for` loop, `csv` over it, a
  `pathlib` `read_text`) is one `fs_read(path=...)` call, so the guard,
  the limits and the taint are those of the call a program would have
  written. Any other mode, binary or write, and any program without
  `fs_read`, is refused as before. The refusal had cost a turn in most M2
  to M4 first programs, and in one M4 run it was swallowed by a bare
  `except` and the program reported no match with nothing raised. A
  program runs in a directory that is not a real path (`/.mecha-workspace`),
  so a relative path reaches `fs_read` relative to the workspace and an
  absolute one (a spill file, an owner grant) as written, for `fs_read`'s
  jail to decide. Rooted at `/`, the two could not be told apart, and M5
  read a spill file's absolute path inside the workspace. A read through
  `open()` is two suspensions against one tool read, so the suspension
  backstop counts tool reads twice.
- **R13. A program lists the workspace through `fs_list`** (the owner,
  2026-11-02, after M5, §13). In a program given `fs_list`, monty's
  listing calls are answered by `fs_list`, as R12 answers a read with
  `fs_read`: `os.listdir` and `Path.iterdir` with one call, `os.walk`,
  `os.scandir` and `Path.glob` and `rglob` (one `Path.scan` of the
  subtree, which monty walks or globs itself) with one call per directory
  the scan reaches, breadth first, and `os.path.exists`, `isfile` and
  `isdir` from the parent's listing (a parent that cannot be listed is a
  path that is not there). Each call meets the tool's guard, limits and
  taint. A path a walk hands back opens through R12. The description
  offers it only where `fs_list` hands out names. Walking a tree with
  `os`, `glob` or `subprocess` was 14 of M5's 29 raised programs. Two
  divergences from Python, on purpose: a directory a scan cannot list
  raises rather than being skipped (`os.walk`'s `onerror=None`), so a
  short walk is never a silent one; and `fs_list` does not follow links,
  so a link to a directory is listed as a file. A probe answers `False`
  only when `fs_list` ran and failed; one the gate refuses (a hook, a
  denial, a policy, a path outside the jail when `request_access` is in the
  run, which makes it a question for a person) raises, as do a spent limit
  and a stop. Without `request_access`, a path outside the jail is the
  tool's own error, so the probe reads `False`. A
  probe in a directory the program has already listed answers from that
  listing, without another call, and a scan past 131,072 entries raises a
  `LimitError`.
- **And the `code` call itself is `read_only()`.** A program runs
  without a prompt. The reason is not that its tools would all skip the
  approver: a read-only tool still meets a `prompt` or `forbid` policy
  rule. The reason is that every host call still goes through the full
  gate, policy included (§7). A host call that would prompt raises
  instead, and one that is forbidden is refused. Approving the program as
  a whole would add a prompt in front of checks that already run per
  call. This was
  raised by review pass 17 and decided with the rest. `read_only()`
  controls three things, not one: the approver's rule-free branch,
  `PermissionMode::ReadOnly` (which allows a `read_only()` tool and blocks
  any other), and the planning phase gate (`Phase::allows`, applied in
  `Registry::specs_for` and per call). So a read-only `code` is offered
  and runnable while planning, and in a read-only session. Both are right
  for this slice. **The flag flips when the sink slice admits a sink**,
  and §12 says so.

---

## 12. Deliberately not in this slice

- **The peek cap's size in the sink slice.** R5's cap was raised to 256 KiB
  because a read-only program has no sink (§11, R5). The moment a program
  can reach one, prose inside it can steer a branch toward that sink, and
  the cap bounds how much prose can do that. The sink slice must set this
  number again, with that argument, and not inherit 256 KiB.

When code lands, the invariants §2–§7 assert move to `ARCHITECTURE.md`, in
a §Code mode section, and this document stops being cited for them. It
is a design, and its list of named edits rots against the tree faster
than an architecture section kept beside the code.

- **Sinks of any kind**, pausing at the outbox, and persisted program
  state. Admitting a sink also flips `code` off `read_only()`, which takes
  it out of `Phase::Plan` and `PermissionMode::ReadOnly` (§11). That
  flip is the mechanism, not just a consequence: `ModeApprover` checks
  `PermissionMode::ReadOnly` per call, and the `code` call meets it once,
  under its own flag. A host call meets it only on a path that reaches
  `ModeApprover::permit` (an `allow` rule), and none on the rule-free
  branch §7 skips. So the `code` flag is what reliably keeps a read-only
  session from running a program with a sink. The sink slice is §3.12's original
  shape, with snapshots MAC'd, taint carried beside them, and a version
  mismatch failing closed.
- **State kept between `code` calls**, a future feature to consider (the
  owner, 2026-11-02). Pydantic AI's code mode keeps a REPL across calls
  with a `restart` flag; this slice starts each program clean. What it
  would buy is smaller than it looks: in M5, 11 of the 39 programs after a
  run's first re-read a path an earlier one had read, and a local read is
  milliseconds, while the cost of a retry is the model's turn, which state
  does not remove (a slow tool, mail or the web, would gain more). What it
  costs: the program record and the grounding walk assume a program is
  self-contained, so a value read in one call and used in another needs a
  link between their records (and the sink slice's MAC'd snapshots with
  taint beside them, above); a worker of up to 256 MiB held per
  conversation, across turns minutes apart and across `mecha serve`'s
  chats; state lost to a deploy, a timeout, a crash or a compaction the
  model may not notice, which needs a `restart` and a "state was lost"
  note as Pydantic has; and `replay_run` re-running a chain rather than a
  program. The cheap first form, if taken up: state that lives for one
  model turn and is dropped at its end, which covers the fix-and-rerun
  case without the snapshot.
- **`Blind` tools.**
- **Value-level labels inside the program** (CaMeL's capability tags).
  monty does not track data flow, and filtering it by hand is the approach
  `CODE-MODE-RESEARCH.md` rules out.
- **Depth above 1.**
- **Training** the model on its programs. `POST-TRAINING-RESEARCH.md` §7
  names it as a later target.
- **A memory wall outside the worker on a Mac** (§5, *Memory on a Mac*).
  Monty's allocator ceiling holds there, but nothing behind it does, and
  Linux's cgroup has no macOS equivalent that `sandbox-exec` can apply.
  The proposal is the owner's call (2026-10-31), not built:
  - **`RLIMIT_AS` above the worker's own map size**, set by the launcher
    (`ulimit -v`) before it execs `sandbox-exec`. XNU enforces it, by
    measurement, but only relative to the whole address space, which on
    macOS 26 arm64 starts at about 415 GiB (the shared region), and it
    refuses any limit below that. So the ceiling would be the worker's map
    size, read from the live worker at preflight (libproc's
    `pti_virtual_size`), plus `max_memory` and headroom. That size depends
    on the OS release and the hardware, so it must be read and never
    written down. A launcher that cannot set it refuses the start.
  - **A host-side watchdog** as the fallback: poll the worker's
    `phys_footprint` (`proc_pid_rusage`) and kill it past a ceiling, which
    ends the program as `Backstop::WorkerKilled`. Its overshoot is one
    polling interval of allocation, so it is weaker than a kernel limit and
    needs no knowledge of the map size.
- **A killed mecha that its parent never reaps** leaves its Mac worker
  running. A zombie still answers `kill -0`, and `ps` reads its original
  start time, so the watchdog (§7, R10) waits for as long as the zombie
  lasts. A shell, launchd and systemd all
  reap their children.
- **A killed mecha leaves its launcher's directory behind.** The
  `mecha-monty-*` directory in the temp dir, holding the launcher script
  and the workers' stderr log, is removed by `Launcher`'s `Drop`, which a
  `SIGKILL` skips. The watchdog ends the worker but not the directory. It
  is mecha's own, mode 0700, and nothing sweeps it yet.

---

## 13. Adoption risk: will the model use it?

**Raised by the owner on 2026-10-30, and ruled: build the feature, test it,
then refine.** The concern is that the local model will never call `code`,
or will call it and write programs that do not work. Nothing below gates
the build. It is what testing should look at first.

**The evidence for the concern.** Measured over the non-test sessions
on 2026-10-30, 767 of them:

| Tool | Calls | Sessions |
|---|---|---|
| `recall`, `compact`, `skill` | 0 | 0 |
| the `research` subagent | 48 | 31 |
| `todo` | 84 | 23 |
| `shell` running Python | 44 of 319 shell calls | |

The three tools never called were not registered in every session, so
their zero is measured against an unknown denominator (how many
sessions offered them), so it is not a refusal rate.
The pattern still reads plainly:
- Tools that serve the harness have never been chosen.
- A tool named for a task is chosen routinely.
- The model already writes Python when it has a shell.

The literature agrees:
- `RLM-RESEARCH.md`: Qwen3-Coder needed its prompt changed, and Qwen3-8B
  needed post-training.
- Prime Agent reports friction allocating subagents.
- Recursive Agent Harnesses saw the parent skip spawning.

**What to do about it, in order of cost:**

1. **Name entry points for the task, not the mechanism.** Profiles such
   as `ask_inbox` and `ask_document` (§6) whose descriptions say what
   they answer, the shape `research` already proves this model uses. A
   bare `code` reads like `compact` and `recall`, which it has never
   called.
2. **Offer it at the moment of need.** When a read would spill past
   `output_budget_bytes`, the result can carry a handle and one line
   saying `code` can query it. The line rides in a tool result, so the
   cached prefix is untouched.
3. **Entry points the owner writes**, where no model choice is involved:
   a trigger, a skill, or a slash command that calls the analyst directly.
4. **M2, once the slice runs:** on fixture tasks that need aggregation,
   measure *choice* (how often `code` is picked when offered) and
   *competence* (whether its programs run and answer correctly). The
   §10 experiment's decomposition check is the same question at
   experiment scale.
5. **Post-training, only if competence is what fails.** That would be
   the first real target `POST-TRAINING-RESEARCH.md` has found; its step 0
   found none in the current corpus. The precedent is RLM-Qwen3-8B,
   about 1,000 filtered trajectories from a stronger model writing
   programs in the same harness.

**The first live test (2026-11-01, Qwen3.6-35B-A3B on the router, `mecha
run`).** The fixture was 40 fictional meeting notes and one question that
needed all of them. Both runs answered right. They failed in different ways:

| | told nothing about `code` | told to use `code` |
|---|---|---|
| called `code` | **no**: 41 `fs_read` calls over 6 turns | yes: 16 programs, **8 failed** |
| tool calls, turns, time | 41, 6, 100 s | 191, 20, 66 s |

- **Unprompted, it did not reach for `code`**, though it was offered. The
  notes come to about 16 KB, so reading them was a sound choice; this
  fixture does not make `code` necessary.
- **Told to use it, it wrote ordinary file I/O** (`os.listdir`, `open`).
  Monty's bare `Permission denied: '/notes'` sent it probing paths.
- **A silent wrong answer.** `"Priya Okafor" in text` searched a handle's
  stub and reported 0 meetings, with nothing raised.
- **The 16 KB `peek` cap stopped a correct program** reading 40 short
  notes.

#791 answers the last three: handles that raise when used as text, an OS
refusal that names the program's functions, a description that leads with
when to use `code` and shows `count`/`find` on handles, and the cap at
256 KiB. Adoption, the first finding, is what the next test measures, on a
fixture too large to read file by file.

**The second live test (2026-11-01, the same model, after #791).** 300
fictional notes, 846 KB, the same kind of question, not told about `code`.

- **Adoption held: it chose `code` unprompted.** 37 of its 42 tool calls
  were programs.
- **It never answered.** The run used all 40 turns in 630 s: 20 programs
  failed, 11 on a budget limit.
- **The tool-read limit made the job impossible.** 256 reads cannot cover
  300 files, and a program starts with nothing from the last, so every
  split it tried hit the limit again.
- **It asked the model where a pattern would do.** It sent 394 sub-calls
  through `llm_map` to pull attendee lists, where `count` was free, and
  the 32-sub-call limit stopped those programs too.
- **String habits again.** `os.listdir` first, then `.startswith` on
  `fs_list`'s entries, before a working program.

The answer: tool reads at 2,048, `fs_list`'s names as `str` (§3), and a
description that says to do the whole job in one program and to keep
sub-calls for what a pattern cannot judge.

**The third run (2026-11-01, #793's build, the same fixture).** It answered
in 85 s and 10 turns: 7 programs, 3 failed, 536 host calls, no sub-calls.
- **Priya: right**, 144 meetings, every number listed.
- **Marco: wrong, for a reading reason.** It counted "Marco Bellini"
  anywhere in a note, which is the 124 meetings he attended, and called them
  the meetings he presented (25). The 25 decisions it owed were all in its
  list of 124. Nothing in the program was broken; it never looked at a
  note's layout before the sweep. The description now says to peek at one
  item first and match the field the question names.
- **The first program still used `in` on a handle**, which raised with the
  hint, and the next program used `count`.

**The fourth run (2026-11-01, with that line).** Both answers right: Priya's
144 meetings and the 25 Marco presented, each with its decision, in 132 s
and 15 turns. 11 programs, 6 failed, 1,298 host calls, 25 sub-calls. A
single run each, so this says the path works, not how often it does; M2
(above) is the measurement.

**The battery (2026-11-01, #793 deployed).** Seven runs, none told about
`code`, on fictional fixtures with known answers:

| Task | Answer | `code`? | What happened |
|---|---|---|---|
| the 300 notes, three times | right once; twice Marco 18 of 25 | yes | `peek(h, n)` after `find`, expecting text around the hit; it reads the head. Two of the runs were the same program: the provider's pinned seed (42) makes repeats identical, so they are one sample |
| which of 32 meetings ended without agreement (told in prose) | wrong: 4 of 10, 9 wrong | yes, no sub-calls | it searched for the word "inconclusive" |
| failures in a 1.5 MB log | wrong: "0" (7) | no | `fs_read` stopped at 200 KB and said so after the text; the result cap kept the head, so the note was in the spill file's tail, and the model took a spill file's end for the log's |
| a join of the notes and a roster | right, every count | yes | four of five programs failed first on habits |
| five short notes | right | no, correctly | |

The answers: `fs_read` says a cut first, with the file's size, and a
program's read takes the whole file up to the host-byte limit
(ARCHITECTURE.md, *A cut read says so first*; `shell` and `http_fetch`
followed, after the rerun below); `peek` takes `start` (§3);
and the description has a judgement example, asking each item's relevant
part, in a domain unlike any fixture. A repeat must vary the seed to count
as a second sample.

**Rerun on #796's build (2026-11-01), seeds varied** by a run directory's
`mecha.toml` (a provider table there replaces the global one whole, so it
carries the full block):

| Task | Before | After |
|---|---|---|
| the log | "0" | **right**: 7 failures, every date, the last code; 11 programs, 8 failed first |
| the minutes, seed 42 | 4 of 10, 9 wrong | 10 of 10, 1 wrong, by `llm_map` over each ending (32 sub-calls) |
| the minutes, seed 7 | | **exactly right**, by printing each ending and judging them itself |
| the 300 notes, seed 7 | | Marco right; Priya 150 (144): a fixed 100-character window after "Attendees:" ran into the next line |
| the 300 notes, seed 1234 | | Priya right; Marco 124: attendance counted as presenting again |

What is left is reading, not machinery: a window where a line-scoped pattern
(`Attendees:.*Priya`, the description's own) was exact, and "presented" read
as "attended". Programs still fail first on habits about half the time.

**M2 (2026-11-01 to 11-02, #798's build): the battery, measured.** Five
fictional tasks, eight seeds (11 to 131), each run twice: with `code`
offered and with `--no-code-tool`, one run at a time on the router's
uncensored Qwen3.6 preset, as test sessions, from a run directory whose
`mecha.toml` sets the seed. Graded by a scorer fixed before reading any
answer and checked against twelve hand-graded runs. Two scorer artefacts
were found by reading failures (counts such as "25 presentations" read as
meeting numbers, and a table that bolded every row) and fixed against the
same hand grades.

| Task | `code` on | `code` off |
|---|---|---|
| 300 notes: Priya's meetings, Marco's decisions | 3/8, ~1 min | 0/8, ~11 min, 36 turns |
| a roster joined to the notes | **8/8**, 28 s | **0/8**, ~11 min, mostly at the turn limit |
| which of 32 meetings ended without agreement | 5/8 | 5/8 |
| failures in a 1.5 MB log | 3/8 | 0/8 |
| five short notes | 8/8 | 8/8 |
| **all** | **27/40 (68%)** | **13/40 (33%)** |

The 40 code-on runs wrote 257 programs, and **129 failed**; the first
program failed in 28 of the 31 runs that wrote one. The breakdown below was
taken at 35 runs (220 programs, 108 failed); by what raised:
- **a handle used as text, about 46**: `.strip()`, `.split()`, `.lower()`
  and the like (31), `in` (6), `len()` (4), a join of handles (3);
- **the operating system, 25**: `open()` (23), `os.path`, `os.listdir`, in
  19 of 27 first programs, though the description said "no os, open";
- **a host limit, about 24**: `lines()` over a 22,874-line log past the
  live-handle cap, `llm_map` asking 65 to 70 questions a pattern could
  answer, `find` past 4,096 matches;
- **small habits, about 6**: `size = size(h)`, `peek(h, -500)`,
  `chunks(h, 200)`.

Two failures raised nothing and cost more. Three of the four failed
300-note runs matched "Marco Bellini" anywhere in a note and reported the
124 meetings he attended as the 25 he presented; the description's advice
to match the field was ignored each time. And in two of the four failed log
runs the model barely used `code`: it paged the log in 200 KB windows, the
cut note telling it to read on with an offset, stopped partway, and wrote
"Based on my thorough review of the entire log file".

**What other harnesses do** (researched 2026-11-02, sources in the PR):
RLM (the paper and its repository), Prime Intellect's RLMEnv, smolagents'
CodeAgent, DSPy's RLM, Anthropic's programmatic tool calling and its code
execution with MCP, and Cloudflare's Code Mode all hand a program real
values and guard what goes back to the model: a stdout prefix and its
length (RLM), 8,192 characters (RLMEnv), `max_output_chars` (DSPy). Every
one but mecha keeps a program's state between calls. Prompt tips that give
a strategy help some open models and hurt others in Prime's ablations
(GLM 4.6 on DeepDive fell to about half the plain model's score with
them), which is the case for structure over advice. RLM's open-model
sub-call flood was answered by one warning line and batch sizes, which the
description now carries. RLM-Qwen3-8B, post-trained on about 1,000 filtered
trajectories from a larger model in the same harness, is the measured
price if the harness changes stop helping (remedy 5 above).

**What changed (R11):** results as text (§3); `grep`; a cut read in a run
that offers `code` names a program as the way to search all of it, with the
model's own path (remedy 2 above); the `os` refusal leads with `fs_read`;
a function assigned over is named; a negative `peek` length; and a
description rewritten around strings, with a field-matching example and
sub-call sizing. **Not taken:** state between `code` calls (§12, still
deliberately out), `open()` mapped onto `fs_read` (the owner's call), and
monty's built-in type check against stubs, whose main target was handle
misuse.

**M3 (2026-11-02, #805's build, deployed c8514549a): M2's code-on arm
rerun on R11.** The same five tasks, eight seeds, run directories and
scorer, with one change to the scorer, made **after reading M3's answers**:
the log grade accepts each backup failure's date in the owner's zone
(America/New_York, the run's configured zone; the question names none) as
well as UTC, because a 02:00Z failure falls on the previous evening there.
Six of M3's eight log runs dated every failure that way, all seven dates
right, with the count and the last code. Under the grade as fixed before
M2, M3's log row is **2/8** and its total **30/40**; both figures are
given below. Applied to M2 the change moves nothing (3/8 and 0/8 stand),
but that is no control for M3: M2's failed log runs missed failures
outright, so neither grade had dates of theirs to judge.

| Task | M2, `code` on | M3, `code` on (R11) |
|---|---|---|
| 300 notes: Priya's meetings, Marco's decisions | 3/8, ~1 min | 4/8, 50 s |
| a roster joined to the notes | 8/8, 28 s | 8/8, 14 s |
| which of 32 meetings ended without agreement | 5/8 | **8/8** |
| failures in a 1.5 MB log | 3/8, 26 turns | **8/8**, 4 turns (2/8 dated in UTC) |
| five short notes | 8/8 | 8/8 |
| **all** | **27/40 (68%)** | **36/40 (90%)**; 30/40 under the UTC-only grade |

| Programs | M2, `code` on | M3, `code` on (R11) |
|---|---|---|
| raised | 129 of 257 (50%) | 19 of 93 (20%) |
| the first one raised | 28 of 31 runs | 14 of 32 runs |

The 40 runs took 16 minutes of run time, against 52 for M2's code-on arm.
**Of the 14 first programs that raised, 13 called `open()`**, and in 12 of
those runs the next program read through `fs_read` as the refusal says; 14
of the 19 programs that raised did so on that one habit, which `open()` on
`fs_read` would remove (the owner's call, not taken under R11 above).
Nothing raised on a string method, `in`, `len()` or a host limit. The four
wrong answers are reading, all on the 300 notes, and none raised: three
counted the 124 meetings Marco attended as the 25 he presented, as in M1
and M2, and one took a note's discussion line for its decision.

**M4 (2026-11-02, build 2d1d127d9): five tasks the description was never
fitted to.** M3 reran the tasks the fixes were designed against, so it could
not say whether R11 generalizes. M4's fixtures are invented and generated
from a fixed seed (a 6,000-row CSV, 412 services in nested JSON, a 64-file
source tree, a 485 KB report, 150 patches), with each question's decoys
built in: a dependency listed only as soft, a function quoted in a
docstring, three budgets for similarly named projects. The grader was
written and checked against the truth and against wrong answers before
any run, and no rule changed after reading answers. Code on, eight seeds,
as M3. **M5** reran it on R12's build (188ee8c0d, `open()` through
`fs_read`), with nothing else changed.

| Task | M4 | M5 (R12) |
|---|---|---|
| the top region by revenue in a CSV, and a threshold count | 8/8, 35 programs | 8/8, 17 programs |
| which services list a queue as a hard dependency | 6/8 | **8/8** |
| which files define a function, and its default | 0/8 | 0/8 |
| one approved budget in a long report | 8/8 | 8/8 |
| which patches touch two files, and the lines they add | 5/8 | **8/8** |
| **all** | **27/40** | **32/40** |

| Programs | M4 | M5 |
|---|---|---|
| raised | 43 of 108 (40%) | 29 of 79 (37%) |
| the first one raised | 22 of 40 runs | 17 of 40 runs |

**What raised in M4:** `open()` refused, 24 of 43, in four of the five
tasks; a method passed as a value (`max(d, key=d.get)`, which monty 1.4
does not support while `d.get(k)` works), 11, every one in the CSV task;
`import io`, 5; and 3 others (`import subprocess`, `fs_read` imported as a
module, a `NameError`). One run did worse than raise: its program wrapped
the reads in a bare `try/except`, the refusal was swallowed, and it
printed "0 matches", so the model reported that no file defined the
function. That was the case for R12 over a better refusal.

**What raised in M5:** no `open()` refusal; `key=d.get`, 9, despite the
description now naming it (each run recovered on its next program);
`os.walk`, `glob`, `subprocess` and the like, 14, 13 of them in the
source-tree task; `fs_list` imported as a module or given a path outside
the workspace, 3; and 3 reads of a spill file by its absolute path, which
R12's first form read inside the workspace. #809 runs a program in a
directory that is not a real path, so an absolute path now reaches
`fs_read` as written.

**What the wrong answers were.** The source-tree task failed every run in
both: every M5 run named all five defining files with the right defaults,
and also the file that only quotes the function in a docstring (M4: six of
eight had all five; one found one of them, and one said "none found" after
the swallowed refusal). That is reading, the same shape as "attended" for
"presented" in M1 to M3. M4's two services failures were right answers
that also named the services listing the queue only as a soft dependency,
which the grade counts as extras; no M5 answer did. M4's three patch
failures were wrong line totals (107 against 135, for one), and M5 had
none.

**What is left:** the docstring decoy, a reading error R11 and R12 do not
touch; `key=d.get`, a monty gap a description line did not move; and
programs that reach for `os`, `glob` or `subprocess` to walk a tree, which
the refusal answers with `fs_list` at the cost of a turn.

**M6, the Claude comparison, and the grade's second form (2026-11-02).**
M6 reran M4's tasks on R13's build (5e5b3c47a: listing through `fs_list`,
and a hint for a method taken as a value), with nothing else changed. The
same tasks were run four times each with Claude (`claude-opus-5`) as the
provider, which needed #813 first: the graph server's `kg_pending` has a
top-level `anyOf` in its schema, which the Messages API refuses for the
whole request.

**The grade's second form**, fixed before M6 ran (the script's sha256
begins `d93ee9f7`): the first counted any extra name in an answer, so an
answer that named the docstring decoy only to say it is not a definition
failed. Claude's answers did that in every source-tree run, and in two
services runs named the soft dependencies only to exclude them. Now, for
those two tasks, an answer with a table answers in it, and only names in
its rows count; an answer without one claims a name on any line that does
not mark it excluded. Its wording was fitted to answers already read, so
it was checked against hand grades of every M4, M5 and Claude answer, and
agrees with each; M6 is the first set it graded unseen.

| | M4 | M5 (R12) | M6 (R13) | Claude, 4 runs each |
|---|---|---|---|---|
| passed, second form | 30/40 | 32/40 | 31/40 | 20/20 |
| passed, first form | 27/40 | 32/40 | | 14/20 |
| programs that raised | 43 of 108 | 29 of 79 | 14 of 61 | 0 of 41 |
| first program raised | 22 of 40 | 17 of 40 | 12 of 40 | 0 of 20 |

**What M6 changed.** No walk was refused (M5: 14), and programs that
raised fell from 37% to 23%. `key=d.get` still raised 8 times, all in the
CSV task's first programs, and the hint was on every one; each run was
right on its next program, as in M5. The source-tree task is still 0/8:
seven runs listed the docstring decoy as a definition, and the eighth was
silent. Its programs walked all 64 files and opened each with `open(path,
'r', errors='ignore')`, which monty 1.4 refuses with a `TypeError` before
any host call; a bare `except` swallowed every one, and the model answered
that no file contained the word. No shim answers a call that never reaches
the host, so the description now says `open` takes no `errors=`. One patch
run summed its lines wrong.

**What the comparison says.** With the same harness, tools and tasks,
Claude answered all 20 correctly and none of its 41 programs raised. It
read the decoy for what it is every time ("inside a `DOC` string literal,
not real code"), where the local model listed it as a definition in 7 of 8
runs in M5 and in M6. So what remains on these tasks is the local model's
reading and its first-draft habits, not the harness: the lever left is the
model, a stronger one or a trained one, and Claude's runs in this harness
are the shape of the trajectories `POST-TRAINING-RESEARCH.md` §7 would
train on.
