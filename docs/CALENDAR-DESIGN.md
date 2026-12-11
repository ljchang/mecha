# The calendar tab

*2026-12-11. A calendar view for the web app: the owner's real events from
every account, with the dated things only mecha knows drawn beside them.*

> **Status: ruled 2026-12-11, nothing built.** §6 records the six rulings.
> §2 was read against the tree at `mecha` 59eb67c0b.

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

- **The read is built, for the model only.** `calendar_list_events`
  (`mecha-mail`, `unified.rs`) merges every account's events in time order
  through `events_one` and `finish_events`: recurring events arrive expanded,
  times are rendered in the configured zone, and an all-day event stays a
  bare date. A `CalendarEvent` carries id, calendar, title, description,
  start, end, location, status, attendees, organizer, the all-day flag and a
  link to the provider's page.
- **No route and no verb reach it.** `serve` has `/api/mail/calendars`
  (`serve::mail::calendars`), which runs `mecha mail calendars --json`
  through `self_text`. There is no `mecha mail events` and no
  `/api/mail/events`.
- **The writes are built, for the model only.** `calendar_hold` is a private
  write made directly; `calendar_create_event`, `calendar_update_event` and
  `calendar_delete_event` notify attendees and stage in the outbox when
  routed there. The outbox pane already edits a staged event as fields, with
  a calendar picker (`Outbox.svelte`).
- **The other dated things each have a route.** Tasks with `due_at`
  (`/api/tasks`), jobs with a schedule (`/api/jobs`), staged events
  (`/api/outbox`), and the triage verdict's grounded deadline
  (`mail_triage.rs`).
- **One grid exists, and it is not this one.** `PersonaWeek.svelte` draws a
  persona's week on a 4am-to-4am day. There is no month grid and no day grid
  in this repository.
- **The undo window exists.** `keymap.js` holds a primary action for
  `HOLD_MS` before it reaches the server, and `z` takes it back.

## 3. The page

### 3.1 Views

One component over one fetched window, switched by `d`, `w`, `m`; `t` is
today, and the arrow keys page.

| View | Shows | Default on |
|---|---|---|
| Week | Seven time columns; all-day events in a strip above | a wide screen |
| Day | One column, with the event detail beside it | a phone, and a click on a month day |
| Month | Each day's first titles and a count of the rest; dots on a phone | never |

The split between wide and narrow follows `MailDesk` and `Mail`: one route,
two layouts.

### 3.2 Layers

A row of toggles, remembered in the browser between visits.

| Layer | Source | Drawn as |
|---|---|---|
| One per account calendar | `/api/calendar/events` | a block |
| Due tasks | `/api/tasks`, `due_at` | a chip in the all-day strip: a date, no time |
| Scheduled jobs | `/api/jobs` | a thin marker: a time, no length |
| Pending | the outbox's staged events; triage's dated threads | a ghost block |

A layer whose feature is off is not offered (`isShown`). A layer that could
not be read says so on its toggle and draws nothing, which is different from
a layer that is empty.

**A ghost is not an event.** A staged invitation links to its outbox card,
where it is released. A dated thread links to the thread and offers the hold
the `s` key already makes. Neither is draggable.

### 3.3 The event detail

Opening an event shows what the provider holds (time, place, people, the
description as text, the provider link) and, below it, what mecha holds:
recent threads with those people, open commitments to them, and a **Prep**
button that starts the existing `meeting-prep` job for this one event.

The description is written by whoever sent the invitation. The page shows it
to the owner as text and never as markup. Prep is the only control that
hands it to a model, and that run goes through the jobs path, which records
the taint it starts with.

### 3.4 Edits

The owner's own edits go directly to the provider, held for `HOLD_MS` first.

| Act | Reaches | Before it goes |
|---|---|---|
| Create with no guests | the provider, as a hold | the undo window |
| Create with guests | the outbox, as today | the owner releases the card |
| Move, resize, retitle | the provider | the undo window |
| Delete | the provider | the undo window |

Where a change will notify people, the held action says how many
("3 people will be told") for the length of the window. After the window the
change is made and the notices are sent; undo is a second edit, not a
recall.

**A model's edit still stages.** The rule is about who acts: the owner's
click on the owner's page is the approval an outbox card would ask for.
These routes are the owner's door only, and no tool reaches them.

**An edit to a recurring event asks how far it reaches**: *only this one*,
or *this and all following*. The question is asked before the undo window
starts, and the held action names the choice.

- **Only this one** changes the occurrence by its own id, which both
  providers keep as an exception to the series.
- **This and all following** has no single call. Google's guide gives two:
  end the original series before this occurrence (an `UNTIL` on its rule),
  then create a new series that starts at this occurrence with the change.
  Microsoft Graph's shape is expected to be the same (end the master's
  recurrence range, create a new series) and **has not been checked against
  its documentation**; step 4 checks it before building.
- **Deleting** asks the same question. *This and all following* is the first
  call alone.

Three things follow from the two-call shape:

- **The read must carry the series.** `CalendarEvent` gains a `series_id`
  (Google's `recurringEventId`, Graph's `seriesMasterId`), and the edit reads
  the master's rule before changing it. An occurrence with no `series_id` is
  never offered the second choice.
- **A failure between the calls is reported as what it is.** If the series
  was ended and the new one was not made, the page says the following
  occurrences are gone and offers to make them again from the rule it read.
  It does not report the edit as failed and leave the owner to find the
  gap.
- **The new series is a new event.** One-off changes the owner or a guest
  made to later occurrences of the old series are not carried over, and
  guests are told of an ending and of a new invitation. The held action says
  both when the event has guests.

*All events in the series* is not offered: it was not asked for, and on the
first occurrence *this and all following* is the same thing.

**A calendar the account cannot write is read-only on the page**, by the
same `can_edit` the outbox's picker reads.

## 4. The read path and the cache

**A verb and a route.** `mecha mail events --from --to --json` over the
function `calendar_list_events` already calls, and `GET /api/calendar/events`
over that, with `PATCH`, `DELETE` and `POST` beside it. Each account answers
or carries an `error`, as `calendar_list` does.

**The cache lives in `serve`'s memory.** Event titles are private, and a
cache on disk is one more store to guard and to forget. A restart costs one
slow load. `mecha-mail`'s clients stay as they are: `google/calendar.rs`
says it keeps no local cache on purpose, and that still holds, because the
cache is the page's and a model's `calendar_list_events` never reads it.

- **Stored by month, per account calendar.** Week and day are slices of it,
  and the months either side are fetched ahead so paging does not wait.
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
  and each layer asks its own feature. `ARCHITECTURE.md` §Features → *Adding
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

The owner also said caching would probably be needed for the page to feel
right; §4 is the answer proposed, and it is not yet ruled.

## 7. Build order

1. **Read.** The `events` verb, the route, the cache, and the week view with
   account layers. Deployable alone.
2. **Day and month**, and the event detail without Prep.
3. **Layers**: due tasks, scheduled jobs, pending.
4. **Edits**: create, move, delete, with the undo window and the notice
   count; then the recurring choice, after Graph's side of it is checked.
5. **Prep** from the event detail.

## 8. Open

- Whether the cache in §4 is the one wanted, and how often it refreshes.
- Where the tab sits in the nav, and whether Home gets a "today" card from
  the same route.
- Whether the day starts at midnight or at an hour the owner sets, and which
  day starts the week.
- Whether a declined or cancelled event is drawn faint or left out.
