# Personal assistant follow-through

**Addendum 2026-12-22.** The Jobs sub-tab of J4 and the Tasks → Background page are gone (#1199): their panes are Autopilot's Runs, Schedules and Follow-ups, and the old routes redirect there. See `HISTORY.md` under 2026-12-22.

2026-09-08. This design connects delegated work, review, delivery and verification
without moving the task board out of the graph or weakening the owner boundary.
Implementation authorized by the owner after the harness review.

Merged as PR #216 and installed from `main` at `c3f33f4c` on 2026-09-08; see
`HISTORY.md` and the verified update in `HANDOFF.md`. The first implementation
accepts commitments through owner commands, produces in-app reminders, and verifies
explicit workflow criteria. Automatic promise extraction (proposed follow-ups: §Model-proposed follow-ups),
external push notifications and a general in-loop convergence engine remain
future extensions. Tool profiles are opt-in with `--tool-profile`; capability guidance also accompanies
any configured outbox route so a minimal install knows how to stage drafts.
The daily priority list joins workflows, drafts and questions; existing dashboard
links still lead to the broader mail, calendar and board surfaces. Owner-action
counts measure requested verbs, not human time. Restart/ambiguous-failure scenarios
are deterministic tests; the model lifetime covers sequential reply/calendar work
and injection resistance.

The grounding follow-up adds explicit fixture time per task and rubric checks
against actual tool evidence. See `HISTORY.md` for the calibrated live results.
The rubric judge can detect unsupported claims, but is an evaluation tool rather
than a runtime truth guarantee. Mail rows name the owner-mailbox scope and unknown
recipient read status; ordinary assistant guidance limits claims to read sources.

## Decisions

1. Preserve global outbox routes and review-store identity across project layers.
2. Keep per-result provenance in local transcript metadata, never provider payloads.
   Old recordings remain unknown; replay conservatively treats unknown as external.
3. Before any remote release, durably record the delivery attempt. A crash or
   ambiguous failure leaves outcome unknown and blocks automatic resending.
   Reconciliation records evidence of delivery or non-delivery; a local record
   alone cannot promise exactly-once effects on an arbitrary remote API.
4. Core owns a workflow journal referencing the existing graph task, transcript,
   question and outbox IDs. It records checkpoints and partial effects; the graph
   continues to own tasks and the owner continues to close them.
5. Verification is evidence against explicit postconditions. It distinguishes
   pending review, failed, unknown and verified; a model stopping is not proof.
6. Commitments record source, responsibility, due time, next check and resolution.
   Model extractions are proposals until accepted. Follow-up is deterministic,
   deduplicated, respects quiet hours and produces a digest for the owner.
7. Structured output is a provider-neutral request capability with explicit failure
   when unsupported, adopted first for quarantined extraction and classification.
8. Tool profiles narrow a stable registry. Capability-dependent prompt text comes
   from the registry and cannot advertise unavailable tools or taint escape routes.
9. The daily view joins existing stores around urgency, decisions, completed work
   and waiting. It reports missing sources as unknown and explains ordering.
10. Assistant evaluations check final fixture state across changing plans,
    interruptions and failures, with repeated trials and owner-effort measurements.

## Verification and rollout

Each correctness fix has a regression reproducing its prior failure. Stores are
version-tolerant, locked for mutations and atomically persisted. Tests cover restart,
ambiguous delivery, duplicate action, stale evidence and denied approval. Provider
encoding tests and fixture-backed assistant evaluations supplement scripted loops.
The final checks are workspace build/test, formatting, Clippy, frontend tests and
build, documentation updates, and the repository handoff procedure.

The implementation phase did not deploy services. The owner subsequently authorized
the 2026-09-08 installation recorded in `HANDOFF.md`; no release was published.
Native provider idempotency is used only where its contract is known; unsupported
effects retain the reconciliation boundary.

## Model-proposed follow-ups

2026-11-18. Decision 6 left "automatic promise extraction/proposal acceptance"
for later; this is that extension, built on the workflow store rather than
beside it. The owner asked for it after reviewing always-on agent designs:
the assistant should be able to say "I'll check back on this tomorrow" and
mean it.

**Rulings** (the owner, 2026-11-17 and 2026-11-18):

| # | Ruling |
|---|---|
| F1 | An accepted follow-up, when due, **wakes a run**, not only a reminder. This amends the rule that a workflow tick never starts an agent; the woken run continues the conversation the follow-up came from, inherits its taint, and can only stage. |
| F2 | **The owner accepts** in the Review tab's proposals pane. In auto review mode an untainted proposal is accepted automatically — the drafts rule, `review_policy::auto_releases` — and the owner intends to relax this once trust is built. |
| F3 | **The answer goes where the follow-up was proposed.** On the web that is the chat; the way back to it is the workflow's reminder, on Home and in Tasks → workflows, with an Open chat link. No new tab. |
| F4 | **Web first.** The TUI and Slack follow. |
| F5 | **It has an off switch** (2026-11-18): `[features] followups`, the Settings → Features toggle, off until the owner turns it on; `[tools] disabled` withholds the tool too. Off stops new proposals; decided and waiting ones stay. |
| F6 | **Voice calls propose too** (2026-11-18): a spoken turn in a web chat and the voice facade's own slot both name their conversation, so a follow-up from a call returns to it. |
| F7 | **A per-chat auto button** (2026-11-22) in the web chat's header, beside the read-only / ask / allow mode button, off by default; a click toggles it. While it is on, that chat's follow-up proposals are accepted automatically. As first ruled, only **when the conversation read no outside content**; **the owner removed that condition on 2026-12-07** ("Auto mode should be able to run if there is outside content": work started from an email has read outside content by definition, and auto did nothing for it), so a tainted or unknown-taint proposal is accepted too (§Step 3 says what keeps that safe). **Drafts are not covered** — they still always wait. The owner intends to extend auto to drafts later; that is a separate step and ruling. This supersedes F2's "on the surfaces that have an auto mode" for the web; the TUI's `/review auto` accepts proposals from its session too, as F2 said (untainted ones only, until the same 2026-12-07 ruling). |

**The shape.** A run calls `propose_follow_up` with one line and a time; the
tool writes a record to `~/.mecha/followups/` (`followup.rs`) carrying the
conversation's session, jail and taint, and returns. Nothing is scheduled.
`mecha followups accept` — the proposals pane drives it — is the only writer
that turns a proposal into a workflow: the session it returns to, and a
commitment with `follow_up_at` and no deadline, so it is never overdue and
raises the existing "Follow-up due" reminder at its time. The workflow
store's rule that no model tool mutates it is unchanged; the model writes
only proposals, and acceptance crosses the owner.

- **A proposal needs a recorded conversation.** The tool reads
  `ToolCtx::recorded_session` — stamped on the agent's context by the front
  end that records the conversation (the web chat per turn, the TUI per
  agent build, so a switch keeps it), never derived from the outbox route —
  and refuses where there is none: a batch, an eval, an incognito chat.
  Voice calls name theirs on both doors (F6): `begin_turn` stamps a spoken
  turn like a typed one, and the facade slot stamps its own recorded
  session.
- **Taint is recorded fail-closed** and shown at decision time: a proposal
  from a conversation that had read outside content is an injection's way to
  schedule itself, so `show` warns and auto-accept (F2) never takes one.
- **The words are bounded** to one line of 200 characters, the time to
  between ten minutes and ninety days out.
- `forget` removes a conversation's proposals with it.

**Build order.** Each step is its own pull request.

| Step | What | State |
|---|---|---|
| 1 | The store, the tool (web chat and TUI), `mecha followups`, the proposals pane, the Home card, Open chat on a workflow | merged (#896) |
| 2 | F1: a due follow-up wakes a staging-only run in its conversation, run by the host that owns it; its answer lands in the chat and the workflow's reminder says it was answered | merged (#897) |
| 3 | F7 (and F2 for the TUI): the web chat's **auto** chip and the TUI's `/review auto` accept a run's proposals when it ends (untainted ones only until 2026-12-07; see F7), through the owner's accept path, recorded `accepted_by: auto` (§Step 3). Follow-ups only: auto for drafts is a later step and its own ruling | this change |
| 4 | The acted-on measure: whether the owner opened, replied in or acted on the chat within a day of a woken answer | this change: `mecha followups measure` (§Step 4); "opened" is not measured |

### Step 2: a due follow-up wakes its conversation

F1 amends the workflow rule that "nothing here automatically starts an agent".
It is amended for one case and on these terms; every other workflow reminder
still only reminds.

- **`mecha serve` wakes, and nothing else does.** A web chat's conversation
  lives in serve's memory, and a second writer on its transcript forks it —
  the hazard `questions answer` documents as D11. So the waker is a task
  inside serve, beside the late-delivery task, and the turn it starts goes
  through `begin_turn`, as a voice call's does. The trigger tick keeps
  raising the in-app reminder and never starts a run. A follow-up proposed
  in the TUI is a recorded session too, and serve wakes it the way
  `#chat/<id>` resumes one; the TUI never wakes anything.
- **What it wakes.** An accepted follow-up's workflow whose `follow_up_at`
  has come, that is open, not snoozed, not running, and has not been woken
  before (`woken_at`, a new optional field, written before the turn starts so
  a crash never runs it twice).
- **A few at a time.** One pass wakes at most three (counting turns started,
  not candidates looked at, so follow-ups that wait never starve the rest),
  oldest first, so what
  accumulated while the outbox was unset or serve was down comes over the
  next minutes rather than as one burst of unattended turns.
- **When it does not, and says so.** Three answers, and the reminder stands
  in every one:
  - *Never, recorded:* a memory chat (typed input only). The one refusal that
    retires the follow-up.
  - *Waiting, recorded once and retried each minute* (`follow_up_waiting`),
    because the owner can change it: no outbox route (a woken run that could
    send directly is not staging-only, so configuring `[outbox] tools` later
    wakes what came due meanwhile); a transcript that cannot be found or
    classified; a turn that could not start, whose claim is given back.
  - *Later, silently, next minute:* the feature is switched off (a pause);
    another writer holds the conversation (a task run, the TUI); a turn is in
    flight; the transcript ends on the owner's own words (a tail of tool
    results takes the wake, folded in and marked the harness's); no
    background seat is free.

  The woken mark is claimed under the workflow store's lock, re-checking the
  whole rule there, so a second `serve` on one home never wakes the same
  follow-up and a workflow closed or snoozed since the listing is not woken.
- **The turn.** A harness-voiced user turn, with its own stem so the
  correction miner and the taint reader know it is not the owner's:
  `(From the harness: a follow-up you proposed is due — "<what>", proposed
  <when>. Check it now and tell the owner what you found. Anything you would
  send is staged for their review.)` The words in quotes are the model's
  own, from this conversation, and carry its taint; the turn adds none and
  launders none. Unattended: a call that needs an approval is refused in the
  machine's voice, as `questions answer --unattended` does; routed sends
  stage. Staging-only is enforced per tool, not by a route existing: every
  tool that can send anything (`Egress` other than `None`) that `[outbox]
  tools` does not route is withheld from the woken turn — `http_fetch` is
  read-only, so no approver would ever be asked about it, and `web_search`
  declares `Blind` while a deep search reaches a chosen backend. `shell`
  goes too wherever its sandbox can reach the network, so the canonical
  "check whether the build passed" needs a network-isolating sandbox or a
  routed tool to answer it. `ask_user` parks instead of offering a card:
  nobody is there to answer one (§Unattended runs ask, below; it was
  withheld until 2026-11-19).
  Its run posture is `unattended` too, so a shell it runs is never
  read as the owner's approval (`closure::cause`). It takes a background
  seat (`permit.rs`), like any unattended run.
- **After.** The answer is in the chat. The workflow records
  `follow_up_answered` (or `follow_up_failed` with the reason) and raises a
  notice, "Follow-up answered — open the chat", through the ordinary
  coalesced, quiet-hours-respecting path, so Home's workflow count and the
  card's Open chat button are the way back (F3).
- **Not here.** Auto-accept (step 3), the acted-on measure (step 4), Slack.

### Step 3: the owner's standing word accepts

F7's rule is one function, `review_policy::auto_accepts`, beside the drafts'
`auto_releases`: **auto on, and the run finished cleanly**. Until 2026-12-07
it had a third term, the proposal's own recorded taint clean; the owner
removed it (F7).

**What the taint term was guarding, and what guards it now.** A proposal
from a conversation that read outside content may be an outsider's
instruction, and auto accepts it with nobody reading it. An accepted
follow-up does one thing: it wakes *its own conversation* (§Step 2). That
conversation keeps everything it had read, the woken turn holds no sending
tool the outbox does not route, and anything it would send is staged for the
owner. A woken turn takes no baseline, so nothing it proposes is accepted
automatically. Auto therefore hands an injected instruction one more
unattended turn that can read and stage, once, at a time it chose, and
nothing after it. That is the cost the owner accepted. The proposal's taint
is still recorded and still shown (the pane's warning, `followups show`);
accepting does not clear it.

- **The switch.** On the web, the chat header's **auto** chip, beside the
  mode chip, offered only with `[features] followups` on and never in an
  incognito or memory chat; `POST /api/chat/{key}/auto` is its one writer,
  and the server's `auto` event and the transcript's `auto` field are what
  every open page shows. Nothing a model or a message says reaches it. Like
  the mode it is kept in memory with the conversation: a resume or a restart
  starts it off. In the TUI it is the existing `/review auto`, which also
  still releases untainted drafts as before.
- **The scope.** When a run ends, only the proposals that run made in that
  conversation — an id-diff against the store taken when the run started,
  as the outbox's is — and only while auto is on then. What was already
  waiting, another chat's, and anything before the chip was turned on are
  left alone; there is no backfill. A store that cannot be read whole at the
  start gives no baseline, and nothing is accepted.
- **The same writer.** Acceptance goes through `followups::accept_as`, the
  path the pane's Accept drives, so an auto-accepted workflow and a clicked
  one differ only in `accepted_by` (`owner | auto`, a wire enum that reads
  an unknown word as `unknown`): on the proposal, on its workflow, in the
  workflow's `created` event, on the Tasks → Workflows card, and in
  `followups measure`, so the acted-on rate can be read apart by who
  accepted.
- **Not taken.** A woken follow-up's own run never auto-accepts (it takes no
  baseline): a follow-up cannot schedule the next one without the owner. An
  early-stopped or failed run's proposals wait, as its drafts do. Each one
  left waiting is said in the chat with the reason. (Since 2026-12-07 the
  conversation having read outside content is no longer one of the reasons.)
- **Not here.** Drafts (F7 leaves them to a later step and ruling), Slack
  and the voice facade's own slot (neither has an auto switch for
  follow-ups; Slack does not propose), the readline `mecha chat`.

### Step 4: the acted-on measure

A sensor, under the owner's sensor-first ruling for proactive messages
(2026-11-17): `mecha followups measure [--json] [--since <RFC3339>]`
(`followup::measure`) counts, and **nothing reads it yet** — no surface, no
gate, no prompt. For each follow-up whose workflow records
`follow_up_answered`, it classifies what the owner did from the woken turn's
claim (`woken_at`) to 24 hours after the answer, from records only:
**replied** (the owner's own words, `agent::owner_text`, in a user message
after the wake — a steer into the woken run counts, a harness turn or a later
wake does not), **released** or **rejected** (a draft staged from that
conversation since the wake, resolved inside the window by
`Actor::Owner`), **dismissed** (the reminder's Dismiss, `workflow ack`, which
now records `notice_acked` with who ran it — bookkeeping, so it neither
re-raises the notice nor clears a verification), **none** once the window
has closed, **pending** before. Acted-on rate = (replied + released +
rejected + dismissed) / (those + none), a dash over an empty denominator.

- **Unknown is its own outcome, on neither side of the rate**: a transcript
  or outbox that cannot be read whole, a woken turn the transcript no longer
  holds, a draft or dismissal by a hand that is not provably the owner's
  (`owner-approved`, `unknown` — `forecast::observe`'s rule), or a reply that
  cannot be placed. A message has no time of its own; a reply is placed by
  the run ends recorded around it (`RunStats::ended_at`), and counted only
  when the run it belongs to ended inside the window. One provable act
  decides the follow-up whatever else could not be read.
- **"Opened the chat" is not measured.** Nothing server-side records a page
  being looked at, and the readout says so rather than inferring it.

## Unattended runs ask, and resume as a chat

2026-11-19. A delegated task run can already park a question and end
(`questions.rs`, D13): the owner answers later and the run resumes. Two other
kinds of unattended run could not ask at all, so they guessed or gave up: a
scheduled trigger (no `ask_user` in its registry) and a woken follow-up
(`ask_user` withheld, since its card would hold the turn's seat for ten
minutes with nobody to answer). This extends the parking to both.

**Rulings** (the owner, 2026-11-19):

| # | Ruling |
|---|---|
| A1 | **Triggers and woken follow-ups may park a question.** Other background runs (mail sweeps, rumination) may not. |
| A2 | **Answering is done in Tasks → Review** (Tasks → Waiting until the tabs merged, 2026-12-01)**; the run resumes as the owner's turn in its chat**, tracked from Tasks, its conversation one tap away (Open chat), never opened automatically. The result, any approval card and the rest of the conversation happen in that chat, not in the background. (Revised by the owner the same day: Tasks is the hub for background work; the first wording had the page open the chat.) |
| A3 | **An unanswered question never expires.** It waits until the owner answers or abandons it; `mecha doctor`'s existing staleness finding still names it. |

**The shape.**

- A question records how it resumes: `resume = "background"` (a delegated
  task run's, as today: `mecha questions answer --unattended` in a detached
  child) or `resume = "chat"` (A2). Absent on the wire is `background`, so
  every question parked before this reads as it always did.
- **A trigger run** registers `ask_user` over a `ParkingAsker` on its own
  recorded session, `resume = "chat"`. Asking stores the question and ends
  the run; the trigger's ledger records the run as waiting on the owner, with
  the question's id, rather than as finished.
- **A woken follow-up's turn** gets the same asker (the web chat's
  `ask_user`, told this turn is unattended, parks at once instead of offering
  a card) in place of the withholding. Its workflow records
  `follow_up_asked`, and the tick turns that into the owner's notice.
- **Answering a `chat` question** is done in Tasks → Review, and goes
  through `mecha serve`, never a detached child: the conversation is resumed
  into the session map (`resume_locked`, by the owner, so an archived chat
  comes back to the rail) and the answer starts an ordinary owner's turn
  through `begin_turn` — the chat's own approver, its own mode, steerable —
  so the run's history stays in one conversation. The page stays on Tasks:
  the answer's reply carries the chat's key, and the Waiting view shows the
  question as answered and continuing, with an *Open chat* link; nothing
  navigates by itself. The turn begins under the question store's lock and
  the question closes only once it has (`QuestionStore::answer_with`), so two
  answers racing for one question start one turn and a turn that cannot
  begin leaves the question open. The question is marked answered with the
  owner's words. A chat question answered from the terminal says to answer
  it in the web app, and is not consumed.
- **A trigger's preamble** (`UNATTENDED` in `commands/trigger.rs`) used to
  say a question was a dead end. It now keeps the reasonable assumption as
  the default and names `ask_user` only for a decision the run cannot make
  without the owner, saying the run ends there; without that the tool would
  be registered and talked out of use.
- **What the owner is told.** A trigger's `notify` is handed "a question is
  waiting — answer it in Tasks → Review", the question, and where the run
  got to, never the run's last words as if they were its answer; its ledger
  row is `waiting` with the question's id. A woken follow-up's workflow
  records `follow_up_asked` with the question's id, and the tick's notice is
  "Follow-up has a question for you — answer it in Tasks → Review".
- **Taint rides with the conversation.** The resumed chat carries its
  recorded taint, and the question's own taint warning (the one shown before
  any parked question is answered) still shows: an unattended run that read
  outside content asks well-formed questions too.
- Nothing about the trigger's or the follow-up's own reach changes: a woken
  turn stays staging-only until it parks; the owner's answering turn is the
  owner's, at the chat's mode.
- The parked question reaches the owner where questions already do: Tasks →
  Waiting and Home's Questions card.

**Known limits** (review of #904, left for the owner):
- A chat question is answerable only through `mecha serve` with chat on;
  `mecha questions answer` refuses it. A machine running triggers without the
  web app can park a briefing's question it has no door to answer.
- A turn that parks two questions in one round (tools run concurrently)
  records the first in the ledger row and the workflow event; the second is
  open in Tasks → Review with no row pointing at it.
- A chat resumed cold opens read-only, so an answering turn can read and
  stage but not write until the owner changes the chat's mode.
- A second `ask_user` in the owner's answering turn goes up as a card in
  the chat, as any owner turn's does, while the owner may still be on Tasks;
  it declines after the card's timeout. Parking it into Tasks → Review
  instead would change how a live chat asks, which is the owner's call.
- An answer waits for the asking trigger's run to finish writing: the
  question names its trigger, and serve refuses while that trigger's running
  marker stands. The resumed chat also merges the question's own taint, so a
  transcript that lost its taint checkpoint never resumes clean.
- A carrying trigger carries a `waiting` run's transcript like an `ok` one:
  answered, its last words are the answer; unanswered, where it got to.

**Not here:** a Slack or TUI answer path for chat questions; parking from
other unattended runs (A1).

## Tasks → Background: every unattended run in one place

2026-11-20. The owner's framing (2026-11-19): **the Tasks tab is the hub for
background work** — where a background run's questions are answered, and
where every background run is tracked and monitored. Questions already land
in Tasks → Review (§Unattended runs ask). What was missing is the second
half: a scheduled trigger's runs appear nowhere in the web app, a woken
follow-up shows only as a line on its workflow card, and nothing says
"running now / waiting on you / done / failed" across them.

**Ruling** (the owner, 2026-11-20):

| # | Ruling |
|---|---|
| B1 | **Both, jobs as status lines.** Assistant runs are full rows with *Open chat*; below them, each scheduled job (the machine's `mecha-*` timers — the mail sweep, rumination, the GitHub collector, dashboard refreshes) is one line: last run, ok or failed, next run. |

**The shape.**

- **A view, not a verb.** Tasks → Background lists and links; it answers,
  stops and dismisses nothing. Answering stays in Tasks → Review, stopping a
  delegated run stays on its board card, dismissing stays on the workflow
  card — one door per act, so the view cannot drift from the surfaces that
  own them.
- **Assistant runs, newest first, from three stores:**
  - *Scheduled triggers* — the trigger ledger (`TriggerStore::runs`) over
    the last seven days, plus a run in flight from the trigger's running
    marker. State: `running` (live marker), `waiting` (`RunStatus::Waiting`;
    the row links its question in Waiting), `done` (`ok`), `failed`
    (`error`), and `unknown` for a status this build cannot name — never
    shown as done.
  - *Woken follow-ups* — workflows whose source is `followup:` and which
    have been woken (`woken_at`), read from their events: `follow_up_woken`
    with no outcome yet is `running`, `follow_up_asked` is `waiting`,
    `follow_up_answered` is `done`, `follow_up_failed` is `failed`.
  - *Delegated task runs* — the board's own `run` summary per task (the page
    already holds it from `/api/tasks`), so the view adds no second reader of
    the graph store.
  - Every row: what it is (trigger name, follow-up wording, task title),
    when it started and ended, its state, and *Open chat* to
    `#chat/<session>` — the session id, which the chat route resumes (the
    door #904 settled). A row whose run read outside content carries the
    same taint badge the question card does.
- **System timers** (called *Scheduled jobs* until step 2 of §Jobs from the
  web gave that name to the owner's own jobs), one line each, from systemd: `systemctl --user
  list-timers 'mecha-*'` for last and next, and the service's `Result` /
  `ActiveState` for ok, failed or running. Read in one bounded call per
  page load, never per row.
- **Unknown is said, never zero.** A store that cannot be read is a line
  saying so in its own section, not an empty list; on a machine without
  systemd (a Mac runs these under launchd) the jobs section says it cannot
  read them there, never "no jobs".
- **One read-only endpoint** (`GET /api/background`) for triggers,
  follow-ups and jobs; each section carries its own error so one unreadable
  store does not blank the others. The page polls it only while the view is
  open.
- Nothing here changes what any run does or may do; it is a read.

**Not here:** stopping a trigger run from the view; run history beyond seven
days (`mecha trigger show <name>` lists a trigger's recent runs); Slack.

**Built** (2026-11-20, `serve/background.rs`, `Background.svelte`,
`background.js`), as above, with these settled in the building:

- **A waiting row whose question has since closed reads `done`.** The ledger
  is append-only and the workflow records nothing when the owner answers, so
  both would say `waiting` forever; the endpoint asks the question store
  (`answered` or `abandoned` → `done`, with which). A question store that
  cannot be read leaves the run's own `waiting` standing.
- **A follow-up the host chose never to wake (`follow_up_not_woken`) is not a
  row** — it ran nothing, and its workflow card says why. A `woken_at` claim
  with no wake event after it is `unknown`.
- **Skipped slots are not runs**: `skipped-overlap` / `skipped-stale` ledger
  rows are left out. The trigger list is the newest 200, and says
  `truncated` when it stopped short. Running markers are read with
  `live_names` and `peek`, never `running`, which clears a dead marker — a
  view writes nothing.
- **Delegated rows carry taint and an end time** because the board's run
  summary now does (`taint`, `ended_at`, from the same transcript read
  `Session::last_outcome_and_taint`); a delegated run has no start time on
  the board, so it shows when it ended. A run with no taint checkpoint wears
  *taint unknown*, never nothing.
- **Jobs**: `list-timers -o json` (systemd 255 here; a systemd that prints
  only its table is the section's error, never rows) and one `show` over
  every service, each under five seconds. `running` is an active service,
  `failed` is `ActiveState=failed` or a `Result` other than `success`, and a
  timer that has never fired is `unknown` (*not run yet*), not `ok`. No
  `systemctl` or no user bus is `unavailable`.
- The view opens with the task board off (`OPENS_ANYWAY`); its delegated rows
  then say the board is off rather than showing none.

## Jobs from the web: results, the Jobs tab, hand-off, proposed jobs

**Addendum 2026-12-19.** The ruling in `AUTOPILOT-DESIGN.md` §9 (D2) replaces step 1’s verdict with a read mark and drops step 2’s per-job readout.

2026-12-02. The owner, having had the always-on machinery for two weeks:
"I have no idea how to use it to create jobs or review their work via the
web ui." The plumbing was built; the front door was not. Every way to start
background work was a terminal command (`mecha trigger add`, `mecha tasks
work`), the model's own initiative (`propose_follow_up`, never yet used), or
a hand-off buried in a chat; and Tasks → Background shows a run's *state*,
never what it produced. The one trigger in real use, the morning briefing,
delivered through its `notify` command to a published page outside the app.

**Rulings** (the owner, 2026-12-02):

| # | Ruling |
|---|---|
| J1 | **A scheduled job may draft messages.** Its sends stage to the Outbox, as a trigger's already do. |
| J2 | **A model-proposed job asks in ask mode and is accepted in the chat's auto mode.** First built on the reading that auto accepts only a proposal whose conversation read no outside content (2026-12-06). **The owner ruled otherwise on 2026-12-07**: auto accepts a proposal made after reading outside content too, or it could not complete work that starts from an email. Such a job carries its proposal's taint into every run (§Step 4, *Auto*). |
| J3 | **The morning briefing lives in the web app.** No published copy. |
| J4 | **Jobs live in Tasks**, as a fourth sub-tab — To do · Review · Outbox · Jobs — on the recommendation, to be iterated once used: Jobs is what is set up (absorbing Running now), Review is what came back. The Outbox sub-tab named here is overruled by `DRAFTS-HOME-DESIGN.md` §3.4 (D4): it moves into Mail; this row is still what is built. |
| J5 | **Order:** results in Review, then the Jobs tab and its form, then the hand-off buttons, then proposed jobs. |

### Step 1: what a job came back with, in Review

Review → Agent jobs (renamed **Results** in step 2) gains the runs that **finished** — what the owner reads
and judges — above the questions and delegated tasks it already holds.

- **What is a result.** A scheduled trigger's run that ended (`ok`, `error`,
  or `waiting` whose question has since closed) and a woken follow-up that
  ended (answered, failed, or asked and since answered), inside Background's
  seven-day window and from the same row builders, so the two views cannot
  disagree about a run. A running run, or one still waiting on its question,
  is not a result: Running now and the question card own those.
- **One card per trigger, not per run.** The card is a trigger's newest run
  nobody has judged; earlier unjudged runs of the same trigger are counted
  on it ("3 earlier runs not looked at"), and a verdict on the card marks
  them `superseded` — yesterday's briefing is not a second thing to judge,
  and a week away must not come back to seven. Each woken follow-up is its
  own card.
- **A card is a run, not a session.** A trigger run is its session id; a
  woken follow-up is `followup:<workflow id>`, because follow-ups wake inside
  the chat they came from and several can share one session (review of
  #937).
- **The card is the result itself, and only the run's own.** The trigger
  run's answer — the last assistant text before the session's first outcome
  record (`Session::first_run_answer`), not the transcript's last words,
  which become the owner's once they open the run's chat and carry on —
  rendered by the chat's own renderer (`ChatProse`: a closed set of
  elements, no `{@html}`), bounded with *Open chat* for the rest; a failed
  run's error instead; the drafts its session staged up to the run's end
  (outbox items whose `session_id` is the run's and whose `created_at` is no
  later than a minute past it), each with its status and a link to the
  Outbox; and the taint badge Background uses. An outbox that cannot be read
  is said on the card, never shown as no drafts. A trigger run that parked a
  question went on as the owner's turn in its chat, and a woken follow-up
  runs inside its proposing chat; a message has no time of its own, so
  neither card guesses at an answer — each points at its chat. The answer is
  model text that may carry a page it read, which is why it goes through the
  renderer every reply goes through, never as markup.
- **The verdict: useful, not useful, or dismiss**, one tap, held five
  seconds in the page with Undo before it is written (the board's pattern),
  so a mis-tap costs nothing and the store stays append-only. One writer,
  `POST /api/results/verdict`, which accepts a session only while it is a
  card — no verdict on an arbitrary id.
- **The store** is `~/.mecha/results/verdicts.jsonl`, append-only, latest
  per run wins. `verdict` is a wire enum: a word this build cannot name
  loads as `unknown` and counts as judged (the owner did something), never
  as unjudged.
- **Sensor first.** The verdicts are recorded and nothing reads them yet
  except the card; the per-job readout (useful, not useful, dismissed,
  superseded, never judged) comes with the Jobs tab, where each job's row
  is the place to show it.
- **Home** carries "N results to read", from `GET /api/results?count=1`,
  which skips the answers and the outbox. The trigger ledger's row cap
  (Background's 200) is said as `truncated` on both answers, since an
  "earlier runs" count past it would be short.
- **The briefing's `notify`** is removed from `~/.mecha/triggers/morning.toml`
  once this is deployed (J3) — a machine change, not a code one.

**Not here:** delegated task runs (their board card's ↵ *done* is already
their verdict, and the hand-off step joins them); the view's keyboard (its
cursor walks board cards, and results join it with the Jobs tab); Slack.

### Step 2: the Jobs tab, and a job made from the web

Tasks gains its fourth tab, **Jobs** (`#jobs`): what is set up to run on its
own. Its chips are **Scheduled** (the jobs), **Running now** (Background,
moved here from Review, still at `#tasks/background`) and **Workflows**
(`#tasks/workflows`); old links land where they did, now under Jobs. Review's
chip for what came back is renamed **Results**, so "Jobs" names one place.

- **A job is a trigger**, and the page is a thin layer over the trigger
  store (`serve/jobs.rs`): save is `TriggerStore::save`, *Run now* is a
  detached `mecha trigger run` (no slot, so it never stands in for the
  scheduled run), *Stop* is the run marker's cancel request, *Delete* removes
  the file and keeps the ledger and transcripts. The daemon re-reads the
  store every tick, so nothing restarts.
- **The form owns five fields**: what to ask, a one-line description, the
  schedule, its zone, and whether the run is handed its last answer — plus
  on/off. Everything else a file can say (a tool allowlist, `notify`,
  skills, provider, model, workspace, limits, `allow` permission) is kept
  exactly on every save and listed on the form, never edited there: a shell
  command and a permission level are not a web form's to write.
- **New jobs are read-only** with their own work directory, as
  `mecha trigger add` makes them. Read-only still drafts (J1).
- **The schedule** is offered as every day / weekdays / once a week / every
  hour at a time, or a cron line; a line the shapes cannot say exactly stays
  a cron line, so no file's schedule is unrepresentable. The server's own
  cron reads it back as the next three runs in its zone as it is typed.
- **An edit names the file it was opened from** (length and mtime), so an
  edit made in the file since is a conflict to reload, never overwritten.
  Delete takes two taps, and is refused while the job runs.
- **The readout** (the verdicts step 1 records, per job): over the last 30
  days, how many runs were useful, not useful, dismissed, set aside unread,
  judged by a newer build, or never judged.
- **New job starts from an example** (draft replies overnight, a Friday task
  sweep, tomorrow's meetings), so the form never opens blank.

**Not here:** choosing tools in the form (the file still narrows them; a
picker wants the live tool list); a taint badge on a job's last run (the row
shows no run prose except a failure's error, and Results and Running now
carry the badge for the same run); the hand-off buttons (step 3).

### Step 3: the hand-off buttons

> **Web card amendment, 2026-12-17.** Chat is in Activity. Run in
> background is in Comment and takes the instruction typed there.
> The same task stays visible in Board under Working on when the
> filter includes mecha. See `TASK-AGENT-DESIGN.md` for the layouts.

Two ways to hand work over from where the owner already is: a task card
starts a run nobody watches, and a chat request becomes a job.

**A task card: *run in background*.** Beside *chat* (labelled *ask mecha*
until this step; the owner's rename), which opens the conversation (D2) and
stays the first button. `POST /api/tasks/work`, which
has existed since the board's phase 4 and which the web had never called.

- **The task's conversation is continued, and the run is told which kind
  of continuing it is.** `tasks work --resume` continues a transcript *and*
  opens with the hand-over's words — the owner has handed this over and
  left, carry on from what you both agreed above. Those are true of a
  conversation this process holds: there the card's tap is the chat's own
  *let it carry on without me*, made from the board, and it is the only
  hand-off a task conversation reopened from the drawer has (its page has
  no task header). They are false of a transcript that is merely on disk:
  the board names one after every run, and a finished run's has no owner in
  it. A task nobody has open is therefore **picked back up**
  (`--resume <session> --pick-up`, the owner's preference of 2026-12-05): the
  same transcript, under a third opening (`tasks::pick_up_prompt`) that
  claims neither an owner who just left nor anything agreed. It says the
  owner asked for the task to be worked again and is not here, gives the
  record as it stands now, and asks the run to find where it stood and not
  to redo or re-stage what is above. The second run remembers the first,
  and the task keeps one conversation. A transcript that cannot be
  continued (gone from this machine, or holding versioned goal context)
  starts a new conversation from the record, decided by the child and said
  on its stderr; a task with no conversation starts one as before. A
  transcript that cannot be read is neither — nor is one that is missing
  while any other here cannot be read, since it may be that one: the run refuses,
  because a new conversation would move the board's link off one that still
  exists (`tasks::can_pick_up`). A transcript the harness did not record as
  this task's — its kind and its goal anchor — is not continued either: the
  board's link is a field a model can write, so it names a conversation and
  proves nothing about whose it is (`tasks::recorded_as_this_tasks`). A task
  conversation from before sessions recorded a kind therefore gets a new
  conversation on a second tap, as it did before the pick-up existed.
  A process under a corpus mark (`MECHA_SESSION_KIND`) records its task
  conversations as the mark, so it is asked about its own mark as well as
  `task`; an unmarked process takes `task` alone.
  The terms a run nobody watches is told (`agent::UNATTENDED_TERMS`) are
  carried across a compaction word for word (`compact::RUN_TERMS_HEADER`):
  both seeds are the harness's voice, so nothing else would carry them, and
  the long run is the one that compacts.
  **One door still says the hand-over's words over a transcript nobody has
  open: `mecha workflow resume`**, which runs `tasks work --resume` on the
  session an earlier run recorded. It was left alone here, not ruled on: a
  pick-up's fall-back to a new conversation would move the session the
  workflow store records, and that store's readers have not been checked
  against it. Every
  copy this process holds is released first — by the task's key and by
  session id, since `#chat/<id>` resumes the same transcript under another
  key — because a continued conversation still held here would have two
  writers.
  What it does not recover: a task run records its messages when it ends,
  so a run that was *killed* left none of its work in the transcript, and
  picking it up continues from before that run. A run that was stopped,
  failed or finished did record, and is continued from there.
- **The tap is answered with what happened, not with "handed over".** A
  detached child's output went nowhere, so a run that refused at once (the
  model busy with other background runs, no outbox route, a
  conversation that cannot be carried on unattended) left the page saying
  it had started. The endpoint now waits, up to twenty seconds, for one of
  two facts: the child's run marker names the child's own pid — started —
  or the child has exited, and its last line is the reason, returned as a
  409. Past the window it says it is still starting and where to look. The
  card words a refusal as *not running*, never *did not start*: the marker
  vouches only for a live process, so a run that starts and ends between
  two looks reads as refused, and the board is re-read either way.
- **The chat's *let it carry on without me* answers the same way**, with one
  more case. A release that is refused leaves the conversation with the
  page, which stays and says why. A run that refuses *after* the release,
  or that could not be spawned at all (`released` in the answer either
  way), leaves a conversation this process no longer
  holds: the page goes to the board carrying the reason, because typing
  into a released chat would start a second, empty conversation under the
  task's key, and the board still names the real one. A hand-over still
  starting lands on Jobs → Running now with the server's words.
- **Where the card went.** A started run moves its task to `waiting`, out
  of To do → Next, which is what the first detached *ask mecha* was faulted
  for. The page keeps a line naming the task with the way to Jobs → Running
  now; what the run comes back with is on the task's card in Review →
  Results, where delegated tasks already are.
- **Offered when there is nothing in flight and nothing owed.** Not while a
  run is working the task (*stop* has that slot), not while its run's
  question is open — answering it is how that run goes on — and not on a
  closed task, which is reopened first. A second run is the child's
  refusal, returned with its reason. A closed task is the one refusal the
  door makes itself, from the board it has just read: the child writes its
  run marker before the board move that finds the closure, so its own
  refusal there can be seen as a start.
- The run is the unattended one `tasks work --unattended` always was: reads
  run, sends stage, anything needing approval is refused, a question parks.

**A chat reply: *Schedule*.** On the action row of a turn's last reply,
beside Copy. It opens New job (`#jobs/new`) with *What should it do?* filled
with the **owner's own message** that reply answered, and the first line of
it as the description.

The button reads **Repeat…** (since 2026-12-11; the section keeps the name
*Schedule*). Beside Copy it read as mecha proposing to schedule the task in
hand, so it now says what it does, and a turn whose message attached a file
offers none: that request is this conversation's work, and a job starts in
its own folder, where the file is not (`job-handoff.js`, `carriesFiles`).

- **The owner's words only.** Never the reply, never a model's summary of
  the conversation: a job's prompt rides in every run it ever makes, so what
  seeds it is what the owner typed, shown in the form, edited there, and
  saved by their own tap. Nothing is created by the button.
- **The form says what a job lacks.** A job starts fresh each time and has
  read none of that chat, so a request that leaned on it ("the same, but
  shorter") does not stand alone; the prefilled form says so above the
  prompt.
- **The draft is held in the page's memory** for the one navigation
  (`job-handoff.js`), never in the URL — a prompt is not a thing to leave in
  history — and never in device storage (the page stores nothing).
- **Not in an incognito chat**, whose words are kept nowhere; not on a
  turn the harness opened — the record's own mark, sent to the page as
  `harness` on the entry, so it does not depend on recognising the
  sentence (a registered harness sentence folded into the owner's message
  is already dropped from the bubble by the transcript reader); and not in a task's
  conversation, whose opening turn is the harness's brief and whose
  hand-off is *let it carry on without me*, or the card's *run in
  background*. That holds however it was opened: the server says which
  chats are a task's (`task_chat`), because the `task` record is absent
  from one reopened from the drawer or after a restart. A line typed at a run to steer
  it is not the request — `queued` while it is live, `steered` as the
  transcript reads it back: the request is the message that opened the turn.

**Not here:** running a chat request once in the background (a job that is
off and *Run now* does it today); a note on the card's hand-off (the
endpoint takes one; the way to say more is the conversation); *Run now*
answering with what happened (its child refuses as silently as a task's
did).

**Since ruled (2026-12-05): a detached run outlives a restart of
`mecha-serve`.** The unit's `KillMode=mixed` ended it — the open design call
from #938 — so both detached starts now launch the run in a systemd scope of
its own (`serve/detach.rs`; `ARCHITECTURE.md` §the task board).

### Step 4: a conversation proposes a job

J2: a proposed job waits for the owner, and a chat's auto setting accepts
it. Built first on the reading that auto accepts only where the proposing
conversation had read no outside content (2026-12-06); since the owner's
ruling of 2026-12-07 auto accepts either way, and a job accepted with nobody
reading its prompt keeps what its conversation had read.

**The shape is follow-ups' again, with a different thing at the end.** A
tool, `propose_job`, writes a record to a store of its own
(`job_proposal::JobProposalStore`, `~/.mecha/job-proposals/`, one file each).
Nothing is scheduled by the tool. Accepting a record writes the trigger
(`proposed_jobs::install`), and that is the only writer.

- **What a proposal may say.** Four things: a name, a one-line description,
  the prompt, and a five-field schedule (`job_proposal::admit`). With
  code mode it can add `watching` and `program` for an ongoing watch
  (built 2026-12-23, `TASK-WAITS-DESIGN.md` §6). It cannot name tools, a
  permission mode, a notify command, a workspace or a model. The schedule
  must parse, fire, and never fire twice within an hour over its next 48
  runs; the prompt is capped at 4,000 characters and the description at
  200, both printable text only. The time zone is the owner's configured
  one, never the model's.
- **What it becomes.** A read-only job, switched on, in a work directory of
  its own (`work::ensure`, never the chat's jail), with no notify command
  (`job_proposal::trigger_for`). Its results land in
  Review as any job's do (step 1), and the owner widens or edits it in the
  Jobs form. The trigger records which proposal it came from and who
  accepted it (`Trigger::proposal`, `Trigger::accepted_by`); the Jobs row
  shows a *proposed* chip, and the form keeps both across an edit.
- **What a watch adds.** The two samples run in the chat's gate. The
  watch and job get only the reachable reads shown to the owner. The
  live chat and Review share one card. Accepting an unchanged watch
  seeds its first reading including taint. An edit starts fresh. Auto
  and its ceiling apply unchanged.
- **Where the owner answers.** The web chat card for a watch, the TUI
  review queue, Review → Proposals → Jobs (`/api/proposals/proposedjobs`)
  and `mecha proposed-jobs list | show |
  accept | reject`. `show` prints the whole prompt, since the prompt is what
  will run, with the warning ahead of it when the proposing conversation
  had read outside content. A proposal is one of the queues Home and
  `mecha review` count.
- **Refused at the door.** A name that is already a job, a name already
  waiting as a proposal, a fourth open proposal from one conversation
  (`MAX_OPEN_PER_SESSION`), a call with no recorded session, a store that
  cannot be read whole. Accepting re-checks the name under the trigger
  store's lock: a job of that name made since is never overwritten.
- **Auto.** One function, `review_policy::auto_accepts_job`: auto on, and
  the run finished cleanly. The scope is step 3's: only the proposals this
  run made in this conversation, by an id-diff against a baseline taken at
  the run's start, and only while auto is on when it ends. A woken or
  handed-over turn takes no baseline, so a run nobody is watching cannot
  have a job accepted for it. The chat is told what was accepted and what
  waits, with the reason. The chip's words name jobs where the feature is
  shown.
- **A prompt nobody read keeps what its conversation had read** (2026-12-07).
  A job is not a follow-up: its runs start a fresh conversation, so nothing
  would carry the proposing conversation's taint unless the job did. It
  does. Where the proposal had read outside content (unknown counts) and
  the acceptance was not the owner's own hand, `job_proposal::trigger_for`
  writes the proposal's recorded taint on the trigger
  (`Trigger::prompt_taint`), and every run of that job starts with it in its
  conversation (`first_taint` in the CLI's `trigger.rs`), recorded on the
  transcript ahead of the prompt (`open_run`). The run is then, to the
  interlock and to
  everything else that reads a run's taint, one that has read outside
  content: a send to an address a model chooses is refused once private
  data is in the run (from the first turn, where the proposing conversation
  had read private data too), what it drafts never releases itself, and
  what is learned from it is classified as from outside. The mark survives
  an edit in the Jobs form and is shown there, on the Jobs row's chip, in
  `mecha trigger show`, and in the chat line that announces the job. The
  owner's own accept writes no mark: they were shown the whole prompt, and
  that read is the gate, as before.
- **A ceiling on what nobody read.** Auto accepts at most
  `review_policy::AUTO_JOBS_AFTER_OUTSIDE` (3) jobs from one conversation's
  proposals made after reading outside content; the next waits in the pane,
  and the chat says why. Counted from the proposal records over the
  conversation's whole life, so deleting a job gives no slot back. A
  proposal that read no outside content is never held by the count, and the
  owner's own accepts are not counted. A store that cannot be read whole
  has no count, and every such proposal waits (`Held::Uncounted`).
- **Not carried: private data alone.** A proposal from a conversation that
  had read private data and no outside content is accepted by auto as
  before, and its job starts clean. `TRIFECTA.md` §A proposed job states
  what that leaves open and what carrying the private leg would cost; the
  choice is the owner's.
- **The switch.** None of its own. `Feature::ProposedJobs` is a part of
  `followups`: on wherever follow-ups are on, and
  `[tools] disabled = ["propose_job"]` takes this tool away alone. It is
  offered where `propose_follow_up` is: the web chat, its voice calls and
  the TUI.
- **Forgetting a chat** removes its proposal records. A job an accepted
  proposal became is kept, since by then it is the owner's job, and the
  forget report names it with the command that deletes it
  (`forget::jobs_kept`).

**Not here.** A job *the owner* accepted from a proposal that had read
outside content runs like any other job, from a clean start: the owner's
read of the whole prompt, behind the warning, is the gate (`TRIFECTA.md` §A
proposed job). No button clears the mark from an auto-accepted job.
`mecha trigger edit` can: it opens the whole file, prompt and
`[prompt_taint]` table together, so deleting the table there is the owner's
read of that prompt. The Jobs form keeps the mark through an edit and offers
no way to drop it. A proposal cannot edit or delete an existing job, and
cannot
propose one more frequent than hourly. Slack and the readline `mecha chat`
do not offer the tool. There is no measure of whether accepted jobs were
useful (follow-ups' step 4 has no twin yet). An auto-accepted job is not
announced anywhere but the chat it was proposed in and the Jobs tab. The
demo site's fixtures have no proposed-jobs row.
