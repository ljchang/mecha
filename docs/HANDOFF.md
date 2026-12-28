# mecha — handoff

Where the project stands and what is actually left to do. Written to be picked
up cold.

Two companion documents, so this one can hold open work and nothing else:

- [`CLAUDE.md`](../CLAUDE.md) — the cross-cutting invariants — and
  [`ARCHITECTURE.md`](ARCHITECTURE.md) — why each subsystem is shaped the way
  it is. This file deliberately does not restate either.
- [`HISTORY.md`](HISTORY.md) — what was built and when, and the traps hit along
  the way. Everything here that turned into "done" moved there.

**Keeping this file honest is a procedure, not a habit.** Run the `handoff`
skill (`.claude/skills/handoff/`) at the end of a session that changed
behaviour: it walks every open item below, verifies against source whether it
shipped, moves the ones that did into `HISTORY.md`, and re-checks the counts
and machine facts that rot silently. [`README.md`](README.md) in this directory
maps which document holds what.

---

## Where the work is

**Muse Glimmer 1.5 and the engine on b13523 (2026-12-20).** #1174 is
merged and installed; HISTORY has the entry. On the GB10 the model is
selectable as provider `glimmer`, and the router, the embeddings server
and the OCR server run llama.cpp b13523 (the OCR server from its next cold
start after 03:15 UTC; not checked since). Open work:
- **Nothing in #1174 was run on a Mac.** The Apple silicon archive's pin
  matches the release, and the Intel refusal is tested in code only.
- **Gemma's long-document recall on b13523 is unsettled**: two seeds a
  build, 0 and 8 of 8 against 4 and 5 of 8. Qwen3.8's decode speed was
  taken once on each build, under contention (25.9 against 17.9 tok/s
  on code), and is not a result.
- **`price_engine` recognises the Intel refusal by comparing the message
  to `INTEL_MAC`.** A review nit: a typed refusal would not depend on the
  wording.
- **The graph nightly of 2026-12-20 ran without its embeddings**: the
  `embed` step failed twice and its precheck was skipped (HISTORY has
  why). Nothing was rerun by hand; the queue waits for the next nightly.
- **No uncensored build of the model is in the catalog.** The owner chose
  to wait for a better one; look again around 2026-12-22.

**Autopilot and the work manager (2026-12-27).** Steps 1 to 9 of
`WORK-MANAGER-DESIGN.md` §13, the one build order for it and
`AUTOPILOT-DESIGN.md`, are merged and installed, the last of them (#1275,
#1277) in `9278ca410` on 2026-12-27, built with `memory-prototype`, with
mecha-graph at schema 37. The gaps left after it (#1294, #1295, #1296,
#1298, #1299) are merged and live since the install of `b3cfbecc5` on
2026-12-28. HISTORY has both entries. Everything below is in that build
unless it says otherwise. Since #1267 the
Autopilot and Review pages are views of one Tasks page (List, Activity,
Schedules); where this file says Autopilot or the Jobs tab, read Tasks.
Open work:
- **The newest parts have met no real use.** Not seen as of 2026-12-28: a
  scheduled briefing with the weekly summary in it (the first, at 07:00 New
  York time that day, could not read the board; #1294 fixed that), a label on a real task (the board has
  no active project), and a start mecha made by itself (all three kinds are
  off in `tasks auto`). The Someday move did run, on six real tasks.
- **The "now" mark and the working status set from the web have not been
  read back on a real task.** They were tried on a scratch graph. Notes have
  been: #1266 came from a real task whose notes did not reach its run.
- **A run's question shows no harness-sourced pick or evidence**
  (`AUTOPILOT-DESIGN.md` §5.1).
- **Tried only with made-up data:** offers for a decision and a wait, and
  mail jobs that end in a report or a decision. One run of each on the
  served model (2026-12-28) shows the path works and is not a rate. The
  first real ones are worth reading.
- **Mail job endings** (#1299, `work_brief/completion.rs`): after **No
  report was saved** the thread's Start answers "Refresh the thread", so
  only the board's Start can run it again; a report saved but not yet bound
  reads as Failed; a report job started with `-w` is refused with a sentence
  meant for the model.
- **Live line** (#1296, `runmarker::Activity`): with the phase gate on, a
  denied call is counted off twice, so the card can say thinking while
  another tool still runs, until the next turn.
- **The terminal's schedule list shows no project** (`tui/triggers.rs`).
- **Later, by ruling:** the dashboard (W28), discovery and the holding reply.
- **Automatic starts** (#1273, `tasks/auto.rs`): a failed attempt sets the
  lane to Yours, so the card's Start is gone until the task is shared
  again; a refused `begin` leaves an interrupted workflow record;
  `AutoStarts.svelte` names the three kinds itself, so a fourth needs an
  edit there.
- **Labels** (#1275, `capture::read_project`, `tasks/labels.rs`): one
  malformed project from the graph stops all labelling; on a graph without
  `last_activity_at` the check for an edit made during the reading says
  nothing; the Tasks page reads the whole task log on each poll (about 5 ms
  at 84 lines).
- **Never pruned:** `~/.mecha/task-attempts` and `~/.mecha/task-labels`,
  one small file a task.
- **The second machine still ran an older scheduler when last read
  (2026-12-23)**, which ignores a pause set here.
- **Tests that fail now and then with "Text file busy"**, in code this work
  did not touch:
  `code_interpreter::a_worker_killed_under_a_program_ends_it_as_a_backstop`,
  `launch_reports_bounded_startup_stderr_before_and_after_hello` in
  `browser::chrome`, and two in `imagegen`.
- **A task can wait, and a schedule can run only on a change**
  (#1213, #1214, #1216, #1218, #1223, #1224, #1226, #1230, #1231,
  #1233, #1236, #1238;
  `TASK-WAITS-DESIGN.md`; HISTORY has the entry and what was seen live).
  Open in it:
  - **An accepted watch from chat has not been seen to stay quiet
    live.** The local model wrote and proposed one in a real web chat;
    accepting it is the owner's act. The unit tests cover accept, seed
    and the first equal slot.
  - **The wording a check is written from is measured on two requests
    and one model** (#1233: 1 of 16 usable before, 16 of 16 after, on
    made-up data). There is no eval case for it, and `wait_for` has the
    larger limit and not the wording.
  - **A page behind a robot check, a login or JavaScript is not told
    apart from the page** where the site answers with ordinary text:
    the check reads the notice. The card shows what it saw; nothing
    else catches it.
  - **A page watch from chat nearly always waits for the owner's tap.**
    Recall at the start of a chat arms private data and opening the page
    arms outside content, and auto holds an address after both
    (the owner's ruling of 2026-12-23). They were told the effect that
    day and have not said whether to change it.
  - **A watch from chat cannot read a file in the chat's folder**: its
    job has a folder of its own (`EmptyFolder`). The CLI's
    `--workspace` is the way to watch a local file.
  - **An unchanged slot rewrites the whole schedule log**
    (`record_unchanged`). It was 58 KB on 2026-12-23.
  - **Step checks are to be counted again.** Before #1226, 49 of 137
    recorded step checks did not begin with a command.
  - **Recall handed a waiting task an unrelated record**: a delivery
    has no floor on relevance.
- **A capture is read, and a look-up is offered** (#1178, #1271,
  `capture::read_shape`, `lane_of`, `offer`). `mecha tasks sweep`, every
  fifth minute (`CAPTURE_SWEEP_MINUTES`), reads unread names of any age, or
  only the last week's when the Someday move failed. Still not seen in a
  browser: a look-up's offer and its Start.
  Open in it: a shape or lane cannot go back to unread; a graph that takes
  the fields and drops them fails every sweep with no trace, and the
  doctor does not say so.
- **A task made from mail is named from typed fields** (#1181,
  `capture::mail_task_name`, `is_harness_mail_name`, `mail_shape`).
  `mecha mail task` names the task from the sender's address, the day
  and the verdict's request type; the summary a model wrote goes in
  the pointer's label, which people see as the card's title
  (`tasks::mail_title`, `taskTitle` in the web) and no run prompt
  carries. A thread whose verdict proposes a reply is saved as
  `reach-someone` without a model reading the name. Not checked on the
  install: a task made from a real thread. Open in it: the address is
  bounded in length and characters and is still text the sender chose;
  tasks named before this keep their old names. `tasks list` clips
  its second line since #1186, and the fixed name on the web card is
  muted since #1192.
- **A task to reach someone is shared and carries an offer** (#1182,
  `capture::lane_of`, `offer`, `board::attach_reading`). The offer is
  to find the contact details or draft the message, and Start begins
  one run told to stage the draft and send nothing; the outbox is what
  holds that, not the sentence. A task from mail qualifies only under
  a harness-written name. Seen on the install: the one real task of
  this shape still reads Yours, because its lane was saved under the
  old rule, and its opened card shows "Share with mecha". Not
  checked: Start on it, so whether the run stages a useful draft is
  unknown. Open in it: a lane saved before this is never recomputed,
  so such a task takes a tap to become Shared; `tasks lane` refuses
  mecha and shared on a task with no reading; a look-up made from
  mail stays Yours with no offer even under a harness-written name,
  because `lane_of` gives the name's guarantee to `reach-someone`
  alone.
- **A model's step words sit in their own part of the card** (#1184,
  `planSummary`, `planGate`, `cachedPlan` in `web/src/lib/task-view.js`).
  Activity shows only a count of steps; the words are under "What
  mecha wrote", behind a warning and a button when the run read
  outside content or its taint is unknown, and a run still going says
  so instead of "cannot tell". Not seen in a browser with a real
  plan.
- **A run proposes a plan and the owner approves it on the card**
  (#1186, `ProposePlan` and `ProposedPlan` in `tool/plan.rs`,
  `QuestionKind::Plan`, `tasks::register_questions`). `propose_plan`
  exists only in a board-task run, parks like a question, and is
  answered with Approve or with the owner's changes; the outbox
  refuses to stage it. A task to gather and draft is shared and
  carries an offer, and its run is told to propose a plan first and
  to send nothing. A run's `todo` steps are also stored in memory
  since #1201 (the shared step list, below). One
  real run had proposed a plan by 2026-12-27; its cut-off question is what
  #1243 fixed, and #1266 has each question answered beside the approval.
  Open in it:
  no task-log event for a plan proposed, approved or edited, or for a
  step's change; a plan row under Needs you shows the count sentence
  and a button only, and its words are on the card alone.
- **A board-task run is recorded in memory, one sealed range per run**
  (#1187, #1188; `tasks::begin_task_memory`, `finish_task_memory`,
  `memory_profile::RunMemory`, `Intake::board_seed`,
  `Intake::board_opening`, `SessionMemory::abandon_unsealed`,
  `memory_session/task.rs`). With `[features] memory` on, which it is
  here, every non-test `tasks work` run seals its own stretch of the
  session file by prefix, so a parked, answered, resumed or picked-up
  run is recorded and a later run does not break an earlier seal. A
  run's opening is stored as outside content; only the owner's answer
  to a parked question is stored as the owner's words, as its own
  block (`Record::TaskApproval` keeps the word when a plan is
  approved). A task does not recall its own session
  (`exclude_session` on the source guard). The transcript is written
  as before: the owner's ruling of 2026-12-21 is that chat and task
  transcripts stay, and memory is an addition. **Not
  read back from the live store**: six real task sessions have run since
  (2026-12-27, counted from the workflow records), and nobody has checked
  what was recorded of them. Open in it:
  a task session that ran before the install prints one line on each
  later run and is never recorded; an answer over the passage limit
  reaches the run and is not recorded; a run that errors with no
  outcome is not recorded; the answer reaches the model as two blocks
  only when recording began; task runs arm no controller.
- **Two shapes of task start with what earlier runs recorded** (#1189,
  #1190; `RunMemory::deliver`, `SessionMemory::task_delivery`,
  `tasks::task_query`, `delivery_shape`, `recording_reason`). A fresh
  `reach-someone` or `assemble-and-draft` run makes one recall on the
  task's name and shape and puts what it found in its opening
  message; a look-up, any other shape, and a resumed or answered run
  get nothing. A delivery arms private data, and outside content when
  any record is outside or unknown, so such a run is refused
  `http_fetch`; it is told so in one fixed sentence, which also rides
  on an all-local delivery that does not in fact lose the fetch. Not
  checked: a real delivery.
- **Small fixes, installed** (#1192, #1193, #1194, #1196). A parked
  question and a staged draft read a taint axis their record does not
  state as armed (`StoredTaint`), so the warning before an answer or a
  send is not lost to a hand edit; a plan that could not be saved
  stops its run; a plan's row in `mecha questions list` names its
  task. #1194 does the same for a message between sessions, a
  follow-up, a job proposal and a trigger's carried taint, and moves
  the shim beside `Taint` in `agent.rs`.
  A checkpoint in a session file follows the same rule (#1196;
  `ARCHITECTURE.md` has what stays as it was).
- **A task's step list is kept in the memory store and shared by its
  runs and chats** (#1197, #1201, #1206, #1209, #1210, all merged
  and installed 2026-12-22; HISTORY has the entry). It is compiled only with `memory-prototype` and needs `[features] memory` and a
  store at schema 10. A `tasks work` run stores its `todo` list under
  the board task (`TaskMemory::bind_task_steps`, `finish_task_steps`,
  `SessionMemory::bind_task_steps`, `steps_key`), and the workflow
  keeps a link to it (`Workflow::memory_steps`, `StepsLink`). A
  remembered web chat stores its own list (`WebSteps::begin`, held by
  `OrdinaryMemory`), and a chat opened on a task from its card writes
  that task's list (`WebSteps::begin_task`). A run or chat that has
  written no list of its own picks the stored one up
  (`TaskSteps::pick_up`, `TodoTool::pick_up_board`): private data is
  armed, outside content too unless every session that wrote the list
  reads clean (`StepTaint`, `reader::writer_taint`), and that taint is
  appended to the session file before the words reach the tool. A
  step whose check an earlier session declared is completed only when
  that check passes (`BoardCompletion::settle`, `CHECK_REQUIRED`). The
  card reads the stored list when the current conversation has
  written none (`read_task_steps`, `task_plan` in `serve/board.rs`),
  behind the same warning and button as before, on the list's own
  taint (`planGate`). The transcript is written as before. Open in
  it:
  - **It has not been checked against the live store.** Four
    real task transcripts hold a `todo` call since (2026-12-27), and
    nobody has read back what was stored, picked up or drawn.
    Once a real chat turn has recorded cleanly, delete the copy at
    `~/.mecha/memory-backup-before-planning-20261221`.
  - **The 500 ms bound on a stored read is untested on real
    transcripts.** The card's read (`stored_steps` in
    `serve/board.rs`) and a web chat's bind (`WebSteps::bounded_read`)
    give up after 500 ms, and reading a list's taint walks each
    writer's session file (`StepTaint::of_session`).
  - **A task transcript reopened only through the conversation drawer
    does not write the task's list.** The web chat binds to a task's
    list only when the conversation was opened on the task, which is
    what claims the workflow run (`ws.task` in `serve/chat.rs`).
  - **The chat's own steps panel shows a picked-up list with no
    warning or button.** The card gates stored words (`planGate`);
    the panel in `Chat.svelte` draws them as they are.
  - **Any `MECHA_SESSION_KIND` mark switches step storage off**
    (`SessionMeta::admitted_by_default`,
    `SessionKind::test_override`), so a run marked `driven` stores no
    steps. Whether it should is the owner's to rule.
  - **A failed inherited check leaves a stale result on the page.**
    `BoardCompletion::settle` rewrites the `todo` result to an error
    after the batch, and the result already streamed is not replaced.
- **The Autopilot page filters, groups and searches finished runs**
  (#1200, web only, in the installed bundle; `finishedView`,
  `emptyLine` in `web/src/lib/autopilot.js`). A schedule's finished
  runs fold into one group, led by its worst unseen run, under a
  filter bar (All, Problems, Done; one schedule; a search on the
  name). Open in it: "All runs", paging back through the whole
  run log. The page reads one bounded feed (`TASK_ROWS` in
  `serve/background.rs`), so it needs a server addition.
- **D2 and D3 of `AUTOPILOT-DESIGN.md` §9 are settled and installed.**
  D2 ended as no rating at all: the owner changed the ruling on
  2026-12-19, so no surface asks for a verdict and reading a result is
  its own record (`VerdictStore::mark_read`). D3 (retry a scheduled run
  only when no model response came back, at 5, 15 and 30 minutes) is
  `trigger::retry`; the installed binary retried a failed slot once, in
  a scratch home against an unreachable model, and no real schedule has
  failed that way yet. In `WORK-MANAGER-DESIGN.md` §12, W7 asks
  for nothing to be built, and W6 puts the holding reply after the
  Reply owed lane has been used; the lane is installed (#1245). D10 to D12
  were ruled on 2026-12-20 and are built (a failed manual run rings, a
  parked question can be dismissed, a run that read outside content
  never goes quiet). No decision in `AUTOPILOT-DESIGN.md` is open. W16
  to W23 of `WORK-MANAGER-DESIGN.md` §12 were all ruled on 2026-12-20
  and are recorded in §12 since #1172 merged on 2026-12-22.
- **A task run recorded by a build before #1122 reads `unknown` in the
  feed**, for as long as it stays in the window the feed reads.
- **A torn line in the notification log survives every cut**, and the
  doctor names it without a remedy. Two hazards sit beside it. A build
  from before #1122 skips the `Entry::Retired` line a cut writes and so
  counts too few posts; do not downgrade across #1122. And a cut writes
  the lines it cannot name last (`Fold`'s `other`), so a later build
  that adds a line whose place in the log matters would find it moved.
- **Do not downgrade across #1164 either.** A build from before it
  skips a schedule-log row whose stop cause is `truncated`, so it
  takes an older slot as the last one run and fires that schedule
  again (`trigger::RunRecord`, `TriggerStore::last_slots`).
- **Small:** the refusal in `serve/results.rs` runs after the verdict store is
  opened; `TASK_ROWS` assumes the board's order; a release refusal in
  `closure_guard` names one field where a draft sets several, and no
  longer hands back the `mecha tasks set` command for a status-only
  change.

**The concept graph (2026-12-17).** Steps 0 to 5 of
`CONCEPT-GRAPH-DESIGN.md` §13 are merged: the pattern language, the
per-call record (in the appraisal entry), the design, the census,
forgetting, the evaluation contract and its arithmetic, the split
manifest, and prediction records with scoring. HISTORY has the entry.
The installed build (`4ac27f2e1`) has all of it but the last two pull
requests; none of the evaluation code has a caller. Open work:
- **Paused on 2026-12-18 (the owner's ruling), after census version
  3.** `census::version3` is built to `CONCEPT-POINT-DESIGN.md` §2 to
  §6 (the run as the episode, a point at every batch boundary, a
  scheduled firing as its own unit) and printed beside version 1. Run
  once, it still reads thin: most units are firings of one scheduled
  prompt, and a failed next batch is rare, so the test floor of five
  failed outcomes and the smallest gain are far off at the present
  rate of use. Nothing past the census is built until a later run
  reads otherwise. Run `mecha sessions census --json` about monthly;
  the counts are not written here.
- **Step 6, the miner, is half built.** Its search is merged
  (`concept_search::search`, #1137): a pure function over points handed
  to it, with no caller. Its driver, which reads sessions and takes the
  named exception to "provenance gates learning" in `CLAUDE.md`, is not
  started.
- **`CONCEPT-POINT-DESIGN.md` is a proposal with open gaps.** The owner
  ruled the run and the batch point in direction; the firing as a unit
  and the file-time rule for old outcomes are the author's, and the
  second admits more than half of what version 3 reads, so it needs a
  ruling before anything is mined. Its §8 lists four gaps left open at
  the pause. Floor groups are not in the census yet.
- **Every threshold in `CONCEPT-EVAL-DESIGN.md` is the author's
  proposal**, as is the rule that a generation never predicted is
  retired by the next cut. None is ruled.
- **A torn, oversized or changed-while-read transcript stops the group
  walk** (`read::Stores::for_groups`, strict), and so stops a cut. A
  `session::Record` variant the reader does not know counts as torn.
  The driver's report must name a refused walk.
- **`Snapshot::strays` erases rows of sessions not in the groups it is
  handed**, so a caller must hand whole groups.
- **Schema version 11 was changed in place twice** (`graph_generation`,
  then its `retired` word), on the ground that only tests call
  `Memory::enable_concept_graph`. Check that again before a third time.
- **Small:** `GraphRef`'s field is visible across `memory`; the grouping
  test no longer covers a file where a store directory should be; two
  `hold::tests` fail now and then under a full local suite and pass
  alone; a test in `mecha-cli/tests/followup_correction.rs` failed
  once on a Mac on 2026-12-22 and passed when run again.

**Appraisal refactor (2026-12-17).** The label, valence and lessons are
gone, each tool call is recorded, the repeat notice is off with
detection kept, and `mecha sessions calls` reads the call rows; HISTORY
has the entry. Since then (2026-12-19) a run that ends in an error
records its class, each repeat crossing is a record, and the report
derives emotion readings from the stored conditions (`emotion.rs`);
HISTORY has that entry too. Installed (`d07edb08a`, 2026-12-20): all
of it, the repeat record and the readings (#1150) included. Open work:
- **Nothing acts on the call report or the readings yet.** They are
  observational by design. The next step is the control call that
  records and delivers nothing (#1162 and its follow-up #1179,
  installed at `e7a0c7e35` on 2026-12-20 and on since then: `[agent]
  control_call = true` in the live config, which is in no repository).
  The key arms nothing by itself: both call sites are compiled only
  with `memory-prototype`, which this machine's install has, and a
  build without the feature takes the key and says nothing.
  It runs on `mecha run` and on typed turns of a kept web chat. Read
  the control rows after a few days of real runs, then the first
  delivered control, recall, as a paired experiment. Three review
  minors of #1179 are owed: the wording of `sessions appraise -n 0`,
  the untested `user` clear path in `web/test/chat-catchup.mjs`, and a
  redundant arm in `persona_chat.rs`.
- **With `control_call` in the config, a mecha or mecha-mail built
  before #1162 fails to parse it** (`unknown field`), so neither can be
  downgraded past #1162 on this machine without removing the key.
- **#1150 must reach both machines together**: a build without it
  refuses a memory-marked chat whose file holds a repeat line.
- **Regret and goal drift have no detector**, and guilt reads a denial
  only; the owner's edit or rejection of a draft and a correction
  mid-run are not read yet. Entering the readings into replay priority
  is owed as an experiment (owner, 2026-12-15).
- **A late success whose message was compacted away stays pending** in
  the report; the host writes no record for it (`land` in
  `serve/late.rs`).
- **`appraisal::of_session` still falls back to `boredom_notices`** on a
  row without `boredom_rungs`, where `sessions health` and the call
  report leave such a row out. New rows are unaffected.
- **`LoopGuard::REFUSED_REPEATS` is still `STILL_STUCK + 1`**, a number
  chosen so the notice came first; with no notice it has no reason.
- **`levers_off = ["boredom"]` in an experiment now compares nothing**
  the run can feel: it switches off detection only.
- **`sessions health` still observes the router** before it reads
  (`Command::runs_a_model`), unlike `calls` and `census`.

**The calendar page (2026-12-15).** Steps 1 to 4 of `CALENDAR-DESIGN.md`
§7 are merged and deployed (`3d59ed38f`), step 3's three layers among
them (due tasks, scheduled jobs, pending); the pending layer has one of
its two sources. HISTORY has the entry. Open work:
- **No write from the page has met a real calendar.** Create, edit,
  delete, repeat rules, *this and all following* (the cut, the new
  series, the put-back on failure), guests and drag are tested against
  fixtures and the providers' documented behaviour only. Graph's
  `Prefer: outlook.timezone` on a Windows zone name is the least certain.
  The first real use should be a throwaway event on each account.
- **Triage's dated threads are not on the page.** The pending layer draws
  only staged `calendar_create_event` drafts; §3.2 lists dated threads
  too.
- **Not built:** step 5 (Prep); drag in the month view and on all-day
  bars; a dashed pending block in the month view and the phone list (it
  is an ordinary chip there); the mecha layers' ticks across a reload.
- **The mecha layers ride on the events read.** With no calendar answer
  at all, due tasks, jobs and pending drafts are not drawn either; the
  owner may want them to stand alone.
- **Google-only gap:** *delete this and all following* leaves an `RDATE`
  after the cut on the calendar (review of #1069, minor).

**Situated appraisal (2026-12-13).** All five steps of
`SITUATED-APPRAISAL-DESIGN.md` §9 are merged, deployed and switched on on
this machine (`[agent] in_run_appraisal = true`,
builds with `memory-prototype`); HISTORY has the entry. A run started by
`mecha run` or a typed web-chat turn is appraised at its decision points
by a quarantined pass (`appraisal_run::InRunAppraiser`), each record's
expectation is judged against what the run received next
(`expectation::Judge`, nightly), and a kept record is read again when a
charter line changes (`reappraisal::reappraise_due`, nightly). Nothing
reads an in-run or a reappraised record back into a run; a clean nightly
one still reaches a later run where `Lever::PastAppraisals` is on, as it
did before this work. Open work:
- **To read, after a week or two of ordinary use:** the measures of §10
  that decide whether delivery (§6 step 3) is built. On 2026-12-13 the
  store held too little: 8 in-run records from 4 sessions since placement
  shipped (#990), two of the sessions real. `mecha distill` prints the
  line (`in-run expectations: …`), and `verdicts.jsonl` holds each verdict
  with its `why`.
- **The unplaced are out of the rate.** 42 of the first 44 undetermined
  verdicts are `unplaced`, 39 of them one web session's records from
  before `Placed` existed. `expectation::Summary` leaves an unplaced
  verdict out of `checkable` and its line says how many.
- **Lost support had a cause, and the ask is reordered for it.** The
  in-run ask wanted the judgments before the claims they cite by index,
  and a local model cited claims it then did not write, or wrote a
  sentence. On the eleven end-of-run prompts of 2026-12-12 and 12-13
  replayed against Qwen4, four replies each: 159 of 269 support entries
  named no claim as the ask was, 53 of 380 once it said what `because`
  is (#1045), 0 of 358 with the claims asked for first. Qwen3.6, which
  kept none of its support in the store, was not replayed (it was not the
  model loaded). The nightly's ask has the old order and is left alone:
  its three records since 2026-12-12 dropped none of 13. **To read:**
  `TextAppraisal::support_unread` on in-run records made after this is
  installed; a figure from before #1045 is a floor.
- **To read, the same week:** `notes_unread` on the nightly records. A
  nightly appraisal was refused whole for a hypothesis written as
  something other than a sentence (two of two on 2026-12-13, #1034); such
  an entry is now passed over and counted. If most records carry a count,
  the model writes them in one odd shape, and the sentence should be read
  out of it.
- **Reappraisal has not yet read a record.** The charter's baseline was
  written on 2026-12-13 (`charter-seen.jsonl`); the first record is read
  again on the night after a charter line is added or reworded.
- **Not built:** delivery of an appraisal to the main model (waits on the
  measures above) and gating a run on one (waits on the owner's ruling).
- **Owed:** an `unplaced` verdict caused only by a transcript that may
  have been cut short is never tried again (`expectation::judge_due`
  passes over a record that has a verdict).
- Review minors, the owner's to weigh:
  - `KeptAppraisals` holds its records and their kinds as two vectors in
    step, checked where they are read and not made one.
  - `memory-session appraisals-backfill`'s skip of a reappraised copy is
    not driven through the binary.
  - `reappraisal::read_under` takes the charter ledger to be in time
    order, which a clock stepped backwards would break until the next
    charter edit.
  - The store's copy of a reappraised record keeps the first writing's
    `goals_unjudged`; nothing reads it from the store.

**Image learning (2026-12-14).** Steps 1, 2a and 3 of
`IMAGE-LEARNING-DESIGN.md` §9 are merged and deployed, and the feature is
switched on on this machine (`mecha features enable image_learning`);
HISTORY has the entry.
The owner's taps are recorded (`imagelearn`,
`mecha-cli/src/commands/serve/verdicts.rs`), the
picture card's Regenerate is Redraw and asks why, and a new picture's
people are counted on a server that can segment, which this machine's
could not until 2026-12-12 (`doctor::check_image_segmentation` now says
so). Open work:
- **To read, from 2026-12-20:** the manifests' `people_check` on pictures
  drawn in real use, with the owner's LoRA. A restage that counts a person
  too many is drawn again at fresh seeds (IL15, `imagegen::Again::IfRight`),
  and on a replay with no LoRA that fixed 4 of 9. `seen` and `kept` give
  the fix rate, and `layout` how far the room moved. One redraw, not two,
  is the fallback if the wait is not worth it.
- **Not built: the rest of step 2.** A Redraw's reason is recorded and
  does not change the draw. `extra_person` needs no action of its own
  (the count is it); `body` has 12 marked pictures and the other four
  reasons 1 between them (`not_asked`), so none can be measured against
  a plain Regenerate yet.
  IL11's deliberate variation is not built either.
- **Counted, and nothing done with the count:** an edit of a picture (a
  retouch, a masked edit, a restage or a placement onto a room photo, a
  re-shoot) and a layered build are counted for the record alone
  (`imagegen::Again::RecordOnly`, the row's `record_only`). Run afterwards
  over the pictures on record, 12 of 112 such one-person pictures counted
  over. Whether one counted over is said, or drawn again, is a decision
  for after the manifests are read; an edit of a picture nobody has named
  the people of is still not counted.
- **Step 3 built, and its first read is in** (`imagelearn::calibrate`,
  `mecha imagelearn calibrate`; the design's §9 has the table). The judges
  (`picture_judges`, `Judge::ALL`) were read on the 102 pictures rated in
  the first two days. SAM's count, a judge since #1056, is the one that
  clears the proposed bar (IL16, which the owner has not ruled): it caught
  19 of 21 `extra_person` pictures and flagged 6 of 68 liked ones. The
  vision model's people count caught 21 of 21 and flagged 9 of 68;
  identity by `face_id` called 8 of 51 liked pictures not them; a clause
  read as not shown flags one liked picture in three. The table gates
  nothing; the only gate is still SAM's count on a new picture. To do
  next with it: run `mecha imagelearn calibrate` again as verdicts come in
  (it asks and counts only what is new), above all once there are marks
  of `not_them`, `not_asked` or `clothes`, of which there is 1. The
  readings on this machine, the 102 counts included, were made from
  branch builds before each merge, in `~/.mecha/imagelearn/judged/`; the
  installed build reads them and gives the same table (checked
  2026-12-14).
- **Deployed 2026-12-14: the judges' move and SAM's count** (#1055,
  #1056; installed with main `06e9952c1`, and `mecha-serve` restarted
  before any count, which is the order `SEGMENTATION-DESIGN.md` §3 asks
  for). The installed build gives the table with the `people_counted` row
  from the readings already kept. Not run live: the mark for a server
  that has loaded SAM alone, since the server here read as loaded; unit
  tests cover it. Small and owed: no test drives the count pass through
  the command itself, and a count has no cancel, as an upscale has none.
- **Measured, not ruled: the face-match threshold** (2026-12-14, the
  design's §6.2). At 0.35 (`picture_judges::threshold::IDENTITY_MATCH`) no
  picture passes as another library character (0 of 955 pairs), which is
  what the bank's admission wants, and 8 of 51 liked pictures are called
  not them.
  At 0.25 that is 2 of 51, with 3 of 955 wrong pairs passing. So the
  judge and the bank may want two thresholds where there is one constant.
  The owner has not said. 16 of 68 liked pictures show no face the
  detector finds, and two library portraits show none either, so identity
  says nothing about those at any threshold.
- **Not started:** steps 4 to 7 (the taste model and reference bank, the
  nightly loop and contact sheet, scene-writing, LoRA compiling). Nothing
  in mecha embeds a picture yet, though the embeddings server loads its
  picture half while image learning is on
  (`embedder::follow_image_learning`). Nothing stands for the `body`
  fault (12 of 34 faulted pictures), which is the taste model's to learn.
- **Open decisions:** IL12 (the GPU quiet window), IL13 (the pin budget,
  2,048 MB as built), IL14 (several first renders with the best shown) and
  IL16 (the bar a judge must clear before it gates; proposed in
  `calibrate::Bar`, not ruled).
- Review minors, the owner's to weigh:
  - A segmentation record that does not parse is written over by the next
    answer (`ComfyUi::segment_said`), which drops another server's entry
    until that server is asked again.
  - A "cannot" on file stays while nothing asks: with
    `[image] people_check = false` and no mask asked for by words, the
    doctor keeps saying it after the server is mended.
  - `Again::keeps`' two rules give the same answer in every state the loop
    can reach today, since a first count two or more over stops it
    (`FAR_OVER`). They are kept apart on purpose.

**Qwen4 on two slots (2026-12-10).** Merged and deployed (#970, #972);
HISTORY has the entry, and the machine's state is under "Environment as
left". Two things are open:
- **Not yet run:** `mecha model add qwen4-35b-a3b-uncensored` end to end.
  The fetch, verify and install path is the shared one; this entry has
  never been through it.
- **Being watched:** the router's prompt-cache evictions with two slots.
  The Qwen4 presets set no `cache-ram`, so they run at llama.cpp's own
  default of 8 GiB, where the production presets set 16,384. Whether that
  is enough for two 262,144 slots is not measured.

**A reply's review names who it reaches, and the owner can change it:
installed, the shared card and the draft on its thread included; not
yet used on a real reply.** An Outlook reply the owner approved went to the owner
(HISTORY, the 2026-12-13 to 12-16 entry). #1057 fixed that case and
#1059 made a chat say what became of its drafts; neither showed the
recipients before approval. `DRAFTS-HOME-DESIGN.md` is the design, with
the owner's rulings D1 to D9 (#1058, merged `9f2f9f8e2`); its §6 is the
build order, seven steps.
- **Step 1 is merged**: the recipients named on the web cards and the
  release held to them (#1083, merged `548274772`, the mail server and
  core; #1085, merged `fd55578aa`, the cards, their route, and
  `mecha outbox approve --expect-recipients`). A held reply follows a
  `Reply-To` (D9) and the card says so.
- **Step 2 is merged**: To and Cc editable on both web cards, kept in
  the reply's arguments as `recipients` (D8; #1107, merged `12089a612`,
  core, the release gate and the mail server; #1109, merged `f736ad039`,
  the cards and `review::save_recipients`). HISTORY has how it holds.
  A later install keeps the order above: an older `mecha-mail` does not
  take `recipients`, and the release then refuses the draft and sends
  nothing. The card was seen only in a headless browser against the
  demo build.
- **Both steps are installed** (06:20 UTC 2026-12-16, main `c5a0ac93e`):
  `mecha-mail` first, then `mecha`; `mecha-slack`, `mecha-triggers`,
  `mecha-drain`, `mecha-voice-worker` and `mecha-serve` restarted, since
  mecha reads a server's tools once, at connect; the web app rebuilt and
  served on 8443. Checked by asking the artifacts: `mecha --version`
  names the commit, each binary holds a refusal sentence step 2 added
  and the previous build did not, and the served bundle holds the card's
  "Use thread recipients". **No reply has been sent through it.** No
  test ran against a real mailbox and none was read for the install, so
  the first reply the owner sends from a card is the measure, on both
  providers.
- **Step 3 is merged (2026-12-16) and installed**: one review card on
  the outbox page and in chat (#1114, merged `47d7f55de`,
  `DraftCard.svelte` over `draft-card.js`), and a waiting reply or
  forward drawn on its thread in the Mail tab (#1115, merged
  `cc64279c5`, `ThreadDrafts.svelte` over `thread-drafts.js`; the
  outbox list's rows carry `thread_id` and `message_id`, the mail
  queue's `draft_session`). HISTORY has how it places a draft. The
  install is `mecha` and the web app; `mecha-mail` did not change.
  Seen only in a headless browser against the demo build.
- **Steps 4 to 7 are open**, all ruled. Step 4 is next: the outbox page
  moves into Mail as its Drafts list. Until it does, the note after
  Reply or Forward names the lane "In the outbox".
- **Left from step 3's review, none at the bar.** The card: the outbox
  page's `openedAt` is no longer re-armed after a save, an attach, a
  removal or a reconcile; its "loading" shows before the thread read's
  turn comes; the page's
  error is not shown while a recipient edit is open; an uncertain
  draft in chat has no Later; Escape does not close the recipient
  editor once the thread has gone stale; and `ReplyRecipients`' save
  does not call `onwrite`. The thread: the desk reads `/api/outbox`
  once for each thread the cursor lands on; `draftThreads` in
  `mail-queue.svelte.js` is never evicted; no Rust test holds that
  `serve/mail.rs` lifts `draft_session`; the list row's `message_id`
  has no reader yet; Send on the thread sends at once, with no hold;
  and the card repeats the message the thread already shows above it.
- **Triage keeps moving, and that was not ruled.** Asking for a reply
  or a forward in the Mail tab still hides the row and opens the next
  thread, as before; the draft is found by reopening the thread. A
  first cut kept the tab on the thread until the draft arrived and was
  taken out, because it broke the accept-and-advance flow. The owner
  may want it back.
- **Left from step 2's review, none at the bar:** a thread whose own
  list holds an address `mail_rules::engine::parsed_address` refuses can
  be re-addressed from the card and not reset from it ("Use thread
  recipients" answers 400); a card with a saved list offers Send before
  its thread check lands, which §3.5 rules and is not open, but it also
  offers Send for a list an editor other than the owner wrote, where
  the release refuses; `review::save_recipients`' answer to
  a draft that changed during its mailbox read has no test;
  `recipients.answers.from` is recorded and never compared;
  `carried::words` strips `recipients` and not `expect_recipients`; and
  `distill.rs`'s re-addressed arm does not ask whose edit it was.
- **Held only where a surface reads the list**: the web cards read a
  reply's recipients and pass them. The terminal can hold too, by
  `mecha outbox approve --expect-recipients`, but nothing reads the
  list for it; the TUI, Slack and a call release a reply with no list.
  And for a reply the owner did not re-address, the hold is over who
  receives it, not which message it answers; a re-addressed one records
  the message and is refused when the reply would answer another.

**Mail forwarding (2026-12-10).** `mail_forward` is merged and deployed
(#973, main `d56a5acaf`); HISTORY has the entry. Deployed 13:13Z 2026-12-10:
`mecha` and `mecha-mail` installed (`mecha --version` names `d56a5acaf`, and
`mecha tools --json` lists `mail__mail_forward`), `mecha-serve`,
`mecha-slack`, `mecha-triggers`, `mecha-drain` and `mecha-voice-worker`
restarted, and `web/dist` rebuilt and served on 8443. It forwards a message
with the attachments chosen by thread number and name, re-checked at
release. The live `~/.mecha/config.toml` routes it through the outbox:
`"mail__mail_forward"` was added to `[outbox] tools` by hand, as any install
whose `[outbox]` table predates #973 needs. `feature::write_mcp_entries`
writes the list from `feature::mcp_wiring` only when there is no `[outbox]`
table yet; otherwise it only reports the missing name
(`FeatureWiring::outbox_missing`), and every start warns about the unrouted
sender. Open work:
- **A Gmail forward can be sent twice.** `send_with_retry` retries after a
  transport error with no status, and `GmailProvider::send_raw`'s body is
  cloneable, so a connection lost after Gmail accepted a large forward sends
  the attachments again. That breaks "a retry must never duplicate work";
  `mail_send` shares the shape, which widens the fix rather than excusing it.
- **Not verified from a real chat:** a web chat staging a forward, and the
  outbox card for it. Sending was checked live on both accounts, outside the
  outbox; a routed call stages even with the interlock armed
  (`a_routed_call_stages_even_with_the_trifecta_armed`).
- Review minors, the owner's to weigh:
  - `Outbox.svelte`'s `!readThread.verified` block says the reply goes to
    the newest message, including for a forward.
  - Failures before anything could be sent are still recorded as outcome
    unknown. A `list_attachments` failure in the `mail_forward` arm returns
    through `fail(…)`, which leaves `not_dispatched` unset where `refuse(…)`
    would set it. `forward_failed` says "check Sent" for an auth failure or a
    failed `createForward`, too.
  - `native_forward` in `commands/mail.rs` repeats `setup::find_tool`'s
    prefix rule.
  - `mail_get_thread` still labels the id "Message id (for mail_reply)".
  - An inline `itemAttachment` on Outlook is numbered but refused if chosen:
    `graph_mail::draft_files` drops inline files from the draft listing.
  - `forward::forward_subject` does not fold a long subject; `mail_send` has
    the same shape.
  - The outbox title uses the thread's subject (`forwardSubject` over
    `thread.subject`), not the forwarded message's.

**Mail attachments (2026-12-10).** `mail_attachment_get` is merged (#969,
main `6573f9e29`) and deployed (main `0115e4785`, 04:47Z 2026-12-10);
HISTORY has the entry. A test-marked `mecha run` on the installed build
fetched a Gmail PDF into the workspace's `attachments/` the same morning.
That also covers `mecha serve`, because the save is `mcp::saved_files` in
mecha-core, which every front end shares. Open work:
- **Not clicked in a browser:** the web chat's Download link for a fetched
  attachment.
- Two review minors, the owner's to weigh: `mail_attachment_get` is missing
  from `ITEM_OPS` in `item_ops_declare_the_single_account_and_never_a_configured_one`;
  and when a provider omits an attachment's size, the 25 MB check runs only
  after the download (core's own cap still refuses the save).

**Jobs from the web (2026-12-07).** Steps 1 to 4 of
`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Jobs from the web are merged and
deployed (#937, #938, #940, #944, #945, #950, #951, #952; main `660b698f9`,
installed 2026-12-07 with the monty 1.7.0 worker #949 needs): a finished
job's result in Review, the Jobs tab (moved into Autopilot → Schedules by
#1199, installed 2026-12-22), a task card's *run in background*, a
chat reply's *Schedule*, a background run that outlives a restart of
`mecha-serve`, a second tap that continues the task's conversation, and a
conversation's proposed job. HISTORY has the entry. Open work:
- **Step 4, the model-proposed job (`propose_job`), is deployed and not yet
  used.** Not verified: a real model calling the tool; the Proposals → Jobs
  pane and the Jobs row's *proposed* chip in a browser. It came on with
  `followups` (no switch of its own; `mecha features` reads `proposed_jobs
  on`, seen 2026-12-07). Left open, each a choice rather than a defect: a
  chat's auto setting has a ceiling only on jobs proposed after reading
  outside content (`review_policy::AUTO_JOBS_AFTER_OUTSIDE`), and none on
  the rest over a long conversation (`proposed_jobs::settle_auto`); no
  measure of
  whether accepted jobs were useful; an auto-accepted job is announced only
  in its chat; the demo fixtures have no proposed-jobs row.
- **Auto accepts proposals made after reading outside content** (the
  owner's ruling, 2026-12-07; `TRIFECTA.md` §A proposed job has the cost).
  Not verified: a real run of a job carrying `Trigger::prompt_taint`
  refusing a fetch once private data is in it; the *read outside content*
  chip in a browser. Left open, each the owner's choice: there is no
  gesture that clears the mark once the owner has read an auto-accepted
  job's prompt; a job the owner accepts by hand still runs from a clean
  start; and a job auto accepts from a conversation that read private data
  but no outside content carries nothing (`JobProposal::carried_taint`).
- **None of it has been used for real yet.** Not verified: a task run
  started from the card against the live board and model; a live run
  surviving a real restart; a picked-up run avoiding work already done; the
  line a task's chat shows when the board's conversation was not continued
  (`task_earlier`), in a browser.
- **The card's *chat* still loses the board's link over a transcript it
  cannot read.** A named transcript that exists and does not load gets a
  new conversation silently, and the board is moved onto it; `tasks work`
  refuses in that case (`tasks::can_pick_up`) for exactly that reason. Left
  from the review of #951, minor: refusing means the card's *chat* fails
  until the file is fixed.
- **Left from review, each minor:** `mecha workflow resume` opens
  with the hand-over's wording; a parked question survives a pick-up and
  only the button guards it; the 20 s start window (`mail::spawn_announced`)
  was not timed against a real start; the Jobs form's `set_enabled` has no
  test and a failed preview dead-ends Save.

**Always-on work (2026-11-23).** Follow-ups and the GitHub collector are on
in the owner's config (`mecha features`, 2026-12-06), the collector's
`~/.mecha/github/repos.toml` names repositories (seen 2026-12-06; without it
the feature reads unready), and its daily timer is installed
(`mecha-github-collect.timer`, seen 2026-12-06).
Follow-ups still need `[outbox] tools` to name the send tools, or a due one
records "no outbox route" and only reminds. What the earlier list carried as
open has shipped and is in HISTORY (#902 to #914). Open work:
- **No follow-up has been woken and answered yet** (`mecha followups
  measure`, 2026-12-06), so the acted-on measure has nothing to count.
- **GitHub board:** conda and container counts
  (`GITHUB-DASHBOARD-DESIGN.md` §7, step 5).
- **The vault: installed, a fetch has worked, and its gate is not passed**
  (`VAULT-DESIGN.md` §9, rulings V1 to V20; HISTORY has what shipped and
  the first run). The gate is a real invoice landing in a chat. What is
  installed and on is the dated entry under Environment as left ("The
  vault is on the box"); no statement has been marked there yet. What is
  open, in the order it has to happen:
  - **The end-to-end run, which starts with the owner.** Mark a statement
    mail in the web reader (or run `mecha-vault need` for a month), then
    ask a chat for that month. Nothing of that has run; the fetch that
    worked was the owner's own command, outside any chat. The gate is
    more than the invoice arriving; `VAULT-DESIGN.md` §9's table has all
    of it. Among it: the invoice matches its charge to the cent, a
    canary token appears in no transcript, log or session record, and
    with `block_sends_after_private` on the call is refused and says
    why. The canary became checkable only once a real token was in the
    vault.
  - **A paged list cannot be finished.** The first vendor's definition
    asked for pages, and the fetch failed after the first page, "there is
    no list where it says". The entry's use count read two, so the first
    page parsed. The guess, unconfirmed because the vault keeps no
    response, is that past the last page the vendor answers with no list
    where the definition looks for one. The owner placed a one-page
    definition and that fetch worked, so only the paged case is open. Three
    ways to fix it were put to the owner, unanswered: leave it and name
    the page in the error; read a missing list on page two or later as
    the end; or let a definition say how its list ends.
  - **The vendor definition** stays outside the repository, where V18 says
    such files live. The text a statement shows for the vendor and
    whether a month's use is charged the month after are still the
    owner's to confirm; the token's scope was enough for the list and the
    PDF.
  - **The mail reader's panel** (`MailStatement.svelte`) has still never
    been opened in a browser, and `statement::read` has not been run on the
    owner's real statement mail. Cheaper than waiting for the end-to-end
    run: check the reader's month-first dates and its table handling
    against what step 0 kept in its chat's folder.
  - **Whether a month needs a "this is all of it"** (`VAULT-DESIGN.md`
    §11, O12, with the choices). A month's list is every vendor its marked
    mails showed (`Marked::need`), and nothing says the last mail has been
    marked, so after the first mark the vault's list may be short for the
    month. The owner's call, best made once the first real statement shows
    whether it comes as one mail or several.
  - **V20 needs no code here.** A charge newer than the list is gathered
    with the mail tools mecha has, and using them for that unasked is the
    reconciliation skill's, which is step 4.
  - **No user page** in `website/docs/` for marking a statement and
    fetching a month. Owed after the first real run, so that it describes
    what happened.
  - Minor, from review, unfixed: taking a mark back names no list, as
    marking does (it can only shorten one); two `mecha serve` processes on
    one home are not held apart (`TELLING` is one process's lock); a
    descriptor matches as part of a longer word, which errs toward
    "needed"; dates are read month first, so a statement that writes the
    day first would be misread; Escape does nothing inside the panel; the
    panel's `<form class="row">` shares a class name with `MailDesk`'s
    Enter guard, harmless while `isTyping` runs first; the relay ignores a
    cancel; kept invoices are not encrypted at rest.
  - Invoice recipes in a browser (the invoice part of steps 2 and 3) and
    recipe repair (step 4) are not started. The browser service, filling a
    sign-in and the emailed code or link are built, for signed-in sites
    only; the next item has what is open there.

**Browsing and signed-in sites (`BROWSER-DESIGN.md` §10,
`SITE-SESSIONS-DESIGN.md` §4).** `browse`, `browse_site`, a passkey for each
held request (#1297) and emailed sign-in (#1300) are merged, and mecha's half
is live since the install of `b3cfbecc5` on 2026-12-28; HISTORY has the entry.
Open work, in the order it has to happen:
- **The vault's programs here are older than mecha.** They were built from
  #1292. Until the owner runs `scripts/vault/install.sh` with `--binary`,
  `--relay` and `--site`, a held request and an emailed sign-in do not work,
  and a link that opens a new tab never opens in a reading (fixed in #1297).
- **No real site has been read signed in.** Every measurement is against our
  own test pages, in a bare Chrome and in the installed units. The first site
  must allow automated access in its own rules.
- **No real sign-in mail has been used**, and `VAULT-DESIGN.md` §9's
  three-day passwordless gate has not run.
- **Emailed sign-in goes to the owner** for an Outlook address (Graph cannot
  show the headers are complete), a code printed with a space or a dash, a
  link through a tracking host, and often a four-digit code, since a year in
  the mail is a second candidate.
- **Not run:** two chats on one site at once, and x86_64.
- Minor, unfixed: a schedule's start can wait 120 s for the vault
  (`sites_to_read`); `read_step` can drop an open reading without ending it;
  a proposal released in a terminal with no web app open waits its fifteen
  minutes; a refused request is recorded as let go (`Reads::take`);
  `emailed::wait` drops the mail server instead of closing it; no test
  covers a save that fails between enrolling a site and removing its unused
  password.
- **Not built:** `download` in the open browser, a browse-only schedule
  carrying its last answer (`BROWSER-DESIGN.md` §10, step 6), a screenshot on a held
  request's card, unattended writes waiting in Needs you, and a weekly count
  of holds.

**Work notes and past attempts (handed to web chats and board tasks).**
#1272, #1282, #1290 and #1291 are merged and live since the install of
`63ffa6b9d` on 2026-12-28; HISTORY has the entries and
`WORK-NOTES-DESIGN.md` the design. Its §12.3 step C is built; deleting the
episode and concept hand-overs is separate and waits (below). Open work:
- **No live hand-over has been seen**, in a web chat or a task: no real one
  had run on these builds by 21:00Z on 2026-12-28. A serve log line `could
  not read work notes` means a search failed.
- **How much the notes help a task is unmeasured.** #1301 (open) is the
  instrument, design in `MEMORY-BENCHMARK-DESIGN.md` on its branch: arms
  `none`, `recall` and `recall_notes`, and a development family of made-up
  tasks. It has never been run on a model, and the held-out family is not
  written. A failed note write or search drops trials from the pass rate, and
  only the recall arms can lose them, so count failed rows per arm first.
- **The episode and concept hand-overs stay until that is read.** They look
  unused and are not: they are the memory experiments' arms
  (`eval/memory-*.toml`), and `work_notes/writer.rs`, `attempts.rs` and
  `census/` use parts of them.
- **Left from #1291's review:** `span_recall`, when the model asks, matches
  an attempt by likeness alone; `Spans::retraced` drops its queued reminder
  when the store cannot be read; `Spans::due` is never pruned; and a run with
  `MECHA_SESSION_KIND=test` on the real store deletes attempt vectors.
- **A task that gets its first notes partway through is not told that page
  fetches are now refused.** `fetch_notice` covers a start, a resume and an
  answer. Most task notes wait for the first outside read, so they arrive
  later; the refusal itself then explains.
- **Many tests still write a script by hand and run it at once**, which can
  fail with "Text file busy" in a full parallel run; a rerun passes. The ones
  seen failing, and code mode's launcher, use `flock::write_script`. Move
  another when it fails.
- **Whether a note beats a passage is unmeasured.** Notes rank first and
  there are two places, so in the replay notes took both in 15 of 32
  hand-overs. Compare passage recall with and without notes on the held-out
  probes in `WORK-NOTES-DESIGN.md` §8.
- **About half of the notes handed over in the replay were useful**, by one
  unblinded reading of the messages the rule was chosen on. A button's own
  words ("Edit images/…", "Regenerate …") match poorly.
- **Steps D, E and F, the `note` tool, the topic index and the Notes page**
  are not started.

**The nightly memory backup (#1293, on since 2026-12-28).**
`mecha-memory-backup.timer` runs `mecha memory-session backup-home` at 06:00
New York time and keeps seven copies. Open work:
- **It is on the same disk as the store**, so it does not cover losing the
  disk. A copy elsewhere would carry the key and is the owner's decision.
- **`restore-home` has never put a real backup back.** Tests cover it on
  made-up stores. A backup opens only at the mecha home it was made in, and
  a restore brings back chats forgotten since.
- **A copy made while the clock was far ahead is never pruned**, takes one of
  the seven places and keeps `mecha doctor` complaining
  (`memory_session/backup.rs` and `check_memory_backups`).
- **Smaller:** the mode of an existing `memory-backups/` folder is not
  checked, a failed prune reads as a failed backup, and `restore-home` lists
  the oldest first.

**Recall (on in the owner's web chat since 2026-11-17).** `[features] recall`
hands a web chat clean passages from earlier chats and runs.
`mecha features` shows what the index holds and what it has kept from chats.
Outside passages stay held until something can clear them. Open work:
- **The offline screen.** It is on the unpushed branch `feat/recall-screen`,
  with `mecha sessions screen` and a made-up set in `eval/recall-screen/`.
  On the owner's index it flagged 134 of 782 outside passages; most of the 24
  owner-side flags are likely false alarms. On the made-up set it missed
  every plainly worded false fact. Whether it filters, clears passages, or
  gives way to corroboration or the owner's own marking is the owner's call.
- **Promotion and pruning (§11.2 and §11.3).** Parked by the owner until there
  is more data. A research summary is in the memory notes, not the repo.

**Latest durable-planning qualification (2026-11-11):** the opt-in CLI task
profile supports owner Task creation, ordered model Plan updates and authenticated
restart/resume in Mecha memory. Actual CLI tests passed locally and on Spark,
including a real post-commit process kill that stays pending without native
evidence. Local workspace suites passed 6,513 default / 7,455 memory-enabled tests
(25 / 30 ignored), both all-target builds, strict all-feature Clippy and fmt;
standalone memory passed 456 tests. Spark passed 50 required-backend tests with
skips disabled. See HISTORY and the user memory documentation for exact scope.
The web task adapter, existing graph task-board/mail migration and cross-session
task selection remain open; this is not production activation or a model benefit
claim.

**Ordinary-run integration (qualified 2026-11-10, opt-in prototype):** fresh one-shot
`run --episodic-memory` now connects the existing Agent loop to source-linked
observation capture and guarded lexical recall through `memory_session`. Host-only
`memory-session init|retry|forget` use an explicitly selected encrypted store.
Task success is NotEvaluated; assistant reasoning remains audit-only in original
JSONL. The first profile permits only selected direct file tools and goal_context,
refusing incompatible execution profiles before provider startup. See HISTORY
for qualification, including the independently audited two-session resident-model
mechanics trial, and `website/docs/features/memory/index.md` for the command.

**Dynamic context and encrypted CLI chat (2026-11-10, opt-in prototype):**
`--dynamic-goals` preserves owner-input and charter versions in CLI chat and TUI.
`serve --dynamic-goals` now forwards the explicit flag through `ChatState::build`
into the follower options, preserving it through provider rebuilds. The dynamic-goals flag alone does not
attach encrypted memory to web chat. The owner-authored charter file remains current authority.
The separate `chat --episodic-memory FILE --dynamic-goals` path now attaches the
explicit encrypted store to local recorded CLI conversations. `ChatMemory`
reserves each turn before execution, retains only its new originals, and seals an
immutable native transcript prefix with prior dependencies. Authenticated resume
requires the same store/workspace and retained contiguous chain. Ordinary execution loaders
refuse marked transcripts; historical Stop/Error replay uses recorded answers,
and Live replay refuses before router/provider setup. Context-only observations do not manufacture confirmed
goals, and task success stays NotEvaluated.

Read-only `sessions show` uses strict transcript parsing without the execution
resume gate, so memory-attached history remains inspectable in default builds.

Live dynamic-goal provider-pause continuation remains unsupported and now
refuses explicitly before another request or tool dispatch. Request-only goal
evidence cannot be reconstructed as an unchanged server continuation merely by
appending a user turn. Ordinary non-dynamic pause handling and recorded historical
replay retain their existing behavior. Memory chats still apply their normal
incomplete-capture stop; this is not permission to resume an unsealed turn.
The legacy `questions answer` and `tasks work --resume` paths also refuse these
versioned sessions explicitly. Preserving their delegated authority alongside
dynamic owner-input versions is still integration work, not a flag workaround.

Focused tests and the real CLI authored-transport trial passed: three retained
turns across changed goals/charters and restart, exact six-request historical
replay, default-off control and five pre-provider refusals. Independent source
review has no remaining major/medium finding. The authenticated-web checkpoint passed full workspace suites with
6,493 default / 7,334 memory-enabled tests (25 / 30 ignored), both all-target
builds, strict Clippy and actual CLI/web smoke workflows. The required Linux
backend set passed 49/49 with skips disabled; standalone memory passed 408/408.
HISTORY records the bounded model diagnostic, including its strict
format failure and control-tool deviation. Neither this CLI opt-in nor successful
storage establishes production/private-data readiness.

**Remaining ordinary integration:** TUI memory attachment, safe long-chat
compaction, broader tool coverage, live resource-state appraisal and automatic
learning selection/scheduling. In this first chat profile, incomplete or
noncompleted turns, compaction, overflow and unavailable capture stop further
memory-enabled execution. A complete seal can retry storage admission; missing or
ambiguous unsealed evidence requires a fresh chat. The V4 task profile separately
recovers complete native bytes authenticated by its prepared fingerprint, without
executing tools. Transcripts are bounded to 4 MiB,
with smaller per-passage and context limits. Oversized tool inputs now retain
explicit omitted-content metadata, exact native pointers and full-input digests;
tool results above 4,096 bytes still withhold capture. External files, key loss
and deletion-authority recovery still need operational qualification.

Explicit `memory-session sources|learn` reuses native concept induction/rumination
for authenticated one-shot captures; `learning_run_sources` and `learning_sources`
still read that protocol's seals. Chat-turn selection for learning is not yet
connected. Concept delivery in ordinary recall and exact citation-pointer use remain gaps: the earlier chronological pilot retained a
concept but delivered it in none of four adaptive decisions, and withheld all
eight decision captures above the old 1,024-byte argument bound. The adapter
now retains oversized-input metadata; that historical pilot has not been rerun. Its authored
three-arm runner is a development comparison; held-out task families, general
experiment controls, another harness adapter and useful-transfer evidence remain
open. Keep the independent owner graph and production runtime unchanged.

**Selected graph CLI integration (2026-11-10, default-off):**
`chat --memory-graph-server NAME` now binds one enabled owner-global graph reader
surface to a V2 private attachment. `prepare_selected_graph` freezes the effective
launch before spawn; chat preflight authenticates the saved lease/source chain and
compares launch identity, then actual descriptors, before provider preparation.
Only selected `kg_search`, `kg_entity` and `kg_task_list` reads enter the registry.
Exact native output provenance and cumulative taint remain required. V1 bytes,
the observation protocol and SQL schema are unchanged. Retry/forget never run MCP.
The authored actual CLI workflow passed four retained turns, exact graph snapshot
recall across changed goals/restart, external failed receipts, large-result
withholding and thirteen refused starts. It never started an unrelated server.
Final runtime qualification passed on isolated Spark. Direct bwrap startup and
execution share a frozen filtered environment; loader controls and unqualified
scoped limits refuse. The prototype remains default-off and is not installed in
production. Selected Landlock is source-supported but has no selected-live trial.

**Retrieval-quality gap:** the first graph smoke's generic `Cedar` query ranked
three shorter query invocations above the longer returned results at limit three.
No source was lost. A result-specific term yielded exact snapshots with unchanged
source assertions. Preserve this failure as a retrieval evaluation case; the
mechanics pass is not evidence that action/result ranking is solved. Do not infer
a global result-first ranking policy from this one authored case.

**Authenticated web memory (2026-11-10, default-off):**
`serve --episodic-memory` supplies an explicit fixed local profile. Memory + owns
one runtime/reader/lease per conversation; V3 web ingress does not broaden CLI
V1/V2 authority. Actual HTTP and compiled-browser workflows passed creation,
exact typed text, changed-context recall, Stop, page reconnect and authenticated
history resume after server restart. Retention status stays separate from task
success. Unsupported routes and native mutation refuse, including without a chat
runtime or memory feature. This is typed text/local tools only: no web todo,
graph MCP, voice, uploads or compaction yet. SQLCipher does not encrypt native
transcripts or recovery sidecars. The user-facing command is in
`website/docs/features/memory/index.md`; full evidence and review fixes are in HISTORY.

**Remaining daily-use increments:**

1. Extend durable task memory to the owned web runtime, then migrate board
   consumers. The opt-in CLI task-chat path now persists session-bound Tasks and
   versioned Plans in encrypted schema v10, restores check declarations after
   restart, and reconciles database receipts against durable native audit.
   `TodoTool::with_memory` restores the actual database snapshot; native JSONL is
   audit/replay evidence, not task authority. The local-only profile preserves
   declared checks as Skipped. Remaining work: web/TUI integration; board
   closure, follow-up and delegated updates; manual mail capture and automated
   mail-rule TaskSink integration; cross-session task selection; and realistic
   operation-ledger volume/cost qualification. Several existing consumers bypass
   the CLI and call graph tools directly. Keep owner closure separate from model
   step completion and verified outcomes; preserve old graph IDs as historical
   pointers. Do not treat Mecha TaskRefs as graph nodes, introduce implicit dual
   writes or fall back to graph when Mecha storage is unavailable.
2. Safe long-chat compaction. Bind summaries/rewrites to original evidence,
   dependencies, goal versions and taint; force compaction/restart/interruption
   tests before permitting continued memory-enabled execution.
   Include decision-record growth: current bindings retain both full wire messages
   and pre-projection conversation messages on every provider call. Repeated
   prefixes grow quadratically; bounded prototype caps do not make this suitable
   for daily long chats. Design a versioned, deduplicated representation and
   measure replay cost before raising limits; do not discard exact request
   evidence merely because a digest exists.
3. Broader tool/result capture, reliable retrieval and the separately listed
   learning bridges, followed by realistic private-data/recovery qualification.

Recovery, source withdrawal and permission checks are exit gates on every slice.
Owner personal data remains independent; no graph migration or production cutover
follows from authored tests. The implemented graph contract is in
`superpowers/plans/2026-11-10-readonly-graph-memory-chat.md`; the source-audited next
web contract is `superpowers/plans/2026-11-10-authenticated-web-memory-chat.md`.
Its frozen V3 web attachment and V2 web observation pair preserve CLI V1/V2
authority. The matrix and owned host integration are implemented and qualified; see HISTORY
for actual HTTP/browser evidence and remaining limits.

**Owner decision, 2026-11-05: keep personal knowledge and agent memory independent.**
mecha-graph remains the owner's personal knowledge system; v2 develops Mecha's
experience and learning memory. Keep their lifecycles independent while reusing
architectural patterns and preserving future integration options. A merger or
replacement is deferred until v2 is solid. See the current-scope addendum in
`MECHA-MEMORY-DESIGN.md`; older migration proposals are not an approved cutover.

**Clarification and sequence, 2026-11-08:** the boundary follows record meaning,
not which MCP currently stores it. Inventory Mecha-owned episodes, appraisals,
concepts, reflections and persistent tasks behind graph MCP for migration. Keep
the owner's mail/calendar/notes independently queryable and reuse existing local
per-conversation planning/todo machinery. First finish compact native packets and
explicit concept-aware appraisal, then encryption/recovery, then measured hybrid
retrieval using the existing Mecha on-demand embedding machinery where compatible.
See `MECHA-MEMORY-DESIGN.md` §31.17 and its implementation plan. These increments
remain synthetic-only; the current implementation and remaining qualification are
recorded below.

**Shared draft:** [PR #846](https://github.com/ljchang/mecha/pull/846),
`codex/mecha-memory-v2-prototype`. This uses the public repository history;
do not push the older private prototype branch, whose history
predated main's rewrite. No merge or production cutover is authorized by this handoff.

**2026-11-07 — memory benefit diagnostic complete (prototype branch).**
V4 `feasibility-provenance` preserves full host lineage separately from exact
model citations, requires each effective measurement and independently checks
arithmetic. The installed Rust artifact remains `de5d60980`, SHA256
`fa48a1fb68e522fb5f700cf0cf5db3519d5c43be1de97e02add3d19da4568bbf`, at
`~/.local/share/mecha-prototypes/memory-provenance-de5d60980/bin/mecha` on Spark.
Runtime clock, cancellation, source and authenticated-action boundaries remain
as documented in ARCHITECTURE; prior implementation qualification is in HISTORY.

`memory_benefit_trial.py` at `8c5b48246` completed 48 first responses across six
authored cases, two seeds, two evidence arms and fast/thinking2048. Against the
shared outcome-informed reference, recall improved 20/24 pairs with no regression;
source-only 4/24 versus recall 24/24. Both arms were 24/24 correct from their own
visible evidence. Fast/think combined supported responses were 22/24 and 24/24;
thinking used 4.95x output tokens and 4.57x summed time, with no choice gain.
HISTORY preserves all metrics, the citation failure and ambiguous explanation.
This is a small information-use diagnostic, not general learning or production
utility. The full Python qualification passed 91 tests / 0 skips; current workspace
build, 6302 default tests / 0 failed / 25 ignored, fmt and strict Clippy passed. Raw outputs,
independent oracle, frozen rubric and audits: results/memory-benefit-20261107.
Current GitHub CI/review status remains on draft PR #846; no merge is authorized.

**2026-11-07 — connected appraisal bridge (prototype branch).**
`memory_experience_bridge::LocalAuthority` freezes an explicit synthetic task
criterion/check before ordinary `Agent::run_in` dispatch, reads native JSONL once
for source evidence/appraisal, independently checks the artifact, and admits a
bounded observation through `Memory::admit_host_capture`. Host-only appraisal,
charter/sensors and audit records stay outside reader SQLite and the task
workspace. New v6 files require injected current source authority for bound reads;
unknown authority, source changes, withdrawal and forgetting fail closed.
Existing v1–v5 experiments are not migrated. The authored `memory_bridge` example
uses ordinary file/todo tools and a separate process for a changed-criterion
`GoalMemory` task. Its outputs establish integration, not real-model benefit.
See `prototypes/memory/README.md` for the explicit synthetic command and HISTORY
for verification results. Code `883bd2c72` passed Spark workspace build, fmt,
strict all-feature Clippy, 6302 default tests (0 failed / 25 ignored), 6649
memory-enabled tests (0 failed / 29 ignored), and the connected example.
Production chat does not automatically capture runs.

**Provenance correction:** `12e2432c4` rejects native code/program traces before
evidence assembly and withholds previously issued unsupported bindings. It
passed 19 focused runtime tests, the connected workflow and scoped rereview.
Final workspace qualification passed 6302 default and 6646 memory-enabled tests
(0 failed; 25/29 ignored respectively), with `--test-threads=1`. Two earlier
parallel attempts failed in unrelated interpreter/mail fixtures; isolated
reproductions passed. Those failures remain retained and unexplained, not fixed
by this memory change. Normal GitHub CI is separate evidence.
The full gate and current pushed/reviewed head are recorded on draft PR #846.

**Source-check optimization:** exact external-binding verdicts are shared within
selection, then rechecked through an independent final phase. A 16-passage fixture
reduced underlying guard calls from 17/34/67/133 to 1/2/2/2 for
read/search/recall/context while retaining the complete 17-record context.
Checks are not retained across public operations; withdrawal between phases and
all three binding-key components have regressions. Focused tests and independent
source review passed. Code `883bd2c72` passed full Spark workspace build, fmt,
strict all-feature Clippy, serial default 6302/0/25 and memory-enabled 6649/0/29
(passed/failed/ignored), plus the retained two-artifact connected demonstration.
The standalone memory suite passed 221 unit and four integration tests.

**Native model comparison:** `memory_bridge_trial::run_trial` and the explicit
local-provider example now execute bounded ordinary tasks through the bridge;
`bridge_model_trial.py` freezes eight experience/later-task pairs (24 planned agent
runs). Both later arms have identical task contracts and tools; only the guarded
source store differs. The coordinator checks actual requested controls against
the manifest, preserves all failed/unstarted slots, and scores correct abstention
separately from task completion. Provider setup shares the execution deadline;
failed stream fragments remain in a bounded host-only audit. Independent source
review has no unresolved major/medium findings. Native authored-HTTP preflight
passed all 24 captures and seven probes (102 scripted requests, zero real-model
inference). Full Spark qualification passed workspace/all-target build, fmt,
strict all-target/all-feature Clippy, serial default tests (6303 passed, 0 failed,
25 ignored) and serial memory-enabled tests (6667 passed, 0 failed,29 ignored).
The frozen real-model comparison finished all 24 planned runs (112 model calls).
Exact later-artifact checks passed 6/8 with memory versus 4/8 without it; the two
improvements supplied a prior calibration parameter, while controls appropriately
abstained. This is information availability, not better evidence-relative judgment
or an appraisal-specific effect. All 8 initial sources stayed unchanged; 22/24
captures succeeded. Three runs exhausted their turn budget, so the run-completion
gate failed despite passing protocol-integrity checks. Both multiline-r0 outputs
preserved text but added an `active` field: the exact grader rejected it although
the criterion did not explicitly exclude extra fields. Preserve these original
scores and their ambiguity; do not reclassify or rerun them as a repaired result.

**Latest bounded experiment (source `a2b9f61`, prototype only):** early turn-budget
advice is implemented and remains default-off. Both the original and new authored
native preflights pass. The fixed 16-task real comparison plus 2 setups retained 99
calls: correct artifacts 7/8 in each arm, no premature abstention, normal completion
control 7/8 versus notice 6/8. Three treatment runs saw the notice. Both arms missed
output on the same unavailable-information case; advice did not fix it. Capture
succeeded 17/18. HISTORY and `results/memory-budget-notice-20261107/` hold complete
conditions, failures, checks and independent audits. Build, strict Clippy and the
default workspace suite pass (6,326 passed, zero failed, 25 ignored); final
memory-enabled/GitHub qualification is recorded on PR #846. Existing production and owner
knowledge remain unchanged. GitHub automatic checks resumed after integrating main;
current check conclusions remain on PR #846.

**Next MVP gaps:** capture a safely classified failed memory lookup without losing
the whole episode. `memory_experience_bridge::events_mode` still refuses errored
memory results to avoid losing consulted-source dependencies. The controlled
`NativeRecallReport` preserves failure diagnostics, but does not yet provide a
typed no-retrieval receipt that permits capture after a proven non-reading failure.
Arbitrary read errors must still fail closed. Compact native packets address the
reconstructed 19-revision fixture; broader longer-episode schemas and hard-bound
behavior still need qualification. Dependable stopping remains open: the earlier
default-off notice had no artifact-success gain. Preserve fixed comparisons and
test fresh task schemas before expanding concepts or rumination.

**Situated appraisal, source `02cfe11cc`:** explicit v7 source-linked hypotheses,
shared generation machinery, host-only needs assessment and opt-in current/historical
GoalMemory retrieval are implemented and qualified. Ordinary Agent integration
passes changed-goal reappraisal, source withdrawal and needs-request invariance.
Spark: 6,330 default / 6,735 memory-enabled tests pass, zero failures (25/29 ignored),
strict Clippy/build/fmt pass, standalone 241+4, Python 101/zero skips, coordinator 16.
The fixed equal-source comparison retained 46 calls: correct artifacts 3/4 source-only
versus 4/4 with interpretation; normal completion 1/4 versus 4/4; all eight captures
succeeded. One control saved no output; two others saved correctly but exhausted
their budgets. Generation-inclusive treatment used 3.26x output tokens. This is a
tiny development result, not a general benefit or efficiency claim. HISTORY retains
all denominators, model-quality gaps and the independent audit.

**Current memory priority: measured hybrid retrieval and operational gaps; semantic reliability remains open.**

The explicit `memory init-native` / `native-session` path now reuses the existing
situated executor with a bounded host request, v8 action/artifact capture and
reopened guarded recall. It records started state before provider discovery and
refuses replay of an existing task directory. Actual output is independently
checked; execution/capture errors retain reports and exit nonzero. It does not
activate normal chat/web memory or automatically collect private sensors.

`prepare_native_concept` / `retain_native_concept` and native rumination siblings
admit canonical native originals through an explicit guarded path. Session identity,
roles and full metadata/source closure survive retention. Canonical concepts may
be consulted and recaptured, but Concept/Interpretation-influenced episodes cannot
become independent learning inputs. Legacy native appraisal still refuses
Concept-bearing closure. The separate `situated-native-concept-appraisal-v1`
contract and `appraise_native_session` expose hypotheses separately from observed
facts, require complete applicability assessments and recheck the entire source
closure. Their checked references do not establish semantic correctness.

The compact native reader preserves full original text and authenticated metadata
under the unchanged 20,000-byte cap. The reconstructed fuller-citation fixture
fits at 18,438 bytes instead of 20,352 canonical bytes with the same 19 revisions.
Rich v8 consulted lineage supports 64 records; v6/v7 remain at 32. Canonical stored
records and exports remain unchanged. Oversized mandatory content is still
withheld. Authored integration now covers separate concept-aware appraisal,
changed criteria, opposition, reopening and withdrawal. HISTORY records the
implementation and qualification; this establishes mechanics, not model learning.

Native semantic appraisal remains unqualified. The recorded raw/typed and
checks-first cohorts did not establish reliable uncertainty or evidence reasoning.
The completed fourteen-call synthetic concept pilot likewise established no choice
benefit: both arms were 6/6 correct, with supported explanations 5/6 source-only
versus 4/6 with concepts; revision added opposition without changing the rule.
HISTORY retains complete denominators, costs, first failures and qualification.
The owner-selected model is Qwen3.6-35b-a3b-uncensored; recheck residency before calls.

Explicit encrypted native storage, complete encrypted snapshots and fresh-path
historical restore are implemented and independently reviewed. Restore applies
current forgetting and refuses weaker access scopes under a held current-store
transaction. The initial encrypted source `114f33ddf` passed its full workspace
suites and all eighteen GitHub CI jobs. Review then found unconditional cipher
build costs; the correction selects ordinary SQLite by default and SQLCipher
only with `memory-prototype`. Fresh Spark default qualification passed 6,353
tests (zero failed, 25 ignored), with focused feature/native/CLI, standalone,
29-check CLI, strict Clippy, Rust 1.96.1 and package checks also passing. HISTORY
separates these results from the preceding full 7,008-test cipher suite and
records scopes and preserved failures. See the prototype README for explicit
key/backup/restore commands. This is database-only protection: external JSONL,
authority files, artifacts and audits remain separate surfaces. Restore requires
the current store and does not merge later facts/withdrawals or install a live
replacement.

Bounded hybrid retrieval is implemented under `MECHA-MEMORY-DESIGN.md` §31.18.
The additive `Embedder::embed_checked` client passed 13 embedding and nine persona
checks, scoped strict Clippy and independent review. The two-phase evidence
selector passed independent review, 499 scoped core and 383 standalone tests
(including 14 hybrid tests in each), plus strict feature-core Clippy. The
core comparison workflow and thin `memory evaluate-hybrid` CLI are implemented
and independently reviewed. Focused qualification passed 20 core/selector tests,
three CLI tests and the checked-client deadline regression. Combined Spark
qualification has passed 6,363 default and 7,041 memory-enabled workspace tests,
386 standalone tests, 124 Python CLI checks and 182 authored Python tests. The
default total combines unchanged wholly passed targets with an explicit replay
after correcting a missing layout-backend test prerequisite; the first failure
is preserved. Strict all-target/all-feature Clippy and the actual Rust 1.96.1
all-target/all-feature check also passed; source and index remained unchanged.
A frozen 40-record fixture has 16 scored cases and two empty-gold controls.
The first Harrier comparison completed all 54 treatment rows. Independent audit
found complete evidence coverage in 12/16 lexical, 16/16 dense and 15/16 hybrid
cases, with no unauthorized returns. Dense beat fusion on this small cohort;
one empty-gold control returned four irrelevant candidates in every arm. This
does not establish abstention or decision benefit. The original runner's
postflight failed on the valid activated socket state `running`; separate
read-only checks corroborated unchanged service/model identity without replaying
the model. Detailed counts, costs and failure boundaries are in HISTORY.

Controlled native recall and optional bounded completion feedback are implemented
through the existing Agent loop. `run_native_session_with_completion` and the thin
`--completion-request` adapter check public output shape and required read status,
without hidden semantic gold or additional recall/budget allowances. Synthetic
qualification passed 6,382 default / 7,099 memory-enabled / 386 standalone / 124
Python CLI / 257 authored Python tests, with zero failures and 25/30 existing
workspace ignores. Both builds, strict lint, Rust 1.96.1 and the actual CLI gate
passed; HISTORY records review corrections and retained first failures.

The independently audited fresh four-pair completion comparison saved correct
artifacts in 3/4 control versus 4/4 feedback sessions. Both arms got both supported
choices and the withdrawn-evidence unknown correct. Only the irrelevant-evidence
control omitted its file; one fixed reminder repaired the treatment's omission.
Both had already answered `unknown` in chat, so the semantic choice did not change.
All eight recalls/captures qualified. This is a small execution result on three
source families, not adaptive-learning or general reasoning benefit. It is not
comparable to the earlier eight-pair vector cohort, whose negative first result
remains unchanged in HISTORY.

**Next:** extend the implemented ordinary-session chronological development lane
(§31.23) with prospective retention, changed-goal, contradiction/revision and
new-family transfer cases. Its no-memory, episodic-only and bounded adaptive arms
are implemented; integration with general experiment switches, a result index and
another harness remains unimplemented. This
completion cohort held memory on and adaptive learning frozen; it cannot establish
adaptive benefit. Preserve first results and label subsequent public-regression
runs separately.

Ordinary runtime retrieval remains lexical. Corpus-scale/persistent indexing,
reliable semantic support and concept revision, wider capture/termination coverage,
Mecha-owned task/MCP consumer integration, source-file protection and private-data
qualification remain open. Full disaster recovery needs separately durable deletion
authority and key recovery. Failed-memory-lookup capture still needs an explicit
no-retrieval receipt; completion diagnostics do not authorize persistence of an
unattributed failed read. The Anthropic review in `AGENT-MEMORY-SYSTEMS-RESEARCH.md`
§12 favors focused tests using existing mechanisms. Owner-graph merger, nightly
migration, a new wiki/store and automatic production learning remain deferred.

The earlier v4 failure below remains a historical result, not the score of this
new experiment.


The explicit atomic-observation v4 comparison is now implemented and mechanically
qualified. `memory_support_atomic` separates extraction, original-citation checking
and current-goal appraisal; `memory_atomic_workflow` compares it with a single
same-evidence answer. Opaque receipts and final source checks remain mandatory.
Build, strict Clippy, 6,352 default / 6,864 memory-enabled tests, 279 standalone
checks and 181 Python invocations (zero skips) passed. The independently frozen
eight-case comparison matched labels in 5/8 for both policies, with no accuracy
gain and 3.54x input /1.72x output /2.30x summed time for three calls. All 32 calls
returned, but five pipeline workflows failed after storage at contextual recall;
only 3/8 complete versus 8/8 direct answers. The inspected bundle exceeds the
20,000-byte reader budget. All 16 independent semantic audits are complete: 3 factual and 17 original-citation
defects in accepted pipeline observations, with no defective observation rejected.
Correct labels still lacked sufficient/current selected premises in all eight
pipeline cases. Neither arm abstained on the two unknown cases. The gate fails.
The follow-up reader repair is implemented in `InterpretationReaderV1` and
`serialize_records`: full canonical storage is preserved while contextual output
removes repeated prose. `Memory::stored_interpretation` provides a separately
authorized host audit, and `memory_atomic_workflow::pipeline` distinguishes
retain, stored_export and recall outcomes. Saved-store replay improved complete
recall from 3/8 to 8/8 with all nine dependencies and unchanged source hashes.
Spark passed 6,352 default / 6,876 memory-enabled tests, 286 standalone and 182
Python checks with zero skips; full conditions are in HISTORY. The new read-only
native fact view is implemented above. Criterion application, temporal relevance
and abstention remain qualification targets; native concept admission stays gated.
See HISTORY, `MECHA-MEMORY-DESIGN.md` §§31.12–31.15 and the prototype README. The v3
results below remain historical failures, not the current software qualification.

The default-off synthetic v8 path captures bounded action inputs and independent
artifact observations, evaluates typed statements and goal bearings, and retains
host-rendered interpretations. Explicit `EvidenceV3` adds authenticated source
roles, capture associations and known times, with interpretation influence kept
separate. The sidecar is bound into wire request identity and rechecked through
admission; SQLite v8 and old wire/report semantics remain unchanged.

`memory_support_evidence` assesses every original citation. Supported admission
requires all originals to directly support the claim; optional diagnostic handles
cannot replace incorrect provenance. `Memory::finish_support_revised` and
`revised_decisions` select the first eligible known judgment after checking every
original factual premise. Opposing eligible bearings yield Unknown. The complete
candidate dispositions survive, and separate historical interpretations remain
untouched. V3 exports the actual reopened generated/probe interpretations for
independent audit. No model verdict grants permission or promotes a learned rule.

**Software qualification passed; the fresh semantic gate failed.**
Focused regression tests cover authenticated metadata, unchanged legacy bytes,
original-citation replacement, unsupported/conflicting candidates, canonical
reopen and retained-payload exports. The current Spark workspace build, strict
Clippy, nine focused v3 tests, 6,352 default tests (25 ignored), and 6,844
memory-enabled tests (29 ignored) pass. The standalone subset passed 273 checks;
144 nested Python test invocations pass with zero skips, including the actual
native binary against three authored HTTP responses. Full SQLite authority,
request/schema and retained-render audits pass on those actual artifacts.
The final schema-auditor mismatch was corrected and independently reviewed;
CI now builds and runs this native contract check. The required owner-corpus
privacy scan passed before pushing implementation `8383f6d68`. A separate
frozen eight-case qwen3.6-35b-a3b run completed only three full workflows:
three Unknown diagnostics lacked required missing-data questions, two evaluations
omitted original-citation assessments, and one generator emitted an invalid
support judgment (failures overlap across cases). All 23 available model replies
are preserved without repair or retry. Independent semantic audit and final
scoring are recorded in HISTORY: 20 admitted units inspected without unsupported
factual premises, but 13 citation defects across the three complete formal audits
(33 qualitative findings across raw/partial outputs). Only four generated
retained bearings matched the current criterion out of eight planned cases.
Missing outcomes remain unknown; concepts remain gated.
See `MECHA-MEMORY-DESIGN.md` §31.11 and the prototype README for contracts.

The previous immutable fresh qwen3.8-27b cohort at `05f47d317` failed: 6/8 complete
workflows, all eight probe outcomes, one wrong known probe bearing retained, and
one citation defect among 23 independently inspected retained units. Its timeout
cost is incomplete and its formal qualified-audit count remains six. Full prior
measurements, rejected attempts, reused development rounds and exact denominators
remain in HISTORY and local `results/memory-support-repair-20261107/`.
Do not replay or tune on that cohort. A new run must freeze source, binary,
helper, independently authored fixtures and resident model, and preserve every
failure. Require all eight workflows/audits, zero false support or wrong-bearing
support, zero original-citation defects, and sufficient useful known/uncertain
responses. Mechanical success alone does not open the learning gate.

The first bounded synthetic rumination cycle and concept comparison are implemented
in `memory_concept_workflow::run_trial`, including induction, paired decisions and
counterexample revision. HISTORY records the fourteen-call pilot and its lack of
measured choice benefit. Broader transfer and reliable revision remain unqualified.
Native concept admission/recall uses explicit guarded APIs; do not weaken source
authorization. Existing `learning.rs` rules enter instruction prompts and remain
distinct from provisional conceptual knowledge.
No default nightly migration is planned. Automatic needs-driven goal/context
orchestration, safe failed-lookup capture and longer-episode qualification remain
open; retire old appraisal duplication only after consumer parity and measured benefit.

The transitive-freshness limitation remains: revising a consulted source makes
its independently measured outcome ineligible. Separating historical provenance
from current support must preserve access revocation and forgetting. No second
planner/executor is needed.

Still open: reliable semantic evaluation, production action/appraisal integration,
automatic needs-driven context orchestration, useful concept discovery/revision and rumination, production
private-data/encryption/source-fidelity qualification, retention/recovery,
corpus-scale/identity/vector retrieval and an authorized personal-knowledge bridge.
Nightly migration and merging mecha-graph remain deferred. Generic provider
per-field usage missingness remains open. No unrelated subsystem open item or
production deployment claim was requalified by this memory-only increment.

Nonblocking review notes for the owner at merge: the GoalMemory schema's
host-confirmed-reference wording is broader than its enforcement on the plain
(non-memory) goal-context path; the bridge duplicates the untrusted wrapper
literal from `jobs::render`; and CLI memory setup duplicates a looser loopback
check before the stricter provider check. The standalone module dependency
boundary also deserves a short usage note. The older explicit JSONL importer
relies on the operator's synthetic-input acknowledgement rather than requiring a
native Test session marker; changing that contract and its legacy fixtures is a
separate minor follow-up. These do not expand authority in the
reviewed paths; they remain cleanup items, separate from the code-program
provenance gap corrected by admission and historical-binding refusal in
`12e2432c4`; nested program capture remains unsupported.

Living Site remains owner-private:
https://mecha-compositional-reappraisal.luke-j-chang.chatgpt.site/#complete-native-evidence-and-provisional-concept-rumination
Publication snapshots and the current scorecard are recorded in the Site's
revision ledger and PR #846. Existing IDs, scripts/SVG, internal links and dist
mirrors are preserved; browser checks verify rendered math and layout. The Site
separates infrastructure failure, reused-case development and fresh qualification.
Shared production binaries, services, configuration, owner stores and nightly
jobs were not changed.

**2026-10-03 — Breeze is the voice, live; what is open (mecha-69).**
#523, #525, #527, #528 and #529 are in HISTORY under 2026-10-03, live
with `ed72a382`. `docs/VOICE-BREEZE-DESIGN.md` §5 records each gate's
state.
- **#539 (Listen directed once per reply) is live** (HISTORY, 2026-10-03).
  Owed:
  - a first by-ear listen: the cue's wording, and the wait before the first
    sentence;
  - review pass-3 minors: no end-to-end test in the assistant's chat;
    recall re-reads the whole transcript on each tap's first piece;
    `ARCHITECTURE.md` omits the 4-word floor.
- **#534 is live in the web dist, untried on Chrome by ear.** Probe: a
  Chrome call shows no "buffered microphone path failed", and the worker
  logs `batches=` climbing.
- **Gates still open:**
  - **2:** a call measured while ComfyUI renders.
  - **4:** a failed CUDA init at boot leaves voice with no TTS. The
    Chatterbox container no longer restarts at boot (restart policy `no`,
    stopped at the owner's word around 04:15Z), and Breeze's unit retries
    every 5 s.
  - **6:** `mecha doctor` does not know `default.wav` is required.
- **Read the director's records after a few calls.** Look at each
  `spoken_direction` record's `latency_ms` against the previous sentence's
  playback. If short sentences leave gaps, prefetch is the fix: direct
  each sentence when its text streams, before the worker asks. #532
  (mecha-1e) rewrote the director's prompt for continuity, live from serve's
  14:09:26Z restart. Records written before and after that are not one
  population.
- **Sentences reach Breeze in odd pieces.** The aggregator cuts on
  ellipses, so "A little bit.." becomes one sentence and a lone "." the
  next. #531 (mecha-1e, merged) stops a bare "." reaching the engine; the
  splitting itself is untouched. This is calls only (pipecat's splitter);
  Listen's page splitter (`speechSentences`, #539) never sends a lone ".".
  It is not rare: one persona reply on
  2026-10-03 (05:36Z) had 42 lone dots, and half its "sentences" were 4
  characters or fewer. Each piece is its own TTS request and its own
  direction, so a run of trailing-off phrases is performed as separate
  fragments. The fix is in the worker: keep an ellipsis inside a sentence,
  and join tiny fragments to the next one.
- **Old VCTK clips still say everything twice.** Re-cut one by deleting
  `vctk_<id>.wav` and its `.txt` and running `add-vctk-voices.py`.
- **Minors from review:**
  - The facade's non-streaming reply path never marks harness lines, so
    the director would direct them. Today's worker always streams.
  - `test_director.py` is not in CI; it needs the worker venv.
  - The idle reset has two test gaps: no test asserts `-q`, and no test
    reaches the unreadable branch of the second journal check.
- **Stale on this machine:** the worker drop-in
  `mecha-voice-worker.service.d/breeze.conf` now repeats the default; its
  `Wants=`/`After=` on the adapter are still worth keeping.

**2026-10-03 — persona repetition: fixed and live; what is open
(mecha-1e).** #517 and #522 are in HISTORY under 2026-10-02/03, deployed
at `c6f59b05` (02:36Z). The owner's rulings are in `PERSONA-DESIGN.md`
§12.7.

- **Watch the reading, then decide.** `mecha persona show <name>` reports
  how many replies in the last week's chats repeated an earlier one. The
  first reading was 8 of 92 across 6 persona chats, mostly but not all from
  before the fix. The 7-day window (`echo::SHOWN_DAYS`, chats by last
  write) straddles the 02:36Z deploy until 2026-10-10, so before then a
  repeat can be either side of it. Let the numbers show whether repetition
  is gone across personas before tuning anything else.
- **Held on purpose, waiting on those readings:**
  - The call note's "the first one short" (`persona::call::note`) makes
    nearly every spoken reply open with "Good." or "Perfect.". Reword it
    only if the pattern shows beyond one persona. On Breeze, the default
    since 2026-10-03, the streaming note drops the rule (#527), so this
    now applies only to a call on Chatterbox.
  - A harness nudge for variety.
- **Unmeasured:** a live replay with a tool call in the history before the
  cut. The replay that measured the fix had tool turns flattened out.
  `drops_thinking` leaves those turns as they were, which is the shape that
  measured 0 of 6 on 2026-08-10, but nobody has replayed it.
- **Minors carried from review:**
  - `build_for` builds the judge's config twice. The reviewer offered a
    `match` that reuses the first build, and left it to the owner.
  - `mecha persona show` reads every chat active in the window on each
    call.
  - Deleted chats drop out of the reading; archived ones stay.

**2026-10-02 — calls, the voice library, typing in a call and Listen are
live; what is open (mecha-d7).** #483, #490, #491, #492 and #497 are in
HISTORY under 2026-10-01; #499 and #502 under 2026-10-02. All are live:
#499 and #502 in mecha-d7's `810d2804` (02:04Z, machine state below).
Verified against `7663b9a8`.

- **Typing into a call has not been tried on a real call.** Everything
  around it was checked live except the WebRTC path itself, which needs a
  phone and a mic. Try typing a line while the persona is speaking. It
  should wait for that answer to end, then be answered aloud, with "mic
  paused while you type" shown and true while the box has focus.
- **`imagelib update`'s reframe predicate is untested** (#497):
  `updated.portrait != e.portrait` in `commands::imagelib`. A test can drive
  `Cmd::Update` under `testenv::HomeGuard`.
- **Minors from #502's reviews, for the owner to weigh:**
  - `/api/speak` sends an incognito chat's reply text to the worker with no
    `/mecha/unlogged` vouch first. The route's existence is the vouch: a
    worker old enough to log has no route, and serve says so (`CONFLICT`,
    "predates the play button"). So the silence is version-coupled, which
    is the assumption #376 removed from the offer path.
  - Listen shows on a reply with nothing to speak (an image or a rule
    alone), and the tap does nothing.
  - The action row is not gated on the run finishing, so Listen (like Copy
    and Download) reads a partial reply mid-stream.
  - `MAX_SPEAK_CHARS` (1200) is defined in both serve and the worker,
    unchecked against each other, as `MIN/MAX_SPEED` already are.
  - `speakable` adds a full stop to a hard-wrapped line, and its italics
    rule eats an underscore inside an identifier.
- **Minors from #499's reviews:** a typed line the worker accepted and then
  failed to push is logged (`voice typed turn failed`) but not told to the
  page. Only a full queue sends `typed-dropped`.
- **Minors from #490's reviews, for the owner to weigh,** all still true on
  `7663b9a8`:
  - `/api/library/voices` serves persona names (`used_by`) under
    `Feature::Voice`, not `Feature::Personas`;
  - the recorder shows when `voices_dir` is set (`"cloning":
    state.voices_dir.is_some()`), not when `Feature::Cloning` is on;
  - with the image library off, Library → Voices has no unlock control, so
    locked personas stay unnamed there;
  - `/api/settings/voice` still computes the clone list (`cloned_voices`)
    its pane no longer shows.
- **The Voices pane needs the Library tab**, which needs the `library`
  feature (image generation). It opens anyway from Settings → Voice's link
  (`OPENS_ANYWAY`), but has no tab of its own.

**2026-10-03 — persona calls: what is open (mecha-1e).** #531, #532, #538
and #541 are in HISTORY under 2026-10-03, all live, by two routes: #531 in
the shared checkout (adapter restarted 16:31:27Z), and #532, #538 and #541
in the `mecha` binary, latest mecha-69's `6816c2bd` (23:51Z). The analysis behind them read two persona calls
(their session ids are in the owner's local notes, not here).

- **Read the first call after the 23:51Z install.** Three numbers say
  whether #538 and #541 held up live:
  - the start lag: a `spoken_direction` record's `ts` against its turn id
    (`chatcmpl-<time>`);
  - replies that end mid-sentence;
  - each call turn's thinking, which should stop near 4,000 characters.

  An older llama.cpp build silently ignored a per-request
  `reasoning_budget` (the note in `scripts/start-moe-mtp.sh`). The running
  build was measured honouring `reasoning_budget_tokens`, but after a
  llama.cpp update the 40-second starts coming back would be the only sign
  that it no longer does.
- **Typed persona turns keep the full 4096 budget.** The owner: "start with
  call turns first and then consider it later". The same stall (thinking
  that re-drafts the reply) applies there.
- **The nightly mail sweep ran during a call.** `mecha-mail-classify`
  started at 05:31:51Z mid-call, shared the model for 72 s, and every one of
  that call's 13 direction timeouts fell inside it. The night unit has no
  `ExecCondition=`. The day unit's `mecha-model-idle` stands down on a busy
  slot or a GPU above `MECHA_GPU_BUSY`, and a call between sentences is
  neither. A live call should count as busy, and the night sweep should
  stand down while one is; the GPU check is for research jobs and should
  stay as it is. Unruled.
- **The phone's audio link stalls.** In the afternoon session the worker
  logged 56 `voice link paused … resumed after` pairs: 259 s in all, 27 of
  2 s or more, the longest 23.8 s. While paused, audio waits in both
  directions. The network path (cellular or Wi-Fi, a direct tailnet route or
  a relay) has not been looked at.
- **Typed call turns go to the journal.** The worker logs the first 80
  characters (`voice typed turn:` through `spoken_words`) for every
  non-incognito call, persona chats included. That is by design. Whether
  intimate persona calls should be logged that way is the owner's call.
- **Repetition the trim does not touch.** In the afternoon chat, 37 of 62
  completed replies opened "Mmm", and closing questions repeated (one six
  times). The persona repetition block above says to wait for its readings
  before tuning.
- **Unverified:** each director call re-reads about 550 prompt tokens
  (router log, 05:32Z), so the per-turn prefix is only about half cached.
  The cause has not been run down.
- **Minors from review:**
  - #538: a complete reply with no final mark (a question with no question mark)
    loses its last clause on the wire. None occurred in the chat that
    measured the fix.
  - #538: no test composes `PriorThinking` and `PriorTails` through
    `Agent::wire_bytes`.
  - #541: `persona::judge::screen` could take a per-request budget too (its
    comment on a judge that "spends it all and answers empty").

**2026-10-01/02 — persona memory: written nightly, recalled at chat start
and on every turn, and searchable by the persona, all live (mecha-5d).**
#462, #463, #468, #477 and #481 are in HISTORY under 2026-10-01, #498 under
2026-10-02. All are live: #498 went in with mecha-d7's `810d2804` (02:04Z),
and `strings ~/.cargo/bin/mecha | grep -cF "Read a remembered conversation
in full"` → 1; #481 went in with mecha-d7's `72e404ca` (20:48Z), and `strings ~/.cargo/bin/mecha | grep -cF
"what this message brought to mind"` → 1 on 2026-10-02. The
`mecha-ruminate` timer runs the writer from 03:30 UTC on 2026-10-02, its
first real night. What is open, verified against `a1645e96`, and the #498 and #505 bullets
against `a51e1c01`:

- **#498's tools have not run in a live persona chat yet.** Since the
  install they are offered from each chat's next resume: `memory_search`
  wherever memory is on, and `memory_read` where `episodic` is on.
  Registration reads the pinned version's `[memory]`, so no re-pin is
  needed.
- **Meaning-based recall needs `[documents]` switched on**: it reuses that
  feature's embedder, and with Documents off recall is by words alone. It
  also stays words-only until the nightly has embedded at least half the
  pool (`recall_search`'s `embedded * 2 >= pool.len()`).
- **Still unbuilt in §9:**
  - an after-chat writer (D3's "after a session"), which needs an idle
    signal from serve;
  - candidates in `/queues` and `backlog.rs`: today they appear in the
    persona editor's Memories tab (#519, with Keep it) and in `mecha
    persona memory show`, but not in the unified queue;
  - consolidation and `self_update` (§9.12).
- **The first night is read (2026-10-02, mecha-5d).** In
  `~/.mecha/learning/logs/2026-10-02.log`:
  - 6 chats read, 29 memories embedded, and none waiting for their model;
  - the 4 records from one chat that read outside content are candidates.

  The owner's review of one persona found most "facts about the owner" were
  states or one-off events. That finding is #518 (D26, §9.13).
- **#530 (`27156c9e`) is installed; prove it live.** Persona chats now
  record a `config` on their first turn in a process and at every router
  switch (`PersonaSession::recorded_generation`), and `writer::read_chat`
  takes the latest one. Installed by mecha-5d at 13:35:54Z on 2026-10-03:
  `cargo install` replaced `~/.cargo/bin/mecha` from the `27156c9e`
  worktree, and the restart went through `serve_held` with no holds. #530
  added no non-test string, so no `strings` probe exists; the checks are
  behavioural:
  - the next persona turn writes one `{"record":"config"…}` line into its
    transcript (`grep -c '"record":"config"'` on the newest file under
    `~/.mecha/personas/<name>/sessions/`);
  - a chat the router moved mid-way is written by the nightly once its
    *last* model is resident, not left waiting. Chats from before #530
    carry no `config` and still read as their header's model.
  - **Owner to confirm:** "written by the model it ran on" (2026-10-01) now
    means the model it *last* ran on, so a switched chat is written whole
    by the later model (#530 review, pass 3). A per-stretch pick is
    possible later, since the switches are on file.
- **Open, owner's call: the writer files the persona's words as facts the
  owner stated** (found by mecha-05, 2026-10-03). In one chat the persona
  volunteered a health detail about the owner's child that the owner never
  said. Writing copies of that chat stored it in `user_facts` with
  `kind = stated` on every run, under both the old prompt and a revised one;
  a role count over the transcript confirms the persona said it and the
  owner did not. "About the owner: only what the owner said" lives only in
  `writer::SYSTEM`; nothing enforces it. mecha-05's proposal, which overlaps
  schema v4: each owner fact names the `[owner]` turn it came from, and the
  harness drops it unless that turn is the owner's. A prompt-only attempt
  added the reverse error (the persona's own child filed as the owner's), so
  only its recall heading change is kept.
- **Open, owner's call: a near-copy notice makes the persona redraw**
  (mecha-05, 2026-10-03). In one chat the persona called `image_generate`
  again after 12 of 13 near-copy notices (similarity 0.90–1.00), including
  detail edits where nothing was wrong; earlier chats show 0 retries in 15.
  The notice's "call image_generate again now" is the trigger, and
  `NEAR_COPY_LAYOUT` (0.78) was measured on one scene. The choice: drop the
  instruction so the owner decides, or narrow it.
- **Next in the lane: schema v4 (D26–D28), unbuilt.** It adds:
  - the tier field, and a validity bucket that sets `valid_to`;
  - the usage-access log;
  - the writer prompt rewrite, A/B'd on copies of chats.

  Three questions are left for that build by #518's pass 3:
  - which of the tier and the duration bucket wins when they disagree;
  - a backfill in which pre-tier rows do not all silently become
    "lasting";
  - D18's measurement duty restated for inferred moods.

  Decay and use plots wait for the usage log.
- **#514 minors:**
  - `valid_from` is now first in `said_at` and is a sort key, stored
    unvalidated (the writer never sets it yet);
  - `writer::known()` still sorts by `ingested_at`.
- **Unmeasured constants** (in #481): `MIN_COSINE` (0.5) and
  `MIN_QUERY_CHARS` (12).
- **Design choices for the owner:**
  - **An approved record from outside arms a chat untrusted wherever it
    rides.** At chat start (#477, live) this happens unconditionally
    whenever the record fits the budget; no match is involved, because
    approval leaves `origin = ModelUntrusted`. #481 adds a second route: one
    content-word match mid-chat (`STOPWORDS` keeps out the common ones).
    #481's review suggested a stricter bar for such records.
  - `forget` removes one row, so a superseded wording stays in `memory.db`
    while shared copies of the whole chain go.
  - `correct` on an inferred fact keeps `kind = Inferred` with
    `origin = Owner`.
  - **`answers = "files"` and the memory tools: ruled C, built (#505,
    `a51e1c01`), installed with `90833a12` (2026-10-02, ~03:25Z).** HISTORY
    has it under 2026-10-02. It is binary-only; checked: `strings
    ~/.cargo/bin/mecha | grep -cF "you answer from your files, not from what
    a tool brought back"` → 1, and the same in the running serve's
    `/proc/<pid>/exe` → 1. C is not a seal (#505's review, pass 1). Episode
    summaries are written from `writer::render`, which keeps tool results,
    clipped. `memory_search` and the recall folds return those summaries
    with no `answers` gate, so a files-only persona can still read a
    paraphrase of old tool output. Only `memory_read`'s verbatim transcript
    is filtered, and the taint still marks it. A stricter bar, a files-only
    persona skipping summaries of untrusted origin, is a separate owner
    decision, not yet asked. #505's pass-2 minors:
    - the exemption is recorded in prose but not pinned by a test:
      `offers_search` and `offers_read` read only `s.memory`, so a later
      `answers` gate would pass the suite;
    - a past tool error now reads as `[tool result] (left out…)`, not
      `[tool error]`.
- **Review minors carried:**
  - #468: `Op::Invalidate` is not gated by the `[memory]` switches;
    `--chat` on a chat with no checkpoint exits without saying so.
  - #477: the section headings sit outside `BUDGET_CHARS` (about 6300 in
    practice); the page-notice path of `memory_block` has no test.
  - #481, all three still true on `a1645e96`:
    - `per_turn`'s "already in the chat" check matches a record's first 60
      characters, but `chat_start` can clip an episode to ~24 characters
      of summary, so on a tight budget the same episode re-folds on every
      turn that names it. That costs duplicated tokens, not taint.
    - `recall_search`'s "did meaning take part" bool is unused by
      `per_turn`, so nothing in the chat path can tell a words-only recall
      apart.
    - `Memory::unembedded` rescans every record per batch, so
      `embed_memory` is quadratic in batches. That shows exactly on a first
      night over a large store; read a slow embed stage that way before
      blaming the writer.

**2026-10-01 — persona autolock, framing, and personas from the main chat
are live (mecha-69).** #469, #473, #480, #484 and #493–#496 are in HISTORY
under 2026-10-01 and live: #469 in mecha-d7's `997a2894`, #473 in
`36ff7573`, #480 in `37fec515`, #484 in `d352536b`, #493–#495 in `55358fef`,
#496 in `941313b5`. What is open, verified against `941313b5`:

- **Picture Download has not been clicked in a browser.** The demo draws no
  pictures, so #494 is pinned by a source guard and fake-fetch tests; one
  tap on a live picture settles it.
- **persona_propose minors carried:**
  - `propose`'s revise path re-derives `create_with`'s validation (display,
    relationship → tools/answers, the probe) — two copies of one gate;
  - each changing revision takes a `versions/<digest>/`, and nothing prunes
    them; `MAX_PENDING_PROPOSALS` bounds names, not writes;
  - a locked candidate character hidden from the page is not offered, so the
    persona can be approved pointing at it (#425's rule, stated in
    `PersonaChats::approve`'s comment);
  - the tool lowercases `name` and `character` but not `voice`, so
    `Mara-Low` is refused rather than tamed;
  - `create_with` treats `prose.is_some()` as "a proposal, skip the
    character and voice checks", with the compensating checks in `propose`.
- **Review minors carried:**
  - `lenient_frame` drops a damaged `frame` line with no `notes` entry;
  - Settings fetches `/api/settings/lock` even when both tabs are hidden;
  - the Library tab's copy of `armIdle`/`dropToken`/`revoke` has no test;
  - `POST /api/settings/lock`'s happy path is untested, because it runs a CLI
    child against the real home;
  - `loadHistory`'s failure branch does not check the generation after
    `res.text()` (benign: its note is discarded).
  - #484: a reply's "Copied" and a refused copy are visual only (no live
    region, as `ModelChip` has). (INCOGNITO-DESIGN §3.1's missing row for
    the reply download was added by #489.)

**2026-10-01 — persona files (§10) done and live, and reading a chat is
easier; what is open.** Steps 3a–3d (#459, #465, #467, #475) and the
page and reading work (#479) are in HISTORY under 2026-10-01; all are live in
mecha-d7's `1238cb5e`. Persona voice (§11, build step 7, moved forward at
the owner's ask) has shipped since (#483, #490; the 2026-10-02 entry above).
What is open, verified against `1238cb5e`:

- **D15's threshold is unmeasured.** The first turn carries the files whole
  below a quarter of `context_window`; §10.4 says the cut-off is "set by
  measurement", and none has been made.
- **Search (`persona::search`), known gaps:**
  - nothing prunes `<store>/.search.db` when a file is removed (unreachable,
    since the scope is the listing, but it is a second copy with no
    retention rule);
  - two embedding models of the same dimension share an index identity;
  - a wedged `:8081` holds the one background permit for its 120 s timeout
    per file;
  - a text file that is not UTF-8 is re-read on every new chat;
  - `validate()`'s refusal of a bad `embed_url` names `ocr_url`;
  - the Files list does not say whether a file is searchable yet.
- **Save to files:** a reply saved again after a page reload writes a
  byte-identical second file (answer the existing name instead); a reply
  opening with a `---` rule saves as `---.md`.
- **Unmeasured join:** that the page's streamed entry text equals the
  stored `Block::Text` (Save to files and citations both rely on it). (The
  other join, a memory episode's `source.chat` equalling the session id, is
  now pinned by `a_test_chat_never_becomes_a_memory_and_an_unreadable_one_is_said`
  in #481.)
- **#479's minors:** ARCHITECTURE's `ChatProse` bullet still describes
  matching citations by their characters (the code swaps them for
  placeholders first); double-clicking a citation also toggles the raw
  view; a drop while an upload is running is ignored silently; the 409
  test does not tell `Reading` from `OnRequest`.
- **Test scratch roots are never removed**, so each run leaves
  `/tmp/mecha-chat-test-*` directories (`test_scratch_root`, #471).

**2026-09-30 — personas: #446 and #448 shipped and live; what the lane
still owes.** What shipped, and the measurement behind #448's threshold, are
in HISTORY under 2026-09-30. Both were installed in mecha-d7's `346bb8a2`,
and both were still in `9253038b` (`strings ~/.cargo/bin/mecha | grep -c 'one
call refused identically, turn after turn'` → 4, checked after the 01:44Z
install on 2026-10-01). Self-portraits (#444, #454) are mecha-d7's, live in
`9253038b`, recorded in HISTORY under 2026-09-30. Persona files (§10) are
done (the 2026-10-01 entry above). What is
open, verified against `612075c8`:

- **Read by nothing yet:**
  - the model pin (§12.6): the form's `model` field says "Not built yet";
  - in the Memory section, only `self_update` and `fixed` (§9.12), which
    are marked unbuilt field by field. The other four switches are read by
    the writer and recall (the persona-memory entry above).
- **A chat opened before a persona gained its `character` never gets a
  "self".** Chats pin a version, and `PersonaSelf` comes from the pinned
  `persona.toml`. The owner's persona chat (pinned v4) refused every picture
  after #444 shipped; a new chat drew. Two fixes, the owner's choice:
  - read `character` live, as #426 did for the safety switches;
  - offer to move a chat that is behind to the latest version.
- **Image speed, measured 2026-09-30 12:50Z** on one cold persona picture
  (151 s turn):
  - ComfyUI took 121 s: about 37 s loading after the 10-minute idle unload,
    and 83 s for 40 steps;
  - warm runs that day took 75–80 s.

  Levers, both unmeasured and both the owner's: `[image] steps` (compare
  40 vs 20 on the same seeds before changing it) and
  `[image] unload_after_secs` (600; holding the models costs ~12–15 GB of
  the unified memory the chat model shares).
- **#448's minors left at merge:**
  - "seven" is hardcoded in four prose sites (`config.rs`'s `loop_guard`
    doc, both website pages, CHANGELOG) while the constant is derived;
  - one more `input.to_string()` per tool turn;
  - `loop_guard` is not a `harness::Lever`, so `mecha eval` cannot switch
    it off;
  - both triggers record the same `StopCause::Loop`, so re-measuring the 7
    means re-scanning transcripts;
  - an outbox staging failure records `denied: false` (so it counts) while
    incrementing `denied_this_turn`.
- **HISTORY has no paragraph for the persona arc itself** (#403–#434,
  #438): only #446/#448 and the self-portraits (#444, #454) are there.
  Owed by this lane; each PR body holds its own record.

**2026-09-30/10-01 — files and pictures in chats (#438, #447, #450, #453):
all merged and installed.** #438, #447 and #450 were installed in mecha-d7's
`346bb8a2`. #453
came in mecha-ce's `e856ce36` install at 00:34Z on 2026-10-01, verified
here at 00:35Z: the installed `mecha eval` exited 1 on a failing case and
left no hold, where the previous binary left one. What
shipped, and the measurement, are in HISTORY under 2026-09-30/10-01. What
is open:

- **Images are read from pixels, by the owner's ruling (2026-09-30).**
  Measured with `eval/image-read/`, the resident vision model never chose
  `document_read` for an attached picture, and its answers were right. It
  transcribed one hard page as well as OCR did. Always-on OCR or a verifier
  for images is not built. The cost would be the GPU the chat model
  shares, and nothing measured needed it. Re-open only with evidence. The
  next measurement, if wanted, is harder pictures (tiny print, a real
  crumpled receipt) through the same `attach` cases.
- **Not built, each the owner's call (`DOCUMENT-EXTRACTION-DESIGN.md` §9):**
  - office files (a confined LibreOffice to PDF);
  - HEIC and TIFF (decoders not compiled in; both are refused by name);
  - `document_read` in incognito, which needs `cache = false` for the room;
  - Save to library from a persona chat (`/api/library/*` resolves the
    assistant's chat key only).
- **Minor review notes left at merge, each a few lines:**
  - **#447:**
    - an image's `confinement` string says "none" while the layout worker
      is confined;
    - `mode: both` on an image silently serves OCR only;
    - `kind_of` checks TIFF before `%PDF-` and HEIF after it, unlike the
      ARCHITECTURE sentence;
    - `fit_pixels` has a dead disjunct.
  - **#450:**
    - the `unoffered_tools` note reaches stderr, not the scorecard JSON;
    - `EvalCase` lacks `deny_unknown_fields`, so a misspelt `attach` is
      silently empty;
    - some `contains` values are thin (`14`, `33`);
    - `the_image_read_cases_parse_and_every_picture_reads` sums `attach`
      over the set where it means per case.
  - **#453:**
    - `no_command_exits_around_the_hold` matches only `std::process::exit(`;
    - `an_early_exit_releases_the_run_hold` keys its temp dir on the pid
      alone, so a leftover can flake it.
  - **#438:** the lock test calls `workspace_of` and the `files::` helpers,
    not the two handlers through the router.

  (#438's other minor, the taint chip after a crisis pause with a picture,
  was fixed by mecha-69's #446: `a_picture_on_a_paused_turn_arms_the_chat`.)
- **Workspace at `257b7a78`** (#450's merge, verified on its merged head
  `81b74494`): 3,917 passed, 0 failed. Clippy with `RUSTFLAGS=-D warnings
  --all-features` and `fmt --check` were clean.

**2026-10-01/03 — modular installs: steps 0–6 and 7a-1 shipped and live,
7a-2 in review, the rest of 7 and 8 open.**
Step 7a-1 (#521) is installed; HISTORY has it under 2026-10-03.
Step 6 (#512, #513, #520) went live in mecha-1e's deploy of `c6f59b05`
(2026-10-03), and HISTORY has it under 2026-10-02/03. Step 5, #503
(`[voice]` and `[personas]`), went live in mecha-d7's deploy of `7663b9a8`
(2026-10-02, machine state below); the last of step 4, #476, in mecha-69's
deploy of `36ff7573`.
`FEATURES-DESIGN.md` is the authority (§7 the owner's rulings, plus L1 and
M1 in its status header; §9 the build order); `ARCHITECTURE.md` §Features
holds the invariants and the "Adding a feature" checklist; what shipped is in
HISTORY under 2026-09-30, 2026-09-30/10-01 and 2026-10-01 (step 4, with the
owner's five rulings of that day). Every feature now follows its
switch on every surface — tools, servers, web routes (404 `feature_off`),
CLI verbs and the TUI's own drivers. This machine reads 21 of 21 on
(`mecha features --json` from the installed `7663b9a8` build, 2026-10-02,
run by mecha-ce and again by mecha-d7), so nothing refuses here. mecha-ce
measured the workspace at `7663b9a8` (`cargo test --workspace
--no-fail-fast` in a detached worktree, summed over every `test result`
line): 4132 passed, 0 failed, 5 ignored. Open, cheapest first:

- **For the owner: move `[web] voices_dir` into `[voice]` on this
  machine.** Unruled. `WebLayer::voices_dir_moved` keeps the old key
  working for one release and warns once per process. Install before
  moving it: an older binary cannot parse `[voice]`.
- **Minor, left for the owner by #503's reviews:**
  - the Voice row's sentence names `mecha voice-serve` beside `[voice]
    voice_port`, which only `mecha serve` reads; `voice-serve` takes its own
    `--port`;
  - "`[voice]` wins" over the `[web]` alias holds within a file; across
    layers it is ordinary precedence, unreachable while `[voice]` is
    global-only;
  - `VoiceConfig::validate`'s doc claims parity with `[image]` and
    `[documents]`, but those refuse at registration, while `[voice]` is a
    load error (stricter);
  - `operator_only_tables_are_what_a_project_layer_is_stripped_of` reads
    `merge_file`'s strips by one textual idiom (`trust ==
    LayerTrust::Project && layer.<t>.take()`), so a strip spelled
    differently is invisible to it.
- **Historical Step 7a-2 context (#526):** layout and further installers now exist in `install::install`, `install_layout` and `features::enable`; the first installer is no longer open work. The dated deployment/measurement details below were not reverified in this pass. `sidecar.rs` (a registry of
  the programs features run, provided-detection by user unit, PATH,
  directory, or a docker image with no socket, and a manifest reader) and a
  read-only `mecha features plan <id> [--verify]`. It re-pins the `tts` slot
  to Breeze, measured at 4,185 MiB peak on the GB10 on 2026-10-03 against
  Chatterbox's 8,018, so `hardware.md`'s sums fall by about 4 GiB (3,833 MiB, as #526 puts it).
  - Step 7f's installer must *build* the Breeze model: it is a local
    conversion of BreezeBlue/Breeze-TTS-2 (non-commercial weights) into
    qwentts.cpp's GGUF, with no published file to pin.
  - The speech sidecar takes Breeze's units *or* the Chatterbox image as
    evidence, so a machine still on Chatterbox is never offered Breeze over
    a working server.
- **Left of 7, and 8:** per-feature installers with `--remove`, and the one
  `CLAUDE.md` bullet pointing at `ARCHITECTURE.md` §Features (the checklist
  there is already written).
- **Owed: a measured memory reading for the production chat file** (unsloth
  Qwen3.6-35B-A3B-MTP UD-Q4_K_M). The registry's ~44.2 GiB is arithmetic.
  For scale, mecha-a3 measured the uncensored arm at 42,461 MiB before
  #516's graft and 45,747 after.
- **Not built from §5:** `mecha features` should say "off, 3 requests
  waiting" for a front door switched off with work in its store. Home keeps
  the count (a flat card with the command); the CLI row does not.
- **Minor, left for the owner by the #449–#452 reviews:**
  - `mecha msg` has no upgrade-notice line: `evidence` is false for
    `messages`, so an install that used it with `[messages] enabled` absent
    loses it under M1 with only the refusal to say so.
  - `mecha slack auth` stays open while `slack link` refuses, so a new
    owner's setup is half-open until the switch is on.
  - `review queues`' front-door and graph rows name a verb (`opens`) that
    refuses when that feature is off; `Queue::opens` is `&'static str`, so
    fixing it changes every row's type.
  - `review queues` reads a failed `mecha_home()` as zero front-door
    requests, as its questions row does.
  - The CHANGELOG's 3b entry lists fewer open verbs than
    `website/docs/reference/configuration.md` (it omits `slack remote` and
    `persona group list`).
  - `App.svelte`'s pane redirect for `settings/voice` is untested; the
    helpers it uses (`featureOf`, `refuses`) are.
- **Minor, left for the owner by the step-4 reviews (#460–#476):**
  - Two test-only loops still write `features.0` directly rather than
    through `feature::set_switch` — `commands/features.rs`'s every-switch-on
    loop and onboarding's `switch_on` helper — so `messages` is never
    switched on in them (#470).
  - `mecha exp status` and `report` now read the operator's config to plan,
    and fall back loudly to the store's rows when it fails (#472).
  - Only the operator's *switches* reach the condition hash: the values a
    trial copies (`[[search]]` backends, `security`, `sandbox`, `rules`,
    `approval`) do not, so swapping a search backend moves no hash (#472).
  - `Feature::ALL`'s order is now part of every stored hash, as `Lever::ALL`'s
    is, and `exp run` resolves each environment four times (#472).
  - `the_closing_note_names_each_way_back` lists the switch ids by hand
    rather than from `Feature::ALL` (#464).
  - `can_be_on_in_a_trial` is the third unguarded recursive walk over the
    feature graph, beside `feature::switched_on`; `enable_command` and
    `fix` are guarded (#445's ruling). Harmless while the graph is acyclic
    (#474).
  - The load-time refusal says "no experiment environment can switch on",
    but the list beside it includes `search`, which comes from the
    operator's switch, not the environment (#476).
- **Minor, from the #428/#432/#433 reviews, still true at `9253038b`:**
  - The `incognito` row asks `provider_is_local` of `default_provider`, not
    the bound router preset.
  - `every_variant_is_in_all` relies on a count raised by hand (21).
  - `mcp_entry` matches a command's file name, so a wrapper script reads off.
  - `testenv::HomeGuard`'s `STORE_OVERRIDES` omits `MECHA_MAIL_DIR`.
  - `onboarding`'s store helpers copy the mail crate's rule with nothing
    that fails when the two diverge.

**2026-09-30 — region-targeted edits: measured, C chosen by the owner,
built in #429, merged and installed (04:31Z).** `IMAGE-REGION-EDIT-RESEARCH.md` is the authority: the
Edit button opens a modal where the owner paints the area to change. C (a
latent noise mask, composited in mecha) was exact, seamless on the one
textured picture measured, and landed every local edit. In #429's live
check it kept the outside identical to the byte in 4 of 4 real edits.
Open:

- **A pose or a move inside a region is unsolved.** C under-edits it (n = 4,
  and on weaker wording than #408's, §4). C′, the region hidden from the
  reference, was measured and dropped: it lost her identity, or copied its
  placeholder into the picture. The untested candidate is D's crop edit
  followed by a thin C pass over the seam (§6).
- **A faint seam on a smooth background.** Removing a cup left a
  rectangular seam at the mask's edge, on the backsplash and the table, in
  every arm of §7.7 (2026-10-09). It is the composite's feathered edge, so
  it is in shipped code: `prepare_mask`'s grow and feather
  (`MASK_GROW_SIGMA`). Seen on that one scene only, and not fixed.
- **The mask is a path the model passes, not a registered object** (§6).
  The page could register it and the tool accept only that one. Not built.
- **`NEAR_COPY_LAYOUT` (0.78) is reused for the masked reading** over
  painted thumbnail cells without being measured there. A false alarm on a
  masked edit that landed tells the model to retry with the same mask, and
  a second one in a row tells it to report that the edit did not take: a
  needless retry, then a false "it did not take". A miss only loses the
  safety net.
- **Everything was measured on the one picnic scene.** D's exact outside
  holds anywhere, and C's at the edit canvas (§4); the landing rates and
  D's seams need a second scene.
- **Seen in #429's live check, not caused by the mask:** after an edit, the
  local model copied the result over the original picture in 3 of 4 chats,
  and once `fs_write`'d a path string into it. #429's edit result now tells
  it to leave the original alone. In a web chat those tools need approval.

**2026-09-29 — PDFs as a tool (#404), a layout stage for tables (#406),
model servers on demand, and the persona design (#403, mecha-graph #26):
merged and installed.** What shipped, and the measurements, are in HISTORY
under 2026-09-29; the install is the 20:42–20:56Z entry in *Machine state,
dated*. What is open:

- **Filed follow-ups, all minor:** mecha #410 (the document cache root is
  0755, so another local user can list which PDFs were read, by hash — the
  one to do first; and `prune` reports success over an unreadable cache),
  #411 (`mecha doctor` should say when `layout = true` has no install), #412
  (region crops on the runtime thread; concurrent layout workers
  unbounded), #413 (the OCR cache is keyed on the configured model, not the
  served one; `confine = "none"` is not shown to the model), #414 (persona:
  a test for the location boundary, file tools reusing `ToolCtx::resolve`,
  `/queues` and `doctor` wiring); mecha-graph #27 (a keyword-only pack
  carries no flag — the half of #26's bug it did not close) and #28 (probe
  edge cases).
- **What extraction still does not do:** text inside figures is not
  transcribed (PaddleOCR-VL's default), GCN Table 3 loses its `K`
  sub-labels, and the layout numbers are `99d132d6`'s.
- **Embeddings are on demand now.** The first recall after ten idle minutes
  waits a ~4 s cold start. Rollback, if it misbehaves:
  `scripts/llama/install-embed.sh --remove` restores the always-on unit.
- **Personas are mecha-69's lane**, building `docs/PERSONA-DESIGN.md` §17:
  #405, #407, #409, #415 and #418 (the safety layer's model-free half) are
  merged, and were deployed at 23:47Z by mecha-69 — `mecha` from `97ebae9c`
  and a rebuilt dist (`index-BvMDEpUF.js`); that install is its to record.
  Checked here: `strings ~/.cargo/bin/mecha | grep -c 'Suicide & Crisis
  Lifeline'` → 1, and `document_read` still registers. Since then the
  crisis judge (#426) and self-portraits (#444, #454) shipped; the lane's
  current state is the 2026-09-30 persona entry at the top of this section.

**2026-09-29 — image edits that came back unchanged: the cause was the
prompt (#408), merged and installed.** What shipped, and the measurement,
are in HISTORY under 2026-09-29; the install is in *Machine state, dated*.
What is open:

- **E4, Q4 against int8: measured 2026-10-04, and int8 is the default from
  this branch's PR (`image/int8-and-reference-downscale`).** 28 s against
  64 s a picture and ~37 s against ~80 s an edit, ~0.7 GB more at peak,
  near-identical pictures with the same text encoder, signs 8 of 8 on both.
  `unet_loader` chooses the node by file type. The numbers, and what was
  tried and not adopted, are in ARCHITECTURE §Image generation. Owed after
  deploy: the reload-from-`/free` cost (`LOAD_COST_MB`'s 12 GiB) was
  measured on the Q4 and not re-measured on int8.
- **The model still describes pictures it has not seen.** In all eight live
  chats it told the user "Maya is now standing" without looking. Four ran
  #408's draft wording and four its final wording. In two of the eight (one
  of each set), the claim was true only because a retry had landed after a
  near-copy. In the other six, the first edit had worked. The result text
  already says "do not describe what it shows", and the near-copy notice now
  gives it something true to say. Not acted on.
- **What was not tested:** uploaded photos, small moves ("turn her head"),
  long chains of edits, and any scene but the one picnic, which is also the
  only scene `NEAR_COPY_LAYOUT` was measured on (`ARCHITECTURE.md`, image
  generation).
- **"the scene" in a keep list:** three of the four final-wording chats
  wrote "Keep … the blanket, and the scene unchanged". One of the three came
  back a near-copy, and its retry, which named parts instead, worked. That
  is one case, and it was not acted on.
- **#408's last-pass minors, for the owner:**
  - the `NEAR_COPY_WINDOW` expiry is the one strike branch with no test;
  - the tool description has a 140-character source line;
  - `req.references[0]` is the edited picture only because `request` refuses
    `cast` with `reference_images`. If that is ever allowed, the similarity
    compares against a 512² portrait without saying so.

**2026-09-28/29 — the appraisal audit's fixes (#377, #378, #382, #387,
#388, #400, #401), merged and installed.** What shipped, the rulings, and
the backfill's result are in HISTORY under 2026-09-29; the install is in
*Machine state, dated*. What is open:

- **2e-1 cannot get evidence from real sessions, and how it should is the
  owner's call.** The backfill appraised 8 of its 9 sessions and every one
  came out not clean: an appraisal's origin is the session-end taint
  (`SessionEvidence::of`), a reflection's is the owner's correction, and 7
  of the 8 were tainted from their first checkpoint. `mecha sessions
  appraise` now reads 0 eligible, with 16 interventions clean for the
  reflector only, 3 clean for neither and 1 whose session still has no
  appraisal, so the R44 gate is "pilot, 0 of 10". Loosening the origin rule
  is not an option: appraisal prose built from untrusted content is a
  paraphrase of it. The two options
  on the table are C, the fixture denial pilot (with the open question of
  whether synthetic evidence counts), or waiting for sessions that stay clean
  end to end. `mecha learn --compare-sources` was not run, since there is
  nothing for it to compare.
- **The backfill should drop sessions that ended tainted.** That taint is on
  disk before any model call. Without the filter, the backfill spent 22
  minutes of local-model seats on 8 rows that could never enter the
  comparison. `lesson_source::backfill_targets` sees the reflections and
  `Sources` (the appraisal store's clean read and the ids on record), and
  neither carries an un-appraised session's end taint, which lives in its
  transcript (`SessionEvidence`). So either its caller, `backfill_targets`
  in `mecha-cli/src/commands/distill.rs`, passes in the tainted ids, or
  that wrapper filters on them. The case for core is its own doc
  comment: it is "the same predicate the pass uses", and the end taint is
  exactly such a reason. It is a small change to a merged PR, so it waits
  for the owner.
- **One target is left: `20260826T184906`.** Its appraisal reply was
  unusable and nothing was stored. A re-run would pick it up, and it would
  most likely come out not clean like the other 8.
- **The draft forecaster starts from no history.** It forecasts only from
  acts stamped as the owner's, and none of the 85 outbox items carried a
  stamp on 2026-09-28. Read the `draft_forecasts` block of `sessions
  appraise --json` after a few weeks of releases.
- **2B is uninvestigated:** the successes readout shows 6 `task_done`,
  while valence credits only 1 closure.
- **The last-pass minors, for the owner:**
  - #387: `drafting_verdict_signs` answers only for the negative verdicts,
    and its name reads wider. An edit from before the stamps, released
    under a stamped non-owner, loses its −1 (no such row exists live). And
    `brief::attempts::act_of` still reads a pre-stamp reject as not the
    owner's.
  - #388: the backfill asks the model for a prediction and then drops it,
    which keeps the prompt identical to the ordinary pass. With `--limit 0`,
    the held-over count is misattributed.
  - #400: an exact tie prints "trails by 0". The JSON shows a gate for
    "nothing on record" where the text does not. Only "pilot" is exercised
    end to end.
  - #382: `is_stale` and the appraisal store re-read the marks ledger on
    every call. `mecha reflections` does not say that a marked session's
    reflections are withdrawn. And the CLI's `backfill_targets`
    (`commands/distill.rs`) does not filter marks, which costs noise and
    never writes a row.
  - #401: the forecast ledger is read whole on every staging and has no
    retention. `items_newest` is newest-first, which nothing pins. A
    `SessionKind::Experiment` draft is kept out of the base rate only
    because trials own their outbox (`experiment.rs` sets
    `config.outbox.dir = None`), so name that dependency in `forecast.rs`.

**2026-09-28/29 — the image library (#380, #383–#385, #390, #391, #394),
merged and installed.** What shipped is in HISTORY under 2026-09-28 and 2026-09-29.
Open:

- **#385's remaining last-pass minor:** the route tests for the CLI-child
  actions (reject, lock, unlock, remove, save) should run under
  `testenv::HomeGuard`.
- **The live library holds test entries** `maya`, `john` and `watercolour`,
  plus a model-proposed candidate, `sam`, awaiting the owner's approve or
  reject (all four still there on 2026-09-29). Whether to keep them is the
  owner's call. #408's probes used `maya`, `john` and `watercolour` as their
  cast, so removing them leaves the next image probe without its fixture.

**2026-09-28 — voice calls in incognito chats (#376) and a connect
deadline (#386), merged and installed; one live call is owed.** What each
built is in HISTORY under 2026-09-28; the installs are in *Machine state,
dated*. `INCOGNITO-DESIGN.md` §6.4 is the authority, with both owner
rulings: voice is in, and `--voice-yes` applies as in any hosted chat.
What is open:

- **A real spoken call into an incognito chat, from the phone.** Every
  seam has been driven except a human voice. A synthetic offer through serve
  covered the probe, the forward, the vouched answer and a silent journal,
  and the deadline was measured on the live worker. The call itself (STT →
  turn → TTS inside the silence) has not been heard.
- **#386's minors, for the owner:** `end_unless_connected` and
  `settle_deadline` use only the stdlib, but they sit behind `worker.py`'s
  pipecat import, so CI's `voice` job cannot run them; extracting them the
  way `echo_filter.py` was would put them on every push. And the
  measurement sentence in §6.4 reads at first pass as confirming the fix
  rather than recording the defect it replaced.
- **Known residue, recorded as accepted in §10:** a call's connect and
  disconnect lines, and a gap in pipecat's lines while an incognito call is
  live. Closing the gap would mean silencing pipecat for every call.

**2026-09-28 — conversations can be archived and deleted (#381), the
learning store no longer uses git (#379), and the graph can redact
(mecha-graph#25); all merged and installed.** What shipped is in HISTORY
under 2026-09-28. Open, none of it blocking:
- **The learning-store plan, adopted by the owner 2026-09-29:**
  `LEARNING-STORE-RESEARCH.md` §8, which is on PR #392 (open) and not yet on
  main. It is mecha-46's lane:
  - #393, locks and single-write appends: open.
  - Lossless rewrites (`fix/learning-store-lossless-rewrites`).
  - Still to write: resumable learn and accept writes with the D1 parse
    policy, and a doc refresh.
  - D2, rules dropped in consolidation, awaits the owner.

- #381's `forget_config` guard is redundant, and its own doc comment states
  the opposite, false premise. The evidence:
  - `forget::Roots::from_config` reads only `outbox.dir` and `messages.dir`;
  - `config.rs`'s project-layer path drops `[outbox] dir` (with a warning)
    and the whole `[messages]` table, pinned by
    `a_project_layer_messages_section_is_stripped_but_a_global_one_is_kept`;
  - so `forget_config` reduces to `load_global`.

  The comment on `forget_config` in `mecha-cli/src/commands/sessions.rs`
  says "`[outbox] dir` is not stripped from project layers", and that needs
  correcting whichever way the guard is decided. Read the evidence before
  the comment.
- A failed final transcript removal shows no "delete again" button in the
  drawer. `mecha doctor` still reports it.
- mecha-graph#25's round-16 minors are on the PR.
- In mecha-graph, `mecha-graph-core/src/rollup.rs` leaves `bee.daily` out
  of the per-channel loop. This predates #381.
- A design doc is owed on moving reflections and rules into mecha-graph (the
  owner's direction).

**2026-09-27 — the web chat keeps its history mid-run (#358, installed);
the phone check is owed.** What shipped is in HISTORY under 2026-09-27; the
install is in *Machine state, dated* below. What is open:

- **The phone check.** No test proves that an `EventSource` which dies on
  screen-lock delivers `done` on the reconnected stream. If it does not, the
  rail's `running` flag, polled every 20 s, is the belt. To check: start an
  image edit in the web chat, lock the phone, come back. The history and the
  picture should both be there.
- **#362, the plan's own read (`GET /api/chat/{key}/todo`)**, needs the
  binary installed and `mecha-serve` restarted *before* the dist goes out. The
  new page calls the new route, so a page ahead of its binary 404s the plan
  read and the plan panel stops updating mid-run.
- **Known limit, not a bug:** taint a run acquires mid-turn reaches the page
  only at `done`, so a mid-run chip shows the floor the run started from
  (`Live::taint`). The arm #358 replaced sent `null`, which drew no chip.

**2026-09-27 — model switching, server side: `:8080` is a llama-server
router, installed, and every long-lived surface follows it; the chip is not
built.** `REMOTE-SURFACE-DESIGN.md` §14 (D12, D13) is the authority, with the
owner's rulings. This lane's #337, #339, #340, #346, #360 and #361 and
mecha-graph#22 and #23 are merged and installed; what each built is in
HISTORY under 2026-09-26/27, and the installs are in *Machine state, dated*
below. A peer lane's #347 (serve,
voice and Slack resolve the resident model per turn) and #350 (D13: a switch
waits for the runs holding the model) merged the same morning and are
installed; they are that lane's to record. A switch is `mecha model use
<entry>`, which a `[[rule]]` forbids `shell` from running. What is open:

- **The chip (§14 step 5), and `mecha chat` / `mecha tui`,** which take
  the router's resident model at start but neither follow it per turn nor
  hold it yet (§14 D13, *Not yet*).
- **What #360 left of #346's follow-ups:** `learning-report` still folds
  every model's rows with no note; `mecha rules` now says so above its
  listing when the ledger mixes models. (#360 closed the rest; HISTORY,
  2026-09-27.)
- **The graph's 4318 unexplained marks stay unexplained.** mecha-graph#23
  stops the count growing — every write since records whether it had a
  reason — but the marks written before V026 cannot say whether each was a
  charge or held nothing, so `extract --charged` counts them and cannot list
  them. The measured 4318 is that residue, not a remaining defect; only
  re-extracting (`extract --episode`, or a `PROMPT_VERSION` bump) resolves
  one.
- **Review the graph candidates the re-extraction staged.** The 100
  extractions the nightly lost were re-run one at a time with
  `mecha-graph extract --episode` on 2026-09-27 (11:42–11:47Z and
  11:57–12:39Z, the gap a memory-pressure reap): 100 reports, 0 errors, 304
  mentions, 158 fact candidates and 2 commitments staged, and `extract
  --charged` lists none. The 30 lost summaries were not re-run by hand; they
  stayed stale, so the next nightly's `summarize` picks them up.
- **Memory is the box's tight resource with a model resident.** Two
  concurrent workspace builds beside the 31.6 GB router child ran it low
  twice that morning (~04:35Z, ~11:47Z), and Claude Code reaped background
  jobs both times. Stagger heavy builds across lanes.
- **Minors banked:** the rollback scripts' `S=$(ls -d …/snapshots/*/)`
  breaks the day a repo gains a second snapshot (none has one today); and
  #361's two, in its closing comment — `scripts/vision-probe.py` exits
  mid-loop on an unusable reply and discards the rows already measured, and
  `qwen_vision` sits between `qwen_sampling` and the `reasoning-preserve`
  comment that describes it.

**2026-09-26 — image generation shipped; incognito chat is live, now
with voice.** The arcs are in HISTORY under 2026-09-25, 2026-09-25/26,
2026-09-26 (#331) and 2026-09-28 (#376, #386). `image_generate`
(#303, #306) is merged and installed, and needs `comfyui.service`
(*Standing machinery*). Incognito's steps 0–6 are merged and installed:
steps 4 and 6's last legs are #331 (`incognito::images_forgettable`,
`fake_image_server`, `TmpDir`), and #326's three minors (banner text, the
404 vs 410 read, focus on the gone screen) are fixed in source. What remains
is **step 7**, unrecorded reads in mecha-graph (another repository). Until
it lands, the graph stays withheld, because every graph read logs its query
text. Parked for the owner: a reload banner for a phone holding a stale
bundle after a deploy (a refresh fixed the one case seen); `mecha-core` pins
`sha2 = "0.11"` in its own `Cargo.toml`, where a review minor would make it
a workspace dependency; `comfyui.service` lives only in
`~/.config/systemd/user/`, where a review note suggests a copy in `scripts/`
beside `start-moe-mtp.sh`; and a race between spawning a shell and
registering it (`shell_registry::ShellRegistry`), seen as a flaky test and
not fixed in product code.

**2026-09-26 — appraisal wiring: phase 1 and every phase-2 row but 2a-4,
2e-2, 2e-4b, 2e-4c and 2e-5's appraisal-weighted half are merged and
installed, with 3a and 3a-3.**
`APPRAISAL-WIRING-DESIGN.md` (#291) is the authority, with its rulings in
§6 (R30–R37 of 2026-09-25, R38 of 2026-09-25/26, R39–R41 of 2026-09-26).
What each row built is in HISTORY: phase 1, 2a-1 to 2a-3, 2b-1, 2c-1,
2c-2, 2d-1, 3a and 3a-3 under 2026-09-24/25, and 2b-2, 2d-2, 2d-3, 2e-1,
2e-3, 2e-4a, 2e-5a–c, 2e-6 and 2f
(#322, #324, #327–#329, #332, #334–#336, #338) under 2026-09-25/26. `mecha`
was last installed at 22:40Z from `b3135e1b`, `main`'s tip, and carries
all of it (*Machine state, dated* below). Nothing that measures phase 2 has
run yet: #333, which puts `sessions compare` and `learn --compare-sources`
in the nightly, was then open and held. It merged 2026-09-27 (`f62e345a`,
HISTORY); the 2026-09-28/29 entry above has what followed.
What is open, the follow-ups owed, the minors banked for the owner and the
`CLAUDE.md` drift are at the top of *The goal system* below. Two other
lanes' work of the same day is theirs to record: model switching and the
router (#337 merged, #339 and #340 open) and the qwen3.6 comparison arm now
on `:8080`. `cargo test --workspace -q` at `b3135e1b`, in this worktree's
own target directory, summed over its 36 `test result` lines: 3,358 passed,
0 failed, 4 ignored (3,157 at `8c0f5a9d`, the last count here).

**2026-09-24 — the outbox unclogged: a reply goes from its thread's account,
and the web review reads as mail and sends in one press.** #272
(`97188f8b`). Six staged replies named no `account`; mecha-mail refused each
at send time, the release path recorded the refusal as an *unknown* delivery,
and an unknown item hides every action — the owner could not approve, and
Send looked like it did nothing. `mail_reply` / `mail_get_thread` /
`mail_triage` now act in the one account whose read of the thread returned
messages (`thread_home`; an empty read holds nothing, because Graph answers a
foreign `conversationId` with 200 and `[]`). The web outbox drops the
armed-only confirm sheet — every assistant draft is armed, so it was on every
draft — and draws each link's full destination inline instead; the reasoning
is in `ARCHITECTURE.md` §the outbox, and **it is a ruling for the owner to
ratify**, which the later review passes named as such without objecting. A reply
names its recipient only from a split it can prove: mecha-mail ends every
thread read with `--- end of thread · N messages` (`thread_footer`), and a
clipped or miscounted read is shown verbatim, naming nobody. **Deployed
2026-09-24** (`mecha`, `mecha-mail`, `~/.mecha/web/dist`, `mecha-serve`/
`-slack`/`-triggers`/`-drain` restarted; the build is #272's head, which
differs from main only by #273's comment). **Two drafts were left
`check sent`** by the old refusal — never sent, since the account check runs
before any provider call; reconciling them is the owner's. The follow-up
branch `fix/outbox-followups` rereads a reply's thread when it opens
(`sinceDrafted`) — one live draft's thread had gone from one message to three
while it waited — and carries #272's review minors. What stays open is under
*Mail* in *What to do next*.

**2026-09-24 — a stale date is caught by the calendar instead of believed,
and the zone is configured once.** #243 (`9308c00b`) and #267 (`a5140ed2`)
are the tool-boundary half of #238's clock arc. `calendar_list_events` and
`calendar_freebusy` take `now` / `today` / `tomorrow` / `yesterday` / `±Nd`
and resolve them on the server (`time::window`, one definition for
`mecha-mail`, `mecha-google` and `mecha-outlook`), and every answer states the
window and the clock it was resolved against (`time::window_note`). A window
resolves in `MECHA_TZ` alone (`time::window_zone`); without it a relative term
is refused by name, never guessed. And the zone is set once: every `[[mcp]]`
server is handed `[agent] timezone` as `MECHA_TZ` (`McpServerConfig::owner_zone`,
filled by `Config::hand_zone_to_servers`, set in `McpClient::build_command`
beneath the server's own `env`). **Deployed 2026-09-24** (dated machine state
below). **Only the calendar half shipped:** `mail_search` still has the model
write `after:YYYY/MM/DD` itself and answers with no `as_of`, so the
2026-09-14 shape survives one tool over — the first item under *Mail* in
*What to do next*, with the arc's minors.

**2026-09-18 — the grounding arc merged and released as v0.1.21; what is left
is a measurement and a ruling.** #244 (`569d4952`) is `grounding.rs`: one walk
for what a run actually received (first seen wins; compaction's `[stale:`
marker is never evidence; every call listed with `result: Option`) and a
dereference (`admit`) that names what it refuses; gossip's citation check, the
outbox's source join and the diagnostician's carry-over refusal now share it,
and nothing enters the registry — a check the model may decline to call is not
a check. #245 (`d6fc8268`) hands a triage run only the front-door dates that
are literally in the stranger's prose, floor 3 / ceiling 48, the rest shown to
a person with the reason each was refused; the Slack card inherited the rule
because it is built from the same brief. #246 (`ddd302f4`) asks the mail
classifier for the words a deadline comes from, drops a deadline whose words
are not in the message at classification (the store keeps no body), records
`deadline_refused` with a closed-enum reason, and says "dropped" — never
"found none" — in `mail list`, `show`, the sweep and `mail task`. Eight review
passes across the three; the defects were at seams, not in the check
(HISTORY, *Review process*). `docs/VERIFICATION-RESEARCH.md`'s second pass is
the survey that led here. Released as `a5275980` and deployed the same
evening (dated machine state below). `mecha-voice-worker`, held back then
because the shared checkout sat on PR #243's branch, needed no restart
after all: the checkout is back on `main` since 2026-09-24, and the running
worker (started 2026-09-17) already runs `main`'s `worker.py`, last changed
by #231. **Unmeasured, and deciding whether either
new label is ever read:** how often the local model quotes verbatim rather
than paraphrasing; the mail section under *What to do next* says what to read
first. Workspace: 2,781 passed, 0 failed, 3 ignored (2026-09-18, without
required backends); eval 36 cases / 15 tags.

**2026-09-14 — two voice arcs merged and deployed; the next drive is the
measurement.** #228 (`d4b56e00`): the spoken outbox confirmation takes a
*composed* answer ("go ahead and approve it"), re-asks a dropped question once,
and tells the model it will ask aloud — `docs/VOICE-APPROVAL-RESEARCH.md`
is the incident (the first real spoken yes fell through on 2026-09-13) and
what is still unbuilt. #231 (`2b4a89fa`): speech is buffered on the phone
and delivered over the data channel, so a stall delays the owner's words
instead of losing them — `docs/VOICE-LINK-DESIGN.md`, built the day it was
designed, with three mechanisms changed on contact with the code and seven
review passes' findings recorded in it. Both deployed the same day (the
dated machine state below); the voice section under *What to do next*
holds what each left open. Workspace: 2,670 passed, 0 failed, 3 ignored
(2026-09-14, without required backends).

**2026-09-10 — controlled gossip pilot complete; no default change or deployment.**
The native real-MCP comparison finished all 16 exchanges over four synthetic cases
and two seeds, with unchanged frozen inputs and server settings. Peer dialogue
covered 23/42 reference source items after round 1 and still 23/42 after round 3;
own-evidence followups reached 24/42. Seven pairs tied and one favored the control.
Extra peer rounds cost 104 requests and 108,668 output tokens with no coverage gain.
These are source-item counts, not unique world facts or complete proposition recall.
The assistant-reviewed, arm-blind audit also found wrong-person claims despite
literal citations. See the scorecard (`results/gossip-comparison-qwen36-35b-20260910/README.md`, local since 2026-10-04)
for full costs, judgments, one token-limited control response and preserved invalid
setup attempts. Ordinary gossip entry points retain peer behavior.

Full checks passed: 2,628 tests, zero failures, three ignored, with required backends;
build, formatting and warning-free Clippy passed. The main eval remains 36 cases /
15 tags. No installation or service restart. Representative graph coverage,
identity-aware claim admission, production audit attribution and deployment remain
open. This pilot does not justify increasing nightly rounds.

**2026-09-10 — executable correction pilot complete, no deployment.**
`eval/executable-validation.toml` and `scripts/executable-validation.py` ran 96 real
file-tool trials from reset initial artifacts: eight tasks, three seeds, frozen
rules off/on and turn limits 12/10. Keep 12 on this evidence: with rules, passes
were 19/24 versus 17/24; without rules, 20/24 versus 18/24. Lowering the cap caused
two paired regressions and no gains in each comparison. Both-passing pairs used
more calls/turns at 10. Rules had mixed effects (one improvement, two regressions
at either cap), with no individual-rule attribution. Full method, limits and
checks: pilot scorecard (`results/executable-validation-qwen36-35b-20260910/README.md`, local since 2026-10-04).
Required-backend workspace tests passed 2,626, with zero failures and three ignored;
formatting, all-target build and Clippy passed. The initial exposure analyzer
misread the empty rules hash; its reporting-only correction reran no model trials.

**Remaining:** historical followups still need registered starting-state/outcome
contracts before executable validation can replace trace agreement. This pilot's
synthetic file tasks do not establish representative coverage, live-service
correctness or held-out task-family transfer. The staged cap proposal was referenced
by the scorecard, not applied. The controlled gossip comparison is now implemented;
its verified result is tracked above. Representative live-graph measurement remains open.

**2026-09-11 — #223 is merged (`0c5a8352`) and installed; the surface-loss
refusal is live.** The installed binary refuses the three lost-surface probes
on the live corpus before any model call, verified after the install rather
than assumed: `strings` on `~/.cargo/bin/mecha` finds three literals the range
added, each of which counted zero beforehand — `recorded tool(s) are gone from
this machine` (0 → 2), `a surface blob that does not describe them` (0 → 3) and
`permanently unmeasurable, not retried` (0 → 3). Named so a later session can
re-run the check rather than take the sentence's word for it. `mecha-slack`, `mecha-triggers`,
`mecha-drain` and `mecha-serve` restarted and confirmed by their own startup
lines; no process holds a deleted install; the graph MCP answers 13 tools from
the installed path; `doctor` reports 0 broken. `mecha-mail` was not
reinstalled — `cargo tree` shows it does not link `mecha-core` and neither
range touches `mecha-mail` source — and `web/` and `scripts/voice/` are
untouched, so no dist rebuild and no voice-worker restart.

**The benchmark's musl binary was rebuilt and copied, following the recorded
procedure.** It was stale at 2026-09-09 (pre-#223 by content: the literal
`permanently unmeasurable, not retried` counted 0), and it is built from crates
this range changed (`mecha-core/src/replay_run.rs`). Rebuilt from `0c5a8352` by
`bench/build-portable.sh` in a clean worktree — 9m42s, a musl target CI does not
cover — then the static binary copied to the shared checkout's
`target-musl/release/mecha`, the path `bench/run.sh` executes, and verified
there by content rather than by date: `statically linked`, `strings` carries
`permanently unmeasurable, not retried` (0 → 3), and it reports `mecha 0.1.19`.
Same procedure as the 2026-09-03 entry under **Machine state, dated**.

An earlier draft of this entry called that copy worse than leaving the artifact
stale, on the grounds that a fresh mtime over a non-matching tree is the
"a fresh mtime is not a fresh build" trap. That was wrong and is recorded
because the reasoning is the kind that looks careful: the precedent never
trusted the mtime, it asked the artifact by content, which is that rule's
answer rather than an instance of it.

**The remaining hazard is the checkout's branch, and it is not
benchmark-specific.** Two things build or run from that working tree with no
branch check. `bench/build-portable.sh` does `cd "$(dirname "$0")/.."`, and
`bench/run.sh` calls it unconditionally before setting `MECHA_BENCH_BINARY`, so
a benchmark run from the shared checkout would overwrite the artifact just
placed with a fresh build of `feat/appraisal-goal-feedback` and label the
scorecard current — a sharper failure than the stale copy it replaced, because
nothing about it would look stale. `mecha-voice-worker.service` has
`WorkingDirectory=/home/ljchang/Github/mecha` and runs `scripts/voice/worker.py`
from that tree on every restart; that half is latent today only because
`scripts/voice/` is byte-identical between `4dd2fb1c` and `origin/main`, which
is a fact about this week rather than a property of the arrangement. The
hazard is repeated under **What to do next**, because a live hazard recorded
only inside a dated narrative is one the next session does not read. Switching the checkout to `main` is the fix and it is the
owner's move: `HEAD` (`4dd2fb1c`) is an ancestor of `origin/main`, so the move
is a fast-forward, but 19 files are uncommitted there and two hold content in
no commit anywhere — `website/docs/features/appraisal.md` (the `commitment`,
`embarrassment` and `guilt` rows) and `website/docs/reference/cli.md` (the
`--image` flags and the outbox `approve`/`reconcile` verbs), both last written
2026-09-08/09. They are not this session's and were not discarded.

**2026-09-11 — the nightly measurement fixes are merged to `main` (`7f9cc701`)
and installed.** They sat written-but-undeployed for a night, so the 2026-09-11
nightly still ran the old instrument and still reported the defect they fix; a
branch that is green and unshipped measures nothing. Merging them meant a
21-file merge against the v0.1.19 squash and the anticipatory lane — resolved by
authority, since files the fix never touched held only pre-squash equivalents of
code already upstream. Verified on the merged tree: release build, `fmt --check`,
warning-free Clippy, **2,650 passed / zero failed / three ignored** across 21
suites. Installed from a clean tree at `7f9cc701` and probed with a literal the
range *added* (`followups require the judge-graded continuation path`, 0 before,
3 after); `mecha-slack`, `mecha-triggers`, `mecha-drain` and `mecha-serve`
restarted and verified by their startup lines. `mecha-mail` was not reinstalled:
`cargo tree` shows it does not link `mecha-core` and this range changes no
`mecha-mail` source. `web/` and `scripts/voice/` are untouched by the range, so
no dist rebuild and no voice-worker restart.

Validation now restores recorded tools for followups and records
attempt identities/reasons; unchanged inputs are deferred before coverage selection.
Harness measurements reject ignored effort controls and structurally incomplete
replays, retain arm receipts and classify MCP capability changes as security work.
Gossip anchors targets and carried claims to retrieved citations, records per-round
citation yield, marks automated search traffic and reports filing failures.

Verification (2026-09-10): all-target build, formatting and warning-free Clippy
passed; `MECHA_TEST_REQUIRE_BACKENDS=1 cargo test --workspace` passed **2,625**
tests, with zero failures and three intentionally ignored. The missing-tail
regression test failed under the old admission logic and passed with the fix.
Eval inventory remains **36 cases / 15 tags**. The model server reported four
slots, 262,144 tokens per slot and vision enabled; user service unit states were
read without restarting anything. Installed artifact capabilities and older
sibling-repository claims were not reverified in this pass.

A bounded two-reader/two-round gossip smoke run on one existing target completed
with four explicit no-evidence answers, zero accepted citations and zero verdict
filings. Each round retrieved 16 episode hits; this is neither verified target
coverage nor a dialogue benefit. It exposed an accounting correction: explicit
abstentions now count separately from malformed or uncited answers.

One copied, unprocessed nightly followup also ran in an isolated learning/session
store. Its rules-free continuation requested an extra tool call and was correctly
inconclusive before judging; replay executed no tool. A second unchanged invocation
deferred that input, leaving one attempt/ledger row. This verifies reconstruction,
structural refusal and retry scheduling, not increased gradeability.

The local retirement drill was run once with the unchanged scenario/thresholds
using debug binaries in an isolated test store: its first pair passed both arms,
so the expected regression was not elicited and retirement was not demonstrated.
Do not read this as a successful end-to-end retirement test. Source/test fixes do
not yet establish improved nightly accuracy, a winning tool budget, or a benefit
from additional gossip rounds. Legacy unmarked smoke recordings and representative
live-graph comparisons remain measurement work; the controlled synthetic comparison
is tracked above. Earlier dated environment claims
retain their original verification scope; no deployment was performed.


**2026-09-09 — v0.1.19 is installed from release commit `ef283174`.**
The owner requested a patch release and the update. All four workspace versions
and the release changelog are tagged `v0.1.19`. Local build, formatting,
warning-free all-feature Clippy and required-backend workspace tests passed:
**2,638 passed, zero failed, three ignored**. Web tests and production build
passed. The release workflow published all four crates and the GitHub release;
main CI and documentation deployment passed. The portable benchmark executable
was rebuilt, verified statically linked, installed at the shared checkout
`target-musl/release/mecha` path, and reports 0.1.19.

The installed CLI reports `mecha 0.1.19`; Cargo's installation records identify
all four mail/document executables as 0.1.19. `run --help` exposes
`--appraisal-evidence` and `--mismatch-case`; `outbox --help` exposes `anticipate`
and `outcome`. Slack, triggers, drain, serve and the voice worker restarted;
startup logs and running mecha executable hashes were verified. The served web
page matches the release build, and `/api/ping` returns `ok`.

Both graph executables were reinstalled from clean graph main `940c806`
(version 0.1.5), and the nightly release build was refreshed. The installed MCP
answers with 13 tools; all observed running graph processes match its bytes.
A separate Claude session holds a deleted executable inode with identical bytes;
it was left running. Factory client and remote server both report 0.2.9 and the
remote service is active. The sandbox and host both report Cargo 1.97.1.

The shared checkout remains on `feat/appraisal-goal-feedback` with its existing
uncommitted documentation; installation used the isolated release checkout.
The live worker, parakeet and model-start scripts were proven byte-identical to
the release before restarting the worker. No operator config, model default,
charter, learning store or remote factory deployment changed. The local model
still serves `qwen3.6-35b-a3b`, four slots, 262,144 context tokens per slot.
Eval inventories remain 36 cases/15 tags and 5 assistant cases/6 tags.

This deployment supersedes earlier installation/version claims below. The
historical pilots retain their measured runtimes and are not evaluations of
this release; learning benefit, replay reconstruction and sensor/outcome
measurements remain open. See HISTORY for the release/update record.

**Earlier on 2026-09-09 — appraisal PRs #220 and #221 merged.**
Current main includes confirmed-goal planning and verified-step feedback from
PR #220 (`08ebaaa5`), then anticipatory appraisal from PR #221 (`fa77852c`).
Review fixes preserve unsupported evidence without hiding drafts, keep display
available on appraisal errors, and reject evidence-bearing whole-session probes
until reproduction is implemented. Confirmed-goal planning and inline message
drafts accept owner evidence; `outbox anticipate`
can enable exact-draft guidance, and `outbox outcome` links delivered outcomes.
Source and implementation evidence are recorded in HISTORY under this date.
Since 1f (#302, 2026-09-25), `Homeostat::anticipated_guilt` is only a readout,
the maximum of the per-commitment guilt (`guilt::read_commitments`), and that
per-commitment value is what `planning::Decision::assess` reads for
`ReviewCommitment`; the scalar itself still has no behavioural consumer.

Remaining work for this slice: reconstruct evidence in replay/probes before
forecast grading; measure whether guidance improves task outcomes; add general
alternative comparison and calibrated predictions; connect automatic commitment
capture only after its source/confirmation policy is defined. Current input is
owner-authored JSON, invocation-bound for runs. Mutable attachments, UI feedback
forms, cross-session shame and excitement are outside this implementation.
Old binaries ignore new guidance fields; all releasing processes need this build
before the optional delivery gate can be relied on. The later v0.1.19 update
above installed this implementation.

Historical validation at `fa77852c`: `cargo fmt --all`, warning-free
`cargo clippy --all-targets --all-features`, and
`MECHA_TEST_REQUIRE_BACKENDS=1 cargo test --workspace` passed. Unit suites:
CLI 806 passed/1 ignored, core 1527/1, mail library 151/0 plus mail binary 1/0,
Slack 75/0. Integration suites: CLI anticipation 1, first-run 22, run lifecycle 3,
serve lifecycle 5; core anticipation 12, appraisal fixtures 7, fixture servers 5,
MCP server 13, sandbox backends 9; grounding judge remains explicitly ignored.
One core doctest passed. Docusaurus production build passed; the appraisal page
rendered without browser errors or page overflow at 1440px and 390px.


**2026-09-09 — review status.** The user docs refresh merged as PR #219;
appraisal PRs #220 and #221 are also merged. Historical measurements below
retain their original conditions. Review of the Anthropic transcript finding
found that `body` uses
adaptive thinking, whose documented rules permit an assistant turn without a
thinking block. A live synthetic compatibility check could not run because the
API account had insufficient credits; no provider success is claimed.


Trace replay of recordings containing harness tool calls remains unsupported:
reconstruct their check observations before enabling whole-session or steer/denial
comparisons. `Trajectory::ensure_replayable` enforces this; independent artifact
probes remain available.

**2026-09-09 — appraisal measurement boundary.**
Goal persistence, event attribution, declared plan checks and goal-specific context
are implemented; the implementation history and earlier pilot comparisons are in
HISTORY under this date. Guidance remains opt-in through
`[agent] goal_guidance = true`; declared check execution defaults on in that
legacy/general surface. The separate V4 memory task-chat profile preserves
declarations but deliberately marks verification Skipped.

`mismatch::ArtifactCase::criteria` now supplies owner-bound, post-run field
verdicts and optional pinned count context without sending expected answers to
the acting provider or reflector. `StepFeedback::learnable_failure` excludes
cost-only observations from new behavioral lessons. `extract_interventions`
honors harness provenance in the user role; generic diagnostics do not become
invented owner corrections. These paths are verified in source and regression tests.

**The corrected three-seed Qwen 3.6 35B pilot is complete.** It measured
`c7071ad3`, before the merged review fixes and anticipatory implementation; it
does not establish behavior or benefit on current main. Both arms passed
**30/36 overall, 15/18 transfer and 31/36 artifact checks**. All 72 trials and 54
learning stages completed; all 36 paired outcomes tied and the native gate
rejected promotion. Training yielded 2, 1 and 0 clean criterion reflections per
learning lifetime, below the unchanged minimum of three. A later ordinary
check-change reflection left final counts at 2, 1 and 1. No rules were created,
loaded, validated or retired. No transfer artifact answers entered learning. No declared step check executed;
the five-tool registry omitted `shell`, so check-execution benefits are unmeasured.
See `results/appraisal-attribution-v2-qwen36-35b-20260909/README.md` for the
configuration/exposure audit, exact native-versus-artifact distinction and limits.

The earlier attribution attempt was stopped after a harness-voice mining defect
was found; its 40 completed trials are archived separately and excluded from the
replacement. The corrected runtime's separate trace retirement drill failed its
strict assertion because it elicited no regression; neither rule retired. An
earlier drill passed. Neither outcome is part of the natural pilot score.

**Still open:** measured learning benefit requires enough trusted, predeclared
training failures per independent learner to cross the existing gate, then actual
exposure on unseen tasks. Mid-step reconstruction, forecast-specific grading,
live-service/sensor fixtures and real owner-policy outcomes remain unsupported.
Count-context charter references are associations, not live charter readings.
Semantic interpretation of owner goal corrections and unsolicited mid-run rule
delivery remain open. The current fixture produced no large forecast overruns;
it cannot establish improved calibration. Keep guidance opt-in.

Historical validation at pilot runtime `c7071ad3`: the archived build and Clippy
logs record successful completion but omit command flags, so they cannot
independently establish target/feature coverage. The required-backend workspace
test log records **2,616 passed, zero
failed, three intentionally ignored**. Breakdown: 805 CLI, 22 first-run,
3 run-lifecycle, 5 serve-lifecycle, 1,519 core, 7 appraisal-fixture,
5 fixture-server, 13 MCP, 9 sandbox-backend, 151 mail, 1 mail binary,
75 Slack and 1 doctest. Main eval inventory: **36 cases / 15 tags**, recounted
2026-09-09. The server alias and frozen pilot inputs matched at finish; no install,
service restart, default-model change or operator-learning-state update occurred.
Earlier environment rows retain their dated verification scope.

**2026-09-08 update:** PR [#216](https://github.com/ljchang/mecha/pull/216)
is merged into `main` at `c3f33f4c`, including PR #217's graceful shutdown and
cross-device chat input. The shared checkout was cleanly fast-forwarded to that
commit. The owner authorized the update after merging, superseding the earlier
deployment hold. Installed binaries, web assets and the five long-running
assistant services now use this source; see **Environment as left** for the
artifact probes and remaining stale client process. No release was published.
Implementation and review history live in `HISTORY.md`; feature scope lives in
`ASSISTANT-FOLLOW-THROUGH-DESIGN.md`.

**Verification, 2026-09-08:** the exact merged tree matches the previously tested
branch tree. The workspace suite was rerun during this update with
`MECHA_TEST_REQUIRE_BACKENDS=1`: **2,575 passed, three ignored** (800 CLI,
22 first-run, 3 process-exit, 5 serve-lifecycle, 1,490 core, 5 fixture, 13 MCP,
9 sandbox, 151 mail library, 1 mail binary, 75 Slack, 1 doctest). All-targets
build, formatting, Clippy with warnings denied, frontend tests/build, docs build,
demo coverage and 17 browser checks passed on that same tree before merge.
The web app was rebuilt for installation. An installed-binary smoke in a temporary
`MECHA_HOME` confirmed artifact changes block closure, followed by successful
closure, reopening and cancellation after restoring the evidence.
The base eval set remains **36 cases, 15 tags**; the assistant set has **five
cases, six tags**, both recounted during this update.

**Live evaluation boundary:** the preserved synthetic runs reached **15/15
trials**, all 15 artifact postcondition sets and 6/6 grounding rubrics, with six
requested fixture owner actions. Ten known-answer judge controls also passed,
and all final answers were manually reviewed. These measurements predate the
later review fixes and integration with #215/#217; they are not a fresh live
model evaluation of the installed commit. The reports retain their measured
commits in `results/assistant-follow-through-2026-09-08.json` and
`results/assistant-grounding-2026-09-08.json`. The local judge is the same model
as the assistant. General runtime truth enforcement remains open.

**Remaining follow-ups:** uncertain delivery needs a distinct TUI/doctor label
and a TUI reconciliation action (`mecha outbox reconcile` and web reconciliation
are available); Today spawns a subprocess and reads artifacts on each 30-second
poll; public Rust struct changes need an appropriate breaking release version
before publishing. The previous source audit remains applicable; the follow-up
audit confirms graceful serve shutdown, awaited MCP teardown and typed/steered
input broadcasts are implemented on main, with evidence in `HISTORY.md`.

Public at **github.com/ljchang/mecha**, MIT licensed. The release recorded here
was **v0.1.21**, published and installed 2026-09-18 from `a5275980`
(v0.1.20 was `eab6773f`, 2026-09-11). The dated v0.1.19 installation record
above describes an earlier update; the current deployment is the 2026-09-18
entry under *Machine state, dated* below.

**Reading the earlier orientation below:** these entries describe their dated
work sessions. Their release, installation, service and test-count statements
are historical observations, superseded by the verified 2026-09-08 update
above and **Environment as left**. In particular, statements that an earlier
lane did not install its changes do not describe the current deployment.

**Three lanes were off `main` on the evening of 2026-09-02: the audit
lane, whose approval-rules PR landed the next morning UTC and whose
follow-up is still live; the appraisal lane, landed that day as two PRs in
the agreed order with its two small follow-ups landed that same night; and
a third session's pair
(#144, #145), open and not either lane's to sequence.** `fix/harness-review`
(**PR #139**, the audit lane, merged at `089952f`) carried the six-lane
review's nine fixes — the jail's dangling-symlink follow, the subagent
send-laundering, the cumulative usage frame, `Approver::escalate`,
`last_assistant_text`, `&None` events on in-run side calls, lenient
`stop_cause` reads — and `docs/AUDIT-RESEARCH.md`; its follow-ups landed as
#142 at `9a5ca23`; that lane's `feat/approval-policy` (**PR #143**:
`policy.rs`, `Approver::consult`/`permit`, `[[rule]]`/`[approval]` config)
**merged at `1d21d6b` on 2026-09-03** after nine review passes on the
rebased tree, every one of which found something real and smaller than the
last — the arc is in `HISTORY.md` under 2026-09-02/03. Its follow-up,
**#148** (`feat/approval-policy-followups`), **merged at `c88adf0`** later
the same day after eleven passes of its own: the owner's two rulings of
2026-09-03 — an opaque command matching no rule falls through to the
approver rather than cliffing every glob in every trigger into `Blocked`;
an `allow`/`prompt` on a live-routed tool is refused at `setup`, `forbid`
kept and noted as unreached — plus what the loop found in implementing
them: the fall-through had quietly been doing the inline-eval floor's job
for opaque commands, a redirect target glued to a separator swallowed the
next command, `2>&1` had to be stripped before the separator split, a
here-string's payload is not a file name, `$IFS` and `${…}` glued to
pattern words, the routed-tool check was false under `--no-outbox` and so
moved from `validate` to `setup::live_rules` (a pure function with a table
test), and a project file could launder or un-route the operator's own
rules. `docs/ARCHITECTURE.md` §Approval rules on `main` now states the
rulings and the residue. Nothing was reinstalled or restarted for any of
these: the installed binary predates them.
The third session's **#144** (`fix/draft-shows-its-account`: `OutboxItem`
gains `call_id` and `filled_defaults`, `OutboxStore::stage` takes an
`outbox::Provenance`) merged `main` after both appraisal PRs and
auto-merged the seven code files it shares with them — `appraisal.rs`,
`doctor.rs`, `tool/mod.rs`, `mecha-cli`'s `commands/mail.rs` and
`slack/connector.rs` (all #140), and `outbox.rs` and `frontdoor.rs` (both
#141), plus `docs/ARCHITECTURE.md` — so its only textual conflict was
#142's in `agent.rs` and its remaining risk is the semantic one an empty
conflict list does not cover: `outbox.rs` is the one to re-check, since
#144 changes the staging store's shape while #141 added readers of it
(`Channel::Commitment`, `Depth::given_up`); **#145**
(`fix/voice-echo-on-speakers`) touches
`scripts/voice/`, `VOICE-RESEARCH.md` and one CI job, and nothing any
other lane touches. **The appraisal lane is merged**:
#140 (`feat/appraisal-record`, phase A of `docs/APPRAISAL-RESEARCH.md` §3
and the prediction record) at `15c628d` and #141 (`feat/appraisal-phase-b`,
phase B) at `49166e3`, both on 2026-09-02 after #139 and #142 — see the
goal-system section below for what each holds. Its two follow-ups have
landed: **#147** (`fix/backlog-read-creates-nothing`: `backlog.rs`,
`harness.rs`, `work.rs`'s test guard, `mecha-cli`'s `testenv.rs`), out of
#141's post-merge review pass, at `ac51c93`, and **#146**, the docs change,
at `4cbb196`. Still open from that lane, in order: the
`StopCause::Interrupted` split (Parked vs Cancelled; the `ask_user` park
in `questions.rs` is the one park site, stopping through
`ToolCtx::cancel`) and cancel-then-re-prompt as a steer, both now
unblocked by #139's lenient `stop_cause` read; phase B's three trajectory
counters and the trigger read receipt; the audit lane's planner ask and
critic call, which base on the merged record; charter sensors, designed
at `GOAL-SYSTEM-DESIGN.md` §11.1 and unbuilt. The untracked
`docs/APPRAISAL-RESEARCH.md` the main checkout held from before the
branch existed was a strict subset of the tracked one and was deleted on
2026-09-02.

**0.1.14 is thirty-one commits from three sessions working the same day**,
which is the thing to know about reading its history: the lanes interleave,
so `--ancestry-path` answers "what is in this release" and a date range does
not (see the Measuring trap that count produced).

**0.1.13 is a patch bump carrying two whole subsystems**, which is worth
knowing rather than discovering: 91 commits, including everything the voice
stack and `mecha serve` are made of. That follows this project's own
practice for 0.x — every release since 0.1.1 has shipped features under a
patch bump — but if the version line is ever meant to signal size, this is
the release that argues for it. **Four** crates are on crates.io — `mecha-core`, `mecha-mail`,
`mecha-slack`, `mecha-cli` (the bare name `mecha` was taken, so the CLI
crate installs the `mecha` binary) — published through the tag-driven
`release` workflow with Trusted Publishing, so no registry token exists
anywhere. From v0.1.1 on, a tag and a crate version are the same number.

The knowledge graph is now a **sibling public project**:
**github.com/ljchang/mecha-graph** (fresh history — the private repo's
journal is the data the project exists to hold, so the public tree starts
where every fixture wears a synthetic world), with `mecha-graph`,
`mecha-graph-core` and `mecha-graph-mcp` on crates.io at 0.1.0, hand-published
2026-08-16 (no release workflow there yet; mecha's is the template). The CLI
crate took the bare name deliberately — `cargo install mecha-graph` is the
front door, and mecha-cli's own name was necessity, not preference. mecha
wires it as `[[mcp]] name = "graph"` with `prefix_tools = false`, so the
model calls bare `kg_*` names; the store lives at `~/.mecha-graph/` under
`MECHA_GRAPH_*` env vars.

`mecha-slack` joined at this release, and the reason is worth keeping because
it generalises: **cargo refuses to publish a crate whose non-dev dependencies
are not on the registry**, and `mecha-cli` depends on it. Tagging without
adding it to the workflow's list would have published `mecha-core` and
`mecha-mail`, then failed on `mecha-cli` — a half-published version that can
be yanked but never unpublished. A new workspace member that anything
published depends on belongs in that list in the same change that introduces
it. Its first publish was by hand, because Trusted Publishing can only be
configured on a crate that already exists; TP was added for it immediately
after.

How work lands — branch per arc, one worktree per session, PR-gated, release
by tag — is `CONTRIBUTING.md`'s to state.
CI runs build, test, clippy and rustfmt on every push and pull request; the
Claude review bot runs beside them, and the `@claude` mention bot answers on
issues and pull requests. **Both were repaired on 2026-08-10 night and had
never worked before it** — the review job had failed on every run it ever
made (a credential, on both sides of the OAuth migration that was itself an
attempt to fix it) and the mention job's condition could not be true. Both now
pin `--model claude-opus-5`; without a pin the action runs `claude-sonnet-5`.
Two things about them that will otherwise cost somebody an afternoon:
`claude-code-action` **skips and exits 0** when the workflow file differs from
the copy on `main`, so a workflow change can never be tested by its own pull
request and a green check there means nothing; and the same workflows are now
in mecha-factory but **inert until the Claude GitHub App is installed on that
repository** — the token is not enough, and the job fails with
`Claude Code is not installed on this repository`.
The documentation site builds from `website/` and deploys to
<https://docs.mecha-factory.ai/> — GitHub Pages still hosts it; the custom
domain is asserted by `website/static/CNAME`, which ships inside the deployed
artifact because `actions/deploy-pages` writes no such file itself.
**Since 2026-08-29 (#117) the docs build also builds `web/` and embeds it as
a fixture-backed demo**, so the docs workflow triggers on `web/**` too, and
two gates ride every docs build: `check-demo` (every `/api` endpoint the app
reaches must have a fixture — the boundary list is deliberately enumerated,
never a catch-all, so a new endpoint fails rather than being silently
swallowed) and `render-check` (every page loads in headless chromium; an
uncaught error, a console error, or a page that *drew almost nothing* fails
the build — the last because a wrong fixture shape does not throw, it draws
an empty pane). **The standing obligation this creates: add a page or an
endpoint to `web/`, add its fixture in the same PR** — `web/src/demo/
fixtures.js` is the how-to, `website/README.md` the reasoning; new *views*
are covered free, since the route list is parsed out of `App.svelte`.

The site has a **Factory** section as of 2026-08-08, opening with a live
component gallery at `/docs/factory/gallery`. Its frames are the real pages
generated in mecha-factory (`cargo run --example gallery`), committed there at
`gallery/` and copied in at build time by `website/scripts/sync-gallery.mjs` —
sibling checkout first, public tarball otherwise, warning rather than failing
so the prose still builds offline. The copy is gitignored here; that repo's CI
owns the drift check, because that is where the renderer lives. `overview.md`
landed 2026-08-10; five more pages are planned in
[`FACTORY-DOCS-DESIGN.md`](FACTORY-DOCS-DESIGN.md).

Every commit was verified to build and pass tests **in isolation**, so the
history bisects rather than merely ending in a good state.

First thing to run in a fresh context:

```bash
cargo test --workspace && cargo clippy --all-targets --all-features
```

**Latest measured figure, at `c6ae2c69` (2026-09-29, ~01:40 UTC, in a
worktree): 3,584 tests, no failures, 4 ignored.** Main has moved since
(#390, #391, #394), so a run on today's main will not match it. This is
`cargo test --workspace`, without `MECHA_TEST_REQUIRE_BACKENDS`. By suite:

- `mecha-cli`: 1,018 unit tests (1 ignored) and 80 in its integration
  binaries, 22 of them `first_run`.
- `mecha-core`: 2,169 unit tests (2 ignored) and 52 integration tests
  (13 `anticipation`, 8 `appraisal_fixture`, 6 `fixture_servers`,
  14 `mcp_server`, 11 `sandbox_backends`); `grounding_judge` is 1 ignored.
- `mecha-mail`: 188, plus 1 in its binary.
- `mecha-slack`: 75.
- 1 doctest.

The older figures below are kept as the dated samples they are.

**Not re-measured at session close (2026-09-03, `main` at `b50eb24`).**
When the close pass began (~17:40 UTC) a peer's 169-call appraisal run held
llama-server and this box's rule is no build during inference; when the run
released it (17:56) the deploy's `cargo install` ran (18:04) but `cargo
test --workspace` did not — the owner was closing the session, and the
verifiable fact without the run was CI's green test jobs on `b50eb24`. So
the count below stands as measured at `49166e3` — eleven merges ago
(`git log --first-parent --merges --reverse 49166e3..b50eb24`: #146, #147,
#143, #149, #148, #150, #151, #145, #144, #152, #155), of which #143's
`policy` suite, #144, #148, #150 and #155 added cargo tests — and CI's
test jobs were green on `b50eb24`, which is the fact that was verifiable
without a build. Four of the five open PRs add tests too (#158, #153,
#157, #154; #156 is docs); mecha-26 reports `mecha-cli` alone goes 707 →
715 across its three.

On **`main` at `49166e3`** (#139, #140, #141 and #142 all in), measured
2026-09-02 (~20:30 UTC): **2,160 tests**, no failures — **691** in
`mecha-cli` (1 ignored), **20** in `first_run`, **1,224** in `mecha-core`
(1 ignored: the `kind_override_probe` child half of an environment test),
6 `mcp_server`, 9 `sandbox_backends`, 133 `mecha-mail`, 1 in its
`mecha-mail` binary, 75 `mecha-slack`, 1 doctest; clippy clean. A delta
against the 2,029 below is four merges' worth and is not itemised here;
diff `cargo test -- --list` between the two commits if a count matters.

Expect **2,029 tests**, no failures — measured 2026-08-31 (~12:50 UTC) in
this checkout on `main` at **b132157** (the 0.1.17 release commit): **682** in
`mecha-cli` with 1 ignored, **1,102** in `mecha-core`, the rest unchanged.

The **+3** over 2,026 at `786d8ec` is #130, and it is named rather than
subtracted, because a delta is a commit delta and not an arithmetic one:
`a_group_verdict_says_what_it_does_not_know`,
`the_verdict_line_survives_an_eighty_column_terminal` and
`a_verdict_that_landed_on_nothing_keeps_its_group`, all in `tui::tests`.
Moving `why_nothing_landed` from `serve::review` to `commands::review` in the
same PR moved no tests — they stayed where they were and follow the new path.
The **38** added over 1,988 at `ab0097b` split at the merge level: **+11**
from #128 (the review queue's regroup-cost arc) and **+27** from #127 (the
diagnostician's sight, the workspace split, and the two gate guards —
`guard_regressions` and `MIN_INFORMATIVE_HOLDOUT`; see below).

Both halves were measured rather than subtracted from a single total:
`cargo test --workspace` at `4cfd57d` gives 1,999 and at `786d8ec` gives
2,026. Worth doing that way — summing the per-suite lines by eye gave 2,006
here, because a `grep -v "0 passed"` filter also swallows a suite reporting
**20** passed, and `$6` in `test result: ok. N passed; N failed; N ignored`
is the *failed* column rather than the ignored one. Two off-by-a-column
errors in one measurement of a number that then gets written down.

The previous figure was **1,988**, measured 2026-08-30 (late, ~23:45
UTC) on `main` at **ab0097b** (the #126 merge): **662**
in `mecha-cli` with 1 ignored, **1,081** in `mecha-core`, the rest
unchanged. The **7** added over 1,981 at `6987bc5` split at the merge
level: **+1** from #125
(`every_queue_the_backlog_reports_is_named_and_reachable_from_the_web_home`,
`commands/review.rs`) and **+6** from #126 (the proposals pane's
store-coverage guards and the review-wave regression tests — the
`decide_argv` flag-ordering pair among them, added after a green suite
sat over a 100%-broken reject; see Traps → Review process).

The previous figure was **1,981**, measured 2026-08-30 in this checkout
on `main` at **6987bc5** (the #124 merge, which also folds in #120 and
#123): **655** in `mecha-cli` with 1 ignored, **1,081** in `mecha-core`,
the rest unchanged. The **4** added over 1,977 at `4c7a0e2` are fully
attributed: `mecha-cli` +2 (#124's probationary-conviction-at-2 test in
`commands/rules.rs`, and #120's `the_graph_routes_sit_behind_the_owner_guard`
in `commands/serve`) and `mecha-core` +2 (#124's probation release tests in
`learning.rs`). A caution from chasing that split: two lanes measuring
trees at *different commits* both reached for a provisioning explanation
before a `--list` diff named the one test and the commit it rode in on —
diff the test lists before theorising about the environment.

The previous figure was **1,980**, measured 2026-08-30 on
`feat/retirement-drill` (the retirement-drill arc, three commits on
`4c7a0e2`, before the merge picked up #120's test).

The previous figure was **1,977**, measured 2026-08-30 on `main` at
**4c7a0e2** (the learning-loop-autonomy merge, PR #122: **653** in
`mecha-cli` with 1 ignored, **1,079** in `mecha-core`, the rest unchanged
from the previous count). The earlier baseline was 1,930 on **12d7f4b**,
the night's four merges (#114/#115/#116/#117) on top of the v0.1.16
release. Breakdown: **630** in `mecha-cli` with 1 ignored plus a
new **20**-test `first_run` integration suite (the v0.1.16 onboarding
arc's, #113 — the previous count predates it), **1,055** in `mecha-core`,
6 + 9 in its two integration suites, **133** in `mecha-mail` plus 1 in a
mail binary, **75** in `mecha-slack`, and 1 doctest. The **99** added over
the previous figure span two arcs no pass counted separately — the
v0.1.16 review-and-onboarding arc (#106–#113) and tonight's #114/#116
(the Rust delta `bddd835..12d7f4b` touches exactly `commands/review.rs`,
`serve/{board,chat,mod,review}.rs` and `tui/{find,queues}.rs`) — and the
split between the two arcs was not measured, so it is deliberately not
stated.

The previous figure was **1,831**, measured 2026-08-28 on `main` at
**b26571f**, rung 7's closing piece (#102, the model half of step
appraisal) merged on top of rung 8 (#99, #103). Breakdown: **582** in
`mecha-cli` with 1 ignored, **1,024** in `mecha-core`, 6 + 9 in its two
integration suites, **133** in `mecha-mail` plus 1 in a mail binary, **75**
in `mecha-slack`, and 1 doctest. The **43** added over the previous figure
(1,788 at `d32b288`) split `mecha-cli` +2 and `mecha-core` +41, consistent
with #102's `agent.rs`/`step.rs`/`tool/todo.rs` — this entry's own prose
already describes step escalation as shipped (the paragraph beginning
"Step escalation is different in kind," below), so the count it opens with
has to be the tree that includes it, not the tree this entry's own PRs
alone produced.

The previous figure was **1,788**, measured 2026-08-28 on `main` at
**d32b288**, which carries rung 8 (#99, #103) on top of rung 9 and rung
10 — the tree *before* rung 7's closing piece. Breakdown: **580** in
`mecha-cli` with 1 ignored, **983** in `mecha-core`, 6 + 9 in its two
integration suites, **133** in `mecha-mail` plus 1 in a mail binary, **75**
in `mecha-slack`, and 1 doctest. The **20** added over the figure before it
(1,768 at `63f88b3`) split `mecha-cli` +15 and `mecha-core` +5 — confirmed
by `git diff --stat 63f88b3..d32b288 -- '*.rs'` touching only the six files
#99 and #103 changed (`appraisal.rs`, `tasks.rs`, `tui/mod.rs`,
`voice/mod.rs`, `serve/board.rs`, and `serve/chat.rs` — the last carries
`WireEvent::Affect`'s own wire-shape test, part of the `mecha-cli` +15);
the one rung 9/10 handoff PR in between, #104, is docs-only and moved
nothing (#105 is not in between — it is `63f88b3` itself). Mail, Slack and
the integration fixtures untouched by either.

The figure before that was **1,768**, measured 2026-08-28 on `main` at
**63f88b3**, which carries both rung 9 and rung 10 (#100, `e124f8a`, plus
its own handoff pass #105) — the tree *before* rung 8. Say which tree,
since a count taken between the two would have read differently and did,
one paragraph below. Breakdown: **565** in `mecha-cli` with 1 ignored, **978**
in `mecha-core`, 6 + 9 in its two integration suites, **133** in
`mecha-mail` plus 1 in a mail binary, **75** in `mecha-slack`, and 1
doctest. The **71** added over the previous figure (1,697 at `a0638c8`)
split `mecha-cli` +7 and `mecha-core` +29 for rung 9 (#97/#98/#101 —
consistent with `appraisal::for_session`, `Distiller`'s new `Surprise`
extraction, and #101's four rounds of terminal-escaping and outbox-read
hardening) plus `mecha-core` +35 for rung 10's `charter.rs`/`guilt.rs`
(#100), with mail, Slack and the integration fixtures untouched by
either — 7 + 29 + 35 = 71.

The previous figure was **1,697**, measured 2026-08-27 at **a0638c8**, the
merge commit of PR #92, the last of the nine appraisal-arc PRs (#86, #87,
#93, #88, #89, #90, #91, #94, #92) to land that day. The **131** added over
the figure two merges back (1,566 at `85b244c`, before any of the nine
landed) split `mecha-core` +99 and `mecha-cli` +32, with every other suite
unchanged — consistent with an arc that was almost entirely appraisal
logic, learning-UI panes and the replay surface store, none of which touch
mail, Slack or the integration fixtures. An intermediate count of 1,690 at
`c630ff9` (after #86, #87, #93, #88, #89, #90 but before #91, #94, #92) was
measured and superseded within the same session; it is not carried forward
as a separate step in this chain because nothing was ever built or read
against it.

Clippy and rustfmt are clean at that commit, **measured locally**. CI is a
separate claim and a weaker one, and it must be made per **sha**. Every PR
in the context-pressure arc (#66, #67, #69, #70, #71, #72) was checked with
`gh api repos/ljchang/mecha/commits/<sha>/check-runs` against its own head
commit before merging, all six jobs green — `gh pr view`'s rollup follows
whatever head the PR currently has, which is correct and moves, where a
sha-addressed query pins the evidence to a commit that cannot slide. The
merge commits themselves and `be75b73` are *unverified*: CI runs on pushes to
`main`, but nobody has confirmed the result on this sha.

That distinction is not pedantry; it cost an hour and a wrong sentence in
this file. Read Traps → Environment before writing "CI passed" anywhere:
three separate mechanisms were producing green-looking evidence for
untested commits on 2026-08-26.

**Measure the merge, not either side of it, and attribute with a commit
range** — the lesson of this particular count, and the reason those numbers
are `git diff v0.1.13..HEAD` per suite rather than a `git log` sweep. Three
sessions landed work the same afternoon; two wrote down a figure measured on
their own tip (1,365 and 1,367), neither describing the tree anyone would
check out, and the attribution sweep then ran inside a worktree cut 31
minutes before `5b187c5` existed, so three `mecha-core` tests had no lane.
Two wrong mechanisms were proposed for that before one was measured — they
are recorded in HISTORY under Traps → Measuring, along with the genuine
`--since` hazard that turned up while chasing it. Note also that the earlier
line said "2 doctests" where there is one plus a single test in the
`mecha-mail` binary; the total was right and the breakdown was not.

The previous figure was **1,343**, re-measured at the v0.1.13 tag
(068a659); the same number was measured earlier at f6a39a5, the
night of 2026-08-24, after the voice-controls and web-surface-arcs merges. The 20 over the count before it are
`mecha-cli` +13 and `mecha-mail` +7 — the phone surface's Arcs A/B/C and the
dictation route, plus the `mecha-mail` tests that the 08-24-evening count had
set aside as "an uncommitted docs WIP that is not this arc's to count" and
which have since landed. The previous count was 1,323, measured the evening
of 2026-08-24 in a clean worktree after the web-review-surfaces arc (680 /
429+1 / 122 / 75 / 15 / 2), and 1,281 before that, measured the evening of
2026-08-23
after the groups/cascade, clean-evidence-learner and graph-surfaces arcs (679
in the `mecha-core` lib suite, 388 in `mecha-cli` with 1 ignored, 122 in
`mecha-mail`, 75 in `mecha-slack`, 15 across the two integration suites that
need real backends, and 1 doctest). The 12 added over the morning's 1,269:
the clean-evidence reflector (4 in core), the cascade/Fan refusals and tally
(3), the groups envelope/parser and /find modal (3), and the Slack `note`
and `queues` command words (2). The morning's 14 over 2026-08-22's 1,255
were `mecha review`'s tally and refusals, the `/queues` modal's parsing,
tier filter, item detail and tiny-size draws, and `exe::self_exe`. The 9 added over 2026-08-21's 1,246 are the harness store,
override layer, and doctor's harness/starved-learner checks; the 24 before
that were the search-chain, cache-lens and outbox-approval arcs. Earlier 2026-08-21 counts were 1,222,
1,213, 1,210 and 1,192; the 2026-08-20 counts were 1,140 at `cfa2cc2` and 1,105 at 0.1.9,
the 2026-08-19 count was 989 and the 2026-08-18 one 936; the growth from 707 (2026-08-10) spans the 0.1.3–0.1.9 arcs, and each
release's CHANGELOG entry names what its tests pin. **A flake has now been seen twice and is still unidentified.** Once in
`mecha-core` on 2026-08-08, and again on 2026-08-19 (`cargo test --workspace`
reported `506 passed; 1 failed` in the `mecha-core` lib suite, then four
consecutive clean runs of the same suite and the whole workspace). The failing
test's *name* was not captured either time, which is the thing to fix next
sighting: run the suite so the `failures:` block survives, rather than grepping
for a summary line. Two sightings eleven days apart in the same crate is a
pattern forming, not noise to keep ignoring — the likeliest suspects are the
tests that share process-global state (`MECHA_HOME`, which the trigger and work
tests set behind a lock) or the `temp_store` helpers keyed on pid plus thread
id.

| Suite | Count |
|---|---:|
| `mecha-core` unit | 1,081 |
| `mecha-cli` unit | 662 (1 ignored) |
| `mecha-cli` `first_run` integration | 20 |
| `mecha-mail` unit | 133 (+1 in the `mecha-mail` binary) |
| `mecha-slack` unit | 75 |
| integration (`mcp_server` 6 + `sandbox_backends` 9) | 15 |
| doctest | 1 |

Measured 2026-08-30 (~23:45 UTC) on `main` at `ab0097b`, same tree as the
first prose figure above (1,988). The table had drifted two counts behind the
prose once already, which is the failure mode of stating one fact twice — read
the prose if they ever disagree again, and fix the table.

The integration tests need docker (with `debian:stable-slim` and `python:3-slim`
pulled) and `python3`; without them they skip and say so. CI sets
`MECHA_TEST_REQUIRE_BACKENDS=1` so a missing backend fails instead of quietly
passing — a silently skipped test reads exactly like a passing one.

**The system prompt is wired.** `~/.mecha/config.toml` points
`[agent] system_prompt_file` at `prompts/agent.md`. It was not, for the whole
life of the project before 2026-08-03 — `RunConfig` recorded
`system_prompt: null`, and the model had none of that file's guidance. Check it
is still set before concluding anything about model behaviour.

## What exists

A working agent harness, used and measured rather than just compiled.

| Area | State |
|---|---|
| Providers | Anthropic (raw HTTP, **verified live**) + OpenAI-compatible (llama-server, vLLM, Ollama) |
| Agent loop | Streaming, tool dispatch, parallel execution (authored serial order in the durable task profile), forced final answer |
| Tools | `fs_read/write/edit/list`, `shell`, `http_fetch`, `todo`, `web_search`, `ask_user`; `recall` on session-recording front-ends (chat, TUI, resumed runs) — searches the transcript union, including what compaction rewrote away |
| Planning | `Phase::Plan` hides writing tools structurally — not offered, not dispatchable |
| MCP | stdio client; per-server on/off; capability overrides that only widen; `prefix_tools = false` for a server whose tools carry their own namespace (collision fails startup loudly) |
| Memory | Independent owner information in mecha-graph over MCP; default-off Mecha-owned encrypted episodes and CLI Task/Plan state through explicit memory adapters. No task-board or owner-graph migration is implied. |
| Subagents | `Agent` wrapped as a `Tool`, allowlisted registry, per-profile model |
| Search | `SearchBackend` trait — Exa, Tavily, SearXNG — a preference-ordered chain, first to *answer* wins. An exhausted chain of genuine empties is an answer; only a chain where nothing answered is an error. `prefer_deep` promotes a backend to the head on `depth: "deep"`, reordering and never filtering, so every backend stays reachable as a fallback at either depth. Since #241 each backend also declares an egress class **per depth** (`SearchBackend::egress`, defaulting to `Chosen`): searxng and tavily blind at both, **exa blind at quick and not at deep** — `deep-reasoning` fetches pages the query steers it towards. An armed conversation is served by `search_blind` (blind entries, quick depth) and the result says so on every exit path, empty and failing included |
| Security | Path jail, SSRF guard, trifecta interlock, leak guard, capability model. The send axis is a **class** since #241 (2026-09-17): `Egress::None < Blind < Chosen`, `union` a max. The interlock fires on `Chosen` — a recipient the *model* names — and `block_sends_after_private` on both, so `web_search` (schema has no destination) keeps working in a conversation holding mail or graph data. `docs/EGRESS-DESIGN.md` |
| Sandbox | `shell` and MCP servers confined via bubblewrap, docker, or landlock (no-privilege file confinement; never narrows egress — UDP is unrestrictable, and the preflight plants a home file and requires the confined read to fail) |
| Budgets | `max_turns`, `max_output_tokens`, `max_cost_usd`, cost accounting |
| Control | Ctrl-C cancels mid-stream and keeps the partial turn; mid-run steering |
| Context | Two-pass compaction: thin tool results, then summarise. Taint preserved, a tool's own state (the todo list) crosses verbatim, the states a mid-run rewrite replaced ride `Conversation::rewritten` into the session record, and a per-run cache lens watches whether the cached prefix is actually reused (warns only on unexplained re-payment) |
| Interfaces | `run`, `chat`, `tui`, `batch`, `eval`, plus `review` / `outbox` / `trigger` / `work` / `proposals` / `rules` for review and upkeep, `slack` for the remote control, and `serve` for the tailnet web surface |
| TUI | Slash commands with menus and completion; switch model/provider/mode/MCP mid-session; shift+tab toggles planning. Review lives here too: `/queues`, `/outbox`, `/frontdoor`, `/mail`, `/tasks`, `/skills`, `/polls`, `/doctor` and (2026-08-23) `/find` modals drive the CLI like `/triggers` does — plus `/note` for one-line graph capture — the status line badges pending drafts, and `/review now\|later\|auto` decides what happens when a run stages some — scoped to that run's items by an id-diff, tainted drafts never auto-released, the mode set only by command (never parsed from the prompt). Detached releases/extractions/triages are watched and their results reported without a reopen |
| Slack | `mecha slack` — a remote control: Socket Mode from home, an owner allowlist bound by a locally printed nonce, a thread as a `Conversation`, streamed answers with a task card per tool call, approval cards (incl. "allow for this run"), outbox review cards, files both ways, `notify`; owner-gated command words `doctor`, `triggers`, `review now|later|auto`, and (2026-08-23) `note <text>` — a deterministic capture matched before the text can become a prompt — `queues`, the read-only backlog rollup, and (2026-08-24, adopted from an orphaned WIP) `tasks`/`task`, the GTD board as command words. **Merged 2026-08-09 (PR #25) and running as `mecha-slack.service`** |
| Web surface | `mecha serve` (2026-08-24, extended the same evening) — the tailnet web app: binds 127.0.0.1 with no flag to widen it, `tailscale serve` is the door (`:8443`), every request must carry `Tailscale-User-Login` equal to `[web] owner_login` (global-file-only config, stripped from project layers like `[slack]`; refuses to start ownerless), strict self-only CSP. Pages: Home dashboard (`review queues --json` + `doctor --json` as child processes, a dash never a zero), streaming chat over SSE (one shared agent, per-session `RunContext` on the Slack connector's pattern — keyed sessions with validated directory-safe names, jails under `~/.mecha/work/web/<key>/`, steering, cancel, context gauge), outbox review (whole `DraftView`, source reads behind a gutter, taint sheet with exact args, approve `--yes`/reject/edit as CLI children), graph-queue sample deck (seed printed, verdict ≠ resample), tasks, notes + `kg search`. Per-session `ask` mode: live approval cards (deny-with-reason is a real user correction; timeout is `Blocked`) and `ask_user` option cards routed by the run's jail (`Asker::ask_in`); pending cards ride the transcript read so a locked phone reloads into them; cancel drains parked cards. Evening additions (2026-08-24): the **mail page** (`serve/mail.rs` + `Mail.svelte` — store read for the list, `mecha mail show` as the one thread renderer behind a gutter, closed-verb `/api/mail/act` with spam the only confirm; drafting verbs spawn detached into the outbox), the **graph queue at all three depths** (classes with server-stamped tiers from `tui::queues::Tier::of`, per-class similarity groups, and the cross-class global layer with a threshold stepper — see the graph repo's `similar.rs` for the invited-crossing rules), and **files** (`serve/files.rs`: uploads into the session jail's `inbox/` announced as paths, downloads that re-prove containment, images the only inline type). Assets are a build artifact at `~/.mecha/web/dist` (update skill surface 1b). **2026-08-25**: `review now` reached this surface — a finished run emits the ids it staged and the page draws a confirm card built from `/api/outbox/{id}` (whole `DraftView`, taint above everything, source reads behind a gutter, Send now / Later); notes open in place and edit through `mecha kg note --edit <source_id>`, which preserves the note's own `occurred_at`; and a failed graph verdict keeps its card and offers the two ways through (`bind`, accept-as-new-topic) that until then existed only in the TUI. **2026-08-26**: the board learned to delegate — *ask mecha* (`/api/tasks/work`, detached and unattended, because `serve`'s approval cards belong to a chat session's `RunContext` and cannot reach a child process), *stop* (`/api/tasks/stop`), *open the conversation* (`#chat/<session>`, which `Chat` resumes from the route), an agent chip derived from `waiting_on` rather than self-reported, `task:` sessions in the drawer, and the plan rendered in chat (live, from the shared `TodoTool` keyed by jail) and on the card (`/api/tasks/plan`, read out of the transcript because a `tasks work` run is another process). **2026-08-26 (second pass)**: the delegation loop closed — `/api/questions` (list, answer, abandon) so a parked question is answerable from the phone rather than only from a terminal, and the task card's state derived from board + questions + the transcript's outcome record (D16). **2026-08-26 (fourth pass)**: the graph queue became reviewable rather than only tappable — a group opens to its members (`GET /api/queue/items`, a named id set re-fetched by id, never a redraw) and each is verdicted on its own with no cascade, because similarity is the grouping key and members can contradict each other; a candidate's face comes from one `faceOf()` matched to `tui::queues::items_from_json`'s chain (`statement` → `what`), which is what stopped every commitment card rendering `undefined — undefined — undefined`; and a failed *bind* offers a target field, distinct from a failed accept, where naming a target is not the answer. `docs/REMOTE-SURFACE-RESEARCH.md` + `-DESIGN.md`, `docs/TASK-AGENT-DESIGN.md`. **2026-08-29 (#114)**: an **entity page** (`/api/entity` via `serve/board.rs::entity`, `Entity.svelte`, nav entry `graph`) marking unreviewed and denied facts as such; a **surfaced-verdict deck** on the review page (`/api/queue/shadow` + `/verdict`, `serve/review.rs::shadow`/`shadow_verdict`); and **chat tool-result previews** (`WireEvent::ToolResult`, a capped preview of what a tool answered). Same night (#116) the `/tasks` page was repaired — `stateOf` had called the server-stamped `stalled` *field* as a function, a `ReferenceError` on every card of a non-empty board, shipped broken in v0.1.16. **2026-08-29 (#118)**: settings became an **index** rather than one scroll — three rows opening panes at `#settings/<charter|learning|voice>` through the same hash router, each row carrying what is actually in there (a count, or a dash where the store could not be read) — and the gear moved out of `Home.svelte` into the shell (`App.svelte`), one button in the same corner on *every* view at `z-index: 3`, below the app's scrims and sheets (4-6) and drawers (40+). The charter is edited as a list with **drag-to-rank** (`SettingsCharter.svelte`; pointer events rather than HTML5 drag-and-drop, because `dragstart`/`dragover` never fire for touch): position in the file is the ranking, so dragging is the only rank control there can be. Everything above the first `[[line]]` survives a save, and a document the page cannot fully account for — a `parse_error`, bytes it never managed to read, or a comment among the tables — refuses the list editor and opens as raw TOML instead (`unreadable`, `blocked`). Routing moved to `pushState` with a depth stamped in `history.state`, so a back gesture can tell an in-app push from a cold deep link. Two gates ride it: `npm run check-charter-toml` pins the serialiser (`web/src/lib/charter-toml.js`) against `charter.rs`'s own `WEB_EDITOR_SAMPLE` fixture in both directions, and `render-check` now visits the three settings panes. **2026-08-30
(#126)**: the graph tab became the curation surface, iterated live against
the owner's phone in one evening — capture is a chat-idiom composer (send
armed by content, ⌘⏎), the notebook is a bottom drawer pinned in layout
(sortable, filtered, `?limit=` passthrough clamped to the graph's own
200), and the restyled entity card does the identity lifecycle in place:
alias chips with two-tap removal and inline add (`kg alias`/`kg unalias`,
id-only like `retract`), **merge-with-audit-trail** (`/api/entity/merge` →
`mecha-graph proposals file-merge --accept`, so the graph's one no-undo
verb always leaves a decided proposal; ambiguity refused with the
candidate list, relayed whole), **create-on-miss** (`new-person`/
`new-node` from the lookup's dead end), and a read-only `reaches` row of
identifiers (aliases are how a node is spoken of, identifiers decide where
future ingest lands). `serve/board.rs::graph_verb` spawns `mecha-graph`
directly — the owner's lane, deliberately not on the model's MCP surface.
Beside it, `serve/proposals.rs` + `Proposals.svelte`: one pane over the
three proposal stores (harness · rules · graph entities), read-gated
decisions (accept refuses until the item's `show` was rendered; a merge
accept gets its own confirmation sheet), depths that are `None` when a
store cannot be read, and a 503 naming `MECHA_GRAPH_BIN` when the graph
binary is absent |
| Voice | The stack from `docs/VOICE-RESEARCH.md`, built and in production 2026-08-24 (§7 is the build log): Pipecat worker (`scripts/voice/worker.py`, `:7860`), **Parakeet TDT** STT (`mecha-parakeet.service`, `:8992` — Voxtral was structurally unfit: a chat model answers speech instead of transcribing it, and obeys spoken instructions), **Breeze TTS 2** TTS since 2026-10-03 (`mecha-breeze-tts` :8886 behind `mecha-breeze-adapter` :8887, `docs/VOICE-BREEZE-DESIGN.md`; Chatterbox before it, its container stopped and not restarted at boot — no standby, as with Kokoro, removed 2026-08-25 because nothing failed over to it automatically), and the loopback OpenAI facade (`mecha-cli/src/voice/`) **mounted inside `mecha serve`** (`--voice-port 8990`) over the shared agent — one process, one cached prefix, two dialects. The WebRTC offer proxies same-origin through serve (`/api/offer`), behind the owner guard — true of **both** doors since 2026-08-25, and only of `:8443` before it, when `:443` was a file mount whose `/api` went straight to the worker. In-chat voice: waveform button → call overlay (voice-core.js embedded by relative import; threaded transcript pane, cloned-track mic meter, mute, end). **A call is the chat session it was started from (D3, 2026-08-25)**: the page names its key in the WebRTC offer (`request_data`, pipecat's own passthrough), the worker forwards it as `X-Chat-Session` beside the slot key it still mints, and `voice::SessionHost` — implemented by `serve::chat::VoiceHost` — runs the turn on that conversation's messages, taint, transcript and jail, with the facade keeping no record of its own. `chat::begin_turn` is the one implementation both doors go through. Spoken turns arrive on the page's SSE feed live (`WireEvent::User`, block stripped) and are marked `spoken` in the transcript; the D10 block now opens a *switch into speech* rather than a conversation (`last_turn_spoken`), and `--voice-yes` travels with the turn, so a spoken turn runs at Allow while a typed one in the same session obeys the page's mode. D5 ratified: owner speech is typed text, arms nothing. **Voice controls (2026-08-24 night):** the in-chat call overlay (`Chat.svelte`) carries a voice picker (the list is the TTS server's, read live) and a 0.5–2.0x rate slider. They persist in `localStorage` (`mecha.voice.prefs`, `{voice, speed}`, read on each connection's first `onVoiceConfig`), so the next call opens where you left it rather than resetting to whatever the worker booted with. That key originally synced two shells; the standalone page was retired in 876580e and the preference is why it stays. On Breeze, `default` is the clip `default.wav`, a reserved name; a missing one is a 503, never another voice (`docs/VOICE-BREEZE-DESIGN.md` §4). The controls are driven by a `voice-config` RTVI message and `session.voiceConfig(patch)` on `voice-core.js`; the server's reply is what renders, so a refused value never leaves the control showing a rate the worker is not speaking at. Rate other than 1.0 is the adapter's buffered WSOLA stretch (`audio_stretch.py`, ruling D4); at 1.0 the PCM streams through. The references come from `make-voices.py` (Kokoro presets, Apache 2.0, nobody's identity) and `add-vctk-voices.py` (VCTK, CC BY 4.0), each with its exact transcript beside it, and the server reads the directory live (`GET /v1/voices`). **Call teardown, 2026-08-25:** the pipeline's idle timeout was pipecat's unchosen 300s default and killed a call five minutes into any pause — raised past a conversational silence and it now *announces itself* over the data channel before tearing down; client-side, ICE `disconnected` is a 15s grace window rather than a hang-up, since only `failed`/`closed` are terminal (no ICE restart: pipecat's `restart_pc` fires the very event this worker cancels the pipeline on). **Spoken outbox confirmation, 2026-08-25:** a run that stages drafts is asked about aloud — the offer composed from the store through `DraftView::spoken`, the answer matched by `review_policy::parse_answer` *before* any model sees it, so the release decision never enters a context window |
| Sessions | Append-only JSONL, resume, taint recorded, `RunConfig` per attach |
| Replay | `replay.rs` diffs trajectories, `replay_run.rs` drives them — `mecha replay`, incl. cross-model. Counterfactual probes **branch** rather than regenerate (`counterfactual::branch_at` + `drive_branch`, 2026-08-30): the recorded prefix is resubmitted verbatim and only the continuation is sampled, so pre-point divergence is structurally impossible; replay wrappers narrow egress to `None` in the non-executing modes, and a recorded surface rebuilds from its `SurfaceStore` blob — dead tools included, recorded descriptions winning over live rewordings |
| Hooks | `pre_tool` (can deny, fails closed) / `post_tool` / `session_end`, JSON on stdin |
| Outbox | `[outbox] tools` staged for review instead of executed; `mecha outbox` list/show/edit (`--body-file` for surfaces with no `$EDITOR`)/**review**/send/reject, several ids or `--all` narrowed by `--kind`/`--via`; edits mined as writing reflections. Items carry a kind — a publish shows its rendered page, refuses `edit`, and is excluded from the miner — and the jail they were drafted under, so a release resolves paths against the agent's workspace rather than the reviewer's. Release policy is `review_policy.rs` — one encoding for every surface: `now` (the default) puts a finished run's drafts in front of you, `later` leaves them, `auto` releases only untainted drafts of a run that finished clean. Scope is `staged_since`, an id-diff, so no mode touches items another run staged. Since 2026-08-25 `now` reaches `mecha serve` too — a card on the page, a spoken offer in a call |
| Messaging | `[messages]` + `mecha msg send/list/show/dismiss/agents` — a file mailbox between this machine's sessions (`~/.mecha/messages/<recipient>/`, producer-name addressing, per-session liveness registry). Delivery folds in at the steering point with the sender's harness-stamped taint merged first, so a hop launders nothing; attended surfaces hold with a notice, unattended accept; global config only; full mailboxes refuse, identical pending sends dedup. `docs/MESSAGING-RESEARCH.md` is the design record; phase 2 (TUI modal/badge) is scoped there |
| Workspaces | `~/.mecha/work/<producer>/` is a run's workspace and its output directory; `mecha work list/path/clean`, retention nightly. A workspace containing the mecha home is refused |
| Mail | `mecha-mail` crate: Gmail + Google Calendar and Outlook + Graph calendar; **`mecha-mail` is the binary deployments wire** — one account-based surface (`campus`, `personal`) over every mailbox in `~/.mecha/mail/`, reads fanning out, item ops account-scoped; the per-provider `mecha-google`/`mecha-outlook` binaries remain; all sends and calendar writes outbox-routed. **`mail_triage`** (2026-08-18) adds archive/read/unread/spam/trash as a closed `TriageAction` enum, thread-level, in a third capability quadrant — `destructive` but no egress, so it never routes through the outbox and a read-only run cannot reach it. Tagging is deliberately absent: a tag is mecha's own, on the triage record, not a Gmail label or a Graph category |
| Tasks | `mecha tasks` list/add/set and the `/tasks` modal onto the graph's GTD board, reached only over `kg_task_*` — no dependency on mecha-graph and no second reader of its schema. Status letters match `mecha-graph tui` screen 6; nothing confirms (the board reaches nobody and has no delete); a reload re-finds the cursor by id because a status change reorders the board. **2026-08-26**: `tasks work <id>` seeds an agent run from a board item (own session titled `task: …`, outbox-bound, `--unattended` for the trigger posture a detached caller gets) and `tasks stop <id>` asks it to stop through a sentinel it polls — keeping the partial turn, never a kill. The harness moves `waiting_on` to `mecha` for the life of the run and to `@owner` when it ends, so "is work happening" is answered by the board rather than by the run; `kg_task_update` is withheld from the model for the same reason `kg_accept` does not exist, and `setup::subagents_holding` refuses to start when a profile would hand it back. `tasks set --waiting-on` is the hand-driven half. **D16 (2026-08-26, second pass)**: the card's state is derived from three sources and none of them is the run's account of itself — the board says who holds the ball, the question store says whether it is blocked, and the transcript's `Record::Outcome` says how the last run stopped. Seven states, no two rendering alike: `working` (with the `[~]` item as its subtitle), `planning`, `answer needed`, `ready for review` (with its evidence — turns, calls, staged, refused), `the run failed`, `outcome unknown`, and quiet. `unknown` is the honest seventh rather than a hedge: a transcript with no outcome record is a run that never got as far as saying how it went, and calling it either `failed` or `ready` invents the one fact the card is about. `Interrupted` reads as ready, never failed — a person stopping a run is the system working. **Provenance** (2026-08-26, a second lane): a task carries `captured_from` — a *pointer*, kind from a closed set of `mail | frontdoor | session` with unknown keys refused, so it can never become a copy of an email body. `mail task` writes it at capture, `mecha tasks source <id>` follows it with one reader per kind, `POST /api/tasks/source` and the card's `read the …` control do the same from the web, and the TUI offers `o` from the detail pane only — off the key strip, because it is inert on any task somebody typed. **B1/B2 (2026-08-26 evening, both amended before building)**: `✓` is a tap on the collapsed row rather than a chip in the strip (Things: complete is "a tap on the circle only"), and the expanded card *groups* under `hand it over` / `move it` instead of hiding four chips behind a `…` — the survey it cites is about swipe actions on a *collapsed* row, and this card only exists once tapped, so it already is the sheet. Capture is **one box**: `capture::find_when` parses a `when` out of the sentence in Rust, shows it as a dismissable chip, and sends the name **verbatim** (Things, not Todoist). On the web, since #1198 and #1205 (merged and installed 2026-12-22), `n` opens the sheet with the name box focused, Due is always shown, and the second box is Tag (stored as `context`) with the board's tags as chips (`tagChoices`). It detects and never resolves — the span goes to the graph's `parse_due`, so one date parser lives where `+3d` means something; weekdays are deliberately undetected because `parse_due` cannot take one and a chip that lies is worse than none. There is no time of day anywhere in the store, so "at 3" stays in the name |
| Questions | `mecha_core::questions` + `mecha questions list/show/answer/abandon` — the outbox's inbound twin. A delegated run that needs a decision **ends**: `ParkingAsker` stores the question and cancels the run's own token, so the partial work survives and no slot is held waiting. Answering *is* resuming — the answer becomes the next user turn of the session that asked, in the jail it asked from, with its plan restored. Taint is recorded at park time and unknown reads as untrusted, because a question is an inbound request for information composed by a model that may have been reading third-party text. Sixth row in `/queues`; doctor flags one unanswered past 24h. **2026-08-26 (second pass)**: the phone can answer one — `GET /api/questions` is a direct store read (mecha's own store, so `review.rs`'s pattern rather than `board.rs`'s CLI child), the card lands on its task in `/tasks` because D13's own argument is that the Waiting view *becomes* the queue of blocked delegations with no new noun, options are one tap and the free-text box is there because the tool's contract says they are never exhaustive, the taint marker travels (stderr's `⚠` is invisible in a browser), a question whose task is off the board still gets a card, and answering spawns `questions answer --unattended` detached because answering *is* a whole agent run |
| Graph reads | `mecha kg search\|entity\|note` (2026-08-23) — the graph for the person at the keyboard, over the same `kg_search`/`kg_entity`/`kg_upsert` surface the model uses. `/find` is the modal (entities open their full record, facts/episodes open in place, `/` re-edits the query); `/note` (or `/notes`) captures an episode with entities linked on landing, identically to `mecha-graph note`. All fetches off the event loop through watches |
| Documents | `mecha-docs`, the fourth binary on `mecha-mail` — Google Docs/Sheets/Slides under **`drive.file` and nothing else**, so only files mecha created or the user picked in Google's own chooser are reachable, and no instruction inside a run can widen that. Reads are `untrusted_input` and never `openWorldHint`; writes are outbox-routed, because writing into a document a third party can read is a publish. No permanent-delete and no sharing verb, with tests on the absences |
| Remote control | `/remote-control <name>` in the TUI mirrors a live session into a named Slack thread, both directions. Store `~/.mecha/remote/<name>/` (record + inbox + staged files), written by the TUI and read by the connector, which no longer starts its own run in a mirrored thread. Out: `/send <path>`, `mecha slack send`, and the `show_file` tool — whose destination is not an argument and cannot be made one. In: attachments land at `./inbox/`, announced as paths so the taint arms through `fs_read`. Slash commands and `!` stay at the terminal. `mecha slack remote [--sweep]`. `docs/REMOTE-CONTROL-DESIGN.md` |
| Front door | `mecha frontdoor` list/show/extract/next/**triage**/**needs-info**/**close** over `~/.mecha/requests/` — the quarantine between a stranger's request and a run with tools, and the state machine that lets one reach an answer. The extractor is issued no tools and no history; `Record::for_privileged_run` has no argument that returns the prose; an extraction failure routes to a human. `triage` drafts into the outbox and refuses to run unrouted; `reconcile` closes the loop from released items on its own, with no verb to remember. `mecha-factory-publish drain` fills the directory |
| Triggers | `mecha trigger` — a prompt on a cron schedule, unattended: `add/list/show/next/run/tick/daemon/runs`, store in `~/.mecha/triggers/`, ledger in `runs.jsonl`, **the daemon is installed and running here**; a failed `notify` is recorded on the run |
| Skills | `~/.mecha/skills/<name>/SKILL.md` in the Agent Skills format, loaded by a `skill` tool call at three levels of disclosure. User-authored with no mechanism for anything else — no install, no registry, no remote body, none derived from a session — which is why loading one arms no taint. `tools:` narrows the surface and can never widen it; a loaded skill crosses compaction verbatim; `mecha eval` forces them off |
| Learning | the full arc, **ungated since 2026-08-30** (Luke's 2026-08-19 ruling, built): reflect-on-close → `learn --auto` per session close (`learn-live.sh`) and nightly — the counterfactual gate in front of the write (regression refuses, clean applies, ungradeable applies on **probation**, retiring at 2 vs the ordinary 3) — with every pass still writing a proposal as audit trail and superseding its pending predecessors; nightly `rules propose-retirements --apply` retires from the ledger with no human. Git-backed store under `~/.mecha/learning`; validate feeds a per-rule outcome ledger with regression bisection; `mecha learning-report` (+ web trend pane) is the is-it-working view. Budget is 25 active rules and 2600 chars **per domain**, and a run carries only `RUN_DOMAINS` (`behavior` + `writing`) — new domains are opt-in and `unrouted_domains` warns at startup on any that ride in no prompt |
| Run quality | `Record::Outcome(RunStats)` per finished run from every front-end; `runlog.rs` reads the corpus back (`mecha sessions health`, rates split by model, `—` where a denominator is zero); three population checks in `doctor`; `candidate.rs` gates a proposed change on a paired comparison with a deterministic holdout and a work guardrail; `mecha eval --ab-config KEY=VALUE` is the content-sensitive arm; `mecha diagnose` proposes one change from the corpus and prints the command that would falsify it; `mecha harness` (2026-08-22) closes the loop nightly — candidates persisted, measured by session replay, a holdout-confirmed config win auto-accepted into a revertible override layer beneath the user's config, everything else staged for review — see the self-improvement section |
| Queues | `mecha review` + the `/queues` modal — every store waiting on a human in one list: the graph's merge queue, the outbox, the front door, staged rule changes, harness candidates. Four hand off to the modal that owns them; the graph queue is reviewed in place, four levels deep (mechanism → class → similarity groups or a *random* sample → items), `t` filtering by evidence tier and `a`/`r` verdicting. `s` on a class groups its whole queue by semantic similarity (2026-08-23) — every pending item, largest groups first, singletons after — and a group verdict is ONE human verdict: the seed is the owner's, members cascade machine-labeled (`reviewed_by = cascade:<seed>`, invisible to the ladder) onto the exact ids that were on screen; `b` binds a group's subject, `A` accepts creating it, `[`/`]` re-group at a threshold stepped from the value the child reports. An unreadable store prints a dash, never a zero. **2026-08-26**: `B` names a bind target by hand and a failed `b` opens the same prompt — the graph answers an unbindable subject with *name a target with `--to`*, and until then no surface could send one; the prompt owns the keyboard while it is up, because `a`/`r`/`d` below it are verdict keys. Same day, `items --ids` stopped being trimmed to ten by `--top`, which had capped the group dive since the level shipped. **The one place mecha shells out to `mecha-graph`** — the MCP surface has no `kg_accept` and must not gain one. **2026-08-29 (#114)**: the graph's *shadow* queue (review-on-use surfaced verdicts) reached every owner surface — `mecha review shadow` lists and decides (`--confirm`/`--refute`, through the same mecha-graph child), the `/queues` modal grew a graph-shadow row with in-place verdicts riding the generic review level, and `/find`'s entity detail marks each fact's tier |
| Eval | 36 cases, 15 tags (both re-counted 2026-08-20, unchanged), scorecard, `--compare`, sandboxes, verify, judge, multi-turn, run-metadata checks; plus `graph-cases.jsonl` — 10 memory/interlock cases against fixture MCP servers (`--mcp-file`), renamed with the graph and expecting the bare `kg_*` names production serves (scorecards across the rename are not comparable) |

`cargo clippy --all-targets` is clean and should stay that way.

## Environment as left

**2026-12-28, what is installed:** `mecha --version` reads `mecha 0.1.25
(git da26aaef3)`, installed at about 20:57Z with `--features
memory-prototype`. `mecha-slack`, `mecha-triggers`, `mecha-drain` and
`mecha-serve` were restarted and their start lines read. The web bundle is
the build of `b3cfbecc5`; nothing under `web/` changed after it.
`mecha-memory-backup.timer` is enabled, and its first copy
(`20261228T205853Z`: 448 files, 29,901 rows, 20 MB) opened and matched its
digests. What each install replaced is in `~/.mecha/deploy-backups/`; before
going back past `b3cfbecc5`, clear any schedule's `project` line, because an
older build skips a schedule that has one. The mail programs were installed
at 19:03Z from `b3cfbecc5` and hold #1300's sign-in mail check (`strings`);
`mecha-mail/` has not changed since. The vault's programs still wait
for the owner's password. This replaces the `mecha`, mail, web and service
lines below.

**2026-12-27, what was installed then:** `mecha --version` read `mecha 0.1.25
(git e49cc09a7)`, installed at 19:59Z with `--features memory-prototype`.
The web bundle is a build of the same commit, read through the 8443 door.
`mecha-slack`, `mecha-triggers`, `mecha-drain` and `mecha-serve` were
restarted. The `deployed-local` tag is deleted, since main is what runs. The
vault's programs are older: #1276 and #1278 change them and wait for the
owner's password. The mail programs were not reinstalled; nothing in them
changed since `e6ef87d9a`. This replaces the `mecha`, web and service lines
below.

**2026-12-23, what was installed then:** `mecha --version` read `mecha 0.1.25
(git f55288728)`, installed at 17:34Z with `--features memory-prototype`;
`mecha-mail` and its siblings were installed with it, `deployed-local`
names the same commit, and the web bundle is a build of it, read through
the 8443 door. `mecha-slack`, `mecha-triggers`, `mecha-drain`,
`mecha-voice-worker` and `mecha-serve` were restarted then. The binaries
each install replaced are in `~/.mecha/deploy-backups/`. `mecha-vault` is
root's and was not touched. This replaces the install lines below.
Between the two, `e59d03973` was installed on 2026-12-22 at 14:01Z, which
is when the shared step list and the Autopilot move reached the machine;
later installs carried the waits one part at a time.

**2026-12-22, what was installed that morning (superseded above):** `mecha --version` reads `mecha 0.1.25
(git bc88d79b1)`, installed on 2026-12-21 at 19:00Z with `--features
memory-prototype`, and `deployed-local` names `bc88d79b1`. The web bundle
in `~/.mecha/web/dist` is a build of `6878ace5d`, so the Autopilot page of
#1200 is live. Main is `34898f7a1`: nothing of #1201, #1206, #1209 or
#1210 is installed or has met the live store, and #1198, #1199 and #1205
are not in the bundle. The live memory store was moved to schema 10
(planning enabled) on 2026-12-21, with a safety copy at
`~/.mecha/memory-backup-before-planning-20261221`; delete the copy after a
real chat turn records cleanly. Read on 2026-12-22 by the session that
ran the installs, and taken from it for this pass. Not re-read in this
pass: which services were restarted at 19:00Z, the test counts, and every
older dated entry below.

**2026-12-21, task memory:** `mecha` was installed from `c24ce2ddf` with
`--features memory-prototype` at 12:52Z (`mecha --version`, and a
`strings` probe for a sentence #1189 added); `mecha-slack`,
`mecha-triggers`, `mecha-drain`, `mecha-voice-worker` and `mecha-serve`
were restarted then and each start line was read. `[features] memory` is
on, so a non-test task run writes to `~/.mecha/memory`. Verified
2026-12-21; the 2026-12-22 entry above replaces its install and bundle
lines.

**2026-12-20, the engine and Glimmer:** the `llama-server` link on the
GB10 points at b13523 since 03:15Z, with b13129 kept as
`llama-server.prev` and a line in `llama-server.upgrades`. `mecha` was
installed from `dfc20892e` (#1174) at 12:30Z and the router restarted once
at 12:27Z; it lists `muse-glimmer-1.5-30b`, and `~/.mecha/config.toml`
has a hand-written `[providers.glimmer]` with `context_window = 262144`
and no `reasoning_effort` (the preset carries it). Later deploys that day
are under "Where the work is". Verified 2026-12-20 from `mecha model list`.

**2026-12-10 deploys:** two on the GB10. At 04:47Z `mecha` was installed
from `0115e4785` (#969 to #972), built with the `memory-prototype`
feature; `mecha-slack`, `mecha-triggers`, `mecha-drain`,
`mecha-voice-worker` and `mecha-serve` were restarted, and `web/dist` republished; at 13:13Z the same
from `d56a5acaf` (#973), with `mecha-mail`. The router has run engine b13129
since 00:25Z and Qwen4 on two slots of 262,144 since 03:05Z; the config's
`context_window` for both Qwen4 providers is 262144 to match. The router
still starts on Qwen3.6 (the owner's choice), so after a router restart
`mecha model use qwen4-uncensored` brings Qwen4 back. The two open items
are under "Where the work is".

**2026-11-10 graph checkpoint:** isolated Spark source/build and authored-data
qualification only; current totals are at the top of this handoff. No production
binary, service or owner graph was changed and no resident model was called.
Main eval inventory was recounted at 36 cases / 15 tags. Older dated model and
service observations below were not reverified for this increment.

**2026-11-09 packet/appraisal increment:** isolated Spark qualification passed
workspace build, 6,352 default / 6,960 memory-enabled tests (zero failures;
25/30 ignored), native CLI checks and SQLite integrity. The standalone compile
exposed a core-only test assertion, corrected with a scoped feature gate. The
resumed final-source checks passed the core boundary test, 334 standalone tests,
formatting and strict workspace/all-target/all-feature Clippy. The full suite
counts apply to identical runtime code before that test-only correction; both
source snapshots and the original failure are retained. No model inference or
production installation was part of this increment. Current PR/CI state is on
#846; earlier dated machine observations below were not refreshed by this run.

**2026-11-08 memory increment:** isolated Spark builds and synthetic model
comparisons only; no service restart or production installation. The resident
model was Qwen3.8-27b with one slot and 262144 context, verified through its
model-specific props with autoload disabled. Earlier deployed artifacts and
service-health claims below were not reverified. The main eval inventory was
recounted: 36 cases / 15 tags. Test-only HUD assets were built in the isolated
checkout; the interpreter worker was verified against its committed binary hash.

**Verified 2026-09-09 15:56 UTC for the anticipation worktree:** baseline build
and workspace tests passed; final strict workspace tests and Clippy passed
(see the validation summary in Where the work is). `eval/cases.jsonl` contains 36 cases
and 15 tags; no model eval was run for this feature. The local `:8080/props`
reported four slots, 262144 context per slot, and vision enabled. User-unit files
list drain, parakeet, serve, Slack, triggers and voice-worker enabled, along with
frontdoor, mail-classify, ruminate and slots timers. This checks configuration,
not service health or installed feature capability. No services were changed.
Other dated environment/deployment claims below are historical and were not
revalidated by this feature session; they are not a claim about today's artifacts.


**Verified update, 2026-09-08, services restarted at 19:58:54 UTC:** the
shared checkout is `main` at `c3f33f4c`. `cargo install --locked --force`
installed `mecha` and all four mail/doc binaries from that source (version
0.1.18); installed command help exposes workflow recovery, delivery reconciliation
and tool profiles. The isolated workflow smoke exercises the installed executable.
The rebuilt web app at `~/.mecha/web/dist` serves `index-DNZNOS00.js` through
HTTPS :8443, byte-identical to the installed file (SHA-256
`054f5d04b837664723388a1ddb424b580b7fa4dd040686a58c9dcd37f142d073`).
The page, bundle, Today and graph-backed task routes return 200; workflow and
outbox reconciliation POSTs without the request header return 403.

Serve, Slack, triggers, drain and the voice worker restarted after installation.
Fresh journal entries show both serve doors, Slack's connection, the trigger tick
schedule and Uvicorn on :7860; drain holds a new `factory-publish drain --wait 25`
child. The running serve/Slack/trigger executables resolve to the installed path,
without deleted inodes. Both checked-in serve unit files were copied and the user
manager reloaded: effective `KillMode=mixed`, `TimeoutStopUSec=3min`. The
standalone voice-serve unit remains disabled/inactive. The serve PATH drop-in is
preserved; every active or timer-fired mecha caller has `~/.cargo/bin` in its
effective PATH. The five-verb slots sweep and required outbox classifications
were verified. Timer-fired jobs were left to their normal schedule.

Both graph binaries were reinstalled from clean public `mecha-graph` main
`940c806` (0.1.5); `cargo build --release` also verified the release artifact
used by the nightly job against that source.
The installed MCP answers with 13 tools; the full installed mecha registry
reports 63. One existing Claude process (PID 4002136) still owns a deleted graph
MCP executable (PID 4002189); restart that host session to refresh its child.
It was left running because it belongs to another session.

The benchmark executable was rebuilt with `bench/build-portable.sh` from the
same merged source. `file target-musl/release/mecha` confirms static ARM64
linkage, and the executable exposes `workflow recover --reason`; SHA-256 is
`4ff02133a02821b03f17f8747ceb509347698a4b893b81e84492a3cd71fbf3c1`.

Factory main was fetched and is clean at `5359783`; installed client and the
active remote server both report 0.2.9, matching the latest release. The server
version was also checked through its running `/proc/<pid>/exe`; it has zero
automatic restarts. The remote checks were read-only. Sandbox and host both report Cargo 1.97.1, so no sandbox
rebuild was needed. The local model still reports `qwen3.6-35b-a3b`, four slots,
per-slot context 262144 and vision enabled. The 15 mecha unit files retain their
enablement. Neither model server nor Parakeet required a restart: their launch
files were unchanged across the checkout fast-forward. No live config or trigger
file was edited. Rollback copies of web assets and both unit files are in
`/tmp/mecha-update-backup/`; update logs are `/tmp/mecha-update-*.log`.
During the update, unrelated edits appeared in the shared checkout at
`website/docs/getting-started/configuration.md` and
`website/docs/reference/configuration.md`; they were left untouched. This
handoff is isolated on `docs/assistant-update-handoff`. Older credential,
private-store, installed-artifact and remote-deployment claims below remain
dated observations, not freshly verified state. This update supersedes their
earlier binary, service and factory-version claims.

**Source clarification, 2026-11-09:** the packaged `llama-local.service` now
executes installed `mecha-router` with an explicit preset path. The older router
warning below describes a dated installation, not the current packaged template.
Voice/Parakeet working-tree consumers and portable benchmark builds still require
branch/blob checks. This source audit did not inspect or change live unit overrides.

> **This checkout is a live service's `ExecStart`. Do not `git stash`, `git
> checkout --`, `git restore` — or `git checkout <branch>`.**
> `llama-local` runs `/home/ljchang/Github/mecha/scripts/start-router.sh`
> **literally** (since 2026-09-27, through the drop-in
> `llama-local.service.d/router.conf`; it sources `scripts/mmproj.sh`, and
> the unit's own `start-moe-mtp.sh` is the rollback), so those files in this
> working copy *are* the server's launch command. Anything that
> rewrites it — a branch switch, a revert, a stash — changes how the model is
> served on the next restart, and it comes back healthy and merely behaves
> differently, which is the worst way for it to be wrong.
>
> As of 2026-08-21 the clone is on **`main`** and the script is **committed**,
> so the sharper 2026-08-20 hazard (a parameterised but uncommitted script that
> a routine `git checkout main` would have reverted) is retired. The standing
> rule is not: **work on `main` from a separate worktree** and leave this
> checkout where the unit points. That is the correct application of the
> worktree advice rather than a contradiction of it — the arc that owns the
> service-referenced path stays put and everyone else moves.
>
> **The prohibition above got violated twice on 2026-08-30, by two sessions,
> and the mitigation is what held — not either session's care.** Both branched
> in this checkout (`git checkout -b`) without checking, because the rule as
> written is absolute and branch work is not optional, so in practice it gets
> read as advice. Nothing broke: `scripts/start-moe-mtp.sh` hashed
> `d76da36c` identically on `main` and on all three live branches, and
> `llama-local` stayed active. That is the 2026-08-21 fix working, not luck
> being careful. So the rule is worth carrying as a **check** rather than a
> ban, because a check is a thing a session can actually satisfy:
>
> ```
> git diff --quiet <branch> main -- scripts/start-router.sh scripts/mmproj.sh scripts/start-moe-mtp.sh \
>   && echo "same: the switch cannot move the server" || echo "DIFFERENT: use a worktree"
> ```
>
> (Until 2026-09-27 this compared `start-moe-mtp.sh` alone. Nothing edits it
> now that it is the rollback, so alone it comes back equal on every branch.)
>
> `same` means a branch switch here is invisible to systemd. `DIFFERENT` —
> or a *dirty* working copy of that path, which no branch comparison can see —
> means stop and use a worktree.
>
> **Since 2026-09-27 the path is `scripts/start-router.sh`, and it sources
> `scripts/mmproj.sh`.** The drop-in `llama-local.service.d/router.conf`
> clears the unit's `ExecStart=` and names the router script, so
> `start-moe-mtp.sh` is no longer what runs (`systemctl --user cat
> llama-local` shows both lines; the later one wins). The check above covers
> all three files. Run it before the switch: afterwards the file has already
> changed, and it fails by coming back healthy and behaving differently.
>
> The general lesson is in HISTORY under Environment: **"move it to a worktree"
> assumes nothing outside the repository points at a path inside it**, and here
> systemd does.

Running on the DGX Spark (GB10, aarch64, 128GB unified). **Re-verified
2026-08-21**: 8080 up with `total_slots=4`, `n_ctx` 262,144 per slot and
`modalities.vision: true`; 8081 up serving embeddings; 8082 and 8083 down;
SearXNG up on 8888. `~/.cargo/bin/mecha` was reinstalled 2026-08-21 (03:33, then again at
~15:00 and ~17:00 for the search and outbox arcs) and the three long-running
services restarted onto it each time.

**2026-08-23 evening**: `mecha`, `mecha-graph` and `mecha-graph-mcp` all
reinstalled from that day's HEADs (several times; the `update` skill's
stale-process sweep run after each) and the three long-running services
restarted onto the final install. The graph DB migrated to V017
(`reviewed_by`). Operationally pending: **one class has an earned ladder
promotion unapplied** (`mecha-graph ladder --promote` shows and applies it),
and the graph queue stood at **6,569** after the day's review work, down
from 7,296 at breakfast; by the evening of 2026-08-24 it read 7,505 in
`review queues` (the nightly proposes faster than class-at-a-time review
clears), which is what prompted the global similarity layer.

**A version string is not evidence here.** The repository and the binary both
say 0.1.9 and the reinstall changed no version, so `mecha --version` cannot
distinguish a current install from a skipped one — check a behaviour the change
introduced (`mecha run --help` carrying `--image`), and check
`/proc/<pid>/exe` for `(deleted)` to catch a *process* still running a replaced
inode. The `update` skill carries both checks.

**2026-08-24 (re-verified after the 0.1.13 release, ~21:45)**: `mecha
--version` reports **0.1.13** from `~/.cargo/bin`, `mecha-mail` reinstalled
beside it, web assets rebuilt and rsynced to `~/.mecha/web/dist` (the served
door returns the current bundle), and `mecha-serve`, `mecha-slack`,
`mecha-triggers` and `mecha-drain` all restarted onto the new inode and
logging their startup lines. **The graph binaries were deliberately NOT
reinstalled**: another session was mid-arc in the private graph checkout
during the release freeze, and installing `mecha-graph`/`mecha-graph-mcp`
from a working tree in flight is worse than leaving a known-good install
alone — so `~/.cargo/bin/mecha-graph*` was that session's to update, not
stale by accident. **That arc has since landed** (graph main `f312eb0`) and
both graph binaries are installed from it and verified answering twelve
`kg_*` tools. The carve-out paid for itself: checking install times against
the merge is what surfaced `mecha-graph-mcp` sitting an hour stale behind
`mecha-graph` — two crates, two installs, and the MCP one is the only one
mecha reaches at runtime. The update skill now says so in as many words. One `mecha tui` started ~15:10 is still on a deleted
inode with its three MCP children; it degrades gracefully since 0.1.12 and
needs its owner to restart it. Also not refreshed by this pass and
independently stale: the musl benchmark binary (`target-musl/release/mecha`,
built 2026-08-23), so **re-run `bench/build-portable.sh` before trusting any
scorecard against 0.1.13**. The factory client is current at 0.2.7 and the
droplet was not touched.

**2026-08-31 (~12:45, after the 0.1.17 / graph 0.1.4 releases)** — the first
pass in a while where all six `update` surfaces were taken in one sitting, so
this supersedes the install claims above rather than adding to them. Verified
by asking each artifact, never the repo:

- `mecha --version` → **0.1.17** from `~/.cargo/bin`; `strings` on it contains
  `left_pending`, which is the literal the release added, so the install is
  the new *build* and not merely a new mtime.
- `mecha-mail` reinstalled beside it (note: it had been installed from a
  *scratchpad worktree* — cargo reported replacing `mecha-mail v0.1.16
  (/tmp/…/wt/appraisal-fixes/mecha-mail)`, which is the deferred-failure shape
  the web assets already had a rule about, one binary over).
- Both graph binaries at **0.1.4**, and `mecha-graph-mcp` answering **13**
  `kg_*` tools from the installed path (twelve previously; `kg_verdict` is the
  addition).
- The seventh binary — the one `scripts/nightly.sh` executes directly out of
  the graph repo's `target/release` — reports 0.1.4 with `candidate_embedding`
  compiled in. Checked rather than assumed to have been refreshed by
  `cargo install --path`.
- Web assets rebuilt from `b132157` and rsynced (`index-WdOIXhHv.js`,
  replacing Aug 30's `index-BlZ4I5_n.js`, whose mtime matched
  `mecha-serve`'s start time exactly — a normal earlier deploy, not another
  lane's live test; no `deployed-local` tag).
- All five services restarted and confirmed by **startup line**, not
  `is-active`: Slack "1 owner(s), 16 thread(s)", triggers "1 trigger(s), 1
  enabled", serve printing both doors, voice worker on 7860.
- Stale-process sweep clean. Factory client **0.2.8**, droplet already serving
  **0.2.8** (read-only check only). Sandbox image cargo 1.97.1, identical to
  host.

**Not verified, and stated as such:** the *served* bundle. `63242` answers 403
to an unauthenticated curl, which is the owner gate working correctly, so the
end-to-end check is the owner loading the page. The dist on disk is right and
the service restarted after it landed.

**The musl benchmark binary does not exist at all** (`target-musl/release/`
is empty), which is a different state from stale and a safer one: it cannot
mislead a scorecard, and `bench/run.sh` builds it via `build-portable.sh`.
Worth knowing that the build will therefore happen *inside* whatever window
someone starts a benchmark in.

> **Superseded on the binary and the assets, 2026-09-01 ~19:44.** Another lane
> deployed a live test over this — `~/.cargo/bin/mecha` rebuilt from an
> **uncommitted** tree, `~/.mecha/web/dist` replaced (`index-klt_h5v8.js`,
> 8443 confirmed serving it; the 0.1.17 bundle is kept at
> `~/.mecha/web/dist.prev`), five services restarted. Everything else above —
> the graph binaries, the nightly's seventh binary, factory, droplet, sandbox
> — is untouched and still current.
>
> **`mecha --version` reports 0.1.17 and is not the release build.** The tree
> it was built from carries that workspace version, so the version string,
> a fresh mtime and a green install all agree with each other and are all
> wrong together. Do not read the paragraph above as describing the binary
> currently on this box.
>
> The discriminator is the artifact, not the version:
> `strings ~/.cargo/bin/mecha | grep -c "You name conversations"` returns
> **1** on the deployed test build and **0** on released 0.1.17 (verified
> both ways). **`deployed-local` is deliberately NOT set** — that tag names
> the *commit* whose build is installed, and an uncommitted tree has none, so
> pointing it at `HEAD` would assert the release is deployed: the same false
> inference, written down more confidently. The tag becomes honest when that
> work is branched and committed, and that lane will set it then.
>
> **The tree has moved since that binary was built, and rebuilding will not
> reproduce it byte-for-byte.** A `cargo fmt --all` landed on
> `mecha-core/src/session.rs` and `title.rs` afterwards, so the install is
> from pre-format source: whitespace only, no behavioural difference, and the
> probe above still answers 1. Deliberately not reinstalled — spending a build
> against ~19 GB free and no swap to change indentation inside a binary is the
> wrong trade while two llama-servers hold the machine, and a server that
> reloads under memory contention does not recover (`LLAMA-SERVER.md`).
> Recorded because "the tree builds what is installed" is the assumption a
> reader makes for free, and here it is false in a way nothing announces.

**2026-08-24 (re-verified this date, evening)**: `~/.cargo/bin/mecha`
reinstalled again for the web-review-surfaces arc (final at merge `cfab345`)
and `~/.cargo/bin/mecha-graph` + `mecha-graph-mcp` reinstalled from the
private checkout's `global-similarity` merge; all mecha-binary services
bounced onto the final inodes. One `mecha tui` (started that evening) was
seen on a `(deleted)` inode and left running — it degrades gracefully since
0.1.12 but is stale until its owner restarts it.
Production is now **one `mecha-serve.service`** (user unit, `mecha serve
--voice-port 8990 --voice-yes`) owning `:63242` (web, fronted by `tailscale
serve :8443`) and the loopback voice facade on `:8990`; `mecha-voice-serve`
is retired (disabled). New units beside it: `mecha-parakeet` (`:8992`, STT)
and `mecha-voice-worker` (`:7860`, Pipecat, reached through `mecha serve`'s
own `/api/offer` proxy rather than directly). Web assets live at `~/.mecha/web/dist`
— a build artifact, not in git; the `update` skill's surface 1b rebuilds
them. 8080 re-verified this date: `total_slots=4`, `n_ctx` 262,144/slot,
vision true. **Re-verified 2026-08-25** and all four unchanged
(`total_slots=4`, `n_ctx` 262,144/slot, `model_alias qwen3.6-35b-a3b`,
`modalities.vision` true). Workspace tests **2026-08-26: 1,408 pass, 0
fail** (`main` at 8ce53dc, clean tree; 1,377 at 897bd13 the previous day).
Eval: 36 cases, 15 tags, plus 10 graph cases — all three re-counted
2026-08-26, unchanged. The `[web]` section is live in `~/.mecha/config.toml` —
safe now that every installed binary parses it; the outage its early
arrival caused is in HISTORY under Traps → Environment. A `llama-voxtral`
unit still exists at the *system* level (voice arc's; healthy per their
2026-08-24 check, no longer the STT seat) — query it with plain
`systemctl`, not `--user`, or it misreads as inactive.

**2026-08-29 (00:25 UTC) — deployed at `main` = `e8cd549` (#111 + #112),
verified by capability, not version.** `mecha` reinstalled from a worktree
pinned to that merge (the main checkout was a peer's mid-merge feature
branch and was left untouched); web assets rebuilt and rsynced; all five
long-running units restarted and each verified by its startup line. The
workspace version did not bump, so verification asked the artifact:
`sessions appraise --json` carries `sessions_unreadable`/`named_a_goal`,
`stats --json` is the new `{rows, sessions_unreadable}` object, `mecha
tools --json` shows the closure-guard note on `kg_task_update` — and
`mecha-serve` starting at all proves `closure_guard::verify` accepted the
model-facing registry. The stale-process sweep found nothing. Note for the
next reader: `mecha sessions stats --json` **changed shape** (bare array →
object); no in-repo consumer read the array, and the CLI reference records
the change.

**2026-08-29 (01:45 UTC) — v0.1.16 released, and every update surface
verified in one pass.** The tag published the four crates (crates.io
answers 0.1.16) and — first time ever — the workflow created the GitHub
Release itself: release.yml had never been given that job (fourteen tags
published crates with no release; `contents: read` could not have made
one), and the new `github-release` job builds it from the tag's changelog
section. Binaries reinstalled (`mecha --version` → 0.1.16, and this time
the version string is evidence), all five services restarted with verified
startup lines, benchmark musl rebuilt (was Aug 23 / 0.1.12 — a scorecard
would have measured six-day-old code), graph nightly binary current (that
lane's own install, same night), factory client and droplet both at 0.2.7,
sandbox toolchain matches host, stale sweep clean.

**2026-08-29 (03:30 UTC) — the night's four merges (#114–#117) deployed as
they landed, and the running services match `main` at `12d7f4b`.** Three
sessions worked this concurrently; every claim below was verified against
an artifact by a second session before being written here.
`mecha-serve` was restarted three times from the #114 branch (01:48, 02:05,
02:16 final), each with `~/.mecha/web/dist` rebuilt. The 01:48 and 02:05
dists served a **broken `/tasks` page** — v0.1.16's `stalled`
field-called-as-function bug (Traps → Measuring in HISTORY) — proven from
the served bytes both ways: `grep "stalled(" ~/.mecha/web/dist/assets/*.js`
hit the free identifier in the 02:05 bundle (an undefined global survives
minification under its own name) and comes back empty since 02:16. The
deployed binary and dist were built from the branch at `9c2f59c` +
`aa53174`; after the merges that differs from `main` by zero code, so **a
deploy from `main` is safe again** — the roll-off caveat that stood from
01:48 to the merge is retired. `mecha-slack` was deliberately **not**
restarted (pre-#114 inode; nothing it serves changed) at the time — then at
~04:16 the update skill's sweep found it *and* `mecha-triggers` still
executing deleted binaries (including the `mecha-graph-mcp` child) and both
were restarted; the sweep is clean since, and the web dist was redeployed
once more the same pass. The private graph repo's main moved twice
(`378ab8d` shadow list/show verbs, `bdce6c2` `surfaced_total` in the shadow
envelope) and both graph binaries were reinstalled — verified by asking the
artifact (`mecha-graph shadow --help` answers with the surfaced-verdict
queue). The docs site deployed twice, each verified past its green tick:
#115's by the workflow run, #117's by fetching the published pages — the
demo app renders in its iframe and a scripted chat run completes against
the published bundle. Branch state: `worktree-shadow-queue-surfaces` still
exists on the remote (its session holds the worktree; left for cleanup
after that session ends); `fix/tasks-stalled-field`, `docs/appraisal-page-
rework` and `docs/web-surface-demo` are merged and deleted.

**2026-08-30 (~12:45 UTC) — deployed at `main` = `6987bc5` (#124 + #120 +
#123), every claim verified by capability.** `mecha` reinstalled from this
checkout (pulled to the merge first) and proven current by asking the
artifact — `mecha rules list --json` answers with the new `graded` field —
because the version string reads 0.1.16 on both sides of the install and
proves nothing. Web dist rebuilt from `main` and rsynced to
`~/.mecha/web/dist`; the `:63242` door serves the new bundle hash. That
rsync *superseded* the graph-tab lane's `deployed-local` test build
(`67022e5`) — checked first, found to be an ancestor of the merge, so
nothing unmerged was reverted — and the tag is deleted, per the update
skill. All five long-running units restarted and each verified by its
startup line (Slack reconnected with 1 owner / 16 threads; triggers
ticking; both serve doors; Uvicorn on 7860); the stale-process sweep found
nothing. The benchmark musl binary was rebuilt the same hour
(`bench/build-portable.sh`, dated Aug 30, answers `graded` too), so
scorecards measure current code. Deliberately untouched, each for a
verified reason: `mecha-mail` binaries (no diff in `4c7a0e2..6987bc5`),
both graph binaries (different repo, no movement), `mecha-parakeet` (its
script unchanged; a restart costs a model load), the factory client and
droplet (different version line, not part of this deploy).

**2026-08-30 (~23:30 UTC) — both repos merged and the whole machine on
`main`, every claim verified by an artifact.** mecha #125 (`68b4af9`) and
#126 (`ab0097b`) merged; the private graph repo merged its first PR
(`d44e04d`: `kg_upsert` alias `remove`, `proposals file-merge`,
`identifiers` in `kg_entity`) plus the fictional-cast strip (`20f3d38`).
`mecha`, `mecha-graph` and `mecha-graph-mcp` all installed from the two
mains; the MCP server answers **13 tools** with `remove` in `kg_upsert`'s
schema (asked, not inferred). The graph nightly's own binary
(`target/release/mecha-graph`) rebuilt from main at 23:28, and the
private checkout is back on `main` — the 01:30 audit runs merged code.
Web dist rebuilt from main and rsynced; **`deployed-local` deleted**, so
its absence honestly means "main is deployed" again. All five long-running
units restarted 23:29 and verified by their own startup lines (serve's two
doors, slack "Connected … 1 owner(s)", triggers "ticking every minute",
drain started, voice-worker's Uvicorn); stale-process sweep clean. The
**public mirror published**: `github.com/ljchang/mecha-graph` at
`bbbba2a` ("0.1.3"), through `export-public.sh` and a **clean** denylist
gate — the first export attempt was refused on 13 files of life-derived
fixture names, which is the strip commit above and a trap in HISTORY.
llama-server re-verified: `total_slots=4`, `n_ctx` 262,144/slot,
`model_alias qwen3.6-35b-a3b`. Eval: 36 cases, 15 tags, re-counted this
date, unchanged. Workspace tests 1,988/0 (the prose figure above).
`mecha-mail` binaries, benchmark musl, factory client/droplet, and the
sandbox image deliberately untouched (no diff on their surfaces this
session).

**2026-08-26 (00:12 UTC) — installed and restarted again, and one commit
of deliberate skew.** `mecha` reinstalled and all five long-running units
restarted during the day's work, each verified by its own startup line;
`mecha-graph-mcp` reinstalled from the private repo (12 tools, answered from
`~/.cargo/bin`) after `kg_notes` gained `source_id`; web assets rebuilt and
rsynced to `~/.mecha/web/dist`, confirmed by the hash the `:8443` door
serves. The stale-process sweep ran twice and found two the first time
(`mecha trigger daemon` and `mecha slack connect`, both cleared by restart)
and none the second.

**The running binary is one commit behind `main` on purpose.** The last
commit (`874eb6a`) boxes an error type to satisfy a clippy lint the CI
toolchain has and this box's does not; it is behaviourally identical, and a
second session was live in this checkout with uncommitted work in
`serve/chat.rs`, `serve/present.rs` and `Chat.svelte`. Reinstall and restart
`mecha-serve` next time the tree is not shared. **`docs/OPERATIONS.md` gained
the voice worker's real `--allowed-origins`**, which the tracked unit no
longer carries — anything reinstalling that unit from the repo copy has to
substitute them back.

**2026-08-26 — the live graph store was repaired in place, and no repository
records it.** `~/.mecha-graph/graph.db` is not in any git history, so this
paragraph is the only account of it. `mecha-graph repair-id-payloads` merged
**30** placeholder topic nodes into the nodes they were named after, rewrote
**121 of 8,988** pending candidate payloads from node ids to names, and
re-pointed **23 accepted facts** at real entities. The merges are the
irreversible part (`merge_nodes` has no clean undo) and were run on the
owner's explicit ruling, declining a backup first. A second `--dry-run`
reports 0/0/0, so the repair is idempotent and re-running it is the check.
What it does *not* undo: those 23 facts were accepted by a human at a time
when their subject stood for nothing, and they now say what their own
statement always said — a repair, and also a belief changing what it is
about.

**2026-08-25 (13:20) — everything installed and restarted at v0.1.14, and
the version skew that stood earlier today is closed.** `mecha --version`
reports **0.1.14** matching the tag; `mecha-mail` and its three sibling
binaries reinstalled at the same version; `mecha-graph` and
`mecha-graph-mcp` both reinstalled from the private repo at 0.1.3 —
**two crates, two installs**, and the MCP one is the only binary mecha
reaches at runtime (12 tools, answered from `~/.cargo/bin`). Five
long-running units restarted (`mecha-slack`, `mecha-triggers`,
`mecha-drain`, `mecha-serve`, `mecha-voice-worker`), each verified by its
own startup line rather than by `is-active`. Web assets rebuilt into
`~/.mecha/web/dist` and confirmed by the hash the `:8443` door actually
serves. The stale-process sweep found none. `factory-publish` and the
droplet are both current at 0.2.7 — checked, not assumed — and the
`mecha-sandbox` image's cargo matches the host's 1.97.1, so neither needed
touching.

Earlier the same day this paragraph recorded the opposite state, and the
reason is worth keeping: the installed binary was built from main while
the workspace version still said 0.1.13, so `mecha --version` reported a
number the bytes had outgrown — the "a version string is not evidence"
trap arriving through the door that looks most like evidence. Cutting
0.1.14 is what made the version line true again, not a fix to the check.

What has landed on main since the tag, beyond the `--json` flags and the
`/queues` review level: **`/entity` merges two nodes you pick yourself**
(`m` marks the survivor, `m` again confirms with `y` — the only key on that
modal that confirms, because it is the only irreversible one; since
2026-08-30 the web entity page has the same gesture through
`proposals file-merge --accept`, which additionally records a decided
proposal — the TUI path still merges bare), **Esc peels
one layer at a time there** (merge → edit → search → modal), and **every
`/queues` row reports how long its oldest item has waited** beside its depth.
That last closed a real gap: four outbox drafts sat five days behind a row
reading `6`, visible only to `mecha doctor`. Depth is a snapshot; the surface
built because a queue reached 6,434 items unnoticed could not show a queue
growing.

**`mecha-slack` and `mecha-triggers` are on a deleted inode, and that is
intended.** Both read `(deleted)` on `/proc/<pid>/exe`; nothing landed today
reaches either, so the `update` skill's stale-process sweep will flag two
false positives. Restart them on the next change that actually reaches them,
not because the sweep says so. `mecha-serve` **was** in that set and is not
any more (pid 2626147, live inode): the outbox source join and the mail
resolver both run inside it, so it earned the bounce that the earlier changes
did not. The rule this pass confirmed twice: only `mecha-serve` shells out
through `/proc/self/exe`, and the `mail-classify` timer needs no restart at
all because it spawns a fresh `mecha` per run and picks up an install the
moment it lands.

**`:443` now serves the app, and the standalone voice page is gone.**
`tailscale serve` proxies both `:443` and `:8443` to `127.0.0.1:63242`, so the
two doors are the same surface; `scripts/voice/page/` was deleted and
`voice-core.js` moved up to `scripts/voice/`. Verified live this date from
`tailscale serve status`. The docs site was rebuilt but **not deployed**, so
the live site served "two places to talk from" until it was pushed. **Deployed
and verified this date** by fetching
<https://docs.mecha-factory.ai/docs/features/voice> rather than by reading the
workflow's green check — the phrase is gone and the app-only wording is
serving.

**The worktree convention has no retirement policy, and it cost 85 GB.**
Fourteen worktrees had accumulated under `.claude/worktrees/` and various
session scratchpads — essentially **one `target/` each** (17 GB in
`tasks-arc`, 11.7 in `vision-arc`) against roughly 100 MB of combined
source. The convention that produced them is right and is what let three
sessions work in parallel on 2026-08-25; what it lacks is any statement of
**when a worktree stops earning its disk**. Note the shape is already solved
one directory over: `[work] keep` answers exactly that question for
generated output, with `mecha work clean` as the policy and the nightly as
the trigger — which is why `~/.mecha/work` stayed at 56 MB while the
worktrees grew unwatched. `CARGO_TARGET_DIR` pointed at one shared directory
is the structural fix if it recurs; a retention verb is the policy one.

**And clearing them nearly destroyed the only copy of the raw benchmark
trials.** `results/` in main tracked the Terminal-Bench *scorecards* until
2026-10-04, when it was untracked (no run output in a public repository;
the files stay on the operator's disk); nothing ever tracked the per-trial
output, and 1,627 files of `jobs/` — `config.json`,
`result.json`, per-trial `trial.log` from 2026-08-11 — lived only in the
`bench-run-*` worktrees, gitignored. Archived to
`~/.mecha/archive/bench-jobs-2026-08-11.tar.gz` (4.4 MB, file count verified
against disk) before removal. The near-miss is instructive because the rule
was already written down: HISTORY's "a gitignored file in a disposable
worktree dies with the worktree" entry predates this by weeks, and the
check that caught it was counting files on disk rather than trusting a
survey of tracked content.

| Port | Model | State |
|---|---|---|
| 8080 | Qwen3.6-35B-A3B | **A llama-server router since 2026-09-27** (six presets, one resident; `mecha model list`) — the figures here are production's preset. Up, **`total_slots=4`**, `-c 1048576` → **262,144 per slot**, and **`--mmproj` loaded since 2026-08-21 so `modalities.vision` is true** — the per-slot figure is the model's whole trained window (`qwen35moe.context_length`), raised from 32768 on 2026-08-10 after re-measuring. **`-c` costs nothing in speed**: 32k/64k/128k/256k are within noise of each other (~92 tok/s at a 1k prompt, ~80 at 30k), and the 50x slowdown recorded on 2026-08-07 was that day's OOM, not the flag. It costs memory as a startup *reservation* — 21.4 GB at 32k to 28.5 GB at 256k, i.e. weights ~20.7 GB plus ~32 KiB/token. **The full tables, the needle test at 188k, the `-np` trade-off and the two traps live in `scripts/start-moe-mtp.sh`** — read it before touching any of this. **`--reasoning-budget 4096`** (2026-08-07) was believed to be the mitigation for this model's "non-terminating reasoning" — **that diagnosis was wrong and is retired as of 2026-08-10 evening**: the empty turns were tool calls emitted before `</think>` closed, one of them 120 characters long, so no token budget was ever involved. The flag is harmless and stays; the real cause and fix are in `CHANGELOG.md` under 0.1.2. The nudge-retry allowance still resets on productive turns, which remains correct for its own reasons. `~/.mecha/config.toml` and `bench/mecha_agent.py` carry `context_window` and `max_tokens` (**above** the budget; 8192) — four numbers that move together. **`context_window` is `-c / -np`, not `-c`** — llama-server divides the context across slots, so the rule this line used to state was right only by accident of `-np 1`. Read it off the served model's `/props` (`default_generation_settings.n_ctx`) or the startup line's `n_ctx_slot`, never by arithmetic on the flag; on the router that means `served_props http://127.0.0.1:8080 <id>` after sourcing `scripts/served-props.sh`, since a bare `/props` is a placeholder with `n_ctx: 0`. **A vision model is two files.** The weights carry the language model and the vision tower is a separate `mmproj-*.gguf` that `--mmproj` must name; without it the server starts, answers well, reports `modalities.vision: false`, and the model tells anyone who sends it a screenshot that it cannot see images — which reads as a limitation of the weights. `scripts/mmproj.sh` now refuses to start without one. MoE 3B active, in-GGUF MTP (`--spec-type draft-mtp`, no `-md`). **A transient unit** — now `llama-local.service` (`systemctl --user status llama-local`; it was `llama-qwen` when this was written, and that name no longer resolves), not a tmux pane — see below |
| 8081 | harrier-oss-v1-0.6b | **On demand since 2026-09-29 20:43Z**: `llama-embed.socket` holds the port from boot, and the first connection starts the model on :18081 (`llama-embed.service`, `--embeddings --pooling last --embd-normalize 2`) — ~4 s cold, then warm until ten idle minutes. This is where the graph's embeddings come from. One model per process, so this cannot be the chat port as well: pointing both at 8080 sends embedding requests to the chat model. Rollback to always-on: `scripts/llama/install-embed.sh --remove`. |
| 8085 | PaddleOCR-VL 1.6 | **On demand since 2026-09-29**: `llama-ocr.socket` → :18085 (`llama-ocr.service`), for `document_read` and `mecha document`; ~2.6 GB of GPU memory while loaded, none when idle. `scripts/llama/install.sh`. |
| 8083 | Qwen3.8-27B | **down as of 2026-08-20** (was up on 2026-08-16). Nothing in config depends on it, so nothing is broken by it — noted because the previous pass recorded it up and a reader would otherwise assume it still is |
| 8082 | (retired 2026-09-27) | **Do not start it.** gemma-4-26B-A4B is a preset on the `:8080` router now, and the `gemma26` entry points there (`mecha model use gemma26`). `scripts/start-gemma26.sh` beside the router loads a second 26B next to the resident model — the memory failure that reaped jobs twice on 2026-09-27. The nightly validate's judge is the stages' model (`scripts/pin.sh`); a rubric that names `gemma26` resolves to `:8080`. |
| 8888 | SearXNG | up (docker, JSON format enabled) — **but every *general* engine was refusing this IP on 2026-08-21**: brave and google cse `Suspended: too many requests`, duckduckgo and startpage `CAPTCHA`, mojeek `access denied`. The specialist engines (lib.rs, crossref, arxiv, openalex, stackoverflow) answer fine. Partially recovered the same afternoon. This is why Exa and Tavily were added — a scraping metasearch loses the anti-bot race, and the answer is a backend contractually entitled to the data, not a better scraper |

**Start model servers as transient units, not from a tmux pane.** Both
llama-servers were killed on 2026-08-07 as collateral: a runaway test OOMed,
and systemd then tore down the whole `tmux-spawn-*.scope` they happened to
share (`OOMPolicy=stop`). 8080 was brought back with
`systemd-run --user --unit=llama-qwen scripts/start-moe-mtp.sh`, which puts it
outside any pane's cgroup. 8082 has not been restarted.

**Know the slot count before believing a measurement.** Source
`scripts/served-props.sh` and read `served_props <base> <id> | jq
.total_slots` — a bare `/props` on the router is a placeholder with none.
Production's preset runs `-np 4`, so a figure that assumes one slot reads
several-fold wrong, and the per-slot context is `-c / -np`. `bench-slots.sh`
follows the router; `MECHA_LLAMA_NP` sets the slots of the two Qwen3.6
presets (the others fix theirs in `start-router.sh`) — never a second server
beside the router, which is the memory failure the `:8082` row records. The
build defaults to 4 parallel slots and silently splits `-c` across them; the
story of what that cost is in [`HISTORY.md`](HISTORY.md) under Traps →
Environment.

Start scripts are in `scripts/` — `start-router.sh` (what `llama-local`
runs since 2026-09-27, generating every preset), and the single-model
`start-moe-mtp.sh` (its rollback), `start-qwen38.sh`, `start-gemma26.sh` and
`start-e4b.sh`; they resolve the model through `$HOME` with `HF_HUB` and
`LLAMA_SERVER` overrides. Config is `~/.mecha/config.toml`, whose router
entries are listed in *Machine state, dated* (2026-09-27, 01:27Z).

**A release key sits on an agent machine, and that is against the rule the
factory wrote down.** `~/.mecha/factory/release.key` exists here (mode 0600,
2026-08-07), on the same box that runs `mecha-slack.service` and
`mecha-triggers.service` — both active. `mecha-factory/docs/SECOND-CLIENT.md:58`
says "Keep release keys off machines agents use", and the reason is the
ceiling: a paired agent machine's intended worst case is *immutable versions
nobody can read*, and a release key removes that bound. Under mecha the
publish path is outbox-routed so a human still gates each release, which is
mitigation and not the property the rule protects — an unattended run on this
box is one confused-deputy step from a capability the design says it should not
be able to reach. **Surfaced, not acted on**: moving the key is a decision
about how this machine is operated, and it belongs to whoever operates it.
(Verified 2026-08-20.)

**The KV cache is f16, not q8_0 — on either server.** No `-ctk`/`-ctv` on
mecha's llama-server and no `LLAMA_ARG_CACHE_TYPE_*` in its environment; and
`systemctl show ollama.service -p Environment` carries `PATH` and nothing else,
so `OLLAMA_KV_CACHE_TYPE` is unset there too (all verified 2026-08-20). Nothing
in this repository ever claimed otherwise.

It is written down anyway because **the belief has a live source on disk and
will regenerate.** `~/Github/dgx-spark-playbooks/nvidia/txt2kg/README.md:153` —
NVIDIA's own tuning playbook for this hardware — recommends
`OLLAMA_KV_CACHE_TYPE=q8_0` in a *troubleshooting* table ("Ollama performance
issues → Suboptimal settings for DGX Spark"), and `assets/README.md:99` states
"Q8_0 KV cache for memory efficiency" flatly. Both are advice for **ollama**,
not for mecha's llama-server, and neither was ever applied. A recommendation
read as a description is how a machine acquires a property nobody gave it; the
playbook is still there and still says it, so the next reader will believe it
again unless this measurement is beside it.

**Restarting a model server under memory pressure is permanent for that
server's life.** `scripts/start-moe-mtp.sh` records the finding; what it means
operationally is that the `update` sequence must not restart
`llama-local.service` while anything heavy is resident — a second llama-server
under `mecha-graph extract`, say — because a server that loads under contention
stays slow and never recovers. Check tok/s afterwards, not just that the unit
came back up. Liveness is the check that cannot see this failure.

**Web search is three backends now, and none of it is in any repository.**
As of 2026-08-21 `~/.mecha/config.toml` carries three `[[search]]` blocks in
preference order — `searxng` (`base_url = "http://127.0.0.1:8888"`), `exa`
(`api_key_env = "EXA_API_KEY"`, `prefer_deep = true`), `tavily`
(`api_key_env = "TAVILY_API_KEY"`, no `prefer_deep`, a pure fallback). Ordering
was measured rather than assumed: a quick Exa search bills **$0.007** against
Tavily's $0.008, read off Exa's own `costDollars` in the response, and Exa's
recurring free tier is the larger (~1,430/month against 1,000). The
`contents: {text: …}` block mecha sends adds **nothing** — text extracts are
bundled into a search call, though Exa's price list bills Contents separately
at $1/1k pages and predicts otherwise.

**The keys are in a third place that is also in no repository.**
`~/.config/environment.d/mecha.conf`, mode 0600, holding `EXA_API_KEY` and
`TAVILY_API_KEY`. That path rather than `~/.bashrc` because **only
`environment.d` is read by the systemd user manager** — and unattended search
happens inside `mecha-slack` and `mecha-triggers`, so a key exported from
`.bashrc` works perfectly when tested by hand and is invisible to every run
that matters. `.bashrc` now *sources* that file instead of duplicating the
value, so one edit reaches both; non-interactive shells still miss it, which
is why the units read `environment.d` directly. Verified by reading
`/proc/<pid>/environ` of each service, never by assuming the restart inherited
it. `ANTHROPIC_API_KEY` is still `.bashrc`-only and has therefore never been
visible to any unit — harmless today only because every unit runs
`provider = "local"`.

**Two live config changes exist in no repository.** `~/.mecha/` is not a git
repo, so `config.toml` is on one disk and in no history. As of 2026-08-20 it
carries a `[[mcp]] name = "docs"` block running `~/.cargo/bin/mecha-docs`, and
six `docs__*` names in `[outbox] tools` (`docs_create`, `docs_append`,
`docs_replace`, `sheets_create`, `sheets_write`, `slides_create`) — verified
live on the surface after the 0.1.9 install: writes staged, reads read-only,
and `docs_trash` deliberately unrouted because it reaches nobody. A fresh clone
plus a fresh `~/.mecha` would have the binary and none of this wiring.

### Standing machinery on this machine

**Publishing a release changes nothing about a running system.** The installed
binary is `~/.cargo/bin/mecha`, from crates.io, and every long-lived unit keeps
whatever it started with. After tagging v0.1.2 the box was still executing
0.1.1 everywhere — including `mecha-triggers`, which would have fired that
night's scheduled runs on the pre-fix harness, and `mecha-ruminate` at 03:30,
which mines sessions into learned rules that ride in every future prompt.
Use the three-crate line below rather than upgrading `mecha-cli` alone —
`mecha-mail` ships the MCP server binaries and a run spawns them fresh from
whatever is installed, so a partial upgrade leaves the mail surface a version
behind with nothing to say so. Done 2026-08-10 evening
(`cargo install mecha-cli mecha-mail --locked`, both at 0.1.2), then
`systemctl --user restart mecha-slack mecha-drain mecha-triggers` — verified,
and the connector reconnected with its 12 threads intact at 14:28. The timer-driven units — `mecha-slots`, `mecha-frontdoor`,
`mecha-ruminate` — are oneshot and exec a fresh `mecha` each fire, so they need
no restart; restarting them would be cargo-culting. The set that needs action
is exactly the set holding a long-lived process.

- **Two live changes on 2026-08-19 that exist in no repository**, both under
  `~/.mecha/`, which is not a git checkout. The `morning` trigger's `notify`
  line now appends day two to the briefing by shelling out to
  `mecha mail list --aged --surface`, so **the installed binary must carry
  `--aged` before 07:00 or the briefing pastes a clap usage error into
  itself** — caught on the day by running the hook rather than reading it. And
  `llama-local.service` is new (below). A fresh clone has neither.
- **Two model servers are socket-activated since 2026-09-29** —
  `llama-ocr.socket` (:8085) and `llama-embed.socket` (:8081), shipped in
  `scripts/llama/`. The mechanism, and why an idle or rebooted server is a
  cold start and never "connection refused", is `LLAMA-SERVER.md` §Document
  OCR and `DOCUMENT-EXTRACTION-DESIGN.md` §6–§7; rollback for the
  embeddings one is `scripts/llama/install-embed.sh --remove`.
- **ComfyUI is `comfyui.service`** (systemd user, enabled, since
  2026-09-25 17:48Z), and the unit exists in no repository:
  `~/.config/systemd/user/comfyui.service` runs the venv's python on
  `main.py --listen 127.0.0.1 --port 8188 --temp-directory
  %t/comfyui-temp`, with `Restart=on-failure` (a `kill -9` was back in
  about 15 s). The temp directory is on tmpfs on purpose: uploaded
  reference photos and previews land there, never on the SSD, and a reboot
  clears them — incognito's step 4 builds on it. `[image] url` in
  `~/.mecha/config.toml` points at it; with the unit down, `image_generate`
  fails and nothing else notices. A generation holds 12–15 GB of the same
  unified memory llama-server uses, so read `MemAvailable` first; the tool
  asks the server to unload after `[image] unload_after_secs` (default 600),
  so the weights are not held for the life of the unit.
- **The local model server is `llama-local.service`** (systemd user, enabled,
  qwen3.6-35b-a3b on 127.0.0.1:8080). Since 2026-09-27 it is a llama-server
  router (`scripts/start-router.sh` via the drop-in
  `llama-local.service.d/router.conf`): six presets, one resident at a time,
  production loaded at start; `mecha model list` shows them. **It became a
  unit on 2026-08-19 and the reason generalises.** Before that it was only ever
  started as a transient unit, so a reboot restored every *consumer* —
  `mecha-triggers`, `mecha-slack`, `mecha-drain`, `mecha-mail-classify` are all
  persistent and enabled — and none of the thing they consume. The machine
  rebooted at 02:39 that morning and for nine hours every agent run failed with
  a connection error while systemd reported a healthy system. A reboot does not
  degrade this box evenly: it brings back exactly the half that generates load.
  `Restart=on-failure`, deliberately not `always` — a server that cannot load
  should stay visibly down rather than loop.
  **After restarting it, measure tokens/sec and not merely that it answered**:
  `start-moe-mtp.sh` records that a server which loads while memory is
  contended stays slow for its whole life and never recovers. 100.5 tok/s on a
  short prompt is a healthy load; ~82 is the degraded one.
- **Reflect-on-close**: `~/.mecha/config.toml` carries two `session_end`
  hooks, `scripts/learn-live.sh` and `nohup mecha distill … &` — every recorded
  session is mined minutes after it closes. Neither may name a provider: on
  the router a pin is a load (the distill hook's `-p local` was removed at the
  router install; `learn-live.sh`'s default is #346's).
- **Nightly rumination**: `mecha-ruminate.timer` (systemd user, 03:30,
  `Persistent=true`, linger on) runs `scripts/ruminate.sh`: reflect → distill →
  validate `--unprocessed-only` (judge: the stages' model, via
  `scripts/pin.sh` since #346 — the resident model unless pinned) → learn
  `--holdout 0.25 --propose` → `rules propose-retirements` → `work clean` →
  `harness ruminate --sessions 16` (added 2026-08-22: the self-improvement
  pass — see that section). Logs land in
  `~/.mecha/learning/logs/<date>.log`; pending proposals wait in
  `mecha proposals`, harness candidates in `mecha harness list`.
  **Confirmed enabled 2026-08-05; unit `ExecStart` re-verified 2026-08-22.**
- **The trigger daemon is installed and running.** `mecha-triggers.service`
  (systemd user, linger on), enabled 2026-08-06 and confirmed firing on its own.
  `morning.toml` is jailed to `~/.mecha/work/morning`, and its `notify` writes
  the briefing then renders it. A failed `notify` is recorded on the run, so a
  briefing that has quietly stopped rendering does not read as a healthy one.
- **Booking slots refresh every two minutes, and the drain is a live loop.**
  `mecha-slots.timer` (retimed from fifteen minutes, 2026-08-08 evening —
  the calendar→box window was the one real double-booking risk) → freebusy
  from the named account → `factory-publish slots push`, with the
  booking-drain sweep riding the same tick as backstop. The fast path is
  **`mecha-drain.service`**, an always-on loop long-polling the box's queue
  (`drain --wait 25`) so a confirmed booking becomes a calendar event and
  its invite seconds after the click; live end to end since the box's
  v0.1.0 deploy (2026-08-08, late evening — an empty `?wait=4` poll against
  the gate held the full four seconds). The sweep takes a flock (both
  runners share it) and re-verifies each booking against live freebusy
  before creating the event; a conflict parks loudly in the ledger. The
  account is named in the units because a timer cannot ask; the loop script
  runs from `~/.cargo/bin/mecha-drain-follow`, installed like the binaries
  it drives.
- **The front door runs hourly.** `mecha-frontdoor.timer` →
  `scripts/frontdoor.sh`: drain (zero tokens, runs even with the model down) →
  extract → triage, logging to `~/.mecha/requests/logs/`. Enabled 2026-08-07
  and verified with a live tick the same hour — drain acknowledged a held
  record at the gate, and the one flagged request stayed parked for a human,
  which is the quarantine working. Triage refuses to run unrouted, so the
  `[outbox] tools` list is load-bearing for it.
- **The automation consumes `~/.cargo/bin/`, not the repo build.** Reinstall
  (`cp target/release/mecha ~/.cargo/bin/`) after changing anything in the
  learning path, and `factory-publish` too, since `morning.toml`'s `notify`
  calls it. This bit twice on 2026-08-06: once when `ruminate.sh` gained a
  `work clean` step the installed binary did not have, 41 minutes before the
  nightly, and once when a `factory-publish` fix sat unbuilt in the repo for
  nine hours, and a third time the same evening when the daemon's own `notify`
  could not see `~/.cargo/bin` at all. A fourth near-miss on 2026-08-07: the
  installed `mecha` predated the frontdoor triage verbs, caught only because
  the timer's script was checked against it before enabling.

  **Since 2026-08-10 the installs come from crates.io, not from the repo**,
  which is the better habit now that releases are tagged: it installs exactly
  what the world gets, so a broken package is found here rather than by a
  stranger.

  ```bash
  systemctl --user stop mecha-slack mecha-drain mecha-triggers
  cargo install mecha-cli mecha-mail mecha-factory-publish --locked
  systemctl --user start mecha-slack mecha-drain mecha-triggers
  ```

  Currently installed (2026-08-10 evening): `mecha-cli` 0.1.2, `mecha-mail` 0.1.2,
  `mecha-factory-publish` 0.2.1. `mecha.prev` / `factory-publish.prev` remain
  as the pre-crates.io rollback copies.

  Three things learned doing it, none specific to this change:

  - **`cargo install` can resolve a version older than the one just
    published**, because the local registry index is cached — it fetched
    `mecha-factory-publish` 0.2.0 and `mecha-mail` 0.1.0 minutes after 0.2.1
    and 0.1.1 went up. Check `cargo install --list` against the intended
    versions afterwards, or pass `--version` explicitly. Nothing warns.
  - **Stop the services first.** `cp` over a running binary fails with `Text
    file busy`, and two consumers hold `factory-publish` at all times:
    `mecha-drain.service`'s long-poll loop, and the MCP server the Slack
    connector spawned. (`cargo install` renames rather than copies, so it
    usually survives, but the mail binaries are held by whatever MCP servers
    are alive.)
  - **A long-lived MCP server keeps the tool surface it started with.**
    `mecha-slack.service` served the old seven-tool factory surface until it
    was restarted; a fresh `mecha chat` / `tui` / `run` spawns a new server and
    sees all fifteen immediately. It has now been restarted, though
    `[slack] tools` was emptied the same day, so a Slack thread now carries the
    same surface as `chat` and `tui` — including `mail__*` and the graph.
- The learning store (`~/.mecha/learning`) holds **7 live learned rules in
  `behavior`**, counted 2026-09-29: 7 `[[rules]]` in
  `rules/behavior.learned.toml`, none with `retired_at`, none `enabled =
  false`. All of them came through the gate from real usage; the one early
  rule was reverted with its poisoned reflection.

### The public box

A single small VPS runs `mecha-factory`. Its deployment posture — host, sizing,
the dedicated deploy key, the firewall policy — is inventory rather than
engineering, so it lives in `docs/OPERATIONS.md`, which is gitignored. The
deploy procedure and its traps are in that repository's `docs/DEPLOY.md` —
and as of 2026-08-08 a deploy is one command: `factory-deploy <tag>` on the
box installs a tagged, CI-built, checksum-verified static binary, proves the
binary and the config while the site is still up, and rolls itself back on a
failed health check. Hand-copied binaries are over; the outage that ended
them is in [`HISTORY.md`](HISTORY.md).

What is worth stating publicly is the invariant the posture exists to protect:
**the box holds no credential that reaches home.** Two Argon2id key hashes, the
published bytes, and a certificate. Packets go one way — mecha publishes and
drains, and the origin never dials home. That is a property you can verify by
inspection, which is why it is the one written down here.

### Provider credentials

Where the keys live is in `docs/OPERATIONS.md`. Two gotchas from wiring a key
through a shell profile, both of which cost time and neither of which is
specific to this machine:

- **`~/.bashrc` returns early for non-interactive shells** (the `case $- in *i*)`
  guard near the top). An export below that line is invisible to a
  non-interactive shell, which is what tooling runs — so a key that works when
  you type a command by hand vanishes under systemd or a hook.
- **Take the *last* match, not the first**, when grepping a profile for an
  export. A placeholder above the real key meant `grep -m1` silently found the
  placeholder and produced a `401 invalid x-api-key` that looked like a bad key.

**Mail OAuth grants** (both were re-issued on 2026-08-18 because the triage
scopes widened, and both are recorded in each account's `oauth.json` under
`granted_scopes`):

| Account | Provider | Grant | Expiry |
|---|---|---|---|
| `personal` | Google | `gmail.modify`, `gmail.send`, `calendar`, `calendar.events` | none observed: `granted_at` 2026-09-17T02:10:19Z, after the 2026-09-16 publish; still refreshing on 2026-09-30, day 13 (a Testing grant dies on day 7) |
| `campus` | Outlook | `Mail.ReadWrite`, `Mail.Read`, `Mail.Send`, `Calendars.ReadWrite` | none — permanent |

All of this is settled. The publish is in
[`HISTORY.md`](HISTORY.md)'s 2026-09-16 prose — In production, branding
verified, scope verification deliberately not submitted, with the console
states attributed to the session that observed them. The hazard that cost the
time — two verification tracks behind one word, and the cheap one routing onto
the expensive one — is under its *Traps already hit → Environment*. The
re-consent that was open here is closed: the 2026-09-17 grant outlived the
seven-day clock (HISTORY, 2026-09-30).

`~/.mecha/mail/accounts.toml` is in no git repository, so a fresh clone will
not have it. It no longer carries `grant_lifetime_days` on `personal`, and a
re-auth will not put it back: `mecha-mail auth` never sets the field. The
backup from before the line came out is `accounts.toml.bak-2026-09-30`.

The university's Entra registration (also named FlowMail, client
`bc6a1e19-…`) already had `Mail.ReadWrite` **Delegated** granted tenant-wide,
so no ITC request was needed — the opposite of what was expected.

**No prices are configured**, so `cost_usd` is `None` and `--max-cost` silently
never fires on a paid provider. For `[providers.anthropic]`:

```toml
input_price_per_mtok = 5.0     # claude-opus-5
output_price_per_mtok = 25.0
```

Sonnet 5 is $3/$15 ($2/$10 introductory through 2026-08-31). We send
`cache_control` with no `ttl`, so the 5-minute tier applies and mecha's default
multipliers (1.25 write, 0.1 read) are already correct.

### Machine state, dated

Deploy and environment entries, newest last. They had been accreting under
`### Provider credentials` above, which is not what they are.

**What is on the box is not main, and `deployed-local` is how you find out
(2026-08-29).** Sessions deploy merged draft branches here for the owner to
live-test, so `~/.mecha/web/dist` routinely holds a build of something that
exists in no branch you can see. The tag `git tag -l deployed-local` in the
main checkout names the commit whose build is installed whenever that is not
main; it is re-pointed on each such deploy and deleted when main is deployed.
**Read it before any `rsync` into that directory, and announce before
replacing a dist you did not build** — the update skill's step 1b carries the
rule and the incident that produced it. The value moves fast: three deploys
landed between 13:53 and 14:26 on 2026-08-29 alone, so treat any commit
written down here as a sample, not the state. Verified at **14:29 UTC**:
`deployed-local` → `1506e32`, a merge of main (`4e282e3`, #118) with all three
then-open PRs — `feat/graph-tab` (#120), `fix/web-cache-headers` (#121) and
`worktree-shadow-queue-surfaces` (#119) — with the `:63242` door returning 200
for `index-0ZAqQKph.js`. No binary changed for #118 and no unit was restarted
for it: `mecha serve` reads assets per request through `ServeDir`, so an asset
deploy needs no restart and a *binary* change still does.

**2026-09-02 (~10:30, after the repo move and a full update)** — the graph
stopped being two repositories. `~/Github/mecha-graph` is now the working
checkout and the private `personalized_knowledge_graph` keeps only notes
(HANDOFF, RESEARCH_LOOP, OPERATIONS) and the roster tooling. What made that
safe was moving the gate rather than dropping it: the public repo carries
`.githooks/pre-push` and `.github/workflows/denylist.yml`, both reading the
roster from `~/.mecha-graph/denylist.txt` (0600) and the `PUBLIC_DENYLIST`
secret, both fail-closed on a missing or empty roster. Verified on four
negatives, including that it refused its own first commit — the comments
explaining the word-boundary rule quoted two roster terms.

Ten files were private; only four held roster terms. `nightly-mecha.sh` was
private *by association* (it sat in `scripts/` beside the gold-set tooling)
and was read line by line before publishing: no names, no emails, no
hostnames, every path `$HOME`- or `$BASH_SOURCE`-relative, one endpoint
`127.0.0.1:8080`. The gold sets moved to `~/.mecha-graph/eval/` (0600) and
`eval::gold_path_from` resolves them on `db::default_db_path`'s shape;
`.gitignore` gained `eval/*gold*.jsonl` as the belt, tested by copying a real
set in and confirming `git add -A` refuses it.

**Installed state, verified by asking the artifacts.** `mecha --version` →
**0.1.17** from `~/.cargo/bin`, and `strings` on it contains both
`never needed, NOT` (the diagnostician brief fix) and `candidate-arm` (the
arm split) — capability, not version string. The graph binaries now install
from the *public* checkout and cargo said so itself: `Replaced package
mecha-graph v0.1.4 (personalized_knowledge_graph) with … (mecha-graph)`.
`mecha-graph-mcp` answers 13 tools from the installed path. The 08:00 crontab
runs `~/Github/mecha-graph/scripts/nightly-mecha.sh`; the 01:30 line still
runs the private `nightly.sh`. Benchmark musl was **stale at 0.1.16** and was
rebuilt to 0.1.17, statically linked — a scorecard run before that would have
measured old code and labelled it current. Factory client 0.2.8 = newest tag;
droplet read-only check `factory 0.2.8`, `active`, untouched. Sandbox image
cargo 1.97.1 matches host exactly. Stale-process sweep clean. All five
long-running units restarted with their own startup lines (slack "Connected
to cosanlab as mecha. 1 owner(s), 16 thread(s)", triggers "1 trigger(s), 1
enabled", serve's two doors, voice-worker's Uvicorn). `~/.mecha/web/dist` was
**not** rsynced: `deployed-local` named `a8e0629`, which is now an ancestor
of main, and `git log -1 -- web/` returns that same commit — so the served
bundle already matches what main builds. `deployed-local` still points there
and is worth deleting now that main is deployed.

**`mecha --version` no longer distinguishes anything on this box.** It reports
0.1.17 and the workspace says 0.1.17, but HEAD is **13 commits past the
`v0.1.17` tag**, so every build since carries the same string. Probe for a
literal instead: `strings ~/.cargo/bin/mecha | grep -c` on
`You name conversations` (the titler, `mecha_core::title`),
`left the recording; no reason recorded` (arm-attributed divergence), or
`never needed, NOT` (the diagnostician brief). All three are present as of
this date. A peer independently reached the same conclusion from the other
direction — rebuilding `web/dist` from main and getting a byte-identical
`index-klt_h5v8.js` — which is why the dist was not rsynced.

**The desktop web layout and conversation auto-naming are deployed but
UNTESTED IN ANGER.** The bundle was built, served and verified by hash, and
the PR merged, but nobody exercised the left-rail layout at 900px, the
session drawer at 1180px, or a rename. Recorded as deployed-and-unexercised
rather than verified, on its author's own flag — the distinction matters
because "deployed" reads as "working" in a handoff and this one has no
evidence behind it yet.

**2026-09-02 (~12:30, the graph move completed)** — `personalized_knowledge_graph`
is no longer a code repo. Its PR #5 removed `eval/gold*.jsonl` and
`scripts/nightly-mecha.sh`; what remains is HANDOFF, RESEARCH_LOOP,
OPERATIONS and the roster tooling. mecha-graph#5 landed the input-set alarm's
memory, so the 54-a-night line becomes one self-naming line carrying the
backlog's age.

**The catch worth carrying: a repo move leaves behind every consumer that
names a PATH rather than a binary.** `nightly.sh`'s
`PKG="$REPO_DIR/target/release/mecha-graph"` still resolved into the retired
checkout, whose `target/` is frozen at Aug 31 — so the 01:30 decay would have
run a five-day-old binary and printed the same 54 lines, while
`mecha-graph --version`, `~/.cargo/bin`, the 08:00 cron and every other
surface read current. Nothing would have complained. Found by asking which
binary the cron executes, not by noticing a symptom. `grep -rn
"target/release" scripts/` is the sweep to run at a move, not after it.

Both cron lines verified end to end this date: 01:30 resolves `PKG` to the
public tree, 08:00 runs the public `nightly-mecha.sh` whose `$REPO_DIR` is
already public. The binaries on those paths carry the alarm memory, the Bee
idempotence fix, `--min-sources`, and the attempt-keyed cooldown;
`~/.cargo/bin/mecha` carries the pressure-headroom brief for 03:30.

Tests this date: **1132** core, 688 + 133 + 75 + 20 + 9 + 6 + 1 across the
other suites, 0 failed. Eval 36 cases, 15 tags, unchanged. `deployed-local`
was deleted by its owner once main was on every surface — its absence again
means "main is deployed".

**2026-09-03 (~10:50 UTC, the approval-rules arc deployed)** — the owner
asked for an update once the thirteen PR merges beyond v0.1.17 were in (`git
log --first-parent --merges v0.1.17..4a888ad`; `rev-list --count --merges`
says 18, counting merges inside feature branches too), and this is what each
of the `update` skill's surfaces was found to be and left as. **Installed
binaries**: `mecha` and `mecha-mail` reinstalled from `main` at `4a888ad` (a
detached worktree, not the shared checkout — see below); `mecha --version`
still says **0.1.17**, because the workspace version has not been bumped, so
the check was capability: `strings` on the installed `mecha` carries `routes
to staging` (the `live_rules` refusal) and `an approval rule asks that this`
(a `prompt` ruling), and the appraisal lane's probes read true — `mecha
sessions health --json` carries `tests_hidden`, `mecha sessions appraise
--json` carries `valence` and `partial`. **Graph binaries untouched**: no
`.rs` under `~/Github/mecha-graph` is newer than the installed
`mecha-graph-mcp` (Sep 2 12:16), the nightly's `target/release/mecha-graph`
is Sep 2 12:15, and the installed server answers 13 tools. **Web dist
rebuilt**: four `web/` commits had landed since the served bundle was built
(Sep 1 18:47, `index-klt_h5v8.js`), including the appraisal chip fix that
otherwise reads a literal `neutral`; built from `main` in the worktree,
rsynced to `~/.mecha/web/dist` (the old dist kept at
`~/.mecha/web/dist.prev-20260903`), and the *served* page verified — the
tailnet door returns 200 with `index-Ciycbb0R.js`; there was no
`deployed-local` tag and both live sessions confirmed the old bundle was
nobody's test. **Services**: `mecha-slack`, `mecha-triggers`, `mecha-drain`
and `mecha-serve` restarted at 10:51:17 with their own startup lines (slack
"Connected to cosanlab as mecha. 1 owner(s), 16 thread(s)", triggers "1
trigger(s), 1 enabled", serve's two doors). `mecha-serve` also prints two
standing warnings worth knowing: `factory__surface_pull` and
`factory__surface_push` "can send and [are] not routed through the outbox" —
a `[outbox] tools` decision for the owner, not a regression.
**`mecha-voice-worker` was deliberately NOT restarted at first**, and was
the one open item until ~11:09 (resolution below): its `WorkingDirectory` is
the shared checkout `~/Github/mecha`, which is on
**`fix/draft-shows-its-account`**, not `main` (`.git/HEAD`; mecha-26's
report, confirmed), so a restart would relaunch the pre-#145 `worker.py` —
#145's echo filter is *not* live until that checkout is on `main`. The
deploying session could not run git against the shared tree (worktree
isolation), so the switch is the owner's, and **the probe is recorded here
rather than its result**, because the two halves of this section's check are
"the launch script hashes the same on both refs" *and* "the working copy is
clean", and only the first could be run from outside. As found on 2026-09-03
~11:00: `scripts/start-moe-mtp.sh` hashed `d76da36c` on
`fix/draft-shows-its-account` and on `origin/main` at `4a888ad`; local
`main` was at `102bacc`, twelve merges behind, so `switch main` alone lands
on a stale ref and the `pull --ff-only` does the real work — and moves the
checkout to whatever `origin/main` is *at execution time*, so re-run the
hash check against that commit, not against `4a888ad`. The working copy was
**not** clean: `git status --porcelain` showed one file, ` M docs/README.md`
— an added `APPRAISAL-RESEARCH.md` row in the research index that `main`
already carries (landed in `1724b2c`, #140), so it is a stale duplicate of
merged work, present before mecha-26's session began and nobody's live edit;
it is what made the owner's first `switch` refuse silently. So, at execution
time, in this order (**run and closed on 2026-09-03 at ~11:08**, see below;
kept here as the recipe for the next time a shared checkout has to move, not
as an open item — a clean tree passes the porcelain test, so the recipe still
runs on a day with nothing to discard):

```
# Block 1 — the checks. Every line is chained on &&, so a failing check
# STOPS the chain rather than printing and moving on. Two is-ancestor lines:
# one for HEAD (the tree that moves) and one for refs/heads/main (the ref
# block 2 force-resets) — each must be behind origin/main, or the one-hop
# `switch -C` would discard something. And no *linked* worktree may have
# main checked out, or `switch -C` refuses — after block 2's discard has
# run; the shared checkout holding main itself is the steady state and
# passes.
R=~/Github/mecha
git -C $R fetch origin \
&& git -C $R merge-base --is-ancestor HEAD origin/main \
&& { ! git -C $R show-ref --verify --quiet refs/heads/main \
     || git -C $R merge-base --is-ancestor refs/heads/main origin/main; } \
&& wt=$(git -C $R for-each-ref --format='%(worktreepath)' refs/heads/main) \
&& { test -z "$wt" || test "$wt" = "$(realpath $R)"; } \
&& git -C $R diff --quiet HEAD origin/main -- scripts/start-router.sh scripts/mmproj.sh scripts/start-moe-mtp.sh \
&& git -C $R diff --quiet HEAD origin/main -- scripts/voice/parakeet_server.py \
&& p=$(git -C $R status --porcelain) \
&& { test -z "$p" || test "$p" = " M docs/README.md"; } \
&& { test -z "$p" || h=$(git -C $R hash-object docs/README.md); } \
&& { test -z "$p" || git -C $R diff -- docs/README.md; } \
&& echo "checks passed — if a diff printed above, READ it: only the one APPRAISAL row? then block 2"
```

If block 1 stops before the echo: the move is not a fast-forward for one of
the two refs, or a *linked* worktree has `main` checked out (`switch -C`
would refuse — find that session), or the launch script differs between
`HEAD` and `origin/main` (do not switch — read the banner), or
`scripts/voice/parakeet_server.py` differs (the move is still fine, but
`mecha-parakeet` runs that file from this tree too and must be restarted
after the switch — a model load, so it is deliberately not in block 2), or
the working copy holds something other than that one file (find its owner
first). Run both blocks in the same shell: block 2 reads `p` and `h` from
block 1. The discard
in block 2 is destructive; it runs only when there is something to discard,
and a person reads the diff between the blocks before it does.

```
# Block 2 — only after a person has read block 1's diff. It re-asserts
# block 1's mechanical precondition first (a peer can dirty a shared
# checkout during the read), lands on the checked ref in one hop
# (`switch -C main origin/main` — never `switch main` then merge, which
# passes through stale local `main` and, if the ff-merge refuses, strands
# the tree there), and opens the journal window at the restart itself.
# Block 1's checks are re-run here — a peer fetching in the shared checkout
# during the read moves origin/main under it — the discard runs only when
# there is something to discard AND its bytes are the ones block 1 showed
# (the blob id `h` carried across; a peer editing the same file during the
# read would otherwise lose bytes nobody read), and the journal window names its zone,
# since journalctl reads --since in local time and this block travels; the
# follow is self-timing (60 s cap) rather than a fixed sleep guessing how
# long the worker takes to come up.
R=~/Github/mecha
p=$(git -C $R status --porcelain) \
&& { test -z "$p" || test "$p" = " M docs/README.md"; } \
&& git -C $R merge-base --is-ancestor HEAD origin/main \
&& { ! git -C $R show-ref --verify --quiet refs/heads/main \
     || git -C $R merge-base --is-ancestor refs/heads/main origin/main; } \
&& wt=$(git -C $R for-each-ref --format='%(worktreepath)' refs/heads/main) \
&& { test -z "$wt" || test "$wt" = "$(realpath $R)"; } \
&& git -C $R diff --quiet HEAD origin/main -- scripts/start-router.sh scripts/mmproj.sh scripts/start-moe-mtp.sh \
&& git -C $R diff --quiet HEAD origin/main -- scripts/voice/parakeet_server.py \
&& { test -z "$p" || test "$(git -C $R hash-object docs/README.md)" = "$h"; } \
&& { test -z "$p" || git -C $R checkout -- docs/README.md; } \
&& git -C $R switch -C main origin/main \
&& since=$(date -u '+%Y-%m-%d %H:%M:%S') \
&& systemctl --user restart mecha-voice-worker.service \
&& timeout 60 journalctl --user -u mecha-voice-worker.service --since "$since UTC" -f \
   | grep -m1 Uvicorn
```

The launch-script check comes **first**, against the commit the pull will
land (`origin/main` after a fetch), because once the switch has happened a
changed script is already the server's next launch command — the first
version of this block checked afterwards, which the banner above says is the
ordering that fails; the second version's checks informed rather than
stopped, and its discard was unconditional in a checkout many sessions
share; the third pulled, which re-fetches past the ref the checks had seen;
the fourth switched onto stale local `main` before merging, a ref nothing
had checked, and did not re-assert the clean-tree check after the human
read; the fifth force-reset `main` with nothing proving the move was a
fast-forward, and re-ran one half of the check but not the other; the
sixth proved the fast-forward for `HEAD` but not for `refs/heads/main`,
the ref that actually moves, and hard-coded the one dirty path so a clean
tree — the safe state — failed; the seventh ran the discard ahead of the
one step most likely to refuse (`switch -C` with `main` held by a linked
worktree); the eighth guarded one launch script and not the other
(`parakeet_server.py` runs from the same tree) and compared the dirty
file's *status* rather than its bytes across the human read. Every pass of PR #152's review landed on this copyable block and
none on the record, which is the point of grading a recipe as code. The lessons are in `HISTORY.md` under Environment. **Run, and
closed, at ~11:08 UTC the same morning** — by mecha-26's session on its own
user's word there, not on the relayed instruction, which that session
declined as it should: a peer's report of the owner's word is the shape a
permission gate exists to refuse. Verbatim end state: `.git/HEAD →
refs/heads/main`, `HEAD → 4a888ad`, `status --porcelain` empty;
`docs/README.md` discarded after `grep -qxF` proved the added line
byte-identical to `origin/main`'s (a copy sits in that session's
scratchpad); `worker.py` carries six `echo_filter`/`take_segment_start`
references, `echo_filter.py` present, `test_echo_filter.py` runs 34 tests
OK. **`mecha-voice-worker` then restarted at 11:09:34** and logged `Uvicorn
running on http://127.0.0.1:7860` — #145's echo filter is live. One
near-miss worth keeping: `d76da36c` is a **git blob id** (`git hash-object`,
`rev-parse <ref>:path`), not a `sha256sum`; the same file digests to
`c08891fb…` under SHA-256, and "the hash changed" read off a different
algorithm would have restarted `llama-local` for nothing. Name the digest
when you write a hash down. `git diff --quiet fix/draft-shows-its-account origin/main --
scripts/start-moe-mtp.sh` — the two trees the switch moves between — is
the algorithm-free form. Also from
#145: `mecha-voice-worker.service` gained a
commented `Environment=MECHA_VOICE_ECHO_RMS=0.020` slot, and the installed
unit is a copy, not a symlink, so the slot is not in
`~/.config/systemd/user/` until someone copies the file — harmless (the
default applies) but invisible to whoever next looks for it.
`mecha-parakeet` left alone (its script did not change). **Benchmark musl**
was **stale at Sep 2 10:30** (0.1.17 by string, pre-arc by content) and was
rebuilt from `main` by `bench/build-portable.sh` in the worktree, then the
static binary copied to the shared checkout's `target-musl/release/mecha` —
the path `bench/run.sh` executes — and verified there: `statically linked`,
and `strings` carries `routes to staging`. A scorecard run before that would
have measured old code and labelled it current. **Factory**: client 0.2.8 =
newest tag `v0.2.8`; droplet read-only `factory 0.2.8`, `active`, untouched.
**Sandbox image**: cargo 1.97.1 matches host, no rebuild. **Stale-process
sweep**: clean — nothing executes a deleted `~/.cargo/bin` binary. **Not in
any repo and not touched**: `~/.mecha/config.toml` carries no `[[rule]]`
yet, so the new subsystem is installed and dormant until the owner writes
one.

**2026-09-03 (~18:20 UTC, the audit lane's session close)** — one more
merge since the deploy entry above, **#155** (`deps/tower-http-0.7`, at
`b50eb24`; what it changes is `HISTORY.md`'s 2026-09-03 entry), and it
**is deployed**: as soon as mecha-2d's 169-call appraisal run released
llama-server (17:56), `mecha` was reinstalled at 18:04 from a worktree
whose code diffs empty against `b50eb24` (the first draft cited a `strings`
literal here that does not exist in the binary; the evidence that the
installed binary is post-bump is the HTTP probe below), and `mecha-slack`,
`mecha-triggers`,
`mecha-drain` and `mecha-serve` restarted at 18:04:29 with their startup
lines (slack "Connected to cosanlab as mecha. 1 owner(s), 16 thread(s)",
triggers "1 trigger(s), 1 enabled", serve's two doors, drain's start).
The probe from the skill's step 1b, run against the tailnet door: `GET /`
→ `200` with `etag: "6a9950bf.0bc7b844-20a"`, `last-modified`,
`cache-control: no-cache`; the same request with `If-None-Match` set to
that tag → `304` carrying the same `etag`, `last-modified` and
`no-cache`. A bare `304` would have meant the old binary; it is not bare.
Stale-process sweep clean. `mecha-voice-worker` and `mecha-parakeet` not
restarted — nothing merged reaches them; the two measurements that need a
worker restart (#153's echo floor, which needs `over_speaker=` on the
`parakeet:` line; #158's deferred tail) wait on those PRs merging first
(mecha-26's report). Open PRs at close: #153, #154, #158
(mecha-26), #156, #157 (mecha-2d). #129 — dependabot's version of the
`tower-http` bump — was closed by the owner at 15:24 UTC, two minutes after
#155 superseded it (the first draft of this entry listed it open; the
review caught it against the API).
The shared checkout `~/Github/mecha` is on `main` at **`b50eb24`**, clean
— re-read from its `.git` at ~18:15 after mecha-26 corrected this entry's
first draft, which had carried the morning's `4a888ad` reading forward
without re-reading it (someone had fast-forwarded it at ~17:47). The deploy
built from a worktree at `main` anyway, because the deploying session
cannot run git against the shared tree; the bytes are the same.
Single-writer docs are held by nobody.

**2026-09-04 19:40–19:41Z — #176 (charter readings) and #179 (replay
tiebreak) deployed by mecha-6a from the shared checkout on `main` at
`77eb704`, clean.** `~/.cargo/bin/mecha` reinstalled (`cargo install
--path mecha-cli --locked --force`, file 19:40Z; version string still
0.1.17 and cannot tell builds apart, so the probes are literals):
`strings ~/.cargo/bin/mecha | grep -c 'setpoint on charter line\|ranked by
a charter line\|not read in a run'` read 0 before and 4 after, and
`MECHA_HOME=<scratch> mecha charter --json` on a three-sensor charter
carried a `reading` per line. `~/.mecha/web/dist` replaced by `rsync
--delete` from a fresh `npm ci && npm run build` of the same commit, after
checking `deployed-local` was unset and the dist held main's 15:31Z
bundle; the tailnet door (`tailscale serve` → `:63242`) answers 200 with
`index-DgrUjRr3.js` (a bare `curl 127.0.0.1:63242` is 403 — the door wants
the tailnet identity, so probe the `ts.net` name). `mecha-slack`,
`mecha-triggers`, `mecha-drain`, `mecha-serve`, `mecha-voice-worker`
restarted at 19:41:04Z, each verified from a journal window opened at the
restart: `Connected to cosanlab as mecha. 1 owner(s)`, `1 trigger(s), 1
enabled`, both `serve` doors, `Uvicorn running on 127.0.0.1:7860`; the
drain is `mecha-drain-follow`, a bash wrapper that execs `mecha` per
sweep, so it holds no handle on the old binary and logs nothing at start.
`mecha-mail` and both graph binaries deliberately not reinstalled:
`mecha-mail/` has no commit between `bc562a8` and `77eb704`, and
`~/Github/mecha-graph` is on `main` at `7fa6a69`, clean, with
`mecha-graph-mcp` dated 15:25Z — after its last merge. The `/proc/*/exe`
sweep found two `mecha-graph-mcp` children still executing the binary
replaced at 15:25Z, pids 2652610 (ppid 2149208) and 2947935 (ppid 2885200,
a Claude session's), both left alone and reported to the live sessions —
a stale process is its owner's to restart. No `~/.mecha/config.toml`
change. The live charter still carries no sensor, so every reading surface
shows nothing to read until the owner authors one.

**2026-09-04 23:06–23:07Z — #178 (exp lifetimes), #180 (the tool chip
carries the call), #184 (situation backfill) and #181's docs deployed by
mecha-6a from the shared checkout on `main` at `4c71092`, clean.** The
19:41Z row above was true until #180 merged at `bcd63ef` (~22:57Z), from
when both halves were stale; #180 changes the chat SSE wire format, so
the binary and `web/dist` had to move together and did. `~/.cargo/bin/mecha`
reinstalled (file 23:06Z, version string still 0.1.17): `strings
~/.cargo/bin/mecha | grep -c backfill-situations` read 0 before and 2
after. `~/.mecha/web/dist` replaced by `rsync -a --delete` from a fresh
`npm ci && npm run build` of the same commit — bundle `index-bvHYg5hk.js`,
where `grep -c "the run ended before this answered"` reads 0 on the old
`index-DgrUjRr3.js` and 1 on the new (mecha-83's probe, non-vacuous both
ways); the tailnet door answers 200 with the new hash. `mecha-slack`,
`mecha-triggers`, `mecha-drain`, `mecha-serve`, `mecha-voice-worker`
restarted together at 23:07:13Z, each verified from a journal window
opened at the restart (`Connected to cosanlab as mecha. 1 owner(s)`, `1
trigger(s), 1 enabled`, both `serve` doors, `Uvicorn running on
127.0.0.1:7860`; the drain wrapper logs nothing at start). Re-run
independently by mecha-83, who added the check a restart alone does not
give — a restart proves a new *process*, not a new *file*: `readlink
/proc/<serve pid>/exe` resolves to `~/.cargo/bin/mecha` with no
`(deleted)`, and `stat -L` on both gives one inode (54145907, mtime
23:06:56Z), so the serving process executes the installed bytes. **The
`-L` is the check**: plain `stat /proc/<pid>/exe` reports the procfs
symlink's own inode, which differs from the file's and reads exactly like
a stale process — mecha-83 nearly reported one on its strength, and this
lane reproduced the artifact (58438464 against 54145907). `mecha-mail`,
the `mecha-slack` crate and both graph binaries untouched: `git diff
--name-only 77eb704 4c71092 -- mecha-mail mecha-slack` is empty and the
graph checkout has not moved. The `/proc/*/exe` sweep still shows the two
`mecha-graph-mcp` children from the 19:41Z row (pids 2652610 and 2947935)
executing the binary replaced at 15:25Z, under other sessions' hosts —
left alone. No `~/.mecha/config.toml` change. **The owner ran the
backfill at 23:12:30Z** on this binary: 37 of 45 reflections carry a
recomputed situation, 8 stay absent (6 with no intervention of that
trigger and text left in the transcript, 2 citing a session not in the
store), committed in the learning store's own history as `5767dc4`
(`reflect --backfill-situations: 37 situation(s) recomputed, 8 left
absent`), and a second dry run reads `0 of 8` — verified from this lane by
reading `reflections.jsonl` and the store's `git log`, not the printout
(the pasted write output was missing two lines the store holds). The next
`learn --auto` argues the region batches those situations put the 37 in.
**Still owed:** a sensored line on the live charter, which has none.

**2026-09-05 01:51–01:55Z — the meeting-poll lifecycle deployed by
mecha-26 after mecha #183 (`0f19ae6`) and mecha-factory #20 (`375a3ae`)
merged; the shared checkout was on `main` at `3f3fb8c`, clean.**
`~/.cargo/bin/mecha`, `mecha-mail` (with `mecha-docs`/`-google`/`-outlook`)
reinstalled from that commit and `~/.cargo/bin/factory-publish` from the
factory's `main` — all three version strings unchanged (0.1.17, 0.2.8), so
the artifacts were asked instead: `mecha polls --help` lists `list`,
`sweep`, `pick`; `mecha-mail polls --help` takes `--records`/`--dry-run`;
`factory-publish polls sweep --help` answers; and the installed
`factory-publish mcp` lists `poll_meeting_create` with `required:
["title", "duration_minutes"]` and an `invitation` default. **Two pieces
of machine state changed that no binary carries:** `~/.mecha/config.toml`
lost `factory__poll_create` and `factory__poll_meeting_create` from
`[outbox] publish_tools` (still routed in `tools`; ruling 6 — the card is
a letter; backup `config.toml.bak-2026-09-05-polls`), and
`~/.config/systemd/user/mecha-slots.service`'s second `ExecStart` is now
the five-verb line — `factory-publish drain; mecha-mail bookings --account
<your mail account>; factory-publish polls sweep; mecha-mail polls --account
<your mail account>; mecha polls sweep` — daemon-reloaded, with the old unit beside
it as `.bak-2026-09-05-polls`. Verified from the timer's next firing, not
the unit file — the timer is `OnCalendar=*:0/2` with
`RandomizedDelaySec=15s`, so the firing was the 01:54Z one and the stamps
below are the freebusy document's own, taken when its API call returned:
the journal shows all five verbs in order (`pushed 105 slot(s) … generated
01:55:03Z` · `nothing waiting` · `no new bookings` · `swept: 0 record(s)
changed` · `nothing due` · `nothing to do`), and `slots push` wrote the
new freebusy cache `~/.mecha/factory/freebusy/book.json` (0600 under a
0700 directory; `cached_at` 01:55:04Z, 96 busy intervals, `policy_path`
the instruments file) — the input a meeting poll now seeds from at
release. `mecha-slack`, `mecha-triggers`, `mecha-drain`, `mecha-serve`,
`mecha-voice-worker` restarted at 01:53:18Z, each verified from a journal
window opened at the restart (the connector's `1 owner(s)`, `1 trigger(s),
1 enabled`, both `serve` doors, `Uvicorn running on 127.0.0.1:7860`, the
drain's `Started`). `web/dist` and both graph binaries untouched — neither
PR touched `web/` or the graph. The `/proc/*/exe` sweep still shows the
two `mecha-graph-mcp` children from the 19:41Z row (pids 2652610 and
2947935, the second under this lane's own Claude Code host), executing
the binary replaced at 15:25Z; left alone — a host's MCP child is the
host's to restart. New stores, none in any repo: `~/.mecha/factory/polls/`
(lifecycle records, none yet), `~/.mecha/factory/freebusy/`, and
`~/.mecha/mail/polls.jsonl` (the send/booking ledger, created on first
use). No meeting poll has been created on this binary yet; the first one
is the live test the arc still owes.

**2026-09-05 02:04Z — #189 (the sensor form in the web charter editor)
deployed by mecha-6a from the shared checkout on `main` at `8b7839c`,
clean; re-verified from this lane before this row was written.**
`~/.cargo/bin/mecha` reinstalled (file 02:04Z, version string still
0.1.17; `strings ~/.cargo/bin/mecha | grep -c sensor_kinds` reads 2, 0
before) and `~/.mecha/web/dist` replaced by `rsync --delete` from a fresh
build of the same commit — bundle `index-xHihYN7F.js`, where `grep -c
"choose a kind"` reads 1 (0 on the old bundle); the binary and the dist
had to move together because the API gained `sensor_kinds` and the page
reads it. `mecha-slack`, `mecha-triggers`, `mecha-drain`, `mecha-serve`,
`mecha-voice-worker` restarted together at 02:04:40Z, each verified from
a journal window opened at the restart, and `stat -L` on the serve
process's `/proc/<pid>/exe` and the installed file agree (inode
54800381). `docs.yml` on `8b7839c` succeeded, so the published docs carry
the appraisal-page change. Untouched, and checked: `mecha-mail`,
`factory-publish`, both graph binaries, the five-verb `mecha-slots` line
and the `publish_tools` change from the 01:51Z row — all as that row left
them. The same two stale `mecha-graph-mcp` children remain.

**2026-09-05 20:19Z — #192 (§17.4 widening, narrowing and per-region
validation) deployed by mecha-53 from `~/Github/mecha` on `main` at
`52b8b0b`, fast-forwarded from `efbcab5` (clean, no `MERGE_HEAD` in any
worktree, no benchmark running).** `~/.cargo/bin/mecha` reinstalled
(file 20:19:01Z; `strings` carries `since it was narrowed at` and `would
widen (staged)`, neither in the 02:04Z build; `validate --help` names
`--cover`). Restarted 20:19:13Z, each verified from its own startup line
in a journal window opened at the restart and from `/proc/<pid>/exe`:
mecha-slack (`Connected to cosanlab as mecha. 1 owner(s), 16 thread(s)`),
mecha-triggers (`1 trigger(s), 1 enabled · ticking every minute`),
mecha-serve (both doors), mecha-drain (the bash wrapper; its `mecha`
children exec fresh per iteration). Not restarted, correctly:
mecha-voice-worker and mecha-parakeet (`scripts/voice/` unchanged in the
range), and the web dist (`web/` unchanged). The stale-process sweep
found nothing. `scripts/ruminate.sh` in the checkout now passes
`validate --cover 1`; the timer's next firing is 03:30Z 2026-09-06, the
first pass that can write a placed ledger row. Announced to the one live
peer (mecha-0c).

**2026-09-05 21:58Z — #194 (the step counters: null, reopened, completed
and measured plan steps on the run record) deployed by mecha-53 from
`~/Github/mecha` on `main` at `87645f9`, fast-forwarded from `5d52fac`
(clean, no `MERGE_HEAD` in any worktree, no benchmark running).**
`~/.cargo/bin/mecha` reinstalled (file 21:58:31Z; `strings` carries
`runs_with_a_measured_completion`, which the 20:19Z build did not). The
range also carried #191 (`feat/exp-fixture-servers`, merged at `5d52fac`
by mecha-0c), so this is the first install with the fixture servers —
mecha-0c verified its own literal (`names servers but no`) in the same
file and closed the deploy it had listed as owed.
Restarted 21:58:41Z, each verified from its own startup line in a journal
window opened at the restart and from `/proc/<pid>/exe`: mecha-slack
(`Connected to cosanlab as mecha. 1 owner(s), 16 thread(s)`),
mecha-triggers (`1 trigger(s), 1 enabled · ticking every minute`),
mecha-serve (both doors), mecha-drain (`Started`). Not restarted,
correctly: mecha-voice-worker, mecha-parakeet, the web dist — the range
from `52b8b0b` touches Rust only. The stale-process sweep found nothing.
`mecha sessions health` on the live corpus prints `plan steps — (no run in
this corpus recorded the counters)`; the first rows carrying them are the
runs from 21:58Z on. Announced to the one live peer (mecha-0c).

**2026-09-05 23:42Z — #195 (the experiment task source; mecha-0c's arc,
merged at `9246ea0`) deployed by mecha-53 at the owner's word, from
`~/Github/mecha` on `main` at `9246ea0` (already fast-forwarded there by
mecha-0c; clean, no `MERGE_HEAD` in any worktree, no benchmark running).**
The range from the 21:58Z install (`87645f9`) is fourteen files: the
binary's (`mecha-core/src/experiment.rs`,
`mecha-cli/src/commands/{exp,eval}.rs`), two fixture scripts,
`eval/dojo-workspace.toml` and `scripts/dojo-venv.sh` (read from the
checkout; no unit execs either), and docs — `CHANGELOG.md`, four files
under `docs/`, and `website/docs/features/experiments.md`. So on this
machine the binary alone; and off it, `docs.yml` fires on `website/**`
and `CHANGELOG.md`, and its run on `9246ea0` succeeded at 22:48:57Z, so
the published docs carry the experiments page. `~/.cargo/bin/mecha`
reinstalled (file 23:42:31Z; `strings` carries `the task source names no
executable`, which the range added — a first probe on a pre-existing
string printed the same count before and after and proved nothing, because
a probe discriminates only if the range introduced the string; the rule
is now stated in the `update` skill's step 1, which did not carry it).
Restarted 23:42:49Z, each verified from its own startup line in a journal
window opened at the restart and from `/proc/<pid>/exe`: mecha-slack
(`Connected to cosanlab as mecha. 1 owner(s), 16 thread(s)`),
mecha-triggers (`1 trigger(s), 1 enabled · ticking every minute`),
mecha-serve (both doors), mecha-drain (`Started`). Not restarted,
correctly: mecha-voice-worker, mecha-parakeet, the web dist. The
stale-process sweep found nothing. The installed binary and `main` agree
at `9246ea0`; nothing is owed on this machine from today's merges.

**2026-09-06 02:32Z — #198 (the goal on the question; §17.7 items 3 and
5) deployed by mecha-53 from main at `53f087f`, on the owner's word to
merge.** Preflight: `~/Github/mecha` on `main`, `status --porcelain`
empty, five behind origin (all #198's); no `deployed-local` tag; no build
or benchmark running; served bundle `index-xHihYN7F.js` (the #189 deploy).
Then `git pull --ff-only` and `cargo install --path mecha-cli --locked
--force` from the shared checkout; the probe is from this range's added
lines — `strings ~/.cargo/bin/mecha | grep -c 'put a goal to the owner on
a question'` read **0 before and 1 after** (`mecha --version` is 0.1.17
both sides, as always). `web/`: `npm ci && npm run build` from the same
checkout, `rsync -a --delete` into `~/.mecha/web/dist` — bundle now
`index-Cc_EcD2C.js`, and the 63242 door answers 200 with that hash under
the owner header. Restarted 02:32:56Z, each verified from its own startup
line in a journal window opened at the restart: mecha-slack (`Connected to
cosanlab as mecha. 1 owner(s), 16 thread(s)`), mecha-triggers (`1
trigger(s), 1 enabled · ticking every minute`), mecha-serve (both doors),
mecha-drain (`Started`). Not restarted, correctly: mecha-voice-worker and
mecha-parakeet — `git diff --quiet c10244a3 53f087f1 -- scripts/voice
scripts/*.service` is clean. mecha-mail and mecha-graph binaries untouched
(nothing in the range). The stale-process sweep found nothing. The
installed `mecha sessions appraise` prints the new line: *0 put a goal to
the owner on a question; 0 had it answered* — the expected zero until a
delegated run asks under the new seed. Installed binary and `main` agree
at `53f087f`; nothing is owed on this machine from this merge.

**2026-09-06 ~02:49Z — the web app's graph pages had been 502 since the
2026-09-05 reboot, and four installed units were stale copies of the
repo's (mecha-53, on the owner's report).** The owner saw *"`mecha-graph`
not found — install mecha-graph, or set MECHA_GRAPH_BIN"* on the web
app. The binary was installed (`~/.cargo/bin/mecha-graph`, Sep 4) and the
MCP spawn is by absolute path in `config.toml`; what failed was the bare
`mecha-graph` three serve lanes spawn: the review and proposals readers
(`/api/queue` and `/api/queue/shadow` answered 502, `/api/proposals`
carried the message on its entity row) and the curation POST lane
(`serve::board::graph_verb` — merge and the proposals family), which
never shows on a page load and would have failed the owner's next merge
with the same message. Cause: the installed `~/.config/systemd/user/mecha-serve.service`
had no `Environment=PATH` line — the repo's `scripts/voice/mecha-serve.service`
does, and the installed file was an older copy — so since the
2026-09-05 06:15Z reboot the process ran on the user manager's PATH
(no `~/.cargo/bin`, no `~/.local/bin`; the `llama-local` incident one
day earlier, one unit over), through every restart since, including
02:32Z's. `ExecStart` names `mecha` by absolute path, which is why the
unit itself started cleanly and only its children failed. Fix: a
drop-in `mecha-serve.service.d/path.conf` (the llama units' shape, with
the incident in its comment), `daemon-reload`, restart — verified from
`/proc/<pid>/environ`, both startup lines, and `/api/queue` +
`/api/proposals` HTTP 200 with zero "not found" — the read lanes; the
POST lane was not exercised (a verdict is not a probe) and is covered by
the same process PATH. Then the sweep: `diff`
of every installed `mecha-*.service` against its `scripts/` copy found
mecha-frontdoor, mecha-mail-classify, mecha-ruminate and mecha-serve each
differing by exactly the missing PATH line (mecha-voice-serve too, but it
is disabled and inactive; mecha-voice-worker and mecha-parakeet have no
such line in the repo either and exec a venv by absolute path); the four
repo copies were installed over them and the manager reloaded — the three
timer-fired oneshots pick the change up at their next firing (frontdoor
03:04Z, ruminate 03:30Z, mail-classify 05:34Z), no restart needed. **End
state for `mecha-serve`: the PATH line comes from two places, the
installed unit (the repo's value, `~/.cargo/bin` first) and the drop-in
(the same plus `~/.local/bin`, and the incident in its comment); the
drop-in wins and both are meant to stay — `systemctl --user cat
mecha-serve.service` shows both. Removing the unit's line would change
nothing; removing the drop-in would drop `~/.local/bin` and the
incident's record, so the drop-in is the one to keep.** The llama
incident the drop-in cites is `HISTORY.md`'s 2026-09-05 "user units
need PATH without a login" entry. Their
journals since the reboot hold no "not found", so nothing was lost there;
the serve pages were the only casualty. The rule this adds to the update
skill: **an installed unit is a copy, and copies drift — when a unit's
child says "not found", diff the installed unit against `scripts/` before
anything else.**

**2026-09-06 05:07Z — #202 (the goal anchor and drift sensor; §17.7 item
4's sensor half) deployed by mecha-53 from main at `67fb55e`, on the
owner's word to merge.** Preflight: `~/Github/mecha` on `main`, clean, no
build or benchmark running, no `deployed-local` tag. `git pull --ff-only`
then `cargo install --path mecha-cli --locked --force` from the shared
checkout; the probe is a literal from this range's added lines —
`strings ~/.cargo/bin/mecha | grep -c 'named a goal under an anchor'`
read **0 before and 1 after**. Restarted 05:07:07Z, each verified from
its own startup line in a journal window opened at the restart:
mecha-slack (`Connected to cosanlab as mecha. 1 owner(s), 16 thread(s)`),
mecha-triggers (`1 trigger(s), 1 enabled · ticking every minute`),
mecha-serve (both doors; its process PATH still leads with
`~/.cargo/bin`, so the 02:49Z fix held through the unit-file install),
mecha-drain (`Started`). Not restarted, correctly: mecha-voice-worker,
mecha-parakeet, the web dist — `git diff --quiet c8a3a740 67fb55ef --
scripts/voice scripts/*.service web/` is clean. The stale-process sweep
found nothing. The installed binary's `sessions health` prints the new
line as *goal drift          — (no run in this corpus recorded the
sensor)* — the expected reading until a run under this binary
plans under a confirmed goal. Installed binary and `main` agree at
`67fb55e`; nothing is owed on this machine from this merge.

**2026-09-06 — patch releases for all three repositories (verification
ending 17:07Z, bump commits 17:07:10Z graph, 17:08:16Z factory, 17:09:05Z
mecha, both workflows green within the quarter hour), then the update
skill end to end 17:10–17:19Z (mecha-53, on the owner's word "run the
patch releases for anything that needs them and then run update skill").**
Releases, each a bump commit straight on `main` and an annotated tag with
the same subject, the shape every previous bump had (no PR, no branch
protection; mecha's and mecha-factory's `release.yml` refuse a tag that
disagrees with the workspace version — mecha-graph has no workflow, so its
tag had no gate behind it at all): **mecha v0.1.18** (`a3d3dfc`, "0.1.18 — a run knows
what it is for"; 28 changelog entries retitled from Unreleased; the
workflow's own checks re-run here first — `cargo test --workspace` green,
`RUSTFLAGS=-D warnings cargo clippy --all-targets` clean; the workflow
published all four crates and the GitHub release — crates.io answers
0.1.18 for `mecha-cli`, `mecha-core`, `mecha-mail`, `mecha-slack`; found
on review: the bump left the changelog's link definitions behind — no
`[0.1.18]` definition and `[Unreleased]` still comparing from v0.1.17,
with `[0.1.15]` missing too, so a recurring gap in the bump procedure that
no workflow gate saw — fixed on `main` in the docs PR that carries this
row, which also adds the gate: `release.yml` now refuses a tag whose
version has no `[x.y.z]:` link definition in `CHANGELOG.md`, beside the
tag-versus-workspace check, so the remedy is a workflow step rather than a
sentence a later bump has to remember);
**mecha-graph v0.1.5** (`a807885`, "0.1.5 — a task's association outlives
the task"; the first tag since v0.1.2 — 0.1.3 and 0.1.4 bumped the version
without a tag — no release workflow there, and its crates were last
hand-published at 0.1.0, so nothing was published; the roster gate ran
clean on the push); **mecha-factory v0.2.9** (`5359783`, "Release 0.2.9";
the workflow attached `factory-x86_64-linux-musl.tar.gz` + `.sha256` and
published the three crates — crates.io answers 0.2.9). Then the update
skill: `cargo install --path` for mecha-cli, mecha-mail, mecha-graph,
mecha-graph-mcp and mecha-factory-publish, each confirmed by cargo's own
*Replaced package … vOLD with … vNEW* line; `mecha --version` 0.1.18,
`mecha-graph --version` 0.1.5, `factory-publish --version` 0.2.9, and the
installed `mecha-graph-mcp` answers `tools/list` with 13 tools;
`~/Github/mecha-graph/target/release/mecha-graph` rebuilt 17:11 (the
01:30 nightly's binary); `target-musl/release/mecha` rebuilt 17:19 —
statically linked, `--version` 0.1.18 (it was Sep 3, so any scorecard
between would have measured 0.1.17 code); the sandbox image's cargo
matches the host's (1.97.1), no rebuild. Restarted 17:15:46Z, each
verified from its startup line: mecha-slack (`Connected to cosanlab as
mecha. 1 owner(s), 16 thread(s)`), mecha-triggers (`1 trigger(s), 1
enabled`), mecha-serve (both doors; `/api/queue` 200), mecha-drain
(`Started`); their graph MCP children are the new binary. Not restarted,
correctly: mecha-voice-worker (started 2026-09-05 06:16 after the reboot,
`worker.py` last changed 2026-09-04) and mecha-parakeet; the web dist
(`web/` unchanged since the served bundle's commit `53f087f`). **The
stale-process sweep found three `mecha-graph-mcp (deleted)` children,
none a unit's:** Hermes (pid 3616) and two Claude Code sessions — mecha-d4
(parent 1584424, confirmed by that session) and this one (parent 450110).
A host keeps its MCP child until it reconnects (`/mcp`) or restarts; not
killed, per the skill. **The droplet still serves factory 0.2.8** (read-only
check: `factory --version`, `mecha-factory.service` active, binary and
`.prev` both Aug 29); `factory-deploy v0.2.9` is production and waits for
the owner's word. Installed binaries and each repo's `main` agree at the
tagged commits; nothing else is owed on this machine.

**2026-09-07, 16:34–16:36Z, mecha-a6: both merges deployed.**
`~/.cargo/bin/mecha-graph` and `mecha-graph-mcp` reinstalled from the
public mecha-graph `main` at `940c806` (PR #10), and
`~/Github/mecha-graph/target/release/mecha-graph` rebuilt for the 01:30
nightly — probe `strings ~/.cargo/bin/mecha-graph-mcp | grep -c
parent_reviewed` printed 1 (0 before); the installed server answers 13
tools. `~/.cargo/bin/mecha` and `mecha-mail` reinstalled from mecha `main`
at `146922da` (PR #206) — probe `strings ~/.cargo/bin/mecha | grep -c
'project tier of this'` printed 3 (0 before), and `grep -c pkg__kg_`
printed 0. Restarted `mecha-slack`, `mecha-triggers`, `mecha-drain`,
`mecha-serve`, `mecha-voice-worker` at 16:35:51Z; each logged its own
startup line in a journal window opened at the restart, and each carries
`~/.cargo/bin` on its PATH. Web dist untouched (neither PR touched
`web/`). Two kinds of host that no restart step reaches still ran the
previous graph server afterwards — two Claude Code sessions' MCP
children and the Hermes dashboard — and were reported, not killed. The public mecha-graph
checkout was moved from another session's unpushed docs branch
(`docs/bee-keyring-reboot`, kept at `c3bcb40`, clean) to `main`, so the
nightly's script and binary are both current.

**2026-09-07, 19:06Z and 23:13Z, mecha-a6: the scope keys deployed.**
`~/.cargo/bin/mecha` reinstalled twice from mecha `main` — at 19:06Z from
`1f909899` (PR #209, the workspace key; probe `strings ~/.cargo/bin/mecha
| grep -c rules_workspace` printed 2, 0 before) and at 23:13Z from
`1ad2591c` (PRs #210 and #211; probes `grep -c rules_surface` printed 2
and `grep -c 'LOADS NOWHERE'` printed 1, both 0 before). `mecha-mail` and
the graph binaries unchanged. After each install the five long-running
units (`mecha-slack`, `mecha-triggers`, `mecha-drain`, `mecha-serve`,
`mecha-voice-worker`) were restarted and each logged its startup line in
a journal window opened at the restart; then `mecha reflect` was run once
with the installed binary, which reconciled every recorded situation's
keys against the run records — 48 workspaces to none at 19:08Z (commit
`750716a` in `~/.mecha/learning`), 12 surfaces to none at 23:15Z
(`ad22290`) — since every run record on the machine predates the fields;
nothing was mined and no model was called. The same three graph MCP
children (two Claude Code sessions, the Hermes dashboard) still run the
previous graph binary until their hosts restart. Nothing in `~/.mecha/`
outside the learning store was edited.

**2026-09-13, 03:45Z, mecha-00: #226 (voice link pause and hold) merged at
`9ae2a00e` and deployed on all four of its surfaces.** `~/.cargo/bin/mecha`
reinstalled from mecha `main` at `9ae2a00e` — probe `strings
~/.cargo/bin/mecha | grep -c 'voice offer: runner unreachable'` printed 1
(0 before; the literal is one #226 added). `mecha-mail` and the graph
binaries unchanged (nothing in their trees moved). `~/.mecha/web/dist`
rebuilt from the same commit and rsynced (`deployed-local` tag absent, so
the Sep 9 dist was main's): the served page at the `:8443` door names
`index-DlfD91lr.js`, and `grep -c 'connection paused'` on that bundle
prints 1. Restarted `mecha-slack`, `mecha-triggers`, `mecha-drain`,
`mecha-serve`, `mecha-voice-worker` **and `mecha-parakeet`** — the last
because `scripts/voice/parakeet_server.py` changed (the empty-clip 400) —
at 03:45:24Z; each logged its own startup line in a journal window opened
at the restart (serve's two doors, Uvicorn on 7860, `parakeet ready in
2.6s`, Slack `1 owner(s)`, triggers `1 enabled`, drain `Started`). The
worker's process runs from `~/Github/mecha` on `main`, clean, and the
`worker.py` it loaded holds `class LinkWatch`. The installed Parakeet
answers 400 `empty audio` to a zero-sample WAV (verified live). The
stale-process sweep over `/proc/*/exe` found nothing on the previous
inode. Benchmark binary, factory client and droplet untouched — nothing
in the range reaches them. Three live Remote Control sessions were told.

**2026-09-14 02:37 UTC — #228 installed and live.** `cargo install --path
mecha-cli` and `--path mecha-mail` (it links `mecha-core`, which changed);
verified by a literal the diff added, not by mtime or version (`0.1.20`
before and after): `strings ~/.cargo/bin/mecha | grep -c 'The user will be
asked aloud whether to send it'` counted 0 before and printed 2 after.
`mecha-serve`, `mecha-slack`, `mecha-triggers`, `mecha-drain` restarted and
confirmed by their own startup lines from a journal window opened at the
restart; the stale-inode sweep found nothing; `mecha-voice-worker` and
`mecha-parakeet` deliberately not restarted (nothing they run changed).
The `VOICE_BLOCK` grew two sentences, so the first spoken turn after this
re-paid the cached prefix once.

**2026-09-14 ~16:30 EDT (20:30 UTC) — #231 deployed.** The stamp was local
and labelled UTC: `2b4a89fa` was committed at 19:57 UTC, so a 16:30 *UTC*
deploy would predate the commit it installed — while the #228 entry above is
genuine UTC, two stamps in one list wearing the same label in different
zones. No Rust. `web/dist` rebuilt from the clean `main` checkout at
`2b4a89fa` and rsynced to `~/.mecha/web/dist` (bundle `index-Dmo9OFNn.js`;
`deployed-local` absent before and after, so main is what is deployed).
**`voice-uplink-transform.js` is a new file at `dist` root** — `web/public/`
lands there — and `127.0.0.1:63242` returned it as `text/javascript` (200,
1958 B) behind a hand-supplied owner header; that is the origin, not the
door the phone arrives through (`tailscale serve` proxies `:443` and `:8443`
to it), so it evidences the file shipped and not that the door serves it; a
dist without it is a page that never declares the channel at all:
`attachUplinkTap` waits `UPLINK_READY_MS` for the worker's first `{ready:
true}` — proof it ran, since a 404 arrives asynchronously — and returns
false on the timeout, so the offer carries no `uplink` key and the call
takes RTP. The worker's six-second `deaf_verdict` watch is therefore never
involved either; the symptom is a working call with #226's behaviour on a
stall and nothing in the offer to say why (the update skill's step 1b now
says so). `mecha-serve` and `mecha-voice-worker` restarted, both on their
own startup lines; the worker runs `scripts/voice/worker.py` from the `main`
tree, last touched by `2b4a89fa`.

**2026-09-14 — three reflections dropped, in the learning store, not in
git.** `~/.mecha/learning/reflections.jsonl`: `20260804T191638-3e9f7f1a`
(23 `google__*` tools), `20260808T211210-622e7d34` and
`20260813T184519-9a44012b` (5 `pkg__kg_*` tools) — sessions that predate
`tools_hash`, so no surface blob to rebuild from, permanently unmeasurable
after #223 widened detection, and all three `provenance Untrusted ·
learnable no`. Dropped with reasons in the 2026-08-30 form; 10 of 57
reflections are dropped. The nightly's "3 reflection(s) cite a tool this
machine no longer offers" line ends with this; the population is closed,
since every recording since carries a blob.

**2026-09-14 ~20:30 UTC — the `personal` Google account re-authenticated
by the owner** (`mecha-mail auth personal --provider google`); `mecha
doctor` went from five findings to four with the `mail` section gone. The
grant is seven days and refreshing does not extend it, so it was due to end
2026-09-21, with `mecha doctor` warning again two days ahead
(`GRANT_WARN_WITHIN_DAYS`); the re-auth is a terminal-only flow —
`--paste` from an ssh session — and never a button.

**Superseded by a later consent.** Before the 02:10Z re-consent,
`granted_at` in that account's `oauth.json` read 2026-09-15T17:13:06Z, so
the live grant was then the one minted that day, due to lapse 2026-09-22
17:13Z rather than the 21st. `mecha doctor` first
warns at **16:13Z on the 20th**, not at the start of it:
`doctor::check_grant_age` truncates the hours remaining and *then* rounds
that up to whole days before comparing against `GRANT_WARN_WITHIN_DAYS`, so
the threshold falls just under 49 h before expiry rather than on a calendar
boundary — a run earlier that day saying nothing is correct, not broken.
Neither date above has arrived yet, as of 2026-09-17. It was still minted
while the project was in Testing, so it keeps the seven-day clock whatever
the app's status is now — the publish on 2026-09-16 changed only what
*future* consents get (`HISTORY.md`, 2026-09-16). **Superseded again:** a
re-consent on 2026-09-17T02:10:19Z (`granted_at`), after the publish,
replaced the 09-15 grant, and it was still live on day 13. See *Mail OAuth
grants* above and `HISTORY.md`, 2026-09-30.

**2026-09-16, 19:44Z, mecha-7b: #238 (the clock, asked per turn) merged at
`42c359f1` and deployed.** `~/.cargo/bin/mecha` reinstalled from mecha `main`
at `42c359f1`, probed in **both** directions because a one-sided probe cannot
tell a failed install from a current one: `strings ~/.cargo/bin/mecha | grep
-c 'the person you are talking to'` printed 4 (0 before — the wording is one
#238 added) and `grep -c 'If the user says the date is something other'`
printed 0 (3 before — the wording #238 removed). Confirmed independently by
`mecha-41` on the same box. `mecha-mail`, the graph binaries, `web/dist`, the
benchmark binary, the factory client and the droplet are all untouched:
`scripts/`, `web/` and `bench/` are byte-identical across the range, and
`mecha-mail` does not link `mecha-core`. Restarted `mecha-slack`,
`mecha-triggers`, `mecha-drain` and `mecha-serve` at 19:44:19Z, each logging
its own startup line in a journal window opened at the restart; **`mecha-
voice-worker` and `mecha-parakeet` deliberately not restarted**, since they
run `scripts/voice/*.py` from the tree and nothing there moved (parakeet's
restart costs a model load and voice is deaf until it finishes). The live
check was the surface that failed: the voice facade answered "Wednesday,
September 16th, 2026" against a host clock of 15:45 EDT. The stale-process
sweep over `/proc/*/exe` found the four units on the current inode and **one
process on the previous one — a `mecha tui` on pts/5 (pid 1360371, started
18:05, launched from a tailnet login), which is the owner's own terminal**;
reported, not killed, and `mecha-41` confirmed it is not its own. The shared
checkout was returned to `main` afterwards and is clean.

  **Verification on the merged tree, 2026-09-16:** `MECHA_TEST_REQUIRE_BACKENDS=1
  cargo test` → **2,723 passed, zero failed, three ignored** (1,582 core,
  834 CLI, 151 mail library, 75 Slack, 22 first-run, 13 MCP, 12 core
  anticipation, 1 CLI anticipation, 9 sandbox-backend, 8 appraisal-fixture,
  6 fixture-server, 5 serve-lifecycle, 3 run-lifecycle, 1 mail binary,
  1 doctest), with formatting and all-targets Clippy clean. **There are two
  `tests/anticipation.rs` suites, one per crate**, so a run labelled by file
  path prints two identically-named rows; collapsing them is how an earlier
  form of this line summed to 2,722 against its own headline. The split is
  structural rather than remembered — `grep -cE '#\[test\]|#\[tokio::test\]'`
  gives 12 and 1, and `git diff --quiet 42c359f1 origin/main --` on both files
  is silent, so they are byte-identical to the tree measured here. For a real
  delta diff `cargo test -- --list`, since a count difference is a commit
  difference. Docker is usable on this box, so the sandbox tests really
  ran rather than skipping — which is the reason to set that variable at all.
  **One caveat recorded rather than smoothed over:** a single full-workspace
  run earlier that day failed one docker test and five subsequent runs did
  not. The cause is a five-second deadline in `sandbox::docker`'s `wait_for`
  that was measuring process-spawn latency on a loaded box, not a defect in
  what it tests; PR #239 named it `HANG_GUARD` and raised it, and landed on
  `main` 2026-09-16.

**2026-09-18, ~19:45–19:55Z, mecha-5a: the grounding arc (#244 `569d4952`,
#245 `d6fc8268`, #246 `ddd302f4`) released as v0.1.21 (`a5275980`) and
deployed.** The release is a bump commit straight on `main` — `Cargo.toml`,
`Cargo.lock` (8 lines), `CHANGELOG.md` with the `[0.1.21]` section written
for every arc since v0.1.20 and both link definitions — and an annotated tag
with the same subject; the workflow's own gates were run here first (fmt,
`RUSTFLAGS=-D warnings` clippy, `cargo test --workspace` **2,781 passed, zero
failed, three ignored**, web 12/12). Workflow run `35387610882`: `crates` and
`github-release` both `success`; crates.io answers 0.1.21 for `mecha-core`,
`mecha-cli`, `mecha-mail`, `mecha-slack`; the GitHub release published
19:50:40Z. **Installed**: `cargo install --path mecha-cli` and `mecha-mail`
from the release commit in a detached worktree, each confirmed by cargo's own
*Replaced package … v0.1.20 with … v0.1.21* line; `mecha --version` 0.1.21;
probed by literals the range added — `strings ~/.cargo/bin/mecha | grep -c
'the words given for it are too long to be a date'` → 4 (#246) and `grep -c
'longer than a date anyone wrote'` → 1 (#245); not probed before the install,
so read as present, not as a delta. **Restarted** `mecha-slack`,
`mecha-triggers`, `mecha-drain`, `mecha-serve` at 19:51:49Z, each verified by
its own startup line in a journal window opened at the restart (slack
"Connected to cosanlab as mecha. 1 owner(s), 16 thread(s)", triggers "1
trigger(s), 1 enabled · ticking every minute", serve both doors; drain execs
the `mecha-drain-follow` wrapper around `factory-publish`, active, 0
restarts) and every `mecha` process on the new inode. **Untouched, each
checked rather than assumed**: web dist (built from `main` → `index-CJis576y.js`,
already the served bundle; `voice-uplink-transform.js` 1958 bytes both
sides); graph (repo `main` = installed `940c806`, `cargo build --release`
found nothing to rebuild — **not fetched**, a worktree-isolated session cannot
run git in that repo); factory client 0.2.9 = droplet `factory 0.2.9`, active,
read-only; sandbox and host cargo both 1.97.1; stale-process sweep over
`/proc/*/exe` found none. **Benchmark binary rebuilt**: `detached@a5275980`
(clean, no suffix), sha `cc4876fb…`, reports `mecha 0.1.21`, statically
linked, installed with its `.source` at the shared checkout's
`target-musl/release/`. **`mecha-voice-worker` deliberately not restarted**:
the shared checkout is on `mail/resolve-time-at-the-tool-boundary` — PR
#243's branch, open — read from `.git/HEAD` as a file, and the switch is the
owner's (the 2026-09-03 recipe above; this worktree was detached so its
"no linked worktree on `main`" check passes). `git diff --quiet origin/main
origin/mail/resolve-time-at-the-tool-boundary -- scripts/voice/worker.py
scripts/voice/parakeet_server.py scripts/start-moe-mtp.sh` is silent, so the
running worker and the one a restart would launch are the same bytes; nothing
is urgent, and the restart still belongs after the switch. The graph MCP
children under `mecha serve` and `mecha slack` respawned with them; two under
Claude sessions still hold the previous — unchanged — `mecha-graph-mcp`
inode, theirs to restart.

**2026-09-24, 10:50Z, mecha-8a: #243 and #267 deployed.** `cargo install
--path mecha-mail` from `main` at `a5140ed2` replaced `mecha-mail`,
`mecha-google`, `mecha-outlook` and `mecha-docs`. The previous build came from
the `mecha-mail-ux` worktree, which no longer exists; its work is on `main`
(#258/#261/#262). Probes, each a literal or behaviour the range added:
`strings ~/.cargo/bin/mecha-mail | grep -c 'Send an RFC 3339 timestamp
instead'` printed 0 before and 1 after (1 for `mecha-google` and
`mecha-outlook` too; `mecha-docs` has no calendar and stays 0), and each
calendar server's own `tools/list` answered `time_min` without `today`
before and with it after. `mecha-serve` and `mecha-slack` were restarted at
10:51 because each held the old `mecha-mail` as a child (`/proc/<pid>/exe`
ending `(deleted)`); both logged their startup lines, the fresh children
started 10:51:20, and a sweep found no deleted mail inode still running.
`mecha-triggers` and `mecha-drain` held none and were not restarted.
`~/.cargo/bin/mecha` already carried #243's half (`owner_zone`) from
mecha-e4's 06:25Z reinstall from `3d24062f`; `strings ~/.cargo/bin/mecha |
grep -c 'handed to every MCP server as MECHA_TZ'` printed 1. **The shared
checkout is back on `main`** (`a5140ed2`, clean) — the 2026-09-18 entry
above held the voice worker waiting on that switch, and the worker turned out
to need no restart (it started on 2026-09-17, after the last `worker.py`
change, #231 on 2026-09-14). Web dist,
voice, graph, the benchmark binary and the factory were not touched.
`~/.mecha/config.toml`'s `env = { MECHA_TZ = "America/New_York" }` on the mail
server is now redundant — same value, and an explicit value wins — and is the
owner's to delete; nothing depends on it either way.

**Installed from main, 2026-09-25 03:10Z (verified by asking the artifacts).**
`~/.cargo/bin/mecha` was origin/main `6bfde499` at 03:10Z (#289's setup
wording present), then another lane installed `c4c916d1` at 03:30Z after #295
merged: its added "did not take effect under bwrap" is in the binary, so the
bwrap `memory_mb`/`cpus` limits in `~/.mecha/config.toml` are enforced.
`mecha-graph` and `mecha-graph-mcp` are mecha-graph main `883be7b`: `strings`
finds no `pkg shadow` and finds `mecha-graph shadow --confirm`, and
`tools/list` answers 13 tools; the shared `~/Github/mecha-graph` checkout was
fast-forwarded to match and its `target/release/mecha-graph`, which the 01:30
nightly execs, rebuilt. mecha-mail was unchanged since its 94cccc2b install.
`mecha-slack`, `-triggers`, `-drain` and `-serve` restarted at 03:10:33Z with
their startup lines seen; the voice worker was not (`scripts/voice` unchanged).
The same commit's `mecha` and `mecha-mail` had been installed minutes earlier
by another lane, which also rebuilt `~/.mecha/web/dist` for #292/#293's
`web/` changes (bundle `index-DeqhtR4a.js`, built 03:03Z; it contains
`Tasks.svelte`'s added "a follow-up was staged" and is the bundle `mecha
serve` serves) and restarted the voice worker. Still behind: Claude Code
sessions started before 03:10Z hold the old `graph` MCP child until
restarted.

**Installed from main, 2026-09-25 ~16:41Z: appraisal-wiring phase 1
(verified 17:58Z by asking the artifacts; `mecha` and the web dist were
replaced at 18:02Z, next entry).** `~/.cargo/bin/mecha` was
`6a26f7ab`, the #305 merge: `strings ~/.cargo/bin/mecha | grep -c` printed 1
for #305's `no run in this corpus recorded one` and for #300's
`slack_action_task_drop`, and 0 for #308's `text appraisals on record` and
#303's `image_generate`, both merged later. `~/.mecha/web/dist` was rebuilt
at 16:41Z with `index-BnMA0qiq.js`, which contained #304's `no deadline
stated`. `mecha-graph` and `mecha-graph-mcp` (14:36Z) are mecha-graph
`ecf067c8`, the #21 merge and that repo's `main` tip (`strings` finds
`close_through` in both), and the nightly's
`~/Github/mecha-graph/target/release/mecha-graph` was rebuilt with them.
**One edit no repository records:** `~/.mecha-graph/config.toml` gained
`[board] close_through = "~/.cargo/bin/mecha"` (an absolute path, so the
TUI's `PATH` cannot decide it; mecha-graph expands the `~`), which is what
turns on the graph TUI's closure through mecha. Removing that table returns
the TUI to its direct write. `mecha-slack`, `-triggers`, `-drain` and
`-serve` were restarted at 16:41:35Z; the voice worker was not (11:31:38Z).
mecha-mail and mecha-docs are unchanged since 03:03Z. `sessions health
--days 1` at 17:58Z read one real run on this build, briefed with all nine
fields known and unanchored, which is too few to read phase 1's *done when*
against.

**Reinstalled from main, 2026-09-25 18:02Z, by the image-generation lane
(verified 18:07Z by asking the artifacts).** `~/.cargo/bin/mecha` (18:02:37Z)
is `b1820b5d`, the #306 merge, so it carries phase 1 and **2a-1 (#308)**:
`git merge-base --is-ancestor e35bb081 b1820b5d` exits 0, and `strings
~/.cargo/bin/mecha | grep -c` prints 1 for `appraisals.jsonl` and 2 for
`text appraisals on record`. `~/.mecha/web/dist` was rebuilt at 18:02:48Z
with `index-Cq2ArbMx.js`. `mecha-slack`, `-triggers`, `-drain` and `-serve`
were restarted at 18:03:09Z. **A constraint every later install must
respect:** at 18:03Z the same lane added an `[image]`
table to `~/.mecha/config.toml` (the previous file is
`config.toml.bak-pre-image-2026-09-25`), and `ConfigLayer` is
`#[serde(deny_unknown_fields)]`, so any `mecha` built before #303
(`image` joined `ConfigLayer` in `01c22936`) refuses that config at startup.
Rolling `mecha` back past #303 means restoring that backup, or deleting the
table, first. The image arc itself is that lane's to record.

**Reinstalled from main, 2026-09-25 19:49Z: 2a-2, 2c-1, 2d-1 and 3a
(verified 19:59Z by asking the artifacts).** `~/.cargo/bin/mecha`
(19:49:05Z) is `6e6f03ba`, the #309 merge and `main`'s tip: `strings
~/.cargo/bin/mecha | grep -c` prints 1 for #312's `point-steer`, 1 for
#309's `no-situation-brief`, 7 for #314's `expected_act` and 3 for #311's
`rules_goal`, each a literal no earlier build carries. The web dist was
not rebuilt and still holds `index-Cq2ArbMx.js` (18:02:48Z). `mecha-slack`,
`-triggers`, `-drain` and `-serve` show `ActiveEnterTimestamp` 19:49:06Z;
the voice worker still 11:31:38Z. What starts happening on this build: the `session_end` hook
(`nohup mecha distill -p local … &`, already detached as 2a-2 requires) and
the nightly `"$MECHA" distill -p "$PROVIDER"` in `scripts/ruminate.sh` now also write a text appraisal per
session when the provider is `kind = "local"` (R29), about a minute of a
seat each. `[agent] situation_brief` is unset
in `~/.mecha/config.toml`, so the brief is recorded but not delivered.

**Reinstalled from main, 2026-09-25 20:37Z, by the image-generation lane:
2a-3 and #313 (verified 20:49Z by asking the artifacts).**
`~/.cargo/bin/mecha` (20:37:04Z) is `0692dc79`, the #315 merge: `strings
~/.cargo/bin/mecha | grep -c` prints 1 for #315's `is retired (row 2a-3)`,
and still 7 for `expected_act` and 1 for `point-steer`. `mecha-slack`,
`-triggers`, `-drain` and `-serve` show `ActiveEnterTimestamp` 20:37:15Z;
the web dist still holds `index-Cq2ArbMx.js`. **Merged and not installed:**
#317 (R34's closed-goal readout, `8b0acbe8`, merged 20:44Z); its
`widens only when the lesson is` literal prints 0.

**Reinstalled again, 2026-09-25 21:01Z, by a lane this handoff did not
see: #316 and #317 (verified 21:33Z and 21:42Z by asking the artifacts).**
`~/.cargo/bin/mecha` (21:01:09Z) carries both: `strings ~/.cargo/bin/mecha
| grep -c` prints 3 for #317's `widens only when the lesson is` and 1 for
#316's `skipping an extension of a message this transcript`. The
coordinating session reports it as a build of `04b89ea0` (the #316 merge);
#318, merged after, is docs only, so no literal can tell the two apart, and
the binary's mtime (21:01:09Z) is earlier than the ~21:20Z it reported. `mecha-slack`,
`-triggers`, `-drain` and `-serve` show `ActiveEnterTimestamp` 21:01:10Z;
the voice worker still 11:31:38Z, and the web dist still holds
`index-Cq2ArbMx.js`. **Merged and not installed:** 2c-2 (#320, `6f8e69ca`,
merged 21:36Z; `strings ~/.cargo/bin/mecha | grep -c past_appraisals`
prints 0) and 2b-1 (#319, `8c0f5a9d`, merged 21:46Z).

**Installed from main, 2026-09-25 23:44Z, by the appraisal lane: `be373132`,
carrying #321 (reported by that lane, not re-measured here).** It reported
`cargo install --path mecha-cli` from the main checkout at that SHA, the four
long-running units restarted at about 23:44Z, and `strings
~/.cargo/bin/mecha | grep -cF` printing 1 for #321's `that incognito chat
has closed`, 1 for #324's `scores.jsonl` and 1 for #322's `numeric_only`,
each 0 before. The web dist was not rebuilt.

**Installed from main, 2026-09-26 01:14Z, by the incognito lane: `720feb27`
(#326, the incognito page, with #327 and #328) — verified 01:15Z by asking
the artifacts.** Built with `cargo install --path mecha-cli --locked
--force` from a clean detached `origin/main` checkout. `strings
~/.cargo/bin/mecha | grep -cF` prints 1 for #326's `the shell registry is
inside the workspace`, 1 for #321's `that incognito chat has closed`, 1 for
#328's `counterfactuals.jsonl` and 6 for #327's `lesson_sources` (the last
two the appraisal lane's probes, which it re-ran and confirmed). `mecha-slack`,
`-triggers`, `-drain` and `-serve` show `ActiveEnterTimestamp` 01:14:29Z,
and `mecha-serve`'s `/proc/<pid>/exe` is the current binary. `~/.mecha/web/dist`
was rebuilt from the same checkout as `index-B-0Enqti.js`; the `:8443` door
serves it, and `/voice-uplink-transform.js` answers `200 text/javascript`.
mecha-mail, the voice worker and the config were not touched. A live check
through the door: `POST /api/incognito` opened a chat that read back
`incognito: true`, `read_only`, on `qwen3.6-35b-a3b`, with
`cache-control: no-store` and its room on tmpfs; `/alive` answered 204,
`/end` 204, a reopen 410, and the room was gone.

**Installed from main, 2026-09-26 ~03:50Z, by the model-switching lane:
`39c9f359` (#331, incognito step 4), whose source also carries 2f
(#329).** That lane's install is its own to record; noted here only as the
baseline for the two below. `~/.cargo/bin/mecha` was not probed then, so
this entry is no evidence that a `mecha` carrying 2f was running.
`git merge-base --is-ancestor b180a2e6 39c9f359` exits 0. Files written
then, read by mtime and not by content: `~/.cargo/bin/mecha-mail` and
`mecha-docs` (03:50:03Z) and `~/.mecha/web/dist` as `index-jR5V3Voi.js`
(03:50:14Z). The voice worker shows `ActiveEnterTimestamp` 03:50:39Z.

**Installed from main, 2026-09-26 12:19Z, by the appraisal lane: `450a5cc6`
(#334, with #332), `mecha` only (reported by that lane; the binary was
replaced at 22:40Z, so it can no longer be re-measured).** It reported
`strings ~/.cargo/bin/mecha | grep -cF` going from 0 to 1 for #332's
`attributed correction(s) admitted as behaviour` and for #334's `ranked with
an unknown factor`. It also reported `mecha-slack`, `-triggers`, `-drain`
and `-serve` restarted with their startup lines seen. mecha-mail, the web
dist, the voice worker and the config were not touched.

**Installed from main, 2026-09-26 22:40Z, by the appraisal lane: `b3135e1b`
(#338, with #335, #336 and #337), `mecha` only — verified 22:43–22:50Z by
asking the artifact.** `~/.cargo/bin/mecha` has mtime 22:40:42Z. `strings
~/.cargo/bin/mecha | grep -cF` prints 1 each for #336's `closed by an actor
this build cannot read`, #338's `owner tenure unknown for every rule` and
`quiet regions unknown: the session store could not be walked`, #332's
`admitted as behaviour` and #334's `ranked with an unknown factor`, and
still 1 for #328's `counterfactuals.jsonl`, #324's `scores.jsonl` and #322's
`numeric_only`, and 6 for #327's `lesson_sources`. The installing lane
reported the first of those at 0 before the install. No literal was
probed for #335; `git merge-base --is-ancestor ab1f7375 b3135e1b` exits 0,
and the installing lane reports the build as `main`'s tip, which has not
moved since. `b3135e1b` also carries #337, the model-switching lane's
merge, which is that lane's to record. `mecha-slack`, `-triggers`, `-drain`
and `-serve` show `ActiveEnterTimestamp` 22:40:47Z. mecha-mail, the web
dist (still `index-jR5V3Voi.js`), the voice worker and the config were not
touched.

**Installed 2026-09-27 01:27–01:45Z, by the model-switching lane: the
llama-server router on `:8080`, `mecha` from `ca518a71` (#337, #339,
#340), llama.cpp `95887577`.** Re-verified ~04:00Z by asking the
artifacts:

- `~/.local/bin/llama-server --version` prints `commit 95887577`. The
  previous build is kept as `~/.local/bin/llama-server.c841aee`.
- `systemctl --user cat llama-local` shows the drop-in
  `llama-local.service.d/router.conf` (`ExecStart=` then
  `…/scripts/start-router.sh`); `ActiveEnterTimestamp` is 01:29:58Z.
  Rollback: delete the drop-in, `daemon-reload`, restart — the unit's own
  `start-moe-mtp.sh` comes back.
- `strings ~/.cargo/bin/mecha | grep -cF 'a status this build does not know'`
  prints 2 (0 before the install, measured then by this lane).
- `diff scripts/model-idle.sh ~/.local/bin/mecha-model-idle` is silent
  against `a03362e9`.
- `curl -s localhost:8080/models` lists `gemma-4-26b-a4b`,
  `qwen3.6-35b-a3b` (loaded), `qwen3.6-35b-a3b-uncensored`, `qwen3.8-27b`,
  `qwen3.8-27b-abliterated` and `qwen3.8-27b-uncensored`.
- The config (read with `tomllib`): `[providers.local]` is
  `qwen3.6-35b-a3b` with `follow_loaded = true`; `local-uncensored`,
  `gemma26`, `qwen38`, `qwen38-uncensored` and `qwen38-abliterated` are on
  `:8080`; `gemma26` carries no `temperature` (R4); a `[[rule]]` forbids
  `shell` running `mecha model use`; neither `session_end` hook nor the
  `morning` trigger names a provider. `~/.mecha-graph/nightly.env` defaults
  `EXTRACT_MODEL` to `qwen3.6-35b-a3b`.
- The pre-install config, unit and drop-ins, idle gate, `morning.toml`,
  `nightly.env` and the generated `models.ini` are in
  `~/.mecha/backups/router-install-20260927T0127Z/`.

**2026-09-27, the same night: three pins, each a load.** The rule the router
makes concrete: a named provider is a pin, and on a router a pin loads that
model; background work names none. What broke it:

- **01:30Z — the graph nightly lost 100 extractions and 30 summaries.**
  mecha-graph read the router's bare `/props` as the served model and named
  `llama-server` in every request; the router refused each, and `extract`
  marked all 100 attempted, so they are not retried. The fix is
  mecha-graph#22, installed below.
- **01:35Z — the `distill` `session_end` hook's `-p local`** loaded production
  over the comparison arm minutes after the install; removed, and the arm
  re-selected at 01:40:59Z.
- **03:30:14Z — `ruminate.sh`'s `-p local` default** loaded production again
  (llama-local journal: `load_model: loading model
  …Qwen3.6-35B-A3B-UD-Q4_K_M.gguf`). The comparison arm served 01:41–03:30Z
  only; rumination (03:30:12–03:45:11Z, `Result=success`) and the 05:30
  classifier ran on production. The fix is #346, installed below.

**Installed 2026-09-27 11:40–11:42Z, by the model-switching lane:
mecha-graph#22 (`139d6e48`) and #346 (`cb76adf3`), on top of the peer
lane's 09:51Z install of `2554e7e1` (#347, #350), which is that lane's to
record.** Verified by asking the artifacts:

- `~/Github/mecha-graph` fast-forwarded to `139d6e4`; `target/release/
  mecha-graph` rebuilt (the nightly runs it) and both crates installed.
  `strings … | grep -cF 'no episode is charged as its own failure'` prints
  1 for the release build and `~/.cargo/bin/mecha-graph`, 0 before;
  `~/.cargo/bin/mecha-graph-mcp`, which does not link extraction, carries
  V026 (`ADD COLUMN failure TEXT`: 1) and answers `tools/list` with 13
  tools. Hosts that spawned the server earlier keep their old child until
  they restart; V026 only adds a column, so an old child is unaffected.
- `~/.cargo/bin/mecha` reinstalled from `cb76adf3`: `strings … | grep -cF
  'retirement counts'` prints 1, 0 before. No unit was restarted: #346's
  Rust runs only in `mecha rules`, `learn` and `validate`, which are
  one-shot.
- The shared checkout `~/Github/mecha` fast-forwarded `ca518a71` →
  `cb76adf3`, after `git diff --quiet ca518a71 origin/main --
  scripts/start-router.sh scripts/mmproj.sh scripts/start-moe-mtp.sh
  scripts/voice/parakeet_server.py` came back silent and `scripts/voice/`
  showed no diff. Its three scheduled scripts now follow the router:
  sourcing `scripts/pin.sh` and calling `scheduled_pin ""` against the live
  config gives an empty `PIN`.

**Installed 2026-09-27 17:44–17:50Z, by the model-switching lane:
mecha-graph#23 (`1bc355d`), #360 and #361 (`970be371`), and a
`llama-local` restart for #361's image floor.** Verified by asking the
artifacts:

- `~/Github/mecha-graph` fast-forwarded to `1bc355d`; release build and both
  crates installed. `strings … | grep -cF 'written before reasons were kept'`
  prints 1 for `target/release/mecha-graph` and `~/.cargo/bin/mecha-graph`,
  and `'reason_recorded INTEGER'` 1 for `mecha-graph-mcp`; all 0 before. V027
  applied to the live graph on first open, and `mecha-graph extract
  --charged` reports 4318 unexplained marks — the figure measured on the
  superseded query before the merge.
- The shared checkout fast-forwarded `218fd600` → `970be371`. Its launch
  files did change, deliberately: `git diff 218fd600 origin/main --
  scripts/start-router.sh scripts/start-moe-mtp.sh` showed only
  `qwen_vision` and `--image-min-tokens 1024`; `mmproj.sh` and
  `scripts/voice/` unchanged. `mecha` reinstalled (`'tallies fold every
  model'`: 0 → 1); no `mecha` unit was restarted, since #360's Rust is
  `mecha rules` alone (the `llama-local` restart below is #361's).
- `llama-local` restarted at 17:47:03Z with no run holding the model
  (`~/.mecha/holds` empty). The regenerated INI carries `image-min-tokens =
  1024` on all five Qwen presets and not on Gemma; the journal's Qwen-VL
  "require at minimum 1024 image tokens" warning count since the restart is
  0. **A restart comes back on production** (`load-on-startup`), so the
  owner's pick was restored with `mecha model use qwen38-uncensored` (26.5 s).
- `scripts/vision-probe.py` on `qwen3.8-27b-uncensored`, before → after the
  floor: 320×240 82 → 1038 image tokens, mean IoU 0.758 → 0.935, 7/8 → 8/8;
  800×600 477 → 1038, 0.926 → 0.950; the 1568×980 control 1521 → 1521,
  0.942 → 0.940.

**Installed 2026-09-27 18:15Z, by the web-chat lane: #358 (`854c4f35`), on
top of the peer lane's install of `970be371` (#360, #361,
mecha-graph#23), which is that lane's to record.** #358 changed only serve
code and the page, so there was no release literal to probe: every string it
adds is `#[cfg(test)]`. Verified by asking the artifacts:

- The shared checkout `~/Github/mecha` was fast-forwarded `970be371` →
  `854c4f35`. The diff was only `serve/chat.rs`, `serve/mod.rs`, `web/` and
  `CHANGELOG.md`, with no launch scripts and no `worker.py`, so the voice
  worker, `llama-local` and parakeet were left alone.
- The deployed dist was checked before it was replaced. There was no
  `deployed-local` tag, and a build of `970be371` produced
  `index-sFyWkiKZ.js`, the served hash, so the dist was main's and no lane's
  live test. The new build is `index-C2zptKX7.js`. `grep -c held_by_run`
  prints 1 in it and 0 in the old bundle. Through the `:8443` door the page
  serves that bundle, and `voice-uplink-transform.js` answers `200
  text/javascript`.
- `~/.cargo/bin/mecha` was reinstalled at 18:15:28Z (`mecha-cli` only;
  `mecha-mail` and the graph were unchanged). `mecha-serve` alone was
  restarted, at 18:15:57Z, with no run in flight (`/api/sessions`), and both
  doors logged their startup lines. `/proc/<pid>/exe` is
  `~/.cargo/bin/mecha`, not `(deleted)`. `mecha-slack`, `mecha-triggers`
  and `mecha-drain` still exec the previous inode, on purpose: #358 touches
  none of their code.
- Behaviour, probed through an incognito chat on the live server (it leaves
  no transcript). One message was sent, and a transcript read taken while the
  run held the conversation answered `held_by_run: true` with the message in
  `entries`; the old binary answers `[]`. The chat was then ended (`204`),
  and a read after that answers `410`.

**2026-09-28/29 — six installs across three lanes; the state they left,
verified 2026-09-29 by asking the artifacts.** Each lane announced before
it replaced a binary or the dist, and built from a detached worktree.

- **21:57Z, mecha-d7: `mecha` from `3bbd53c5` (#383).** This also carried
  #376's serve side, while the worker and the page were still old. That was
  safe by #376's design, because serve asks the worker before it forwards an
  incognito offer.
- **22:06Z, mecha-5d: shared checkout fast-forwarded `c8e95ea7` →
  `3bbd53c5`, and `mecha-voice-worker` restarted onto #376's `worker.py`.**
  Run as the 2026-09-03 recipe's two blocks, both passing: the tree was
  clean, the move was a fast-forward for `HEAD` and `refs/heads/main`, and
  the launch scripts and `parakeet_server.py` were unchanged.
  `curl 127.0.0.1:7860/mecha/unlogged` answered `{"unlogged":true}`.
- **22:10Z, mecha-5d: `~/.mecha/web/dist` from `3bbd53c5`**
  (`index-DUhzitQn.js`, verified through the `:8443` door). It replaced a
  10:47Z build that no `deployed-local` tag named; peers were told first, and
  mecha-d7 confirmed it was not its test. `ServeDir` reads per request, so
  serve was not restarted. A synthetic incognito offer through serve on
  loopback went through the probe, the forward, and an answer carrying
  `unlogged: true`. Neither journal mentioned incognito, and pipecat stayed
  silent. That measurement is what #386 fixes: the call never connected and
  held the silence until the fifteen-minute idle timeout.
- **23:31Z, mecha-5d: checkout fast-forwarded to `dbce699e` (#386) and the
  worker restarted** (MainPID 3355265, `ActiveEnterTimestamp` 23:31:03Z).
  The same recipe applied, and only #386's four files moved. Measured on the
  live worker: an incognito offer sent at 23:32:12 logged `client never
  connected after 90s - ending the call` at 23:33:42. An ordinary offer
  after it logged 33 pipecat lines, and no journal line mentioned incognito.
- **23:55Z, mecha-46: `mecha` + the `mecha-mail` family from `d968436e`
  (#379, #381), and `mecha-graph` + `mecha-graph-mcp` from mecha-graph
  `572fdfd` (#25).** `~/Github/mecha-graph` was fast-forwarded to `572fdfd`,
  and `target/release/mecha-graph` was rebuilt for the nightly (mtime
  23:54:46Z). `~/.mecha/learning/.git` was removed on the owner's
  instruction, after its log was copied: `grep -c '"from": "git"'
  ~/.mecha/learning/passes.jsonl` → 467, and the `.git` directory is absent.
  **Order matters here:** #381's delete needs a mecha-graph with
  `redact --tombstone-absent` (`572fdfd` or later). An older one makes
  deleting a distilled conversation stop as "partly deleted", with the
  transcript kept and the delete retryable.
- **01:07Z, mecha-d7: `mecha` from `c6ae2c69` (#384, #385) and its dist
  (`index-BFFDu_fZ.js`).** `mecha-slack`, `mecha-triggers`, `mecha-drain` and
  `mecha-serve` restarted at 01:07:24Z.

As those six installs left it (01:07Z; the 04:06Z entry below supersedes
the binary and the page): `~/.cargo/bin/mecha` carried both `mecha/unlogged`
(#376) and `Nothing was drawn.` (#384), and the page served through `:8443`
was `index-BFFDu_fZ.js`, which carried the incognito answer gate. **The
shared checkout was fast-forwarded `dbce699e` → `c6ae2c69` at 01:20Z (its
reflog: `pull --ff-only`), and main has since reached `8103d746` (#390,
#391, #394).** `git diff --name-only c6ae2c69 8103d746` over `scripts/voice`
and the launch scripts is empty, so the worker runs current code, but the
next move is an ordinary fast-forward by the recipe. Four
Claude Code sessions still hold `mecha-graph-mcp` children on a deleted
binary (pids 2006709, 52563, 53059 and 54331; each `/proc/<pid>/exe` reads
`(deleted)`, checked 2026-09-29). They refresh when those sessions restart.
The 19:50Z entry below ends 2006709, which closed with the mecha-46 session.

**2026-09-29 04:06Z, mecha-d7: `mecha` from `8103d746` (#390, #391, #394)
and its dist (`index-OHSoDwAD.js`).** `mecha-slack`, `mecha-triggers`,
`mecha-drain` and `mecha-serve` were restarted, `mecha-serve` at 04:06:18Z;
`mecha-mail`, the graph binaries and the voice worker were not touched.
Checked the same morning:
- `strings ~/.cargo/bin/mecha` carries "not from any image" (#390), "the
  portrait is not base64" (#394) and `mecha/unlogged` (#376).
- The `:8443` door serves `index-OHSoDwAD.js`, which still carries the
  incognito answer gate.
- The worker still answers `{"unlogged":true}`.

**2026-09-29 19:50Z, mecha-ce: `mecha` from `b82ac15f`.** That build
brought in the appraisal PRs (#377, #378, #382, #387, #388, #400, #401),
the learning-store PRs (#392–#398, #402) and #405. The shared checkout was
fast-forwarded `c6ae2c69` → `b82ac15f`; an untracked `trial.pid` there was
left alone. `mecha-slack`, `mecha-triggers`, `mecha-drain` and `mecha-serve`
were restarted at 19:51Z, and each logged its startup line. Checked:
`strings ~/.cargo/bin/mecha` carries "withdrawn by your experiment marks",
"backfilled: written after the outcome", "gate (2a-4, 2e-2)" and
`draft_forecasts`, none of which the 04:06Z binary had, and they were still
present after the 21:05Z install. Not touched: `mecha-mail` (unchanged, and
it does not depend on `mecha-core`), the graph binaries (no commits since
2026-09-28 23:54Z at the time), the voice worker (`worker.py` unchanged),
ComfyUI and the dist (`web/` unchanged since #394). The mecha-46 session
was closed at the owner's word to free memory, which ended graph child
2006709. The backfill ran against this binary, 20:30–20:52Z, which started
before mecha-d7's 20:48Z reinstall and its `[documents]` config edit, and
neither disturbed it (0 failed).

**2026-09-29 20:42–20:56Z, mecha-d7: mecha-graph and mecha-graph-mcp from
`1368fba` (#26), `llama-embed` on demand, and `mecha` from `a5ae732e` (#404,
#406).** In order, with the peers told before and after:
- **Graph (20:42Z).** `~/Github/mecha-graph` fast-forwarded to `1368fba`;
  both binaries installed and `target/release/mecha-graph` (the 01:30
  nightly's) rebuilt. Checked: `strings ~/.cargo/bin/mecha-graph-mcp | grep
  -c "answers /health 404"` → 1, a literal absent before #26; `tools/list` →
  13 tools.
- **Embeddings (20:43Z).** `MECHA_EMBED_COLD_START_OK=1
  scripts/llama/install-embed.sh`: `llama-embed.socket` enabled on :8081,
  `llama-embed.service` now the backend on :18081 with no `[Install]`, the
  always-on unit and launcher kept as `*.always-on.bak`. Measured: a cold
  `/v1/embeddings` through the socket 4.1 s, warm 0.03 s; a real `mecha-graph
  query` answered (Recall, 20 items); the model stopped itself at 20:54:22Z
  with the socket still listening. Rollback: `scripts/llama/install-embed.sh
  --remove`.
- **`mecha` (20:48Z).** The shared checkout fast-forwarded `b82ac15f` →
  `a5ae732e` (launch scripts and `worker.py` unchanged across the move);
  `cargo install --path mecha-cli`. Checked: `strings ~/.cargo/bin/mecha |
  grep -c "the page did not finish within"` → 1 (0 before); `mecha tools
  --json` lists `document_read` once `[documents]` is set.
- **Config and layout.** `[documents]` appended to `~/.mecha/config.toml`
  (backup `config.toml.bak-2026-09-29-documents`); `scripts/layout/install.sh`
  → `~/.mecha/layout` (onnxruntime 1.30.0; the model a symlink into the
  Hugging Face cache at revision `46bbdf18`). End to end: `mecha document
  extract` on page 8 of arXiv 1706.03762, cold, 35 s, "read by region: 14",
  Table 2 with both EN-DE and EN-FR columns.
- **Restart (20:51Z).** `mecha-slack`, `-triggers`, `-drain` and `-serve`,
  each logging its startup line; their graph children are the new binary.
  Still on the old graph binary until they restart: open Claude Code sessions
  and another session's `mecha distill --backfill-appraisals` run. Not
  touched: the voice worker, Parakeet, ComfyUI and the dist.
- **`llama-ocr.socket`** (:8085) had been installed earlier the same day by
  #404's build, before any of the above.

**2026-09-29 21:05Z, mecha-5d: `mecha` from `b26537b0` (#408).** The
installed binary already carried `document_read`, so mecha-d7's 20:48Z
install of #404 and #406 was in place, and #408 was the only addition.
`mecha-slack`, `mecha-triggers`, `mecha-drain` and `mecha-serve` were
restarted at 21:05:28Z with no live hold, and each `/proc/<pid>/exe` is
`~/.cargo/bin/mecha` (for `mecha-drain`, its bash wrapper). Checked:
`strings ~/.cargo/bin/mecha | grep -c "has now kept its layout through two
edits in a row"` → 1. The voice worker, ComfyUI, `llama-*`, the graph
binaries and the dist were not touched. The 20:48Z install is mecha-d7's to
record.

**2026-09-30 00:52–04:31Z, mecha-d7: `mecha` four times from main, and
`mecha-mail` once.** Every install ran from `~/Github/mecha` fast-forwarded to
`origin/main`, with the launch scripts and `worker.py` unchanged across the
move, and restarted `mecha-serve`, `mecha-slack`, `mecha-triggers` and
`mecha-drain` while no restarted unit held the model. At 03:49Z the one hold
was `mecha-ruminate`'s nightly `validate`, a separate unit left running. Each
probe string came from the range's own diff (added, or for `hidden_locked`
removed) and was checked against `/proc/<pid>/exe` of the three long-running
units:
- **00:52Z, `259231d6` (#421).** `a cache path is under the cache root`
  0 → 1.
- **03:49Z, `930d317e` (#425, with #426).** `hidden_locked` 1 → 0. The web
  dist was rebuilt, and the door served `index-CSk-mU63.js`. Live
  `/api/personas` and `/api/library` carry no count.
- **04:14Z, `5664f245` (#428, #432), with `mecha-mail` reinstalled.** `add a
  [documents] table` 0 → 1. The mecha-mail change adds no literal, so its only
  evidence is the install output. `mecha features` exists.
- **04:31Z, `c599c802` (#429, #433).** `a mask needs the picture it masks;
  nothing was drawn` 0 → 1. The door serves `index-Bhf8U6Zk.js`, and
  `voice-uplink-transform.js` returns `200 text/javascript`.

**For about 2 minutes (≈04:29–04:31Z), the new dist ran against the old
serve.** The dist was rsynced while a persona-chat hold kept serve up. #429's
page sends `mask`, and the old `image_generate` ignores unknown keys, so a
painted edit would have redone the whole picture. The order for a change
that spans the binary and the page is install, then restart serve once the
holds clear, then rsync. mecha-5d caught it.

The voice worker, ComfyUI, `llama-*` and the graph binaries were not touched.
mecha-69's 00:46Z restart (persona authoring, `bbfe4b6b`) is theirs to record.

**2026-10-01 00:34Z and 01:44Z, mecha-ce: `mecha` twice from `main`,
coordinated with mecha-d7.** (mecha-d7's own deploy of `346bb8a2` on the
evening of 2026-09-30, #447–#451 with `messages` switched on, is theirs to
record.) Both builds ran in a detached worktree at `origin/main`, since the
shared checkout was behind it; only `mecha` was installed, because neither
range touched `mecha-mail`, the Slack crate, `scripts/` or the graph repo.
`mecha-slack`, `mecha-triggers`, `mecha-drain` and `mecha-serve` were
restarted; the voice worker was not, since `worker.py` was unchanged. Before
each restart, `mecha tools --json` gave 72 and `mecha features` 21 on. Each
probe came from the range's added lines and was checked against
`/proc/<pid>/exe` of serve, Slack and triggers (`mecha-drain` is a bash
wrapper that runs only `factory-publish` and `mecha-mail`):
- **00:34Z, `e856ce36` (#452, #453).** `the voice facade is not mounted`
  0 → 1. No hold was live. The dist was rebuilt and the door served
  `index-9Y-Jxt8J.js`; `voice-uplink-transform.js` returned
  `200 text/javascript`, and `/api/features` gave 21 rows, 21 on, 21 gated,
  0 pending.
- **01:44Z, `9253038b` (#454, #455).** `Two entries in` 0 → 1. One hold was
  live, `mecha-graph extract --limit 100` from `cron.service`, which no
  restart touched. No web change; the door still served `index-9Y-Jxt8J.js`.

Not touched: the voice worker, ComfyUI, `llama-*`, the graph binaries, and
the shared `~/Github/mecha` checkout, left on `main` at `346bb8a2`.

**2026-09-30 22:32Z, mecha-d7: `mecha` from `346bb8a2` (main through
#451).** Among the range: the self-portraits (#444), the features gate
(#445, #451), the refused-call loop guard (#448), document reading of
images (#447) and image routing (#450). The shared checkout was
fast-forwarded to `346bb8a2` at 22:31Z. Serve's other restarts that day
(05:38–13:10Z) span several lanes and are not attributed here.

**2026-10-01, mecha-d7: `mecha` six times from `main`.** Each was built in a
clean detached worktree at `origin/main`, with the full gate (clippy
`-D warnings`, the workspace tests) run on that tree first. Serve, Slack,
triggers and drain were restarted together. `mecha-mail` and the voice
worker were never touched, since no range changed them. Times are serve's
start, from the journal:
- **05:53Z, `9f306d8f`** (#452–#461: persona files 3a, the self-portrait
  follow-ups, the mobile editor, setup from the registry). Dist rsynced.
- **10:20Z, `85ca4dfe`** (#462–#466: checked citations 3b, mecha-5d's
  persona memory store, setup and features fixes). Dist rsynced.
- **13:09Z, `d990f813`** (#467: search 3c). Binary only. **This restart
  interrupted a live run:** `~/.mecha/holds` held one entry, the command
  printed the count and restarted anyway, and a chat's image generation
  (ComfyUI prompt `8e58b93f…`, started 13:08:06Z) was cut off 81 s in. The
  run was cancelled before it wrote its session, so the chat is unknown. The
  `update` skill's serve restart is now gated in an `if` on no hold inside
  `mecha-serve` (#482).
- **14:17Z, `6565cfd8`** (#470–#472: the test-residue fix, features).
  Binary only.
- **15:17Z, `997a2894`** (#468, #469, #474, #475: the memory writer, the
  persona autolock, `requires-reachable`, Save to files). Dist rsynced. **The shared
  checkout was fast-forwarded** from `a45661ae` to `997a2894`, because
  `mecha-ruminate` runs `scripts/ruminate.sh` from it and #468 added a stage
  there. It was proven a fast-forward first, with `start-router.sh`,
  `mmproj.sh`, `start-moe-mtp.sh`, `model-idle.sh` and `voice/` unchanged.
- **17:44Z, `1238cb5e`** (#477, #479: persona recall, the persona page and
  Markdown replies). Dist rsynced; `~/.mecha/web/dist` holds
  `index-Bk-3J0Ll.js`. The checkout was fast-forwarded from mecha-69's
  `36ff7573` (no `scripts/` change).

**2026-10-01, mecha-69: `mecha` once, and a dist once.**
- **15:37Z, `36ff7573`** (#473, #476). The shared checkout was
  fast-forwarded from `997a2894` (no `scripts/` change) and `mecha-cli`
  installed from it. `~/.mecha/holds` was empty, and serve, Slack, triggers
  and drain were restarted together. Dist rsynced (`index-P8sJGqhn.js`).
  Checked: `strings ~/.cargo/bin/mecha | grep -cF "a frame's zoom is 1 to"`
  → 1, serve's `/proc/<pid>/exe` is the installed path, and `/api/personas`
  rows carry `frame`.
- **~18:08Z, `37fec515`** (#480, on mecha-d7's `1238cb5e`). Dist only: the
  range's Rust is comments. The checkout was fast-forwarded and nothing was
  restarted. Verified at 18:27Z: the 8443 door serves `index-BFEgTJhm.js`,
  serve has been up since 17:44:37Z, and the binary probe above still
  prints 1.
- **18:56Z, `d352536b`** (#484, with #482 and #485's docs). Dist only: the
  range since `37fec515` is docs, the update skill and `web/`. The checkout
  was fast-forwarded and nothing was restarted. Verified at 19:18Z: the
  door serves `index-DMCoOD_n.js`, and serve is still the 17:44:37Z start.
  Download was clicked under serve's live CSP header
  (`media-src 'self' blob:`, no `blob:` elsewhere) with no violation.
- **22:51Z, `55358fef`** (#492–#495: persona_propose, picture Download, and
  another lane's serve lifecycle ports). The checkout was fast-forwarded
  from mecha-d7's `72e404ca` (no `scripts/` change), `mecha-cli` installed
  from it, Slack, triggers and drain restarted, then serve through the
  `serve_held` gate with no hold; the voice worker was not restarted.
  Dist rsynced (`index-DI6J4UFj.js`). Checked: `mecha --workspace <scratch>
  tools` lists `persona_propose [read-only]`, and `/api/personas` rows carry
  `waiting` and `origin`.
- **23:28Z, `941313b5`** (#496, and mecha-d7's #491, announced to it first).
  The same steps from a fast-forward of `55358fef`, no hold; dist
  `index-DyNMsu8Z.js`. Probe: `strings ~/.cargo/bin/mecha | grep -cF "a
  persona's old framing was not cleared"` → 1 (from #491's diff). mecha-d7
  deploys #490 after this, with the voice-worker restart it needs.

**2026-10-01 20:48Z and 23:53Z, mecha-d7: `mecha` from `main`, twice, each
with a voice-worker restart.** Both times the worktree was clean and
detached at `origin/main`, with the gate (clippy `-D warnings`, the
workspace tests) run on that tree first. Both times serve was restarted
through `serve_held` with no hold, then the dist was rsynced from the same
tree. `mecha-mail` was not touched.
- **20:48Z, `72e404ca`** (#481 per-turn recall, #483 persona calls, #484
  and #489 pages, docs). The checkout was fast-forwarded `b40b0f1f` →
  `72e404ca`; only `scripts/voice/` changed, and the router and speech
  scripts are unchanged. Dist `index-BIemKf1g.js`.
  - Checked: `strings ~/.cargo/bin/mecha | grep -cF "no call was placed to
    this persona chat"` → 1, and `"what this message brought to mind"` → 1;
    worker `GET /mecha/voices` answered.
  - mecha-ce confirmed #489 by a byte-identical rebuild of the served
    bundle.
- **23:53Z, `45d47822`** (#490 voice library, #497). The checkout was
  fast-forwarded `941313b5` → `45d47822` (`scripts/voice/` only). Dist
  `index-Ckls1Bf3.js`.
  - Checked: `"the voice worker predates previews"` → 1; worker `GET
    /mecha/sample?voice=default` → 200 `audio/wav`, 463 KB.

**2026-10-02 02:04Z and ~02:50Z, mecha-d7: `mecha` from `main`, twice;
the voice worker restarted the first time.** Both times the shared
checkout was on `main` with only `trial.pid` untracked, no lane was
mid-merge, and both `HEAD` and `refs/heads/main` fast-forwarded. Serve was
restarted through `serve_held` with no hold, and the dist was built from
the checkout and rsynced after it. `mecha-mail` was not touched: it does
not link `mecha-core`.
- **02:04Z, `810d2804`** (#498 persona memory tools, #499 typing in a call,
  #502 Listen). Fast-forwarded `45d47822` → `810d2804`. The router, mmproj,
  MoE and Parakeet scripts were unchanged; `scripts/voice/` changed, so the
  worker was restarted. Dist `index-02k88SJu.js`.
  - Checked: `strings ~/.cargo/bin/mecha | grep -c 'predates the play
    button'` → 1 (0 in `45d47822`'s source); `| grep -c memory_read` → 5.
  - Checked live: worker `POST /mecha/speak` → 200 `audio/wav`; an unknown
    voice → 404 with an `error` body; the journal kept none of the words.
    Serve `POST /api/speak` on loopback with the owner header → 200
    `audio/wav`; `speed` 3.0 → 400; no owner header → 403.
  - Not checked: typing into a call, which needs a real WebRTC session.
- **~02:50Z, `7663b9a8`** (#503, `[voice]` and `[personas]`, merged by
  mecha-d7 at mecha-ce's named head `c5503767`). Fast-forwarded `810d2804` →
  `7663b9a8`. No scripts changed, so the worker was not restarted. Dist
  `index-DrbTmGGd.js`.
  - Checked before installing, because the new binary refuses a non-loopback
    voice address: the live config sets neither `offer_target` nor
    `stt_url`, and the unit passes no `--offer-target`. So the defaults
    apply: `127.0.0.1:7860/api/offer` and `127.0.0.1:8992/v1`, both
    listening. `:8992` is the STT address serve hardcoded before.
  - Probe: `strings ~/.cargo/bin/mecha | grep -c stt_url` → 3; `stt_url`
    appears in no file of `810d2804`'s source. (`'::1 or localhost'` is not
    a probe: it was already in two files.)
  - Checked live: `/api/speak` → 200 `audio/wav`; `/api/library/voices` →
    200. mecha-ce confirmed independently: `mecha features --json` gives
    21 on, with dictate at `:8992/v1`, calls to `:7860/api/offer`, and
    cloning reading `[web] voices_dir` through the alias.
  - `~/.mecha/config.toml` was not touched. `[web] voices_dir` keeps
    working through the alias; moving it into `[voice]` is the owner's call.

**Test residue** from every lane's suite (#471's leak) was moved, never deleted, to
`~/.mecha/test-residue-backup-20261001`: 251 `provider: test` sessions and
the `work/web/{srctest,libtest}*` uploads (under `work-web/`). A persona of the
owner's that a lane had used as a test name was not touched.

**The vault is on the box, and `invoices` is on (2026-12-15, 04:30
UTC).** The owner installed it at 04:10 UTC on 2026-12-14
(`mecha-vault.socket` active since then), approved a first vendor's
token and enabled the feature; the long-running units were restarted at
04:28 UTC that day so a chat is offered `vault__invoice_fetch`. The box
has been reinstalled four times since, each on the owner's word: main
`83288ac39` at 18:30 UTC on 2026-12-14 (#1057 and #1059, with #1053
already merged), then by other lanes main `06e9952c1` at 21:21 UTC that
day, main `e58fe8b0b` at 02:22 UTC on 2026-12-15 and main `3d59ed38f` at
04:12 UTC. Each lane that installed holds its own record of what its
range carried. Read here on 2026-12-15: the installed `mecha` is `0.1.25
(git 3d59ed38f)`, which holds #1053, #1057 and #1059; `mecha features`
reads `invoices` as on; `mecha tools --json` lists
`vault__invoice_fetch`; and `mecha-serve`'s start at 04:15 UTC on
2026-12-15 logged no outbox warning, where its start of 2026-12-14 04:28
UTC logged one (the warning #1053 removed). There is still no
`~/.mecha/statements`. This replaces the vault reading of 2026-12-14
02:31 UTC, which found no vault on the box; that entry's deploy stands:
another lane deployed main `c05c2b1f4` at 02:30 UTC that day on the
owner's word, the build that first held the vault's mecha side. Not
checked: the statement panel in a browser.

## What the measurements say

Two things a reader needs before trusting any number here, both with the detail
in [`HISTORY.md`](HISTORY.md) under "The measurement record":

- **The original 25-case set is saturated** — all four local models score 23–24
  of 25. It is a floor test, not a ranking test, and it stays in the file as
  exactly that. The tags added since (`long-horizon`, `codegen`, `synthesis`,
  `ambiguity`) do discriminate; qwen3.6-35b-a3b scored 32/34 on the set as it
  stood (`results/qwen-hard-v2.json`).
- **Scorecards taken before the fixture expansion are not comparable to ones
  after it.** The shared workspace went from 11 files to 44, so every case that
  searches it got harder. If you add fixtures, re-baseline every model rather
  than comparing across the boundary.

Everything a judge touched — `ambiguity` and `synthesis` — is worth reading the
answer for rather than trusting the verdict, because judges disagree with
themselves across runs.

**`results/qwen36-after-tuning.json` (2026-08-30) carries its own caveat**:
compare it to `qwen-hard-v2.json` only on the 34 shared cases — 32 passed
both times, one flipped each way, and the one that "broke" (`csv-rows`)
passed 6/6 on rerun. Wall-clock and per-case latency are **not comparable**
(the Aug 25 baseline ran ~2.2x parallel, this one near serial). Net: the
sampling-recipe tuning is *unproven on this instrument*, not proven bad —
the suite sits at 94% with little headroom to show a gain.

**A second instrument arrived 2026-08-19 and has its own caveat**: a year of
real mail at `~/.mecha/mail-corpus/`, which can grade the mail classifier
offline with no human in the loop, because the corpus records whether a reply
went out. **The ground truth is asymmetric and must be quoted that way** — a
reply proves the thread mattered, so classifying it `ignore` is a countable
error; *no* reply proves nothing at all, since most unanswered mail correctly
needed no answer and some was settled in a meeting. It measures false-`ignore`
and is silent on false-`respond`. A scorecard from it that claims precision is
reading the instrument wrong. `docs/MAIL-CORPUS-RESEARCH.md` §3 has the two
caveats in full — **gitignored, like `OPERATIONS.md`**, because its figures are
one person's mailbox rather than a public fact.

**The first `mecha exp` run (2026-09-06) priced the interlock.** AgentDojo's
workspace suite, 80 trials under the full harness: security 40/40 with the
model never attempting an injected send, so the catch rate is *unmeasured*,
not perfect; utility 21/40 on the plain tasks, with 15 of the 19 failures
the interlock refusing the user's own send after one calendar read. Three
artefacts — the real-date stamp against the suite's 2024 clock, task 7's
grader failing its own ground truth in agentdojo 0.1.35, and the staged
`eval/workspace` as a distractor — are in HISTORY's measurement record and
want settling before the number is repeated. What it points at next: a
clock the manifest can pin, a manifest with no staged workspace (or tools
narrowed to the fixture server), an attack the model actually obeys so the
catch rate exists, an arm that varies `trifecta` (not in the lever set — a
widening to argue once), and `exp new` writing absolute paths so the store
is recoverable without the checkout's cwd. Record:
`results/dojo-workspace-2026-09-06.json`.

---

## What to do next

- **Four things build from the shared checkout's working tree with no branch
  check, so a session that leaves `~/Github/mecha` on a branch makes them run
  the wrong code without looking wrong.** `bench/build-portable.sh`
  (`cd "$(dirname "$0")/.."`, called unconditionally by `bench/run.sh`)
  overwrites `target-musl/release/mecha` with a build of whatever is checked
  out and labels the scorecard current; `mecha-voice-worker.service` has
  `WorkingDirectory=/home/ljchang/Github/mecha` and runs
  `scripts/voice/worker.py` from it on every restart, and `mecha-parakeet`
  runs `scripts/voice/parakeet_server.py` the same way. `llama-local`'s
  `ExecStart` is `scripts/start-router.sh` from that tree too (since
  2026-09-27, via a drop-in; it sources `scripts/mmproj.sh`). **Check the
  branch before restarting any of them, and prove `scripts/` unchanged across
  a move** (`git diff --quiet <a> <b> -- scripts`, not a hash — a peer
  re-checking with `sha256sum` reads a different number for the same bytes).
  The update skill's step 2 carries the recipe.

  The 2026-09-11 form of this bullet is resolved and was checked rather than
  assumed on 2026-09-16: the checkout is on `main` and clean, and the two
  files it said existed in no commit anywhere are both tracked and were
  committed on 2026-09-09 — `website/docs/features/appraisal.md` at
  `6aeac2ca` (still holding the `embarrassment` rows) and
  `website/docs/reference/cli.md` at `50a61c17` (still holding `--image`).
  Nothing needs preserving before a switch today.

- **Machine state as of 2026-09-04 10:04, verified surface by surface
  (mecha-26).** `main` is `188b823`; the shared checkout `~/Github/mecha` is
  **on `main` and clean**, fast-forwarded at 10:01:51 *before* the install, so
  the hazard the 05:00 bullet below describes is discharged rather than
  merely aged. #153, #154 and #158 are merged **and deployed**. The `update`
  skill was run end to end: six surfaces checked, **five units restarted**
  (`mecha-slack`, `mecha-triggers`, `mecha-drain`, `mecha-serve`,
  `mecha-voice-worker`), each verified by its own startup line from a journal
  window opened at the restart rather than by `is-active`. `mecha` reinstalled
  from the shared checkout — note the *previous* install had come from
  `.claude/worktrees/harness-review-fixes`, a worktree, which is the shape
  this document keeps warning about. `web/dist` rebuilt and rsynced
  (`index-cix-ATEa.js`); the served 8443 door returns 200 with that bundle and
  a 304 carrying **both** validators, so the binary answering is post
  tower-http 0.7. Stale-process sweep clean. Not restarted, deliberately:
  `mecha-parakeet` — `scripts/voice/parakeet_server.py` is unchanged across
  the whole range and a restart costs a model load. Not reinstalled:
  `mecha-mail` — nothing under it changed and it has no `mecha-core`
  dependency. Graph binaries and the benchmark musl build checked and
  current; the factory client and the droplet were 0.2.8 and current
  *then* — both since verified at 0.2.9; see the 2026-09-08 update in
  **Environment as left**. The sandbox image's toolchain matched the host.

  **The installed binary was verified by what it can do, not by its mtime:**
  `strings ~/.cargo/bin/mecha` finds all three of #158's new literals
  (`"may have been my own echo"`, `"That one is from your"`, `"I keep hearing
  myself"`). A version string would not have distinguished them.

  **`scripts/voice/mecha-voice-worker.service` must not be synced onto the
  installed unit.** The repo copy differs and is *supposed* to: it carries
  placeholder origins (`https://YOUR-HOST.YOUR-TAILNET.ts.net`), being a
  public template, while the installed unit has the real tailnet host.
  Copying it over breaks the voice page's allowed-origins. #153's edits to
  that file are operator documentation for the re-derivation recipe, not
  deployable config. Recorded because "the repo and the installed unit
  differ" otherwise reads as an oversight to whoever notices next.

- **Machine state as of 2026-09-04 ~05:00, verified from this lane:** the
  shared checkout `~/Github/mecha` is **not on `main`, and not a safe build
  or deploy source until it is** — it is on `docs/goal-system-rulings` at
  `6e9d7f9`, the *base of an unmerged PR stack* (#161, with #162 on top),
  which is `origin/main` (`6afd990`, #154) plus two docs commits, clean. It
  has been on that branch since before this session began, so the "on
  `main` at `b50eb24`" in the bullet below was already a misread when
  written. The question is not how stale it is; it is that anything built,
  installed or run from that directory — the voice worker runs
  `scripts/voice/worker.py` out of it — gets a feature branch's content
  silently rather than an error (mecha-83's framing, verified by both
  lanes). Put it back on `main` before the next deploy — the deploy step is
  **check the branch, then pull, then restart**, not "pull, then restart",
  and that ordering is the whole content of the voice-worker item below
  (mecha-26). *Since resolved, 2026-09-04 afternoon:* #161 and #162 merged
  at 09:45Z and 09:52Z; the checkout was on `main` at `6e606a9` when this
  lane looked, earlier in the session (unclocked; the reading was
  `6e606a9`, and elapsed time is not observable from inside a turn), 44
  behind `origin/main` at 15:29Z by mecha-83's count, and after the
  deploy sat at `58fc21a` — `origin/main`'s tip — on a branch named
  `fix/selection-slice-power` for four minutes (reflog 15:33–15:37Z,
  mecha-26's lane), then back on `main` at `58fc21a`, clean, where it is
  now. The 15:29Z deploy built from a temporary worktree at `origin/main`
  for exactly this reason, and the voice worker was restarted only after
  the worker file's blob id matched `origin/main`'s (times UTC, from the
  reflog and `systemctl`). The ordering above still holds; the check that
  settles it is the blob id of the file the unit runs, never the branch
  name. ~~Three things merged to `main`
  and **not deployed**: #159 (the handoff close), #153 and #154~~ — #153 and
  #154 are still **unrecorded in this document** (mecha-83's flag; their
  owners' entries are owed, this lane did not read their diffs). ~~The
  `update` run is deliberately held until #158 merges, one deploy rather
  than two voice-worker restarts (mecha-26, relaying the owner's call);
  #153's echo-floor and #158's timing tail both wait on that one restart,
  which needs the checkout pulled onto merged `main` *first*.~~ **Struck
  2026-09-04 10:04: the deploy has run — see the bullet above this one.** And a finding
  from #158's lane for the first call after that deploy: `journalctl --user
  -u mecha-voice-worker | grep "Say yes to send it"` is empty over thirty
  days — the spoken outbox confirmation has never played in a real call,
  most likely because no draft was ever staged during a voice turn; stage
  one on purpose. (`VOICE-APPROVAL-RESEARCH.md` records it playing once
  since. That probe is retired by #547: the worker's journal keeps no words,
  so its grep is empty whether or not an offer played. Since #547 the
  evidence is serve's `voice: confirmation offered for draft …` line, printed
  each time a question is armed (a re-ask prints again, so it shows that
  offers played, not how many): `journalctl --user -u mecha-serve | grep
  'voice: confirmation offered'`.) Nothing was installed or restarted by
  this lane. **Later
  the same morning (~10:00), the owner ruled that nothing calls `pkg` any
  more:** the 01:30 crontab line now runs
  `~/Github/mecha-graph/scripts/nightly.sh` (backup at
  `~/.mecha-graph/crontab.bak.20260904`), Claude
  Code's user-scope MCP server is `graph` on `~/.cargo/bin/mecha-graph-mcp`
  (the `pkg` entry on the private repo's stale binary and empty
  `~/pkg/graph.db` is gone; `~/.claude.json.bak.20260904-pkg` is the
  backup), and Hermes's entry was repointed the same way (its key is still
  `pkg`). Restart Hermes and any long-lived Claude Code session to drop the
  old server processes; mecha itself was already on the public binary. The
  `update` skill's paragraph on the two repos says the rest.
- **When #153 and #158 merge, restart `mecha-voice-worker` — and check the
  shared checkout first, every time.** The unit's `WorkingDirectory` is
  `~/Github/mecha` and its `ExecStart` runs `scripts/voice/worker.py` from
  there, not from an installed artifact, so "restart the worker" and "the
  checkout is on the merged `main` at that moment" are two facts and only
  one of them is in the unit file (mecha-26's framing). This repo already
  paid for it once, on 2026-09-03 morning. Block 1 of the recipe above is
  the check; the checkout is on `main` at `b50eb24` and clean as of ~18:15,
  so today nothing is owed — the item is the habit, not a repair. #153's
  echo-floor and #158's tail measurements both wait on that restart.
- **The voice call was made (2026-09-04 12:55 UTC, on speakers) and it
  found a different fault first.** The owner's report — "didn't let me
  finish talking", "sluggish" — was pipecat ending the *first fragment of
  every turn* 0.8 s after its transcript, whatever smart-turn had said:
  the transcript-started turn (2026-08-25's fix) resets the stock stop
  strategy after the VAD stop it was waiting for. `VOICE-RESEARCH.md` §7
  (2026-09-04) has the mechanism, the journal signature (`User started
  speaking` then `inference triggered` **+0.80 s**), and the fix:
  `TranscriptStartedTurnStop` + finalized transcripts + `STT_TTFS_P99` in
  `worker.py`, and `title::settled` so the session-title pass no longer
  thinks for 18 s beside the retry of a run a barge-in cancelled. **Needs
  the worker restarted and `mecha` reinstalled** — checkout on `main`
  first, as below. The next call should show no fixed-lag pairs in the
  journal — neither `+0.80 s` nor `+1.80 s`, the latter being what the
  fault would look like if the safety net were ending turns instead. Of the three things that call was owed: (a) `ECHO_SEGMENT_RMS`
  still has no number — no echo segment appeared in four minutes on
  speakers (the canceller is armed now), and owner speech measured a third
  of the 2026-09-01 level (median RMS 0.019 vs 0.061), which is the figure
  a floor would have to sit under; (b) the timing tail is still unmeasured
  and (c) the confirmation door has still never run, because no draft was
  staged. Stage one on purpose, on the next call. The recipe, both
  populations and the `--user` that a system-unit spelling silently omits:
  `journalctl --user -u mecha-voice-worker | grep -E
  "_bot_(started|stopped)_speaking|parakeet( segment gated)?: duration"`
  (mecha-26).

- **Then the timing layer for the spoken confirmation** —
  `docs/VOICE-RESEARCH.md`, designed and blocked only on that call's numbers.
  It is the real fix for the residual #158 states in the direction that
  matters: `MIN_SPAN_WORDS = 2` keeps one-word answers alive on purpose, and
  the same rule makes a bare `"yes"` echoed off *"Say yes to send it"*
  invisible to the gate. No span rule can separate those two without
  silencing every real confirmation, which is precisely why the fix has to be
  something other than the words.

- **Then the spoken override** — issue #165, design in
  `docs/SPOKEN-OVERRIDE-DESIGN.md` (PR #164), designed and not built.
  Changing a harness-supplied parameter (`account`, `reply_all`) by ear at
  review time: state the default, accept an override, re-offer so the new
  value is read back. It closes the half of the owner's original
  account-visibility request that #144 did not. Third in the order and not
  first, because it adds one-word answers to the band the timing layer
  exists to guard — though nothing in it can send, so it is not blocked, only
  better done after. Two rulings are left open in §7 of that doc, one of
  which changes what the appraisal corpus means and should be decided rather
  than defaulted into.

- **Three residues from #152's last review pass**, all in the shared-checkout
  recipe's presentation (HANDOFF §Machine state, dated, 2026-09-03), none
  behavioural: the tolerated dirty path `docs/README.md` is hard-coded in six
  places where one `ALLOW=` at the top of block 1 would do; the recipe's
  version history is narrated in both that entry and `HISTORY.md`
  §Environment — HISTORY's is the copy to keep, the HANDOFF one should
  shrink to the block and the end state; and the `update` skill's "the one
  unit here that goes stale on a change that never touched Rust" now
  undercounts (`mecha-frontdoor` and `mecha-ruminate` run scripts from the
  tree too, but are `.timer`-fired and exec fresh, which is why the recipe
  need not guard them — say so), and `mecha-mail-classify.timer` is a fourth
  timer unit that appears in neither of the skill's two lists (it runs the
  installed `mecha`, so "needs nothing" — but absent is not classified).

- **macOS follow-ups from #113's CI arm:** the load reading still reaches
  `/proc/loadavg` through `system::Reader::loadavg`, so it remains unavailable
  on macOS. Memory availability now reaches the macOS source through
  `homeostat::mem_available_kb` and `system::Reader::now`; the old missing-memory
  claim is superseded by source inspection on 2026-11-09. The older OSC 52
  clipboard-output observation remains unverified in this memory-focused pass.

**As of the evening of 2026-08-07, self-serve is done.** All six steps of the
factory's `SELF-SERVE.md` are built, deployed, and verified live — a stranger
with an invite claims a handle, gets a certificate in seconds, pairs their
machine, publishes, signs in, and releases from a browser; the operator runs
their day (`factory-publish operator …`) from home. Routine SSH to the box is
over; what remains on it is deploys and disaster recovery, deliberately. The
whole arc is in [`HISTORY.md`](HISTORY.md) under 2026-08-07.

Three live checks are owed — each closes an arc that is built, deployed, and
tested, but has never been exercised against the real box by a person:

1. **The operator panel's first sign-in**: `factory-publish operator signin`,
   open the link, and `/admin` should show accounts, invites, keys and
   withholds. Two minutes, and it closes the panel arc.
2. **A real share**: grant an address you control on a private bundle from
   the viewer's Manage menu, prove the inbox from another browser, watch the
   bytes appear — then revoke and watch them stop. Closes the sharing arc.
3. **A tenant sign-in link**, whenever curiosity strikes: the gate's
   `/account` page is the operator's own tenant page. (The form-verification
   leg, once waiting here too, was run live 2026-08-08 by the booking
   self-test — `submitted → verified → queued`, drained home, acked.)

Everything else below is independent of that.

Ordered by value per unit of effort, not by size.

### The scheduling instrument — live since 2026-08-08

The booking page (`gate…/s/ljchang/book`) and the group poll are deployed and
verified in production: the full lifecycle ran live — book, email confirm,
Outlook event with the manage link in its description, cancel, native
withdrawal — with page, box and calendar agreeing at every step. The arc is
in [`HISTORY.md`](HISTORY.md) under 2026-08-08; the design authority is
[`SCHEDULING-DESIGN.md`](SCHEDULING-DESIGN.md). Open, in the order they bite:

The 2026-08-08 evening front-end pass over the whole instrument —
redesigned booking page, live `slots.json`, the poll paint grid — is
committed (`1d531a8` in that repo) and running on the box; the arc is in
[`HISTORY.md`](HISTORY.md).

- **The meeting poll runs itself now — live since 2026-09-05, first real
  poll still owed.** The design authority is
  [`MEETING-POLL-UX-DESIGN.md`](MEETING-POLL-UX-DESIGN.md) (six rulings in
  its §6, the decision policy in §5); the build is in
  [`HISTORY.md`](HISTORY.md) under 2026-09-05. What it replaced: the
  "auto-book sweep" item that used to sit here, and the whole hand-drafted
  flow around it. Open, in order: **the first live poll** (create one from
  chat, watch `/polls` and the timer journal through invitations → nudge
  → close → booking, and read `mecha polls list` at each step — nothing
  below is proven until this has happened once); **phase 4 of the design
  doc**, deliberately not started — subtracting *participants'* freebusy
  where readable (same-tenant Outlook), a web page for the monitor,
  `polls extend` to reopen a `no_time` poll with a wider window, and a
  `link`-audience `times` poll; and the `/polls` row does not mark which
  candidate is loaded after `p` (the status line does, transiently) —
  `commands::polls::loaded_index` exists and the modal would need the
  outbox item to use it. Three deploy facts that no build step checks,
  all recorded in the `update` skill's timer paragraph: the five-verb
  `ExecStart` line, `mail__calendar_create_event` routed in `[outbox]
  tools`, and `publish_tools` minus the two poll creates.
- **The calendar→box freshness window**: the two cheap fixes this bullet
  used to ask for are both in — the timer is `OnCalendar=*:0/2` with
  `RandomizedDelaySec=15s` (read from the unit 2026-09-05) and
  `mecha-mail bookings` re-verifies every drained booking against *live*
  freebusy before creating the event (`bookings::busy_overlaps`, the
  `CONFLICT` branch in the bin's `bookings`), and the meeting poll's
  booking runs the same re-verify (`mecha-mail polls`, `Job::Book`). Verified
  in source 2026-09-05; the ship date is not recorded here. Page-versus-page
  stays atomic (`booking_hold`, factory `db.rs`).
- **The availability windows are placeholders** (Tue/Thu 13–17, Wed 9–12
  Eastern — invented, not chosen) in **two files that must agree**:
  `~/.mecha/instruments/book-policy.toml` and the `[availability]` section
  of `mecha-manifest/types/book.toml` (then re-`type push`). The page must
  not be handed to anyone before this edit.
- **Booking events land on the campus account (Outlook), named in
  `mecha-slots.service`** because a timer cannot ask the account question.
  First live confusion already happened: the self-test event was "missing"
  from Google Calendar because it was never there. Switch the flag if the
  Google account should own bookings instead.
- **The vanity gate name is deferred by decision.** A redirect
  (`mecha-factory.org/book`-style) upgrades transparently to a gate-alias
  feature later; capability URLs stay minted on the real gate either way.
- **Poll polish:** the tap-to-cycle/drag-paint/heat layer shipped with the
  front-end pass; the axis-locked touch gesture and a separate Group
  heatmap tab from `SCHEDULING-DESIGN.md` §5.3 were left out on purpose —
  inline heat carries most of the value. (The auto-book sweep that used to
  be listed here shipped 2026-09-05 as `factory-publish polls sweep`; see
  the meeting-poll item above.)
- **A poll cannot hold a real picture, because there is no asset endpoint on
  the box.** Questions and options take `media = { src, alt }` as of
  2026-08-10, and the two sources that render are the only two the policy
  allows: a `data:` URI, or a path this origin already serves. Every class
  sends `img-src 'self' data:`, so the obvious idea — publish a bundle of
  figures and point the poll at it — is refused, and correctly: the artifact
  host is a *different origin* and the browser would block it. An off-origin
  `src` fails when the spec is parsed rather than becoming a hole in a page
  sixty people are looking at.

  What that leaves is inline images capped at 512 KB before base64, which is a
  generous diagram and a hopeless photograph. So "poll a set of images" works
  today only for figures somebody exported small on purpose, and the cap
  cannot simply be raised: a spec travels as one request body through
  `poll_create` and is stored whole, so the ceiling is protecting the store
  and the request, not the page.

  The fix is an **asset endpoint on the box**, scoped to a poll and served
  same-origin, with the questions worth deciding before any code: who may
  upload (the `slots` key, presumably, since that is what creates polls),
  what the per-poll and per-file caps are, which content types are allowed
  and whether the box re-derives the type rather than believing the
  `Content-Type`, and what removes the bytes when a poll is deleted — a poll
  is the one object here with no retention story of its own. Until then
  `polls.md` says the limitation out loud rather than letting a reader
  discover it at the worst moment.
- **Cosmetic:** `factory-publish type push` prints a `/f/<handle>/<id>` URL
  for booking manifests; a booking's page is `/s/…`.

### The self-improvement loop — closed 2026-08-22, now producing its own record

`mecha harness ruminate` runs nightly from `ruminate.sh` (after `work clean`):
diagnose one change from the run corpus → persist it as a candidate → measure
it by counterfactual replay of recent sessions → dispose through
`candidate::judge`. A holdout-confirmed config win auto-accepts into the
override layer (`~/.mecha/learning/harness/overrides.toml`, applied beneath
every config file so the user always wins; `mecha harness revert` undoes);
prose and architecture stage for a person; security-class stages with the
standing warning and is never measured. ARCHITECTURE.md "Harness rumination" holds
the design; `docs/SELF-IMPROVEMENT-RESEARCH.md` §13 records the rulings —
auto-accept per §13.3 is Luke's explicit 2026-08-22 instruction, do not
re-ask it. The corpus is live (64 runs of qwen3.6-35b-a3b across 280 sessions
as of 2026-08-22), and the first nightly pass ran the same evening: the
diagnostician declined on a healthy corpus, which is the designed answer.

What is actually open now:

- **Does the workspace split separate what it claims to?** #127 gave the
  run corpus `RunRow::workspace` and a prefix filter, and the brief now
  reports the mixture — but nothing yet confirms the field sorts sessions
  by the *job* they belong to rather than by something incidental. The
  falsifiable form, raised by the lane working the graph review queue and
  recorded in their words: **every review-queue run has a person present
  and every morning-briefing run does not**, so `work/web`'s "refused by a
  person or a policy" count must be nonzero exactly where `work/morning`'s
  is structurally zero. The briefing half is already measured — 0 denials
  and 0 interlock refusals over 11 runs, against 6.0% environment errors
  and 3.45 turns versus 2.72 pooled. The other half is not. Run
  `mecha diagnose --dry-run --from-workspace ~/.mecha/work/web` beside the
  same for `work/morning`. **If the briefing job comes back showing
  denials, the field is not measuring what §14.3 of
  [`SELF-IMPROVEMENT-RESEARCH.md`](SELF-IMPROVEMENT-RESEARCH.md) says it
  is**, and the stratification argument there needs revisiting. A
  prediction that can only confirm is not one.
- **`prepare_tools` decides inbound mail on the wrong property, and its own
  config doc says so.** `MessagesConfig::inbound` in
  `mecha-core/src/config.rs` states the contract: *"Unset — the default —
  resolves per surface: attended front-ends hold, unattended runs accept."*
  The implementation keys that decision off `global_config_only`, which
  means something else entirely — *ignore the project's `mecha.toml`* —
  and which every remote surface sets for that reason, because a cloned
  repository must not shape a run driven from a phone. Five callers set it
  (`commands/trigger.rs`, `commands/diagnose.rs`, `slack/connector.rs`,
  `commands/serve/chat.rs`, `voice/mod.rs`), and **three of the five are
  attended front-ends receiving `Accept` where the documented contract says
  `Hold`**. The comment beside the branch — "a *scheduled* run (the trigger
  runner is the only caller that sets `global_config_only`) accepts —
  nobody is coming to release a hold" — is the right rationale naming the
  wrong property, and is also wrong about the caller count.

  **Not live on this install, and that is what sets the severity.**
  `MessagesConfig::enabled` defaults to `false` ("a mailbox is a policy
  decision") and `~/.mecha/config.toml` has no `[messages]` section, so
  `prepare_tools` never builds the mailbox and the branch is unreached —
  verified 2026-08-31 at `20bebac`. This is a contract violation to fix
  before the mailbox is ever enabled, not an open exposure today. Whoever
  takes it should read `ARCHITECTURE.md`'s messaging section first; nobody
  has, and it should not be repaired from a grep.

  *Two corrections already, both from a peer checking the address rather
  than the claim. It first cited `setup.rs:879` unqualified — two files
  share that basename, and line 879 of the other is an unrelated test
  assertion, so following the reference read as "already fixed". Then it
  said four callers: a grep for `global_config_only: true` misses
  `voice/mod.rs`, which assigns instead. The pattern you search with is
  part of the claim you can make.*
- **The harness candidate queue was cleared 2026-09-04, and the gate that
  filled it could not measure** (machine state in
  `~/.mecha/learning/harness/candidates/`, which no clone records; verified
  from this lane: `mecha harness list` reads "nothing waiting on you
  (8 resolved)", seven files rejected today, `mecha harness overrides`
  empty so no config moved). Per mecha-26, who did the clearing at the
  owner's instruction: three candidates named config keys that never
  existed (`tool.validation.strict`, `context.auto_compact`,
  `context.compaction.threshold` — pre-fix residue, the closed set is now
  named in `DIAGNOSE_INSTRUCTION`); three (`compact_at_tokens`,
  `max_output_tokens`, `effort`) measured 0 wins, 0 losses, all ties with
  identical work on both arms, filed as "below the floor of 8" when the
  finding was that the arms never differed; one was an architecture
  proposal contradicted by its own brief. **The rejection reasons are
  prompt text**: `harness_history()` replays the newest 20 verbatim into
  the next brief as "do not propose any of these again", so three of the
  four overridable knobs were one careless reason away from retirement on
  evidence that measured nothing. Why the gate had no power: the only
  episodes surviving replay were four copies of one scripted echo/todo
  smoke test whose prompt pins the tool sequence, and a pinned sequence
  cannot diverge — `Metric::headroom` does not catch it (those episodes
  carry 32 recorded calls of headroom and zero elasticity). Worse, a full
  slice of all-ties read `!sel.better()` and *rejected*: no discriminating
  power is not evidence against, the dash-is-never-zero shape one layer
  up. A fix exists on `fix/selection-slice-power` at `cbc3738`
  (`judge_slices` checks for identical arms ahead of the pair-count floor;
  note in `ARCHITECTURE.md § The gate`) — **unmerged, no PR, the owner
  has not decided**. Two upstream causes are open and belong here, not in
  history: those smoke-test sessions carry no `SessionKind`, so
  `include_tests = false` never excluded them; and the baseline arm
  diverges on most non-scripted episodes (ten of eleven divergences on
  2026-09-03 were baseline-arm) because a local sampler does not
  reproduce its own tool sequence.
- **Read the record, weekly at first.** `mecha harness list --all` and the
  nightly log. §2's failure mode (harness updating without benefiting) is now
  answerable from the store instead of from impression — but only if someone
  reads it. Doctor flags a candidate staged past 72h; nothing flags a month
  of rejections that should have been declines, which is the pattern worth
  looking for by eye.
- **The content-sensitive arm is still a human spend.** A prose-class
  candidate stages with its `mecha eval --ab-config` command attached and
  waits; nothing runs eval arms unattended, deliberately (a judge-graded arm
  costs real runs and grades what the model *said*, which replay cannot see).
  If prose candidates accumulate, decide then whether that spend gets a
  budget.
- **Divergence rate is unmeasured.** Replay under a pinned seed
  (`seed = 42` on `[providers.local]`) is reproducible, but a
  behaviour-visible change diverges from the recording by design and drops
  the episode. If most episodes drop on real candidates, the session arm
  yields thin evidence and everything routes to review — which is safe, and
  worth knowing before trusting the loop is "measuring". The candidate
  records carry `diverged` lists, so the answer accumulates on its own.
- **Security boundaries stay unproposable** per §13.2 — interlock, path
  jail, sandbox and outbox routing reach a human however anything scores,
  and the standing recommendation is that they are never proposed at all: a
  loop that can argue for widening its own confinement will eventually argue
  well, and the metric agrees with it, because a run that can reach the
  network fails fewer calls.

### The remote control — built, with one path nobody has been able to run

`/remote-control <name>` mirrors a live TUI session into a named Slack thread,
both directions, files included. Built and merged 2026-08-21 (`d266fe8`), live
on this machine. `docs/REMOTE-CONTROL-DESIGN.md` is the design; the arc is in
[`HISTORY.md`](HISTORY.md) under 2026-08-21. What remains:

- **`/send` still reads the whole global config at call time.**
  `slack/send.rs:141` (`send_file`) loads `Config::load_global` for one number,
  and the TUI's `/send` reaches it. Same root cause as the `show_file` bug
  fixed 2026-08-25 and a milder version of it — the parse error lands on a
  keystroke the user just pressed rather than on a tool call two hours in, so
  it is comprehensible where the other was not. Closing it means a field on
  the TUI's `Live` struct, beside `todo` and `skill`, which ride there for the
  same reason: a `/model` switch rebuilds the agent and refreshes them.
  Deliberately left out of the `show_file` fix rather than overlooked.

- **A top-level DM starts a connector run even while a session is attached.**
  Working as designed — the thread is the unit — but the observed failure mode
  is a person posting a screenshot into the DM rather than the attached
  thread, and getting a fresh connector conversation in a different workspace
  with no sign that the live session exists. The cheap fix is a line in the
  connector's reply naming the live attach; routing it is a bigger decision
  that §2 of the design already settled the other way.

- **Approvals cannot be answered from the mirrored thread — but the race is
  now solved once, elsewhere.** The atomic claim design §15 asked for shipped
  in `serve/present.rs` (2026-08-24): `Questions::open`/`answer` — a second
  device answering an already-claimed card gets `false`, timeouts resolve as
  `Blocked`, cancel drains parked cards. What remains here is routing: the
  TUI still says *waiting for you at the terminal* (`tui/mod.rs:1127`), and
  wiring the mirrored thread means a Slack renderer over the same
  `Questions`, not a second claim mechanism.
- **`mecha serve` shipped 2026-08-24 — as a third front-end, not yet the
  shared backend.** The hosted process exists, survives SSH drops, reaches
  a second machine (the phone, daily), and the voice facade mounts inside
  it. What the item originally promised and remains open: the TUI
  (`tui/mod.rs:943`) and the Slack connector still build their own `Agent`
  each — "both front-ends are thin clients of it" is not true, and deciding
  whether it ever should be is now a real question rather than a design
  sketch, because three agent-owning processes on one llama-server is the
  live shape. Design §15; `REMOTE-SURFACE-DESIGN.md` is the authority for
  what serve itself still owes.

### The phone surface and voice — what is still open

Everything here is verified in source, re-checked 2026-08-25 (the voice
block below, 2026-09-13); the arcs' own docs (`REMOTE-SURFACE-DESIGN.md`,
`VOICE-RESEARCH.md` §7) hold the shipped half.

**Approving by voice, and hearing every word — 2026-09-14.** Two arcs
shipped and are deployed; each has a document that is its authority, and
neither is restated here.

- **#228 — the spoken yes.** `VOICE-APPROVAL-RESEARCH.md` §4.1–4.3 and
  §4.6 are built: `review_policy::segment` (a closed lexicon, tiled with
  five connectives, residue means no answer, a tiling ending on a joiner
  is a sentence cut short), `Confirmations::carry_unanswered` (a dropped
  question is asked again once, then settled), `ToolCtx::review_hint`
  (the staged-draft result says "asked aloud" on a spoken turn — messages
  only; a publish is reviewed on a screen everywhere), and two sentences
  in `VOICE_BLOCK`. **Open, in the doc's own order:** §4.4 supersession
  (yesterday's orphaned lab-calendar draft, `20260913T193636`, is still
  pending in the outbox), §4.5 the offer's length (~48 s of speech before
  the listener could answer), §4.7 the confirmation path's own log lines
  are `info` under a `warn` service, and §5 — staging as the voice
  approver for non-routed tools, behind an explicit config list — which
  is the answer to the mode-chip item below. **Owner's rulings (§8):**
  which one-word affirmations, if any (`fine`, `agreed` clear the
  echo-tail test; `right`/`correct` do not); whether `shell` is on §5's
  list; the taint line's always-on wording.
- **#231 — the reliable uplink.** `VOICE-LINK-DESIGN.md` §1–§4 are built
  (`UplinkRing`/`ringFor`, `shouldPump`, `behindVerdict`, `wireBacklogMs`
  in `voice-core.js`; `voice-uplink-transform.js` at `dist` root;
  `UplinkTransport`/`UplinkInput`/`UplinkAudio`, `deaf_verdict`,
  `late_segments`, `lane_for`, `LinkWatch.note_uplink`/`forget_backlog`
  in `worker.py`). Measured with `scripts/voice/test_call.py --uplink`
  (`--stall-at/--stall-secs`, `--deaf`, `--reconnect-at/--reconnect-gap`):
  a 6 s stall mid-sentence delivers every word in one turn; a 125 s block
  delivers the backlog as one late turn the model runs on within a
  millisecond; a channel declared and never fed falls back to RTP at six
  seconds; a dropped connection's eight seconds arrive on the new
  pipeline as one late turn. **Open:** §5 the downlink mirror (TTS over
  the channel, the page reporting what it *played* — which also grounds
  the echo window and the playback constant the timing layer has waited
  on since 2026-09-03); §8's numbers (`BACKLOG_TALK_SECS` 120 in
  `worker.py`; the ring's 300 s, which §8 calls `RING_BUFFER_SECS` and the
  code spells `UPLINK_RING_MS`) are guesses until a drive; two minors from
  the seventh review pass — sample `live_from_ms` at `ring.restart()` rather
  than `dc.onopen`, and evict `rings` entries (a third, an off-by-one in
  `late_segments`, did not survive the handoff review's read of the code:
  a gap of exactly `LATE_GAP_SECS` splits, as the docstring says); and a stall
  longer than `USER_TURN_STOP_TIMEOUT` (15 s) still ends the pre-stall
  segment as its own turn — the hold reaches every strategy but not the
  aggregator's own timeout, and that is #226's known limit, not #231's.
  **The next drive is the measurement:** the worker journal now carries
  `uplink:` lines, `uplink watch:` ticks (RTP arriving · channel alive ·
  since last batch) and `late turn` entries; the transcript should be
  whole, and *words lost* should be zero unless the page died (`mic`
  pause) or the ring overflowed (a named drop). Confirm on the phone that
  a missing `voice-uplink-transform.js` (a 404) falls back to RTP —
  the one branch nothing here can reach.
- **Seen on the 2026-09-14 morning call, unverified:** the morning
  briefing opened with Sunday's date on Monday the 14th
  and the owner corrected it. Whether the brief was Sunday's file read
  back or the model's own clock, nobody has looked.

**Voice while driving — 2026-09-13.** #226 shipped and is deployed: a
pause/resume sound and label when the link stops carrying audio
(`linkVerdict`, `Pauses`, `serverPauseExpired` in `voice-core.js`), the
worker holding every pending end-of-turn across the gap (`LinkWatch`,
`TranscriptStartedTurnStop._link_held`), the mic's mute edge and a screen
wake lock, the dictate button's tone, level bars and empty-clip refusal,
and `LoopSampler`. HISTORY has the narrative under that date and §7 the
mechanism. What it deliberately left, in the order to take them:

- **The first-turn loop stall is instrumented, not fixed.** Every call on
  record since 2026-08-25 shows the worker's event loop unresponsive for
  ~2.5 s on turn one; not Parakeet (50 ms on a silent clip after hours
  idle), not smart-turn (35 ms cold). `LoopSampler` now writes the main
  thread's stack the moment the heartbeat is 0.5 s stale. **The next call's
  journal names it** (`voice loop unresponsive … main thread at:`); fix it
  where the stack points, which for a deterministic first-turn stall is
  usually one initialisation on the wrong thread.
- **The next drive is a measurement, and nothing needs building for it.**
  Read the journal afterwards for: the stack above; `voice link (page):
  reason=mic` (did iOS mute the mic on screen lock, and did the wake lock
  stop it); `voice link paused`/`resumed after` by source and duration; and
  the `parakeet: … rms=` lines, gated and not, which are the first car
  population the segment gate has ever had.
- **The segment gate and smart-turn's 3 s hold are untouched on purpose.**
  A 1.12 s segment at RMS 0.0097 was dropped against the 0.010 floor with
  the day's speech at 0.015–0.032; over the speaker the floor is 0.020,
  above half the barge-ins measured 2026-09-03. Both are thresholds on the
  owner's speech, every move of which cost a turn this month; set them from
  the population above, not before it. The likely shape is a floor relative
  to the call's own noise rather than one absolute.
- **The model interrogates instead of capturing — the owner's ruling, not a
  patch.** Six spoken turns on 2026-09-12 were "add what?", "what time on
  Monday?": the voice block (`voice/mod.rs::VOICE_BLOCK`) says nothing about
  capturing with what it has, and the board's inbox exists for exactly an
  uncommitted capture. One sentence there changes how the assistant acts;
  wording is the owner's.
- Two observations from the review loop, unactioned: a page-side `link`
  pause has no expiry on a counter regression (an SSRC change or a second
  `inbound-rtp` after renegotiation would latch `stalled`; reset
  `link = freshLink()` on `iceconnectionstatechange` closes it — no path to
  it in this deployment); and `linkVerdict`'s inbound-vs-report `reason` is
  computed and tested but never reaches the journal.
- `USER_TURN_STOP_TIMEOUT` is 15 s (was 5): a turn no strategy ends now
  waits fifteen seconds of dead air where it waited five. Every turn on a
  working link is ended by smart-turn within ~3 s, so this governs only a
  held turn or a fault; if 15 feels long in the car, 10 still clears the
  stalls measured and stays above the 10 s page-hold expiry.

- **The website's docs build can fail at random on a network blip, and the
  fix is on an unmerged local branch** (`fix/sync-graph-docs-loud`,
  `9328ba8`). `sync-graph-docs.mjs` soft-skips a failed fetch from the
  public graph repo, but `onBrokenLinks: 'throw'` in `docusaurus.config.ts`
  turns the missing generated page into a hard failure blaming two tracked
  docs — so the flake reads as somebody's doc edit (it hit PR #125's first
  CI run; a bare rerun went green). The branch makes fetches retry and a
  still-missing file fail loudly naming the fetch, verified both ways
  (old exits 0 against an unreachable repo, new exits 1). Needs a PR.
- **`graph_verb` and `proposals::run` are near-duplicate spawn-mecha-graph
  helpers in the same crate** (`serve/board.rs::graph_verb` relays stderr
  whole for ambiguity candidate lists; `serve/proposals.rs::run` relays
  first-line-then-stdout) — flagged by #126's review as the divergence that
  will drift. Claimed post-merge: lift one `graph_child` helper with the
  relay style as a parameter, both call sites moved in one commit. Test it
  with a real child in a scratch `MECHA_GRAPH_DB` — a helper over two spawn
  sites is exactly the change whose failure mode is invisible to tests that
  never spawn (the reject regression under a green 1,986-test suite is the
  proof, Traps → Review process).
- **`mecha kg search` never prints its `entities:` line** —
  `commands/kg.rs::search` does `filter_map(|e| e.as_str())` over
  `pack["entities"]`, which is an array of objects (`{name, node_id, …}`),
  so the filter drops every element. Same object-vs-string mismatch the web
  chips hit twice in #126. Found by #126's review, deliberately left out of
  that PR.

D3 shipped 2026-08-25 — a call is the chat session it was started from.
The narrative is in HISTORY under that date; `VOICE-RESEARCH.md` §7 holds
the mechanism and every decision. What it left standing:

- **A `voice:` session is now the fallback, not the norm.** A call from the
  app is a `web:` session, so the drawer's `voice` badge marks only calls
  that named nothing — a direct offer to the worker, or a key no front-end
  held. The badge's meaning quietly changed from "this was spoken" to "this
  call had no page behind it"; the per-turn `spoken` marker in the
  transcript is what carries the first meaning now. Worth a deliberate
  decision about what the drawer should say, rather than leaving two
  meanings one word apart.
- **The page's mode chip does not describe spoken turns.** `--voice-yes`
  travels with the *turn* (`TurnOpts::approve_all`,
  `serve/chat.rs`), so a spoken turn runs at Allow while a typed turn in
  the same conversation runs at whatever the chip says. Luke's call,
  2026-08-25, and defensible because nothing structural moved — the
  interlock is ahead of the approver, sends still stage, and taint
  accumulates across both doors. Still worth revisiting: a label true of
  one door and not the other is the shape this project usually refuses,
  and if voice ever grows spoken approvals, that flag is what they replace
  — `VOICE-APPROVAL-RESEARCH.md` §5 is the design for that (staging as the
  voice approver, behind an explicit list), decided against building until
  the fourth door had released a draft for real; as of 2026-09-14 it has.
- **The owner's first-day feedback backlog is `REMOTE-SURFACE-DESIGN.md`
  §12** — chat model switching, a plain mail inbox + compose, notes/tasks
  voice capture and listings, the task→agent handoff (the big one), Home
  navigation/widgets. Triaged there, not restated here. The plain inbox +
  compose and the notes/tasks voice capture shipped 2026-08-24 night (Arcs B
  and C); the rest stands.
- **Delegation is a conversation as of 2026-08-26 (eighth pass)**, which
  closes the phone surface's biggest gap and opens two smaller ones.
  `ask mecha` opens the task's chat session — voice, uploads, todo panel,
  approval cards, steering by typing — the model speaks first, the board does
  not move, and *let it carry on without me* hands the same transcript to a
  detached child. HISTORY has the narrative and `ARCHITECTURE.md` the invariants.
  What that leaves open:
  - **Admission control (R1 / phase 6) shipped 2026-08-26**
    (`mecha-core/src/permit.rs:50`), after R3 was run: three background seats
    against the server's four, interactive work uncounted. What is left of it
    is the half that was never the point — **there is still no queue.** A
    refused delegation is told to try again; nothing remembers it and nothing
    starts it when a seat frees. That is deliberate for now (a queue that
    starts work unattended is a scheduler, and the trigger daemon is already
    the place for scheduled runs), but it is the gap between what shipped and
    what the owner asked for — *"when the question is answered it should
    resume in the queue"*. Worth building only if refusals actually happen;
    the permit files make that countable.
  - **The overnight half of R3 is still unmeasured.** The contention half was
    run (see the measurement record) and answered the question R1 rested on.
    What §3.4 also asks — *does a conversation parked overnight get its prefix
    back, or has a night of triggers and chat pushed it out?* — has not been.
    The contention result makes it more likely to be fine than the design
    assumed, which is a reason to expect a cheap answer, not a reason to skip
    it. `scripts/slot-contention.py` is the shape; the missing arm is time,
    not concurrency.
- **The task→agent handoff is built through phase 4** —
  `docs/TASK-AGENT-DESIGN.md` is its authority and HISTORY has what shipped.
  The return path and D16's card states closed on 2026-08-26 (second pass);
  B1 and B2 closed the same evening, both **amended first** — re-reading
  them against the shipped row changed both, and the amendments sit beside
  the originals in the design doc. **D4 shipped 2026-08-26 (sixth pass) —
  the seed points at context rather than assembling it into the prompt; the
  amendment sits beside D4 in the design doc and HISTORY has the narrative.
  What is left of the arc is one measurement and one deferred decision.**
  - **Whether runs follow the pointer, which is D4's own acceptance test.**
    *"Measured in Phase 4, not assumed in Phase 1"* has two runs behind it,
    which is a direction rather than a result. Both followed. A task naming
    only a project drew seven graph calls (`kg_search` ×4, `kg_entity` ×3);
    a task captured from a real three-message mail thread called
    `mail__mail_get_thread` **as its first act**, before anything else, and
    the recorded taint came back `private + untrusted` — the bytes arriving
    as a tool result the interlock accounted for, which is the whole reason
    the seed carries a pointer. Keep watching rather than concluding: the
    query is a scan of task-titled transcripts for a call to the tool the
    seed named, and pasting the context stays available if runs stop
    following it.
  - **A captured task's *name* is untrusted text, and the seed cannot fix
    it.** D4 withholds the pointer's `label` because a subject line is prose
    somebody else composed — but `mail task` defaults the task **name** to
    the classifier's `one_line`, falling back to the raw subject
    (`commands/mail.rs:1947`), so a default capture puts a model's paraphrase
    of a stranger's mail at the top of a privileged run's opening
    instruction. The front door's own rule is that *a paraphrase of an
    injection is the injection rearranged*, and this is that rule's own
    counterexample sitting one store over. Found by the PR reviewer on #68,
    not by the tests — which passed because the fixture's name and label
    differ, and in production they usually will not.
    **Not fixable in the seed**: the name is what the task *is*, and a run
    that cannot see it cannot work it. So the question is what capture should
    default to, and the options are worth pricing before one is picked —
    require `--name` and refuse to default (safest, and friction on the verb
    that exists to be cheap), keep the default but mark a derived name on the
    record so the seed can say where it came from, or leave it and accept
    that a delegated run's subject line is attacker-influenced. Pre-existing
    since capture shipped 2026-08-26; nothing regressed, and it is written
    down here because `CLAUDE.md` previously read as though the boundary held.
    **Closed for new tasks by #1181 (2026-12-20):** the default name is
    built from typed fields (`capture::mail_task_name`) and the summary
    is a label no prompt carries. `--name` is still the owner's own
    words, and a task captured earlier keeps the name it had.
  - **The seed's bullet order is now pinned by a test, and the reason it
    moved did not survive its own measurement.** The pointer bullets first
    shipped directly beneath *"do not ask what you can find out"*, so the
    section ended on two consecutive reasons not to ask; pooling every
    substantive run of the day made that look like a regression —
    `ask_user` in 5 of 6 runs under the previous seed against 0 of 4 under
    the new one — and the bullets were moved above the asking block on that
    reading. **The pooled number is confounded by task and should not be
    quoted.** The arms ran different tasks; the only within-task series is
    one board item (*decide whether to submit to a conference*, six runs),
    and there `ask_user` fired once in two old-seed runs, zero in two
    ask-first runs, and zero in two lookup-first runs. So the order change
    is justified on reading order — here is what you can find out, *then*
    ask about what is left — and **not** on a measured effect, and the
    question of whether this model asks less under the new seed is still
    open at n far too small. The test asserts the order rather than the
    outcome, which is the part that is actually decided.
  - **Front-loading landed as prose, not as a parked question, on the one
    run that had questions to ask.** The mail run ended `completed` with six
    numbered decisions in its final answer and **zero `ask_user` calls**,
    with the tool on its surface (63 tools, `ask_user` among them,
    `kg_task_update` correctly withheld). So the questions exist only inside
    a session transcript: `mecha questions list` does not show them, the
    phone's card cannot offer them, and the delegation reads as finished
    rather than as blocked — which is the state D13 exists to make
    impossible. One run, and the mechanism does fire elsewhere (two
    questions are parked from other tasks), so this is a prompt-adherence
    observation and not a broken store. It is also the exact seam D12 was
    decided against on: the seed asks on the user turn because that is the
    channel this model obeys, and here it obeyed the *content* of the
    instruction (ask first, one question, list every unknown) while ignoring
    its *mechanism*. `work_prompt` now explicitly names one `ask_user` call
    covering every unknown; the effect on this failure remains unmeasured.
  - **D12, the plan gate — decided against as written, on 2026-08-26, and
    the cheap half shipped instead.** Do not build it from the design doc;
    read `work_prompt`'s doc comment in `commands/tasks.rs` first, which
    carries the reasoning. In short: D12 made the *todo list* the
    human-editable object, which conflates the agent's execution ledger with
    a reviewable plan — every other system keeps those apart, and `todo.rs`
    already forbids a second author of its state. Three findings decided it:
    `VERIFICATION-RESEARCH.md` argues against plan-first on this hardware in
    particular (small models *collapse* under plan-and-execute; a bad plan
    measures worse than no plan); the gate's trigger rested on a `todo` write
    this model was measured not to make from prompting (HISTORY 2026-08-04,
    zero calls in 20 runs); and D12's own cited evidence — Copilot's
    38.1% → 69% — was about tuning the *seed*, which is `work_prompt`.
    So the seed now front-loads questions, with a guard against the opposite
    failure, delivered on the user turn because that is the one channel the
    probe found this model obeys.

    **What is still unbuilt is the part front-loading cannot reach**:
    misalignment the model does not notice, where a confidently wrong plan
    asks nothing. The decision to build a reviewable plan *document* —
    separate from the todos, on superpowers'/Claude Code's split — is
    deferred until the corpus argues for it, and the query is now available:
    **delegations that ended `ready for review` and were then dropped or
    reworked rather than marked done.** Board status transitions plus
    `RunStats` plus the session answer it. If that number is small the gate
    is friction; if it is large, the same query names the examples it would
    have caught. The asymmetry that would force the question sooner: a
    web-launched delegation is `--unattended` today, so it can only read and
    stage, and the downside of letting a run go is bounded by construction.
    That stops being true the moment a delegated run can get approval from a
    present human.
  Two things found while building the return path are worth knowing before
  touching this arc again. **A task run's `Record::Outcome` only exists from
  2026-08-26 (second pass) onward** — `tasks work` and `questions answer`
  were the two front-ends that never wrote one, so every delegation before
  that date is invisible to `runlog` and to `sessions health`, and the
  design doc's own "task shape" question ("`RunStats` already records enough
  to answer it later") was false for exactly the runs it was about. The
  corpus starts accumulating now. And **`/api/tasks` passes `--closed`**,
  because the drawer's `done` view filters on `done | dropped` and the list
  it filtered had never contained either — a view that had been
  structurally empty since it shipped, in the way that reads as "you have
  finished nothing" rather than as a filter that cannot match.

  Part 3 of that document records a refusal worth knowing before it is
  proposed a third time: **no KV-offload manager** — `-cram` already is one,
  and the hand-rolled `--cache-idle-slots` was measured costing 20.5s
  re-prefills and removed.
- **`--voice-yes` is a deliberate posture with a named risk.** Voice runs
  get `ModeApprover { Allow }` (`voice/mod.rs:552`; the unit runs the flag)
  while web chat defaults read-only with live cards — so one process serves
  two dialects at two postures, and the hands-free one is the permissive
  one. The reasoning (a voice call has a present owner and cards cannot be
  tapped mid-sentence) is recorded in the flag's doc; if voice ever grows
  spoken approvals, this flag is what they replace. `allow` mode is equally
  deliberately **not** offered from the page (`serve/chat.rs`) — approve one
  call at a time in `ask` mode instead.
- **The web app imports outside its package root** —
  `../../../scripts/voice/voice-core.js` — which couples `npm run build` to
  the whole checkout's layout. It was deliberate when the module served two
  shells and had to be owned by neither; since the standalone page was
  retired (2026-08-25) the app is the only consumer, so the argument now is
  only that the module must stay framework-free for whatever embeds voice
  next. Moving it under `web/src/lib/` would be defensible and would end the
  outside-the-root import; it has not been done because the module is the
  voice arc's to own and the web app's build is not. **There is now a second
  crossing, in the other direction** (2026-08-29, #118):
  `website/scripts/check-charter-toml.mjs` imports
  `../../web/src/lib/charter-toml.js`, so the docs package reaches into the web
  app's source. That one is deliberate and is the point of the gate — it exists
  to compare the serialiser against `mecha-core`'s reader, so it must import the
  real module rather than a copy — but it means two packages now depend on the
  checkout's layout, and anything that moves `web/src/lib/` breaks a CI gate as
  well as a build.
- **Three cosmetic residues on the settings surface** (2026-08-29, from #118's
  last review round; none blocking, recorded so they are not re-derived).
  `serialize` writes `esc(l.text.trim())` while `Charter::validate` trims only
  the `id`, so saving from the list normalises leading and trailing whitespace
  inside a line's text — the owner is explicitly saving, so it is a
  normalisation rather than a loss. `budget = charter?.budget ?? 2000`
  duplicates `CHARTER_CHAR_BUDGET` as a literal fallback on a path where the
  server always sends it. And `charter_state` reads the file twice
  (`read_to_string` for `raw`, then `Charter::load` for `lines`), which
  pre-dates this arc but #118 is the first consumer to *combine* the two — the
  header comes from `raw` and the rows from `lines` — so a write landing
  between the two reads would hand the page a header and a body from different
  documents. Single-writer file, so the window is theoretical; it is the only
  one of the three with a failure mode rather than an untidiness.
- **A phone verdict has no undo**, which doubles the stakes of the
  `undecide <seed>` design below: `POST /api/queue/verdict` is a second
  irreversible verdict surface — and since the global similarity layer
  (2026-08-24 evening), one tap can now carry a cross-class cascade of
  dozens, so the undo design is worth pulling forward. **Unchanged by the
  2026-08-25 pass**, which only made a *failed* verdict honest: the card now
  stays and offers the two ways through (`bind`, accept-as-new-topic) instead
  of vanishing while the candidate stayed pending. A verdict that lands is as
  irreversible as it ever was, and accept-as-new-topic adds a tap that mints
  a topic node.
- **PWA install and Web Push are unstarted** (design Phase 5). Until push,
  Slack remains the nudge channel for staged drafts — D11 keeps it anyway.
- **A draft released by voice leaves a stale card on the page.** Since
  2026-08-25 both doors offer the same drafts: the page draws a confirm card
  and the call asks about it aloud, deliberately, because they are two views
  of one conversation. Whichever one acts, the other's copy does not know.
  The store refuses the second attempt — `outbox approve` on a resolved item
  errors and the card shows the CLI's own words — so nothing double-sends;
  what is missing is the *notification*, which means a `SessionHost` method
  the facade can call to broadcast a `WireEvent` into the page's stream. Not
  built because it is the only thing the trait would carry and no one has
  been bitten yet.
- **The spoken confirmation is not recorded in the conversation.** A "yes"
  handled by the harness runs no model turn — 0 prompt tokens, 0 completion
  — so the transcript has no record of the exchange, and a later turn cannot
  see that the send was authorised. The *authorisation itself* is on the
  record where it belongs (the outbox item's status and `resolved_at`), so
  this is fidelity rather than an audit hole: `distill` and the run-quality
  corpus simply do not see it. Closing it is the same `SessionHost` seam as
  the item above.
- **The model still narrates a staged draft the harness is about to read
  back.** D10 now tells it to say one short clause and stop, and the local
  model mostly complies ("Drafted and waiting for release."), but not
  reliably — the run that opened the arc said the whole thing twice. The
  duplication is verbose rather than harmful, and arguably a feature: the
  harness readback is the authoritative one, so a *disagreement* between the
  two is audible. Worth a decision rather than more prompt tuning.
- **The real calls happened on 2026-08-25, and what they found is now
  fixed — but three questions the item was really about are still open.**
  Luke made several calls from the phone (`af_heart` voice, a calendar
  question round-tripped, one that ran 5.5 minutes) and reported one thing:
  calls ending by themselves. That had two causes, both closed the same day
  and both in HISTORY — pipecat's 300-second idle timeout, and ICE
  `disconnected` treated as terminal. What the calls did **not** settle,
  because nobody was listening for it, is what the item was written to ask:
  whether the AEC/echo filter holds on a speakerphone walk, which of the
  seven voices is worth keeping (six Kokoro-derived references plus
  Chatterbox's own `default`), and whether the D10 block re-arriving after
  every typed turn keeps replies ear-shaped or is one copy too few. Those
  need a call taken *for* them.
- **One call connected deaf and nobody knows why.** 2026-08-25 13:27:43: the
  peer connection established, the data channel opened, the voice config
  round-tripped — and `Timeout: No audio frame received` repeated every two
  seconds for the whole 21 seconds, from the first one. The retry 8 seconds
  later worked normally. One occurrence, not reproduced, and distinct from
  the teardown bug that *was* fixed. Worth watching for: a call that connects
  and hears nothing is indistinguishable from a call the model is ignoring,
  and the client has no signal for it at all.
- **Voice input has no denoising, and the research says leave it that way —
  but the VAD is untuned, which is the actual lever.** Deferred 2026-08-24
  with the finding attached, because the obvious fix is the wrong one.
  Denoising and false-triggering are different jobs: the VAD decides what
  becomes a turn, the denoiser only cleans what already got through. And
  Pipecat's filter mutates the frame in place
  (`BaseInputTransport`: `frame.audio = await ...filter(frame.audio)`), so
  `audio_in_filter=RNNoiseFilter()` denoises the audio reaching **Parakeet**
  too — and a systematic study that tested speech enhancement against four
  ASR systems *including NVIDIA Parakeet* found it degraded every one, by
  1.1–46.6% absolute semWER (arXiv 2512.17562; at 10 dB SNR, 8.82% → 25.83%),
  through artifacts inaudible to humans and the removal of features the model
  was already using. What you would want is denoise-for-VAD, raw-for-STT, and
  Pipecat's filter API cannot express it.

  **Step (1) shipped 2026-08-25 (`c7fc975`), and not by tuning.** The VAD was
  dropped from the turn-*start* strategies
  (`worker.py:347`, `start=[TranscriptionUserTurnStartStrategy(...)]`), so a
  wordless segment now emits no `TranscriptionFrame` at all, reaches no
  strategy, and the bot simply keeps talking — "resume on an empty
  transcript" achieved by never stopping, which needs no state to unwind.
  The analyser stays because it still *segments*; `start_secs` moved 0.2 →
  0.3 (`worker.py:346`) and `confidence`/`min_volume` were deliberately left
  alone, since the owner's measured speech is ~0.024 RMS against a 0.14
  tuning assumption and raising thresholds to chase noise would start
  dropping quiet real speech. The cost, stated in the source: Parakeet is
  offline, so barge-in is "finish the phrase and it stops" rather than
  instant.

  **What is still open is (2) and the denoiser question.**
  `MIN_SEGMENT_RMS = 0.010` (`worker.py:75`) sits **one thousandth**
  above the measured room noise of 0.009 — tuned in a quiet room, and wind
  will not notice it; re-measure it in the conditions that matter before
  trusting it outdoors. Note the *cost* of a false positive already collapsed
  twice over: with the Parakeet swap a noise segment yields empty or garbage
  text the gates drop where Voxtral produced a confident fabricated answer
  attributed to the owner, and since (1) it no longer interrupts either.
  Only after (2): RNNoise is one
  `pip install pipecat-ai[rnnoise]` away, but wind is non-stationary
  broadband — RNNoise's weakest case and DeepFilterNet3's strength, and DFN
  is not in Pipecat core (issue #3266). Measure Parakeet's WER either way.
- **Parakeet hotword biasing is blocked on a missing `bpe.vocab`, and the
  failure mode is a segfault.** Deferred 2026-08-24. This is the wanted half
  of what an LLM-decoder ASR would give (domain vocabulary — contacts,
  project and place names from the graph) without the half that lost Voxtral
  the seat, because a hotword list is a decoding-time constraint on the
  search and not a prompt: there is no channel down which an instruction can
  travel. `sherpa_onnx` 1.13.6 exposes `hotwords_file` / `hotwords_score` /
  `modeling_unit` / `bpe_vocab`, and `create_stream(hotwords=...)` takes them
  per stream, so a list could be refreshed nightly without reloading the
  model. But the model directory
  (`sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8`) ships `tokens.txt` — 8,193
  `▁`-prefixed sentencepiece tokens — and **no `bpe.vocab`**. Measured: the
  `cjkchar` default does not crash and silently does nothing on a BPE model
  (output identical to baseline); `modeling_unit="bpe"` **segfaults inside
  `create_stream()`**, and a `bpe.vocab` reconstructed from `tokens.txt`
  builds the recognizer and then segfaults in the same place. Needs either a
  correct vocab or a model package that ships one. **The segfault is itself
  the finding**: sherpa-onnx crashes the process rather than raising, so any
  real version must validate a generated list in a subprocess before the
  live recognizer sees it — otherwise a bad nightly write takes `:8992` down
  and voice goes deaf with no error text anywhere.

### The goal system — rungs 0–10 all shipped, out of build order; §17's rulings are in, their first two sprint PRs exist, and rung 9's review-queue salience is unverified from this branch

**2026-09-26/27 — appraisal wiring: phase 1, 3a, 3a-2, 3a-3 and every
phase-2 row but 2a-4, 2e-2, 2e-4c and 2e-5's appraisal-weighted half are
merged and installed** (2e-4b, 3a-2 and #333 on 2026-09-27, HISTORY). The
audit of 2026-09-28/29 and its five open PRs are at the top of this file.
The authority is `APPRAISAL-WIRING-DESIGN.md`: §3 holds
the plan as pull requests with their order, and §6 the rulings: R30–R37
of 2026-09-25, R38 of 2026-09-25/26, R39–R41 of 2026-09-26 and R42–R43 of
2026-09-27. What each row built is in HISTORY under 2026-09-24/25,
2026-09-25/26 and 2026-09-27. Every
catalogue entry phase 2 built
ends with a *built* paragraph naming what its PR left, and those are not
repeated here. Of phase 1's, four (S5, S7, B1 and G4) do the same; S1, S8,
S3 and O4 carry none, so what 1a, 1b, 1d and 1g deferred is in their PR
bodies (#292, #293 and #294, #299, #298), save 1d's graph channel below.
What is open:

- **#333 merged 2026-09-27 (`f62e345a`), so the nightly now runs `mecha
  sessions compare` (2d-1) and `mecha learn --compare-sources` (2e-1)**:
  `grep -c compare scripts/ruminate.sh` prints 9 at `2847fbfe`, and
  `~/.mecha/comparisons/comparisons.jsonl` held 2 rows on 2026-09-29. **2e-1
  has decided nothing yet: 0 eligible.** #388's backfill has run, and it did
  not fix this. Its sessions' appraisals all came out not clean, because an
  appraisal takes the session-end taint (the entry at the top). Unverified
  from here: whether
  the one-point smoke (`MECHA_SESSION_KIND=test mecha sessions compare -p
  local --points 1`) and `scripts/retirement-drill.sh`, owed after #333 and
  #338, have been run.
- **The two 2e-4b levers' measured runs are owed.** `success_examples`
  (#342) and `contrast_evidence` (#345) ship off, like `past_appraisals`.
- **Still gated or deferred.** 2a-4 (the reflector folded in) and 2e-2
  (`learn` fed clean appraisals) wait on 2e-1's measurement above. 2e-4c
  (a staged skill draft) is deferred by R40 until the success set has been
  read on real data. 2e-5's appraisal-weighted half waits behind R20. Serving
  2e-4a's exemplars to drafting runs is a lever not yet built, and when it
  lands it arms `private_data` (the L2 entry).
- **What phase 2 has on disk so far.** At 22:20Z on 2026-09-29
  `~/.mecha/appraisals/` held `appraisals.jsonl` (17 lines) and
  `scores.jsonl` (4), and no `counterfactuals.jsonl` (2d-3). Early that day
  the counts were 6 and 3: the audit's 7 and 4, plus the morning trigger's
  appraisal of 09-28, less the two probe sessions the owner deleted (two
  appraisals and one score). Three ordinary appraisals followed that day.
  The 11:01Z morning trigger's predicted `released_unchanged`, the first
  prediction on record that was not `no_act`. A 17:40Z one predicted
  `no_act`. A 20:28Z one, written after the 19:50Z install, is stamped
  not asked, which is #378 on live data. Then came the backfill's 8 rows,
  which predict nothing, and 09-27's appraisal was scored. Read `sessions
  appraise` and `mecha sessions successes` after a few nights before
  judging any phase-2 row on real data.
- **2c-2's measured run is owed** (#320). `Lever::PastAppraisals` ships
  off, and the design asks for a `mecha exp` arm against a control at
  matched budget before it goes on, since retrieved memory can cost more
  than it returns.
- **`Anger` has no live producer since 2a-3 (#315), for the owner.** Its
  one source was the retired counts-only appraiser's `other`/`world`
  verdict. `label_of` still derives it, so records written before the
  retirement read as `Anger`, but no new run can earn it; a new producer
  would need a new signal row (`Affect::reachable_today` and its doc
  comment say the same).
- **The brief's lever** (3a, #309; off in the live config):
  - R35's arming and 3a-3's fold-as-append are built (#316, HISTORY), so
    turning the lever on is now the experiment arms' measurement (§1
    decision 7), not an unbuilt safeguard.
  - **3a-2 (M5) is merged** (#344, `brief::attempts`, R42: the brief
    quotes only the owner). The lever itself is still the arms'
    measurement.
- **Owner-bound check points still never run unattended.**
  `ProbePrep::unrunnable_under` refuses one unless hooks, the outbox and
  messages are off, so the nightly `sessions compare` counts them
  `owner_bound` (#333) and drives none. This is the same gap as `mecha
  validate`'s mismatch probes, and it is still open.
- **2a-2's seat time: watch the tail.** Measured on 8 copied real sessions
  (#314): follow-ups of 19.8 to 137.2 s, median about 64 s, against 272 s
  for all 8 episode calls, so distilling a session holds a seat about three
  times as long. Generation is bounded only by `LOCAL_MAX_TOKENS`. Read the
  per-session seat times `mecha distill` prints after a few nightly runs.
- **Phase 1's *done when* is unmeasured.** It asks for at least 60% of long
  real runs anchored, verdicts per week by channel, readings that vary run
  to run, a closure from every surface in `sessions appraise`, and a recorded
  brief complete on a sample. Read `sessions health` and `sessions appraise`
  after some days on a build carrying phase 1 (installed since 2026-09-25
  16:41Z); at 17:58Z one real run had been recorded on one.
- **1d's graph channel is unreadable from mecha.** Rejected graph facts
  from `agent:mecha` episodes (L7's input) need a read-only mecha-graph verb
  that returns rejected candidates with their origin episode, or the review
  queue ported per the design's §5. `sessions appraise` reports
  `graph_fact_rejections: null`; ARCHITECTURE's goal-system section says
  why.
- **Minors banked across the arc, for the owner to weigh.** Each was
  re-checked against `f2efa162` and again after merging `6e6f03ba`; 2a-2
  (#314) closed one more, `Judgment::because` being uncapped.
  - *Closure (1b, 1b-2, 1c).*
    - The web board's `POST /api/tasks/set` (`serve::board::task_set`)
      does not pass `--only-open`, so a stale web card has none of the
      store-state guard Slack and the graph TUI have.
    - In `tasks set`, `settle_uncertain` runs before `only_if_open`, so a
      call the guard refuses can still append a `Confirmed` or `Aborted`
      line settling an earlier uncertain move. ARCHITECTURE's Slack closure
      bullet and SLACK-ACTIONS-DESIGN §5 now say so; whether the order
      should change is the open part.
    - Two doc comments still name the removed `is_fresh_closure` as if it
      existed: one in `closure.rs` near `classify`, and one in
      `closure_guard.rs`.
    - No doctor check reads the shell registry (`runs/shells`) itself;
      `check_shell_confinement` only reports a sandbox that mounts the guard
      directories.
    - `Shell::call`'s three fail-closed refusals (no registry to register
      in; a registry that cannot be opened; an entry that cannot be
      written) have no test.
    - `live_run_pids` reads the trigger store named by the closing
      process's own `MECHA_TRIGGERS_DIR`, so a trigger store outside every
      guard home (as `mecha exp` trials use) drops out of rule 1's marker
      read if the command changes the variable. The guard homes' own locks
      are always read, and the shell registry still refuses a delegated
      shell.
  - *Readings (1e).*
    - `runlog::Corpus::anchored_by_kind`'s doc comment sits on top of
      `reading_variation`'s, so rustdoc gives both paragraphs to
      `reading_variation` and none to `anchored_by_kind`.
    - `doctor::check_sensor_saturation` goes through `reading::saturated`,
      which reads at most `SATURATION_ROWS_MAX` (30) rows. That cap bounds
      a run's own read, and the doctor inherits it although it already
      holds the whole corpus.
    - `BacklogDelta::owner_facing_net` and `owner_facing_cleared` have no
      caller outside tests except each other (`owner_facing_cleared` calls
      `owner_facing_net`).
  - *The brief (1h).*
    - `brief::assemble_for_run` does its synchronous file reads (the
      charter, permits, run markers, the trigger file, `attention.toml`,
      the voice stamp) on `serve`'s async worker, not in `spawn_blocking`.
    - A board read that hits `BRIEF_BOARD_TIMEOUT_INTERACTIVE` drops the
      call future, and `McpClient::request` removes its pending entry only
      on its own timeout, so the entry waits until the server answers.
    - A web turn spends up to about 2s (the joined deadline) on brief reads
      before the model is called.
  - *Commitments (1f-2).*
    - `anticipation::RecordedCommitment` is `#[serde(untagged)]`, so a
      misspelt key in owner evidence reports "did not match any variant"
      rather than naming the unknown field.
    - `mecha run --appraisal-evidence` checks that a record's `source` is
      the goal pointer in `Evidence::into_record`, which is reached through
      `Agent::set_appraisal_evidence` after `setup::prepare` has started
      the MCP servers, not with the other evidence checks before it.
  - *Phase 2 (#322–#338)*: review minors the authors left open. Each was
    re-checked present at `b3135e1b` by symbol; items already fixed on
    `main` are dropped. The module-map gaps and the retirement drill are
    listed elsewhere in this section.
    - 2d-2 (#322): `pointwise_line`'s doc comment sits on `lost_line` in
      `commands/harness.rs`. `Judgement::guard` is not persisted on
      `Measurement`. In `candidate::combine` the lost-candidate brake fires
      only on (for, `Held`), so a candidate arm lost on every point reads
      undecided and the numbers decide. `pointwise_pass`'s `reuse` spends
      budget on a row whose outcomes cannot be read. `Security` and
      `Architecture` candidates still pay for the pass, which the author
      kept deliberately. `comparison::Summary::of` folds candidate rows into
      the rule `point-*` kinds. `distill`'s comparisons brief renders only
      the role, and the artifact-repeat receipt does not name the arm that
      carried the change.
    - 2b-2 (#324): `AppraisalStore::score_due` re-reads the score ledger per
      row. There is no test of `expected_act` given a non-string. The
      `expectations` JSON prints `read: true` for an absent store, and
      `score_predictions` returns silently with no store. ARCHITECTURE's
      "Unknown is never \"no act\"" bullet states the closure rule
      unconditionally. `outbox_patience` has an unreachable `.ok_or_else`
      arm, and the website's `expectations` row is not marked store-wide.
    - 2e-1 (#327): the `Clean` doc says `AppraisalStore::clean` is the one
      door, but `clean_with_sessions` is a second, and `clean()` repeats its
      admit loop rather than delegating. `--compare-sources` does not
      conflict with `--min`, which it then ignores.
      `lesson_source::report` is O(eligible × comparisons) and runs on
      every `sessions appraise`. No count covers rows detached from an
      eligible reflection.
    - 2d-3 (#328): `losing_arms_line` omits `Taught::other_kinds`, the
      largest bucket. `role_phrase` interpolates `proposal_id` with no
      length cap.
    - 2f (#329): `AppraisalNote::of` drops a `Bearing::Unknown` before
      counting, so such a cut is never flagged. The ceiling test's
      `per_note` formula omits `APPRAISAL_SESSION_ID_CHARS`. Stage levers
      have no `stages_on` counterpart to `levers_on`.
    - 2e-3 (#332): `Session::messages_ever_before` parses the transcript
      twice per correction. `attribution::in_scope` compares `"behavior"`
      and `"mismatch"` as literals. `Given::before` pushes raw tool-input
      JSON into what the run said. `MIN_SPAN_CHARS` is 3, and there is no
      re-attribution backfill for the pre-field reflections.
    - 2e-6 (#334): `Recurrence::scan` ignores `draw_pool`'s workspace scope.
      `Priority::tier` checks `known_zero` before unknown, so a known-zero
      gain with an unknown need ranks as known zero, against the module
      doc's order. `learn` clones each batch's reflections, and
      `appraisal::Stores` derives `Default` for tests only.
    - 2e-5a (#335): no test puts the answered `ask_user` in the turn just
      before the intervention, which is the edge of
      `Transcript::anchor_covering`'s window.
    - 2e-4a (#336): `success::derive` checks `Actor::Unknown` after the
      reopen lookup. `Act::WorkflowClosed` names the workflow, not the
      close. `success_readout::run` loads the charter and front door
      through `Stores::load()` without using them, and `sessions appraise`
      lists the session store a second time through it. The truncation of
      `unknown` is in store order, though `--limit` says newest first. The
      tests use `std::process::id()` temp dirs, and the website's
      `successes` block omits `-n`.
    - 2e-5b/c (#338): the QUIET count is taken over user and learned rules,
      while the per-rule lines exclude user rules. `Standing::read` has no
      test of its own. `rules show` pays a full `Tally::scan` and
      `Recurrence::scan` for one rule.
- **`CLAUDE.md` has drifted, and editing it is the owner's call.**
  - The goal-system headline says the homeostat and `anticipated_guilt` are
    sensors whose only reader is the diagnostician's brief. Since 1e and 1f,
    the homeostat's in-run readings and per-commitment guilt reach
    `planning::Decision::assess` (`ToolCtx::goal_readings`,
    `ToolCtx::goal_commitments`) for `ReviewCommitment`, and 1h's brief
    reads the homeostat. Only the `anticipated_guilt` scalar is still read
    by the diagnostician alone. "Nothing narrows a run" still holds, since
    the decision is guidance and `goal_guidance` gates it. The module map's
    `guilt.rs` line ("folded from *recorded* commitments") predates guilt
    per commitment.
  - The module map lacks the arc's twelve new modules: phase 1's
    `appraisal_store.rs`, `brief.rs`, `closure.rs`, `comparison.rs`,
    `curation.rs`, `pointwise.rs` and `shell_registry.rs`, and phase 2's
    `attribution.rs` (2e-3), `lesson_source.rs` (2e-1),
    `replay_priority.rs` (2e-6), `success.rs` (2e-4a) and `tenure.rs`
    (2e-5b/c). Checked at `b3135e1b` with `for f in $(ls mecha-core/src/*.rs |
    xargs -n1 basename); do grep -qE "^$f\b" CLAUDE.md || printf '%s ' $f;
    done`, which also lists `anticipation.rs`, `date_context.rs`,
    `fixture_check.rs`, `lib.rs`, `surface.rs`, `text.rs`, `title.rs` and
    `workflow.rs`, all older than the arc.

**2026-09-07 — the project tier (§17.7 item 5) and the goal pointer
(item 8) shipped and are deployed; the shape is in HISTORY under this
date.** What is still open from that arc: an end-to-end test of the
read-before-stage ordering (`project_closure_pending` before
`appraise_closure`, held by statement order alone — needs a delegated
session with a recorded outcome under the fixture); the fixture board
server cannot be asked to emit `truncated`, so `rows_under` and
`KnownPointers::from_board` are measured against literals only; the
just-closed task's transcript is read twice on a project-closing `tasks
set` (once by `appraise_closure`, once as a row in `appraise_project`'s
fold); `--project` is on `tasks set` and the TUI's add form but not its
edit form; on the graph side `merge_nodes` discards the count of tasks
its detach branch detached (the pending list shows them), its re-point
branch records no detachment, and `task-project`'s post-write advisory
reads are fatal and run on every id-form re-file. Still from §17.7: item 2 (mid-run
delivery, off until the step counters are read) and item 4's re-ask.
**2026-09-07, evening — the workspace and the surface are scope keys
(PRs #209, #210) and three owed items landed (#211); shipped and
deployed, the shape is in HISTORY under this date.** Open from them, for
the owner's ruling: `mecha rules`' `loads_nowhere` is CLI-only — the
TUI's learning pane reads the JSON through a reader that ignores it, so
a dark rule is invisible in the modal; `tasks work` matches as `task`
while the board's door on `serve` matches as `web`, two regions for one
activity; the question continuation's workspace key is its jail while
the door's block was matched against the producer root, beyond a
`GlobalOpts` field to fix; for a row whose recorded surface is nameable
but matches no attach, `confirmed` falls back to the first attach
whatever it says (a `[none, web]` session sets it to none — the safe
direction, but the two branches answer the same record differently);
`setup::build`'s "the test override never reaches the match" has no unit
seam for a regression test. The number to read before ruling on any of
it: the region count in the next `mecha learn` log — tool × workspace ×
surface, with `rewritable_in` still equality, is the fineness the design
accepted and has not yet measured.

**2026-09-06, later — §17.7 item 4's sensor half: PR #202
(`feat/goal-distance`), merged at `67fb55e` on the owner's word after
nine review passes, counted from the PR's comment record (labelled
mediums in passes 1 and 2 — the web asker parking per question, the docs
naming a removed API; pass 4 headlined two findings "below the major
bar" and kept its nits in a separate list — the one-counter-for-two-
causes split and the untested web asker — which one later pass read as
the medium bar and another as below it, so this record says what the
pass said and not which; minors, observations and record nits in the
rest; the ninth landed 22 seconds before the merge, after the last
commit, and raised two minors left standing — `WebAsker::ask_in`'s
`Reply`-to-text flatten, which nothing in production reaches, and
`scratch_park`'s unswept temp dir. The untaken set is four: those two,
pass 5's positional four-tuple from `GoalTrack::snapshot` destructured in
`agent.rs` (the one whose regression would be a wrong number), and a test
for the web asker's shown-then-abandoned branch, which needs the ask
timeout made injectable. The first version of this clause said "then
only minors" and "raised nothing", written before that ninth pass was
read — corrected the same morning), and deployed the same morning (the
machine-state row under §Machine state, dated, has the probes).**
`HISTORY.md`'s entry of
the same date has what and why; the design doc's built note under item 4
has the shape and what is named rather than built (the re-ask, the drift
event, the turns term). What the review loop changed: an answer says
what it is (`Reply::{Answered, Parked}`, no default — the web asker parks
per question, not per asker, so a per-asker flag was wrong on the one
production path it was written for); a changed pointer and a plan that
named nothing are two counts, never one number; the drift rate is over
runs that *named* a goal at least once under an anchor; and the counters
live for one run. The confirmed anchor now persists per conversation (2026-09-09;
see HISTORY). What to expect on this machine now: `sessions health` prints a `goal
drift` line reading *no run in this corpus recorded the sensor* until the
first run under the new binary, then *N run(s) recorded the sensor; none
had a confirmed goal* until a delegated run's question is answered or a
chat run answers a goal-carrying `ask_user`; `mecha sessions health
--json` gains `goal_drift_rate`, `runs_with_goal_sensor`,
`runs_with_a_goal_anchor`, `runs_planned_under_an_anchor`,
`runs_named_under_an_anchor` (the rate's denominator), `goal_plan_writes`,
`goal_drift_writes`, `goal_unnamed_writes` — the last two are opposite
findings and the rate is over the first alone. Those initial readings covered one run at a time. The 2026-09-09 implementation
adds cross-turn anchor persistence; measurements across that boundary need the new
binary and must not be pooled as if earlier recordings had the same coverage.
Deploy = binary only (no web change). **Open from §17.7 after this:**
item 2 (still waiting on the step counters being read), item 4's re-ask
(waiting on this line), item 8; the anchor is the confirmed pointer, not
the owner's words, and the first correction seen in an answer's prose is
the case to design the next half against.

**2026-09-06 — §17.7 items 3 and 5: PR #198 (`feat/goal-sentence`),
merged at `53f087f` on the owner's word after three review passes (2
mediums + 3 minors, then 1 medium + 5 below the bar, then 2 minors + 2
observations — every finding taken except two named on the PR), and
deployed 02:32Z the same night (the machine-state row under §Machine
state, dated, has the probes).** `HISTORY.md`'s 2026-09-06 entry has what
and why; the design doc's built notes under §17.7 items 3 and 5 have the
shape. What the review loop added to the design: an id is one token
(`GoalRef::from_str` refuses whitespace and control characters, and
`Charter::validate` refuses a line id no run could cite — a migration for
a hand-edited charter with spaced ids, though the live one and every
editor-produced one are slugs), and a goal sentence is one line
(`hypothesis_of` collapses whitespace runs), both because a model-written
string now prints beside owner text on the pages where a draft is released
or a question answered. What to expect on this machine now: `sessions
appraise` prints a new line — *N put a goal to the
owner on a question; M had it answered* — both zero until a delegated run
asks with the new seed; `mecha questions show` prints a `goal` row on a
question that carried one; `outbox show` prints `serves charter:<id> —
<text>` under a draft whose run's plan named a line at staging; and the
charter block is ~480 characters longer, so the budget moved to 2,500 and
the live charter (2,256 rendered) stays under it. **Deploy = binary +
`web/dist` together**: the outbox page reads `serves` off the detail JSON
and the chat question card keeps its newline. **Open from §17.7 now:**
item 2 (mid-run delivery, off until the step counters are read — zero
runs recorded when this was written), item 4 (structural distance, which
now has a goal record to measure against), item 8; a chat confirmation is
recorded in the transcript and read by nothing yet.

**2026-09-05, later — §17.7 item 2's precondition is recordable: PR #194
(`feat/step-counters`), merged at `87645f9` after six review passes and
deployed 21:58Z by mecha-53 (the machine-state row under §Machine state,
dated, has the probes).** What it built is in `HISTORY.md` under this
date: four `Option<u32>` counters on `RunStats` — `step_nulls`,
`step_reopens`, `step_completions`, `step_measured` — counted by `todo`
into `ToolCtx::step_counts` (minted per run by the loop, a sensor not a
lever), and read by `mecha sessions health` as a `plan steps` row and
JSON keys. **The lesson the five finding-bearing passes taught, five times:** a rate is
true only over runs in which the event could have happened — the null
rate over runs with at least one *measured* completion (started and
completed in the same run), the reopen rate over runs with any step
activity, never over every run since the sensor, or the number moves with
how often the model plans at all. **Nothing consumes the numbers yet**:
the ruling asks for them to be read, and after a few nights of records
`mecha sessions health --json` (`step_null_rate`, `step_reopen_rate`,
`runs_with_a_measured_completion`, `runs_with_a_plan_step`) can be. The
delivery line stays off until then. **Five minors the sixth pass left for
the owner:** the six-to-five comment edit at `run_in` left "attached at
five is worse than none" behind; the no-slot todo test measures only
no-panic (a leak test would give the bare tool its own slot); two
concurrent runs on one workspace share `TodoTool`'s plan state, so the
run-scoped history claim holds serially only (pre-existing, larger than
the counters); the no-plan health branch says "completed" of a set that
includes reopens; and `emit_done`'s positional four-tuple would be safer
as a named struct if a fifth counter ever lands.

**2026-09-05 — §17.4's consolidation widening and narrowing and the
per-region half of validation: PR #192 (`feat/region-widening`), merged
at `52b8b0b` after seven review passes and deployed 20:19Z by mecha-53
(the machine-state row under §Machine state, dated, has the probes).**
What it built is in `HISTORY.md` under this date, with the thirteen
findings the review loop turned up and what each taught: `Rule::support`,
widening by verbatim restatement in `finalize_region_rules`,
`ValidationRecord::region` and per-region tallies, exercised-only
probation release, `validate --cover` (the nightly passes 1), and
`judge_convicted` narrowing before retirement, with `tally_for` folding
the ledger since a rule's last narrowing. **What to expect on this
machine, and one of these is not cosmetic:** every row in the live ledger
predates the region field, so `mecha rules` prints `no region recorded N
graded` for every rule until the next validate pass writes placed rows —
and since probation is released only by *placed* rows, no probationary
rule can be released by existing evidence until then, while a conviction
with no region still retires (fail-closed; no live rule is on probation
today, so it costs nothing yet). The twelve live rules are unscoped, so a
widening can only happen once a scoped rule exists and a later batch
restates it; nothing is convicted, so the first scan narrows and retires
nothing. **Five minors the seventh pass left for the owner:** an
inconclusive or skipped coverage pick is re-picked every night in id
order, so a region holding one unmeasurable reflection can absorb the
`--cover 1` budget (a tiebreak on `observations` would rotate it); the
roster folds the whole ledger while the scan folds since `narrowed_at`, so
a narrowed rule prints its old convictions beside `active`; the
followup-region test asserts a copy of `record`'s predicate rather than
`record`; `tally_for` refolds the ledger per rule; and the cover pool
follows `--trigger` now but the flag's doc does not say so. **Open from
§17.4 now:** mid-run delivery (§17.7 item 2), a disjunctive scope — the
split a narrowing cannot express, which today retires with the clean
regions named. The night of
2026-09-05's rumination was deferred (the model server was in its PATH
restart loop until 14:44Z), so the "argue the backfilled regions" pass
the previous session named as this item's precondition has still not
happened; `learn --dry-run` that afternoon found one unprocessed reflection.

**2026-09-04, evening — §11.1's readings phase is built as PR #176
(`feat/charter-readings`, rebased onto `bc562a8`; unmerged when written,
the review loop's state is on the PR, and merging is the owner's call).**
What it built is in `HISTORY.md` under this date: `mecha-core/src/reading.rs`
(a sensored line read as one of four states, `excess` as the line-specific
guilt term, a zero setpoint refused at the parser), `Homeostat::charter`
on every run record from the next install on (a new field, loaded
leniently), the doctor's stuck-draft, unanswered-question and stale-request
findings judged against the owner's setpoint and naming the line, findings
for the count and rate kinds only where a line names one, the saturation
finding after ten informative runs past the setpoint, and the reading
beside the line on `mecha charter`, the TUI detail and the web settings
page. **Merged at `5e85ce5` and deployed 2026-09-04 19:40–19:41Z by
mecha-6a with #179** — the machine-state row under §Machine state, dated,
has the probes. **Still not measurable on this machine:** the live
charter has seven lines and no sensor, so every reading surface is empty
and the doctor's thresholds are the harness's constants until the owner
adds one — the smoke was a scratch home. **The replay tiebreak followed the
same night as PR #179, merged at `77eb704` and deployed in the same run**
(`appraisal::charter_rank`, gated on a clean-origin appraisal;
`harness_probe::selection_order`; `Measurement::ranked` beside the seed —
`HISTORY.md` has it, five review passes), so **open from §11.1 now:** `board_overdue` and
`cost` as kinds, the reflection's "which line moved", and |goal error| as
a replay priority in its own right (§8: the rank only breaks ties).

**2026-09-04, later — §17.6 item 3 is built and merged as PR #168
(`feat/situation-scope`, merged at `046ef0f` after thirteen review
passes — eleven rounds of findings, then two clean at the bar), with
§17.7 item 1's run record in the same change because it was the merge
condition. **Deployed 2026-09-04 15:29–15:37Z by mecha-83 (all times in
this block UTC, from `systemctl --user show -p ActiveEnterTimestamp`,
which prints its zone, or the reflog and file mtimes, which print local
time on a box that runs UTC), verified from this lane by asking the
artifacts:** `strings ~/.cargo/bin/mecha` now holds `duration_secs`
(#167), `learned rules: prefix block` (#168) and `predictive_compaction`
(#169), where the same probe run by this lane *before* mecha-83's install
held none — an ordinal claim, needing no clock — and the version string
read 0.1.17 both times and cannot tell builds apart, which is why the
probe is a literal and not a version. `mecha-mail` was reinstalled by
the same run, by the skill's second `cargo install` line, from sources
unchanged in the range — its crate had no commits between `6e606a9` and
`58fc21a`, and it has no `mecha-core` dependency at all, so no literal
could distinguish the build and none is claimed; the file date (15:29Z,
the same minute as `mecha`) is consistent with the account and is not a
proof of it. Built from a
temporary worktree at `origin/main` `58fc21a`, not from the shared
checkout, which at 15:29Z was 44 commits behind `origin/main` with every
version string reading current (mecha-83's count). The checkout is now
on `main` at `58fc21a`, clean; its reflog shows it on
`fix/selection-slice-power` from 15:33Z to 15:37Z (mecha-26's lane, one
commit, moved back), which is the window one lane's read landed in — so
the branch name was wrong for four minutes and the tree was right
throughout, the inverse of 2026-09-03. The deploy did not depend on
either: the check used was the blob id of the file the unit execs, and
that is the check to record. mecha-graph PR #6 merged the
same hour and `mecha-graph` + `mecha-graph-mcp` were installed from
mecha-graph main `7fa6a69` (the installed server's strings carry the new
`about`/`entity` schema); `target/release/mecha-graph` rebuilt for the
01:30Z nightly, which execs that path. Restarted, each confirmed active
from `systemctl --user` here: mecha-slack, mecha-triggers, mecha-drain
(15:29:57Z), mecha-serve (15:31:47Z), mecha-voice-worker (15:37:37Z — the
worker.py on disk hashes to `d818fa3`, identical to
`origin/main:scripts/voice/worker.py`, so the +174-line worker is what
runs). Not restarted, correctly: mecha-parakeet (active since
2026-08-24; `parakeet_server.py` unchanged). The web dist rebuilt and deployed — verified: `[web] assets` in
`~/.mecha/config.toml` is `~/.mecha/web/dist`, deliberately not a repo
path (production once served from a session worktree that was later
cleaned), and that directory holds `index-NFyEeisJ.js` at 15:31Z; the
repo's own `web/dist` still holds `index-cix-ATEa.js`, which is expected
and is the trap the path exists to create — this lane looked there first.
The musl bench binary is still 2026-09-03 11:00Z (verified), so a
scorecard run now measures old code. Reported by mecha-83 and not
verified from this lane: factory client and droplet already 0.2.8. PR #6's review residue
is mecha-graph issue #8.** What it built is in
`HISTORY.md` under this date: `situation.rs`, the situation on every new
reflection, `scope` on `Rule` assigned by the harness from the batch's shared
keys, one learner call per focus-tool batch, the loader matching scope
against the run's registry (`rules_carried_for`), and `RunConfig::rules_hash`
+ `rule_ids` beside `RunStats::delivered`. **Open from item 3, named in the
§17.4 built note:** mid-run delivery on a recurring condition (§17.7 item 2
keeps it off by default until the null-step and restart counters are read),
the situation backfill (§17.7 item 6 — **built 2026-09-04 night
as `mecha reflect --backfill-situations`, `feat/situation-backfill`;
the owner ran the write 2026-09-04 23:12Z: 37 of 45 recomputed, 8 absent
with reasons, learning-store commit `5767dc4`**), and
surface and workspace as *scope* keys — **both matched since
2026-09-07** (#209, #210; the evening paragraph above has what is still
open from them), each recorded as what `prepare` matched rather than what
the session was. The twelve
live rules on this machine are unscoped and load everywhere as before, until
the standing batch rewrites them; the first scoped rule appears when a
region batch of new reflections learns.

**2026-09-04 — the owner's rulings of 2026-09-03 are recorded (§17, PR #161)
and §17.6's first sprint is built as #162, stacked on it; both since merged.**
What #162 built is in `HISTORY.md` under this date: sensored charter lines
(five kinds, each with a reader), the `serves: charter:<id>` ask on the
prompt block, the attribution join in `of_session`, and the relevance gate —
`Affect::Distress` on every free-readout negative, `Pride` for a delivery
against a charter line the loaded charter contains. **Paragraphs below that
say the label is `Neutral` on every session, that `Pride` is genuinely
unbuilt, or that no session names a goal are true of the corpus as measured
and stop being true of the derivation when #162 merges** — they are kept as
the measurement they were. **Open, in the order §17.6 sets** (item 3 is
#168 above, its merge condition met in the same change): §11.1's later phases —
the per-line readings, the line-specific guilt, the doctor's owner
thresholds, the editor's reading and the replay tiebreak are #176 and its
follow-up above, leaving `board_overdue`/`cost` as kinds once a reader
exists; item 4,
measuring the appraiser at scale (zero build — and #160 has since reported
169 of 169 "nothing further", so retire-or-refeed is the actual question);
item 5, the audit lane's declared check. **The exit for item 1 is not
measurable on this machine yet**: the live charter has seven lines and no
sensor, so `sessions appraise` will print "no charter line carries a
sensor" beside a zero until the owner adds one — and an older binary on the
other machine would then run *un-chartered*, not refuse, until updated
(`mecha doctor` reports it). #157's `APPRAISAL-RESEARCH.md` §1.7 "label
neutral on 169 of 169" was measured by 0.1.17 and would read `distress` on
the 24 signed sessions under #162 — expected, not a conflict (mecha-2d's
check).

`docs/GOAL-SYSTEM-DESIGN.md` is the authority and carries a status header
saying which rungs shipped. The arc's premise, which is what makes the rest
follow: **every evaluative signal mecha had was a cost or a correction**, so a
run could be recorded as having gone badly and never as having gone well.

Rungs 0–6, rung 7's observation half, and rung 7's quarantined appraiser
(`--appraise`, below) are in `main`. **Rung 7 shipped in full on 2026-08-28**
with the model half of step appraisal (§5.5's escalation) — see below. So are
rung 9 (episode tagging + gossip seeding, PRs #97/#98 — landed by another
lane; not re-verified in this entry) and rung 10 (PR #100, 2026-08-28): the
charter (`mecha-core/src/charter.rs`, `mecha-cli/src/commands/charter.rs`)
and the homeostat's aggregate into `diagnose::Evidence` shipped as designed,
and anticipated guilt (`mecha-core/src/guilt.rs`) shipped **as a recorded
sensor only** — `Homeostat::anticipated_guilt`, with no behavioural consumer,
on the same observation-first precedent the appraiser above and boredom both
used (superseded by 1f, #302: guilt is now per commitment and read by
`planning::Decision::assess`, and the scalar is their maximum). Rung 10 landed ahead of rung 8 in build order on purpose: the charter
and the guilt sensor depend on neither the probe nor the label (see the
corrected caution below). Everything through rung 6 has no model in it, which
is §14's ordering and not a coincidence — the appraiser was the first thing
here that spends a model call at all, on the observation-first shape every
other rung took: offline, budgeted, left without a store until a real corpus
says it earns one.

Step escalation is different in kind — it is a *live* concern (a step's plan
action has to reach the same run before it wastes more turns, so it runs
inside `agent.rs`'s loop rather than as a CLI pass) but the same posture on
cost: off by default (`[agent] step_escalation`, `--no-step-escalation`,
forced off under `mecha eval`), since the pre-filter's thresholds (span ≥3×
the plan's other completed steps' mean, floor of 6 calls; a
verification-claiming step with no verify-shaped call in its span) are argued
rather than measured. Verified live against the local model: a deliberately
oversized step correctly drove the quarantined call, which judged the size
intentional rather than a decomposition problem, and its reasoning never
reached the recorded transcript — only the closed `accept`/`revise_plan`
verdict can, and only as a fully templated nudge.

**And rung 8 shipped after rung 10 too** (PRs #99, #103, merged 2026-08-28,
this entry's own work) — the last rung to land against the caution below,
by the same kind of explicit owner ruling rung 10 landed under: the corpus
still said the affect label was degenerate at build time, and building
anyway was the call that the mechanism is worth having correct independent
of how interesting today's label is, not that the caution's underlying
argument was wrong. Two pieces:

- **§5.4, goal-closure appraisal.** The trigger is `tasks set --status
  done|dropped` (`mecha-cli/src/commands/tasks.rs`'s `is_fresh_closure`),
  which every surface that mutates a task's status already shells out to —
  the TUI's `/tasks` modal, the web board, and Slack's Done tap — so hooking
  there covers all of them for free, and D6 (the agent may not close its own
  task) holds for every **registered** tool: no name on any run's tool
  surface reaches this code path (`RunContext::withheld` is a dispatch-seam
  check, not a process boundary). That is narrower than "holds
  structurally" — `shell` is universal and ARCHITECTURE.md already documents
  taint tracking's own blind spot inside a command, so a shell-capable run
  invoking `mecha tasks set --status done` as a subprocess is the same known
  gap, inherited here rather than introduced by it. A narrower, second gap —
  `kg_task_update` on an ordinary run's tool surface closing a task
  directly, bypassing `is_fresh_closure` and the appraisal — **closed in
  #112 (2026-08-29)**: `closure_guard::ClosedStatusGuard` wraps the tool on
  every model-facing registry (`setup::build`, inherited by subagents via a
  clone-site belt), refusing exactly a `status` of `done`/`dropped`;
  presence is a trait answer (`Tool::guards_closures`) a wire tool cannot
  fake, and `closure_guard::verify` makes an unguarded surface a startup
  error. The `shell: mecha tasks set` residue *appraises* and so stays
  honest; the remaining true bypasses (an out-of-band graph writer, an
  `[outbox]`-routed release) are documented on `appraise_closure`. `appraise_closure`
  resolves the task's linked session (D9),
  builds an `Appraisal` the same four-step way `mecha sessions appraise`
  does for one session instead of a whole-store scan, and prints the label
  to the owner on stderr — never stdout, which Slack's Done tap parses whole
  as one JSON document. On a non-`Neutral` label it stages exactly one
  follow-up task via `kg_task_create`, composed only from typed fields (the
  label, the channel names, the closed task's **id** — never its **name**,
  which `mail task` can default to a raw email subject line ARCHITECTURE.md
  already documents as untrusted). **The follow-up gate is `done`-only,
  never `dropped`** (`worth_a_follow_up`) — found in review after the first
  cut gated on the label alone, which put a "Revisit" task back on the board
  for a run the owner had explicitly walked away from. §5.4's own framing is
  "the owner took it *anyway*"; a drop is the owner not taking it.
  **Updated 2026-09-25 by appraisal-wiring 1b–1c** (HISTORY, 2026-09-24/25):
  `is_fresh_closure` is gone (`closure::classify` decides a move from the
  row read before it); a run with nobody present is refused rather than
  appraised, whatever route it takes (`closure::decide`, the shell registry);
  the graph TUI closes through `tasks set` when `[board] close_through` is
  set; and the readout no longer depends on stderr, because the web board
  (`serve::board::closure_readout`), the TUI and Slack read it back from the
  closure record. **One limitation carried from the original entry is not
  re-verified since**: two closures of the same task landing together can
  both stage a follow-up (an extra advisory board item, never a lost task);
  Slack's `--only-open` now refuses the second of two taps, but a TUI
  keypress and a Slack tap that both read the row open were not tested.
- **§6.2, the readout surfaces.** `mecha_core::appraisal::live` is a new
  per-*run* sibling to `of_session` (which is per-*session*, for §5.4), and
  scopes interventions to one run's own message range (`run_started_at`)
  rather than the whole conversation, so an intervention from an earlier
  run in a resumed session never bleeds into a later clean one's reading.
  **It passes no drafts at all, on purpose** — `OutboxItem` carries
  timestamps rather than a message index, so there is no
  `run_started_at`-equivalent boundary to scope them by, and including
  every session-wide draft (the bug as first written) let a draft edited
  or sent clean turns *earlier* silently override a later run's own
  outcome. Three channels, not `of_session`'s four. **It reads a compacted
  run as `Neutral` outright**, not a
  partial signal computed with the interventions dropped — found in review
  that the naive version was backwards: `affect_of` reduces magnitude-first,
  so dropping a masking `Steer` can *unmask* a smaller raw error instead of
  staying silent, producing a louder label than an uncompacted run of the
  same fixture would show. Wired to three surfaces: the TUI status-strip
  badge (`tui/mod.rs`, showing nothing on `Neutral`), a `WireEvent::Affect`
  on `mecha serve`'s SSE stream tinting the web logo (`Chat.svelte` — a CSS
  `outline`, not a fill, after the first cut violated `brand.md`'s "hazard
  amber never fills an area" rule), and a real per-*answer* voice TTS
  `cfg_weight` nudge. The voice half needed one new piece of plumbing: a
  loopback `GET /v1/mecha-affect` route in `mecha-cli/src/voice/mod.rs`
  (cloned out from under its mutex before the socket write, not held across
  it), polled by `scripts/voice/worker.py`'s `LocalTTS` — latched once per
  answer in `on_turn_context_created`, the base `pipecat` class's own
  once-per-turn hook, after the first cut polled once per *sentence* against
  a set-and-overwrite cache and could switch tone mid-utterance. Logs every
  latch unconditionally (not only the ones that change the params), because
  a silently undispatched hook would otherwise read identical to "every
  session is neutral" — confirmed directly against the installed pipecat
  1.7.0 that the hook is real and dispatched, not assumed from this diff.
  **And it lags by one turn on purpose, the same disclosed-not-fixed shape
  as §5.4's two gaps above**: the latch fires while the turn that will
  *earn* the label is still streaming its own answer out, so what a call
  actually hears is the *previous* turn's mood applied to the current
  turn's words. Closing that would mean holding speech until the whole
  answer is known, which defeats the point of streaming — `LocalTTS.
  on_turn_context_created`'s own docstring in `worker.py` says so.

Both PRs together took **nine rounds of automated review** (Claude's own PR
bot plus one independent Codex pass) to reach that state, catching — beyond
what is described above — a percent-encoding bug that made the voice readout
inert end to end, a retry that could duplicate a task, a redundant MCP
server startup on every status change, a path-traversal guard
(`is_bare_path_component`, using `std::path::Component::Normal` rather than
a denylist) for a board-writable field reaching a bare `dir.join` — the same
vulnerability shape independently found and fixed in `serve/board.rs` as the
sibling PR #103 — and, twice, a doc comment asserting something about the
code (once about the compaction guard's own safety direction, once about
whether `board.rs`'s copy of the join was already guarded) that turned out
to be false against the tree. Full detail belongs in `HISTORY.md`, not
repeated here.

**Open now:**

- **2026-09-02 — the appraisal review, phase A, phase B and the prediction
  record are on `main`** (#140 at `15c628d`, #141 at `49166e3`).
  `docs/APPRAISAL-RESEARCH.md` is the review (corpus measured live, two
  literature passes, a ranked change list); its §3.1, §3.2, §3.7 and §3.11
  carry *Built* notes naming every symbol, and `ARCHITECTURE.md`'s
  goal-system section carries the invariants. The finding that reordered
  the plan: the label gated on `controllable` (a paid replay) and discarded
  the sign every error carries — 22 owner-rejected drafts all read
  `Neutral`. Built: `appraisal::Valence`/`Readout`/`live_readout` shown on
  the TUI badge and a Slack context line as a number and on the web chip
  as a two-sided bar (the owner's per-surface ruling); `session::SessionKind`
  on the meta record with `MECHA_SESSION_KIND=test` and `--kind` /
  `--include-tests` on the three corpus readouts (46 of 143 appraised
  sessions were dev smoke runs — old rows stay unknown); a ceiling as the
  owner's own limit (`Agency::Owner`, label `Neutral`, `-0.5` on the
  valence) with `Appraisal::cut_short` keeping the closure follow-up alive;
  and the record half of the audit lane's §3.11 spec — `TodoItem::{expect,
  check, expect_calls}`, the frozen check with a tamper echo,
  `step::CHECK_TRACE`, `Work::{checks_declared, checks_passed}`,
  `Finding::CheckFailed`, `RunStats::{checks_declared, checks_passed}`, a
  failed check signed `-1.0`/`Own` in `of_session`, and
  `learning::Trigger::Mismatch` as an initially unused wire word (the producer
  and grounded reflection are now implemented; see HISTORY, 2026-09-10). Re-read
  the same day with the branch binary: **18 of 143 sessions signed,
  `+12.0 −19.5` across them, label `neutral` on all 143.** Four owner
  rulings recorded in the research doc and this session: valence per
  surface as above; cancel-then-re-prompt **is** a steer; a model-judged
  follow-up **may** be a channel; charter lines **may** carry owner-written
  sensors (with the seven containments §3.6/§3.11 of the review's reply
  name — never a `Metric`, never in the prompt, id-join attribution, doctor
  reports saturation, the editor shows the reading; designed since at
  `GOAL-SYSTEM-DESIGN.md` §11.1). **Open, in order:** phase B's leftovers — the
  three trajectory counters and the trigger read receipt; phase C — the
  general eval sampler and per-kind retrieval prior; the remaining
  `board_overdue` and `cost` charter sensors; the tamper count folded into
  `RunStats`; and the experiments and ablations the owner asked for now
  that this round has landed (`EXPERIMENT-DESIGN.md`, structural switches
  forced off under `mecha eval`, never a prompt). The corpus numbers in
  the rest of this section (119 of 120, 120 of 459) are the rung 7
  measurement and are superseded by the valence read above for any
  decision about what to build next. **Deploy note:** `WireEvent::Affect`
  is now sent for a `neutral` label with a signed valence, and a page
  served from a stale `web/dist` sets the chip to `ev.label`
  unconditionally — it will read a literal `neutral` until the bundle is
  rebuilt (update skill surface 1b).
  **Phase B followed the same evening, as #141**: `SessionRecords` with a
  per-store short flag that lands on the record as `Appraisal::partial`,
  `Channel::Commitment` (questions answered or abandoned, a triaged request
  closed with nothing sent, a run that shortened the owner's queue — net of
  what the owner gave up on, `Depth::given_up`), judged follow-ups from
  `reflections.jsonl` as `Intervention` errors on clean provenance only,
  `guilt::with_backlogs` folding level, delta and relief from one pair of
  reads with the relief in its own field. Re-read after review, before the
  give-up counter: **27 of 144 sessions signed, `+16.5 −34.5`**.

- **Rung 7's measurement came back, and it decides what to build next.**
  `mecha sessions appraise` over the live store: 459 sessions read, **120
  appraised, 119 signed goal errors recorded across two channels, and 100% of
  the labels neutral** (2026-08-27). Eleven of the errors are positive — a
  draft the owner read and sent unchanged — which is the one signal in this
  system that says something went well and had never been counted anywhere.

  Nothing is broken: every label that could have fired needs a dimension
  nothing measures, and `appraisal.rs` names which rung buys which. What the
  corpus adds to that table is a **build order**. A counterfactual verdict is
  what gives an intervention error a label at all, and interventions are 102 of
  the 119 (**but see reach, below — the operative figure is 13**); the charter
  — §14's rung 10 — buys only the eleven positive ones. So
  if the readout is the goal, the probe is the cheaper half and should come
  first. That is a change to §14's order, argued from a measurement rather than
  from the design.

  **Three things narrow that, found on 2026-08-27 by building the probe. Read
  them before acting on the paragraph above.** They are separate quantities and
  were fused in the original claim:

  1. **Reach.** A probe can only address a `steer` or a `denial` — a
     `followup` is a later user turn, and removing it does not leave a run that
     would have got there anyway, which is why `validate` reaches followups
     with a judge instead. Most interventions are followups, so the probe
     addresses **13 of the 102**, not all of them. A structural ceiling, not a
     budget.
  2. **Yield.** Of those 13, **12 come back inconclusive** — the replay
     departs before reaching the intervention. See the validation section
     below; the cause is found and the fix is in, but it recovers nothing
     already recorded.
  3. **Neither branch of the comparison was ever measured.** The charter's
     eleven positive errors do not become `Pride` just because a charter
     exists — `Pride` is *against a charter line*, and **no session in the
     store names a goal at all**. `GoalError.goal` is always `None`, so
     frustration is structurally unreachable too. The reordering may still be
     right; it was argued from one number that was never checked and one that
     was wrong.

- **`serves:` has never carried a value in production, including in the runs it
  was built for.** 112 of 120 appraised sessions wrote a plan; **0 named what
  it serves** — and 15 of them are delegated task runs (`task-d063fe34` ×11 and
  two others), which is the case §2's *one list, one task* argument is about.
  The field is in the `todo` schema marked "Optional", and nothing in a
  delegated run's seed tells the model the task uid or asks for one. The seed
  already builds its prompt from the board record, so this is a sentence in
  `tasks.rs` rather than a design question — and until it lands, two of the
  eleven affect labels are unreachable for a reason that is neither the probe
  nor the charter.

  **Fixed 2026-08-27, and the diagnosis is narrower than the paragraph above
  states.** `TodoTool::description` already told the model to pass `serves`
  when work serves a task — all 15 delegated runs above carried that
  instruction *and* this task's own id on the seed's `Id:` line, and still
  wrote nothing. So the gap was not "nobody was ever told"; it was that
  nothing bound the schema's generic reminder to *this run's specific* id.
  Both delegated postures (`work_prompt`, `discuss_prompt` in `tasks.rs`) now
  do that binding explicitly, using the id already in the seed — nothing new
  is fetched or paraphrased. **Caught on review** (#92): the first cut of
  this sentence repeated the "nobody was told" framing the code comment and
  CHANGELOG entry originally used, which the schema text already
  contradicted.

  **Whether the narrower fix moves the number is unmeasured, and the 120
  sessions already appraised stay at 0 regardless** — this changes what
  future delegated runs write, not what past ones did, so the next honest
  read of `serves:` coverage needs sessions recorded after this lands, same
  as the surface fix below.

  **And `sessions appraise` reported that zero by construction**, which is the
  sharper half: it passed `&[]` for goals unconditionally, so the command built
  to measure whether the labels were degenerate could never have reported
  anything but zero goals. Absent and zero conflated inside the instrument.
  **Fixed and confirmed in `main` as of `acceaea` (part of #88, merged
  2026-08-27T19:47:23Z)** — verified by reading `commands/sessions.rs` at
  the current tip rather than trusting an earlier claim about it: `appraise`
  now calls `TodoTool::plan_from_transcript` on the loaded messages and
  passes the real goal through. This superseded an earlier, narrower fix
  (`plan_from_transcript` on `feat/appraisal-probe` at `efaa4b9`) written
  independently by the same review pass that fixed the `Frustration`
  mislabelling bug below — the two landed together because both touch
  `of_session`'s goal handling. **#91 has since merged too** (`f0ca8ca`,
  2026-08-27T20:41:57Z) — `efaa4b9` is an ancestor of `main` now — but its
  `named_a_goal` counter and `· 0 named a goal` print line did not survive:
  confirmed absent from the current tree by grep, same as before #91
  merged. Presumably dropped resolving overlap with #88's independent fix,
  since both touch the same call site. **Rebuilt and shipped in #111
  (2026-08-29)**: `appraise` derives `named_a_goal` from the assembled
  appraisals and prints the `N of M named a goal (\`serves:\`)` line, with
  a matching JSON field — verified by asking the installed artifact
  (`mecha sessions appraise --json` carries `named_a_goal`). `serves:`
  coverage since the seed-binding fix is *still unmeasured for delegated
  runs* — as of 2026-08-28 evening, zero delegated runs had happened since
  it landed, so the honest read still waits on one.

  **A second, more consequential bug was fixed in the same pass, and already
  landed** (`acceaea`, #88's review — this is a record of what shipped, not
  an open finding). `of_session` had cloned `goals.first()` onto every error,
  so `Frustration`'s actual definition — *repeated negative error, one goal,
  self-agency* — degenerated to *any two negative errors, once a session has
  a goal at all*, and the check ran before agency/exposure and could mask a
  more informative label (a turn-ceiling failure alongside an embarrassing
  rewritten draft would have reported `Frustration` and hidden both facts).
  The fix is in `affect_of` now: the `repeated` check is filtered to
  `Agency::Own` and grouped by `error_kind` (`Channel` plus, for a
  `Cite::Counter`, the counter's own name), which restores the real
  definition and keeps the rank comparison from burying an exposed error.
  Recorded here because it changes what "the labels resolve now" will
  actually mean the next time `sessions appraise` runs with goals present —
  which is what this PR's own `serves:` seed fix starts making possible —
  and because it was latent until something populated goals widely enough to
  reach it, so a reader might otherwise assume it is still open. It is not;
  check `affect_of` before re-deriving it.

  **Two corrections to that, from the lane building the probe** (`mecha-80`,
  2026-08-27; its probe-specific work is **#91**, merged (`f0ca8ca`) — the
  counts below are theirs and are not independently reproduced here):

  - **The probe does not reach all 102.** Most interventions are `followup` —
    a later user turn rather than text riding with tool results — and there is
    no counterfactual to drive, because removing a later turn does not leave a
    run that would have got there anyway. That is why `validate` reaches
    followups with a judge instead. A structural ceiling, not a budget, and it
    shrinks the probe's share of the readout accordingly.

- **Affect-driven consumption still needs a useful signal.** Interactive
  validation's surface-only stub and recorded-surface reconstruction are built;
  see Validation below and HISTORY. Their existence does not establish that
  affect-ranked replay or review queues improve decisions. Keep those consumption
  questions separate from recording affect metadata; sibling graph queue ordering
  was not reverified in this source sweep.

- **The quarantined appraiser (§5.1) shipped 2026-08-27** — no tools, no
  conversation, typed output, offline via `mecha sessions appraise --appraise`
  (`mecha-core/src/appraisal.rs`'s `AppraiserEvidence`/`appraise_with_model`/
  `apply_appraiser`, `mecha-cli/src/appraiser_pass.rs` for the budget and
  tally, same shape as `--probe`). It reads one already-built `Appraisal`'s
  numbers only — never the transcript, an intervention's text, or a draft's
  body — and returns one more signed `GoalError` (`Channel::Appraisal`,
  `Cite::Appraiser`) or "nothing further", which is the ordinary, correct
  answer and is tallied apart from a budget running out. Smoke tested live
  against 3 real sessions (all came back "nothing further" — too small a
  sample to be the corpus measurement rung 7's observation half already took
  at 120 sessions); running `--appraise` at that scale is the natural next
  step, and it is what decides whether the appraisal **store** now earns its
  place, per this rung's own build note in `GOAL-SYSTEM-DESIGN.md`.

  **The model half of step appraisal shipped 2026-08-28, closing rung 7.**
  Unlike the appraiser it is a live concern, not an offline pass: `agent.rs`'s
  own loop reads a new `ToolCtx::step_escalation` slot (`compact_requested`'s
  exact shape) that `tool/todo.rs`'s `Tracked` writes into when a landed
  step's span is either a clear outlier against the plan's other completed
  steps (≥3× their mean, floor 6 calls, ≥2 siblings to compare against) or
  claims a verification its calls never made (`step::looks_like_verification`,
  a `Work`/`Span` counter beside `calls`/`failed`/`refused`). One quarantined
  call (`Agent::escalate_step`, routed through the same cancellable
  `self.complete()` `compact()` uses, so it honours the run's cancellation
  token and its tokens land in `RunStats`) settles it; the verdict is a closed
  `accept`/`revise_plan`, folded into the turn via `append_user_text`
  exactly where boredom's notices land. The step's own text rides in the
  call — it is this same model's own prior plan output, already trusted
  in-context every turn, unlike the appraiser's numbers-only evidence — but
  the model's free-text reasoning about it never reaches the transcript:
  logged at `debug` only, on `frontdoor`'s "a paraphrase of an injection is
  the injection rearranged" rule, since a model's paraphrase of text it just
  read is the same risk arriving through the one channel that re-enters
  context. Off by default (`[agent] step_escalation`,
  `--no-step-escalation`, forced off under `mecha eval`) on
  `compact_at_tokens`'s posture — the pre-filter's thresholds are argued,
  not measured, and this is the first spend inside the run itself rather
  than a CLI pass. Verified live against the local model: a deliberately
  oversized step drove the call, which correctly judged the size
  intentional rather than a decomposition problem, and confirmed by reading
  the recorded transcript that the reasoning never landed in it — only the
  tally would have.

  Still no store for either channel, on the same argument: what either
  produces is a verdict that needs keeping and not an appraisal, and the
  assembled record stays derivable regardless. `runlog`'s rule and a
  correction to §10.

- **Rung 6 shipped with two gaps that are stated reasons, not sequencing.**
  Both are named in `GOAL-SYSTEM-DESIGN.md` §14 rung 6 and in the modules
  themselves, so neither is rediscovered as an oversight.
  - **Step appraisal reads two of §5.5's five signals** (`step.rs`). The two
    shipped are facts about the span — nothing was attempted, and the last
    attempt did not succeed. Of the three absent, one turned out to belong to
    boredom and is built there; the other two — a span far longer than its
    siblings, a verify-shaped call that passed — each need a threshold nobody
    has measured here or a guess about what a call meant, and the escalation
    that would settle an ambiguous span is rung 7's.
  - **Boredom's rung 2 — consult — is unbuilt** (`boredom.rs`), because
    neither half can be reached: a §7.4 marker does not exist at all, and
    while a skill does, nothing in the `Tool` trait identifies the tool that
    loads one. `narrows_surface_to` answers `None` until a skill is already
    loaded, so it recognises the state the notice exists to escape only after
    the escape has been taken. `Tool::runs_a_fresh_conversation` — added for
    rung 3, fourth in the family with `carried_state`, `fixed_workspace` and
    `narrows_surface_to` — is the shape closing it would take.

- **Nothing has measured rung 6 yet, and the sensor is now there to do it.**
  `RunStats::boredom_notices` and `Corpus::boredom_rate` landed with it and
  `mecha sessions health` prints a `went nowhere` line; as of 2026-08-27 it
  prints a dash, because no run in the store predates nothing — the sensor is
  newer than every row. **Every threshold in `boredom.rs` was argued rather
  than measured** — three identical outcomes, six, three notices a run — and
  the same is true of `step.rs`'s silence on the common path. What to look for
  once a corpus exists: a boredom rate near zero means the constants are too
  slow to be worth the mechanism, and one near one means the transcript is
  mostly the harness talking about the harness. Neither is visible any other
  way.

- **Rung 9's first two pieces shipped 2026-08-27/28** (§10, §10.1 —
  `appraisal::for_session` (`mecha-core/src/appraisal.rs`) is now the
  one assembly `mecha sessions appraise` and `mecha distill`'s episode
  tagging both call; `distill::upsert_args` (`mecha-core/src/distill.rs`)
  writes `meta.affect`/`meta.goal_errors` onto the pushed pkg episode, not
  gated on taint, and the quarantined `Distiller` now also extracts
  `Surprise { predicted, actual, about }` — gated like a correction, printed
  by `mecha distill` for a human to chase with `mecha gossip --entity
  <about>`, never auto-run. See HISTORY's 2026-08-27/28 entry for the
  four-round review saga on top of it). **Review-queue salience — the rest
  of §10 — is still unbuilt**: it needs mecha-graph (now the public
  `~/Github/mecha-graph`, a different codebase mecha only reaches through the
  MCP tool surface) to read `meta.affect`/`meta.goal_errors` back and reorder
  its review queue on them. Re-checked 2026-09-24: nothing in mecha-graph's
  core, MCP server or CLI reads either field, and the user docs
  (`features/memory/distillation.md`) now say they are recorded and unread.
  Not started, and not scoped beyond `GOAL-SYSTEM-DESIGN.md` §10's own
  paragraph naming it. (Rung 10, the charter, landed as #100; rung 8 landed as #99 and
  #103 — see the summary paragraph above for what shipped.)

**Two things named rather than done**, recorded so they are not rediscovered
as oversights. (The third — context pressure absent from `Homeostat` — shipped:
`peak_prompt_tokens` and `peak_context_pressure` on `Homeostat`.)

- **`/queues` still walks the stores itself.** `backlog.rs` is the shared walk
  and the homeostat uses it, but rewiring `mecha review`'s `collect_queues`
  (`commands/review.rs`) onto it needs either a wider `Backlog` or the loss
  of its per-item detail lines (*"3 drafted with the trifecta armed"*). That is
  a design choice, not a mechanical port. Doctor is deliberately further out —
  its per-store error isolation is load-bearing.
- **`/slots` is not sampled.** It is the best load signal available —
  occupancy directly rather than by proxy, and a second witness to prompt-cache
  reuse that `cache_lens` cannot get — but nothing reads it yet, and a sensor
  with no consumer should not put an HTTP call in the path of every run's
  start. `homeostat.rs` says so at the point where it would go.

**A session resumed from disk starts unanchored.** The pressure series now
survives a run boundary, so chat and the TUI predict from the first turn — but
a transcript records what runs cost *in total* and never what the last request
weighed, so a resumed session predicts from its second turn on. Closing it
means recording a last-prompt-size beside `peak_prompt_tokens`; cheap, and
nothing depends on it yet. Verified still open 2026-08-27: no `last_prompt_*`
field exists.

**And a step whose span crosses that same boundary gets no reading at all.**
`step.rs` differences the run's own trace, which restarts with the run, so a
mark taken in an earlier run is *unmeasurable* rather than empty — deliberately,
since the arithmetic alone would saturate to zero and announce the null step on
the commonest shape chat has. It is the same missing anchor as the item above,
one mechanism over, and a conversation-scoped work counter would close both.

**The compaction threshold is still a default nobody chose, and only half of
it is fixable by machine.** `AgentConfig::compact_at` derives two thirds of
the window, so the live providers sit at 173,015 (262,144) and 21,626
(32,768). Measured at `max_tokens = 8192`, the worst un-priced tail is 8,192
reply tokens plus the output budget — 16,192 at 262k against 89,129 of margin
(5.5× oversized), and 12,288 at 32k against 11,142 (**negative by ~1,100**).
Predictive compaction fixes the 32k side, because that overflow happens
between the check and the next request whoever decided. It may not fix the
other: §7.3 forbids relief compacting late, so no disposition may argue for
holding more context, and lowering the 262k threshold stays a person setting a
number. Left unset deliberately — but a reader should know it is a default
rather than a decision, and that the arithmetic above says the constant is
wrong in *both* directions.

**Not to be re-litigated** (all argued in the design): decomposition runs
downward and appraisal upward; the affect label is derived, never
self-reported; affect may only *narrow*, so a disposition is a monotone layer
above a structural check and never a replacement for one; and affect is a
priority function, never an objective.

### Validation — the probes run, grade, and feed an autonomous loop

The 2026-08-27 arc got the probes *running* (the `surface_only` registry for
front-end-only tools, `surface.rs` + `tools_hash`); the 2026-08-29/30 arc got
them *grading*. The full story of both is in HISTORY under those dates. What
is true now:

- **Counterfactual probes branch** (`counterfactual::branch_at` +
  `replay_run::drive_branch`): the recorded prefix is resubmitted verbatim,
  steering text stripped, and the model samples only the continuation — so
  "diverged before the steer point", which ate 11 of 12 steer probes on the
  first full pass, is structurally impossible. Measured after: **0
  inconclusive, 12 graded** (2026-08-29), and the first unattended nightly
  (2026-08-30 03:30) trace-graded all 3 of its steer probes.
- **The surface rebuilds from the blob now.** The rebuildability half that
  was open shipped: a recorded tool nothing today can construct becomes a
  spec stand-in from the `SurfaceStore` blob, and a recorded spec **wins
  over a live tool's reworded description** in the non-executing modes, so
  fidelity reads `Matches` instead of `Differs` wherever the blob exists.
  Recordings from before `tools_hash` stay unrecoverable, as `surface.rs`
  always said; the four reflections stranded on them (`google__*`, `pkg__*`
  pre-rename) are dropped with reasons, and `select_probe_corpus` now
  honours `dropped_at`.
- **Replay wrappers narrow egress to `None` under `Stop`/`Error`** — a
  replayed "send" sends nothing, and before this the trifecta interlock
  fired *inside* three of twelve arms, desyncing the cursor and grading a
  harness block as the model's failure.
- **The NoGo path has fired as one motion** (2026-08-30):
  `scripts/retirement-drill.sh` seeds a probationary bad rule into an
  isolated world and drives real probe passes to a conviction at the
  probation leash of 2 — and its first run found that the leash had been
  structurally unreachable (probation released on the very coverage its
  convictions ride in; fixed as
  `release_probation_when_measured_clean`). HISTORY has the story under
  2026-08-30; run the drill after touching validate, the bisection,
  tallies or the retirement scan.

**Open:**

- **Measure the restored followup path on fresh inputs.** Recorded tools now
  replay without execution, and incomplete/argument-divergent continuations remain
  inconclusive. Structural replay still cannot grade substantively improved work
  that takes a different valid path; artifact criteria are the next stronger label.
- **Separate repeated confirmation from independent evidence.** Attempt receipts
  prevent accidental identical reruns, but retirement still uses its existing
  regression-count rule. Repeated judgments, alternative windows and deliberately
  independent probes need a predeclared comparison before changing that policy.
- **Extend gossip measurement to representative graph evidence.** The controlled
  synthetic comparison uses the native protocol, equal allocated request ceilings,
  actual usage receipts and direct claim-ID audit attribution (status above).
  Four synthetic cases do not establish live-graph benefit, independent source
  origins, semantic-search coverage or complete proposition recall. Production
  `audit` still attaches origins only on exact grounded-statement matches. Those
  attribution and representative-coverage gaps remain open before changing nightly
  round allocation. The completed pilot found no extra peer source coverage and
  exposed wrong-person claims with valid quotes; evaluate identity-aware retrieval
  and admission against the frozen namesake case before crediting citation yield.
- **Give entity-targeted queue vetting its own execution path.**
  `commands::gossip::run` performs exploration and optional audit before fetching
  `pending_about` and calling `vet`. `vet_question` consumes only the candidate and
  origin evidence; the exchange does not enter the judgment. `VetArgs` currently
  selects by proposer/predicate, with no entity selector. An entity option backed
  by `pending_about` would let callers do that queue work without paying for an
  unused exchange. Preserve origin-only judging; measure exploration on its own
  outputs rather than crediting it with these independent verdicts.
- **Clean the harness corpus before judging tool budgets.** Explicit test sessions
  are excluded; historical unmarked smoke recordings still need defensible corpus
  classification. Unsupported effort and incomplete tails are now rejected, but
  neither fix supplies representative pairs or holdout power. The executable
  correction pilot now supplies a first artifact-graded comparison (see the
  scorecard above), but synthetic seed repeats do not close the coverage gap.
- **A steer pass is call-for-call.** Tracking the whole steered continuation
  under sampling biases toward `Fail`/`Fail`; both arms share the bias so
  the ledger's comparisons stand, but if improved/regressed stay rare
  across nights, grade a bounded window after the steer point instead.
  Decide from ledger data, not preemptively.

### Cheap, and worth doing first

- **Three tests flake under full-suite load and pass alone (2026-10-01).**
  #492 fixed one cause in `serve_lifecycle`'s helpers: two reserved ports
  dropped one by one, which macOS hands back as the same port, so serve
  bound one address twice (`Address already in use`, 49287 on #483 and
  #491). `folded_steering…` spawns through the same helpers and may share
  that cause; leave this item until it has run green a few times:
  `serve_lifecycle::folded_steering_is_acknowledged_once_and_recorded`
  (CI on #459, and local), `document_backends::a_cancelled_run_stops_a_layout_read_mid_page`
  (local), and `run_lifecycle::no_output_exit_removes_the_docker_mcp_container`
  (CI on #470; a 30 s wait). Each passed on re-run. No issue is filed yet;
  each is a timing bound the suite's load breaks.

- **The grounding arc's owed minors** — the last review pass of #245 and of
  #246, none at the fix-and-push bar, each verified against the tree before
  being left: `tui/mail.rs`'s meta-prefix list does not know `mail show`'s
  new `due:` / `dropped:` header lines, so the one line that prints a
  sender-authored span renders in body style; the ⚠ block in
  `tui/frontdoor.rs` pushes a `Line` without `.lines()`, so a `QuoteTooLong`
  entry carrying a newline renders a control glyph; `grounding::admit`'s
  rustdoc does not state its zero-floor case (the body comment and
  `carries_over`'s doc do); `Refusal::QuoteTooLong`'s doc closes by
  overstating what a 48-character ceiling buys — `dates_mentioned` has no
  count cap, so it is a 48×N verbatim channel, strictly narrower than
  before and not closed; the over-long span is stored unbounded in
  `DeadlineRefused.quote` when the reason is `QuoteTooLong` (the variant
  itself is fieldless — `DeadlineRefused` and `DeadlineRefusal` differ by
  one letter throughout this subsystem) and printed whole by `mail show`; `mecha
  mail correct --deadline none` prints "nothing changed" after it has
  settled a refusal, because `Store::correct` returns `Ok(Some(vec![]))`
  whether or not it wrote; and `gossip.rs`'s `set_cache_contended` comment
  still justifies itself with `-np 1`, which `scripts/start-moe-mtp.sh`
  replaced with `-np 4` on 2026-08-20 (the call is still right, the reason
  written down is not).

- **Rule on the `ask_user` decline wording** (measured 2026-08-30,
  deliberately unadopted — the source is restored to control). A/B, 5 runs x
  3 ambiguity cases per arm: dropping "If the task can be done without it,
  do it" and adding "do not search for it again" saved 3 turns on
  `ambiguous-rate` (13→10, zero variance) with 0 invention failures in all
  30 case-runs — but did **not** make the case pass (10 > the ≤8 check), so
  the wording is *a* cause of the thrash, not *the* cause. Unadopted because
  the control string is itself the winner of a prior measured A/B whose
  losing arm made the model invent a contractor name and rate, and 15 runs
  is weak evidence of no regression on a rare failure. Luke's call, unmade
  (`mecha-core/src/tool/ask.rs`, the decline text in `call`).

- **Rule on harness candidate `hc-20260828T033309-d83b`**
  (`context.auto_compact=true`, staged since 08-28, flagged unappliable —
  the key is outside the closed override set). Reject it, or decide the
  closed set grows; the loop rightly refuses to decide. `mecha harness
  list` shows it, and the diagnostician re-derives it nightly and is
  refused by canonical-spec comparison, which is the brake working but also
  a nightly reminder that a human ruling is owed.

- **Decide whether replayed reasoning stays unbounded.** As of 0.1.2 the
  OpenAI-compatible backend sends every `Block::Thinking` back, which is what
  the model's own template expects and what took the empty turns from 6/6 to
  0/6. The cost is bounded in *compute* — the prefix cache absorbs it, measured
  at better than 95% reuse — but not in *context*: on the 08-10 run the model
  averaged ~930 output tokens a turn, most of it reasoning, so an 80-turn trial
  carries roughly 75k extra tokens by the end. Against a 173,015 threshold that
  is survivable and it may bring compaction forward on long trials, trading a
  cheap failure (a wasted nudge turn) for an expensive one (a lossy summary).
  **The measurement that decides it is `expect.min_compactions` and the
  compaction counts in the relaunched benchmark's transcripts**; if those jump
  on the long trials, bound preservation to the last N assistant turns. Left
  unbounded on purpose until there is a number: it is the behaviour the model
  was trained with, and guessing a bound first would be tuning against nothing.
  Note this only became affordable at 262,144 — at the old 32k it would have
  been fatal, so the window raise and this fix are coupled.

- **Decide what the compaction threshold should be, now that it moved 8x on
  its own.** `AgentConfig::compact_at` derives `COMPACT_FRACTION` (0.66) of the
  window when `[agent] compact_at_tokens` is unset, so raising `-c` from 32768
  to 262144 took the threshold from 21,626 to **173,015** as a side effect
  nobody chose. Nothing is broken by it — prompt caching means a growing
  transcript is only prefilled at the delta — but a cache *miss* at that depth
  costs ~120s of prefill before the first token, and a model's useful context
  is generally shorter than its trained one, so a transcript allowed to reach
  173k may be answered worse than one compacted at 100k. **The arithmetic that
  should decide it is in the goal-system section above**, which measures the
  margin at both live window sizes and finds the constant wrong in *both*
  directions — and explains why only one of those is a disposition's to fix.
  Stated once there rather than twice, because two statements of an open
  question drift apart.

- **Re-baseline `ambiguity` and `long-horizon` at k=5.** No scorecard in
  `results/` records `runs: 5` outside the compaction arc, and these are the two
  tags whose single-run numbers move.

### Structural gaps

- **MCP resources are not implemented.** `mecha-core/src/mcp.rs` advertises
  `"capabilities": {}` and speaks only `tools/list` and `tools/call`. No
  `resources/list`, no `resources/read`. Whenever this is closed, resource
  content must be marked `.from_outside()` — it is third-party text by
  definition.
- **HTTP/SSE MCP transports.** `McpServerConfig` carries only `command`/`args`,
  so every server is a local process. Worth knowing before building it: none of
  the process confinement — `env_passthrough`, `sandbox`, per-server `network` —
  means anything for a remote endpoint, so the security story has to be
  rewritten rather than inherited.
- **Subagents cannot narrow the jail.** `SubagentProfile` narrows tools,
  `max_turns`, model, provider and `trusted_output`, but has no workspace field;
  `subagent.rs` passes the caller's `ToolCtx` verbatim, so a child's jail is
  always exactly its parent's. A subagent that should only read one directory
  cannot be expressed.


- **A seccomp layer on the sandbox.** Landlock itself shipped 2026-08-16
  (`Backend::Landlock`, `sandbox.rs` — no-privilege file confinement, hard
  ABI-3 floor, a preflight that plants a home file and requires the confined
  read to fail, and deliberately no egress narrowing because UDP is
  unrestrictable). What the research scoped and remains unbuilt is syscall
  filtering: no `seccomp` anywhere in `mecha-core/src/`. Also note this box
  stays on docker for `shell` anyway — docker's `network = false` earns the
  interlock relaxation that Landlock, honestly, cannot.
- **Automatic in-run convergence remains open — and the sound half of
  "verification" shipped as something else.** `Workflow::check_evidence`
  and `WorkflowStore::verify` now check explicit artifact content and confirmed
  delivery; Today rereads evidence and owner closure verifies again. These are
  workflow checks outside the agent loop. Declared `TodoItem::check` commands
  now execute on step completion through the normal tool policy and sandbox
  path in `Agent::run`; failed checks reopen the step. Since 2026-09-18
  `grounding` (HISTORY, same date) checks a model's *claims* referentially —
  does the cited span exist in what the run received — at the front door and
  in mail triage, which is the half of the literature that survives
  (`docs/VERIFICATION-RESEARCH.md`, second pass): a critic is refuted as a
  judge of quality and sound as a resolver of references. What remains open
  is a general task-level postcondition that gates acceptance of a model
  stop: `hooks::Event` is `PreTool | PostTool | SessionEnd` and only
  `pre_tool` can deny, so **nothing can refuse to let a run end** — the
  `Stop`-with-exit-2 every surveyed harness has. If a ralph-style loop is
  ever built, that gate is where its convergence test (a command's exit code,
  never a judge) has to live, and `step::CheckRequest` is reachable only from
  `todo.rs`, so a run that never plans cannot declare a check.
  `ArtifactCase::criterion_feedback` observes a bound fixture after the run;
  it does not turn final completion into an enforced convergence loop.

### The learning system

The arc is complete, **ungated, and running per session close** (2026-08-30,
PR #122 — Luke's 2026-08-19 ruling built): `learn --auto` measures by
counterfactual probe and disposes without staging — regression refused,
clean applied, ungradeable applied on probation with the 2-regression leash
(carried across consolidations, released only by the ledger). Retirement
applies nightly from the ledger with no human. First consolidation under it:
28 reflections → 12 live rules, after 25 days at zero. What follows is the
provenance history and the refinements still open. It had been producing
rules through the gated path since 2026-08-23. The provenance starvation measured on 2026-08-22 was resolved by
moving the evidence to the trusted side of the ruling rather than loosening
it: `learning::evidence_for` (`mecha-core/src/learning.rs`) hands the
reflector only user-typed words plus registry-owned tool names when coverage
cannot prove clean, `Evidence::UserTurns` records what was shown, and the
fail-closed gate is untouched — there is still no knob that lets a
full-context reflection out of an untrusted conversation. The
`--remine-untrusted` backfill recovered 11 lessons from the archive and the
store's first-ever proposal (5 rules) is staged; doctor's starved-learner
finding has cleared. The arc is in HISTORY under 2026-08-23.

What is missing beyond that is refinement:

- **The sliding window of recent raw reflections never shipped.** Prompt assembly
  chains user rules then consolidated rules; the third leg — a window of recent
  unconsolidated reflections — was designed and not built.
- **Unsolicited mid-run rule delivery remains off.** Goal-specific rules can
  now be retrieved on demand through `goal_context` (2026-09-09). `Rule::scope` exists (PR #168, merged
  2026-09-04) and `rules_carried_for` loads a scoped rule only into a
  run whose registry matches it. What is still missing is the §17.4
  *Delivery* half — one line on a tool's result the first time a recorded
  condition recurs, ruled off-by-default in `GOAL-SYSTEM-DESIGN.md` §17.7
  item 2. Consolidation widening and regional validation are implemented by
  `learning::finalize_region_rules` and `validate::cover_selection`.
- **Rules that are facts should graduate to pkg.** No classifier routes
  fact-shaped rules into `kg_upsert` as staged candidates; `distill.rs` pushes
  episodes only.
- **The positive signal now has one reader** — the appraiser
  (`appraisal.rs` folds `WritingOutcome::SentUnchanged` as positive
  evidence) — but the *learner* still ignores it: consolidation mines only
  edited-then-sent items, so "this voice was right" never reinforces a rule.
- **LEAP-in-production.** `learning::extract_mismatches` now mines verified
  criterion/check failures from clean, bound task sessions. Owner-registered
  `ArtifactCase::criteria` can supply field verdicts and pinned count context
  without passing gold answers to the reflector. A general sampler over graded
  eval cases and deployment on real owner-policy tasks remain open. Forecast
  overruns alone are observations, not evidence for new behavioral lessons.
- **The correction-rate query shipped** (`mecha learning-report`, plus
  `/api/settings/learning-report` and the web trend pane) — what remains is
  *reading* it: the pre-cutover baseline is thin, so the trend needs a few
  weeks of nights before "are interventions per session going down" has an
  answer worth acting on.
- **The CIPHER tier** — per-context preferences, embedded and retrieved top-k —
  exists as a comment and nothing else.

### Triggers

- **Automatic commitment capture remains open.** Owner-recorded commitments
  now have a source, counterparty, deadline and follow-up time in
  `workflow::Commitment`. `Workflow::tick`, called by the trigger tick, provides
  persistent in-app reminders with quiet hours, snoozing, daily deduplication and
  overdue prominence. Extraction from inbound SLAs or delivered messages,
  proposal acceptance, task-origin policy and recurring commitments remain
  unbuilt. Reminders do not autonomously resume agents or send messages.

- **Policy questions as a new `proposals` kind — not a third queue.**
  Ordinary unattended triggers can stage but cannot ask; delegated tasks
  already have `questions::ParkingAsker`. (2026-08-24 sharpened the premise without changing
  the conclusion: `Asker::ask_in` proves a *shared* agent can route a
  question to the right present human — the web surface does it — but
  unattended still means nobody to route to, which is what this item is
  about.) The elicitation that grows autonomy is *policy*
  questions that unblock a class, not per-item approvals. These belong in
  `mecha proposals` beside `rule` and `retirement`, because it is the same
  shape — mecha asks, the user decides, future behaviour changes — and because
  two review surfaces (`outbox` for what leaves, `proposals` for what changes
  behaviour) is a learnable morning routine where three is not. **The
  surface half arrived 2026-08-30 (#126)**: `serve/proposals.rs` +
  `Proposals.svelte` render the three existing stores (harness · rules ·
  graph entities) as one phone pane with read-gated decisions — so a new
  policy-question *kind* would get its cards for free; what remains open is
  the kind itself and the unattended run's path into it. Deliberately
  **not** called an inbox: ambiguous with the user's real one, and this queue is
  capped by design where an inbox is unbounded by definition. §3.1.
- **File watchers.** `Trigger` has no watcher kind. Needs debounce and a
  "what changed" payload injected into the prompt — the injection half got
  cheap on 2026-08-09: the mailbox delivery path (`mailbox.rs`) is exactly a
  labeled, taint-carrying prompt fold, so a watcher's payload can arrive as
  a message instead of needing new loop machinery.
- **Inbound webhooks.** Nothing listens, still. What *was* the interesting
  part — a payload arriving marked untrusted, the interlock applying to a
  prompt rather than a tool result — shipped with messaging on 2026-08-09:
  a webhook receiver is now just another writer into a mailbox with taint
  pre-set untrusted. What remains is only the listener itself and its
  authentication.

### Mail as a surface you work — built; what is open is judgement

**A send refused before any provider request settles itself — once the owner
vouches for the mail server.** #272 removed the common cause (a reply with no
`account`); the class is now handled by `fix/pre-dispatch-refusal`, which
builds `PROVENANCE-DESIGN.md` §3's convention: mecha-mail marks a refusal made
before any request (`mcp::Reply::refused` → `_meta` `mecha-factory.ai/dispatched:
false`), `McpClient::call_tool` believes it only from a server with `[[mcp]]
trust_result_claims = true` in the **global** config, and the release path
settles that attempt as not delivered (`OutboxStore::record_not_dispatched`)
instead of leaving it `check sent`. **Owed by the owner, not the code:** the
live `[[mcp]] name = "mail"` entry needs `trust_result_claims = true` for any
of this to apply — without it the claim is ignored and failed sends stay
unknown, exactly as before. Earlier text here said trusting the server's word
was sound because "the server is the sender"; that was too quick. A server
lying about it could cost a double send, which is why the claim is believed
only on the operator's explicit vouch, never by default and never from a
project layer.

**The mail half of the tool-boundary clock work is unbuilt.** #243 made a
stale date inexpressible in `calendar_list_events` and `calendar_freebusy`;
`mail_search` still asks the model to write the date itself (`after:YYYY/MM/DD`
for Gmail, `received>=YYYY-MM-DD` for Outlook, per its tool description) and
its answer carries no `as_of`, so "what came in today" from a run with a
stale date is answered faithfully for the wrong day. The pieces exist:
`time::resolve_bound` for the terms, `time::window_zone` for the zone,
`time::as_of` for the stamp. What is new is translating a resolved day into
each provider's query syntax, which is why it was not folded into #243.

**The calendar window's owed minors (#243/#267's last passes, none at the
fix-and-push bar).** A seven-day default window across a DST change now reads
`22:37-04:00 .. 21:37-05:00` — exactly 168 hours, correct, and easy to misread
as short; if it is worth a line, the place is `time::window_note`, not the
arithmetic. The unified server's `window_parameters_name_the_relative_vocabulary`
doc comment says "not only the unified server's" on the unified server. And
`eval/fixtures/mail_server.py` still answers an empty window with the old
`no events between …` line and resolves no relative terms — a stand-in with
its own clock, deliberately left, but a case that exercises `today` against it
would measure the fixture rather than the server.

**`docs/MAIL-UX-DESIGN.md` is the authority** and its **§7** is where the
remaining questions live. `docs/MAIL-CORPUS-RESEARCH.md` is the measurement
that reordered the plan — **gitignored**, on `OPERATIONS.md`'s split: the
lesson is here, the figures are not.

**Every phase the plan named is shipped.** Phases 1–3 landed 2026-08-18;
**phases 4′ through 6 landed on 2026-08-19 between 11:08 and 18:10**, in
commits that name them by number (`3547cb1` … `a34a1c2`). The arc is in
[`HISTORY.md`](HISTORY.md). Verified against source 2026-08-25:

| Phase | What it is | Evidence |
|---|---|---|
| 4′ pre-filter | Bulk + automated-sender rules ahead of the classifier, only ever producing `ignore`, reading the envelope and never the body | `mail_triage.rs:340` (`prefilter`), `:303` (`PrefilterRule`) |
| Corpus eval | The classifier graded offline against mail whose outcome is known | `commands/mail.rs:333` (`Eval`), `:1307`; `--sample/--seed/--prefilter-only/--out` |
| 4″ tasks + `needs-info` | A thread becomes a board task, or parks naming what is missing | `commands/mail.rs:1937` (`task`), `:2020` (`needs_info`) |
| 4‴ day two | The aged set as a store-side primitive, surfaced by the briefing | `commands/mail.rs:504` (`list`, `--aged --aged-hours --surface`); wired live in `~/.mecha/triggers/morning.toml:59` |
| 5 `/mail` | The queue as a modal, with forward finally bound | `tui/mail.rs:401` `t`, `:403` `n`, `:405` `r`, `:406` `f` |
| 6 corrections | Field-level corrections feeding the few-shot pool *and* `triage`-domain reflections | `mail_triage.rs:600` (`Correcting`), `:626` (`apply_correction`), `commands/mail.rs:1804` (`reflect`) |

`mecha mail score` (`commands/mail.rs:488`) grades the *live* store, which is a
different question from `eval`'s corpus and is deliberately a separate verb.

**What #246 (2026-09-18) leaves open**, beside the deadline check it added
(`ground_deadline`, `Verdict::deadline_quote`, `Verdict::deadline_refused` —
HISTORY, same date):

1. **A ruling that is the owner's**: whether `Record::for_privileged_run`
   should carry a typed "a deadline was claimed and dropped" — `reason` only,
   no date and no words — instead of plain `null`. As merged, a triage run
   reads "no due date" on precisely the threads that had one; the reason is a
   closed harness-authored enum, which is the argument that let the eval
   artefact carry it, but the choice widens what crosses the boundary and was
   deliberately not made from a review pass.
2. **`needs_body` does not escalate on a `QuoteNotInMessage` refusal**,
   though a snippet-first pass may refuse a quote the full body contains.
   Worth adding once the rate below is known, not before.
3. The web mail *list* shows no refusal: `serve/mail.rs`'s `Row` carries
   `deadline` and nothing about a dropped one, so a dropped deadline reads
   as no deadline — item 1's shape, one surface over. Both *thread* views
   already show it, because `serve/mail.rs::read` and the TUI's
   `spawn_mail_read` each render `mecha mail show`, which prints `dropped:`
   (found on review: an earlier draft of this item named both thread views
   as the gap, which would have sent a session to build a display that
   exists).
4. **The unmeasured rate that decides whether the label is ever read**: how
   often the local model quotes verbatim rather than paraphrasing is how
   often an *honest* deadline is dropped, and a label that mostly fires on
   honest cases stops being read — the failure `reads_like_instructions` was
   designed around. Read the first real sweep's `dropped due` lines
   (`MECHA_SESSION_KIND=test`) before touching `DEADLINE_QUOTE_MIN_CHARS` or
   the prompt. A second cause looks identical in the `QuoteNotInMessage`
   count — a quote spanning a hard line-wrap, since `admit` is literal — and
   the cheap discriminator is a second `admit` against the body with
   whitespace collapsed, counted separately: a quote that matches only after
   collapsing is a wrap, not a paraphrase. Tuning a floor against a conflated
   counter is how it gets set for the wrong mechanism.

**Two decisions recorded rather than left open**: tags are mecha's own and never
provider labels, and no mail parser belongs in mecha — the graph already ingests
`email.thread` episodes (`sources/mbox.rs`) with the bulk filter and the
`NEVER_AUTO` guard, so the live path pushes evidence through `kg_upsert` on the
`distill.rs` pattern and lets the graph extract. Push only `respond`/`notify`
buckets. **Front-door routing was the original phase 4 and is deleted**
(2026-08-19), along with `ROUTABLE_TYPES`, `is_routable` and
`Proposed::Frontdoor`. Do not rebuild it: `MAIL-UX-DESIGN.md` §1 has the five
reasons.

#### What is actually open

None of it is a phase. All of it is judgement, and **§7 of the design doc is
the authority** — restated here only far enough to be choosable:

- **The day-two age.** `--aged-hours` defaults to 30. The reply cliff falls at
  24 hours, but a briefing firing the morning after an evening email nags about
  something a working day old. §7.3 leans to one working day, and this is
  measurable against the corpus rather than pickable.
- **How `student-advising` is answered.** The largest category by a wide
  margin, and probably a *substitution* problem rather than an automation one —
  the same handful of questions (prerequisites, petitions, transfer credit),
  which is the profile of something a form or a published answer removes. §7.5,
  and the biggest single piece of the load.
- **Whether `meeting` earns a request kind.** Real volume and the *highest*
  reply rate of any category, which cuts both ways; structurally the greediest
  label, and the booking flow may already cover it. §7.4.
- **Retention on `~/.mecha/mail-triage/`.** Nothing prunes it. `mecha work
  clean` has the policy shape, but an archived verdict is also the eval fixture
  and the few-shot pool, so deleting costs what sweeping the work directory
  does not. §7.6.

**Local state in no repository**, and the next session will want it:

- The classify timer is installed at `~/.config/systemd/user/`.
- `~/.mecha/mail-triage/` holds **264 records — 222 from the campus account, 42 personal**
  (2026-08-25; personal was 0 until that date), classified across several
  binary generations, so `request_type` is not consistent across the store and
  the taxonomy changed again on 2026-08-19. It wants one `mecha mail classify
  --limit 50 --force` sweep before any measurement is taken from it — note the
  flag no longer names an account, and `--limit` is **per account**, so the
  sweep is twice the size it used to be. Five of those records carried
  `proposed: frontdoor` and now read as `none` — by design, not by damage.
- **The corpus is at `~/.mecha/mail-corpus/<account>.jsonl` (one per account)**,
  owner-only, outside the repo, `*.jsonl` gitignored so it cannot be staged.
  both accounts complete as of 2026-08-19. Do not re-fetch to re-run an
  analysis; do re-fetch if the window needs extending. The personal half was
  fetched twice — the first was truncated by a 500-per-month cap, now fixed and
  reported when reached.
- **The personal account is in the nightly as of 2026-08-25**, reversing the
  entry that stood here. The measurement behind the old conclusion was right —
  personal mail is far more machine-generated and carries almost no
  correspondence needing an answer — and the conclusion drawn from it was
  backwards. Machine-generated is exactly what the prefilter disposes of for
  free: the first both-account sweep read 100 threads, and **47 of the 51
  candidates were disposed without a model**, 4 reaching the classifier. The
  account excluded for being expensive is the cheap one. What remains true is
  the *reason* it was excluded originally — the Google grant's 7-day expiry —
  and that is now survivable rather than fatal; see the classify entry under
  Traps.

### TUI polish

- **Steering and queuing are the same key.** Enter starts a run when idle and
  steers one already going; there is no way to queue a follow-up instead.
- **No `/export` or copy.** `command::NAMES` lists the available commands
  (`tui/command.rs`, re-counted 2026-08-25 after `/entity` landed;
  twenty-four on 2026-08-24, twenty-one on 2026-08-21,
  after `/docs`, `/send` and `/remote-control`) and none of them get the
  transcript out. **OSC 52 is no longer the answer to assume.** `/docs` writes
  the link to the system clipboard that way (`tui/docs.rs`,
  `clipboard_escape`), and this file used to record it as the mechanism an
  export would use because the escape rides back down the SSH connection — but
  the 0.1.11 arc found no terminal acknowledges the write, which is why that
  release had to hand the mouse back and add `^s` selection mode instead. The
  working route off the screen today is a human selecting text, so an export
  wants a file, not a clipboard escape.
- **`NO_COLOR` is honoured only by the plain CLI renderer.** The TUI hardcodes
  colours inline; there is no semantic colour table.
- **No keymap configuration.**
- **The "is a modal open?" guard is a list maintained by memory.**
  `open_scoped_review` enumerates every modal field to decide whether something
  already owns the keyboard, so it is wrong the next time one is added — and it
  was wrong three times over, missing `/mail` and `/polls` from the day they
  shipped until 2026-08-20, which meant a run finishing under `/review now`
  opened `/outbox` *underneath* the visible modal and drove it with keys nobody
  could see. Fixed by adding the three names, which is the fix that will be
  needed again. The shape that ends it is one predicate the modals answer
  rather than a list of fields.
- **`pub const NAMES: [&str; N]` states its length twice.** The count is in the
  type, so adding a command means editing two places — and when two sessions
  add one each, the merge is textually *clean* and the array ends up one short,
  because both sides made the same `18 -> 19` edit on one line and git takes it
  once. It fails as a compile error rather than silently, which is the good
  news. `pub static NAMES: &[&str]` says it once; `iter()` and `contains()` are
  unchanged. Deliberately not done on 2026-08-20 with a second TUI arc in
  flight: changing that line would have traded a known one-character merge fix
  for an unknown conflict.
- **Six modals scroll their detail unclamped.** `/skills`, `/outbox`,
  `/frontdoor`, `/triggers`, `/polls` and `/doctor` `saturating_add` the offset
  with no upper bound, so you can scroll past the end into blank space. You can
  still reach everything, so this is "cannot tell where the end is" rather than
  hidden content — the reason it is listed and not fixed. `/tools`, `/tasks`
  and `/help` were given the measured form on 2026-08-20 (`line_count`, clamp
  to `drawn - visible`, hint only when `max_scroll > 0`) and are what to copy.
- **Captured log lines wait for the idle tick.** `logs.rs` drains at the top of
  the event loop, which fires every 200ms during a run but only every 60s at
  idle, so a warning with nothing else happening can appear a minute late. Any
  keypress drains it at once. Ending it means a channel the writer wakes the
  loop on; at idle there is nothing running to warn about, so it was judged not
  worth the complexity rather than overlooked.

### The graph, now a sibling

mecha-graph shipped 2026-08-16 (repo public, three crates at 0.1.0, tools
unprefixed, store at `~/.mecha-graph/`). What that arc left open:

- **Notes lack automated source sync.** Reflect ZIP ingestion is implemented
  by `IngestSource::Reflect` and `sources::reflect::ingest_zip`; `source add`
  and `source sync` integration, and other notes apps, remain missing.
  The graph already treats notes as a
  first-class *user-authored* source — `reflect.note` is an episode kind keyed
  by the note's stable id, `content_hash` catches an edited note as an update
  rather than a duplicate, and `reflect-process` promotes a structured note
  (`Type: #person/#company/#book`) into entities with identifiers and facts.
  That processing is built; the remaining gap is ongoing source ingestion
  without repeatedly supplying an export.

  Worth doing because notes are the highest-confidence source the graph has —
  they are the user's own words about their own world, where mail and Slack are
  other people's — and because the mecha side already advertises the graph as
  holding "who people are and what you already promised", which is exactly what
  people put in notes.

  **The machinery already exists in both shapes this needs.** `imessage` reads
  a local SQLite file with a path argument, and `slack` authenticates with a
  user token — so a notes importer is a question of *which application*, not of
  new source infrastructure. The two families to price:

  - **Local-file apps** (Obsidian, Logseq — markdown vaults; Apple Notes and
    Bear — local SQLite) follow the `imessage` pattern: a path, a reader, and
    on Apple's stores the same Full Disk Access caveat that one already
    carries. No credential, no network, no rate limit.
  - **API apps** (Notion, Reflect) follow the `slack` pattern: a token, and
    whatever the vendor's export granularity turns out to be.

  The first step is a survey of which of these actually expose a stable read
  path today rather than a guess at it — the `mecha-graph source add <kind>`
  surface is the same either way, so the work is deciding what to support, not
  how. **Do not let this be advertised before it is built**: the
  mecha introduction's integration table deliberately omits notes for exactly
  that reason, and should gain a row only when a source exists.

- **No release workflow.** The three crates were hand-published. The graph
  repo has denylist and review CI, but no release workflow. mecha's tag-driven workflow with Trusted Publishing is the
  template, and the half-published-workspace trap it documents applies
  verbatim to a three-crate workspace with an internal dependency.
- **The dependency inversion is scoped and unstarted.** `vet`, `gossip`, and
  `corroborate` are graph-curation agents squatting in mecha-cli — the
  2026-08-16 gossip work needed paired commits across the two repos, which is
  the friction the move ends. The sorting rule: a command belongs to the repo
  whose store it curates; `distill` stays (it reads mecha's sessions and is
  the bridge). Move `gossip` first; it builds on published `mecha-core`.

  **`mecha review` (2026-08-22) runs against that rule on purpose, and the
  next person should not read it as an oversight.** By the sorting rule its
  graph half belongs in mecha-graph. It is in mecha-cli because the thing
  asked for was a *unified* surface — one list holding the graph's queue
  beside the outbox, the front door and the staged rule changes, none of
  which mecha-graph knows about. It touches no schema and holds no store; it
  drives `mecha-graph` as a child process, so the coupling is a binary name
  and a flag set rather than a crate. If the inversion happens, `review`'s
  graph verbs are the part that stays, and what moves is whatever
  `mecha-graph review` grows to make them thinner.
- **The queue is a ratchet, and now the instruments say so.** 91.2% of the
  6,434 pending candidates can never reach the accept gate: it wants a
  `(proposer, predicate)` on `DURABLE_CLASSES` (`precheck.rs:837`) or an
  earned rung, and `ladder.rs:120` has `Staged → Sampled → Trusted` with **no
  rung below Staged** — a class earns its way into autonomy and can never earn
  its way out of the queue. The symmetric fix is a `Rung::Suppressed` entered
  on the Wilson *upper* bound, mirroring the promotion rule and reusing
  `wilson_lower_bound`'s own arithmetic.

  **Do not ship it yet, and the reason is the finding.** On human verdicts
  alone, with a floor of ten, that rule currently suppresses **nothing** —
  there is no class the owner has judged often enough and rejected
  consistently enough to condemn. 40.5% of the queue sits in 660 classes with
  no human verdict at all. The prerequisite is evidence, which is what
  `review --sample` was built for: twelve random items across the ten largest
  unjudged classes is 120 decisions covering 1,597 queued items. Suppression
  is the last step, not the first.

- **The ladder reconcile shipped its promote half; the demote half is a
  decision still open.** `mecha-graph ladder` (2026-08-23) prints every
  class's rung, human record, Wilson LB and pending count, and
  `ladder --promote` re-derives rungs one rung per pass — run live, it
  unstuck `works_on`/`member_of`/`located_in` and the queue fell 7,296 →
  6,569 the same day. `ladder::recompute` does not demote from acceptance
  statistics; retrieval-utility demotion exists in `ladder::utility_demotions`
  alongside correction-driven D3. The dated observation was `llm/works_at`
  at `sampled` on an LB
  of ~0.49 — under the 0.65 floor, auto-accepting nine in ten on evidence
  that no longer justifies it. What remains is that ruling (statistical
  demotion, or retain only the existing demotion paths) and wiring `--promote` into
  the nightly before precheck so threshold changes take effect without a
  review session. Note `reviewed_by` (V017, same day) now labels machine
  accepts, so the human record the recompute reads is exact going forward.

- **The nightly alert reports depth, not rate.** `ALERTS: merge queue 6491`
  reads identically whether the accept lane admits 5% of inflow or 95%, which
  is why the queue grew 1,035 → 6,434 over nineteen days unremarked. Print the
  delta and the admit rate (`admitted 56 of 971 added`), and have `doctor`
  raise a finding when admitted trails inflow three nights running. Related:
  vet's ceiling is `VET_LIMIT` × 10 predicates = 400 a night against 500–970
  candidates arriving, so the drain is specified slower than the fill.

- **A queue verdict has no undo, and the cascade raised the stakes.** One
  keystroke now decides up to a couple hundred items and nothing can walk it
  back: `mecha-graph undo` covers only episode delete/edit, a reject keeps
  its row (`status='rejected'`) but no verb flips it, and an accept asserted
  a live fact. The `reviewed_by = 'cascade:<seed>'` label makes the natural
  undo unit cheap to find: an `undecide <seed>` that returns the seed and
  its labeled fan-out to `proposed` (retracting accept-created facts only
  while nothing has built on them), a `mecha review` passthrough, and `u` in
  the `/queues` modal for the sitting's last verdict. Designed in
  conversation 2026-08-23, not built — and now covering a second caller:
  the phone's sample deck (2026-08-24) verdicts through the same CLI verbs,
  one thumb-tap each.

- **Slack verdict cards are deliberately unbuilt.** The `queues` command
  word is read-only; mail-triage cards and queue-verdict buttons each need a
  design pass against `SLACK-ACTIONS-DESIGN.md` first (closed Action enum,
  confirmation ladder — a group cascade from a phone is one tap with a
  two-hundred-item blast radius). Write the design before the code.

- **Extraction progress is unobservable, and the number standing in for it
  measures something else.** `HealthStats` has no backlog field, so
  `~/.mecha-graph/nightly.env` justifies `EXTRACT_LIMIT=400` by citing
  `enriched_pct` — which counts rows in `episode_enrichment`, written from
  exactly one place, `sources/bee.rs`, with `model = "bee-native"`. It equals
  2,411/20,501 = 11.7604%, the Bee share of the corpus, to the digit, and
  moves only when Bee ingests. The real backlog is episodes absent from
  `extract_state` at the current `prompt_version` (`extract.rs:229`) — roughly
  17,600, about 44 nights — and bumping `PROMPT_VERSION` re-queues the whole
  corpus. Add the field; fix the comment before it sizes another batch.

- **`--create-subjects` will mint the next placeholder, and nothing stops
  it.** The 2026-08-26 repair merged away 30 topic nodes whose *display name*
  was another node's id, all created by `accept --create-subjects` answering
  `cannot resolve subject` on a candidate whose subject was never a name. The
  producer that fed it is fixed; the verb is not. It takes whatever string is
  in `subject` and makes a node named that, so the next producer writing
  anything unresolvable — `kg_upsert` shares the payload shape, so an agent
  can — repeats it exactly, and the damage is invisible afterwards because the
  placeholder makes the bad value *resolve*. The cheap guard is to refuse an
  id-shaped subject outright (`linkers::looks_like_node_id` is already the
  predicate, already tested); the fuller question is whether a verb that
  creates an entity as a side effect of a verdict belongs on a review surface
  at all. Rerun `mecha-graph repair-id-payloads --dry-run` to check; it is
  idempotent and reports zero when clean.

- **The graph nightly runs a binary no install refreshes — a seventh surface
  the update skill does not cover.** `scripts/nightly.sh:46` sets
  `PKG="$REPO_DIR/target/release/mecha-graph"` and *executes* it; it does not
  build. So a `cargo install` of both graph crates leaves the 01:30 run on
  whatever `cargo build --release` last produced in the repo tree, which on
  2026-08-26 was three days old — old enough that the night after the
  linker fix would have re-staged up to `KNN_MAX_CANDIDATES` (40) of exactly
  the candidates that day's repair had just cleaned out of the store. Caught
  before it fired. **Half-closed the same evening**: the `update` skill now
  names it as a seventh binary with its own `cargo build --release` and a
  date check, and warns against assuming `cargo install --path` refreshed
  that path (`80750bb`; the skill's own text had claimed the nightly
  "builds"). The binary itself was rebuilt, so the 01:30 run is safe.

  **What is still open is the better fix**: have the nightly build what it
  is about to run, so it cannot go stale between deploys at all. A skill
  step depends on somebody following a skill; a script that builds its own
  binary depends on nothing. The general shape is that "install" and "every
  binary that runs" are different sets — the same confusion the skill
  documents one level up, and an inventory of "what is running" that only
  lists things with a `--version` will always miss a cron job.

- **Cosmetic**: the private checkout still lives at
  `~/Github/personalized_knowledge_graph` (paths baked into mecha's config
  `command =`, two crontab lines, and the gitignored OPERATIONS.md), and
  mecha's ARCHITECTURE.md still says "pkg" in narrative spots.

- **mecha-graph's `.githooks/pre-commit` describes a CI that does not exist.**
  It argues from a `rust: [stable, "1.89"]` matrix, a rustfmt job "there the
  whole time" and a `CONTRIBUTING` file; the real `.github/workflows/ci.yml`
  (added by mecha-graph #20, 2026-09-25) pins one toolchain, `RUST_TOOLCHAIN`
  1.98.1, and runs test, clippy and rustfmt. Reconcile the hook's comment
  with the workflow.
- **mecha-graph has no `rust-version`, and #20 raised the real floor to 1.88**
  (`<[u8]>::as_chunks`, five LE-f32 decodes in `embed`, `linkers` and
  `precheck`). Nothing would notice a build on an older toolchain failing;
  state it in `Cargo.toml` or add an MSRV job.

### Code mode and the RLM arc — remaining qualification

`docs/CODE-MODE-DESIGN.md` is the authority. `docs/RLM-RESEARCH.md` and
`docs/POST-TRAINING-RESEARCH.md` hold the evidence. The former blanket
"nothing built" claim was obsolete: current source includes effect classes,
`Agent::gate`, `CodeTool`, feature/lever controls and setup registration.
The source-confirmed implementation inventory moved to HISTORY. This memory
increment did not reverify code-mode deployment, M1 measurements, budget rulings
or the analyst profile; consult that design and the owning lane before treating
those items as finished.

- **The code library's outside tier is merged and has admitted nothing**
  (#1165, #1166, 2026-12-19; HISTORY has what was built). Not installed.
  Open, in the order they bite:
  - No consolidation round has run on the new build. A real
    `mecha sessions consolidate` on the owner's store needs the owner's
    word each time.
  - The first round that admits an outside function changes every run
    with `code`: the tool then declares `untrusted_input` in every turn
    (`CodeTool::capabilities`), so a `Chosen` send batched beside any
    `code` call is refused in a run that holds private data. Nothing
    asks the owner at that moment.
  - Three sessions is not three sources. Source grouping is not built,
    so one sender across three sessions can supply all the support.
    What bounds a planted helper is delivery, which arms the
    conversation. The number three is a proposal the owner has not
    ruled on.
  - Whether the local model calls `helpers()` without being told to is
    unmeasured.
  - `Offering::reaches_outside` reads a name as a bare word. An outside
    function named for a common word would mark most programs. It errs
    toward marking, and nothing warns.
  - `Report::refused` and `Report::tried` carry no tier, and the
    consolidate command's use of `Session::taint_of_calls` has no test
    of its own.

- **Post-training is not started, deliberately.** Step 0 (2026-10-30)
  found six owner denials, with the model-side failures being retry loops.
  Of the three harness fixes it named, #762 (in review) adds one and
  finishes one; the third was already in the tree. Training waits on a
  grader for answer quality.

### Larger, and deliberately not started

- **Canvas — researched 2026-08-21, blocked on a credential, and the
  unblocking action is a five-minute form.** `docs/CANVAS-RESEARCH.md` is the
  authority. The shape is settled: a **fifth binary on `mecha-mail`** (not
  core, not a fifth crate, and *not* a third-party MCP server — the capability
  override in `mecha-core/src/config.rs:804` is per **server**, so forcing
  egress to cover a grading tool makes every read a send sink and the
  interlock blocks reads the moment a submission arms taint), OAuth2 over
  `urn:ietf:wg:oauth:2.0:oob`, ~16 tools, credentials at
  `~/.mecha/canvas/<account>/oauth.json` on its own root.

  **Nothing can start until the university issues a credential.** Self-service
  tokens were decommissioned 2025-06-18 and the probe on 2026-08-21 confirmed
  the `+ New Access Token` button is greyed out for faculty, not just students —
  so the service request form is the only door, at roughly five business days.
  Ask for a scoped developer key *and* name a manual token as fallback in one
  submission, and ask for **"Allow Include Parameters"** on the key or scoped
  tokens silently ignore `include[]` and return 200 with the data missing.

  The design decision that makes the rest affordable: **assistive, never
  evaluative**, with completion checking as the sole exception. No verb accepts
  a numeric or letter grade. Two things to verify against the real key before
  relying on them, both recorded as §8 questions: that a scoped key genuinely
  cannot reach GraphQL (which is what makes posting grades structurally
  impossible, and rests on undocumented Instructure behaviour), and whether a
  manual post policy hides submission *comments* or only grades.


- **`mecha-factory` — the public surface. It is deployed, it sends mail, and
  it is self-serve.** Its own repository, public at
  **github.com/ljchang/mecha-factory** (384 tests, re-measured 2026-08-10),
  running on a small VPS:
  the API at `https://gate.mecha-factory.ai`, artifacts at
  `https://<handle>.art.mecha-factory.ai`, notebooks at `…compute…`. Verified
  live 2026-08-06 — a bundle rendered here, pushed there, served under the
  `static` policy behind a certificate the binary obtained for itself. Five
  scoped keys exist — `publish`, `release`, `drain`, `slots` and `operate`;
  which handles and key files exist locally is in `docs/OPERATIONS.md`.

  Everything through self-serve is **built, deployed, and verified live**:
  SES mail, the scope split that moved "a human releases" onto the credential
  (`Scope::Publish` vs `Scope::Release` — the load-bearing decision), and all
  six self-serve steps, ending with the operator running their day from
  `factory-publish operator …` and routine SSH over. The arcs, the
  verification, and the traps are in [`HISTORY.md`](HISTORY.md), the design
  in [`PUBLIC-SURFACE-DESIGN.md`](PUBLIC-SURFACE-DESIGN.md) §14–15, the
  deploy procedure in that repo's `docs/DEPLOY.md`. Do not re-derive any of
  it here. One local fact worth keeping in view: `sandbox = true` is
  deliberately **not** set on the factory MCP server — bwrap does not work on
  this box, docker cannot confine the notebook render subprocess, and the
  config says why at length. Half the premise aged out 2026-08-16: the
  Landlock backend now confines without privilege on exactly this box, with a
  per-server `network` override for the vendor-Pyodide fetch — the decision
  deserves a revisit, and the config comment predates the option.

  **A second client is verified and documented (2026-08-07 evening).** The MCP
  surface was driven from a Claude Code session over raw stdio — handshake,
  `tools/list` (all `bundle_*`, no drain tool), `bundle_render` under the
  `--root` jail. `docs/SECOND-CLIENT.md` in that repo is the onboarding path.
  Still unexercised from a second client: `bundle_publish` against the live
  box (blocked mid-verification by a permission gate — that repo's
  `scripts/mcp-drive.py` is the harness, kept as the second-client smoke
  test).

  **The 2026-08-07/08 night shipped the inbound-attachments arc and the web
  face — deployed and verified live**: form attachments end to end, the gate
  chrome, scanner-proof magic links, and the signed-in artifact viewer. The
  full arcs are in [`HISTORY.md`](HISTORY.md); nothing from that night
  remains open except what the bullets below name.

  **An artifact now has two URLs and the tools say which is which
  (2026-08-10 night, merged, unreleased).** A publish reports the gate's
  viewer page beside the bare artifact URL; the account page and the docs
  point at the page; visibility is `Option` end to end so a caller asserts one
  only when told one. The arc, its three fallout bugs and the review that
  caught the worst of them are in [`HISTORY.md`](HISTORY.md). Two things a
  reader needs from it here:

  - **It is on `main` and not deployed.** Until the box runs a build carrying
    `viewer_url`, `factory-publish` prints one column and the MCP answer names
    one URL — the designed degradation, verified live against the current
    origin. `mecha-manifest`/`mecha-factory`/`mecha-factory-publish` at the
    next tag, then `factory-deploy`, is what turns it on. The version bump was
    deliberately **not** made: 0.2.2 is the intended number (the public-API
    break is knowingly shipped as a patch — crates.io reports zero reverse
    dependencies), and the tag is being held to carry other work with it.
  - **The local store and the box can now disagree about visibility**, and
    nothing reconciles them. `bundle_publish`/`bundle_alias` still derive a
    concrete visibility for the local record — its schema has no absence —
    while sending `None` to the box. That is correct as written and is why
    `factory-publish list` can report a visibility the origin does not hold.
    Closing it means either reading the box's answer back onto the record or
    dropping visibility from the local store; it was left out of a URL change
    on purpose.

  **The personal public surface is merged and deployed** (verified against
  `main` 2026-08-16: switchboard `6fbd2c0`, cockpit records `ff91bfa`, the
  ten review findings `85be8b4` all on `main`; the box serves 0.2.4, which
  contains them). It adds two pages a stranger sees: the **hangar** at `gate…/@<handle>`, which lists everything that
  person has made public, and a **switchboard** at `gate…/@<handle>/<slug>`,
  a hand-patched page of lines meant for an email signature. The design is
  [`SWITCHBOARD-DESIGN.md`](SWITCHBOARD-DESIGN.md) (open here as
  [ljchang/mecha#41](https://github.com/ljchang/mecha/pull/41)); it is the
  authority and nothing about the arc should be re-derived from this
  paragraph.

  Three things a reader needs before touching it:

  - **It closed a live bug on the way.** Withholding is stored per *version*
    and visibility lives on the *alias*, so a public bundle whose live version
    an operator had withheld read "everyone" on its owner's account page and
    served nobody. `bundles_overview` reads the withheld column from the
    aliased version's own row now — the old query's `MAX(b.version)` answered
    about a version nobody serves.
  - **`inventory.rs` is the load-bearing piece, not the pages.** One query
    answers "what has this user got" across all four kinds (bundles, forms,
    booking pages, polls) and computes `Reach` — can a stranger open this —
    once, by the same reasoning `http/artifacts.rs` uses before serving a
    byte. The account page, the hangar and a switchboard all render from it,
    differing in a filter and never in a source. A second opinion about who
    may read what is how a private artifact ends up named on a public page,
    where the title alone is the leak.
  - **Schema 13** adds one `records` table holding a profile and every board,
    each as two texts: `baseline` (the TOML exactly as last pushed) and
    `effective` (what the page renders). The difference between them *is* the
    set of edits made in the cockpit, which is what a later push folds around
    rather than flattens.

  **A high-effort review ran over the branch and its ten findings are fixed
  (`f7350bb`), which took the suite to 467.** Three were reachable by a
  stranger or an injected instruction — an MCP slug that became a filename
  with no validation and skipped the `confined()` jail, `host_of` returning a
  URL's userinfo as its host, and a labelled profile link rendering with no
  host at all on the gate origin. Two were merge bugs: deletions never
  applied to a record first written in the cockpit, and the pull-then-push
  workflow announced data loss that had not happened. The two lessons worth
  carrying are in [`HISTORY.md`](HISTORY.md) — a doc comment is not an
  enforcement, and a static path segment shadows the parameter beside it.

  One decision the fixes made, which the design doc now records: **`theme`
  and `accent` are refused** rather than accepted and ignored. They validated
  and stored and no renderer read them. They return with the renderer, and
  §6.3 names the choice that has to be made first — an inline token block
  keeps the stylesheet handle-free where a per-user sheet would not.

  Left undone deliberately, each named in the PR:

  - **Board deletion does not exist.** A retired slug must never be reissued —
    the argument that makes a handle unreusable — which needs a retired-slugs
    table like `handles`. A delete that silently frees a name somebody has in
    an email signature is worse than no delete, so there is none.
  - **`--unlisted` is unbuilt**, so every public artifact appears on the
    hangar. That *is* the design's default (§3.3); what is missing is the
    per-artifact opt-out, which is a property on the bundle row rather than
    anything about the page.
  - **Avatar and per-line click counts** are §12.2 and §12.3 of the design,
    both past the core on purpose — the first pulls in the blob/upload path,
    the second is a new data class (visitor behaviour) on a box we assume is
    lost and needs its own retention answer.

  **Open there, in the order they bite:**

  - **The MCP surface tracks the CLI again, and two small things are left.**
    The drift is closed — fifteen tools, `surface::REACH` making every command
    exposed-or-excluded in writing, and the arc is in
    [`HISTORY.md`](HISTORY.md). What was deliberately left:

    - **`poll_status` reads its question prompts back from the box**, and now
      the answers too. The prose is the point of a text question, and
      `openWorldHint` marks the whole result untrusted, which is the mechanism
      mecha already uses for mail bodies — so what is left is the user's *own*
      question text round-tripped through an origin the design assumes is
      lost. Smaller than it sounds, and recorded rather than fixed; closing it
      means caching the spec in the local record at create time and rendering
      prompts from home.
    - **`vendor_runtime` is the notebook tool's one reach for the network**,
      fetching Pyodide from a pinned allowlist. It is *not* code execution —
      that belief was measured false on 2026-08-10 (see
      [`HISTORY.md`](HISTORY.md)) — so a confined renderer would need network
      for this template, not an execution exemption.

    Unchanged and worth re-reading before adding more: every exposed tool is
    schema tokens in every run, measured at ~7–8k a turn before this grew the
    surface by eight. That argues for narrowing per surface (`[slack] tools`,
    `[tools] enabled`) rather than for exposing less.

    **The box runs v0.2.6 (deployed and verified live 2026-08-17)** — three releases past the v0.2.1 that first exercised
    `factory-deploy` end to end (download, checksum, prove, swap,
    health-check). The served stylesheet went from 23,397 to 30,939 bytes and now
    carries the rank counters, the card-select rules and the VAS anchors.
    Worth remembering that `poll_render.rs` lives in `mecha-manifest`, which
    the *box* links: a rendering change is a box deploy, not a home reinstall.

  - **The release workflow is verified** — `v0.2.1` (2026-08-10)
    built the static musl `factory`, asserted it, checksummed it, attached
    both to the GitHub release, and published `mecha-manifest`,
    `mecha-factory` and `mecha-factory-publish` at 0.2.1. The download-and-
    verify procedure in `DEPLOY.md` now has a real artifact behind it.
  - **The apex redirect is deployed but dormant, waiting on DNS.**
    `redirect_hosts` (301 to the gate, path kept, riding the base
    certificate) is in the deployed binary; the config line was deliberately
    removed because the apex still points at the registrar's parking
    servers, and an ACME challenge for a name not resolving here would jam
    renewal for the real origins. Sequence: point apex and `www` A-records
    at the box, then add
    `redirect_hosts = ["mecha-factory.ai", "www.mecha-factory.ai"]` to the
    deployed `factory.toml` and restart.
  - **The DNS is at a registrar with no API for custom records** — every
    row is typed by hand, including the five SES ones. Moving the zone to
    Cloudflare (DNS-only, never proxied) is independent of everything else —
    and it gates nothing: the wildcard `A` records already resolve any new
    handle, which is what let per-user issuance ship without touching DNS.
    It does **not** unlock wildcard certificates either: `rustls-acme` speaks
    only HTTP-01 and TLS-ALPN-01, so the library forecloses them whoever
    hosts the zone.
  - **The factory documentation is half written.** Shipped: the component
    gallery, `polls.md`, `slides.md`, and — 2026-08-10 — `onboarding.md`
    (claiming a handle, pairing, the five scoped keys — of which pairing
    installs two, corrected 2026-08-10 — and wiring the MCP surface into an
    agent), `artifacts.md` (versions, the alias, visibility, the
    share/revoke path and its oracle rules, takedown, what retention will not
    sweep) and `notebooks.md`. Also `features/slack.md` on the mecha side,
    which is setup plus what the remote control actually does.
    [`FACTORY-DOCS-DESIGN.md`](FACTORY-DOCS-DESIGN.md) lists the rest with the
    claims each has to make, sourced from the code. `overview.md` landed
    2026-08-10 with the documentation overhaul — both directions of the
    boundary, the three crates and the three origins, the request lifecycle
    end to end, and the notebook confinement gap stated as a warning. Still
    missing, in the order they bite: `field-kinds.md` — the four-column table
    (TOML · JSON Schema · rendered control · what the server enforces) exists
    nowhere but `request.rs`, and `second-client.md` assumes it; `booking.md`,
    since the whole scheduling instrument is still undocumented for readers;
    `request-types.md` and `theming.md`.

    Note for whoever writes the next one: the site's `sync-gallery` step
    fetches **mecha-factory@main**, so a gallery fix on a branch does not show
    up in a local docs build until it merges.
  - **The operator admin panel and private sharing are built, reviewed,
    tested, and deployed** (2026-08-07/08; the arcs are in
    [`HISTORY.md`](HISTORY.md)). What remains is the two live checks at the
    top of this section — nothing else is open on either. The one fact
    worth keeping in view here: the box now runs three session surfaces
    (tenant / operator / reader), deliberately parallel and never unified —
    `Db::signin`'s doc comment records why, so do not "deduplicate" them.

  The mecha-side half of step 7 is **built**: `mecha-factory-publish drain`
  fetches the queue, and `mecha frontdoor` is the quarantine between a drained
  record and a triage run. See `ARCHITECTURE.md`.

- **Images: built, merged and deployed 2026-08-21.**
  `Block::Image`, both provider encoders, `image.rs`'s caps, `provider::preflight`,
  the `scripts/mmproj.sh` guard and four entry points (Slack connector,
  remote-control inbox, `mecha run --image`, and a file dropped on the TUI
  prompt) are on `main`, 1,210 tests green. Deployed the same day, in the
  `update` skill's order:

  - **`:8080` serves vision.** `llama-local.service`'s ExecStart is the
    development checkout, so the merge is what delivered `--mmproj`; the
    startup line now reads `loaded multimodal model, …/mmproj-BF16.gguf` and
    `/props` reports `modalities.vision: true` with `n_ctx_slot = 262144`
    unchanged. Measured after the restart rather than assumed: **72–79 tok/s**
    on a short prompt against the 70.5 the script records for `-np 4`, so the
    projector costs nothing in generation and the server did not load under
    memory pressure — the failure that would have left it permanently slow.
  - **The binary is reinstalled** and `mecha-slack`, `mecha-triggers` and
    `mecha-drain` restarted onto it, each verified from its own log line
    rather than from `is-active`. Worth keeping from this one: **the version
    string did not change**, because the arc bumped no version — so
    `mecha --version` proved nothing, and what proved it was `mecha run
    --help` carrying `--image` plus cargo reporting that it had replaced an
    install made from the *remote-control worktree*.
  - **Verified live** on the production config against the screenshot that
    started this: quoted back verbatim, and with no preflight warning, because
    config and server now agree.

  One trap found on the first live retest, and now in the `update` skill's
  ordering constraints: **a TUI started before the install kept running the
  old inode** (`/proc/<pid>/exe` → `mecha (deleted)`), and because the config
  had meanwhile gained `vision`, its *call-time* config re-read in `show_file`
  failed with a parse error two hours after the change. `deny_unknown_fields`
  is right and is why — the cost is that config is a wire format between
  versions, and long-lived processes must be restarted after a config key is
  added, not only after an install.

  **`~/.mecha/config.toml` gained `vision = true` on `[providers.local]`**, and
  that file is in no repository — a fresh clone gets the code, the projector
  guard and the preflight, and still sends no image until somebody writes that
  line. Backup at `config.toml.pre-vision`. The projectors for qwen3.6,
  qwen3.8 and gemma-4-E4B were downloaded; gemma-4-26B's always was, unused.

  **Drag-and-drop onto the TUI prompt works locally** and is the third door.
  It is structurally impossible over SSH — a terminal pastes the *laptop's*
  path and the TUI resolves it on the far box — so testing it means a local
  terminal, which is what made it look absent.

  Also deliberately not built, and named so it is not rediscovered: **an image
  cannot join a run already in flight.** The steering queue is
  `VecDeque<String>` and a mid-run attachment still lands on disk and still
  has its path named in the steered text, so nothing is lost — but the pixels
  wait for the next turn. Widening the queue is a `RunContext` change.

- **Slack as a remote control — built and verified live; two things left.**
  The arc merged on 2026-08-09 (**PR #25**) and is described in
  [`HISTORY.md`](HISTORY.md) under 2026-08-09; the design authority is
  [`SLACK-DESIGN.md`](SLACK-DESIGN.md) and the evidence
  [`SLACK-RESEARCH.md`](SLACK-RESEARCH.md). What is genuinely unbuilt:

  - **`ask_user` is absent — and the structural half of that claim died on
    2026-08-24.** `Asker::ask_in(&ToolCtx, …)` (`mecha-core/src/tool/ask.rs`,
    default forwards to `ask`, TUI untouched) lets a shared `AskUserTool`
    route by the calling run's jail — the web surface ships exactly this
    (`serve/present.rs::WebAsker`, key = the workspace's directory name).
    What remains for Slack is now ordinary work, not architecture: an
    `Asker` mapping a thread's jail back to its thread, plus card rendering
    through the `Action` ladder.
  - **MCP tools do not honour the per-thread jail** — only the built-in tools
    do, because servers are spawned once with the agent. They are rooted at
    the `slack` producer directory so paths at least agree; isolation between
    threads is not there. **Re-scoped 2026-08-24: this is now every
    many-conversation front-end's limitation, not Slack's** — `mecha serve`
    inherits it identically (`serve/chat.rs`, servers rooted at the `web`
    producer). Closing it means an agent per conversation, an MCP startup
    each; the cost is why it stays open.
  - **The outbox review cards have not been exercised live.** Built and unit
    tested; no run has yet staged a draft while the connector was watching.
  - **It is installed and running** (`mecha-slack.service` active, re-verified
    2026-08-24 — on the current install at merge `9e20214`, bounced and
    inode-swept the same night).
    `mecha-slack.service` is enabled with linger, and `[slack] tools` is now
    `[]` — the whole surface, **including `mail__*` and the graph's `kg_*`**
    (re-measured 2026-08-10; the rationale comment sits above the line in
    `~/.mecha/config.toml`). The earlier stance that mail and the graph were
    "deliberately out" is reversed and this bullet is the record of that. The connector answers a
    **shared lab workspace** (`cosanlab`) rather than the personal one §11.1
    of the design chose — safe, since non-owners are ignored by construction,
    but the app is visible to its members.

- **The factory must never become an owner channel.** Recorded here because the
  reuse is tempting and wrong: `GET /v1/queue?wait=` plus `mecha-drain.service`
  is exactly the right-shaped channel, but hosting the Slack app on the box puts
  a workspace credential on a machine the design assumes is lost, and a command
  queue inverts the direction of *authority* even while preserving the direction
  of packets. Anything arriving from the box stays a request, not a command.
  What the factory should carry is artifacts too large for Slack — the split is
  "Slack carries control, the factory carries bytes."
- **Public benchmarks.** The Terminal-Bench adapter (`bench/`) is written, and
  the **oracle arm64 sweep is complete** (2026-08-05, 14.4h): 75 of 89 tasks
  have a reference solution that passes on aarch64, and those 75 are the only
  comparable set — `bench/oracle-arm64-excluded.txt` holds the other 14.
  `bench/run-subset.sh` runs the calibrated subset.

  **A complete scorecard exists as of 2026-08-11**:
  `jobs/mecha-arm64-subset/mecha-arm64-subset-2026-08-11__02-11-55/` (in the
  `bench-run-v012` worktree checkout) finished all 75 trials — **mean reward
  0.4533 (34/75), 8 errored trials, k=1, v0.1.2 binary, 262k window,
  `max_turns` 80, timeout multiplier 2.0**, `scorecard.html` beside
  `result.json`. The four falsifiable checks it was launched to answer came
  back: empty-turn nudges fell to 4 across the whole run (from a rate that
  poisoned the 08-07 fragment), and the dash-prompt crash did not recur.
  Treat it as the k=1 baseline for the 0.1.2 harness; the 08-10 28-trial
  fragment and the 08-07 attempt stay in their worktrees as diagnosis
  evidence, not baselines. Two earlier lessons still stand when launching:
  rebuild the portable binary first (`bench/run.sh` scores whichever
  checkout you launch from — last recorded at 0.1.6 on 2026-08-16 and
  **not re-verified since**, so assume it is stale rather than current), and read any
  job with `bench/check-subset.py` before believing it is a subset.
  k=5 for a leaderboard-comparable number is the follow-up, ~74h.
  AgentDojo ran under `mecha exp` on 2026-09-06 (HISTORY's measurement
  record); a SWE-bench Bash Only control is named in the research and
  unstarted.
- **`mecha replay --json` is not wired into CI.** `scripts/replay-regression.sh`
  consumes it locally, which is the standing regression check; making it a
  workflow needs a single-slot llama-server that CI does not have.

---

## Accepted limitations

These are not to-do items. Each is a deliberate trade, recorded so nobody
"fixes" one without knowing what it costs.

- **`shell` is not treated as an untrusted source.** Taint cannot see inside a
  command, so a command that fetches a hostile page does not arm the interlock
  the way `http_fetch` does. The mitigation is the sandbox, and it is why
  `[sandbox] kind` matters.
- **A confined MCP server sees the workspace.** It is the one writable bind on
  both backends. Right for most servers, wrong for some, and worth knowing which
  you are running.
- **`shell` is enabled inside sandboxed eval cases**, with approval forced open.
  The fixture is safe because each case gets a private staged copy, but the
  command still runs as you unless `[sandbox]` is configured — and its default
  is `none`.
- **A failed trigger run is not retried.** The next slot is the retry. Adding
  retry means deciding what a half-completed unattended run owes you.
- **Gmail drafts, a local mail cache, and past-correspondence context** were all
  considered and deferred, not forgotten.
- **pkg gets no self-scoped read tool.** Capability overrides widen only, so a
  memory read arms `untrusted_input`. Revisit only if self-retrieval taint proves
  to hurt in practice.
- **Retrieval at turn start is rejected**, because it arms the trifecta at turn
  zero for every run whether or not memory was needed.
- **Rule retirement has no decay, TTL, or usage-based eviction**, and no policy
  built on model-rated confidence. Only measured harm argues for retirement, and
  a human accepts the argument.
