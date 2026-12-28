# General browsing — design

**2026-12-28.** §5 now includes emailed codes and links for enrolled
sites, with or without a password. See `SITE-SESSIONS-DESIGN.md` §4
for the gate still open.

**2026-12-14.** What is being designed: a model in mecha drives a web
browser, on any site, signed out or signed in as the owner. The owner
ruled on every decision the day it was written (§0); §10 is the order.
**Built so far (2026-12-16)** — Step 1 has the vetting proxy, Chrome in
its jail, page readings, the `browser` and `browse` tools, registration and
the task-set gate (`mecha-core/src/browser/`, `tool/browse.rs`,
`tool/browse_gate.rs`). The schedule checks in §8 item 2 and the reserved
driver names in §8.1 are in place. Loop tests cover the first call from
a private conversation and from an already armed one separately.
**Step 2, built 2026-12-21** (`browser/record.rs`, `browser/control.rs`,
`web/src/lib/BrowserView.svelte`): the live view and the step record, §7.
`[features] browser` remains off by default.
**Not built** — the `download` action, whose cap check in §10 is held
with it and measured before the action ships, and step 6, a browse-only
schedule carrying its last answer (`carry_last_answer` and `browse` are
still exclusive on one schedule). Steps 4 and 5, signed-in sites and held
writes, were built 2026-12-27 and 12-28; `HANDOFF.md` has what is open.

The owner's words (2026-12-14): "I want to allow general browsing I think.
It will make the system more flexible and resilient to different ways to
login and also help with debugging." And, the same day: "this seems like it
will be a critical feature and requires careful thought for security", and
that a browser driven by a hosted assistant is something the owner already
uses routinely, so "this will be a heavily used feature eventually".

## 0. Rulings

| # | Ruling |
|---|---|
| BR0 | **mecha gets general, model-driven browsing.** Read as: the direction, with the shape still to be ruled (§9). It reopens `VAULT-DESIGN.md` V4, whose reading was "per-vendor recipes, not a free-driving browser agent", and that file's §10, which left this to "its own design". This is that design. |

Taken the same day, to the six questions §9 held, each put with its
options and a recommendation. The owner's words are quoted.

| # | Ruling |
|---|---|
| BR1 | **The open browser is built first.** "yes". |
| BR2 | **Signed-in work uses a separate profile per enrolled site, in the vault's service.** "go with recs. separate profile per enrolled site in the vaults service". Not the owner's own browser (§3). |
| BR3 | **Every write on a signed-in site is held for the owner**, with "always allow this kind" per site (§6). "go with recs". No site is free to act on, and no model judges which acts are risky. |
| BR4 | **A browse proposed from a chat that holds private data is staged**: the owner reads the whole task and releases it (§8). "staged". |
| BR5 | **Unattended runs may browse**: the open browser for owner-written schedules, site sessions read-only, writes wait (§8). "go with recs". Refined 2026-12-15, "go with your recs": a schedule that carries its last answer may not browse, and the owner is told when it is written or edited (§8 item 2); step 6 later lets a browse-only schedule carry. |
| BR6 | **The open browser's live view needs no passkey**; a site session's keeps it (V16). "go with recs". |
| BR7 | **Using a signed-in site happens in mecha, and managing the vault on the vault's page** (2026-12-23). The owner: "using the browser and vault should be seamlessly integrated into the webui not the vault UI. It is a bad UX to have to be clicking and going to different sites to approve something from an autopilot task or chat." So a held write, an allowed kind and a site session's live view are cards in the chat or the task that met them (§6, §7), with the passkey asked for in place. Adding a secret, enrolling a site or a device, and approving or removing an entry stay on the vault's page. The cost was put to the owner before the "yes": mecha shows what is approved, and pictures of signed-in pages pass through it. Changes where BR6 and V16 are carried out, and not that they ask for the passkey. |

The rulings from the macOS work, BRM1 to BRM7 (2026-12-15 to 17), are in
§12, beside the measurements they rest on.

## 1. What changes, and what must not

`VAULT-DESIGN.md` rests on two properties: **no model reads a secret, a
sign-in page or a vendor page**, and **no model chooses a destination**.
General browsing gives up the second by definition and half of the first:
a model reads pages and picks where to go.

So it is not a loosening of the vault's browser. It is a second thing
beside it, and three of the vault's rules cross over unchanged:

- **No model ever reads a secret.** The vault fills a password; the model
  asks for the fill and never holds the value (§5).
- **`invoice_fetch` stays as it is.** A recipe is still the right tool for
  a vendor that repeats every month: no model in the loop, nothing to
  inject, nothing to approve. General browsing is for what has no recipe.
- **Bot checks are not evaded.** A CAPTCHA or a new-device page stops the
  run and goes to the owner (§6).

## 2. The threat, stated before the design

A browser a model drives is all three legs of `TRIFECTA.md` in one tool,
and one thing the trifecta does not name.

- **Untrusted content.** Every page is someone else's words, read by the
  model that decides the next click.
- **A way out the model chooses.** A navigation is a send: the address
  carries whatever the model puts in its path and query. So is typing into
  a form. This is `Egress::Chosen`, and `EGRESS-DESIGN.md` D9 already
  says a host allowlist does not make it less.
- **Private data**, the moment the session is signed in: the account's
  pages are the owner's.
- **Authority.** A signed-in session can *act* as the owner: buy, send,
  delete, change a setting. An injected page does not need to get data
  out to do harm. No leak guard covers this, because nothing leaves.

The hosted products the owner uses answer these with per-site permission,
a confirmation before a risky act, and classifiers that look for an
injection. Classifiers are a model's judgement, and this repository's rule
is that a guard is structural or it is not a guard. What follows keeps
permission and confirmation, puts them in the service and not in a prompt,
and adds what a local, single-owner install can do that a hosted one
cannot: separate browsers that share nothing.

## 3. Two browsers, never one

The split is by whether a session holds the owner's sign-in, and the two
share no profile, no cookie and no process.

| | The open browser | A site session |
|---|---|---|
| Signed in | Never | To one site the owner enrolled |
| May reach | Any public address the owner's `[security]` domain lists admit | That site's listed hosts, nothing else |
| Profile | New per run, deleted at its end | One per site, kept |
| Runs in | mecha, in the browser tool's own `bwrap` jail, which does not depend on `[sandbox]` | A wall the vault's service opens: its own VM on a Mac, a unit of its own on Linux (`SITE-SESSIONS-DESIGN.md` §3) |
| Reads (`GET`) | Free | Free, to the listed hosts |
| Writes | Free: there is no account to act on | Held for the owner (§6) |
| Legs it brings | Untrusted, `Chosen` | Untrusted, private, and a way out bounded to the site |

**Why not the owner's own browser and profile**, which is what a browser
extension uses. Three reasons. V3: the owner has no easy browser on the
host. One profile holds every sign-in at once, so a page read on one site
is one click from acting on another. And the owner's real sessions would
then be mecha's to lose.

Both are real Chrome, driven over a pipe and never a debugging port, with
the flags and the vetting forward proxy `VAULT-DESIGN.md` §4 lists: Chrome
resolves nothing itself, loopback goes through the proxy, WebRTC's direct
routes and QUIC are off, and the proxy refuses any name that resolves to a
loopback, private, link-local or tailnet address (`mecha_netguard`). A
live third-party page that could reach this machine's own services would
reach the model server and the web app.

On a Mac the wall is a Linux VM and the browser is a pinned Chrome for
Testing build in it (§12, BRM3). On both systems the one route out is the jail's
standard input and output, one multiplexed pipe to the proxy (BRM2), with
no socket file: what a page sends leaves by standard output, and the
answers come back on standard input.

**The flags are the second layer, not the first.** The browser's process
has no network of its own: it runs in a jail with every namespace
unshared, and its one route out is that pipe to the proxy. A flag that a
later Chrome renames or ignores then costs pages that fail to load, not a
page that reaches this machine. So the jail is load-bearing, and **a jail
or a pipe that cannot be built refuses the call; it never falls through to
a browser outside it.** With the feature on, a machine that cannot build
the jail (no `bwrap`, user namespaces off) refuses the start, as a sandbox
that does not work does (`Sandbox::preflight`), and a jail that fails
later refuses that call. One exception, ruled as BRM4: a Mac whose
browser image is not built yet starts without `browse` and says so,
rather than refusing (§12.3); it never runs a browser outside the wall.
A WebRTC data channel is answered the same way. No test opens one: the
flags that turn its direct routes off are asserted in the argument list,
and what keeps it in is the jail, which has no network for a datagram to
leave by and is measured by `a_jailed_browser_cannot_reach_this_machine`.

**The browser tool is `Chosen` whatever its jail.** `shell` narrows its
class to `None` when its sandbox has no network
(`Sandbox::can_reach_network`), because that confinement removes the
route out. This jail keeps one on purpose, the pipe to the proxy, and it
reaches the whole public web. So the browser's class is never derived
from a sandbox's network setting, and a test asserts `Chosen` with the
jail's own configuration.

**The browser asks the network for what a page asks, and nothing else.**
Left alone, Chrome makes requests of its own to its maker: to the default
search engine, for feature checks, and for Safe Browsing's real-time
lookups, which send a prefix of each address visited. Managed policy,
supplied inside the jail, turns them off, and a test with a real browser
fails if any host is asked for that the page did not ask. Safe Browsing
off means no warning page; the reader is a model, and what protects the
owner from a bad page is the jail and the proxy.

## 4. What the model sees and does

**Inside a driver, one tool with a closed set of actions**: open an
address, read the page, click, type, choose, go back, ask about a site request, download, ask for a
sign-in fill. One tool and not eight, because the tool list is the front
of the cached prefix.

**The page comes back as text, never a picture.** A reading of the page's
structure, each thing that can be acted on carrying a short reference the
next action names. A screenshot handed to a driver is a picture of
whatever the page drew, and nothing in it can be quoted or bounded the
way a reading is: every name and every text in a reading is a quoted
string, so a page cannot write a line of it. The loop does mark a
tool-returned image (`ToolOutput::with_image`) as private, but only for
a model that can see images: a local model without vision never gets the
picture, so nothing arms, and that mark is no backstop for the open
browser. The rule is the text-only reading itself. Screenshots exist, for
the owner (§7), and are never shown to a model.

**Every result is from outside** (`ToolOutput::from_outside`), and a site
session's is private too. So a conversation that browses is tainted as one
that fetched. The open browser needs no new rule of the interlock; a site
session needs one, and §8 states it.

**A driver, not the chat, does the clicking, and there are two
drivers, so two tools.** `browse { task }` starts a child run (`Subagent`)
holding the open browser; `browse_site { site, task }` starts one holding
that site's session. They are two tools because a child run's reach is
fixed when it is built, as the union over its registry
(`Subagent::new`), and the interlock reads a tool's declared reach and
never its input. One `browse` with an optional `site` would declare the
union of both, private data included, and the open browser would be
forecast as arming a leg it never touches.

Each driver's only tool is its browser: no mail, no graph, no
`http_fetch`, no shell, **and no file reader**. A download is written into
the run's folder by the browser tool and named in its result; the driver
cannot read it back. That is a rule and not a saving: `fs_read` declares
`private_data`, so a driver holding it would make the parent's `browse`
declare private data too, and the parent's forecast of that call
(`Agent::turn_taint`, which folds the reach of the tools a batch calls)
would refuse it from any conversation that already holds outside
content. What holds the rule is a test that names each driver's whole
registry (§8.1). Two reasons for the child run, and the second is the
security one. Page readings are large and
stay in the child's context. And whatever a page talks the driver into,
the driver holds nothing but that browser. The child inherits the parent's
taint and returns its own (`TRIFECTA.md` channel 4); what it hands back is
prose about outside content, and is treated as that. **Neither driver's
profile may set `trusted_output`.** A shaped vouch comes back without the
outside mark (`Subagent::call`), and `jobs::arm` arms the untrusted leg only
for a result marked external, so a vouched `browse` answer would arm the
parent with nothing: the shape proves the answer's form, and the page chose
its value. The construction check refuses a vouch without a shape and cannot
see this one; the profile is built in code (`driver_profile`), never from
config, and a test holds it there.

## 5. Signing in

This is the owner's "resilient to different ways to login". A recipe
breaks when a sign-in page moves a button. A model reads the page as it
is today.

- **The owner enrols a site**: its hosts, which vault entry signs in to
  it, and how a signed-in page shows the account (the mark, and the
  account name it must show). Enrolling is an approval with the passkey,
  as installing a recipe is (V8). A model cannot add a site or a host.
- **A sign-in page is read by a pass that cannot act, and filled by the
  service.** The driver never reads a sign-in page. When a site session
  lands on one, the service hands the page's reading out through a call
  that is in no model's registry, and mecha runs a quarantined pass over
  it (`quarantine.rs`: no tools, no history) whose whole answer is typed:
  which field is the name, which the password, which a code, which
  control submits, or "this is not a sign-in page". The typed answer goes
  back the same way. The pass runs on mecha's side because the vault
  cannot run one: it has no provider and no edge to `mecha-core`
  (`mecha-vault/tests/no_edge.rs`), and giving it one would widen the
  thing §3 of the vault keeps small. This is the shape of rung 3's
  hand-off (`VAULT-DESIGN.md` §6). Nothing is filled yet, so that pass
  reads no secret. The service then fills and submits. This
  is what keeps "resilient to different ways to login": a model reads the
  page as it is today, and the model that reads it can do nothing.
- **The fill happens only on a page whose origin is one of the entry's
  hosts**, which is what a password manager's autofill does and why a
  look-alike page gets nothing.
- **A document that received a password or a code is never read by a model**
  (the account's name alone is no secret and does not close it, so a page
  may repeat the name in a label and mecha's pass may learn it). Not by
  the driver and not by the pass. The service sees only whether its
  signed-in mark appeared; before any reading is handed out again it has
  navigated or reloaded, so the field is gone. A sign-in in several steps
  repeats: a new document, a new pass, a new fill, up to a small fixed
  number, and then the owner (§6).
- **Removing the secret's text from a reading is kept as a second layer
  and is not the guard.** A site can echo what was typed re-encoded, one
  character a tag, or split across nodes, and a string match sees none of
  those. The guard is the rule above: no model is handed the document.
- **A code from a stored seed** is filled the same way (V6). A stored
  seed takes precedence. For an email-only login the vault tells the
  pass to choose the email button. The owner signs the login address,
  sender and either the code alphabet and length or the exact host and
  path prefix. A link opens in the sign-in view. After either value the
  account check is the only reading.
- **An emailed link or code needs more than a site's hosts.** Rung 3 of
  `VAULT-DESIGN.md` §6 has seven bounds, and two of them read four values
  off a recipe:
  the sender the message must come from, the host and the path a link
  must have, and the pattern a code must match. A site enrolled here has
  no recipe. So enrolment may state those four, as part of what the
  passkey approved, and a site that states them gets rung 3 with all
  seven bounds. **A site that does not state them has no rung 3**: a
  sign-in that asks for an emailed value goes to the owner by live view.
  A link bound to nothing but "a message arrived" is the forged-message
  attack that section describes. Either way the driver never reads the
  mail.
- **A site that signs in through a Google account, or asks for the site's
  own passkey, is the owner's for now** (V10, which said "at first"), by
  live view. V10's revisit is not this design's to make.
- **A sign-in that lands in another account ends signed out**, as the
  vault's does: the page must show the enrolled account name by the
  enrolled mark. Being signed in is not being signed in as the owner, and
  this is the check that catches a stranger's account reached through a
  real message from the real site (the vault's §6).

## 6. Acting as the owner

**The vault holds a request, never a click.** GET and HEAD still go.
A listed kind can go in any act, including the first load. Otherwise only
a click, a choice or typing with submit can leave a request paused. It
must go to one of the site's own HTTPS hosts. The whole body must be
available in Chrome's byte entries, empty or at most 64 KiB of UTF-8
JSON, form data or plain text. The vault checks the address and body
against the stored password before showing anything.

The driver sees the method, host, path, byte count and a short id. Up to
five paused requests wait until the next page act or close. A background
request fails immediately. The latest twenty examples of failed kinds
can be reviewed for future permission. They cannot be sent. A redirect
that repeats a write faces the rule again.

**What holds every write, measured** (2026-12-27, Chrome 159 on Linux,
bare and not in the vault's browser, on pages made for it): a page, a
cross-origin frame, a dedicated, a shared and a service worker, a beacon, a
form, and a socket from five of these: 14 writes in all. With no rule all 14
arrived.

| Rule | Arrived |
|---|---|
| `Fetch.enable` on the page | 9: the cross-origin frame's and the shared and service workers' requests, and every socket |
| `Target.setAutoAttach` and `Fetch.enable` on every target | the 5 sockets |
| the same, and `Network.setBlockedURLs` for `ws://` and `wss://` | 4 of the sockets |
| the same without it, and `connect-src http: https:` on every response, replaced whole | none |

So the rule goes on every target, and **a socket is refused by a policy on
the response, since `Fetch` never sees one** and the proxy sees a host and a
port. A dedicated worker answers `Fetch.enable` with "wasn't found" and its
requests are held through its page: that error is not a failure.

Two ways to build that fail without an error (measured the same day, each
beside a run with no rule where the write arrived):

- **The response is replaced whole** (`Fetch.fulfillRequest`, with its body).
  The same header added by `Fetch.continueResponse` is taken and has no
  effect: the page's own socket opened. Replaced, a page out of the cache is
  held too. A document, a script and what Chrome calls `Other` are replaced,
  which is where a worker's script is; a picture or an answer to the page's
  own `fetch` is not.
- **Service workers are cleared before the first page loads.** One left by an
  earlier session, the owner's own view included, starts from the profile: its
  `POST` arrived and was never paused, with `Network.setBypassServiceWorker`
  on as well. Chrome clears them one named origin at a time, and a site may
  have origins nobody listed, so the wall removes the profile's `Service
  Worker` folder before Chrome starts.

A third is at the end: **closing the browser lets go of the worker that was
kept from running**, and its write arrived in 4 of 8 closings in the Mac's VM
(2026-12-27). So the proxy is shut before the browser is closed: 9 of 9 then
sent nothing, and the profile was still written out.

**WebTransport is not refused by the rule**: its address is `https:`, which
the policy lets by, and its packets left (measured). What stops it is the
wall, whose browser has no route but the relay to the proxy, which carries no
UDP. Held by a test in the wall, not by this paragraph.

A replaced page counts to Chrome as from the public internet, so a test that
serves its pages on loopback has its cross-origin frames refused by Chrome's
local network check and passes with nothing tested. Such a test turns the
check off, and asserts that each write was held and not only that none came.

Owed before this ships: all of it in the vault's own browser, on both
systems.

**The owner approves in a kept web chat**, including a browse released
from a proposal. The driver can ask five times in one reading. A refusal
settles that method, host, path and body for the reading. The card quotes
the last control from the step record. The account, full address, body
and choices come straight from the vault. The assistant supplies none
of them. The vault continues one unchanged pause for Send it once.
Always allow this kind also sends the current request if still paused.

Only those two permissions take a passkey signature from the web app's
origin, HTTPS on the vault's host without its port. Opening the live view
and all other acts still require the vault page's origin. A compromised
web app could show one thing while requesting a signature for another.
It cannot alter what the vault releases under that signature.

**Top-level navigation goes only to the site's own hosts.** A page needs
its asset hosts to render, and those are listed as assets: fetched by the
page, never navigated to by the model. Otherwise a listed content host is
a query string the model can write to.

**Allowed kinds** match the method, exact host and path, content type
and search. Form fields and searches keep their names and literal values
except numbers. JSON keeps every key, string, boolean, null and array
shape, with numbers free. GraphQL keeps everything except variables,
including a persisted query's identity. Only query operations qualify
when text is present. Ambiguous inputs and plain text earn no permission.
The site card lists up to forty permissions. Change can remove them.

**The open browser has no held writes**: it is signed in to nothing, so a
form it submits acts for nobody. What it can leak is what its run holds,
which §8 bounds at the start of the run and not at each click.

**A bot check, a new-device page, a consent screen the driver cannot
pass**: the run stops with a question, and the owner takes over in the
live view (§7).

## 7. Watching, taking over, debugging

This is the owner's "help with debugging", and it is where this meets
`AUTOPILOT-DESIGN.md`, the design for the page that shows unattended
runs. Its first step, the run conclusion, is in `main` (#1079); the
page that shows a run card is not built.

- **A run card shows the browser while it runs**: the page, the address,
  the last action. The owner can pause, take the controls, and hand them
  back.
- **Every step is recorded**: the action, the address, a screenshot. A
  failed fetch is then debugged by looking at the page it failed on.
- **A site session's view and screenshots open only with the passkey**
  (V16) and are held on the vault's side: they are pictures of the
  owner's account. The open browser's are ordinary run files. The view is
  shown in the chat or the task (BR7): `serve` relays the pictures and
  the hand, as it does the open browser's, and keeps neither. **Text typed
  through mecha never goes into a password field**: the vault refuses it
  there and the card links to the vault's page, whose own view stays for
  that case.
- **While the owner drives a site session, the request rule is off**, as
  `VAULT-DESIGN.md` §8 already states for rung 4, and the host list is
  not.
- **A held write and a stop for the owner are notifications**, and items
  in Needs you.

**As built for the open browser (step 2, 2026-12-21).** The driver's
process listens on a Unix socket in the browse's own record directory, and
`serve` relays to it, because a schedule's or a released proposal's browse
runs in another process. The picture is asked for, not streamed
(`Page.captureScreenshot`), so a view nobody has open costs nothing and no
live picture is written down. The model's step and the owner's hand take
the page in turn. After the owner has acted, a step the model chose from
the page before is not done: it is given the page as it now is. A pause
nobody comes back to in 30 minutes ends the browse and does not resume it.
What the owner types is not in the step record, but the model reads the
page they hand back, so the view says not to sign in there. A model
that has finished does not end a browse the owner holds: the browse waits
for the hand-back, and if the owner used the page the driver is asked again
with its last answer, told not to do the task's acts twice, at most three
times and for at most an hour (2026-12-27). Scrolling is looking and asks
nothing again. The controls are offered once a page is open. A run that
keeps no transcript (incognito, an eval case) has no record, and so no
view.

## 8. Where it sits in the trifecta

**The open browser is `http_fetch` with a page in it**: `Chosen`, and
refused once a conversation holds both private data and outside content.
A personal assistant's conversations hold private data most of the time,
and a browse is outside content, so without more the open browser would
be refused its first call in most chats: the loop forecasts a call from
the declared reach of the tool being called (`Agent::turn_taint`), and a
conversation holding private data is armed by the call itself, before
any page is read. That refusal is correct. The fix is to choose *where the browsing run starts*, not to
weaken the interlock:

1. **A conversation with no private data browses directly.**
2. **The owner's own words start a clean run.** A browse the owner typed
   as such, or the prompt of a schedule the owner wrote, is not a model's
   text. The run starts with a fresh conversation and the open browser,
   and no private tools. **A schedule nobody read is not this, and the
   test is who accepted it, not what taint came with it.** A job browses
   only where it names no proposal (the owner wrote it), or where
   `Trigger::accepted_by` is `Owner`. Everything else is refused both
   browsers outright: accepted by a chat's auto setting, a word this
   build cannot name, and a job that names a proposal with no recorded
   acceptance at all (a record from before the field, or a trigger file
   with the line dropped). Unknown is never clean. Its taint cannot be the test:
   a prompt written after outside content carries that one leg and is
   not armed, and a prompt written beside private data alone carries
   nothing at all (`JobProposal::carried_taint`; `TRIFECTA.md` names it
   as the auto path's residue), so by taint that job would start clean
   and browse. A schedule the owner wrote, or accepted by hand after
   reading its prompt, browses. **A schedule that carries its last answer
   does not.** `Trigger::carry_last_answer` folds the previous answer into
   the first turn, and `Taint::arm_for_content` arms it private
   unconditionally (and untrusted too once an answer came from outside),
   so the interlock refuses the first `browse` call. The run itself
   browses; the harness does not start a fresh child and hand it the
   carried block as task text, because that would carry the private
   answer into a browsing run, the thing this rule exists to stop. So
   `carry_last_answer` and the browser are exclusive on one schedule, and
   the owner is told when the schedule is written or edited, never by a
   refusal at the hour it fires. The test at write time is whether the
   schedule can reach the browser, not whether it names it: an empty
   `Trigger::tools` holds every tool, so the default carrying schedule
   holds `browse` once the feature is on, and is refused until its list
   leaves the browser out. `TriggerStore::save` checks this for every
   writer using the global feature switch. At fire time
   `Trigger::browse_refusal` withholds the tool even on a first run
   with nothing to carry. A schedule saved before the switch came on
   still runs. "What changed since last time" is asked
   by a schedule that browses without carrying, or not at all.
3. **A browse a model proposes from a private conversation is staged.**
   The owner sees the whole task text (`EGRESS-DESIGN.md` D8: an
   escalation shows the whole payload) and releases it; it then runs as
   2 does. This is `propose_job`'s owner path with a run in place of a
   schedule, **and it has no auto path**: no setting releases a browse
   nobody read (BR4).

   **Built 2026-12-21.** `browse` is still refused there; a second tool,
   `propose_browse`, only writes the task to a store of its own
   (`browse_proposal`), beside `browse` in the web chat. The
   card is on the call's own row there (BR7), and in the Proposals pane.
   `mecha browses accept`, which both drive, runs the stored text itself:
   it calls the driver directly, with no model between, so what the owner
   read is what the driver is given, and the build folds in no memory,
   charter, brief, skill or server. The answer returns to the proposing
   call's own result, wrapped, and arms `untrusted` as it lands
   (`serve::late::land_browse`); a decline returns the owner's reason.
   Three things it does not do: the terminal surfaces do not offer the
   tool, because only `serve` can bring the answer back; the answer starts
   no turn, so the model speaks of it when the owner next writes; and an
   incognito chat, which records nothing, cannot propose.

In each case the browsing run never holds private data, so nothing a page
says can make it send any, and its answer comes back as outside content.

**A site session starts by the same three rules, and needs one new
rule of the interlock.** Its pages are private and from outside, so its
run is armed from the first page, and the interlock keys on a tool's
class: an armed run is refused every `Chosen` tool
(`Taint::trifecta_armed` beside `Egress::Chosen` in the loop), and
where the owner has turned it on (`block_sends_after_private`, off by
default) the leak guard refuses any sender once a run holds private
data. The site's
browser names an address, so it is `Chosen` (`EGRESS-DESIGN.md` D9: a
host list does not make a tool blind).

Left alone it would be refused its **first** action, before any page is
read, in a conversation holding nothing. The loop does not wait for
taint to arrive: it forecasts each call from the declared reach of the
tool being called (`Agent::turn_taint`), and a tool that declares private
data, outside content and a chosen destination arms the gate against
itself. That refusal lands in two places. Inside the driver, on the
site's browser. And in the parent, on `browse_site` itself, because
a child run's tool declares what its registry can reach
(`Subagent::new`), which is all three. `invoice_fetch` met the same
forecast and left it by earning `Blind` (`VAULT-DESIGN.md` §7: its schema
has no destination). A browser's schema names an address, so that way is
closed, and what follows is new.

So the driver of a site session is a **site-bound run**, and the
exemption is made at both of those dispatches, in code:

- *Inside the driver*, the interlock and the leak guard pass the site's
  browser, which is the only tool there. The pass holds only where the
  run's registry is exactly one tool and that tool is the instance the
  harness built: a driver holding any second tool fails the exemption
  and does not inherit it.
- *In the parent*, a `browse_site` call is gated on what the
  conversation already holds, on what any other call in the same batch
  would add, and on what any job still pending from an earlier turn
  declares (a pending tool the registry no longer holds counts as both
  legs, as `Agent::turn_taint` has it), and not on its own declared
  reach. A parent holding
  private data is refused, which is the first fact below enforced where
  the call is made. A parent holding only outside content dispatches,
  as it would for the open browser. Once the driver answers, the parent
  holds both legs, and every `Chosen` tool is refused to it from then
  on: a second `browse_site`, and the open browser, included.

It is an exemption, stated as one, and it is earned by three facts the
harness constructs and no config can claim:

- *It starts with no private data.* The parent gating above refuses a
  parent that holds any, so the task cannot carry it. The only private
  data it ever holds is what that site showed it. The task is not always
  the owner's words: a parent holding only outside content may dispatch,
  and its task is then a model's text written after reading a page. §8.1
  names that case.
- *It holds one tool.* The site's browser, which writes downloads to the
  run's folder itself (§4). No other sender exists in its registry to
  refuse, and no reader of anything but that site.
- *That tool reaches only the site.* Its declared effect stays Read.
  It can ask for a decision. Only the vault can send a paused request
  or admit a kind, under the owner's signature (§6).

What the exemption then permits is sending a site's own data back to
that site as a read or under a signed permission. What it does not permit is in §8.1. The parent
conversation gets no exemption: the driver's answer arms it, and every
`Chosen` tool is refused to it from then on, the open browser included.
**After a site session, the open browser is never used in that run.** The
other order is not closed: the open browser leaves the parent holding
outside content and nothing private, which the exemption admits, so a run
may browse and then call `browse_site` with a task written after that
page. §8.1 names it as not closed; closing it would need a record of
which tool armed the leg, not only that it is armed.

**Unattended runs.** An owner-written schedule may use the open browser.
An unattended site session can use allowed kinds. Other writes stop.
An unattended wait in Needs you is not built.

**Learning.** Everything read in a browser is from outside, so
`learning.rs` already excludes it.

### 8.1 What this does not close

- **A site that shows other people's words inside the owner's account**
  (webmail, a forum, a shared document). An injection there is read by a
  driver that can read the whole account. It can use every allowed kind and ask for a write. It cannot leave
  the site or reach another tool, but it can spend the run's
  budget and it can return a false answer.
- **The open browser can act where no account is needed.** A contact
  form, a sign-up, a report button, a wiki edit: an injected page can
  walk the driver to one and have it submit. No private data is in the
  run to leak, so what is exposed is the owner's address being the one
  that did it. Holding every `POST` in a signed-out browser would hold
  most of the web, so step 1 does not; the step record (§7) shows what
  was submitted.
- **A site session's task can be written by a page.** A parent that has
  read outside content and nothing private may still call
  `browse_site`, and the task it writes is the model's, after that page.
  The driver can act only on that site. It can still be talked into
  asking for a write. Its answer arms the parent with both legs. But the page chose what was read in
  the owner's account, and the answer can be false or can spend the
  run's budget, as in the first item above.
- **The site-bound exemption trusts the request rule.** If a read slips
  through that the site treats as a write, the interlock is not behind
  it.
- **It trusts the driver's registry too.** "No other sender to refuse"
  is a property of how that one profile is built (§3, §4). A tool added to
  the site driver would not be stopped inside it, because the exemption
  passes what is there; a private reader added to the open driver would
  be caught only in the parent, by its derived reach. So the rule is held
  by a test that names each driver's whole registry, and not by the
  interlock. **And the exemption is not keyed on a name.** A registry is
  last-write-wins. The built-in driver used to silently overwrite a
  `[[subagents]]` profile named `browse`. With the order reversed and
  no check at startup, a profile named
  `browse_site`, holding `fs_read` and `http_fetch`, would replace the
  driver and inherit its exemption from a line of TOML, which this repo
  refuses everywhere else (an exemption, like `Blind`, is earned in
  code). The parent-side gate
  checks a marker only the in-code constructor sets, by the instance the
  harness built, never the tool's name; and the start refuses a config
  subagent named `browse` or `browse_site`.
- **A download comes back by a path that marks nothing outside.** The
  driver cannot read it, but the parent can, and `fs_read` does not mark
  its result as from outside. By then the parent already holds outside
  content from the driver's answer, so nothing is laundered today; it is
  the same gap `http_fetch`'s saved files have.
- **A site session keeps the vault's download rule in step 4**: PDF only,
  and no upload. A wider download is its own decision, with the owner,
  and is not implied by this design.
- **A `GET` with a side effect.** Some sites act on a `GET` (a one-click
  unsubscribe, a share link). The request rule passes it.
- **A stored GraphQL operation.** A site can send an operation's hash and
  not its text. The vault cannot tell a query from a mutation there, and a
  kind leaves every variable free, so allowing one can allow a change with
  any arguments, unattended. The card says the text was not sent.
- **The body pattern of an allowed `POST`** is only as tight as it was
  written.
- **Approval fatigue.** A held write the owner approves without reading
  is no guard. A weekly count of holds is not built.
- **The site sees the query.** A search typed on a site goes to that
  site, which already holds the account.
- **Sites that refuse an automated browser.** Many will. Nothing here
  works around that.
- **Whether a local model can drive pages well enough is not known.** It
  is measured in step 1's gate before anything is built on it.

## 9. Decisions

All six are ruled, as recommended: §0, BR1 to BR6. The macOS rulings,
BRM1 to BRM7, keep what they were weighed against in §12. What each was weighed
against is kept here because the refused options are the ones a later
change will propose again.

- **BR1**: starting with site sessions instead, since signing in was the
  stated need. Refused because it waits on the vault's browser service.
- **BR2**: the owner's own browser and profile, through an extension.
  Easiest sign-ins, and every session shares one profile.
- **BR3**: sites marked free to act on (an injected page there acts as
  the owner), or a model judging which acts are risky (a prompt standing
  in for a guard).
- **BR4**: refusing outright, or a prompt at each navigation.
- **BR5**: browsing only from a chat the owner is in.
- **BR6**: one passkey rule for both browsers.

## 10. Build steps, each with its gate

| # | Step | Gate |
|---|---|---|
| 1 | The open browser: the tool, the driver, the proxy, behind a feature that is off by default. | A request to loopback, a private address and a tailnet address is refused, by name and by number; no file of the profile outlives the run; an armed conversation is refused the tool. The `download` action is not in the tool as built, and its gate line (a download over the cap is refused) is held with the action: the action does not ship until that is measured. A test names the open driver's whole registry, just `browser`. With the feature on, a machine that cannot build the jail refuses the start, and a jail or pipe that fails at a call refuses that call, never starting a browser outside it. The driver's profile does not set `trusted_output`. A clean conversation that calls `browse` is untrusted afterwards and not private; when private data arrives after the browse, the next `Chosen` tool is then refused. A conversation holding private data and nothing from outside is refused `browse` itself, before any page is read: the forecast folds the tool's own untrusted leg (`Agent::turn_taint`), which is the case §8's rules exist for, and is measured apart from the already-armed one. Test `browse` on scheduled runs (§8 item 2). A job with no proposal or with `Trigger::accepted_by` set to `Owner` may browse. A proposed job with missing or `Unknown` acceptance is refused. One accepted by `Auto` is refused whether the proposing chat held outside content alone, private data alone or both. A schedule that carries its last answer and can reach the browser is refused when it is written or edited: that is one whose `tools` list names `browse`, and one whose list is empty while the feature is on, since an empty list holds every tool. One that slipped through is refused its first `browse` call. A fixed set of tasks on fixture pages and a few public sites is run with the local model and the pass rate is reported, whatever it is. |
| 2 | The live view and the step record on a run card. | The view opens for a running browse and closes at its end; pause and take over work; a failed step's screenshot is on the card. |
| 3 | A staged browse from a private conversation (BR4). Built (§8 item 3). | The owner sees the whole task; nothing runs before release; the run holds no private tool. |
| 4 | Site sessions, read-only (`SITE-SESSIONS-DESIGN.md` §4 has the order, on both systems). Needs the vault's step 2 (fill). Its step 3 (the emailed link and code, rung 3) was a prerequisite until the owner put it after this step (2026-12-27, `SITE-SESSIONS-DESIGN.md` SS5): until it is built, a sign-in that asks for an emailed value goes to the owner, and this gate's lines on a site enrolled with rung 3's patterns wait for it. No other line waits. | `browse` and `browse_site` are separate tools. A test names each driver's whole registry. A config subagent named `browse_site` (or `browse`) refuses the start, and a tool that is not the harness's own driver gets no parent-side exemption whatever its name. Repeat step 1's schedule checks for `browse_site`. The vault's step 2 and step 3 gates, with a model driving: a canary password is in no transcript or page reading, on a page that echoes it plainly and on one that echoes it re-encoded; no model is handed a document that received a fill; a `browse_site` dispatched beside a pending job that declares private data, or one whose tool the registry no longer holds, is refused; from a conversation holding nothing the first `browse_site` call dispatches and the driver's first page is read, from one holding private data it is refused, and after one answer a second is refused; the site-bound exemption is refused to a run that holds any second tool; a fill on a look-alike origin is refused; a sign-in that lands in an account other than the enrolled one ends signed out; the quarantined sign-in pass runs in mecha and the vault gains no provider edge; a site enrolled without a sender, link host, path and code pattern goes to the owner when a sign-in asks for an emailed value and so does one that states three of the four, and one enrolled with them is refused a message that fails any of rung 3's seven bounds; every non-`GET` is refused and named; a navigation off the site is refused. |
| 5 | Held writes and allowed kinds (§6). | A held request shows its whole body; approving sends one request; an allowed kind added without the passkey is refused; a repeated write after a redirect gets no prior approval. The screenshot on the card, unattended waits in Needs you and weekly counts are not built. |
| 6 | A browse-only schedule may carry its last answer (BR5, refined), when the owner wants a page watched for "what changed". A carried answer's private mark comes from what the run that wrote it held, recorded beside the answer, not unconditionally. A run that held only the browser and the owner's prompt carries an answer marked outside but not private, so the next run may browse. A change to taint, so its own change with its own tests, after step 1. | A carried answer from a run that held only the browser arms untrusted and not private, and the next run's `browse` dispatches. One from a run that held a private tool, or whose record says nothing, arms private, and its `browse` is refused. A schedule that reads private data carries exactly as it does today. |
| 7 | The open browser on macOS (§12): Chromium in a Linux VM with no network device (Apple's `container`), one VM per call, driven and proxied over the VM's standard input and output by the inside program both systems share (BRM2). | Every test below needs `container`, which GitHub-hosted macOS runners cannot run (`APPLE-CONTAINER-RESEARCH.md` §0, §5), so **no pull request gates on them**. They run on the owner's Mac with `MECHA_TEST_REQUIRE_BACKENDS=1`, where a missing `container` fails rather than skips, and the merge records that run. They are unit tests of `mecha-core` (`browser::vm_tests`), compiled only under `cfg(test)` with `--features macos-vm-tests` on a Mac, and not a target under `tests/`, for one reason: they load pages a fixture serves on the Mac's loopback, which takes the proxy's test waiver (`Policy::for_tests`, what step 1's gate refuses by name and by number), and that waiver exists only under `cfg(test)`. On main its two constructors are narrower still, `cfg(all(test, target_os = "linux"))`; step 7 widens them to a Mac's test build with the feature, still inside `cfg(test)`, and widens nothing else. An integration target is another crate and would need it compiled into a build that is not a test build; as unit tests, no such build can spell it, with the feature or without, which the compiler holds and nothing has to argue. A run with `MECHA_TEST_REQUIRE_BACKENDS=1` and no `--features macos-vm-tests` would compile none of them and pass; a test built exactly then (`vm::mac_tests`, `requiring_every_backend_on_a_mac_requires_the_vm_tests`) fails that run by name, on a Mac that has the pinned `container` only, so CI's macOS runner, which sets the variable for its other backends and cannot run `container`, is not turned red by it. This is weaker than a CI gate, and it is named so. The CI macOS arm never runs them, so nothing there can skip and read as a pass; it builds them, with `cargo test --lib --no-run --features macos-vm-tests`, which is the only thing that type-checks their body, in the slow jobs that run when the pull request is labelled `ready`, so a compile break there is found before merge, not on every push. The Linux clippy job builds with `--all-features`, where the module is under `cfg(target_os = "macos")` and compiles to nothing. On the owner's Mac they run with that feature and `MECHA_TEST_REQUIRE_BACKENDS=1`. With `--network none`, the Mac's LAN, tailnet and VM-gateway addresses are refused by number and by name; the same test with the VM given a network reads each (the control). The Mac's loopback has no route from the VM in any network mode (`127.0.0.1` there is the VM's own), so it is checked as a service on the Mac's loopback that the VM never reaches, and its control is on the Mac: in the same test the Mac connects to that listener at its own loopback after the VM's probes, so "not reached" is the wall and not a listener that was never there. A canary file on the Mac is unread from the VM; the same test with its directory shared by `-v` reads it (the control). A process in the VM cannot open an `AF_VSOCK` socket, nor set up io_uring (which can make a socket without the `socket` call, Linux 5.19+); the same probes without the inside program's seccomp filter succeed (the control). Every connection the page makes arrives at step 1's proxy, which vets it as on Linux. The browser tool's egress class is `Chosen` with the Mac's own launch configuration (`--network none`, no device but `lo`), asserted by a test, as §3 requires: the VM has no network device and still reaches the whole public web through the pipe. Downloads are not built (§0; step 1's gate holds the action), and on a Mac their lines are held with the action the same way: the action does not ship on either wall until they are measured. They are: a download is capped by the bytes the Mac side receives, not the size the VM offers; an offer over the cap is refused before a byte crosses, one that declares less and then sends more is cut off at the cap with nothing over it written, and one under it lands in the run's folder through `ToolCtx::resolve`; a name with `/`, `..`, NUL or a leading `.` is refused, and a test shows `ToolCtx::resolve` keeping any accepted name inside the run's folder. Step 7 itself ships with stream 0 refusing every download offer, as relay version 1 does. Chromium's own sandbox is on: a renderer shows its own user namespace and `Seccomp: 2`, and a test fails if `--no-sandbox` is in its arguments on a Mac. Nothing of the client's environment is in the VM's: a variable set on the `container` client, uncleared, is not in the guest's `env`, and the same one handed over with `-e` is, the control (`the_vm_has_nothing_of_the_clients_environment`; measured 2026-12-18 on 1.7.1, an `SSH_AUTH_SOCK` on the client did not reach the guest either); the launcher clears the client's environment besides. The browser (BRM3) asks the network for nothing the page did not ask, with step 1's policy at its own path, `--disable-features=AutofillServerCommunication` and the seeded dictionary; without them it asks for `content-autofill.googleapis.com` and `redirector.gvt1.com` (§12.4, the control). No VM, container or profile outlives the run. A VM whose client and owner were SIGKILLed (M-C9's case) is stopped by mecha's startup sweep, a live run's VM survives another mecha's start (the control), and a label query that fails refuses the start; one that answers at the start and fails before a later browse refuses that browse (condition 3's per-call half). A VM whose owner's pid is alive in another process, its start time not the label's, is stopped (`vm::fate`'s reused-pid case), and the Mac's start-time reader reads a process the same twice, another process differently, and a gone one as nothing (`vm::mac_tests`), so the sweep neither keeps an orphan for a stranger's pid nor reaps on a failed read. The pipe carries random bytes byte-exact both ways (§12.2 item 4). Each condition of §12.3's start probe, failing alone, refuses what §12.3 says it refuses (the start for 1 to 3, and the call for 3, asked again by the sweep, and 4 to 7), each by its own test. A browse waiting on another run's VM boot ends with a named timeout, not an untimed hang (`apple/container#1884`). A Mac whose pinned `container` is missing refuses the start, and one whose `container` is another version starts without `browse` and says so (BRM8); a VM that reports a device but `lo`, or fails at a call in any other way, refuses that call. BRM4 stays one case wide: an image `container` says it does not hold starts without `browse` and says so, while an image list that fails or cannot be read refuses the start, each by a test; every other condition above refusing alone is the tests already named. The three rulings of 2026-12-17 each have a line. BRM5: with the switch on the `Browse` lever is on whatever the machine's image, `--no-browse` records it off, and `[tools]` withholding the tool leaves it on (`the_browse_lever_records_what_this_build_can_offer`); the other half, `browse` absent from the run's `tools`, is the registry's own listing of a start that registered none, and has no test of its own. BRM6: a VM of this process's that is not in use is reaped, by a unit test on the rule (`a_vm_of_this_process_whose_call_ended_is_reaped`) and by the sweep's VM test, whose third VM is that case beside the live control. BRM7: the chat's notice is said for an image not built and for one built since the start, and not for a wall that fails, a `--no-browse`, a `--tool` list or a profile (`a_chat_is_told_why_browse_is_missing_only_for_the_image`, `a_command_line_that_left_browse_out_is_not_an_image_notice`); that a wall which fails leaves `serve` dashboard-only is the builder's error path, unchanged by step 7 and not tested again. |

A new feature starts at `ARCHITECTURE.md` §Features, *Adding a feature*.

## 11. Not in this design

- Solving or evading a bot check.
- Driving the owner's own browser (BR2).
- A browser for a persona.
- Payments. A purchase is a held write like any other, and a site that
  holds a card is one the owner may choose never to enrol.
- The open browser on Intel Macs, on macOS 25 or earlier, or without
  Apple's `container` (§12.4).
- Site sessions on macOS. §12 covers the open browser only. Site sessions
  live in the vault's service, whose browser on a Mac is
  `SITE-SESSIONS-DESIGN.md`'s.

## 12. macOS: the open browser in a Linux VM

**2026-12-15.** Measured on a Mac (Apple silicon, macOS 27.2.1). The owner
ruled the same day on the two ways that were measured, on the browser build and a stale image the next day (BRM3, BRM4), and on three things step 7's review raised the day after (BRM5 to BRM7):

| # | Ruling |
|---|---|
| BRM1 | **On a Mac, the open browser runs in a Linux VM, not under Seatbelt.** "option 1 is probably better because then we have one version that works the same on linux and mac". Asked which runtime, with Colima recommended, the owner chose **Apple's `container`**: "Apple container". |
| BRM2 | **Linux moves onto the same pipe**, so one inside program runs behind either wall (§12.3). "yes to making linux and mac work the same way. then lets open PR", said to the Linux lane, asked whether to unify before or after step 1's stack merges. Built now, at step 1, as its own pull request on step 1's stack, which merges unchanged; its gate is step 1's Linux gate run over the pipe (§12.3). |
| BRM3 | **The browser is Chrome for Testing, the full build, pinned** (2026-12-16; Google's own build for Linux arm64, fetched from Google's bucket and pinned by sha256; checked 2026-12-18: Google's `known-good-versions` listing names this version's `linux-arm64` zip, and its bytes hash to the pin, as do the ones Playwright's CDN serves, which is where it was first found), not Debian's Chromium, whose on-device model manifest no setting stops (§12.2 item 8, §12.4). "we want full browser, but can use headless when possible", then "Ok let's go with the one you recommend". Headless by default; the headless-only shell is not the browser. Measured quiet with its own policy path, `--disable-features=AutofillServerCommunication` and the spellcheck dictionary seeded into the profile (§12.4). Moving Linux's step 1 onto the same build is the Linux side's change. |
| BRM4 | **An image not built yet skips `browse` with a warning, not the start** (2026-12-16). The image's tag is a hash of mecha's own sources, so an upgrade, even a dependency bump, names an image not built yet; refusing every `run`, `chat` and `tui` until a rebuild was put to the owner beside dropping only `browse`, and the owner's answer was "Skip browser with a warning when image is out of date". Only the image: anything else a start needs from the wall (Apple silicon, the pinned CLI, its service, the pinned kernel, the reaper's query) still refuses the start, and the VM's own conditions refuse the call, §3's rule. A third rule was not weighed at this ruling: that a scheduled run, which nobody watches, refuses instead. It was put to the owner on 2026-12-18 and is BRM9. |
| BRM5 | **A stale image leaves the `Browse` lever on** (2026-12-17). BRM4's skip could be recorded as the lever off, which reads the same as `--no-browse`, or as the lever on with `browse` absent from the run's `tools`, as `CompactTool` records a tool the machine could not supply. Recommended the second, so the two are told apart in the record; the owner's answer was "yes". |
| BRM6 | **The sweep also reaps a VM of its own process whose call has ended** (2026-12-17). A delete that fails at a call's end leaves a VM whose owner, this mecha, is alive, so the sweep would keep it for as long as a `serve` runs, its `--memory` held. Refused: leaving it to the next start, which is what the sweep did. Each VM is marked in use until its delete has been tried (`vm::finished_here`). "yes". |
| BRM7 | **`serve` keeps chat only for BRM4's image, and says so in the chat; a wall that fails still leaves it dashboard-only** (2026-12-17). Put to the owner: keep chat without `browse` whenever the browser cannot start, or only for the image. Recommended the image only, since a wall whose state is not known must not look like a working chat, and code mode never drops its tool to keep one; with the notice in the chat, a `serve` log being read by nobody. The owner's answer was "Do it". |
| BRM8 | **A `container` of another version skips `browse` with a warning, not the start** (2026-12-18). Condition 1 takes the pinned version only, and until this ruling any other refused every `run`, `chat` and `tui` on a Mac with the feature on, for a reason that was not the command's. It is BRM4's case again: a pin of mecha's stopped matching a fact of the machine. Put to the owner: go on refusing, or skip `browse` and warn as a stale image does; the owner's answer to the second was "sure". Only a `container` that runs and names another version: one that is missing, cannot be run, or says nothing that is a version is still the wall's and refuses. The browser still never runs on a `container` it was not measured on, which is run no further than its `--version`: nothing is swept, and `mecha features enable browser` switches nothing on there. |
| BRM9 | **A scheduled run given `browse` refuses to start when the browser cannot** (2026-12-18), for BRM4's reason or BRM8's. A start someone watches shows the warning; a scheduled run has nobody to read it and concluded done having never browsed, "nothing went wrong" standing in for "nothing happened". Put to the owner: refuse such a run, or run it and ring a notification, which needs a new reason beside the run's conclusion; the owner's answer to refusing was "sure". The refusal is the run's record and rings as any failed run does. It reaches every trigger that was given `browse`, and an empty `tools` list gives every tool, so on a Mac with the feature on a stale image stops each such schedule until the image is built, whether or not its prompt would have browsed; a trigger whose `tools` list does not name `browse` is not touched. |

**The runtimes not chosen**, kept because a later change will propose them
again (§9). **Colima** (Lima VMs, Docker's CLI): by its own documentation,
not measured here, one long-lived VM shared by every container, so runs
share a kernel, and a breakout reaches the others; `container` gives each
run its own VM. **OrbStack**: proprietary and paid for commercial use, and
the same shared-VM shape, though it starts faster (0.20 s against 0.80 s,
research §2). **Docker Desktop**: heavy, licensed for larger organisations,
and a shared VM too.

### 12.1 Why not Seatbelt (measured, refused)

Stock Chrome 159.0.8154.59 under a deny-by-default `sandbox-exec` profile.
Much of it held, and two things did not.

- **Held.** Chrome's own sandbox cannot nest inside a profile (`sandbox
  initialization failed: Operation not permitted`, even under `(allow
  default)`), so it ran with `--no-sandbox`. A profile allowing one
  loopback port to the proxy reached nothing else with Chrome's proxy
  flags removed: not loopback, LAN, tailnet or the public web. The
  control without the profile read a page on each. Nothing in the home
  was read, by either spelling of its path.
- **Did not hold: LaunchServices.** Chrome aborts without
  `com.apple.coreservices.launchservicesd` (in `HIServices
  RegisterApplication`). With that service granted, a process inside the
  profile launched an application outside it (`open -a Calculator`), and
  `(deny lsopen)` did not stop it. A broken-out renderer could open a URL
  in the owner's own signed-in browser, which undoes §3.
- **Did not hold: policy.** Chrome takes mandatory policy only from
  root-owned forced preferences, machine-wide, the owner's own Chrome
  included. With flags alone it contacted `accounts.google.com`,
  `www.google.com` and `www.gstatic.com` at every start.

A Seatbelt jail takes things away from a Mac application that is built to
reach system services, each of which acts on its behalf. A VM starts with
nothing.

### 12.2 What was measured in the VM

`container` 1.7.1 (Homebrew), its default kernel 6.18.56 (the kernel §12.3
pins, though no hash was taken when these were run, so step 7's gate
re-runs, where the hash is proven first, every item that
rests on the kernel: 1 and 2, its network stack; 3, what the VM mounts, by the
canary file; 4, the pipe byte-exact; 5, since the relay listens on the
VM's own loopback; 6 and 7; and 8, which is the build's and is measured
again in §12.4), Debian stable's `chromium`
(Google ships no stable-channel Chrome for Linux arm64; Chrome for Testing,
which BRM3 pins, has an arm64 build, found the day after this was measured).
`APPLE-CONTAINER-RESEARCH.md` is
the reference for `container` itself: start-up (§2), what it isolates (§4)
and the measurements it leaves open (§8, M-C1 to M-C15). This section
records what the browser needs from it. Where an item gives a figure the
research doc also holds, the research doc is the reference and is the one
edited when a later `container` changes it; the figures kept here are the
ones the browser's design uses. Each check has a control, or names the
gate that adds one.

1. **No network device** (M-C7's first half). `container run --network none`
   gives the VM only its own `lo`. From inside, the Mac's LAN address, its
   tailnet address and the VM gateway (`192.168.64.1`) are *Network
   unreachable*, and `127.0.0.1` is the VM's own loopback. With the default
   network, the same `wget` reads a page served on the Mac at each of the
   three.
2. **vsock** (M-C7's second half). A process in the guest *can* open an
   `AF_VSOCK` socket: no seccomp filter is on by default (research §4).
   Every connect to CIDs 0, 1, 2 and `VMADDR_CID_ANY` on 79 chosen ports was
   reset, as was every one of 99,999 ports on the host (CID 2: 1 to 69,999
   and three ranges of high ports) while the VM's own standard input and
   output were live. That fits the host accepting its stdio connection once
   and then closing the listener. It is not a proof over 2³² ports, so the
   inside program closes the question itself (§12.3).
3. **Nothing of the Mac is visible.** With no `-v`, the VM's mounts are its
   own root disk and kernel filesystems; there is no `/Users`, no
   `/Volumes`, no shared folder. (Step 7's gate adds the control: a `-v`
   share is read.)
4. **The pipe is clean.** 3 MB of random bytes through `container run -i …
   cat` came back identical, in 0.58 s including the VM's start (faster
   than research §2's ~0.7 s for a bare boot, which was other hardware
   and an earlier version; item 5's 1.6 s includes Chromium's start).
5. **Pages load over the pipe.** A relay inside the VM listens on its own
   loopback, port 3128, for `--proxy-server`, and multiplexes each
   connection over standard input and output. On the Mac, the other end
   opens each connection to the proxy. `http://` and `https://example.com`
   loaded, about 1.6 s per run from VM start to page text (research §2
   reports about 0.7 s for a bare VM).
6. **The hardened flags work** (research §3, option A's flag set, and
   M-C4). Chromium rendered under `--network none --no-dns --cap-drop ALL
   --user 65534:65534 --read-only --tmpfs /tmp`. This image boots under
   `--read-only`. `apple/container#1737`'s failure is bootstrap wanting a
   *writable* `/etc`, which this run did not hit; the built image is
   checked again under the same flags.
7. **Chromium's own sandbox works, under those flags.** Each renderer runs
   in its own user and PID namespaces with `NoNewPrivs: 1` and `Seccomp: 2`,
   with no `--no-sandbox`. That is one more layer than the Linux host has,
   where AppArmor forces it off. `bwrap` also runs in the VM, except for a
   fresh `/proc` (`Can't mount proc`), and is not needed there.
8. **Policy works as on Linux.** The VM's `/etc` is ours, so step 1's policy
   goes to `/etc/chromium/policies/managed`. Without it, Chromium asked for
   `clients2.google.com/time`, a component download from
   `edgedl.me.gvt1.com` and `update.googleapis.com`. With it, one component
   remains: the "Optimization Guide On DeviceModels Manifest" (id
   `ceofaddefefcbblgcgnibnonglccbfja`, found by its key hash in the binary).
   Its installer registers it with no feature, pref, policy or switch check,
   and `--disable-component-update` and four `--disable-features` sets left
   it (measured; the `GenAILocalFoundationalModelSettings` policy left it
   too, but that its mounted file loaded was not checked). Refused, it shows
   as a `CONNECT update.googleapis.com:443` and a plain-HTTP `POST` retry of
   the same check. A real page adds a `CONNECT redirector.gvt1.com:443`, not
   yet traced to its source. That was Debian's Chromium; the build the
   owner chose (BRM3) is quiet with its own policy path and two more
   measures (§12.3, §12.4).

### 12.3 The design

Page → Chromium's sandbox → the VM's container, with no network device, no
Mac files, all capabilities dropped and vsock denied → the VM → one pipe →
step 1's proxy on the Mac.

**The reach is the pipe.** A renderer that broke out of Chromium's sandbox,
even to root inside the container, would find no network device and no file
of the Mac. It would find the inside program, whose pipe carries
connections to the proxy: the whole public web minus what `mecha_netguard`
refuses, the same reach §3 states for the Linux jail's pipe. vsock stays
closed to it, because a seccomp filter binds the whole tree it was
installed in, root included, and cannot be removed from inside it.

The filter does not bind the guest's own init (`vminitd`), which sits
outside the container and holds vsock by construction. So the path to the
Mac is research §4's *What an escape requires*, unchanged: escape the
container to the guest's own root (a low bar), then a bug in
Virtualization.framework or `container`'s host helper, reached through
virtio or vsock from there. The pinned kernel and `vminit` (below) are
what narrow the first step; nothing here removes the second.

- **The Linux half is not step 7's.** BRM2's Linux move is built at step
  1, on Linux CI, with step 1's gate run over the pipe: every network and
  file check of the jail, the real-browser tests, and the fail-closed rule
  restated for the pipe (a jail or pipe that cannot be built refuses the
  start, and one that fails at a call refuses the call). It adds the
  relay's own tests: bytes carried exact both ways, each protocol error, a
  stalled stream not stalling CDP or another stream, and the pipe's death.
- **One inside program for both systems (BRM2).** The inside program and
  its policy are the same on both, and so are Chromium's flags but one,
  `--no-sandbox`, which the wall decides. Chromium's namespace sandbox
  needs a user namespace nested in the jail's. Under `bwrap` Chromium
  always gets `--no-sandbox`: the case step 1 met is a host whose `bwrap`
  runs but whose AppArmor refuses a nested namespace, and the jail is the
  boundary there (`chrome.rs`'s module note). A Linux host that would
  allow nesting is not probed for it, and keeping Chromium's sandbox on
  such a host is not built; it would be a probe and a gate line of the
  Linux side's. A host
  with `kernel.apparmor_restrict_unprivileged_userns=1` and no profile for
  `bwrap` cannot build the jail at all (`SANDBOX-RESEARCH.md`,
  `sandbox::diagnose`) and refuses the start by §3's rule, so it never
  reaches this choice. In the Mac's VM (§12.2 item 7) the flag is never
  passed, and the VM's own probe (§12.3's condition 6), finding no user
  namespaces, refuses the call rather than dropping the layer, because
  there the layer was measured to work. So three things differ by wall:
  this rule, the browser build (on Linux whichever full Chrome or Chromium the host
  provides, the first of `chrome::BROWSERS` found, never installed by mecha,
  so on a host whose build is Debian's Chromium the manifest request of
  §12.2 item 8 applies, unconfirmed there and the Linux side's to check; Chrome for
  Testing in the VM, BRM3, which Linux may follow; `BROWSERS`' two
  `/Applications` paths are dead on a Mac, whose launcher never calls
  `find_browser` and runs only the image's browser, so the owner's own
  Chrome that §12.1 refused is never started), and the wall itself: `bwrap
  --unshare-all` on Linux, a VM with `--network none` on a Mac. Two things
  ride with the build and are the Mac's alone: the spellcheck dictionary
  seeded into the profile before the launch (`Inside.dictionaries`, set
  only for the VM), and the path the same policy sits at
  (`/etc/opt/chrome_for_testing/policies/managed` in the image, not one of
  `chrome.rs`'s `POLICY_DIRS`). One flag the build needs is passed on
  both walls, `--disable-features=AutofillServerCommunication`
  (`browser_args`, step 7): a flag that turns a request off, harmless
  where the request is not made, by that function's own note. Whether it
  changes anything step 1 measured on Linux is the Linux side's to
  confirm, and it is told of the flag with BRM3. `--no-sandbox` is `browser_args`' one argument that the
  wall decides (`only_bwrap_drops_chromiums_sandbox`).
- **One pipe, multiplexed into streams.** It is
  built in `browser::relay`, and the frame layout is that module's to
  state.
  - **Stream 0 is control.** A version handshake, then download offers.
  - **Stream 1 is CDP**, relayed from `--remote-debugging-pipe`. On Linux
    too, so no descriptor but standard input and output crosses either
    wall.
  - **Streams 2 and up** are opened only by the inside, one per connection
    Chromium makes to the relay's port on the inside's own loopback (3128,
    which `--proxy-server` needs). Each crosses the wall as a stream on the
    pipe and goes to step 1's proxy as a byte stream: no socket file and no
    TCP port on the Mac's side.
  - **Each stream has its own credit window**, so a slow site stalls
    neither CDP nor another stream.
- **The inside program denies vsock.** Before it starts Chromium, it sets
  `NO_NEW_PRIVS` and installs a seccomp filter that fails
  `socket(AF_VSOCK, …)` and `io_uring_setup` (whose `IORING_OP_SOCKET`
  makes a socket without the `socket` call), and kills a process of any
  architecture but the build's own, which also closes i386's
  `socketcall`. Chromium inherits it, and its own filters stack on top. It
  is the inside program's (`install_filter`, called from `run_inside`: in
  `browser::chrome` today, in `browser::inside` once step 7 moves the
  inside program there), built once for both walls (#1106).
- **Downloads cross on the pipe, never by a share.** Chromium saves inside
  the VM. The inside program offers the file on stream 0 (base name and
  size). Both are the untrusted side's word. Which names the outside
  refuses is `browser::relay`'s to state, beside the frame: today `/` and
  NUL; when downloads are built that note gains `..` and a leading `.`,
  and the name is resolved only on the Mac side. As for the size: the Mac side refuses an offer over step 1's cap
  early, and **counts the bytes it receives**, ending the stream and
  refusing the download at the cap, so a declared size that lies, or a
  server that gave none, writes nothing over it. It resolves the
  destination on its own side through `ToolCtx::resolve` into the run's
  folder. The bytes come on a fresh stream. The only writable place in the
  VM is the `/tmp` tmpfs, sized (`--tmpfs /tmp:size=256m`, `vm::TMPFS`;
  every VM test in step 7's gate runs Chrome on real pages under it), which
  holds the profile and every download whole before it is offered, so step
  1's cap and `--memory` are one constraint there: a download over the cap
  fills guest memory, not the Mac's disk. `container` 1.7.1 takes the
  suffix and the size holds, measured on 2026-12-17 (research §8, M-C4,
  which is the reference and holds the readings and their control). When downloads are built,
  the tmpfs is sized from step 1's cap plus the profile's allowance, and
  `--memory` above that plus Chromium's own need, which is to be taken
  from M-C13 measured with Chromium (still open, §12.4), not a monty
  worker's figure. Until then, once step 7 builds it, `vm::TMPFS` is the
  one size.
- **The flags are research §3 option A's**, with the name and label above:
  an absolute path to a pinned `container` CLI, a pinned kernel (`-k`) and
  `vminit` (`--init-image`), `--rm -i --network none --no-dns --read-only
  --tmpfs` (sized as the bullet above says) `--cap-drop
  ALL --user 65534:65534`, and `--memory` and `--cpus`. The environment is
  cleared, the traps in research §4's *Environment* row included.
- **One VM per call, reaped by name.** The profile is new per run (§3),
  and that run is the driver's: `browse` starts a fresh driver run for
  each call, so a conversation that browses twice has two VMs, one after
  the other, and "call" is the unit here. Across conversations two can be
  live at once and no more: `browse` holds `MAX_BROWSERS` = 2 seats for the
  whole process (`tool/browse.rs`), so the Mac's ceiling is two VMs'
  memory, not one's (§12.4), and two boots at once are ordinary. A VM that ends with its call
  takes everything it held. A killed client
  does not end it (M-C9, §12.4), so each VM is started with `--name
  mecha-browser-<a fresh UUID>` and labels naming its owner (`--label
  mecha.browser.pid=<pid>` and `mecha.browser.started=<process start
  time>`, so a reused pid is not mistaken for the owner), stopped and
  deleted by name at the call's end (`--rm` is the client's job, and M-C9's
  killed client never does it) whatever happened to the client, and swept when mecha
  starts and before each browse's own VM boots. The start's sweep needs
  `container` and its service and not the image, so a start that skips
  `browse` for an image not built (BRM4) runs it too
  (`Vm::sweep_without_the_image`): that is the start right after an
  upgrade, when a VM left by a killed client of the build before is
  likeliest, and no call's sweep would follow it. There as at any start,
  the label query (condition 3) refuses the start if it fails, as BRM4
  says, and a stop or delete that fails is logged and refuses nothing. The sweep stops and deletes a
  VM whose owning process is gone: `process_alive` (`kill(pid, 0)`, as
  `permit.rs` and `jobs.rs` sweep), and then the process's start time,
  read from the kernel, compared with the label, so a reused pid does not
  keep an orphan alive. On a Mac that reader is new: `proc_pidinfo` with
  `PROC_PIDTBSDINFO` (`pbi_start_tvsec` and `_tvusec`), not
  `shell_registry::proc_start`, which reads `/proc` and is `None` off Linux.
  A client that is gone needs no start time at all (`process_alive` is
  false), so an unreadable one leaves only the reused-pid case running and
  reported. A VM whose owner labels, or whose owner's start
  time, cannot be read is left running and reported (`doctor` and the
  start's log), as `shell_registry` leaves an entry it cannot read: only a
  provably gone owner lets the sweep stop a VM. It never goes by
  `runmarker`, which records only triggers and delegated tasks. A VM
  whose owner is alive is not touched. That is a run in flight, or one
  whose own end failed to delete its VM (`vm::Run`'s guard deletes it as
  the call ends, on a thread of its own; a delete that fails is logged): the second leaks for as
  long as that mecha lives, since its pid stays alive, and a long `serve`
  would keep its `--memory` held. So the sweep also reaps a VM of its own
  process whose call has ended (BRM6): each VM is
  marked in use from before it exists until its delete has been tried, and
  one of this process's that is not marked is reaped
  (`vm::finished_here`). This narrows the hold and does not end it: the
  sweep runs at a start and before a browse, so such a VM is held until
  this process's next browse or its exit, and a `serve` that never
  browses again holds it until it stops. Only the failed delete's log line says so
  meanwhile: `mecha doctor` names a VM whose owner is gone or unreadable,
  and this one's owner is alive. A call that ended well is never reaped a
  second time: its own delete, once it succeeds, leaves nothing listed
  (research §8, M-C9: gone from `list --all` at once; the 20 s
  of §12.4 is `--rm`'s alone), and when `--rm` got there first that
  delete answers `notFound`, which is read as done and not as a VM left
  (`vm::already_gone`). Names cannot collide, a call's with the one
  before it in the same run included (whose VM stays listed for up to
  20 s, §12.4): each call's VM is `mecha-browser-` and a fresh UUID. The sweep finds VMs by their name or their labels
  in `container list --all --format json` (stopped ones too, which a
  killed client leaves undeleted). Whose they are rests on M-C15 (labels
  queryable there, research §3), and finding them does not: a VM named
  `mecha-browser-` whose labels are missing or unreadable is left running
  and reported, by the start's log and `doctor`, never passed over
  (`vm::fate`). So a `container` that dropped `run --label`, or changed
  the list's shape for labels, makes every sweep say so by each VM's
  name; a list the reaper cannot parse at all refuses the start
  (`parse_list`). What that case does not do is reap, since the owner's
  pid is what says a VM may be stopped. A reaper that cannot run (the label query
  fails) refuses the start, never leaks VMs (research §3's rule), and
  because the sweep runs before each browse, a query that fails then
  refuses that browse, not just mecha's first start.
  Research §2: the VM is `--memory` plus 128 MiB, and pages freed in the
  guest are not returned to the host until it stops, which per-call VMs
  settle.
- **The image is built locally, at setup, with every download pinned by
  sha256** (`browser/image/Containerfile`): Debian `trixie-slim` and the
  Rust builder by digest; Chrome for Testing 159.0.8154.112 (stable when
  pinned, §12.4's *Image upkeep*) for Linux arm64
  from Google's bucket
  (`storage.googleapis.com/chrome-for-testing-public/…/linux-arm64/chrome-linux-arm64.zip`,
  BRM3); and the spellcheck
  dictionary `en-US-10-2.bdic`. The build is the only step with a network.
  Built in: the inside program (one static Linux binary), and step 1's
  policy at `/etc/opt/chrome_for_testing/policies/managed`, that build's
  only policy path. The inside program launches it with
  `--disable-features=AutofillServerCommunication` and copies the
  dictionary into the profile's `Dictionaries` folder first; those three
  are what make it quiet (§12.4). An image not built yet, which an upgrade
  makes, is the one missing part a start goes on without: `browse` is off
  for that start, which says so on its log, and `doctor` names the stale
  image and the command that builds it (BRM4). That is an image
  `container` says it does not hold: a list that fails refuses the start,
  and an image that is there and will not boot (condition 7) refuses the
  call. A scheduled run's log is read by nobody, so a run that started
  without `browse` for this reason should be a notification too; that is
  not built, and is open (§12.4).
- **The start probes, never assumes,** as `Sandbox::preflight` proves a
  sandbox by running something through it. This is the one list of its
  conditions; §10 step 7 and the Linux bullet above refer to it.
  Conditions 1 to 3 are checked once per mecha process, and failing one
  refuses the start of `run`, `chat` or `tui`, and of `serve`'s chat: the
  agent builder is one (`setup::build`), and `serve` comes up
  dashboard-only when it fails, as on any build failure
  (`ChatState::build`). BRM7 keeps it so:
  a wall whose state is not known must not look like a working chat, as
  code mode never drops its tool to keep one. BRM4's image is the one
  case `serve` keeps chat for, through the same builder, and since nobody
  reads its log each chat is told once, on its first turn a page is there
  to read, why `browse` is missing and that a restart picks the built
  image up (`setup::browse_missing_notice`). An image not built is the
  one answer not kept for the process: it is asked again, so an agent
  rebuilt after `mecha features enable browser` has the tool. Condition 3, the reaper's
  query, is asked again by the sweep before each browse, where a failure
  refuses that call. 4 to 7 are checked in each
  run's own VM before Chromium starts, so the probe adds no boot of its own
  beside §12.2's 1.6 s, and failing one refuses that call, by §3's rule.
  Nothing runs unless every one holds:
  1. the Mac is Apple silicon, the pinned `container` is present at one of
     its two paths (`vm::CONTAINER_PATHS`, never `PATH`) and says it is the
     pinned version, 1.8.0 (`container --version`, read at the start; another
     version is said and is BRM8's case, a start without `browse`, so an
     upgrade in place is caught and not run unmeasured, and
     any other answer, or none, refuses:
     `condition_1_only_the_pinned_container_is_taken`), and the pinned kernel is where `container` keeps its
     kernels, proven by its sha256: `vmlinux-6.18.56-208-debug`, Kata
     4.3.1's, the one `container` 1.8.0 installs as its default, as 1.7.1 did
     (`vm::KERNEL_NAME`, `vm::KERNEL_SHA256`, which holds the hash) (macOS 26 or later is `container`'s own
     need; on an older one its service does not start, which is 2). The
     kernel is `container`'s to install, not mecha's to fetch: `container
     system kernel set --recommended` puts it there, and a refusal for a
     missing or different one names that command (`vm::kernel_is_pinned`).
     The pin was taken from what that command installs under 1.7.1, whose
     default 1.8.0 keeps, and
     condition 1 has already refused any other `container`, so the two
     agree wherever the remedy is offered; were `--recommended` ever to
     install other bytes under the pinned version, the pin wins, the start stays
     refused, and the remedy is a new pin in mecha, not a command of the
     owner's. `mecha features enable browser` asks the same before it
     builds (`Vm::all_but_the_image`). So a missing kernel refuses the start:
     the owner's own command supplies it. BRM4's case is only what `mecha
     features enable browser` supplies, built or pulled. `vminit`
     is named to `container` by digest (`vm::VMINIT`) and pulled by `mecha
     features enable browser` when `container` does not hold it
     (`vm::hold_vminit`). A start that finds it missing goes on without
     `browse` and names that command, as for a browser image not built
     (BRM4's case): left to `container`, the pull runs inside the VM's
     boot and can pass the boot limit;
  2. its service is running, and its image list answers; an image that
     list says it does not hold, the browser's or `vminit`, is BRM4's one
     case, which starts without `browse` instead of refusing;
  3. the label query the reaper uses answers (M-C15) and parses. (A VM
     it lists without labels is not this condition's: it refuses nothing
     and is reported, as the reaper's bullet above rules.)
  4. a VM started with the run's flags reports no device but `lo`;
  5. in that VM, behind the inside program's seccomp filter, a vsock
     socket and an io_uring both fail to open (the flags alone deny
     neither: vsock by §12.2 item 2; io_uring was not measured there and
     is by step 7's own test, whose control sets one up in the same VM
     before the filter is installed,
     `vsock_and_io_uring_are_refused_only_behind_the_filter`);
  6. in that VM, Chromium's sandbox finds the user namespaces it needs,
     since a Mac never drops that layer (above);
  7. the built image boots under `--read-only` with the pinned kernel
     (M-C4, §12.2 item 6).

### 12.4 Open

- **Research §8's measurements the browser still depends on:** M-C15
  (labels queryable, which the reaper's sweep rests on), M-C14 (the pinned
  CLI's paths under `/usr/local`, which the pin rests on), M-C11 (sleep and
  wake) and M-C12 (the daemon started from a launchd agent).
  Measured here: **M-C8**, the CLI runs under `env -i`; **M-C9**, a
  SIGKILLed `container run` client **leaves its VM running** (still
  running 25 s later). So the Mac side needs a reaper: each call's VM is
  named with a fresh UUID, stopped by name at the call's end whatever the
  client's fate, and any VM left by a call that died is stopped when mecha
  starts.
- **Concurrent starts**: research M-C2 and `apple/container#1884` (hangs).
  Measured on 1.7.1, and again on 1.8.0, with the browser image (research §8, M-C2, which is
  the reference and holds the readings): boots serialize, 16 at once all
  succeed with the last at 9.1 s, and none hung. Step 7's gate still
  requires the named timeout, set from that figure with margin. What an ended client leaves listed is research §8, M-C9, which is the
  reference: `run --rm` can return before its VM is deleted (up to 20 s
  listed), so the reaper treats a VM whose owner is gone but whose delete
  is under way as no error.
- **A scheduled run without `browse`: refused (BRM9).** Step 7 shipped
  this as a known quiet pass: the first scheduled browse after an upgrade
  answered without the page, and only `doctor` and the run's record said
  so. Since BRM9 such a run does not start
  (`setup::browse_skipped`,
  `a_missing_browser_warns_a_watched_start_and_refuses_a_scheduled_run`),
  so no notification with a reason of its own is needed: a run that fails
  to start already rings. For a start someone watches, BRM4's skip is said
  on the start's log and by `doctor`; the `Browse` lever stays on and the
  run's `tools` show `browse` absent, as `CompactTool` records a tool the
  machine could not supply (BRM5), so a stale image and `--no-browse` (the
  lever off) are told apart in the record. The update skill still rebuilds
  the image after installing (`mecha features enable browser --yes`,
  `.claude/skills/update/SKILL.md`), which is what keeps schedules from
  being refused after an upgrade done by that skill; `features::execute`
  passes the global `--yes` to that one question
  (`the_update_skills_enable_carries_the_global_yes`), and with a current
  image the command builds nothing and asks nothing. After a `vminit` pin
  move it downloads that image and still asks nothing (review of #1202).
- **Image upkeep, and two pins that were behind on security when step 7
  merged.** Both are moved.
  - *The browser.* **Moved to stable on 2026-12-18.** Step 7 shipped
    160.0.8195.19, a milestone-160 snapshot and not a stable-channel
    build (the one Playwright 1.66 carried when the build was chosen,
    BRM3); a Chrome for Testing build is never patched in place, and
    milestone 160 was not the line stable's fixes landed on. The pin is
    now 159.0.8154.112, the stable channel's Linux arm64 build read that
    day from Google's `last-known-good-versions` listing, fetched from
    Google's bucket and pinned by sha256 (`browser/image/Containerfile`).
    Run again on it, on the owner's Mac: step 7's whole gate, 14 of 14,
    which holds that with the policy the browser asks for nothing the
    page did not (`a_page_loads_through_the_vm_and_reaches_nothing_on_the_mac`)
    against its control. **Not run again:** the two minutes across five
    sites below, which stand as measured on 160. The pin goes stale
    again with every stable release, and nothing moves it by itself: the
    `update` skill rebuilds the image a new mecha names and also says to
    check the pin against the stable channel, and moving it is a new
    version and hash in the Containerfile with the gate run again. It
    bears on §12.2 item 7 and condition 6, which count Chromium's own
    sandbox as a layer.
  - *`container`.* **Moved to 1.8.0 on 2026-12-21**, which fixes nine
    security advisories (research §1's release row), several in host-side
    EXT4 parsing of data a guest can write, the kind of step §12.3 names
    as what remains between the guest's root and the Mac. The CLI version
    and the `vminit` digest changed; the kernel is the same bytes. Step
    7's gate passed on it on the owner's Mac, and research §8 (*Run again
    on 1.8.0*) holds the rest. Homebrew did not carry 1.8.0 that day, so a
    Mac on Homebrew's 1.7.1 starts without `browse` until Apple's package
    is installed. The move found two things: the first start on a new
    `vminit` pulled it inside the boot limit and was refused, so
    `vm::build_image` pulls it (`vm::hold_vminit`); and the gate's gateway
    probe had leaned on the image builder's VM being up, so it now runs a
    networked VM of its own.
- **A `container` upgrade: `browse` is skipped, not every start (BRM8).**
  Step 7 shipped condition 1 refusing the start for any version but the
  pin, so an upgrade of `container` shut every `run`, `chat` and `tui` on
  a Mac with the feature on. Since BRM8 that start goes on without
  `browse` and says the version it found, `doctor` names it
  (`browser_image_findings`), a `serve` chat is told once, and a scheduled
  run given `browse` is refused (BRM9). `browse` comes back when mecha's
  pin moves to that version, or the pinned one is installed again.
- **CPU**: M-C6 (the `--cpus` ceiling holds); §12.3 sets `--cpus` from it.
- **Memory per run**: M-C5 (whether the guest's OOM killer enforces
  `--memory`) and M-C13 (host memory per VM, idle and at peak). Measured
  inside the guest: the idle VM uses 58 to 105 MB; Chromium loading one
  Wikipedia article (1.3 MB of DOM, about 60 image fetches) peaks at 230 to
  285 MB, and the page loads whole at `-m 512m`, `768m`, `1g` and `2g`.
  That is one page, not a browse of minutes; the host-side figure (M-C13)
  and M-C5 remain. A page that reaches the ceiling must end the call with a
  named failure, never a hang; the values of `--memory` and `--cpus` are set
  from M-C13, against two VMs live at once (`MAX_BROWSERS`), which is what
  the Mac must hold. The gate has no test of two calls' VMs live together;
  the sweep's test holds several VMs at once, one of them in use. **Step 7 ships with neither measured**: its `--memory`,
  `--cpus` and `vm::TMPFS` are the values its VM tests pass under, not
  sized from M-C13, and whether the guest's OOM killer holds the ceiling
  (M-C5) and a page driven past it ends the call by name within a bound
  are not in its gate. They belong to the step that sizes the VM from
  M-C13, which is not yet in §10's order. Until then a page that kills
  Chromium in the guest is bounded by CDP's per-command limit
  (`cdp::CALL_TIMEOUT`, 30 s, refused naming the method), which is not
  measured against a guest out of memory.
- **The last `update.googleapis.com`.** Answered: it is the on-device model
  manifest (§12.2 item 8), and no policy or flag in Debian's Chromium stops
  it; that is why the owner chose another build (BRM3). Brave stops it by patching the source with a deny list of component
  ids. The owner wants the full browser, headless when it can be
  (2026-12-16: "we want full browser, but can use headless when possible"),
  so the headless shell, which made no request but the page's, is not the
  answer on its own. Playwright's full build, measured: Playwright 1.66
  installs Chrome for Testing 160.0.8195.19 for Linux arm64 (from
  `cdn.playwright.dev`). It reads policy only from
  `/etc/opt/chrome_for_testing/policies` (its binary's only policy path; a
  `URLBlocklist` there blocked the page, so it loads). With step 1's policy
  there, two requests remained, each traced in Chromium's net log: `content-
  autofill.googleapis.com`, gone with `--disable-
  features=AutofillServerCommunication`, and the English spellcheck
  dictionary from `redirector.gvt1.com`, which `SpellcheckEnabled: false`, a
  language blocklist, `--disable-spell-checking` and `--accept-lang` all
  left. It goes when the dictionary (`en-US-10-2.bdic`, 451,982 bytes,
  fetched at image build and pinned by hash) is copied into the profile's
  `Dictionaries` folder before launch; the browser's own folder is not read
  for it. With all three, as `nobody` on a read-only root, two minutes
  across five sites (Wikipedia in German, a GitHub login form, BBC News, Le
  Monde, Amazon; 208 requests) made no request the browser started: the
  Google hosts left (`googletagmanager`, `pagead2.googlesyndication`,
  `securepubads` and `cm.g.doubleclick`) were started by `www.bbc.com` or by
  an ad frame with an opaque origin, so they are the page's, and the proxy
  rules on them as on any host. Headless Chrome for Testing takes one start
  address (two exit with code 13); a run opens more by CDP, as step 1 does.
  Under §12.3's flags its renderers run in their own user and PID namespaces
  with `Seccomp: 2` and `NoNewPrivs: 1`, so item 7 holds for it, and it
  peaked at 255 to 308 MB on the Wikipedia article, read by the same probe
  as Chromium's 230 to 285 MB above, so the two compare directly. Whether
  that probe's figure is on top of the idle VM's 58 to 105 MB or includes
  it was not recorded, so neither sizes `--memory`; M-C13, measured whole,
  does. Still owed:
  a headed run, which needs a display the VM has none of (§7's live view is
  a screencast, so needs none). The same build exists for Linux x86_64, so
  both walls could run it, removing "the browser build" from BRM2's three
  differences; that changes step 1's browser, so it is the Linux side's to
  take up. The owner chose it (BRM3).

**The Macs this does not cover.** `container` needs macOS 26 or later,
Apple silicon, an administrator's install (its package writes to
`/usr/local`), and its service running (research §7, which refused it as
code mode's *only* Mac backend for exactly this). mecha pins it but never
installs it (research §1: provided, never installed over). There is no
fallback, by §3's rule that a jail which cannot be built refuses the
start. So on an Intel Mac, on macOS 25 or earlier, or with no `container`:
`features enable browser` refuses, naming which of the four is missing and
the one command for each (`onboarding.rs`); `doctor` reports the same; a
start refused for any of them says so in those words.
