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
- That sent reply was **addressed to the owner**. The review showed the
  thread the run had read; the reply answered a newer message, which the
  owner had written (#1057 fixes the addressing; the review is §3.5).

So the single page has two costs. Drafts go unreviewed because the page is
far from the work. And a review that is far from the thread shows less of
what a release will do than the thread itself would.

## 2. What exists

- **One store** (`mecha-core/src/outbox.rs`): every routed call is staged
  there, and released by `mecha outbox approve`, which every surface calls.
  An item records its tool, arguments, drafting session, the call that
  staged it (`call_id`) and its state.
- **One page**: `Outbox.svelte`, a tab of the Tasks page (`Work.svelte`),
  lists everything waiting, with Mail, Calendar and Other as filters.
- **The Mail tab stages and sends the owner away.** A reply written there
  (`Mail.svelte`, `MailDesk.svelte`) ends with "Staged — review it in the
  Outbox before it sends".
- **The calendar design already draws a staged event on the grid**
  (`CALENDAR-DESIGN.md`, the Pending layer), as a ghost linked to its
  outbox card.
- **A reply's review shows the thread the run read**
  (`outbox_source.rs`): the transcript's bytes, never a live fetch.
  A reply staged by a mail rule also pins `expect_from`: the release is
  refused when the message it answers is from anyone else
  (`unified.rs`, `expect_from_refusal`). That pins who is answered, which
  bounds who receives the reply only when it goes to the sender alone. A
  reply a model stages pins nothing.

## 3. The design

### 3.1 One store, several views

The store, the release command and its guards do not change. A second
store would mean a second release path to keep correct, and the guards are
the reason the outbox exists. What changes is which page shows an item:
the page for the thing it acts on.

### 3.2 Mail drafts live in the Mail tab

- **A Drafts list** in the Mail tab beside the inbox: every waiting mail
  draft (`mail_reply`, `mail_send`, `mail_forward`), newest first, with
  the count on the tab.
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

The review of a reply names its real recipients before the owner approves,
and the release is held to them.

- **At review:** mecha reads the thread as it is now, finds the message the
  reply will answer (`reply_target`), and works out To and Cc from it by
  its own rule (`unified.rs`, `reply_recipients`). The card shows them
  beside the thread the run read. When the two disagree (the thread has
  moved on, or the newest message is the owner's own) the card says so in
  words.
- **At release:** the list the owner saw goes with the approval, and the
  send is held to it. No provider refuses a reply by its recipients: Graph's
  `reply` takes a body and addresses it itself. What exists is the draft
  path (`graph_mail.rs`, `reply_to_only`): create the reply as a draft, set
  its recipients, read them back, refuse through `recipients_refusal` when
  they differ, and only then send. #1057 uses it for a reply to the owner's
  own message. Here it is used for every reviewed reply, with the approved
  list. Gmail's reply already carries the recipients mecha computed, so
  there the check is that they equal the approved list.
- **Both pins are kept.** `expect_from` pins who the answered message is
  from, and is what stops a reply being redirected to another message. The
  approved list pins who receives it. They are different fields.
- **A read that fails stops the release.** Offline, an expired token or a
  rate limit: the card says the recipients could not be read, and Send is
  not offered. A card that showed no recipients and still sent would be the
  silently-degrading guard.

**Why mecha computes the list and does not ask the provider.** On Outlook
the only way to learn how Graph would address a reply is to create the
draft, which is a write. So the review computes the list from a read of the
thread, and the release makes the provider's draft match it or refuses.
mecha never has to guess Graph's addressing, because the release replaces
it.

**Which surface.** `ARCHITECTURE.md` §The outbox rules "the transcript,
never a live re-fetch" for the *source*, and gives a second reason: `mecha
outbox show` stays a store read, with no network and no OAuth refresh
behind a display. Both stand. The source stays the transcript's, and the
terminal's `show` stays a store read. The live read is the web card's, and
any surface that releases a reply (the web card, `mecha outbox approve`,
the call) refuses when it has no approved list.

### 3.6 A new draft replaces the one it revises

When a chat stages a draft of the same kind, to the same thread (or, for a
new mail, the same recipients and subject), while its earlier one is still
waiting, the earlier one becomes `replaced`: a fourth state, shown as
"replaced by a newer draft", never released, and not counted as a
rejection (a rejection is mined as the owner's correction, and this is
not one).

**A draft the owner has edited is never replaced.** Their corrections are
the difference between `args_before` and `args` (`OutboxItem::edited`), and
that difference is also what `mecha reflect` mines. Replacing it would lose
the work and the evidence, which is §1's second failure arriving another
way. The new draft is shown beside it and the owner picks.

**Staging does not write the state.** Staging takes no lock, so that the
agent loop never waits on a review session (`outbox.rs`), and marking
another item is a read and a write of that item. So the match is computed
when a surface lists the store, and `replaced` is written, under the
store's lock, when the owner's surface next acts on the pair.

**What it costs.** Every existing reader treats an unknown state safely:
`drafting_verdict_signs` counts only `sent` and `rejected`, the follow-up
check skips it, and `forecast::observe` records it as unknown. So a
replaced draft is not mined as a rejection. It does turn a forecast that
would have been settled into an unknown, so the forecast has fewer settled
points as replacement becomes common.

When the earlier one was **already sent**, nothing is replaced. The new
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
| D3 | Does a revised draft replace a waiting one by itself (§3.6)? | Yes, within one chat and one thread, and never one the owner has edited. Across chats, never. |
| D4 | Does the outbox page stay under Tasks? | Yes for now. Once mail and calendar drafts have homes, see what is left on it before moving it. |
| D5 | May the web review card read the thread live from the mail provider to show a reply's real recipients, and refuse the release when that read fails (§3.5)? | Yes. A review that cannot say who the mail goes to is the gap that sent a reply to the wrong person. |
| D6 | What happens to the drafts waiting today, some of them weeks old? | The owner clears them once by hand. Nothing expires a draft by age. |
| D7 | Does a staged event's ghost open its review card on the calendar, with Send inside it? This changes `CALENDAR-DESIGN.md` §3.2, which sends the owner to the outbox card. | Yes, after mail. Until ruled, the calendar ruling stands. |

## 6. Build steps, each its own pull request

1. **Recipients on the review and held at release** (§3.5). First, because
   it is the one that stops a wrong send.
2. **Drafts on the thread in the Mail tab**, with the outbox's verbs
   (§3.2), and the Mail tab's own replies staying there.
3. **The Drafts list and the tab's count** (§3.2, §3.7).
4. **Replacement** (§3.6): the fourth state, the rule, and the "an earlier
   version went" line.
5. **The review card opened from the calendar's ghost** (§3.3), only if D7
   is ruled yes, with the calendar's own next step.
