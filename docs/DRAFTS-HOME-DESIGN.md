# Drafts where the thing lives

*2026-12-14. Where the owner reviews what mecha drafted: beside the thing
the draft is about, and no longer on one page of its own.*

> **Status: ruled 2026-12-14. Steps 1 to 3 of §6 are built** (the
> recipients named on a reply's review and held at release, the
> owner's own To and Cc, and one review card with a draft shown on its
> Mail thread; `HISTORY.md`, the 2026-12-13 to 12-16 entry).
> Steps 4 to 7 are not built, and `HANDOFF.md` has what is open.
> §5 holds the owner's rulings,
> and the sections above it are written to them. Two fixes found by the
> same report shipped as their own pull requests: an Outlook reply to the
> owner's own message (#1057), and a chat that shows what became of its
> own drafts (#1059).

## 0. The one-sentence shape

> **One store, shown where each thing lives.** A staged reply is in the
> Mail tab, on the thread it answers. A staged event is on the calendar.
> A chat shows what became of the drafts it made. The outbox page leaves
> Tasks and becomes the Mail tab's Drafts list, and every release still
> goes through the one door.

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

- **A Drafts list** in the Mail tab beside the inbox, with the count on
  the tab. It is the outbox page itself, moved (§3.4), opening on its Mail
  filter (`outbox-view.js`, `kindOf`), newest first.
- **On the thread.** A thread with a waiting draft shows it under the
  message it answers, as a mail client shows a draft: the same reviewable
  object the outbox shows, with Send, Edit and Discard in place.
- **One card, wherever it is shown.** The draft's review card is one
  component, mounted on the thread, in the Drafts list and in the chat
  that staged it. §1's reply was approved on a card that showed less than
  the outbox's did. With one component a place cannot show less than
  another.
- **A draft the owner asked for in the Mail tab stays in the Mail tab.**
  It appears on its thread as a draft to send. The message telling the
  owner to go to the outbox goes.
- **Send on the compose form sends** (D2). The form is the review: it
  shows every recipient, the subject and the body, whoever filled it, and
  the owner has it open when they press Send. Today that press stages the
  mail and a second press on another page sends it. Under the ruling the
  one press stages the mail and releases it as the owner, through
  `mecha outbox approve` like every release, so the store still holds the
  record and the guards still run. The press goes through the same short
  hold as the outbox's Send (`keymap.js`, `HOLD_MS`), so Undo works
  for a moment; the hold is a delay and asks nothing. The hold is in the
  page and comes first: nothing is staged until it ends, so Undo returns
  to the form as it was and leaves no draft behind. That has a cost the
  outbox's hold does not: a page closed or reloaded inside the hold
  sends nothing and stages nothing, so the mail is gone with no record.
  Step 5 keeps the form's text in the page until the send has staged,
  so a reload offers it back; a closed tab still loses it. A release that
  fails leaves the mail in the Drafts list with the reason on it.
  The form's "write it for me" fills the subject and the body from a
  quarantined pass and never the recipients (`Mail.svelte` and
  `MailDesk.svelte`, `writeDraft`, which sets `cSubject` and `cBody` and
  no `cTo`). The one press is safe on that: who it goes to is always what
  the owner typed. Step 5 keeps it so, and tests it.
  The one press also means nothing can come between staging and release,
  so the draft is always "sent unchanged". `mecha mail compose` stages as
  a model's draft today (`Author::Model`), and an unchanged release of one
  is the signal that a model drafted well (`owners_unchanged_release`).
  Mail the owner typed is not that. It is staged under an author of its
  own, the owner's, a fourth `Author` word, so it signs nothing for
  drafting. Not the harness's (`stage_by_harness`, the author the poll's
  pick card uses): `review_policy::staged_since` lists only a model's
  drafts for `/review`, to keep the harness's cards out, and its own
  comment says a person's `mecha mail compose` is still theirs to
  release from there. So that filter names the owner's word beside the
  model's, by decision and not by inheritance. What that keeps is
  today's behaviour, weighed and not only carried: `/review auto`
  releases what that filter lists, so mail the owner composed at the
  terminal during a run still goes with it, as their own. `forecast.rs`
  records an
  anticipation only for a model's draft and records none for the
  owner's own mail, which is right: there is no drafting to forecast.
  `OutboxItem::rejection` answers only for a model's message, and the
  owner rejecting their own typed mail is no correction of one. A
  binary from before the word reads it as `Author::Unknown`, which is
  never a model's and is left out of `/review`'s list, the safe
  direction. This is wrong
  today and not only under D2: the two-press form and the terminal's
  `mecha mail compose` stage the same way, and an owner's release of
  either already reads as a model's draft sent unchanged. So the change
  is in the command, covers the form and the terminal alike, and does not
  wait for the one press: it can land ahead of step 5. That holds when
  "write it for me" filled the body too: the form does not keep what the
  pass wrote apart from what the owner then changed, so it cannot say the
  draft went unchanged.
  A reply a model drafted is not covered by this: the owner has not read
  it when they ask for it. It appears on the thread, and its one Send is
  there.
- Send, Edit and Discard are the outbox's own verbs behind the same routes.
  Nothing in the Mail tab sends mail by another path.

### 3.3 Calendar drafts live on the calendar

As `CALENDAR-DESIGN.md` §3.2 already rules, a staged event is a ghost
block at its time. A ghost shows a time and a title, which is not the
reviewable object, so Send does not go on it.

D7 changes where the ghost leads. `CALENDAR-DESIGN.md` §3.2 links it to
its outbox card on another page. Under the ruling the ghost opens that
same card in place, on the calendar, the way §3.2 here puts a mail draft
on its thread. Send is in the opened card, with everything the outbox
shows. This is built after mail, and the calendar document's own text
changes in that pull request.

### 3.4 The outbox page moves into Mail

D4 reverses the ruling of 2026-12-01: the page leaves Tasks, which is to
be reworked, and becomes the Mail tab's Drafts list (§3.2). It is the same
page with the same filter by kind, and it still lists the whole store.
That ruling is written in `ARCHITECTURE.md` §The task board ("one tab: To
do · Review · Outbox"), with the sentence that keeps the Outbox reachable
when the board's feature is off. Until step 4 that section states the
older ruling; step 4's pull request rewrites both sentences there, and
says what the board-off case is once the page is no longer in
`Work.svelte`.

Most of what waits is mail, which is why Mail is its home. What is not
mail (a publish, a sheet write, a document edit, a factory push, a poll)
stays listed there under its own kind until that kind has a home, as a
staged event gets one on the calendar (§3.3). Three things follow:

- Home's link and the old address under Tasks lead to the new place, so
  a saved link does not break.
- The outbox is a core store and Mail is an optional feature. With Mail
  switched off the page keeps an address of its own, linked from Home.
- A count of waiting drafts that are not mail is shown on the list's
  filter, so a publish waiting among mail is not missed.

### 3.5 A reply's review says who it will go to

The web review of a reply names its real recipients before the owner
approves, and a release approved there is held to them.

- **The rule for who a reply reaches is mecha's own.** Its inputs are
  the thread, the message answered, `reply_all` and `from_only`, all
  read from the item's arguments at review and again at release, so the
  two evaluations differ when the thread has moved, or when the draft's
  own arguments were changed in between (`mecha outbox edit --json`
  replaces them whole, `reply_all` and `message_id` among them; the
  card's Edit changes the body alone). Both are refused, and the
  refusal's words have to be true of both: it says what the reply was
  approved to reach and what it would reach now, and does not say the
  thread moved. (#1083's sentence says "the thread as it is now"; a
  follow-up rewords it.) The rule answers the sender (and with
  `from_only`, the sender alone), or the target's To when the target is
  the owner's own message (its Cc only on reply-all), keeps everyone on
  for reply-all, and never addresses the owner, with one exception: a
  note to self, where the owner is the only recipient there is. The card
  says so when the list is the owner alone, since that is what §1's lost
  reply looked like. The rule is `unified.rs`, `reply_recipients`, which
  takes no `from_only`: Outlook's wrapper answers that case before the
  rule is asked, and Gmail reaches it only after `from_only_refusal` has
  ruled out reply-all and the own-message case. So the review and the
  release need one entry for both providers that takes all four inputs,
  and step 1 adds it (`held_recipients`, #1083): the card's read and the
  release's comparison both go through it, or the comparison would check
  one function against another. It does not replace #1057's
  `outlook_reply_recipients`, which takes the same four inputs and
  answers a different question for a reply that is not held: must mecha
  address this one itself, where "no" leaves it to Graph. Both end in
  `reply_recipients`, so there is still one rule. Gmail's reply always
  used the rule. Graph addresses an Outlook reply itself, except in the
  own-message case, where #1057 applies the rule, and when the reply is
  held, where the list compared is the list sent.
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
  agree, the reply goes to exactly that list. Graph's own reply call
  does not take a list: it takes a body and addresses it itself. So on
  Outlook the check is mecha's, on the draft path
  (`microsoft/graph_mail.rs`, `reply_to_only`): create the reply as a
  draft, set its recipients, read them back, refuse through
  `recipients_refusal` when they differ, and only then send. A reply-all
  that is held goes the same way: its list already is everyone, so Graph
  is given the list and is not also asked to reply to all, which it
  refuses together with a named list. Gmail's reply already carries the
  recipients mecha computed.
- **A release that cannot read the thread sends nothing.** Applying the
  rule at release needs its own read of the thread. When that read fails,
  the pinned reply is refused and the refusal says so, on both providers.
  Outlook's read-back would catch an unreadable draft; Gmail has no
  read-back, so the rule is stated here and not left to that.
- **A read that comes back short is a failed read.** Where the rule
  reads the answered message's own To and Cc (reply-all, or the owner's
  own message) and they did not come back whole
  (`Email::recipients_complete`), there is no list: the card shows none
  and offers no Send, and the release refuses. Otherwise the short list
  would be shown as the whole one, approved, and then matched by a
  release reading the same short list, which is the one error the
  comparison cannot see. Outlook already refuses this for the owner's
  own message; `held_recipients` refuses it on both providers.
- **A held reply goes where the message asks for replies** (D9). Where
  the answered message has a `Reply-To` that is not its sender, the held
  list answers that address, as every mail client does and as Graph does
  for an Outlook reply it addresses itself. Reply-all keeps the
  message's other recipients and not its sender. The owner's own message
  still goes to its recipients, and `from_only` still answers the sender
  alone. Only a held reply follows it, because only a held reply has had
  a card show its list: an unheld one is addressed as today, and a
  `Reply-To` is text a sender chose that no authentication covers. One
  that does not read as an address leaves no list: the card offers no
  Send and the release refuses, since answering the sender instead would
  be a guess. The card says when the reply goes to a `Reply-To` and not
  the sender (`follows_reply_to`). On Outlook the address is Graph's own
  `replyTo` property, not the header, which carries no completeness
  guarantee. `Email::reply_to` is the header on both providers until
  #1083, which selects Graph's property and fills the field from it on
  Outlook; Gmail's read returns every header, so its field stays the
  header. #1083 and #1085 build it.
- **The pin never chooses a recipient.** The reply tools have no recipient
  field today, so a model cannot name who a reply reaches, and that stays.
  Unless the owner changes them (below), recipients come from mecha's rule
  over the thread. The pin is only compared with them, so whoever writes
  one, a model included, can cause a refusal and nothing else. That is the
  property `expect_from` has.
- **The owner can change who a reply goes to, on the card** (D5). To and
  Cc on the web card are editable. The owner's list replaces the rule's
  result: the reply stays in its thread and goes to exactly that list. On
  Outlook that is the same draft path as above, and on Gmail the reply's
  own headers. A list with no To is refused: the card does not save it,
  and a release given one refuses with words of its own on both
  providers. Today Outlook's `recipients_refusal` would refuse it as a
  mismatch, which is not what happened, and Gmail would send a reply
  with an empty To.
- **The owner's list is in the draft's arguments, and only the owner's
  edit writes it** (the owner, 2026-12-15: "I want it fixed properly").
  It is one key in `args`, `recipients` (`{"to": [..], "cc": [..],
  "answers": {"id": .., "from": ..}}`, the last being the message the
  card showed it answering, below), so a draft the owner re-addressed
  differs from what the model drafted in the one place every reader
  already looks: `args` against `args_before`. The reply tools' schemas
  do not list it, so no model is shown it. What keeps a model from
  addressing a reply with it is the release, which honours the key only
  when three things hold: the key is not in `args_before` as it stands
  in `args`, so an edit put it there and the draft was not staged with
  it; the draft's edits were the owner's own (`edited_by() ==
  Some(Actor::Owner)`); and the release itself is stamped
  `Actor::Owner`. The first is needed beside the stamps: a model that
  staged the key has it in both, and the owner then fixing a word in the
  body would stamp the draft as the owner's edit without the owner
  having typed a recipient. `mecha outbox edit` can reach `args` from a
  run's shell, and that edit folds the stamp down (`Actor::least`), so
  it fails the same test, for §3.6's reason: a run that can reach the
  command must not be able to address a reply. The test is not
  `OutboxItem::owners_edit`, which also asks `resolved_by`: that is
  written only after the send, so on a pending draft it is always false
  and would refuse every list the owner set. A draft that fails the test
  is refused whole, not sent to the rule's list, since what the card
  showed is then not what would go. So that a model cannot stage a reply
  the owner can only reject, step 2 also refuses the key at staging, as
  #1083 refuses `expect_recipients` there (`release_only_at_staging`,
  which then takes more than one name); a draft staged before that is
  the one case left to reject by hand.
- **The card writes the list only when the owner changed it.** A card
  that saved the list it was showing would put the key on every web
  release: each would read as edited (`OutboxItem::edited`), none would
  be an unchanged release or an example of good writing, and, worse,
  each would arrive at release with an owner's list and so skip the
  comparison with the thread, which is the check this section adds. So
  the key is written only when the list differs from the rule's result,
  and setting it back to that result removes the key and does not save
  a copy. A release with the list untouched carries the pin and nothing
  in `args`.
- **An owner's list stands in for the pin, and is not one.** The two have
  opposite trust: the pin is compared and never chooses, so anyone may
  write one; the owner's list chooses, so only the owner's own act writes
  it. `approve --expect-recipients` is always the pin, and never names who
  a reply reaches, whoever passes it. With an owner's list set, the
  release sends to that list and makes no comparison with the rule's
  result, since the owner chose to differ from it. That removes the one
  check that would notice the thread moving, and `expect_from` does not
  stand in for it: only a mail rule writes that reliably (`rules.rs`). A
  model may set it on its own reply (§2), so nothing guarantees one is
  there. Where one is, it is checked as it is today, beside the message
  the owner's edit records. So the owner's edit also records the message
  the card showed it answering (its id and its sender, from the same read
  that gave the list), inside the same `recipients` value so that the one
  exclusion below covers it and no sender's address reaches the miner,
  and the release refuses when the reply would now
  answer another message. Without that, a reply would go to the owner's
  list threaded under a message they never saw, which is §1's failure with
  the recipients fixed and the target moved. The card can name the
  recipients without a read, so a failed read does not remove Send from a
  draft whose list the owner set. The release still has to find the
  message it answers, and refuses when it cannot.
- **Every reader sees a re-addressed draft as changed, without being
  told.** Review found ten places that ask whether the owner changed a
  draft, and with the list kept outside `args` each would have called a
  re-addressed reply "sent unchanged" and needed its own fix:
  `appraisal.rs` (twice, one an inline comparison), `success::derive`,
  `attempts.rs` (`Draft::of`), `brief/attempts.rs` (`act_of`),
  `forecast::observe`, `appraisal_store::observe`, `distill.rs`,
  `OutboxStore::record_outcome`, and `mecha-mail`'s `rules.rs`
  (`Mailbox::staged_fate`, the mail rules' ledger), with
  `ensure_prediction_ready` and `prediction_resolution` asking the same
  of a forecast (the first of them refuses the release of a guided draft
  that changed since it was assessed, as it does for a reworded one,
  with words that do not mention recipients). (`comparison.rs` names a
  released-draft validator in a comment on `Validator::ReleasedDraft`;
  no such function exists and nothing writes that variant, so there is
  no reader there to fix.) Each asks through `edited`, `owners_edit`,
  the two fields directly, or `writing_outcome` (below), so with the
  list in `args` each is told the draft changed with no change of its
  own, and so is a reader not written yet. That is the reason for the
  choice: the record says what happened, and no reader has to know about
  recipients to read it truly. The protection from replacement (§3.6)
  reads `edited` too, and needs nothing more.
- **One word for the outcome, and each reader of it named.**
  `OutboxItem::writing_outcome` says `SentEdited` for a draft whose
  arguments changed. A draft whose only change was its recipients gets a
  word of its own, because the model's writing went as written and the
  owner changed who it went to, which is not a correction of the
  drafting: `writing_outcome` compares the two with the recipients key
  left out. That word is the one place a reader has to know about
  recipients, and several readers would not be told of it, so step 2
  changes them. `brief/attempts.rs`, `act_of`, and the drafting verdict
  in `appraisal.rs` both match `(writing_outcome(), status)` behind a
  wildcard arm: `act_of`'s is `return None`, so a re-addressed draft the
  owner released would be reported to a later run as no act at all, and
  the verdict's skips it by luck rather than by an arm. Both name every
  word in place of the wildcard (the status beside it is text, so a
  catch-all stays for a draft with no word, `(None, _)`), so the new
  word and any later one is a build error there, and each gets its arm:
  released, for `act_of`; no drafting verdict, for the appraisal. The
  third is `attempts.rs`, `Draft::of`, which reads no word at all: a
  sent draft the owner edited is `Act::Edited` with the changed keys,
  and `of_drafts` turns that into "not good enough" with the fields
  named. Unchanged, the next run would be told its draft was not good
  enough and that `recipients` was what it got wrong, which is the
  reading the new word exists to prevent. `Draft::of` asks the word and
  files a draft only re-addressed as an act that is not a bad one.
  `OutboxItem::drafting_verdict_signs` reads `edited` for a sent draft
  too, but its only caller is the appraisal's match above, whose new arm
  comes first, so a re-addressed draft never reaches it. It is changed
  to read the word as defence against a later caller, and has no test,
  since none could fail on the old behaviour. Two more compare the word
  by `==`, so the compiler does not find them either:
  `success::derive`'s `sent_unchanged` filter, which picks the drafts
  kept as examples of good writing, and
  `OutboxItem::owners_unchanged_release`, which `derive` and
  `attempts.rs` (`Draft::of`) gate on. They answer different questions,
  and the document answers both. A draft the owner only re-addressed
  went out as the model wrote it, so its body is still an example of
  good writing, and `sent_unchanged` takes the new word as well as
  `SentUnchanged`. The owner did act on it, so it is not an unchanged
  release, and `owners_unchanged_release` stays `SentUnchanged` alone.
  So `derive`'s own gate, which asks `owners_unchanged_release` after
  the filter to keep only the owner's releases, asks who released it
  instead (`resolved_by() == Actor::Owner`), or a re-addressed draft
  would be listed as released by an actor the build cannot read.
  `WritingTally::of` and `distill.rs` already match every word, so they
  are build errors as they stand. `WritingTally::of` counts the new word
  as unchanged: its rate is the share of sent drafts whose writing went
  out as written, whoever released them, which is the question
  `sent_unchanged` answers. Every reader that asks only `edited`
  or the two fields is told the truth either way.
- **A reply's owner-set list never becomes text for a model or the
  graph.** Five places render a draft's arguments as text, and each
  would carry the list: in `mecha reflect`, `outbox_intervention`'s
  `context`, its `text` (the diff of `args_before` and `args`) and its
  `aftermath` (the whole edited `args`), and `rejection_intervention`'s
  `context`, reached by a draft the owner re-addressed and then rejected
  with a reason; and in `distill.rs`, the sent arm that writes that diff
  into an episode staged to the knowledge graph, which is where a draft
  both reworded and re-addressed lands once it is past the files arm.
  All five go through `carried::without_files` today so that a file's
  path or hash never becomes such text, and the same reason applies to
  an address. So the key is not left out at one site: one function gives
  a draft's arguments as words, with the pins and the recipients key
  both gone, and those five and `OutboxItem::mineable_as_writing` call
  it. A reworded and re-addressed draft is then mined and distilled for
  its wording alone, and one only re-addressed is not mined. One more
  use is a comparison and not text: `distill.rs`'s "the owner changed
  the files it carries" arm, which is taken when the two sides are equal
  once the files are left out. A reply carries files, so the owner can
  change its files and its recipients both. Compared with
  `without_files` alone, that draft fails the guard on its recipients
  and falls to the diff arm, whose diff has neither in it, so the
  episode would say the owner edited it and show an empty edit. That
  comparison uses the one function too: the draft is then filed as a
  change to its files, which is true. This is about a reply's list only.
  A new mail and a forward carry `to` and `cc` in their arguments as the
  tool's own fields, their Edit is unchanged, and an owner's correction
  to one is mined today and still is; that is out of scope here.
- **The pin travels beside the arguments, not in them.** It is the
  release's own input (`mecha outbox approve --expect-recipients`), handed
  to the send and never stored in the draft or anywhere on the item. It
  reaches the mail server as an argument of the call the release makes
  (`expect_recipients`, #1083), which only a release may set: the harness
  refuses it on any other call and stages no draft that carries it, and
  the server takes it without listing it in the schema a model is shown.
  The owner's list is in `args` because it is a change to the draft; the
  pin is not, because it is not one. Written into `args` the pin would
  make every web release count as edited (`OutboxItem::edited`), and the
  owner's unchanged release would stop being recorded as one.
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

**How much of this exists.** Since #1057, `reply_to_only` and
`recipients_refusal` take a To and Cc set and compare as sets (`Exactly`),
and `OutlookProvider::reply` still refuses a named list together with reply-all,
which a held reply-all never asks for (above). Step 1 builds on that and
adds: the pin as the release's input, handed to the mail server with the
call; the comparison on both providers; the read behind the web card; and
the result line. It is #1083 and #1085.

### 3.6 A new draft replaces the one it revises

When a chat stages a draft through the same tool, to the same thread and
answering the same message (or, for a new mail, the same sending
account, recipients and subject), while an earlier one from that same
chat is still waiting, the earlier one is the **older version** of a
pair. The match is by tool, not
by the page's kind: a reply and a forward on one thread are both "mail" to
`kindOf`, and they are different acts to different people. The same is
true of two replies that answer different messages on one thread: §3.5's
rule reads To and Cc from the message answered, so their recipients can
share nobody. So a reply matches on its `message_id` too, and two that
name none match, since both then answer the newest; so do `reply_all`
and `from_only`, which change the list the same way. A new mail matches
on its `account` for the same reason, and two that name none match:
which mailbox a mail leaves from is part of what the act is. The
surfaces that list drafts show the pair together, newest first.

**The release is where it is enforced.** Staging takes no lock, so that the
agent loop never waits on a review session (`outbox.rs`), and that stays.
The match is computed by `mecha outbox approve`, under the store's lock:

- Releasing the **newer** draft closes its older waiting versions in the
  same write, **when the release is the owner's own act** (`Actor::Owner`).
  That write is the one that records the newer draft as sent: a release
  that fails closes nothing, so the owner is never left with neither.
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
  same reason as the bullet above. On the web that option is a control
  on the older card where the pair is listed ("send this earlier version
  instead"), which makes the owner's own release. Without it a run that
  staged a revision would have made the owner's pending act harder: the
  version they had already read could then be sent only from a terminal.

Every surface releases through `approve`, so this holds for the terminal,
Slack and the call as well as the web page. A rule applied only where
drafts are listed would leave the older version sendable from everywhere
else, which is how §1's wrong version went out.

**A draft the owner has edited is never closed for them.** Their
corrections are the difference between `args_before` and `args`
(`OutboxItem::edited`), and that difference is also what `mecha reflect`
mines. Closing it would lose the work and the evidence, which is §1's
second failure arriving another way. A recipient list the owner set
(§3.5) is a correction too, and it is in `args`, so `edited` sees it.
That matters twice here: a draft with an owner's list no longer takes
its recipients from the thread, so the match above no longer says the
two drafts go to the same people. Releasing the newer draft leaves an
edited or re-addressed older one waiting, marked as an earlier version,
and the owner picks.

**No new status word.** `status` is a bare string in an append-only store, so a
fourth word would be read by code the compiler cannot find. The store
already has what is needed: a draft that is `rejected` by someone other
than the owner. Three readers already tell it from the owner's verdict.
`drafting_verdict_signs` does not count it, nothing mines it as the owner's
words (`OutboxItem::rejection_reason` gives the owner's only), and
`forecast::observe` records `Unknown`. A fourth is safe for another
reason: the anticipation (`prediction_resolution`) resolves any `rejected`
as `Abandoned` without asking who closed it, and an abandoned action is
not a calibration point either way, so replacements land in that unscored
count and move no score. So an older version is closed as `rejected`,
stamped as the
harness's act (a new `Actor` word, which an older binary reads as
`unknown`, and `unknown` already signs nothing).

**Six readers do not, and step 6 has to change them.** None is a build
error. A workflow does not read the item: `Workflow::observe` copies the
draft's status word into `observed`, and three readers match that copy
by its literal text. So the copy is where a replaced draft gets a word
of its own (`replaced`), and all three are named here because the
compiler finds none of them. `actions_resolved` matches a closed list of
words, so a new word reads as unresolved until it is added, and the
workflow could never be resumed: step 6 adds `replaced` to that list,
since the draft needs nothing more from the owner, whose release of the
newer version is what closed it. `waiting_for`
(`mecha-cli`, `commands/workflow.rs`) tells the owner "A draft or
question was declined" for `rejected`, and says for the new word that a
newer draft was sent in its place. `Workflow::section` has no case of
its own and follows `actions_resolved`. A build from before the word
reads it as not resolved, which is the safe direction.
`distill.rs` writes the episode for a rejection that is not the owner's
and has no reason as "it was rejected", so a replaced draft would enter
the knowledge graph that way. (Once `rejection` yields the new case,
below, the draft reaches the arm that prints the case's word instead;
the episode still needs a sentence of its own.)
`backlog.rs`, `outbox_depth` counts any `rejected` as the owner having
given up on a commitment. And `brief/attempts.rs`, `act_of` (the
`OwnerAct::DraftRejectedNotOwners` case, worded by `act_words`) tells a
later run "draft rejected" for any `rejected` that is not the owner's, in
the brief that says what the owner made of what the assistant tried.
These three must tell the harness's close from a decision: the backlog
by not counting it, the other two by saying it was replaced. The front
door already keeps the rows it closes with nobody deciding out of that
count (`backlog.rs`, `frontdoor_given_up`).

The fifth is the surface §1 is about. The chat's own line for a draft it
staged (`chat-drafts.js`, `draftedLine`) is built from the bare status,
and says "not sent — rejected" for any `rejected`. A replaced draft is
always one the same chat staged, so without a change that chat would
say the owner rejected something they never saw. The server carries the
mark into the list the chat reads (`review.rs`, `chat_drafts`), and the
line says the draft was replaced by a newer one.

The sixth is the one the rule hits hardest. `appraisal_store::observe`
files a model's draft rejected by anyone but the owner as an act it
cannot read, and an unread act at or before the first readable one makes
the whole observation `Unknown`. The close is written with the owner's
release of the newer draft, a moment apart at most, so a close stamped
first would discard the act that caused it: the owner's release, for
the staging session's expectation. Which of the two is stamped first is
the store's order of writes and nothing the rule should lean on. So
this reader skips the harness's close. Its own comment says why a
non-owner act is not skipped in general: a run could resolve its own
draft and turn the owner's silence into "no act". That does not apply
here, because the stamp is written only inside the owner's own release,
which no run can make.

One more to check in that step: `frontdoor.rs` sends a request back to be
triaged again when its newest draft is `rejected`, and picks the newest by
id. A replaced draft is older than its replacement, so the order saves
it, except for two drafts staged in the same second: ids resolve to the
second, and a replaced draft carries no reason, so on that tie the
request would go back to triage as "the draft was rejected" when its
replacement was sent. The id order is not leaned on: step 6 has
`frontdoor::reconcile` leave out any draft whose replaced-by field is
set before it picks the newest. `followup::measure`
files a resolution that is not the owner's as unknown, which is correct
but not wanted here: a follow-up whose draft was replaced and whose
replacement the owner released would read unknown for the close and
released for the send. Step 6 has it skip the harness's close for the
same reason as the sixth reader, so the owner's release is what counts.

**Why it was closed is a typed word, not a reason.** A reason on a
rejection that is not the owner's is never shown: `Rejection::word` is
fixed harness text with no byte of the reason, so a reason string saying
"replaced" would reach the owner as "not recorded as the owner's own
words". And `OutboxItem::rejection` returns nothing at all for an item
with no reason, before it looks at who closed it. So the item records the
id of the draft that replaced it in its own field (absent on every item
already in the store, so it defaults), no reason is written,
and `rejection` reads that field first: a replaced item yields a new
`Rejection` case whose word is "replaced by a newer draft". That is what
every surface shows. (`rejection` answers only for a message a model
wrote. That is every draft this rule can match: the match is on a mail
tool's thread or recipients, so it is a message, and a chat's own. A
draft the compose form stages is the owner's after step 5 (§3.2) and
has no drafting chat at all, so nothing can pair with it and it is
never closed without a word.) The new
`Actor` word also has to be placed in
`Actor::least` (`closure.rs`), which spells out every pair so that a new
one is a build error and not a silent default. So does the new
`Rejection` case, where `mecha-cli`'s `commands/sessions.rs` matches
every case to count rejections it cannot attribute.

**What it costs, and what it does not.** `forecast::observe` looks at the
patience window before it looks at the status. A draft replaced inside the
window (48 hours unless configured) ends as `Unknown`, so that forecast
point is lost. A draft replaced after the window is recorded as `NoAct`,
exactly as it would have been with no replacement: the window closed and
the owner had not acted, which was already true before the harness closed
anything. So the harness's close is never scored as an act of the owner's,
and a draft left for weeks counts the same whether or not a newer version
later replaces it. The staging session's expectation is not lost with
it: that reader skips the close, as above, and sees the owner's release.

When the earlier one was **already sent**, nothing is closed. The new
card says an earlier version went, when, and to whom, so the owner knows a
second mail will be sent.

There is a third state: an earlier version whose release was pressed and
whose delivery never resolved (`OutboxItem::delivery_uncertain`). It is
still `pending`, so it matches, and it cannot be closed: the store
refuses to reject a draft that may have gone (`ensure_delivery_ready`),
and closing it would say it did not. It is left waiting with its
uncertainty on it, as an edited older version is, and the new card says
an earlier version may already have gone. The close is never what stops
the owner's release of the newer draft: an older version that cannot be
closed is skipped, and the send goes on.

### 3.7 One count on the way in

Home's link follows the page to Mail (§3.4). Each tab that holds drafts
shows its own count, so a waiting draft is visible from the tab the owner
is on.

## 4. Not in scope

- Auto-sending anything. Every release is still the owner's act, and
  Send on the compose form (§3.2) is one.
- Expiring a draft by age. The drafts waiting today are cleared by the
  owner, by hand (D6).
- A second store, or a release path outside `mecha outbox approve`.
- Changing what is routed through the outbox.
- Slack and the TUI. They keep their review as it is.

## 5. The owner's rulings, 2026-12-14

| | Question | Ruling |
|---|---|---|
| D1 | Do mail drafts appear in the Mail tab as a Drafts list, on their thread, or both? | Both. |
| D2 | Does mail written in the Mail tab need a second tap to send? | No. It sends when the owner presses Send; a second tap is confusing (§3.2). Recommended otherwise, and overruled. |
| D3 | When the owner sends a revised draft, are its older waiting versions closed? | Yes (§3.6). |
| D4 | Does the outbox page stay under Tasks, as ruled on 2026-12-01? | No. Tasks is to be reworked and the page is in the wrong place. It moves into Mail (§3.4). Recommended otherwise, and overruled. |
| D5 | Should a web card that cannot read a reply's recipients stop offering Send? | Yes, and the owner can edit who the reply goes to on the card (§3.5). |
| D6 | What happens to the drafts waiting today? | The owner clears them by hand, for now. |
| D7 | Does a staged event's ghost open its review card on the calendar, with Send inside it? | Yes, after mail (§3.3). |
| D8 | (2026-12-15) Ten readers misread a re-addressed draft as unchanged: fix each, or change how the owner's list is kept? | "I want it fixed properly" (§3.5). |
| D9 | (2026-12-15) Should a held reply go to a message's `Reply-To` when it has one, with the card showing that address before Send? | "Reply-to" (§3.5). |

Seven readings of these rulings are this document's and not the owner's
words, and each is cheap to change before its step is built:

- D2 is applied to the compose form, which the owner has read. A reply a
  model drafted still shows on its thread first, with one Send there.
- D3 is built with the limits §3.6 gives it: one chat and one thread, the
  owner's own release only, and never closing a draft the owner edited.
- D4 leaves what is not mail listed in the moved page under its own kind.
- D5 says Send is not offered when the recipients cannot be read. §3.5
  keeps Send on a draft whose list the owner set, since there is then no
  list to read: the owner named it.
- D2's one press is not scored as a model's draft sent unchanged, even
  when "write it for me" filled the body (§3.2).
- D8 is read as keeping the owner's list in the draft's arguments, so
  that every reader, including one not written yet, sees a re-addressed
  draft as changed without a fix of its own; the learning miner alone
  leaves it out (§3.5).
- D9 was asked of a held Outlook reply and is applied to a held reply on
  both providers, which is every reply a card shows. An unheld reply is
  addressed as today: Gmail's to the sender, Outlook's by Graph, which
  follows a `Reply-To` with nothing showing it. That difference is not
  closed here.

## 6. Build steps, each its own pull request

1. **Recipients on the review and held at release** (§3.5), on both web
   cards as they are today. First, because it is the one that stops a
   wrong send. The card reaches the rule through a command and a route,
   never a tool: `mecha-mail reply-recipients`, behind the server's
   `/api/outbox/{id}/recipients` (#1083, #1085). `mecha outbox show`
   stays a store read.
2. **Recipients the owner can edit** (§3.5): the `recipients` key in
   `args`, release-only as `expect_recipients` is; the release's refusal
   of a key no owner's edit wrote (absent from `args_before`, and both
   stamps the owner's); the control on the card; the message
   the edit records; `writing_outcome`'s word for a draft only
   re-addressed, with its arm in `distill.rs`, `act_of` and the
   appraisal's drafting verdict, their wildcards removed, and in
   `attempts.rs` (`Draft::of`), `success::derive`'s `sent_unchanged`,
   `WritingTally::of` (counted as unchanged) and
   `drafting_verdict_signs`;
   and the one function every text of a draft goes through, in
   `mecha reflect` and `distill.rs`, leaving the key out. A test
   per reader named in §3.5 shows a re-addressed draft read as changed,
   so that the reason for the choice is measured and not only argued,
   and one shows a draft both reworded and re-addressed with no
   address in any text `mecha reflect` builds from it or in the episode
   `distill.rs` writes. A web release with the list untouched is
   unedited and still makes the comparison; a draft staged carrying the
   key is refused at staging.
3. **One card, and drafts on the thread in the Mail tab** (§3.2), with the
   outbox's verbs.
4. **The outbox page moves into Mail** as its Drafts list, with the tab's
   count, Home's link, the old address, and `ARCHITECTURE.md` §The task
   board's text (§3.2, §3.4, §3.7). The page is a core store's and the
   tab is an optional feature's, so this step walks `ARCHITECTURE.md`
   §Features, *Adding a feature* for the moved view (#654 missed one
   entry there, and a deep link with the feature off showed a raw error).
5. **Send on the compose form sends** (§3.2), through the hold, with a
   test that the release is stamped the owner's and that nothing a model
   wrote reaches the recipients. Its first part is separate and can land
   before the rest: `mecha mail compose` stages the owner's own mail
   under the owner's `Author` word, for the form and the terminal, with
   `review_policy::staged_since` naming that word, and a test that its
   release signs nothing for drafting and that `/review` still lists it.
   The other tests of a draft's author ask for a model's and leave the
   owner's mail out, which is right for each; the comment in
   `commands/outbox.rs` that says a harness-authored card is what the
   miner never sees then covers the owner's own mail too, and says so.
6. **Replacement** (§3.6): the rule in `approve`, the harness's stamp, the
   paired listing with its "send this earlier version instead", the "an
   earlier version went" line, the six readers that count any
   rejection as a decision (the chat's own line among them, and
   `actions_resolved`'s list of words, which gains `replaced`), and the
   follow-up measure.
7. **The review card opened from the calendar's ghost** (§3.3), with the
   calendar's own next step.
