# The vault and the vendor browser — design

**2026-12-28.** Rung 3 of §6 is implemented for enrolled sites.
The harness checks Gmail messages. Outlook cannot establish that all
headers were read. The scripted checks cover §9 step 3, with the live
three-day gate still open. Invoice recipes have no such handoff yet.

**2026-12-12.** What is being designed: mecha signs in to a vendor's API or
website on the owner's behalf and brings back an invoice as a PDF, with the
sign-in secret held where no model and no tool can read it. Three parts: a
**vault** that keeps secrets and only ever *uses* them, a **vendor service**
that drives a browser through a recipe the owner installed, and one typed
tool, `invoice_fetch`, that a run calls.

**Step 1's code is merged (2026-12-14) and its gate is not passed.** The
vault at rest, the fetch by API, the relay, mecha's `invoices` feature,
the statement mark and its panel in the mail reader are on main;
`HISTORY.md` says which pull request holds what, and `ARCHITECTURE.md`
§The vault says what each holds. It was installed on 2026-12-14 and a
real invoice has been fetched by the owner's own command, but not in a
chat. Of step 2, the browser service and the fill are built, for signed-in
sites; no invoice recipe is. `HANDOFF.md` has what the gate needs.
§9 is the order; §11 holds one question, O12; §12 is the vault on a
Mac. This is the design
`GITHUB-DASHBOARD-DESIGN.md` G9 and §8 were waiting for, and that file's
collector becomes a later client (§10).

The case that asked for it: a monthly expense reconciliation, run from web
chat, stalled on receipts that exist only behind a vendor sign-in. The same
few vendors recur every month.

---

## 0. Rulings

Taken by the owner on 2026-12-12, in the session that produced this file.
The owner's words are quoted; the reading after each is this file's.

| # | Ruling |
|---|---|
| V1 | **mecha signs in and fetches.** "Mecha can sign in and fetch the invoices needed." |
| V2 | **mecha gets its own vault, and the owner puts the passwords in it.** The passwords "are in a password manager. I could put them on a vault if we have one." Read as: build a store, do not adopt a third-party manager (§10). |
| V3 | **It must not need the owner at a browser on the host.** "I don't have easy access to a browser on the host computer." So a hand sign-in is the fallback, never the main route, and when it is needed it happens from the web app (§6). |
| V4 | **The mechanism is the design's to choose**, for vendors that repeat: "It will be common to repeatedly use the same companies each month so whatever you think works." Read as: per-vendor recipes (§5), not a free-driving browser agent. **Reopened on 2026-12-14**: the owner asked for general browsing, and `BROWSER-DESIGN.md` (BR0) is its design. Recipes and this file's two properties stand for `invoice_fetch`; that file is a second thing beside it. |

Taken later the same day. V5 and V6 answer what §11 then asked; V7 was the owner's own:

| # | Ruling |
|---|---|
| V5 | **The harness may read a vendor's sign-in email**, within rung 3's bounds (§6). Asked as O1, when there were four; the owner's answer was "yes". Review added sender authentication and a path, which only narrow it. |
| V6 | **The vault may store an authenticator seed.** Asked as O3; the owner's answer was "yes". The same seed stays in the owner's own authenticator, which keeps working (§8). |
| V7 | **Every key mecha holds ends up in the vault.** "Eventually I would like all keys to be stored in the vault." Read as a direction, not a step of this build: §3's *attach* is designed for it from the start, and §10 gives the order. |

And three more, to questions the review and the research raised:

| # | Ruling |
|---|---|
| V8 | **A passkey is the owner's proof for an install.** Asked as O5; the owner's answer was "Passkeys sound good." It covers installing a recipe and replacing or removing an entry (§3). This file asks for it in a fourth place the question did not name, looking into a vendor's session: the live view (§6, rung 4) and a failure's screenshot (§5). The owner ruled on both later (V16). It rests on V13: with the vault under the owner's own user, a process could change the enrolled key or the recipe files directly and no proof would be asked for. |
| V9 | **Secrets can be added from a page in the browser.** "Adding keys via web service would be nice." Read as: build §3's add page, which the vault itself serves and the web app links to, in the step that builds the settings page, with the terminal command kept. |
| V10 | **A vendor whose only sign-in is a Google account is left to the owner, at first.** Asked as O6; the owner's answer was "Leave Google to me at first then." §10's rule stands without an exception, and "at first" is read as: revisit after the browser route has held for the simpler vendors. |
| V11 | **mecha signs in only when an invoice is needed.** Said on 2026-12-12 in answer to O8: "Well I would prefer to only logon to fetch invoice when needed." Read as: no sign-in to a vendor that has nothing to fetch, which rules out O8's option (c) as first written (every approved vendor, each call). It did not by itself pick among what was left; O8 was rewritten around it and is V12. |
| V12 | **The owner's card statement chooses which vendors are signed in to.** Asked as O8, with three options spelled out; the owner's answer was "C is fine for now". Read as: §7's tool takes a month and no vendor, and the need comes from a statement the owner marked. "For now" is read as: revisit when a one-off fetch with no statement is wanted (§10). |

Taken on 2026-12-13, to the three questions §11 then held and to half of one it gained that day:

| # | Ruling |
|---|---|
| V13 | **The vault runs as a system user of its own.** Asked as O2, with the note that the passkey (V8) depends on the answer; the owner's answer was "Let's use passkeys so whatever makes that work." Read as: yes to the first row of §3's table, with the costs §3 lists, which the owner had asked for the day before; the largest is `sudo` at every update of the vault's binary. The same-user row is no longer an alternative for the owner to pick. It stays in this file only as where a host that cannot give the first row would land, and that case goes back to the owner, since V8 would not hold there. |
| V14 | **Step 1's vendor is the one put to the owner, an API-route vendor.** Asked as O4; the owner's answer named it and ended "first is fine." The name stays out of this file, as does which vendors the owner holds accounts with. It was chosen ahead of step 0's count, which still runs before step 1 is built: a count in which that vendor covers no missing receipt goes back to the owner. |
| V15 | **`gh`'s login moves to the vault after step 1 has held for a cycle.** Asked as O7, put as "after the first step has held for a month, or sooner"; the owner's answer was "Sure". Read as: §10's order stands, a cycle is one monthly reconciliation, and this file's merging moves nothing. |
| V16 | **The passkey also opens the live view and a failure's screenshot.** Asked as the first half of O9, after the owner asked what the two are; the owner's answer was "Yes parsley for live and failures is fine." The owner then wrote "Passkey" and, asked whether that corrected the word or answered for step 1 too, "Typo fix". So: §6's rung 4 and §5's screenshot open only with the passkey, as this file already had them, and O9's second half, step 1's `sudo` approval, was not answered by it; the owner ruled that later the same day, as V17. **Where** changed on 2026-12-23 (`BROWSER-DESIGN.md` BR7): the live view of a site session opens in mecha's chat or task, with the passkey asked for there. |
| V17 | **Step 1 approves an entry with `sudo mecha-vault approve`.** Asked as O9's second half, on 2026-12-12 and again on 2026-12-13, with a recommendation to keep it; the owner's answer was "i give approval for sudo in step 1." So §3's approval at the terminal stands for step 1. That the command stays afterwards as the way back in when a passkey is lost was part of what was asked, and is this file's reading of what the answer covers. |
| V18 | **A vendor's definition is a file root places, not code in this repository.** Put to the owner on 2026-12-13 as the first of three decisions the fetch was waiting on, each with a recommendation; this one read "where the vendor's definition lives (I recommend a root-owned file placed at install, not code in the public repo)". The owner's answer to the three was "Let's go with your recs". Read as: §3's step-1 definition is data the vault reads from a directory only root can write, the approval names the file's contents, and no vendor's name, host or statement descriptor is in the repository (which V14 already asked of this file). |
| V19 | **The owner marks the mail itself as the month's statement.** Asked as O10, with (b) recommended; ruled by the same answer as V18. So §7's mark is on a message, behind the same guard as the mark on a file: mecha's own code fetches that one message, pins its body by hash and reads its table, with no model on the way. |
| V20 | **A charge newer than the list is gathered from mail first, with no sign-in.** Asked as O11, with (b) recommended; ruled by the same answer as V18. So "no statement, no fetch" (§8, §10) stands as written, V11 is untouched, and a receipt already in the mailbox is gathered with the mail tools mecha has. Nothing in this design changes for it. |

Taken on 2026-12-16 (V21) and 2026-12-17 (V22), for the vault on a Mac (§12):

| # | Ruling |
|---|---|
| V21 | **On a Mac the vault's key is a file only the vault's user can read, kept out of Time Machine.** Asked as O13, with (a), the Secure Enclave, and (b), this, laid out. The owner first put two needs: "we need to make sure the agent can access the vault without owner permission and that things work reliably". Asked whether (b) answered them, the owner's answer was "yes". Read as: §12.3's (b), the installer making the key as root into the vault's home and excluding it from backups, the service reading it at every start with no one at the Mac, and a start refused by name for each reason §12.3 lists, an access list on the file among them, which the mode does not show. (a) is not built; it would come back to the owner. |
| V22 | **On a Mac the installer refuses with FileVault off; afterwards FileVault off is warned of, never a refused start** (2026-12-17). Under V21 FileVault is the whole of what keeps the key from a copied or removed disk (§12.3). Put to the owner as a recommendation: the installer refuses unless `--allow-no-filevault` takes the risk by name, an installed vault's start warns on its log, and `mecha doctor` names it, neither refusing, since a start that refused would trade the vault's reliability for a setting that rarely changes. The owner's answer was "yes". §12.2 has what was measured. |
| V23 | **A connector written for mecha keeps its key in the vault, and nowhere else** (2026-12-29). Said when a connector had kept its key in a private file because the vault could not yet do that service's sign-in: "it's confusing if we have many different ways to do this. it's fine if connectors use a different approach, but lets be consistent". Read as: for a new connector V7 is a rule and not a direction, and a sign-in the vault cannot do is added to the vault first. It does not settle §10's item 4, somebody else's server that takes a key in its environment. `CONNECTORS.md` is the checklist. |

The 2026-11-18 ruling was that vault research waits until autonomous work
has a shape, so its use cases are known. The owner asking for it with a use
case is read here as the end of that wait.

## 1. The shape

```
a run ──▶ invoice_fetch(period)                  typed; a month, no vendor, no URL
            │   MCP over stdio, on the turn
            ▼
      a relay                   (a child of mecha, one per build of its tools; holds nothing)
            │   the service's socket
            ▼
      the vendor service        (long-lived; its own process and, on Linux, its own user)
        ├─ API route      vault attaches a token ─▶ the recipe's one host
        └─ browser route  one profile per vendor ─▶ Chrome ─▶ the recipe's steps
              sign-in:  vault fills the form · an emailed link or code · the owner, by live view
            ▼
      PDFs in the chat's folder, and a typed row per invoice
```

A third route needs none of this and comes first: **mail**. A vendor that
emails a receipt is already covered by the mail tools and
`mail_message_pdf`. The order a run tries is mail, then `invoice_fetch`,
and inside `invoice_fetch` the API before the browser, because each step
down is more moving parts for the same file.

Two properties carry the design, and everything in §3 to §7 is one of them
applied:

- **No model reads a secret, a sign-in page, or a vendor page.** The model
  names a month. What comes back is files and typed values.
- **No model chooses a destination.** Which vendors are signed in to comes
  from the card statement the owner marked for that month (V12), and the
  hosts a vendor's session may reach are in the recipe the owner
  installed.

## 2. What was checked first

Researched 2026-12-12; vendor pages change, so a build step re-reads the
one it depends on.

**How other harnesses do it.**

- *Connectors.* A connector in Claude or ChatGPT is a remote MCP server
  that holds an OAuth token and offers typed tools; the model never sees the
  token, and the MCP authorization spec forbids a server passing a client's
  token on. Token brokers (Composio, Arcade, Nango) sell that holding as a
  product. `mecha-mail` is already this shape, run locally. **A connector
  reaches only what the service's API offers**, which is why it does not
  settle this case: most vendors have no invoice API.
- *An agent in the owner's everyday browser* (Claude in Chrome). Every
  signed-in session is in reach of one hostile page, which Anthropic's own
  safety page says, and it needs the owner's laptop open. Rejected (§10).
- *A password manager fills, the model sees a placeholder.* 1Password's
  agent autofill: the desktop app approves, the extension fills, the agent
  receives only success or failure, and it pauses during the fill. Its
  published accepted risks include "the agent acts inside the signed-in
  session". Approval is per session in a Mac desktop app, which does not
  fit a server (V3). browser-use's `sensitive_data` is the open-source
  form: placeholders, secrets keyed by domain, the check made on the
  receiving frame's URL as the browser reports it. Both are the source of
  §3's rules.
- *Hand-off.* Hosted browser products pause at a CAPTCHA or second factor,
  show the live session to a person, and resume in the same session. That
  is §6's last rung.
- *Copying a signed-in session between machines.* Chrome's Device Bound
  Session Credentials tie a session to a key on the device that made it
  (generally available in Chrome for Windows since 2026). A copied cookie
  jar is a route that is being closed on purpose. Rejected.

**What vendors offer.** Five classes, by public documentation:

| Class | Example | Route |
|---|---|---|
| An invoice API, a key in a header | DigitalOcean: `GET /v2/customers/my/invoices/{uuid}/pdf` | API |
| An invoice API, a signed request | AWS: `ListInvoiceSummaries`, then `GetInvoicePDF`, which answers with a short-lived link on another host | API |
| No invoice API found, a password sign-in | OpenAI's platform: the billing history page is the documented place | browser, vault fill |
| No invoice API found, no password at all | Anthropic's Console: an emailed link, or Google | browser, emailed link |
| No invoice API found, the vendor's sign-in is a Google account | Google Cloud's console: invoices are on its Documents page | left to the owner (V10) |

Which vendors the owner holds accounts with is the owner's configuration
and lives in the vendor directory (§5), never in this repository.

**What this machine has.** No TPM, so no key can be bound to hardware.
systemd 255, so `LoadCredentialEncrypted=` works for a system unit with the
host key and `systemd-creds --user` does not exist yet. Chrome is installed
and `mecha-mail` already launches it headless with a profile of its own
(`pdf::browser_args`, a private function). No password-manager command-line tool is installed.

## 3. The vault

**A secret is written once and never read back, by anyone.** The vault has
no verb that returns a value: not to a model, not to a tool, not to the
owner. To see a password the owner opens their password manager; to change
one they remove the entry and add it again. A store that can be read is a
store an injection asks to read, and "the owner may read it" is a verb that
a same-user process can call too.

**What an entry is.** A handle (`<vendor>/<kind>`), a kind (`password`,
`totp_seed`, `api_token`, or `signing_key` for an API whose requests are
signed), a username where the kind has one, **the origins
it may be used at**, and counters (added, last used, uses). The value is
encrypted at rest. Origins are fixed when the entry is made; rebinding an
existing value to a new origin is not an edit, it is remove-and-add with
the value typed again, because "move this password to another site" is the
one edit an attacker wants.

**The vault uses a secret in exactly two ways.**

- *Fill.* It types a `password`, or the current code computed from a
  `totp_seed`, into the focused field of a page, and only when the origin of
  the frame that receives the keys equals one of the entry's origins, as the
  browser reports it. The seed itself is never typed.
- *Attach.* It adds an `api_token` as a header on a request to the entry's
  one host. The caller supplies a method and a path, never a host, **and
  the entry lists the methods and paths it may be used for**, fixed when
  the entry is made as its origins are. An invoice entry lists the two
  reads that fetch an invoice and nothing else.

Both report success or a typed refusal, and nothing else.

**Two things the signed-request class adds to attach**, found when a
second API vendor was read (§2). Some APIs take no header key: the request
is signed with a secret, so the vault signs, with the fourth kind of
entry (`signing_key`). That is attach by another code path: the signature
goes on the request the entry lists and nothing comes back. (Built
2026-12-29 for AWS's two invoice operations, `aws.rs`; `ARCHITECTURE.md`
§The vault says how the key is bounded.) And the answer
can be a link to the file on a different host, good for minutes, which the
next rule covers.

**A redirect or a returned link is a new hop, put through the checks
again, and the key never follows it off the entry's host.** This is the
one way a key could leave: an invoice endpoint commonly answers with a
redirect to a signed address at a file store, and an HTTP client left to
its defaults would send the header there. So the vault follows nothing by
default. A hop back to the entry's own host is checked against the entry's
methods and paths like a first request. A hop to another host is taken
only when the entry lists that host pattern, only as a `GET`, only once,
and with nothing attached. Any other is a refusal that names the host.
`pdf::fetch_picture` is the precedent: a redirect is a new hop through the
same checks.

**And on every hop, the first included, the vault resolves the name
itself, refuses it when any answer is a loopback, private, link-local or
tailnet address (`mecha_netguard::is_internal`), and connects only to the addresses
it vetted**, so the name is never resolved a second time between the check
and the connection. This is the route that carries the key, and the only
one step 1 builds. Without it an entry's own host, answering with an
address on this machine or its tailnet, would have the token delivered to
a local service. §4 applies the same rule to the browser's proxy;
`pdf::fetch_vetted` is the precedent for both.

**Precedent, not reuse, and that is a cost to settle here.** The vault
can link neither function: `mecha-mail` depends on `mecha-core`, which
the vault must not. Left alone that is a third copy of the list of
internal addresses, in the process that holds every secret, and the two
copies that exist already differ (the mail one adds multicast and the
NAT64 prefix). So step 1 moves the list into a leaf crate with no
dependency on mecha (`mecha-netguard`, the first piece of step 1 built),
at its widest, and `http_fetch`, the mail renderer
and the vault all take it from there. A list that can only be the same
needs no test that three agree.

The same holds for two more things the vault would otherwise copy from
the mail renderer, and gets the same answer: how Chrome is found, and the
set of flags that keep a browser off the network (§4). The flag set is
the one whose missing member is a way out, and a copy that lost one would
still start and still fetch. Both go into the leaf crate, the renderer
takes them from there, and the vault adds its own on top. One of the
shared flags carries a value the two differ on: the renderer points the
proxy at a dead port, which is its way of having no network, and the vault
points it at its own live proxy. So the shared function takes the proxy's
address and each caller passes its own; a copy that kept the wrong value
would also still start.

**For a token, use is most of the value, so the entry bounds the use.**
Nothing tells two processes of the same user apart at a socket, and the
vault's clients are ordinary processes of the owner's, so an unconfined
`shell` can open the same door the agent does. What it gets there is what
the entry lists and no more: it cannot read the key, cannot take it to
another host, and cannot make a request the entry does not name. A tool
confined by `bwrap` or docker cannot reach the socket at all, since
nothing mounts it into the sandbox.

**That is a property of a backend with a mount namespace, and `landlock`
has none.** Its rules are over files and it leaves `/run` readable, so a
landlocked tool could find the socket and nothing here says the kernel
would stop the connection. A landlocked tool still cannot *read* the
vault's files. **The rule is that the vault never hands a confined tool
what its confinement withheld**, and reach is not the reason: a landlocked
tool has the network already, as an unconfined one does
(`Sandbox::can_reach_network` answers the same for both). What differs is
what the owner configured. Under `landlock` a tool cannot read the mecha
home, so today it can neither read nor use a key kept there; with the
socket in reach it could *use* one, and under V7 the entries are provider
keys and the mail token. That is a configured guard made weaker by a
feature, with nothing said. So the feature does not turn on under
`landlock`: its start checks the backend and refuses by name, the way a
sandbox that cannot run stops a run, until a gate has shown a confined
child's connection failing on that backend.

**With no sandbox configured the feature starts, and says what that
means.** There is no confined tool to break a promise to. An unconfined
`shell` is a process of the owner's that can already read the key files
mecha keeps today, and the vault leaves it with less: use of what an entry lists, and
no read. Setup and `mecha doctor` say so in words, since it is §8's
largest residual and the owner should not have to find it there. This
machine runs `bwrap`.

**Attach is a forwarding proxy, built general from the first step** (V7).
A client sends its request to the vault with a handle in place of the key;
the vault adds the header and forwards to that entry's host, streaming the
answer back. Step 1 needs only a PDF download, but a model provider's
streamed reply and a timer's push go through the same door later, and a
door built for one download would be rebuilt.

*Built 2026-12-29, for connectors that read an API:* a **lookup**
(`Request::Lookup`). The caller names a vendor and one of the reads its
definition lists; the vault adds the key and hands back the whole answer,
bounded. `GET` only, and not streamed: a provider's reply and a push still
wait for the general door. With it, an API whose id and secret are traded
for a short pass (`carried: "traded:<path>"`), the trade made inside the
vault. A lookup hands the vendor's text to the caller, which an invoice
fetch never did, so a connector labels what it returns as untrusted.

**Where the key lives**, and what each choice protects against:

| | Protects against | Does not protect against |
|---|---|---|
| **A user of its own, key from the host credential** (ruled, V13; Linux) | a copied disk or backup; any process running as the owner, an unconfined `shell` included, *reading* a secret or a profile; the path jail being wrong | root on the machine; an owner's process *using* a secret for what its entry lists (§8) |
| A passphrase the owner types, held in memory for some hours | the above, and root reading the disk while locked | nothing more while unlocked; and it needs the owner before every run, which V3 rules out as the default |
| Same user as mecha, key in an owner-only file | a tool confined by the sandbox or the jail | any unconfined process of the owner's |

The first row is what the owner ruled (V13): a system user, a system unit, the vault's
key delivered by `LoadCredentialEncrypted=`. With a TPM the same unit binds
the key to the chip, and nothing else changes.

**What the first row costs**, since the owner asked before ruling (V13):

- **`sudo` at setup and at every update of the vault's binary**, not once.
  The service must run a binary the owner's processes cannot write, or
  replacing the binary is how a same-user process reads every secret. So it
  is installed root-owned, outside `~/.cargo/bin`, and the `update` skill
  gains a step that asks for a password. The vault is small and should
  change rarely; that is the whole mitigation.
- **The secrets belong to this machine.** A restored backup on another
  machine cannot decrypt them, and the owner types them in again from their
  password manager. This is the protection working, and it is still a cost.
- **The owner cannot look inside either**: no file to open, no profile to
  inspect when a sign-in goes wrong. The service's own status and the
  owner-only screenshot (§5) are what there is. `mecha doctor` reads
  none of it either, so the service's status needs a probe there.
- **More to break**: a system unit, a socket and its permissions, and Chrome
  running under a user with a home of its own.
- **A second layout to design for macOS**, where none of this exists;
  §12 is that layout.

**Secrets enter from an owner surface, never through a conversation.** A
chat turn is written to the transcript, read by a model and indexed for
recall. There are two surfaces:

- *The terminal.* `mecha-vault add` reads the value with echo off. The
  value touches nothing but the vault.
- *A page in the browser*, which the owner asked for (V9). **The vault
  serves it, not `mecha serve`.** The service has a small web surface of
  its own, on its own port behind `tailscale serve`, and the web app's
  settings page only links to it. A different port is a different origin,
  so a page `mecha serve` served cannot script it, and the value goes from
  the owner's browser to the vault with the agent's process nowhere on the
  path. **The port is the whole of that separation, so it is fixed at
  setup and never a path.** `tailscale serve` on this machine already
  fronts several ports, two of them the web app's; the vault takes one of
  its own. Mapping it under a path of the web app's address is what an
  installer reaches for first, and it would put the vault on the web
  app's origin, where a taken-over `mecha serve` can script the form and
  the origin check below can no longer fail. Setup refuses an origin equal
  to the web app's, and the vault refuses any signature from an origin
  other than the one setup recorded, so a later remapping breaks approval
  instead of merging the two. The vault's pages also refuse to be framed
  and check where each write came from. **The port separates scripts and
  signatures, and does not separate cookies**: a cookie belongs to a host
  whatever the port, so a page `mecha serve` served can read and
  overwrite the vault's. The vault therefore keeps nothing in one. What a
  passkey opens (the live view, a screenshot) is held on the vault's side
  against that one signature, and the page carries its short-lived token
  in memory and sends it as a header. An earlier draft had `mecha serve` relay a sealed value; that left
  a taken-over `mecha serve` free to serve a page that leaked what was
  typed, and this does not.

The page's form sets up a site and its password together, and one passkey
confirmation saves and approves both (`SITE-SESSIONS-DESIGN.md` SS4). So
an add on the page asks for more than the next paragraphs need: only the
terminal's leaves an entry waiting for its approval.

Either way the test is the same: a canary value appears in no log,
transcript, session record or recall index.

**Adding an entry needs no more than that, and four other acts do.** A new
entry gives whoever adds it nothing: the value is theirs already, and it
can never be read back. **That holds only for a handle no approved recipe
uses**, and the vault enforces the edge. An approval covers the entries
the recipe names, as they were when it was signed: each one's handle,
account name and origins, never its value. An entry that appears or
changes afterwards is not the approved one, and neither fill nor attach
will use it until the owner approves again. The stored approval carries
a mark only the vault's key can make, so a file written into the vault's
directory by anything else is not an approval, whatever it says. Without this an add would be a
replace in all but name: a recipe approved today, its entry not yet made,
and any process of the owner's could make that entry with a stranger's
password and account name, which §6's check of whose account it is would
then pass. Replacing or removing an entry, installing a
recipe, and looking into a vendor's session are different. The first two
can point a sign-in at another account or break it. A recipe acts inside a
signed-in session. And looking in means the live view (§6, rung 4), which
*is* that session with the request rule off, or a failure's screenshot
(§5), which is a picture of it. For those the
vault wants proof that the owner is present, and the proof is a passkey
(V8): the owner approves with a fingerprint or their phone, the browser
signs the hash of exactly what is being approved, and the vault checks the
signature against a key enrolled once at setup. Nothing on the server
holds that key, so nothing on the server can approve. The web app's own
guard could not be the proof: it trusts a header, and a process on the
machine can write that header.

**Step 1 has no recipes and no passkey, and has the edge anyway.** What
step 1 fetches from is a vendor's definition: the host, the two reads,
where an invoice's id, month and amount are in the answer, the handle,
and the card descriptors its charges appear under, which a recipe would
state (§5) and which the month's statement is matched against (§7).
**The definition is a file root placed, and never code in this
repository (V18).** It is data in a closed format with no script: the
list is one fixed request, the file is one request with an id in it, and
the places it reads are fixed pointers into the answer. The vault reads
it from a directory only root can write, since a process of the owner's
that could write one could point an approved token at requests the owner
never saw. A vendor with a definition takes its entry from it: `add`
takes the vendor's name and nothing else, and an entry stated by hand for
that vendor is refused. The owner approves the entry at
the terminal, `sudo mecha-vault approve`, which shows the handle, the
account name, the host, the two requests, where each field is read and
those descriptors, so what picks the vendor off a statement is approved
in step 1 as it is later. **The approval names the definition by its
digest**, so a file edited afterwards is another definition: the entry is
not used, for any request, until the owner has looked again. A
definition that cannot be read is not the absence of one, and approves
and sends nothing. `sudo` is the proof a step-1 machine has: a
process of the owner's cannot pass it without the owner's password.
**How the vault sees it:** the service asks the kernel which user is on
the other end of its socket and approves only for user 0, so the command
needs no token to forge and no file to write. It follows that the owner
must not themselves be user 0, and the service does not start for one.
**That holds only if it asks every time.** `sudo` remembers a password
for some minutes on a terminal, and inside that window a `shell` call
from the same session would pass with none. So the rule the installer
writes for this one command sets that memory to nothing
(`timestamp_timeout=0` on the command, which stops this command using a
remembered password and leaves the memory itself alone, as intended), and step 1's gate runs `approve`
seconds after another `sudo` on the same terminal and requires the
prompt. Should the gate fail, `approve` reads the password itself. Setup
also checks that `sudo` asks for a password at all, as it does on this
machine, and says so plainly where it does not, since there the approval
proves nothing.
The command stays after step 2, as the way back in when a passkey is
lost.

**The vault renders what is being approved, on its own page, and checks
that the signature was made there.** A passkey signs the challenge it is
handed. If `mecha serve` drew the review, a taken-over `mecha serve` could
show one recipe's lists above the fingerprint prompt and collect a
signature over another's hash, and the passkey would prove only that the
owner was present at *a* dialog. So §5's lists are drawn by the vault from
the files it will run, and the vault accepts a signature only when the
origin recorded inside it is the vault's own. The same passkey called from
the web app's origin is refused.

**The vault's directory and the browser profiles are credential
directories.** A signed-in profile is a session, which is as good as the
password while it lasts. Under V13's layout they belong to the
vault's user and no grant can reach them. In the same-user fallback they
sit inside the mecha home, which `grant::admit` already refuses any grant
that overlaps, and need no entry of their own.

**No edge between the vault's crate and the agent's, in either
direction**, checkable in `Cargo.toml`: `mecha-core` and `mecha-cli` do not
depend on the vault crate, and it does not depend on `mecha-core`. The
first half is the one that keeps the decrypt code out of the agent's
address space; `mecha-slack` has only the second, and `mecha-cli` links it.
`mecha-vault/tests/no_edge.rs` reads the manifests and fails on either.
So the owner's command is the vault's own binary, `mecha-vault`, and
anything of mecha's that needs the vault goes through the relay (§4) and
links nothing. The protection itself is the separate process and user; this rule
is what stops a convenient import from eroding it.

## 4. The vendor service and its browser

One long-lived service owns the vault and the browser. It is the only
thing that speaks to either. **The browser is not in its process**: what
holds it on each system, and why the vault's own unit cannot, is
`SITE-SESSIONS-DESIGN.md` §3, which this section's words on how Chrome is
started, found and kept up to date give way to.

**mecha reaches it through a relay, because mecha's MCP client only spawns
a child and speaks stdio.** The `[[mcp]]` entry names a small relay binary
from the vault's crate. **mecha starts one wherever it builds an agent's
tools, which is not once per session**: a `run` or a `chat` builds them
once, and `mecha serve` builds them once per binding and shares that one
registry and its clients across every chat (`follow::Bound`); a switch of
model replaces the binding, which ends the old relay and starts a new
one. The relay forwards calls to the service's socket and holds no
credential, no vendor session, nothing of a vendor's and no state of its
own. So a relay that goes away mid-month costs nothing: the jobs, the
fetched files and what has been acknowledged (below) are the service's.
Two things rest on
it and are stated here so they are not accidents. The relay's file name,
in an entry from the operator's own global config (`from_operator`), is
what makes the server first-party (`FirstParty::of`), so it is the relay
that earns `invoice_fetch` its row in mecha's table, and a project's
config naming the same binary earns nothing. And the relay is the only thing of mecha's that reaches the
socket: rung 3's hand-off (§6) is a method the relay forwards and no
model's registry holds, and the owner's own command is the vault's binary,
not mecha's. So the relay's entry must stay unconfined. **It finds the
socket at a fixed path, never through the environment**: mecha clears a
server's environment down to a short base that leaves out the runtime
directory on purpose (`Sandbox::child_env`), so a path built from that
variable would never be found, and the feature would read as broken when
it was only pointed at nothing. That is an MCP entry's default
and no line of TOML carries it, which is why it is said here: confining
the relay later would look like a tightening and would cut the feature
off, and mounting the socket into a sandbox to fix that is the change §8
says to refuse.

**One fetch per vendor at a time, and a call that gives up does not stop
it.** A call for a month starts one fetch for each vendor that month's
need list names (§7) and that is not already fetched. The service runs
each as a job of its own, keyed by vendor and month, under a lock on that
vendor's profile. A call waits for the job up
to a cap well under mecha's two-minute limit on an MCP request
(`REQUEST_TIMEOUT`), which a file-saving tool can never trade for the
longer one. The call answers with a row per vendor: fetched, with its
files; `in_progress`; waiting on the owner (§6, rung 4, which says what a
chat and a delegated run each do with that row); or broken (§5).
The same call again joins the jobs still running, never starting a second,
and collects what finished.

**A row per vendor has to survive mecha's saving, which is all or
nothing.** The code that saves a result's files (`mcp.rs`, behind
`call_saving_files`) saves nothing from a result marked an error, and
turns the whole result into an error, every other row dropped, when one
file is too large, will not decode or cannot be written. One file for one
message never had a partial result to lose; a row per vendor does. So:

- *A result is never marked an error because a vendor failed.* A broken
  recipe or a refused sign-in is that vendor's row, and the envelope
  stays a success whenever any row carries a file.
- *The service's size cap on a download is at or below mecha's*
  (`mcp::MAX_SAVED_FILE`), so no file the service hands over is one mecha
  refuses for size, and an oversized invoice is its own vendor's row.
- *The files in one result are bounded together, too.* Every tool mecha
  saves from so far hands back one file a call, so the cap on a file has
  also been the cap on a result. Here a result carries a file for each
  vendor and may carry several for one (§5), and the saving code checks
  each file alone and keeps no sum. So the service keeps the total it
  puts in one result at or below that same cap. A fetched file that
  would pass it is not dropped and is not an error: its row says it is
  fetched and comes with the next call, and the next call for that month
  hands it over, as it would one that was never acknowledged. Each file
  alone is under the cap, so every one arrives.
- *"Fetched" means fetched from the vendor, never delivered.* What is
  left is a write that fails on mecha's side, or an answer that is lost
  on the way. The service keeps a fetched file and hands it over on each
  call for that month until mecha says it was saved: the harness code
  that does the saving tells the service which files it wrote, by the
  method the relay forwards and no model's registry holds (§6). A file
  already acknowledged is not handed over twice, so a model calling again
  to collect does not fill the folder with copies.

 A different month
for the same vendor waits its turn behind the lock. So a timed-out call, a
repeated call, and a chat turn meeting a scheduled run all land on one
browser doing one thing.

- **Real Chrome, new headless mode, one profile per vendor.** One vendor's
  page can never read another vendor's session, because they are different
  browsers on different profiles. The stripped headless shell is not used,
  so that what a vendor sees is the browser a person would use. Chrome is
  found by the one function the mail renderer also uses (§3's leaf crate;
  today `pdf::find_browser`), and is *provided, never installed over*
  (on Linux; on a Mac, `SITE-SESSIONS-DESIGN.md` §3).
- **The proxy bounds TCP, and two more flags close what it does not.** The
  flags borrowed from the mail renderer were written for a browser that
  only ever opens a local file. This one runs a live page, and a page can
  open a peer connection to a bare address with no name to resolve and no
  proxy in the path, over UDP. So the profile is also started with
  WebRTC's direct routes off
  (`--force-webrtc-ip-handling-policy=disable_non_proxied_udp`) and with
  QUIC off (`--disable-quic`), and step 2's gate has the case: a page that
  opens a data channel to an unlisted address gets nothing out. These two
  are the vault's own and not part of the shared set.
- **Driven over a pipe, never a port.** `--remote-debugging-pipe`. A
  debugging port on loopback is unauthenticated, and any local process can
  attach to it and own the session.
- **Each profile reaches its recipe's hosts and nothing else.** Chrome is
  pointed at a small forward proxy inside the service, and the proxy is
  the allowlist: it connects only to the hosts the recipe lists. (This is
  not §3's attach proxy. That one adds a key to an API request a client
  sends it; this one adds nothing, holds no key, and only decides where
  the browser may connect.)
  `--host-resolver-rules=MAP * ~NOTFOUND` is the backstop, so that Chrome
  itself resolves nothing and a connection that somehow missed the proxy
  has no address to go to. `--proxy-bypass-list=<-loopback>` sends loopback
  addresses to the proxy too. **And a name is not a destination**: the
  proxy resolves a listed host itself, refuses it when any answer is a
  loopback, private, link-local or tailnet address (`mecha_netguard::is_internal`),
  and connects only to the addresses it vetted. Otherwise a vendor's own
  host name, answering with an address on this machine or its tailnet, is
  on the list by name and on a local service in fact. This is the whole of
  `pdf::fetch_vetted`'s precedent, not only its redirect half. All three
  flags are the shared set (§3; today `pdf::browser_args`), for the reason
  recorded there: with either of the first two alone an address written as
  numbers, or a name the proxy would have resolved, still had a way out.
  The third matters more here than there. Chrome does not proxy loopback
  unless told to, and this browser loads a live third-party page: without
  it a vendor's page could reach every service on this machine, the model
  server and the web app among them, and none of them is on any recipe's
  list.
- **A write is refused on the request, not on the click.** "Create a key"
  on a vendor's console is a button that posts from script, with no form
  to catch. So the service pauses every request the browser is about to
  send (the debugging protocol's request interception, which reports
  method, URL and body before anything leaves). **Every request means
  every target.** Interception is per target, and a cross-origin frame, a
  worker and a service worker are each a target of their own, which is
  where a billing console's payment and sign-in pieces live. The service
  attaches to each new target before it runs and turns interception on
  there first. Nothing in this tree drives Chrome this way yet, so it is
  named here and not left to be found. With that in place the service
  lets through only a
  `GET` or `HEAD` to a listed host, plus the requests the approved recipe
  names by method, host and path: the sign-in's own, and a read that the
  site happens to send as a `POST`. Where one endpoint carries reads and
  writes alike, the recipe also states a pattern the body must match.
  Anything else fails, and the result names the method and path, which is
  also how a recipe's author learns what to list. The forward proxy cannot
  do this: it carries an encrypted connection and sees a host and nothing
  more.
- **What the runner refuses whatever the recipe says:** leaving the listed
  hosts; uploading a file; a download that is not a PDF, or is over the
  size cap; running script the recipe supplied (there is no such step,
  §5).
- **Bot checks are not evaded.** A CAPTCHA or a "new device" page is a
  typed stop that goes to the owner (§6). Solving or dodging one is out of
  scope (§10).

## 5. Recipes

A recipe is the per-vendor procedure: which hosts, how sign-in works, and
the steps from the billing page to a PDF. It is written once and repaired
when the site changes, which suits vendors that repeat (V4).

**A vendor is an account, and it may have more than one recipe.** The same
sign-in often fronts two sites with separate billing pages, a subscription
and an API console for instance. They share one profile and one vault
entry, whose origins already list more than one, and `invoice_fetch`
returns what every recipe of that vendor finds for the month.

**A recipe states the card descriptors its charges appear under**, the
text a statement line carries for that vendor. They are part of what the
owner approves, and they are what a marked statement is matched against
(§7). A descriptor is a fixed string or a simple pattern, written by a
person; one that is too wide adds a sign-in to that vendor and nothing
else.

**Recipes live in the vendor directory, never in layered config**, for the
reason triggers and skills do: a cloned repository must not bring a
procedure that runs inside the owner's signed-in session.

**A recipe is steps from a closed set, with no script and no variables
from the page.**

| Step | What it does |
|---|---|
| `goto` | open a URL on a listed host |
| `wait_for` | wait for an element, by role and name or by selector |
| `click` | click one |
| `sign_in` | run the sign-in ladder (§6); the only step that touches the vault |
| `rows` | read a table into typed fields: a date, a decimal amount, a currency code, an identifier matching a stated pattern |
| `download` | save the PDF behind one row's link |

No step evaluates JavaScript, and no text read from a page reaches a
field or a URL the recipe composes. **One URL does come from the page: the
link `download` follows.** The step set does not bound it; §4 does, to the
recipe's hosts, to a `GET`, to a PDF under the size cap. What a wrong or
hostile recipe *can* do is click the wrong thing on the vendor's own site,
which is §4's request rule and the next rule's job.

**A recipe runs only at the hash that was approved.** A model may draft a
recipe or a repair into a drafts folder in the chat's own workspace. It
cannot be anywhere nearer: the vendor directory is a credential directory,
and no tool can be granted a path in it (§3). Installing is the copy
across, and it is meant to be the
owner's act, and the service refuses a recipe whose files do not match the
approved hash. The mechanism is `MAIL-RULES-DESIGN.md`'s approval bound to
a hash, and the intent is the HUD's "a conversation drafts, the owner
installs". The review shows the hosts, the steps and every non-`GET`
request the recipe names as lists, since the reviewable object is the thing
itself.

What the hash proves is that the recipe has not changed since approval.
Who approved it is the passkey's to prove (V8, §3): the approval the vault
records is a signature over that hash.

**When a step fails**, the result is `recipe_broken` naming the step, and
the service keeps a screenshot. **The vault serves it, on its own page,
opened with the passkey**, as it serves the live view: it is a picture of
a signed-in billing page and may show the account, a card's last digits,
or a code in transit. Under V13's layout it is in no file `mecha serve`
or a tool can read, so "no model is shown it" rests on who can reach the
file and not on where a folder happens to be. In the same-user fallback
that is not true: the file is the owner's, an unconfined process of the
owner's can read it, and the jail and the sandbox are what is left (§3's
table, §8). The same goes for the live view's process. Repair is by hand until step 4
(§9).

## 6. Signing in

The `sign_in` step walks a ladder and stops at the first rung that works.

1. **The session is still good.** Nothing to do. At a monthly cadence this
   will often fail, which is why the rungs below exist.
2. **The vault fills a password**, and a code from a stored seed if the
   vendor asks for one.
3. **An emailed link or code.** For enrolled sites the signed site
   supplies the sender and rule. The vault returns `Emailed` after a
   press. `mecha/mail/sign-in` and `mecha/vault/sign-in/emailed` are the
   two private calls. Provider times are compared in whole Unix seconds,
   with no grace before the press. One further poll after five seconds
   must confirm the same single message inside 100 seconds. The vault
   takes the value once, in the same view. The harness, not a model, asks the mail
   server, **meaning the operator's own global `mecha-mail` entry and no
   other** (`from_operator`, as `carried.rs` picks its server), for
   every message from the recipe's stated sender received after its own
   request and within a short window. It asks for all of them and not the
   newest, because the last bound below needs to see a second one. When
   there is exactly one, it takes from it either a link or a code. The value goes to the service and into no
   transcript. This turns mail access into the key for any account that
   signs in by email, and the payoff of a forged message is a navigation
   inside a signed-in profile, so every one of seven bounds must hold:
   - the harness itself just asked the vendor for it;
   - it arrived after that request and inside the window;
   - its `From` is the recipe's sender, **and the message passes DMARC
     aligned with that `From`**, read from the topmost
     `Authentication-Results` and only when that header is the account's
     own provider's. Absent or unreadable is a failure. This is
     `MAIL-RULES-DESIGN.md`'s condition for an unattended act (§5.2), and
     its §5.4, not this section, holds the rule in full: the topmost
     instance, the provider pinned, and Outlook's exception. **That
     reader, with its trust decision, is a prerequisite of step 3**, and
     step 3 checks what it does on the owner's provider before relying on
     it: where it makes no decision, this rung does not exist and the
     ladder goes to rung 4. `From` alone is a header anyone writes;
   - a link is on the recipe's stated host **and under its stated path**,
     since a vendor's own host can serve a redirect or a stranger's
     upload; a code matches the recipe's pattern;
   - one use: the value is spent on the sign-in that asked for it;
   - **it is for the owner's account**: the message is addressed to
     exactly the address the entry signs in as, no alias of it, and where
     the vendor's message names the account, it names the entry's;
   - **it is the only one**: if more than one candidate arrived in the
     window, none is used. Taking the newest would discard the one signal
     that someone else asked too.

   The last two exist because a genuine message is not always the owner's.
   Someone who holds an account at the same vendor can have that vendor
   mail a sign-in link for *their* account to the owner's address, timed
   to the window. It is from the vendor, passes DMARC, and sits on the
   right host and path. Used, it signs the profile into a stranger's
   account, where the pages on the listed host are the stranger's to
   write, which is the one condition under which §4's host list buys
   nothing.

   A message that fails any of them is not used, and the ladder falls to
   rung 4. So does a lookup with no operator's mail server to ask: a
   server a project's config named could write a message that passes every
   bound, since every bound is read from what the server returns.

   *How the value travels*, since the sign-in is happening inside a call
   mecha made to the service and the mail is on mecha's side of it. The
   service does not wait: `invoice_fetch` answers with a typed stop naming
   the vendor and the time it asked. Harness code around the tool, where
   the file-saving already lives, does the mail lookup, checks the bounds,
   hands the value to the service through a call that is in no model's
   registry, and asks for the fetch again. The model sees one call and one
   result for that stretch: the loop is the harness's, inside the one
   call the model made, and each request in it returns under §7's
   ceiling. If the stretch outlasts the call, the model gets §7's
   `in_progress` and calls again, as for any slow fetch. The wait for the mail has a cap of its own, inside the call's,
   and ends at once on Stop: a run is never left blocked on someone else's
   message arriving. The value is in the agent's process for a moment, as the mail
   it came from already was, and in no transcript. DMARC is authentication, not authorisation: it says the vendor's
   domain sent the message, which is what this rung needs and no more.
4. **The owner, by live view.** (Since 2026-12-27 in an ordinary Chrome
   window of the owner's own, since a human check refuses the vault's:
   `SITE-SESSIONS-DESIGN.md` §3.4.) For a CAPTCHA, a new-device check or a
   passkey prompt, the run does not wait, and what it does in its place
   depends on who is there. **In a chat, with the owner at the page**,
   the call returns that vendor's row as waiting on the owner (§4) with
   the link in it, the turn ends by showing it, and the owner's next
   message, or the model's next call, collects. **A delegated run**, a
   task or a trigger with nobody watching, ends with a question
   (`questions.rs`) that carries the same link, and answering resumes it;
   that store is for exactly the case where nobody answers until morning,
   and a chat turn does not use it. Either way the fetch's job waits in
   the service and no model is running. The link opens the
   service's browser on the vault's own page (§3), on whatever device the
   owner is using (V3), so what the owner types there does not pass
   through the agent's process either. The link is an address and not a key, and the web app's
   `owner_guard` is not enough to open it: that guard trusts a header a
   local process can write (§3), and this is a window into a signed-in
   session. **Opening the view takes the passkey**, as an install does
   (V8). The view exists only while a sign-in is waiting and closes itself
   when the recipe's signed-in mark appears or a short time runs out.
   *For an enrolled site this is shown in mecha itself* (`BROWSER-DESIGN.md`
   BR7), with the passkey asked for in the chat or the task and no text
   taken for a password field; the page above is where a password is typed
   by hand.

   **What it is**: pictures of the page going out, asked for one at a time,
   and the owner's pointer and keys coming back as input events
   (`Page.captureScreenshot`, `Input.dispatchMouseEvent`,
   `Input.dispatchKeyEvent`), over the debugging pipe on the service's
   side and the vault's page on the owner's. The page sends its token as
   a header (§3), so the transport is requests that can carry one and
   not a socket that cannot; which requests is step 2's to settle. Frames
   are held in memory and written nowhere.

   **Nothing is downloaded and nothing uploaded while the owner drives.**
   The view is for getting signed in and for nothing else, so §4's
   refusals of an upload and of any download stay on; they are the
   browser's own switches and not part of the rule suspended next.

   **Inside the view the host limit holds and the request rule does not.**
   A challenge's requests cannot be listed in advance, so while the owner
   is driving, §4's method-and-path rule is suspended and its host list is
   not. That is a hole in the rule by design, bounded by the passkey, the
   hosts and the clock (§8). The owner finishes the step; answering resumes the run. No
   model is running while the view is open, and no model is shown a frame.

**After any rung, the service checks whose account it is in.** Before a
recipe does anything else, the page must show the entry's own account
name, by the recipe's signed-in mark. If it shows another, the service
signs out, clears the profile and stops with a typed refusal. This is the
backstop for the last two bounds above and for anything like them: being
signed in is not the same as being signed in as the owner.

Sign-in with Google or an institution's single sign-on is not a rung. It
would put a session for the owner's whole account on the server to fetch
one vendor's invoice (§10).

## 7. The tool, and where it sits in the trifecta

`invoice_fetch { period }` — a year and month, and nothing else (V12).

**The owner's statement says which vendors, and no model does.** A
reconciliation starts from the month's card statement, and a charge on it
is what "an invoice is needed" means (V11). So:

- *The owner marks a file as the statement for a month*, in the web app's
  file list. Marking is an owner route behind the web app's guard, the
  one that releases an outbox draft; no tool reaches it. That guard is
  the one §3 and §6 call too weak for a signed-in session, and it is
  enough here for what a mark can do: it can only choose among vendors
  whose recipes the owner already approved with the stronger proof, so a
  forged mark buys a sign-in to one of those and never a new vendor, which
  a process at the socket could cause without it (§8). The mark pins the
  file by its hash, with a copy under the mecha home, as `carried.rs` pins
  what a draft carries. **Where a file sits is not who put it there**: an
  upload lands in the chat folder's `inbox/`, which is inside the jail and
  which a tool can write to, and nothing records an upload beside the file
  itself. So the folder proves nothing, and the mark is the proof.
- *mecha's own code reads the pinned file and matches it*, with no model:
  a spreadsheet in-process (`office.rs`), a CSV as the text it is, a PDF by
  its text layer.
  A statement that is only a picture is refused, since reading it would
  take a model. Each line is matched against the card descriptors that
  each approved recipe states, or in step 1 the approved vendor
  definition (§3), which are part of what the owner approved. The PDF
  reader is the one `document_read` already uses, poppler's `pdftotext`,
  and a machine without it is told the reader is missing, never that its
  statement is a picture.
- *The result is the month's need list*, the vendors with a charge, and
  **the owner sees it when marking**: "this statement shows charges from
  these vendors, and mecha will sign in to them". That is the object under
  review, shown as itself. The list goes to the service by a method the
  relay forwards and no model's registry holds, as rung 3's hand-off does.
- *The descriptors come to mecha the same way, in the other direction.*
  They are not mecha's to keep: recipes sit in the vault's own directory
  and step 1's definition is a file root placed for the vault (§3, V18),
  which the vault reads and checks. So the marking route asks the service, through the relay, for the
  descriptors and vendor names of what is approved, at the hash that was
  approved, and matches with them. The other way round, handing the
  statement to the service to match, was not taken: it would put a file
  the owner did not always write through a spreadsheet and PDF reader
  inside the one process that holds every secret, and need those readers
  written a second time on the vault's side. The price is that mecha's
  process holds the names of the owner's vendors while it matches (§8).
  It needs one new public entry point in `mcp.rs` for methods only the
  harness calls, which step 1 builds.

A month with no marked statement is a typed refusal that tells the run to
ask the owner to mark one. A vendor with no charge that month is not
signed in to. A charge that matches no approved recipe is not the tool's
to act on.

**What step 0 found about the owner's real list (2026-12-13).** The list
the owner reconciles from is not a file. It is a mail from the owner's
finance office, sent weekly, whose body is an HTML table with no
attachment: a row is a charge, with the card's descriptor, a date and an
amount. A short program with no model read every row of the latest one
and matched each recurring vendor's rows by descriptor, so V12's premise
holds on the real thing. Two things drawn above did not fit it, and both
were put to the owner and ruled the same day. The mark was on a file in
the web app's file list, and a mail body is not one: the owner marks the
mail itself, behind the same guard, and mecha's own code fetches that one
message, pins its body by hash and reads its table with no model on the
way (V19). And the list trails the card by up to a week, so a charge can
be real before any list shows it: a receipt already in the mailbox is
gathered with the mail tools mecha has, with no sign-in and nothing from
the vault, and anything else waits for the next list (V20).

**The call stays on the turn, and the harness writes the files.** The
service hands back the PDF bytes and mecha saves them into the chat's
folder, which is `Effect::Workspace`, the path `mail_message_pdf` takes.
Two reasons. A service running as another user (§3) has no business
writing into the owner's folders, and the inline call is the one path that
holds the run's jail. And a tool whose file mecha saves is never a job
whatever it asks (`mcp.rs`), so the alternative would be a second way to
save a file.

**The price is a hard ceiling, so a fetch is allowed to outlive its call.**
An inline MCP request ends at two minutes, and a cold profile, a sign-in
and a download can land past that. §4's job is the answer: the call
returns `in_progress` before the ceiling and the model calls again to
collect. Rung 3 uses the same door, since its typed stop is one more early
return and the wait for the mail is not spent inside a request. Who pays
for the quiet differs by who is running: a chat turn pays only the owner's
wait, since interactive work takes no permit (`permit.rs`); a delegated run
holds its permit through the fetch and through rung 3's wait for the
mail, keeping a seat from other background work while nothing decodes.
Rung 4 is the exception: there the run ends with a question (§6), the
seat goes back, and the job waits in the service.

| Leg | Declared | Why |
|---|---|---|
| `private_data` | yes | an invoice is the owner's |
| `untrusted_input` | yes, by the entry mecha writes, and the result is `external` in code | the typed rows and the PDF came from outside |
| `egress` | **`Blind`** (V12) | the schema has no destination: the model sends a month, and the vendors come from the owner's marked statement and installed recipes |
| `destructive` | **yes, fixed**, by the entry mecha writes, and never claimed read-only | see below; on mecha's side this is a label, and the effect class stays `Workspace` |

**`destructive` is a fixed yes, and it is a label, not a control.** It is
carried by the entry mecha writes (`[mcp.capabilities] destructive`), as
`untrusted_input` is, and not by a hint of the relay's: a forced
`destructive` is also the one thing that keeps a tool from ever being
read as read-only, whatever a server claims. A
recipe may name a request that is not a `GET` (§4), the harness cannot
check that list, and one tool serves every vendor, so a "no" would be
earned against a file mecha cannot read. An earlier draft had the server
answer from what was installed and built a mechanism to keep that answer
honest after a later install. Review showed the answer moves nothing here:
`effect::resolve` returns `Workspace` before it looks at `destructive`,
and what the approver reads is `read_only`, which an MCP tool has only by
claiming it. This tool never claims it. So a call meets the approver, or
an approval rule of the owner's, the same way whatever is installed, and
the mechanism guarded a difference that did not exist. It is gone, and with it the relay's one
fact and the rebuild an install would have cost.

**What stands between a recipe's write and a vendor's site is the vault's
alone**: the owner approved that recipe's request list by its hash with
the passkey (§5), and the service refuses on the wire any request the
list does not name (§4). mecha's approver was never that control and this
file no longer writes as if it were.

**`Blind` is earned in code, as `TRIFECTA.md` channel 2b requires, and
met as the class is written.** `Egress::Blind` is a recipient that
"appears nowhere in the tool's input schema". The schema is one field, a
month. The vendor service becomes a `FirstParty` server and
`invoice_fetch` an entry in mecha's own table beside `mail_message_pdf`
(`effect::fetches_fixed`), with a schema test as the guard: a second
field is a failing test. What an armed conversation can do through it is
cause the sign-ins the owner's statement already called for, in a month
that has one, and what it can send is that month.

An earlier draft had a `vendor` argument and argued `Blind` from the set
of installed recipes. That was an allowlist argument, the kind this
repository refuses for `http_fetch`, and it would have needed the class's
criterion reworded for every later tool. The owner chose this shape in
its place (V12). Two mechanical traps remain, and both are silent. The
class is reachable only while the server does not set `openWorldHint`,
which takes the `Chosen` branch first, so the relay must not add that
hint "for honesty". And the entry's forced capabilities have a key,
`external_send`, that means `Chosen` and nothing less
(`CapabilityOverride`); it sits beside the `untrusted_input` the entry
must carry, so the entry mecha writes must not set it and a hand edit
that does changes the class. Either one fails toward refusal and not
toward a leak: the tool would be refused in every armed chat with nothing
to say why. A one-field schema and a refusal under the leak guard look
the same for a `Chosen` tool, so neither is evidence of the class.
**Step 1's gate asserts the class itself**, on the tool as connected
through the entry the feature writes, the way
`a_first_party_message_pdf_is_a_blind_sender_and_saves_its_file` does for
the mail tool.

**No vendor's name is in the schema or the tool list**, so the names of
everyone the owner pays are in no conversation's cached prefix. A result's
rows do name them, after the call. There is no tool that lists vendors;
the earlier draft's `invoice_vendors` is gone with the argument it served.

It is a new optional feature, so its build starts at `ARCHITECTURE.md`
§Features → *Adding a feature*.

## 8. What this does not close

Stated so nobody mistakes it for closed.

- **A signed-in session can do more than download.** A billing session at
  an API vendor can usually create keys and spend money. The runner's
  refusals (§4) and the closed step set (§5) are the control, and they are
  only as good as the recipe the owner approved. Where a vendor offers a
  billing-only or read-only member, a second login with that role is the
  better secret to store.
- **The request rule is as good as the recipe's list.** A body pattern
  over an endpoint that mixes reads and writes is written by a person and
  can be too wide. And a console that writes over a websocket is outside
  request interception altogether: step 2 checks each vendor for one, and
  a vendor that needs it has no recipe until that is designed.
- **The tool arms both legs, on a default install.** `invoice_fetch` is
  `private_data` and its result is `external` (§7). So after one call the
  interlock refuses every unrouted `Egress::Chosen` tool for the rest of
  that conversation: `http_fetch`, a send that `[outbox] tools` does not
  name. A routed send still stages, since a routed call skips the
  interlock. The reconciliation that asked for this has read mail before
  its first fetch and is armed already, so nothing changes for it.
- **The need list is as good as the statement and the match.** A file the
  owner marks is not always one the owner wrote, and a line can match a
  descriptor it should not. Either can add a sign-in to an approved
  vendor the month did not call for, and neither can add a vendor. The
  owner sees the list when marking. An unconfined process of the owner's
  can also hand the service a list, as it can do anything else at the
  socket (§3).
- **mecha's process holds the vendors' names while it matches a
  statement.** The descriptors and names come from the service to the
  marking route (§7), and the need list is shown to the owner by the web
  app. Neither is in a schema, a tool list or a prompt, so no model's
  context gains them before a call's own rows do; but they are in the
  agent's process and on a page `mecha serve` renders, and a secret never
  is. Any process at the socket can ask for the same list.
- **No statement, no fetch.** A one-off request for one vendor's invoice
  has no path here (V12, §10).
- **With the leak guard on, the tool cannot be called at all.** `Blind`
  keeps a sender inside `block_sends_after_private`
  (`effect::fetches_fixed`), and the guard counts what the turn's own
  calls declare before it checks them (`Agent::turn_taint`). Every MCP tool
  declares `private_data`, so `invoice_fetch` arms the guard against
  itself and its first call is refused in a conversation holding nothing.
  That is already true of `mail_message_pdf`. A driven run forces the
  guard on (`driven::force`), and cannot reach the tool anyway, since its
  tool list is closed and does not hold it (`driven::TOOLS`). The guard is off by
  default, and refusing this is what it is for.
- **An owner's process can use a stored token for what its entry lists.**
  §3 bounds this by method and path and cannot remove it. Under V7 that
  becomes true of every key: a provider's entry lists the request that
  spends money, as the environment variable it replaces allowed, less the
  ability to carry the key away.
- **A lookup's `*` and query values are the caller's.** An owner's process
  can put text of its own into a request to that vendor, and to nobody
  else. The connector's rules keep a model from doing it (no free text in an
  argument); the vault does not know who wrote a value.
- **Root, and the vendor service itself.** Whoever owns either owns every
  stored secret's *use* and every live session.
- **An emailed link is only as good as rung 3's bounds and the account
  check after it.** A vendor will mail a genuine link for someone else's
  account to the owner's address. The exact-address and only-one bounds
  and the check of whose account the browser landed in are the controls;
  a vendor whose page does not show the account name plainly has no mark
  to check, and gets no emailed-link recipe.
- **A stored authenticator seed is both factors in one place** (V6).
  Whoever owns the vendor service can then pass both steps. It takes
  nothing from the owner: the seed is a shared secret, the vault and the
  owner's authenticator each hold a copy, and both produce the same codes.
  A vendor that sends its code by text message is not covered by a seed at
  all and stays on rung 4.
- **A browser exploit from a vendor's own page.** Chrome's sandbox stays
  on, the profile holds one vendor, and the proxy bounds where a
  compromised page can send, to that vendor.
- **Adding an entry is open to any of the owner's processes, and an
  install is only as protected as V13's layout makes it.** Nothing tells two of the
  owner's processes apart at a socket (§3), which is why an install needs
  a passkey's signature (V8) and why adding does not: an added entry is
  used by nothing until an approval names it as it is (§3). The signature is checked by the vault, so it holds
  only where the owner's processes cannot rewrite the vault's files: under
  V13's layout. In the same-user fallback an unconfined process could
  replace the enrolled key or a recipe directly, and the jail and the
  sandbox would be the whole control. That would be more than writing a
  skill buys: a skill steers a run whose acts still meet the interlock,
  the policy and the approver, while a recipe runs inside a signed-in
  billing session and may name a `POST`.
- **In the live view the owner can do anything the vendor's site allows.**
  The request rule is off while the owner drives (§6, rung 4). Whoever
  holds the passkey and the vault's page in that window has the session.
- **The vault now has a web surface, and that is more to get right.** It
  is small, it is on loopback behind `tailscale serve` like the web app,
  and nothing on it returns a secret. It shares a host with the web app,
  so it can use no cookie (§3). It is still a listener in the one process
  that holds every secret.
- **The socket has to stay out of every sandbox.** Not because of
  adding: an added entry is a route to nowhere, since nothing fills or
  attaches with it until an approval names it as it is (§3). What a
  confined tool would gain at the socket is *use* of the entries that are
  approved, a key attached to a request its confinement could not
  otherwise make. A tool confined by `bwrap` or docker cannot reach the
  socket, and a later mount or grant that put it inside a sandbox is the
  change to refuse. `landlock` is the same question on a backend that
  cannot keep the socket out. A landlocked tool has the network already,
  so the socket is no new way out for it; what it would gain there is
  that same *use*, of a key its confinement keeps it from reading today. With no sandbox configured a tool gains the same
  use and loses a read it has today, so the feature starts there and is
  refused under `landlock` (§3): the test is whether a configured guard
  ends up weaker, not whether the socket can be reached.
- **The passkey proves presence, not attention.** It is asked for beside
  §5's lists, and an owner who approves without reading them has approved.
- **Typed rows are still someone else's text.** A pattern-matched
  identifier is narrow but not nothing, which is why the result is
  `external`.

## 9. Build steps, each with its gate

| Step | What | Gate |
|---|---|---|
| 0 | From the last cycle's list, count the missing receipts each route would have covered. Read the last cycle's statement with a program and no model, and count the charges it matches to a vendor. Kept in the chat's folder, not here. | The count exists before step 1 is built. The owner chose step 1's vendor ahead of it (V14); a count in which that vendor covers no missing receipt goes back to the owner. The statement's lines can be read and matched without a model, or V12 goes back to the owner. **Run on 2026-12-13** on the list of the cycle then open: every row was read and matched with no model, and step 1's vendor covers receipts on it, so both conditions hold. The list turned out to be a mail body, which §7 and O10 take up. |
| 1 | The vault at rest, `mecha-vault add` and `approve`, the relay, the API route, the statement mark and the need list, `invoice_fetch` for one API vendor, by the definition root placed for it (V18). `TRIFECTA.md` channel 2b gains the fourth blind sender, with §7's argument, and `EGRESS-DESIGN.md`'s table of senders gains its row (and `mail_message_pdf`'s, which it lacks). | A real invoice lands in a chat folder and matches its charge to the cent. A canary token appears in no transcript, log, or session record. With `block_sends_after_private` on, the call is refused and the refusal says why. The tool's schema has one field. Connected through the entry the feature writes, the tool's class is `Egress::Blind`, asserted as the mail tool's test asserts it, and the same test shows it `Chosen` with `external_send` forced or `openWorldHint` set. The tool lists as destructive and not read-only whatever is installed, and its effect class is `Workspace`. A month with no marked statement is refused; a vendor with no charge on the marked statement is not signed in to; a file a tool wrote into the upload folder is not a statement until the owner marks it, and no tool can mark; a statement that is only a picture is refused, and a PDF with a text layer on a machine without `pdftotext` is refused by that name instead. The need list is made from the descriptors the vendor's definition states, and `approve` printed them; they reach the marking route from the service through the relay, by an entry point no registry lists, and appear in no tool list, schema or prompt. A request the entry does not list is refused, and a redirect to an unlisted host is refused with nothing sent to it. The hop that is allowed is measured as closely as the one that is not, at a test server that records what reached it: a redirect to a host the entry lists is followed once, as a `GET`, and arrives with no key and nothing else of the entry's attached; a second redirect from there is refused, and so is one that asks for another method. An entry whose host resolves to a loopback, private or tailnet address is refused with nothing sent, on a hop as on the first request; and the connection goes to the address that was vetted, shown by a test resolver that would answer differently the second time and is asked once. The service's size cap is asserted at or below `mcp::MAX_SAVED_FILE`, and an invoice over it is that vendor's row in a result that is not an error. The total the service puts in one result is asserted at or below the same constant: with files that together pass it, the result is not an error, the ones that fit are saved, and the next call brings the rest. A fetched file whose save failed on mecha's side is handed over again by the next call, and one that was acknowledged is not. An entry added or changed after its approval is not attached to, and `approve` without `sudo` is refused; run seconds after another `sudo` on the same terminal, it still asks for the password. The internal-address list is one crate's, taken by `http_fetch`, the mail renderer and the vault, and what the first two refused before they still refuse. The list is the widest of them, so `http_fetch` newly refuses a multicast address and one under `64:ff9b::/96`, each measured, since those are the cases a wrong merge would lose. A confined child's connection to the socket fails, measured on each backend the feature allows, and with `landlock` configured the feature refuses to start; with no sandbox configured it starts, and setup says in words that every tool can use what an entry lists. Under V13's layout the vault's files cannot be read as the owner; in the same-user fallback they cannot be read by a confined tool, which is all that row buys. |
| 2 | (Built in the order `SITE-SESSIONS-DESIGN.md` §4 gives, on both systems.) The browser service, recipes, vault fill, live view, for the password vendors. The vault's own pages: the add form (V9), passkey enrolment and approval (V8), the live view; and the link to them on the web app's settings page, which is the way in V9 asked for. | From an empty profile, sign-in and fetch succeed unattended on three separate days. With two vendors in one month, one fetched and one broken, the answer is not an error, the one file is saved and both rows come back. A canary password appears in no transcript, log, screenshot, or recall index, the last checked by a query for it against each store recall reads, named in the gate. A request to a host off the recipe's list is refused, by name, by number and by loopback address; a page that opens a data channel to an unlisted address gets nothing out; and a listed host whose name resolves to a loopback, private or tailnet address is refused too. A scripted `POST` the recipe does not name is refused, and the result names it, sent in turn from the page, from a cross-origin frame and from a worker. A recipe whose files were edited after approval is refused by name. An upload, a download that is not a PDF, and a download over the size cap are each refused under a recipe that would have allowed them. An install with no signature, with a signature over another hash, or with one from a key that was not enrolled, is refused. An entry added or changed after its recipe's approval is neither filled nor attached to, and the refusal says an approval is needed. The vault's pages answer on their own port only: setup with the web app's origin is refused. A signature made from the web app's origin is refused, but for the three acts of `BROWSER-DESIGN.md` BR7. The live view: opening it with no signature, or one from a key not enrolled, is refused; while the owner drives, a request to a host off the recipe's list is still refused; it closes when the signed-in mark appears, and, driven as its own case, when the time runs out with no sign-in. Both surfaces are driven: a chat turn gets the waiting row, as a card (BR7), and a later call collects, and a delegated run ends with a question whose answer resumes it. A sign-in that lands in an account other than the entry's ends signed out with a refusal. A failure's screenshot opens only on the vault's page with a signature; under V13's layout it is in no file a process of the owner's can read, and in the same-user fallback in none a confined tool can. No response from the vault's web surface sets a cookie, checked over every route it serves and not one case. The settings page's link opens the vault's own origin, and on a machine with no vault the page shows no link. A canary typed into the add form appears in nothing `mecha serve` wrote, and no request for it reached `mecha serve`. |
| 3 | The emailed link and code rung. | The same three-day gate for a vendor with no password. The link appears in no transcript. A message from another sender, one that fails DMARC, one with a link off the stated path, one with a link under that path on another host, one older than the request, one that arrives after the window has closed, or one that arrives while the harness has no request outstanding, is not used. Nor is one addressed to an alias of the entry's address, nor one that names an account other than the entry's, nor any of two that arrive in one window. A code that does not match the recipe's pattern is not used. A link or code already spent on one sign-in is refused for a second. That is each of §6's seven bounds. The gate names the mail provider it was measured on. |
| 4 | Recipe repair drafted by a quarantined pass over an outline of the page (roles and names, no text), installed by the owner. The reconciliation skill calls `invoice_fetch` before it asks the owner for anything. | One full monthly cycle: the count of receipts the owner had to fetch by hand, against step 0's. |

## 10. Deliberately not in scope

- **A free-driving browser agent.** A model that picks URLs inside a
  signed-in session is `Egress::Chosen` with all three legs present from
  its first page. If it is ever built it is its own design. It now has
  one, `BROWSER-DESIGN.md`, which starts from that sentence (its §8).
- **Any write on a vendor's site**: a purchase, a setting, a key. Out of
  scope for a recipe, still. `BROWSER-DESIGN.md` §6 is where a write on
  an enrolled site is held for the owner.
- **Adopting 1Password or Bitwarden as the store** (V2). Importing from a
  manager's export is a later convenience, not a dependency.
- **Google or single sign-on sessions on the server** (V10), and a
  vendor's own passkey prompt.
- **Solving or evading a bot check.**
- **A one-off fetch with no statement** (V12). Asking for one vendor's
  invoice by name needs a destination in the schema, which is a `Chosen`
  tool whose calls are staged for the owner to release. Designed when it
  is wanted.
- **The GitHub collector moving to the vault.** `gh` keeps its login until
  step 1 has held for a cycle (V15); then it is the change to one function that
  `GITHUB-DASHBOARD-DESIGN.md` §8 describes.
- **Moving the secrets mecha already holds**, in this build. V7 makes it
  the direction; each is its own client to change, so each is its own
  change after step 1 has held for a cycle. The order is by how well the
  secret fits *attach*:
  1. *A key sent as a header to one host*: the factory's scoped keys, a
     GitHub token. A change to one function each, the same shape as
     step 1.
  2. *The model providers' keys.* The agent's own process uses them, so
     it becomes a client of the proxy and every cloud request takes one
     more hop on the same machine. With the vault down there is no cloud
     model; the local one needs no key. And a proxy that adds a header
     reads what it forwards: the vault's process would see every prompt
     and every reply in clear, which a key store has never had to be
     trusted with. That is to be weighed when this item is designed.
  3. *OAuth tokens* (mail, calendar, documents). The vault would hold the
     refresh token and do the refresh itself, which moves
     `mecha-mail`'s token lifecycle into it.
  4. *A long-lived connection* (Slack's socket) and *a third-party MCP
     server that wants a key in its environment*. Neither fits: the first
     needs the proxy to carry a websocket, and the second can only be
     served by handing the value to a child process, which is the verb §3
     says does not exist. Each needs a design of its own, and the second
     may stay outside the vault. A connector written for mecha is not the
     second: it asks the vault (V23).
- **The browser route (step 2) on a Mac.** Step 1 on macOS is §12,
  measured and ruled (V21) on 2026-12-16; the signed-in browser
  there is `SITE-SESSIONS-DESIGN.md`.

## 11. Open

One question is open, O12, raised while step 1 was built (2026-12-14).
O13, from §12, was ruled on 2026-12-16 as V21.

**O12. Does a month need the owner to say "that is all of it"?** As
built, a month's list is every vendor its marked mails showed, and each
mark sends the vault the list as it then stands. That was chosen on the
guess that a statement can come as several mails. Step 0 found the list
of one cycle in one mail body (§9); whether a second mail ever comes for
the same month is what is not known. Nothing says the last mail has been
marked, so a fetch asked for after the first mark answers for a list
that may be short, and reads as the month. The choices: (a) leave it,
and a later mark lengthens the list; (b) a month is closed by the
owner's own act, and `invoice_fetch` refuses a month that is not closed
as it refuses one with no list; (c) one mail a month, a second mark
replacing the first. Recommended: (a) until the first real statement
shows whether it is one mail or several, then (c) if it is one and (b)
if it is several.

Everything before it is ruled. O1 and O3 were ruled on 2026-12-12 and are V5 and V6; O5
and O6 are V8 and V10; O8, rewritten after V11, is V12. O2, O4 and O7 were
ruled on 2026-12-13 and are V13, V14 and V15; O9, in two halves the same
day, is V16 and V17. O10 and O11 came from step 0's run on 2026-12-13 and
were ruled that day as V19 and V20, each for the option this file
recommended, (b). The options that were not taken, for the record: for
O10, saving the mail into the chat folder and marking the file, or taking
the mail by its sender with no mark; for O11, leaving a newer charge to
the next list, or a sign-in ahead of the list, which V11 rules out.

## 12. macOS

The owner asked for the vault on a Mac too (2026-12-15). Step 1's vault is
the API route and nothing of a browser, so what a Mac changes is the
layout of §3's first row (V13) and where its key comes from; the crate
itself already builds and passes its tests there (97, 13, 7 and 5 on
2026-12-16, with `tests/install.rs` compiled out, being Linux's). The
browser route (step 2) on a Mac is `SITE-SESSIONS-DESIGN.md`: a VM of the
vault's own, since the open browser's belongs to a login.

### 12.1 What was measured

On this Mac (macOS 27.2.1, Apple M5 Max, FileVault on), 2026-12-16, with a
probe the owner ran once with `sudo`, which made a system user, a
LaunchDaemon and a socket, measured them, and removed all of it.

1. **A system user of its own exists on a Mac as on Linux.** `dscl` made
   `_mechavaultprobe` (uid and gid 450, shell `/usr/bin/false`, password
   `*`, hidden from the login window); its home, `/var/db/…` at `0700`,
   could not be listed by the owner.
2. **launchd makes the socket, owned as systemd's is.** A LaunchDaemon with
   `UserName` set to that user and a `Sockets` entry (`SockPathOwner` the
   vault's uid, `SockPathGroup` the owner's group, `SockPathMode` 432,
   which is `0660` written in decimal, since a property list has no octal
   and `<integer>0660</integer>` is read as decimal 660 (`launchd.plist(5)`),
   the same three as the Linux unit's `SocketUser`, `SocketGroup` and
   `SocketMode`) gave a socket of exactly that owner and mode, handed to the
   process by `launch_activate_socket`, which launchd started on the first
   connection and again on the next. The probe's values are not the
   design's: the design's socket is the owner's, not the vault's, and a
   Mac's owner's group is `staff`, everyone's (§12.2). The design's own
   values were measured a day later, as launchd made them (§12.4).
3. **The peer's uid is read on a Mac.** `getpeereid` in the daemon named the
   owner (502), so §3's rule that only root approves and only the owner or
   root asks (`Service::may`) carries over unchanged. A user outside the
   socket's group was refused at `connect`.
4. **The Secure Enclave seals a key for a command-line program with no
   entitlement.** An ad-hoc signed program made a Secure Enclave key, kept
   its wrapped form (a 271 to 284 byte token) in a file, and a new process
   opened a value sealed to it; a different build of the program opened it
   too, so it is not bound to the binary's hash, and a token with one bit
   changed was refused. Rust reaches it through the C API
   (`SecKeyCreateRandomKey` with `kSecAttrTokenIDSecureEnclave`, not kept
   in a keychain; the token from `SecKeyCopyAttributes` under `toid`; and
   `SecKeyCreateWithData` with it to open). `toid` is not documented, but
   CryptoKit's documented `dataRepresentation` is the same bytes: a
   CryptoKit key's representation, given to the C API as `toid`, opened
   the same key (its public key equal) and read back unchanged.
5. **It works from the daemon, with no one logged in to it, and is bound
   to the user that made it.** The LaunchDaemon, as the vault's user, made
   the key on its first start and opened the sealed value on its second.
   The same token file, copied out, opened neither as the owner nor as
   root: `CryptoTokenKit` refused both (`AKSError -536362989`). So a copy of
   the vault's files is useless off this Mac, and on it to anyone but the
   vault's user. Root can still become that user, as on Linux.
6. **Time Machine backs up `/var/db`** (`tmutil isexcluded` says
   `[Included]`), so a plain key file there would be in every backup, unless
   it is excluded: `tmutil addexclusion` on a file marks it with an
   attribute it carries (`com.apple.metadata:com_apple_backup_excludeItem`,
   whose key is `com_apple_backup_excludeItem`; the start reads the
   attribute by its full name), and
   `tmutil isexcluded` then says `[Excluded]`. The start's predicate is
   that attribute, the one the installer set, and not `tmutil isexcluded`:
   a key excluded some other way (`tmutil addexclusion -p`, a path rule
   with no attribute) is refused, and the start runs no subprocess.
7. **`sudo` on a Mac reads `/private/etc/sudoers.d`** (the `includedir`
   line is there) and remembers a password for 5 minutes by default, so
   step 1's drop-in, `timestamp_timeout=0` for the vault's binary, is as
   needed on a Mac as on Linux.
8. **A confined tool cannot reach the socket.** Under `(deny network*)` a
   connect to a unix socket was refused (`EPERM`); allowing only IP traffic
   let it through. That probe's profile was written for it; the same
   refusal was then measured under the documents profile mecha builds
   (`seatbelt::profile`). That profile imports `system.sb`, which allows
   `network-outbound` to a few sockets it names, none of them the vault's,
   and puts `(deny network*)` last; so the refusal is measured as a
   property of the real profile and not of the probe's. The connect is
   refused with
   `Operation not permitted`, and with the network open it connects
   (measured 2026-12-17 on the owner's Mac by the test that repeats it,
   `a_unix_socket_outside_the_call_is_unreachable_unless_the_network_is_open`
   in `seatbelt_backend.rs`, which lands with step 1's code, #1125, where
   CI's macOS job runs it). Code mode's worker profile has no `system.sb`
   and no network allow under `(deny default)`, so it refuses by having
   nothing to allow. So on a Mac it is the network rule alone that keeps a
   Seatbelt-confined process from the socket, Seatbelt having no mount
   namespace. Today that is enough: `[sandbox]` refuses Seatbelt for
   `shell` and MCP servers (`SEATBELT_IS_DOCUMENTS_ONLY`), and the three
   things it does confine, document extraction's parser, its layout stage
   and code mode's worker, deny the network in every profile. A `docker` sandbox mounts no socket,
   and a Mac has no `landlock`. **That rests on literals in `mecha-core`**
   that nothing ties to the vault, so a Seatbelt surface given the network
   would be `landlock`'s case (§3) with nothing said: a process that cannot
   read the mecha home could use an entry. So the Mac's start check has
   `landlock`'s shape and is not left to memory: the `invoices` feature
   refuses to start, by name, while any Seatbelt-confined surface allows
   the network, asked of each surface as mecha builds it, not from a list
   kept beside them (§12.4). What is asked, as #1125 builds it
   (`mcp::vault_reach_refusal`): of document rendering and the layout
   worker, the `network` setting their own constructors give the sandbox,
   which needs no program found and no workspace, so a Mac without
   poppler, or with `documents` off, is asked the same and starts; of code
   mode's worker, whose profile is text, that text built for a stand-in
   workspace and read for any `allow` of the network. Only that build can
   fail, so the check has three answers, not two: a profile that cannot be
   built refuses the start by that name, as one that allows the network
   does. A surface Seatbelt does not confine (`confine = "none"`) has no
   profile to read and is no refusal of this check's: nothing
   Seatbelt-confined is reaching the socket there, and what an unconfined
   tool reaches is §3's question, not this one.

### 12.2 The layout

The same parts as §3's first row, each in its Mac form:

| | Linux | Mac |
|---|---|---|
| the vault's user | `useradd --system`, which picks a free uid | `dscl`: a hidden user, `_mechavault`, its own group, shell `/usr/bin/false`, password `*`. `dscl` picks no id, so the installer does: the first id from 499 down to 400 that is neither a user's nor a group's, and none free is a refusal; a `_mechavault` already there is kept only if its id is in that same range, 400 to 499. Apple ships system accounts in that range too (`_oahd` is 441), and an update could land one on the vault's uid, the same principal to the kernel; **the service refuses at every start a uid any other account shares**, by name. It reads the accounts with `getpwent` as the vault's user; `dscl` was measured under the owner's `sudo` (§12.1 item 1), and the read as the vault's user was measured by §12.4's gate on 2026-12-17: the service started under launchd, which it does only after that read lists `root` and `nobody` and finds the uid unshared. A read that ends in an error, or does not list `root` and `nobody`, is not the whole directory, and is refused by name, since a check over part of it would pass by reading nothing. Those two are in the flat `/etc/passwd`, which on this Mac (macOS 27.2.1) also holds the accounts Apple ships (132 entries measured, `_oahd` among them), so they do not show the directory was read. What does is the third refusal, which is by name: at its own socket the service's uid must be `_mechavault`'s and no other account's (#1125, `accounts::uid_is_only`), and the client asks the same of a vault uid it reads at that socket. `_mechavault` was made by `dscl` and is in the directory only (measured: not in `/etc/passwd`), so a read served from the flat file, or one the directory declined, does not find it and the start is refused; the service finds itself by name or does not start. A count would not do: an account Apple shipped onto the vault's uid, read from the flat file while the directory answered nothing, is one account at the uid and is not the vault. The refusal lasts until the uid is the vault's alone again, so an update that lands an account there stops the vault at its next start and it stays stopped, unattended or not. That is kept, unlike V22's warning, because a shared uid is the same principal to the kernel and reads the key, which FileVault off does not let any local account do. **Getting back is not built and not measured**: the refusal names the accounts, `mecha doctor` does not yet name it, and no command moves the vault's id. By hand, as root, it is the daemon booted out, `_mechavault`'s `UniqueID` and its group's `PrimaryGroupID` changed with `dscl` to a free id in 400 to 499, `/var/db/mecha-vault` given to the new id with `chown -R`, and the installer run again; the key and the store are files in that directory and move with it. It is open. The check is on the uid alone: nothing the vault holds gives its group a bit (state `0700`, key `0600`, the socket's group bits `0`), so an account sharing the gid gains nothing; the installer avoids a used gid only so the group stays the vault's own |
| the next step `mecha features` prints | `sudo scripts/vault/install.sh …` | `sudo scripts/vault/install-macos.sh …`: the `invoices` feature's install hint is one value per system, as the socket's path is, or a Mac is told to run Linux's installer |
| its state | `StateDirectory=` `0700` | `/var/db/mecha-vault`, `0700`, the vault's |
| the service | a system unit | a LaunchDaemon in `/Library/LaunchDaemons`, root's, `0644`, `UserName` the vault's user |
| the socket | `mecha-vault.socket`, `/run/mecha-vault/vault.sock` | the daemon's `Sockets` entry, `/var/run/mecha-vault.sock`, where the probe measured it; the service takes it from `launch_activate_socket` where Linux takes `LISTEN_FDS`. A Mac has no `/run`, so `relay::SOCKET`, documented today as the path "on every machine", becomes one value per system, and so does the mode of a socket the service binds for itself when no unit hands one over (`bind`, `0660` on Linux; on a Mac `0600`, and only where the user that binds is the owner it answers, V13's same-user case: a socket the service binds is its own user's, so one the vault's user bound would answer nobody, and that start, the daemon's user run by hand with launchd handing nothing over, is refused by name, #1125, `a_vault_binding_for_another_user_is_refused_on_a_mac`). On both systems the socket's own owner, group and mode are its gate (Linux's directory is `0755`); a Mac's is flat in `/var/run`, which macOS empties at boot, and launchd makes it again at each. **The owner's group is not the Linux one's**: there `useradd` gives each user a private group, and on a Mac every standard account's is `staff`, so `0660` to the owner's group would let any local account connect. A Mac's socket is the owner's, the vault's group, `0600` (`SockPathMode` 384): only the owner can connect, and root, which approves. The service's uid check (§12.1 item 3) is unchanged; this is the layer before it. **It is not Linux's gate**: the owner's own processes can `chmod` a socket the owner owns, where on Linux it is the vault user's. What that buys them is other accounts reaching the parser, which the uid check then refuses; the owner's processes are already the ones it answers. A group of the vault's own with the owner its only member would keep Linux's shape, and is not taken: the kernel learns that membership from the directory service at each connect, one more part on the path every fetch uses, against a widening only the owner's processes could make |
| the binaries | `/usr/local/bin`, root's | the same, root's (`/usr/local/bin` is `root:wheel` `0755` on a Mac); `install.sh`'s check that only root can write the directory reads a Mac's access lists with `ls -le`, as Linux's reads `getfacl` |
| the key | `LoadCredentialEncrypted=` | a file only the vault's user reads, kept out of Time Machine (V21, §12.3) |
| the definitions | `/etc/mecha-vault-vendors`, root's | the same path, which is `/private/etc` |
| approval | `sudo mecha-vault approve`, `timestamp_timeout=0` | the same drop-in in `/private/etc/sudoers.d` |

The installer is a Mac sibling of `scripts/vault/install.sh` with the same
checks and the same refusals: the owner neither root nor nobody, a binary
only root can replace, the drop-in parsed by `visudo -c` before it is put
in place, the measured state said at the end. §3's costs
hold on a Mac: `sudo` at setup and at every update of the vault's binary,
secrets that belong to this machine, and nothing the owner can open. **Three
more are a Mac's own**, each named with what is built against it:

- **A copied disk is closed by FileVault alone.** Under (b) the key is a
  plain file, so the only thing between a copied or removed disk and the
  key is FileVault being on and locked; Linux's host credential does not
  lean on disk encryption for that row (§3). §12.1 measured with FileVault
  on. Ruled as V22: the installer refuses with FileVault
  off (`fdesetup status`, which answers without root, measured as the
  owner on 2026-12-17), unless `--allow-no-filevault` takes the risk;
  afterwards the vault's start warns on its log and `mecha doctor` names
  it, and neither refuses. At the start only an answer that begins
  "FileVault is On" is silent: any other answer, the empty one of a
  command that failed, and a command that did not run each warn, by a
  unit test (#1125, `filevault_warning_for`). So the log of a start as
  the vault's user that held no warning, read on 2026-12-17 with FileVault
  on, shows `fdesetup status` answered that user "On". The warning itself
  was not seen on the Mac, which would take a start with FileVault off.

- **No systemd hardening, and a Seatbelt profile in its place.** Linux's
  unit gives the service `ProtectSystem=strict`, `ProtectHome=yes`, private
  `/tmp` and devices, no capabilities, `NoNewPrivileges` and a closed set
  of address families, and the service parses vendor bytes in-process
  (`Service::fetch_bounded`), so those bound a parser bug to the vault's
  own state. A LaunchDaemon has none of them; without more, on a Mac the
  same bug reads what the vault's user can, which is everything
  world-readable, the owner's home included. The plist sets `Umask` 0077,
  and **the daemon runs under a Seatbelt profile**: launchd starts
  `/usr/bin/sandbox-exec -p <profile> /usr/local/bin/mecha-vault serve …`,
  and `sandbox-exec` applies the profile and execs the vault in the same
  process, so launchd's job is the vault's pid (measured, §12.4). The
  profile (`install-macos.sh`, `daemon_profile`) is `(deny default)` over
  Apple's `system.sb`, whose grants include the account services the
  start's account read uses (opendirectoryd's `libinfo`, so the
  `mach-lookup` `seatbelt::worker_profile`'s note found missing under a
  bare `(deny default)` is there), and then only what was measured to be
  needed: running the vault and `fdesetup`, and forking to start it;
  `fdesetup`'s own needs (diskarbitrationd, the APFS user client, file
  metadata); the system's read-only trees and the devices; the vault's
  own directory read and written; the definitions read; TCP out and
  mDNSResponder's socket, for fetches; `network-inbound` on the
  socket's path; and `file-write-create` on the socket's directory, the
  directory itself and nothing in it, which launchd also asks before it
  hands the socket over (§12.4). Nothing else is read or written: no home's contents, not
  `/private/etc` beyond the definitions, and nothing outside the vault's
  directory. Metadata is readable everywhere (a name, a size, `stat` of
  any path), as in the documents profile, since path resolution needs it
  along every ancestor; a directory's listing and a file's bytes are not.
  TCP out is not narrowed to 443, since an entry's origin may name its
  own port (`entry::Origin`). Where a fetch may go is still the vault's own check
  (`attach.rs`, `mecha-netguard`), as on Linux, whose address families do
  not narrow it either. **It fails closed twice**: a profile that does not
  apply stops `sandbox-exec` before the vault runs, and the vault serves
  launchd's socket only where the kernel says it is confined
  (`sandbox_check`, `confinement_refusal`), so a plist without the wrapper
  refuses the start by name; a socket the vault binds itself (a start by
  hand, a test's) is not asked. The installer runs the new binary under
  the profile before it replaces the old one, and the installed one again
  before launchd is given it, so a profile that does not apply changes
  nothing. **A missing grant
  of `fdesetup`'s is never a silent pass**: without one it answers "Off"
  or nothing, and V22's warning says so.
- **The socket's directory is not the vault's.** On Linux
  `/run/mecha-vault` is root's, made by the socket unit, so only root can
  unlink the name. On a Mac the socket is flat in `/var/run`, measured on
  2026-12-16 as `root:daemon` `0775` with no access list, the group holding
  root and the `daemon` account only. A process of that account could
  replace the socket with a listener of its own between starts, which the
  service's uid check cannot see, since it is not the service; the owner's
  processes cannot. What such a listener would be handed is the worst
  thing here: `Client::add` writes the secret onto the connection, in the
  clear, as the owner types it into `mecha-vault add`, and Linux's client
  makes no peer check because there the name is proof. So on a Mac the
  client makes one: at the vault's own path it reads the other end's uid
  (`getpeereid`, measured on the service's side by §12.1 item 3) and sends
  nothing unless it is root's or the vault's, refused by name (#1125,
  `client::peer_is_the_vault`). Root is what it reads when launchd made the
  socket: launchd calls `listen`, and a unix socket's peer credentials are
  the listener's, not the accepting process's (inferred from XNU, and
  measured from the client's side by §12.4's gate on 2026-12-17: the
  owner's client was answered at the vault's path, which it is only after
  reading root or the vault's uid there). Only root can be read that
  way. The vault's uid is taken only while no other account holds it,
  from the same account read the service's start makes, since an account
  sharing it is the same principal to the kernel (the uid row above) and
  would pass a check on the uid alone. That holds wherever the socket
  sits. A
  directory of the vault's own would close the substitution itself, not
  only its effect; it needs launchd to bind in a directory that survives
  boot, and launchd's handling of that (an existing file at the path, a
  missing directory) is not measured. With the client's check it is no
  longer needed for the secret, and it stays open.

### 12.3 The key

Two places a Mac can keep it, by what a copy of the vault's files is
worth. The System keychain is not weighed as a third, and that is an
inference, **not measured**: its items are gated by securityd's per-item
access list, not the file's mode, and whether a LaunchDaemon running as
the vault's user (not root, V13) can add and read its own item there was
not probed. V21 is ruled without it; were it ever weighed, one `SecItemAdd`
and `SecItemCopyMatching` from such a daemon settles it:

| | A copied disk or backup | The owner's processes | Root |
|---|---|---|---|
| (a) Sealed to the Secure Enclave by the vault's user | nothing: the token opens on this Mac only (§12.1 item 5) | nothing: refused even with the file in hand | can become the vault's user |
| (b) **A plain file the vault's user can read, excluded from Time Machine** (ruled, V21) | a disk: nothing while FileVault is locked; a backup: the key is not in it (§12.1 item 6), while the sealed store is, as `/var/db` is backed up, and is useless without the key, as Linux's is off its machine | nothing, by the file's mode | reads it |

(b) is the simplest that holds: the installer makes 32 random bytes as
root into the vault's home, `0600`, the vault's, and excludes the file from
Time Machine; the service reads it at start, with no one at the Mac, after
any restart. The owner ruled it (V21) for two needs: the agent uses the
vault with no one at the Mac, and it works reliably. **Its start refuses,
by name, a key file that is missing, not a plain file, the wrong length, readable by anyone
but the vault's user by its mode, carrying any access list (which grants
past the mode, so `0600` alone shows nothing), or not excluded from Time
Machine**; the installer
makes the key and the service never does, so "no key" is never "first
start".

**The installer refuses a symlink, or anything but a plain file, at the
key's path** (`install-macos.sh`, `not_a_plain_key`), and asks for it to be
removed. The vault's home is the vault user's, not root's, so that user can
put a link there, and the installer runs as root: `chown`, `chmod` and a
redirect all follow a link, so root would change, or write through to,
whatever it names. Nothing at the path is not a refusal; the key is then
made there. By a test (#1125,
`a_link_where_the_key_goes_is_refused_before_root_touches_it`), not by
an install on the Mac.

(a) is not built. It is the row closest to Linux's host credential, and
stronger in one way: the file alone opens nothing even to root. Built, it
would work so: the service, not the installer, makes 32 random bytes and a
Secure Enclave key and seals the first to the second, since only the user
that made a Secure Enclave key can open it; it keeps the token and the
sealed key in its home (`0600`, which the probe showed it must set itself,
since launchd's default left them `0644`), and at every start opens the key
that way and nothing else, refusing by name a start that cannot, which
answers `toid` being undocumented. It would make them only into a store
that holds no entry, and refuse to start over one that holds entries with
the token or sealed key gone, so a lost key is a refusal at the start and
not an entry that will not open at a fetch.

The cost of (a) is the cost of §3's first row, sharper: a lost token or a
changed Secure Enclave (a logic board) loses the secrets, which the owner
types in again from their password manager.

### 12.4 Build steps on a Mac

Step 1 on a Mac is §9's step 1 with this layout, and its gate is §9's,
plus:

- the service refuses to start, by name, with its key file missing, of
  the wrong length, readable by anyone but the vault's user by its mode,
  carrying an access list, or not excluded from Time Machine, and starts
  with its own (V21); after a
  restart that nobody logs in after, a fetch is served;
- the socket is the owner's, the vault's group, `0600`, and another
  account, with its default primary group `staff` as the owner's, is
  refused at `connect`;
- `approve` asks for the password seconds after another `sudo`;
- V22's three parts, each by a unit test and none on the Mac, which has
  FileVault on: the installer refuses with FileVault off or its state
  unreadable, and only `--allow-no-filevault` lets it go on
  (`filevault_off_refuses_the_install_unless_the_flag_takes_the_risk`);
  the start warns for every answer but "On" (`filevault_warning_for`);
  `mecha doctor` names FileVault off, or unreadable, where the vault's
  daemon is installed and nowhere else
  (`filevault_off_is_a_finding_only_where_the_vault_is_installed`).
  **Not built:** the install records nowhere that the flag was given, so
  the warning and `doctor` say the same of a Mac installed with the flag
  and of one whose FileVault was turned off afterwards;
- the service starts under launchd as the vault's user, which it does only
  after its account read lists `root`, `nobody` and its own account, alone
  at its uid (§12.2's uid row);
- the owner's client is answered at the vault's own path, which it is only
  after reading root's or the vault's uid at the other end (§12.2's socket
  bullet); a listener of any other uid is refused before a byte is
  written, by a unit test (#1125, `only_the_expected_uid_is_spoken_to`),
  since planting one at the vault's path takes root or `daemon`;
- a child confined by the profile mecha builds for documents fails to
  connect to the socket, beside the same call with the network open that
  connects. No config gives a Seatbelt surface the network (each denies
  it by a literal in `mecha-core`), so the refusal for one that does is
  shown by unit tests that build each profile with the network open, not
  on the Mac (#1125, `vault_reach_tests`). A profile that cannot be built
  refuses the start by that name and is never read as one that denies,
  by a unit test on the build's error
  (`a_profile_that_cannot_be_built_is_a_refusal_not_a_denial`).

- the daemon runs under its Seatbelt profile: launchd's job is the
  vault's own pid with `sandbox-exec` gone from it; the vault answers on
  launchd's socket, so its kernel reading said confined; and a start
  without the wrapper is refused by name (§12.2's hardening bullet).

The installer needs root and `launchd`'s system domain, which a
GitHub-hosted runner does not give a test to use, so the gate runs on the
owner's Mac, as the open
browser's does (its step 7, which #1101 adds), and the installer's own
checks say what they found there.

Run on the owner's Mac on 2026-12-17 (the Mac of §12.1, macOS 27.2.1, FileVault on), and what
each found; these are a day later than §12.1's, which that section's date
does not cover:

- the installer made `_mechavault` at uid and gid 499, the key and its
  directory, and the daemon; the service started under launchd and
  answered the owner, so its account read and its key checks (mode, Time
  Machine, no access list) passed as the vault's user;
- `launchctl kill TERM` ended it and the next call started it again, with
  a new pid and exit status 0;
- the socket is `srw-------`, owner the owner, group `_mechavault`, with
  no access list (`ls -led /var/run/mecha-vault.sock`), which is the
  layout's row as launchd made it from `SockPathMode` 384;
- `nobody` was refused at `connect`. `nobody`'s group is `nobody`, not
  `staff`, so this shows the socket gives nothing to other accounts, and
  not the case the bullet above names;
- `sudo mecha-vault list` asked for the password straight after `sudo
  true` had;
- the owner's client was answered at the vault's path, where the other end
  reads as root, launchd having called `listen`;
- the start's log held no FileVault warning (§12.2).

The Seatbelt profile was measured on the same Mac on 2026-12-18 (macOS
27.2.1), as the owner and with no `sudo`, so as a launchd agent in the
owner's own domain and a service by hand, not as the daemon; the profile
was `daemon_profile`'s for paths of the probe's own:

- the vault served under it with a socket launchd handed over: `list`
  and `vendors` answered, and `launchctl kill TERM` ended it and the next
  call started it again. Started by hand under it (binding its own socket,
  the one grant added), `list` and `check` answered and an entry was added
  at a terminal.
  launchd's job pid was the vault's, `sandbox-exec` having exec'd it. The
  start logged no FileVault warning, so `fdesetup` answered "On" under the
  profile. The system log held no denial of the vault's;
- the same agent with no wrapper was refused at its start, by name, and
  one whose profile did not parse never ran the vault;
- each grant was removed in turn: without the fork, `fdesetup` could not
  be run and the start warned; without diskarbitrationd, the APFS user
  client or metadata, `fdesetup` answered nothing or "Off" and the start
  warned; without `network-inbound` on the socket's path,
  `launch_activate_socket` failed with 159, "Sandbox restriction"; without
  mDNSResponder's socket a name did not resolve, and without TCP out a
  connect to port 443 failed (both with `nc` under the profile, which
  resolves and connects as the vault does; a vault fetch needs an approved
  entry, and so `sudo`). A `system-socket`, `sysctl-read` or
  `signal` grant changed nothing and none is given;
- under the same file rules, `ls` of the owner's home, a read of a file in
  it and of `/private/etc/hosts`, and a `touch` beside the vault's
  directory were each refused, where the same commands unconfined
  succeeded; a `touch` in the vault's directory succeeded. A test repeats
  the start and the refusals on every macOS CI run
  (`the_vault_serves_under_its_daemons_profile_and_the_profile_holds_the_rest`).

**What that measurement missed, and the first install found.** The
probe's socket was in the vault's own directory, which the profile lets
the vault write, so it said nothing of a socket elsewhere. The daemon's is
in `/private/var/run`, and the first install under the profile (espeon,
2026-12-18, #1149's) never answered: launchd ran the vault every ten
seconds and each start ended with `launch_activate_socket` failing with
159, the sandbox's report naming `deny(1) file-write-create
/private/var/run`, the socket's directory. Reproduced the same day without
`sudo`, as a job of the owner's with its socket in a directory the profile
grants nothing in and no socket file at the path when it was loaded, as
the installer leaves it:

- under `(allow default)` the socket was handed over; denying
  `network-inbound` or `file-write-create` failed it with 159, and no
  other of the ten file and network operations denied one at a time
  did;
- `file-write-create` on the socket's path, on any name in its directory,
  or on `/private/var/run`'s subtree did not let it through; on the
  directory's own path, as a literal, it did. So it is that grant the
  profile adds, and only it;
- under the profile with it, a `touch` and a `mkdir` in the socket's
  directory were refused, where the same `touch` unconfined made the
  file: the grant names the directory, and a create is checked against
  the new entry's path, so nothing can be made there.

**It is macOS 27's ask.** CI's runner, on macOS 26.7.3, handed the
socket over without the grant, so macOS 26 does not check it; the grant
changes nothing there and is given on every version. A test repeats the
hand-over on every macOS CI run, as a launchd job of the runner's with no
socket file at the path; its control, the same job without the
directory's grant, must fail with 159 on macOS 27 and later and is not
asked before
(`launchd_hands_its_socket_to_the_vault_under_the_daemons_profile`). CI's
runner is on 26, so CI shows the grant is enough, and only a Mac on 27
shows it is needed.

**Not run with the profile:** the daemon itself with the grant, as
`_mechavault` under launchd's system domain from the installer, which
needs the owner's `sudo`, and a real fetch, which needs an approved entry.

Not run: a restart that nobody logs in after, then a fetch, which needs a
vendor entry; a start with FileVault off; and a `connect` by a second
standard account, whose group is `staff` as the owner's is, which this
Mac does not have. The mode above gives the group and others no bit, and
the group is the vault's and not `staff`, so the kernel refuses that
account as it refused `nobody`; it is reasoned from the measured mode,
not measured.

## Sources

Read 2026-12-12.

- 1Password for Claude, security: <https://support.1password.com/1password-claude-security/>
- 1Password, agentic autofill: <https://1password.com/blog/closing-the-credential-risk-gap-for-browser-use-ai-agents>
- browser-use, sensitive data: <https://docs.browser-use.com/customize/sensitive-data>
- Use Claude in Chrome safely: <https://support.claude.com/en/articles/12902428-use-claude-in-chrome-safely>
- Claude, custom connectors: <https://claude.com/docs/connectors/custom>
- MCP authorization: <https://modelcontextprotocol.io/specification/latest/basic/authorization>
- Cloudflare, human in the loop: <https://developers.cloudflare.com/browser-run/features/human-in-the-loop>
- Device Bound Session Credentials: <https://blog.google/security/protecting-cookies-with-device-bound-session-credentials/>
- `systemd-creds`: <https://www.freedesktop.org/software/systemd/man/systemd-creds.html>
- DigitalOcean, invoice PDF: <https://docs.digitalocean.com/reference/pydo/reference/invoices/get_pdf_by_uuid/>
- AWS, `GetInvoicePDF`: <https://docs.aws.amazon.com/aws-cost-management/latest/APIReference/API_invoicing_GetInvoicePDF.html>
- Google Cloud, getting an invoice: <https://docs.cloud.google.com/billing/docs/how-to/get-invoice>
- OpenAI, API billing and invoices: <https://help.openai.com/en/articles/6640792-api-billing-and-invoice-timing>
- Anthropic, Console sign-in: <https://support.claude.com/en/articles/13371040-log-in-to-your-console-account>

For §12, read 2026-12-16, beside what was measured on the owner's Mac:

- `launchd.plist(5)`, the `Sockets` keys (`SockPathOwner`, `SockPathGroup`, `SockPathMode` and its decimal note), on this Mac's `man`.
- `launch_activate_socket`, as declared in this Mac's SDK (`launch.h`).
- Apple's Security framework documentation: `SecKeyCreateRandomKey`, `kSecAttrTokenIDSecureEnclave`, `SecKeyCopyAttributes`, `SecKeyCreateWithData` (whose `toid` attribute it does not document).
- Apple's CryptoKit documentation: `SecureEnclave.P256.KeyAgreement.PrivateKey` and its `dataRepresentation`.
- `tmutil(8)`, `addexclusion` and `isexcluded`, on this Mac's `man`.
