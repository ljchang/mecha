# Concept evaluation: the contract, frozen before mining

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

- **The cut.** Every eligible origin group, with a scoreable point or
  without one, is ordered by its latest session and cut 60 / 20 / 20 by
  count into train, validation and test, earliest to train: the cut of
  `CONCEPT-CENSUS-DESIGN.md` §7.6, which says why the order is by the
  latest session. It is the same population on purpose, so the per-side
  counts the census reports estimate the sides this manifest makes, and
  so a group with no failure in it, which can still support an
  arrangement, has a side. The cut counts groups and the floors of §4
  count scoreable points, so one does not imply the other. A group is on one side whole. A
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
  inconclusive; it is never topped up from another side.
- **Groups seen after the cut are dealt into two pools on sight, and
  the deal is written down.** A group first seen since the last cut is
  **held** or **shadow**, by the low bit of the digest of the id of the
  session it was first seen in, so about half go to each and no later
  reading can choose. The pool is recorded then, as a manifest row for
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
  held-out point.
- **Later generations.** At the next cut, every group the last
  generation used joins train: its train side, its validation side
  (selection read those outcomes), its test side once that generation
  is scored and frozen (its outcomes have been revealed, so it can
  never be a test again), and every shadow group, matched or not. The
  held groups are ordered as above and cut into the new validation and
  test sides, half each. That makes a later generation's test side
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
| How uncertainty is stated | The gain, a 90% percentile bootstrap interval over points (10,000 seeded resamples; a draw with replacement and a seeded sign draw are new in `sample.rs`, which has neither today, so no second seeded generator exists), and a one-sided sign-flip permutation p-value on the matched points' `d_i`: every sign assignment when 20 or fewer matched, 10,000 seeded draws otherwise | The differences are paired and far from normal: most are zero and the rest take two values per concept. The sign-flip test assumes only that, were the concept no better than the baseline, each difference would be as likely negative as positive |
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

The Tested rule was simulated before any record was read, so what
follows is arithmetic about the contract and not a measurement of the
owner's work. `scripts/concept-eval-power.py` prints it; it reads no
session and no store. Each row is 2,000 simulated test sides at a
baseline of 0.5: a concept matches each point with the stated chance
and is right about its own success rate there. A side counts as found
only when it meets **every part** of the Tested rule of §4: 8 matches,
a gain of at least 0.04, and the sign-flip p-value (10,000 draws, where
§4 enumerates under 21 matches) at or under the level. "Five tested" is
the worst case under Holm, 0.01 for the first.

| Forecast moved by | Chance a point is matched | True gain | Points | Found, one tested | Found, five tested |
|---|---|---|---|---|---|
| 0.4 | a half | 0.080 | 30 | 0.71 | 0.51 |
| 0.4 | a half | 0.080 | 60 | 0.91 | 0.75 |
| 0.4 | a half | 0.080 | 120 | 0.99 | 0.97 |
| 0.4 | a half | 0.080 | 240 | 1.00 | 1.00 |
| 0.4 | a quarter | 0.040 | 30 | 0.25 | 0.18 |
| 0.4 | a quarter | 0.040 | 60 | 0.52 | 0.46 |
| 0.4 | a quarter | 0.040 | 120 | 0.54 | 0.54 |
| 0.4 | a quarter | 0.040 | 240 | 0.53 | 0.53 |
| 0.3 | a half | 0.045 | 30 | 0.44 | 0.25 |
| 0.3 | a half | 0.045 | 60 | 0.59 | 0.37 |
| 0.3 | a half | 0.045 | 120 | 0.62 | 0.61 |
| 0.3 | a half | 0.045 | 240 | 0.69 | 0.69 |
| 0.3 | a quarter | 0.023 | 30 | 0.16 | 0.09 |
| 0.3 | a quarter | 0.023 | 60 | 0.13 | 0.12 |
| 0.3 | a quarter | 0.023 | 120 | 0.06 | 0.06 |
| 0.3 | a quarter | 0.023 | 240 | 0.01 | 0.01 |
| 0.2 | a half | 0.020 | 30 | 0.16 | 0.07 |
| 0.2 | a half | 0.020 | 60 | 0.13 | 0.12 |
| 0.2 | a half | 0.020 | 120 | 0.05 | 0.05 |
| 0.2 | a half | 0.020 | 240 | 0.01 | 0.01 |

Read plainly:

- **A strong concept is found.** One that covers about half the
  failures and moves the forecast by 0.4 (twice the smallest gain worth
  having) is found seven times in ten at the floor of 30 test points
  when it is the only one tested, nine in ten at 60, and almost always
  at 120.
- **A concept exactly at the smallest gain worth having is found about
  half the time, however much data there is.** The rule asks the
  measured gain to reach 0.04, and a concept whose true gain is 0.04
  measures above it about as often as below. More points do not move
  that; they only stop the p-value from being the part that fails. At
  30 points it is a quarter of the time, because 8 matches are then
  scarce as well.
- **A concept under the smallest gain worth having is almost never
  admitted, and less often with more data.** That is the rule doing
  what it says: 0.04 is a floor on what is worth delivering, not a
  target the test is tuned to hit.
- **So the first generations will mostly report inconclusive**, and
  that is the contract working. The floor of 30 is where mining becomes
  worth trying, not where it becomes reliable. The selection budget is
  a ceiling: with few points, carrying one or two concepts to test
  keeps more power than carrying five.
- The simulation is kind to the concept in one way: it assumes the
  forecast frozen on train is exactly right on test. A forecast
  estimated from 8 train matches is not, so real figures are lower.
- The table above is the script's rows in the script's order. The
  script also prints the p-value alone beside the whole rule.
- A base rate far from 0.5 changes the table, and not symmetrically.
  The script takes the base rate as its argument, moves the forecast
  towards the end that has room, and leaves out by name a row that
  cannot exist there: at a base rate of 0.75 no concept can match half
  the points and forecast 0.35, because the other half would have to
  succeed more often than always. Of the rows that remain at 0.75, the
  one at the smallest gain worth having (a quarter matched, moved by
  0.4) is found 0.17 of the time at 30 points where at 0.5 it is 0.25.
  The table is printed again for the generation's own `b` with that
  generation's report, from `b` and the side sizes alone, before the
  test side is read.
- The table is about the Tested rule alone. §4's floor of 5 of each
  outcome on the test side is a separate condition the simulation does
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
shadow matches**, the mean of `d_i` is above zero and its one-sided
sign-flip p-value (§4's test) is at or under **0.05 / 3**. The log is
read for this decision only at 20, 40 and 60 valid matches, and the
level is divided by those three looks, so the chance that a concept no
better than the baseline is admitted at any of them is at most 0.05.
For a concept that forecasts 0.9 against a baseline of one half, that
is 18 of 20 matches succeeding, or 34 of 40, or 49 of 60; for one that
forecasts 0.35 against 0.75, 15 of 20 not succeeding.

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
