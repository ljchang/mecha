---
title: Mail and calendar
sidebar_position: 2
description: mecha-mail — every Gmail and Outlook account behind one provider-neutral MCP surface, where the model names an account and never a provider, plus the triage queue over it.
---

# Mail and calendar

`mecha-mail` is a third crate: a **library plus four thin MCP binaries**.

The library holds Gmail and Google Calendar v3, Outlook mail and calendar over
Microsoft Graph, both OAuth flows, and the token lifecycle. It is what a GUI
would depend on directly.

| Binary | Serves |
|---|---|
| `mecha-google` | one Google account, its own credential store |
| `mecha-outlook` | one Microsoft account, its own credential store |
| **`mecha-mail`** | **every account in `~/.mecha/mail/` behind one provider-neutral surface** |
| `mecha-docs` | Google Docs — see [Documents](/docs/features/tools/documents) |

`mecha-mail` is the one deployments should wire. Behind it, no mecha-core or
mecha-cli code knows that Google or Microsoft exists — and neither does the
model.

**Mail needs its `[features]` switch as well as the entry below** — an absent
switch is off, and with it off the server is not started and the `mecha mail`
verbs refuse. `mecha features enable mail` writes the switch (or say yes when
`mecha setup` offers it) and, where no `[[mcp]]` entry runs `mecha-mail` or is
called `mail`, writes the one below: the program by its absolute path, its
results untrusted, and its sends in an `[outbox]` when you have none. An
entry or an `[outbox]` you wrote is only named for what it lacks, never
edited — with one exception: an entry running a `mecha-mail` from another
build has its `command` pointed at the matching build, and nothing else in it
changes. It writes no `[outbox]` where a `[[rule]]` of yours names one of
those sends, saying which. It builds the servers too, from the same source as
your `mecha`, passing over a copy on your `PATH` from another build; [signing
in](#signing-in) stays yours, and `mecha setup` runs the sign-in on its yes.

```toml
[[mcp]]
name = "mail"
command = "~/.cargo/bin/mecha-mail"
# No zone here: mecha hands every server [agent] timezone as MECHA_TZ.

[mcp.capabilities]
untrusted_input = true

[outbox]
tools = [
  "mail__mail_send",
  "mail__mail_reply",
  "mail__mail_forward",
  "mail__calendar_create_event",
  "mail__calendar_update_event",
  "mail__calendar_delete_event",
]
```

## The model names an account, never a provider

`accounts.toml` in `~/.mecha/mail/` maps short names to providers:

```toml
default = "campus"
# default_mail = "campus"      # optional: where new mail goes from
# default_calendar = "personal"   # optional: where new events go

[[account]]
name = "personal"
provider = "google"
# grant_lifetime_days = 7         # optional: see below

[[account]]
name = "campus"
provider = "outlook"
```

`default_mail` and `default_calendar` override `default` for one surface each,
because where your mail goes out from and which calendar your life is on are
separate decisions. Either one left out falls back to `default`.

`grant_lifetime_days` declares how long this account's sign-in lasts when it
is known to expire on a schedule — a Google OAuth client left in *Testing*
status issues refresh tokens that die after 7 days. `mecha doctor` uses it to
warn you before the grant expires instead of after. mecha never guesses it;
leave it out and nothing warns.

Set `$MECHA_MAIL_DIR` to keep the registry somewhere other than
`~/.mecha/mail/`.

```bash
mecha-mail auth campus --provider outlook --tenant <tenant-id>
mecha-mail auth personal  --provider google
mecha-mail import personal --provider google    # copy a mecha-google / mecha-outlook login in
mecha-mail accounts                              # names, providers, addresses, the default
mecha-mail default campus                     # set the standing default
mecha-mail default personal --calendar           # …or one surface's (--mail / --calendar)
mecha-mail serve                                 # the MCP server (also the no-subcommand default)
```

`auth` takes the OAuth client configuration where it needs it: `--client-id`
(the Google Desktop app id or the Entra application id, also read from
`GMAIL_CLIENT_ID` / `OUTLOOK_CLIENT_ID`), `--client-secret` for Google's
desktop pseudo-secret, `--tenant` for the Entra directory, and `--port` for the
Google loopback redirect. **A second mailbox on the same app registration needs
none of them**: with no `--client-id`, the client configuration is taken from
this account's own stored login, or failing that from a configured sibling of
the same provider. Adding your second Gmail account is one command with two
arguments.

Credentials live at `~/.mecha/mail/<name>/oauth.json`, one store per account.
Names are lowercase letters, digits, `-` and `_`; duplicates and a default
(general or per-surface) that names no configured account are refused at load.

**The account names are baked into every tool schema as an enum at startup.**
`accounts.toml` is read once, and every tool's `account` property is emitted as
`{"type": "string", "enum": ["campus", "personal"]}`, plus a sentence naming
the default where one exists. The model picks from real names instead of
guessing at them, and the schemas are built once rather than per request.

A configured account whose credentials will not load **fails startup** with the
command that fixes it, rather than being quietly skipped:

```
account `campus`: run `mecha-mail auth campus --provider outlook`
```

## Resolution: the rule that shapes the surface

Sixteen tools — `mail_search`, `mail_recent`, `mail_get_thread`,
`mail_attachment_get`, `mail_message_pdf`, `mail_send`,
`mail_reply`, `mail_forward`, `mail_triage`, `calendar_list`, `calendar_list_events`, `calendar_freebusy`,
`calendar_create_event`, `calendar_hold`, `calendar_update_event`,
`calendar_delete_event` — and three resolution modes.

`calendar_hold` is the one write that is not a send. It blocks time on your
own primary calendar, invites nobody, and marks the event private, so someone
you share the calendar with at a *reader* level sees "busy" and not the
title. Private is not secret: a person who can make changes to your calendar,
or an Outlook delegate you allowed to see private items, sees the details. It has no
`attendees` or `calendar_id` field, and the server ignores both if a model
sends them anyway. Because it reaches nobody it does not need the outbox:
leave it out of `[outbox] tools` and allow it by rule, and a reminder or a
focus block lands without a draft to release. To invite anyone, the model
uses `calendar_create_event`, which still stages.

```toml
[[rule]]
tool = "mail__calendar_hold"
decision = "allow"
# An `allow` must carry an example; the call has no command to match, so
# any plain word proves the rule loads.
match = ["hold"]
```

`calendar_freebusy` is the scheduling one: busy intervals merged across every
account, with no event details in them. "When am I free on Thursday?" is
answered from it; `calendar_list_events` is for when the events themselves
matter.

Both take a window as RFC 3339 timestamps **or** as `now`, `today`,
`tomorrow`, `yesterday`, `+3d`, `-1d` — and the model is told to prefer those.
The server resolves them against its own clock in your `[agent] timezone`, so
a model that was told the wrong date still gets today's calendar;
`time_min: today` with `time_max: today` is the whole of today. Every answer
states the window it covered and the clock it was resolved against, so a
wrong premise is contradicted by the result rather than confirmed by it.
With no `[agent] timezone` the relative terms are refused by name instead of
resolved against the machine's clock, which on a server is usually UTC and
would be the wrong day every evening. `this week` is not accepted: whether a
week starts on Sunday or Monday is a convention the server cannot know.

### Reads fan out

No `account` on a search, a recents listing, a calendar list, or a calendar
window means **every mailbox**, queried concurrently and merged. Mail rows are
sorted newest first; calendar events are sorted by start time. Every row carries
the account it came from:

```json
[
  {"account": "campus", "thread_id": "AAQk...", "message_id": "AAMk...",
   "from": "Priya Nair <priya@example.edu>", "subject": "Retreat agenda",
   "date": "2026-08-04T09:12:00Z", "snippet": "…", "unread": true,
   "has_attachments": false}
]
```

That tagging is what makes the next rule workable: the model always already has
the account by the time it needs to name one.

### Item operations: threads are found, events are named

Thread and event ids are **account-scoped**, and the two are handled
differently.

**A thread is looked up.** `mail_get_thread`, `mail_reply` and `mail_triage`
with no `account` ask every account for the thread and act in the one that
holds it — a reply goes out from the mailbox the thread arrived in, so naming
it only repeats what the id already says. A thread found in no account, or in
more than one, is refused with every account's answer.

**An event must be named.** `calendar_update_event`, `calendar_delete_event`,
and `calendar_list_events` with a `calendar_id` other than `primary` require
`account` when more than one is configured, and say where to find it:

```
several accounts are configured (campus, personal) and this id is
account-scoped — pass `account` (every search and list row carries it)
```

A single-account install never needs to name anything: with one account, every
mode resolves to it.

### Creates use the default, or ask

`mail_send` falls back to `default_mail`, and `calendar_create_event` and
`calendar_hold` to `default_calendar`; either falls back to `default`. With
several accounts and no default, the error says to **ask the user**:

```
several accounts are configured (campus, personal) and no default is set —
ask the user which account to use, then pass it as `account`.
(They can set a standing default with `mecha-mail default <name>`, or one for
this surface alone with `mecha-mail default <name> --mail`.)
```

(`--calendar` in place of `--mail` for a calendar create.)

The wording is deliberate and there is a test pinning it. "Ask the user" rather
than "use your best judgment": the second phrasing was measured to make models
invent an answer instead of stopping. The same finding shaped `ask_user`'s
decline wording elsewhere in mecha.

### A failed account never sinks a fan-out

Failures are collected separately from successes. If at least one account
answered, the results are returned with the failures appended as a note:

```
note — some accounts could not be read:
account `personal`: request timed out
```

The call reports an error **only when every account failed**. One expired
refresh token does not cost you the other mailbox.

## Commands with no model in them

`mecha-mail` also serves the scheduling pipeline directly, as data, on a timer:

```bash
mecha-mail freebusy --days 60 --json     # merged busy intervals across every account
mecha-mail bookings --dry-run            # what drained bookings would become events
mecha-mail polls --dry-run               # what meeting polls are owed
mecha-mail events --from … --to …        # every calendar's events in a window, as JSON
```

**`freebusy` deliberately inverts the rule above: it fails when *any* account
is unreadable.** The MCP surface answers a person who can see the note about
which mailbox was skipped; this one feeds a public booking page. A mailbox that
could not be read is not a mailbox with free time, and a slot list built from a
partial answer offers strangers hours the user does not have. The one
exception is a login that has been **revoked**: no retry will ever fix it, and
you have already been told (`mecha doctor`, exit code 77), so its calendar is
skipped with a loud warning rather than halting your booking page for days. If
every login is revoked, it fails. `--from`/`--to` name an explicit window
instead of `--days`, and `--account` narrows to one.

**`bookings` is the inbound sibling**: it turns drained booking records into
calendar events, deterministically, with no model anywhere. It is idempotent
against `~/.mecha/mail/bookings.jsonl` — a record already ledgered is skipped,
so re-running after a partial failure picks up exactly where it stopped — and
each event is re-verified against live free/busy before it is created, because
the slot was sold from a cache and home holds the fresher truth. A collision is
parked loudly for a human rather than double-booked. `--account` names the
calendar that receives the events, defaulting to the default account; an absent
request store is "nothing drained yet" rather than an error, because this runs
on a timer that must not cry wolf.

**`events` is what the web app's calendar reads.** One row per account, one
entry per calendar, each event with a UTC instant for its start and end (or a
bare date when it is all-day). Unlike `freebusy`, a partial answer is an
answer: an account or a calendar that could not be read is in the output with
its `error`, because a page can show "could not read" where a booking page
could only publish wrong free time. It fails only when every account does.
`--from` and `--to` are RFC 3339 instants.

**`polls` does the mail-and-calendar half of a meeting poll**: it mails each
person their own link, sends the one nudge the sweep queued, and creates the
event for a clean winner from your account with everyone invited. It decides
nothing — that is `factory-publish polls sweep`, on the same timer — and it is
idempotent against `~/.mecha/mail/polls.jsonl`. `--account` names the account
to send and book from when a poll names none.

## The plain inbox, and writing a letter yourself

The triage queue answers *what needs me*. It is deliberately not an inbox —
it holds what the classifier decided you should look at, in the order it
thinks you should look. Sometimes the question is just *what arrived*:

```bash
mecha mail recent                 # newest first, every account, merged
mecha mail recent --account work  # or one
```

That reads through the same `mail_recent` tool the model uses, so there is
one definition of "recent" and no second query to keep correct. On the
[web surface](/docs/features/interfaces/web) it is the **Inbox** tab beside the queue.

Writing a new letter goes the one way mail leaves this system:

```bash
mecha mail compose --to someone@example.edu \
                   --subject "Thursday" --body "Does 2pm still work?"
```

Add `--attach <path>` (repeat it for more) to send files with it, and on the
web the **New email** form has an **Attach files** button. Either way the
files are copied into the outbox when the draft is staged, so what you
review is what leaves: the draft lists each file by name and size. A model
drafting a send or a reply can attach files from its chat's folder the same
way, and they go only when you release the draft.

A draft already waiting in the outbox can gain a file too, or lose one: the
**Attach files** button on the draft in **Mail → Drafts**, or
`mecha outbox attach <id> --attach <path>` (`--remove <name>` takes one
off). The draft's words are not touched. This works for a new email and a
reply; a forward carries only what its message already held.

**It stages into the [outbox](/docs/features/security/outbox); it does not send.** No model runs
and no MCP server starts — the draft is your own words, staged verbatim
under whatever tool name `[outbox] tools` routes sends to, so
`mecha outbox send` releases it exactly as it releases one the model wrote.
If `mail_send` is not routed there, composing **refuses** rather than
staging a draft that no release path knows how to execute.

The point is not ceremony. It is that one queue holds everything outbound
regardless of who wrote it, so there is a single place to look before
anything leaves.

## Attachments

A thread read lists each message's files, numbered across the whole thread:

```text
Attachments (fetch one by its number with mail_attachment_get, or forward it with mail_forward):
  [4] Quotation_2025-07-11.pdf · application/pdf · 86 KB
```

`mail_attachment_get` with the thread and that number fetches the file. It
lands as a new file in the chat's own folder, under `attachments/`. In the web
chat, a **Download** link appears on the call's row. The model gets the path,
size and type, never the bytes. To read what a PDF says, it opens the file
with `document_read`, which marks the text as outside content.

- **mecha writes the file, not the mail server.** The server hands the file
  back over MCP, and mecha saves it inside the chat's folder. It never
  overwrites anything: a second file with the same name gets a numbered
  sibling. Only mecha's own mail server can have a file saved this way. Any
  other server's files are still left out.
- **The name is the sender's, tamed.** Characters outside letters, digits,
  `.`, `_` and `-` become `_`, and a leading dot is dropped, so an attachment
  named `../../.bashrc` lands as `attachments/bashrc`.
- **25 MB at most**, Gmail's own limit on what a message carries. A larger
  file is marked *too large to fetch here* in the listing.
- **Not everything attached is a file.** Logos and pictures the message body
  shows inline are left out. An attached email is fetched as a `.eml` file.
  A OneDrive or SharePoint link is listed but cannot be fetched, because there
  is no file in the message.
- **It counts as a read.** Like a generated picture, it changes nothing in
  your mailbox and only adds a new file to the chat's folder. So it works in a
  read-only chat, and it never goes through the outbox. Its capabilities are
  the same as reading the thread.

On an Outlook account, the attachment list costs one more request per message
that has attachments, and a failed list is noted beside the thread. Gmail's
come with the thread itself.

### Looking at a message's files yourself

In the web app's Mail tab, each message of a thread shows what it carries
under its body:

- **Its pictures are shown.** The pictures the body shows inline, and any
  picture attached, appear as thumbnails; click one to see it full size.
  mecha reads them from your own mailbox, so the sender learns nothing. A
  picture that lives on the web is still never fetched by the reader.
- **Its attachments open.** A PDF, a picture or a text file opens in the
  page's viewer, with a Download link beside it. Any other kind downloads.
  A link to a OneDrive or SharePoint file is named and cannot be opened.
- Only PNG, JPEG, GIF and WebP are shown as pictures. An SVG is a download.
- At most twelve pictures are drawn under one message; the rest are counted.
- Thumbnails load two at a time, so a long thread fills in over a few
  seconds rather than all at once.
- If the page says the mail program is missing or older than the server,
  run the command it names (`cargo install --path mecha-mail`) and open the
  thread again.

This is you looking at your own mail: the web server asks the mail program
directly (`mecha-mail files` and `mecha-mail file`), and no model, tool or
chat is involved. Nothing is saved to a chat's folder.

### Saving an email as a PDF

A receipt or confirmation often arrives as the email itself, with no file
attached. `mail_message_pdf` saves one message as a PDF in the same folder,
the way printing it would: From, To, Date and Subject, then the body as laid
out. The saved path can then go on a reply (`mail_send` and `mail_reply` take
it under `attachments`). Five things to know:

- **It needs Google Chrome or Chromium on the machine.** mecha finds one and
  never installs one; with none, the tool says so. To name one outright, set
  `MECHA_PDF_BROWSER` in the mail server's `env` in `config.toml`
  (`env = { MECHA_PDF_BROWSER = "/path/to/chrome" }`); a shell export does
  not reach the server. A mail server run with `sandbox = true` cannot start
  a browser, and the tool refuses.
- **Making the PDF fetches the message's pictures, and the sender can see
  that.** A logo or a receipt image is fetched over https from the address
  the sender wrote, as it is when you open the message with pictures on. The
  sender learns it was opened, when, and from what network address. mecha
  fetches each picture itself and checks every step, redirects included: a
  name that leads to this machine or its network is not asked. The browser
  that prints the page has no network at all, no script runs and no cookie
  is sent. `[security] blocked_domains` and `allowed_domains` hold for
  these fetches as they do for `http_fetch`. With `block_sends_after_private` on, the tool is refused once
  private data is in the chat, as any sender is.
- **A picture attached inside the message is shown too.** mecha reads it
  from your mailbox, so the sender learns nothing from it. It is held to the
  same kinds (PNG, JPEG, GIF, WebP) and sizes as a fetched picture; one that
  is not read leaves its caption, and the tool's answer says how many are in.
- **In a thread of several messages, the tool asks which.** Pass the message
  id the thread read shows.
- **It is not only a read.** The file is saved the way an attachment is,
  and nothing in your mailbox changes, but fetching pictures reaches the
  sender. mecha counts the tool as a sender with a fixed destination, the
  class `web_open` has.

## Forwarding

`mail_forward` sends one message on, as it came, with the files it carries,
and a covering note of yours on top. It is a send, so it is in `[outbox]
tools`, and every forward waits in the outbox for you: who it goes to, the
note, the message it forwards and each file by name.

The model names the files the way the thread listing shows them: number and
name, such as `{"number": 4, "name": "Quotation_2025-07-11.pdf"}`.

- **Only what the mail already held can go.** A forward carries files from the
  message it forwards and nothing else. A forward has no path argument, so
  nothing from the chat's folder or the rest of the machine rides along with
  one (a new email or a reply can carry such files; see composing above).
- **The files must come from one message, and that message is forwarded.** A
  forward with no files names its message with `message_id` instead.
- **A name that no longer matches its number stops the send.** Each number is
  checked against the name you approved when the outbox releases the forward,
  so a thread that grew in between cannot swap the file.
- **Outlook forwards natively.** Graph makes a forward draft that holds the
  original's files. The ones you did not choose are deleted, and the draft's
  recipients and files are read back before it is sent. A draft that does not
  match is deleted, not sent. Pictures the original's body shows inline travel with
  the body, as they do in Outlook's own forward.
- **Gmail has no forward,** so mecha builds the message: your note, the usual
  *Forwarded message* header, the original's text, and the files, fetched by
  number. They may total 25 MB at most. The sent copy is filed in your thread.
  Pictures the original's body shows inline are not carried.
- **A link is not a file.** A OneDrive or SharePoint link cannot be forwarded
  as an attachment.

`mecha mail forward` and the web mail page's forward use it when it is routed
through the outbox. Without that route they retell the thread through
`mail_send`, without its files, and mecha warns on every start that
`mail_forward` can send and is not routed.

## Capability labeling: reads are untrusted sources, not send sinks

This is the part worth not re-litigating.

**Reads carry `readOnlyHint` and deliberately not `openWorldHint`.** A search
query travels only to googleapis.com or graph.microsoft.com — hosts that already
custody the mailbox. There is no payload channel to a third party. That is
precisely the difference from `http_fetch`, whose query string can reach any
host in the world, and it is why the read tools are not
[trifecta](/docs/features/security) sinks.

**But mail bodies are other people's words.** Reading mail must arm the
interlock, so config forces `untrusted_input = true` on the server — the same
treatment the knowledge graph gets. That override only ever *widens*: config can
distrust a server further than its own annotations, never less.

**Sends and calendar writes that can reach someone do reach third parties** —
recipients, invitees — so they carry `openWorldHint`, and
`calendar_update_event` / `calendar_delete_event` add `destructiveHint`. Those
names go in `[outbox] tools`, so they **stage rather than deliver**. See [the
outbox](/docs/features/security/outbox).

**A fourth quadrant is the private write: `calendar_hold`.** It reaches nobody.
It goes on your own primary calendar, invites no one, and is marked private.
So it says `openWorldHint: false` outright, stays out of `[outbox] tools`, and
sits with the approver, where an `allow` rule lets it run unasked. The same
quadrant holds the documents surface's create verbs. The guard is a test
that inspects every such tool's schema against an allowlist of content
fields, because nothing else reviews a call that doesn't stage.

**And there is one more quadrant, which is neither.** `mail_triage` — archive,
mark read or unread, report spam, trash — mutates your own mailbox and reaches
nobody. It carries `destructiveHint` alone:

- Not `openWorldHint`, so it must never appear in `[outbox] tools`. Staging it
  would make triage circular — you would review a queue in order to fill
  another queue.
- Not `readOnlyHint`, or an unattended run under
  `permission_mode = "read-only"` could empty your inbox at seven in the
  morning.

The shared surface test takes a third slice that asserts exactly that pair of
negatives, so neither mistake can ship quietly. [Documents](/docs/features/tools/documents)
land `docs_trash` in the same quadrant, from the other direction.

A shared test runs against each provider's tool list and asserts all of it:
every read is `readOnlyHint` and is *not* `openWorldHint` ("reaches only the
provider that already custodies this data — not a send sink"), every write is
`openWorldHint` and is *not* `readOnlyHint`, and every tool has an object schema
and a description worth reading. A new provider cannot ship a mislabelled
surface. Unification did not weaken this: the same annotations ride on the
unified tools, and one send name in the outbox list now covers every account it
could send from.

## Triage: the queue over the mailbox

`mail_triage` is the verb. `mecha mail` is the surface you actually use, and it
exists because an inbox is not a thing you read once — it is a queue you work.

```bash
mecha mail classify --account campus   # read recent mail, decide what each thread is
mecha mail list                           # what needs you, newest first
mecha mail list --aged                    # day two: what you meant to answer
mecha mail show <thread_id>               # read one, in full
mecha mail reply <thread_id>              # draft an answer — stages, never sends
mecha mail task <thread_id>               # track it on the graph's board
mecha mail correct <thread_id> --bucket respond   # the classifier got it wrong
mecha mail dismiss <thread_id>            # drop it from the queue without acting
```

`mecha mail task` saves a name such as
`Mail from parts@example.com on 2026-12-18 (review)`. The date is when
the mail arrived. The deadline goes in the separate due date field.
mecha leaves out any part it cannot verify. The board shows the summary
or subject above the saved name so you can recognise the thread. Only the
saved name goes into the run's opening instructions. Use `--name` to
write that name yourself.

Threads are named by an **eight-character handle** — the *last* eight characters
of the id, and any unique suffix is accepted wherever a thread id is. A suffix
rather than a prefix because Outlook conversation ids share a 57-character
common prefix: in a real 68-thread store every prefix handle collapsed to the
same eight characters and identified nothing. Ambiguity is an error rather than
a guess, because acting on the wrong thread is silent and, for `mail_triage`,
irreversible.

`classify` writes one typed verdict per thread to `~/.mecha/mail-triage/`: a
bucket (`respond` / `notify` / `ignore`), an urgency, a proposed action, tags
from a closed vocabulary, a deadline if the thread implies one, and the kind of
standard request it is if it recognises one. On a fifty-thread sample of real
academic mail, twenty-eight were archivable and twenty-two needed attention.

**A deadline must come with the words it was taken from.** The classifier
copies the phrase from the message that sets the date, and the date is kept
only if that phrase is actually in the subject or body it was shown — and is
long enough to be a date and short enough not to smuggle anything after it.
Otherwise the date is dropped, the verdict otherwise stands, and the reason is
kept. `mecha mail list` and `mecha mail show` show a dropped date with why,
and `mecha mail task` says the classifier's date *was dropped* rather than
that it found none — two different situations, because a dropped date is one
you may want to type in with `--due`. A wrong date makes a task due when
nothing is; a missing one costs you one look at the thread.

### The prefilter: half the mailbox never reaches a model

`prefilter` disposes of a thread **from its envelope alone, ahead of the
classifier**: a `List-Unsubscribe` header, or a sender address or display name
that reads as a system. Measured on a year of real mail with exactly the shipped
marker list, the two rules match a little under half of all threads, and five of
the threads they caught had ever received a reply — about one in a thousand.

`List-Unsubscribe` alone is not enough, and that is the finding underneath the
rule: it catches marketing, which is obliged to offer an unsubscribe, and misses
every institutional and transactional sender, which is not. If you are tuning
this, a sender-address rule is worth more than a better prompt.

Three properties keep it safe rather than merely cheap, each with a test named
on it:

- **It only ever produces `ignore`.** A deterministic rule may say "nothing
  here" and may never say "this needs a reply" — the cases it would have to get
  right to do that are exactly the ones that need judgement.
- **It reads the envelope and never the body**, so it is not a second place a
  stranger's prose gets interpreted outside the classifier's quarantine. Markers
  written into a subject line do not fire it.
- **The sender list is portable rather than maximal.** An exploratory pass
  scored five points higher by matching one institution's own systems, and a
  shipped default tuned to one mailbox quietly underperforms in every other.

A pre-filtered thread still gets a verdict and a one-line summary, because it
still appears in `mecha mail list` and a list you cannot recognise a thread in
is not a list.

**The store is an index, not a copy of your mailbox.** It holds ids, envelope
metadata and the verdict. Bodies are fetched on demand and never written there,
so the retention question stays with your provider and there is no second place
for mail to leak from.

### The classifier never talks to a run that has tools

This is the whole design, and it is the [front door's](/docs/features/public-surface/frontdoor)
shape applied one directory over:

> **The privileged run sees the extraction, never the prose.**

Reading mail arms `untrusted_input`. A loop that reads fifty threads into one
conversation therefore arms the interlock for all fifty, and every draft it
stages comes out tainted — correct, and useless, because a warning that fires on
everything has stopped being a warning.

So the prose goes to a classifier issued **no tools, no history, no system
prompt and no shared cache prefix**. It is a fresh one-shot call per thread, and
only its typed output travels. What a run with tools is given is the verdict and
the sender's address; what stays behind is the subject, the sender's chosen
display name, the classifier's reasoning, and its one-line summary. That last
one is the tempting one to pass — it is short, and it is exactly what a summary
line wants — but it is model prose derived from prose a stranger wrote, and
paraphrasing an injection does not remove it. A run that genuinely needs to know
what a thread says calls `mail_get_thread` and takes the taint honestly.

`mecha mail show` prints the prose, deliberately. A person reading their own
mail in a terminal is the safe context: you cannot be prompt-injected into
mailing your own calendar somewhere. `mecha mail list --json` serves the typed
view instead, because a script has no human's excuse.

### Snippet first, body only where it matters

A preview settles the newsletters. The full message is read only when the
verdict is `respond` or names a request kind — the cases where the answer
changes what happens next. Roughly a quarter of threads escalate.

It is deliberately **not** triggered by how short the snippet looks. A provider
caps its preview at a couple of hundred characters, so nearly every real email
appears truncated, and escalating on that would escalate everything.

### Working the queue: what you can do to a thread

Every verb is a separate command rather than `mecha mail act --action <x>`, on
the same reasoning that made `mail_triage`'s actions a closed enum: a free-form
label argument would put `spam` inside a verb that reads as harmless.

| Command | What it does | Where it lands |
|---|---|---|
| `reply` | a model reads the thread and composes an answer | **staged in the [outbox](/docs/features/security/outbox)** |
| `forward --to <addrs>` | passes it on with a covering line | **staged in the outbox** |
| `schedule` | turns it into a calendar event | **your calendar, directly** — a private hold that invites nobody; **staged in the outbox** only when your note names people to invite |
| `archive` | out of the inbox — reversible, nobody notified | the mailbox |
| `trash` | to the provider's Trash — recoverable there, nobody notified; ⌫ on the desk | the mailbox: **the whole conversation**, your own sent replies and drafts in it included, unlike `archive` and `spam`, which touch only the inbox |
| `spam` | trains the provider's filter | the mailbox |
| `task` | tracks it on the knowledge graph's board | the graph |
| `reply-after` | keeps a reply open while you or mecha do the work | the board and Mail |
| `needs-info --missing <what>` | parks it until somebody answers | the store |
| `dismiss` | drops it from the queue without acting | the store |

### When work comes first

Choose **Reply after…** on a classified, parked or drafted thread.
On the desk it's beside **Reply**. You can also press `w`.
Ignored, dismissed and already acted-on threads do not offer it. Keep the suggested
line or write what you need to do first. Choose **Me**, **mecha** or
**Both**, add a date if you want one and save. **Reply owed** shows who
has the work, how long it has waited and any new message seen in a mail
sweep. Opening the thread clears **New message**. **Open task** takes you to the same board card even if you had
already made a task for the thread.

Choose **Start** on the card when you want mecha to work. Saving starts
nothing. Choose **Work done**, draft a reply in Mail or let the task
stage a reply.
The thread returns to **Needs you** as **Ready to reply**. A missed date
brings it back once as **Late**. Review the draft right on the thread.
The task stays open until you send.

**Send** on the reply closes the task. If you used another mail app,
choose **I replied elsewhere** to close both. **Drop task** closes the
task and puts the thread back in **Needs you**. Neither action sends
or discards a draft.

If Mail cannot read the link, choose **Drop reply** to release it. If
Mail cannot identify the task, it leaves the board unchanged.

### Plan work beside an email

Open a thread in **Mail** and choose **Plan this**. If mecha offers to
help, **Not now** clears the offer. You can still plan later.

You can see when mecha is reading the thread, looking in your mail
or writing the plan. Reloading the page keeps the same conversation.
**Stop** interrupts the current turn. Send a message to continue.

The preview appears under a warning. Look at
the whole address for each recipient, including anyone mecha suggests
asking for help. A sender can influence the plan.

Suppose someone asks for a paper and its data. The preview might show
**paper · mecha will look** and **data link · you**. Type “The other
study, the one about sound” beside it and choose **Send**. This sends
your words to the planning chat only. The
preview changes in place. Tap a **you** blank to fill it. A blank
marked with someone's answer depends on a message shown under
**People to ask**.

If mecha drafts a yes to a request you haven't accepted, check its
first question. Tap an answer to send those words in chat or type
your own. Nothing is selected for you. Check any dates and promises
in the preview before agreeing.

Use **Edit** to change the wording, addresses, requests or steps. Save
your changes. A later suggestion keeps a field you edited and tells
you if it tried to change it. Expand **Steps** to check who does what.

Drag the top edge to resize the plan. On a phone it fills the screen,
with the brief above the conversation. Choose **Thread** to go back.
Use **Open plan** on the same thread to pick up on another device.

**Start** approves the brief and runs the thread's open task, including
one from **Reply after…**. If necessary, it creates a task. You can also
start a brief you agreed to earlier. Fill a blank marked **you** or choose
**Start anyway** to leave it for review.

**Start sends the request under People to ask immediately.** Check the
address, wording and files first. You can ask one person per brief.
The row shows who you're waiting for and when the wait began. Their
answer wakes the task. Tap the status to open the run.

If the request failed before sending, choose **Start** again to replace
it. If delivery is uncertain, check Sent first. Choose **It was sent**
or **It wasn't sent** on the thread. Neither button sends mail. Without
a receipt mecha can't watch for the answer. Once you have it, choose
**Continue** and fill in the answer on the draft.

For a **Report**, mecha saves `report.md` in the task folder. Choose
**Open report** on the thread to read it. The task stays open if the run
stops early, leaves a blank, or fails to save new text. The file can be
up to 1 MiB. If the row says **No report was saved**, open the run to
see what happened.

For a **Decision**, review the choices in **Needs you**. The question
says **Your answer ends this job.** Your answer closes the task. Answering
a side question or dismissing the choice leaves the task open.

When the draft is ready, choose **Review**. Fill any remaining blanks.
If **Goes to** lists several people, mecha uses reply-all. The card names
any planned address the reply will miss and any file mecha found but
left off. Check each extra address before you send. Delivery completes
the task. Dropping the task stops the run. In either case, choose
**Plan this** to start new work on the same thread.

### Reviewing drafts

In the web app's **Mail** tab, **Reply** and **Forward** move you to the
next thread. You have a few seconds to choose **Undo**. When the draft is
ready, reopen the thread under **Drafted** to see its card. The **Drafts**
button in the inbox header opens every waiting draft, including forwards
written as new messages. Those have no thread to return to.

Check who will receive it and open any files on the card. You can **Edit** or
**Discard** the draft there. Nothing goes out until you press **Send**.
Send on the card is immediate, even at a desk.

Everything here that reaches a third party **stages rather than sends**: a
reply, a forward, and a `schedule` whose note names people to invite. A
`schedule` with no invitees reaches nobody. It makes a private hold on your
own calendar (`calendar_hold`), which needs the allow rule above to run
without asking. Without that rule the hold is refused, and the run is told to
fall back to a staged `calendar_create_event` with no invitees. That is
today's behaviour: an ordinary, visible event you release from the outbox,
not a private hold. The fallback is an instruction to the model, not a
mechanism. A run that doesn't follow it adds nothing and leaves the thread
alone.

`reply`, `forward` and `schedule` are the actions here that need an agent
rather than a tool call — a model has to read the thread and write prose — and
the run that does so reads the thread, which arms both interlock legs. So the
draft arrives in `/outbox` flagged tainted, which is correct: it was written
after reading a stranger's words. Drafting from the classifier's one-line
summary instead would produce *clean* drafts written from a paraphrase, which
is worse exactly where it matters.

`archive`, `trash` and `spam` reach nobody outside your own mailbox, so they are not
staged — staging them would make triage circular, reviewing a queue in order to
fill another queue. `spam` is separated from `archive` because it is the one
triage action with an effect outside your mailbox: it trains the provider's
filter.

`task` carries the **deadline the classifier already found**, which is the whole
point — a task somebody has to re-read the mail to schedule is a task they will
schedule later or never. Its `--project` must already exist on the graph and is
passed through untouched, never invented from a subject line: a project node
conjured out of an email is a board nobody can query.

`needs-info` is not `dismiss`. Dismissing says *I am not doing this*; parking
says *I have asked and cannot proceed yet*, and the thread stays your problem.

### Day two: the threads you meant to answer

```bash
mecha mail list --aged                    # respond threads old enough to have been answered
mecha mail list --aged --surface          # …and record that they were surfaced
```

A thread still unanswered after a day is overwhelmingly unlikely ever to be
answered, and by then the person has stopped looking at mail — so a queue that
only works as a *pull* surface is exactly why those threads die. `--aged` is the
list the morning [trigger](/docs/features/automation/triggers) reads.

Two decisions in it:

- **It keys on the bucket, never on silence.** Most unanswered mail correctly
  needed no reply, so only `respond` threads age into this list.
- **`--surface` is separate from reading the list on purpose.** A list command
  that mutates as a side effect of being run cannot be used to look, and looking
  is most of what anyone does with a queue. The briefing passes it; a person
  checking what day two would say does not.

The default age is 30 hours rather than 24 — a working day, so an email that
arrived in the evening is not nagged about at breakfast.

### Corrections: telling the classifier it was wrong

```bash
mecha mail correct <thread> --bucket respond --urgency today
mecha mail correct <thread> --deadline none      # `none` clears a field
```

**Field-level on purpose.** A misread bucket, a missed deadline and a wrong
request kind are different errors with different fixes, and a correction that
only says "this was wrong" teaches a learner noise.

The verdict is fixed **immediately**, so the list you read is right straight
away — and the before/after pair is kept on the record, because the mistake is
what a learner has to see. A learner shown only the right answer cannot tell
what to stop doing. A correction that agrees with the classifier records
nothing.

### Corrections become rules

```bash
mecha mail reflect          # corrections → triage-domain reflections
```

One tool-less, history-less model call per unmined correction — the same shape
as the classifier it is reasoning about — and it is idempotent, each correction
keyed into its own ledger so a nightly pass never re-argues one.

**Most corrections produce nothing, deliberately.** The frame asks for a rule
about a *kind* of mail and says outright that declining is the common case: a
wrong rule rides in every future classification, and a missing one costs a
single verdict.

Those reflections feed the `triage` [learning domain](/docs/features/learning#the-triage-domain),
whose rules ride only in the classifier's own pass and never in a run that has
tools. That distinction is what makes learning from mail possible at all — see
the learning page for the provenance argument, which is the subtlest thing in
either subsystem.

### Bulk reading is an operator verb, never a tool

```bash
mecha-mail corpus --since 2026-07-01 --account campus
```

`corpus` downloads a span of mail for analysis into
`~/.mecha/mail-corpus/<account>.jsonl`, walking **all** folders including Sent
so a reply can be joined back to the thread that prompted it. It is what `score`
and `eval` read.

**It is absent from the MCP surface on purpose.** The model has no business
reading a year of mail, and a corpus verb on the tool surface is one prompt away
from being asked to.

It also stores mail **unclassified**, which is the subtler half. Running a
corpus through the classifier projects the current tags onto it and confirms
them by construction, so a taxonomy derived that way measures the labels rather
than the mail. That is how the vocabulary was wrong for a month: the largest
single category of mail arriving was missing from the list entirely, because the
most routine thing that arrives is the thing that does not come to mind.

The analysis that produced those decisions is **gitignored**. One mailbox's
figures are its owner's, so what the measurement decided is written down and
what it counted is not.

### The events log

Each thread mecha classifies, and each reply you release from the outbox,
is appended to `~/.mecha/mail-events/events.jsonl` with its time, so that
how long replies take can be measured later. A line holds ids, fixed words
and times, never a subject, an address or any text.

```bash
mecha mail events                 # counts: threads classified, replies released
```

**It prints counts and no rate.** A reply you send from another mail
client is not in the log, and neither is one made by a reply tool you have
not routed to the outbox, so a thread with no reply line was not seen
replying through mecha. That is not the same as unanswered. The measured
reply rate is `mecha mail score`, below.

### Measuring it: `score` and `eval`

Classification accuracy stops being a feeling. Two instruments, answering
different questions:

```bash
mecha mail score                  # the live store, against what actually happened
mecha mail eval --account campus --out graded.jsonl   # the classifier, against a known corpus
```

**`score`** grades the live triage store. Behaviour (did a reply actually go
out) and testimony (what you corrected) are reported **apart**, because a reply
is one-sided evidence and a correction is not. Threads younger than 48 hours are
excluded: most replies that ever happen land on the first day, so a same-day
thread has no outcome yet, and counting it would punish every rule equally for
how recently the mail arrived. Reply evidence comes from the
[corpus](#bulk-reading-is-an-operator-verb-never-a-tool) rather than from `mail_get_thread`,
because that tool renders prose for a model to read and a measurement keyed on a
display format breaks silently the day the format changes.

**`eval`** grades the classifier against a corpus whose outcome is already
known, with no human grading anything. **The ground truth is one-sided and the
output says so**: a thread you answered proves the thread mattered, so burying
it is a countable error — a thread you never answered proves nothing, because
most unanswered mail correctly needed no answer and some was settled in a
meeting. So it reports a false-`ignore` rate on the *answered* stratum and a
*volume* on the other, and never a single blended accuracy. Both strata are
sampled to the same size, because answered threads are rare and a uniform sample
of 200 would hold a handful of the only threads carrying ground truth.

`--out` keeps every graded verdict. A measurement that discards its evidence has
to be re-run to be re-read: the first run of this eval reported a merged figure
and threw away the 120 judgements behind it, so splitting `respond` from
`notify` afterwards cost another hour of inference rather than a `grep`. Grading
the artifact is this project's rule for models; it applies to its own instruments
too.

`eval` writes nothing to the triage store — grading year-old mail is not
triaging it, and a scorecard that mutated the queue it measures would be
unrepeatable.

### `/mail` — the queue as a modal

The TUI works the queue without leaving it, on the `/outbox` pattern: **the
store is read for display, and every mutation is a `mecha mail …` child
process.** Nothing there reimplements a verb.

That is not tidiness. The store and the CLI are the product and every front-end
is one reader — the nightly, the morning briefing and the modal all act through
the same commands — so anything the modal can do a script can do, and a
modal-only action would be a feature no trigger could ever use. Slow work
(a reply builds a whole tool surface and can take minutes) spawns detached and
is watched by polling the store, never the child.

**A reply's result lands in `/outbox`, not here.** There is exactly one approval
surface and this is not it: `/mail` decides *whether* something needs an answer,
`/outbox` decides whether *this* answer goes.

Unlike the front door, this modal shows prose — the same reasoning as
`mecha mail show`. What must not see the prose is a privileged run, and none
happens here.

### Tags are mecha's own

Not a Gmail label, not a Graph category. Those are different objects, and a tag
that means something subtly different per account fails at the one job a tag
has. Keeping them internal costs no OAuth scope and works identically on both
providers. The cost, stated plainly: **tags are invisible in Gmail, Outlook and
on your phone.** Mail triaged by mecha looks untouched in every other client.

### Recognising a request is not routing it

If a thread is really a standard request arriving as an email — a
recommendation letter, someone asking to join the lab — the classifier names the
kind. Whether it can then be handed to the front door is a separate question,
answered by whether a form for that kind actually exists. A kind with no form
keeps its name, because that is evidence about what your mail actually contains,
and loses only a promotion there would be nothing behind.

### Running it on a schedule

Two timers, one sweep. `scripts/mecha-mail-classify.{service,timer}` sweeps at
05:30 in the machine's local time (its `OnCalendar=` names no zone, so a
host on UTC runs it at 05:30 UTC) as the after-hours catch-up;
`scripts/mecha-mail-classify-day.{service,timer}` sweeps every 20 minutes
through the working day (07:30–21:50), so a thread is sorted within about half
an hour of arriving. The daytime timer names its zone (`America/New_York`) so
the window follows daylight saving; set the zone on its two `OnCalendar=` lines
to your own before installing. A zone in a calendar spec needs a recent systemd
(this was written on 255); check yours accepts the spec with your zone in it —
`systemd-analyze calendar '*-*-* 08..21:10/20:00 Your/Zone'` — before
installing. A fresh `enable --now` of a timer with no valid `OnCalendar=`
fails loudly, but editing an installed one and running `daemon-reload` only
logs the parse error, and the timer then silently stops firing:

```bash
cp scripts/mecha-mail-classify.{service,timer} ~/.config/systemd/user/
install -D -m 755 scripts/model-idle.sh ~/.local/bin/mecha-model-idle
cp scripts/mecha-mail-classify-day.{service,timer} ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now mecha-mail-classify.timer mecha-mail-classify-day.timer
```

The daytime sweep stands down rather than competing: before each run,
`model-idle.sh` skips it when any slot on the local model server is busy (the
owner is chatting, or an agent is working) or the GPU is above 30%. That check
is for a **local** model: it asks the llama-server named by
`MECHA_SLOTS_URL` in the service (`http://127.0.0.1:8080/slots` as shipped —
set it to your `[providers.local] base_url` plus `/slots`). With a hosted
provider there is no local server to ask; remove the service's
`ExecCondition=` line instead — left in, it reads a refused connection as a
restarting server, so the sweep skips silently for about three hours and then
fails every tick. A quiet
tick costs one mailbox listing and no model call, since the sweep only
classifies threads it has not seen.

A timer rather than a [trigger](/docs/features/automation/triggers), because a trigger's
action is a *prompt* on purpose and this is a deterministic command. The unit
names its workspace explicitly: a user unit without one runs in `$HOME`, which
contains `~/.mecha`, and a workspace the mecha home sits under is refused.
Failures need no special handling — `mecha doctor` already watches every
`mecha-*` unit.

**A failed classification is retried; a dismissed one is not.** The sweep asks
whether a thread *needs* classifying rather than whether the store has heard of
it — absent or `failed` means classify, `classified` is done, and `dismissed`
was a person's decision. The distinction is not academic: the store holds
failures as well as verdicts, so a sweep skipping everything it had a record for
would skip a failed thread **forever**, on the strength of a record saying the
classification never happened. Found by the outage that produced it — a model
server down overnight left 17 threads recorded `failed`, among them a manuscript
review invitation, and every later sweep would have reported "0 to classify"
like any quiet morning. A transient infrastructure failure must not become a
permanent editorial one.

A thread that keeps failing for its own reason is retried on a backoff — an
hour, doubling, at most a day — rather than every sweep, and an outage never
counts against it. Because a sweep reads only the newest messages, a failed
thread that has scrolled out of that window is retried from the store when it
comes due, so a busy inbox cannot strand it. `mecha mail list` shows when each
failure is next tried.

## Mail rules: recurring chores

A mail rule matches mail and does something reversible with it: archive,
mark read or unread, tag, add to the digest, or trash. It is a file you
write (`~/.mecha/mail-rules/rules/<name>/rule.toml`), never a prompt. A
**header rule** matches by sender, sender domain, mailing list id, subject or
account, and no model reads the mail it matches. A **description rule**
matches by what a message says, in your words (below). The feature is off
until you turn it on:

```bash
mecha features enable mail_rules
cp scripts/mecha-mail-rules.{service,timer} ~/.config/systemd/user/
systemctl --user daemon-reload && systemctl --user enable --now mecha-mail-rules.timer
```

The timer runs the header rules every five minutes, and once more after each
classification sweep.

**Every rule starts in shadow.** A new rule records what it *would* have
done, in its ledger, and touches nothing. Each kind of action (mailbox,
private record, report, board) has its own mode — `off`, `shadow`, `propose`
or `auto` — and raising one to `auto` shows you the rule's files and asks
you to approve exactly those. Any later edit to the rule, yours included,
drops the automatic groups back until you approve again, so an approval
always means the files you saw.

**The rules page** is *Mail → Rules* (`#mail/rules`) in the web app, on a
phone or at a desk:

- the list: each rule's modes, what it did this week, failures, and why a
  rule is held when it is;
- a rule: its modes, a **Test** against the last 30 days of mail (every
  folder, read-only), the ledger, and the definition to edit;
- the ledger: one row per action, with **Undo** on mailbox actions (an
  archive goes back to the inbox, a trash is restored) and **Wrong match**
  on a matched row (not an attempt still pending, not a row already
  undone, and once per action) — which records that the matcher is wrong, counts
  toward the rule's brake, and points you at the edit that fixes it; on a
  description rule's row it also tells the classifier, as a correction to
  that thread;
- **Make a rule…** in a thread's actions, which opens a new rule prefilled
  from the sender's domain with archive suggested; nothing is installed
  until you press Install, and it installs in shadow.

The same verbs are on the command line — `mecha mail rule add | list | show
| mode | test | ledger | undo | wrong-match | edit | pause | pause-all` — and
the page can do nothing they cannot: every button runs one of them.

**Description rules.** Give `[match]` a `describe` sentence (or pick
*Description* in the new-rule form):

```toml
description = "Room bookings"
[match]
describe = "Confirmations that a room booking went through"
from_domain = ["example.edu"]   # optional: only mail from here can match
[[action]]
do = "archive"
```

The classifier that already reads each new thread is also asked whether it
is one of your descriptions, and must quote the words in the message that
show it; a match whose words are not in the message is dropped. The quote is
what the ledger shows as *matched because*. Description rules act at each
classification sweep, not on the five-minute timer, and the description is
at most 500 characters. Newsletters and list mail, which normally skip the
classifier, are read for a description rule only when its other conditions
fit. A description rule's other conditions may use sender, sender domain,
account, subject and attachments; one that names a recipient, list id or
custom header is held, and its page says so. Once approved, a description
rule can archive, mark read or unread, tag and add to the digest by itself;
**trash and spam always ask you first**, since a stranger can write mail
that resembles a description. A description rule can also make a **task**
automatically, but only when a second, separate check agrees: one that sees
just your descriptions and the message, without anything the classifier has
learned from past corrections. When the two disagree, the task is offered
instead, and the ledger row shows both answers. An update that changes
the second check's instructions asks you to approve such a rule again, all
of its groups, as an edit to its files does. Replies and forwards from a
description rule stay in shadow for now. The classifier's lists hold at most 12
description entries (a rule with both shadow and active groups takes two),
and adding one more is refused with the rules to lower.

**Template replies.** A rule can answer with your own words:

```toml
description = "Office hours"
[match]
describe = "Students asking when office hours are"
[[action]]
do = "reply"
template = "reply.md"   # beside rule.toml
```

`reply.md` is what you would type, with at most three slots filled in for
you: `{sender_first_name}`, `{subject}` and `{today}`; any other `{...}`
makes the rule refuse to load. `{subject}` is the reply's subject line, so
it carries its `Re:` — `thanks for {subject}` reads `thanks for Re: …`. A
rule has at most one reply. Install a rule with its template from a
directory: `mecha mail rule add ~/office-hours/`. In `propose`, each match
puts the reply in your **outbox** to release, edit or reject — it answers
only the sender's From address, never a Reply-To — and the ledger records
what you did with it. Sending unattended is not available yet. A reply is
never drafted to an automated sender (`noreply`, auto-replies), a mailing
list, one of your own addresses, a conversation you have already written
in, or someone the rule answered in the last seven days; the ledger row says
which of these stopped it. A reply using `{subject}` is not drafted when the
subject could not be read whole, nor one using `{sender_first_name}` when the
sender gave no name. The outbox marks these drafts as containing
a stranger's words, since the name and subject come from the message.

**Pause** lowers a rule's groups to shadow at once; **Pause all** does it for
every rule. Resuming is a raise, with its approval screen.

**Outlook and mailing-list headers.** Microsoft Graph returns a message's
headers incompletely, so mecha cannot tell that a header is *absent*. A rule
matching on `list_id` or a custom header still acts on an Outlook message
when the header is visibly there and matches — those ledger rows say
"matched on a partial header set" — and skips a message whose header it
cannot see, which is what would have happened with no rule. Gmail is
unaffected.

**Brakes.** A rule that fails repeatedly, or whose actions you undo or mark
as wrong too often, steps itself down and says why on the page and in
`mecha doctor`. `mecha doctor` also warns while any rule is automatic and a
model's `shell` could reach the rule store or the web server — the
[sandbox](/docs/features/security/sandbox) is what closes that.

## Signing in

```bash
mecha-mail auth
```

On its own, `auth` asks which kind of account (Google or Outlook) and what to
call it, then opens the sign-in page in your browser. This is what `mecha setup`
runs when you say yes to mail. `mecha-mail auth <name> --provider
google|outlook` skips the questions, and without a terminal the two are
required.

**You register your own sign-in app, once.** mecha ships none for mail. A
desktop app's client id and "secret" are public by nature, since every copy of
the program carries them, and for Gmail, whose permission Google classes as
*restricted*, a shared one would be a phishing kit under mecha's name, a
100-user lifetime cap anyone could spend, and one suspension away from signing
every user out at once. So when nothing names a client and no account has one
yet, `mecha-mail auth` walks you through registering your own:

- **Google:** create a project, enable the Gmail and Calendar APIs, set up the
  sign-in screen, publish it (left in *Testing*, Google signs you out every
  seven days), and create a *Desktop app* client. Each page opens in your
  browser in turn. When the last step downloads the client file, `auth` finds
  it in your Downloads folder and goes straight to the sign-in.
- **Outlook:** register an app in Microsoft Entra, allow public client flows,
  add the four Graph permissions below, and paste its application and
  directory ids. A work or school directory may need an administrator to
  approve the permissions.

**Already have one?** If you registered an app for another machine, use it
again rather than registering a second: `auth` asks first, and on a yes skips
the pages. For Google, give it the client file: drag it into the terminal, or
press Enter to be offered the newest `client_secret_*.json` in your Downloads. If
the file is not to hand, open the Desktop client on Google's
[Clients](https://console.cloud.google.com/auth/clients) page and download its
JSON. Where Google shows a client's secret only once, *Add secret* makes a new
one to download, and the old one keeps working on the other machine. An app
made for something else also needs the Gmail and Calendar APIs enabled in its
project; without them sign-in succeeds and the first read fails. For
Outlook, paste the two ids from the app registration's Overview page; an app
registered for something else also needs *Allow public client flows* set to Yes
and the four permissions below, which `auth` lists when you answer yes. An app
still in *Testing* signs in only the accounts listed under its test users, so
add this one there first.

Every account you add after that reuses the same app. To name one directly,
pass `--client-json` with Google's downloaded file, or `--client-id` and
`--client-secret` (Google) or `--client-id` and `--tenant` (Outlook), or set
`GMAIL_CLIENT_ID` / `GMAIL_CLIENT_SECRET` and `OUTLOOK_CLIENT_ID` /
`OUTLOOK_TENANT_ID`.

### Microsoft: device code

```bash
mecha-mail auth campus --provider outlook --tenant <tenant-id>
```

Where this machine has a browser, it opens the sign-in page for you and the
code is all you type.

```
To sign in, open https://microsoft.com/devicelogin on any device
and enter this code:

    F7KQ2XM9B
```

Device code needs no redirect URI, so it works with an app registration your
organisation has already approved, and no forwarded port, so it works over
SSH. The scopes are exactly four:

```
https://graph.microsoft.com/Mail.ReadWrite
https://graph.microsoft.com/Mail.Send
https://graph.microsoft.com/Calendars.ReadWrite
offline_access
```

`Mail.ReadWrite` is there because triage — archive, mark read, report spam,
trash — changes messages in place; without it triage would work on Gmail and
silently do nothing on Outlook. **It often needs an administrator.** Microsoft
classes it high-impact, and a managed tenant's recommended consent policy
blocks end users from granting it: instead of a consent screen you see *"Need
admin approval"*, and `auth` fails there rather than at first use. Ask your
tenant administrator to grant the app registration `Mail.ReadWrite` once, then
run `auth` again. `mecha doctor` reports an account whose grant does not cover
the triage verbs. `User.Read` is not requested; the account's address is read
from Sent Items instead.

When sign-in fails, the Entra error is translated into a sentence saying what
to change — admin consent, an app not registered in the tenant, the wrong
organisation — with the raw description kept beside it.

### Google: browser loopback

`mecha-mail auth personal --provider google` opens a browser sign-in (with
`open` on macOS, `xdg-open` on Linux) that returns to `127.0.0.1:8924`
(`--port` to change it) and waits two minutes. Over SSH, `--paste` prints the
address to open anywhere and reads back the one the browser lands on.
Four scopes: `gmail.modify`, `gmail.send`, `calendar`, `calendar.events` —
stopping short of `https://mail.google.com/`, so permanent deletion is never
granted.

### When a sign-in expires

Tokens refresh on their own; you should not see them. What you will see is a
refresh token the provider has **revoked or expired** — a changed password, a
tenant policy, or a Google client in *Testing* status after 7 days. That is
permanent, so nothing retries it: `mecha-mail` exits with code 77, `mecha
doctor` and `mecha-mail accounts` name the dead account, and the fix is to run
`mecha-mail auth <name> --provider <provider>` again. Declaring
`grant_lifetime_days` for an account that expires on a schedule gets you the
warning before it happens.

## Two unification wrinkles

**`mail_reply` takes a `thread_id`** and answers the newest message in it (or
`message_id` when one is named). Graph does that natively; Gmail cannot, so the
library synthesizes the addressing: answer the sender, or the
recipients when you are replying to your own message; keep everyone on
reply-all; drop the user's own address, which is known from the credential
store; and add `Re:` only if the subject does not already carry it.

The web review card in **Drafts**, in chat and on the Mail thread shows
the full To and Cc addresses. On either provider, the card tells you when
the reply follows a Reply-To address that differs from the sender. If the recipients change
between review and Send, mecha stops and asks you to review the reply again.

Choose **Edit To and Cc** to change who gets the reply. Enter at least one
To address, separate addresses with commas, then choose **Save recipients**.
Only you can send a reply you addressed this way. It stays in the thread
and goes to exactly the addresses you saved. If it would answer a different
message, mecha stops and asks you to review it again. To return to the
thread's list, choose **Use thread recipients**, check the addresses and
choose **Save recipients**.

If the card cannot read the thread, you can still press **Send** with a
saved list. Mecha must still find the message you reviewed before it sends.
Without a saved list, Send waits for a successful read. Outside the web
app, replies without a saved list use the addressing rules above.

**Merged calendars sort on the raw provider stamps**, before any zone rendering,
because rendered strings only sort within one zone. Rendering happens afterwards
in `MECHA_TZ`, which is your `[agent] timezone` as mecha hands it over
(falling back to `TZ`, then to leaving the stamp alone; a query *window* never
falls back) — and
all-day events skip zone conversion entirely and keep their bare date, or a
Monday retreat gets announced as Sunday at 8pm. See
[Timezones](/docs/reference/configuration).
