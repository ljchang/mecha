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

The census's first runs (`CONCEPT-CENSUS-DESIGN.md` §8, §10) read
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

What does not change: the search (`concept_search`), the arithmetic
(`concept_eval`), the manifest, prediction records and scoring
(`memory::concept_manifest`), and the exact test. §3's last paragraph
says why they survive.

## 2. The episode is a run

A **run** is a stretch of a session's messages from an opening to its
outcome. An opening is census check 5's: a user message holding no
`Block::ToolResult` that carries the owner's words (`agent::owner_text`
non-empty). Its outcome is the next `Record::Outcome` in file order.

A session's runs are read when openings and outcomes alternate from
the first message: opening, outcome, opening, outcome. Then:

| Case | Reading |
|---|---|
| The last opening has no outcome (a killed process, a failed provider) | That last stretch is left out; the earlier runs stay. Counted |
| Two openings with no outcome between, or two outcomes with no opening between, anywhere before the end | The session is left out, under a reason code of its own. The record does not say where one run ended |
| A `Record::Rewrite` or `Record::GoalContextClear` anywhere | The session is left out, as in version 1. Which runs a rewrite touched is not rebuilt |

The other session checks stay on the session (size, torn, kind, live,
parked, owed, grew while read). Two move to the run: a taint checkpoint
must cover the run's last message (check 9), and a run's stop cause is
its own outcome's.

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

`y = 1` when no finished call of the next batch failed. "Finished
call", "batch", "settled" and what is left out (staged, blocked,
denied, the harness's own calls, the memory tools) are census §6's,
unchanged. A next batch with no finished call left after those filters
is no point. The prefix is the run's finished calls up to and including
the current batch. The old forecast is a special case: a pattern whose
last call is an error predicts the next batch as before.

Every batch but a run's last is now a point, so a run of several
batches has several, and they are not independent of each other. The
rule that keeps the test exact:

- **Train uses every point**, on folds dealt by whole unit
  (`concept_search` already takes a group number per point). One unit
  supplies at most **20** train points, drawn by a seeded uniform draw
  (`sample.rs`) from its points in order, so one long-running unit
  cannot be most of what a rate is fitted on.
- **Validation and test use one point per unit**: a seeded uniform
  draw among the unit's points, fixed when the generation is cut and
  before any outcome of that side is read. The draw is over positions,
  which the record's structure gives; it never reads how a batch went.

So the test side is again one independent point per unit, the exact
binomial test of contract §4 holds as written, and the store's rule of
one point per origin for a concept version (`Memory::write_predictions`)
is already the right one. The floors keep their numerals and now count
units: 30 on test with 5 of each outcome, 90 on train (units, not
points).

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

**What this trades.** The firings of one prompt share a procedure, so
a concept can be learned from early firings and confirmed on late
ones. That is a true forecast of the repeated work, and it is not
evidence the concept holds outside that work. So the claim is scoped.
The design asks that positives all from one task family be reported
inconclusive (`CONCEPT-GRAPH-DESIGN.md` §8 item 5); the contract reads
that today as "every matched test point from one tool" (its §7), and
that reading stays. This adds a second one, by family, and it is a
scope and not a refusal. A **family** is the version 1 origin group. A concept whose test matches all lie in one family is
Tested **for that family** and carries its key; step 8 may deliver it
only to runs of that family. A concept with matches in two or more
families is Tested without a scope.

## 5. An old outcome with no end time (author's proposal, past ruling 13's letter)

Census check 10 leaves out a session whose outcome has no
`RunStats::ended_at`, because the quiet period (check 12) cannot be
asked without it. Every outcome written before the field existed fails
here, whatever else is true of it.

Proposed: where `ended_at` is absent, the quiet period is asked of the
file: its modification time is at least 24 hours before the census
started. A file nobody has written for a day has no writer; a time
that is wrong can only be newer than the truth (a copy, a restore),
which fails toward leaving the session out.

Ruling 13 said the eligibility checks stay as they are and no kind is
inferred for an old session. This infers no kind and recovers no
session without an outcome; it does change one check, so it is listed
as the owner's to refuse. Without it the sessions recorded before the
field stay out, and the store reaches §3's floors only on new work.

## 6. Census version 3

The census is run again to this text before anything is mined. It
adds, beside every version 2 line:

- runs read, by the three cases of §2, and runs per session;
- points per run and per unit, and units with at least one point;
- the base rate of §3's forecast over all points and over one drawn
  point per unit;
- units by side under the 60/20/20 cut, with the test side's count of
  each outcome, read against §3's floors;
- families, and how many units the largest holds;
- how many sessions §5 admits that check 10 refused.

Its readings are version 1's (§8 there): enough, thin with the monthly
rate, or inconclusive.

## 7. What it costs to build

| Piece | Change |
|---|---|
| `census::read` | Split a session into runs; the reason codes of §2; §5's check |
| `census::measure` | Enumerate points; the draws of §3; units and families |
| `census::origins` | Yield units with their points; the trigger rule of §4 |
| `concept_eval`, `concept_search`, `memory::concept_manifest`, `concept_score` | None |
| Contract §7 | The family scope of §4, as a field on a result, beside the one-tool reading it keeps |
| The driver (design step 6, second half) | Built to this text; it does not exist yet |

## 8. Open for the owner

- §4: whether a firing is its own unit, and whether a one-family
  concept may be delivered to that family.
- §5: whether an old outcome may use the file's time.
- The cap of 20 train points per unit.
- Whether sessions another agent drove (`SessionKind::Driven`) may
  train. They are hidden from the census today and this text leaves
  them out.
- The batch-level forecast says a failure is coming and not which call
  fails. A forecast about one named call needs a role for the call
  being predicted, which the pattern language does not have.
