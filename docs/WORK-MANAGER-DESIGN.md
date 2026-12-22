# The work manager: capture, a manager, and one list of asks

Design of 2026-12-17. It is the owner's direction from one long
conversation that day, written down so it can be ruled on. **§12 says
which decisions are ruled, and §13 which steps are built.** Since
2026-12-18 this design and `AUTOPILOT-DESIGN.md` are built as one
sequence, on the owner's word; §13 is that sequence.

It follows three web research passes (what AI assistants call a project,
the evidence on tags against folders, and thirty years of systems that
grouped mixed work under one activity), a read of the live board's
timestamps, and a read of the designs this one touches. Where a rule is
borrowed or measured, it says from where. The research summary and the
board's figures are kept outside the repository, because aggregates of one
person's work are still theirs.

`AUTOPILOT-DESIGN.md` is the page for unattended runs, and this design
keeps it. What changes is what stands behind it: who decides that a run
should start, and where the owner looks.

## 1. The problem

The owner's words, closely: the Tasks page is a mess; the to-dos
themselves are fine; turning an email into a task is "so clunky it is
almost unusable"; and "it is too much cognitive control for me to brain
dump, then break the project down to tasks for me and agent, and then make
sure that everything gets done and follows up. It would be better if agent
did that role and just bugs me for things it needs."

What the tree and the live board show:

- **The Tasks tab holds five jobs**: the owner's to-dos, the review
  queues, schedules, running work and workflows.
- **A task is handed over by hand, later, with context the owner must
  bring back.** Most captures stay in `inbox`. The owner does not return
  to them, so they are never handed over.
- **Nothing groups work across stores.** A task can name a parent project
  and several things it is `about`; almost none do, nothing shows a
  project, and mail threads and runs carry no such link.
- **An email that needs work first is lost twice.** `t` in Mail makes a
  task that points at the thread. The thread is then marked acted. When
  the task is finished nothing brings the reply back.
- **There is nothing to prioritise by.** The board sorts by due date, date
  added and the owner's drag order.
- **Nothing can be measured.** A task records when it was made and when it
  was closed. No store records what happened between.

## 2. The idea

1. **mecha is the project manager.** The owner captures. mecha sorts the
   capture, breaks it down where that helps, does what it can, keeps track
   and follows up.
2. **The owner is asked, in one list, for what only the owner can give**: a
   decision, a fact, an approval, an act.
3. **A capture is never worse off than a plain to-do.** When mecha is
   unsure, cannot help or fails, the task is still there, unchanged, and
   nothing rings.
4. **One set of items, drawn several ways.** A list, a board and a
   checklist are layouts over the same items; a project is a label that
   filters them.
5. **Every change of state is recorded**, so the work can be measured and
   what is measured can change how mecha works.

## 3. Capture and the three lanes

**Capture stays one line and asks for nothing.** That is B2 of
`TASK-AGENT-DESIGN.md` and §7 of `NOTES-GRAPH-DESIGN.md`, and both stand.
What is open at capture (a thread, a chat, a project view) is recorded as
the capture's source, as `captured_from` does today.

After capture one quarantined pass reads the line and returns a typed
reading. It has no tools and no history (`quarantine.rs`), which is the
shape mail triage already uses.

- **A shape**, from a closed set:

  | Shape | Example | What mecha does |
  |---|---|---|
  | `list-item` | milk | adds it to the list it belongs to |
  | `reach-someone` | book the dentist | finds the number or drafts the message, then reminds |
  | `assemble-and-draft` | reference letter for a student | gathers what exists, asks for what is missing, starts a draft |
  | `look-up` | which form does the grant need | finds the answer and cites where |
  | `decide` | pick a venue | lays out the options and what each costs |
  | `wait-for` | hear back about the room | watches for it and says when it arrives |
  | `owner-only` | call a relative | nothing |
  | `unknown` | anything else | nothing |

- **A lane**, which is a function of the shape and the owner's settings,
  never a score:

  - **Yours.** mecha files it, labels it and reminds if it has a date. It
    does not attempt it.
  - **mecha's.** mecha can finish it alone.
  - **Shared.** The owner does the core and mecha removes the work around
    it.

Rules that carry it:

- **`unknown` and `owner-only` are Yours.** Wrongly attempting the owner's
  task costs the owner every time; wrongly leaving a task costs one tap to
  hand it over. TaskTracer measured the same asymmetry for task switches:
  a false alarm cost more than a miss.
- **No confidence number.** `LEARNING-AUTONOMY-DESIGN.md` §6 refuses
  model-rated confidence, and it stands. A shape is either one of the
  closed set or `unknown`.
- **The owner can say so at capture**: a marker for "mine" and one for
  "yours" skip the reading.
  2026-12-20, owner: buttons on the card only for now; no typed marker.
- **One tap moves a task between lanes**, and the move is recorded (§10;
  the lane and its log line arrive together, §13 step 5).
- **Which shapes start work unasked is the owner's setting, per shape.**
  A shape starts as *offer*: the card shows what mecha would do, and one
  tap starts it. The owner may turn a shape to *do*. A count of accepted
  offers never turns one on. This is R6 of `MAIL-RULES-DESIGN.md`:
  graduation is the owner's act, never a track record.
- **A paragraph is a capture too.** A capture that describes several
  things is read as a plan (§4).

## 4. What the manager does

The manager is not a new kind of run. It is a rule about what **starts**
a run, and every run it starts is an unattended task run with today's
limits: it reads, it stages what it would send, it writes only inside its
own task folder, and it parks a question when it needs one
(`setup::works_unasked`, `ParkingAsker`). `AUTOPILOT-DESIGN.md` §10 says
no design changes what an unattended run may do. This one does not.

- **Steps.** For a Shared or mecha's task the manager writes steps: the
  parts it will do, the parts the owner must do, and the order. Steps are
  mecha's own records in the memory task store, which the 2026-11-10
  ruling in `MECHA-MEMORY-DESIGN.md` made the home of tasks mecha owns and
  which already keeps status revisions. The board keeps one task, the
  owner's.
- **Simple and reversible: do, then show.** The card says what was done
  and offers undo.
- **Several steps or an open end: a plan first.** The card shows the
  steps and the questions mecha cannot answer. The owner approves, edits
  or redirects. A plan is a document on the card and not a list of board
  tasks, which is where D12 of `TASK-AGENT-DESIGN.md` ended.
- **Anything that goes out is staged.** A draft waits where every draft does: in
  Mail, on its thread (`DRAFTS-HOME-DESIGN.md`). There is no second approval surface.
- **An assumption is written on the card.** When the manager proceeds on a
  reading of what the owner meant, the card says which reading, so a wrong
  one is visible and cheap to reverse.
- **Tracking and follow-up are the manager's.** A step waiting on someone
  else becomes a follow-up (`followup.rs`). A step waiting on the owner
  becomes an ask (§5). A task with no movement past its shape's usual time
  says so on its card.
- **A failed attempt is quiet.** The task returns to Yours with one line
  saying what was found. The run's `Conclusion` is still recorded and still
  shows on Autopilot; it does not ring, because the owner did not start
  the run and loses nothing by it. The bell cannot tell such a run apart
  today: a notification's source is a task, a follow-up or a schedule,
  and a failed task run rings whoever started it. So a run records who
  started it (the owner, the manager, a schedule, a follow-up) before
  the manager starts any (§13, step 5). The word is a closed set written
  to an append-only log, so a word a build cannot name, and a record
  from before the field, load as unknown. An unknown starter rings as
  an owner's run does today: the quiet rule is for a run known to be the
  manager's, and unknown is never read as that.
- **Work yields to the owner.** Manager runs take a background seat
  (`permit.rs`), one of the few that module keeps for unattended work,
  so the model is never filled with them. It reserves and does not
  preempt: a run in flight is not stopped for a chat.
- **One task, one conversation.** §2.5 of `TASK-AGENT-DESIGN.md` refused
  "do my whole board": one run over many tasks would carry the union of
  everything it read, and its review would be a wall. That stands. The
  manager is a rule applied to each capture. Each task has its own run and
  its own taint, and D11's one live run per task holds.
- **Who closes a task.** The manager closes its own steps. A board task
  closes on the owner's word, or on a harness-observed fact the task's
  shape names, and the card says which (W4, ruled). That amends D6 of
  `TASK-AGENT-DESIGN.md`, where only the owner closes, which
  the withheld tool list enforces today (`RunContext::withheld`,
  `setup::withhold_tool`, `closure_guard`); and it adds a second way
  for a task to close under `GOAL-SYSTEM-DESIGN.md` §5.4, which reads a
  close as the owner's act. A shape's observed close is built with the
  shape (§13: step 8 for a reply sent, step 9 for a list item), and
  nothing changes before then. §5.4 counts the owner's close as
  acceptance because only the owner could close, and a close nobody made
  is not that. Two records name who closed, and they differ. The task
  log's actor (`closure::LogWords`) has a word for the harness. The
  closure store's (`closure::Actor`, filled by `closure::decide`) does
  not: `decide` refuses a close from inside a run, and answers the
  owner for every other process, so a close a sweep or a timer made
  would be recorded as the owner's, and `success.rs`, which derives an
  owner-verified success from a `done` close, would count it. So the
  step that builds an observed close first teaches `Actor` and `decide`
  a word that is not the owner's, and changes every reader of a close
  in the same pull request. A model's word never closes a task.

What text reaches a manager run is unchanged. A run seeded from mail gets
the typed extraction and a pointer, never the prose (`MAIL-UX-DESIGN.md`
§0, D4 of `TASK-AGENT-DESIGN.md`). A task an automatic mail rule makes
is named by the harness from typed slots (`MAIL-RULES-DESIGN.md` §7).
The manager changes how often runs start, so it changes how often these
rules are exercised, and they are the reason it is safe to.

One path is not yet covered. A task the owner makes with `t` on a thread
is named from the classifier's one line or the subject, which a sender
influences, and that name goes into the run's prompt. That is fine while
the owner's tap on "have mecha do it" is the review, and W1 removes the
tap for a shape turned to *do*. So the step that builds the lanes (§13
step 5) extends the harness-written name to every task made from a mail
thread, and until a task has one the manager may offer it and may not
start it.

## 5. Asks

An **ask** is one thing only the owner can give. Four kinds, a closed set:

| Kind | Example |
|---|---|
| `decide` | which of two dates |
| `tell` | a fact only the owner has |
| `approve` | a staged draft, a plan |
| `do` | make the call; the number is on the card |

- **One list.** It is the Needs you section of Autopilot and the same
  rows wherever else they show: on the task's card, in a project's view,
  in the bell. An ask is answered in one place and shown in several.
- **Decidable from the card.** §5.1 of `AUTOPILOT-DESIGN.md` is adopted
  as the contract: the call, the pick, what it changes, the evidence.
- **Ordered by what it blocks**, then by date.
- **A budget.** The manager prefers an assumption it writes down to a
  question, and holds a question that can wait until it has the others
  for that task, so it raises fewer. Every ask rings as it arises (W5,
  ruled), so the notification layer's active hours
  (`AUTOPILOT-DESIGN.md` §6) are built before the manager asks anything
  (§13, step 5). Reviewers of hosted assistants forgave too many questions and did
  not forgive silence; a manager can still fail in the first direction.
- **Unanswered asks are counted** (§10), because an ask nobody answers is
  either a bad ask or a task that should be dropped.

This rules D5 and D6 of `AUTOPILOT-DESIGN.md`, adopted with the owner's
word to combine the two designs (2026-12-18): the board stays its own
tab, and Needs you holds what unattended work produces.

## 6. The card

One card for a task wherever it shows. Opened, it has four parts.

- **Notes.** The owner's own, kept with the task. New.
- **Activity.** For work mecha holds: whether a run is live, its turn and
  current tool, its conclusion, how many steps there are and the state
  of each, and a link to the chat. Harness words only, as the bell's
  are.
- **What mecha wrote**, drawn apart from Activity and labelled as
  mecha's: the words of the steps and the plan, an assumption it
  proceeded on, the one line a failed attempt leaves (§4). A model wrote
  these, and on a task seeded from a mail thread they derive from what a
  third party sent. So they carry the run's taint badge, and when
  outside content was in the run's conversation they sit behind the
  same warning a parked question does today. They are never copied into
  Activity, the bell or the log. This keeps both promises: §4 puts the
  plan in front of the owner, who must be able to read it to approve
  it, and Activity stays words the harness chose.
- **One comment box.** What a comment does depends on the run:

  | Run | A comment |
  |---|---|
  | live | steers it at the next step (`/api/tasks/steer`) |
  | parked on a question | answers it and resumes the run |
  | none, or finished | starts a follow-on run with the comment as its instruction |
  | before any work | opens the back-and-forth: mecha answers with what it could do, as options the owner ticks |

**A note is not a comment.** A note is for the owner and starts nothing.
The two are drawn apart, so the owner can always see what mecha was told.

This changes the ruling `AUTOPILOT-DESIGN.md` §7 cites as B1 ("one door
per act"), as that section already proposed: the act moves onto the
card being watched, with one implementation behind every card.

## 7. Views

One set of items and three controls.

- **Filter**: a project, a priority, whose work (the owner's, mecha's,
  both), waiting on the owner.
- **Order**: priority, due date, the owner's own order.
- **Layout**:
  - **List**, as now.
  - **Board**: to do, working on, done. The owner's cards and mecha's are
    on one board. A card mecha holds that is stopped on an ask says so in
    place.
  - **Checklist**: a list of small items ticked off, for a label such as
    groceries.

A combination can be saved under a name. "Focus" is a priority filter on
a list. A project's view is the project filter with everything else
hidden. Autopilot is the filter "mecha's unattended work", with schedules
beside it.

This needs three things the board does not have:

- **A working-on status** for the owner's own tasks. Today a task is
  `inbox`, `next`, `scheduled`, `waiting`, `done` or `dropped`. For
  mecha's work the column is derived from the run, as D16 derives card
  states.
- **A priority.** §3.2 of `TASK-AGENT-DESIGN.md` says priority "derives
  from the board and is not a field anybody maintains", because a second
  field about urgency disagrees with the dates the moment either is
  edited. That was written about which run goes first, and the objection
  holds for the owner's view too. The owner now asks to see and hide by
  priority. The recommendation (W2) keeps most of it: rank lives on the
  project, a task inherits it, and one flag marks a task "now".
- **Notes** (§6).

B3 there asks for few views, each named for what it means. A saved view
is a choice of filter, order and layout from closed sets, with a name the
owner gives it. It is not a query language.

## 8. Projects

A **project** is a label any item can carry: a task, a mail thread, a
note, a run, a draft. The owner's words: "a grouping context tag for any
work".

- **Light.** A name and a rank. No instructions and no memory of its own.
  Every assistant that gave a project its own memory has reports of both
  failures: memory leaking across projects and not carrying inside one.
  A light label also changes nothing about taint or what a run may read.
- **One main project, more allowed, none required.** In Gmail's own
  research and in a study of 75 of its users, people who labelled almost
  always used one label per item. The designs that lasted give one home
  and optional cross-cutting tags.
- **The owner makes a project; mecha never does.** Where creating a
  container is free it sprawls. This is also the rule for every other
  ranked thing here: no model authors a goal (`GOAL-SYSTEM-DESIGN.md`
  §15).
- **mecha applies the label, and the owner corrects it.** People do not
  file by hand: most mail users never made a folder, and elaborate filing
  did not help them find mail again.
  - **By structure first.** A reply carries its thread's project, a run
    its task's, a draft its run's, a step its task's. Structural links
    were the reliable signal in every system that tried this.
  - **By suggestion where there is no structure.** Up to three, never
    one: a short list was right far more often than a single guess. Or
    nothing.
  - **Always shown, one tap to change.** The measured accuracy of
    automatic assignment was about four in five. That was tolerable only
    where a wrong label was visible and fixed in one step.
  - **Never a prompt, and never a mode.** No "current project" to set.
    Opening a project's view is the switch.
- **A list is a project drawn as a checklist.** Groceries needs no new
  object.
- **Where it lives.** The graph has `project`, `goal`, `area` and `topic`
  nodes, a task's parent and its `about` links. A mail thread record has
  no link to a graph node today and needs one. A run takes its label from
  its task or its schedule.
- **A project's view** gathers what carries the label from every store,
  newest first, with its asks at the top. A study of project work found
  most of a day's items had a same-project item in another kind of store,
  which is the case for showing them together.

## 9. Mail that needs work first

**Reply owed** is a state of a thread: a reply is due and something must
happen before it can be written.

- **One act on the thread**: "Reply after…". The owner says what must
  happen or takes the harness's line (written from typed slots), and
  chooses the lane.
- **The thread leaves the queue and stays alive.** It shows in a Reply
  owed lane with what it waits on. It is a different state from `acted`,
  `parked` and `dismissed`, and it is not a snooze: it returns on an
  event, not at a time.
- **The task carries the thread.** The card shows it throughout.
- **Finishing the task returns the reply.** The thread comes back to
  Needs you as ready to reply. Where mecha did the work a draft is already
  staged on the thread, where drafts on a thread live now.
- **The task is not done until the reply is sent or the owner drops it.**
  The reply is the task's last step.
- **A holding reply** is offered when the owner defers: one tap stages
  "received, and I will reply by…". Staged, like any reply (W6).

`MAIL-UX-DESIGN.md` §4 resurfaces an unanswered thread once and refuses
auto-nudging. That stands for threads nobody acted on. A reply-owed
thread is one the owner did act on, and its return is the thing they asked
for.

## 10. Measurement

**One log of state changes.** Each line: the item, from, to, who, where,
and when. It is append-only, and its words are a closed set written to a
wire format, so an unknown word loads as unknown. It cannot be rebuilt
afterwards, which is why it was the first thing built. **It is the
graph's `task_event` log**, with the actor and surface mecha stamps on
a task's creation and on an update that carries a status
(`closure::LogWords`, `tasks::stamp`; an edit with no status is neither
stamped nor logged until its own step, §13 step 1;
`ARCHITECTURE.md`, "Every task change carries who and where"). It is not
a second file beside `closures.jsonl`, which keeps only the moves across
the open and closed line.

**Who is one of the words that log already has**: the owner, the owner
approving, a run, the harness, a model, unknown. There is no word for
the manager, and none is added: a change a manager-started run makes is
logged as a run's. Whether the manager started that run is a fact about
the run (§4; §13, step 5), and a reading that needs it joins the two.

**For mail**, three things kept about a thread, in a log beside the triage
store (`mail_events`):

- **What the thread was read as**, in words the classifier already
  produces: the bucket, the request type, what was proposed, the topic
  tags, and the prefilter rule when one decided it. No separate "kind"
  (dropped 2026-12-18: four of its five values restated these, and the
  fifth was vague).
- **Reply events**: when a thread that needed a reply arrived, when the
  reply went out, and who wrote it (the owner; mecha; mecha, edited).
- **The tasks it spawned**, from the link §9 needs.

**What is read from them**, each as a count or a time, never a text:

- Tasks finished per week: by the owner, by mecha, shared.
- Capture to done, and the time spent in each state.
- Where work stops: the state held longest, the shapes that stall, the
  asks left unanswered.
- What mecha took off the owner: tasks finished alone, steps removed.
- How well it manages: lane moves, plan edits, drafts rewritten.
- Mail: volume and mix by what it was read as; replies sent; arrival to
  reply by request type and topic;
  tasks per thread; replies owed now and the oldest.

Rules:

- **A rate over nothing is `None`**, and a pattern below a floor of cases
  is not shown.
- **A count of finished tasks is never shown alone.** It rewards small
  tasks. It is shown with cycle time and weighted by project rank.
- **What a thread was read as is a model's reading and is shown with its
  correction rate.** Types of mail come from measured cost (time to
  reply, tasks spawned, drafts edited) grouped by these words and by
  sender, not from a category chosen in advance.
- **The comparison starts with the log.** The board's two timestamps give
  a rough before: tasks are closed in bursts, so the gap between them
  overstates how long work took.
- **The numbers stay on the machine.** The dashboard is a HUD spec over a
  source the owner registers (`LIVE-DASHBOARD-DESIGN.md`).

**Discovery.** A periodic pass over the counts sorts repeated patterns
into three bins:

- **Automate**: the same kind of thread or task, handled the same way
  each time. The pass drafts a mail rule or a skill. The owner installs
  it, as both stores already require.
- **Assist**: repeats, but each needs the owner's judgment. The manager's
  preparation for that shape is what changes.
- **Needs design**: a kind that stalls, spawns many tasks or has its
  drafts rewritten. That is a finding for a person, not a change.

## 11. Learning

Every intervention is a record the log holds once its step is built
(§13, step 1 says which): a lane the owner
moved, a plan edited, a draft rewritten, an ask ignored, a label or a reading
corrected.

- **`attempts.rs` already reads a verdict off the owner's acts.** A
  manager's attempt joins it unchanged: sent as written is good, edited is
  not good enough, rejected or steered is bad, nothing is no verdict.
- **Corrections to what a thread was read as and to a capture's shape are field
  corrections**, the form `MAIL-UX-DESIGN.md` §6 keeps, and they feed the
  same few-shot pool.
- **What the owner did is a label too.** A thread read as informational
  that the owner answered at length was misread. No grading is asked of
  the owner.
- **A change to the manager goes through the gate** (`candidate.rs`): a
  prediction written first, a holdout, and a brake.
- **Provenance still gates what is learned.** A rule learned from a
  session that read outside content is excluded as it is today.

## 12. Decisions for the owner

Each has a recommendation. W1 to W5, W8 and W9 were ruled by the owner on
2026-12-18, and W6 and W7 on 2026-12-19. None is open.

**W1. Does mecha start work on a capture without being asked?**
**Ruled 2026-12-18: the recommendation. Every capture is read; work starts unasked only for shapes the owner has turned to *do*, and every other shape offers.**
Today a run starts only when the owner hands a task over, or through a
follow-up or a schedule the owner accepted. The workflow rule in
`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` was that nothing there starts an
agent by itself, and F1 amended it for an accepted follow-up only.
- The reading of every capture is automatic. Work starts unasked only for
  shapes the owner has turned to *do*; every other shape offers
  (recommended).
- Work starts unasked for every shape mecha can help with, from the first
  day.
- Nothing is automatic; a marker at capture hands the task to mecha.

**W2. How is priority set?**
**Ruled 2026-12-18: the recommendation. Rank on the project, inherited by its tasks, and one "now" flag on a task.**
§3.2 of `TASK-AGENT-DESIGN.md` refused a priority field.
- Rank on the project, inherited by its tasks, and one "now" flag on a
  task (recommended).
- Three levels on every task: now, soon, someday.
- Keep §3.2: dates only.

**W3. Does the owner's own task get a working-on status?**
**Ruled 2026-12-18: yes, a seventh status the owner sets by moving the card.**
- Yes, a seventh status the owner sets by moving the card (recommended).
- No; the board's middle column holds only what mecha is running.

**W4. May a task close without the owner?**
**Ruled 2026-12-18: the recommendation. The manager closes its own steps; a board task closes on the owner's word or on a harness-observed fact the shape names, and the card says which.**
D6 and `GOAL-SYSTEM-DESIGN.md` §5.4 say only the owner closes.
- The manager closes its own steps. A board task closes on the owner's
  word, or on a harness-observed fact the shape names (the list item was
  added, the reply was sent), and the card says which (recommended).
- Only the owner, always.

**W5. How do asks reach the owner?**
**Ruled 2026-12-18: the bell, for every ask as it arises. Not the recommendation: the digest is not the channel.**
- One list, a daily digest in the morning briefing, and the bell only for
  an ask with a date inside the day (recommended).
- The bell for every ask as it arises.

**W6. Is a holding reply in the first version of Reply owed?**
**Ruled 2026-12-19: the recommendation. Later, once the lane is used.**
- Later, once the lane is used (recommended).
- From the start.

**W7. Does a project carry instructions or memory?**
**Ruled 2026-12-19: the recommendation. No. A name and a rank.**
- No. A name and a rank; revisit if the owner misses them (recommended).
- Yes, standing instructions per project.

**W8. Where does mail join?**
**Ruled 2026-12-18: the recommendation. Tasks and runs carry projects first; threads and notes follow.**
- Tasks and runs carry projects first; threads and notes follow when the
  thread record has its link (recommended).
- Everything at once.

**W9. Where does a reminder reach the owner away from the screen?**
**Ruled 2026-12-18: the recommendation. D4 stands; a reminder is an ask in the bell and the briefing.**
D4 of `AUTOPILOT-DESIGN.md` keeps notifications inside the web app.
- Keep D4; a reminder is an ask in the bell and the briefing
  (recommended to start).
- Reopen D4 for reminders only.

**Earlier rulings this changes**, to be confirmed with the decisions
above:

| Ruling | Said | Becomes |
|---|---|---|
| D1, `TASK-AGENT-DESIGN.md` | delegated to, never assigned; no assignee field | a lane is recorded on the task (§3) |
| §3.2, same | priority is not a field | W2 |
| §2.5, same | notes in passing that the board has no subtasks | still none: steps are held by mecha, never on the board (§4) |
| F1, `ASSISTANT-FOLLOW-THROUGH-DESIGN.md` | only an accepted follow-up starts a run by itself | W1 |
| B1, same | one door per act | the act is on the card (§6) |
| D6, `TASK-AGENT-DESIGN.md`; §5.4, `GOAL-SYSTEM-DESIGN.md` | only the owner closes a board task | W4: also a harness-observed fact the shape names |
| J4, `ASSISTANT-FOLLOW-THROUGH-DESIGN.md` | Jobs is a Tasks sub-tab | Autopilot takes it, as that design proposed |
| D5, D6, `AUTOPILOT-DESIGN.md` | open | §5 |

Unchanged, and relied on: the typed extraction (`MAIL-UX-DESIGN.md` §0),
D3 to D5 and D11 of `TASK-AGENT-DESIGN.md`, R6 and §14 of
`MAIL-RULES-DESIGN.md`, §6 of `LEARNING-AUTONOMY-DESIGN.md`, and that
only the owner authors the charter, a project or a rank.

## 13. Build order

One sequence for this design and for what is left of
`AUTOPILOT-DESIGN.md` §8, since 2026-12-18. Each step is a small pull
request and is useful without the next. Where a step is also a step of
that design, it says so, and it is built once.

1. **Built.** The state log, written by every path that changes a task,
   and the reading and reply events on a thread (`mail_events.rs`). No
   page reads them yet. **What the task log holds today is a task's
   creation and its status moves, and nothing else.** Every other change
   §10 and §11 read is logged by the step that introduces it, in that
   step's own pull request and never later, because the log cannot be
   rebuilt: the "now" flag and a notes edit in step 2, a lane move in
   and a capture's shape corrected in step 5, a step's own changes of
   state and a plan edit in step 6, an ask raised and answered in step
   7, a project label applied and corrected in step 9. A reading added
   to §10 or §11 later names its step here in the same change.
   Each of those is a new event in mecha-graph's task log
   (`gtd::TaskEvent`), so each such step has a pull request in that
   repository as well as here.
2. **Task fields**: notes, working-on (W3), and the "now" flag, which
   is the task half of W2. The project's rank is step 9. The status is
   a mecha-graph change and its mirror here (`closure::TASK_STATUSES`,
   and `brief.rs`, which counts a status it does not know as other).
3. **The card**: notes, activity, the comment box over the three routes
   that exist. With step 7 this is step 5 of the Autopilot design
   (actions on the card).
   **2026-12-21.** The step words moved out of Activity into their own
   part of the card, behind the warning when the run read outside
   content (§6).
4. **The item view**: filter, order, list and board, over the owner's
   tasks and mecha's runs. Autopilot's read-only page is this view with
   one filter, which is step 4 of that design; the Schedules view is
   beside it.
5. **The capture reading and lanes**, for `look-up` first, offering
   only. `list-item` waits for step 9: a list is a project drawn as a
   checklist (§8), so before projects there is nothing to add the item
   to and nothing to observe its close by. This step also gives every
   task made from a mail thread a harness-written name (§4). Two things come before it, because the manager
   changes how often runs start and how often the bell rings: a run
   records who started it (§4), and the bell keeps active hours (step 7
   of the Autopilot design, moved up).
   **2026-12-20.** Built the reading, lanes, owner corrections and the
   look-up offer.
   **2026-12-20.** Harness-written names for mail tasks are built (§4).
   Turning a shape to *do* is still ahead.
6. **Steps and the plan**, then `reach-someone` and
   `assemble-and-draft`.
   **2026-12-20.** By the owner's ruling, the `reach-someone` offer was
   built ahead of steps and the plan. **Start** launches one background
   run to find contact details or stage a draft for the owner to send.
   `assemble-and-draft` waits for the plan.
   **2026-12-21.** By the owner's ruling, steps stay in the run's
   transcript for now and a plan is approved through a parked question
   answered from the card. `assemble-and-draft` has its offer. A plan's
   proposal, approval and edit are in the question store with their
   times, and a step's state changes are in the transcript, so the task
   log gains no event for them yet; they move to the log with the steps'
   move to the memory store.
   **2026-12-21.** Each board run can now record an observation, including parked and resumed runs. Only fresh `reach-someone` and `assemble-and-draft` runs get earlier evidence automatically, at the cost of page fetches when it includes outside content.
   **2026-12-21.** Task runs and remembered web chats save steps in memory.
   **2026-12-22.** The card uses the current conversation's steps first.
   If it has no recorded step update, the card can show the task's saved
   list. The warning covers every conversation that wrote that list.
   Steps that cannot be traced to the current session are labelled as
   earlier work and do not count as progress by the current run.

   The card chat and background runs share one list per task. Handing
   over waits for the chat to finish saving. A conversation with no step
   update can pick up the checked list, including its saved checks.
   Picking it up makes the conversation private. Outside content or
   uncertainty in any writer’s record also brings the usual restrictions
   on sending. Forgetting a writer removes the shared list.
   **2026-12-22.** Before step 7, on the owner's word: a task that waits
   for something and is woken by the harness (`TASK-WAITS-DESIGN.md`).
7. **Asks as one list**, and their listing in the morning briefing. The
   bell is the channel (W5); the briefing only lists what is still open
   (W9). This is the Needs you section
   of the Autopilot design's step 5, and Pause all.
8. **Reply owed.**
9. **Projects**: create, rank, label by structure, the project's view,
   the checklist layout. With them, the `list-item` shape, and the log
   lines for a label applied and corrected.
10. **The dashboard**, once the log holds some weeks.
11. **Discovery**, and manager changes through the gate.
12. **Retire the old Tasks sub-tabs**, which is step 8 of the Autopilot
    design.

Four pieces of the Autopilot design have no step here and are built
beside these, since they touch other files: `Conclusion` reading the
call records, the quiet token with the no-model pre-check for schedules
(its step 6), other senders joining the bell (the rest of its step 7),
and the harness-sourced pick and evidence for an ask
(`AUTOPILOT-DESIGN.md` §5.1). Until that last piece is built, an ask
shows the question, its options and the taint warning, and no pick or
evidence at all: a run's own account is never shown in their place,
which is what keeps §6's "harness words only".

## 14. Not in this design

- Any change to what an unattended run may do, read or send.
- Per-project instructions or memory (W7).
- A project, a goal or a rank authored by a model.
- Notifications that leave the web app (W9), and Slack.
- Shared projects, or anyone's work but the owner's and mecha's.
- A query language for views.
- Automatic sending of anything, including a holding reply.
