# The concept point: what is predicted, and what counts as one unit

2026-12-18. A proposed change to two frozen contracts:
`CONCEPT-CENSUS-DESIGN.md` (it would be census version 3) and
`CONCEPT-EVAL-DESIGN.md` (contract version 2). Neither contract is
edited: each says a change makes a new version, and this document is
that version's text.

**What is built.** The census half, §2 to §6, is `census::version3`,
printed beside version 1 by `mecha sessions census`. Not built: floor
groups and census version 2's entity counts, and everything in §7
below the census rows (`concept_search`, the manifest and scoring
changes, the driver, the shadow reader).

**Paused, 2026-12-18 (the owner's ruling).** Census version 3 was run
once and still reads thin. The unit is no longer what binds: most
units are firings of one scheduled prompt, and a failed next batch is
rare, so the test side's floor of five failed outcomes and the
smallest gain are far off at the present rate of use. The rest of this
text stays a proposal and is not built until a later census reads
otherwise. §8 lists four gaps a review found in §4 that are left open
for the same reason. Run `mecha sessions census --json` for the
counts; they are not written here.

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
text takes its first three changes as they stand (the independent
unit, arrangement support, entities) and reverses the fourth, which
left the episode unit unchanged: §2 is that change. It is the next
version to be built; there is no separate version 2 run.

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
| A `Record::Rewrite` or `Record::GoalContextClear` anywhere | The session is left out, as in version 1. Which runs a rewrite touched is not rebuilt. This row is check 6 (`rewritten`) and has its one reason code; it is asked after the break, so a session with both is counted under the break |

The split takes check 5's place in version 1's order, where a session
is counted under the first check it fails. So a session with both a
break and a rewrite is counted under the break, and the cases are
disjoint: all runs read, a run dropped (the last stretch, or one that
ended in an error), left out by a break, left out by a rewrite.

Two of the checks below also drop a single run after the split: an
earlier run that parked (check 7) and a run no taint checkpoint covers
(check 9). They are not cases of the split, and §6 counts them beside
it so that their cost is known too.

Where each of version 1's thirteen checks now sits:

| Check | Sits on |
|---|---|
| 1 `too_large`, 2 `torn`, 3 `kind_unknown`, 8 `owed`, 11 `live`, 13 `grew_while_read` | The session, unchanged |
| 4 `no_outcome` | The session: no `Record::Outcome` at all |
| 5 `several_runs` | Replaced by the table above |
| 6 `rewritten` | The session, unchanged, asked after the split |
| 7 `parked` | Both. The session is left out when its **last** outcome's stop cause is `StopCause::Parked` or a question naming it is open. An earlier run that parked is left out alone: it did not finish, and the run that resumed it is its own run |
| 9 `uncovered` | The run: a taint checkpoint covers the run's last message. Census §6's *clean* is read there too, at the run's own last message and not the session's |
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

**The prefix is whole or there is no point.** Version 1 called a point
with an earlier batch missing a result not scoreable (census §7.3,
"unsettled first"; contract §1), and that rule lived outside §6, so it
is restated here: once a batch of a run is unsettled, that batch and
every later batch of the run is no point. A call with no result would
otherwise leave a hole in the prefix a pattern is matched against, and
unknown is not a failure. Results that arrive late are applied before
this is asked, as census §6 already does.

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

- **Every unit has one drawn point, on every side**: a seeded uniform
  draw (`sample.rs`) among the unit's points, fixed when the generation
  is cut and, for validation and test, before any outcome of that side
  is read. The draw is over positions, which the record's structure
  gives; it never reads how a batch went. The drawn position is
  written into the unit's manifest row at the cut: the session, and
  the run and batch counted from the start of its file. A session file
  is append-only and a rewritten one is left out, so the position
  names one batch for good, and a session that gains a run after the
  cut does not move it. The draw is never recomputed.
- **The contract's numbers are over drawn points.** Validation and
  test are their units' drawn points and nothing else. So are the
  frozen baseline, a concept's frozen matched rate and the train
  floors: each is computed over the train units' drawn points.
- **The search alone reads every train point**, on folds dealt by
  whole unit (`concept_search` already takes a group number per
  point). One unit supplies it at most **20**, the drawn point and a
  seeded uniform draw from the rest in order, so one long-running unit
  cannot be most of what a ranking is made from. What the search fits
  on them ranks candidates and is not what a prediction record freezes.

So each side is again one independent point per unit, the baseline is
fitted on the population the test side is drawn from, and the exact
binomial test of contract §4 holds as written.

**Why the baseline is not fitted on every point.** A rate over every
train point weights a unit by how many batches it has; the test side
weights every unit once. The two agree only where a unit's rate has
nothing to do with its length, and for this forecast it plausibly
does: a run that goes on past many batches may be one that is
struggling. Where they differ, the paired difference of contract §4
would pay a concept for the baseline's error (one that merely matches
in short units would show a gain), and the exact test cannot see it,
because it is exact given the frozen rates. Fitting on the drawn
points removes the mismatch and costs precision: a matched rate rests
on as few as eight points, as it did under version 1. §6 prints the
base rate both ways, so the size of what was avoided is read.

**Prediction records are for validation and test only.** Contract §3
asks for a record for every point of a side, and the store keeps one per
origin for a concept version on every side, train included
(`Memory::write_predictions`). Both stay true of validation and test,
where the record is what proves the forecast came before the outcome.
Train is different: mining reads train outcomes by design, the folds are
computed in memory by the search, and several points of one unit cannot
be written under one origin. A unit's drawn train point could be written
and is not: a record made after mining has read the outcome proves
nothing. So this version writes no train prediction records. That is a
change to contract §3's wording; the store never derived anything from
a train record. Contract §7's void reading (a prediction missing for a
point whose outcome was read) is about the test side, as the store
enforces it, and is unchanged there.

On validation and test the session no longer names the point, so the
drawn position is part of a prediction's key, and scoring refuses an
outcome whose position is not the one the manifest row holds. That is
a change to the store (§7).

**The shadow reader takes a unit's earliest valid match.** The shadow rate
(contract §6) is the one gate that admits a concept, and its unit is
also one point per origin group. A shadow group is dealt on sight and
not at a cut, and a live run does not know how many batches it will
have, so no uniform draw can be fixed in advance. The rule that needs
no choice after the fact: every batch boundary at which the frozen
concept matches is logged, there and before the next batch exists, and
for a concept a unit's shadow point is the earliest logged match that
is valid. A match is valid when its run turns out eligible and another
settled batch follows it (a match at a run's last batch has no outcome
to read and is never the unit's point). Validity is settled after the
fact (contract §6), so a first run that a later rewrite makes
ineligible does not cost the unit its point: the point is then a match
in a later run. Validity also arrives late, since the census's checks
include a live writer and the quiet period, and that must not let a
point be replaced: a later match stands as the unit's point only once
every earlier logged match of that unit has its final verdict (valid,
or never valid: its run ended ineligible or no settled batch followed
it). Until then the unit supplies no point, and a point a look has
counted is never taken back or exchanged. So the matches a look counts
are a superset of the last look's, which is what dividing the level
over nested looks needs. Which match that is follows from
the order of the log and the eligibility checks, never from how a
batch went. This is a different mix of points from the test side's
uniform draw (early in a run, and matched by construction), and the
gate's claim is about that mix: at the first place the concept
applies, it is less wrong than the baseline. The three looks and their
level are unchanged.

**Every floor counts units.** Under version 1 a point was a unit, so
the code counts points (`concept_eval::MIN_TRAIN_POINTS`,
`MIN_TRAIN_MATCHES`, the coverage check; `concept_search`'s floor and
its two filters). Over drawn points the contract's counts are counts
of units again, with nothing changed:

| Floor | Counts |
|---|---|
| Train: 90 | Train units with a drawn point, which is every train unit with a point |
| Train support: 8 | Train units whose drawn point the concept matches. The row's second half is unchanged: three **floor groups** where any support is tainted, counted as `CONCEPT-GRAPH-DESIGN.md` §11 defines them over those same units. A unit is not a floor group (§4) |
| Coverage: a tenth | Train units whose drawn point matches, over train units with a drawn point |
| Test: 30, with 5 of each outcome; held-out matches: 8 | Unchanged: the test side is one point per unit |

This is stricter than counting a unit that matches anywhere: a concept
that matches at one batch in ten of a long unit is supported by about
a tenth of such units. That is the same thing the test side will ask
of it, where a held-out match is a unit whose drawn point matches. The
reading that asks whether every train match had one outcome (contract
§7) is over the drawn points too.

The search's own floor and filters are a different matter, since it
reads every point: left as they are, ninety train points could be five
long runs, and eight matches eight batches of one. They count distinct
units (§7). A candidate the search ranks first may still miss a train
floor on the drawn points; it is then not predicted, and that is
reported as below the floor.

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
part of the argument that names a sender.** `CONCEPT-GRAPH-DESIGN.md`
§11 holds a trigger's runs to one origin group because counting each
day's run as independent "would let one sender who writes daily stand
in for several origins, which is the lever the floor exists to bound",
and census §10 lists it under what stays. The definition of a floor
group is not changed, and that named lever stays bounded by it: a
floor group is keyed on the recorded source (§11), so one sender who
writes daily is one source and one floor group, however many firings
read them. Where no source is recorded, outside content counts once
per tool, which today makes every mail session one floor group with
every other; from step 6 a mail sender is recorded and the floor reads
that. So a concept whose tainted support all comes from one sender has
one floor group and is not scored, with or without this section.

**A firing is not a session with no origin key.** §11 and census §5
put every session of one kind that has no goal reference, thread or
hand-over into a single floor group. A firing still has its goal
reference; this section stops that key from *joining* firings into one
unit and takes nothing away from the session. So the rule for keyless
sessions does not reach a firing, and firings of one trigger are not
one floor group by that rule. Their floor groups come from what they
read, by §11's other rules: a recorded source, or once per tool.

**What this section does change in what the floor bounds.** Under
version 1 every firing of one trigger was one origin group, so at most
one floor group: a concept whose tainted support came only from one
trigger could never reach three and was never scored. Under this
section it can, when that trigger's firings read three separately
recorded sources. Today that means three hosts fetched while the
conversation held no outside content; from step 6 it also means three
mail senders. A trigger that reads mail with no recorded sender is one
floor group as before, by the once-per-tool rule. The count the split
and the statistical test use changes as well: one trigger supplies as
many units as it has firings. One daily sender is still one origin for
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

**What the test counts, so that it stays exact.** Firings of one
trigger are not independent draws of the owner's work, and §3's
argument for the exact test needs independent units. So the test side
is counted in one of two ways, by which units a concept matches, and
the choice is made from the matches before any outcome is read:

- **Every test match is a firing of one trigger.** The test runs over
  those firings, one point each. Its claim is about that trigger's
  work alone, where the days are the population, and the result is
  scoped as below.
- **Otherwise** a trigger counts once. Of a trigger's matched test
  units only the earliest in the cut's order is a held-out match, and
  only its paired difference enters the test and the interval. The
  eight held-out matches are then eight units no two of which are
  firings of one trigger, as under version 1.

**The shadow gate counts the same way.** It is the gate that admits,
and its level rests on independent matches as the test's does. For a
concept Tested without a scope, a trigger is one shadow unit: its
point is the earliest valid match among all of that trigger's firings,
by §3's rule, and its other firings add none. For a concept Tested for
one trigger, each firing of that trigger is a shadow unit, and the
twenty matches of the first look are twenty days of that work, which
is the claim the scope already records.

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
- runs dropped after the split by check 7 (an earlier run that
  parked) and by check 9 (a run no checkpoint covers);
- for each side, units and floor groups, so the gap between the two is
  read and not assumed;
- units by side under the 60/20/20 cut, with the test side's count of
  each outcome, read against §3's floors;
- triggers with at least one firing among the units, and how many
  units the largest holds;
- how many sessions §5 admits that check 10 refused.

Its readings are version 1's three (§8 there): enough, thin with the
monthly rate, or inconclusive. Census §10 asks that the floors be
restated over the new unit before a version runs, and §3's table is
that restatement: *enough* is 90 train units with a point and 30 test
units with a point, at least five of each outcome among the test
side's drawn points. The monthly rate is of new units with a point.

## 7. What it costs to build

| Piece | Change |
|---|---|
| `census::read` | Split a session into runs; the reason codes of §2; §5's check |
| `census::measure` | Enumerate points; the draws of §3; units, and the trigger each firing belongs to |
| `census::origins` | Yield units with their points; the trigger rule of §4 |
| `concept_search` | Its train floor and its two filters count distinct groups, not points (§3). `Folds::score` keeps one count today that feeds both the filters and the fitted rate, so it tracks two: matched groups for the filters, matched points for the rate it ranks by. How folds are dealt and how a candidate is scored are unchanged. What it returns is a ranking; the frozen rates are fitted by the driver on the drawn points |
| `concept_eval` | None. `TestFacts` takes the train side as one `Side` over the drawn points, which is version 1's shape |
| `memory::concept_manifest`, `concept_score` | None to how units are dealt to sides, the order of writes or the one-record-per-origin rule; train records are simply not written (§3). A manifest row gains the drawn position, written at the cut. A prediction's key gains it too, and `score_generation` refuses an outcome at another position, where today the session digest alone joins the two. A result gains the trigger scope of §4 as a field, beside the one-tool reading it keeps |
| The shadow reader (design step 7) | Not built; it is built to §3's earliest-valid-match rule |
| The driver (design step 6, second half) | Built to this text; it does not exist yet |

## 8. Open for the owner

Left open at the pause, all four from §4 making a firing a unit. One
answer that closes them together is two populations that never mix:
the general one, where a trigger is one unit as in version 1, and one
per trigger, whose units are its firings and whose concepts are scoped
to it.

- A group that joins another after the cut then holds two drawn
  points on the train side; §3 has no rule for which stands.
- An unscoped test counts a trigger's matched firings once and still
  takes each unmatched firing as a zero difference in the gain.
- The cap of 20 points bounds a unit, so one trigger supplies 20 for
  every firing, and the search's folds no longer keep its firings
  together.
- `CONCEPT-EVAL-DESIGN.md` §2 says a session resumed after the cut
  leaves the census; under §2 here it stays.

The rest:


- §4: whether a firing is its own unit, and whether a concept
  proven on one trigger may be delivered to that trigger's runs. It
  reverses a rule the design and the census both state, and keeps that
  rule's floor.
- §5: whether an old outcome may use the file's time.
- §4 also changes what the three-group floor bounds: one trigger
  whose firings read three separately recorded sources can clear it
  alone. And a test scoped to one trigger treats its firings as
  independent days of that work, on the test side and in the shadow
  gate; an unscoped concept counts a trigger once in both.
- The frozen rates and the train floors are over one drawn point per
  unit (§3). The other choice is a rate over every point with each
  unit weighted once, which is as unbiased and less noisy, and changes
  the arithmetic to fractional counts.
- The cap of 20 points per unit that the search reads, and the floor
  of five test points of each outcome, which §3 expects to bind first.
- The shadow reader's earliest-valid-match rule (§3).
- Whether sessions another agent drove (`SessionKind::Driven`) may
  train. They are hidden from the census today and this text leaves
  them out.
- The batch-level forecast says a failure is coming and not which call
  fails. A forecast about one named call needs a role for the call
  being predicted, which the pattern language does not have.
