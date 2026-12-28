---
title: Tasks
sidebar_position: 1.5
description: The task board in the knowledge graph, handing a task to a background run, stopping and steering it, and answering the questions it parks.
---

# Tasks

Your task board lives in the [knowledge graph](/docs/features/memory/graph), and
mecha can work items on it for you. Choosing **Start** begins a run in its own
conversation and workspace. You can stop or redirect the run while it works,
and if it needs a decision it parks a question for you instead of waiting. The
task stays yours throughout. The agent is delegated to, never assigned, and it
cannot close the task.

In **Needs you**, open a schedule, follow-up or browse and choose **Reject**,
or open a draft and choose **Discard**. You have five seconds to **Undo**.
Closing the card or switching views commits the decision. **Say why** stops
the timer so you can add an optional reason. Leaving then still rejects it, with
what you typed. **Back** cancels the decision.

## The board

`mecha tasks` reads and edits the board through the same `kg_task_*` tools the
model uses. There is no separate copy of the board. A configuration with no
graph server reports that fact instead of showing an empty board.

```bash
mecha tasks                                   # the board, actionable first
mecha tasks add --due tomorrow -- Reply to the reviewers
mecha tasks set task-1a2b3c4d --status next
mecha tasks list --closed                     # include done and dropped
mecha tasks source task-1a2b3c4d              # read what the task was captured from
```

A new capture lands in `inbox`. The other statuses are `working`, `next`, `scheduled`,
`waiting`, `done` and `dropped`. Closing a task is reversible: setting any other
status reopens it, and nothing is deleted. The full flag list is in the
[CLI reference](/docs/reference/cli#tasks).

### Projects and checklists

In **Tasks → List**, choose **New project**. If the name already exists,
choose an existing project, adopt a matching group or create a separate
project. **Options** lets you rename a project, keep it at the top, return
it to recent activity order, change its layout or archive it. Archiving
keeps its tasks. Open **Show archived projects** to restore it.

When one active project clearly matches an open task's name, mecha
files it there. It never files a task on a checklist by itself. Tap **mecha chose … · Change** on the card to pick
another project or **No project**. Once you remove a label, mecha
leaves the task unfiled. If the match is unclear, the task stays where
it is. Adding a project gives mecha a reason to check again.

For a list item, mecha checks your active checklists first, then your
other projects. Tap **Add to
Groceries?** to accept a match for a list called Groceries. Ignoring the
offer changes nothing. Run `mecha tasks labels` to see how often you
changed or cleared a label mecha applied.

Project headings fold. This browser remembers which ones you folded.
Unpinned projects with no activity in 30 days appear under **Show quieter
projects**. A task under a group you haven't adopted appears in **No
project**, with the group name beside it. **Show Someday** lists parked
tasks. **Bring back** returns one to its previous status.

Choose **Add task** in a section to fill in the project, or **New task**
to start with none. Only the name is required. Choose **Me** to keep it
yours. **mecha** and **Together** start a background run when you add the
task. If the run cannot start, the task stays and you see why. With
Together, mecha is told to show you a plan before it starts work, unless
it already knows the task is a look-up or a message to someone. Sends
still wait in Drafts for review.
**Mine** and **mecha’s** both include shared tasks.

Tap a task to see its card, then **Edit** to change its details. Changing
who does an existing task starts no work by itself. If you have turned that
kind on under **Starts on its own**, mecha may start it at the next check.
Choose a project there, or
drag the grip onto a project, even a folded one. Choose **No project** to
remove the label. In **All**, reorder tasks within a section by dragging,
using the card's move buttons or pressing **Alt+↑** or **Alt+↓**.
In **Board**, a drag between columns changes the task's status.
Use **Undo** or **z** while a change is pending.

Choose **Show as checklist** for a list of small items. Type in **Add an
item** and press **Enter** to add another without leaving the box. Ticked
items sink to the bottom. mecha skips the reading and offers for this list.

If you see List instead of Projects, update both mecha-graph and its MCP
server and check that they use the same database.

### What mecha offers to do

For an ordinary task mecha saves it first and then reads just its name.
An explicit choice of who does it takes precedence. When no one has chosen
and mecha is unsure, the task stays yours.

Open a task you haven't started to see the offer. Choose **Start** to
begin one background run.

- **mecha's** — Try “Which form does the lamp order need?” For a look-up
  outside mail, mecha offers to find the answer and say where it came from.
- **Shared** — Try “Contact the supplier about the gaskets.” For **Contact
  someone**, mecha can find contact details or leave a message in
  **Drafts** for your review. You make the call or send the message.
- **Shared** — Try “Draft the crate inventory note for the lamp order.”
  For **Gather material and draft**, mecha proposes a plan first. Once
  you approve it, mecha gathers the material and prepares a draft.
- **Shared** for **Make a decision**. Try “Pick a room for the workshop.”
  mecha shows what each option means for you, where the facts came from
  and what is still unknown. If it finds fewer than two real options,
  it says so. You choose. mecha takes no action and sends nothing.
- **Shared** for **Wait for something**. Try “Wait for the room booking
  email.” mecha looks for a way to spot the event and tell you when it
  happens. If it cannot set up the watch, it tells you and asks what to
  watch. A task that is already waiting gets no such offer.

With [memory](/docs/features/memory) enabled, fresh **Contact someone**
and **Gather material and draft** runs start with what earlier runs found
for the task. If those results include outside information, mecha cannot
fetch web pages during that run. It can still search the web. A look-up
starts without this search of earlier work so it can open pages.

Use **Kind of task** to correct a reading. Each correction resets who
takes the task. Choose **Keep it mine** to take it back. To see the offer
again, choose **Hand to mecha** for a look-up or **Share with mecha** for
a contact, draft, decision or wait that still says **Yours**.
Choosing **Keep it mine** also prevents an automatic start.

When you make a task from mail, the card shows the summary or subject
above the name mecha will give the run. By default mecha sets the kind
right away, without asking a model to read that name. A suggested reply
becomes **Contact someone** and starts in **Shared**. Other requests
show **Unsure**. You can share a mail task only if it has the default
name mecha gave it.
Older tasks named from the subject or summary stay yours, as do mail
look-ups. If you supply `--name`, the card shows your words instead.

For other captures, including tasks you name yourself, the scheduler
reads up to three unread tasks every five minutes, newest first, while
schedules are running. If readings will not save, update mecha-graph.

### Starts on its own

In **Tasks → Schedules**, turn on **Look something up**, **Contact
someone** or **Gather and draft**. All three start off. You can also use
`mecha tasks auto look-up on` and `mecha tasks auto look-up off`.
Decisions and waits always need you to start them.

Every five minutes mecha can start one task, oldest first, including
tasks already on your board. The card must have an offer, and you must
have made the task yourself. A task mecha added in a chat, or whose notes
mecha wrote, waits for you to choose **Start**, and so does one put off
until a later day or waiting on somebody. Tasks with
an open question, another decision waiting for you or a reply owed
stay put. **Pause all** stops new automatic starts. You can still
choose **Start** yourself.

The same limits apply as when you choose **Start**. Drafts wait for
you to send them. The card and Activity say **started by mecha**.
Only **Needs you** rings. If the run fails, the task goes back to
**Yours** with its previous status unless you edited it. The card
says how the run ended. mecha tries each task only once, even if the
run could not start.

### Idle tasks move to Someday

A task with no activity for 60 days, and no due or return date ahead or
in those 60 days, moves to
**Someday**, out of the main view. It stays open, and **Bring back**
returns it. A task stays on the board while it waits on someone, is marked
now, has a place you dragged it to, or has unfinished work or a question
for you. Filing a task, including when mecha applies a label, restarts
the 60 days. An unanswered list offer leaves the clock alone.
The scheduler checks every five minutes. Pausing schedules pauses
this too. To see what would move, run `mecha tasks sweep --dry-run`.

### Only you close a task

A model cannot change a task's status. Every model-facing copy of
`kg_task_update` is wrapped so that it refuses any `status` write — closing
and reopening a task are recorded acts with their own appraisal and hooks —
and names `mecha tasks set` as the command to use. A model can still change
due dates, contexts, the parent project (`project`) and who the task is
waiting on (`waiting_on`). Only you can move a task into or out of `working`,
edit its notes or change its `now` flag. A run can read all three.

mecha reads your saved notes when it takes the task or opens a new task
chat. Saving notes starts no work. The next start, wake or answer picks
up changes. The opening includes up to 4,000 characters and marks a cut.
Review and save older notes or notes entered directly in the graph on
the task card to include them in the opening.

The wrapper is applied before subagents are built, so a run cannot get
around it by delegating to a subagent. Delegated runs lose access to
`kg_task_update` entirely, and
`tasks work` refuses to start if a configured subagent allowlists it.

Closure goes through `mecha tasks set` because closing a task also appraises the
run that worked it. The transition into `done` or `dropped` builds an appraisal
from the delegated session and prints the verdict. See
[Closing a task appraises it](/docs/features/appraisal/reference#closing-a-task-appraises-it).

## Handing a task to a run

```bash
mecha tasks work task-1a2b3c4d
mecha tasks work task-1a2b3c4d --note use the revised budget figures
mecha tasks work task-1a2b3c4d --unattended
```

`tasks work` starts a fresh session titled `task: <name>`, seeds it with a
prompt built from the task record, and runs it in the task's own work
directory, `~/.mecha/work/<task-id>/`, unless you pass `-w`. The run gets up to
200 turns. It refuses to start in four cases:

- **The outbox is not configured.** A delegated run must stage its sends.
  Without `[outbox] tools` it refuses rather than sending for real.
- **The task is closed.** Reopen it with `mecha tasks set <id> --status next`.
- **A run is already working the task.** Stop it, or pass `--again` to start a
  second run alongside it.
- **The task's workflow was cancelled.** See [Workflows](#workflows) below.

While the run is going, the board shows the task as `waiting` on `mecha`. When
it finishes, the task moves to `waiting` on you, and the command prints how many
drafts it staged in the outbox. Nothing is sent. If the run fails, the task goes
back to the status it had before.

A terminal run is attended: it asks you before any tool call that needs
approval. `--unattended` has nobody to ask, so it works within fixed limits:

- Reads run, and sends are staged in the outbox.
- **In the task's own work directory, the run writes without asking.**
  `fs_write`, `fs_edit` and `shell` go ahead there. `shell` is included only
  when your [sandbox](/docs/features/security) confines it to that directory:
  no network and no extra `writable` path. Otherwise it is refused.
- A tool one of your [approval rules](/docs/reference/configuration#rule-and-approval)
  marks `allow` runs.
- Everything else that needs approval is refused rather than left waiting for
  nobody: a tool that changes something outside, and a write outside the work
  directory. A folder you [granted](/docs/features/security) is read-only to
  such a run, even where the grant says `write`.

The limits apply when `permission_mode` is `ask`. Under `read-only` every write
is still refused. If you pass `-w` to name a directory yourself, writes there
are refused as well, since the directory holds your files and not the run's.

To take over a conversation you started elsewhere, such as a task planned in
the web chat, pass `--resume <session>`. The run continues that transcript,
including its taint, so changing hands does not clear what the conversation
already read. mecha refuses the hand-over if another live run is still writing
that session.

### Stopping and steering

```bash
mecha tasks stop task-1a2b3c4d
mecha tasks steer task-1a2b3c4d focus on the budget section first
```

These commands reach a run in another process through files in
`~/.mecha/taskruns/`. A running task has a `.running` marker there. `stop` writes
a `.cancel` file, and `steer` appends to a `.steer` file. The run checks both
about every two seconds.

- **Stop** does not kill the process. It cancels the run's own token, so the run
  ends at the next safe point and keeps its partial work, just as Ctrl-C does
  in a terminal.
- **Steer** queues your text. It is added to the message that carries the run's
  next tool results, so the model sees the results and your instruction as one
  turn and keeps going.

Both commands exit with an error if nothing is running on the task. If a run
crashes, its marker names a process that no longer exists, so mecha treats the
task as not running and cleans up the marker. A new run clears any leftover
cancel or steer file before it starts, so an old request cannot affect it.

## Steps on the task card

With memory and planning on, the chat you open from a task card and
background runs share one step list. Handing over waits for the chat to
finish saving. A new run, a chat or a run resuming after a question can
pick up the saved steps if its conversation has never written a list.
An empty list counts as a write. A resumed `tasks work` run that doesn’t
pick up a list starts with an empty tracker.

Runs with `MECHA_SESSION_KIND=test` or `MECHA_SESSION_KIND=driven` and
trials launched by `mecha exp` skip saving and picking up the task’s
steps without a warning.

If a check came from another conversation and mecha can’t run checks
here, the `todo` tool tells the model to leave that step open. It also
refuses to remove or replace the check. A failed or refused inherited
check keeps the step open. If the shell returns 126 or 127, mecha records
the completion as unverified and keeps the check frozen. If a later writer
reopens and completes the step, mecha runs the same check again. A writer
cannot replace a frozen sentence with a command under the same step wording.
The model must wait for the result before revising the list again. A run can still
record its own steps with an unverified or failed check.

Picking up the list makes the conversation private. If a writer read
outside content or mecha can’t tell what it read, mecha holds outgoing
drafts for review and blocks direct sends to destinations it chooses,
including page requests. The terminal or server log reports the number
of steps picked up. It stays quiet if there’s no saved list or the
conversation has already written one. If reading the list times out,
the chat continues without loading or saving steps that turn. It can
try again on a later turn if it still has no list of its own.

Forgetting a writer removes the whole saved list. A chat that picked
it up can still show the steps already in use. It stops saving them
so they can’t recreate the forgotten list. The server logs each reason
for a failed pickup or save once while the chat is open. If you reopen
the chat, you may see the warning again.

Open **What mecha wrote** to see the current conversation’s steps. With
memory and planning enabled, the card can show saved steps if the current
conversation has no recorded step update. Clearing the list keeps it empty.
**From an earlier run** means mecha couldn’t confirm that the current
session wrote the saved list. If you resume a conversation that wrote
steps in a previous run, they still count as current.

If a chat or run that wrote the steps read outside content or mecha cannot tell
what it read, choose **Show steps** after the warning. When the saved list
changes, you’ll need to reveal the new version separately.

## Waiting for an event

A delegated task can call `wait_for` to pause until a date arrives, another
task finishes, a reply arrives or a custom check changes. It releases its model seat.
Run `mecha tasks list` to see the event, the deadline and the last check.
`mecha serve` checks dates and task completions each minute and continues
the same conversation. Pause all holds these starts.

You can ask for a specific time or a delay of 1 minute to 90 days.
If you ask mecha to check again in 30 minutes, it counts from the moment
the task sets the wait, even if the clocks change. The task card shows
the wake time and its time zone.

A wait for a reply counts working days from when you send the mail.
Waiting for another task or a custom check needs a deadline, up to 90
days away. If it passes,
answer the question with **Keep waiting** to repeat the interval,
**Go on without it** to continue on the next available pass, or **Stop**
to end the wait. If the event happens first, the question goes away.
If three checks show the other task was dropped or is missing, mecha
asks early. Asking for progress in the same chat keeps the wait. Starting
the task yourself ends it.

After five automatic continuations without your input or ten refused
starts, mecha asks you to pick **Go on** or **Stop**. The choices appear
in `mecha questions list` and in the question on the board.

### Waiting for a reply

For example, ask a task to draft a request for an estimate and continue
when the contractor answers. With mail routed to the outbox, the task
can wait for one address on that draft, including a Cc or Bcc recipient.
Open **Review draft** on the card to check the message and send it.
Until you do, there is no countdown. Rejecting the draft returns the
task to you. Failed or uncertain delivery leaves the clock stopped.

After you send, the card shows the address, the send time and when
mecha will ask you. **View sent draft** shows what you sent. The default is five working days, Monday through
Friday in your agent's time zone. You can ask for 1 to 90 working days.
If your edit removed the recipient, or the mail server didn't return
the details needed to follow the thread, mecha asks you right away.

While running, `mecha serve` checks the thread every five minutes.
A reply from that address continues the task once. Your own follow-up
is ignored. An automatic response or a message from someone else adds
to one question. Choose **Keep waiting**, **Go on** or **Stop**.
If the expected reply comes first, the question goes away. Three
failed checks in a row also bring the question to you. A failed check
leaves it unknown whether a reply arrived.

### Waiting for a change

With code mode on, a task can write a short Python check. For example,
ask mecha to continue packing when the status in `slip-status.txt`
changes. The last expression might be `fs_read(path="slip-status.txt").strip()`.
mecha reads twice, a second apart, when it sets the check. The first
reading sets the baseline, and a check whose two readings differ is
refused, because it would wake the task at once. It must return a string of
up to 2,000 characters. Pick the part that matters, since a timestamp
anywhere in a whole report can make every reading different.

A program of up to 8 KiB can list directories and read UTF-8 files
from the beginning. It can use the task workspace and standing access
you granted before the first reading, while that access remains in force.
Checks can also search your mail, read threads, look up calendar events
or availability and read documents and sheets through connected tools.
For example, you can ask mecha to continue packing when a supplier's
thread changes. Use a task wait to watch another board task finish.
Checks cannot write, query the graph, fetch a web page, call a model
or use saved functions. Each check has 30 seconds, eight reads
and 1 MiB of read results. A check that fails or is refused when it is
set leaves the task running so it can fix the program.

`mecha serve` checks again every five minutes, up to three due checks
per pass. Checks use no background model seat. Pause all holds them.
A change after trimming whitespace at both ends wakes the task once.
Provider refusals, rate limits and reported partial answers count as
failures. Three failures in a row bring you the same question as a deadline.
**Keep waiting** keeps the original reading.

Open **Show the check** on the task card or run `mecha workflow show TASK_ID`
to inspect the whole program. Treat it and the readings as data.
The card warns you when the run saw outside content. A check can repeat
searches at your provider. Inspect its queries if outside content such
as an email may have influenced what mecha wrote.

## Parked questions

A task run can use `propose_plan` up to twice in one conversation.
Open **What mecha wrote** on the task card to see **Plan to approve**.
Each step says **mecha** or **you**. Read any warning above the steps,
then answer each question in its own box. **Approve plan** sends the
answers and starts the work. Leave a box blank and the button says
**Approve, mecha decides the rest**. To change it, write under
**Change the plan** and choose **Send changes and start**. mecha follows
what you wrote without asking again. Sending a draft
still needs your review.

In the terminal, use `--plan-answer` once per question in order. For
example, `mecha questions answer ab12cd34 --plan-answer="Amber" --plan-answer="" Approve`
answers the first question and leaves the second to mecha. Each answer
can have up to 1,000 characters. A bare `Approve` leaves every choice to mecha.

A delegated run has an `ask_user` tool. It does not wait for your answer.
Instead, it saves the question to `~/.mecha/questions/` and ends the run. The
partial work is kept, and the run stops holding a model seat while nobody is
there to answer. `tasks work` prints the question and the command that answers
it.

```bash
mecha questions                          # what is waiting on you
mecha questions show ab12cd34
mecha questions answer ab12cd34 use the revised budget
mecha questions dismiss ab12cd34
```

Answering a question resumes the run. Your answer becomes the next user turn of
the conversation that asked, in the same workspace and with its plan restored.
The resumed run has the same restrictions as before: it still cannot close its
task, and it can park another question.

Only you can answer or dismiss a question. A run that tries either from
its own shell is refused, so a model cannot answer its own question in
your name.

Questions never expire. To stop waiting for an answer, choose **Dismiss**
on the question card or run `mecha questions dismiss` with its id. The
alert clears, the run stays stopped and the task is unchanged. You can
still read the question with `mecha questions list --all`, but you can
no longer answer it.

If the asking conversation had read third-party content, `list` marks the
question with ⚠, and `show` and `answer` warn you before continuing. An injected
model can ask a well-formed question too. The question will not resume if
another run is already working the task, so stop that run first.

`answer --unattended` resumes without terminal prompts. A question a background
run asked from the task's own work directory resumes within the same limits as
`tasks work --unattended` above; one asked from a task's conversation in the web
chat resumes with every write refused. Use it when nothing is
reading a terminal. Anything else that needs approval is then refused by policy
instead of being recorded as a denial from you. See the
[CLI reference](/docs/reference/cli#questions).

## Model seats

The local model server can only serve a few requests at once, so background
runs share a small pool of seats. There are three by default
(`DEFAULT_BACKGROUND_PERMITS`), which is one fewer than the server's four slots.
That keeps one slot free for your own turns. The seats are files in
`~/.mecha/permits/`. As with run markers, a seat held by a process that no longer
exists is reclaimed.

Only unattended runs take a seat. Chat, voice, Slack and an attended
`tasks work` never do. When the pool is full, an unattended run refuses to start
and does not queue:

- `tasks work --unattended` fails with *"the model is busy with N background
  run(s) (…)"*, names what holds the seats, and suggests running from a
  terminal, where the run is attended and does not need a seat.
- `questions answer --unattended` fails with *"your answer is saved; run
  `mecha questions answer` again when one ends"*.

## Workflows

Each delegated task gets a [workflow](/docs/features/automation/workflows) record
the first time it runs. The same record follows the task through `tasks work`,
a web chat on the task, and answered questions, and it collects the drafts and
questions each run leaves behind. Every one of those launches checks the
workflow first. If you cancelled it with `mecha workflow cancel`, or closed it,
all three are refused until you run `mecha workflow reopen`. The workflow also
refuses a new run while an earlier runner is still alive. Triggers do not read
workflow records, so cancelling a workflow does not affect scheduled runs.

## Dates in a capture

When you type or dictate a task in the web capture box, mecha looks for one date
phrase, such as `today`, `tonight`, `tomorrow`, `the day after tomorrow`,
`in 3 days`, `in 2 weeks` or a `YYYY-MM-DD` date. It shows the phrase as a chip
you can dismiss. The task name is saved exactly as you wrote it. The phrase is
passed to the graph's own `--due` parser, so mecha never works out the date
itself. Weekday names are not detected, and the due field stores only a date,
not a time of day.

## On the web

The **Tasks** tab of the [web surface](/docs/features/interfaces/web) is the same
board, with one tap per status change. It shows the task a run is working and
lets you stop or steer that run from there. Both buttons call the same `tasks stop` and
`tasks steer` commands.
