# The work manager: capture, a manager, and one list of asks

Design of 2026-12-17. It is the owner's direction from one long
conversation that day, written down so it can be ruled on. **§12 says
which decisions are ruled, and §13 which steps are built.** Since
2026-12-18 this design and `AUTOPILOT-DESIGN.md` are built as one
sequence, on the owner's word; §13 is that sequence. §9.1, how work on
a mail thread is agreed before it starts, was added on 2026-12-19 with
decisions W10 to W23, the last of them ruled on 2026-12-20. W24 to W28
were ruled on 2026-12-25, once most of Autopilot was in use.

It follows four web research passes (what AI assistants call a project,
the evidence on tags against folders, thirty years of systems that
grouped mixed work under one activity, and, for §9.1, products that
turn an email into work handed to an agent), a read of the live board's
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

What text reaches a manager run is unchanged, with one exception. A run
seeded from mail gets the typed extraction and a pointer, never the
prose (`MAIL-UX-DESIGN.md` §0, D4 of `TASK-AGENT-DESIGN.md`). The
exception is a job started from an agreed brief: its seed is a brief a
model wrote and the owner read, and §9.1 says why. The sender's own
prose still never reaches it. What does is a model's text, derived from
that prose, which the owner read first, and it is that read which makes
it safe. A task an automatic mail rule makes is named by the harness
from typed slots (`MAIL-RULES-DESIGN.md` §7). The manager changes how
often runs start, so it changes how often these rules are exercised, and
they are the reason it is safe to.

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
  outside content was in the run's conversation they sit behind the same
  warning a parked question does today. (One narrowing, W22: a mail
  job's brief draws its steps and done-when line with a provenance mark
  instead of that warning, §9.1; text about to leave keeps it.) What
  mecha wrote is never copied into Activity, the bell or the log. This
  keeps both promises: §4 puts the plan in front of the owner, who must
  be able to read it to approve it, and Activity stays words the harness
  chose.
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
  - **By reading where there is no structure, applied and not asked**
    (W24). One clear match is applied. Two that could both be right, or
    none, leave the item unlabelled. A label the owner removed is never
    applied to that item again.
  - **Always shown, one tap to change.** The measured accuracy of
    automatic assignment was about four in five. That was tolerable only
    where a wrong label was visible and fixed in one step.
  - **Never a prompt, and never a mode.** No "current project" to set.
    Opening a project's view is the switch.
- **Their order keeps itself** (W26): most recently worked on first. A
  project the owner drags is pinned where they put it.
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

### 9.1 The work row: a brief agreed beside the thread

Added 2026-12-19, from the owner's conversation that day; W16 to W23
were ruled the day after. In the words of `AUTOPILOT-DESIGN.md` §3 the
work here is a task producing runs; "job" below means that task and its
runs together. It is this section's shorthand only: it is not a word for
the web app's labels, and it is not `jobs.rs`, a tool's slow half, which
keeps the word in code. §9 says a thread can wait on work. This says how
that work is agreed: in Mail, beside the thread, before a run starts.
The owner's words: "I don't think just passing a string instruction is
enough for the email interface because there needs to be a way to
interactively create a plan and agree on the deliverable."

A web research pass came first: mail clients with an agent beside the
thread, how agents and people agree a plan, agents that write to other
people, how status returns to where work began, and the published
evidence. Its report is kept outside the repository with this design's
others. **No product it found does the whole loop.** The pieces exist
apart, and five parts of what follows had no precedent it could find:
the three-step offer on a message, a typed brief, a preview with blanks,
answers from other people folded into one reply, and a job's status on
the thread it came from. Coverage was uneven, and where a line below
rests on that pass it names the source.

**The row.**

- **It sits below the inbox list and the open thread, across both**
  (W14). Three layouts were drawn for the owner, who chose this one
  over a third column: the open row shows four things (the preview,
  the plan, the outgoing messages and the chat), and a row lays them
  side by side where a column stacks them and squeezes the chat.
- **Three states, one place.** At rest it is one line holding an offer.
  Opened it is the brief. While a job runs it is one line of status.
  The cost is reading height while it is open, so its height is the
  owner's to drag, and on a phone it is a full-screen tab (W20).
- **It is the card §6 describes, once that is built.** The aim is one
  component with two doors: opened from Mail it sits beside its thread,
  opened from Autopilot beside its run, and the row's chat is §6's
  comment box with the same four routes. Today there are two cards.
  `TaskCard.svelte`, the board's, has the box over the three routes
  that exist (`commentAction` in `task-view.js`: steer, answer, and
  start or reopen). `RunCard.svelte`, the run feed's, has none. So the
  row reuses the board card's box and adds the fourth route, the
  options a brief opens with.
- **One identity per thread, in its account.** The offer, the brief and
  the job are one item keyed to the thread. A thread is keyed by account
  and thread id together, as `mail_events.rs` keys it: two accounts can
  each hold a thread with the same id. Declining the offer drops the
  brief; dropping the task stops the run. Gmail's suggested to-dos work
  this way (AI Inbox, 2026): removing the to-do cancels the agent's
  task.

**The ladder: offer, plan, preview.** The owner asked for three steps:
mecha offers a named piece of work, then shows its plan, then shows
what the end product would look like. Each is cheaper to refuse than
the next.

- **The offer is harness words.** It is written from the shape the
  capture reading returned (§3), a closed set. For a mail thread that
  reading is given triage's typed verdict and never the message. The
  offer is fixed words because the thread is the sender's text and a
  line drafted from it would be the sender's words in mecha's voice. An
  email summary has been made to show a forged warning from hidden text
  in the message (reported of Gemini, July 2025; read in summary only).
- **Offers are rare and quiet** (W18). In one study of unasked
  suggestions about a third went unnoticed, and in another most people
  preferred proactive help until it came more often (Pu et al. and Chen
  et al., CHI 2025; both on programming). So an offer shows only on a
  thread triage read as `respond` or as carrying a request, one offer a
  thread. Today that is the same expression as
  `mail_triage::needs_body`, which answers a different question (whether
  to fetch the whole body), so the offer takes a predicate of its own
  and a change to one does not move the other. It does not ring, and it
  expires when the thread is acted on. **An offer nobody saw is not a
  refusal**, and the log keeps the two apart.
- **The plan and the preview are written only after the owner takes the
  offer.** No model time is spent planning for mail the owner would have
  ignored.

**The brief.** A typed record, never a prompt string.

| Field | Holds |
|---|---|
| Deliverable | one of a closed set: a reply on this thread, a new message, a report, a decision laid out |
| Goes to | for a reply or a new message, each address it would be sent to, written out; for a new message its subject too |
| Preview | the deliverable as it would read, with a named blank for each thing not yet known and where it will come from |
| Steps | the parts, in order, and who does each: mecha, the owner, or a wait |
| People to ask | each recipient as a typed address, and the literal message to them: its subject, its body, and any file it carries, shown as the outbox's card shows one: where it came from, its name, its size and its `sha256` |
| Done when | the harness-observed fact that closes the task (W4), such as the reply sent. The shape names the kind of fact; a model chose which thread or item it points at, which is why the line is marked |

- **The preview leads and the steps fold beneath it.** The one sizeable
  study of plan editing found that people did edit plans and that
  editing did not improve results and raised workload (He et al., CHI
  2025, 248 crowd workers on tasks that were not their own). A smaller
  one found people use a plan to state preferences and find plans too
  wordy (Magentic-UI, 2025, 12 people). Nothing compares editing a
  preview with editing a plan, so this is the part to measure first.
- **A job the owner starts with Start is the owner's run**
  (`StartedBy::Owner`), so a failure rings and the bell's active hours
  apply. The manager's quiet rule (§4) is for work nobody asked for.
- **Start is the agreement, and it fixes the brief.** Content that
  arrives later, such as another person's answer, fills a blank. It
  cannot add a step or a recipient. A change to either is an ask (§5).
- **A draft addressed outside the brief is refused, by comparing
  addresses, and raised as one `approve` ask.** No model takes part.
  The sets it is compared with are the addresses under *People to ask*
  for a request and under *Goes to* for the deliverable, both read by
  the owner at Start. An address that is only on the incoming thread,
  such as one the sender copied in, is in neither unless the brief
  wrote it out. Where the check runs depends on the draft:
  - **A new message names its recipients in its arguments**, in `to`,
    `cc` and `bcc`, so it is checked when it is staged, before the
    work goes on. All three are compared: the helpers a reply's check
    uses read `to` and `cc` only, and `bcc` is the one field whose
    addresses show nowhere on the thread. **Which set it is held to
    is the harness's to know, never read off the call**, since a
    deliverable sent as a new message and a request look the same in
    their arguments. A planned request is never staged by a run: the
    harness stages it from its row when the brief is agreed, and the
    draft carries that row's id. So a new message a run stages is
    either the deliverable or a request the brief did not plan. It is
    held to *Goes to* alone, and only where the brief's deliverable
    is a new message; anything else is the one `approve` ask, an
    address under *People to ask* included. The two sets are never
    joined.
  - **A forward is refused for a job started from a brief.** It
    names a thread and an address the model wrote, and carries the
    sender's message and attachments as they are. No deliverable in
    the brief's set is a forward, so nothing is lost.
  - **A reply names a thread and no address**, and staging fetches no
    thread, so it cannot be checked there. It is checked on the release
    card, which is the owner's act in any case. The card shows who the
    reply reaches as the thread stands then (`held_recipients`), and the
    release is held to exactly that list as it is today
    (`expect_recipients`): if the thread moves again before the send,
    mecha-mail refuses and the owner reads it again. The brief's *Goes
    to* is what the card compares with. A job that waited on other
    people will often find the thread has gained a message, so a
    difference is common and is not a fault. Each address the reply
    would reach that the brief did not write out is named on the card
    and must be accepted by itself before Release works; one click does
    not cover it. The reply is never sent to a cut-down list. For a job
    started from a brief the harness always passes the list, which is
    optional today. A new message refused at staging is marked on the
    release card as well, once its ask is answered. That mark is a
    second check and never the first: it is what an injection hopes the
    owner clicks past.
- **The end is checked against the blanks.** Each blank is either
  filled from the source the brief named for it (the reply on one
  outreach thread, one tool's result) or still shown as a blank in the
  staged draft. A fill from anywhere else leaves it a blank. The
  sender's own message is a recorded result too, so "any recorded
  source" would let a value the sender planted pass as filled. A blank
  is never written over with a guess. This is the question `grounding.rs`
  answers, and the check is built on it. One job is several runs, so a
  source is looked up in everything the item's sessions ever held
  (`Session::messages_ever`) and never in a live conversation, where
  a compacted result is only a marker that it went stale. The current
  run also holds its successful reads until its transcript is written.

**The planning conversation.**

- **It reads the thread's own words** (W13), through the mail tool, as
  any chat that opens a thread does, and it is armed from that read.
  This does not reopen the first settled decision of
  `MAIL-UX-DESIGN.md` §0: the harness still puts no prose into any
  prompt (`Record::for_privileged_run`). The model reads the message by
  a call it makes, and the taint records it.
- **What it writes is marked by field.** Everything in the brief
  derives from what a third party sent, so a warning on every line
  would be a warning on none. The fields that decide what leaves and
  to whom keep the full warning §6 describes: the preview, each
  message to a person, and every address, under *People to ask* and
  under *Goes to*. An address is shown whole, never as a display name
  alone, since a lookalike address is the lever an injected thread
  has. The deliverable's kind is one of four harness words and needs
  no mark. The steps and the done-when line take one small
  provenance mark instead (W22). That is a ruling about more than
  how the row looks: the steps are also what the run is told to do
  (the next bullet but one), and the owner's read of them is the only
  gate on that instruction. What bounds a step the owner read past is
  not the mark but the arming (W23), the fixed brief, the address
  checks and the blanks check. The record keeps the brief as offered
  and as approved, so how often a step is edited before Start can be
  read from it.
- **It fills the brief and sends nothing**, the shape `mail_write` has
  with the compose form.
- **The prompt is the approved brief, and every run the item starts
  is armed on both counts before its first turn**: it holds private
  data and it holds outside content. This is a property of being
  started from a brief. It is not read off the planning conversation's
  recorded taint, which could be missing a count, or missing
  altogether for a brief made from a template. It holds for the run
  Start begins and for each wake after it: a wake is a new
  conversation, and would otherwise start clean with the same
  model-written prompt.
- **Start reads the armed mark on every attempt.** A fresh task session
  would otherwise begin with empty taint. The mark is recorded on the
  item with the brief, and the path that starts a task's run reads it before
  the first turn. **The mark can only arm; its absence never clears.**
  An item that holds a brief and no readable mark (a write that stopped
  between the two, an item from an older build, a field this build does
  not know) starts its runs armed all the same, and an item whose record
  cannot be read at all does not start. Unknown is never clean, as
  `carried_taint` already rules for a proposal with no recorded taint.
  The owner read the brief, so this is stricter than the owner's own
  accept in `TRIFECTA.md`, and the opposite of the nearest existing
  code: `job_proposal::trigger_for` gives a prompt the owner accepted no
  taint, and `carried_taint` gives none where the record shows no
  outside content. A Start built on either would run a model-written
  prompt for a turn with `http_fetch` still open. A test holds that a
  run started from a brief is armed before its first turn whatever the
  planning conversation recorded, a second holds it for a wake, and a
  third for an item whose mark is missing or unreadable.
- **This changes D4 of `TASK-AGENT-DESIGN.md` for these jobs only.** D4
  says no model writes a run's seed, because a model-written seed is
  an unreviewed instruction entering a privileged run. The brief is
  written by a model that read the sender's words, so it is a
  model-written seed. D4's objection does not hold for it: the owner
  reads the brief itself before Start, and the run it starts is
  armed from its first turn, so it is not privileged. D4's amendment
  counts arming a run before its first turn as a harm; here it is
  done on purpose, and it is what the exception rests on. Every other run
  keeps D4 as it stands.

**What the job may do** is §4's, unchanged, and `TRIFECTA.md` holds the
map. A job started from mail holds private data and outside content from
its first turn. It reads, it searches through the blind backends at
quick depth, it writes a report into its own folder, and everything it
would send is staged, a reminder included (W17). One thing mail asks for
often is refused: opening a link the message carries, since `http_fetch`
takes a URL the model writes. A tool that opens a message's link by its
position could be argued as `mail_message_pdf` was
(`effect::fetches_fixed`), and that argument is `EGRESS-DESIGN.md`'s to
make before anything is built (W19). It starts from one difference: that
tool lets the model choose only which message, where this one would let
it choose among links the sender planted, and a sender who sets the
choices can make the choice carry something.

**Asking other people, and waiting.**

- **By email only.** Slack direct messages are not in this (W12).
- **Planned requests are written into the brief**: the recipient and the
  literal message, read by the owner before Start. They are staged as
  drafts when the brief is agreed, and **Start is the owner's release of
  all of them at once** (W16). No run sends them. Start stands in for
  the outbox's own card, where the owner reads a draft's exact
  arguments, so the two must be the same bytes: the harness writes each
  staged request from its row in the brief and nothing redrafts it, and
  at Start a draft that differs from its row is refused. A test holds
  that the row and the staged arguments are equal, over every argument
  the draft has: a subject or a carried file the row does not show is a
  difference. A carried file is pinned when its request is staged
  (`carried::pin`), and the row shows the pin's fields, the path among
  them, since a name alone is the one field two different files can
  share. A request the run finds it needs later is one `approve` ask.
- **One request per person, each on its own thread.** So the item holds
  several references: the thread it came from, each outreach thread,
  the run, the staged drafts and the deliverable. Start releases the
  rows in order. A failure leaves the other rows alone. Try again
  replaces only that person's known-unsent draft. If delivery is
  uncertain, the owner checks Sent first.
- **A reply is matched by the harness, by account and thread.** A reply
  from the person asked wakes the work as a follow-up does (§4), in a
  run marked `StartedBy::FollowUp` (W21).
  For a released request with a structured receipt, the harness writes
  `request_sent` and then `answer_arrived` at the first matching answer.
  Both use account, thread, message and draft ids, without message text.
  A missing account is reported. An older build counts an unfamiliar
  word as unknown. These are separate from inbox `classified` and
  mecha's own `replied`. The outbox writes `message_sent` for a released
  new-message deliverable. A released reminder records `nudged`.
  One reply wait holds the requests. Answers in one check share a run.
  While a blank needs an answer, the run leaves the draft unstaged and
  waits on the remaining people with their original deadlines. Only the
  owner can go on without a named answer. Its blank stays in the draft
  and must be filled before release.
  Each wake is its own run: its own row on Autopilot, its own bell
  decision. So **the item groups its runs**, and the feed does not. A
  reply is outside content arriving in an armed conversation, which is
  why the brief is fixed first.
- **Not every message on an outreach thread wakes the work.** The
  match is by thread, so anyone who can reply on that thread could
  start a run, and nothing would bound how many. So only a message
  from the person asked wakes it, once for each request, and anything
  else on the thread becomes one ask of the owner (W21). "From the
  person asked" is a comparison the harness makes, the message's
  sender address against the address the brief named for that
  request, whole and exact. A sender address can be forged, and the
  rule does not rest on it being true: a forged answer buys one run
  for that request, and the run is armed, so every send it makes is
  staged for the owner. **The asks are bounded too: one open ask for
  each outreach thread.** A message that does not wake the work (from
  someone else on the thread, an automatic reply, or a second answer
  from the person asked once their one wake is spent) joins the ask
  already open for that thread and raises no new one, and the bell
  rings for the first only. So a thread can cost the owner one run
  for each request and one ask at a time, however many messages
  arrive on it. A second answer the owner wants used is theirs to
  send on: the ask's act starts the next run, as the owner's.
- **Waiting on a named person is its own state**, shown with the name
  and since when, apart from waiting on the owner. It is the item's
  state, derived from the events on its outreach threads (the request
  released, and the new word for an answer arriving). The name comes
  from the brief, joined by account and thread id: a mail event line
  holds no address. The brief always records its account, so each of
  the four new words is written with it, every time. Today's
  `replied` line may leave the account out; these may not, and nor
  may a `replied` line written for a job started from a brief, which
  is how the commonest deliverable is recorded. A line of
  theirs that arrives without one is a fault the reader reports, and
  never a line it skips: skipped, a request would not show as waiting,
  or an answer would never end the wait. It is not a
  run's: the run that sent the request has ended, and `Conclusion`
  gains no word for it. No product the research found draws the two
  apart.
- **A nudge is fixed wording, staged like any other draft** (W17).
  At the deadline, **Draft a reminder** stages one reply per silent
  person named in the question. Each answers the original request
  and goes to that person alone. Rejecting it restores the question.
  Only the owner's release renews the deadline. There is no second
  reminder for that request.
- **The reply to the sender is always the owner's release.** The person
  who wrote the message is the one recipient an injection wants.
- **The aim is two acts per job**: Start, and sending the finished
  reply. Both are things the owner would read anyway. The documented
  failures elsewhere were sends an agent made where "ask first" was an
  instruction and not a gate (Instinct, August 2026); here the gate is
  the outbox.

**Status.**

- **Derived from the record, in closed words**, as `Conclusion` is. On
  the thread's line in the inbox it is a chip; in the row it is the
  status line; on Autopilot it is the run's row, and each links to the
  other.
- **What needs the owner says which kind it is**: a question, a message
  to approve, or the finished deliverable to read. §5's kinds already
  hold the first two apart.
- **Asked in chat, status is answered from the record**, never from the
  run's account of itself. A message typed to a live run steers it (§6).

**The record.** From the first build, since the log cannot be made
afterwards (§10): the offer and what became of it; the brief as
proposed and as approved, by which fields changed; the deliverable as
staged and as sent; each request sent, answered and nudged; each ask
and how long it waited. Ids, closed words, counts and times, as
`mail_events.rs` keeps, and never the text. Anything counted per job is
counted by item and never by run row, since one job is several runs.

- **Each of an offer's words has an act behind it.** *Shown* is written
  when the row draws the offer with its thread open. *Taken* and
  *declined* are the owner's two buttons. *Expired* is written when the
  thread is acted on with the offer still open, and dismissing the
  thread is one such act: it writes *expired*, never *declined*, and
  drops a brief that has not started. It does not stop a job already
  running, which only dropping the task does. An offer made and never
  shown is exactly that: a line for the offer and no *shown* line. A
  reader calls it not seen, and never counts it with the refusals.
  Nothing is written for the owner not looking.
- **Two stores, named per line.** What is about the item goes in the
  item's state log, which is mecha-graph's task log (§10): the offer
  and its words, the brief proposed and approved, each ask. What is
  about a thread goes in `mail_events.rs`: each request sent, answered
  and nudged, and the deliverable sent. The deliverable as staged is
  the outbox's own record of the draft and needs no new line.
- **"Declined" is the offer's word, because "dismissed" is taken.**
  It is the thread's own state (§9), behind the Dismiss button on the
  open thread, and a reminder's. Old run verdicts carry it too.

**What the record is for.**

- **It makes kinds of work countable**: declining a review, booking an
  appointment, filing a fact, seeing a reference letter through.
- **`attempts.rs` reads the verdict** off what the owner did (§11).
- **A kind approved unchanged several times may be offered as a
  template.** Turning a kind from *offer* to *do* stays the owner's act
  (§3).
- **§11's provenance rule stands.** These sessions read outside
  content, so nothing from them enters the rule store. Whether a brief
  may feed the code library's outside tier (`ARCHITECTURE.md`) is not
  decided here.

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

An open decision carries a recommendation, and a ruled one the choice
it was made over. W1 to W5, W8 and W9 were ruled by the owner on
2026-12-18, W6, W7 and W10 to W15 on 2026-12-19, and W16 to W20 on
2026-12-20. W21, W22 and W23 were ruled later on 2026-12-20, each as
recommended. No decision here is open.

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

**W10. How is work on a mail thread agreed?**
**Ruled 2026-12-19: interactively, as a plan and a deliverable the owner agrees before the run starts (§9.1). An instruction string is not enough.**
The other choice was the instruction string a task takes today.

**W11. Does mecha propose the work?**
**Ruled 2026-12-19: yes, in three steps the owner can refine: the offer, the plan, and what the end product would look like. The owner approves the launch.**
The other choice was that the owner starts every piece of work by
asking.

**W12. Does a job ask other people over Slack?**
**Ruled 2026-12-19: not now. Email only.**
The other choice was Slack direct messages as well.

**W13. Does the planning conversation read the message's own words?**
**Ruled 2026-12-19: yes.** The other choice was the typed extraction
alone, which is safer and plans vaguely. §9.1 says what the choice
costs and what it leaves unchanged.

**W14. Where does the work sit in Mail?**
**Ruled 2026-12-19: a row below the inbox list and the thread, resting as a one-line offer.** Chosen from three drawn layouts, over a third
column.

**W15. May a job send to a recipient the owner trusts without asking?**
**Ruled 2026-12-19: not in the first build; decide once the system has been used.** The log (§9.1) will say how many approvals a job takes.
The cost if it is ever allowed: a crafted message could get words of
its choosing sent to that person in the owner's name.

**W16. Does Start send the requests written into the brief?**
**Ruled 2026-12-20: yes. Start is the owner's release of every request the brief shows.**
The other choice was each request staged and released by itself, which
is how every other send here works.

This is the ruling with the most security weight. The
recipients in a brief are named by a model that read the sender's
words, so Start releases, at once, several messages to
destinations a tainted model chose. What makes yes defensible is that
the owner reads each recipient and each message itself, and not a
summary of them. The check on later drafts compares against that same
list, which a model wrote and the owner approved.

**W17. Does a nudge go without approval?**
**Ruled 2026-12-20: no. A nudge is a staged draft like any other, and nothing is sent without the owner's release.**
§14's refusal of automatic sending stands with no exception. The
recommendation had been yes for a nudge in fixed wording to a
recipient the brief named. It met only one of the two counts
`TRIFECTA.md` sets for a send with no model in it: the wording was
fixed, but the address came from a brief a model wrote.

**W18. Which threads get an offer?**
**Ruled 2026-12-20: only a thread triage read as `respond` or as carrying a request, one offer a thread, never a ring.**
The other choice was every thread the capture reading can name a
shape for.

**W19. May a job open a link the message carries?**
**Ruled 2026-12-20: not until `EGRESS-DESIGN.md` holds the argument for a tool that takes a position and no URL.**
The other choice was never.

**W20. The row's behaviour.**
**Ruled 2026-12-20: its height is the owner's to drag, it shrinks to a status line while a job runs, and it is a full-screen tab on a phone.**
The other choice was a fixed height.

**W21. What may wake a waiting job?**
**Ruled 2026-12-20: only a message from the person asked, once for each request. Anything else on that thread becomes one ask of the owner.**
The other choice was any message on an outreach thread.

**W22. Does every line of a mail job's brief sit behind §6's warning?**
**Ruled 2026-12-20: no. The preview, each message to a person and every address keep the warning, since they decide what leaves and to whom. The steps and the done-when line take one small provenance mark.**
The other choice was the warning on every line.

**W23. Does a job started from a brief start armed?**
**Ruled 2026-12-20: yes. Start marks the job as holding private data and outside content before its first turn, whatever the planning conversation recorded. Every send is staged and `http_fetch` is refused from the first turn.**
It is the premise W10's change to D4 rests on. The other choice was a
clean start, as any prompt the owner read and accepted has today,
armed when the job first reads the thread: a model-written prompt
would then run for a turn with nothing refused.

**Rulings of 2026-12-25.** The premise of all five: what waits for the
owner to file, tag or tap it goes unused, so each needs nothing of them.

**W24. How does a label reach an item with no structure to go by?**
**Ruled 2026-12-25: mecha applies it when one project clearly matches, shows it, and leaves the item alone when unsure.**
It replaces §8's list of up to three to tap. The label is a harness word
over a quarantined reading, chosen from the owner's own projects, and
changes nothing about what a run may read or send. How often the owner
corrects it is counted from the first one applied.

**W25. What happens to a task nobody has touched?**
**Ruled 2026-12-25: after 60 days with no activity and no date ahead, the harness moves it to Someday.**
Someday is out of the main view, a filter away, and one tap from coming
back. It is not a closure: nothing is dropped, deleted or counted as
finished. A task waiting on somebody, held by a run, stopped on an ask,
marked "now" or pinned in the owner's order is never moved. One brought
back starts its 60 days again. Open tasks made before the capture reading
are read once, a few at a time.

**W26. Who ranks the projects?**
**Ruled 2026-12-25: nobody has to. Recent activity orders them, and a drag pins one.**
W2 stands: the task inherits its project's place.

**Rejecting an ask (ruled 2026-12-26).** Reject on a proposal and Discard
on a draft need no reason. Each offers five seconds to undo. Say why pauses
the decision for an optional explanation. Back cancels it.

**W27. When do the old Tasks sub-tabs go?**
**Ruled 2026-12-25.** The owner compared two mock-ups and chose
**One page**. Tasks absorbs Autopilot when projects land. Its views are
**List**, **Activity** and **Schedules**. List puts all asks first, then
a line about mecha’s activity, then the tasks by project. An ask opens in
place. Show the draft or plan before offering Send or Approve. Activity
puts runs to check first. Follow-ups sit below the schedules.

Projects are not a row of filter buttons, which would
sprawl: each is a section that folds, holding its tasks, with one more
section for tasks in none. A task is dragged into a project or out of it,
made inside one, or made in none. A button opens the form for a new task,
which also takes who does it, a date, a project and notes. Only the name
is required. On a phone the form scrolls and its Save stays in reach.

**W28. Is the dashboard next?**
**Ruled 2026-12-25: no. It and discovery wait until the log holds enough to show a pattern.**
Until then the morning briefing carries a short summary once a week: what
was finished, what is stuck, what mecha did. Counts and task names only,
from the logs, with no model.

**Earlier rulings this changes:**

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
| §6, this design | what mecha wrote in a run that held outside content sits behind a warning | W22: in a mail job's brief the steps and done-when take a provenance mark; text about to leave keeps the warning. The marked fields are also the run's seed (the D4 row below) |
| `AUTOPILOT-DESIGN.md` §3 | "job" is kept only for `jobs.rs` | §9.1 uses it as shorthand for a task and its runs, in this document's prose only; no label and no symbol takes it |
| §8, this design | up to three labels suggested, to tap | W24: one clear match is applied |
| W2, this design | the owner ranks projects | W26: recent activity does, and the owner may pin |
| D4, `TASK-AGENT-DESIGN.md` | no model writes a run's seed | W10 and W23: a job started from a brief is seeded by it; the owner approved the brief and the run starts armed (§9.1). Unchanged for every other run |

Unchanged, and relied on: the owner's own accept of a proposed job in
`TRIFECTA.md`, which still starts clean (W23's armed start is a task's
run, a case beside it and no narrowing of it), the typed extraction
(`MAIL-UX-DESIGN.md` §0), D3, D5 and D11 of `TASK-AGENT-DESIGN.md`, D4
outside W10, R6 and §14 of `MAIL-RULES-DESIGN.md`, §6 of
`LEARNING-AUTONOMY-DESIGN.md`, and that only the owner authors the
charter, a project or a rank.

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
   **2026-12-27.** The owner can turn each offered shape to *do* in
   Schedules or `tasks auto`. The sweep tries one task, oldest first,
   and a failed attempt returns quietly to Yours.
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
   **2026-12-23.** Autopilot, task cards and `mecha asks` read the open
   stores together. Schedules can add the list at delivery with
   `list_asks`. The bell keeps its rules. No source produces `do` yet.
8. **Reply owed.**
   **2026-12-23.** Built §9 through the final send. Reply after links
   one open task to a thread. Start is the owner's tap. Work done or a
   staged reply brings it back, as does a missed date, once. Sending,
   recording an outside reply or dropping the task ends the obligation.
   The holding reply remains later work.
9. **Projects**: create, order, label by structure, the project's view,
   the checklist layout. With them, the `list-item` shape, and the log
   lines for a label applied and corrected. In this order, each its own
   pull request:
   1. The store, in mecha-graph: the owner's projects, their order, the
      label's log lines, and Someday.
   2. The one page (W27), with the project filter, making and pinning a
      project, the chip on a card, runs labelled from their task or
      schedule, and the checklist.
      **2026-12-25, part 1.** To do groups tasks by project, with
      creation, adoption, pinning, filing by drag or form, checklists,
      an owner choice of lane and a start on add for mecha or Together.
      Someday can be viewed and a task brought back.
      **2026-12-26, part 2.** Tasks now holds List, Activity and Schedules.
      The badge counts asks. Needs you also serves runs without tasks.
      Activity includes unread results and links a run to its task by id
      for the project name. Schedules includes system timers and follow-ups.
      With the board off, Activity opens first and holds Needs you and the
      review links. Giving a schedule a project remains open.
   3. Someday (W25) and the reading of older tasks.
      **2026-12-27.** Built. `mecha tasks sweep` does both, idle tasks
      first, and the scheduler starts it every fifth minute. A reading
      restarts a task's sixty days once.
   4. Labels by reading (W24), and a list item offered to its list.
      **2026-12-27.** The sweep applies one clear match or offers a
      checklist on the card. `mecha tasks labels` counts owner corrections.
   5. The weekly summary (W28).
      **2026-12-27.** Schedules with `list_asks` add the last seven days
      once a week at delivery. `mecha tasks week` shows the same view now.
10. **The dashboard**, once the log holds enough (W28).
11. **Discovery**, and manager changes through the gate.
12. **Retire the old Tasks sub-tabs**, which is step 8 of the Autopilot
    design. Moved into step 9 (W27).

§9.1 adds to steps 6 to 8 and is built with them, in this order, each
its own pull request:

1. **The brief's record and its log lines**, with nothing reading
   them. This is also a pull request in mecha-graph, since the item's
   lines are new events in its task log (step 1's rule), of a kind that
   log does not hold yet: an offer shown is not a move from one status
   to another.
2. **The row**, showing an offer and a brief it cannot yet start.
3. **The planning conversation** filling the brief.
   **2026-12-24.** Steps 2 and 3 are built in web Mail. The row keeps
   a recorded conversation per thread and account. Agree binds the
   open mail task or captures one and records the reviewed brief.
   A direct edit protects that whole field through later proposals.
   The preview leads, with a warning above it. Planning survives a
   page reload and can be stopped. The first question checks an
   undecided commitment and can offer up to four answers. Agreement
   survives the end of the work.
4. **Start.** The brief as the prompt; the mark that arms every run the
   item starts, read by the path that starts a task's run, written in
   the order `open_run` in `commands/trigger.rs` already keeps for a
   schedule's run (the taint record lands on the transcript before the
   brief does, and a failed append fails the start, so a session picked
   up from its transcript never reads clean), with a test for the first
   run, one for a wake, and one for an item whose mark is missing or
   unreadable; the blanks check with its walk across an item's sessions;
   the reply or new message staged; and the word for a deliverable sent
   as a new message.
   **2026-12-24.** Start agrees and starts the mail task. Each attempt
   records its protections before the approved brief. A staged reply
   or new message needs owner release. Step 5 uses that same task and outbox.
   Saved reports and decisions still need a verifiable completion record.
   **2026-12-24, job checks.** Lookup blanks accept a cited read from
   the named family. The card flags missing files and missed recipients.
   Known-unsent requests can be replaced at Start. Uncertain attempts
   require the owner's Sent check. Ended work leaves the thread free
   for another plan. `measure_local_jobs` exercises six approved jobs.
5. **Built. Start sends up to twelve reviewed requests.** Each has
   its own receipt, recovery, clock and first answer. One task claims
   the wake. The row names who answered and who is still to answer.
6. **Built. Draft a reminder** stages fixed wording for the owner to
   release (W17). The same thread stays open for the answer.

**Three rulings of 2026-12-20 set what three of these steps build.** The
planning step draws the brief as §9.1 marks it by field: §6's warning on
the preview, each message to a person and every address, a provenance
mark on the steps and the done-when line, and no mark on the
deliverable's kind (W22). Start arms the item's runs (W23). In the
request step, an answer from the person asked wakes the work once for
each request, and any other message on an outreach thread is an ask of
the owner (W21).

None of it starts before step 6 of the list above, whose steps and
plan the brief is made of. The offer needs step 5's capture reading.
The reply's return is step 8.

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
- Automatic sending of anything, including a holding reply or a
  reminder (W17).
- A job asking other people over Slack (W12).
- Sending to a trusted recipient without the owner (W15).
