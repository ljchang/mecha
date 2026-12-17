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

- **The cut.** Origin groups that hold a point are ordered by their
  latest session and cut 60 / 20 / 20 by count into train, validation
  and test, earliest to train (`CONCEPT-CENSUS-DESIGN.md` §7.6 says why
  the order is by the latest session). A group is on one side whole. A
  tie in the order is broken by the digest of the group's earliest
  session id, so two builds cut alike.
- **What a row is.** One row per session: the side, the generation, and
  the origin group's ordinal inside the generation. It is stored as a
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
- **Later generations.** A group keeps the side it was first given for
  as long as that side has been *used*: a group mining has read stays
  train, and a group whose outcomes selection has read stays
  validation. A test group moves to train in the next generation, once
  the generation that tested on it is scored and frozen: its outcomes
  have been revealed, so it can never be a test again, and it is the
  newest evidence there is. Groups first seen since the last cut are
  ordered as above and cut into the new validation and test sides, half
  each. So every generation is tested on work newer than everything it
  learned from, and no outcome is scored on twice.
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
role, per constraint and per nested concept. It is a tie-breaker
towards the smaller of two patterns that predict alike, an order of
magnitude under the smallest gain worth having (§4).

**The prediction record** (design §8 item 3) is written for every point
of a side before any outcome of that side is read: the concept's
version, the point, `f_i` and whether it matched. It is a graph record
of kind `Artifact::Prediction` whose source is the point's session and
whose inputs include the concept's support, so forgetting either
removes it.

## 4. Declared in advance

| What | Value | Why this value |
|---|---|---|
| Floors on the sides | Test: 30 points, with at least 5 of each outcome. Train: 90 points | The census's floors (its §8). Below them the generation is not mined |
| Minimum train support | 8 matching train points, and the design's three floor groups (§11) where any support is tainted | Under 8 the smoothed rate is mostly the smoothing |
| Minimum coverage | A concept must match at least a tenth of train points | A pattern for one case in fifty cannot be tested on a fifth of the data |
| Held-out matches | 8 matching test points | The same reason as train support, on the side that decides |
| The baseline | `b` of §3 | The design's (§7.2) |
| Smallest gain worth having | 0.04 | What a concept earns by covering a quarter of the points and moving the forecast there by 0.4, or half of them by 0.28. Under it, delivering the concept could not change much of what a run does next |
| Search bounds (step 6) | At most 6 roles and 6 constraints in a pattern, nesting one deep, and at most 200 candidates scored on train per generation | Bounds the number of things tried before validation sees any |
| Selection budget | At most 5 concepts go from validation to test in a generation, chosen by gain on validation net of the cost of structure | The correction below is paid per concept tested |
| How uncertainty is stated | The gain, a 90% percentile bootstrap interval over points (10,000 seeded resamples, `sample.rs`), and a one-sided sign-flip permutation p-value on the matched points' `d_i`: every sign assignment when 20 or fewer matched, 10,000 seeded draws otherwise | The differences are paired and far from normal: most are zero and the rest take two values per concept. The sign-flip test assumes only that, were the concept no better than the baseline, each difference would be as likely negative as positive |
| Correction for several candidates | Holm, over the concepts tested in the generation, at 0.05 for the family | Controls the chance that any admitted concept is noise |
| Shadow rate | §6 | |

**A concept is Tested** when, on the test side, it has the held-out
matches, its gain is at least 0.04, and its Holm-adjusted p-value is at
most 0.05. It is scored there once.

**It is rejected** for this generation when the upper end of its
interval is below 0.04: it was measured and is not worth having.

**Everything else is inconclusive** (§7), and nothing inconclusive is
admitted.

## 5. What this can and cannot detect

The test was simulated before any record was read, so what follows is
arithmetic about the contract and not a measurement of the owner's
work. Each row is 4,000 simulated test sides: a baseline of 0.5, a
concept that matches the stated share of points and is right about its
own success rate there, the sign-flip test of §4 with 2,000 draws.
"Five tested" is the worst case under Holm, 0.01 for the first.

| Forecast moved by | Share of points matched | Gain | Points | Power, one tested | Power, five tested |
|---|---|---|---|---|---|
| 0.4 | half | 0.080 | 30 | 0.71 | 0.49 |
| 0.4 | half | 0.080 | 60 | 0.91 | 0.75 |
| 0.4 | half | 0.080 | 120 | 1.00 | 0.97 |
| 0.4 | a quarter | 0.040 | 30 | 0.49 | 0.26 |
| 0.4 | a quarter | 0.040 | 60 | 0.71 | 0.50 |
| 0.4 | a quarter | 0.040 | 120 | 0.91 | 0.75 |
| 0.3 | half | 0.045 | 30 | 0.44 | 0.26 |
| 0.3 | half | 0.045 | 60 | 0.60 | 0.37 |
| 0.3 | half | 0.045 | 120 | 0.85 | 0.66 |
| 0.3 | a quarter | 0.023 | 120 | 0.62 | 0.37 |
| 0.2 | half | 0.020 | 120 | 0.50 | 0.24 |

Read plainly:

- **At the census's floor of 30 test points, only a strong concept is
  likely to be found**: one that covers about half the failures and
  moves the forecast by 0.4, and then about seven times in ten if it is
  the only one tested. A concept at the smallest gain worth having is
  found about half the time or less.
- **At 120 test points** a concept at the smallest gain worth having is
  found about nine times in ten when tested alone.
- **So the first generations will mostly report inconclusive**, and
  that is the contract working. The floor of 30 is where mining becomes
  worth trying, not where it becomes reliable. The selection budget is
  a ceiling: with few points, carrying one or two concepts to test
  keeps more power than carrying five.
- The simulation is kind to the concept in one way: it assumes the
  forecast frozen on train is exactly right on test. A forecast
  estimated from 8 train matches is not, so real power is lower.
- A base rate far from 0.5 changes the table. It is recomputed for the
  generation's own `b` and printed with that generation's report, from
  `b` and the side sizes alone, before the test side is read.

## 6. The shadow rate

A Tested concept is looked up in live runs and logged, never shown
(design §9). A **shadow match** is one independent point (§1, one per
origin group, none of them in the generation's manifest) at which the
concept matched; its record, `Artifact::ShadowLog`, is written at the
point, before the next batch exists. The match **lined up** when the
outcome was the one the concept called more likely: `y = 1` where its
forecast was above one half, `y = 0` where below. A forecast of exactly
one half never lines up.

Code admits the concept as Provisional when, over **at least 20 shadow
matches**, the one-sided 95% Wilson lower bound on the share that lined
up is above the share of those same matches on which the baseline's
more likely outcome happened. At 20 matches and a baseline that is
right half the time, that is 14 lined up; right six times in ten, 16.

Past 60 shadow matches without meeting it, the concept returns to
Candidate and is not looked up again in this version. The log is read
for this decision only when a count is reached (20, 40, 60), not after
every match, so the rate is tested three times and not sixty.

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
