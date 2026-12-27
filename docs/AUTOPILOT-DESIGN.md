# Autopilot: one page for unattended work

**Addendum 2026-12-27.** The sweep now starts manager runs under the
owner's switches. Only NeedsYou rings (§6 and [HISTORY](HISTORY.md)).

**Addendum 2026-12-20.** Pause all is built (§5, step 5). The owner's
switch stops the clock and retries. Manual runs still work.

**Addendum 2026-12-20.** The quiet token is built (§4, step 6).
Schedule checks implement the no-model pre-check (TASK-WAITS-DESIGN §6).

**Addendum 2026-12-19.** The owner dropped the rating in D2 (§9).
Reading a result writes a separate read mark. Old verdicts still keep
runs out of the unread list.

**Addendum 2026-12-19.** D3 ruled and built. `TriggerStore::scheduled` retries a failed slot only with proof that no model response came back and the model ran no tool, at 5, 15 and 30 minutes from the first failure.

Design of 2026-12-14. **Steps 1 through 5 are built.**
All three sources of runs can ring the bell, and the review queues count
unread results. Active hours from step 7 are built too. D2 and D3 in §9
were ruled on 2026-12-19. D3 is built. D2’s rating was dropped.

It follows a read of mecha's own unattended paths and web app at `main`
`7eccd66c6`, a source read of two open-source always-on harnesses (OpenClaw
at `52142f778811`, Hermes Agent at `9a8f5e4f4c97`), and the public docs and
reviews of three hosted ones. Where a rule below is borrowed, it says from
which.

## 1. The problem

The Tasks tab was meant to be the one place to watch background work. Today:

- **The same thing sits in several lists.** A scheduled job's run is on its
  Jobs card, in "Running now" and in Results. A parked question is in
  Results, "Running now", a Home count and a workflow line.
- **What you can do depends on which list you are in.** Stop for a task run
  is only on its board card. Stop for a scheduled run is only on its Jobs
  card. "Running now" stops neither. A woken follow-up has no stop.
- **"Job" has five meanings**: a tool's slow half (`jobs.rs`), a trigger, a
  delegated board task, a systemd timer, and a proposed job.
- **Two verdict vocabularies share one page**: useful / not useful / dismiss
  for scheduled runs, done / dropped for task runs.
- **Some things have no surface at all**: a failed scheduled run, a skipped
  slot, what an unattended run was refused, a run's output files, and an
  approval waiting in a chat that is not open.
- **Nothing reaches you.** There is no push. A failed scheduled job does not
  even call its notify command. A job cut off by its timeout records `ok`.
- `Tasks.svelte` is 1,731 lines holding at least nine concerns.

The hosted products were judged hardest on exactly this: reviewers forgave
too many questions and did not forgive silence.

## 2. The idea

Three changes, in this order of importance.

1. **Every unattended run ends with a typed outcome the harness decides.**
2. **One page lists runs, whatever started them, with one card and one set
   of actions.**
3. **An outcome that needs you is delivered to you**, and one that does not
   stays quiet.

## 3. One object: the run

A **run** is one unattended piece of work with a start, an end and a chat
transcript. Three things start one today:

| Started by | Today's name | Stays as |
|---|---|---|
| A schedule or event | trigger, "job" | a **schedule** (the definition) producing runs |
| The owner handing over a task | delegated task, "run in background" | a **task** on the board producing runs |
| A follow-up coming due | woken follow-up | a **follow-up** producing one run |

The words, fixed: **schedule** is a definition that fires; **run** is one
execution; **task** is a board item; **timer** is a systemd unit. "Job" is
kept only for `jobs.rs` (a tool's slow half) and leaves the web app's labels.

## 4. The outcome

A closed set, [`Conclusion`](../mecha-core/src/conclusion.rs) in code. The
name is a CI check's: its `status` says where a run stands, its
`conclusion` how it went. Cards show the value itself ("blocked", "needs
you"), so the page rarely needs the category's name.

| Outcome | Meaning | Reaches you? |
|---|---|---|
| `done` | Finished with something to show | In the list; push only if the schedule asks |
| `done` with the quiet token | Finished with nothing to report | Already read in the schedule's Finished row |
| `needs-you` | Parked a question or staged something for approval | Yes |
| `blocked` | A send was refused, or every call it made was, when it made two or more (one refused call alone is not "blocked") | Yes |
| `failed` | Provider error, sandbox failure, crash | Yes |
| `incomplete` | Timeout, shutdown, turn or run budget cap, final answer cut off at the provider's output cap (`truncated`), loop guard | Yes |
| `stopped` | A person stopped it | No: their own act |
| `skipped` | The slot did not run (downtime, catch-up rule, busy) | In the schedule's history |

Rules that carry it:

- **The harness derives it; the model does not report it.** It is a pure
  function of what the run already records: the stop cause, the calls and
  their dispositions, what was staged, whether a question was
  parked. Nothing stores it, so a run from before it existed has one too.
  This follows the repo's rule that what a model says about its own work is
  hearsay.
- **`blocked` is not "any refusal".** A read-only schedule refuses calls
  outside its allowlist as a matter of course, and that is the harness
  working. A block is a refused send, or a run in which nothing it called
  was let through, given at least two calls. Both `denied` and `blocked`
  count as refusals. Only the model's own calls count. Harness checks and
  recalls cannot cause or hide a block or supply its guard. Only a block
  can name a guard. `conclusion::guard_priority` ranks the three send
  guards first, in order of `interlock`, `leak_guard`, then `escalated_forbid`.
  A run without model call rows uses its recorded counts. So does a turn
  with a damaged line or fewer refused sends than its outcome recorded.
  The board keeps the outcome and taint around a torn line. A schedule
  that needs its transcript to establish a clean finish reads `unknown`
  if that read fails or skips a damaged row.
- **`incomplete` is wider than `StopCause::cut_short`**, which leaves a
  shutdown out because it grades the work. This asks whether the owner got
  the whole answer, and has its own name so the two are never confused.
- **It says how the run ended.** Whether its question has since been
  answered, or its draft released, is live state the page joins.
- **The one thing a model may signal is "nothing to report"**, with a quiet
  token in its final reply. A schedule's whole answer after trimming must
  be `[nothing to report]`, exactly. Only a clean `Done` counts, with no
  refusals, blocked sends, drafts or questions, in a run that read no
  outside content: a run that read mail or a page cannot be quiet, since
  what it read could have told it to say the token. A run that answers
  the token and may not go quiet is delivered as "Nothing to report.",
  in words; the token itself never reaches the owner. Manual runs still deliver.
  The outcome stays `Done`. (Hermes Agent's rule, read from its code.)
- **A cut-off run is never delivered as an answer.** The ledger's status
  stays `ok`, because it accounts for the slot and the schedule reads it;
  the delivery and the summary say the run is incomplete, and every reader
  takes the outcome from `Conclusion`, not from the status.
- **Unknown is never done.** A record that does not say why the loop
  stopped, and a cancellation that does not say who cancelled, are
  `unknown`.
- **The next run is told what happened to the last.** If the last result was
  not seen or not delivered, the next run's prompt says so.

## 5. The page

Autopilot lists Needs you and Running newest first. Finished puts
problems first and groups repeated runs of the same schedule.

```
 NEEDS YOU (3)                                   [ Pause all ]
 ┌────────────────────────────────────────────────────────┐
 │ ? Morning brief   asked: "Which of two dates…"  [Answer] │
 │ ! Invoice fetch   blocked: sign-in needs you    [Open]   │
 │ ✕ Weekly digest   failed: model did not answer  [Run again] │
 └────────────────────────────────────────────────────────┘
 RUNNING (1)
   ● Draft the review reply   turn 14 · reading a file   [Stop]
 FINISHED
   ✓ Morning brief    07:00   [Open]
   – Inbox watch      06:30   nothing to report
```

- **Needs you and Running use cards.** A Finished row shows the latest
  run and flags earlier unread problems. Expand it to see earlier runs
  and their actions.
- **Opening a run opens its chat.** You read the output there and continue
  it by replying. Output files are listed at the top of that chat.
- **Needs you is answerable in place.** A question takes its answer on the
  card. An approval shows the thing itself (the draft, the action), as the
  outbox does now.
- **Running shows live state**: turn count and current tool. That needs a
  server event feed for runs; today only a chat has one and every other
  view polls.
- **Controls are the same everywhere**: open, stop, run again, and one
  "Pause all" that stops schedules from firing and keeps everything else.
- **A second view, Schedules**, lists the definitions: next fire, last
  outcome, on/off, run now, edit. It replaces "Jobs · Scheduled".
- **Later, a run card can open the browser's live view** when a sign-in is
  waiting. No other change to the page is needed for that.

### 5.1 What a waiting item shows (D9, settled)

Relayed by a peer session on 2026-12-14 from a review the owner asked for
of an open-source "catch-up" skill (the `ketchup` skill in the pstack
plugin, MIT). It is a display contract for Needs you, not a new store. It was
adopted on 2026-12-18 as the contract for an ask (D9).

- **The section leads with one sentence**: what waits on the owner, or that
  nothing does.
- **An item is only a call the owner alone can make**: a choice, an
  approval, an irreversible act, access the run lacks. Work the run can
  still do is never listed, and nothing is invented to fill the section.
- **An item is decidable from the card**, without opening the run: the call
  being asked, the pick, what it changes, the evidence, and the risk even
  when low. A fact the call needs and the record lacks reads "unknown".
- **Items that share one call are grouped under it**, each on its own
  line, riskiest first. Never a count in place of the list.
- **What happened stays apart from what waits**: one line per run, with its
  conclusion. Nothing reads as done that still waits on the owner.
- **Plain words.** No ids, paths or counts unless the owner needs one to
  act.

Two things it needs that mecha does not have yet. The "pick" and the
"evidence" must come from the harness and not from the run's own account
(a pointer `step.rs` or `grounding.rs` found), or the card is the model's
summary under another name. And a question parked today carries the
question and its options, not what each option costs; a card this complete
needs the parked question to hold more.

## 6. Delivery

- **`needs-you`, `blocked`, `failed`, `delivery-failed` and `incomplete`
  interrupt inside the web app on whatever page is open** (ruled, D4).
  One notification layer
  lives in the app shell, above every page: a toast when the event arrives,
  a bell with a count and a list of what is unread, and the count in the
  tab's title so a background tab shows it. Clicking a notification opens
  the run on Autopilot.
- **Every ask rings.** A manager-started run rings only for `needs-you`.
  `StartedBy::rings` enforces this rule, though nothing starts a run
  as the manager yet.
  A failed attempt costs the owner nothing. The run feed and bell carry
  `started_by` separately from the kind of run. An unknown starter keeps
  the usual rule.
- **One event stream feeds it.** The server keeps one stream per signed-in
  browser (server-sent events, as a chat already uses), and the same stream
  carries the live run state the Running section needs. Notifications are
  durable records, so one that arrives while no tab is open is waiting in
  the bell on the next visit.
- **It does not leave the web app.** No service worker, no operating-system
  notification. The accepted limit: with no tab open, nothing interrupts
  until the next visit. A Slack DM may cover that case later, but not
  before the whole Slack surface is redesigned, which the owner wants to do
  once Autopilot fully works (2026-12-14). So this design keeps
  notifications as records any channel could read, and builds no Slack
  sender.
- **`done` is quiet by default** and can be set per schedule to notify.
- **A quiet scheduled run sends nothing.** It stays out of Results.
  Its slot counts, and the next run can carry the last real answer.
- **Active hours apply to every interruption.** The bell uses the quiet
  hours and timezone set with `mecha workflow attention`. Without a policy
  it is always active. During quiet hours posts go straight to the log
  and appear as waiting in the bell. Autopilot includes waiting alerts
  when it checks for unread posts beyond the first page.
  When hours open the stream releases unread items. They count again
  and each may toast once per open page.
- **A notification carries a title and outcome, never content**, so nothing
  private lands on a lock screen.
- **The log retires read history.** At 256 KiB a writer keeps unread
  alerts and the latest 200 posts. Retired posts still count toward the
  number a page sends back to clear the bell. `mecha doctor` reports a
  large log, torn records and a log it cannot read.

## 7. What it replaces, and what it does not

| Today | Becomes |
|---|---|
| Review · Results | Finished and Needs you |
| Jobs · Running now | Running |
| Jobs · Scheduled | Schedules view |
| Jobs · Workflows | Follow-ups view |
| To do (the board) | Stays a board of tasks; its runs appear as runs |
| Outbox sub-tab | Not this design's to move; `DRAFTS-HOME-DESIGN.md` rules that drafts live in Mail |

The three Jobs rows were carried out on 2026-12-21: the Jobs sub-tab is
gone from Tasks, its hashes land in Autopilot, and the machine's systemd
timers sit under Schedules. Review · Results is still in the Tasks tab.

Mail triage, the graph review queue and the front door stay where they are.
Needs you links to a staged draft but does not own it.

**Earlier rulings this changes**, to be confirmed by the owner:

- **J4** (12-02) put Jobs in as a fourth sub-tab "to be iterated once used".
  This is that iteration.
- **B1**, "a view, not a verb … one door per act", is why watching and acting
  ended up on different pages. This design puts the act on the card you are
  watching. It keeps one *implementation* per act, shared by every card.

## 8. Build order

Each step is useful without the next.

1. **Built.** The outcome type in core, derived from the record for a
   scheduled run and a task run; the ledger keeps a refused-call count; a
   scheduled run that did not finish cleanly says so in its delivery and
   its summary; `mecha trigger runs`, `/api/background` and a task card's
   run summary carry the outcome.
2. **Built.** The notification layer: durable records
   (`notification.rs`, one log, harness words only), the
   endpoints and one event stream (`serve/notifications.rs`), and the
   toast, bell and tab-title count in the app shell
   (`Notifications.svelte`). Scheduled runs were its first sender.
3. **Built in 3a.** One server feed (`/api/background`) lists scheduled
   runs, delegated tasks and woken follow-ups. The last two now post to
   the bell too. The notification log has a cut and a doctor reading.
   **3b, built narrower than first written.** The step read "teach
   `backlog.rs` about follow-ups, proposed schedules and unseen
   results". That part is declined, for the owner to ratify: the reason
   is below. What was built: `mecha review queues` (and so `/queues`, the Slack
   rollup and the web's summary) counts the results of finished runs as
   one row, `run results`, from the Results pane's own read. Proposed
   follow-ups and proposed schedules were already rows there. None of the
   three is on `backlog::Backlog`, which is recorded on every run; its
   module doc says why.

From here the steps are built in one sequence with
`WORK-MANAGER-DESIGN.md` §13, on the owner's word of 2026-12-18. That
design redraws the same screen, so a step the two share is built once,
there.

4. **Built in the combined change.** Autopilot has Runs and Schedules
   beside the existing tabs. The bell links to the run.
5. **Built.** Answer a question, open the chat, stop a task or scheduled
   run, run a schedule again or open Drafts from a run card. **Pause all**
   leaves runs in flight alone. Resume uses each schedule's `catch_up`.
6. **Quiet token built.** `RunRecord::is_quiet` decides from the record.
   **No-model pre-check built.** Schedules can compare a short reading
   before firing. An unchanged slot costs no model call and appears on
   Schedules. A run that read outside content still cannot go quiet.
7. **Active hours on notifications are built**, before that design's
   step 5, because every ask rings (W5 there). Other senders join the
   layer (mail, calendar, the outbox) if the owner wants them.
8. **Retire the old panes** and split `Tasks.svelte`. That design's
   step 12.
9. Later: the browser live view on a run card; wall-clock limit and queueing
   for task runs; a daemon that does not let one long run delay the rest.

## 9. Decisions for the owner

Each has a recommendation. D1 and D4 are ruled. D5, D6, D7 and D9 were
settled on 2026-12-18, when the owner chose to build this design and
`WORK-MANAGER-DESIGN.md` as one: that design's §5 and §6 answer them. D2
and D3 were ruled on 2026-12-19. D3 is built. D2’s rating was dropped
the same day. D8 no longer applies.

**D1. What is the page called?** RULED 2026-12-14: **Autopilot**. The
individual item is still a "run", in the code and on the cards.

**D2. Does a finished run still get a verdict from you?**
RULED 2026-12-19: one optional verdict, useful / not useful, for every run.
**Changed the same day: no rating.** Only the count on a schedule’s card
used it, and the owner never gets to a review step that needs their input.
`attempts.rs` already reads a verdict from what the owner does.

The original proposal offered two choices.

- Keep one verdict for every run, useful / not useful, optional
  (recommended). It keeps the measure and removes the second vocabulary.
- Drop verdicts; opening or continuing a run is the signal.

**D3. Should a failed scheduled run be retried?**
RULED 2026-12-19: not the recommendation. Retry only a run in which no
model call completed, at 5, 15 and 30 minutes. Any other failed slot
stays consumed. A run whose call record is missing or unreadable counts
as one in which a call completed, and is not retried.
Until this ruling the answer was no: a failed slot is consumed.
- Keep the ruling; failures are now delivered, which was the real gap
  (recommended to start).
- Retry only a run in which no model call completed, at 5, 15 and 30
  minutes. This cannot duplicate work, which is what the ruling protects.

**D4. What interrupts you first?** RULED 2026-12-14: an in-app notification
system for the web UI that works on whatever page is open, and does not
break out to the browser or operating system (§6).

**D5. Where does the To do board live?** SETTLED 2026-12-18: the board
stays its own tab and its runs show on the page (`WORK-MANAGER-DESIGN.md`
§5).
The 12-14 system ruling moves the agent's task queue into agent memory.
- The board stays its own tab and its runs show on the new page
  (recommended).
- The board becomes a third view of the new page.

**D6. How much goes in Needs you?** SETTLED 2026-12-18: only what
unattended work produces, as one list of asks (`WORK-MANAGER-DESIGN.md`
§5).
- Only what unattended runs produce: questions, approvals, blocks, failures
  (recommended). Mail triage and graph review keep their own queues.
- Everything waiting on you, in one list. This is the "periodic review"
  idea in the system design (§9 there), and is better designed with it.

**D7. Confirm the change to B1** (§7): acting from the card you are watching.
SETTLED 2026-12-18: the act is on the card (`WORK-MANAGER-DESIGN.md` §6).

**D9. Does Needs you follow the catch-up contract in §5.1?** SETTLED
2026-12-18: adopted as the contract for an ask (`WORK-MANAGER-DESIGN.md`
§5).
- Adopt it as the rule for the section, built when the page is (step 5),
  with the harness-sourced pick and evidence as its own later piece
  (recommended).
- Keep the simpler card (the question, answered in place) and revisit.

**D8. Sequencing against open work.** No longer applies: the pull
requests it names have merged. As written: PR #1066 and #1068 edit `Home.svelte`,
`work-tabs.js` and `backlog.rs`; #1058 is about drafts. Steps 1 and 2 touch
none of them and can start now. Step 3 should wait for #1066 to merge.

**D10. Does a manual schedule run ring the bell?** Ruled 2026-12-20.
Run now, Run again and `mecha trigger run` follow the owner’s bell rule
even in a terminal, so a failure rings and a clean finish stays quiet.

**D11. Can you dismiss a parked question?** Ruled 2026-12-20.
Only the owner can dismiss a question, which clears the ask and its alert
without resuming the run or changing its task, and nothing expires. A
dismissal is read as the owner's act the way the older abandon was
(`Question::closed_unanswered`).

**D12. May a scheduled run that read outside content end on the quiet
token?** Ruled 2026-12-20: no. The token is text the model writes, so
mail or a page the run read could ask for it and switch off the one
report that would show it. Such a run is delivered as "Nothing to
report." in words (`RunRecord::is_quiet`).

## 10. Not in this design

- The browser service itself (the vault design owns it).
- General, model-driven browsing. **The owner wants it** (2026-12-14: "I
  want to allow general browsing I think. It will make the system more
  flexible and resilient to different ways to login and also help with
  debugging"). That changes `VAULT-DESIGN.md` V4, which read the owner's
  earlier words as recipes and "not a free-driving browser agent", so it
  is a design of its own, written against that file and `TRIFECTA.md`
  before any code. What this page owes it is the live view on a run card
  (§5) and a place to take over a sign-in.
- Slack: no new Slack sender or view. The Slack surface is to be redesigned
  as a whole after Autopilot works.
- Event triggers (webhooks, file watchers); they fit the schedule object and
  come after step 6.
- Any change to what an unattended run is allowed to do.
