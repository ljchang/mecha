---
title: Triggers
sidebar_position: 2
description: Prompts that run unattended on a cron schedule, and the five decisions that make an unwatched agent run safe.
---

# Triggers

`mecha trigger` runs a prompt on a cron schedule, unattended — the morning
briefing, the overnight inbox triage that stages replies, the calendar prep
before a meeting.

## Choose a project

In **Tasks → Schedules**, open or create a schedule. Under **Project**,
choose a project or **No project**, then save. Only you can set this
label. To label a schedule proposed in chat, accept it first.

On the command line, use `mecha-graph --json projects list` to find the
`node_id` of an active project. Pass it to `mecha trigger add` with
`--project ID`. For an existing schedule, use `mecha trigger edit` to
set or remove the `project` line.

The schedule and its runs in **Activity** show the current project name.
Renaming the project updates past runs too. If you archive it or mecha
cannot read the graph, the label disappears and the schedule keeps
running. The label leaves the prompt, access and run times unchanged.

**Before you downgrade**, clear the project on each schedule that has
one. Older versions refuse a trigger file with a `project` field and
will skip that schedule. Schedules without a project omit the field.

## Only when something changes

### Ask in chat

> Let me know when the number of items on the order sheet changes.
> Check every hour and tell me the old and new counts.

With **followups** and **code mode** on, mecha can write the check and
try it twice a second apart. In web chat, look for the watch card.
It shows what to watch, how often to check, what mecha will do and the
current reading, for example **14 items**. Open **Show the check** to
read the program. Check the list of allowed reads too. Both the program
and the job can use those reads. A mail tool can cover several accounts.
The job has its own folder, which starts empty, and mecha tries the check
in one like it. So a watch on a file in the chat's folder is refused
there and then. To watch a local file, set the check up from the CLI.

Tap **Accept** or **Edit**. The same offer waits in **Review queues → Proposals →
Jobs**. If the chat read outside content, check the wording and program
for instructions you didn't give. With **auto** on, your standing approval
can apply to watches too. Web pages have extra conditions below.
An automatically accepted job keeps the chat’s outside-content warning.

Accept the watch as shown and 14 becomes the starting count. A check
that still sees 14 uses no model. A change to 15 starts a run with both
counts. An edited watch without a web page starts with no reading and runs at its first
check. Use a plain schedule for a report at a set time. To continue
one task when an event occurs, use a [task wait](/docs/features/automation/tasks#waiting-for-a-change).

### Set up a check in the form

In **Tasks → Schedules**, open a schedule or create one and select
**Only when something changes**. Say what to watch and enter a short
[code mode](/docs/features/automation/tasks#waiting-for-a-change) program. **Try it** shows one
reading. Both **Save** and `mecha trigger add` check twice a second apart
and refuse a program whose answers differ. These tests never run the
model or set the baseline. For a new schedule without an existing
workspace, both readings use the same empty temporary directory.

### Watch a web page

Enter one public https address in **Web page**, or add `--address` on
the command line. Leave at least 15 minutes between checks. For example,
to hear when an item becomes available, use a program like this one.

```python
"In stock" if "In stock" in page_text else "Unavailable"
```

Choose words that appear on the page and use **Try it** to check the
reading. Each sample visits the address once before the program runs.
The program cannot change the request. It gets two strings from that visit.

- `page` is the decoded body you’d see if you opened the address in chat,
  including HTML and links. The check gets the whole body without chat’s
  status line or display limit. Use it to find links or read HTML attributes.
- `page_text` is the extracted text with HTML tags, scripts and styles
  removed. For a non-HTML response both strings are the same. If your
  check used `page` for extracted text, change it to `page_text`.

The site sees the address, your IP and when you check. Pages that need
a login or JavaScript are unsupported. Every visit uses the same
PageWatch user agent and asks for HTML or plain text. The request
includes no details about your machine or account in those headers.

The response body can be up to 2 MiB. Larger responses, binary content
and unsuccessful responses fail the check. Even when `page_text` is
empty, the program can read `page`. It must return a nonempty reading.
If the site redirects to another host, open the address in a
browser and use the address it ends at. The job has only the check’s
reads and works from the two quoted readings when something changes.

With **auto** on, mecha can accept a web watch it has already tried.
Reading private data alone or outside content alone allows this. If
the chat had read both, the address waits for you. Earlier reads in
the same turn count. The page being
tried does not count against its own proposal. If mecha cannot tell
what the chat had read, or has not tried the page, it also waits.
The card and the chat tell you why.

Read the whole address, including anything after the question mark.
Edit it if it contains information you don’t want to send. A chat can
try the page only if it could fetch it directly without asking.
Otherwise **Accept** visits it twice. Changing the address also takes
two fresh readings. They must agree before the job is saved.

### Set up a check from the CLI

For example, to watch a file called `count.txt` in the current workspace,
enable code mode and run the following command.

```bash
mecha trigger add basket --schedule '*/5 * * * *' --workspace "$PWD" \
  --tool fs_read --prompt 'Report the new count.' \
  --watching 'Basket count' --program-file - <<'PYTHON'
fs_read(path='count.txt').strip()
PYTHON
```

Use a filename in place of `-` to read the program from a file.
`mecha trigger show basket` shows the saved program. The same settings
can go at the end of the trigger file.

```toml
[check]
watching = "Basket count"
program = "fs_read(path='count.txt').strip()"
```

### When the model runs

For a check made in the form or CLI, the first scheduled check starts a
run. Later checks start one when
the trimmed text changes. That run receives the old and new text as
quoted data. The schedule card counts consecutive unchanged checks.
If a check fails, the schedule runs anyway and tells the model why.
Three failures in a row ring the bell once. Until a check succeeds,
`mecha doctor` names the schedule and failure class. The schedule card,
`trigger list` and `trigger show` show how many checks have failed in a
row and when that started.

While a slot says **checking**, **Stop** ends the check and records the
slot as stopped. No model starts. **Run now** and **Run
again** bypass the check, as do `mecha trigger run basket` and its
alias `mecha trigger --manual basket`. Pause all holds automatic checks too.

Use plain file reads or admitted read-only MCP tools. Keep the program
within 8 KiB and end with a string of 1–2,000 characters. Each check gets
eight reads, 1 MiB of tool results and 30 seconds. Return just the part
that matters. Provider reads can contact your accounts. Outside content
can influence when the schedule runs. Checked schedules cannot browse.
A run that read outside content cannot suppress its answer with the
quiet token.

## Set up a time-based schedule from the CLI

It is a small feature because everything a scheduled run needs already
existed: the [outbox](/docs/features/security/outbox) stages what would be sent, the
[interlock](/docs/features/security) refuses exfiltration, the
[sandbox](/docs/features/security/sandbox) confines `shell`, budgets bound the spend,
and the session recording feeds [reflection](/docs/features/learning).
Triggers add only the clock, the store and the ledger.

```bash
mecha trigger add briefing \
  --schedule '0 7 * * 1-5' \
  --prompt "Summarise anything in my inbox that needs an answer today, \
            and what's on my calendar." \
  --catch-up 3h --notify 'notify-send "mecha briefing"'

mecha trigger list            # what is scheduled, and when each next fires
mecha trigger next            # upcoming fire times, running nothing
mecha trigger show briefing --last   # settings, recent runs, the last answer
mecha trigger run briefing    # fire now, without consuming the scheduled slot
mecha trigger tick --dry-run  # what would fire, and why
mecha trigger runs            # the ledger, newest first
```

The run shapers — `--provider`, `--model`, `--workspace`, `--tool`,
`--tool-profile`, `--no-mcp`, `--max-turns`, `--max-output-tokens`,
`--max-cost`, `--yes` / `--read-only` — are already global flags, and `add`
records exactly those into the trigger file, along with its own `--skill`
(repeatable: the skills this unattended run may load). One vocabulary, whether
you run it now or every morning. `add` accepts the other global flags too, but
does **not** record them — `--effort`, `--system`, `--no-thinking`,
`--no-mcp-server` and the other `--no-*` switches are dropped, so a scheduled
run gets your config's defaults for them.

The action is a **prompt**, never a command. Scheduled commands are what cron
is for, and giving one a home here would mean re-answering how it gets
confined and which environment it sees.

## Pause all

Run `mecha trigger pause` or choose **Pause all** in Tasks → Schedules.
Schedules and retries stop. A run in progress finishes, and you can
still use `mecha trigger run`, **Run now** or **Run again**. Tasks and
follow-ups keep running.

Use **Resume** or `mecha trigger resume` to start schedules again.
The scheduler writes no rows for slots that pass during the pause.
On the next tick each enabled schedule applies its usual `catch_up`
rule to the latest missed slot. A retry keeps its original deadline.

The pause survives restarts in `~/.mecha/triggers/pause.json`. If mecha
cannot read the file, schedules stay paused and mecha tells you why.
`mecha doctor` reports a pause and gives the resume command. Older
versions ignore the file, so update every scheduler before relying on it.

## Browsing on a schedule

With `[features] browser = true`, a job can use `browse` if you wrote it
or accepted its proposal yourself. Jobs accepted automatically and
proposals with missing or unrecognised acceptance still run without
`browse`. The runner says why when it leaves the tool out.

A job that carries its previous answer cannot browse. With the browser
on, saving such a job from the CLI or the web app fails if its `tools`
list includes `browse` or is empty. An empty list allows all tools.
Choose one of these options.

- To keep the previous answer, list only the tools the job needs, for
  example `tools = ["fs_read"]` in `mecha trigger edit briefing`.
- To keep browsing, turn off `carry_last_answer` or omit
  `--carry-last-answer` when creating the job.

If you enable the browser after saving a carrying job, it continues to
run without `browse`, even the first time it runs.

## `tick` is the primitive; `daemon` is a loop over it

Being due is a function of the ledger and the clock, not of anything the
scheduler remembers. So a scheduler that was asleep, restarted, or never
started at all reaches the same answer as one that has been running all week:

```bash
mecha trigger daemon          # ticks once a minute, on the minute
# or, equivalently:
* * * * * mecha trigger tick  # a crontab line
# or a systemd timer pointed at the same command
```

Two things follow. `tick --dry-run` is an **honest preview** rather than a
second implementation of the schedule — it walks the same decision and prints
it instead of firing. And the daemon can be dumb: one process, no state, a
sleep to the next minute boundary. `scripts/mecha-triggers.service` is that
daemon as a systemd user unit:

```bash
# From a source checkout:
cp scripts/mecha-triggers.service ~/.config/systemd/user/

# Installed from crates.io? There is no `scripts/` directory — the crate ships
# none — so have mecha print the unit instead:
mecha trigger daemon --print-unit > ~/.config/systemd/user/mecha-triggers.service
systemctl --user daemon-reload
systemctl --user enable --now mecha-triggers
loginctl enable-linger "$USER"     # so it runs while logged out
```

The shipped file's `WorkingDirectory` is the home directory on purpose, and its
`TimeoutStopSec=180` is sized to outlast a tool call in progress: SIGTERM
reaches the in-flight run itself, which stops at its next safe point, keeps the
partial answer, and still writes its ledger row. It also sets
`Environment=PATH=` to include `~/.cargo/bin`, because systemd gives a unit a
minimal environment and a `--notify` command calling anything cargo installed
otherwise exits 127 under the daemon while working by hand.

The printed unit is **shorter** than the file: `--print-unit` writes
`ExecStart` with this binary's own path, `Restart=on-failure` and
`RestartSec=30`, and none of `WorkingDirectory`, `Environment=PATH` or
`TimeoutStopSec`. Add those three lines under `[Service]` before enabling it:

```ini
WorkingDirectory=%h
Environment=PATH=%h/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
TimeoutStopSec=180
```

## Five decisions

### 1. Due-ness is computed backwards

A tick asks for the most recent slot at or before now, not the next one after
the last fire, and the trigger fires if that slot is newer than the last one
already accounted for.

A laptop closed for a week therefore wakes owing **one** briefing, not forty,
and a tick that arrives late has lost nothing. Iterating forward from the last
fire would have to enumerate every missed slot just to find out how many it
was about to throw away.

`catch_up` decides whether a stale slot still runs at all:

| Value | Behaviour |
|---|---|
| `always` (default) | Run the missed slot whenever it is noticed. systemd's `Persistent=true`. |
| `never` | Only run a slot that is still fresh. |
| a duration (`3h`) | Run a missed slot if it is younger than that. |

Both extremes are legitimate and neither is a safe default for the other: a
nightly rumination wants to catch up whenever the machine comes back, and a
07:00 briefing delivered at 23:00 is noise. A small grace window applies to
`never` and to short durations, because the scheduler ticks on the minute and
a slot is always some tens of seconds old by the time anything looks at it.

A skipped slot is **written to the ledger**, with the reason:

```
missed by 9h 12m, past catch_up = 3h
```

"Why did I not get my briefing" has to be answerable.

The first fire is anchored on `created_at`, so a trigger added at 08:00 does
not immediately fire for this morning's unfired 07:00. A hand-written file
with no `created_at` is anchored to its own mtime, rather than firing for
every slot since the epoch.

#### When a scheduled run tries again

If a run fails before the model answers and no tool ran, mecha can try
the same slot up to three more times. The clock starts when the first
attempt fails. For a failure at 07:02, retries are due at 07:07, 07:17
and 07:32. Each runs on the first available tick at or after its due
time. The bell rings once, when the run first fails. Tasks → Activity shows when
the next try is, and a try that fails again stays quiet.

Even an empty model reply ends automatic retries. A stop, a skipped run or an uncertain record also
rules them out. Editing, disabling or removing the schedule cancels
pending retries. The next regular slot always wins, including a tie.

A retry also stays inside `catch_up`. With `catch_up = "20m"` only the
tries due within 20 minutes of the slot run, and with `catch_up =
"never"` there are none: a briefing that must not arrive late does not
arrive late by retrying either.

A failure that will not fix itself, such as a wrong key or an unpaid
account, is tried again too, since no model answered: expect four rows
for that slot and one bell, at the first.

Each retry has its own ledger row with the original slot and attempt
number (2, 3 or 4). Running `mecha trigger run` by hand leaves this count
alone and never schedules a retry. If that run works, the pending
retries for the slot are dropped, so you do not get the same result
twice.

### 2. Triggers live in `~/.mecha/triggers/`, never in the layered config

`[[hook]]`, `[[mcp]]` and `[[subagent]]` are all declarable in a project's
`mecha.toml` — a file that arrives with a cloned repository. A trigger is a
*scheduled unattended agent run*, so a repository that could declare one has
been handed a cron slot on your machine.

:::danger
For the same reason, a trigger run loads the global config file only, with no
project layer. A scheduled run must not inherit the tool surface
of whatever repository the daemon happened to be started in.
:::

Definitions are one TOML file per trigger, which you can edit by hand
(`mecha trigger edit <name>` opens it in `$EDITOR`), and every fire appends to
`runs.jsonl` beside them — an append-only ledger. Rewrites are atomic, so a
hand edit and a running scheduler never see a half-written file.
`MECHA_TRIGGERS_DIR` overrides the location.

A conversation can *propose* a trigger, and that does not change who writes
this directory. With [`followups`](/docs/reference/configuration) on, the
`propose_job` tool records a proposal elsewhere (`~/.mecha/job-proposals/`):
a name, a one-line description, a prompt, a schedule and optionally a
check. Accept in chat, in Review queues → Proposals → Jobs or with
[`mecha proposed-jobs accept`](/docs/reference/cli#proposed-jobs). Acceptance
creates a read-only job with its own work directory. A proposal cannot
name tools or a permission mode, cannot run more often than hourly, and
cannot replace a trigger that already exists.

A chat's **auto** setting accepts proposed jobs without showing them to
you when the run finishes successfully. A web watch must also meet
[the page conditions](#watch-a-web-page). Where the conversation had
read outside content (mail, a web page, a document) nobody has read that
prompt, so the trigger file records what the conversation had read
(`prompt_taint`) and every run starts as one that has read outside content:
it cannot send to an address a model chooses once your private data is in
the run, and what it drafts waits for you. Tasks → Schedules shows such a job
with a *read outside content* chip. Auto accepts at most three of them per
conversation; the next waits in Review. A job you accept yourself carries no
such mark, because you were shown its prompt. The readings keep their
own outside-content marks either way.

```toml
# ~/.mecha/triggers/briefing.toml
schedule = "0 7 * * 1-5"
prompt = "Summarise anything in my inbox that needs an answer today."
timezone = "America/New_York"
enabled = true
permission_mode = "read-only"
catch_up = "3h"
timeout = "20m"
notify = 'notify-send "mecha briefing"'
serves = "charter:protect-my-attention"   # optional
```

Every trigger run is recorded with the trigger itself as its
[goal](/docs/features/appraisal/goals) (`trigger:<name>`). The optional
`serves` names the [charter](/docs/features/appraisal/charter) line the
scheduled work is for; it must be a `charter:` line that exists, and a trigger
naming a missing line — or one whose charter cannot be read — is refused at
load, with the reason on `mecha trigger list`.

### 3. Read-only unless the file says otherwise

`permission_mode` defaults to `read-only`, and `mecha trigger add` writes
`allow` only when `--yes` was passed. Nobody is watching to approve anything,
and `ask` in that situation means "deny with a message telling you to pass
`--yes`", which is useless advice at 03:00. (`ask_user` is absent from an
unattended run by construction: it is only ever registered by a front-end that
owns a human.)

Note what read-only does **not** block: an **outbox-routed call still stages**,
because staging executes nothing. Draft-my-replies-overnight needs no
privilege at all — which makes the safe shape also the useful one.

`tools = [...]` narrows further, and is the sharpest control available: a
briefing that can read mail and nothing else cannot be talked into anything
else.

The model is told the situation it is in, because three facts change what a
good answer looks like: nobody is there to answer a question, anything
outbound is a draft rather than a send, and the answer will be read later, out
of context, by someone who has not seen the conversation.

### 4. A manual run is evidence, not a fire

`mecha trigger run briefing` records a ledger row with **no slot**, so it never
advances the marker and never cancels tomorrow morning's fire. Testing a
trigger must not silently disarm the schedule it was testing.

**Run now**, **Run again** and the terminal command all ring the bell
if the run fails, is blocked, ends early, fails to deliver or needs you
to answer a question or review a draft. A successful run with nothing
to review stays quiet. A manual failure rings even between scheduled
retries. The retries still share one failure alert for their slot.

### 5. One run per trigger at a time

Each trigger has a lock, claimed before firing. If it is already held, the
tick records a `skipped (overlap)` row and moves on: a five-minute trigger
whose run takes six minutes skips rather than stacking into an unbounded
fan-out. The lock dies with its process, so a crashed run does not wedge a
trigger forever.

The per-trigger `timeout` (`20m` by default) **cancels rather than aborts**:
the run stops at the next safe point and keeps its partial answer, exactly as
Ctrl-C does. Killing the future would throw the work away and leave a tool
mid-call.

`mecha trigger cancel <name>` stops a run in flight the same way, within a
couple of seconds. It asks the run to stop rather than signalling a process —
the run may be inside the daemon's own process, and killing that would take the
whole scheduler down.

## The cron parser

Five fields — `minute hour day-of-month month day-of-week` — plus the
`@daily` / `@hourly` / `@weekly` / `@monthly` / `@yearly` aliases.

It is hand-rolled, and that is the point. Every available crate speaks
Quartz's six-or-seven-field dialect where the **first field is seconds**, so
`0 7 * * *` — what a person types, and what every crontab on the machine means
by "seven in the morning" — parses as something else entirely rather than
failing. A scheduler that silently fires at the wrong time is the worst shape
of bug this project keeps finding.

Details that follow the same rule:

- `@reboot` is **rejected**, not accepted-and-ignored. There is no boot to
  hang it on, and a schedule that parses but never fires is exactly the
  failure this module is shaped to avoid.
- Vixie cron's day rule is reproduced: when *both* day-of-month and
  day-of-week are restricted, a day matches if **either** does.
  `0 0 13 * 5` is "the 13th, and every Friday", not "Friday the 13th".
- A schedule that can never match — `0 0 30 2 *` — terminates the search after
  four years rather than looping forever.

## Daylight saving, in both directions

The schedule is wall-clock, resolved in an IANA timezone, and wall-clock time
is not monotonic:

- **Spring forward.** A daily 02:30 job has no 02:30 to run at, so it fires at
  the first instant that exists after the gap. Late, not lost — a job that
  silently skips a day twice a year is a job you cannot trust.
- **Fall back.** The local time happens twice, and the earlier instant wins,
  so the job runs **once** rather than twice.

This is why the zone is an IANA name throughout and never an offset: an offset
is wrong twice a year.

The timezone is written into the trigger file at `add` time, resolved from
`[agent] timezone` then. Editing that config later cannot silently move every
existing trigger.

## The TUI modal

In `mecha tui`, `/triggers` is the same thing with a keyboard: the list shows
what is scheduled and when it next fires, `enter` opens the prompt, settings,
recent runs and the last answer, `e` edits, `space` enables or disables, `r`
runs one now, `c` cancels one that is running, `x` deletes.

**The modal drives the CLI, not the store.** Every action shells out to
`mecha trigger ...` as a child process. Firing builds a whole separate agent —
its own provider, tool surface, workspace, budgets — and can run for twenty
minutes, so doing it on the event loop would freeze the interface. Going
through the CLI also means one implementation of firing, and no way for the
TUI to do something the command line cannot. The detail view reads the last
answer back from the **session transcript**, which is the record; a second
copy could disagree with it.

Watching never perturbs what is watched: the modal's "running" indicator
cannot cause a spurious overlap skip, and a run that was hard-killed does not
read as busy forever.

## The ledger

Every fire appends one row: the slot, start and finish, status
(`ok` / `error` / `skipped (overlap)` / `skipped (stale)`), the session id,
turns, cost, `blocked_sends`, how many calls were **staged** (the number to
look at in the morning), the taint snapshot, the stop cause, and how the run's
tool calls went — `tool_calls`, `tool_errors`, `ended_on_failed_call`.

The stop cause is recorded because without it a run cut short by a timeout or
a budget records as plain `ok`, and a trigger that has been quietly truncating
its answer every morning looks exactly like one that works.

The call counts are there for the same reason, one level down. **An unattended
run has nobody watching it fail**: the briefing still arrives, the ledger still
says `ok`, and a trigger failing a third of its calls reads exactly like one
that works. Per-step reliability is what decides how long a task a run can
finish, so a third of the calls failing is not a third of the work lost.
`mecha doctor` is the reader, and it raises two findings from these counters:

- **A trigger failing a third of its tool calls** across its last five runs.
  Silent below ten calls in that window, because a rate over three of them is
  noise.
- **A trigger whose most recent run succeeded having done nothing.** The rate
  check cannot see this one — a rate over zero calls is undefined rather than
  bad — so a trigger that made thirty calls every morning and now makes none is
  silent in every other signal the ledger carries. Measured against the
  trigger's *own* earlier runs and never an absolute floor: a prompt that
  legitimately needs no tools makes zero calls every morning, and calling that
  broken would be wrong about the healthiest trigger on the machine.
  Suppressed when the run also errored, since that already has a finding.

See [Run quality](/docs/features/learning/run-quality).

The full answer stays in the session transcript rather than being copied into
the ledger. `--notify` is a command handed that answer on stdin — an observer,
like `post_tool`: its failure is logged and never fails the run.

**`notify` runs in the run's [workspace](/docs/features/automation/work)**, like a
hook does, so a relative path in it lands in the trigger's own work directory —
inside the path jail, where tomorrow's run can read it back — rather than
wherever the daemon was started.

## Add open asks to a briefing

In **Tasks → Schedules**, open a schedule and tick **Add what is
waiting on me**. It starts off. For a new schedule on the command line,
use `mecha trigger add` with `--list-asks`. In the schedule file set
`list_asks = true`.

After the run, mecha adds the open count and up to ten lines in the
same order as **Needs you**. Each line gives the kind, task or
schedule name (or **Chat**) and time waiting. A final line counts
any more. For example, a reminder might read
`approve · Order lamps · waiting 2d`.

Once a week the same switch adds a short summary after the asks.
Each schedule uses its own time zone. The week starts on Monday.
If the first delivery is on Wednesday, you get the seven days up to
Wednesday. A manual delivery counts too. A failed delivery, or
one that could not read your tasks, leaves the summary due. Run `mecha tasks week` to see it now without changing
the schedule.

- **Finished** counts tasks moved to done in that time that are still done.
- **Stuck** shows open tasks that are overdue, have waited over a week
  or had a failed last attempt by mecha.
- **mecha did** counts automatic runs and their outcomes, moves to
  Someday, project labels applied and your corrections.

Empty sections stay out. If a record could not be read, the summary
says so. The harness builds both lists from records. The model never
sees them. Both can reach you on a quiet day. The bell works as usual.

Use a private destination for this schedule. Any `notify` command
receives the task names. Questions, drafts and proposals stay out.

## Nothing to report

The model still runs. The harness tells it to reply with exactly
`[nothing to report]` when there is nothing to share. Capitalization
matters. Spaces and line breaks around the token are fine. Any other
text makes it an ordinary answer.

Only a completed scheduled run with no refusals, blocked sends, staged
drafts or questions can finish quietly, and only if it read nothing from
outside (mail, a web page, search results). A run that read outside
content always delivers its answer, because that content could have told
the model to stay quiet. A run you start by hand still delivers its
answer. When such a run has nothing to share, what you receive is the
sentence "Nothing to report."

A quiet run keeps its `ok` slot. With no asks or weekly summary to add,
it skips `notify`, the bell and unread results. Tasks → Activity lists
it as read in **Finished**. `mecha trigger runs`
and `show` say **nothing to report**. With `carry_last_answer` on, the
next run gets the last real answer. The doctor still checks for a run
that suddenly made no tool calls.

## Where to go next

- [The work directory](/docs/features/automation/work) — where an unattended run's output goes, and its path jail.
- [The outbox](/docs/features/security/outbox) — what makes overnight triage safe.
- [Security model](/docs/features/security) — the interlock, which applies unchanged to an unattended run.
- [Sessions and replay](/docs/features/memory/sessions-and-replay) — where a trigger's answer actually lives.
- [Run quality](/docs/features/learning/run-quality) — the corpus that makes an unattended run's reliability visible.
- [CLI reference](/docs/reference/cli) — every `mecha trigger` subcommand and flag.
