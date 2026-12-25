---
title: Documents
sidebar_position: 3
description: Google Docs, Sheets and Slides under drive.file — a grant that cannot reach a document nobody handed it.
---

# Documents

mecha can create, read, edit and trash Google Docs, Sheets and Slides. The
interesting part is not the tools; it is what the grant behind them **cannot**
do.

## The scope is the security model

Google offers several ways to reach a document, and they are not priced alike:

| Scope | Tier | What it costs you |
|---|---|---|
| `drive.file` | **non-sensitive** | nothing |
| `documents`, `spreadsheets`, `presentations` | sensitive | a verification review, and no publishing until it passes |
| `drive`, `drive.readonly` | restricted | verification **plus a paid security assessment, re-done annually** |

mecha uses `drive.file`, and not only because it is free. `drive.file` covers
**files this app created, or that you explicitly handed it** — nothing else.
A document nobody gave mecha is not reachable, and no instruction inside a run
can make it reachable.

That is the same shape as the path jail: a boundary you can verify by reading
a scope string, rather than one that has to keep being true in every future
diff. Every other option asks the model's tool surface to be trusted with your
whole Drive and then constrains it with prompting and approvals.

## Two ways a document gets in scope

**Creating it.** Anything mecha creates is in scope permanently, with no
further step. This is the common case and it costs nothing.

```
mecha-docs auth            # consent once
```

`auth` opens Google's consent page in your browser. With no `--client-id` it
signs in with mecha's own Drive app, a Google project separate from the mail
one, so revoking documents never takes mail with it, and the reverse. It asks
only for `drive.file`, which Google classes as non-sensitive. If Google ever
shows an "unverified app" screen, choose **Advanced**, then continue. Your own
Desktop-app client still wins: `--client-json` with its
downloaded file, or `--client-id` and `--client-secret`.

Every `mecha-docs` command takes `--account <NAME>`, which grant to use —
`personal` when you leave it out. There is no positional account name:
`mecha-docs auth --account work` is a second, separate grant stored under
`~/.mecha/docs/work/`.

**Handing it over.** An existing document is adopted through Google's real
file chooser:

```
mecha-docs pick            # opens the chooser; you choose
mecha-docs list            # what mecha can reach, read back from Drive
```

The choosing happens in Google's UI, outside the model's context window —
nothing a document says can cause more documents to be picked.

Two limits worth knowing before you plan around them. Picking is
**per-document**: choosing a folder puts the folder in scope, not the files
inside it. And there is no way to widen scope from inside a run; `pick` is a
command you run, deliberately.

### Headless machines

Both flows need a browser *somewhere*, and there is deliberately no
device-code option — Google's device flow refuses the client type the file
chooser requires, and two clients would hold two disjoint sets of files, since
a `drive.file` grant belongs to a *(user, client)* pair.

`--paste` covers it instead, and covers it better than a tunnel would:

```
mecha-docs auth --paste
```

It prints a URL, you open it on any machine, and you paste back the
`127.0.0.1` address the browser lands on — which it displays in full even
though nothing is listening. No tunnel, no forwarded port, and no browser on
the machine holding the grant.

### Without leaving the session

`/docs` in the [TUI](/docs/features/interfaces) is that same split flow with
the copying done for you. It lists what is in scope, and:

| Key | What it does |
|---|---|
| `enter` | put a reference to the file — kind, name and **id** — in the message box |
| `p` | pick: fetch a chooser link and open the picking pane |
| `y` | copy the selected file's link to your own clipboard, over OSC 52 |
| `r` `a` | re-read what is in scope · next account |

The picking pane shows the authorization link and takes the redirect address
back, so the two halves of `--url` / `--redirect` happen without a second
terminal. `s` shows the link alone at column 0 to select with the mouse, `o`
hands it to `$BROWSER` when the browser is on this machine, `y` copies it over
OSC 52, and pasting the address the browser landed on fills the field —
whitespace stripped, because a wrapped address bar copies with newlines in it.

Two things it does not do, both deliberate. **The picking still happens in
Google's own UI**, outside this process and outside the model's context — a
modal that picked *for* you would be an argument for widening the scope this
page is about. And **`enter` writes into the input box rather than sending
anything**: the point of seeing the list is to be able to ask about a document,
and the id is the only part of a reference a person could not have retyped.

Every action is a `mecha-docs …` child process, so nothing the modal can do is
missing from the command line — which is what lets a trigger or a script do it
too.

## The tools

**The tools need the `docs` switch in [`[features]`](/docs/reference/configuration#features)
as well as an `[[mcp]]` entry** — an absent switch is off, and with it off the
server is not started however it is configured. `mecha features enable docs`
writes the switch (or say yes when `mecha setup` offers it) and, where no
entry runs `mecha-docs` or is called `docs`, the entry below, with the three
edits by file id in an `[outbox]` when you have none ([below](#four-capability-quadrants));
an entry or `[outbox]` you wrote is only named, never edited — except that one
running a `mecha-docs` from another build has its `command` pointed at the
matching one. It builds `mecha-docs` with the mail servers, from the same
source as your `mecha`;
`mecha-docs auth` stays yours.

```toml
[[mcp]]
name = "docs"
command = "~/.cargo/bin/mecha-docs"

# A shared document is other people's words, and a comment is an injection
# vector invisible in the rendered page. Reading must arm the interlock.
[mcp.capabilities]
untrusted_input = true
```

| Tool | |
|---|---|
| `docs_list` | everything mecha can reach |
| `docs_read`, `sheets_read`, `slides_read` | read |
| `docs_create`, `sheets_create`, `slides_create` | a new Doc, Sheet or deck, private to you (editing slide content is not yet supported) |
| `docs_revise` | replace exact text or append to a private Doc made in this conversation |
| `docs_append`, `docs_replace` | edit a Doc |
| `sheets_write` | edit a Sheet |
| `docs_trash` | move to the Drive trash |

`docs_replace` is the surgical edit — replace text by quoting it, rather than
by index. When the quoted text is not found it says so and changes nothing,
because a model told "ok" there goes on to describe an edit that never
happened.

## Four capability quadrants

The labeling is the part worth understanding, because two of the four are
easy to get wrong in a way nothing would report.

**Reads** are `readOnlyHint` and deliberately *not* `openWorldHint`. A
document fetch travels only to Google, which already holds the file. But the
contents are other people's words, so the `untrusted_input` override above
makes reading arm the trifecta interlock — exactly as reading mail does.

**Edits by file id** are `openWorldHint`, and this is the leg that is easy to miss:
**writing into a document a third party can read is exfiltration.** It looks
like a local edit and it is a publish, with far more bandwidth than a URL's
query string. So every verb that takes a `file_id` and writes is named in
`[outbox] tools` and stages for your review rather than executing.

```toml
[outbox]
tools = [
  "docs__docs_append", "docs__docs_replace", "docs__sheets_write",
]
```

**Creating a new file is not a send.** `docs_create`, `sheets_create` and
`slides_create` make a file in your Drive that nobody else can read — there
is no sharing verb — and they take no `file_id`, so they cannot write into a
document someone else already reads. They say `openWorldHint: false`
outright, which keeps them out of the interlock even in a conversation that
has read your mail, and they sit with the approver like any other write.

**Fixing a private Doc in the same conversation.** `docs_create` gives that
conversation an edit key. Only `docs_revise` accepts it. Resuming the
conversation keeps the key available while the account still has its record
among the last 512 creations. Keep the original transcript private. Anyone
with a copy of the key could use it with that account.

Before each edit mecha asks Drive to confirm you own the Doc, it is outside
the trash, sharing is off, the sole permission is yours and every returned
revision is unpublished. Missing answers or more pages mean the edit needs
review. Sharing or publication can change in the short time between those
checks and the write. For any other edit, `docs_replace`, `docs_append` and
`sheets_write` still wait for you. The review shows the change and links back
to the task when available.

To allow creation and private revisions without asking, add a rule per tool.

```toml
# An `allow` must carry an example; these calls have no command to match,
# so any plain word proves the rule loads.
[[rule]]
tool = "docs__docs_create"
decision = "allow"
match = ["create"]

[[rule]]
tool = "docs__docs_revise"
decision = "allow"
match = ["revise"]

[[rule]]
tool = "docs__sheets_create"
decision = "allow"
match = ["create"]

[[rule]]
tool = "docs__slides_create"
decision = "allow"
match = ["create"]
```

**`docs_trash` is neither**, and must not be added to that list. It moves your
own file to your own trash and reaches nobody, so routing it through the
outbox would make review circular — a queue you clear in order to fill
another. But it is not `readOnlyHint` either, or a read-only unattended run
could empty a folder at seven in the morning. It carries `destructiveHint`
alone and sits with the approver. This is the same quadrant `mail_triage`
occupies.

There is **no permanent-delete verb**, and **no sharing or permissions verb**.
`drive.file` would permit both. Trash is reversible where delete is not, and
changing who can read a document is the one action where a successful
injection costs the whole corpus rather than one file — so the boundary there
is the tool surface, and a test asserts the absence.

## Where the credential lives

```
~/.mecha/docs/<account>/oauth.json
```

Its own root, not beside the mail grant, though it is the same type with the
same refresh lifecycle. `mecha doctor` reads every `oauth.json` under
`~/.mecha/mail/` *as a mail grant* and checks it covers that provider's triage
scope — so a `drive.file` credential living there would be reported as a
broken mail account, a finding that names the wrong subsystem. Share the type,
never the namespace.

## Using your own Drive client

**Optional.** `mecha-docs auth` signs in with mecha's own Drive client, so a
first sign-in needs no Cloud project at all. This section is for anyone who
would rather consent to a client they registered themselves, then pass it with
`--client-json` (or `--client-id` and `--client-secret`). Keep the
*(user, client)* rule above in mind: a grant through your own client cannot
reach files you picked through mecha's, and the reverse.

One project, one **Desktop-app** OAuth client, `drive.file` as its only scope,
published to production. Because the scope is non-sensitive, publishing needs
no verification and no assessment — and publishing is what removes the
seven-day refresh-token expiry that Testing status imposes.

One trap: the console may show a banner reading *"Your app requires
verification"* on a project with no sensitive or restricted scopes at all.
That is **brand verification** — a separate, lighter track that only governs
whether your app's name and logo appear on the consent screen. It blocks
nothing. Do not answer it by submitting for review; check the Verification
Center's two cards instead, where *Data access status* will say verification
is not required.
