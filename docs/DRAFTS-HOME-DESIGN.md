# Drafts where the thing lives

*2026-12-14. Where the owner reviews what mecha drafted: beside the thing
the draft is about, and no longer on one page of its own.*

> **Status: proposed 2026-12-14. Nothing here is ruled.** §5 holds the
> decisions. Two fixes found by the same report are separate pull requests
> and are not waiting on this: an Outlook reply to the owner's own message
> (#1057), and a chat that shows what became of its own drafts (#1059).

## 0. The one-sentence shape

> **One store, shown where each thing lives.** A staged reply is in the
> Mail tab, on the thread it answers. A staged event is on the calendar.
> A chat shows what became of the drafts it made. The outbox page keeps
> what has no other home, and every release still goes through the one
> door.

## 1. Why

The owner uses the web app first, and reported two things on 2026-12-14.

**The outbox is not looked at.** It is a tab inside Tasks, three taps from
a mail thread. A long list was waiting, some of it for weeks. The owner's
words: too many clicks, and never checked.

**A chat could not say whether its mail had gone.** Three drafts the owner
believed sent were still waiting. Reading the store showed what had
happened in each case:

- The model was asked to revise a draft and staged a **second draft**.
  One of the pair was sent and the other stayed waiting. Nothing links a
  draft to the one it revises.
- In one pair the version sent was the one **before** the owner's
  corrections. The corrected one was never released.
- That sent reply was **addressed to the owner**. It answered a newer
  message than the one the run had read, and the owner had written it
  (#1057 fixes the addressing). The outbox page would have named the
  newest sender (§2). The approval was made on the chat's draft card,
  which shows only the thread the run read (§3.5).

So the single page has two costs. Drafts go unreviewed because the page is
far from the work. And a review that is far from the thread shows less of
what a release will do than the thread itself would.

## 2. What exists

- **One store** (`mecha-core/src/outbox.rs`): every routed call is staged
  there, and released by `mecha outbox approve`, which every surface calls.
  An item records its tool, arguments, drafting session, the call that
  staged it (`call_id`) and its state.
- **One page**: `Outbox.svelte`, a tab of the Tasks page (`Work.svelte`),
  lists everything waiting, filtered by kind: Mail, Calendar, Docs, Polls
  and Other (`outbox-view.js`, `KINDS`). Its place under Tasks is the
  owner's ruling of 2026-12-01.
- **The Mail tab stages and sends the owner away.** A reply written there
  (`Mail.svelte`, `MailDesk.svelte`) ends with "Staged — review it in the
  Outbox before it sends".
- **The calendar design already draws a staged event on the grid**
  (`CALENDAR-DESIGN.md`, the Pending layer), as a ghost linked to its
  outbox card.
- **A reply's review shows the thread the run read**
  (`outbox_source.rs`): the source is the transcript's bytes, never a live
  fetch.
- **The outbox page already rereads the thread when a reply is opened**
  (`Outbox.svelte`, through `/api/mail/read`; `outbox-view.js`,
  `liveThread` and `sinceDrafted`). It says how many messages arrived
  since the draft and names the newest sender, as the one the reply now
  goes to. It says so only when the split into messages is verified by the
  mail server's closing count line (`threadMessages`), because a body can
  forge a message header and so move which message looks newest. When the
  reread fails it shows a hint and Send stays available. It does not show
  the full To and Cc. **The chat's draft card does none of this.**
  A reply staged by a mail rule also pins `expect_from`: the release is
  refused when the message it answers is from anyone else
  (`unified.rs`, `expect_from_refusal`). That pins who is answered, which
  bounds who receives the reply only when it goes to the sender alone. The
  field is on `mail_reply`'s own schema, so a model may set it too; a
  model's reply pins nothing unless it chooses to.

## 3. The design

### 3.1 One store, several views

The store, the release command and its guards do not change. A second
store would mean a second release path to keep correct, and the guards are
the reason the outbox exists. What changes is which page shows an item:
the page for the thing it acts on.

### 3.2 Mail drafts live in the Mail tab

- **A Drafts list** in the Mail tab beside the inbox: every waiting draft
  the outbox page already calls mail (`outbox-view.js`, `kindOf`), newest
  first, with the count on the tab.
- **On the thread.** A thread with a waiting draft shows it under the
  message it answers, as a mail client shows a draft: the same reviewable
  object the outbox shows, with Send, Edit and Discard in place.
- **A reply written in the Mail tab stays in the Mail tab.** It appears
  on its thread as a draft to send. The message telling the owner to go to
  the outbox goes.
- Send, Edit and Discard are the outbox's own verbs behind the same routes.
  Nothing in the Mail tab sends mail by another path.

### 3.3 Calendar drafts live on the calendar

As `CALENDAR-DESIGN.md` §3.2 already rules: a staged event is a ghost
block at its time, linked to its outbox card, where it is released. That
ruling stands here. A ghost shows a time and a title, which is not the
reviewable object, so Send does not go on it.

§5 D7 asks whether the ghost should open that same card in place, on the
calendar, the way §3.2 puts a mail draft on its thread. Send would then be
in the opened card, with everything the outbox shows.

### 3.4 What the outbox page keeps

Everything is still listed there, as the one place that shows the whole
store. What is *only* there is what has no home: a publish, a sheet write,
a document edit, a factory push. The page moves out from under Tasks only
if §5 D4 says so.

### 3.5 A reply's review says who it will go to

The web review of a reply names its real recipients before the owner
approves, and a release approved there is held to them.

- **The rule for who a reply reaches is mecha's own.** Its inputs are the
  thread, the message answered, `reply_all` and `from_only`, all read from
  the item's arguments at review and again at release, so the two
  evaluations can differ only when the thread has. It answers the sender
  (and with `from_only`, the sender alone), or the target's recipients when
  the target is the owner's own message, keeps everyone on for reply-all,
  and never addresses the owner, with one exception: a note to self, where
  the owner is the only recipient there is. The card says so when the list
  is the owner alone, since that is what §1's lost reply looked like.
  On `main` that rule is inside `unified.rs`, `gmail_reply_fields`, and is
  Gmail's only: Graph addresses an Outlook reply itself. #1057 names the
  rule `reply_recipients` and uses it for Outlook's own-message case.
- **At review, on the web cards:** the reread that exists (§2) names one
  sender. This adds the whole list. The mail server finds the message the
  reply will answer (`reply_target`) and applies the rule to the
  provider's own fields for it (the `Email` the rule already takes), never
  to the rendered thread text: a forged header in a body can move a split
  of text, and cannot move the provider's fields. The outbox page and the
  chat's draft card both show To and Cc beside the thread the run read.
  When the two disagree (the thread has moved on, or the newest message is
  the owner's own) the card says so in words.
- **At release:** mecha applies the same rule again to the thread as it is
  then, and compares the result with the list the card showed (the pin).
  If they differ, nothing is sent and the refusal names both lists. If they
  agree, the reply goes to exactly that list. Graph does not take a list
  with a reply: its `reply` takes a body and addresses it itself. So on
  Outlook the check is mecha's, on the draft path
  (`microsoft/graph_mail.rs`, `reply_to_only`): create the reply as a
  draft, set its recipients, read them back, refuse through
  `recipients_refusal` when they differ, and only then send. Gmail's reply
  already carries the recipients mecha computed.
- **A release that cannot read the thread sends nothing.** Applying the
  rule at release needs its own read of the thread. When that read fails,
  the pinned reply is refused and the refusal says so, on both providers.
  Outlook's read-back would catch an unreadable draft; Gmail has no
  read-back, so the rule is stated here and not left to that.
- **The pin never chooses a recipient.** The reply tools have no recipient
  field today, so a model cannot name who a reply reaches, and that stays.
  Recipients always come from mecha's rule over the thread. The pin is only
  compared with them, so whoever writes one, a model included, can cause a
  refusal and nothing else. That is the property `expect_from` has.
- **The pin travels beside the arguments, not in them.** It is its own
  field on the item, written when the owner approves, like `resolved_by`.
  Written into `args` it would make every web release count as edited
  (`OutboxItem::edited`): the owner's unchanged release would stop being
  recorded as one, and `mecha reflect` would mine the pin as the owner's
  rewriting.
- **Both pins are kept.** `expect_from` pins who the answered message is
  from, and is what stops a reply being redirected to another message. The
  new pin is over who receives it. They are different fields.
- **The list is shown as addresses, as text.** It comes from a read made
  now, so the item's taint snapshot does not cover it, and a display name
  or a lookalike address is text a sender chose. The card shows each
  address in full, never a display name alone and never as markup.
- **A read that fails stops the web release, which is a change.** Today a
  failed reread shows a hint and Send stays. Under this design, when the
  recipients cannot be read (offline, an expired token, a rate limit), the
  web cards do not offer Send for a reply, so a reply cannot be released
  from the web while the provider is unreachable. It still can be from the
  terminal. A card that showed no recipients and still sent would be the
  silently-degrading guard.

**Why mecha computes the list and does not ask the provider.** On Outlook
the only way to learn how Graph would address a reply is to create the
draft, which is a write. So the review computes the list from a read of the
thread, and the release makes the provider's draft match it or refuses.
mecha never has to guess Graph's addressing, because the release replaces
it.

**The other surfaces do not change.** `ARCHITECTURE.md` §The outbox rules
"the transcript, never a live re-fetch" for the *source*, and gives a
second reason: `mecha outbox show` stays a store read, with no network and
no OAuth refresh behind a display. Both stand. The terminal, the TUI,
Slack's buttons and the call make no live read, so their releases carry no
pin and go out as they do today. The refusal applies only to a reply that
carries the pin. What those surfaces gain is the result line that names
who the reply went to (#1057 adds it for Outlook's own-message case; step 1
adds it for every reply). They keep today's gap before the send, and this
design says so and does not hide it.

**How much of this exists.** On `main`, `reply_to_only` takes one address,
`recipients_refusal` passes only one To with no Cc, and `Graph::reply`
refuses a named recipient together with reply-all. #1057 widens the first
two to a To and Cc set compared as sets (`Exactly`). Step 1 builds on that
and still has to add: reply-all through the draft path, the pin as an item
field handed to the mail server at release, the comparison on both
providers, the read behind the web card, and the result line. It is a real
build step and waits for #1057.

### 3.6 A new draft replaces the one it revises

When a chat stages a draft through the same tool, to the same thread (or,
for a new mail, the same recipients and subject), while an earlier one
from that same chat is still waiting, the earlier one is the **older
version** of a pair. The match is by tool, not by the page's kind: a reply
and a forward on one thread are both "mail" to `kindOf`, and they are
different acts to different people. The surfaces
that list drafts show the pair together, newest first.

**The release is where it is enforced.** Staging takes no lock, so that the
agent loop never waits on a review session (`outbox.rs`), and that stays.
The match is computed by `mecha outbox approve`, under the store's lock:

- Releasing the **newer** draft closes its older waiting versions in the
  same write, **when the release is the owner's own act** (`Actor::Owner`).
  `mecha outbox approve` is also a command a run's shell can reach, where
  the release is stamped `owner-approved`, or `unknown` for a run nobody
  is attending. A run that staged a second copy
  and released it would otherwise remove a draft the owner had not seen
  yet, which is a lane promoting itself. Such a release leaves the older
  versions waiting.
- Releasing an **older** version while a newer one waits is refused, with
  the newer one named. The owner can still send the older one by saying so
  explicitly: an option on `approve` that is honoured only on the owner's
  own release, and refused under `owner-approved` or `unknown`, for the
  same reason as the bullet above.

Every surface releases through `approve`, so this holds for the terminal,
Slack and the call as well as the web page. A rule applied only where
drafts are listed would leave the older version sendable from everywhere
else, which is how §1's wrong version went out.

**A draft the owner has edited is never closed for them.** Their
corrections are the difference between `args_before` and `args`
(`OutboxItem::edited`), and that difference is also what `mecha reflect`
mines. Closing it would lose the work and the evidence, which is §1's
second failure arriving another way. Releasing the newer draft leaves an
edited older one waiting, marked as an earlier version, and the owner
picks.

**No new state.** `status` is a bare string in an append-only store, so a
fourth word would be read by code the compiler cannot find. The store
already has what is needed: a draft that is `rejected` by someone other
than the owner. Four readers already tell it from the owner's verdict. `drafting_verdict_signs`
does not count it as the owner's verdict, nothing mines it as the owner's
words (`OutboxItem::rejection_reason` gives the owner's only), the
anticipation resolves as `Abandoned`, and `forecast::observe` records
`Unknown`. So an older version is closed as `rejected`, stamped as the
harness's act (a new `Actor` word, which an older binary reads as
`unknown`, and `unknown` already signs nothing).

**Two readers do not, and step 4 has to change them.** Neither is a build
error. `workflow.rs`, `actions_resolved` reads the bare status and counts
any `rejected` as the owner having disposed of the item, so a replaced
draft would mark a workflow's actions resolved when the owner never looked.
And `distill.rs` writes the episode for a rejection through a catch-all
arm, so a replaced draft would enter the knowledge graph as "it was
rejected". Both must tell the harness's close from a decision: the first
by not counting it, the second by saying it was replaced.

**Why it was closed is a typed word, not a reason.** A reason on a
rejection that is not the owner's is never shown: `Rejection::word` is
fixed harness text with no byte of the reason, so a reason string saying
"replaced" would reach the owner as "not recorded as the owner's own
words". And `OutboxItem::rejection` returns nothing at all for an item
with no reason, before it looks at who closed it. So the item records the
id of the draft that replaced it in its own field, no reason is written,
and `rejection` reads that field first: a replaced item yields a new
`Rejection` case whose word is "replaced by a newer draft". That is what
every surface shows. The new `Actor` word also has to be placed in
`Actor::least` (`closure.rs`), which spells out every pair so that a new
one is a build error and not a silent default. So does the new
`Rejection` case, where `sessions.rs` matches every case to count
rejections it cannot attribute.

**What it costs, and what it does not.** `forecast::observe` looks at the
patience window before it looks at the status. A draft replaced inside the
window (48 hours unless configured) ends as `Unknown`, so that forecast
point is lost. A draft replaced after the window is recorded as `NoAct`,
exactly as it would have been with no replacement: the window closed and
the owner had not acted, which was already true before the harness closed
anything. So the harness's close is never scored as an act of the owner's,
and a draft left for weeks counts the same whether or not a newer version
later replaces it.

When the earlier one was **already sent**, nothing is closed. The new
card says an earlier version went, when, and to whom, so the owner knows a
second mail will be sent.

### 3.7 One count on the way in

Home already links to the outbox. Each tab that now holds drafts shows its
own count, so a waiting draft is visible from the tab the owner is on.

## 4. Not in scope

- Auto-sending anything. Every release is still the owner's act.
- A second store, or a release path outside `mecha outbox approve`.
- Changing what is routed through the outbox.
- Slack and the TUI. They keep their review as it is.

## 5. Decisions for the owner

| | Question | Recommended |
|---|---|---|
| D1 | Do mail drafts appear in the Mail tab as a Drafts list, on their thread, or both? | Both. The thread is where a reply is judged; the list is where a forgotten one is found. |
| D2 | Does a reply written in the Mail tab still need a second tap to send? | Yes, one tap on the thread. It is still a draft the owner reads once as it will go. |
| D3 | When the owner sends a revised draft, are its older waiting versions closed, and is sending an older version refused unless asked for by name (§3.6)? | Yes, within one chat and one thread, only on the owner's own release, and never closing one the owner has edited. Across chats, never. |
| D4 | Does the outbox page stay under Tasks, as ruled on 2026-12-01? | Yes for now. Once mail and calendar drafts have homes, see what is left on it before moving it. |
| D5 | The outbox page already rereads the thread live. Should a web card that cannot read a reply's recipients stop offering Send (§3.5)? Today a failed reread still lets it send. The terminal, Slack and the call keep releasing as today. | Yes. A review that cannot say who the mail goes to is the gap that sent a reply to the wrong person. |
| D6 | What happens to the drafts waiting today, some of them weeks old? | The owner clears them once by hand. Nothing expires a draft by age. |
| D7 | Does a staged event's ghost open its review card on the calendar, with Send inside it? This changes `CALENDAR-DESIGN.md` §3.2, which sends the owner to the outbox card. | Yes, after mail. Until ruled, the calendar ruling stands. |

## 6. Build steps, each its own pull request

1. **Recipients on the review and held at release** (§3.5), after #1057.
   First, because it is the one that stops a wrong send.
2. **Drafts on the thread in the Mail tab**, with the outbox's verbs
   (§3.2), and the Mail tab's own replies staying there.
3. **The Drafts list and the tab's count** (§3.2, §3.7).
4. **Replacement** (§3.6): the rule in `approve`, the harness's stamp, the
   paired listing, the "an earlier version went" line, and the two readers
   that count any rejection as a decision.
5. **The review card opened from the calendar's ghost** (§3.3), only if D7
   is ruled yes, with the calendar's own next step.
