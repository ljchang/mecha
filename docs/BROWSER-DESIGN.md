# General browsing — design

**2026-12-14.** What is being designed: a model in mecha drives a web
browser, on any site, signed out or signed in as the owner. Nothing here
is built. The owner ruled on every decision the day it was written
(§0); §10 is the order.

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
| May reach | Any public address | That site's listed hosts, nothing else |
| Profile | New per run, deleted at its end | One per site, kept |
| Runs in | mecha, under the run's sandbox | The vault's service (`VAULT-DESIGN.md` §4) |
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

**The flags are the second layer, not the first.** The browser's process
has no network of its own: it runs in a jail with every namespace
unshared, and its one route out is a socket file to the proxy, bound
into the jail. A flag that a later Chrome renames or ignores then costs
pages that fail to load, not a page that reaches this machine. So the
jail is load-bearing, and **a jail or a proxy socket that cannot be built
refuses the call; it never falls through to a browser outside it.** With
the feature on, a machine that cannot build the jail (no `bwrap`, user
namespaces off) refuses the start, as a sandbox that does not work does
(`Sandbox::preflight`), and a jail that fails later refuses that call.

**The browser tool is `Chosen` whatever its jail.** `shell` narrows its
class to `None` when its sandbox has no network
(`Sandbox::can_reach_network`), because that confinement removes the
route out. This jail keeps one on purpose, the proxy's socket, and it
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
address, read the page, click, type, choose, go back, download, ask for a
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
- **A document that received a fill is never read by a model.** Not by
  the driver and not by the pass. The service sees only whether its
  signed-in mark appeared; before any reading is handed out again it has
  navigated or reloaded, so the field is gone. A sign-in in several steps
  repeats: a new document, a new pass, a new fill, up to a small fixed
  number, and then the owner (§6).
- **Removing the secret's text from a reading is kept as a second layer
  and is not the guard.** A site can echo what was typed re-encoded, one
  character a tag, or split across nodes, and a string match sees none of
  those. The guard is the rule above: no model is handed the document.
- **A code from a stored seed** is filled the same way (V6).
- **An emailed link or code needs more than a site's hosts.** Rung 3 of
  `VAULT-DESIGN.md` §6 has seven bounds and four are read off a recipe:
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

**A write on a site session is held on the request, not the click.** The
vault's rule, kept: the service pauses every request from every target
(frames and workers included) and lets through a `GET` or `HEAD` to a
listed host. Anything else stops, and the owner is shown the page as it
stands, the request's method and address, and what it carries. Approve
sends that one request. This is an outbox draft whose recipient is a
website.

**Top-level navigation goes only to the site's own hosts.** A page needs
its asset hosts to render, and those are listed as assets: fetched by the
page, never navigated to by the model. Otherwise a listed content host is
a query string the model can write to.

**Reads that a site sends as `POST`** are the hard part, since most
modern sites do it. The first time one is held, the owner can allow *that
kind* for that site: method, host, path, and a pattern its body must
match. The site's list of allowed kinds is part of what the passkey
approved, and it grows only by the owner's hand. A site is usable
unattended once its reads are on that list, and never before.

**The open browser has no held writes**: it is signed in to nothing, so a
form it submits acts for nobody. What it can leak is what its run holds,
which §8 bounds at the start of the run and not at each click.

**A bot check, a new-device page, a consent screen the driver cannot
pass**: the run stops with a question, and the owner takes over in the
live view (§7).

## 7. Watching, taking over, debugging

This is the owner's "help with debugging", and it is where this meets
`AUTOPILOT-DESIGN.md`, the design for the page that shows unattended
runs. It is not on main yet; it arrives with #1079, the run conclusion
change.

- **A run card shows the browser while it runs**: the page, the address,
  the last action. The owner can pause, take the controls, and hand them
  back.
- **Every step is recorded**: the action, the address, a screenshot. A
  failed fetch is then debugged by looking at the page it failed on.
- **A site session's view and screenshots open only with the passkey**
  (V16) and are held on the vault's side: they are pictures of the
  owner's account. The open browser's are ordinary run files.
- **While the owner drives a site session, the request rule is off**, as
  `VAULT-DESIGN.md` §8 already states for rung 4, and the host list is
  not.
- **A held write and a stop for the owner are notifications**, and items
  in Needs you.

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
   refusal at the hour it fires. "What changed since last time" is asked
   by a schedule that browses without carrying, or not at all.
3. **A browse a model proposes from a private conversation is staged.**
   The owner sees the whole task text (`EGRESS-DESIGN.md` D8: an
   escalation shows the whole payload) and releases it; it then runs as
   2 does. This is `propose_job`'s owner path with a run in place of a
   schedule, **and it has no auto path**: no setting releases a browse
   nobody read (BR4).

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
  browser, which is the only tool there.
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
- *That tool reaches only the site, and cannot write.* §3's host list and
  §6's request rule, enforced in the vault's service and not in the
  model's process.

What the exemption then permits is sending a site's own data back to
that site as a read. What it does not permit is in §8.1. The parent
conversation gets no exemption: the driver's answer arms it, and every
`Chosen` tool is refused to it from then on, the open browser included.
**After a site session, the open browser is never used in that run.** The
other order is not closed: the open browser leaves the parent holding
outside content and nothing private, which the exemption admits, so a run
may browse and then call `browse_site` with a task written after that
page. §8.1 names it as not closed; closing it would need a record of
which tool armed the leg, not only that it is armed.

**Unattended runs.** An owner-written schedule may use the open browser.
A site session may read unattended once its reads are allowed (§6); a
write waits in Needs you, and the run ends `needs-you`.

**Learning.** Everything read in a browser is from outside, so
`learning.rs` already excludes it.

### 8.1 What this does not close

- **A site that shows other people's words inside the owner's account**
  (webmail, a forum, a shared document). An injection there is read by a
  driver that can read the whole account. It cannot write, cannot leave
  the site, and cannot reach another tool, but it can spend the run's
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
  The driver can only read that one site, and its answer arms the parent
  with both legs, so nothing leaves. But the page chose what was read in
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
  interlock.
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
- **The body pattern of an allowed `POST`** is only as tight as it was
  written.
- **Approval fatigue.** A held write the owner approves without reading
  is no guard. Step 5 shows the count of holds per site, per week, on
  the site's enrolment row in the vault's settings page, where the owner
  decides whether a kind should be allowed instead.
- **The site sees the query.** A search typed on a site goes to that
  site, which already holds the account.
- **Sites that refuse an automated browser.** Many will. Nothing here
  works around that.
- **Whether a local model can drive pages well enough is not known.** It
  is measured in step 1's gate before anything is built on it.

## 9. Decisions

All six are ruled, as recommended: §0, BR1 to BR6. What each was weighed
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
| 1 | The open browser: the tool, the driver, the proxy, behind a feature that is off by default. | A request to loopback, a private address and a tailnet address is refused, by name and by number; a data channel to an unlisted address gets nothing out; no file of the profile outlives the run; an armed conversation is refused the tool; a download over the cap is refused. A test names the open driver's whole registry, just `browser`. With the feature on, a machine that cannot build the jail refuses the start, and a jail or proxy socket that fails at a call refuses that call, never starting a browser outside it. The driver's profile does not set `trusted_output`. A clean conversation that calls `browse` is untrusted afterwards and not private; with private data already present, the next `Chosen` tool is then refused. Test `browse` on scheduled runs (§8 item 2). A job with no proposal or with `Trigger::accepted_by` set to `Owner` may browse. A proposed job with missing or `Unknown` acceptance is refused. One accepted by `Auto` is refused whether the proposing chat held outside content alone, private data alone or both. A schedule that carries its last answer and names the browser is refused when it is written or edited, and one that slipped through is refused its first `browse` call. A fixed set of tasks on fixture pages and a few public sites is run with the local model and the pass rate is reported, whatever it is. |
| 2 | The live view and the step record on a run card. | The view opens for a running browse and closes at its end; pause and take over work; a failed step's screenshot is on the card. |
| 3 | A staged browse from a private conversation (BR4). | The owner sees the whole task; nothing runs before release; the run holds no private tool. |
| 4 | Site sessions, read-only. Needs the vault's step 2 (fill) and step 3 (the emailed link and code, rung 3). | `browse` and `browse_site` are separate tools. A test names each driver's whole registry. Repeat step 1's schedule checks for `browse_site`. The vault's step 2 and step 3 gates, with a model driving: a canary password is in no transcript or page reading, on a page that echoes it plainly and on one that echoes it re-encoded; no model is handed a document that received a fill; a `browse_site` dispatched beside a pending job that declares private data, or one whose tool the registry no longer holds, is refused; from a conversation holding nothing the first `browse_site` call dispatches and the driver's first page is read, from one holding private data it is refused, and after one answer a second is refused; the site-bound exemption is refused to a run that holds any second tool; a fill on a look-alike origin is refused; a sign-in that lands in an account other than the enrolled one ends signed out; the quarantined sign-in pass runs in mecha and the vault gains no provider edge; a site enrolled without a sender, link host and path goes to the owner when a sign-in asks for an emailed value, and one enrolled with them is refused a message that fails any of rung 3's seven bounds; every non-`GET` is refused and named; a navigation off the site is refused. |
| 5 | Held writes and allowed kinds (§6). | A held request shows its whole body; approving sends one request; an allowed kind added without the passkey is refused; the count of holds per site per week is on the site's enrolment row. |
| 6 | A browse-only schedule may carry its last answer (BR5, refined), when the owner wants a page watched for "what changed". A carried answer's private mark comes from what the run that wrote it held, recorded beside the answer, not unconditionally. A run that held only the browser and the owner's prompt carries an answer marked outside but not private, so the next run may browse. A change to taint, so its own change with its own tests, after step 1. | A carried answer from a run that held only the browser arms untrusted and not private, and the next run's `browse` dispatches. One from a run that held a private tool, or whose record says nothing, arms private, and its `browse` is refused. A schedule that reads private data carries exactly as it does today. |

| 7 | The open browser on macOS (§12), on step 1's code: the same tool, a Seatbelt jail in place of `bwrap`. Waits on the rulings in §12.4. | Step 1's network and file gates, run on a Mac against the jail's own profile: loopback, a private address and a tailnet address refused by name and by number, and with Chrome's proxy flags removed none of them reached; a file in the owner's home and one under `~/.mecha` unread, by both spellings (`/Users/…` and `/System/Volumes/Data/Users/…`), and a directory there lists nothing. Nothing outside the jail is launched: with the jail's services, a process inside it cannot open an application or a URL (§12.2). Chrome asks the network for nothing the page did not ask. No file of the profile outlives the run, Chrome's temporary directory included. A machine where the profile cannot be applied refuses the start; a profile that fails at a call refuses that call. Each test fails when run against the old behaviour (no profile, or the profile without the grant it checks). |

A new feature starts at `ARCHITECTURE.md` §Features, *Adding a feature*.

## 11. Not in this design

- Solving or evading a bot check.
- Driving the owner's own browser (BR2).
- A browser for a persona.
- Payments. A purchase is a held write like any other, and a site that
  holds a card is one the owner may choose never to enrol.
- Site sessions on macOS (§12 covers the open browser only; site
  sessions live in the vault's service, which has no macOS layout yet).

## 12. macOS: the open browser in a Seatbelt jail

**2026-12-15. Measured, not built**, on a Mac (Apple silicon, macOS 27.2.1)
with stock Google Chrome 159.0.8154.59. The question was whether §3's jail
has a Mac form: Chrome under a `sandbox-exec` profile that denies all
network but the way to the proxy, and every read of the owner's home but a
scratch profile. It mostly does. Two things do not carry over, and §12.4
puts them to the owner before anything is built.

### 12.1 What was measured

Each finding has a control: the same command without the profile, or
with the grant removed, showing that the check fails on the old behaviour.

1. **Chrome's own sandbox cannot run inside a Seatbelt profile.** Under
   even `(version 1)(allow default)`, every child logs `sandbox
   initialization failed: Operation not permitted` and the browser exits
   133. With `--no-sandbox` it renders. So, as on Linux, the outer jail is
   the only sandbox, and every Chrome process (renderers included) runs
   under it. Seatbelt is inherited across `fork` and `exec`, so this holds.
2. **Chrome runs under a deny-by-default profile.** Measured by removing
   each grant in turn and checking that a page still renders (`--dump-dom`)
   and a screenshot is written, because this macOS does not log Seatbelt
   denials, even with `(with report)`. What survives, beyond `(import
   "system.sb")`:
   - `process-exec` of the Chrome bundle (subpath) and `process-fork`;
   - `file-read-metadata` everywhere (without it, nothing starts), and
     `file-read*` of the bundle and the documents profile's system trees
     (`seatbelt::SYSTEM_READ`); no other reads;
   - read and write of the profile directory, which is outside the home;
   - `mach-register` and `mach-lookup` of `com.google.Chrome.*` (Chrome's
     own rendezvous between its processes);
   - `mach-lookup` of exactly three system services:
     `com.apple.coreservices.launchservicesd`, `com.apple.lsd.mapdb` and
     `com.apple.windowserver.active`. Without the first, Chrome aborts in
     `HIServices RegisterApplication` (from `TransformProcessType`). The
     other 30 candidates tried, fonts, pasteboard, `tccd`, the keychain's
     `SecurityServer` and `cfprefsd`'s extra names among them, are not
     needed;
   - create, write and `network-bind` in Chrome's own temporary directory,
     `$(getconf DARWIN_USER_TEMP_DIR)/com.google.Chrome.*`, for the
     process-singleton socket. Chrome ignores `TMPDIR` for it, and exits 21
     without it. Unlink and rename there are *not* granted. The directory
     is shared with the owner's own Chrome, so a jailed Chrome must not be
     able to remove or replace that Chrome's socket. It therefore leaves
     its directory behind, and mecha removes it after the browser exits;
   - `network-outbound` to `localhost:<the proxy's port>` and nothing
     else (`(deny network*)` before it).
3. **The network has one way out.** Through the proxy, `http://` and
   `https://example.com` load. With Chrome's proxy and resolver flags
   *removed*, under the profile, nothing loads: `example.com`,
   `127.0.0.1` and `localhost` on another port, `[::1]`, the machine's LAN
   address and its tailnet address. Without the profile, the same Chrome
   reads a page served on each of the last three. So the jail, not the
   flags, holds the boundary, as §3 requires.
4. **Nothing of the home is read.** A canary file in the home is unread
   under the profile, by its `/Users/…` path and by its
   `/System/Volumes/Data/Users/…` spelling. A `file://` listing of
   `~/.ssh` shows no entries (the control shows them). `cfprefsd` does not
   serve the owner's preferences: `defaults read com.apple.dock` inside
   the profile finds no domain. Chrome's keychain lookup fails (`paramErr`),
   and `--use-mock-keychain --password-store=basic` stop it asking. Crashpad
   reaches for `~/Library/Application Support/Google/Chrome/Crashpad` and is
   refused, harmlessly.

### 12.2 What does not carry over

**LaunchServices is a way out of the jail.** The one service Chrome cannot
start without, `launchservicesd`, opens applications and URLs for whoever
asks. With the profile's grants plus `exec` of `/usr/bin/open` (standing in
for a broken-out renderer, which needs no `exec` to send the same message),
`open -g -a Calculator` launched Calculator outside the jail. Adding
`(deny lsopen)` did not stop it. A renderer that can do this can open a URL
in the owner's own browser, which is signed in to everything, and that is
§3's reason for two browsers undone. **No profile built from stock Chrome
closes this**, because Chrome aborts without the service. `windowserver`
is a second, smaller concern: a client of the window server, though screen
capture is behind TCC.

**Managed policy has no per-process path.** On Linux the jail supplies
policy from a directory it binds (§3, *the browser asks the network for what
a page asks*). On a Mac, Chrome reads mandatory policy only from forced
preferences, in `/Library/Managed Preferences`, which is root's to write
and applies to every Chrome on the machine, the owner's own included.
Measured: a `com.google.Chrome` plist under `CFFIXED_USER_HOME` (with
`user-preference-read` of that domain granted) changed nothing. With
command-line flags alone (Linux's set, plus
`--disable-features=NetworkTimeServiceQuerying,…`), Chrome still opens
`accounts.google.com`, `www.google.com` and `www.gstatic.com` at every
start, through the proxy, with no page asking. A visit to a page added
nothing further (no Safe Browsing lookup was seen). The network-time query
goes with the flag.

### 12.3 What the Mac jail would be

Everything else is §3 and step 1 unchanged: the same proxy, `Chosen`, the
same flags, driven over a pipe. The differences:

- **The proxy listens on a loopback TCP port, not a socket file.** Chrome
  cannot use a socket file as its proxy, and a Mac has no private loopback
  for a relay to sit on. So the profile allows `network-outbound` to that
  one port and no other. Any process of the owner's can also reach the
  proxy, but such a process already has the network, so this gives it
  nothing.
- **The profile is built per call** by `sandbox::seatbelt`, beside
  `profile` and `worker_profile`, with the measured grants above and the
  owner's home denied by the same `require-not` construction. Preflight
  applies it to `/usr/bin/true` (present is not working), and `live`
  checks the running browser's pid: sandboxed, `network-outbound` denied,
  the home denied.
- **The profile directory** is a new directory outside the home, removed
  at the run's end along with Chrome's temporary directory, which is found
  through the profile's `SingletonSocket` link.

### 12.4 For the owner to rule

**BRM1: closing LaunchServices.** Without one of these, there is no Mac
browser: the feature refuses the start on a Mac, as now.

| Option | What it costs |
|---|---|
| **A. `chrome-headless-shell`** (Google's headless build, a separate download) **(recommended, after measuring)** | Not yet measured, because downloading it needs the owner's approval on this machine. Likely needs neither LaunchServices nor the window server, since it is no application bundle, and likely makes none of §12.2's sign-in requests. It reverses step 1's choice of "a full Chrome … so that what a site sees is the browser a person would use", on a Mac only. |
| B. **A separate macOS user** for the browser, with no login session | LaunchServices has no session to open anything in. Needs `sudo` at setup, as the vault does on Linux, and the vault's Mac layout will likely want the same user. More to build, and unmeasured. |
| C. Accept the hole | Refused in advance: it is §3's boundary. Listed so that it is not proposed again. |

**BRM2: the browser's own requests** (§12.2). Option A may settle this too.
Otherwise there are three choices: (i) install forced policy with `sudo`,
which changes the owner's own Chrome as well and is not recommended; (ii)
refuse at the proxy any connection Chrome makes before its first
navigation, which is fragile; (iii) accept three connections to Google per
start, with the gate naming exactly those three, so that any new one fails
it.

The recommendation: measure A first (one approved download), then rule on
BRM1 and BRM2 with A's numbers in hand.
