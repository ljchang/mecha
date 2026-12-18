# The calendar tab

*2026-12-11. A calendar view for the web app: the owner's real events from
every account, with the dated things only mecha knows drawn beside them.*

> **Status: ruled 2026-12-11; steps 1 and 2 built, and step 4's first parts**
> (§7: the read, the cache, the day, week and month views, the owner's
> create, change and delete of a one-off event by form, a repeating event
> created by form, *only this one* and *this and all following* of a
> series, guests from the form, drag to move or resize, and two of step
> 3's layers (due tasks, scheduled jobs, staged events from the outbox;
> triage's dated threads are not built);
> `ARCHITECTURE.md` §The calendar page). §6 records the rulings. §2 describes the tree before step 1, read at `mecha` 59eb67c0b.

## 0. The one-sentence shape

> **The owner's week, and what mecha knows about it.** One grid shows every
> account's events; layers the owner can hide show due tasks, mecha's
> scheduled jobs, and things that are not on the calendar yet. The page
> reads without a model, and what the owner changes with their own hand
> goes straight to the provider after an undo window.

## 1. Why a tab

The web app is the owner's primary surface, and the calendar is reachable
from it only sideways: a hold made from a mail thread, an event edited in
the outbox, a booking listed on the factory page. To see the week the owner
leaves mecha. The dated things mecha holds are scattered the same way: a
task's due date is on Tasks, a staged invitation is in the outbox, a date
triage found in a thread is in Mail.

## 2. What exists

- **The read is built, for the model only, and it is not the read a grid
  needs.** `calendar_list_events` (`mecha-mail`, `unified.rs`) merges every
  account's events in time order through `events_one` and `finish_events`,
  with recurring events expanded. Two things in it are made for a model.
  It reads **one calendar per account** (the primary, unless one is named),
  so the per-calendar layers of §3.2 need a fan-out over `calendar_list`'s
  rows that does not exist. And `finish_events` rewrites each timed stamp as
  `%Y-%m-%d %H:%M %Z` in the mailbox zone, which a page cannot place a block
  from; an all-day event already keeps its bare date there. There are two
  `CalendarEvent` types with the same fields and no shared one
  (`google/calendar.rs`, `microsoft/graph_calendar.rs`): id, calendar, title,
  description, start, end, location, status, attendees, organizer, the
  all-day flag and a link to the provider's page.
- **No route and no verb reach it.** `serve` has `/api/mail/calendars`
  (`serve::mail::calendars`), which runs `mecha mail calendars --json`
  through `self_text`. There is no `mecha mail events` and no
  `/api/mail/events`.
- **The writes are built, for the model only.** `calendar_hold` is a private
  write made directly; `calendar_create_event`, `calendar_update_event` and
  `calendar_delete_event` notify attendees and stage in the outbox when
  routed there. The outbox pane already edits a staged event as fields, with
  a calendar picker (`Outbox.svelte`).
- **The other dated things each have a route, and one of them answers too
  little.** Tasks with `due_at` (`/api/tasks`), staged events
  (`/api/outbox`), and the triage verdict's grounded deadline
  (`mail_triage.rs`). `/api/jobs` gives each job a single `next`, so a daily
  job would draw one marker in this week and none in a week already past;
  the jobs layer needs each job's fires across the window shown, and no
  route returns them. `serve::jobs::next_times` already answers "the next
  *n* fires after an instant, or why the schedule cannot be read" for
  `/api/jobs/preview`; the new route is that, bounded by an end instead of
  a count, and it inherits the never-runs and bad-timezone answers. It needs
  a cap of its own: cron here resolves to the minute with no floor, so an
  every-minute job across a padded month is some sixty thousand instants.
  Past the cap the layer says "runs N times" for the day and draws no
  markers.
- **`meeting-prep` is a starter template, not a job that takes an event.**
  `web/src/lib/jobs.js` offers it as a schedule to save (weekdays, "look at
  tomorrow's calendar"). Nothing today runs prep for one named event.
- **The page stores nothing on the device** (`web/test/no-storage.mjs`), so
  a preference the page keeps lasts until a reload unless the server holds
  it.
- **One grid exists, and it is not this one.** `PersonaWeek.svelte` draws a
  persona's week on a 4am-to-4am day. There is no month grid and no day grid
  in this repository.
- **The undo window exists.** `keymap.js` holds a primary action for
  `HOLD_MS` before it reaches the server, and `z` takes it back.

## 3. The page

### 3.1 Views

One component over one fetched window, switched by `d`, `w`, `m`; `t` is
today, and ← and → page (↑ and ↓ stay the shared keymap's next and previous).

| View | Shows | Default on |
|---|---|---|
| Week | Seven time columns; all-day events in a strip above | a wide screen |
| Day | One column, with the event detail beside it | a phone, and a click on a month day or a week's day name |
| Month | Each day's first three titles and a count of the rest; on a phone, the count alone | never |

The default holds until the owner picks a view, which then lasts for the
life of the page. As built, the event detail is the same panel in every
view; "beside it" in the day view is not built (§8).

The split between wide and narrow follows `MailDesk` and `Mail`: one route,
two layouts.

The narrow layout draws the day and week as an agenda, with times in one
column and the title largest. On today, what is over is dimmed, what is
running is outlined, and a line with the time sits where the day has got
to. The header gives the pager and date, the views and actions, then when
the calendar was read.

Both layouts fold copies before laying out the day (`foldCopies` in
`web/src/lib/calendar.js`). The title and status must agree, along with
the start and end minutes and both marks for crossing midnight. All-day
bars compare their original dates before clipping. Untitled events,
mecha's own layers and two bookings on the same calendar stay separate.
The first writable copy wins, or the first copy if none is writable.
Opening, editing and dragging address that copy alone. Its colour fills
the grid block, with one dot per extra calendar. The agenda shows all the
dots. The month still counts each provider event.

**Holds.** The provisional rule is at least 180 minutes on that day and
at least two other timed segments wholly inside it after folding. Equal
starts and ends count, but an event spanning exactly the same time is
beside it, not inside it. Only the calendar's own events with a length
count, and only they can be holds: a job's fire, a due task and a staged
draft are neither. Shorter spans are classified first so only ordinary
events count towards a hold. Overlapping holds share their own columns
behind the other buttons. Each is a faint band, opened by its label
and in time order for the keyboard. To avoid moving a band by mistake,
it has no drag or resize gesture. Its detail still offers the usual edits.
In the agenda a hold is an outlined row. Ordinary rows starting at or
after its start and before its end indent 14px, even if they finish later.
Where holds overlap, `agendaRows` uses the latest one still running. A joined
clash group keeps its first member's indent throughout. In the grid only
a band's label takes the pointer, so a click elsewhere on it still makes
an event.

**Clashes.** The grid packs ordinary events separately. Within each run
of overlaps a block takes every adjacent column to its right up to the
first occupied during any of its drawn time, including the minimum height
for short events. The agenda joins consecutive overlapping rows with a
one-pixel gap, using real times. Touching ends and starts are separate.
All-day rows and holds break a group. A zero-length mark or one of mecha's
own rows neither clashes nor breaks one: between two members it sits in
the joined run, uncounted. A chain stays
together while any member is running. The label gives the peak number
running at once, so three in a chain can read “2 at once”.

### 3.2 Layers

A row of toggles. They last for the life of the page: the page stores
nothing on the device (§2), so remembering them across a reload needs a
setting the server keeps, which is open (§8).

| Layer | Source | Drawn as |
|---|---|---|
| One per account calendar | `/api/calendar/events` | a block |
| Due tasks | `/api/tasks`, `due_at` | a chip in the all-day strip: a date, no time |
| Scheduled jobs | each job's fires across the window, from a route to be added (§2) | a thin marker: a time, no length |
| Pending | the outbox's staged events; triage's dated threads | a ghost block |

A layer whose feature is off is not offered (`isShown`). A layer that could
not be read says so on its toggle and draws nothing, which is different from
a layer that is empty.

**A ghost is not an event.** A staged invitation links to its outbox card,
where it is released. (Overruled by `DRAFTS-HOME-DESIGN.md` §3.3, ruling
D7: the ghost opens the review card in place. This text changes when
that is built.) A dated thread links to the thread and offers the hold
the mail desk's `schedule` verb already makes (its `s` key; `g` then `s` is
the sweep). Neither is draggable.

### 3.3 The event detail

Opening an event shows what the provider holds (time, place, people, the
description as text, the provider link) and, below it, what mecha holds:
recent threads with those people, open commitments to them, and a **Prep**
button that starts a prep run for this one event. That run is new work: the
`meeting-prep` there is today is a template for a schedule (§2), and step 5
builds a run that is handed one event.

The description is written by whoever sent the invitation. The page shows it
to the owner as text and never as markup. Prep is the only control that
hands it to a model.

**The description is not the same thing on both providers.** Google's is the
whole field, which may hold HTML and so shows its tags. Graph's is
`bodyPreview`, cut short by the service; the client never asks for
`body.content`. Step 1's detail shows what it is given, so an Outlook
description there may be cut short; step 2 asks Graph for the whole body.
Prep must not be built on the preview.

**A Prep run is the trifecta by construction, and must start armed.** It
holds a stranger's prose (the event) and the owner's private side (threads,
commitments) in one conversation. Nothing in the jobs path arms that:
`jobs::arm` arms from a delivered tool result, and a run handed an event in
its first turn has delivered none. Step 5 picks one of two shapes and says
which. Either the run is given only the event's id and reads the event
through a tool that declares `untrusted_input` and calls `.from_outside()`,
so the taint arrives with the text; or the event is folded into the prompt
under a stem `Taint::arm_for_content` matches. That function has two kinds
of stem, and only one will do: the situation brief's kind arms `private`
alone, and the diagnostician's digest and the persona files arm `private`
and `untrusted`. (A third family, the `stem_of` readers, arms a pair the
harness chose per fold.) A stranger's prose needs both legs armed; a fold under the
first would leave the interlock open with both legs present. The tool shape
is preferred: it adds no stem, and the run reads the event as it is at that
moment.

**The tool shape has to be proved, not assumed.** A tool's `untrusted_input`
comes from its `openWorldHint` or from the capabilities the operator
configured for its server (`mcp.rs`), and `calendar_list_events` declares
`readOnlyHint` alone. So whether reading an event arms the untrusted leg
depends on this machine's config. Step 5 ships with a test that a Prep run
which has read its event refuses an `Egress::Chosen` tool under the shipped
defaults, and if that needs the tool's own annotation changed, that change
is part of step 5.

### 3.4 Edits

The owner's own edits go directly to the provider, held for `HOLD_MS` first.

| Act | Reaches | Before it goes |
|---|---|---|
| Create with no guests | the provider, directly, on the calendar the owner picked | the undo window |
| Create with guests | the provider, directly (ruled 2026-12-14; first ruled as the outbox) | the undo window, which says how many are invited |
| Move, resize, retitle | the provider | the undo window |
| Delete | the provider | the undo window |

Where a change will notify people, the held action says how many
("3 people will be told") for the length of the window. Ruled 2026-12-14:
the held action also offers not to tell them, where the provider can stay
silent. Google can; Microsoft Graph documents no way to change or delete a
meeting without telling its attendees, so there the line is only said. After the window the
change is made and the notices are sent. For a move or a retitle, undo is
then a second edit, not a recall. **For a delete there is no undo once the
window closes**: the event cannot be made again under its id, and guests
would get a cancellation and then a new invitation. The held notice for a
delete says so.

**The owner's create is not a `calendar_hold`.** That tool is primary
calendar only and private to the owner's sharees, which is what bought a
*model* an unstaged write (`PROVENANCE-DESIGN.md` §2, R-P1). The owner's own
event has neither restriction: it lands on the calendar they picked, with
the provider's default visibility.

**A model's edit still stages**, with `calendar_hold` the one standing
exception, as today. The rule is about who acts: the owner's click on the
owner's page is the approval an outbox card would ask for.
These routes are the owner's door only. What makes that structural is that
no tool wraps them, as none wraps `/api/outbox/{id}/approve`, which already
releases to a provider from a route; a route being on loopback is not the
guard, since an unconfined `shell` can reach loopback.

**An edit to a recurring event asks how far it reaches**: *only this one*,
or *this and all following*. The question is asked before the undo window
starts, and the held action names the choice.

- **Only this one** changes the occurrence by its own id, which both
  providers keep as an exception to the series.
- **This and all following** has no single call: end the original series
  before this occurrence (an `UNTIL` on its rule), then create a new series
  that starts at this occurrence with the change. Built as
  `mecha_mail::series`, and not yet run against a real calendar. Read on
  2026-12-14: Google's recurring-events guide no longer spells the two
  calls out (it says only not to change instances one by one for this),
  and Graph's event update lists `recurrence` as a property a patch may
  set, with a range whose `endDate` is inclusive and whose `startDate`
  must be the event's own start. Neither page says what happens to a
  series' exceptions when its rule is cut short.
- **Deleting** asks the same question. *This and all following* is the first
  call alone.

Three things follow from the two-call shape:

- **The read must carry the series, and the writes must carry a rule.**
  Each provider's `CalendarEvent` gains a `series_id` (Google's
  `recurringEventId`, Graph's `seriesMasterId`), which is two edits; an
  occurrence without one is never offered the second
  choice. The master is not in any list read (`singleEvents=true` and
  `calendarView` return occurrences only), so the edit needs a get of the
  master by id, which neither client has. And `CreateEventRequest` and
  `UpdateEventRequest` have no recurrence field, so ending a series and
  creating one both need it added, on both providers.
- **A failure between the calls is reported as what it is.** If the series
  was ended and the new one was not made, the old rule is put back, and
  the page is told which happened: the series is as it was (less any
  one-off change to a later occurrence), or, when putting it back failed
  too, the following occurrences are gone. It does not report the edit as
  failed and leave the owner to find the gap. As built this differs from
  the first ruling's "offers to make them again": putting the rule back
  needs nothing from the owner.
- **Three things are refused rather than guessed**, each before a write:
  a series that ends after a set number of times (the count left for the
  new series is not in either provider's answer), a change that moves the
  occurrence to another day, and one that turns an all-day event into a
  timed one. Each is still possible on *only this one*, or in the
  provider's own calendar.
- **The new series is a new event.** One-off changes the owner or a guest
  made to later occurrences of the old series are not carried over, and
  guests are told of an ending and of a new invitation. The held action says
  both when the event has guests.

*All events in the series* is not offered: it was not asked for, and on the
first occurrence *this and all following* is the same thing.

**A calendar the account cannot write is read-only on the page**, by the
answer the outbox's picker reads: Graph's `can_edit`, or on Google an
`access_role` of owner or writer. `calendar_window` answers it once as
`can_edit` for both.

## 4. The read path and the cache

**A second reader, a verb and a route.** `MailTools::calendar_window` fans
out over every account's calendars and reads each through `events_one`,
handing back UTC instants for timed events where the tool hands back prose.
**An all-day event must be a bare date, and this reader has to make it
one.** `events_one` does not: Graph hands an all-day event back as midnight
UTC, and it is `finish_events` that cuts it to a date, which this reader
skips. Placing that instant draws every Outlook all-day event a day early
west of UTC, the bug `finish_events`' comment records. So `calendar_window`
cuts it the same way, with a test on a Graph-shaped stamp. `mecha-mail events --from --to` prints it, beside
`freebusy`, with no model and no MCP server; `serve` runs that binary as it
runs `mecha-mail freebusy`, and answers `GET /api/calendar/events?month=`.
**`serve` cuts the month, not the verb.** `mecha-mail` sees a zone only
through `MECHA_TZ`, which reaches `[[mcp]]` servers and not a child `serve`
starts, so the verb takes two instants and knows no zone. The month is cut
in `[agent] timezone`, the zone the page then places every instant in, and the answer names it; a month cached under another zone is a
miss. That setting is optional. With none the month is cut in UTC, never in
the machine's zone (`time::window_zone` refuses that fallback, and says
why), and the page shows the zone it is drawing in so a UTC week is not
mistaken for the owner's. A week that straddles two months reads the month
its Monday is in; the other month's padding holds the same days and is not
consulted.
The writes come in step 4. An account that could not be read is a row with
an `error`, as in `calendar_list`, and a calendar that could not be read
carries its own.

The verb is `mecha-mail`'s, not `mecha mail`'s: `mecha mail` reaches the
calendar through the model's tools, whose replies are the prose above.

**The cache lives in `serve`'s memory.** Event titles are private, and a
cache on disk is one more store to guard and to forget. A restart costs one
slow load. `mecha-mail`'s clients stay as they are: `google/calendar.rs`
says it keeps no local cache on purpose, and that still holds, because the
cache is the page's and a model's `calendar_list_events` never reads it.

- **Stored by month, padded a week each side.** One read holds every
  account's calendars for the month; week and day are slices of it, and the
  months either side are fetched ahead so paging does not wait.
- **Served stale, refreshed behind.** The page paints what the cache holds
  with the time it was read, and repaints when the live read returns. A
  refresh runs every few minutes while the tab is visible, and when it
  regains focus.
- **A failed refresh keeps the old rows and says so**, naming the account.
  An unreadable account is never drawn as an empty week.
- **The owner's own edit writes through**, so a moved event is in its new
  place before the provider is asked again.

A change made elsewhere appears on the next refresh. If that proves too
slow, both providers offer a read of only what changed since the last one;
it is not in the first build.

## 5. Not in scope

- **Planning the owner's time.** No auto-scheduling, no moved meetings, no
  focus blocks placed by a model. A "plan my day" proposal the owner approves
  is a later design.
- **Dragging a task onto a time.**
- **Accepting or declining an invitation.** The provider's page does it; the
  tools here have no RSVP call.
- **Other people's calendars and free time.** `calendar_freebusy` answers
  that for the model, and the booking page for strangers.
- **A new `Feature` variant.** The tab is a view of `mail` (`VIEW_FEATURE`),
  so with `mail` off the whole tab goes, the tasks and jobs layers with it:
  a calendar with no calendars is not offered. Within the tab, each layer
  that has a feature asks it: account calendars ask `mail`
  and due tasks ask `tasks`, while jobs and the outbox are core stores with
  none. `ARCHITECTURE.md` §Features → *Adding
  a feature* items 6 and 7 still apply.

## 6. Rulings (owner, 2026-12-11)

| # | Question | Ruling |
|---|---|---|
| C1 | Its own tab, or a view inside Mail | Its own tab |
| C2 | Read-only first, or with editing | Read and edit |
| C3 | Mecha's own items beside real events | Both; scheduled jobs and due tasks are separate layers that can be hidden |
| C4 | Views | Week is probably the default; day and month as well |
| C5 | How the owner's own edit to an event with guests is released | Directly, after the undo window, with the number of people who will be told |
| C6 | Editing a recurring event | Offers *only this one* and *this and all following* |
| C10 | Guests on an event the owner makes on the page (2026-12-14) | Added on the form and invited directly, with no outbox card, which was bad to use for one's own event. An invitation a model writes still stages |
| C11 | Where the calendars on the page are chosen (2026-12-14) | In Settings → Calendars, once; the tab keeps only a tick per calendar to hide or show it, and its **Choose calendars…** link goes to Settings. Amends where C9's choice is made, not what it does. |
| C7 | The cache | As §4 proposes: in `serve`'s memory, shown stale, refreshed behind |
| C8 | Where the tab sits in the nav (2026-12-14) | Before Mail |
| C9 | Which calendars are on the page, and whether a hidden one is remembered (2026-12-14) | Two choices, both kept by the server across reloads and restarts: a calendar is included or not, decided once, and one left out is not read; an included one can be ticked off and on |

## 7. Build order

1. **Read.** `calendar_window`, the `events` verb, the route, the cache, and
   the week view with account layers. Deployable alone.
2. **Day and month**, and the event detail without Prep.
3. **Layers**: due tasks, scheduled jobs (with the route that gives a
   job's fires across a window), pending.
4. **Edits**: create, move, delete, with the undo window and the notice
   count; then the recurring choice, after Graph's side of it is checked,
   with the master read and the recurrence fields it needs.
5. **Prep** from the event detail: a run handed one event.

## 8. Open

- Whether Home gets a "today" card from the same route.
- The day view's event detail beside the column (§3.1): today it is the
  same panel as the other views.
- Whether the day starts at midnight or at an hour the owner sets, and which
  day starts the week.
- Whether a declined or cancelled event is drawn faint or left out.
- ~~Whether an edit the owner makes from the page leaves a record.~~ Ruled
  2026-12-14: it does, as ids and times and never a title
  (`calendar-edits.jsonl`). Nothing reads it yet.
- What the shared keymap's other keys do on a selected event (`↵`, `a`,
  `⌫`, `e`), and what becomes of `d` and `t`, which §3.1 gives to day and
  today and the mail desk gives to dismiss and task. The page takes ↑, ↓ and `z` from `keymap.js`, whose contract
  is that a key means one thing on every page (owner's ruling, 2026-12-01),
  so each needs an answer before step 4 gives any of them an effect.
