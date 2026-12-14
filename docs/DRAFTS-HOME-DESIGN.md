# Drafts where the thing lives

*2026-12-14. Where the owner reviews what mecha drafted: beside the thing
the draft is about, and no longer on one page of its own.*

> **Status: proposed 2026-12-14. Nothing here is ruled.** §5 holds the
> decisions. Two fixes found by the same report are separate pull requests
> and are not waiting on this: an Outlook reply to the owner's own message
> (#1057), and a chat that shows what became of its own drafts
> (`web/src/lib/chat-drafts.js`).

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
  A reply staged by a mail rule also pins `expect_from`, so a release to
  anyone else is refused. A reply a model stages pins nothing.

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

As `CALENDAR-DESIGN.md` already has it: a staged event is a ghost block at
its time. This design adds only that the ghost carries Send and Discard,
so the owner does not leave the calendar to release it.

### 3.4 What the outbox page keeps

Everything is still listed there, as the one place that shows the whole
store. What is *only* there is what has no home: a publish, a sheet write,
a document edit, a factory push. The page moves out from under Tasks only
if §5 D4 says so.

### 3.5 A reply's review says who it will go to

The review of a reply names its real recipients before the owner approves,
and the release is held to them.

- **At review:** the mail server is asked, read-only, which message the
  reply will answer and who that addresses. The card shows To and Cc from
  that answer, beside the thread the run read. When the two disagree (the
  thread has moved on, or the newest message is the owner's own) the card
  says so in words.
- **At release:** the recipients the owner saw go with the approval, and
  the mail server refuses a reply it would address to anyone else. This is
  what `expect_from` does for a rule's reply, widened to the whole list.

This is a live read on a review surface, which `ARCHITECTURE.md` §The
outbox ruled out for the *source* ("the transcript, never a live
re-fetch"). The source stays the transcript's. Who a reply will reach is a
fact about now, and only the provider has it.

### 3.6 A new draft replaces the one it revises

When a chat stages a draft of the same kind, to the same thread (or, for a
new mail, the same recipients and subject), while its earlier one is still
waiting, the earlier one becomes `replaced`: a fourth state, shown as
"replaced by a newer draft", never released, and not counted as a
rejection (a rejection is mined as the owner's correction, and this is
not one).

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
| D3 | Does a revised draft replace a waiting one by itself (§3.6)? | Yes, within one chat and one thread. Across chats, never. |
| D4 | Does the outbox page stay under Tasks? | Yes for now. Once mail and calendar drafts have homes, see what is left on it before moving it. |
| D5 | May the review make a live, read-only call to the mail provider to show a reply's real recipients (§3.5)? | Yes. A review that cannot say who the mail goes to is the gap that sent a reply to the wrong person. |
| D6 | What happens to the drafts waiting today, some of them weeks old? | The owner clears them once by hand. Nothing expires a draft by age. |

## 6. Build steps, each its own pull request

1. **Recipients on the review and held at release** (§3.5). First, because
   it is the one that stops a wrong send.
2. **Drafts on the thread in the Mail tab**, with the outbox's verbs
   (§3.2), and the Mail tab's own replies staying there.
3. **The Drafts list and the tab's count** (§3.2, §3.7).
4. **Replacement** (§3.6): the fourth state, the rule, and the "an earlier
   version went" line.
5. **Send and Discard on the calendar's ghost** (§3.3), with the calendar's
   own next step.
