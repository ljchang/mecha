# Waits: a task that stops until something happens

**Status as of 2026-12-23.** The owner agreed to this design in
conversation. Part 1, custom checks (2a), one web page on a schedule (2b), reply waits (3) and schedule checks (4), including chat proposals, are built. Section 7 records the decisions and defaults.

The owner said "tasks might require emailing and waiting for a response"
and described a custom check as "just a trigger doing something
conditional on the check is different". They also said "it makes sense
to have prebuilt ones for common tasks that can be typed. Also custom
things that we didn't think of."

## 1. The problem

Before task waits, a task run ended and the owner had to notice the
event and start the next run. Three existing mechanisms covered parts
of the problem.

- An accepted follow-up wakes a conversation at a time
  (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` §Step 2). Only the web chat and the
  TUI register `propose_follow_up`; a task run has no such tool.
- `mecha workflow depend` records that one workflow waits on another. It
  blocks a start and never causes one.
- `mail_events.rs` recorded classification and outgoing replies.
  Part 3 adds the request and its first matching answer.

No model has to run while a task waits. The harness checks, on a timer,
and starts one run when the check fires.

## 2. The record

A wait belongs to the task's workflow (`workflow.rs`) and holds:

| Field | Holds |
|---|---|
| id | the harness's, never the model's |
| for | what fires it: one of the kinds in §3 |
| then | one line: what the run means to do next, in its own words |
| deadline | set at release for a reply, at creation otherwise. At it the owner is asked (§5) |
| created | when, by which session, and that session's taint |
| checked | the last check's time and its closed result: `not yet`, `fired`, `cannot check` |
| state | `waiting`, `fired`, `expired`, `cancelled` |

**One open wait and one runner per task.** A brief's reply wait holds
one entry per request. Each keeps its draft, account, thread, address,
release time, deadline and first answer. Older single replies still run.

`then` is a model's text. It is shown under the card's existing warning
when the session that wrote it read outside content.

## 3. What can fire a wait

**Typed kinds**, checked by code in the harness, for what is common and
must be exact:

| Kind | Fires when | Part |
|---|---|---|
| `date` | the time has come | 1 |
| `task` | another board task is done | 1 |
| `reply` | a message arrives on a named thread from the address asked | 3 |

Calendar responses, files and GitHub are candidates later. A new kind is
one check and one line of wording. The kind is a closed enum on disk: a
build that does not know the word reads `unknown`, which is shown as
`cannot check` and still meets its deadline.

`reply` follows W21 (ruled 2026-12-20; recorded in #1172): only a message
from the person asked wakes the work, once for each request, compared by
whole address, case-insensitively. Ignore the owner's own messages.
An automatic reply or a message from someone else joins one open
question per thread. In a brief, keep checking the other threads while
answers are outstanding. A second answer can join a question but cannot
earn another automatic wake.

**A custom check** (part 2) is a program the run writes, for what nobody
planned for. It runs in code mode's interpreter (`tool/code.rs`) with
code mode's reach: read-only tools with no egress, every call through the
gate, no prompt to a person. It returns one short text. The harness keeps
the first result as the baseline and the wait fires when a later result
**is different**. Its rules:

- **The program returns the part that matters**, a status or a price and
  not a page. The length is capped, and the tool's description says why: a
  whole page differs on every read.
- **It runs twice when the wait is set**, a second apart. A program that
  fails then, or that gives two different results, is refused at the call,
  while the model can still fix it. On the first live run (2026-12-22) a
  program counted the seconds that had passed, so it would have woken the
  task at its first check.
- **A failure is never "no change".** It is `cannot check`. After several
  failures in a row the owner is asked, before the deadline.
- **Admit only plain reads.** An MCP tool must pass code mode's admission
  with exactly `Read`, egress `None`, read-only, non-destructive and
  outside the outbox. That includes mail, calendar, document and sheet
  reads. The only built-ins are `fs_read` and `fs_list`. Use kind `task`
  for board completion. Graph reads record use and a five-minute poll
  would distort that record. Web tools and `document_read` stay out.
- **Bound each sample.** Allow eight reads, 1 MiB of tool results and
  30 seconds. Start only the servers owning saved tools named in the
  program, and recheck admission on every run. A missing required server,
  refusal, rate limit or reported partial answer fails the sample.
  Reading a provider can make network requests. An injected mail can
  cause repeated searches of the owner's own mailbox and choose when
  the task wakes.
- **No sub-calls to a model** (`llm_query`, `llm_map`). The point of the
  check is that it costs no model time.
- **It is stored whole and shown on the card**, and a changed program is a
  new wait.
- **Its result is outside content** when any read behind it was, by code
  mode's own rule (`ToolOutput::external`). The run it wakes is armed with
  that before its first turn.

**A web page (2b, built for schedules only).** The owner ruled on
2026-12-23 that a check can visit only the exact address on the card
accepted by the owner or the chat's standing auto rule. The check
cannot change that address or add anything to it.
A task's `wait_for` has no such card and takes no address.

The harness visits one fixed https address before each sample. It binds
two strings from that response. `page` is the decoded body as opened in
chat, including markup and links, without chat's wrapper or display limit.
`page_text` is the extracted text. Both are equal for non-HTML responses.
The 2 MiB limit applies to the response body before decoding. An empty
`page_text` still lets the program use the raw body. Report `PageEmpty`
only when both `page_text` and the reading are empty. If the harness
cannot try the watch, tell the model to open the address in chat if it
can and test the program with `code` on the body it read.

Only the site can redirect the request, within its
own host over https. The program cannot fetch. Web checks are at least
15 minutes apart. The model run gets the check's reads and the quoted
change. See [Triggers](ARCHITECTURE.md#triggers) for the limits.

**What no check can see**, such as a phone call, has only the deadline.
**A judgement no program can make** has a model look at a set interval
with a fixed number of looks. That is a schedule's run and is not in parts
1 to 4.

## 4. The wake

- **`mecha serve` checks and wakes**, in the pass that wakes follow-ups
  and for its reason: a task's conversation may be open in serve, and a
  second writer forks a transcript. A date and a task are looked at each
  minute; the kinds that read a store or a mailbox every five.
- **It continues the task's own conversation**, by the path the card's
  Start takes to pick a task up. The conversation keeps its messages and
  its taint. The run is unattended, with that run's limits: it stages what
  it would send and parks what it must ask.
- **Its opening is the harness's**, in fixed words: what fired, when it was
  set, and that the owner is not here. `then` is quoted as the run's own
  earlier words.
- **It is started by `follow_up`** (`StartedBy::FollowUp`), so the bell and
  Autopilot already know it.
- **Fired is written before the run starts**, under the store's lock, so a
  crash never wakes a task twice. The claim includes a token and
  `claimed_at`. `begin_wake` consumes the token before the first model
  call. A refused start returns its token. Once a claim is five minutes
  old, serve can reclaim it if the token is unconsumed and no live runner
  owns the workflow. A late child cannot start with the old token. A
  consumed token is never retried.
- **Ten consecutive refused starts ask the owner.** The question says
  the task could not continue. The refusal detail goes to the log.
  A pause, full seats, a live runner or the limit per pass leaves the
  count alone. An answer or a successful start resets it.
- **It yields**: the background seat (`permit.rs`), a few wakes a pass,
  oldest first. **Pause all** holds wakes as it holds schedules, and what
  came due fires after Resume.
- **Claim the poll once.** Carry all new answers into the same armed
  run. The next poll reads from each original release, including mail
  received during the run. A brief can wake once per request even when
  it asks more than five people.
- **A cap on wakes.** After five wakes with no act of the owner's on the
  task (an answer, a comment, a released draft, a Start), the next one asks
  and does not run. A wait can set a wait, and this is what bounds the
  chain, including one an injection began.
- **A chat turn in the same session keeps the wait.** It resets the
  wake count. An explicit Start or a change of session ends the wait.
  The new run is told when Start ended the wait early.
- **A task that is done, dropped or cancelled** cancels its wait.

## 5. The deadline

**Ask once about the people whose deadlines passed.** Hold the list
fixed until the owner answers or a reply changes it. Keep waiting
renews only their clocks. Go on leaves their blanks for the owner.
Stop ends the whole wait.

**Draft a reminder sends nothing.** Offer it once a check finds no
answer by the deadline. Stage a separate reply to each person shown.
Keep checking while the owner reviews it. Rejection returns to the
question. A release renews only that clock and ends the offer for
that request. The first answer still earns the same single wake.

A deadline raises one question in the question store, in harness words, on
the task: what it was waiting for, since when, and three answers: keep
waiting, go on without it, stop. The question is what the owner already
answers under Needs you, and its bell is every question's. "Keep waiting"
opens the wait again with the same length and starts no run. "Go on
without it" queues a wake. The opening says whether the event was absent
or could not be checked. "Stop" ends the wait and leaves the task to the
owner.

Three consecutive checks showing the other task dropped or three showing
it missing raise the question early. The question says which happened.
Only a complete board can establish absence. A failed board read gives
no evidence either way.

Once the event has happened, a question about the wake limit or refused
starts offers only "Go on" and "Stop". The same choices apply if the
owner already chose to proceed without the event.

An answer is never needed for anything but that task: an unanswered
question holds nothing else up, and if the event arrives while the question
is open, the wait fires and the question is withdrawn.

Dismissing the question ends the wait, as **Stop** does. It will not be
asked again, and a wait left open would claim an ask nobody can see.

A wait whose last check was `cannot check` says so in the question. It
never reads "no reply" for a mailbox nobody could read.

## 6. Setting one

One tool, `wait_for`, registered in a board-task run only, with one named
field for what each kind is about: `at`, `task`, or `watching` and
`program`. They were one field, `what`, and the first live run put a
description there seven times where a date wait wanted a time. Calling it
records the wait and parks the run, as a question does. It needs no
approval: it starts nothing but a later run of the same task under the same
limits, §4 caps it, and a step that needs the owner's click is one that
does not happen. The card shows the wait in one line, "Waiting for … since
…, asks you on …", with **Go on now** and **Stop waiting**. A `reply` wait
starts when the owner releases the message it waits on, because before that
nobody has been asked.

A task that is waiting is not waiting on the owner, and the board, the
card and Autopilot say which.

**Schedules** (part 4, built) take the same custom checks. In chat,
`propose_job` takes `watching` and `program` together. Accepting the
unchanged proposal seeds the reading already shown. The proposing chat
can try an `address` only when its live gate allows that exact
`http_fetch` without asking. Otherwise the card has no reading and
waits for its owner.

Auto can accept a sampled address under the usual same-session,
finished-run and outside-content ceiling rules. Record the live chat
taint after earlier calls in this batch and before the first sample.
Private data alone or outside content alone permits auto. Both together
or an unknown record require the owner's acceptance. The card and chat
line say why. The page's own outside mark belongs to the reading and
cannot decide its proposal. Accept tries an unvisited or changed
address twice, seeds the matching result and refuses an unstable or
failed check. For a definition saved without a seed, including a
hand-written schedule, the first reading starts a run. A change
starts one with both readings quoted. Only a confirmed model response
advances the baseline. A retry takes the original sample. An equal
reading accounts for its slot as `unchanged` without a model. Contiguous
slots share a row. A failed check lets the run proceed and the third
consecutive failure rings once. Pause all holds the slot. Manual runs
bypass checks. See [Triggers](ARCHITECTURE.md#triggers) for crash
windows and limits. This is Autopilot's no-model pre-check.

## 7. Settled, and the defaults

Settled with the owner on 2026-12-22: one mechanism for any task; typed
kinds for the common cases and custom programs for the rest; built ahead
of the work manager's step 7 and of the rest of #1172.

A reply defaults to five working days after release. Other waits use
the date the run gives, at most ninety days out. Five wakes without an
owner's act or three consecutive failed checks bring the owner in.

## 8. Build order

1. The record, `date` and `task`, the deadline's question, the wake, the
   tool, and the line on the card. **Built.** `WaitFor`,
   `WorkflowStore::check_wait`, `board::wake_waits` and
   `WorkflowStore::answer_wait` cover the run and its decisions, and
   `tasks::attach_waits` supplies the CLI and the board. The card draws it
   with `waitOf` (`web/src/lib/task-view.js`), and Autopilot lists it
   under Waiting. **Go on now** is the card's Start, and **Stop waiting**
   is `mecha tasks stop`, which ends a wait when no run is live.
2. **Custom checks built.** `Checker` runs the same interpreter and gate
   for local files and plain MCP reads. `board::run_checks` launches
   `tasks check-wait` without a model or seat. The card shows the program
   on request. See [Task waits](ARCHITECTURE.md#task-waits) for the limits
   and exclusions. **Part 2b is built for schedules only.**
3. **Reply waits built.** `draft` is this task's staged mail id and
   `from` one recipient. An optional `working_days` chooses 1–90
   working days. The clock starts at owner release. Gmail returns the
   thread directly and Outlook creates a draft before sending it.
   The check child reads only arrival metadata through the harness RPC.
   See [Task waits](ARCHITECTURE.md#task-waits) for matching and failures.
4. **Schedule checks built.** The CLI and Autopilot accept owner-written
   checks. CLI add and web saves compare two samples. Try it takes one.
   Stop during a check closes the slot before a model starts. The doctor
   reports a continuing failure streak after its one bell. Checked
   proposals share the task sampler and the job's auto rule. A web
   address also needs a sample and the authorship check in section 6.
