# Pictures that learn from the owner

**Status: proposal, 2026-12-10; rulings through 2026-12-11. Step 1
(signals) is built, behind `[features] image_learning`, off by default:
the store, and the web cards that write it. Of step 2, Redraw asks its
reason and records it; the reason does not change the redraw, and for
`extra_person` the 12-12 measurement found it need not where the scene is
on record with its setting in words, as every marked one was (§9).
Nothing reads a verdict back into a picture yet.** The owner ruled IL1–IL8,
IL10 and IL11 on 2026-12-10, and IL9 in two parts (on demand, 2026-12-10;
the model, EmbeddingGemma 2, 2026-12-11). IL12–IL14 are open, and IL15
was ruled and built on 2026-12-12 (§10). Step 3 (judge calibration) is
built and its first read is in §9; it gates nothing, and IL16, the bar a
judge must clear, is open.

This document designs how mecha's pictures get better from use. Today they
get better only when the owner notices a failure, a session studies it,
proposes a change and measures it, and the owner rules. That loop works: the
doubling study, the identity-drift study and the scene measurements all came
out of it. But it runs only when someone starts it, and what it learns lands
in code and notes, never in the system. The aim is for the system to run the
middle of that loop itself, every night, and leave the owner the step that
was always theirs: choosing. The owner then chooses in two seconds, between
two pictures, instead of in a study session.

It covers pictures only. Persona text turns, clips and settings tuning are
left for later (§11).

## 1. What already exists

More of this is built than it looks. The new parts are the owner's verdicts
and the loop that reads them; the judges, stores and records are mostly here.

| Exists | Where | What this design uses it for |
|---|---|---|
| A scene record per picture, keyed by the picture's sha256 | `scene.rs`, `scene/index/` (global and per persona) | The thing a verdict is joined to: what the picture was meant to show, with origin per field |
| A manifest per render: route, seed, sampling, steps, LoRAs, `people_check`, `roles`, `reader` | `imagegen.rs`, beside each PNG | How the picture was made |
| The compiled prompt per render, for the owner | `ToolCtx::prompt_log`, `<chat>.prompts.log` (the owner's ruling, 2026-10-08: "save them for now so we can learn to improve prompts") | Comparing liked and disliked compiled prompts (§6.3) |
| Regenerate's versions on one card, ‹k/n› | the persona and chat pages | Within-scene comparisons with the content held constant (§4.2) |
| Versioned judges over a render: people, one yes/no per scene clause, identity by `face_id`, attribute bleed | `picture_judges` (was `persona::replay_judge`) | Automatic scoring of a render; calibrated against the owner's verdicts first (§6.1) |
| A post-render count that redraws a picture with too many people | `imagegen.rs`, `PEOPLE_REDRAWS` (#874) | The precedent for a bounded automatic check that redraws before the owner sees anything |
| Typed library references (kinds `Face`, `FullBody`, `Detail`, `View`), each recording who attached it | `imagelib::Reference`, `RefKind`, `Reference::origin` | The base of the reference bank (§6.2) |
| Content-addressed picture blobs | `imagelib/blobs/` | Where a promoted bank candidate is copied, through the library's own path. Never where a verdicted picture is pinned: that is `imagelearn/blobs/` (§5) |
| Verdicts read off the owner's own acts, never asked for | `attempts.rs` | The rule §4 follows |
| Learned rules with provenance, scope, a measurement gate and retirement | `learning.rs`, `situation.rs` | Where lessons from fixes go (§6.3) |
| A candidate change with a falsifiable prediction, and its gate | `candidate.rs`, `diagnose.rs` | Compiler and planner changes the loop proposes (§6.3) |
| Designed comparisons: a manifest written before the run, arms, seeds | `experiment.rs` | The discipline of the nightly loop (§7) |
| Forgetting a chat reaches every store that names it | `forget::forget` | Verdicts and bank entries must be reachable from it (§5) |

**Settings barely vary, so tuning them is not a first target.** Over the 546
real-use manifests from 2026-10-14 to 2026-12-09, every picture used one
model, steps were 30 or 40, LoRAs numbered 6 or 7, and there were four
sampling combinations, each switched in config rather than chosen per
picture. A link between settings and quality in that record would be a link
with whatever else changed at the same time. What does vary per picture is
the scene (what the model asked for), the route (new 176, restaged 221,
edited 45, retouched 45, redrawn 30, placed 18, reshot 11) and the
references. Those are where learning can act.

**The real-use record is small, and nothing is deleting it.** The scene
indexes hold 751 real-use pictures: 716 under personas and 35 in chats. 549
PNGs and 546 manifests sit in the real-use work directories. A further
7,133 index entries are research renders under `~/.mecha/research/`. Work
retention keeps conversations forever by default (`[work]
retain_conversations`). §5 still pins a liked picture's bytes, because
retention is a setting the owner can change.

## 2. What a bad picture comes from

A picture is compiled, not prompted. The scene record is the source, and the
image model's prompt is compiled from it every time (`scene.rs`). The model
names who is in the picture, what they wear and what they are doing;
`imagelib` writes how they look, from the portrait plus the description
pasted beside it. So a bad picture has one of five causes, and each is fixed
in a different place over a different reach:

| Failure | Layer | Reach of a fix |
|---|---|---|
| Not what the owner asked; wrong act or continuity | The scene the model wrote, and the route the planner chose | This chat now; scene-writing in general later |
| Does not look like the character; drift | The library entry: portrait, description, references; edit chains | **The character, in every chat and persona it appears in** |
| An extra person, a body that is wrong, artifacts | The image model and the compile | Every picture |
| Light, style or framing the owner does not like | References, style entries, LoRAs | The owner's taste, with a per-persona offset if the data supports one |
| Several drawn and the worse one shown | Which candidate is shown | Every picture |

The second row decides where most of the learning lives. One home per
attribute puts looks in the library and personality in the persona
(`PERSONA-LIFE-DESIGN.md` §6.5). Feedback about a
face therefore belongs to the **library character**. Kept per chat, it would
have to be learned again in every chat the character appears in.

## 3. Principles

- **The owner's verdict is read off what the owner does.** Taps are
  optional, and a reason is a second optional tap. Asked for a reason every
  time, the owner stops giving any (`attempts.rs`). **The one deliberate
  ask is the morning contact sheet (§7):** a batched page the owner opens
  when they choose, never a prompt in the middle of a chat. The reason
  chips are not an ask: they appear only on the owner's own tap (👎 or
  Redraw) and are skippable. Choosing which pictures go on the sheet is the
  only use of "least sure" (§6.1).
- **No verdict is no verdict.** An unrated picture is not a neutral one. A
  rate over no verdicts is `None`.
- **The reason picks the reach.** The reason chip sends a verdict to the
  layer in §2 that caused it.
- **Learn per chat fast, and per character or globally only when the
  pattern repeats.** A fix is promoted from chat to character to global
  when it holds across contexts. Statistically this is partial pooling: a
  character with three verdicts borrows from the global estimate until it
  has its own.
- **Comparisons beat ratings.** Two versions of one scene, with one picked,
  hold content constant. A thumbs-up on its own does not.
- **No lane promotes itself.** The system proposes; the owner, or a
  measurement gate the owner ruled for, accepts. Every acceptance can be
  reverted.
- **Diversity is protected.** Optimizing toward 👍 converges on the few
  things that reliably got one. Persona repetition has happened before
  (#517–#567). Learning leans on 👎 (what to avoid) more than 👍 (what to
  copy), and every consumer keeps exploring (§8).

## 4. Signals

### 4.1 Explicit

- **👍 / 👎 on a picture card**, in the web app first (the owner uses web
  first), on persona and chat pictures.
- **A reason after 👎**, one tap from a closed set, skippable:

  | Chip | Layer (§2) |
  |---|---|
  | `not_asked`: not what I asked | scene, route |
  | `not_them`: doesn't look like them | library character |
  | `extra_person`: someone doubled or extra | compile, image model |
  | `body`: anatomy, hands, artifacts | image model |
  | `clothes`: wrong clothes | scene, library outfit |
  | `look`: light, style, framing | taste |
  | `another`: nothing wrong, show me another | none: not a 👎 |

  `another` exists because a redraw is not always a complaint (IL10): a
  Redraw with no fault in it records that, not a verdict against the
  picture. It is offered on Redraw only. After a 👎, which is already a
  verdict, the chips are the six fault reasons. The set is closed so that a verdict is the owner's act and
  nothing else.
  A free-text reason would be the owner's words, which is clean but makes
  every consumer parse prose; it is left out of v1.
- **A tap can be taken back.** The same thumb pressed again records a
  take-back, and the last tap on a picture is the one that stands. The file
  is append-only, so a 👍 pressed by mistake is answered by a later line,
  never by editing the first; a 👎 and the reason given after it are two
  lines, and the later one stands. A take-back is not a verdict and keeps
  no picture: the one its tap pinned is released, unless another line
  (a download, a pick, a tap in another chat) still needs it. (Added while building step 1: the design had no way from a
  mis-tap back to no verdict.)

### 4.2 Implicit

| Act | Reads as | Notes |
|---|---|---|
| Redraw (replaces Regenerate, IL10) | The version showing lost to the next, unless the reason was `another` | Only against the versions the owner was shown, never a render the harness redrew before the owner saw it (`PEOPLE_REDRAWS`). With image learning off the button is still Regenerate and records nothing: with no chips, a redraw cannot be told from "show me another". The card reports a Redraw only once the chat has taken the redraw's turn |
| Continue or Edit built on a version | That version was good enough to build on | Edit also says something in it was wrong, and its words say what |
| Download | Strong positive | |
| Save to library | Strong positive, and a bank candidate (§6.2) | |
| Version picked on a ‹k/n› card | That version over the siblings the owner saw | The page records which versions were shown; one never shown is not a loser. In step 1 the pick is the version the owner builds on: a Continue or an Edit on one version of a card that showed them others. A 👍 or a download is not a pick, since each can be given to several versions |
| Nothing | No verdict | Never counted |

## 5. Storage

Five kinds of data. Two get a new home under `~/.mecha/imagelearn/`; three go in stores that exist.

| Data | Shape | Format | Where |
|---|---|---|---|
| **Events**: taps, reasons, implicit acts, version picks, contact-sheet picks; and the pinned bytes of liked pictures | Append-only; joined later by picture sha | JSONL; pinned bytes content-addressed | New: `~/.mecha/imagelearn/events.jsonl` and `~/.mecha/imagelearn/blobs/` |
| **Derived state**: taste model, embedding cache, per-character and per-route statistics | Rebuildable from events and pictures; never the source of truth | SQLite for caches; model files in a versioned directory behind a `current` link, as `engine.rs` keeps engines | New: `~/.mecha/imagelearn/derived/` |
| **Reference banks** | What later renders actually use; the owner can view and edit them | TOML entry plus blobs | The image library, `imagelib/characters/<name>/` (exists) |
| **LoRAs** | Owner files, registered | The registry's TOML plus the files | `~/.mecha/loras.toml` (exists; LORA-DESIGN L2) |
| **Text lessons**: rules from fixes | Text that reaches a model | The learning store's records | `learning/` (exists) |

An event record carries: the picture's sha256; the chat id and `surface`
(`persona` or `chat`); the chat's `SessionKind`, so every reader hides
`Test`, `Experiment` and `Driven` by default as the run corpus does (a mark
added later cannot label events already written, which is how 46 of 143
appraised sessions became unrecoverable development runs); the kind (a closed enum, so an unknown kind loads as
unknown and never fails the file); the reason chip if any; for a pick, the
winner and the shown losers, and which share the pair came from (`uniform`,
with the holdout's seed; `selected`; or `owner` for the owner's own Redraw
picks), since IL7's bar is read off the uniform share alone; the time; and the judges' versions where a
judge was involved. Never the scene, never the prompt, never the persona's
words. Those are joined by pointer when read.

**Not the agent memory store.** That store is for recall, handing past
evidence to a model as text. It is default-off, and `Feature::Memory` gates
nothing yet. A verdict is read by code, never recalled as prose.

**Persona and chat stay apart through a field, not separate stores.** The
separation exists for modelling only. Technical failures pool across
surfaces, and taste may condition on surface where the data shows a
difference. Separation that protects something is structural, and is
listed below.

- **Forget.** `forget.rs` sets the bar: a store that learns to hold a
  session's content and is not taught there is a leak, and
  `Report::residue` says out loud what is knowingly left. Per store:
  - **Events and pins** name their source chat; `forget::forget` gains an
    arm for `imagelearn/` (step 1). The embedding cache and the statistics
    are rebuilt without them.
  - **The taste model** is weights, like a LoRA. Forgetting a chat whose
    verdicts trained it retires the live version and queues a refit; until
    the refit lands, the version is named in `Report::residue` (step 4).
  - **Bank entries** need a new source-chat field on `imagelib::Reference`
    (today `{kind, blob, label, origin}`, where `origin` is provenance, not
    a source) and a new arm in `forget::forget`, which reaches the scene
    store but never `imagelib/` today (step 4).
  - **LoRAs** are weights, which cannot be filtered. Forgetting a chat whose
    picture trained a LoRA retires that LoRA version and queues a retrain
    without it; until the retrain lands, the version is named in
    `Report::residue` (step 7).
- **Retention.** **Every verdicted picture is pinned**, which is every act
  in §4 that carries a verdict: a 👍 or a 👎; a Redraw's losing version; a
  Continue or an Edit (the version built on); a download; a save to the
  library; a pick and its shown losers. Learning leans on 👎
  (§3), and the nightly redo, judge calibration and the embedding cache all
  need the disliked picture's bytes, not only its event line. A pin the
  budget refused is known at write time and marked unscorable on its own
  line. A picture found gone later is never written back into the
  append-only file. Readers treat a verdict whose bytes are missing as
  unscorable when they read it, and `doctor` counts both kinds. It is never a neutral and
  never a pass. The pin copies the picture's bytes
  into the store's own `imagelearn/blobs/` by content address, so no work
  retention setting can take a liked picture. **Not into `imagelib/blobs/`**:
  the library deletes a blob that no `.toml` under its root names
  (`blob_referenced`, `forget_blob`), and an events line is not one. A
  picture both liked and attached as a reference would lose its only copy
  when the reference was replaced. When a bank candidate is promoted, the
  library takes its own copy through its own path. **The pin is bounded**:
  a byte budget the owner sets (IL13); at the budget, new pins are refused
  and `doctor` reports it, never an oldest-first eviction of what the owner
  liked. The review of #383 is the precedent: a cap on the library's
  pending queue bounded the queue but not the disk, because rejected bytes
  stayed. The budget here is on bytes.
- **Provenance.** The owner's verdict is clean, because it is the owner's
  act. The thing verdicted carries its scene's origin. Text that came from a
  scene (§6.3) is taken only where every field of the scene is clean and the
  session's `Origin`, classified from its recorded taint, is clean. That is
  the gate `mecha learn` already applies to reflections (`learning.rs`): there
  is no knob, and unknown classifies untrusted. A picture from a session with
  untrusted content can still be verdicted and can train the taste model,
  but its words never become a recipe, a lesson or a caption.
- **Incognito: nothing is recorded (IL1), enforced by type.** A web
  session is `Recording::Kept` or `Recording::Incognito`, and every write
  that records matches on the variant, so the compiler finds each site. An
  incognito chat's scene slot is its room's (`scene::room_slot`), never the
  home. `~/.mecha/imagelearn/` is a fixed path in the home, so neither
  protection carries over by itself. And `Recording` is a private enum in
  `mecha-cli`'s web chat, which the core store cannot see. So step 1 adds a
  witness type in core, constructible only from a kept session (the
  `Arc<Session>` that `Recording::Kept` already carries), and the events
  writer and the pin take it. That is the compiler's half. The other half
  is a test that reads the source, as
  `only_the_served_chats_stamp_a_scene_slot` does, pinning every site that
  builds the witness, since nothing at run time says which front end built
  the context. Without both, a 👍 in an incognito room would leave the
  picture's bytes in the home after the room is removed.
- **Privacy.** Everything lives under `~/.mecha`. No picture, LoRA, event
  or persona word goes in any repository. Fixtures are made up.

## 6. What is learned

### 6.1 The judges and the taste model

The taste model turns a few hundred verdicts into a judge that can score
thousands of renders overnight. Without it the loop needs the owner for
every comparison. It is a reward model without the RL.

- **Input:** an embedding of the picture from a local image encoder (IL9),
  the scene's closed fields (route, framing, people count), the character,
  and the surface.
- **Fit:** pairwise picks as a Bradley–Terry model, taps as a logistic
  model, with a global term and per-character and per-surface offsets that
  shrink toward it.
- **First, calibrate the judges that already exist.** Run the
  `picture_judges` battery over every verdicted picture and measure
  each judge's agreement with the owner. A judge that agrees can stand in
  for the owner on its axis; one that does not is shown but never gates.
  Identity by `face_id` probably needs no owner taps at all. The taps are
  worth most for taste and for "did it show what I asked", where no judge
  exists.
- **Uses:** rank candidates and show the best, **only within a budget**
  (IL14): extra renders in the owner's own path cost 30–60 s each, on a
  surface where one picture per conversation runs at a time. The proposal is
  off by default, and when on, extra candidates only where a judge already
  flagged the first render, as `PEOPLE_REDRAWS` redraws only on an over
  count. Its latency is part of step 4's gate. Also: decide what may enter a
  bank (§6.2) or a training set (§6.4); judge the nightly candidates (§7);
  choose which pictures to ask the owner about, the ones it is least sure
  of, so each tap carries the most information.
- **How much data:** decided by measurement, not assumed. The model is used
  for a purpose only once its held-out agreement with the owner's picks
  clears a bar set in advance (IL7). **The holdout is a seeded uniform
  draw that the selection never touches** (`sample::take_uniform`, its seed
  recorded on the events line). Otherwise the picks that fit the model and
  the picks that measure it come from the same uncertainty-selected draw,
  and agreement on the hardest cases the model could find is a different
  number every night. Each contact sheet carries a share of uniformly drawn
  pairs beside the least-sure ones. IL7's bar and step 3's judge
  calibration are read off the uniform share only. (Step 3's first read,
  §9, is off the owner's own taps: no uniform share exists until the
  contact sheet draws one, and its table says which it was read from.)
  **The uniform share is never fitted.** Its picks are kept out of the taste model's training, or
  the bar would be measured in-sample on a model that then gates bank
  candidates and nightly arms.

### 6.2 The reference bank (looks)

Today a character has one portrait, at most one `Face` and one `FullBody`
reference, and up to four `Detail` (`RefKind::limit`). A `View` belongs to an
outfit or a location entry, never to a character (`RefKind::allowed_on`). The
bank keeps **many candidates** per character, each tagged with what it shows:
face angle, framing, lighting, outfit. The compiler **chooses** the ones that
best fit the scene, within the same limits: a profile face for a profile
shot. The bank is its own list beside `references`, and the choice is made
before the limit applies. Kept as more entries in `references`, it would
not work: `Entry::sendable_references` takes the first in stored order up to
`RefKind::limit` and keeps the rest shown, never sent. When an outfit is named, the outfit entry's own views apply, and an
outfit's bank is a later extension of the same mechanism.

- **Anchored to the portrait, never to the bank.** A candidate enters only
  if `face_id` scores it as the same person as the **owner-set portrait**,
  not as the latest addition. Otherwise each addition is a little off from
  the last, and the character slowly turns into someone else. The threshold
  comes from the identity bands already measured (E1 in
  `IMAGE-COMPILER-RESEARCH.md`) and is re-measured on the bank's own
  candidates.

  **Measured 2026-12-14, on the pictures the owner rated.** These are the
  bank's likeliest first candidates. The 75 rated pictures that show a
  face were each compared (`mecha imagelib face compare --character`)
  with every library character whose portrait shows a face, 14 of 16.
  One picture's reading gives its character no similarity, so which
  character is its own could not be told and it is left out: 74 pictures,
  81 pairs of a picture with its own character and 955 pairs with
  another. The command compares with a character's `Face` reference when
  it has one (`Library::face_picture`), where the judge of step 3 reads
  the portrait. Here each of the 14 resolved to its portrait, as the
  command's `reference` line said, so the anchor is the judge's. A
  re-measurement after a character gains a `Face` reference must check
  that line again. The first two columns are the command's own scores,
  a character's best face in the picture with no face kept from a second
  character. The third is from the judge's kept readings, where each face
  goes to at most one person (`picture_judges::battery::assign`); the two can differ
  only on a picture of more than one person.

  | Threshold | Own character passes | Another character passes | Liked pictures called not them |
  |---|---|---|---|
  | 0.35 (`threshold::IDENTITY_MATCH`) | 68 of 81 | 0 of 955 | 8 of 51 |
  | 0.30 | 72 of 81 | 1 of 955 | 4 of 51 |
  | 0.25 | 76 of 81 | 3 of 955 | 2 of 51 |
  | 0.20 | 76 of 81 | 9 of 955 | 2 of 51 |

  Another character scores 0.02 at the median, 0.18 at the 99th
  percentile and 0.33 at most, which agrees with E1's band. What it
  says for the bank: 0.35 admits no other character, and a liked picture
  it turns away is one candidate fewer, so the bank can keep it. What it
  says for the judge of step 3 is different, since there a strict
  threshold flags pictures the owner liked: 0.25 would bring its false
  alarms under IL16's proposed line. Two limits on the reading. Another
  library character stands in for a wrong face, and a wrong face in
  practice is more often one the image model made up; no picture is
  marked `not_them` yet. And 16 of the 68 liked pictures show no face the
  detector finds, so no threshold says anything about them. Whether the
  judge and the bank take different thresholds is the owner's to rule.
- **Origin follows the existing rule.** `Reference::origin` already records
  who attached a reference, and a clean conversation writes directly (the
  owner's ruling, 2026-10-14). A candidate from a non-clean conversation
  waits for the owner.
- **Who promotes a candidate into use** is IL6.
- This needs no training, which makes it the fastest visible gain.

### 6.3 Scene-writing (from the ask to the scene)

- **Recipes.** Each liked (owner's ask → scene → picture) is a recipe. When
  a new ask resembles an old one, the closest recipes reach the scene
  writer in the turn, through the channel `attempt_recall` uses, never in
  the system prompt, which would break the cached prefix. **This widens
  that channel's content rule**, and says so: `attempts.rs` hands back only
  the owner's own words and closed tool names, while a recipe carries a
  scene a model wrote. It is admitted only under §5's provenance gate
  (every field clean, the session's `Origin` clean). It is delivered as a
  record of what worked before, never as an instruction, as
  `attempts::DELIVERY_STEM` frames its own. **Risk:** a
  persona already copies its own earlier calls into bare lists (§Image
  library, `SceneReader`). Recipes could make that worse, so they are
  measured on persona replays before they go on.
- **Lessons from fixes.** A 👎 followed by a version the owner kept is a
  pair whose scene diff says what was missing: "asked for X, the scene
  never said Y". The nightly pass writes each as a reflection with an
  `Origin`, scoped through `situation.rs` to picture scene-writing. The
  existing provenance gate, measurement gate and retirement then apply
  unchanged.
- **The compile.** Liked and disliked compiled prompts sit side by side in
  `prompts.log`, which the owner kept for this purpose. Two limits: a line
  names its picture by path, not by sha, so step 6 adds the sha to the
  line; and a layered render's lines name no picture and skip the final
  prompt, which was never sent (review of #626), so the comparison covers
  non-layered renders only. A diagnostician
  pass (`diagnose.rs`, the one place a model authors a change) proposes a
  template change as a candidate with a falsifiable prediction. It is
  measured by replay, the judges and the contact sheet. It is a harness
  change, so it never self-accepts.
- **The route.** The route is the most varied per-picture decision. Its
  outcomes per kind of change ("change her top" as retouch or restage) are
  read out first. A planner change is code, proposed as a candidate.

### 6.4 LoRAs (looks made permanent)

When a character's bank is large and varied enough, it is compiled into a
LoRA. The trainer is open at step 7. The one this model's ecosystem
documents is ai-toolkit, and the run that would measure it on this box,
`IMAGE-COMPILER-RESEARCH.md` E6, is still open. E6 decides whether a
retrain is a nightly job or a weekend one, so step 7 waits on it.

- **Captions come free.** Every picture has a scene record that says what
  it shows. The caption is compiled from it without the reference pointer,
  which is better than auto-captioning, and only from scenes whose fields
  are all clean.
- **Liked renders answer the pose problem.** In the 10-20 datasets the
  portrait pinned the head pose in every route. Liked renders come in many
  poses.
- **The same applies to style.** A light-and-style LoRA trained on
  everything the owner liked, across characters, is the owner's taste in
  light made permanent.
- **Registered under L6's rule, which is ruled but not built.** A
  character LoRA is tied to its library entry and off unless enabled
  (LORA-DESIGN L6). Today an entry with `character` is refused at parse
  time, and an untied entry would put the likeness on every picture on its
  list, the opposite of what this wants. So step 7 waits on the tie. It is the owner's
  file in `~/.mecha`, never in a repository (the owner's rule, 2026-10-23).
  A new version never replaces the old one in place.
- **Gated.** A fixed set of probe scenes per character is rendered with the
  old and the new LoRA, scored by the judges, and shown on the contact
  sheet. A LoRA swap always waits for the owner's pick (IL6).

## 7. The nightly loop and the contact sheet

While the box is idle, inside the nightlies' window, and yielding to any
chat as §8's GPU guard describes:

1. **Choose what to redo:** yesterday's 👎 pictures, the unrated pictures
   the taste model is least sure of, and a uniform share (§6.1), bounded by
   a time budget. A 👎 whose picture was not pinned (the budget, IL13) is
   counted as skipped, and the morning page says how many. A full pin store
   must not let the loop run quietly on whatever survived.
2. **Redo each with candidate fixes,** one change per arm: other bank
   references, a scene rewritten for the reason chip by a quarantined pass
   (`quarantine.rs`: no tools, no history), as `camera.rs` reads a picture;
   the scene reader has the same shape without the type,
   another route, a
   candidate LoRA, a candidate compile. The arms and seeds are written in a
   manifest **before** the run, as `experiment.rs` requires. **Arms render
   into a trial home, never into a live chat.** A landing render writes the
   chat's and the persona's current scene through `SceneSlot::land`, which
   the next restage or camera move builds on. A nightly arm landing there
   would make the owner's next edit apply to a picture they never approved.
   The trial home is kept apart like `~/.mecha/research/`, out of the
   real-use readouts. A contact-sheet pick records a verdict and may admit a
   bank candidate. It never rewrites a chat's current scene.
3. **Score** with the calibrated judges and the taste model.
4. **Render the probe set** under any candidate that would change every
   picture (a compile, a LoRA), so a fix for one picture cannot quietly
   break others.
5. **Build the morning contact sheet:** a bounded number of pairs (IL8) on
   the review pane (IL8). "Yesterday's misses, redone. Pick the better one
   in each." The pane says what a pick does: it teaches the system and
   leaves the chat as it is. Bringing a picked version into its chat would
   be the owner's own act, a later option that lands through the ordinary
   path, never the loop's.
6. **The owner's picks** are events (`kind = sheet_pick`). They confirm
   fixes, admit bank candidates, gate any LoRA swap, and are the taste
   model's most valuable data. The exception is the uniform share, which
   measures the model and never trains it (§6.1).

**How we know it works.** Two measures are fixed before §9's step 4: the
👍 rate on first renders in real use, and fault redraws per kept picture.
A fault redraw is a Redraw with a fault reason or with no reason; only
`another` is not one. IL11's variation decides what the new version
changes, not whether the redraw that asked for it was a fault. So a Redraw
with its reason skipped is read two ways on purpose: scored as the version
losing, because the owner asked for a different picture, and acted on as
`another` is, because nothing says which layer to fix. The 👍 rate's
denominator counts pictures, not events. Each first render takes one
verdict, from the owner's first act on it that carries one: liked for a
👍, disliked for a 👎 or a fault redraw, and no verdict otherwise. The rate
is liked first renders over first renders with a verdict, so a 👎 followed
by a Redraw counts once. Most dislikes arrive as a Redraw rather than a 👎 tap, and a rate
over taps alone would track the owner's willingness to tap rather than the
pictures. Both are measured over time, and both are
`None` over an empty window. Redraw replaces Regenerate at step 2, and
`another` adds redraws that are not faults, so a Regenerate before it and a
Redraw after it do not mean the same thing. Both measures therefore count
only from step 2's launch and are never compared across it. The loop
improves pictures only if those move. Picks on its own contact sheet cannot
show that, because they grade the loop by its own question.

## 8. Guards

- **Self-training drift.** The portrait is the anchor and is set by the
  owner only. Every bank and LoRA version is kept, with a revert, as
  `harness revert` does. The probe set guards against a fix that harms
  other pictures.
- **Collapse toward the liked.** Every consumer keeps an exploration share:
  the taste model ranks, but a share of renders show a non-top candidate;
  recipes are a minority of what reaches the scene writer; banks keep
  variety in angle and lighting. The variety of liked pictures is read out
  beside the 👍 rate. A rising 👍 rate with collapsing variety is a finding,
  not a success.
- **Promotion.** No lane promotes itself (§3, IL6).
- **Provenance and privacy.** §5.
- **GPU. Nothing arbitrates ComfyUI between processes today, so step 5
  builds the yield.** A hold (`hold.rs`) covers a router's model, not the
  image server. The only render rule is one picture at a time per
  conversation (`Jobs::submit`, refusing with `jobs::Busy`), and ComfyUI
  runs its queue in
  order. A nightly render queued ahead of a chat's picture would delay it by
  a render (30–60 s), and a batch submitted at once by the whole batch. So
  the loop submits one render at a time, **writing before it reads**, the
  handshake `hold.rs` uses: it writes its intent file, then looks for
  interactive work, and withdraws on finding any. **The handshake is over
  renders, not over the chat model**, because renders are what contend. An
  interactive render writes its own render marker before it submits, in
  `image_generate`'s path, so it is there on every install. A router hold
  cannot do this job alone: a run takes one only when the provider is a
  router (`begin_turn` holds `None` off one), so on an install without the
  router both hold checks would read as no interactive work. Interactive
  work is therefore a render marker held by any process but the loop, a
  render queued or running, or a render marker released within the quiet
  window (IL12). A router hold, where one exists, is read as well: it says
  a turn is under way that may be about to draw. `runmarker.rs` is not a
  signal, because no chat turn writes a run marker; only the board,
  triggers and question resumes do. **The interactive path, on finding the intent file, waits
  for it to clear before submitting**, as a router switch waits out holds
  (`hold.rs`). The nightly side's check after its write then sees the
  chat's render marker and withdraws. A chat therefore waits at most one render:
  the one the loop had already submitted when it arrived. In the ordinary
  interleaving it waits only for a check. Separately, mecha's own job
  queue lets up to `MAX_WAITING` pictures wait per conversation
  (`jobs.rs`); that is mecha's queue, not ComfyUI's. The nightly side always yields. A crashed loop's stale file is swept by
  `process_alive`'s pid check, as `hold.rs` and `permit.rs` do. A check
  without a write would race: a chat's picture arriving between the check
  and the submit lands behind the nightly render, the exact delay the guard
  exists to prevent. Once a render is in ComfyUI's queue, the loop stops at
  the next render boundary. It holds the router's model only for
  the passes that use it (a scene rewrite, a judge's vision question). It
  never starts a server the owner did not configure.
- **Unknown is never clean.** A judge that could not run is a missing
  score, not a pass. An unreadable events file is a `doctor` finding, not an
  empty history.

## 9. Build order

Each step is useful on its own, and each has a gate before the next.

1. **Signals.** *Built: the store, its settings, forget and `doctor` in
   #979; the cards, their routes and the feature's guard after it.* Taps and reason chips on picture cards; implicit acts and
   version picks recorded; `events.jsonl`; liked bytes pinned within the
   budget; `forget::forget`'s `imagelearn/` arm; the `Recording::Kept`-only
   witness with its source-reading test (§5, IL1); `SessionKind` on every
   record with test runs hidden by default; a `doctor` finding for an
   unreadable store. The subsystem enters
   the feature registry as its own feature, off by default (`ARCHITECTURE.md`
   §Features → *Adding a feature*): it adds web cards on two surfaces, a
   store, a nightly job and, from step 4, the :8081 embedder with its
   vision projector loaded (IL9). The probe has no per-feature increment
   on a shared model (`recommend.rs` is one slot per model), so the
   feature joins the embeddings slot's `needed_by` and that slot's row is
   re-measured with the projector loaded. The owner settings §10 rules
   (the `ask`/`auto` switch, the taste bar, the sheet's size and uniform
   share, the pin budget, the quiet window, candidates in the owner's path) live
   in one config table. That is two edits, `Config` and `ConfigLayer`, which
   `every_field_of_config_is_reachable_from_a_file` checks. `merge_file`
   strips the table from project layers, as it strips `[image]`, so a cloned
   repository can never switch `auto` on. Nothing changes behaviour.
   *Gate:* a readout after about three weeks: verdicts per week, the reason
   mix, and whether picks and taps agree.
2. **Redraw with a reason** (in-chat; replaces Regenerate, IL10). It sits
   behind the same feature as step 1. With the feature off, Regenerate
   stays exactly as it is, so no owner gets chips that record nothing.
   Redraw
   offers the reason chips, skippable, then acts on the reason; with no
   reason or `another`, it varies one thing deliberately (IL11). Per reason:
   `not_them` draws again without building on the picture shown; `not_asked`
   re-reads the owner's ask through the scene reader; `extra_person` uses the
   doubling study's fixes. **Which action helps is untested.** Since the
   10-07 redesign every unmasked render already carries its cast's crops, and the
   10-05 drift study found that a masked redraw with a face crop did not move
   identity (`IMAGE-SCENE-DESIGN.md` §7). So each action is measured first,
   on replays of pictures the owner marked with that reason, against a plain
   Regenerate at the same seeds: `face_id` for `not_them`, the replay judges'
   clauses for `not_asked`, the people count for `extra_person`. An action
   that does not beat a plain Regenerate is not shipped. It needs no store,
   so it ships as soon as step 1 has collected marked pictures to measure on.
   **This is the one exception to step order:** it may ship before step 1's
   three-week gate, because its own measurement is its gate.

   **Built so far: the asking and the record, not the acting.** With image
   learning on, the card's Regenerate is Redraw: one press offers the six
   faults, `another` and "no reason", the second tap draws exactly what
   Regenerate drew, and the act is recorded with its reason once the chat
   has taken the turn (`serve/verdicts.rs`, `PictureRedraw.svelte`). The
   call screen's button records the same act with no reason. This half
   needs no measurement, and it is what collects the marked pictures the
   other half is measured on: a 👎 never redraws, so before it a reason and
   a redraw of the same picture were never on one line. **Not built:** the
   per-reason actions, each still owed its replay against a plain
   Regenerate (all but `extra_person`'s, which the measurement below
   retires), and IL11's variation. Until they are, a Redraw with any
   reason draws as `another` does, and the page does not say otherwise. The
   two measures of §7 count from the first `redraw` line in the store.

   **Measured 2026-12-12, on the first day's marks: `extra_person` needs no
   action of its own.** The store held 86 taps: 58 👍 and 28 👎, every 👎
   with a reason, 21 `extra_person` and 7 `body`. No other reason has a
   marked picture yet, so none of them can be measured.
   - **The 21 are one-person scenes**, each a second figure beside the one
     the scene lists, not the cast-of-two doubling of the 10-17 study
     (`IMAGE-COMPILER-RESEARCH.md` E14). By
     route: 10 restaged, 5 redrawn, 4 new, 2 retouched.
   - **The count that already exists sees them.** `imagegen::PeopleCheck`
     (`ARCHITECTURE.md`, "counted after it is drawn") was run over the
     marked pictures afterwards, with the harness's own graph and a port of
     `people_in`: over the scene in 19 of the 21, in 3 of the 53 liked
     one-person pictures, and in 1 of the 7 marked `body`. The chat model,
     asked to count, agreed on 18 of the 19.
   - **It had never run.** The image server on this machine listed no SAM
     checkpoint, so no picture was counted before it was shown; that was
     repaired the same day, and #1015 has `mecha doctor` say it. Run over every
     recorded picture with a scene record, whatever its render (so also on
     edits, which production does not count), it is over in 64 of 428
     one-person scenes: 15 of 144 new, 33 of 179 restaged, 5 of 20 redrawn,
     6 of 16 placed, 4 of 30 retouched, 1 of 25 edited, 0 of 14 reshot. It
     is over in 15 of 83 two-person scenes and in 23 of 26 three-person
     ones.
   - **The three-person count is right, and 18 of the 23 are one chat**
     (looked at 2026-12-13, every picture by eye against its count). The
     26 were drawn at 10 seeds, 7 of them with a picture over, and the
     count matched what each picture shows. In 5 pictures at 2 seeds, the
     cast three library characters, the extra figure is a second copy of
     one of them: the doubling of `IMAGE-COMPILER-RESEARCH.md` E14. In 18
     at 5 seeds, one chat over three days, the picture holds one or two
     people more than the three its scene lists, guests of the gathering
     it is set at: 2 of those scenes name others in their words
     (`more_than_listed` leaves them uncounted) and 16 do not. 13 of the
     18 are restages, which kept the guests with the seed. Of the 23, 12
     are two or more over, which the count records and neither draws
     again nor says (`FAR_OVER`). Nothing here is a counter fault, and
     three chats are not a rate: three-person scenes are read again from
     the manifests of pictures counted as they are drawn.
   - **So a Redraw of these is already the counted draw.** All 21 are
     scenes on record with their setting in words, and a Redraw of such a
     picture is drawn new at a fresh seed (`Render::New`), which the count
     covers: counted, and drawn again while it is over. For that shape, the
     action this step named for `extra_person` is what a plain Regenerate
     does on a server that can segment, and there is no second arm to
     measure it against. It is not every Redraw. On a room photo a
     Redraw is drawn onto the photo again, and with no scene record it is an
     edit of the picture shown: both are edits, and neither is drawn again (the first is counted for the record alone since 2026-12-13; the second has no cast to count against); nor is a first-person view, a picture with someone named out
     of frame, or a scene whose words name a crowd. Whether any of the 21
     was one of those last three is not in the records this was read from.
     What the reason is still good for is the readout: a counted
     picture's manifest holds its counts (`people_check`), and on this
     machine pictures are counted from 2026-12-12, so the share of
     `extra_person` marks on pictures the count passed is the count's miss
     rate in use. A row that says why it was not counted (a crowd in the
     words, far over the cast) is not a pass.
   - **What the count does not reach** is where most of the marks are. A
     restage with its setting in words keeps the scene's seed unless it
     names a size, so it was counted and said, never drawn again: 10 of the
     21, and of the 152 such one-person restages on record, 32 count over.
     (Since IL15 it is drawn again at other seeds, §10.)
     A restage onto a room photo is an edit and was not counted at all (run
     here anyway, 1 of 27 is over), like a picture placed in a room, a
     retouch and an edit. IL15 is the first of these. Since 2026-12-13
     the rest are counted as they are drawn, for the record alone
     (`imagegen::Again::RecordOnly`): never drawn again and never said,
     until the manifests say what a count over means on an edit.

3. **Judge calibration.** The replay judges run over verdicted pictures, and
   their agreement with the owner is measured. This decides which judges can
   gate.

   **Built** (`imagelearn::calibrate`, `mecha imagelearn calibrate`;
   `ARCHITECTURE.md` §Image generation, "The judges are read beside the
   owner's verdicts"). The replay battery's questions are asked once of
   every picture the owner rated, from its pinned bytes and its own chat's
   scene record, and each judge's flags are set beside the owner's on its
   own axis: of the pictures faulted for the reason the judge stands for,
   how many it flagged (*caught*), and of the pictures liked, how many it
   flagged anyway (*false alarms*). A picture counts as rated by a standing
   thumb, or by a Redraw that named a fault or no reason. A picture faulted
   for another reason is in neither rate. What a judge said is kept as
   counts and closed names with none of the scene's words, and goes when
   the picture's pin does. It gates nothing: the table is for IL16.

   **The count SAM makes was not in the first read, and is since
   2026-12-14** (`Judge::PeopleCounted`). It ran only inside a picture job
   that had just drawn, so that SAM never loads without the image model
   (`SEGMENTATION-DESIGN.md` §3), and its figures below are the ones
   measured by hand on 2026-12-12 (step 2 above). `mecha imagelearn
   calibrate` now counts each rated picture too, with a mark in the
   held-model record that keeps the next picture's memory ask whole, so
   the count has its own row. The first read's table predates it.

   **Measured 2026-12-14, by the command, on the same 102 pictures: SAM's
   count clears the proposed bar, the only judge that does.** All 102 were
   counted, none left out for its scene. It was over on 19 of the 21
   marked `extra_person`, on 6 of the 68 liked, and on 2 of the 13 faulted
   for something else. The 19 of 21 is the figure measured by hand on
   2026-12-12, and 6 of 68 sits beside that day's 4 of 58. The bar is
   still proposed and IL16 is still the owner's, so this row changes
   nothing that gates. The table reads a plain over, where a draw leaves
   a first count two or more over alone; and a picture drawn since the
   count began gating had already passed it once, so on those the rates
   are of what the gate let through. How many of the 102 that is was not
   measured. Counting them took about six minutes and asked the vision
   model nothing.

   **Measured 2026-12-13, on the first two days' verdicts: no judge in the
   battery clears the proposed bar, and only the people counts are close.**
   102 rated pictures, every one judged, every question answered, by one
   local vision model (`qwen4-35b-a3b-uncensored`): 68 liked, 34 faulted
   (21 `extra_person`, 12 `body`, 1 `not_asked`). All but 7 are one-person
   scenes. The sample is what the owner chose to rate over two days in 15
   chats, not a uniform draw, so these are rates on those pictures.

   | Judge | Stands for | Caught | False alarms | Against the bar |
   |---|---|---|---|---|
   | the vision model's count over the scene's people | `extra_person` | 21 of 21 | 9 of 68 | misses (false alarms) |
   | more faces found than people | `extra_person` | 3 of 21 | 0 of 68 | misses (catches) |
   | a library character matches no face | `not_them` | no marks | 8 of 51 | misses (false alarms) |
   | a clause other than clothes read as not shown | `not_asked` | 0 of 1 | 23 of 68 | misses (false alarms) |
   | a clothes clause read as not shown | `clothes` | no marks | 3 of 68 | unmeasured |

   - **The vision model's count caught all 21 pictures marked for an extra
     person and flagged one liked picture in eight.** Every flag is one
     over. Beside SAM's count on
     the 86 of these pictures counted on 2026-12-12: SAM was over on 19 of
     the 21 marked and on 4 of 58 liked; the vision model on 21 of 21 and 7
     of the same 58. Both were over on 4 liked pictures, so some of what the
     table calls a false alarm is a second figure the owner did not mind,
     which no count can tell from one they would. SAM's count stays the
     gate: fewer liked pictures flagged, and it costs a second where a
     question costs several.
   - **The face count is blind to it.** An extra figure seldom shows a face
     the detector finds: 3 of 21.
   - **Identity by `face_id` flags too many liked pictures to gate as it
     stands, and whether it catches a wrong face is not measured.** Nobody
     has faulted a picture `not_them` yet. On the liked pictures it could
     score, it calls 8 of 51 not them, at the one threshold
     (`IDENTITY_MATCH`) and against the one portrait a character has. It
     could not say for 17 more, which have fewer faces than their scene has
     people: 16 show no face the detector finds. §6.1's guess that this
     judge "probably needs no owner taps at all" needs the marks before it
     can be kept or dropped; what the liked pictures say is that the
     threshold would have to move, or the comparison widen past one pose
     (the reference bank of §6.2), first.
   - **The clause questions are too noisy to gate.** One in three liked
     pictures has a clause read as not shown. By field, on the liked
     pictures: style 8 of 19, doing 11 of 73, expression 6 of 49, setting 3
     of 61, clothes 3 of 72. A yes/no on style reads worst, as
     `picture_judges::battery::clauses` already says of light and camera.
   - **Nothing stands for `body`,** the second most common fault (12 of
     34). That, and taste, is where the taps are worth most (step 4).

   - **What was fixed before the run, and what was not.** The bar (IL16)
     and the judges' reasons were written before any picture was judged.
     Three rules changed while the run was under way, with about a tenth of
     the pictures read, and each flag is worked out again from the kept
     reading whenever the table is printed, so all 102 are read by the
     final rules. Identity says nothing where the picture has fewer faces
     than its scene has people (it first read that as not them), and the
     17 unscored are that rule's. A clause judge says nothing where a
     clause went unanswered and none was read as missing (it first read
     that as a pass); no question went unanswered, so it moved nothing. And
     a Redraw that names a fault counts as the owner's verdict where no
     thumb stands, which added one `body` picture. A thumb and a Redraw on
     one picture in one chat read as the thumb: one picture here has both,
     a thumbs down for `not_asked` and a Redraw for `extra_person`, and it
     is the table's one `not_asked` mark.

   So of §6.1's uses, only the people count may stand in for the owner
   today, and it already does (step 2). Bank candidates and nightly renders
   cannot be gated on identity or clauses as they stand. What would change
   that: marks of `not_them`, `not_asked` and `clothes`, of which there is
   1 between them; an identity judge that compares with more than the
   portrait (the reference bank of §6.2); and the taste model.
4. **Taste model and reference bank,** with bank candidates waiting for the
   owner at first. Bank entries gain their source-chat field and
   `forget::forget` its `imagelib/` arm (§5). If candidates are ranked in the
   owner's path, its latency is measured here (IL14). Candidates waiting are
   a queue on the owner, so they get a
   field on `Backlog` (`backlog.rs`), which makes them visible to `mecha
   review` and the goal system.
5. **Nightly loop and contact sheet,** with the write-before-read GPU yield
   of §8 and the uniform share of §6.1. An unpicked
   contact sheet is a `Backlog` field too.
6. **Scene-writing:** recipes measured on persona replays, lessons through
   the learning store, compile candidates through `diagnose`, with the
   picture's sha added to `prompts.log` lines.
7. **LoRA compiling,** once banks are big enough, with forget's
   retire-and-retrain rule and its `Report::residue` line (§5). It waits on
   two things not yet done: LORA-DESIGN L6's tie of a LoRA to a character,
   and the E6 measurement of training on this box.

## 10. Decisions

- **IL1. Incognito. Ruled 2026-12-10: left out for now.** No events, no
  learning, no bank candidates from incognito chats.
- **IL2. What is trained. Ruled 2026-12-10: no full-model RLHF.** LoRAs
  trained from liked pictures, and liked pictures as references, are in
  scope.
- **IL3. Pictures first. Chosen 2026-12-10.** Persona text turns come later,
  on the same events store.
- **IL4. Taste scope. Ruled 2026-12-10: one profile** for the owner
  across all personas and chat, with per-character and per-surface offsets
  learned only when the data supports them.
- **IL5. Settings. Ruled 2026-12-10: record, don't tune.** Settings are
  recorded with every verdict (the manifest already holds them, joined by
  the picture), and they are an input to the taste model, so a later
  change in settings shows up in what it learns. Nothing tunes them.
- **IL6. Who promotes what. Ruled 2026-12-10: the owner approves for now,
  with a switch to make it automatic.** A setting with two values, `ask`
  (the default) and `auto`, the shape other owner-set modes take (`[slack]
  default_mode`, the outbox's review policy). In `ask`, every bank candidate
  waits for the owner on the review pane. In `auto`, a bank candidate from a
  clean conversation that passes the identity anchor and the measurement
  gate is accepted, with revert. `auto` is the owner's written opt-in, and
  that is what the rule "a lane must not promote itself" allows. Lessons
  follow the learning store's rules unchanged. A compile or planner change
  and any LoRA swap wait for the owner in either mode.
- **IL7. The taste model's bar. Ruled 2026-12-10: an owner setting.**
  Default: agreement of at least 0.70 with the owner's picks, on at least
  50 pairs from the uniform holdout (§6.1); both numbers configurable.
  Chance is 0.50, and a person's own repeated pairwise judgements of
  pictures agree with themselves well short of 1.0, so a bar near 0.70 asks
  for clearly better than chance without asking for more consistency than
  the owner has. The first measurements may move the default.
- **IL8. The contact sheet. Ruled 2026-12-10: a pane in the Review area** of
  the Tasks tab (`Review.svelte`), beside the other proposal stores, with
  its `Backlog` field. How many pairs is an owner setting. Default: 8 a
  morning, 2 of them from the uniform holdout. A personal preference model
  over a picture embedding typically needs a few hundred comparisons. At 8
  a day plus the owner's own Redraw picks, that is roughly one to two
  months; the readout measures it rather than assuming it. An unpicked
  sheet is a backlog item, and what a given-up one counts as is the
  question `backlog::Depth::given_up` already answers for the other
  owner-facing stores.
- **IL9. The image encoder. Ruled 2026-12-10: on demand,** like the
  embeddings (:8081) and OCR (:8085) servers: a socket holds the port, the
  first request starts the model, and it stops when idle. **Ruled
  2026-12-11: one model for text and pictures, EmbeddingGemma 2,** replacing
  harrier-oss-v1 0.6B on :8081, so an ask can be compared with a picture in
  one space. WeMM-Embedding-Omni-5B and harrier stay documented as the
  other two options. The figures are the user docs' (Models and context →
  Embedding models) and live only there, so this section keeps none.
  **Ruled 2026-12-11: the picture half (the projector) is loaded only while
  image learning is switched on,** since it costs about 1 GiB loaded. The
  launcher cannot read the switch, so `mecha features enable` and `disable`
  rewrite the embedder's record and stop the server
  (`embedder::follow_image_learning`), and `mecha embedder use` reads the
  same switch. Step 1 shipped without that: the switch went on and the
  server stayed text only until the owner asked why (2026-12-12).
  - **How it was chosen:** a bake-off rather than spec sheets, each
    candidate against harrier on the graph's own text retrieval (250
    questions over 5,000 episodes, a paired bootstrap, the rule written
    before the deciding run: no worse than harrier), 543 generated pictures
    with their scene records, and a fidelity gate comparing the served GGUF
    with the reference implementation. EmbeddingGemma 2 passed: level with
    harrier on text, the best of the field on pictures, and the lightest
    to serve. WeMM-Omni-5B was clearly better on text and much slower and
    heavier. Qwen3-VL-Embedding-2B and WeMM-Omni-0.9B failed the text rule;
    jina-embeddings-v5-omni was not run (the user docs give why). Granite
    Embedding Vision R2 was set aside before the bake-off: it is built for
    document pages, not photographs. The reference-fidelity gate is the
    one this section asked for, because Jina had reported llama.cpp's
    vision encoder drifting from the reference on a related model.
  - **What the switch owed,** kept as the list of what a change of
    embedder touches. It was built as the embedder catalog (#987, merged
    2026-12-11), which settled some of these another way: the launcher
    reads a record (`embedder.rs`) and carries no model's lines, and the
    pin, alias and width are the catalog entry's. As written before it:
    - the query wording in `embed.rs`;
    - the GGUF pin (`recommend::EMBED_SOURCES`; `fetch.rs` only resolves
      it), and the embeddings slot's row in `recommend.rs` (its model line and its measured peak, which is a
      re-measurement, not an edit);
    - the alias and the **vector width** (`recommend::EMBED_ALIAS`,
      `EMBED_DIMS`, which reach the graph as `MECHA_GRAPH_EMBED_DIMS`):
      the new width is not harrier's, and a graph told the wrong one
      refuses every search (`llama_units::graph_embedder_is_mecha_s` holds
      the incident). Two user-docs pages print the width as config to copy
      and explain it by harrier's (`features/memory/graph/index.md`,
      `features/memory/index.md`); no test holds them, and the new width
      inverts their reasoning;
    - the **launcher**, both copies (`mecha-core/units/mecha-embed-server`,
      `scripts/llama/mecha-embed-server`): the repo directory, file, `-c`
      and `--alias`, and above all the **pooling**. `--pooling last` is
      right for harrier, and carried over unchecked it fails open: plausible
      vectors, worse retrieval, nothing reporting it. The user docs give
      each model's flags. The socket and service units name harrier too, and
      `memory_hybrid_workflow_tests.rs` pins the alias;
    - recalibrated thresholds, and a re-encode of everything, which took
      9–10 minutes at 0.6B (`LLAMA-SERVER.md` §Embeddings).

    Text alone gives identical vectors without the vision and audio
    projector, in less memory, which is why loading or dropping it
    re-embeds nothing. `--mmproj` is a launch flag on a port that holds one
    model per process, so "only for pictures" could mean a second unit
    holding the text weights twice, a projector loaded always (an install
    with image learning off pays for it too), or a restart. The ruling
    above chose the restart, made when the switch is written and not at
    the first picture: the record is rewritten and the on-demand server
    stopped, so its next request starts as the switch says.
  - **The taste model's holdout agreement** is the check still owed: it
    needs verdicts, so it comes with step 4, and SigLIP 2 in a hash-locked
    sidecar remains the fallback if pictures prove too coarse in this space.
- **IL10. What 👎 and Redraw do. Ruled 2026-12-10.** 👎 records, and offers
  the reason chips for the owner to answer or skip. It never redraws.
  **Regenerate is replaced by Redraw**, which does the same plus the redraw:
  it records that the version showing lost (unless the reason is
  `another`), offers the chips, and redraws acting on the reason. One
  button tells apart "I don't like it", "I want another" and why. A spoken
  regenerate on a call (`persona::edit::regenerate_line`) records the same
  verdict without chips.
- **IL11. Deliberate variation. Ruled 2026-12-10: yes.** A Redraw with no
  reason, or `another`, varies one thing chosen at random from a small set
  (a bank reference, the route), and records which. The owner's pick
  between the versions is then a measurement of that one change. It
  sometimes shows a worse version on purpose, and the owner accepted that.
- **IL12. The GPU quiet window:** how long after a chat's last run the
  nightly loop may submit a render (§8).
- **IL13. The pin budget:** how many bytes of liked pictures
  `imagelearn/blobs/` may hold (§5).
- **IL14. Candidates in the owner's path:** whether a first render may be
  several renders with the best shown, how many, and when. *Proposed:* off
  by default; when on, only where a judge flagged the first render, with
  the count set by the owner.
- **IL15. A restage at its scene's seed that counts over (added
  2026-12-12; ruled the same day: "let's try that with a fresh seed").**
  A restage with its setting in words is drawn at the scene's seed, which
  keeps the room, unless it names a size. Until the ruling such a picture
  was kept when it counted over, and the result said how many people it
  seemed to show (§9 step 2, the 12-12 measurement: 32 of 152 one-person
  restages with a words setting count over). *Built* (`imagegen::Again`;
  `ARCHITECTURE.md` §Image generation, "A new picture is counted after it
  is drawn"): it is drawn again at up to two fresh seeds as a new picture
  is, and the first render is kept unless a later one is not over, so the
  room is given up only for a picture without the extra person.
  - **Why: the extra person is inherited through the kept seed.** Of the
    one-person restages on record that share a seed with an earlier
    picture (151 of the 179, on either kind of setting), 15 of the 25 that
    followed one counting over at that seed count over themselves, against
    16 of the 126 that followed one counting right.
  - **What the replay found: it fixes fewer than half, and the room
    moves.** The 33 that had counted over, drawn again from their recorded
    calls on the built rule (no LoRA, as a replay draws): 9 counted one
    over at the scene's seed and were drawn again, 4 were fixed and 5 were
    not; 4 of 16 fresh-seed renders counted right; `layout_similarity` to
    the picture restaged from was 0.66 at the median at the scene's seed
    and 0.35 at fresh seeds. The owner shipped it on those numbers; the
    manifest's `people_check.layout` is what real use is read by.
  - A restage onto a room photo is an edit, is counted for the record
    alone (since 2026-12-13), and is not part of this.
- **IL16. A judge's bar (added 2026-12-13, open).** What a judge must
  reach on the owner's rated pictures before it may stand in for the owner
  on its axis: gate a bank candidate, pick among nightly renders, or call
  for a redraw. *Proposed, and written into `imagelearn::calibrate::Bar`
  before the first run so the numbers could not choose it:* at least 20
  pictures the owner faulted for its reason and 50 the owner liked, each
  scored by the judge; at least 0.70 of the faulted flagged, IL7's figure;
  at most 0.10 of the liked flagged. A judge short of either count is
  unmeasured and gates nothing, unless a rate it does have enough pictures
  for is already outside the bar. Whether the bar is these numbers, whether
  it is an owner setting beside IL7's, and whether it is read on the
  owner's taps or waits for the uniform share, are the owner's to rule.
  Nothing gates on a judge's row until then.

## 11. Out of scope

- Incognito (IL1).
- Training the image model or the chat model as a whole (IL2).
- Clips. The same events could cover them later; nothing here is built for
  them.
- Persona text turns (IL3).
- Tuning settings (IL5): they are recorded, never tuned.
- Sharing taste or banks between machines.
- Any picture, LoRA, event, persona word or real verdict in a repository.
