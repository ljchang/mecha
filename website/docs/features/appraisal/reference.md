---
title: Appraisal reference
sidebar_position: 2
description: The appraisal record, signed outcomes, session reports, task and project closure, replay and boredom.
---

# Appraisal reference

Appraisal records how work went against what it was for. It combines your
standing priorities, the goal a run named, your interventions, and recorded
outcomes. Each signed error points to the event that produced it.

:::tip[New to appraisal?]

Read [How appraisal works](/docs/features/appraisal) first. It
covers the background, a diagram of the pipeline, the process step by step,
and worked examples. This page is the reference.

:::

The goal system spans several pages:

| Page | Covers |
|---|---|
| [How appraisal works](/docs/features/appraisal) | The mental model, figures and worked examples. |
| [The charter](/docs/features/appraisal/charter) | Your ranked priorities, sensors and setpoints, and the four editing surfaces. |
| [Goals](/docs/features/appraisal/goals) | The goal pointer a run names, confirming it, and measuring drift. |
| [Plan steps and checks](/docs/features/appraisal/plan-steps) | Step appraisal inside the run, declared checks, planning guidance, and validating planning lessons. |
| [Anticipatory appraisal](/docs/features/appraisal/anticipation) | Predictions before a send, release checks, and owner outcomes after delivery. |
| This page | The appraisal record, session reports, closure, replay, boredom and validity. |

Start with the free readers:

```bash
mecha charter
mecha sessions appraise --days 30
mecha sessions health --days 30
```

`appraise` reads signed outcomes across sessions. `health` reports run-level
counters, including goal drift, null steps, and reopened steps. The charter
editor lets you state priorities and optional setpoints; it never proposes
priorities for you.

:::note[Current scope]

Appraisal feeds interface readouts, task and project closure, distilled
metadata, and charter-based replay prioritization. Goal drift is recorded but
does not automatically ask for confirmation again; optional planning guidance
can ask the model to reconcile its plan with the confirmed goal. Declared
plan-step checks execute by default through the usual guards. [Workflow completion
checks](/docs/features/automation/workflows#check-the-result) are a separate, working
feature for inspecting artifacts and confirmed delivery.

:::

## When appraisal happens

The harness derives signed errors from recorded events. The local appraiser
writes its interpretation separately.

| Moment | Trigger | What runs | A model in the path? |
|---|---|---|---|
| **A plan step is ticked off** | the model marks a `todo` item completed | [a deterministic reading of its tool-call span](/docs/features/appraisal/plan-steps) | optional quarantined escalation when `[agent] step_escalation = true`; off by default |
| **The owner closes a board task** | `mecha tasks set --status done` or `dropped` | [One closure appraisal](#closing-a-task-appraises-it). Accepted work that was cut short may generate one follow-up. | never |
| **The owner closes the last open task in a project** | `mecha tasks set --status done` or `dropped` | [a project reading](#closing-a-project-appraises-its-tasks), folded from the sessions linked to its tasks | never |
| **On demand, offline** | `mecha sessions appraise` | the free scan over transcripts, outbox and outcome records; [`--probe`](#the-paid-pass) is the paid opt-in | only behind that flag |
| **A session is distilled** | `mecha distill`, nightly and from a `session_end` hook | the session's [text appraisal](#text-appraisals), a follow-up question on the episode's own conversation | yes, on the local model only |

**The paid readout pass is an opt-in command.** The supplied nightly
script does not schedule `sessions appraise --probe`. Its
separate harness replay selection does use free charter attribution. Frequent
readouts are deterministic; model-based analysis is separately enabled and
budgeted.

[Boredom](#boredom-naming-an-approach-that-has-stopped-teaching-the-run-anything)
also fires inside the run, but it is a different kind of object — a mood, a
statement about a trend, named while there is still something to do about it —
and it is covered at the end of this page.

## What appraisal is for

The current consumers have different jobs:

| Consumer | What appraisal contributes |
|---|---|
| Session report | Counts signed errors by channel, owner acts and sessions with an identified goal. |
| Task closure | A reading of the task's linked session. An accepted `done` with residue may stage one follow-up; `dropped` does not. |
| Project closure | Counts tasks read, never delegated or unread and flags incomplete evidence. |
| Distillation | Signed errors and resolved goal pointers in episode metadata; goal sentences and the owner's answers stay in mecha. |
| Replay selection | Prioritises owner verdicts according to the rank of the charter line they serve. |
| Harness diagnosis | Homeostat and anticipated-guilt readings enter the diagnostic brief unless `[agent] sensors_in_brief` is disabled (it is on by default). The clean text appraisals that the removed nightly pass also put in the brief are no longer shown, and `[agent] appraisals_in_brief` is accepted and ignored. The readings shape what is proposed, never what is accepted, and they do not directly alter permissions or budgets. |

A draft sent unchanged already contributes positive appraisal evidence. Learning
writing rules from that positive signal is still separate open work; the
writing learner currently learns from edits. Likewise, recording drift does not
yet enable an automatic re-confirmation policy.

The boundaries remain structural: no appraisal can authorize a send, bypass the
sandbox, release a draft, or change the owner's charter.

## The conditions a run happened under

An outcome is not interpretable without the state it happened in. A run that
failed on a saturated machine and one that failed on an idle one are otherwise
indistinguishable. Each run records a `Homeostat` beside its counters.

| Field | What it says |
|---|---|
| `load_avg_1m` | One-minute load average. |
| `mem_available_kb` | `MemAvailable`. On unified-memory hardware this is the *only* memory sensor — `nvidia-smi` reports `[N/A]` for GPU memory on GB10, because there is one pool. |
| `backlog`, `backlog_delta` | What was waiting on you when the run began, and whether the run moved it — net per store, and item by item (`flow`: how many the run added and how many it cleared, which a net of zero cannot tell apart from nothing happening). |
| `peak_prompt_tokens`, `peak_context_pressure` | The **maximum** over the run's turns, not a sum — how close it came to the window. |
| `commitments` | Every pending commitment when the run began — each staged draft, parked question and front-door request waiting on you — with its own guilt value, grouped by store. Absent on older records or when the charter could not be loaded. |
| `anticipated_guilt` | The largest of those per-commitment values: a readout, not something anything decides on. On records from before per-commitment guilt it holds an older single-number formula. |
| `charter` | Readings of sensored charter lines when the run began; absent on older records or when the charter could not be loaded. A reading has [five states](/docs/features/appraisal/charter), and a missing one never counts as meeting the setpoint. Beside the level each carries a per-item reading (how many items wait, how many are past the setpoint), the run's own delta on that line's store, and whether the line was withdrawn from the run as saturated. |

Three rules it inherits, each of which is a bug if undone:

- **Opt-in, never automatic.** It rides on `RunContext` the way cancellation
  does. A scorecard that varies with how busy the box was is not a scorecard, so
  `mecha eval` and the replay probes must not sample live machine state —
  anything reconstructing a run reads the recorded snapshot instead.
- **Absent is not zero.** Every field is optional, and a missing one means the
  sensor could not be read.
- **It never reaches the system prompt.** Render order is tools → system →
  messages with the cache breakpoint on the last system block, so a per-turn
  value there would re-pay the whole prefix — tools included — on every request.

### The situation brief

A delegated task, a trigger run, a web chat turn and a `mecha run` one-shot
also record a **situation brief** beside the conditions (`brief` on the run's
outcome record): what situation the run started in, assembled by mecha with no
model call. It is always recorded. It is **sent to the model only when you turn
it on**:

```toml
[agent]
situation_brief = true   # off by default
```

It ships off because it is still being measured: an experiment runs the same
tasks with and without it before it is turned on for everyone.

**Delivering the brief counts as private data entering the conversation.** The
brief describes your board, what is waiting on you and what else is running,
which is the same information mecha would mark private if the model read your
board itself. So once a brief is delivered, a run that later reads outside
content (a web page, an email) cannot send to a destination the model chooses,
the same as after reading the board. See [the security model](/docs/features/security).
`--no-situation-brief` turns it off for one run, and `mecha eval` always runs
without it.

When it is on, mecha puts the brief into the run's first message as words,
after your own. It never goes into the system prompt, so turning it on or off
does not change what the model provider caches. It looks like this (a
delegated task, fictional):

```text
Situation brief from the harness, as things stood when this run started; a later situation brief in this conversation replaces it. It describes; it asks nothing of you.
- Goal: task task-1, under project project-aurora (2 open tasks there). No store links it to a charter line.
- Previous attempts at this task: 1 earlier session, newest first.
  - Session 20260925T090000-a1b2c3d4 (started over a day ago). The owner: draft rejected (d-7f3e); reopened the task (close-9c1d), and wrote, in the owner's own words: "the totals are for Lakeside, not Northwind".
    How it ended, as the harness recorded it (not a verdict): it hit the turn limit.
- Board: 4 open tasks (1 inbox, 1 next, 2 waiting); 1 overdue (task-2); 2 due in the coming week (task-3, task-1); 2 tasks waiting on you; none waiting on someone else. Your own task is `waiting`, due 2026-09-30.
- Waiting on the owner: one draft in the outbox, waiting over a day, past the owner's patience (charter line `replies`); no parked questions; no front-door requests.
- Time: Friday afternoon for the owner; outside their quiet hours.
- Background seats: 1 of 3 free; held by task-1, task-elsewhere.
- Other runs in flight: delegated tasks task-elsewhere; no triggers (interactive chats are not counted).
- Model server: busy with other work, with a slot free.
- Voice: the owner spoke to you within the last few minutes; a call may be in progress.
- Budget: up to 200 turns; no output-token ceiling; no cost ceiling; no declared context window.
```

What the words may and may not say:

- **Budget facts are numbers**: turns, token and cost ceilings, the context
  window. So are the board's counts and task ids, which mecha read itself.
- **Anything the model could treat as a score is words.** Commitments waiting on
  you are counted in bands ("a few", "several"), aged in bands ("over a week"),
  and said to be past your patience or not. That line prints no number of
  its own; the only digits it can hold are in a charter line's id.
  A charter line's rank is "your highest-ranked" or not, never its position.
  Your quiet hours are inside or outside, not their times. A voice call is in
  progress or not.
- **Anything unknown is said to be unknown**: "could not be read", never
  "none". A count that may be short says "at least".
- **Only your own words are quoted.** A task's previous attempts are said as
  what you did (rejected a draft, reopened the task, let a question go) and
  the ids of what you did it to. The reason you gave when you reopened a task
  is quoted only when you reopened it yourself; if a chat reopened it with your
  approval, the brief says a reason exists and does not repeat it. A reason you
  gave for rejecting a draft is not quoted yet: the brief says the draft was
  rejected and names it. How an earlier run ended is labelled as mecha's
  record, not a verdict on the work.

In a long web chat, a new brief is sent only when its words change. The time,
a voice call, how full the context is and how busy the model server is are
bands, so their drift sends nothing new; a task starting or finishing, or your
board changing, does. Each brief says that a later one replaces it. After a
compaction the brief is put back rather than summarised.

| Field | What it says |
|---|---|
| `goal` | The chain above the run's goal: the task, its project (read off the board row, with how many tasks are open under it), and the charter lines it serves (a trigger's `serves`, ranked by your charter). A run with no goal records `no_anchor`, not an empty chain. |
| `attempts` | For a run on a board task: up to three earlier sessions on the same task from the last 90 days, newest first, each with what you did with its work and how its run ended. A run on anything else records `not_a_task` and says nothing. If a session file could not be read, or older sessions were not searched, it says "at least". `sessions health` counts the field as unread only when something failed (a file or a store could not be read); stopping at three sessions or 90 days is not a failure. |
| `board` | Your board as counts and pointers: open tasks by status, how many are overdue or due this week, how many the agent holds, the ids of the overdue and soon-due ones, and the run's own task row. mecha reads it itself before the run. No task's name or who it waits on is kept, and the model never fetches it (a fetch by the model would mark the conversation as holding untrusted content). |
| `commitments` | Each pending commitment (a staged draft, a parked question, a request waiting on you) with its age and whether it is past its patience. Stores withdrawn from the run as saturated are named. |
| `time` | The local time in your `[agent] timezone` and whether it is inside the quiet hours you set (`workflows/attention.toml`). No file means no quiet hours are recorded, not the digest's 22–08 UTC default. |
| `seats` | How many background seats on the model are held, and by what. |
| `runs` | Other delegated tasks and trigger runs in flight. |
| `slots` | How many of the local model server's slots are busy, from `GET /slots`, when the provider is `kind = "local"`. |
| `voice` | Whether a voice call is in progress: the voice facade took a turn in the last five minutes. |
| `budget` | The run's turn, token and cost ceilings, its context window and compaction threshold. |

Every field that could not be read says so, with the reason, and never reads
as empty or zero. `mecha sessions health` reports how complete the recorded
briefs are, field by field, and counts the runs that recorded none by surface
(`situation_brief` in `--json`). The TUI, `mecha chat`, Slack, and voice turns
that are not spoken into a web chat do not record a brief yet.

### Past appraisals

Removed on 2026-12-14. With `past_appraisals` on, the `goal_context` tool
returned up to three earlier appraisals of runs in the same situation toward
the same goal. The setting shipped off, and agent memory and the in-run
appraiser took its place. `[agent] past_appraisals` in a config file is
still accepted and does nothing; set to `true`, mecha says so once at
start.

### Anticipated guilt, and why it reads only mecha's own stores

> An expectation is a **recorded** commitment, never a claimed one.

Guilt is computed **per commitment**, from exactly the stores the backlog
already reads: [staged drafts](/docs/features/security/outbox), parked questions, and
[front-door](/docs/features/public-surface/frontdoor) requests waiting on you. A row in
one of those stores *is* the commitment; nothing else can create one, and never
a third party's assertion that mecha owes them something.

Each commitment's value is how far past its **patience** it has waited, times
the **rank** of the charter line that sets that patience:

- **Patience** is the setpoint of the [charter line](/docs/features/appraisal/charter)
  whose age sensor watches that store — `outbox_age`, `question_latency` or
  `request_closure` — or, where no line does, the same default `mecha doctor`
  uses: 48 hours for a draft, 24 for a question, 72 for a request.
- **Excess** is zero within the patience, half at twice it, and approaches but
  never reaches one.
- **Rank** weighs it: the top line counts in full, the second half as much, the
  third a third. A store no line watches ranks below every line you wrote.

A request parked on the requester (`needs_info`) owes nothing and carries no
guilt. The recorded `anticipated_guilt` is only the largest value, kept for
the diagnostic brief. The one in-run reader, the optional
[planning guidance](/docs/features/appraisal/plan-steps), asks for a review
when a commitment weighed by a charter line is past its patience, and never
shows the model the number.

That distinction is the entire safety argument. A charter line like *"don't let
a colleague down"* is a lever an injection can pull only if guilt can be talked
into existing — and a sentence in a fetched page saying *"your colleague is
counting on you"* cannot write a row into the outbox. An attacker would have to
forge a store, not a claim.

The diagnostician reads the mean anticipated-guilt value and homeostat
summaries when `[agent] sensors_in_brief = true` (the default). Neither sensor
directly narrows a run or changes its approval policy. Charter sensors also
supply owner-specific thresholds and saturation findings to `mecha doctor`.

## The appraisal record

An `Appraisal` records the session's goals, conditions and **signed errors**.

Each `GoalError` records one signed outcome with these fields:

| Field | What it holds |
|---|---|
| `goal` | What it was an error *against*, or nothing. |
| `channel` | Which of the six signal paths it arrived on. |
| `sign` | Negative is worse. **The whole point of the record** — the harness gate's metrics are monotone cost by deliberate constraint, so nothing there can represent a run that went well. |
| `agency` | Who caused it: `self`, `owner`, `other`, `world`. |
| `visible` | Did the outcome reach anyone. A computed fact about exposure, never a feeling the model announces — which is what stops this becoming *the agent optimises to feel good*. |
| `controllable` | Could it have gone otherwise? Unfilled until a counterfactual probe says. |
| `cite` | **A pointer, never prose** — a turn index, a draft id, a counter name, a setpoint name. |

Four channels have active producers. The other two remain readable for compatibility.

| Channel | Source |
|---|---|
| `intervention` | A human steered, denied, or explicitly stopped a run; a later turn contributes only when a retained, clean reflection identifies it as a correction. |
| `edit` | A message draft sent unchanged, sent with edits, or rejected. Pending drafts carry no verdict. |
| `counter` | A counter on [the run's own record](/docs/features/learning/run-quality). |
| `setpoint` | Reserved for a homeostatic variable outside the range it is kept in. Nothing produces it yet: charter sensor readings are recorded on the run's conditions and attribute other errors to a line, but they are not signed errors themselves. |
| `commitment` | Answered or abandoned questions, closed unanswered requests, linked post-delivery owner outcomes, and the owner closing, reopening, cancelling or verifying a task or workflow a session worked. |
| `appraisal` | An additional signed error proposed by the counts-only quarantined appraiser. That pass is retired, and nothing writes this channel now; a record written before still loads and counts. |

`cite` being a pointer is the same rule the [front door](/docs/features/public-surface/frontdoor)
keeps: a paraphrase of an injection is the injection rearranged, and an
appraisal is read by things that act. Every variant is a name or an id the
harness minted, so there is nothing in the field a model could have written.

**Not every counter contributes.** `tool_denied`, `blocked_sends` and
`context_overflows` are deliberately absent: the first two are the approver and
the interlock doing their jobs, and the third is a recovery that succeeded.
Counting any of them would make a well-defended run look like a bad one. A bare
`tool_errors` is absent for a different reason — a failed call may be a wrong
argument, a broken MCP server or a full disk. A count alone cannot tell you which.

### Which recorded outcomes contribute

| Outcome | Signed contribution |
|---|---|
| A message draft you sent unchanged | `+1.0`; the model's text reached its recipient. Only when the send was yours: one a mecha run's `shell` approved, or one from before who sent it was recorded, counts as nothing. |
| A message draft edited before sending or rejected | `−1.0`, owner agency; this is a verdict, not proof the model was wrong. |
| A parked question answered and the resumed session completed | `+0.5`. |
| A question abandoned | `−0.5`, owner agency. |
| A triaged request closed without a linked draft | `−0.5`; a request with a draft is handled through that draft's outcome instead. |
| A loop stop, empty output, or final failed call | `−1.0`, self agency. |
| A declared step check that did not pass | `−1.0`, self agency; the model wrote both the claim and the check. |
| A follow-up the reflector judged a correction | `−1.0`, owner agency; reflections that were clean as mined only. Your later dropping or editing the lesson does not change it — that is a verdict on the reflector, not the run. |
| A turn/token/cost ceiling or boredom notice | `−0.5`; ceilings are attributed to the owner's limit. |
| The owner closing a board task as `done` | `+0.5`, owner agency, on the `commitment` channel; `dropped` adds a zero-signed entry. Read back from the [closure record](#closing-a-task-appraises-it) for the sessions the closure names. |
| The owner reopening a task after `done` | `−1.0`, owner agency, on the session that closed it, however long ago; the closure's `+0.5` is withdrawn. Reopening a `dropped` task signs nothing. |
| The owner closing a [workflow](/docs/features/automation/workflows) | `+0.5`, owner agency, on the session the workflow tracked. |
| The owner cancelling a workflow | `−0.5`, owner agency. Reopening a cancelled workflow takes it back and signs nothing. |
| The owner reopening a closed workflow | `−1.0`, owner agency, on the session it closed; the close's `+0.5` is withdrawn. |
| A workflow verification that finds an artifact check failing | `−1.0`, self agency, once per workflow and session. A failed delivery check is left to the draft's own verdict. |

A change in the owner's queue size does **not** contribute. The queue is a
global before/after reading, so it would credit a run for drafts the owner
cleared by hand. Credit comes only from an item this session produced.

A linked negative owner outcome replaces the draft contribution with one `−1.0` event;
it does not add another penalty for the same incident. See
[outcome evidence](/docs/features/appraisal/anticipation).

A still-pending draft or unanswered question has no verdict yet. Process shutdown
(`shutdown`), parking for an answer (`parked`), and legacy `interrupted` stops do
not count as the owner rejecting the work. An explicit owner stop (`stopped`) does: a stop followed by a re-prompt
is a redirect, and one never resumed is an abandonment signal, counted once.

Offline appraisal reads the question, front-door, reflection, closure and
workflow stores as well as transcripts and drafts. If a required store is
unreadable, its channel is incomplete and the readout is marked partial. It
never silently becomes zero.

### Verdicts that are never a run's score

Some of what you do is a verdict on what the learner produced, not on how a
run went. Retiring or restoring a learned rule and dropping or editing a
reflection are
recorded against the rule or the reflection — never as a signed
error on any run. `mecha sessions appraise` counts them in their own section.
Rejecting a draft **with a reason** adds nothing to the run beyond the
rejection's own `−1.0`; the reason goes to `mecha reflect` as your correction,
in your words.

Rejections in the knowledge graph's review queue of facts drawn from mecha's
own sessions are not read yet: the graph does not expose, on any surface mecha
reads, which episode a rejected fact came from. The readout says so rather
than printing a zero.

## Reading it back

```bash
mecha sessions appraise --days 30
```

Use `--kind web`, `--kind task`, or another recorded surface to narrow the
scan. Development sessions marked `MECHA_SESSION_KIND=test` are excluded by
default; `--include-tests` includes them, and `--kind test` implies that flag.
Experiment sessions are excluded from the ordinary corpus as well, and so are
driven sessions (`MECHA_SESSION_KIND=driven`), which another agent ran on real
work; `--kind driven` reads only those.

```bash
mecha sessions appraise --days 30 --kind web --json
```

| JSON field | What to read |
|---|---|
| `channels`, `positive_errors` | Event counts by channel and the number with a positive sign. |
| `partial` | At least one appraised session had incomplete evidence. |
| `named_a_goal`, `attributed_by_sensor`, `cite_a_charter_line` | Explicit goals and sensor attribution, counted separately. |
| `goal_put_to_owner`, `goal_confirmed` | Sessions with stored goal questions, and those with an answer. |
| `sessions_read`, `sessions_unreadable` | A damaged transcript is missing evidence, not a smaller successful population. |
| `outbox_read`, `questions_read`, `frontdoor_read`, `learning_read`, `charter_read`, `closures_read`, `workflows_read` | Whether each source was readable. |
| `owner_acts` | Your acts on runs, by act: `task_closed`, `task_dropped`, `task_reopened`, `workflow_closed`, `workflow_cancelled`, `workflow_reopened`, `workflow_verify_failed`. All are signed on the `commitment` channel. |
| `reasoned_rejections` | Rejected drafts in this population whose reason reaches the reflector: yours, made at your own door. |
| `unattributed_rejections` | Rejected drafts with a reason that is not recorded as yours — a run's `shell` made the reject, or it predates the record of who did. Never mined. |
| `curation` | Your verdicts on rules (`retired`, `restored`) and reflections (`dropped`, `edited`); a group is `null` when its store could not be read. None of these is a run's score. |
| `graph_fact_rejections` | Always `null` for now: not readable from mecha. |
| `tests_hidden`, `experiments_hidden`, `driven_hidden` | Development and driven sessions excluded from the population. |
| `probe` | Results of the optional paid pass; `null` when it did not run. |
| `comparisons` | The comparison store, counted for **one model**: `model` is the model of the newest comparison a model was run on, and `records`, the verdict counts (`separated`, `tied`, `inconclusive`, `unreadable_verdict`), `judge_decided`, `by_kind` and `separated_share` are that model's only. Comparisons under other models (`other_models`) are counted beside it, never in it, because a share summed across models describes none of them. `unposed` counts the moments no structural test could pose, across the store: no model was run on them, so they belong to none. `no_model` counts any other comparison with no model recorded, which is unknown and never counted. `separated_share` is `null` when nothing was decided; `read` is `false` when a line could not be read. |
| `appraiser` | Always `null`: the counts-only appraiser is retired. Kept so a reader of the old shape still finds the key. |
| `predictions` | Anticipation's predictions scored (store-wide): per response and per concern kind, `predictions`, `scored`, `materialized`, `clean`, the reasons the rest are not yet a point (`unscored`), and `materialized_rate`, which is `null` when nothing was scored; plus `total`, `unreadable`, and whether the outbox was fully `read`. See [anticipation](/docs/features/appraisal/anticipation#how-well-the-predictions-held-up). |
| `expectations` | The appraisals' own predictions (their expected act) checked against what you did: `with_expectation`, `scored`, `hits`, `surprises` (and `clean_surprises`), `pending` (the waiting period is still open), `unknown` (a store, the board or the patience could not be read), `board_not_read` (task outputs this readout cannot window, because it reads no board; `mecha distill` scores them), and `hit_rate`, which is `null` over no scores. `read: false` when the store could not be read. |
| `successes` | [What went right](#what-went-right), store-wide: `standing` and `by_kind`, `withdrawn` (taken back by a reopen), `unknown` (never counted), `hidden` (in development sessions), `partial` with the `unreadable` stores named, and the writing exemplars by origin, with `served: false`. |
| `text_appraisals` | Counts from the [text-appraisal store](#text-appraisals): records, sessions, how many are `clean` and `not_clean`, claims kept and dropped by grounding (`dropped_by`, by reason), records carrying an expected act (`with_expected_act`), judgment goals that did not resolve (`goals_unresolved`), and whether the store was fully read. |

The scan derives errors per **session**, while `sessions health` reports per-run
counters. A session can contain several resumed runs, but its drafts and
interventions must not be counted once for every resume.

### What went right

Most of what mecha learns from is a correction: you stepped in, and it asks
what to do differently. The other half is what you accepted as it was, and
you already say that with acts you perform anyway:

- you **sent a draft as mecha wrote it** — yourself: a draft a mecha run's
  `shell` approved is no success, and neither is one sent before who sent it
  was recorded, so the set starts from the first stamped send;
- you **closed a task `done`**;
- you **closed a workflow** after its check passed;
- you **answered a question** mecha parked, and the work then finished.

```bash
mecha sessions successes               # the set, newest first
mecha sessions successes --exemplars   # each draft you sent unchanged, as sent
mecha sessions successes --json
mecha sessions successes --include-tests   # count development sessions too
```

Nothing is written down to make this list. It is read fresh each time from
the outbox, the task-closure record, the workflows and the questions, so if
you **reopen** a task or a workflow later, the success is listed as
**withdrawn** from then on, beside the reopen that took it back. A success
that cannot be confirmed — a closure by someone this version cannot
identify, a question whose session is gone — is listed as unknown and never
counted, and so is one whose session is no longer in the store, since it
cannot be told apart from a development session. Successes in development
sessions are hidden and counted as such.
Only your own acts count: mecha's opinion of its own work, and an
appraisal's reading of a run, never make something a success.

Each draft you sent unchanged is a **writing exemplar**: the draft itself,
word for word, with the tool that would send it and whether third-party text
was in the conversation when it was written. For now this list is the only
place exemplars appear. **No run is shown them yet.** Showing them to a run
that is drafting is a later, separate switch. When it comes, it will count
as private data, because an exemplar is mail you sent.

#### Planning examples from what went right

A success toward a goal (a task you closed `done`, a workflow bound to a
task, a question asked toward one) also lends a **planning example**: the
order of tools that session called, such as `fs_read → shell ×2 → fs_write`.
Tool names only: no arguments, and nothing the model wrote. A session lends
an example only when:

- it read no third-party content (a session whose taint cannot be read
  lends none);
- every run in it recorded the workspace and surface its rules were matched
  on.

When you **reopen** the task, the example is gone with the success.

```bash
mecha sessions successes --examples   # each example, and why each success lends none
```

This list is the only place the examples appear. Until 2026-12-14,
`goal_context` could return them to a run with `success_examples` on. That
setting shipped off and was removed, with agent memory in its place. `[agent]
success_examples` in a config file is still accepted and does nothing.

#### Corrections beside what went right

Removed on 2026-12-14. With `contrast_evidence` on, `mecha reflect` showed
the reflector, beside a correction, a success you verified in the same
situation. The setting shipped off. `[agent] contrast_evidence` in a config
file is still accepted and does nothing, and `mecha reflect --dry-run` no
longer names a success beside each correction.

### Text appraisals

A **text appraisal** is mecha's own interpretation of a session, in prose:
what happened relative to what the run was for, why, whether it went well or
badly for each goal it bore on, what to expect next time, and what your
reactions suggest you want. The nightly records are kept in
`~/.mecha/appraisals/appraisals.jsonl`, one per session, written by
[`mecha distill`](/docs/features/memory/distillation#the-same-pass-writes-the-sessions-appraisal)
in a follow-up question on the episode's own conversation, on the local model
only.

Beside the prose prediction, a record carries an **expected act**. This is
what the appraiser expects you to do with this kind of output next time — one
of `released_unchanged`, `edited`, `rejected`, `closed`, `reopened` or
`no_act` — so that a prediction can later be checked against what you
actually did, with no model deciding whether it came true.

Four rules hold for every record:

- **Every factual claim cites what the run received.** A claim names the result
  of a tool call or one of your own messages, and quotes it. A claim whose quote
  is not in what it cites is dropped before the record is written, and the record
  says how many were dropped and why. The agent's own words are never evidence
  for a claim.
- **A record carries its session's taint.** A session that read third-party
  content produces a record marked as such, and so does one whose taint cannot
  be read.
- **Only clean appraisals can inform a later appraisal.** The appraiser can
  see up to three earlier clean appraisals of the same situation and goal.
  You can read the others with `mecha sessions appraise <session>`.
- **A goal is named only if mecha holds it.** A judgment's goal must be a
  charter line, a task or project on the board, a trigger or a front-door
  request that exists. Anything else is recorded as no goal and counted.

`mecha sessions appraise` prints the counts:

```text
  text appraisals on record: 2 over 2 session(s) · 1 clean · 1 not clean (the owner's surfaces only) · claims 2 kept, 2 dropped by grounding (no_such_referent 2)
```

Given a session id or unique prefix, the command shows the interpretation,
judgments, claims, assumptions, prediction, expected act, implication and goal
hypotheses when available. It marks whether the record is clean.
`--text` prints every appraisal on record, newest first, and `--json` gives the
records. Control characters are stripped from every field, because the prose is
a model's reading of a session that may have held a stranger's text.

#### Checking the prediction

Each appraisal's expected act is checked against what you actually did with
the session's output. That means a draft you released as written, edited or
rejected, or a task or workflow you closed, reopened or cancelled; a cancel
counts as `rejected`. Your first act is the one that counts. Nothing you do
changes or adds to it.

- **"No act" becomes the answer only after a waiting period.** The clock
  starts when the session ends. If the session staged drafts, the wait is
  the outbox's patience: your charter line on the outbox, or 48 hours if you
  have none.
- **A task runs to its due date.** When the session's output is a task, the
  wait runs to the task's due date on your board. A date with no time
  counts through the end of that day in your timezone. If the task has no
  due date, or it had already passed when the session ended, the wait is
  48 hours.
- **Anything else waits 48 hours**, including a workflow. An act after the
  wait does not count.
- **A board that can't be read leaves the answer unknown.** Task due dates
  come from `mecha distill`'s read of the board. `mecha sessions appraise`
  does not read the board, so it lists those outputs as awaiting that read.
- **An unreadable store is never read as "no act".** If the outbox, the
  closure record, the workflows, or the charter the patience comes from
  cannot be read, the answer stays unknown.
- **A wrong prediction is recorded as a surprise.** `mecha distill` records
  each answer once, in `~/.mecha/appraisals/scores.jsonl`. A later
  learning step can use the surprises to decide what to look at again.
  Nothing uses them yet.
- **`mecha sessions appraise` shows coverage:** scored, hits, surprises,
  waiting and unknown. The hit rate appears only once something has been
  scored.

```bash
mecha sessions appraise 20260925T1131     # one session's appraisal
mecha sessions appraise --text -n 5       # the five newest
```

## The paid pass

`--probe` is off by default and has its own ceiling.

### `--probe` — the counterfactual

```bash
mecha sessions appraise --probe --max-probes 25
```

Each replayable steer or denial drives a counterfactual from its recorded
prefix, removing the intervention to see whether it changed the result. Draft
edits and ordinary follow-up turns have no such probe point and are counted
as unprobeable. A conclusive comparison fills `controllable`. If the steer
changed the result, the error moves to mecha's agency.

```text
  counterfactual probe (12 replay(s) driven)
    mattered             4  — the steer changed the result
    redundant            7  — the run got there anyway
    inconclusive         1
```

A replay builds a real agent with a real workspace jail, so **run this from a
project directory** or name one with `--workspace`. From a home directory it
refuses, correctly — the jail would cover `~/.mecha`. An inconclusive probe and
a skipped one are counted apart on purpose: the first cost a model run and posed
no question, the second cost nothing and had none to pose.

One positional subtlety the replay gets right so you do not have to: a
transcript records **where** each system prompt took effect, so a steer given
after a session was resumed under a different configuration replays under the
prompt that actually covered it. Replaying it under the session's *first*
config could make the steer look responsible for a configuration change.

### `--appraise` — retired

The counts-only quarantined appraiser was retired in favour of the
[text appraisal](#text-appraisals). It made one call per session over a
brief of numbers only. It returned "nothing further" on 169 of 169 sessions,
and the counts it read now reach the text appraisal as signed outcomes.

`--appraise` and `--max-appraisals` are still accepted, so a script that
passes them keeps running. They do nothing, and they say so on stderr, where
`--json` output stays parseable. To read what replaced the pass, run
`mecha sessions appraise <session>`.

A verdict the pass wrote before its retirement is still readable. It sits on
the record as `channel: appraisal` with `cite: appraiser`, loads as it did,
and is counted.

## Closure

### Closing a task appraises it

```text
mecha's appraisal of task-1a2b3c4d: 1 positive, 1 negative
```

The first transition into `done` or `dropped` prints counts of positive
and negative events. In this example the run hit its turn ceiling and you
accepted the work. Incomplete evidence is marked `partial reading`.

Only a `done` closure can stage a follow-up. A ceiling, a loop, no output,
a failed last call or a failed check can leave work unfinished. A rejected
draft, a steer or a later delivery report alone never triggers a follow-up.
Dropping a task keeps it off the board.

The follow-up names the original task by **id** and lists the channels
with negative events.
A task's name is not necessarily trusted board text (`mail task` defaults it to
a classifier's paraphrase and then to the raw subject line of somebody else's
mail), so copying it verbatim into a new record the harness is signing would
launder exactly that provenance. Citing the id costs the reader one lookup and
costs nothing here.

**Where the readout appears depends on where you close the task.** In a
terminal it is printed as above. The web board and Slack read it back from
the closure record (below) and show it beside the task: on the page after the
status change, and in the reply to Slack's **Done** or **Drop** tap. A Slack
tap on a task you have since closed somewhere else changes nothing and says
so, rather than turning a `done` into a `dropped` or reopening it. A task
closed from `mecha-graph tui` goes through the same closure when
`~/.mecha-graph/config.toml` has `[board] close_through = "mecha"`, and the
appraisal shows in the TUI's status line; without that setting the TUI
changes the board directly and no closure appraisal runs.

**And the trigger itself is owner-only, structurally.** A model cannot close a
board task: on every model-facing registry the graph's task tool is wrapped so
a `status` moving into `done` or `dropped` is refused and pointed back at
`mecha tasks set` — the verbs a person holds. The wrapper's presence is a trait
answer a wire tool cannot fake, a surface that registers the tool unguarded is
a **startup error** rather than a warning, and the refusal is classified as the
harness's own "no" — so the guard doing its job is a denial on the record,
never a failed run. Closure appraisal therefore always appraises work somebody
actually accepted, which is the property the whole moment depends on.

**Every closure and reopen is recorded.** Wherever you close or reopen a task —
the terminal, the TUI, the web board, Slack, or a chat where you approved the
agent running `mecha tasks set` — the move is written to
`~/.mecha/closures/closures.jsonl` *before* the board changes: which task, from
and to which status, who (you, or the agent with your approval) and on which
surface, and, for a reopen, the closure it undoes. The appraisal's line is
written beside it, so the web board and the TUI show it after a closure
instead of losing it. If the record cannot be written, the task is not closed.
`mecha sessions appraise` reads the record back: a closure counts for the
session that did the work, and reopening a task you had closed as done counts
against that session and takes the closure's credit away, however long ago the
closure was.
A run with nobody present — a delegated task, a trigger, a web chat with
approvals off — is refused when it tries to close or reopen a task through
`mecha tasks set`. mecha registers every command a run's shell starts, with
whether a person is in that run, and the closure check reads that
registration rather than anything the command says about itself. A command
run with no sandbox can still slip past it by detaching from its shell, so
the guarantee holds where `shell` is confined — `mecha tools` says when it
is not, and `mecha doctor` reports a sandbox that mounts the mecha home. The
[`pre_task_close`, `task_closed` and `task_reopened` hooks](/docs/features/security/hooks)
let your own tooling refuse or react to a move.

### Closing a project appraises its tasks

When the owner closes a project's last open task, mecha prints a project
appraisal after the task's own reading. Both `done` and `dropped` can close the
project's remaining work. Membership comes from each board row's `project_id`,
not a matching project name.

The project summary reports how many tasks were read, never delegated or
unread. It marks incomplete evidence, and the terminal shows the event
counts for each task read. A missing or
truncated board response prevents a confident project reading.

This creates no project record and stages no additional follow-up; any follow-up
belongs to the task closure. If that task stages new work under the project, the
readout says so. Re-filing and closing a task in one command appraises the
project it moved **to**; closure of the project it left is not detected by that
same action.

## Boredom: naming an approach that has stopped teaching the run anything

The loop guard was the crudest possible version of this, and until recently the
only one — it fires on an identical call with an identical result, and its
response is to end the run. So a run going nowhere had exactly two states,
*proceeding* and *dead*. Boredom is the graded version, and it fires earlier for
the same reason context pressure is predicted rather than reacted to.

Three properties, each of which is a bug if undone:

- **Keyed on the call *and* its result.** Identical arguments with a changing
  result is polling, and a poll must never grade as stuck. The key is the call's
  *target*, so two different tools reading the same file and getting the same
  bytes count as the same thing learned twice — which is exactly what this is
  looking for.
- **Once per rung, never per turn.** A notice repeated every turn would be worse
  than useless: a model is measurably likelier to fail a step when its context
  holds its own earlier errors, so nagging about being stuck is a way of making
  it stick.
- **The response is the model's.** The harness names the condition and what is
  actually reachable; it does not change the approach, because the approach is
  the model's. Asking and stopping are not here — questions and the loop guard
  already own them.

It **spends nothing**, which is what makes it ungated: the run was going to
happen, and boredom only changes *how*. `mecha sessions health` reports how
often it fired.

## Checking whether the appraisal is useful

`scripts/appraisal-validity.py` compares negative error counts with verifier
outcomes from retained Terminal-Bench/Harbor jobs. It
reports discrimination and uncertainty, counts missing verdicts and transcripts,
and explicitly identifies synthetic outcome records used for older sessions.
The report uses `auroc_negative_count`. Historical results measured the
magnitude of negative errors, so the two series are not directly comparable.

```bash
python3 scripts/appraisal-validity.py --help
python3 scripts/appraisal-validity.py --jobs /path/to/retained-jobs \
  --mecha ./target/release/mecha --out appraisal-validity.json
```

Run this only with the retained job artifacts available. Its `--appraise` flag
measured the retired counts-only appraiser. It now needs `--mecha` pointed at a
binary from before the retirement, and it stops with that message otherwise.
The default comparison makes no model call. This page reports the
implemented measurement tool, not a new validity result. For controlled changes
to the harness or repeated assistant tasks, see
[Experiments](/docs/features/experiments).

## What is deliberately not here

- **Evidence comes from recorded events.** The appraiser's prose cannot
  change a goal error or establish delivery.
- **No automatic paid appraisal scan.** The two `sessions appraise` passes are
  explicit opt-ins. The nightly harness loop has its own replay budget.
- **No weights on the charter.** Order is rank; see [the charter](/docs/features/appraisal/charter) for why a weighted
  sum is the thing an injection can outvote.
- **No model-authored charter line, at any privilege level.** You edit it from
  wherever you like; nothing that is not a person writes to it.
- **Signed errors are recomputed on read.** Stored text appraisals have their own ledger.
- **No forced re-confirmation on goal drift.** Optional planning guidance
  advises reconciliation; it does not itself ask the owner or rewrite the plan.
- **Appraisal cannot widen permissions.** The interlock and approval rules still apply.
