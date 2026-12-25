# Situated appraisal — design

**Status: the five pull requests of §9 are built, merged and installed,
2026-12-13; designed and §8 ruled 2026-12-10, with a fifth ruling
2026-12-12.** Which merged when, and what the first nights said, is in
`HISTORY.md`; what is open is in `HANDOFF.md`. Of §6, steps 1 and 2 are
what is built: the appraisal is recorded and its expectation judged.
Delivery to the run (step 3) waits on §10's measures, and gating
(step 4) on the owner's ruling. One measurement round ran before the
build (§3).

It designs one thing: **an appraisal the harness makes during a run, in
language, of what the run's events mean for the goals in force, stored so
the same events can be read again when the goals change.**

[`APPRAISAL-WIRING-DESIGN.md`](APPRAISAL-WIRING-DESIGN.md) designed how the
signals the harness already computes reach its decisions, and built the
interpretive appraiser that runs after a session (its I1). This file starts
from that appraiser and moves it into the run. It restates neither that file
nor `GOAL-SYSTEM-DESIGN.md`; a bare *wiring §N* is the first.

**It replaces the mechanism of wiring I3 (phase 3b), and keeps its
delivery rule.** I3 designed an appraisal while working as a turn in the
run's own slot, so it would reuse the cached prefix, and costed a separate
cold pass at 20–50 s. Here it is a separate quarantined pass (§5): the
model under appraisal does not write its own appraisal (§1), a pass with no
history cannot be steered by what the conversation has read, and on a
compact event record the cold pass measured 10.4 s, not 20–50 (§3). I3's
decision points are nearly §5's, and its rule for where the harness's line
may go is §6's, with one gate added on top of it.

## 1. What "appraisal" means here

The owner's definition, 2026-12-09: an appraisal is the interpretation and
specific meaning that information has with respect to memories, goals and
homeostatic states, held in natural language. The numeric layer
(`appraisal.rs`: signed errors, `Valence`, the `Affect` label) is one input
to it and one readout of it, not the thing.

Three properties follow, and each is a requirement below:

- **Situated.** The same event means different things under different goals.
  So the record keeps *what happened* apart from *what it means for a goal*,
  and the second can be made again without the first (§4, reappraisal).
- **Harness-run.** Appraisal and recall happen at points the harness chooses,
  before or after a turn. The model under appraisal neither starts one nor
  writes one. This is the rule the wiring design already holds for the label
  ("derived from the record and never self-reported by a model"), extended to
  the prose.
- **Part of memory.** An appraisal is what gets encoded. It lives in the
  agent's own memory store, derived from its own experience, never in the
  knowledge graph.

## 2. What existed at design time

> 2026-12-25. The experimental store appraiser and paired comparison
> described below were retired. The comparison records the original design
> at `c33405ddc`.

Two appraisers, built at different times, that share one reply parser and
nothing else:

| | after a session | in the memory store |
|---|---|---|
| entry | `Distiller::appraise` | `memory_situated_appraisal::generate` |
| when | nightly, from `mecha distill` | never automatically: workflow code and examples only |
| call | a follow-up turn on the episode pass's conversation | a fresh `QuarantinedPass`, local provider only |
| goals | every goal pointer the harness lists (`GoalRef`) | one confirmed criterion |
| claims rest on | `result:<id>` or `turn:<n>` | a store source id |
| record | `appraisal_store::TextAppraisal`, one row a session | `Record::Interpretation` |
| also carries | prediction, model, expected owner act, lessons, goal hypotheses, origin and taint | prediction, model, grounding report, producer version |

Both parse the reply through `interpretation::parse_reply`.

A third module carries the word and is neither: `memory_outcome_reappraisal`
is a read-only paired comparison over one recalled record, reached from
`mecha memory`, with no write API. The reappraisal of §4 is a store
operation and does not replace or extend it.

What the run itself has today: `planning::Decision::assess` runs on every
plan write and its result is recorded on the message; it reaches the model
only under `goal_guidance`, which is off. `past_appraisals` is off. Nothing
appraises between a run's start and its end, and nothing the nightly
appraiser writes is read by the next assistant run unless a lever is
turned on. Its one reader by default is the diagnostician: `harness
ruminate` hands it the clean appraisals (`Evidence::with_appraisals`, under
`appraisals_in_brief`, which is on), so that is where the record's new
fields would first be read.

So the gap is not a missing appraiser. It is that the one which works runs
once, afterwards, and that its record and the memory store's are two types.

## 3. What was measured

A shadow round on 2026-12-09, outside the repository, over 28 recorded
sessions of three kinds (web chat, scheduled, driven code work), with
predictions written before any model call. The harness picked decision
points from the transcript by rule: a tool result that was not `ok`, an
owner turn after the first, the turn before a write, and the end. At each of
76 points the local model (Qwen4, thinking off) was shown the events so far
and the charter goals and asked for a record; then asked again; then asked
with one goal swapped; and a judge compared the record's expectation with
what the transcript did next.

| measure | result | predicted |
|---|---|---|
| model turns that are a decision point | 41% | 20–45% |
| replies that parse | 228 of 228 | at least 90% |
| seconds per appraisal, median (p90) | 10.4 (14.0) | 8–20 |
| two extractions agree on what to do next | 66% | 60–80% |
| agree on a goal's direction, where both name the goal | 89% | 70–85% |
| goals both name (Jaccard) | 0.51 | |
| causal edges both name (Jaccard) | 0.16 | under 0.5 |
| names an unchecked assumption | 86% | over half |
| swapping a goal changes what to do next | 61%, against 34% between two same-goal extractions | at least half |
| events cited, original against swapped | 0.33, against 0.35 between same-goal extractions | within 0.1 |
| expectation held / undetermined / failed | 36 / 32 / 8 of 76 (47% / 42% / 11%) | 55–75% / under 15% |
| held, among the 44 that could be checked | 82% | |
| swapped goal ever marked as worked against | 0 of 76 | |

With thinking on, on 18 of the points: agreement with a thinking-off record
was the same as between two thinking-off records (67% against 66%), the
record said *verify* on 14 against 8, and it took 47 s against 10.5.

What that says:

- **The split in §1 holds.** A goal swap moved the reading and moved the
  cited events no more than a second extraction under the same goals did.
  That second figure is itself low (0.35): which events get cited varies
  call to call, with or without a swap.
- **How a goal is affected is stable; which goals are mentioned is not.**
  The harness should name the goals and require a bearing for each.
- **One call does not yield a graph.** Edges are left out of the record
  (§7).
- **An expectation written at the end of a run cannot be checked from the
  run.** 22 of 28 end points were undetermined. Those wait for evidence
  that arrives later: what the owner did with the output.
- **The model does not say an action works against a goal.** The record
  needs that direction asked for by name.

A second slot is what makes a per-turn appraisal affordable: a short
request arriving during a long reply finished in 8–11 s on two slots,
where on a one-slot server set up for the comparison it had queued for
16.7 (`catalog.rs`, the comment on `QWEN4_GEOMETRY`). The production chat
preset has always served four; Qwen4 served one until 2026-12-10.

## 4. The record

One type, written by the nightly appraiser and the in-run one, stored in
the memory store as a record kind of its own (ruling 1):

- **claims** — what happened, each resting on a referent the harness can
  dereference, with a quote. Goal-free. Unchanged from the nightly
  record's: a `result:` or `turn:` pointer into the session, grounded by
  `appraisal_store`'s write door before the record is kept.
- **assumed** — states the run is treating as true without having checked,
  each with the check that would settle it. New. This is the field the
  hand-worked episodes kept finding missing: each had an unverified
  assumption the nightly appraisal did not name.
- **bearings** — one per goal *the harness supplied*, never one the model
  chose to mention: direction, the claims it rests on, and whether the
  outcome was expected. Today's `judgments`, with three changes. The goal
  list is closed. *Untouched* is said apart from *not known* (a new word,
  `neutral`). And the direction is asked for as `advances` or `obstructs`:
  both records already have a word for against (`bad`), and what §3
  measured is that the model never wrote it. The asked words are read as
  the stored `good` and `bad`, which do not change: a change to the prompt and
  not to the format, so every row already written reads as it did.
- **expectation** — what should be observable next, and its kind: checkable
  by the next result, by the owner's act, or not checkable. Today's
  `prediction` and `expected_act`, with the kind made explicit so the
  harness knows what would settle it and when.
- **implication** — one of a closed set: `proceed`, `verify`, `ask`,
  `replan`, `keep`. New in the record; `planning::Action` is the nearest
  existing closed set, and the two should become one. `Action` has no
  unknown arm today, so it gains one before they merge, or the merged
  word stops loading leniently.
- **interpretation** — the prose. Unchanged.

**Reappraisal** is then an operation on a stored record: keep the claims and
what was assumed, and make the bearings, expectation and implication again
under a different goal list. It needs no transcript, which is what lets it
run nightly over memory and at the moment a goal changes.

Every closed word above is a wire format: a word this build cannot read
loads as unknown and never fails the record. That is how `appraisals.jsonl`
reads today, and it is why the record does not become the memory store's
existing `Interpretation` (§8): that type refuses an unknown field and an
unknown word alike, and the store checks every such record when it opens,
so a row one build cannot read makes the whole store fail to open.
A capture is stored as text the store never parses, and its reader is
lenient in the same way the file's is.

## 5. When the harness appraises

At the points §3 used, because they are computable from the run's own trace
and were 41% of turns:

- a tool result that is not `ok` (error, refused, empty, truncated, partial);
- an owner turn after the first;
- before a call that writes or sends;
- the end of the run.

The appraisal is a quarantined one-shot with no tools and no history
(`QuarantinedPass`), given the compact event record and the goal list and
never the transcript: it does not share the run's cached
prefix, so its prompt must be small to be cheap. Thinking off during a run;
thinking on is for the nightly pass, where time is free and the measured
effect is more caution.

**It needs a free seat, and says so when there is none.** The condition is
the one background work already runs under, and never a preset's name:
`provider::router` reads the served model's slots (`Seen::slots`) and
offers one seat fewer (`seats_for`), so the owner's turn does not queue:
three seats on the production preset, one on Qwen4's two slots. That count
never falls below one, so that nightly work still runs on a one-slot
model, and so it cannot be the whole test here: an appraisal taking the
only slot is exactly the queue the 16.7 s measured. The in-run appraiser
therefore arms only where the served model has at least two slots, read
the same way, and where the count is not known it does not arm; the lever
reports either at start, by name, and the run goes on without it. Armed,
an appraisal takes a seat (`permit`) or does not run: when the seats are
held by other background work, that decision point is skipped and
counted. Nor does it arm on a provider that is not
local, said the same way: the store's appraiser already refuses one, and
an appraisal reads what the run has read. It never queues ahead of the run's own next request. The
end-of-run point is the exception, since nothing is waiting behind it.

**It inherits the conversation's taint.** A record made from a run that has
read outside content is stored as untrusted, as `TextAppraisal` already is,
and the clean read never returns it. Where that taint comes from differs
by appraiser, and getting it wrong fails open. The nightly appraiser runs
after the session's last taint checkpoint, so the store reads the recorded
timeline and no caller hands one in. During a run there is no checkpoint
yet for the turn in flight (one is appended after the run returns), so the
timeline would answer with the previous turn's, which can say clean when
the tool result that is the decision point has just made the conversation
untrusted. The in-run appraiser's record therefore carries the live
conversation's taint at the decision point. That narrows the store's rule
that provenance is read and never supplied (R18): here it is supplied, by
the loop, which hands over the taint it is itself enforcing the interlock
with. The bound has two parts. The constructor and the appraiser's entry
point are private to the crate, which keeps every command out and does not
by itself keep out the rest of the crate; and a loop test stores a record
at a point reached after outside content and fails if the row reads clean.
A stored record whose taint cannot be read is untrusted, as before.

**It is grounded against the same snapshot.** The nightly record's claims
are checked against the session's transcript, read once from its file, and
the store has no constructor that takes a caller's message list, for the
same reason it has none that takes a taint. A run in flight has the same
problem as its taint: the file is still being written. So the in-run
constructor takes the conversation's messages and its taint in one call,
the claims are grounded against exactly those messages by the same sealing
code, and the record goes to a ledger of its own through a door of its
own, since the nightly door keeps one record a session. In the memory store the record carries its
origin and taint inside it, because the store's own answer for a capture
is untrusted whatever it holds; and the capture is kept out of general
recall, which would otherwise serve a tainted appraisal to any run that
searched for its words. Its one reader applies the same clean rule as
`AppraisalStore::clean`. Until that reader exists, appraisals cross from
one run to another only through `appraisals.jsonl`, as now. An appraisal is model prose about
content that may carry an injection, so §6 is where that matters.

## 6. What the appraisal may do

In order of how much it can change, and each step waits for the one before
to be measured:

1. **Record only.** Stored beside the run, read by nobody. This is the
   shadow round, inside the harness. It costs a model call per decision
   point and changes no behaviour.
2. **Checked.** The harness judges each expectation when its evidence
   arrives (the next result, or the owner's act joined from the outbox) and
   stores the verdict. This is the verification half: an appraisal that
   keeps being wrong about a situation is itself evidence.
3. **Delivered.** The implication and the unchecked assumptions reach the
   main model as the harness's line and never as a quoted appraisal. Four
   constraints, the first three already held by the mechanism that exists:
   - *Only into the conversation it was made in.* That conversation already
     carries the taint the record was made under. A record reaching a
     different run goes through `AppraisalStore::clean`, the only door a
     reader other than the owner has, which never returns an untrusted
     one. This design opens no third door; a reader over the memory
     store's copy applies the same rule to the origin stored in it (§5).
   - *Never in the prefix, and only where the harness's own voice already
     goes* (wiring I3, found on review of #291): the user slot the boredom
     notice uses, and results the harness itself produces (the `todo`
     result, the outbox staging result): a closed list, as in I3. And
     on top of the list, never appended to a result marked `external`,
     checked where the line is appended. The check is a second gate and
     not a replacement for the list, since it holds only as far as every
     tool that reaches outside has marked its result. `goal_context` is
     why the check is added and why that tool is off the list: it is the
     harness's own, and in a build with the memory store its answer is
     marked from outside whenever a recalled record is. A decision point is most often exactly such a result, and harness
     prose inside third-party content is the mixing the taint model exists
     to keep apart.
   - *A record made after outside content delivers a closed word and a
     pointer, never its prose*: a paraphrase of an injection is the
     injection rearranged.
   - *The line is registered as the harness's voice*
     (`agent::is_harness_voice`). A line in a user slot that is not on that
     closed list is mined as the owner's own words, and in a clean
     conversation could consolidate into a learned rule, which rides in
     every later prefix. The closed-word form does not avoid this; the
     registration does, and it lands in the same change as the line.
4. **Gating.** An implication of `verify` before a write holds the write.
   Not proposed here; it would be a security-class change and the owner's
   ruling.

## 7. Not in scope

- **The relational graph and concepts.** The owner's direction is that
  concepts are relational graphs of episodes, produced during appraisal
  encoding, labelled later for search by language. §3 says a single call
  does not produce stable edges, and the code-only pass found 3 recurring
  three-event motifs across kinds where 5 were predicted. So the graph waits
  for (a) records accumulating from step 1 and (b) a harness-written
  skeleton with edges labelled pair by pair, which is its own design.
- **Probabilistic programs.** A tool the appraiser could call when an
  inference needs one. Later, and a causal kit in the existing interpreter
  before any new worker.
- **The numeric layer.** Unchanged, and still never shown to a model
  (wiring G4).
- **Removing dead appraisal code.** After this is in use.

## 8. Rulings

The owner's, 2026-12-10, each as proposed and the first revised:

1. **The memory store is the record's home, as a capture kind of its
   own.** Ruled first as the store's `Interpretation`, widened; revised the
   same day when the write path was read. That type's claims must cite
   sealed session-memory evidence a nightly session does not have, its
   plain write is closed to the home store's schema version, and a widened
   row an older build cannot read stops the store opening at all. So the
   appraisal is stored the way episodes and the code library are: a
   capture with its own connector, keyed by its session so that forgetting
   the session forgets it, hidden from general recall, read leniently by
   one reader. The nightly appraiser writes there as well as to
   `appraisals.jsonl`, whose readers keep it until each is moved, and the
   rows already in the file are written across once, as they are: a row
   from before a field has none of it, and none is invented. The store's
   `Interpretation` is left as it is. The store exists only in builds with
   `memory-prototype`, so on a default build the nightly appraiser writes
   the file alone.
2. **The in-run appraiser exists only in builds with `memory-prototype`**,
   until that feature is the default.
3. **Step 1 starts behind a lever that is off by default** and on for the
   owner's machine, at every decision point of §5, and the cost is read
   from real use. A `harness::Lever`, so `mecha eval` forces it off with
   the rest and a scorecard is not moved by a model call per decision
   point; and a field on both `Config` and `ConfigLayer`, as every new
   setting is.
4. **The goals supplied are the run's goal chain (`SituationBrief`) and
   every charter line**, as the nightly appraiser lists them today.

And one of 2026-12-12, on step 5 of §9 as built:

5. **A reappraisal makes the bearings and the implication again, and
   leaves the expectation as it was.** §4 names all three. A prediction
   written after the fact is a postdiction, the verdict and score on
   record are of the one made at the time, and it would be the only prose
   a reappraisal stored. The implication is made again because it is
   where a changed goal shows, and the pass is shown what the record
   claimed at the time and nothing that happened after; a record written
   after the fact carries no implication and gains none. Changing the
   implication only where a changed line is worked against was offered
   and not taken up.

## 9. As pull requests

1. **One reply, and the nightly record.** `interpretation::parse_reply`
   gains `assumed`, a bearing that can say *against*, the expectation's
   kind and `implication`; the nightly appraiser asks for them, over a
   closed goal list, and `TextAppraisal` carries them. No new caller and no
   behaviour change in a run. Measured by the nightly rows: how many name
   an assumption, and how often two goals get opposite directions. (#977)
2. **The store's copy.** The appraisal as a capture kind in the memory
   store (ruling 1), hidden from recall; the nightly appraiser writing each
   record there as well as to the file; and a command that writes the
   file's existing rows across, safe to run twice.
3. **Step 1 in the run.** The decision points of §5, the quarantined call,
   the stored record (#982), and a lever with its arming test, installed
   in `mecha run` and the web chat's typed turns. Measured against §3's
   table on live runs.
4. **Step 2.** Expectations judged when their evidence arrives. Built as
   a leg of `mecha distill` (`expectation.rs`): each in-run record carries
   where it stood among what the run had received, the harness finds what
   followed in the transcript, and a quarantined pass says held, failed
   or undetermined, citing the event. The verdict is a side record of
   closed words and pointers. After the run and not in it, because
   nothing reads a verdict in a run until step 3, and a second call per
   decision point would compete with the appraisal for the one spare
   seat. The owner-act half is the session appraisal's score, which
   exists (wiring row 2b-2). §10's two measures are read from it: how
   often a checkable expectation held, beside how many were checkable,
   and how many named assumptions a later result refuted.
5. **Reappraisal** as a store operation, run nightly on a changed goal.
   Built as the last leg of `mecha distill` (`reappraisal.rs`), over the
   memory store's copies. A changed goal is a charter line that is new or
   reworded; only those lines are asked, and the answer is closed words
   and claim indices kept as a new revision of the record. Narrower than
   §4 in one respect: the expectation is not made again, because one
   written after the fact is a postdiction and the verdict on record is
   of the original.

Steps 3 and 4 of §6 are not scheduled.

## 10. How it is measured

§3's table is the baseline and each row is recomputed from stored records
once step 1 runs. The two that decide whether this is worth delivering to
the model: the share of expectations that hold among those that could be
checked (82% in §3), and whether the assumptions it names are ones a later
result refutes. The first is read beside the share that could be checked
at all (44 of 76 in §3), and the pair has to hold together: an appraiser
that writes vaguer expectations raises the one by lowering the other. As
built (`expectation::Summary::checkable`), a record the harness could not
place in its transcript is in neither side of that share, since it was
never set against what followed; §3's round had none, so the two figures
compare.
