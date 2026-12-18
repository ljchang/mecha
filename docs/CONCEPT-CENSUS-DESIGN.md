# The concept census: what it may count, frozen before it reads

**Addendum, 2026-12-17.** Version 1 is built (`mecha sessions census`,
`census::count`) and has been run; `HISTORY.md` has the entry ("The
concept graph, steps 0 to 5"), and §10 below says what the run changed.

**Addendum, 2026-12-18.** `CONCEPT-POINT-DESIGN.md` is the proposed
text of the next version of this contract: the run as the episode
(§3 check 5 and §10's fourth row here), a forecast at every batch
boundary, and a scheduled firing as its own unit (§5 here). Nothing
below is edited for it.

2026-12-15. Step 2 of `CONCEPT-GRAPH-DESIGN.md` §13. Version 1 of the
census contract.

**Written before any session record was read.** Every claim below about
what a session file holds comes from the code that writes and reads it,
named by symbol; none comes from a transcript. The census (step 3) is
then built to this text, and a change to it after the first run is a new
version with the old report kept beside the new one.

The census answers one question: is there enough repeated, clean,
independently grouped work in the recorded sessions to mine, or does the
plan change to "record more first" (§8 below). It is a count. It copies
no content, names no session, and writes nothing to the home.

## 1. What the census is allowed to do

| It | Rule |
|---|---|
| Reads | Session files in `Session::default_dir()`, through `Session::list_counting`, and the marks ledger it applies; the tool surfaces a session cites (`surface::SurfaceStore::load`); for eligibility (checks 7 and 11) and grouping, the question store, the run markers and the trigger ledger; for outcome joins, the outbox, the expectation verdicts and the closure ledger |
| Never reads | Persona chats (`persona::Store::sessions_dir`, a different directory), any home but the one it is run in (run inside an experiment's trial home it counts that home's sessions, §2, and no other's), the memory store, the knowledge graph, mail, anything over a network |
| Asks | No model and no server |
| Writes | A report to standard output, and the same as JSON on request. Nothing under the mecha home, no ledger, no cache. That rules out the stores' ordinary doors: `SurfaceStore::open`, `OutboxStore::open` and the closure and trigger stores' `open` each create their directory and set its mode. The census reads every store at its default path without opening it that way, and a test holds the home's paths and modes equal before and after a count |
| Puts in the report | Counts, and values from closed vocabularies in the code (`SessionKind`, `StopCause`, `concepts::Kind`, the exclusion reasons of §3). **Never** a session id, a title, a workspace path, a tool or server name, an argument, a result, a digest of any of those, or a pattern key |
| Holds in memory | One transcript at a time, plus per-session rows of counts and the grouping keys of §5, dropped at exit |
| Bounds | A transcript over 32 MiB is excluded, not truncated. The bound is the value of `memory_session::authority::SOURCE_MAX`, restated in the census because that module is behind a build feature. A store that is there and cannot be read is reported by name and the measures that needed it print as unknown, never zero. A store nothing has written yet is empty, as `RunMarkers::live_names` reads a missing marker directory. A torn row inside a readable audit trail (the outbox, the verdict, closure and trigger ledgers) is passed over and counted, as those stores' own readers do, so one bad line cannot cost the reading: the count is printed beside the join it shortens, and for the trigger ledger beside the independence counts, since a row passed over may have been a carry edge. A marker or a question that cannot be read is never passed over (check 11, check 7) |

Step 4 (forgetting) comes before anything that names a session is
written. The census names none, so it may run before step 4.

## 2. The population

Listed by `Session::list_counting`, which applies the owner's marks
(`Marks::apply`) and lists `.jsonl` only, so a transcript being forgotten
(`.jsonl.forgetting`) is never read. Then `runlog::Scan::default().admits`:
no `Test`, no `Driven`, and `Experiment` only inside an experiment home.

Reported for the whole store, before any eligibility rule:

- files listed; files with no readable header; hidden for each of the
  three marks (`Scan::hides_test`, `hides_experiment`, `hides_driven`,
  each asked only after `admits` has refused the session, as their own
  documentation requires);
- admitted sessions by `SessionKind`, with `None` (a row from before the
  field, or a kind this build cannot name) as its own row.

## 3. Eligibility: one completed single-run session

The design's unit (§5.4, ruling 5). No function in the tree decides "is
this run closed", "is coverage complete" or "is work still owed", so each
is defined here from records that exist.

A session is **eligible** when every check passes. Checks run in this
order and a session is counted under the **first** one it fails, so the
funnel's rows are disjoint and sum to the admitted population.

| # | Reason code | The check | Read from |
|---|---|---|---|
| 1 | `too_large` | The file is at most 32 MiB | File length |
| 2 | `torn` | The file ends in a newline, has no empty line, and every line deserialises as a `session::Record` with no leniency and no duplicate key. A record kind this build cannot name fails here: the opposite of the usual rule that an unknown value degrades and never fails a record, on purpose, because a census that skipped what it could not read would count around it (§8, the build that wrote the records). For the records whose content the census rebuilds (`Message`, `Extend`, `LateResult`), nothing read may be dropped: every key and value on the line must survive re-encoding. A field the line lacks and the current type defaults is not a loss: a row written before a later field existed is an old row, not a torn one. Nor is a field the line has, holding nothing (`false`, `null`, empty), that the encoder now leaves out: that row predates the field being skipped when empty. An unknown field holding nothing passes by the same rule, and carries nothing. Other records need only deserialise | More forgiving than `memory_session::recording::records`, which requires exact re-encoding of every record and would fail an old row; the census has its own comparison, restated in the census because that module is behind a build feature; not `Session::parse`, which skips bad lines |
| 3 | `kind_unknown` | `SessionMeta::kind` is recorded | Header |
| 4 | `no_outcome` | At least one `Record::Outcome` | A run the provider failed, or a killed process, leaves none (`Session::record_outcome`) |
| 5 | `several_runs` | Exactly one `Record::Outcome`, **and** exactly one user message that opens a run: the first message is a user message holding no `Block::ToolResult`, and no later user message without one carries words of the owner's (`agent::owner_text` is non-empty). A steer folds into the message carrying tool results, so it is no second opening; neither is the harness's own user-voice text after a turn that made no calls, which `agent::append_user_text` pushes as a message of its own. Harness text that `owner_text` cannot tell from the owner's still excludes the session: the error is toward leaving a session out | Messages in file order |
| 6 | `rewritten` | No `Record::Rewrite` and no `Record::GoalContextClear` | Either means the messages on file are not the conversation the run had: a rewrite replaced history (compaction, a rollback), a clear dropped it. Version 1 rebuilds neither. Counted, so the cost of leaving these out is known |
| 7 | `parked` | The outcome's `stop_cause` is not `StopCause::Parked`, and no `questions::Question` naming this session `is_open()` | Outcome; question store, read strictly. `QuestionStore::items` skips an entry it cannot read, and a skipped question may be the one naming this session, so the rule is `QuestionStore::items_counting`'s: any entry skipped, a failing directory entry included, **stops the census**, as a marker does. The census walks the directory itself, to the same rule, only because it opens no store through a door that may create it. A question, marker or draft file that went away between the listing and the open is gone, not unreadable: it names nothing any more |
| 8 | `owed` | No tool result still beginning `imagegen::BEING_MADE` without a `Record::LateResult` for it, and no `Record::PendingNote` after the outcome (`Transcript::pending_notes`) | Records |
| 9 | `uncovered` | A `Record::Taint` checkpoint covers the last message: `TaintTimeline::covering(last)` is `Some` | Unknown provenance is never clean, and a session with unknown provenance cannot be placed in §7.5 |
| 10 | `untimed` | The outcome's `RunStats::ended_at` is recorded. Outcomes written before the field have none, and without it the quiet period of check 12 cannot be asked. Its own row because "an old row has no end time" and "a run is in flight" are opposite findings | Outcome |
| 11 | `live` | No live run marker names the session, asked through the readers that cannot hide a store they could not read: `RunMarkers::live_names` with `peek_checked` for task runs and `LiveNames::unreadable` of zero, and stricter than it in one way: `live_names` drops a directory entry that fails to enumerate, and the census's own walk stops on one; `trigger`'s `live_writer_checked`. Not `RunMarkers::live_writer_of`, which answers "no writer" for a marker directory it failed to read | Asked before the read and again after. Two different outcomes: a readable store that names this session excludes the session; a marker or marker directory that cannot be read **stops the census**, because any session might be the one it names |
| 12 | `quiet_period` | The outcome's `RunStats::ended_at` is at least 24 hours before the census started | Interactive surfaces write no marker, which is why the quiet period exists. Apart from `live`: "finished three hours ago" asks for waiting, "a run is in flight" does not |
| 13 | `grew_while_read` | The file's length is the same after the row is computed as before it was read | A concurrency fault, not a fact about the run |

Deliberately **not** exclusions, each reported as a column over eligible
sessions instead:

- the stop cause, by `StopCause`, with unrecorded as its own row. A
  stopped or interrupted run is closed; whether it is a usable outcome is
  §7.4's question;
- `Record::Extend` (harness text appended to a message);
- `Record::LateResult` and `Record::LateFailure` present;
- `Record::Program` present (code mode). Version 1 walks top-level calls
  only;
- compactions counted in `RunStats` without a rewrite record.

Expected, and stated now so it is not read as a finding later: the Slack
connector appears to write no taint checkpoint, and its
`Connector::session_for` opens a session per run and writes the thread's
whole conversation into it first. So a thread's first run should land in
`uncovered`, its later runs in `several_runs` (the earlier owner turns
are in the file, and check 5 comes before check 9), and a run that
errored in `no_outcome`, because the connector records an outcome only
for a run that returned one. Multi-turn chats land in `several_runs` by
design; the unit widens later (§5.4 of the design).

## 4. What each eligible session can show

Reported as counts of eligible sessions.

| Column | True when |
|---|---|
| Has call records | Any per-call execution record is present. Zero until design step 1 is deployed; the reader for it is one function behind a version check |
| Effects known | Always "unknown" in version 1 (design §4: not recoverable for past runs) |
| Surface cited | `RunConfig::tools_hash` is recorded |
| Shapes known | That hash loads from `SurfaceStore`. Absent is not empty: without it a tool's input shape (`concepts::ToolShape::of`) is unknown and the session cannot support an arrangement. `SurfaceStore::load` answers nothing for a blob that is absent, unreadable or torn alike, so this column cannot say which; the gap between it and "surface cited" is the size of the unknown, and §7.2's counts are read against it |
| Result origin recorded | Every tool result has an entry in `Message::tool_provenance`. A missing entry reads as outside content, as `tool::pattern::calls` does |

## 5. Grouping: what counts as one origin

Independence is by origin (design §9). No session records that it is a
retry, fork or replay of another, so origin is assembled from the keys
that are recorded. Two eligible sessions are in the same **origin group**
when any key below matches; groups are the connected components.

| Key | Source | Covers |
|---|---|---|
| Goal reference | The last `Record::GoalAnchor`, else `RunConfig::rules_goal`, when its kind is task, trigger or request | Re-delegations of one board task; every firing of one scheduled prompt; a re-triage. Charter, project and setpoint references are too broad to be an origin and are ignored |
| Trigger hand-over | `trigger::RunRecord::carried_from` | A run handed another session's final answer |
| Thread | For a `Slack` session, the header title, which is the thread's key. For a `Mail` session, the handle at the end of the title: the title is the drafting verb and then the handle (`reply <handle>`), and the handle is the thread | Several drafts or replies on one thread; a reply and a forward of one mail |
| Opening prompt | SHA-256 of `agent::owner_text` of the first user message, whitespace collapsed, compared in memory and never written. The owner's words only: the harness folds its own text into that message (the date reference, the situation brief, a delivery), and hashing the whole message would split one request into a group per day. A message with no owner text (one the harness composed) has no prompt key | The same request asked twice by any surface |
| Delivery | Any user message holding text that `agent::is_recall_delivery` recognises (private today; step 3 exposes it), or that carries `mailbox::DELIVERY_STEM`: another agent's message is another session's content too | Handled differently: see below |

A session that **received a delivery** from an earlier run is not
independent of whatever was delivered, and the record does not say which
sessions those were. It is counted, shown in its own column, and
**excluded from every independence count** in §7. Unknown is never
independent.

Known under-grouping, accepted for version 1: a harness-composed opening
with no goal reference, thread or hand-over has no key at all and stands
alone; the same task asked again
in different words through a surface with no goal reference (chat, the
web page, voice) forms two groups. Tool results quoting an earlier
session are not traced. Both make the independence counts an upper bound,
and the report says so beside them.

Reported: the number of origin groups, and how many hold 1, 2, 3–5 and
more than 5 sessions.

## 6. Definitions the measures share

- **Staged call.** A result beginning `agent::STAGED_STEM` (`Drafted, not
  sent:`; the constant is added with the census so the notice and its
  reader cannot drift apart) is the outbox's notice, not a tool's answer: nothing ran. It is neither a
  finished call nor a success, and it is handed to `pattern::extract`
  as a refused call so no arrangement role binds to a draft.
- **Finished call.** A `Block::ToolUse` paired with its `Block::ToolResult`
  by id, in result order, **whatever the tool and whether or not its
  shape is known**. The census does this pairing itself for §7.1, §7.3
  and §7.4. Only §7.2 goes through `tool::pattern::calls`, which also
  drops every call to a tool with no known shape; using it for the
  other measures would turn a session whose shapes cannot be loaded
  into one that made no calls. (`tool::pattern` is design step 0; it reproduces the extractor in
  `tool::concepts` on every fixture.) Both pairings leave out
  results that begin `Blocked by` or `Denied by the user`, which the
  harness wrote and no tool did. The census also leaves out every call
  in an assistant message marked `Message::harness`: a declared plan
  check is the harness's own call, recorded as a real tool use with a
  real result. It is verification, never the run's work, so it is no
  finished call, opens no batch and can be no prediction point, and it
  is handed to the extractor as refused, as a staged call is. The
  refusal set is keyed on a call's name and input, so a call of the
  model's own with the same name and input is dropped from §7.2 with
  it: a limit `tool::episodes` has too. A call to one of the harness's
  memory tools (`tool::episodes::MEMORY_TOOLS`) is left out the same way,
  though not handed on as refused: it is the harness's memory and never
  an episode's subject. `tool::episodes::calls` drops those names;
  `tool::pattern::calls` and `tool::concepts::calls` do not, and are
  kept from them today only because every memory tool is an unprefixed
  built-in that §7.2's server-named filter never passes. The miner
  (design step 6) owes the same filter in its own pairing before that
  narrowing is lifted, so that it and the census agree on what a call
  is. The live
  refusal trace (`tool::episodes::refused_by_harness`) does not exist for
  a past run, so the census rebuilds what it can of it from the notices
  above. **What it cannot rebuild:** only the approver's, policy's and
  hooks' refusals carry a prefix. The trifecta interlock, the leak
  guard, the planning-phase gate, a withheld or unknown tool, malformed
  arguments and a failed staging each write a plain failed result with
  no stem of their own, and the census reads those as a tool failing.
  A point built on one asks whether the model got round a gate, which
  usually refuses again, so such points lower the base rate and raise
  the scoreable count. The census cannot tell them apart from the
  transcript; it can say where they may be. The outcome's
  `RunStats::tool_denied`, `malformed_tool_args` and `blocked_sends`
  count them per run, so §7.3 reports how many scoreable points sit in
  a run where any is above zero (an outcome older than a counter reads
  zero, so this is a floor). The per-call record of design step 1 names
  each call's disposition and replaces this with an exact filter.
- **Batch.** The tool uses of one assistant message. A batch is
  **settled** when every one of them has a result.
- **Service.** For a tool whose name contains `__`, the text before the
  first `__` (how `mcp.rs` names a server's tools). Any other tool is in
  one bucket, "built in or unprefixed": a server registered with
  `prefix_tools = false` is indistinguishable from a built-in in the
  record. Service names are compared in memory and never reported.
- **Clean.** `learning::classify_origin(covering(last))` is
  `Origin::Clean`: a checkpoint covers the last message and its
  `untrusted` bit is off.

## 7. The measures

### 7.1 Calls

Over eligible sessions: how many have 0, 1–2, 3–9, and 10 or more
finished calls; how many touch 0, 1, 2, and 3 or more services; how many
have any failed call.

### 7.2 Arrangements

Uses the pattern language's extractor. For each eligible session
with shapes known, `tool::pattern::extract` over its server-named tools,
with the refusal set of §6: the session's staged calls and the calls the
harness issued itself.

A **server-named tool** is one named `<server>__<tool>`. That is narrower
than what the live extractor uses, which asks each tool whether a server
provides it (`Tool::provided_by_a_server`): a server configured to keep
its tools' raw names has no such name, and a recorded surface holds
names, descriptions and schemas and no server flag. So a session whose
surface names no tool that way was not asked, and is counted under
"could not be asked", never under "neither"; the report gives how many
surfaces could be asked beside how many were readable; and every
arrangement count is a lower bound on what the miner would see.
Recording the flag on the surface would close this for sessions
recorded afterwards. Version 1 does not.

- Sessions showing `Kind::Bracket`, `Kind::Linked`, neither; and sessions
  that could not be asked (shapes unknown).
- Arrangements grouped by `concepts::Pattern::key()`. Reported as a
  distribution only: how many distinct keys; how many are supported by
  1, 2, 3–5, more than 5 **origin groups**; and how many are supported
  by origin groups whose service sets differ ("repeated across
  services", the design's phrase).
- The same three lines again counting clean sessions only.

### 7.3 Prediction points

The design's first forecast (§7.2): at the first settled failed batch,
does the failed tool succeed in the next batch. The design leaves
several details open before the miner; the census does not settle them,
it counts each case so they can be settled with numbers.

For each eligible session, the **point** is the first settled batch
holding a finished call with `is_error`.

| Count | Meaning |
|---|---|
| Sessions with a point | |
| Terminal | The point is the last batch: nothing follows to score |
| Unsettled first | An earlier batch was missing a result |
| Unsettled next | The batch after the point is missing a result: whether the retry worked is unknown, and unknown is not a failure |
| Several failed tools | The point's batch has failures of more than one tool |
| Scoreable | A point with a settled next batch and exactly one failed tool |
| Scoreable in a run with refusals | Scoreable, and the run's outcome counts a harness refusal (§6): the point may be a gate refusing and not a tool failing. A caution on the base rate, not a correction to it |
| Retried | Scoreable, and the next batch calls the failed tool |
| Succeeded | Retried, and one of those calls did not fail |

The **base rate** is succeeded over scoreable, printed only when
scoreable is not zero. All nine lines are given three times: all
eligible sessions; clean only; and **independent**: clean, not a
session that received a delivery, and counted once per origin group
(the group's earliest clean session whose point is scoreable, or failing
that its earliest with any point; chosen on there being a next batch to
read and never on how the retry went, so no group with something to
score is lost to an earlier session that stopped at its failure). The third is the unit
every threshold in §8 uses. Because it prefers a scoreable point, its
terminal, unsettled and several-tools rows run lower than the other two
units' and are not to be compared across them.

### 7.4 Usable outcomes

How many eligible sessions have at least one outcome that code can join
without reading prose, by kind, and how many have any.

| Outcome | Join |
|---|---|
| The run's own ending | `RunStats::stop_cause` recorded |
| The owner's act on a staged draft | `outbox::OutboxItem` resolved, with `session_id` and `call_id` both present and matching |
| A step or criterion check | `Message::planning` feedback present in the session |
| An expectation's verdict | An `expectation::Verdict` with this `session_id` |
| A task closure | A `closure::Transition` whose `sessions` names it |

Old rows lack the joining fields; those are counted as "unjoinable" per
store, apart from "none".

### 7.5 Clean support

Eligible sessions by recorded taint: clean, untrusted; and beside each
the `private` bit. (Unknown is already out at check 9.)

### 7.6 Held-out support

The real split manifest is step 5 and is not written here. The cut is by
time on purpose: a concept mined on earlier work is tested on later
work, which is the claim delivery makes. It is a harder and different test from a seeded uniform
draw (`sample.rs`): the newest fifth is where new tools and a changed
harness live. Step 5's manifest is cut the same way, so the census
estimates the sides the miner will actually get. To estimate
what it would hold, origin groups are ordered by their **latest** session
and cut 60 / 20 / 20 by count into train, validation and test, in
memory. Reported per side: origin groups; independent scoreable points
(§7.3's third unit, so at most one per group); succeeded among them; and, for
arrangements, how many keys have clean support on the train side **and**
the test side.

Ordering by the latest session is what keeps later work out of
training: every firing of one scheduled prompt is one group (§5), and
ordered by its first firing a trigger that has run for months would
carry sessions newer than the whole test side into train. No group
straddles the cut under either order. What is still not guaranteed is
the other direction: a group on the test side may hold sessions older
than some of training's. That leaks nothing forward; it only means the
test side is "groups that were still active latest", not "sessions
after a date".

## 8. What the answer means, declared in advance

These thresholds are the author's proposal, fixed before the count is
seen. The owner may change them before the first run; nobody changes
them after.

| Reading | Condition |
|---|---|
| **Enough to build the miner** | Counting independent scoreable points (§7.3), which are at most one per origin group: at least 30 on the test side, with at least 5 succeeded and at least 5 not; and at least 90 on the train side. Two floors set on their own: the cut is by group count and the floors count points, so one does not imply the other, least of all when the newest fifth yields points at a different rate |
| **Thin: record more first** | Anything less. The report then also gives the monthly rate of new independent scoreable points over the last three complete calendar months in UTC (the zone `RunStats::ended_at` is written in), each origin group dated by the end of the session that supplies its point, so "how long until enough" has an estimate |
| **Inconclusive** | More than a tenth of the `.jsonl` files found (those listed plus those with no readable header) have no readable header; or more than a tenth of admitted sessions are `torn` (tornness is only asked of admitted sessions, so it has its own denominator; those over the size bound are never asked, so the share is if anything understated); or a store an outcome join needs could not be read. Nothing is concluded either way |

**What "enough" licenses.** Building the miner, and nothing about what
it will find. Thirty held-out points estimate the base rate itself only
to within about 18 points either side. That is not the interval a
concept is tested against: the design's score (§7.2) is a paired
comparison over the same points, where a pattern that abstains differs
from the base rate by exactly zero, so what it can resolve depends on
how many points a pattern matches and how right it is there. Declaring
the smallest effect worth having is step 5's job (design §8 item 4),
and it is to be written as a power calculation on those paired
differences, with the match rate as its own parameter and the
correction for several candidates applied. The bar here is set where
mining becomes worth trying; a miner that then finds nothing it can
tell from noise reports inconclusive, which is a result.

**Validation has no floor of its own.** It is cut to the same size as
the test side, so the test floor implies about as many points there;
the report prints its count, and step 5 declares the selection budget
against it.

**Deliveries are recognised in every build.** `agent::is_recall_delivery`
matches the memory store's two delivery stems only under the
`memory-prototype` feature, and a census that could not see them would
count the sessions that got them as independent. So the
census change moves the two stems outside the feature (to
`tool::transcripts`, under names of their own since that module has a
`DELIVERY_STEM` already, re-exported by the memory store that writes them;
today they sit in `memory_session::recall`, under it) and drops the
feature gate in `is_recall_delivery` itself, so every reader of
`agent::owner_text` sees them in every build. Nothing is restated.

**The census must be the build that wrote the records.** Check 2 counts
a record kind this build cannot name as `torn`, so an older binary
reading newer sessions fails toward inconclusive. Run it from the
installed build, and ask the binary, not its date.

Arrangement counts do not gate the miner: two hand-written arrangements
are a floor on what the language can find, not a forecast of what
mining would. They are reported so step 6 has a baseline to beat.

## 9. What version 1 does not do

No multi-run sessions, no pre-compaction history, no nested program
calls, no effects, no entities, no persona chats, no knowledge-graph
lookups. Each has a column or a funnel row above that says how many
sessions it leaves out, so the next version is chosen by what is being
lost.

Some stores are stricter than "unknown, never zero" (§1), each on
purpose: a marks ledger, a marker store or a question store that cannot
be read stops the census, because any session might be the one it
names; and an outcome store that cannot be read makes the reading
inconclusive.

## 10. Version 2, after the first run (2026-12-16)

Version 1 is built and was run once, and its contract above stays as it
was written: nothing in §§1–9 is edited after the fact. The run did not
reach §8's floors, and the reason was not volume alone: the sessions
that pass §3 are mostly unattended runs that read mail or the graph, so
they carry outside content by their nature, and version 1 counts
independent support over clean sessions only.

The owner then ruled that the miner may learn from sessions that held
outside content, with the gate moved to delivery
(`CONCEPT-GRAPH-DESIGN.md` rule 11, rulings 9 to 12, §11). Version 2
of this contract measures for that design. It is a new contract version
with its own frozen thresholds, written before its first run, and it
changes four things:

| Change | Version 1 | Version 2 |
|---|---|---|
| The independent unit (§7.3, §7.6) | Clean, no delivery received, once per origin group | No delivery received, once per origin group, reported for all sessions and beside it for clean ones. The two places that named clean inside the unit follow it: §7.3 picks, within a group, the earliest session whose point is scoreable, whatever its taint (the clean-only line beside it keeps the version 1 choice), and §7.6's held-out line counts keys with support on the train side and the test side over all sessions, with the clean-only count beside it. The stems of the design's delivery tools (§11) join §5's delivery row |
| Arrangement support (§7.2) | By origin groups, over all eligible sessions and again over clean ones | The same two readings, plus how many keys reach three **floor groups**, read exactly as the design's §11 defines them and not restated here, with both the origin-group and the floor-group count shown. One consequence is stated because it decides the number: mail has no recorded sender until the design's step 6, and outside content with no recorded source counts once per tool, so every mail session recorded before then is a single floor group with every other, however many threads §5 puts them in. The session that received a delivery is left out here as in §7.3 |
| Entities | Not measured | Counts of deterministic identifiers by least-trusted word (design §5.3) and by kind, and how many recur across origin groups. Counts only: no identifier is written |
| The episode unit (§3 check 5) | A session holding several runs is excluded | Unchanged in version 2. Widening to one run inside a multi-run session needs the boundary rule of the design's §5.4 first, and is its own change |

Check 9 (`uncovered`) stays, so no session in the population has
unknown taint; the design's `unknown` least-trusted word is per value, for
a result whose provenance entry is absent in a session that is otherwise
covered, for a value a model alone wrote, and for a sighting in history
no longer on the loaded list (which check 6 keeps out of this
population in any case). The two are different readers at different
grain.

Version 2 extends what the census **holds in memory** (§1), and says
so: beside one transcript at a time, the per-session rows of counts and
the grouping keys of §5, it holds the deterministic source identifiers
the floor-group merge keys on and the entity identifiers it counts
recurrence over. Of the design's two sources, the only one version 2 can read is a fetched host
requested while the conversation held no outside content. The front
door's sender is in the front door's store, which §1 does not let the
census read and version 2 does not add; mail and Slack record no
sender. So front-door, mail and Slack sessions each count once per
tool, and the floor-group count is that coarse on purpose.

That makes version 2's floor-group count a **lower bound** on what the
miner computes: the miner can read the front door's sender, and from
the design's step 6 a mail sender, and keeps distinct senders distinct.
Fewer keys will appear to clear three groups here than the miner would
find. The count must not on its own be read as evidence that three is
too strict: an under-count tests nothing about the floor, and lowering
a bound that carries a security argument on the strength of one would
be the wrong direction. Like the
opening-prompt key, they are compared in memory and never written: the
report carries counts, and no identifier.

What stays: every other check of §3, §7.5's clean-support counts, the origin groups of §5 (a
trigger's runs remain one group; the design's §11 says why), the
definitions of §6, read-only, counts only, and no figure from any run
in a tracked file.

The floors of §8 are restated for version 2 over the new independent
unit before it runs, and that restatement is when version 2 is frozen:
it is not frozen by this section. Whether the floors keep the same
numbers is the author's proposal to make then and the owner's to
overrule.
