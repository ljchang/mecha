# The concept point: what is predicted, and what counts as one unit

2026-12-18. A proposed change to two frozen contracts:
`CONCEPT-CENSUS-DESIGN.md` (it would be census version 3) and
`CONCEPT-EVAL-DESIGN.md` (contract version 2). Nothing here is built.
Neither contract is edited: each says a change makes a new version, and
this document is that version's text until it is built and run.

**What is ruled and what is not.** On 2026-12-18 the owner ruled the
direction of §2 and §3: change the forecast to one every run can
supply, and let a run inside a multi-run session be an episode. §4 and
§5 go further than that ruling and are the author's proposal, as is
every number. §8 lists what the owner can change; nothing waits for it.

## 1. Why

The census's first run (`CONCEPT-CENSUS-DESIGN.md` §8, §10) read
"thin: record more first", and the reason is not volume that waiting
supplies. Three rules multiply:

- **The forecast is rare.** A point exists only where a call failed
  and another batch followed (`CONCEPT-GRAPH-DESIGN.md` §7.2). Most
  runs have no failed call, so most runs have no point.
- **The episode is narrow.** A session holding several runs is left
  out (census §3 check 5), and most of the owner's real chats hold
  several.
- **The unit is coarse where the work repeats.** Every firing of one
  scheduled prompt is one origin group (census §5), so the work the
  owner repeats most yields one point however long it runs.

The counts are not written here; `mecha sessions census --json` prints
them, and census version 3 (§6) will print the ones this text needs.

Census version 2 (§10 there) was written and never frozen or run. This
text takes its four changes as they stand and is the next version to
be built; there is no separate version 2 run.

What does not change: how the search refines and scores, the
arithmetic (`concept_eval`), the manifest and the order of its writes
(`memory::concept_manifest`), and the exact test. §3 says why
they survive, and §7 lists the small changes they do take.

## 2. The episode is a run

A **run** is a stretch of a session's messages from an opening to its
outcome. An opening is census check 5's. The session's first message
opens its first run when it is a user message holding no
`Block::ToolResult`, whoever composed it, exactly as check 5 reads it,
so a single-run session the harness opened is admitted as before. A
later opening is a user message holding no `Block::ToolResult` that
carries the owner's words (`agent::owner_text` non-empty). A run's
outcome is the next `Record::Outcome` in file order.

A session's runs are read when openings and outcomes alternate from
the first message: opening, outcome, opening, outcome. Then:

| Case | Reading |
|---|---|
| The last opening has no outcome (a killed process, a failed provider) | That last stretch is left out; the earlier runs stay. Counted |
| An opening is followed by a `Record::RunError` and no outcome before the next opening | That run ended in an error and the record says where: it is left out alone and the session's other runs stay. Counted. Sessions written before the record existed have none, and fall in the next row |
| Anything else before the end: two openings with no outcome between, or an outcome with no opening of its own before it (a follow-up's wake is the harness's message and carries none of the owner's words, so the run it starts has no opening) | The session is left out, under a reason code of its own. This is caution and not an unreadable record: the runs before the break are well formed, and a later version may keep them. Counted, so the cost is known |
| A `Record::Rewrite` or `Record::GoalContextClear` anywhere | The session is left out, as in version 1. Which runs a rewrite touched is not rebuilt |

The split takes check 5's place in version 1's order, where a session
is counted under the first check it fails. So a session with both a
break and a rewrite is counted under the break, and the cases are
disjoint: all runs read, a run dropped (the last stretch, or one that
ended in an error), left out by a break, left out by a rewrite.

Where each of version 1's thirteen checks now sits:

| Check | Sits on |
|---|---|
| 1 `too_large`, 2 `torn`, 3 `kind_unknown`, 8 `owed`, 11 `live`, 13 `grew_while_read` | The session, unchanged |
| 4 `no_outcome` | The session: no `Record::Outcome` at all |
| 5 `several_runs` | Replaced by the table above |
| 6 `rewritten` | The session, unchanged, asked after the split |
| 7 `parked` | Both. The session is left out when its **last** outcome's stop cause is `StopCause::Parked` or a question naming it is open. An earlier run that parked is left out alone: it did not finish, and the run that resumed it is its own run |
| 9 `uncovered` | The run: a taint checkpoint covers the run's last message |
| 10 `untimed`, 12 `quiet_period` | The session's **last** outcome. The quiet period asks whether the file is still being written, which is one question per file (§5 changes check 10) |

A run's stop cause is its own outcome's.

**A run's prefix is its own calls.** A pattern is matched against the
finished calls of the run, never against an earlier run of the same
session. The earlier runs are context the model had and the pattern
does not see. That is a limit, stated: a pattern such as "the last
successful call before this one" cannot reach back across an owner
turn. It keeps the pattern language's own unit, which binds within one
run.

## 3. The point is a batch boundary

Version 1's forecast was: at the first settled failed batch, does the
failed tool succeed in the next batch. The new one keeps its shape and
drops the condition:

> At a settled batch of a run that is followed by another settled
> batch, predict whether the next batch holds no failed call.

This is a new forecast and not the old one widened. The old one asked
about the failed tool alone, and called a batch with failures of
several tools unscoreable; this one asks about the whole next batch.
At the same batch the two can differ: the failed tool retried with
success beside another call that failed was `y = 1` and is `y = 0`
here. Nothing scored under version 1 carries over, and nothing was
scored. The contract's test (its §4) is about a binary outcome and a
frozen forecast, and holds for this one as it did for that.

`y = 1` when no finished call of the next batch failed. "Finished
call", "batch", "settled" and what is left out (staged, blocked,
denied, the harness's own calls, the memory tools) are census §6's,
unchanged. A next batch with no finished call left after those filters
is no point. The prefix is the run's finished calls up to and including
the current batch.

**A gate refusing is read as a call failing, and here that reaches
every point.** Census §6 says what it cannot tell apart: the interlock,
the leak guard, the planning gate, a withheld tool, malformed arguments
and a failed staging each write a plain failed result. Under version 1
that touched the rare conditioned point. Here `y = 0` wherever any call
of the next batch failed, so a gate that refuses twice is two points,
and a concept that learned "the harness refuses again" would be one
about the harness and not the work. Until the per-call record
(`Record::Call`, its `Disposition`) is read, which names a refusal
exactly, the bound is the one version 1 had, widened: §6 reports the
points whose run counts any of `RunStats::tool_denied`,
`malformed_tool_args` or `blocked_sends`, beside the base rate they
move. Where a run has per-call records, a call a gate refused is no
finished call, by the rule that already leaves out a blocked or denied
one.

Every batch of a run that another settled batch follows is now a
point, so a run of several batches has several, and they are not
independent of each other. The rule that keeps the test exact:

- **Train uses every point**, on folds dealt by whole unit
  (`concept_search` already takes a group number per point). One unit
  supplies at most **20** train points, drawn by a seeded uniform draw
  (`sample.rs`) from its points in order, so one long-running unit
  cannot be most of what a rate is fitted on.
- **Validation and test use one point per unit**: a seeded uniform
  draw among the unit's points, fixed when the generation is cut and
  before any outcome of that side is read. The draw is over positions,
  which the record's structure gives; it never reads how a batch went.

So the test side is again one independent point per unit, and the
exact binomial test of contract §4 holds as written.

**Prediction records are for validation and test only.** Contract §3
asks for a record for every point of a side, and the store keeps one
per origin for a concept version on every side, train included
(`Memory::write_predictions`). Both stay true of validation and test,
where the record is what proves the forecast came before the outcome.
Train is different: mining reads train outcomes by design, the folds
are computed in memory by the search, and several points of one unit
cannot be written under one origin. So this version writes no train
prediction records. That is a change to contract §3's wording and none
to the store. Contract §7's void reading (a prediction missing for a
point whose outcome was read) is about the test side, as the store
enforces it, and is unchanged there.

**The shadow reader takes a unit's first match.** The shadow rate
(contract §6) is the one gate that admits a concept, and its unit is
also one point per origin group. A shadow group is dealt on sight and
not at a cut, and a live run does not know how many batches it will
have, so no uniform draw can be fixed in advance. The rule that needs
no choice after the fact: for a concept, a unit's shadow point is the
first batch boundary at which the frozen concept matches, in the first
run of that unit the reader sees, recorded there before the next batch
exists. Every match is logged; the valid one is the earliest in a run
that turns out eligible and at a batch another settled batch
follows (a match at a run's last batch has no outcome to read and is
never the unit's point), since validity is settled after the fact
(contract §6) and a first run that a later rewrite makes ineligible
must not cost the unit its point. Which match that is follows from
the order of the log and the eligibility checks, never from how a
batch went. This is a different mix of points from the test side's
uniform draw (early in a run, and matched by construction), and the
gate's claim is about that mix: at the first place the concept
applies, it is less wrong than the baseline. The three looks and their
level are unchanged.

**Every floor counts units, and every rate is fitted on points.**
Under version 1 a point was a unit, so the code counts points
(`concept_eval::MIN_TRAIN_POINTS`, `MIN_TRAIN_MATCHES`, the coverage
check; `concept_search`'s floor and its two filters). Left as they
are, each would stop binding without anything failing: ninety train
points could be five long runs, and eight matches could be eight
batches of one. So, in units:

| Floor | Counts |
|---|---|
| Train: 90 | Distinct train units with at least one point |
| Train support: 8 | Distinct train units with at least one matched point. The row's second half is unchanged: three **floor groups** where any support is tainted, counted as `CONCEPT-GRAPH-DESIGN.md` §11 defines them. A unit is not a floor group (§4) |
| Coverage: a tenth | Train units with a matched point, over train units |
| Test: 30, with 5 of each outcome; held-out matches: 8 | Unchanged: the test side is one point per unit |

The baseline and a concept's matched rate are still the smoothed rates
over the train points themselves, capped per unit as above. So the
train side is described twice, and the two are kept apart: unit counts
for the three train floors, point counts for the rates and for the
reading that asks whether every train match had one outcome (contract
§7), which stays a statement about points.

The floor likeliest to bind first is not the 30: this forecast's base
rate should sit well above one half, so the test side's five points
with a failed next batch may be the last to arrive. Census version 3
prints both.

## 4. A scheduled firing is its own unit (author's proposal)

Census §5 puts every firing of one scheduled prompt in one origin
group, by the goal reference and again by the opening prompt, which is
the same text each time. That is the right rule against a retry of one
task sitting on both sides of the split. It is the wrong grain for
work that recurs on new input: two firings a week apart read different
mail.

Proposed: for a session whose kind is `Trigger`, neither the goal
reference of kind trigger nor the opening prompt joins it to another
session. The hand-over key (`trigger::RunRecord::carried_from`) still
does, and so does a delivery. Everything else in §5 stands, so a board
task re-delegated, a thread, and the same request typed twice are one
unit as before.

**This reverses a rule that carries a taint argument, and keeps the
argument.** `CONCEPT-GRAPH-DESIGN.md` §11 holds a trigger's runs to one
origin group because counting each day's run as independent "would let
one sender who writes daily stand in for several origins, which is the
lever the floor exists to bound", and census §10 lists it under what
stays. That lever is bounded by the floor groups, and they do not
change. A floor group is keyed on the recorded source (§11): one
sender who writes daily is one source and so one floor group, however
many firings read them. Where no source is recorded, outside content
counts once per tool, which today makes every mail session one floor
group with every other; from step 6 a mail sender is recorded and the
floor reads that. So a concept whose tainted support all comes from
one sender has one floor group and is not scored, with or without this
section.

What this section does change, stated plainly: the count the split and
the statistical test use; and, once senders are recorded, one trigger
that reads several distinct sources supplies several units and can
clear three floor groups by itself, where under version 1 it supplied
one unit. It does not make one daily sender into several origins for
admission.

**What else it trades.** The firings of one prompt share a procedure, so
a concept can be learned from early firings and confirmed on late
ones. That is a true forecast of the repeated work, and it is not
evidence the concept holds outside that work. So the claim is scoped.
The design asks that positives all from one task family be reported
inconclusive (`CONCEPT-GRAPH-DESIGN.md` §8 item 5); the contract reads
that today as "every matched test point from one tool" (its §7), and
that reading stays. This adds a second one, by family, and it is a
scope and not a refusal.

A **family** is one scheduled prompt: the trigger a firing's goal
reference names. It is the trigger's own identifier, which the harness
assigned, and nothing of the owner's words; the opening-prompt hash is
still compared in memory and never written. Only a trigger has a
family. Every other unit is a whole version 1 origin group already.
Eight held-out matches are eight units; where those units are firings
of one trigger they are eight days of one procedure and not eight
origins, which is what the scope below records.

A concept whose test matches all come from firings of one trigger is
Tested **for that trigger** and its result records the trigger's
identifier. Step 8 may deliver it only to a run that trigger started,
which a live run knows from its own goal reference; no grouping is
recomputed at delivery, so the scope cannot widen as sessions
accumulate. A concept with test matches from two or more triggers, or
from any unit that is not a firing, is Tested without a scope. A
trigger that is deleted takes its scope with it: the concept is
delivered to nothing.

## 5. An old outcome with no end time (author's proposal, past ruling 13's letter)

Census check 10 leaves out a session whose outcome has no
`RunStats::ended_at`, because the quiet period (check 12) cannot be
asked without it. Every outcome written before the field existed fails
here, whatever else is true of it.

Proposed: where `ended_at` is absent, the quiet period is asked of the
file: its modification time is at least 24 hours before the census
started. The time is evidence about writes to this file: a run
appending to it would move it. It can be wrong in both directions. A
copy makes it newer, which leaves the session out. A restore that
keeps times leaves it old, and that is still a file nobody is
appending to; a run in flight is checks 11 and 13's to catch, and they
stay.

Ruling 13 said the eligibility checks stay as they are and no kind is
inferred for an old session. This infers no kind and recovers no
session without an outcome; it does change one check, so it is listed
as the owner's to refuse. Without it the sessions recorded before the
field stay out, and the store reaches §3's floors only on new work.

## 6. Census version 3

The census is run again to this text before anything is mined. It
adds, beside every version 2 line:

- sessions by the cases of §2, runs read, and runs per session; and
  how many sessions version 1 admitted that §2 leaves out;
- points per run and per unit, and units with at least one point;
- the base rate of §3's forecast over all points and over one drawn
  point per unit, and beside it the points in a run whose outcome
  counts a gate's refusal (§3);
- for each side, units and floor groups, so the gap between the two is
  read and not assumed;
- units by side under the 60/20/20 cut, with the test side's count of
  each outcome, read against §3's floors;
- triggers with at least one firing among the units, and how many
  units the largest holds;
- how many sessions §5 admits that check 10 refused.

Its readings are version 1's (§8 there): enough, thin with the monthly
rate, or inconclusive.

## 7. What it costs to build

| Piece | Change |
|---|---|
| `census::read` | Split a session into runs; the reason codes of §2; §5's check |
| `census::measure` | Enumerate points; the draws of §3; units, and the trigger each firing belongs to |
| `census::origins` | Yield units with their points; the trigger rule of §4 |
| `concept_search` | Its train floor and its two filters count distinct groups, not points (§3). `Folds::score` keeps one count today that feeds both the filters and the fitted rate, so it tracks two: matched groups for the filters, matched points for the rate. How folds are dealt and how a candidate is scored are unchanged |
| `concept_eval` | No arithmetic changes. `TestFacts` takes the train side twice, units for the floors and points for the one-outcome reading (§3); one `Side` holding both would fail its own validity check |
| `memory::concept_manifest`, `concept_score` | None to the split, the order of writes or the one-record-per-origin rule; train records are simply not written (§3). A point on validation or test is named by its session and its batch position, so `Forecast` and `Outcome` gain the position. A result gains the trigger scope of §4 as a field, beside the one-tool reading it keeps |
| The shadow reader (design step 7) | Not built; it is built to §3's first-match rule |
| The driver (design step 6, second half) | Built to this text; it does not exist yet |

## 8. Open for the owner

- §4: whether a firing is its own unit, and whether a concept
  proven on one trigger may be delivered to that trigger's runs. It
  reverses a rule the design and the census both state, and keeps that
  rule's floor.
- §5: whether an old outcome may use the file's time.
- The cap of 20 train points per unit, and the floor of five test
  points of each outcome, which §3 expects to bind first.
- The shadow reader's first-match rule (§3).
- Whether sessions another agent drove (`SessionKind::Driven`) may
  train. They are hidden from the census today and this text leaves
  them out.
- The batch-level forecast says a failure is coming and not which call
  fails. A forecast about one named call needs a role for the call
  being predicted, which the pattern language does not have.
