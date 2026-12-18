# The concept graph: design

**Addendum, 2026-12-17.** Steps 0 to 5 of §13 are merged; `HISTORY.md`
has the entry ("The concept graph, steps 0 to 5"). The paragraph below
is the state when this was written. The boundary rule §5.4 asks for,
for a run inside a multi-run session, is proposed in
`CONCEPT-POINT-DESIGN.md` §2.

2026-12-15. The owner's rulings are in §14. Step 0 (the pattern language,
`tool::pattern`) is built. The first slice of step 1 (the per-call
execution record) and step 3 (the census) are in review. Nothing else
here is built.

This document was drafted outside the repository over six versions and
reviewed three times against the code by Codex. The notes below say what
each round changed, because several sections exist only to correct an
earlier one.

Claims about the code were read by the author unless §15 says otherwise.

v2 follows a review of v1 against the code by Codex (Astra 6.3, high).
Its verdict was "revise before building". I checked its main findings
against the tree before adopting them; §15 says which. The largest
changes: the record supports less than v1 claimed, the store already
exists, the rediscovery test was not a fair one, and a concept that
admits itself by a test and is then delivered is a new self-accepting
path that needs the owner's ruling.

v3 folds in Codex's second pass, which found v2 still under-specified
for an implementer in four places: the pattern language, the execution
record, the order of evaluation, and forgetting. Those are now spelled
out.

v4 folds in five papers the owner sent (§16). They changed four things:
the model may propose structure and not only names; rival concepts carry
weights; the miner is a greedy search over a small grammar scored by
held-out prediction; and §10 no longer picks from a list of forms.

v5 folds in Codex's third pass, on v4. It found that the paper-derived
additions reopened two things earlier passes had closed (a model's
structure as an injection channel; leakage between learning and
testing), and that the score was not yet defined. Those are fixed below,
and §17 is the handoff for the two approved steps.

v6 aligns with the knowledge graph's "Trust without review" ruling of
2026-12-15 (§18), which the mecha-graph session reported and I read in
`docs/SYSTEM-FUNCTION-DESIGN.md` §5.1 on its local branch. The main
change: no step waits for the owner's verdict.

v7 (2026-12-16) follows the first census run and two rulings the owner
made on it (rulings 9 and 10, §14). Real work is tainted by its nature:
the runs that do the most with tools are the ones that read mail and the
graph. A miner that reads only clean sessions therefore has almost
nothing to read. So the gate moves: **a tainted session is mined, every
node and edge records the least trusted place its content has been
seen, and what a
session's taint decides is how a thing is delivered, not whether it is
learned** (rule 11; §11's delivery classes). Free-text learned rules are
untouched: `learning`'s clean-only rule stays as it is. On 2026-12-17
the owner ruled on the two classes that deliver an identifier without
arming the untrusted axis: the Own class stands, and the vouched class
is kept for now (rulings 11 and 12).

## 1. What it is for

The owner's requirement (2026-12-15): reasoning should be able to use
prior evidence of three kinds.

| Kind of evidence | Question it answers | What the graph must hold |
|---|---|---|
| Episodic | "What was done here before, and how did it end?" | Episodes, with what was done and how it ended |
| Semantic | "What is known about this thing?" | Entities and what is attached to them |
| Analogical | "What else had this shape, with nothing else in common?" | Patterns with open slots, matched by structure |

One graph serves all three. A concept is a pattern over the other nodes.
Appraisal applies concepts to the situation; verification says whether
what they predicted held; learning revises the graph; recall brings the
right part of it into a run.

The test of every part is the owner's aim: does a run complete its task
more reliably, safely and autonomously with it than without.

## 2. What exists today

More than v1 said. The design extends these; it does not start a store.
The memory store and everything written to it are behind the
`memory-prototype` build feature: present in the installed build, not
in a default one.

| Piece | Where | What it does |
|---|---|---|
| Tool-shape patterns | `tool::concepts` | Reads two arrangements (`Kind::Bracket`, `Kind::Linked`) from a run's calls with no model; matches by argument shape; counts offers; stops offering after at least three offers and none borne out. On `mecha run`'s concept flags, over server-provided tools only |
| Tool episodes | `tool::episodes` | Stretches from a refusal to the next success, and what a server tool's first success looked like |
| The memory store | `memory::model::Record` | Already has seven record kinds: Evidence, Entity, Relation, Concept, Interpretation, Task, Plan. Encrypted, revision-backed, with scopes, source authority and dependency checks |
| Host records in it | `SessionMemory::{retain_episodes, retain_pattern, retain_offer, concepts_kept}` | Episodes, patterns and offers are already written there as evidence revisions; a scan that cannot finish is refused, not shortened |
| Stated concepts | `memory::concept`, `concept_native`, `concept_rumination` | A model states a principle from exact excerpts across at least two independent episodes; every consulted source is kept as a dependency; opposition is mandatory in rumination |
| Retrieval | `memory::context::assemble`, `memory_search` | Concept bundles returned with their evidence and exact quotes |
| Program library | `tool::library`, `library_consolidate`, `code_replay` | Proposal, replay check, admission and rollback for code-mode programs a run actually wrote. Reads only, no egress |
| Knowledge graph | mecha-graph | The owner's world: entities and facts, with review and a provisional tier |

**This replaces the working design in `MEMORY-RETENTION-DESIGN.md` §9**,
of which `tool::concepts` is the first form (that document's §10). Three
things change, and where the two disagree this document is the current
one:

| Retention §9 | Here |
|---|---|
| Extraction is a local model call returning relations, run twice (§9.2) | Extraction is code over the record and reads no prose (§6). A model proposes only candidates in the pattern language (rule 4) |
| A concept must hold a higher-order link (`causes`, `enables`, `prevents`) and its identity is that structure (§9.1) | `caused` and `enabled` are proposed edges, untrusted, and outside a concept's identity (§5.2, §5.5). Identity is the observed and derived structure |
| A model-proposed stage, listed there as not built (§9.1, §10) | Specified by rule 4 and the four gates of §7.1 |

What stands from §9: the configuration is the concept and the name is
only an index; reuse is filling slots; retrieval in two stages, a cheap
filter then structural matching; evaluation by counting; and its open
questions (§9.3), which the census and step 6 are the first measurements
of.

What is missing is the middle: a **structural** representation general
enough to cover more than two hand-written arrangements, linked to
episodes, entities and outcomes, with a test for admission.

## 3. Rules the design follows

1. **Every edge says how it is known:** observed, derived or proposed.
2. **Every edge points at its evidence** by record locator and digest. An
   edge whose evidence cannot be read is dropped.
3. **What the record does not show stays unknown.** Missing bytes, a
   truncated result, an unrecorded effect: each is recorded as unknown
   and never filled in from today's code.
4. **Code extracts and scores; a model may propose.** A model may
   propose a structural candidate as well as a name, provided the
   candidate is written in the pattern language and scored by code
   against records, under the four gates of §7.1. Its prose stays
   untrusted (rule 8).
5. **Admission is computed by code from counted, checked evidence, and
   no step waits for the owner's verdict** (§9, §18). A model's opinion
   that something is plausible promotes nothing. The owner's evidence is
   what they produce anyway: what they write or send, and the
   corrections they make.
6. **Closed vocabularies**, versioned. An unknown value on load degrades
   to "unknown" and never fails the record.
7. **Four things kept apart** (v1 conflated them): who may read a record;
   where its content came from; how a node was derived from it; who
   admitted it. A node inherits the restrictions of **every** source
   consulted to make it, including counterexamples and inputs it does not
   cite.
8. **Model-written text is untrusted whatever its sources were.** A
   quarantined pass over clean transcripts can still reproduce an
   injection. Labels and explanations are never delivered as instruction
   and never feed learning.
9. **Delivery never changes the cached prefix.**
10. **Forgetting reaches it.** Anything derived from a session is removed
    when the session is forgotten, and not recaptured. One exception,
    which errs towards restriction: the `least_trusted` word on a value
    that other sessions still hold stays where it stood (§5.3), because
    recomputing it would let a forget lighten the value.
11. **Taint travels with the node; it does not exclude the session**
    (ruling 9). A session that held outside content is mined like any
    other. What it contributes is tagged with the least
    trusted place the content has been seen (§5.3), and that tag decides the delivery class (§11). A
    missing or unreadable tag is the most restrictive class, never the
    least. This rule is about concepts, entities and their edges only.
    It gives no model's prose a new way into a prompt (rule 8 stands),
    and it does not touch `learning`, where a reflection from a
    non-clean session is still excluded with no knob.

## 4. What the record can and cannot show

The session transcript is a history of what the conversation received.
It is not an execution log.

| Wanted | What is recorded | Gap |
|---|---|---|
| A call's input | The parsed input (`Block::ToolUse`) | None in the transcript; native captures omit inputs over 1,024 bytes and keep a digest |
| A call's result | Rendered text and an error flag (`Block::ToolResult`) | Capped before recording (`cap_result`); the rest is spilled to a file or lost |
| History across compaction | Pre-rewrite snapshots (`Session::record_run`, `messages_ever`) | Deduplicated; malformed records skipped; late results not applied |
| What a call did (read, write, staged, sent) | Not per call. `tool::effect::resolve` computes it at run time from declaration, capabilities and routing; `RunStats` keeps totals | **Not recoverable for past runs** |
| Whether a refusal was the tool's or the harness's | In the live `ToolCallTrace`, not in the session record | Not reliably recoverable |
| Order | Issue order | Sibling calls run concurrently; issue order is not completion order |

Two consequences.

**A new per-call execution record, for future runs.** Versioned. This is
the first thing to build. The run-conclusion work can share it:
`conclusion::Conclusion` (#1079, merged) derives a run's conclusion from
its record, and `AUTOPILOT-DESIGN.md` is the page that shows it. The
verifier planned on top of that is a separate draft outside this
repository; `AUTOPILOT-DESIGN.md` does not describe it, and the name
"Autopilot verifier" in ruling 3 (§14) means that draft.

| Field | Detail |
|---|---|
| Identity | Session, run, batch and ordinal. The provider's call id is kept beside it and is not the identity: ids can be reused or empty. A nested program call keeps its anchor |
| Tool | Name and schema hash |
| Effect class | Resolved with the run's actual routing (`effect::class_of`), at the time |
| Disposition | Ran; staged; denied by the owner; blocked by the harness; malformed; unknown tool; staging failed; execution uncertain; pending (queued work, settled later) |
| Status and failure origin | From `ToolOutput`'s own failure kind |
| Digests | Of the input, and of the output **before** it is capped |
| Completion order | Stamped when each call finishes, since siblings run together |
| Mutation receipt | What changed, where the tool can say. This needs a new typed interface on tools; without it the record says "attempted" |

Where it is written: collected in the loop's dispatch and check paths,
including calls refused before they ran; program calls through the
code-mode host path; carried on the conversation into the session
writer. Parts already exist and are reused, not duplicated:
`ToolCallTrace` (several dispositions), the message's tool provenance,
planning receipts, and native captures' input digests.

Compatibility is tested, not assumed: `recording::records` rejects
unknown or lossy fields, so the new record needs explicit tests against
every existing reader.

**The past is a partial corpus.** Older sessions give value matches,
mentions, order and status. They do not give effects. They are used for
what they can show and marked incomplete.

## 5. The data model

### 5.1 Nodes

| Node | What it is | Identity |
|---|---|---|
| **Episode** | A span of work with a defined boundary (§5.4) | Source locator and digest |
| **Call** | One tool call as it occurred | Session, run, batch, ordinal (§4) |
| **Role** | A position in a pattern: input shape, effect class where known, and **where it sits in the task**. To start, position is the batch and occurrence count from the start of the episode. Task phase is recorded only from an unambiguous recorded plan step, else unknown. Never derived from how long the episode turned out to be | Part of the concept's canonical form |
| **Entity** | What work was about | A deterministic id, namespaced by service and account (a path by workspace). A name alone never merges. A knowledge-graph entity is referenced by its node id **plus one stable identifier** (kind and value, such as an address), and re-resolved by the identifier when the id is gone: graph node ids do not survive a merge today |
| **Outcome** | How something ended | The record that holds it |
| **Concept** | A pattern over the nodes above, with typed open slots | Hash of its canonical encoding (§5.5) |

### 5.2 Edges

**Observed.** v1 named several of these for what they were hoped to
mean. They are renamed for what the record shows.

| Edge | The record shows | It does not show |
|---|---|---|
| `value_match` | A specific argument value occurs in exactly one surviving earlier result | That the value came from there. It could have come from the owner or a result since lost |
| `mentions` | An identifier occurs in an argument or result | That the call was about it. A returned list names many unrelated things |
| `targets` | An identifier sits in the argument field that names what the call acts on, by a per-tool rule | Anything for tools with no such rule |
| `attempted` | A call with a write effect class was made | That anything changed |
| `changed` | A receipt or a verified difference names the thing changed | Available only from the new execution record |
| `same_tool`, `same_value`, `differs_in` | Two calls used the same tool; share a typed value; differ in exactly one field | |
| `issued_before`, `completed_before` | Order, of each kind | Cause |
| `failed`, `succeeded` | Status, with where the failure came from when known | |
| `part_of` | Membership in an episode | |
| `ended_in` | A typed join to an outcome at the outcome's own scope (§5.4) | |

**Derived** (recomputed by code):

| Edge | Meaning |
|---|---|
| `failed_then_succeeded` | A call failed, another call was made sharing a value, and the first then worked. A temporal pattern only |
| `fills`, `instance_of` | This call fills that slot; this episode shows that concept |
| `includes_instances_of` | Every recorded instance of one concept is an instance of another. An observation about instances, not a logical claim |
| `composed_of` | One concept contains another as a part |
| `co_occurs` | Two entities share episodes more than a stated baseline predicts |

**Proposed** (a model's; untrusted; each with a quote that dereferences):
`enabled`, `caused`, `analogous_to`, `explains`.

A quote that dereferences is necessary and not sufficient: the graph
session's research found verbatim quotes on about 98% of claims and full
support on about 37%. So code also checks that the things named are in
the quote's surrounding text and that the source is an independent
origin, and a small dedicated checker scores whether the passage
supports the claim. The model is asked the open question without being
shown the candidate answer, and code compares.

"A refusal lifted by another call" is the clearest example of the split:
the order of events is derived; that the second call *enabled* the first
is proposed.

Structure and content are kept apart on purpose (§16, the
Tolman-Eichenbaum paper). A concept is structure. An entity is content.
A call in an episode is the binding of one to the other, and that
binding is the episodic memory. Structure is learned slowly, offline,
across episodes; a run only binds. Nothing structural is learned
mid-run.

### 5.3 What every node and edge carries

**The corroboration column never earns a delivery class.** Its
`confirmed` is the knowledge graph's tier, which an independent origin
of a different kind can reach; §11's delivery class with the heavier
bar is named **vouched** (the predicate is `vouched`) so that the two
cannot be confused in code. A value at corroboration `confirmed` with
no structured source and no recorded owner act is delivered unvouched.

Two separate columns, never one score: the **channel** (observed,
derived or proposed: who produced it) and the **corroboration** (how
well supported: unverified, repeated, or confirmed by an independent
origin of a different kind). The second is the knowledge graph's tier
(§18).

Also: evidence locators and digests; completeness (full, partial,
unknown); the four provenance facts of rule 7; times; and for concepts,
a version and a status (§9).

**The least trusted place a value has been seen** (rule 11; the field
is `least_trusted`), one closed word on every
node and edge that holds a value, from the taint the session *recorded*
at that message and the block the value sits in:

| Word | Meaning |
|---|---|
| `none` | The node holds no value from any session: a role, a concept's shape. A count over sessions is not in this row: it is a statistic about the owner's work, kept for the report and the owner's list, and never delivered to a run |
| `owner` | The value is in the owner's text (`agent::owner_text`) in a conversation that held no outside content at that message. Owner text in a conversation already armed `untrusted` is `outside`: that is where the owner quotes what is under discussion |
| `own_store` | A tool result returned it and the result is *recorded* as not from outside (an absent `Message::tool_provenance` entry is `unknown`, not this row) |
| `outside` | A result marked as from outside returned it, or the conversation already held outside content when a model wrote it into an argument |
| `unknown` | The record does not say. Delivered as `outside` is, and never vouched for: a value whose provenance cannot be read has nothing for a vouching to be independent of |

A value seen more than once keeps every sighting, and the word used is
the **most restrictive** any sighting supports, in the order `unknown`,
then `outside`, then `own_store`, then `owner`. `unknown` is above
`outside` because it carries one thing more: it is never vouched for. One sighting in outside
content makes a value `outside` however often the owner's own stores
return it afterwards, because a file read back from local disk may be an
attachment the same sender wrote: `fs_read` marks nothing as from
outside. The field is named for that and not "first seen", because in
this repository "first seen wins" already means the earliest sighting
wins (`grounding::calls`), which is the relabelling this rule forbids.
A value's reappearance in a concept delivery is **not a sighting**.
What a delivery leaves in a transcript is not a tool result: the loop
keeps the rendered text as a user message under the delivery's stem
(§11). So this reader skips any user text under a registered delivery
stem, as `agent::is_recall_delivery` does for the owner's speech and
for independent evidence. A peer session's delivered message is user
text too, and is kept out of the `owner` word by a different list:
`agent::owner_text` already drops it as harness voice
(`mailbox::DELIVERY_STEM`), so the `owner` word is read through
`owner_text` and never through the delivery-stem check alone.
Otherwise a vouched delivery, whose result is
not marked as from outside, would leave a lighter sighting behind, and
forgetting the session that held the original `outside` one would then
lighten the value.

That covers the two harness-issued tools of §11 and not the prose
recall, `concept_recall`, which the model calls and which leaves an
ordinary tool result. It marks that result as from outside only when a
supporting run's was or a record could not be read, so read as a store
it could be a value's first or only sighting and hand it `own_store`
from a delivery. The same holds for every tool that reads a memory
store back: `span_recall` and `episode_recall` also mark a result as
from outside only when something quoted in it was, and the span
indexer does not mark an owner-labelled passage from a tainted session
as outside, which is the value the table above calls `outside`. So
this reader also skips, **by name**, the results of the two delivery
tools and of every tool in `tool::episodes::MEMORY_TOOLS`, the prose
recall among them, as §11 has the miner skip the delivery tools when
it reads an arrangement. The names are one closed list in code that
this reader and the miner both derive from: `MEMORY_TOOLS` and the two
delivery names joined once, so no reader keeps a copy of its own. A
value whose only sighting is in such a result is
`unknown`: a memory tool returns what an earlier session held, and the
sighting that counts is the one in that session.

**Forgetting does not lighten a value either.** A sighting belongs to
a session, and forgetting the session removes it (rule 10). If the word
were recomputed from the sightings that remain, forgetting the one
session that held a value's `outside` sighting would hand the value to
the Own class by a route no bar was paid for. So the word is kept on
the node and only ever moves towards more restrictive: forgetting
removes the sighting's locator, digest and evidence, and leaves the
word where it stood. One closed word about a value that other sessions
still hold is not content of the forgotten session. When the last
sighting of a value is forgotten, the node goes with it.

Nothing relabels a value downwards. The one way to a lighter delivery
is the vouched class of §11, which has its own bar.

**A sighting that cannot be placed is `unknown`.** The taint timeline
is indexed on the message list a session loads to. §4 lets the miner
read history that is no longer on that list (`Session::messages_ever`),
and a position from one list means nothing on the other. After a
compaction alone the error happens to be safe: `messages_ever` keeps
first-seen order and the timeline's merged taint survives a rewrite,
so a too-large index reads equal or more taint. It is not safe after
`Record::GoalContextClear`, which resets the merged taint and drops
the checkpoints: a sighting from before the clear, asked about at its
old position, reads the lighter taint that came after. So the rule
does not depend on which case it is. A sighting is given a word only
where its message can be placed on the loaded list; anywhere else it
is read as `Session::messages_ever_before` reads what it cannot place,
as unreadable, and its word is `unknown`.

**An argument a model wrote is not a sighting in a clean
conversation.** A model writes identifiers into arguments, and where
one came from is not in the argument (`value_match` says as much). In a
conversation that held outside content the argument is an `outside`
sighting, as the table says. In one that did not, it adds no sighting
at all: the value takes its word from where else it has been seen, in
the owner's text or in a result. A value seen nowhere but a model's
argument is `unknown`. That is rule 8 applied to identifiers: what a
model wrote is not the owner's and not a store's, whatever the
conversation held.

Two readers supply the word, and step 6 needs both. Whether a result
was marked as from outside is `Message::tool_provenance`, per result; an
entry that is absent, as on old recordings, is `unknown`. Whether the
conversation already held outside content at a message is the taint
timeline (`TaintTimeline::covering`), the reader the census uses for its
check 9.

**What `owner` and `own_store` cannot see, stated plainly.** Neither
word proves a value was not written by someone else. The owner may paste
a mail into a conversation that was clean until then, and `fs_read` may
return an attachment; `agent::owner_text` cannot tell typed from pasted,
and no mark is set in either case. These two words therefore mean "the
live harness did not treat this as outside content when it arrived", no
more. That is the same blind spot the live interlock has: the
conversation in which the paste happened was not armed by it either. So
a delivery at the Own class (§11) arms no less than the run the value
came from, and no more. What it does change is **reach**. In the run
where the owner pasted a mail, the address in it could be used by that
one conversation, with the owner there. Delivered at the Own class, the
same value travels to conversations that never read the mail,
unattended ones included, with nothing on the untrusted axis. For a
pasted mail the record's silence is not evidence that the value was the
owner's; it is nearer `unknown` under another name. That is a cost of
the Own class. The alternative was to deliver `owner` and `own_store`
identifiers unvouched until the owner has acted on them, as `outside`
ones are; the owner accepted the cost and kept the class (ruling 11).
The design does not claim to close a gap the
taint record itself has; it declines to widen it, which is why nothing
relabels downwards and why §11's vouching asks for more than the
absence of a mark.

Counts are kept in five separate columns, never one "held" number:
**offered**, **acted on**, **independently verified**, **contradicted**,
**unresolved**. Today `tool::concepts::fold` counts an offer as borne out
when the structure reappears and the run was not judged a failure, so an
ungraded imitation counts. That is replaced.

### 5.4 Episodes and outcomes

There is no single episode in the code today. A session's runs, a
distilled session episode, a refusal-to-success stretch and a native
capture are four different units, and they overlap.

Proposed: a graph episode is, to start, **one completed single-run
session**. Completed means: one closed run, full checkpoint coverage, no
active writer and no unfinished resume. Multi-run sessions and task-level spans come later, with a
boundary rule written first, in this document.

Outcomes join at their real scope, and not all join to one episode:

| Outcome | Joins by | Scope |
|---|---|---|
| The owner's act on a draft | The outbox item's session and call ids (both optional on old rows) | A call |
| A step or criterion check | The plan call and step; the criterion | A step |
| An expectation's verdict | The appraisal id | An appraisal, which may not locate one episode |
| A goal error | Mixed pointers, some to counters | A session |
| A task closure | Can name several sessions | A task |

Unknown, pending and unjudged are three states and stay apart.

### 5.5 A concept, concretely

A small graph of roles and entity types with some positions left open.

- **Canonical encoding:** versioned and ordered. Deterministic slot
  numbering, typed arguments, the constraints of §7, direction,
  multiplicity, role position, and the precedence used when more than
  one binding fits. The identity is a hash of those bytes and excludes
  label, counts and evidence. By default two slots may not bind the same
  tool or entity; a concept says so where they may.
- **A prediction, as data:** the concept version, the bindings, the
  population it applies to, the predicted event, the horizon within
  which it should occur, the rule for what counts as evidence, the rate
  it is compared against, and when it abstains.
- **A label and description**, written by a model, used only as an index
  for word search.
- **Instances and counterexamples.**
- **Optionally a program**, through the existing library loop, for read
  computations only.

## 6. Extraction

Per completed episode, with no model, by a **chronological record
walker** that keeps call ids, batches, original results, errors, rewrite
lineage and late settlement, and records what it could not read. Nested
program reads come from `tool::code::record::ProgramCall`, leaving out
the internals of trusted-output child calls as `grounding::walk` does.

It writes the observed edges of §5.2 and nothing that needs reading
prose. Entities come only from values with a deterministic identity.
Per-tool rules say which argument field is a target; a tool with no rule
yields mentions only.

## 7. Consolidation

| Step | What happens | Model? |
|---|---|---|
| 1 | Extract (§6) | No |
| 2 | Align the episode with others, including contrasts: same roles, different outcome | No |
| 3 | Abstract: replace what differs with typed slots | No |
| 4 | Write the prediction record: after mining on training outcomes, before any validation or test outcome is revealed | No |
| 5 | Test it (§8) | No |
| 6 | Label a candidate that passed | Yes, quarantined |
| 7 | Relate concepts to each other | No |
| 8 | Reinterpret older episodes, bounded | No |
| 9 | Propose explanations, each with a quote | Yes, quarantined |

**On mining (steps 2–3).** v1 said "frequent subgraph search". That is
not enough. The two arrangements written by hand today depend on things
a plain subgraph does not carry: which scalar is shared by the *most*
tools, that *exactly one* field differs, that a call is the *last* of
its kind before another, that something is *absent*. So the search is
over a pattern language.

The search is greedy and compositional (§16, Grosse and colleagues):

1. Start from the simplest pattern: no structure.
2. Apply one refinement at a time from a small set of rules: add a
   role, add a constraint, make a role optional, nest a known concept.
3. Score each result by how well it predicts held-out records.
4. Keep a refinement only if it improves the score by a declared
   margin. Otherwise stop.

Three properties make this fit here. It evaluates a small fraction of
the space, because the best simple pattern is a good guide to the best
complex one. Under thin or noisy data it falls back to a simpler pattern
or to none, which is the honest answer when the corpus is small. And a
simplicity cost per added role or constraint (§16, Lake and colleagues)
replaces any fixed list of shapes.

Candidates come from two proposers, scored the same way: the refinement
rules, and a model asked for a few candidates in the pattern language
given the current rivals and the newest evidence (§16, Piriyakulkij and
colleagues, where five model proposals did better than a symbolic search
given 500,000).

### 7.1 Four gates on a model-proposed pattern

A pattern that could hold arbitrary text would carry a model's words
into runs through a structural channel. So:

| Before it is | It must |
|---|---|
| Scored | Come from a local quarantined pass over authorised training inputs only. Authorised is about who may read a record (rule 7); a session's taint does not remove it from training (rule 11). Parse in a bounded, closed, typed grammar: no unknown operator, no free string, no executable predicate, no invented reference, no recursion. Code rebuilds the bindings and checks the evidence itself |
| Stored | Be kept as model-proposed. Every revision consulted, including rivals and counterexamples, is rechecked for currency, authority and scope, and registered for forgetting |
| Shadow-matched | Be a frozen version that passed an independent test. Matches are logged, protected and forgettable, and influence no action, question, prompt or learning |
| Delivered | Have complete coverage (every supporting record read, and the least-trusted word of every value resolved; `unknown` is a resolution, §5.3). This is a second place the gate moved: a value whose provenance cannot be read used to stop delivery and now sends an entity to the unvouched class. It does not hold for a concept's own support: a supporting record that cannot be read at all is still not coverage, and the concept is not delivered. It must also have authorised dependencies, and admission by the computed rule of §9. What a run sees is rendered by the harness from verified bindings, at the delivery class its support earns (§11). No byte chosen by the proposer is ever rendered |

The existing concept code is the model for the checks
(`memory::concept::{prepare_concept_mode, recheck_sources,
retain_concept_scoped}`, `concept_native::resolve_sources`). Bounds for
structural mining are set separately from its 2–8 sources.

### 7.2 The score

"Held-out predictive score" needs a prediction that the records can
check. The first one, chosen because every record can supply it:

> At the first settled failed batch of calls, predict whether the failed
> tool succeeds in the next batch.

A pattern's score is how much it lowers the mean squared error of that
forecast (Brier loss) below the training base rate, over the same
eligible prefixes, minus a declared cost per role, constraint and nested
concept. Where a pattern abstains, the base rate stands in. The best
refinement that clears the margin is kept; ties break deterministically.

Matching sees only the prefix up to the prediction point: every
"most", "last" and "absent" in a pattern is evaluated inside that
prefix. Several failures in one episode, episodes that end at the
failure, missing results, minimum coverage and the search's bounds were
left open here and are settled in `CONCEPT-EVAL-DESIGN.md` (§1, §4).

The language needs, at least, what the two existing extractors use.
Step 0 passes only when it reproduces both exactly:

| Operator | Used by |
|---|---|
| Value equality after normalising numbers and strings (two bytes or more) | Bracket |
| Unique maximum: the one value shared by the most distinct tools | Bracket |
| Maximum by a measure: the successful call with the most arguments | Bracket |
| Earliest / first / last qualifying occurrence, with a stated fallback | Both |
| Optional roles (a refusal and a closer may be absent) | Bracket |
| Argument maps equal except exactly one string field; at least two arguments | Linked |
| Literal co-mention: both values appear in one successful other call's result | Linked |
| Same tool / different tool | Both |
| Precedence between patterns (Bracket before Linked; one pattern per run) | Both |

`co_occurs` is measured against a stated baseline: eligible independent
episodes. Independence follows `concept_native::resolve_sources`, which
already excludes a concept's own descendants.

**On reinterpretation (step 8).** A work queue keyed by episode revision
and concept version, with a budget per run, deduplicated, and
invalidated when a dependency changes. Past evaluations stay frozen: a new concept adds findings and never rewrites
an old test result.

**Triggers** (later, replacing a fixed schedule): a repeated failed
expectation; a repeated success; the same failure across domains; a
concept gathering counterexamples; a goal change. Goal error on an
episode raises its priority for alignment.

## 8. Testing a concept

v1's test could pass without measuring anything. The contract (its
numbers, and what item 4 says is declared in advance, are in
`CONCEPT-EVAL-DESIGN.md`):

0. **Every eligible episode trains; its taint is carried, not used to
   exclude it** (rule 11, replacing "clean episodes only"). Rule 7 still
   passes every consulted source's restrictions on, counterexamples
   included: what it passes on now includes each value's least-trusted
   word (§5.3), and that decides the delivery class (§11). A concept
   with any tainted support needs the three-group floor of §11 before
   it is scored. Results are reported twice, over all episodes and over
   clean ones alone, so the effect of the relaxation stays visible.
1. **A frozen split manifest**, written before mining: train,
   validation and test; cut by time over origin groups, earliest to
   train and latest to test (`CONCEPT-CENSUS-DESIGN.md` §7.6 says why),
   and grouped so that related sessions,
   repeats of one task, and a concept's own descendants never sit on
   more than one side. Mining reads training outcomes only.
2. **Prefix only.** A concept is matched against the part of an episode
   that existed at the prediction point. Matching the finished graph,
   which already contains the predicted event, is circular.
3. **The prediction record is persisted before outcomes are revealed.**
4. **Declared in advance:** minimum support, independent held-out
   matches required, the baseline, the smallest improvement worth
   having, how uncertainty is stated, the correction for testing
   many candidates at once, and the shadow rate: what the shadow
   matches must show, over how many of them, before code admits a
   concept (§9; `CONCEPT-EVAL-DESIGN.md` §6 states it). That number stands where the
   owner's verdict would, so it is fixed before any shadow log is read.
5. **Inconclusive is a result.** No matches, uniform or missing
   outcomes, an empty comparison, or all positives from one task family:
   each is reported as inconclusive and nothing is admitted.
6. **Bind some slots, predict the rest.** Fill a few of a concept's
   slots from the start of an episode and score its predictions for the
   others. Before use this needs a stated population of candidates per
   slot, a masking rule and a metric.
7. **Same state, same slot** (deferred). Two call sequences that reach
   the same state, in the same task context, should bind to the same
   slot. Nothing in the records defines "state" in general today, so
   this waits for a domain that supplies a verified state and a rule
   for when two are equal.
8. **Learning never reads the test side.** Refining, proposing,
   weighting and pruning use training episodes only, scored on grouped
   folds inside training. Candidates, weights, learned types and
   predictions are frozen before validation. Selection happens on
   validation under a declared budget. The frozen selection is scored
   once on test. Test outcomes never update that generation; later
   learning makes a new version that needs a fresh evaluation. The
   model proposer's "newest evidence", reinterpretation and replay
   priority are held to the same wall.
9. **Prediction and benefit are two tests.** Whether a concept predicts
   is tested on held-out records. Whether *delivering* it helps is
   tested only by paired on/off trials with the same source evidence in
   both arms, the way `memory_concept_workflow::run_trial` does.

## 9. Lifecycle and who admits

| Status | Meaning | Reaches a live run? |
|---|---|---|
| Candidate | Mined; untested or inconclusive | No |
| Tested | Its prediction held on held-out records | In shadow only: looked up and logged, never shown |
| Provisional | Admitted for delivery | Yes, marked provisional |
| Held | Verified after delivery, several times, each by an origin independent of the delivery | Yes |
| Retired | Contradicted, rarely verified, split or superseded | No; remembered so it is not proposed again |

Within Candidate and Tested, rival concepts for the same situation are
kept together with **weights**, updated on training episodes by how
well each predicted them (§8 item 8), and the weakest dropped. A handful of rivals is
enough. Weights never admit anything to live runs; they rank what the
gate below is asked about.

When rivals disagree about what happens next, the most useful next step
is the one that best tells them apart: an action to try, or a question
for the owner. That is an "explore" move for the controller, and belongs
to the larger appraisal design.

The step from Tested to Provisional puts a concept in front of live
runs. `CLAUDE.md`'s rule is that a lane must not promote itself, with
one exception by the owner's written ruling. The owner's answer
on 2026-12-15 settles it: "yes" to "may a tested concept reach live runs
without you" (ruling 1, §14). The knowledge graph's ruling of the same
day, that its design needs no confirmation from the owner because a
step that waits for a verdict never happens, points the same way; it is
about that design and its text is not in this repository (§18), so
nothing here rests on it. So **admission is computed, with no owner gate**:

- **Shadow first, as a measurement and not a permission.** A tested
  concept is looked up and logged, never shown, until its shadow matches
  meet the declared gate (`CONCEPT-EVAL-DESIGN.md` §6).
- **Then code admits it** as provisional, if every source is authorised
  and its coverage complete (§7.1), and if its support meets the floor
  for concepts with tainted support (§11). Admission says the concept predicts. Whether
  delivering it helps is a separate test, the paired on/off trial of §8
  item 9, and the first delivery is that experiment (step 8).
- **Independence is by origin, decided by code.** Two runs of one task,
  a retry, or anything a concept's own delivery produced are one origin.
  A run that followed a delivered concept never corroborates it.
- **Useful use** (the concept was delivered, the run acted on it, the
  outcome was verified independently, no correction followed) keeps a
  concept alive and can move its corroboration to repeated (§5.3). It
  moves along that column only: it never changes status, and never
  counts as independent confirmation. A concept becomes held only on
  verification from an independent origin, which a run that was handed
  the concept is not.
- **A brake.** A contradiction or the owner's correction demotes at
  once. Demotion is reversible and carries a reason; nothing is deleted.
- **A list the owner can read and revoke**, which nothing waits on.

Only harness-rendered structure and typed identifiers are delivered,
each at its class (§11). A model's prose never is.

## 10. Organising structure

Earlier versions fitted each region of the graph to a list of forms
(tree, chain, ring, grid). Two of the owner's papers argue against the
list, and v4 drops it.

- **Forms emerge from a preference for few edges.** Searching all graphs
  with a cost per edge recovers rings, trees and chains without being
  told about them, and also handles domains that fit no clean form: a
  tree with links across branches, two groups joined by a few bridges
  (Lake and colleagues). Real work is more likely the second kind.
- **Types come from the data.** In that model every object attaches to
  one latent group node, and the sparse edges run between groups. Here:
  entities and roles get learned type nodes, and slots are typed by
  them. This does not break rule 6: node kinds, primitive types and
  operators stay closed. A learned type is a versioned graph object
  with a canonical definition, a membership rule and its training
  dependencies; a slot refers to its immutable hash; changed membership
  is a new version; an unknown type matches nothing.
- **The use of the structure is property induction.** If something is
  true of these entities, how likely is it true of that one? Neighbours
  in the graph share properties. This is the semantic-evidence query of
  §1, and it is testable by holding properties out.
- **Search is greedy over a grammar** (§7), scored by held-out
  prediction, and stops when a richer structure does not pay.

What a region's structure allows is read from the structure found: a
question about order is asked only where edges are directed and
acyclic. Order is not requirement: a directed fit shows what came
first, not what was needed.

A statistical test for whether a network is tree-like, flat or tightly
clustered exists (Lubold and colleagues, by curvature). It needs many
dense groups and suits a large graph of people, so it is parked for the
knowledge graph and is not part of this build.

Status: still an experiment, late in the build order. These results are
on small feature sets and vote tables. Nothing shows them on agent
traces.

## 11. Query and delivery

**Three ways in:** by structure (which concepts' slots can the tools and
entities here fill, and which is this run part-way through); by entity;
by words (labels, by keyword and embedding). Structural matching is
two-stage: a cheap filter on role shapes, then full alignment on the few
that pass.

**The existing contracts stay** behind one query interface until parity
is measured: `concept_recall`'s offer and its cue after a middle step
succeeds, `memory_search`'s goal-bound reader, and the bounded
exact-quote bundles.

**When the harness delivers.** v1 listed four moments. One does not
work as written: the before-write notice is sent after the model has
already chosen its calls, so advice there cannot change that choice
without a new step in the loop. The in-run appraiser is also
asynchronous and can skip a point. So:

| Moment | Mechanism | Status |
|---|---|---|
| After a failed result | The existing `ErrorRecall` slot and guarded dispatch, extended (below) | First experiment |
| After a middle step succeeds | The existing cue | Kept |
| A stall | `boredom.rs` thresholds | Second |
| Before a write or send | Needs a hold-and-reconsider step that does not exist | Later; a design question for the larger appraisal work |

`ErrorRecall` is given only a tool name and the error text today. The
experiment adds a matcher that sees the run's calls so far, and tracks
each delivery so it can be reconciled later
(`recording::Walk::delivery`). `mecha run` gives its single recall slot
to `goal_context` now, and its concept and error-delivery flags
conflict, so the experiment is its own arm with the same registered
tools on both sides.

Limits: one or two items; nothing twice in a run; provisional marked as
such; framed as a hypothesis that verifies nothing; the tool surface the
same in both arms of any comparison; the delivery wording registered so
it is not recaptured as the owner's speech or as independent evidence;
and the conversation's taint updated, by axis. The interlock is
symmetric (`private && untrusted`), so each axis is decided on its own
and the cost of each is stated.

**`private`.** A delivery that carries any value from an earlier
session (an argument, an entity, a quoted result) arms `private`, as
the situation brief does (`fold_situation_brief`). The cost is real at
this moment: the failures a recall follows are often of tools that
already armed `untrusted` (search, fetch, mail), and there the delivery
completes the trifecta and the interlock refuses a `Chosen` retry. That
is accepted for such a delivery, and the experiment counts interlock
refusals after a delivery in both arms so a refused retry is never read
as the concept failing. A structural delivery that names only this
run's own tools and closed-vocabulary relations between roles carries
no value from an earlier session, and the first experiment delivers
that form without arming either axis.

That is a relaxation, and it is stated as one. The tool that delivers
today, `concept_recall`, declares `private` and `untrusted`
unconditionally (`tool::concepts`, its `capabilities`); only whether a
result counts as outside content varies. And "no value" is not "no
information": which admitted concept fires is itself chosen from the
owner's recorded sessions. The channel that leaves is bounded: one
choice among the admitted set per delivery, at most two deliveries a
run, with no byte from any earlier session. Since ruling 9 the episodes
behind that choice may have held outside content, so the bound is on
size and on the floor below ("What a tainted source can still do"), not
on origin. It is accepted for the experiment
because the alternative is a delivery that removes the retry it exists
for, and it is to be looked at again when step 8 turns this paragraph
into code.

For a dispatched tool, what arms an axis is its declared `Capabilities`
and whether its result is marked as from outside, never the bytes
delivered. (A harness fold is different: `fold_situation_brief`'s fold
site arms `private` itself, so a fold is taint-neutral only where its
site chooses not to arm.) A recall after a failed call is a dispatched
tool. So step 8
cannot deliver this form through `concept_recall`, whose declaration
would arm both: it needs a tool of its own, with the narrower declaration, and a
test that a delivery through it leaves the conversation's taint as it
found it. ("Delivery classes" below says where that tool is held: not
in the registry a run's tool list is built from.)

**`untrusted`.** A structural concept's delivery does **not** arm
`untrusted`, whatever sessions it was mined from: the harness renders it
from this run's own tool names and closed-vocabulary relations, so no
outside byte is in it. Before ruling 9 that followed from admitting only
clean coverage; now it follows from what is rendered, and from the floor
below. It matters because the first moment is after a failed call:
arming `untrusted` there would have the interlock refuse the very retry
the delivery is for, in any conversation already holding private data.
The existing prose deliveries keep their own rule (`tool::concepts`:
outside content when any supporting run's was, or when a record could
not be read).

### Delivery classes (rulings 9 to 12)

What a delivery arms follows from the least-trusted word (§5.3) of what it
renders, through the one place a dispatched tool's result arms the
conversation, `jobs::arm`: `private` when the tool **declares** it, and
`untrusted` when the tool declares it **and** this result is marked as
from outside (`ToolOutput::external`). Both axes need the declaration;
the mark only decides the second. A recall after a failed call is a
dispatched tool (`ErrorRecall`'s `tool`), and a declaration is fixed
when the tool is built, so the classes cannot be a union computed
at render time. There are **two tools**:

- a **structure tool**, declaring neither axis, that can render only the
  structure class. It is the tool whose test is that a delivery leaves
  the conversation's taint as it found it;
- an **entity tool**, declaring `private` and `untrusted_input`, as
  `concept_recall` does today, that renders identifiers. It arms
  `private` on every call, whatever it renders, and arms `untrusted`
  exactly when an unvouched identifier is in the result, by marking
  that result as from outside (`ToolOutput::from_outside`). The
  declaration is what the tool can return and the mark is what this
  call did. A tool declaring `private` alone would arm nothing on the
  untrusted axis however its result was marked, and ruling 10's cost
  would silently go unpaid.

**Only the harness calls them.** A tool in the run's registry is
described to the model and callable by it, and neither existing way of
narrowing that is safe to lean on. A surface restriction is a union.
The run's denylist (`RunContext`'s `withheld`) is read where a call is
checked (`Agent::check`), where a program's reach is built
(`Agent::program_reach`) and at a few availability checks, and
`Registry::specs_for` is not one of them: a withheld tool is still
described to the model in every run, and every run's cached prefix
pays for it. The list is empty by default, so
every door that builds a run would have to remember both names; and
`withholding` assigns, so one later call clears them. A guard every
door must remember fails open.

So the delivery tools are **never put in the registry a run's tool list
is built from**. Today's `Registry` is one map with no hidden entry:
`specs_for` lists from it and arming looks capabilities up in it by
name, reading a name it does not find as both axes. One map cannot
hold a tool that is armed by its own declaration and is not described
to the model. So step 8 adds a second, harness-only map on the agent,
which `specs_for` never reads, and which dispatch and the capability
lookup consult **only for a call issued from the harness's recall
site**. A call a model sends naming either tool does not reach that
map and is an unknown tool, refused like any other.

What marks a call as issued from the recall site is an explicit
argument on `Agent::dispatch` that only the loop's recall slot sets.
It is not the call id: `agent::is_harness_call` reads a prefix a model
can imitate, and its own comment says a gate must never rest on it.
And it is not the path through `Agent::dispatch_one`, which is public,
has several callers in the command line and the server, and in persona
replay is handed a name from a recorded call. A `dispatch_one` call
naming either delivery tool is refused as an unknown tool, and step 8
tests that, so the refusal holds for a replayed call as for a model's
own.

The harness's call still goes through `Agent::dispatch`, the one path
every call takes, and not a second one beside it: the same order of
interlock, hook and approver, the same cap in `jobs::render`, the same
arming in `jobs::arm`. The declaration
arming reads is the tool's own, read from the tool in the second map,
never supplied by the caller. Two things differ. One is which map a
name is resolved in, decided by where the call was issued. The other
is the trace: both existing recall sites hand `dispatch` a trace they
then discard, and the delivery keeps that, so a harness-issued delivery
is not in the run's trace. Its record is the stemmed user message it
leaves, which `agent::is_recall_delivery` recognises once the stems
are registered (below) and which the delivery experiment of step 8
counts by stem, and the execution record's row for the call, marked
`harness` (below). Four lookups resolve a name today and all four must consult
the second map for such a call (three more read a name and need nothing:
at the top of `Agent::check`, the lookup that asks a tool to redact
its input for display falls back to the input as given, and the phase
gate passes a name it cannot find on to the resolution below it; and `RunCalls::issue` looks the
name up in the turn's sent tool list only to record a schema hash,
which a tool the model is never sent does not have): `Agent::check`,
where dispatch
resolves the name (it also applies the active surface restriction,
which a harness-issued delivery does not inherit, or a run with a
skill loaded would have its delivery refused; the run's denylist it
does keep, so a door that withholds a delivery tool by name has
switched deliveries off for that run, as a harness call honours what
the run withholds today),
`Agent::terms` (which
feeds `jobs::arm` and the wrapper decision in `jobs::render`, so a
missing entry there reads the tool as declaring both axes: that arms
`private` on a structure delivery, which must arm nothing, and changes
nothing for an own-class one, because `untrusted` and the wrapper both
also need the result marked as from outside), `Agent::call_effect` (the effect
class the recall site hands the execution record when it issues the
call; a name it cannot find is recorded `Undeclared`), and
`Agent::turn_taint`, the
forecast the interlock is gated against. The last fails the other way
from the rest: a name it cannot find contributes neither axis, so the
forecast for the other calls dispatched with it is too low. The recall
site dispatches a delivery alone, so nothing follows from that today,
but it is on the list so that a change that batches a delivery with a
turn's calls does not find it in review of the code.

The registry also has three sweeps over its one map that a tool in a
second map is invisible to: `Registry::forget_conversation_state` and
`Registry::forget_conversation`, which are how forgetting reaches a
tool's own state (rule 10), and `Registry::carried_state`, which
carries tool state across a compaction. The delivery tools hold **no
state of their own**: the per-run count is the loop's, and what they
render is read from the store at each call. That is a rule for step 8
and not an observation, with a test that neither tool keeps anything
between calls; a delivery tool that grew state would have to be wired
into all three sweeps first.

A harness-issued delivery is not in the run's trace and leaves no
call and result among the transcript's messages, but it is in the
execution record: the recall sites issue their call through
`convo.calls.issue` with `harness` set, and the row is written as a
`Record::Call` like any other. So the miner does meet the call, and
skipping the two delivery tools by name when it reads an arrangement
is the first guard and not a spare one, beside skipping a delivery's
stemmed text and leaving out every row marked `harness`. Without it,
delivery rule 3 (below) classes a tool the run's registry does not
know as `Chosen`, and every session that received a delivery would
have its arrangement cut off at the delivery.

Keeping the model out is the choice, and it is what makes the rest
small. If the model could call the structure tool it would be an
uncounted channel out of earlier sessions that arms nothing, and the
design would need a run identity for a per-run limit, delivery readers
that recognise a tool result, and a second set of resume tests. With
the harness as the only caller, the per-run limit stays the loop's own
count (`error_recalls`), a delivery is always a stemmed user message
that `agent::is_recall_delivery` recognises once the new stems are
registered, and there is one form to arm on resume. The memory
recorder's walker (`memory_session::recording::Walk::delivery`) is not
that reader: it sits behind the `memory-prototype` feature and
reconciles stemmed text against a tracked memory-tool attempt, which a
harness-issued concept delivery does not have. Step 8 counts
deliveries with a reader of its own over the registered stems. `concept_recall` stays as it is, callable by the
model, under its own declaration.

**A delivery has one class: the most restrictive of anything it
renders.** A delivery may render several identifiers, and they need
not share a class. The entity tool marks the result as from outside
when any of them is unvouched, and the stem the result is folded under
follows the same rule, because on a resume the stem is all that arms.
The order is structure, own, vouched, unvouched: vouched is above own
though the two arm alike, because a vouched value's word is `outside`,
and the experiment counts by stem.

**The harness matches first, then picks the tool.** The matcher this
section adds, which sees the run's calls so far, runs in the recall
slot before anything is dispatched. Its result says which class the
delivery would be, and the harness dispatches the tool for that class
with the matched concept as its input and folds the result under the
stem for that class. `ErrorRecall` cannot do this today: it holds one
`tool` and one `stem`, fixed when the run is configured, and its input
closure sees only the failed call's name and error text. Step 8 gives
it a per-result choice of tool and stem; `ResultRecall`'s `failed_stem`
is the precedent for a second stem.

**Arming has to survive a resume.** A harness-issued recall does not
leave its call and result in the transcript: the loop keeps the
rendered text, folded into a user message under the cue's stem. After
that the only record that the delivery armed anything is the session's
taint record, and when that is torn or predates the field,
`Taint::arm_for_content` re-derives taint from the transcript **by
stem**. `fold_situation_brief`, the precedent for the `private` axis,
arms in both places. So each of the four classes has its own stem and
`arm_for_content` knows all four: the unvouched stem arms both axes,
the vouched stem and the own stem each arm `private`, and the structure
stem arms nothing and is registered so that it is recognised and not
read as the owner's words. Own and vouched arm alike and are kept as
two stems because the delivery experiment counts by class, and the
stem is what tells the classes apart in a transcript. Without this, a rendered identifier that
outside content supplied would sit in a resumed conversation with
nothing arming the interlock.

When `[security] mark_untrusted_output` is on, `jobs::render` wraps a
result marked as from outside as third-party data. An unvouched
delivery is so marked, so the harness's own rendered identifiers are
shown to the model in that envelope. That is the correct label for the
identifier and it is the one place a harness-rendered string is
presented as outside content; it is said here so that step 8 does not
find it as a surprise. It has a measured cost elsewhere:
`MEMORY-RETENTION-DESIGN.md` §11.6 found a model setting a correct
hand-over aside and citing the outside-content wrapper around it, and
`ResultRecall`'s `own_voice` exists to drop that wrapper. It is not
dropped here, because for an unvouched identifier the label is true.
So an unvouched delivery may be discounted by the model for its
envelope, and the delivery experiment reports the unvouched arm apart
from the own and vouched arms, so that "the model discounted it" is not
read as "the concept did not help".

The **vouched** class is itself a relaxation, separate from ruling 10,
which covers only the unvouched case: it delivers a value that did
arrive in outside content without marking the result as from outside.
The live rule is that taint keys off that mark. What is offered in
exchange is the bar above. The conservative alternative was to have no
vouched class and deliver every `outside` value at the unvouched one.
The owner ruled on 2026-12-17 to keep the class for now (ruling 12),
with the widening below stated.

| Class | What is rendered | `least_trusted` | Arms |
|---|---|---|---|
| Structure | Roles and a concept's shape: this run's own tool names and closed-vocabulary relations, and nothing computed over earlier sessions (no count) | `none` | Neither axis |
| Own | A typed identifier | `owner` or `own_store` | `private` |
| Vouched | A typed identifier | `outside`, and vouched for by a structured source **the correspondent does not populate**, or by **the owner's recorded act on it** (both below). An independent origin of a different kind does not vouch for here yet | `private` |
| Unvouched | A typed identifier | `outside` or `unknown`, not vouched for | `private` and `untrusted` (ruling 10) |

The knowledge graph's confirmed tier (§18) has three conditions. Two
are used here, each read more narrowly, because this class is the only
way to a lighter delivery and each condition has to hold against the
party who wrote the value.

The remaining one, an independent origin of a different kind, is **left out
until the graph side builds it**. Read from this store alone it would
be "a sighting in a different service from a different floor group",
and floor groups cannot join one party's two channels: a correspondent
who mails and also writes on Slack, or mails and publishes a page,
reports two sources and would vouch for their own value. That is ordinary
behaviour, so the condition would fire often, and it is the condition
that would let a model type a delivered address into a send with the
interlock silent (delivery rule 2, below). Telling one party from two needs identity
resolution across channels, which is the knowledge graph's work and not
this store's. When its tier exists, this class reads it.

A structured source vouches for an identifier only when the person the identifier
belongs to did not fill it in: an address book the owner wrote, or a
directory a third party maintains, read through its own tool. **No such
store exists in this repository today.** `mail_triage::contacts` is not
one: it is built from the senders of received mail, ranked by how often
they wrote, so it is the envelope aggregated, and its display names are
the senders' own. A contacts store collected from correspondence
vouches for nothing, however it is presented. Until a store the owner
authors exists, the owner's recorded act is the only vouching there
is. The envelope of the message an identifier arrived
in is structured and does **not** vouch: every sender would then
be vouched for by the act of sending, and the class would swallow ruling
10 instead of sitting beside it. The same field reads opposite ways in
its two uses: the provider-reported sender is trusted for *merging*
floor groups, where it limits a sender's reach, and not for
*vouching for* a value, where it would extend it.

The owner's-act condition is deliberately narrower than that tier's
"the owner's own text". `agent::owner_text` cannot tell what the owner wrote from
what the owner pasted, and quoting the mail under discussion into a chat
is ordinary use, so free owner text naming an identifier would vouch
for whatever a sender put in the mail. §5.3 accepts that signal for the
`owner` word, where it only reproduces what the live harness already
believed about a value never seen as outside. Vouching is a
different act: it *lightens* a value the record knows came from outside,
and for that the absence of a mark is not enough. What vouches is an act the harness records
as the owner's and that names the identifier in a structured field: a
send the owner released to that address (the outbox's record of the
release), a recipient the owner saved (no such store exists yet; the other two acts have records today), a path the owner granted by writing it (a `[[grant]]` line or a typed `/grant`: `grant::Source::Config` or `Owner`). A grant made by a yes on a card (`Source::Approved`) does not vouch, and neither does `Unknown`: there the path string is the model's and may have been read from outside content, the yes grants the whole folder the path sits in, and `grant.rs` already names that prompt as what an injection engineers. This is
also what stops a correspondent the owner already writes to from being
treated as a stranger.

**What vouching widens.** A release in the outbox is an act over one
message: the owner approved sending this text to that address. The
vouched class reads it as a standing fact about the address, which is
then delivered to every later run, unattended ones included, in
conversations that never read the mail it came from, with `untrusted`
silent and a model free to type it into a send (delivery rule 2,
below). There is also
a circular route to it. In a conversation that holds outside content
and no private data, the interlock does not fire, so a model can stage
a send to an address it read in a fetched page; if the owner releases
that draft, the address its author supplied is vouched from then on.
The bar is then "the owner released one draft", which is a real act
and a thinner one than the word suggests. This is a cost of having the
class, it is the owner's to weigh, and the alternative is to deliver
every `outside` value unvouched until a store the owner authors exists.

Ruling 10 chose delivery over withholding for the unvouched class,
and its cost is stated: such a delivery marks its result as from outside
(`ToolOutput::from_outside`), so in a conversation that holds private
data, which the delivery itself arms, it completes the trifecta and the
interlock refuses every `Chosen` send from then on. A recall can
therefore switch the interlock on in a run that was clean until it
asked. Every entity class has a cost on the other guard too, the Own
class included: each arms `private`, so with the opt-in leak guard
`block_sends_after_private` on, any entity delivery in a conversation
that held no private data ends every send for the rest of it, blind
ones such as `web_search` included. The unvouched class has a second cost, on learning: `learning`'s clean origin
means no outside content had entered the conversation when a correction
was made, so after an unvouched delivery every later correction in
that conversation is excluded from learned rules, with no knob, and
distillation and the attempts store read the same recorded taint. For a
run that was already tainted that costs nothing; for one that was clean
until it asked, it ends rule learning for the rest of the conversation.
That is the honest reading of what was delivered, and it is why
there are two tools: a run that needs only the structure goes through
the structure tool and is never charged for an entity it was not
shown. The delivery experiment
counts interlock refusals after a delivery by class, in both arms.

Four rules hold for every class.

1. **An entity is rendered only as a typed identifier** that parses in
   the closed grammar for its kind (an address, a path within a
   workspace, a store's id). A name, a subject line or any other free
   string is never rendered, whatever its least-trusted word. This is what
   keeps "content" from meaning "prose".
2. **The harness never takes a destination from a delivery.** No
   staged or direct send is given a recipient by a concept. This binds
   the harness only. `mail_send` and `mail_reply` take `to` from the
   model, which is why they are `Egress::Chosen`, and nothing stops a
   model reading a delivered address and typing it there. What bounds
   that is what bounds any model-named destination: the interlock, and
   the owner's release where sends are staged in the outbox. After an
   unvouched delivery the interlock refuses every such send. After a
   vouched one it does not, in a conversation that held no outside
   content: there the vouched class's bar and the outbox are the
   whole bound, and that is the cost of having the class.
3. **No concept contains a tool whose recipient the model can name**
   (`Egress::Chosen`). The class is taken from the **widest declaration
   the tool can make**, not from the run it was recorded in: `shell` is
   `Chosen` unconfined and `None` confined, the surface store keeps a
   tool's name and schema and never its capabilities, and an arrangement
   mined from a confined run would otherwise be delivered into an
   unconfined one. So `shell` is always out, a sandboxed server's tools
   are classed as if unconfined, and a tool the current registry does
   not know is `Chosen`. An arrangement that ends in such a call is
   mined up to the call and no further.
4. **Matching is not delivery.** The miner and the shadow reader use
   values of every class to align episodes, inside code that renders
   nothing. Only what a run is shown is classed.

### What a tainted source can still do

Mining tainted sessions gives whoever wrote the outside content two
levers, and each has a bound.

| Lever | Bound |
|---|---|
| **Selection.** Steer a run into a sequence of calls so that the sequence is learned | A concept whose support includes any session that held outside content needs support from at least three **floor groups** (below) before it is scored, so one message or one thread cannot mint it, and one sender cannot where the record names the sender. Delivery rule 3 above keeps a send out of it. The run-time interlock is unchanged, and three offers with none borne out still retire it |
| **Planting.** Repeat a pairing ("this kind of work, that identifier") until an edge between them is learned | The floor applies to the edge itself (below), whatever class its identifier has. And an edge to an `outside` value is delivered at the unvouched class until it is vouched, and the unvouched delivery itself arms the interlock against a send. Once vouched, the bound is the bar for vouching and the owner's release in the outbox (delivery rule 2) |

**The floor is on every node and edge with tainted support, not on
concepts alone.** A concept is structure and an entity is content
(§5.2), so an edge that carries an identifier (`targets` and
`mentions`, which join a call to one, and `co_occurs`, which joins two,
among others) is not a concept's support, and `co_occurs`'s
own gate is a frequency within the data and no test of origins. Left
unfloored, one correspondent on one thread could repeat a pairing until
it was learned, and where the identifier is one the owner has already
vouched, the pairing would be delivered with the `untrusted` axis
silent: vouching bounds which identifier, not what it is paired
with. So an edge whose support includes any session that held outside
content is not delivered until three floor groups support it.

**Where the floor sits.** For a concept, before it is scored (§8 item
0), and admission checks it again (§9). The three groups are counted
over all of the concept's support, not within the training split
alone. For an entity edge, which is
not scored, before it is delivered. An entity node has no gate of its
own because it is never delivered alone: the entity tool renders an
identifier only by way of an edge that reached it, so the edge's floor
is the node's.

**Floor groups** are the census contract's origin groups (its §5), made
coarser in two ways, because those groups were defined to count support
and are an upper bound on independence, and a bound that carries a
security argument must err the other way.

- **Groups that share a source of outside content are one.** The
  source is read from a field the sender does not write, and never
  parsed from a result's own bytes, where one sender could name a new
  source in every message. Two sources qualify today. The first is a
  field a transport writes, and it is not in the session file: the front door's `frontdoor::Record::reply_to`,
  the address the box proved a stranger controls, written by the drain
  and joined to a session by `Record::triage_session`. Two groups that
  share one are merged for the floor. The Slack transport keeps no
  sender durably (its attach record has channel, thread and session;
  the one sender it holds lasts only while the connector runs), so a
  Slack session has no recorded source and falls under the
  once-per-tool rule below until a transport writes one.
- **A fetched host is the second, and only when nothing outside
  chose it.** The host a fetch requested is in the call's input, which a
  model wrote, and §5.3 already says what that is worth: in a
  conversation that held outside content at that message, an argument
  is `outside`. A page that asks for a different host in each of three
  sessions would otherwise name three sources by typing three strings.
  So the requested host is a source only for a fetch made while the
  conversation held no outside content (the taint timeline answers
  that); any other fetch has no recorded source and falls under the
  once-per-tool rule below. A host named in a page or a redirect's
  target is never one.
- **Mail has no such field today.** `ToolOutput` carries no structured
  sender, and the mail tools render the envelope's `From:` into the
  same text as the body, so reading it from a session is parsing bytes
  a body can imitate. Step 6 therefore adds a recorded source to a
  result, filled by the tool from the provider's envelope and kept
  beside `Message::tool_provenance`, and the floor reads only that.
- **Outside content with no recorded source counts once per tool.**
  Every session whose outside content came through one tool and has no
  recorded source is, for the floor, a single group with every other
  such session of that tool. That covers every mail session recorded
  before the field exists, search results, and documents. It is coarse
  on purpose: where the record cannot say who wrote something, the
  floor assumes one party wrote all of it.
- **Sessions with no origin key count once between them.** A
  harness-composed opening with no goal reference, thread or hand-over
  stands alone as its own origin group. For the floor, all such sessions
  of one kind are a single group.

All of these merge too much on purpose: two unrelated senders at one
large mail host become one source. What none of them can do is join
sources the record names separately: a sender who writes from three
addresses at three hosts still makes three groups. The same limit is
reached more cheaply through tools: one party who reaches the mailbox,
Slack and one fetched page clears three floor groups with no recorded
source involved at all, since unsourced content counts once per tool.
Version 2 of the census reads its floor-group count against that. That limit is real
and is stated rather than closed; step 6 reports, beside each admitted
concept, how many floor groups it had and how many sources those groups
named.

The number three is the author's proposal, not a measurement. The
first run of the census's version 2 is the occasion to revisit it:
that run reports floor groups beside origin groups, and the number is
restated with the contract's floors before it, and frozen with them. A
scheduled trigger's runs stay one origin group however many days they
span: counting each day's run as independent would let one sender who
writes daily stand in for several origins, which is the lever the floor
exists to bound.

What this accepts, plainly: a structural concept delivered at the
structure class may have been mined entirely from sessions that held
outside content, and it arms nothing. The argument that this is safe is
not that nobody wrote what it renders: a server chooses its tools'
names, and `Taint::arm_for_content` arms `untrusted` for the
diagnostician's digests on exactly that ground. It is narrower. The
names rendered are tool names **this turn's prompt already
describes**, so rendering them adds no byte the run did not have. That
is a test on the tool list the turn is sent (`Registry::specs_for`,
which leaves out write tools in the planning phase and anything outside
an active skill's surface), not on the registry, which holds more. A
concept naming a tool this turn's prompt does not describe is not
delivered on that turn;
the relations are from a closed list; and which arrangement gets
chosen is bounded by the floor. It is an argument and not a
measurement; step 8 measures it.

## 12. How the rest of the harness uses it

| System | Use |
|---|---|
| **Appraisal** | An expectation can cite the concept it came from, so a failed expectation is a counterexample |
| **Verification** | Its results are outcomes. The per-call execution record serves both |
| **Replay** | Goal error raises an episode's priority for alignment |
| **Programs** | The library takes programs a run actually wrote. A recorded program that implements an admitted read computation may enter `library_consolidate::round` for replay-checked refactoring. A concept is not compiled into a program, and a write or send procedure cannot enter at all |
| **Skills** | A procedure with a write, a send, or a decision the record does not settle becomes a draft for the owner's review, under the restrictions for agent-made skills |
| **Reappraisal** | Runs on a charter change today; step 8 adds a concept change |
| **Knowledge graph** | Its entities are pointed at by id plus the one stable identifier of §5.1. That identifier is the only graph content stored here, and forgetting covers it (step 4) |

## 13. Build order

| Step | Build | Passes when |
|---|---|---|
| 0 | Authored fixture traces, positive and negative, for both existing arrangements and a few new ones. The canonical encoding (§5.5) and pattern language (§7) | The language reproduces both existing extractors exactly: the same answer on every fixture |
| 1 | The per-call execution record (§4) | New runs record effect, disposition and digests; compatibility tests pass for every existing reader |
| 2 | Freeze, in writing: which sessions are eligible, how they are grouped, and what the census measures: `CONCEPT-CENSUS-DESIGN.md` | Done before any record is read |
| 3 | The walker and a **census** (`CONCEPT-CENSUS-DESIGN.md`; its arrangement counts use step 0's extractor): counts only, read-only, bounded, over completed sessions the existing readers already admit (`runlog::Scan::admits` and the narrower transcript rules), no session with an active writer, with the owner's go-ahead | A report: eligible sessions, repeated arrangements across services, usable outcomes, clean support, eligible prediction points, independent held-out matches |
| 4 | Forgetting: suppression, dependency registration and deletion tests | See below. Covers nodes, manifest rows, indexes, queued work, weights, learned types, prediction records, shadow logs and the stable identifiers kept for graph entities (§5.1). Built before anything that names a session is written |
| 5 | The evaluation contract (§8, declared in `CONCEPT-EVAL-DESIGN.md`), the split manifest, then projection into the memory store | Frozen before any mining. The manifest names session identifiers, so it is protected and forgettable from its first write |
| 6 | The miner over the pattern language. It is the first step that reads tainted sessions to learn from them, so `CLAUDE.md`'s "provenance gates learning" paragraph gains its named exception in the same change as the miner's code (rulings 9 and 10: concepts, entities and edges, with least-trusted words and the three-group floor; `learning` unchanged), with tests that a value's least-trusted word is never less restrictive than any sighting of it supports, that an unreadable one is `unknown`, that a later `own_store` sighting never lightens an `outside` value, that one sender on three threads is one floor group, that one sender whose messages name three different senders in their bodies is still one, that mail sessions with no recorded source are one floor group between them, that a value appearing only in owner text after outside content entered the conversation is `outside`, that a value whose only sighting is in a message a compaction dropped, or one from before a goal-context clear, is `unknown`, that a value rendered by a vouched delivery and echoed in the stemmed user message it leaves keeps its `outside` word and that message is not read as an `owner` sighting, that a value whose only sighting is in a `concept_recall`, `span_recall` or `episode_recall` result is `unknown` and not `own_store`, that the skipped names are `tool::episodes::MEMORY_TOOLS` and the two delivery tools and nothing else, that a value seen only in a model's argument in a clean conversation is `unknown` and one also seen in the owner's text there is `owner`, that three sessions fetching three hosts after reading outside content are one floor group, that a value at corroboration `confirmed` with no structured source and no recorded owner act is delivered unvouched, that `unknown` beats `outside` when a value has both, and that forgetting the session holding a value's only `outside` sighting leaves its word unchanged | On fixtures it finds the authored patterns and none of the negatives. On real records: at least one concept passes held-out prediction at the declared effect size, or the result is reported inconclusive against step 3's counts |
| 7 | A shadow reader: lookups logged, nothing shown. Only for concepts that passed step 6 | Shadow matches meet the gate `CONCEPT-EVAL-DESIGN.md` §6 declares |
| 8 | The admission rule of §9 (shadow rate met, complete coverage, the floor of §11), the brake and the list the owner can read and revoke; then the first delivery experiment, after a failed result. This is the step where a lane admits itself, so `CLAUDE.md`'s "a lane must not promote itself" gains its second written exception here, and `docs/TRIFECTA.md` gains a row for each delivery class with its cost (§11), both in the same change, saying what makes it one: ruling 1, a measured gate (held-out prediction, then shadow at the declared rate) and a reversible demotion | Paired on/off, with lookalike tasks where the concept should not fire. Named tests on the two delivery tools: a structure delivery leaves `Conversation::taint` as it found it; neither delivery tool appears in the tool list sent to the model from any door that builds a run (`run`, `chat`, the TUI, `serve`, batch, eval, triggers, the front door, persona chat, the Slack transport, a subagent), and a model's call naming one is refused as an unknown tool, as is a call through `Agent::dispatch_one` naming one; a run whose denylist names a delivery tool receives no delivery; a structure delivery naming a tool the turn's sent tool list leaves out (a write tool in the planning phase, a tool outside an active skill's surface) is not delivered on that turn; a structure delivery dispatched from the harness's slot arms nothing, checked to fail if its declaration is not what arming reads, and `Agent::terms` resolves a delivery name in the second map, checked to fail when it does not; a delivery rendering an own and an unvouched identifier is folded under the unvouched stem, and one rendering an own and a vouched identifier under the vouched stem; a conversation resumed with an unvouched entity delivery in it and no readable taint record comes back armed on both axes, and with a vouched or an own one on `private` alone; an entity edge with tainted support from one floor group is not delivered; an entity delivery at the unvouched class leaves `untrusted` armed, and at the vouched class leaves that axis as it found it, with the first of that pair checked to fail when the tool's `untrusted_input` declaration is removed, so the second is not passing for the wrong reason |
| 9 | Labels, word search, the single query interface | Parity with the tools it wraps |
| 10 | Proposed edges; reinterpretation; organising structure (§10) | Each its own measure |

Steps 0 and 2 touch no records. Steps 3 and 5 read the owner's sessions,
so they are not free of risk as v1 claimed: they copy no content. Step
3 writes counts only and names no session, which is why it may run
before step 4; step 5 writes identifiers, and so comes after it. Reading the owner's sessions is its
own consent, separate from rule 5, which is about admission. That
consent is given for the census: ruling 2 names it. For step 5's
manifest it is the author's reading and not a ruling: ruling 5 ("fine
to use existing data") answered which unit is an episode, and the
manifest goes one step past a count by writing session identifiers,
protected and forgettable from its first write. The owner has been told
of this reading in the pull request; step 5 proceeds on it unless they
say otherwise, and no step stops to ask.

**Forgetting comes before the first write (step 4).** In order: extend
the store's identity check (`sql::check_identity`) for the new record
kinds; register every dependency so a purge finds it (`purge_seeded`);
and suppress a session's source *before* purging, as
`SessionMemory::forget_session_then` does. `Memory::forget_session` on
its own suppresses only sources it already found, so a projection made
later could come back. Projections are validated against a schema, name
their revision dependencies, and are invalidated when one changes.

**The corpus may be too small.** The handoff notes recorded eight placed
in-run records from four sessions on 12-13, two of those sessions real, and the
fixtures cover three service pairs for one arrangement and two for the
other. That shows the fixtures exist, not that real work repeats. Step 3
answers it, and a thin answer changes the plan: more recording first,
and mining later.

## 14. Rulings (owner, 2026-12-15 to 2026-12-17)

| # | Question | Ruling |
|---|---|---|
| 1 | May a tested concept reach live runs without the owner? | **Yes.** Read together with the graph-side ruling of the same day ("the design needs no confirmation from the owner"): admission is computed by code, shadow is a measurement stage, and nothing waits on a verdict (§9). The owner can still read and revoke |
| 2 | Go-ahead for the census (step 3): a read-only count over recorded sessions | **Yes** |
| 3 | Build the per-call execution record now, shared with the Autopilot verifier | **Yes** |
| 4 | One extraction contract with the knowledge-graph refactor | **Coordinate; it need not be identical.** The core concept extraction is expected to be the same; mecha-graph may do more. Coordinated 12-15 (§18) |
| 5 | The first episode boundary: one completed single-run session | **Fine to use existing data.** (The question was only which unit counts as one episode to start with; the simplest unit is used and widened later) |
| 6 | Does analogy span the owner's world or stay with how work goes | **Work first, and see how it goes** |
| 7 | Organising structure (§10) | **Keep as a late experiment** |
| 8 | Existing prose concepts stay provisional beside the structural ones | **Agreed** |

Rulings of 2026-12-16, after the first census run:

| # | Question | Ruling |
|---|---|---|
| 9 | May the miner learn from sessions that held outside content? | **Yes: "we need to relax the security for the miner."** Not tool use alone: every node kind. Read as rule 11: mine the session, tag each value with the least trusted place it has been seen, and gate at delivery |
| 10 | An entity that outside content named and nothing has confirmed: withhold it, or deliver it and arm the `untrusted` axis? | **Deliver and arm the untrusted axis** |

Rulings of 2026-12-17, on the two classes that deliver an identifier
without arming the untrusted axis:

| # | Question | Ruling |
|---|---|---|
| 11 | Identifiers the owner typed or the owner's stores returned (the Own class) are delivered arming `private` alone, though a pasted address then travels to every later run. Keep that? | **"That's fine."** The Own class stands as §11 has it |
| 12 | Outside identifiers the owner has acted on once (the vouched class) are delivered arming `private` alone, though one released draft vouches for its address from then on. Keep the class? | **"Let's keep it for now."** The class stands; "for now" is read as open to revisiting, and the first occasion is a store of recipients the owner authors |

Ruling of 2026-12-17, on the sessions the census excludes:

| # | Question | Ruling |
|---|---|---|
| 13 | Most excluded sessions are old: those with no recorded kind all predate the field, and most of them recorded no outcome. Change the eligibility rules to recover them? | **No. "Let's exclude the older sessions with no outcomes. We will soon have lots of data when we start using the new features."** The eligibility checks stay as they are, no kind is inferred for an old session, and the census is run again once newer sessions have accumulated |

The rest of how ruling 9 is carried out (the least-trusted words, the
four delivery rules and the three-group floor) is the author's design.
The number three and a trigger's runs counting as one origin are
proposals the owner has not ruled on.

## 15. Evidence

| Claim | Source | How it was read |
|---|---|---|
| The memory store's seven record kinds; host episodes, patterns and offers written there | `memory::model::Record`, `memory_session.rs` | Codex; checked by me |
| The second pass's specifics: where the execution record is written, the extractors' selection rules, `ErrorRecall`'s input, the forgetting sequence | Named symbols | Codex; not rechecked by me |
| Effect class is computed at run time and not recorded per call | `tool::effect`, `agent::ToolCallTrace` | Codex; checked by me |
| Results are capped before recording | `tool::cap_result` | Codex; checked by me |
| An ungraded run counts toward "borne out" | `tool::concepts` (`judged`) | Codex; I confirmed the field, not the whole fold |
| How `bracket` and `linked` select; episode units; outcome joins; the before-write timing; the program library's contract | Named symbols | Codex; not rechecked by me |
| Corpus figures from the handoff notes | `docs/HANDOFF.md` | Codex; not rechecked by me |
| Linking calls by a uniquely traced argument: 0.93 precision, 0.94 recall | Published | Abstract only |
| Self-written skills about 1 point below none; curated about 16 above | Published | Agent read |
| Programs kept only if a re-run passed: 32.7 → 40.4 | Published | Agent read |
| Strict admission beats later clean-up by 15–26 points; selection collapses near two hundred items | Published | Agent read |
| Knowledge-graph accept rates by class | mecha-graph at `86b274a` | Agent survey |
| Verbatim quotes on about 98% of claims, full support on about 37% (§5.2) | The mecha-graph session's research, as it reported it | Not read by me; not in this repository |
| Structural-form learning | Kemp and Tenenbaum | From memory of the paper; described in two of the §16 papers |

No measurement here comes from this machine's concept data. Step 3
produces the first.

## 16. Five papers the owner sent (2026-12-15)

Lenses, not specifications. What each is, how much I read, and what it
changed here.

| Paper | Read | The idea | Changed |
|---|---|---|---|
| Piriyakulkij, Acquaviva, Langenfeld, Tenenbaum, Ellis. *Induction and inquiry via probabilistic reasoning over language and code.* arXiv 2609.01815 | All | A hypothesis is a short description plus runnable code. A model proposes a few; code execution scores them; the set is revised as each example arrives. The next experiment or question is the one that best separates the rivals | Rule 4; rival weights (§9); the model as a second proposer (§7); the separating step, passed to the controller design |
| Whittington and colleagues. *The Tolman-Eichenbaum Machine.* Cell 2020 | Main text; not the methods | Structure is kept apart from content and a memory is their binding. Structure is learned slowly across environments, bindings fast within one. Knowing the structure, one visit to a node gives its relations to the rest | Structure and content split (§5.2); role includes task position (§5.1); two new tests (§8) |
| Lake, Lawrence, Tenenbaum. *The emergence of organizing structure in conceptual representation.* Cognitive Science 2018 | 14 of 24 pages | Do not choose among fixed forms. Search all graphs with a cost per edge; forms emerge, and domains that fit no form are handled. Objects attach to latent group nodes | §10 rewritten; learned type nodes; simplicity cost (§7) |
| Grosse, Salakhutdinov, Freeman, Tenenbaum. *Exploiting compositionality to explore a large space of model structures.* arXiv 1210.4856 | All | A small grammar of structures. Start with none, apply one rule at a time, score by held-out prediction, keep going only while it pays. Greedy search finds the right structure and backs off to simpler ones under noise | The miner's search (§7) |
| Lubold, Chandrasekhar, McCormick. *Identifying the latent space geometry of network models through analysis of curvature.* JRSS-B 2023 | 12 of 53 pages | A hypothesis test for whether a network sits in flat, spherical or tree-like space, from distances between dense groups | Parked for the knowledge graph (§10) |

Limits shared by all five: small, clean or synthetic data; several aim
at fitting human behaviour, not at making an agent better. None was run
on agent traces. They shape what to try; the build order's measurements
decide.

## 17. What step 0 was built to, and the contract for step 1

From Codex's third pass. The two steps are independent, and step 1's
acceptance is recording fidelity, not anything about concepts. Step 0
is built (`tool::pattern`); its part below is kept as the record of
what it was built to.

### Step 0: fixtures and the pattern language

A new core module, registered in `tool/mod.rs`. The existing extractors
in `tool/concepts.rs` (`calls`, `values`, `bracket`, `linked`,
`extract`) stay as they are and serve as the oracle for differential
tests: the new matcher must return the same complete `Pattern`,
including `read`, `refused_with` and `external`, on every fixture.

What must be written down, not invented:

- **Input rules.** Result order kept; shape eligibility; pairing of
  pending ids; harness refusals filtered as `tool::episodes::
  refused_by_harness` does. Every number qualifies, single digits
  included; a string needs two bytes or more.
- **Bracket, exactly.** The unique value shared by the most tools, at
  least two. In that thread, the successful call with the most actual
  arguments. Prefer the earliest equally wide error before that tool's
  first success; otherwise require one distinct widest successful tool.
  Then its first success, the last successful other tool before it, and
  optionally the last success after it by a third tool.
- **Linked, exactly.** Two successes of one tool whose argument maps are
  equal but for one string field, both strings two bytes or more. A
  different successful tool whose result literally mentions both, before
  the second success, and possibly between the two. Choose the earliest
  second, then the first, then the source.
- **Encoding.** The grammar, its serialisation, the slot-numbering
  algorithm, aliases, optional roles, binding precedence, limits.
  Bracket takes precedence over Linked.
- **Fixtures.** The extra arrangements and the negatives, by name.

### Step 1: the per-call execution record

| Where | What the contract must say |
|---|---|
| `agent.rs`: `Conversation`, `run_loop`, `run_tools`, `dispatch_one`, `dispatch`, `check`, `execute` | An occurrence identity is allocated before every early return. Run numbering; calls the harness itself makes; rollback; incomplete runs. Completion stamped inside each call before the batch joins |
| `tool/effect.rs::class_of`, `ToolOutput`, `mcp.rs` | Actual routing; the raw input versus the staged one; how schema and digests are encoded; refusal and not-dispatched. `ToolFailureKind` has one variant today (`Transport`), so "execution uncertain" is defined separately. Typed mutation receipts that only trusted code can issue |
| Code-mode host calls (`serve_host_calls`, `gate`, `ProgramCall`), `subagent.rs` | The parent's occurrence identity and nested ordinals; the existing exclusions kept; refused host calls recorded too |
| `jobs.rs`, `serve/late.rs` | Digest the final raw output before it is rendered. Pending, completed inline, never started, cancelled and orphaned are distinct. Identity carried through late settlement, which matches by provider id today |
| `session.rs` (`Record`, the run writer, `Session::parse`), the native session writer | A bounded, versioned record; append order; written exactly once; what a partial write leaves; retention. Taint checkpoints unchanged |
| The readers: `memory_session/{recording,chat_recording}`, the experience bridge, `runlog`, `tool::spans::held_outside_content` | Each handles the new record explicitly. Tests: strict round-trips, old transcripts, compaction, resume, duplicate ids, concurrent completion, late results, and unchanged capture authorisation |

## 18. Alignment with the knowledge graph (2026-12-15)

From the mecha-graph session, with the ruled text read by me in
`docs/SYSTEM-FUNCTION-DESIGN.md` §5.1 ("Trust without review", commit
`825fa8b5c`, a local branch, not pushed). Its other statements about the
graph's code are its own and not rechecked by me.

| Point | Graph side | Here |
|---|---|---|
| Owner review | Removed. Every confirm surface was tried and none was used. No step waits on a verdict | Adopted (§9, rule 5) |
| Tiers | Unverified, repeated (same kind of source, separate occasion, diminishing returns), confirmed (an independent origin of a different kind, a structured source, or the owner's own text) | Adopted as the corroboration column, beside the channel column (§5.3) |
| Quotes | Necessary, not sufficient. Code checks the quote, that the entity is named near it, and that the origin is independent; a small checker scores support; the model answers blind | Adopted for proposed edges (§5.2) |
| What the extractor is shown | Confirmed facts only. Showing unverified ones makes them confirm themselves | Adopted: a proposer sees held concepts and training evidence, never unverified rivals' claims as fact |
| Independence | By origin, decided by code. Anything the assistant or the graph wrote never corroborates | Adopted (§9) |
| Useful use | Resets expiry; can reach repeated, never confirmed | Adopted (§9) |
| Disputes | A lower tier can dispute a higher one and never close it. Demotion is reversible with a reason | Adopted (§9) |
| Closed vocabularies, evidence pointers, deterministic identity, rejection memory | Agreed. Closing the predicate set at extraction is planned, not built | Same rules |
| Referencing a graph entity | Node ids are UUIDs and do **not** survive a merge today (the duplicate is deleted, no redirect). A redirect is implied by the ruled design and not built | Store the id plus one stable identifier and re-resolve (§5.1). The graph session will say when merged ids keep resolving |
| Role vocabulary | `node_slot` is a completeness table for an entity's slots ("a person has an employer"), not roles in an event. The graph has no closed role vocabulary | Earlier drafts proposed starting roles from it. Dropped: the role list is this design's own, from the pattern language |

Built on the graph side as of `86b274a`: deletions and a nightly fix
only. None of the rulings above is built there yet; a read-only evidence
report is in progress.

