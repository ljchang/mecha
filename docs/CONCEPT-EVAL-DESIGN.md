# Concept evaluation: the contract, frozen before mining

**Addendum, 2026-12-17.** §2 to §4, §6 and §7 are built: the
arithmetic (`concept_eval`), the split manifest
(`memory::concept_manifest`) and prediction records with scoring.
`HISTORY.md` has the entry ("The concept graph, steps 0 to 5"). No
miner exists and nothing has been scored.

**Addendum, 2026-12-18.** `CONCEPT-POINT-DESIGN.md` is the proposed
text of the next version of this contract: a new forecast and unit
(§1 here, and §8's bullet on per-run episodes), with one drawn point
per unit on every side. Nothing below is edited for it.

Step 5 of `CONCEPT-GRAPH-DESIGN.md` (§13). That design's §8 says what a
test of a concept must be; this document fixes the numbers and the
rules §8 item 4 says are declared in advance, and the details §7.2
left open. It is written before the miner (step 6) exists and before
any outcome has been read for the purpose of scoring a concept. Nobody
changes a number here after a generation's manifest is written; a
change makes a new contract version and applies to the next generation.

**Whose numbers these are.** Every threshold below is the author's
proposal. None is the owner's ruling. The owner may change any of them
before the first manifest is written; nothing waits for that.

Version: 1.

## 1. The unit

One **point** per origin group, as `CONCEPT-CENSUS-DESIGN.md` defines
both: the origin groups of its §5, and the independent scoreable point
of its §7.3 in the version 2 reading of its §10 (no delivery received,
once per origin group, whatever the session's taint). Nothing here
restates those rules; a change to them is a change to the census
contract and makes a new version of this one.

The questions §7.2 of the design left open are settled the way the
census already counts them, so the miner and the census read one
definition:

| Open in the design | Settled as |
|---|---|
| Several failures in one episode | The point is the first settled failed batch. Later failures in the same episode are part of what follows and are never a second point |
| Several failed tools in the point's batch | Not scoreable. Which tool the forecast is about would be the reader's choice |
| The episode ends at the failure | Not scoreable: nothing follows to read |
| A missing result before the point, or in the batch after it | Not scoreable. Unknown is not a failure |
| The next batch does not call the failed tool | Scoreable, outcome 0. The forecast is "the failed tool succeeds in the next batch", and it did not |

The **outcome** `y` of a point is 1 when the next batch calls the
failed tool and one of those calls did not fail, and 0 otherwise.

## 2. The split manifest

Written once per **generation**, before that generation's mining reads
any outcome.

- **The first cut.** Every eligible origin group, with a scoreable
  point or without one, is ordered by its latest session and cut 60 / 20 / 20 by
  count into train, validation and test, earliest to train: the cut of
  `CONCEPT-CENSUS-DESIGN.md` §7.6, which says why the order is by the
  latest session. It is the same population on purpose, so the per-side
  counts the census reports estimate the sides this manifest makes, and
  so a group with no failure in it, which can still support an
  arrangement, has a side. The cut counts groups and the floors of §4
  count scoreable points, so one does not imply the other. The cut
  needs the whole population read: an admitted transcript that is torn
  or too large to read stops it by name, because what ties that session
  to others is in the part unread, and a cut around it could put one
  origin on two sides. A group is on one side whole. A
  tie in the order is broken by the digest of the group's earliest
  session id, so two builds cut alike.
- **What a row is.** One row per session: the side (or, between cuts,
  the pool below), the generation, and the origin group's ordinal
  inside the generation. It is stored as a
  graph record of kind `Artifact::Manifest` whose source is that
  session (`memory::concept_graph`), so the row names the session only
  through the store's salted source digest and forgetting the session
  removes its row. Nothing else names a session.
- **Forgetting after the cut.** A forgotten session's row goes. Its
  group stays on its side with what is left, the cut is not redone, and
  a result already computed over the forgotten session is removed with
  it (the store follows the inputs). A side that falls under a floor of
  §4 because of a forget makes that generation's remaining results
  inconclusive; it is never topped up from another side. The census
  goes on listing a forgotten session, because its transcript is the
  session store's to remove; every later cut, deal and join leaves it
  out, writes no row back for it, and is not stopped by it. A group
  with no session left is gone and takes no place in a cut. A session
  can also leave the population without being forgotten (resumed after
  the cut, it holds two runs and the census stops listing it). It is
  treated the same way: it stops nothing, it takes no row in the next
  generation, and when its group moves in a join its row is removed,
  since a session outside the population is on no side. Scored test
  rows stay as they are in every case.
- **Groups seen after the cut are dealt into two pools on sight, and
  the deal is written down.** A group first seen since the last cut is
  **held** or **shadow**, by the low bit of the digest of the id of the
  session it was first seen in, so about half go to each and no later
  reading can choose. (Nobody chooses it; it is not a secret. The
  digest is a hash of the store's instance id and the session, with no
  key, so anyone holding both can work the pool out.) The pool is
  recorded then, as a manifest row for
  that session with the pool where a side would be, and every later
  session of the group gets a row copying it. Nothing re-derives the
  bit: forgetting the session it came from leaves the group's other
  rows saying what they said, and a group with no row left is gone.
  Held groups are kept unread for the next cut. Shadow groups are the
  only ones the shadow reader of §6 may match. Without the two pools,
  shadow and the next test side would draw on the same new groups, and
  a few concepts in shadow could spend every one of them: the next
  generation would then miss its floor and report "record more" when
  the records had been spent.
- **Groups that join.** A later session can tie two origin groups into
  one (the census's §5 groups are connected components). The joined
  group takes the more-read of the two assignments, in the order train,
  validation, shadow, test, held, and every row of it is rewritten to
  that. A test group joined to anything more-read leaves the test side:
  its points are dropped from that generation's score and counted in
  its report, because a relative of what was learned from is not a
  held-out point. That holds until the generation is scored. A join
  seen after it is frozen does not reopen it: the score is not
  recomputed, since a score recomputed after its outcomes were read is
  no longer a score read once. The same holds for two test groups of a
  scored generation that turn out to be one: the score counted two
  points for one origin group, the rows stay, and the join is reported. The join is recorded, and every concept
  of that generation that matched a point of the joined group carries
  the reading "joined after scoring" (§7) with the count. Such a
  concept keeps its state, because what admits a concept is the shadow
  gate of §6, read on groups the join did not touch; and the joined
  group goes to train at the next cut like the rest.
- **Later generations.** At the next cut, every group the last
  generation used joins train: its train side, its validation side
  (selection read those outcomes), its test side once that generation
  is scored and frozen (its outcomes have been revealed, so it can
  never be a test again), and every shadow group, matched or not. The
  held groups are ordered as above and cut into the new validation and
  test sides, half each, the odd one to validation so the test side is
  never the larger. That makes a later generation's test side
  about a quarter of the groups first seen since the cut before it, so
  its floor of 30 scoreable points needs well over 120 new groups: a
  generation can be inconclusive for want of new work, which is a
  different reading from the want of power §5 describes, and the report
  says which. So every generation is tested on work newer
  than everything it learned from, no outcome decides twice, and
  validation is the size of test at every cut, which is the reason the
  census gives it no floor of its own.
- **Descendants.** A session that received a delivery is not a point
  (§1), so a concept's own descendants are on no side.

Mining reads the train side's outcomes only. The manifest is the only
place a side is decided, and a reader that cannot find a session's row
treats the session as on no side.

## 3. The forecast and the score

For a concept `C` and a point `i`, matched on the prefix that existed
at the point (design §8 item 2):

- **The baseline** `b` is the train side's rate of `y = 1`, smoothed by
  one success and one failure: `(s + 1) / (n + 2)`.
- **The concept's forecast** `f_i` is, where `C` matches the prefix,
  the same smoothed rate among `C`'s matching train points, and `b`
  where it does not match. A concept that abstains differs from the
  baseline by exactly zero.
- **The paired difference** is `d_i = (b - y_i)^2 - (f_i - y_i)^2`: how
  much less wrong the concept was than the baseline at that point.
- **The gain** on a side is the mean of `d_i` over every point of the
  side, matched or not. It is the reduction in mean squared error
  (Brier loss) below the baseline over the same points.

`b` and each concept's forecast are frozen from the train side before
validation is read, and are not re-estimated on validation or test.

**The cost of structure** applies where candidates are compared, on
train folds and on validation, and never on test: 0.002 of gain per
role, per constraint and per nested concept, and never more than 0.01
for one pattern however large. It is a tie-breaker towards the smaller
of two patterns that predict alike: the cap keeps it a quarter of the
smallest gain worth having (§4) at the search bound, where uncapped it
would be 0.026 and would outrank a real difference in gain.

**The prediction record** (design §8 item 3) is written for every point
of a side before any outcome of that side is read: the concept's
version, the point, `f_i` and whether it matched. It is a graph record
of kind `Artifact::Prediction` whose source is the point's session and
whose inputs include the concept's support, so forgetting either
removes it.

**The order is kept by the store, not by the caller.** Each generation
has a state that only moves forward: `cut` when its rows are written,
`predicted` when the first test-side predictions are, `scored` when the
test outcomes are handed in. The state outlives its rows, so a
generation whose every session was forgotten is still a generation that
was cut.

The next cut may follow a `scored` generation, or one still in `cut`.
A generation still in `cut` had no test outcome handed in, so the next
cut marks it `retired` in the same write: it takes no more predictions,
scores, deals or joins. Its train, validation and shadow groups count
as used; its test groups were never read and are split again with the
held groups (§2). A generation in `predicted` has forecasts frozen and
outcomes owed, and must be scored, even void, before the next cut.

- **A concept** is named by a revision of its support and a version; a
  point by its session on its side. A forecast is written once: one
  point per origin group for a version, one baseline for a generation's
  validation and test sides, one matched rate for a version across
  them. An abstention's forecast is the baseline. The first concept
  version to write test predictions does so in one batch, which fixes
  the generation's test points; every later version covers exactly the
  same sessions, in one batch.
- **Scoring** takes every concept carried to test and one list of test
  outcomes for all of them, once. It reads the forecast, the match and
  the baseline from the records, never from the caller. A smaller
  family or a shorter list than the predictions cover is refused. If an
  outcome is handed in for a point some concept has no prediction for,
  the generation is void for every concept (§7), nothing is stored, and
  it is still `scored`: the outcomes were read.
- **The family** is corrected together. A concept with no direction or
  no matches has no p-value of its own and still takes a place in the
  correction (as a p-value of one).
- **The interval's seed** is the first eight bytes of the SHA-256 of
  the generation, the id of the concept's support record and the
  concept's version, and the points are
  resampled in the order of their source digests, so a result can be
  recomputed and does not depend on the order the caller listed them.
- **A result** is a graph record whose inputs are every prediction the
  family's correction read. Forgetting any session whose outcome it
  used removes it, with the rest of that family's results.
- **A result that a later build cannot read** keeps its numbers and
  holds no verdict; nothing is admitted from it.
- **Under a floor after a forget** (§7) is reported when the floor that
  fails is on a side that lost a row to forgetting since the cut. It
  says the order of events and gives the count as it stands; the store
  does not keep what the side held before, so it does not say the side
  had cleared the floor.
- **A test side with nothing left** (every prediction went with a
  forgotten session) is closed with a reading of zero test points and
  no result.
- **A join after scoring** adds a note to each result of that
  generation that read the joined point, with the count; the result and
  its verdict are not rewritten. The note is written once for a result
  and the group that lost its place, however often the join is asked
  for.

## 4. Declared in advance

| What | Value | Why this value |
|---|---|---|
| Floors on the sides | Test: 30 points, with at least 5 of each outcome. Train: 90 points | This contract's own floors, over the unit of §1. They keep the numerals the census declared for its version 1 unit (its §8): how many points a paired test needs (§5) does not depend on a session's taint. The census's restatement of its floors for version 2 is still the census's to make (its §10); if it sets higher ones, the higher binds. Below the floors the generation is not mined |
| Minimum train support | 8 matching train points, and the design's three floor groups (§11) where any support is tainted | Under 8 the smoothed rate is mostly the smoothing |
| Minimum coverage | A concept must match at least a tenth of train points | A cheap filter before anything is scored. Near a base rate of one half the gain threshold already asks for more (0.04 needs about a sixth of points matched even with a perfect forecast); it binds when the base rate is far from one half |
| Held-out matches | 8 matching test points | The same reason as train support, on the side that decides |
| The baseline | `b` of §3 | The design's (§7.2) |
| Smallest gain worth having | 0.04 | What a concept earns by covering a quarter of the points and moving the forecast there by 0.4, or half of them by 0.28. Under it, delivering the concept could not change much of what a run does next |
| Search bounds (step 6) | At most 6 roles and 6 constraints in a pattern, nesting one deep, and at most 200 candidates scored on train per generation | Bounds the number of things tried before validation sees any |
| Selection budget | At most 5 concepts go from validation to test in a generation, chosen by gain on validation net of the cost of structure | The correction below is paid per concept tested |
| How uncertainty is stated | The gain; a 90% percentile bootstrap interval for it over points (10,000 seeded resamples; a draw with replacement is new in `sample.rs`, which has none today, so no second seeded generator exists); and an exact one-sided binomial p-value on the matched points: the chance of at least as many of them going the concept's way as did, were the true rate among them at the midpoint of `b` and the concept's forecast | A matched point's difference is `(b - f)(b + f - 2y)`, so its mean is above zero exactly when the true matched rate is on the concept's side of that midpoint. "No better than the baseline" is then one statement about one binomial rate, and its exact tail is at or under the stated level at every size. A test that flips the signs of the differences is not: their two values differ in size, so equal signs is not a mean of zero, and at a level of 0.05 it passed a concept no better than the baseline one time in ten |
| Correction for several candidates | Holm, over the concepts tested in the generation, at 0.05 for the family | Controls the chance that any admitted concept is noise |
| Shadow rate | §6: the paired difference again over at least 20 shadow matches, at 0.05 divided by its three looks | The same loss the concept was tested on, and the one gate that admits anything gets a stated error rate |

**A concept is Tested** when, on the test side, it has the held-out
matches, its gain is at least 0.04, and its Holm-adjusted p-value is at
most 0.05. It is scored there once.

**It is rejected** for this generation when the upper end of its
interval is below 0.04: it was measured and is not worth having.

**Everything else is inconclusive** (§7), and nothing inconclusive is
admitted.

## 5. What this can and cannot detect

The Tested rule was worked out before any record was read, so what
follows is arithmetic about the contract and not a measurement of the
owner's work. `scripts/concept-eval-power.py` prints it; it reads no
session and no store, and it is exact, with no sampling and no seed.
Each row is a test side at a baseline of 0.5: a concept matches each
point with the stated chance and is right about its own success rate
there. A side counts as found only when it meets **every part** of the
Tested rule of §4: 8 matches, a gain of at least 0.04, and the p-value
at or under the level. "Five tested" is the worst case under Holm, 0.01
for the first.

| Forecast moved by | Chance a point is matched | True gain | Points | Found, one tested | Found, five tested |
|---|---|---|---|---|---|
| 0.4 | a half | 0.080 | 30 | 0.47 | 0.17 |
| 0.4 | a half | 0.080 | 60 | 0.81 | 0.55 |
| 0.4 | a half | 0.080 | 120 | 0.99 | 0.93 |
| 0.4 | a half | 0.080 | 240 | 1.00 | 1.00 |
| 0.4 | a quarter | 0.040 | 30 | 0.12 | 0.01 |
| 0.4 | a quarter | 0.040 | 60 | 0.45 | 0.17 |
| 0.4 | a quarter | 0.040 | 120 | 0.52 | 0.50 |
| 0.4 | a quarter | 0.040 | 240 | 0.51 | 0.51 |
| 0.3 | a half | 0.045 | 30 | 0.24 | 0.08 |
| 0.3 | a half | 0.045 | 60 | 0.48 | 0.21 |
| 0.3 | a half | 0.045 | 120 | 0.63 | 0.54 |
| 0.3 | a half | 0.045 | 240 | 0.68 | 0.68 |
| 0.3 | a quarter | 0.023 | 30 | 0.07 | 0.01 |
| 0.3 | a quarter | 0.023 | 60 | 0.13 | 0.07 |
| 0.3 | a quarter | 0.023 | 120 | 0.06 | 0.06 |
| 0.3 | a quarter | 0.023 | 240 | 0.01 | 0.01 |
| 0.2 | a half | 0.020 | 30 | 0.13 | 0.03 |
| 0.2 | a half | 0.020 | 60 | 0.13 | 0.08 |
| 0.2 | a half | 0.020 | 120 | 0.05 | 0.05 |
| 0.2 | a half | 0.020 | 240 | 0.01 | 0.01 |

Read plainly:

- **A strong concept is found, given enough points.** One that covers
  about half the failures and moves the forecast by 0.4 (twice the
  smallest gain worth having) is found a little under half the time at
  the floor of 30 test points when it is the only one tested, eight
  times in ten at 60, and almost always at 120. As one of five tested
  it is found one time in six at 30.
- **A concept exactly at the smallest gain worth having is found about
  half the time, however much data there is.** The rule asks the
  measured gain to reach 0.04, and a concept whose true gain is 0.04
  measures above it about as often as below. More points do not move
  that; they only stop the p-value from being the part that fails. At
  30 points it is one time in eight, because 8 matches are then scarce
  as well.
- **A concept under the smallest gain worth having is almost never
  admitted, and less often with more data.** That is the rule doing
  what it says: 0.04 is a floor on what is worth delivering, not a
  target the test is tuned to hit.
- **So the first generations will mostly report inconclusive**, and
  that is the contract working. The floor of 30 is where mining becomes
  worth trying, not where it becomes reliable. The selection budget is
  a ceiling: with few points, carrying one or two concepts to test
  keeps more power than carrying five.
- The table is kind to the concept in one way: it assumes the
  forecast frozen on train is exactly right on test. A forecast
  estimated from 8 train matches is not, so real figures are lower.
- The table above is the script's rows in the script's order. The
  script also prints the p-value alone beside the whole rule, and the
  counts §6 quotes.
- **A concept no better than the baseline** (its true matched rate at
  the midpoint) passes the p-value at most 0.05 of the time at every
  number of matches, by construction, and the whole rule less often
  still. The script's test measures that and does not assume it.
- A base rate far from 0.5 changes the table, and not symmetrically.
  The script takes the base rate as its argument, moves the forecast
  towards the end that has room, and leaves out by name a row that
  cannot exist there: at a base rate of 0.75 no concept can match half
  the points and forecast 0.35, because the other half would have to
  succeed more often than always. Of the rows that remain at 0.75, the
  one at the smallest gain worth having (a quarter matched, moved by
  0.4) is found 0.37 of the time at 60 points where at 0.5 it is 0.45.
  The table is printed again for the generation's own `b` with that
  generation's report, from `b` and the test side's size alone (the
  script takes both), before the test side is read.
- The table is about the Tested rule alone. §4's floor of 5 of each
  outcome on the test side is a separate condition the table does
  not apply; far from one half many sides of 30 miss it (about one in
  ten at 0.75), and the reprint says how many.

## 6. The shadow rate

A Tested concept is looked up in live runs and logged, never shown
(design §9). A **shadow match** is one independent point (§1, one per
origin group, from the shadow pool of §2 only) at which the concept
matched; its record, `Artifact::ShadowLog`, is written at the point,
before the next batch exists, and holds the forecast.

The gate is the paired difference of §3 again, over the shadow matches:
the loss the concept was tested on, so a concept that sharpens a
forecast without crossing one half can pass it. (A count of matches
that "went the way the concept called" cannot see that: where the
concept and the baseline call the same outcome, the two counts are the
same count.)

Code admits the concept as Provisional when, over **at least 20 valid
shadow matches**, the mean of `d_i` is above zero and its p-value
(§4's exact test) is at or under **0.05 / 3**. The log is read for this
decision only at 20, 40 and 60 valid matches, and the level is divided
by those three looks, so the chance that a concept no better than the
baseline is admitted at any of them is at most 0.05 (the script prints
the joint chance over the three nested looks for the cases below, and
it is under 0.03 in each). For a concept that forecasts 0.9
against a baseline of one half, that is 19 of 20 matches succeeding, or
35 of 40, or 50 of 60; for one that forecasts 0.35 against 0.75, 15 of
20 not succeeding.

The gate is strict on purpose and it costs something. A concept that
is exactly right at 0.9 against one half passes at one of the three
looks 0.97 of the time; one exactly right at 0.8 passes 0.64 of the
time, and the rest return to Candidate though they predict.

Past 60 valid matches without meeting it, the concept returns to
Candidate and is not looked up again in this version.

A match is **valid** once its session has finished and passes the
census's eligibility checks, and once per origin group, which can only
be settled after the fact. A log row that never becomes valid is kept
and not counted.

This number stands where the owner's verdict would (design ruling 1).
It says the concept predicts. Whether delivering it helps is the paired
on/off trial of design §8 item 9 and step 8, and is not declared here.

## 7. Inconclusive is a result

Each of these is reported by name, with the count that caused it, and
admits nothing:

- a side under its floor (§4), including after a forget;
- fewer than 8 matching points on the test side;
- every matched test point had one outcome and every train match had
  the same one: the concept may be restating a corner where nothing
  else ever happens, and the test cannot tell;
- every matched test point from one tool, where the concept was mined
  across several: the held-out evidence is one task family;
- a gain of at least 0.04 whose adjusted p-value is above 0.05;
- a gain under 0.04 whose interval still reaches 0.04 or above:
  measured, and the side is too small to say. §5 expects this to be the
  commonest reading in early generations, and it is the one that says
  "record more" where a rejection says "not worth having";
- a held-out point joined to a more-read group after the generation
  was scored (§2): the score stands and is marked, with the count of
  such points, and the generation's report names each concept that
  matched one;
- a prediction record missing for a point whose outcome was read: the
  generation is void, not that concept alone, because the order of
  reading is what the test rests on.

## 8. Not in version 1

- **Bind some slots, predict the rest** (design §8 item 6). It needs a
  stated population of candidates per slot, a masking rule and a
  metric; none is declared here, so nothing is scored that way.
- **Same state, same slot** (item 7). Deferred with the design.
- **The benefit test** (item 9). Step 8 declares its own contract
  before its first delivery.
- **Per-run episodes inside a multi-run session.** The unit follows the
  census, whose version 2 leaves this unchanged.
- **Weights among rivals** (design §9). They rank what is carried to
  validation and are computed on train folds only; their update rule is
  step 6's and is bounded by the search bounds above.
