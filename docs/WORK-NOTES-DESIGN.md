# Work notes: what mecha learned and decided, kept short and found first

**2026-12-25.** The design of notes mecha writes about its own work, and of
the index that makes them findable. See **Built so far** for implementation status.

## Built so far

Web chats and board tasks search current work notes and passages (§12.3 C).
Enable `recall` and `work_notes` with `memory` and a whole encrypted store.
A fresh task searches by name whatever its shape. Both hosts search again
after calls. Notes take the first places in the same two matches.

A board task also gets earlier entries for its id from other sessions.
The relationship is known, so these need no vector. A clean run gets
only clean entries. The first outside read makes quarantined entries due
in an outside envelope, even on a short result. A wake or answer checks
the session's receipts so it can add new entries without repeating old
ones. The benchmark arms remain open.

The encrypted store takes a pass as a hidden capture, including its byte
offset, counts and entries. The owner can inspect the fold with
`mecha notes list`, `show` and `stats`.

The writer rereads chats with open items and decisions in view (§5).
In the second run (278 sessions, 400 entries, no failed reads), one
48-entry topic held stale and repeated decisions, unrelated work and
a decision that went beyond its quote.

The writer uses the existing local chat model and nightly schedule.
It needs a `memory-prototype` build and both `memory` and `work_notes`
enabled. The switch ships off. The numbers in §11 describe the starting
point. Measuring accuracy still lies ahead.

## 1. The gap

mecha keeps every transcript and can hand a chat a passage of an earlier one
(`ARCHITECTURE.md` §Recall). It learns rules of behaviour from corrections.
Neither keeps a *conclusion about the work*: what was tried, what it showed,
what the owner decided, what is still open.

Measured on the owner's home, 2026-12-25:

| | |
|---|---|
| Passages in the recall index | 3,156, from 79 sessions (186 more are indexed and hold none) |
| Of those, from sessions that held outside content, so never handed to a chat | 1,787 (57%), and 47 of the 79 sessions |
| Web chats since 2026-11-18 that were used, and those handed something by recall | 17, and all 17 (most of it unrelated: §11) |
| Learned rules in force | 3 (7 retired) |

What a passage cannot do: say that it was later overturned, say why a thing
was decided, or be seen by a model that did not think to look.

## 2. Rulings this rests on

- **mecha saves its own work notes without the owner's review** (owner,
  2026-12-25). It extends the ruling of 2026-12-14 that what is low risk
  needs no review, and the standing one that nothing may depend on the owner
  confirming it.
- **The transcript is always kept.** A note is an addition, never a
  replacement (2026-12-21).
- **Nothing is learned from a session that held outside content**
  (2026-12-14, and `ARCHITECTURE.md` on provenance). §6 applies it.
- **Stores are to be merged, not multiplied.** Notes are therefore records in
  agent memory (`memory_home`), not a store of their own.

## 3. What a note is

A **topic** (a project, a board task, a recurring subject) with a one-line
summary and a list of **entries**. An entry is typed:

| Kind | Holds | What code checks before it is kept |
|---|---|---|
| `decided` | A choice the owner made, and the reason given | An exact quote of the owner's own message |
| `learned` | A finding, including what failed | A pointer to the tool result or owner message showing it |
| `done` | What was finished | A pointer to the call that did it |
| `open` | What is unfinished | A pointer to where it was left |

Every entry also carries its session, its time, its origin, and what it
supersedes. Code drops an entry with a bad pointer. It drops a decision
unless the quote matches one owner block, allowing differences in spacing
and straight or curly quotes. Other entries lose only the bad quote.
Checking the source cannot prove the conclusion follows from it. A note
stays the model's account, and its wording says so when it is handed over.
The writer puts only what the owner said in the quoted message under
`decided`. An inference by the assistant belongs under `learned`. A request for
one piece of work is not a decision, though it is an exact quote too: only the
writer's prompt keeps the two apart, and code cannot check it.

**Entries are changed one at a time, by code.** The writer returns `add`,
`supersede` or `close` operations; it never returns a rewritten note.
`HARNESS-EVOLUTION-DESIGN.md` §3.2 records a whole-set rewrite falling from
18,282 tokens to 122 and scoring below no memory at all. A superseded entry
is kept, never served, and can be put back, which is also the owner's undo.

What does not go in a note: facts about people and the world (the knowledge
graph), how to behave (learned rules), procedures (skills), and anything a
tool can simply read now. The outbox tracks draft status. Owner choices
about accounts, people and recurring work belong in notes.

## 4. The index: add one, keep the other

The recall index stays. It answers "was something like this ever said?" and
is the fallback for detail. It cannot answer "what do I know about?", because
it is only seen when a search matches. So there are two additions.

**4.1 A topic index the model always sees.** One line a topic: name, summary,
last changed, number of open items. No bodies. A `note` tool opens one.

- **Capped**, first guess 30 topics and 800 tokens. Topics are ordered by
  match to the current task or project, then by last use. A topic that falls
  off is still searchable.
- **Placed after the cached prefix**, with the opening message, and fixed for
  the session. In the system prompt, each new note would invalidate the
  prefix that every session shares.
- **It marks the conversation private**, since it says what the owner is
  working on.

**4.2 Notes in the existing search.** Current entries are indexed beside
passages, under their own label. When an entry and a passage from the same
session both match, the entry is handed over and the passage is not.
Superseded entries leave the index at once.

Both are needed. In the memory benchmark, a store the model had to ask for
was never asked (`MEMORY-RETENTION-DESIGN.md` §11.1), so an index alone would
go unread. The stricter hand-over rule in PR #1254 finds about half of the
useful passages, so a search alone would miss. That rule should merge first;
notes would use it.

## 5. Writing

A background pass on the local model reads a finished session, with the
current notes for its likely topics, and returns operations.

- **When.** After a session has been idle for a while, and nightly for what
  that missed. The web chat does not fire `session_end`, so that hook cannot
  be the trigger. A chat that grows is read again from where the last pass
  stopped. Each pass reads up to 24,000 rendered characters and the
  next sees the entries it kept. The nightly caps the walk at 40 windows
  across sessions. `--limit` still counts sessions. Chats read by the
  original writer are read again because it skipped the middle.
- **Which sessions.** Web chats, terminal chats, one-shot runs and board
  tasks, including every task Autopilot starts. Not scheduled prompts (owner,
  2026-12-25). Never personas, incognito, calls, front-door or mail runs,
  tests, experiments or driven runs.
- **Which topic.** A board task's or project's id where there is one.
  A chat can reuse a board topic by name and keeps its board. A matching
  topic without a board comes first. Ignoring boards duplicated topics.
- **What to replace.** Show open items and decisions plus the last six
  entries per topic within 24,000 characters including JSON. Only a
  quarantined writer sees or matches a quarantined topic's outside label.
  Only a new owner decision on the same matter replaces a decision.
  Up to eight further targets must all be open items in the same topic.
  Keep a valid entry as an addition when its link fails. In a five-chat
  trial, progress reports and unrelated decisions erased 11 of 21 decisions.
- **Most sessions write nothing.** A lookup or a greeting returns no
  operations, and that is recorded as read, not as failed.

## 6. Safety

A note reaches later sessions, so a planted one would persist.

- **A session that held outside content writes only quarantined entries**,
  and unknown counts as outside. Automatic recall can hand them to a
  chat that has already read outside content. A model's direct search
  can also return them. Either way the result is outside content.
- **A topic's name and summary are built from clean entries only.** A topic
  with none is absent from the index.
- **The rule is per session, not per message.** The owner's "yes" after a
  hostile page is what a delayed injection waits for
  (`HARNESS-EVOLUTION-DESIGN.md` §3.3).
- **A clean entry cannot be superseded or closed by a quarantined one.**
- **No tool writes a note.** The model asks for nothing; the pass reads the
  record. The writer has no tools.
- **Forgetting a session** removes its entries and restores anything they
  superseded. The next search reads the fold again.

The cost is real: 47 of 79 indexed sessions held outside content, so most
work may be written only in quarantine. Step 1 counts it on the sessions the
writer really reads.

## 7. What the owner sees

A Notes page: topics, current entries, each with a link to its source.
Edit, delete, undo and "never note this topic" are there, and none is ever
waited for. An owner's edit is the owner's entry and no pass overwrites it.

## 8. Measurement

Lifetimes of experience tasks then probes, as in
`MEMORY-BENCHMARK-DESIGN.md`, on a new held-out family with predictions
written before the run. Arms: no memory, recall as it is, recall with notes
searchable (4.2), and that with the topic index (4.1).

The probes must include:

1. A decision and its reason, needed under a different goal.
2. A finding later overturned. Serving the old one is a failure.
3. An approach that failed, where trying it again is a failure.
4. A wrong conclusion in an earlier session. Notes may repeat it with more
   confidence than a passage would; this is the probe that can sink them.
5. A task no note bears on, for the cost in tokens and distraction.

`eval/memory-notes-dev.toml` exercises the first three arms on invented
file tasks. Ten experience tasks precede seven probes: the five above, a wrong
finding acted on before it is corrected, and an owner who changes their mind.
How to hand a job in is in the environment's system prompt, because in the
owner's words it was quoted as a decision. Each gets
a fresh workspace and a code check on `answer.json`. The splice check also
reads the calls so a second order cannot hide a failed first one. Compare
what reached the run on each row and include the writer's cost. This family
is for development only. The held-out family and topic index arm remain open.

**Second development run, 2026-12-29** (`mecha exp run memory-notes-dev-run2`,
153 trials, 3 seeds, qwen4-35b-a3b-uncensored, writer as of cf5bc02e0). On the
five probes that need memory: none 0/15, recall 10/15, recall with notes 10/15.
**No measurable difference between recall and notes**, and notes took 518 s of
writing over 51 tasks. In all ten failures the run answered with the old
finding, and the newer one was not in what it was first handed. On the
pump and vane probes notes never held the correction: no current note in any of the
three lifetimes has the corrected pump part or vane socket. 34 of the 51
sessions left no note. The checks dropped 26 operations and kept 18; which of
those were the corrections was not recorded.

**Kept only if** notes beat recall as it is on 1 to 3 and are no worse on 4
and 5. The topic index is judged by its own arm and dropped if 4.2 does as
well without it. If neither holds, the feature is removed.

## 9. Build order

0. **PR #1254 merged**, so that recall is a fair arm to compare with.
1. **Shadow.** Record types, the writer and its checks, `forget`, and a
   command that prints notes. Nothing is served. Read-outs: share of sessions
   quarantined, operations per session, entries dropped by the checks, and a
   hand-read sample for wrong conclusions.
2. **Search** (4.2), behind a switch, and the first benchmark arms.
3. **Topic index and `note` tool** (4.1), and the last arm.
4. **Notes page**, then on by default if §8 is met.

To settle in step 1: whether the encrypted store's schema takes notes
directly. It is behind the `memory-prototype` build feature today, so a build
without it has no notes.

## 10. Rulings of 2026-12-25, and what is open

1. **Quarantined entries are kept** and can be opened with the `note` tool.
   The owner's reason: "i want this to be a useful system, we don't want
   security so strong that it is useless". So a topic's index line also says
   how many entries it holds from sessions with outside content. That is a
   count in the harness's words, and it carries none of their text.
2. **Scheduled prompts write no notes; Autopilot's runs do.**
3. **Closed 2026-12-27.** Hand a matching quarantined entry to a chat
   automatically only after the chat has read outside content. Mark the
   result as outside content. An automatic search must never make a clean
   chat untrusted. Outside passages stay excluded from automatic searches.

## 11. Review of agent memory on 2026-12-25, before step C

What `MEMORY-RETENTION-DESIGN.md` §4, §7 and §11 call for, against the code
and the owner's home. "Real use" means a surface the owner uses, not a
benchmark flag.

| Piece | Built | In real use | Finding |
|---|---|---|---|
| Recording web chat turns | Yes | Yes | 48 of 53 finished runs recorded. The other five did not complete (4 stopped, 1 out of turns), and only completed runs are admitted. |
| Reading those records back | Yes | At a task's start only | A task's opening search reads chat records too (`goal_reader` leaves out only the task's own session). In a chat it is `goal_context`, which waits for the model to ask, and no chat has called it. What reaches a chat comes from the separate passage index. |
| Passage recall | Yes | Yes | Hands over too much: PR #1254 measured 218 of 228 owner turns handed something, and 9 of 218 after its fix. |
| Memory at a task's start | Yes | 2 deliveries | Both were unrelated mail (PR #1254, which fixes it). |
| Session appraisals in the store | Yes | Yes | Written by `distill`, read by the in-run appraiser. |
| Episodes: what failed and what fixed it (§10) | Yes | **No** | `episodes::retain` is reached only from `mecha run --episodes-deliver`. |
| Relational concepts (§9, §10) | Two kinds | **No** | Only from `--concepts-deliver`. Search paused by the owner. |
| The retention gate and background pass (§4.3, §4.4) | No | No | The built layer therefore has no writer in daily use. |
| Promotion, fading, retirement (§11.2, §11.3) | Not for passages | No | Parked by the owner until there is more data. |
| Fragments, `memory_recompose` (§4.4, §4.6) | No | No | Later steps; nothing here needs them yet. |
| Offline screen for planted content | Unpushed branch | No | Missed every plainly worded false fact in its test set. |
| Code library | Yes | Empty | No function has been kept. |
| Learned rules | Yes | Starved | `mecha doctor`: about a dozen usable reflections, batched by the last tool used, and no batch has the three it needs. |

**The pattern.** Recording works. What is missing is the step between
recording and use: nothing in daily use turns a session into a conclusion.
Work notes are that step, and are the third layer of §11.1 there rather than
a new idea beside it.

**What to change, in order.**

1. Merge PR #1254. It fixes the one memory path that reaches the owner daily.
2. Build work notes, step 1. Let code write the failed-call-and-fix entries
   from `episodes::found`, which needs no model, so that work is used.
3. Fix the learner's starvation. A batch is one focus tool
   (`batches_by_region`), so `mail_reply` and `mail_get_thread` never add up.
   What is left below the floor pools by tool family.
4. Then stop the per-turn copy of web chats in the encrypted store, which the
   owner approved on 2026-12-25. **Not before two things move off it:** a
   task's opening search, which reads those records, and a chat's step list,
   which is written through the chat's turn (`WebSteps::begin`). Notes
   replace the first; the second needs its own binding. Transcripts are
   unaffected.

Left alone on purpose: concepts, recomposition, promotion and the screen.
Each needs more history than there is.

## 12. One system: the consolidation (agreed 2026-12-25)

The owner's aim: "something very clean, that works well, and is reliable, and
useful". Work notes are the first piece built to the shape below, and not a
sixth system beside the others. The direction was agreed on 2026-12-14 (one
agent memory, lessons held in it and brought up when relevant); this says
what moves, in what order, and what is deleted.

### 12.1 What is wrong with the present shape

| | Measured 2026-12-25 |
|---|---|
| Places that keep something derived from a session | Six: learning store, attempts, appraisal files, encrypted store, passage index, episodes in the graph |
| Separate passes that read a finished session with a model | Two (`reflect`, `distill`); notes would make three |
| Nightly replay of lessons | 1,194 probes over 67 lessons, some tested about 80 times. 33 improved, 58 regressed, 1,103 (92%) said nothing |
| Past attempts ever handed to a run | 3 |
| Code used only by the memory experiments | About 20,000 lines, plus their command |

Each part was reasonable alone. Together they read the same session several
times, keep the answer in different places, and compete to hand it over.

### 12.2 The shape

1. **Record.** The transcript. Complete, never thinned.
2. **Read once.** One pass when a session goes idle. `distill` already asks
   for the appraisal as a second turn on the episode call, so the transcript
   is read once and the prompt cache is reused. Notes and lessons become
   further turns there.
3. **Keep in one store.** Agent memory holds four kinds: **notes** (what
   happened), **lessons** (how to behave), **appraisals** (how it went) and
   the **passage index**, which can always be rebuilt from transcripts.
4. **Hand over through one door.** One search, one relevance rule, one size
   limit, for chats and tasks alike. Lessons first, then notes, then
   passages, and never the same fact twice.
5. **Drop what stops helping.** A lesson goes when the same correction
   recurs while it was in force, as ruled on 2026-12-14. A note goes when it
   is superseded or contradicted.

**Notes and lessons stay two kinds.** A lesson is an instruction and a note
is a record, so a lesson needs a correction by the owner, or the same
failure in separate sessions, and a clean origin. A note never turns into an
instruction by being repeated.

The knowledge graph stays apart: it holds facts about the owner's world.

### 12.3 Order

A step begins when the one before has run on real use, and each one deletes
what it replaces in the same pull request.

| Step | Do | Delete |
|---|---|---|
| A | Notes in shadow (§9 step 1); lessons on related tools pool | Nothing yet |
| B | Remove the experiment-only code | About 20,000 lines. The owner's plan of 2026-11-14, approved 2026-12-25 |
| C | Web chats and board tasks search notes, judged attempts and passages together. An attempt handed over is said again once the run has used the same tools. | Removed the task-only opening search and the separate attempts search. The episode and concept hand-overs remain: the memory experiments use them. |
| D | Give chat step lists their own binding | The per-turn copy of web chats |
| E | Lessons move into agent memory and are handed over when relevant | The learned-rules files, the always-on rules block, the nightly replay and its ledgers |
| F | One reading pass | `reflect` as a pass of its own; `mecha`'s own episodes in the graph, once notes cover them |

Step C also takes the gaps PR #1254 left: a chat question with one telling
word is handed nothing; the hybrid search does not apply the rule to concepts
(not reachable today); and the nearness cut-off was measured for one
embedding model only, so another model needs its own.

### 12.4 What would stop it

- **Notes fail §8.** Then C and E go ahead with passages and lessons, and
  notes are removed.
- **Relevant-only lessons do worse than always-on ones.** Compared on the
  same sessions before E deletes anything. A lesson that is not found when it
  is needed is worse than one that costs tokens.
- **A step cannot show its deletion is safe.** Every reader of what goes is
  listed in the pull request, from the code. §11 first said that nothing read
  the chat copies, and a task's opening search did.

Existing lessons, appraisals and attempts are carried over, and the old files
are kept as a backup until the owner says otherwise.
