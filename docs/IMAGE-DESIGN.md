# Image generation, redesigned

**Status: accepted 2026-10-07; rulings through 2026-10-08** (recorded in §11, §13 and §14). Step 2 is built (#596, merged 2026-10-08).

- **Lead:** mecha-7e.
- **Evidence and review:** mecha-a3. a3 owns the evidence base and the acceptance gates, and reviews this draft adversarially.
- **Supersedes:** `IMAGE-SCENE-DESIGN.md`'s mechanism, the call shape of `IMAGE-COMPILER-DESIGN.md` §3 (`cast` and `extras`; the compiler itself and its templates stand), §4's `image_generate` bullet and §5's manifest contents, and `PERSONA-CONTEXT-DESIGN.md` §5.5's mechanism.
- **Keeps:** the library store and its doors (`IMAGE-COMPILER-DESIGN.md` §2, §4's `image_library` tools, §6 and §7), background jobs (`BACKGROUND-JOBS-DESIGN.md`) and incognito (`INCOGNITO-DESIGN.md`) as they are.

This is a from-scratch design for how mecha draws and changes pictures. It is written with what the measurements of the last two weeks showed, and with what the models actually did with the current interface. It does not keep anything for backwards compatibility. It keeps every feature the owner uses and that works. It retires every input and code path that exists only to referee between overlapping ways of saying the same thing.

The numbers below are counts and rates only. Their source is mecha-a3's evidence file (`EVIDENCE.md`, local, never committed) and the measurement docs it cites.

## 1. Why redesign

Three ways to say "who is in it" (`prompt`, `cast`, `scene.people`) and three ways to say "change it" (`prompt` + references, `edit`, `scene`) were added over four refactors. Each was right when it landed. Together they make the model choose between overlapping shapes, and make the code referee every combination. The result, from the corpus of 592 `image_generate` calls between 09-25 and 10-07:

- **Half of all calls drew nothing** (291 of 592). Almost every refusal was inside a loop: 162 name-guard refusals on one day, 81 busy refusals.
- **Edits mostly did not change what they were asked to.** 84% came back as near-copies of their canvas: pose 84%, camera 70%. Half of all edits sit two or more deep in a chain, where identity drifts about 0.77 per step.
- **The new `scene` field was never sent from the edit panel** (0/20 replayed). Three of the four steering texts point the model at `edit`. With the best rewording, 12 of the 13 `scene` calls were refused for also carrying `cast`.

The code shows the same split. Of about 5,400 non-test lines in `imagegen.rs`, roughly 1,700 referee between input shapes or patch around them:

- the scene-change router (~530);
- the edit identity and cast-merge block (~660);
- `cast_self` (~380);
- the name guard (~160).

The parts that work, the renderer, the jail, masks, face crops, the library compile and jobs, are about 2,000 lines and stay.

## 2. What we know works

These are measured, mostly with the owner's eye as ground truth (M1–M4, #408, E1–E12, the replay of 10-07).

1. **Identity comes from the library.** A head crop plus the library's own description works on every edit (M1, by the owner's eye). New pictures use the whole portrait at 512², which the owner rated good (M3) until the crop-on-new-pictures measurement passes (`IMAGE-SCENE-DESIGN.md` §8.1, which survives that document's supersession; §9 carries it as an open measurement). A model-drawn portrait does not help (M4), and neither does 1536² resolution (M4).
2. **Restage, never chain.** A new pose or camera drawn afresh on the scene's setting beat the edit chain at every step (M2). An edit chain never moves the camera (0/2), and loses identity by step 4.
3. **A place photo works as the canvas** (24/24 placed, M1).
4. **Two people touching, cast in one pass:** 8/8 interactions with no identity bleed (M3).
5. **An edit prompt must not caption the picture it already has.** "Keep X unchanged. Have her stand up" stood a sitting person up 12/12; a caption did it 0/12 (#408). The tool, not the model, writes that form.
6. **The place must be the setting only.** A restage whose place was the model's whole first prompt drew the asked pose 0/3, with the old pose back every time. With a room-only place it drew 3/3. Reusing the base picture's seed kept the room (1/1); without it, every restage drew a different room (6/6).
7. **Typed extraction is reliable where the model's own choice is not.** The owner's words plus the picture's record, through a one-shot schema-constrained call with no tools and no history, gave the right typed change 32/32 with thinking and 28/32 fast. All 4 fast misses filed a clothes change as a retouch; that is a schema problem (§5.3).
8. **Prose, not structure, for what someone does.** Action-unit and pose JSON were ignored by the image model; prose worked (10-05).
9. **Loops are made by the panel's note sitting beside a "being made" result.**
   - Panel turns ran away 5 times in 13, typed turns 0 in 19.
   - A loop already in the history cannot be repaired from context.
   - A clean end needs `tool_choice: "none"` plus the note once plus a "picture is on its way" line: 5/6 clean, against 1/6 for today's LoopGuard exit.

## 3. What is used, and what is not

From the corpus (592 calls, 111 manifests):

| Field or feature | Used | Decision |
|---|---|---|
| a new picture's words | 71% | kept, as a typed setting and light (§4) |
| `reference_images` | 55% | replaced by one `picture` (§5) |
| owner photos as the canvas | 44 calls, 13 renders | kept: an owner photo is a setting, or the picture being changed (§5.1) |
| `cast` | 19% | replaced by `scene.people` (§4) |
| `edit.change` | 29% | replaced by `retouch` and scene changes (§5) |
| `edit.keep` | 37% of edits | retired from the model: no measurable effect in use (85% vs 91% near-copy); the tool writes the keep clause itself |
| `size` | 56% | kept |
| `seed` | 48%: 72 on edits, where it is ignored; of 211 on new pictures, 177 copied an earlier result's seed | retired from the model: every seed reuse that helps is the harness's (§5.2); kept for the CLI and evals |
| mask (the Edit modal) | 14 calls | kept |
| `style` | 11 calls, none reached a manifest | kept as a scene field |
| `extras` | 0 | retired: a non-library person is a `people` entry with a description (§4) |
| `negative_prompt` | 0 | retired |
| `edit.face`, `edit.camera` | 0, 0 | retired |
| two or more references | 4 calls | replaced: a person from a photo is a `who` (§4) |
| `scene` (since 10-07 18:29Z) | 0 | becomes the only shape |

What a new picture's free prompt carried beyond its people: light or mood 79%, framing 11%, text to render 1 in 264. So a scene needs a light line where prose lives. Nothing measured needs free prose anywhere else.

The assistant's 26 new pictures included 8 scenes or objects and 5 texts, diagrams or logos. These have no people and often no place, so the scene's first field describes the picture's subject and surroundings, not only a room (§4).

After drawing, the assistant went on in the same run in 43 runs: `image_view` 23 times, `shell` 14, `fs_read` 6. So a run's end cannot be forced on every chat (§5.5).

## 4. The one representation: a scene

A picture is a scene.

```
Scene {
  setting:  Words("a narrow kitchen with a window over the sink") | Photo(path, hash)
  light:    "late afternoon sun, warm and hazy"       // optional prose: light, mood, time of day, colour tone
  camera:   "a wide shot from low by the door"        // optional prose: shot size, angle, framing, lens
  style:    library style name                        // optional
  people:   [ Person { who, where, wearing, doing, expression } ]
  together: "Maya and John hold hands, looking at each other"   // optional prose: what people do with each other
  text:     [ { words, where, look } ]                // optional: words to render exactly, in quotes
}
Person.where = left | centre | right | background     // optional; defaults to the list's left-to-right order
Person.who = a library character's name | "self" | a description of someone not in the library
```

- **`setting` is everything in the picture except its people and its words.** For a picture with people it is the place and its objects, with no looks or poses. For a picture without people (an object, a diagram, a logo) it is the whole subject. Era and period go here too. It is either words, or a photo used as the room.
- **`together`** is what people do with each other, stated once (§13): a shared act, gaze between people, who holds whom. Each person's `doing` stays their own pose. Without it a shared act is written twice, once per person, and can contradict itself. Relations between people are the measured weak point of image models (T2I-CompBench, LAION-SG).
  - **Only between people in the picture** (review T1). With one person drawn, a relation is with someone not drawn ("reaching toward the viewer"), so the compiler folds `together` into that person's `doing`. In the corpus, 96 of 116 relation phrases were with someone not drawn, and only 20 were between two drawn people.
  - **It does not outlive the act** (review T2). "Equal is unchanged" carries most fields forward, but a relation depends on the people's own acts. Any change to someone's `doing`, a removal, or an addition clears the recorded `together` unless the call restates it. Otherwise "John sits down" would keep a hug the record no longer has bodies for.
- **`where`** places a person: left, centre, right or background. It also anchors which portrait or crop goes to which body ("the woman from <image2>, on the left"). Without it the list's order is left to right, as the compiler does today (E1–E12).
- **`text`** is words to render, quoted exactly, never paraphrased, with optional placement and look ("on the shop sign, in gold serif"). Qwen-Image's text rendering is its strongest skill, and every vendor's guide treats text apart. Rare in chat (1 in 264), but a field makes "the owner's words, unaltered" checkable.
- **`who`** is resolved against the library, in this order:
  - an approved character's name or alias brings its portrait (new picture) or head crop (edit), and its description verbatim;
  - `self`, or the persona's own name, display name or folder name (as `cast_self` resolves it today), is the persona's linked approved character;
  - a real person (a friend, the owner) is a library character like any other, added to the library from photos the owner attaches (§4.1; owner, 2026-10-07: real people come in through the library, not straight from a photo into a scene);
  - a name of either kind followed by a separator and a description (`"Maya, a potter in…"`, `"Maya (self)"`) is that name: the library says how they look, so the words after it are left out, and the result says so (#756; read as a stranger, it lost the portrait, the reader's clothes and pose, and became "the viewer"). Without a separator (`"John's sister"`) it stays a description. A record written before #756 that holds such a person as a description is read as that character when a later call names them;
  - anything else is drawn from its own words, as an extra is today. That needs no separate field, and `extras` was never used.
- **Library names in the prose fields are checked** (review B2): `setting`, `light`, `camera`, `together`, a descriptive `who`, `wearing`, `doing`, `expression` and `retouch`. In `together`, a name of someone in `people` is expected and kept as written; a name of someone not in `people` follows the rule below. A name in a descriptive `who` resolves to that character. **Someone is drawn only when listed in `people`** (owner, 2026-10-08, §11 item 11), except on a new picture that lists nobody, which draws the library characters named in its `together`, `setting`, `light`, `camera` or `retouch`, up to the faces one picture draws (owner, 2026-10-09: the assistant chat asked for two characters, listed neither, and drew two strangers). Otherwise a library name in any other field, for someone not in the picture, is neither drawn nor refused. The image model reads "the viewer" in its place, since drawing them from words makes a stranger (E1), and the result says so. On a picture with no record the names are left as written, its people being unknown. A character whose entry did not load, named anywhere in the call, is refused.
- **`wearing`, `doing` and `expression` are prose** (§2.8). `wearing` is required for anyone the call introduces, and `doing` too unless `together` says what they do (a pose beside it drew a person twice, mecha-a3, 2026-10-08). `expression` is optional and separate from `doing`: an expression changes the face and is an edit of the picture, while a pose redraws the scene (§5.2).
- **The scene is recorded** for every picture drawn: per chat, outside the jail, in a store the harness writes (§6). That covers the assistant chat as well as personas, so there is one path, not a scene path and a no-scene path. Each field carries its origin (clean or untrusted), as `scene.rs` does now.

### 4.1 Real people, through the library

The owner can put a real person (a friend, the owner) in scenes. **They come in through the image library, not straight from a photo into a scene** (owner, 2026-10-07). The library's approval step is where the owner says who this is and that they may be drawn, once, instead of a face appearing in a scene on a run's say-so.

So far this has been used once: 41 attached images held 22 other real people's faces, 5 picture calls referenced them, and 1 added a person to another picture.

- **Adding them.** The owner attaches one or more photos of the person and asks for a library entry. `image_library_propose` stages a candidate from those photos. On the library page the owner approves it, gives it a name, and confirms the person has agreed to be in pictures. The entry is marked `real`. Nothing reaches a scene before that approval.
- **Several pictures per entry, one default** (owner, 2026-10-07). Any library entry can hold more than one portrait, real people and drawn characters alike: a front view, a profile, another day. One is the default, set on the library page, and the default is what every render uses today. Adding a photo to an existing entry is a candidate the owner approves, like any library change. Choosing a portrait to match a scene's angle is a later step; it needs its own measurement.
- **Picking the face in a photo.** When the owner adds a photo, RetinaFace finds the faces. A photo with one face uses it. In a group photo the library page shows numbered boxes and the owner picks one. A face under a minimum size (proposed 96 px, set by G4b) is refused there and then, before it becomes a portrait. This replaces in-scene `which` (reviews R3, R4).
- **In a scene they are an ordinary `who`.** The prose check and the budget apply as for any library character (§4). Their name, being a library name, can't collide with another.
- **How real people may be drawn is deferred** (owner, 2026-10-07: get the functionality working first, and think usage rules through carefully as a separate decision). See §14. The `real` mark is still recorded on approval, so that decision has something to act on, and so is a `minor` mark (§14): recording a mark is a fact, not a usage rule, and an entry with no mark cannot be told from one the owner affirmed as an adult, so a check §14 adds could not fail closed over entries approved before it.
- **Existing entries.** Entries already in the library that are real people need marking `real`. The owner marks them on the library page; nothing guesses.
- **Privacy.** The photos arm `private_data` when attached, and the portraits stay in the library store on this machine. Removing an entry removes its portraits, as `imagelib::remove` does now.
- **Measured before it ships** (§9, G4b). Identity from photos the owner adds has not been tested the way the existing portraits were (M1–M4). The render set is mecha-a3's design:
  - the owner's own photo, chosen by the owner, with the face at least 150 px, added as a library entry;
  - drawn as a new picture, beside a drawn library character, placed on a photo, and restaged, plus a 64 px small-face arm that sets the minimum size;
  - 3 seeds each, 15 renders, all neutral and clothed, judged by the owner on face-sized sheets.

## 5. The one operation: draw a scene, or change one

### 5.1 The model-facing call

```
image_generate {
  picture:  path        // the one picture being changed
  scene:    {...}       // a whole scene for a new picture, or the fields that change;
                        // scene.setting may be a photo: { photo: path } ("put her in this room")
  retouch:  "..."       // one small change to the picture itself: an object, a colour, a detail
  mask:     path        // the Edit modal's painted area, for a retouch
  size:     square | landscape | portrait
}
```

- **Retired inputs:** `prompt`, `cast`, `extras`, `edit` (`change`, `keep`, `face`, `camera`), `negative_prompt`, multi-picture `reference_images`, and `seed` (review S1; kept for the CLI and evals, off the chat schemas).
- **A photo's role is said by the call, never guessed.** `picture` is always the picture being changed ("this is her, make her smile"). `scene.setting: { photo }` is a room to put people in ("put her in this room"). Both of today's chats opened with this ambiguity. A `picture` with no record is therefore always the current picture (reviews B3 and N1). Faces cannot decide: RetinaFace found no face in 16 of 106 persona pictures, every one of which shows her from behind, bent over or from the waist down. So an old picture, an assistant picture carried over, or a photo of her made outside mecha (use case 11) is never treated as an empty room.
- **A picture's people can be unknown** (review N2). A no-record picture starts a record whose people are the ones the call declares. If the call declares nobody (a retouch, say), its people are recorded as **unknown**, never as none. A change that would redraw everyone (a restage) on a scene whose people are unknown is drawn as an edit of the picture instead, and the result says the scene's people are not known yet. Once a call declares them, the record knows them. **Unknown means unknown before the call** (owner, 2026-10-16): the call that first names a photo's people is an edit of the photo, never a restage from words, which redrew the owner's photo, clothes and hair and all. The people it names are who is in the photo, not people to add: only what the call says about them (clothes, pose, expression) is drawn, no clothes are made up for them, and naming them alone is no change at all, so it is drawn again as it is (or as its retouch says), with its mask kept. A room photo given in that same call ("put her in this room") is refused by name: it restaged the people from the library onto the room and dropped the owner's photo. Named first (a redraw of the photo as it is), the room can follow in the next call. A setting, light, camera or relation given in that first naming call is neither drawn nor recorded, and said: on that call one restated by habit cannot be told from one asked for, and recorded, it was restaged from on the next call, dropping the photo then. Given again once the people are known, it restages as asked.
- **The model never writes the image model's prompt.** The compiler does, in the measured forms (§2.5, E1–E12).
- **Equal is unchanged, and all-equal is a redraw.** On a picture with a record, a scene field equal to its recorded value is not a change, so the model's habit of restating everyone costs nothing. This retires both the `cast` versus `scene.people` overlap and the refusals between them. But the record holds what was asked, not what was drawn. A call that changes nothing at all ("she's still standing", restating `doing: "sitting"`) is therefore a **redraw** of the scene at a new seed, never "no change" and never a refusal (review B4). Era-A panel re-calls were mostly this kind of second attempt: 14 of 41.
- **One retouch, in words.** It is the only free text that addresses the picture itself. The tool writes the #408 keep form around it.

### 5.2 What each call becomes

The planner reads the call against the picture's record and picks one render. Nothing rewrites the call into another shape.

| Call | Render |
|---|---|
| no `picture`; a whole scene | **New picture.** Library portraits, the E1–E12 compile, a new seed (or, on the CLI and in evals only, the call's). |
| `scene.setting` is a photo; a scene with people | **Place on the photo.** An edit of the photo with each person's head crop and description (M1). The photo becomes the scene's setting. |
| a `picture` with no record | **The current picture.** Edited as any recorded picture is, with its record started from the call; its people are unknown until a call declares them, and a restage of unknown people is drawn as an edit (reviews B3, N1, N2). |
| a change to someone's pose or place in the frame (`where`, a swap of positions included), the camera, the setting, the light, `together`, the style, or a removal | **Restage.** Everyone drawn afresh on the scene's setting, at the base picture's seed (§2.6): an edit of the setting photo with crops when the setting is a photo, a new picture from the setting's words when it is words. |
| a change to someone's clothes, someone's `expression`, someone added, or `text` | **Edit of the picture,** with the crops of the people it changes, in the #408 keep form. Clothes come back unchanged elsewhere 100% (correct for this case). An expression is an edit of the face, not a restage (review S2). |
| `size` alone, on a recorded picture | **Redraw** at the asked shape, at a new seed, as the nothing-changed row (it is that row with a shape): `size` is not a scene field, so it changes nothing in the record, and a render at another shape is a new latent. A restage or redraw with no `size` keeps the picture's shape (§2.6: the base seed holds the room only at the same latent size). A restage that also names a `size` is drawn at a fresh seed, since at another latent size the base seed cannot hold the room. |
| nothing changed at all | **Redraw** of the scene at a new seed (review B4); the same render as Regenerate (§5.4). |
| `retouch` (with or without `mask`) | **Retouch** of the picture, in the #408 keep form; masked as today. |

**Budgets, as measured:**
- **An edit-shaped render carries the canvas plus up to five face crops** (`EDIT_REFERENCE_BUDGET` 6, up from 3). **Provisional (owner, 2026-10-07): start with C5 and revisit after a closer look at the sheets.** The owner wants up to five people, though usually one to three. Because the budget is a cap, one to three people cost what they did. Five people on a photo, in one pass (C5), kept the room, with faces "mostly really good, a few of Luke's drift"; about 240 s. Two passes (S5) shifted the first three. Before it, mecha-a3's three-person set put three library characters on an owner photo, 3 seeds per approach (evidence §F):
  - **C3, canvas plus three crops:** kept the owner's actual room. All three approaches placed the three people correctly, and face identity was close across them.
  - **RN3, portraits with the photo as material:** recomposed the room.
  - **W3, the room in words:** drew a different room every time.

  The owner's verdict (2026-10-07): C3 keeps the scene, RN3 is close with some distortions, and W3 is clearly not the same room. The cost is time: about 150 s against about 46 s at three people, and about 240 s at five. The owner chose scene fidelity, so one budget serves every edit-shaped render: placing on a photo, restaging on a photo setting, adding someone, and clothes.
- **A new picture carries up to `MAX_CAST` 5 portraits** (up from 4; five whole portraits with the room in words drew all five correctly, 3/3).
- **A scene keeps up to 10 people** (`MAX_PEOPLE`, twice `MAX_CAST`); people without library entries count here, not against the face budget.

A change that does not fit falls back before it refuses (review S4):
- **On a words setting,** a restage is drawn as a new picture from the words at the base seed, with up to `MAX_CAST` portraits. (Since 2026-12-12 one whose count of people is over is drawn again at fresh seeds, and the base-seed render is kept unless a later one counts right: `ARCHITECTURE.md` §Image generation, "A new picture is counted after it is drawn".) Under C5 an edit and a new picture both hold five faces, so there is no case where a words restage fits one and not the other; the fallback that mattered at the old budget of 3 (a restage needing more faces than an edit held) cannot arise, and more than five faces are refused on either setting.
- **On a photo setting,** up to five people with faces are drawn in one pass (C5). More than five are refused in the scene's own terms, naming them.
- **A person without a library entry** costs no budget; they are drawn from words.

**Seeds:** the model does not send seeds (§5.1). An edit-shaped render samples fresh (#306). A restage reuses the base picture's seed. A redraw takes a new one. The seed actually drawn is recorded, so a redraw always differs.

### 5.3 The edit panel: the harness extracts, the persona replies

A panel press is the owner's instruction to the image model, not something said to the persona (`persona/edit.rs`'s own doc). So:

0. **The persona's safety check runs first,** the same `safety::keyword_hit` crisis check a persona turn meets before any model, gated the same way on the persona's crisis switch (review S6). A panel press is never a door around it.
1. **The owner's words plus the picture's record go through a one-shot extraction,** a `quarantine::QuarantinedPass`: the record's fields may carry untrusted origin, and that type holds "no tools, no history" structurally rather than by convention. It has no tools and no history, and is constrained to the scene-change schema: `scene` fields plus an optional `retouch`, with **no `kind` discriminator** (§2.7: clothes need an obvious home, which is `people[].wearing`). A change of look is `look`, in the owner's own words, and code makes it a change: a look the library holds is that `style` (spelled as names are, a trailing "style" or "look" dropped), and any other look joins the setting in words, except over the owner's photo, where words would replace it and the change is refused naming the way on. The reader copies a look faithfully, but given `style` it picked the nearest name for a look the library lacks, and a setting-restating clause leaked into unrelated asks (mecha-a3's G605, 2026-10-08, #605). The request carries the approved, unlocked style names (not private, the owner's ruling of 2026-10-08).
2. **The extracted call is dispatched through `Agent::dispatch_one`** (#592). It goes through every gate a model call meets, with its own call id, inline. `dispatch_one` takes no job seat itself; the seat is the chat's live run, and the panel handler marks the turn live (`ps.live`) before the extraction starts, since no model call does it on this path (step 3's obligation): while the panel's turn is live, another message to the chat is a steer, not a turn, so no model call of that chat can start a picture beside it, and a picture still out from an earlier turn refuses the dispatch as busy. The caller records the taint (`Record::Taint`), since `dispatch_one` writes no session file.
   - **The extraction's output takes the record's origin.** It read the record, so a field it re-words is not the run's own words. When the record's origin is untrusted, the harness arms the conversation untrusted before the dispatch, so every field the call sets is stamped untrusted (`scene::Origin::of`), and a re-wording never launders an untrusted setting clean. Equal-is-unchanged alone protects only a verbatim restatement. A unit test pins it: an untrusted record's panel edit lands untrusted.
3. **The history records one fact,** a `HarnessPicture` record: "Picture X was changed into Y: <the typed change>". The card shows the new version from it.
4. **The persona replies in a line or two,** in its own voice. That reply goes with `tool_choice: "none"`, not with the tools removed: on llama-server, removing them re-sent the whole context (12,277 tokens against 4 measured), while `tool_choice` kept the cache (review S5). That measurement is the local server's; Anthropic's caching rules list a `tool_choice` change as invalidating cached message blocks, so on that path the closing request may re-read the history, and the cache lens reports it as a surface change, not an unexplained drop. It carries no edit note, and G3's calls-as-text check covers it.
5. **"Try again" is a redraw, not a failure** (review N3). An extraction that comes back empty, or restates the record, on a recorded picture means the owner wants another attempt. It is drawn as a redraw at a new seed (§5.1), and the card says it was drawn again.
6. **An extraction that fails is said, never dropped and never retried in a loop** (review S7). Only these are failures: a 400, unparsable or schema-invalid output, or a name the library does not hold. The card says the edit was not understood and why, in a line, and nothing is drawn. G1 counts it.
7. **A dispatch that the tool refuses is said the same way.** A schema-valid extraction can still meet the tool's own refusals: a library entry that did not load, named anywhere in the call (§4), more than five faces (§5.2), or the chat's picture seat busy (§5.5). A library name in prose for someone not in the picture is not one of them: it is "the viewer" (§4). With no model left on this path to read the refusal, the card shows the tool's sentence as the edit's result, and the `HarnessPicture` records it as not drawn. The persona then replies in a line under its own closing note, which says the change was not drawn and points at the reason in the turn; replying keeps the turn's shape (the owner's message answered), and a failed edit is still said by the card. G1 counts a refusal for shape against the extraction.

This removes the panel loop at its source (§2.9), because the persona never makes the call. It also removes the model's field choice for the turns where it chose wrong. Typed requests in chat ("draw us at the beach") still go through the persona model, with the one-shape schema (§5.1).

**A face on a painted region (owner, 2026-10-16).** A region can carry a picture the owner dropped, pasted or picked on its row in the modal. The page uploads it to the chat's `inbox/` beside the region index and sends its path as the region's `reference`; like regions, the field is the harness's alone, never in the model's schema. A region whose words name exactly one approved library character and are about a face ("Maya's face", not "Maya's shirt"), and carries no picture, takes that character's face. When any region has a face:

- **The face is a tight crop** (`face::anchor_crop`): of the dropped picture when the detector finds a face in it, else the whole picture goes as a look ("take the look from `<imageN>`"); of the character's `face` reference when it has one, else its portrait. It rides after the outlines, and the prompt adds "In the {colour} outline, take only the facial identity from `<imageN>`, nothing else."
- **The picture is sampled unmasked and laid back through the paint.** Sampled inside the mask, the original face pulls back through the noised source. Outside the paint nothing is drawn. The references go at the unmasked size only when every painted region takes its change from a reference of its own; a region with none is drawn from the canvas, which keeps its full size (#601).
- **The result says where each face came from** ("The magenta region was given the face from inbox/…"), and a face that could not be had is said, never silently drawn without.

Measured on the owner's full-body photo and a crop of the face wanted, two seeds each, ArcFace against that crop (`mecha imagelib face compare`): the edits before this, which sent no face, .10–.25; the face crop sampled inside a head mask, .40–.52; sampled unmasked and laid back through it, .79 and .85 (two seeds), and .81, .81, .81 and .85 for the request exactly as the engine sends it (outlines included; the last two with a keep sentence), every pixel outside the paint the original's and no visible seam. A crop of the character's portrait carried its hair as well as its face, which a `face` reference cut tight avoids.

### 5.4 Regenerate (R8)

The same scene, a new seed, the same render plan. It goes through `dispatch_one` and is recorded as the panel's fact with the change `REDRAWN` (`persona::edit`); the card carries `version_of`, the picture it is a version of. The card shows versions ‹ 1/2 ›, and the version showing is the one Edit and Regenerate build on. R8's ruling stands. R8-2's call reconstruction (#593) is not needed, because the scene is the record. #593 is closed unmerged.

### 5.5 A run makes at most one picture

Two rules (review B1).

- **Structural, in every chat.** A deferred job of a tool already started in a run is never started again in that run. The agent loop enforces this on the deferred job's tool name, not the model, and not a refusal string. The closing lines are the picture's own today, because `image_generate` is the only tool that defers; a second deferred tool brings its lines through its job (`DeferredJob`, as its busy text already does), never as new text in `agent.rs`. The assistant keeps working after drawing (it went on to `image_view`, `shell` or `fs_read` in 43 runs), so its run is not ended.
- **The clean end fires on the first repeat call** to that tool. The repeat is not run: its `tool_use` gets a refusing `tool_result` ("Not run: … already started in this run"), so every call is still answered. The next request then goes with `tool_choice: "none"`, the turn's note once, and "the picture is on its way; answer in a line" as its last note. That combination was measured clean 5/6. In a persona chat it fires right after the picture is queued, because nothing after the picture is the persona's job.
- **A busy refusal** (an earlier turn's picture still drawing) closes a persona run, with a line that says this turn's picture was not started. Any other run keeps working after one and closes on a retry of the refused call. A picture this run started is always the fact said first.
- **The backstop:** a reply that is only a tool-call block is replaced, never shown.

**Retired:** `REPEAT_REFUSED` and `REPEAT_IN_FLIGHT`, which never fired in any session.

**LoopGuard stays as it is.** It is generic, not an image guard, and by design it never counts a call the harness refused — the approver, a hook, a policy, the interlock (the `refused_by_harness` filter on the trace's `denied` flag; review of #448: "that is the harness working"). The queue's busy refusal is one of those, which is why it never stopped a picture loop; the rules above close that loop for pictures without touching the guard. Whether the guard should also count harness refusals, for every tool, reverses #448's rule and is the owner's question (§11 item 8), not part of this build.

## 6. The record

- **Where:** one scene store per chat, outside the jail, harness-written. Records written before the redesign still read: the old `place` as the setting (its `picture` kind as a photo) and a person's `name` as a library `who`. Their people are unknown, since the mark postdates them, so a pose change on one is an edit, never a restage with nobody.
  - **Persona chats** also write the content-hash index, so a picture carried into another chat is found by its bytes (`IMAGE-SCENE-DESIGN.md` R3). A new chat starts with no scene, and a new picture keeps nothing from earlier ones (R10, 2026-10-27, which retired the persona's latest).
  - **Incognito** keeps its copy in the room and never writes back (R9).
- **What:** the scene, with origins per field. The place is the setting only (§4). Plus the picture's hash, its seed, size, render plan and the library versions used.
- **The scene note** (`scene::note` in each persona run's notes) stays, for typed turns, which still have the persona choosing the call. Its stems and origin rules stand. With the setting recorded as the setting only, it no longer carries an old pose, and G3 covers it (review S8).
- **The manifest** in the jail keeps only what the owner-facing doors read: the image path, the call id (orphan repair), the seed and the cast names and versions (save-to-library), the route, the crops and the layout reading, plus a pointer to the scene by hash. A run can write the jail, so nothing reads a scene back out of a manifest, and where the manifest and the record disagree the record wins. The cast names there only prefill save-to-library's form, whose save crosses the owner.

## 7. What stays

- **Renderer:** the ComfyUI backend, the fixed graph with values only, loopback only, preflight, trail and temp deletion, interrupt-this-job, idle unload, and the memory guard.
- **Jail:** `read_references` (O_NOFOLLOW, regular files only, sniffed types, size caps), `fit_reference` (upright, EXIF stripped), and `save` (create-new, never overwrite).
- **Masks:** `prepare_mask`, compositing, and the Edit modal.
- **Faces:** face crops (`face.rs`, RetinaFace, the crop cache) and the library's compile templates (E1–E12), driven by typed people instead of `cast`.
- **Jobs:** the deferred job, one per chat, late landing, Stop semantics, orphan repair, and the picture clock.
- **Library:** the library, its approval and lock, `image_library`, `image_library_propose`, `image_library_reference` (2026-10-14), `persona_propose`'s character link, and the library page and save-to-library.
- **Other tools and pages:** `image_view`, incognito image handling, the card, Download, and the call screen's picture slot.

## 8. What is retired

| Retired | Why |
|---|---|
| `prompt`, `cast`, `extras`, `edit`, `negative_prompt`, multi `reference_images` | §3: unused, or replaced by the one shape |
| the router that rewrites a `scene` call into an edit or prompt call (~530 lines) | the planner draws directly (§5.2) |
| the edit cast-merge block: record merge, `left_out`, the six-way `people_from`, the waiver (~660 lines) | equal-is-unchanged plus one record (§5.1, §6) |
| `cast_self`'s duplicate and possessive refusals (~380 lines) | `self` is a `who` value, resolved from the persona's names as before (§4). Only the name resolution is kept. |
| the name guard's retry skeleton and "split the scene" (~160 lines) | replaced by the rule of §4: a name resolves in `who`; elsewhere, for someone not in the picture, it is "the viewer", never drawn and never refused |
| the foreign-scene placeholders and blanking | the manifest no longer carries a scene (§6) |
| near-copy advice, strikes and library-redraw advice | restage replaces the chains they were warning about. The layout number stays as a fact in an edit-shaped render's result line, stated without advice (review Q1). |
| `same_layout_as`/`original_of` | the one-hop lineage is unneeded under restage |
| `REPEAT_REFUSED`/`REPEAT_IN_FLIGHT` | never fired (0 in all sessions); replaced by §5.5's structural rule |
| model-sent `seed` | 177 of 211 copied an earlier result's seed, the "same picture again" habit (§3) |
| `demote_unknown` | a non-library `who` is drawn from words directly |
| the panel note telling the persona which field to use | §5.3 |

Estimated net: roughly 1,700–2,000 lines of `imagegen.rs` deleted, with the tests that measured the retired seams. The remaining tests are rewritten against the one shape.

## 9. Acceptance gates

mecha-a3 runs these on each implementation branch, on the branch's own tool surface and notes. A failure on any gate blocks the merge.

| Gate | Pass | Proposed threshold |
|---|---|---|
| **G1 panel extraction correctness** (replayed real panel turns plus controls: clothes, expression, camera, object, add someone, owner photo as setting, a two-person relation, a swap of positions, and an off-camera relation) | the typed change is right; failures said on the card. A relation may land in `together` or in a `doing`; only a contradiction or a lost relation fails (review T3) | ≥ 90%, and **0** refusals for shape |
| **G1b typed turns** (replayed typed picture turns through the new schema) | the call the persona makes is right | ≥ 90%, and **0** refusals for shape |
| **G2 the wanted call still happens** | request 1 of every replayed picture turn calls the tool; no reply narrates a picture without one | ≥ 95% |
| **G3 one picture per run** | 0 calls written as text shown; 0 empty replies (at most one started is a unit test, below, not a gate) | 100% |
| **G4 renders, the owner's eye** (face-sized labelled sheets, ≥ 3 seeds each) | restage pose right, room held across restages, identity holds; words setting and photo setting; and a five-person arm on a photo (a canvas plus five crops), where Luke-style drift is watched | owner's verdict |
| **G4b a real person through the library** (§4.1) | the same real person, added to the library from the owner's photo, drawn new, beside a drawn library character, placed on a photo, and restaged, plus a small-face arm; ≥ 3 seeds each | owner's verdict |
| **G5 after deploy** (first real chats) | pose and camera changes go through restage; restages pass the owner's eye; edit-shaped renders that should move something (adding a person, placing on a photo) are not near-copies; no runaways | restage share ≥ 90%; edit-shaped near-copy ≤ 30%; runaways 0 |

**The harness's own claims are unit tests, not gates.** One job per run, taint through `dispatch_one`, origin under equal-is-unchanged, incognito's scene kept in its room and never in the mecha home (`only_the_served_chats_stamp_a_scene_slot`; R9 holds by that test now that the assistant has a store), every field counted in a scene's origin (`Scene::origin` names each field, so a new one is a compile error), and an extraction failing closed on a name the library does not hold are deterministic: each step names the tests that failed on the behaviour before it (step 2's, for example, in #596: `two_calls_in_one_turn_say_the_picture_is_on_its_way`, `a_steer_on_the_closing_turn_stays_queued`). The gates above measure what only the model and the owner's eye can.

**Open measurement, not a merge gate:** the head crop on new pictures (`IMAGE-SCENE-DESIGN.md` §8.1). New pictures keep the whole portrait at 512² until it passes on the owner's sheets for each path (§11 item 5).

## 10. Build order

Each PR goes through its review loop, then a3's gates, then the owner's merge word.

1. **The scene schema and the planner, with the retired inputs deleted.** This covers the record per chat (§6), equal-is-unchanged, place as the setting only, seed reuse, and the refusals in scene terms. It is the big one.
2. **One picture per run** (§5.5). **Built: #596, merged 2026-10-08.** It added `ToolChoice` to `CompletionRequest`, rendered by both providers (`"tool_choice": "none"` and `{"type": "none"}`). A provider added later must render it or refuse the request, never drop it: a dropped `tool_choice` costs the clean end (the structural rule still refuses a second picture), and a guard that silently stops working is the shape this repo refuses.
3. **The panel through extraction plus `dispatch_one`,** and the `HarnessPicture` record (§5.3). **Built: #598, merged 2026-10-08.** The record is the fact in the owner's turn (`persona::edit::fact`), not a type of its own.
4. **Regenerate** on the same record (§5.4). **Built: #616, merged 2026-10-09** (the server half: `PanelEdit.redraw`, the fact's `REDRAWN`, the card's `version_of`); the page's versions are step 5.
5. **The web:** versions on the card, and Edit and Regenerate on the version showing. **Built in the persona chat** (`pictureVersions` in `web/src/lib/picture.js`): a card whose `version_of` names a picture higher up shows on that picture's card, following a chain of Regenerates back to the first picture, and its own place in the chat says "drawn again" with a Show that steps the card to it. A `version_of` naming a picture the transcript no longer shows leaves the card standing alone. Regenerate is disabled while a run is live, since a message into a running turn steers it as text alone. `version_of` comes live too, on the harness's own call (`WireEvent::Tool`, marked by `persona::edit::redraw_of_call` on a `harness_` id), so the card folds as the stream draws it, with no re-read. **The call screen has Regenerate too** (owner, 2026-10-10: a spoken call turn). A call's turns reach the server as words through the voice worker, so the page registers the redraw first (`PersonaChats::call_regenerate`, only with a call placed) and says the line it is given (`persona::edit::regenerate_line`) into the call. The spoken turn that says it takes the registration, the harness draws, and the persona answers aloud. The words bind the turn and grant nothing: unregistered, they are words, and a registration whose line the page could not say is withdrawn. A redraw is the one edit a spoken turn carries. It renders under no run token, because a barge-in cancels the run and talking never stops a picture (ruling Q2, 2026-10-05): the owner's words wait for it. A hang-up does not stop it either; the picture lands in the chat (owner, 2026-10-10: "It should finish and land in chat"). **The assistant's chat has Regenerate too** (owner, 2026-10-10): its send takes `regenerate` (a picture path), and the run task draws it through `dispatch_one` before `run_in`. That is #616's draw, without the panel: the fact is kept in the owner's turn, the model replies under a closing run in the chat's own terms (`REDRAW_DONE`: it has no edit panel), and the card carries `version_of`. A Regenerate into a running turn is refused (409), never folded in as a steer. The page's card is the persona chat's. **Painted regions there too** (owner, 2026-10-16: the chat's edit modal as the persona chat's): the modal opens in regions mode, and a send that painted any carries `regions` (`{picture, mask, regions}`), drawn by the same run-task path as a Regenerate with `persona::edit::regions_call` and closed on `DONE`/`NOT_DRAWN`. Regions cannot go as words, since the model's `image_generate` schema has no field for them. Nothing painted still asks the model in words, as before. Regions into a running turn are refused (409), and the modal keeps the work. **Continue there too** (owner, 2026-12-08): the button sits beside Edit, and a typed message under it carries `continue` (`{picture, words}`). The words go through the persona chat's own reader (`persona_chat::words_change`, the §5.3 extraction) on the chat's model, which an incognito chat holds to a local one, and the run task draws the change it reads before the model replies, closed on `DONE`/`NOT_DRAWN`. A Continue into a running turn is refused (409), and the page gives the words back. Only the button came over: a typed turn in this chat still lets the model name an earlier picture itself, since R11's `BuildOn::Nothing` half (`IMAGE-SCENE-DESIGN.md`) is a separate decision for this chat, not yet taken.
6. **Real people through the library, and several portraits per entry** (§4.1), after G4b passes. This step covers adding people from photos on the library page, picking a face in a group photo, the minimum face size, the `real` and `minor` marks and the default portrait. Usage rules are not part of this build (§14). **Ruled 2026-10-07: get it working first, with no restrictions; step 6 is not held for §14.**

7. **Layers for touching scenes** (§15), behind a per-persona switch, offered once §15.7's gate passes. **Built: #625 (the switch) and #626 (the pipeline), merged 2026-10-10,** after the owner took the gate's result and offered the switch (§15.7).

Steps 1 and 2 are independent and can run in parallel lanes.

## 11. Questions for the owner

1. **Record the scene for the assistant chat too** (§6)? **Ruled 2026-10-07: yes, one path.**
2. **The scene's fields** (§4, after the survey in §13): `setting`, `light`, `camera`, `style`, `together`, `text`, and per person `who`, `where`, `wearing`, `doing`, `expression`? *Owner, 2026-10-07: research how other image tools structure their inputs before ruling.* The survey added `together`, `where` and `text`. It confirmed `camera` absorbing shot size and angle, `light` absorbing mood and colour, and the compiler (not the model) writing the keep list on edits. Rendered words go in `text`, never in `setting`. **Ruled 2026-10-07: this set.** `light` covers mood (79% of what prompts carried beyond people), `camera` covers framing (11%).
3. **Close #593 unmerged** (§5.4)? **Ruled 2026-10-07: closed.**
4. **The thresholds in §9.** **Ruled 2026-10-07: accepted as proposed.**
5. **Crop or whole portrait on new pictures** (§2.1)? **Ruled 2026-10-07: the whole portrait until `IMAGE-SCENE-DESIGN.md` §8.1's crop measurement passes on the owner's sheets**, as for R1.
6. **Seeds off the chat schemas** (§5.1)? **Ruled 2026-10-07: off;** every seed reuse that helps is the harness's.
7. **Up to five people** (§5.2)? **Ruled provisionally 2026-10-07: C5,** a canvas plus five crops in one pass; the owner may revisit after a closer look. The budget is one constant.
8. **Should LoopGuard count harness refusals** (§5.5)? **Ruled 2026-10-08: no change.** The owner's aim is a design that needs no loop-blocking function for pictures, and this one has it: one picture per run is structural (§5.5), so the picture loop is closed where it starts. LoopGuard stays as it is, a generic backstop for every tool, under #448's rule that a call the harness refused never counts.
9. **Structured output for the extraction** (§5.3 step 1)? **Ruled 2026-10-08: on.** `structured_output = "llama_json"` on every provider served by the router. mecha-a3's baseline on the first extraction build measured it right on 63 of 83 labelled real cases with the schema, and 35 without; after the reader's fixes, 67 of 82 (82%) and 65 of 83 (78%). That is below §9's 90% bar; mecha-a3 passed G1 for merge on its reading that the remaining misses are label ambiguity between clothes and pose (an action like undressing reasonably lands in `doing`), and the owner may weigh those cases by eye. The other one-shot passes on those providers (the crisis judge, triage) send their schemas too.
10. **Rewrite old-shape image calls in existing chats' history** (mecha-a3's send-time view)? **Deferred 2026-10-08.** With the planner absorbing over-filled fields, edits in chats holding old calls already scored 33 of 35 (G1b, H0), and the owner ruled out backwards compatibility. See §14.
11. **A name the persona uses for the owner is also a library character** (mecha-a3's G1b: every refusal was the persona writing "…with Luke watching", and the library holds a `luke`)? **Ruled 2026-10-08: someone is drawn only when listed in `people`.** A library name in the other words is "the viewer" to the image model (§4). **Narrowed 2026-10-09:** a new picture that lists nobody draws the characters its words name (§4). The owner and the `luke` entry may be treated as the same person.
12. **Queue a picture asked for while another is drawing, instead of refusing it** (mecha-a3)? **Ruled 2026-10-08: no;** it is refused, as §5.5 has it.
13. **Layer restages too** (§15.2)? **Ruled 2026-10-10: no;** a restage draws in one pass. Restages were 2 of the 18 recorded touching calls, and layering one would give up the room its base seed keeps.
14. **A failed finish delivers the placed composite** rather than redrawing in one pass (§15.5)? **Ruled 2026-10-10: no;** a failed finish falls back to the single pass like every other step. The finish failed in none of the 16 layered calls of the wide pass (0 of 37 finish passes across all of mecha-a3's runs, seeded repeats included; §15.7), so keeping the composite would serve a case not yet seen.

## 12. Review and how each point is met

mecha-a3's review (local `REVIEW-IMAGE-DESIGN.md`, with new measurements in the evidence file's §F) raised 4 blocking findings, 9 shoulds and 5 questions in round 1, 1 blocking finding and 2 shoulds in round 2, 2 blocking findings and 3 shoulds in round 3 (§4.1), and 3 shoulds and a doc point in round 4 (§13), with nothing blocking. Each is met above:

| Point | Met in |
|---|---|
| B1: the forced end breaks the assistant; LoopGuard is generic | §5.5, split into two rules; LoopGuard unchanged; counting harness refusals was ruled out on 2026-10-08 (§11 item 8) |
| B2: retiring the name guard reopens E1 through prose fields | §4, every prose field checked; `who` resolves names and the persona's names |
| B3, N1: a no-record picture is not an empty room, and faces cannot tell | §5.1 and §5.2: the call says a photo's role; a no-record `picture` is always the current picture |
| N2: no people is not the same as people unknown | §5.1: unknown people are recorded as unknown; a restage of them is drawn as an edit |
| N3: an empty or restated extraction is "try again" | §5.3 step 5: drawn as a redraw |
| R1: consent; a real face in sexual pictures | §4.1: real people come in only through the library, where approval confirms consent. How they may be drawn is deferred to §14 (owner's ruling) |
| R2: labels colliding with library names | §4.1: moot: a real person's name is a library name |
| R3: small faces | §4.1: a minimum face size, proposed 96 px, set by G4b's small-face arm |
| R4: group photos | §4.1: the owner picks a numbered face on the library page |
| R5: per chat, and deletion | §4.1: moot: a real person is a library entry, removed with its portraits |
| T1: `together` with one person drawn | §4: folded into that person's `doing`; an off-camera control in G1 |
| T2: a stale relation | §4: a change to the acts clears `together` unless restated |
| T3: G1 and relations in either field | §9, G1 |
| T4: `where` (positions in 38% of calls with two or more people) | §4: `where` per person, also anchoring which portrait or crop goes to which body |
| T5: text in `setting` and in `text` | §4: `text` holds rendered words; `setting` excludes them |
| B4: equal-is-unchanged makes "try again" a no-op | §5.1 and §5.2: an all-equal call is a redraw at a new seed |
| S1: model-sent seeds copy earlier ones | §5.1 and §8, seeds off the chat schemas |
| S2: `doing` conflates pose and expression | §4 and §5.2: `expression` per person, an edit of the face |
| S3: use case 4 dropped | §4.1: a real person, first-class, through the library (approval is consent), its portraits in the library store, and its own gate (G4b) |
| S4: budget refusals are round trips | §5.2: fall back before refusing. Measured: a canvas plus three crops keeps the scene, and five held in one pass (C5, the owner's provisional ruling), so `EDIT_REFERENCE_BUDGET` is 6 references; more than five faces on a photo are refused |
| S5: `tool_choice` for the reply | §5.3 step 4 |
| S6: the safety check on the panel path | §5.3 step 0 |
| S7: extraction failure | §5.3 step 6 |
| S8: the scene note | §6, kept for typed turns |
| S9: `place` is wrong for a logo | §4: `setting` covers the whole subject without people |
| Q1: near-copy as a fact | §8: the layout number stays in the result line |
| Q2: the assistant record | §11 item 1, with B3's classification |
| Q3: `light` | §4 and §11.2 |
| Q4: the G5 metric | §9 |
| Q5: a typed-turn arm | §9, G1b |

## 13. How other image tools structure their inputs (survey, 2026-10-07)

The owner asked for a survey before ruling on the fields. It covered the official guides of FLUX.2 (whose model is trained on JSON prompts), Google's Gemini image and Veo, OpenAI's image API, Midjourney's parameters, and Qwen-Image's own prompt rewriter, README and edit model cards. It also covered the research on relations between people (InteractDiffusion, LAION-SG, T2I-CompBench) and ComfyUI's regional prompting.

- **What every guide has, and this design already has:** a subject and what they do, a setting, light and mood, the camera, a style, and the aspect. Qwen-Image's own example for people runs in nearly this design's order: who, wearing, pose, setting, light.
- **Added from the survey:**
  - **`together`, for relations.** Research represents interaction as a subject–action–object triple, and the benchmarks single out relations as a weak point. Products put relations in prose. One prose line naming the people is the portable form.
  - **`where`, for placement.** FLUX.2 has a position per subject, and Qwen's rewriter adds a position when one is missing. It fights attributes bleeding between people, and anchors each reference to a body.
  - **`text`, its own field.** Every vendor treats rendered text apart: quoted, exact, with placement and look.
- **Consolidated:**
  - **`camera`** carries shot size, angle, framing and lens. Veo's "composition" and Gemini's "shot type" are both framing, so there is no separate composition field.
  - **`light`** carries mood, time of day and colour tone, which is Veo's "ambiance". FLUX.2's hex colour palette is for brand work and is left out.
- **Edits: change, preserve, and the role of each reference.** Every vendor's edit guidance converges on three parts:
  - what changes ("change only X");
  - what stays, restated each time;
  - which reference plays which role.

  Here the model sends only the change. The compiler derives the keep list from the typed fields the change did not touch (identity, clothes, setting, light, framing), which is the structural form of "repeat the preserve list". It names each reference's role (canvas, crop of whom), as it does now.
- **Left out of the model's schema:** negative prompts (FLUX.2 doesn't support them; Qwen-Edit recommends a blank), seed, steps, guidance and quality knobs, exact lens numbers (OpenAI calls them "cues, not a guarantee"), per-person boxes (they need trained adapters Qwen-Image does not ship), and fine aspect ratios.
- **Noted for later, not in this build:**
  - outpainting, re-framing a picture to another shape, which Qwen has a template for and would be a separate operation;
  - pose-from-photo and garment-from-photo reference roles (Qwen-Image-Edit-2509);
  - Qwen-Edit works best with 1–3 input images. The edit budget allows a canvas plus five crops (six), past that range and slower (about 150 s at three people, 240 s at five). The owner chose it on the three- and five-person measurements because only it kept the scene (§5.2). Two people or fewer stay inside the range.
- **Not measured anywhere found:** whether JSON-shaped prompts help Qwen-Image. Qwen's own tooling compiles everything to prose of 200 words or fewer. That supports this design's typed fields compiled to prose by the tool.

Sources: docs.bfl.ai (FLUX.2 prompting, JSON prompting); developers.googleblog.com and ai.google.dev (Gemini image); developers.openai.com (image prompting) and the OpenAI cookbook (input fidelity); docs.midjourney.com (parameters); github.com/QwenLM/Qwen-Image (`prompt_utils.py`, README); huggingface.co/Qwen/Qwen-Image-Edit-2509; arXiv 2312.05849 (InteractDiffusion), 2412.08580 (LAION-SG), 2307.06350 (T2I-CompBench).

## 14. Deferred: usage rules

The owner deferred decisions about how pictures may be used (2026-10-07). The functionality comes first, and usage rules are to be thought through carefully as their own decision. Recorded here so they are not lost:

- **Real people.** Whether, and how, a library entry marked `real` may appear in nude or sexual pictures. mecha-a3's review R1 and the lead both recommended never, held in code. The proposed shape: a prose check before render, the compiler stating them clothed, and a local image-safety classifier on the output. No classifier is in the tree yet.
- **Minors.** The library holds an entry described as 16. The proposed rule: a `minor` mark on library entries, set by the owner, and set automatically for any proposed entry with an age under 18. A marked entry is never drawn nude or sexually, under the same three checks, and possibly never in a persona chat whose chats are sexual. The image model here is local with no guard of its own. **Ruled 2026-10-07: that entry is left out of all tests.** mecha-7e and mecha-a3 also will not generate such content.
- **Existing entries.** Which current library entries are real people or minors; the owner marks them.
- **Old-shape calls in existing chats** (deferred 2026-10-08, §11 item 10). Chats from before the redesign hold `image_generate` calls in the retired shapes, and the model imitates its history. mecha-a3's measurement: edit turns 19 of 35 right before the planner absorbed over-filled fields, 33 of 35 after, against 35 of 35 in a fresh history. A send-time view that rewrites those calls into the new shape would close the rest; it is a compatibility layer, so it waits on a ruling.

## 15. Layers for touching scenes (owner, 2026-10-10)

Owner rulings, 2026-10-09 and 10:

- **"Let's build the layer pipeline."** By eye, the owner found the layered composites "the best in terms of instruction following and generating a coherent scene with minimal distortions". The single pass was not enough.
- **No older models.** No Qwen-Image-Layered: Qwen-Image 2.1 returns one flattened picture, and the layers are built here.
- **A per-persona setting decides the route,** before generation, so the layers exist and are kept. The model never chooses the pipeline.

mecha-a3's measurements are local (`QWEN-PROMPT-GUIDE-REVIEW.md`, the layers sections). Its design note is `LAYERS-PIPELINE-DESIGN.md`, also local, and this section follows it with a3's two later changes (15.3).

### 15.1 The switch

- **"Touching scenes: precise (slower)", per persona, off by default.**
  - It lives in the persona's `state.toml`, under an `[image]` table, as the first per-persona image setting. The assistant chat has no persona settings, so it never layers.
  - **Only the owner sets it**, from the persona settings page's own route, as with the avatar framing. No tool sets it. Other writers of `state.toml` (`persona_propose`, the lock, a version) rewrite the file whole from the `State` they loaded, so each carries the switch through unchanged.
  - **Read leniently**, as `frame` is, through a `deserialize_with` reader of its own (`lenient_image`, after `lenient_frame`). `#[serde(default)]` alone would not do: a malformed `[image]` table fails the whole file, and a `state.toml` that does not parse loads as unapproved. An unknown value is one pass, and a damaged table reads as the defaults. Because every writer rewrites the file whole from what it loaded, the next ordinary write keeps that default: a damaged switch is lost, not ignored for a turn. That is the cheap direction, one pass and never anything unsafe, and the owner sets it again from the settings page.
- **Read fresh every turn from the store** (`persona::touching`), never from the session's pinned copy, which lives as long as the session does, and stamped on `ToolCtx` by the persona host as it stamps `role_split`. `image_generate` reads a value. The tool schema does not change, and nothing new enters the cached prefix.

### 15.2 When a picture is layered

A harness predicate, at plan time. All of these must hold:

- the switch is on;
- the route is `new`: a fresh picture, not an edit, restage, retouch or redraw. **Restages stay one pass** (owner, 2026-10-10, §11 item 13). A restage on a words setting renders exactly as a new picture does (`Render::New` at the picture's base seed), and a changed `together` is a restage, so in a chat with a record, "now they hug" over the current picture never layers. Layering it would give up the room the base seed keeps, because the plate is a fresh render of the setting. Measured, it is the smaller case: of the touching calls that drew in the 2026-10-08/09 persona chats, 16 of 18 came in as `new`, mid-chat ones included, and 2 as restages (mecha-a3, from the live manifests), because the persona mostly re-describes the whole scene;
- the scene has two people. The gate measured only two-person scenes, every recorded touching call being one. Three to five would be *n* + 3 renders in one time budget and a fuller placing pass, unmeasured, so they draw in one pass and say so until a gate covers them (`layers::MEASURED_PEOPLE`);
- the scene has a `together`. That is the splitter's own trigger, and its parts feed the placing pass;
- every person is a library character with a portrait. A described person has nothing for step 2 to cut out, and finding that after the plate would cost a wasted render and then the fallback anyway;
- the scene has no words to render (`scene.text`) and no retouch beside it (`also`). The single pass draws both, and no layered pass has been measured with either, so such a picture is one render and says so, rather than a layered one that quietly leaves them out;
- the setting is words. The route alone does not ensure it: a new picture's scene may give people and no setting at all, and the plate is drawn from the setting's words, so without them it would be drawn from light and camera alone. (A scene set in a photo is a placement, not a new picture, so that case already fails the route condition.)

All of this is known at plan time, before the first render; the two checks decided later, after the split but still before any render, are a shared place and a setting that names only people (15.3). Everything else draws as today, and the result says which condition sent it to one pass.

### 15.3 The pipeline

The steps run in one deferred job (`jobs.rs`), in order, with **the job's own cancellation** checked between steps **and handed to each pass's render**, as a single pass's is, so a Stop mid-render takes that job off the image server rather than waiting it out. It is the job's token, which Stop fires, never the run's, which the owner's typing fires (`jobs.rs`: talking cancels the run, never the job). Other pictures never interleave with a build. **The queue line keeps one label for the whole build in this build.** Naming the step (plate, cutout *i* of *n*, placing, finish) needs two changes to `jobs.rs`. First, the job needs a label that can be written more than once; today it is a write-once `OnceLock`, and a second `set` is dropped. Second, `JobQueue::list`, which builds the rows the queue panel shows, must read that live label, not `Running.label`, the `String` copied in `JobQueue::launch`. Both are left for the queue's owner (15.6). Two people cost *n* + 3 renders, about 3.5–4 min, against about 45 s for a single pass. **The global config's `[image] timeout_secs` (not the persona's `[image]` table) bounds the whole build, not each pass:** each pass gets whatever time is left, and no pass is sent once none is. The rejected alternative, a full timeout per pass, would let a wedged two-person build hold the chat's one job slot for five passes × 600 s, about 50 min, and §5.5's busy refusal ends any persona turn that asks for a picture meanwhile. As specified, the build gets 600 s, and the single-pass fallback that follows gets its own 600 s, so the worst case is twice the setting.

1. **The plate.** A new picture of the setting with nobody in it. The prompt is the setting's clauses that name nobody, then light that names nobody, then the camera's framing from a closed set, ending "no people" (`layers::room_words`, `names_no_one`, `framing`). A camera dwelling on someone drew a stranger into the empty room (mecha-a3), and a setting clause such as "her coat over the chair" can draw a figure seen from behind, which the plate's face check cannot catch, so the word filter is the guard. A setting whose every clause names someone leaves the plate no room in words: that picture draws in one pass and says so. It asks for the scene's camera framing, because measured plates came out wide and made faces small.
2. **One cutout per person.** An edit with the person's library portrait as `<image1>`, drawn at **1024 × 1024** (the measured size; with no size the canvas would follow the portrait's own shape, which was not measured), in Qwen's RGBA form: "This is an RGBA image with transparency. A full-length realistic photograph of the person in the image, {wearing}, standing, full length, arms relaxed, lit by {light}. The image has alpha channel and the background is transparent." The light is the plate's, filtered the same way, since a solo cutout naming someone absent invites them in; for the same reason clothes said by someone's name ("John's jacket") read as the person's own (`layers::unnamed`).
   - **A neutral pose, not the person's part** (mecha-a3's change 1). A part is relational ("…around his waist"), and in a solo cutout it names someone absent, which invites a second figure: the drawn-twice shape. The cutout carries identity and clothing only, and the act is carried by the placing pass. In the measured runs 2 of 4 cutouts came out in the wrong pose, and the placing pass staged all 4 correctly.
   - **A person with no `wearing`** takes the scene's (the chat copy's) clothes, else "clothes that suit the scene", as today. Left empty, the cutout would copy the portrait's outfit.
   - Every output arrives RGBA, so each cutout is **flattened on mid-grey (128) in code** before it is a reference. What the encoder does with a transparent reference is untested and not relied on.
3. **The placing pass.** An edit with the plate as canvas `<image1>` and the cutouts as `<image2>`… in order, every reference encoded at `EDIT_REFERENCE_SIZE`: a budget of about 1024² pixels over each reference's own shape, not a square like step 2's cutouts. `build_layers` sets that size on each pass itself, never through the ordinary edit path. That path would force `UNMASKED_EDIT_REFERENCE_SIZE` (512) on exactly this call shape, a picture canvas with a reference for every person. 512 was measured for head crops, where the canvas still carries the body, but here the cutout is the only source of the whole figure. That is by decision rather than through the unmasked edit's 512 rule. Each person is placed by tag at the split's place ("on the left") with their part from the split and their `expression`, which the single pass carries too, and the leftover `together` follows. A placing prompt that named no places left one of two people out, 2 of 2 runs (mecha-a3).
   - **A split that fell back** (no parts, now including an answer of only names, #622): the placing pass carries the call's `together` as written, after the per-person tags. A split that applied always gives everyone a place (`read_split` fills a missing one from the free places), but one that fell back leaves only the places the call itself gave (`where`). **If anyone is then unplaced, or two people would stand on one side of the frame, the picture is drawn in one pass and says so**, since a placing pass with no places is the case just measured losing a person. A shared place counts only between people the placing pass sets on their own sides: someone placed beside another has no side of their own, so two who act on each other may share one. An embrace's split answers `centre` for both in about 9% of two-person splits, and that is right (mecha-a3). In this build, with two people, it fires only when neither acts on the other and both stand on one side: 0 of 174 splits on the current splitter (mecha-a3). The collision that matters is the four-and-five-person case: `Where` has four values and the split's free-place fill uses three (never `centre`, then `background` as the backstop). Split success is not known at plan time, so this is the one reason to draw in one pass that is decided after the split, still before any render.
   - **A split for a picture that may be layered names whom each part acts on** (`roles::NAME_WHOM`): the placing pass swaps names for tags, and a pronoun has nothing to swap, so an act on the other person's clothes was drawn on the actor's own, 3 of 3. A single pass's split is asked as before: there the sentence changed the split in 7 of 7 calls, emptied a person's part in 3, and kept the act in 10 of 35 renders against 11 (mecha-a3, 2026-10-10). "May be layered" is the checks known before the split: the switch, a new picture, two library people, a setting in words, nothing to render or retouch.
   - **Someone named but not in the picture reads as "the viewer" on every pass**, as on the single pass (`picture::as_viewer`, the owner's ruling of 2026-10-08), and the plate's filter leaves them out of the room altogether.
   - Every tag is "the person from `<image2>`". A role noun where it is unambiguous ("the woman from `<image2>`" in a mixed pair, mecha-a3's change 2) is not in this build (15.6). Names never appear inside the prompt.
   - It closes with: "Keep `<image1>`'s room, framing, camera angle and light unchanged. Take each person's face, hair, body and clothing from their own image; each appears exactly once. Lit by the room's light, with natural contact and shadows."
4. **The finish (F1).** One keep-everything edit:
   - relight the people with the room's light so their skin, highlights and shadows match;
   - natural contact shadows;
   - an 85 mm lens at f/1.8, the people sharp and the room softly out of focus;
   - natural fine detail in skin, hair and fabric;
   - "change nothing else".

   It fixes the lighting mismatch. **This exact combination is untested:** staging-safe 8 of 8 was measured on F1 with the crop (crop, upscale, relight, depth of field and detail in one pass) and on relighting alone, uncropped. F1 without the crop is those two put together, and the gate covers it.

### 15.4 What is kept

The picture's scene record gets a `layers` entry, written wherever the record is (the chat's copy and the index entry, as any render lands), so a picture carried into a later chat brings it too. **A carried entry is a reference, not a build:** the plate and cutouts sit in the jail of the chat that drew them (`work/persona/<key>/`), outside any other chat's, so a re-place from another chat always redraws from the portraits. Where the intermediates should live so a re-place can find them from any chat, likely the `scene/` folder the persona's chats already share and key by picture hash, is decided with the re-place (15.6), not here. The entry holds:

- the plate's hash;
- per person: who, the cutout's hash (the RGBA PNG, kept in the workspace beside the picture), the part, and the seed;
- the placing seed and the finish seed.

Hashes are of the bytes saved. The manifest says `route: "layered"`, with each step's seed and seconds, and the prompt log gets one line per pass. This record is what a later reshaping edit (re-place one person, 15.6) is built on. It is also the first place the splitter's output is kept. `roles.rs` says a split feeds the prompt only and the record keeps the call as sent. A layered picture extends that rule: its parts ride the record into a later re-place's prompt, and the build updates `roles.rs`'s module doc to say so. The placing pass's references fit the edit budget: every person must have a library portrait, which caps them at `MAX_CAST` (5), so plate plus cutouts is at most `EDIT_REFERENCE_BUDGET` (6). That is not left to the arithmetic: the ordinary edit's budget check never sees the placing pass, so the layered decision asks it directly, and a scene that would not fit draws in one pass and says so. **The `layers` entry stores its own `origin`: the landed scene's whole origin** (`Scene::origin`), counted again by `Scene::origin` afterwards. The build draws on every field: the plate on setting, light and camera, each cutout on clothes, the parts on the `together` and the people's own words. So no smaller union would do; one clean field must never launder another. `Scene::origin` names every field, so the compiler asks about any field added later. It does not lean on the `together` field still being there: `Scene::apply` clears `together` on any pose change, and parts kept without an origin of their own would then read clean. An entry with no origin reads untrusted.

**The entry describes its own picture and no other.** `Scene::apply` clones the previous scene forward, so a `layers` entry would otherwise ride into the next picture's record. A re-place would then be built on a plate the owner had moved on from, and the hash check below cannot catch that: those files are intact, they just belong to another picture. So every render, when it lands, sets `layers` from its own build alone: a layered build's entry, or none. There is one site that does it, `image_generate`'s landing, which builds the one scene `SceneSlot::land` writes to all three places. That site is pinned by a test, an edit of a layered picture landing with none, not by the compiler: `Scene::apply` clones forward without naming every field. A field added to `Scene` later carries forward by default, so its author decides at that site whether it should. **The plate and cutouts are kept as long as the chat's workspace is, like every picture in it.** `work::clean` does not count a persona chat's workspace at all: it is kept until `[work] retain_conversations` (forever by default) has passed since its newest file. (Until 2026-10-26 it was counted, ten per producer, and that did remove every picture of a chat past the tenth while the chat stayed; see ARCHITECTURE.md §The work directory.) A layered picture leaves *n* + 2 more files than a single pass. 15.6's re-place wants them kept, so this is deliberate, not an oversight; a cap per chat, if the disk ever asks for one, comes with the re-place.

**A hash is a check on reuse, not only a record of provenance.** The workspace is the jail a run can write, and §6's rule holds here: nothing is read back out of the workspace on trust. A re-place reads each cutout, hashes it, and treats a mismatch the way it treats a missing file: it redraws from the portrait, or says it cannot. The plate is handled the same way.

**A layered build never runs in an incognito room.** Rooms belong to the assistant's web chat (`serve/chat.rs` stamps `image_trail` from the room), and the assistant chat has no persona settings, so it never layers (15.1). The persona chat, the only place the switch is stamped, has no rooms.

**If layers ever reach a room, its close already stops them.** An incognito chat never defers a picture: it has no record for a late result to land in, so `begin_turn` gives its run no job sink and the picture is drawn inline, in the run. Closing the room (`close_incognito_locked`) cancels that run, and with it the render; the tool's own exit path deletes the server's copies, as it does on every exit (`INCOGNITO-DESIGN.md` §6.3). A layered build in a room would run inline the same way, with the run's cancellation read between steps and handed to each pass (`jobs::run_inline` fires a job's token from the run's, so the "job's token, never the run's" rule of 15.3 holds for the ordinary, deferred case), and every pass would go through the same `generate` call with the run's `image_trail`.

**The result names the picture, never the intermediates.** The model is told about the finished picture as a new picture, the way a single pass is described. It is never handed the plate's or the cutouts' paths, because a named intermediate invites an `image_view` of a picture the owner never asked for. That is a nudge, not a guard: a persona the owner allows `image_view` or a file tool could still find them by listing its jail. Low stakes, since it is the owner's own chat and workspace; if it ever needs to be structural, the lever is where the files land, not what the result names.

### 15.5 Failure is said, never silent

- **A failed step.** A render error, an empty alpha or a missing portrait draws the picture by the single pass, and says "layers failed at {step}: {why}; drawn in one pass", in the result and the manifest.
- **A failed finish falls back like the rest** (owner, 2026-10-10, §11 item 14). The finish is the one step with a complete picture behind it, the placed composite, so a failure there discards *n* + 2 renders and then spends another single pass. Delivering the composite with "layers stopped at the placing pass: {why}" would keep them, but the finish failed in none of the wide pass's 16 layered calls, so the simpler rule stands until a failure is seen.
- **A Stop between steps.** It ends the job and says so. Nothing reaches the record: the `layers` entry rides the one `SceneSlot::land` of the finished picture, so no plate or cutout is ever keyed in the index, where `lookup` would later serve it as a recorded scene. The intermediates' files may stay in the jail. A layered picture never quietly becomes another kind of picture.

### 15.6 Not in this build

All of these were measured; none is built yet:

- **Role nouns in the cutout and placing prompts** (mecha-a3's change 2): this build always says "the person".
- **Reshaping a layered picture** (arm A): redraw one cutout and re-place it at the same placing seed. It landed 16 of 16.
- **In-place per-person edits** (arm B): segmentation-backed. The segmentation service is ruled in `SEGMENTATION-DESIGN.md` (owner, 2026-10-16); arm B itself is not yet designed.
- **Reframing the finished picture to the people, and a face pass.**
  - The crop needs the people's boxes.
  - The face pass must be gated on head turn under about 45°. At profile it pasted a frontal face 4 of 8.

Also not built, and not a measurement: **the queue line that names the step** (15.3), which needs the two `jobs.rs` changes and belongs to whoever owns the queue.

### 15.7 The gate (mecha-a3, run before the switch was offered)

- **Arms:** three: today's single pass; layers with cutouts posed by the part; layers with neutral cutouts (change 1's own test).
- **Calls:** the recorded touching-scene calls, byte-identical, n = 3, paired seeds. They include the facing-away call, where layers most clearly won. **The by-step failure rates need a wider base:** which step fails depends on the call more than the seed, so seven calls at n = 3 give the finish a denominator of about seven, not 21. §11's items 13 and 14 are read from every touching call on record (18 in the 2026-10-08/09 chats, §15.2) run once each, beside the gate's arms.
- **Measured:**
  - a person drawn twice;
  - roles right and the act drawn (by eye);
  - truly facing away when asked;
  - identity, with head turn (yaw) and face size reported beside ArcFace;
  - framing (face height in px);
  - seconds per picture;
  - how often layers fell back or failed, **by step** (plate, cutout, placing, finish), since §11 item 14 (a failed finish, 15.5) was decided from the finish's own rate;
  - the plate's own framing;
  - the owner's preference on a contact sheet.
- **Result (mecha-a3, 2026-10-10).**
  - **The arms, as run** (seven calls, n = 3, image seed base 71000; `layersgate/run.sh`, `run2.sh`, `run3.sh` in mecha-a3's research tree):
    - gate v1 on c62839eda: the single pass; layers with neutral cutouts; layers with posed cutouts (`--layers-posed`). The posed arm ran only here: it lost the same person on the same call as the neutral one (6 of 6) and did no better on any other, so it was dropped, as change 1 argued.
    - c8a50fec6: layers with neutral cutouts plus places, the headcount and the fell-back rule.
    - the follow-up on 1db43a922: the single pass against layers with neutral cutouts plus name binding, "beside" and the style off the plate. The built arm, and the comparison below.
  - Against the single pass, on 1db43a922, seven calls at n = 3: layers won 4, tied 2 and lost 1, with fewer people drawn twice and fewer anatomy errors. Faces came out about half the size (75–128 px high against 146–229) with lower ArcFace similarity for both people, at 213–223 s a picture against about 45 s.
  - By step, on 33e23a21c, every recorded touching call once: of 18, 16 were layered and 2 drew in one pass by the route rule (restages). None fell back at any step: plate 16 of 16, the plate's face check 16 of 16, cutouts 32 of 32, placing 16 of 16, finish 16 of 16, at about 215–232 s a picture. By the section's own base (which step fails depends on the call more than the seed), the finish's denominator is those 16 calls; counting every finish pass in every run, seeded repeats included, it is 0 of 37.
  - **The owner's verdict (2026-10-10):** the switch is offered, with the cost taken: faces about half the size, lower identity and about 3.5 min a picture, against fewer people drawn twice and the act drawn more often.
- **Known weak spots to watch:**
  - a clothing state lost in placing (0 of 4 in one scene);
  - lower identity on profile faces (yaw 64–83°);
  - the cost.


## 16. Picture settings per persona (owner, 2026-10-11)

The owner's ruling: put the sampler's parameters on the persona page so they
can be adjusted. Switching to turbo unloads the standard model, and the
layers mode stays a switch beside them. mecha-a3 measured the settings these
presets carry; the six-call replay set gates the build.

### 16.1 What may be set

`sampling::Tuning`, in two layers since the owner's ruling of 2026-10-11
("fall back to chat, but personas can override"):

- **The chat's**, in `~/.mecha/picture-settings.toml` (`sampling::chat_path`),
  set on Settings → Images (`/api/settings/images`).
- **A persona's**, in `state.toml`'s `[image]` table beside `touching`, set
  on its page.

Each is written only by its page's route. `ImageGenerate` reads the chat's
file on every call (`with_chat_settings`, given by setup to every surface
that names itself, and never to eval, batch or a persona replay, whose arm
names every field) and draws with the turn's settings over it
(`Tuning::over`). Every field is optional, and an unset one is the layer
below:

| Field | Range | Unset in a persona | Unset in the chat |
|---|---|---|---|
| `model` | `standard`, `turbo` | the chat's | standard (`[image] diffusion_model`) |
| `steps` | 4–60 | the chat's | `[image] steps` (40); 8 for turbo |
| `cfg` | 1–5 in steps of 0.5 | the chat's | 1 (guidance off) |
| `sampler` | KSampler's list at the pinned ComfyUI | the chat's | `euler` |
| `scheduler` | KSampler's list at the pinned ComfyUI | the chat's | `simple` |
| `negative` | on or off | the chat's | off |

- **A persona on another model takes none of the chat's numbers.** They were
  chosen for the chat's model: turbo inheriting a guided chat's 30 steps and
  cfg 3 would undo it.
- **An explicit default is written.** A persona's `model = "standard"` or
  `negative = false` overrides a chat that chose otherwise, so only an unset
  field is left out of the file, and a damaged `model` line reads as unset
  — the chat's — never as a standard override.

- **The negative prompt is fixed in code** (`sampling::NEGATIVE`). The owner
  turns it on or off, never writes it, and no model does. At cfg 1 the
  sampler skips the unconditioned pass, so the page says it has no effect
  there.
- **The graph stays fixed** (§3). Only these values vary, each from a closed
  range or list checked at the door (`Tuning::checked`), so nothing invalid
  reaches ComfyUI.
- **A damaged line costs that line.** The stored table is read one field at
  a time (`Tuning::lenient`).
- **An untuned persona draws byte-for-byte as before.**

The page offers three presets, each of which sets every field:
- **Default:** the reference setting.
- **Guided:** mecha-a3's G3 setting, cfg 3, 30 steps, `res_multistep`/`beta`
  and the negative, about 50 s.
- **Turbo:** the turbo model at its own defaults, 10–15 s.

The page also shows a rough time per picture (`sampling::estimate_secs`).

### 16.2 Switching models

The turbo model is the Comfy-Org turbo int8 file (`[image] turbo_model`). It
shares the text encoder and VAE with the standard model.

- **A switch unloads the other model.** When a picture needs a different
  diffusion model from the one the server last drew with, the job notes
  the switch, POSTs `/free` and waits for the unload to run
  (`UNLOAD_SETTLE`). ComfyUI would otherwise keep both resident, about 7 GB
  more against the memory floor.
- **It is best effort when pictures overlap.** ComfyUI acts on `/free` only
  once its queue is empty, so two pictures already queued on different
  models can still both load. The switch is noted before the unload, so a
  picture starting meanwhile sees it and is asked for a cold load.
- **The memory floor asks for a cold load on a switch.**
- **The record is shared, keyed by server address.** It lives in
  `~/.mecha/image/held-model.json`, written whole and renamed over
  (`ComfyUi::model_record`). Every process that draws reads and updates it:
  serve, a replay or a CLI run. A serve restarted after a turbo picture,
  or a replay beside serve, otherwise read the server as holding the
  standard model and loaded it beside turbo (mecha-a3's gate). A server no
  record names reads as holding the standard model; tests keep the record
  in memory.
- **The first picture after a switch pays the load.**
- **A chosen value the server lacks is refused before anything is sent**
  (`preflight`, review of #648). That covers the turbo file and a sampler
  or scheduler other than the reference ones. The refusal names the
  persona's picture settings, since the choice stays until the owner changes
  it. For the pinned turbo file, it names `mecha features enable image
  --turbo` instead, which fetches it on demand (`FEATURES-DESIGN.md` §7e,
  `comfyui_unit::turbo_wanted`; #650).
- **An idle release marks the server empty** (`released`), so the next
  picture unloads nothing, whichever model it asks for.

### 16.3 With layers

The settings apply to every pass, a layered picture's included. Layers with
turbo is therefore every pass in turbo. mecha-a3 measured turbo unable to
carry two-person acts in one pass (the act drawn on one figure in 2 of 12), so the pairing is the
owner's to try, not a recommendation.

### 16.4 Replays

`mecha replay --persona` takes `--image-model`, `--cfg`, `--steps`,
`--sampler`, `--scheduler` and `--negative`. They are held to the same door,
and the header records them as `image_tuning`.

- **An arm never reads the persona's stored settings.** It says what it
  measures, as `--layers` does.
- **Each picture's manifest and prompt-log line record** the sampling used:
  cfg, sampler, scheduler and whether the negative was sent.

### 16.5 Open

- **cfg above 1 with turbo is allowed.** It undoes the distillation's
  point, and the page says so beside the choice.

## 17. Moving the camera on a picture that continues (owner, 2026-11-12)

The owner's rule: a picture that continues keeps its room and its clothes.
A camera ask on such a picture is restaged (§5.2), and a restage cannot do
both halves. Measured on the replay rig on recorded panel turns
(2026-11-12, three seeds an arm, scored by eye):

- **At the base seed the room holds because the frame holds.** The camera
  did what was asked in 2 of 6 cases, and in the one where it turned, the
  room changed with it.
- **A fresh seed is not the lever.** The same asks failed on all three
  fresh seeds (6 of 18), the room held in 3 of 15, and rear views doubled.
- **Camera words first, stronger guidance, and borrowing the room back in
  a second edit** did not change that (5 of 17; 6 of 11 with no room kept;
  0 of 3).

So the seed rule stays, and a camera-only ask takes another route.

### 17.1 Shot again from the picture

Where the owner's registry has a camera LoRA (`role = "camera"`,
LORA-DESIGN §3) and it is on the picture's LoRA list, the chat's or the
persona's, a restage whose only change is the camera is drawn from
the picture itself (`picture::Plan::reshot`): the picture is the one image
sent, at its own shape, and the words are the entry's trigger and the move
in the entry's own phrases. Nothing else is said, since anything else is an
edit riding along. The first measurement, straight to the image server on
four pictures and three moves each: the camera moved 12 of 12 and the room
and clothes were the picture's own 12 of 12, against 4 of 12 for the same
moves said in plain words with no LoRA.

What it cannot do is said plainly: the positions are a grid of eight
places, four heights and three distances, so an ask to get one thing into
view from an extreme place ("from under the table") comes back as the
nearest step, and whatever the picture never showed is a guess.

### 17.2 Where the picture has the camera

The move is counted from the picture's own camera, so that place has to be
known. The record's camera words are what was asked, loosely; counted from
them a picture already seen from behind was turned half-way round and
showed the front. The place is read from the picture
(`camera::ShotReader`): one quarantined pass on the persona's model, a
picture and a question in, three closed names out. A read that fails
restages, and says so; so does a surface with no reader (the assistant's
own chat, a replay with readers off), since the only start left there is
the record's words. The read is asked only for an ask that names a place or
a move: one about the camera's look alone is restaged from any start, so it
is not read (`camera::moved_to` against a default start).

A move said against the picture ("the other side", "closer", "higher") is
turned into a place against that start (`camera::relative`); a place named
outright is that place. An ask that names the place the read found is
still shot from the picture, with no turn.

Measured on the replay rig on seven recorded camera-only panel turns,
three seeds each, scored by eye (2026-11-13; a read takes about 2 s beside
a 45 to 60 s render):

- **Counted from the record's words, a picture already seen from behind
  was turned half-way round 3 of 3; counted from the read, 0 of 3.**
- **The camera did what was asked in 15 of 21**, with the people and their
  clothes the picture's own in 21 of 21 and nobody added in 21 of 21. The
  room is the picture's where the frame still shows it; what a wider or
  closer frame newly shows is drawn to match, not kept.
- **The two cases that failed, each 0 of 3:** an ask for an extreme place
  the grid has no step for, which came back as a slight lowering; and a
  read that took a person bent double for seen from behind, so "from
  behind" turned nothing.
- **The same asks restaged** moved the camera as asked in none of the five
  compared, and added or lost a person in two.
- **Rewriting a move as its place for a restage from words** (one case,
  not built): the camera went round 3 of 3 where the plain restage gave 0
  of 3, but the pose was lost 3 of 3 and one render doubled the figure.

### 17.3 Scope

Camera-only asks were 25 of the 101 camera changes the edit panel had
recorded by 2026-11-12, and about 14 of them plain moves. A camera ask
beside a pose, a person or a setting is still a restage, with the limits
above; first-person asks are the planner's (`picture::first_person_holder`),
and a picture seen through someone's eyes, before the change or after it, is
never shot again (`Plan::camera_only`): that camera is no place round the
subject. A re-shoot is an edit of one picture, so the count of its people
after the render (`imagegen::PeopleCheck`, a new picture's) does not run on
it and cannot draw it again at another seed.

### 17.4 The second pass (owner, 2026-11-13)

The camera LoRA softens what it draws. Measured on the same no-move
position so the content is constant (4 pictures, 2 seeds): every render
with the LoRA lost face detail (Laplacian variance of the face crop 0.75
to 0.85 of the original's) and the same edit without it lost none (0.93 to
1.23), while the LoRA held the face better than the plain edit did (ArcFace
against the source 0.94 to 0.99, against 0.43 to 0.94). Where the camera
really moved it was worse: 0.47 to 0.77 over ten re-shot pictures, four of
them through the tool. A lower strength did not buy it back with nothing
moved (0.82 at 0.7 against 0.81).

So the re-shoot is drawn once more without the LoRA
(`imagegen::DETAIL_PROMPT`). What was tried, on those ten pictures and by
the same measure against the original (1.00 is the original's detail):

| Second pass | Face detail, median [range] | Face against the re-shoot | n |
|---|---|---|---|
| none | 0.72 [0.47, 0.85] | 1.00 | 10 |
| the picture's own latent, 20% to 50% noise | 0.64 to 0.72 [0.42, 0.88] | 0.92 to 0.99 | 24 |
| the same, 70% | 0.87 [0.70, 1.07] | 0.88 to 0.97 | 6 |
| the same, 85% | 1.03 [0.82, 1.51] | 0.81 to 0.97 | 6 |
| the same at 35%, words only, no picture | 0.66 [0.39, 0.89] | 0.33 to 0.51 | 6 |
| a whole edit at the persona's sampler, words asking for texture | 1.41 [1.09, 2.60] | 0.80 to 0.96 | 6 |
| a whole edit at the persona's sampler, plain words | 1.04 [0.56, 2.05] | 0.80 to 0.99 | 9 |
| **a whole edit at the reference sampling, "recreate this photograph"** | **1.11 [0.69, 2.20]** | **0.82 to 0.96** | **20** |
| the same at half the steps | 0.92 [0.57, 1.10] | 0.88 to 0.97 | 6 |

A light pass over the picture's own latent changes nothing: the softness is
in the latent it starts from. A whole edit brings the detail back, and the
sampler decides whether it is usable: at a stochastic sampler three of six
came back harsh, grain cut into skin and hair (the 2.05 to 2.60 above), a
seed apart from a render that changed nothing; at the reference sampling
none of twenty did by eye. Against the original the face moved by a median
0.03 (0.08 at most); the camera stayed where the re-shoot put it (the face
box within 5 pixels, mean pixel change 2 to 6.5 of 255). Between seeds the
detail figure moves by 0.06 to 0.43, so the range is wide and the median is
what the pass buys. It costs one more render, about 40 s at 40 steps.

Not measured: a face after a turn to profile or behind against the picture
it was shot from (ArcFace does not read one against a frontal source); hair
and cloth by number rather than by eye; a second pass with the owner's own
picture LoRAs in it (it runs with none); more than one person in the
picture.

### 17.5 What the second pass may not do (owner, 2026-11-13)

The "camera stayed" figure above was the face's box, on pictures that had
a face. On a re-shoot to a view from behind the second pass drew a face in
profile where the first pass showed the back of a head, and not that
person's (the owner, of the final build's sheet: "added in a new face that
wasn't there in the first pass … definitely bad"). Its words asked for "the
identical face" and "crisp detail in the eyes" of someone who showed
neither.

Twelve first passes from beside and behind (two pictures, one of each of
two personas; back, back quarter and side; two seeds), each drawn once more
three ways, a face found by the detector in each (`face::FaceAnchors`) and
checked by eye on a sheet:

| Second pass's words | A face where the first pass had none | A face lost | Face against the first pass | Detail against the original, whole picture, median [range] |
|---|---|---|---|---|
| none (the first pass) | | | | 0.45 [0.35, 0.84] |
| as §17.4, naming the face and the eyes | 2 of 3 | 0 of 9 | 0.72 to 0.94 | 1.21 [0.52, 1.60] |
| **no word of a face or eyes, "seen from the same side and angle"** | **0 of 3** | **0 of 9** | **0.80 to 0.95** | **1.12 [0.46, 1.55]** |
| the same, and where the person is seen from said outright | 0 of 3 | 1 of 9 | 0.80 to 0.95 | 1.10 [0.44, 1.46] |

Said outright ("seen from behind, stays turned away"), one back-quarter
picture was turned further round and lost the face it had. So a re-shoot
whose move ends beside or behind the subject (`Shot::around` 2 to 6, by the
ask, else by where the picture was read to stand) is drawn again in the
words without a face (`imagegen::DETAIL_PROMPT_AWAY`), and one from in
front in the words measured there.

Three pictures are no proof, so the artifact is graded whatever the words
(`imagegen::detail_verdict`): the two passes' faces are read side by side
(`face::FaceAnchors::beside`: how many each holds, and the least likeness
of the second's to the first's), and the second pass is thrown away, the
first kept, where it shows a face the first did not, or a face under 0.6
like the first's (kept pairs scored 0.72 to 0.96 over 28; two people score
under 0.3). Where the faces cannot be compared (no detector, or a face in
both and no identity weights) the second pass is kept only for a view from
in front. A second pass that loses a face the first held is thrown
away too (none of nine did), and a view whose side nobody knows is treated
as one from behind. With no detector on the machine a view from beside or
behind draws no second pass at all, since it could only be thrown away
(`detail_skipped`). The result says which pass it is and why, and the manifest keeps
`detail`, `detail_dropped` and `detail_alike`; its `loras.camera` is true
for every re-shoot, the camera LoRA being no part of `loras.applied`. A first pass kept this way
has the softness §17.4 measured: the price of never showing a face that was
not there.

Through the tool on the build with both (replay, five recorded camera-only
turns of two personas, two seeds each): ten re-shoots, all kept in two
passes. The turn to a view from behind that had drawn the stranger's face
showed no face in either pass at both seeds, and so did four more pictures
from behind; the four that held a face in the first pass held one in the
second, 0.80 to 0.98 like it. The verdict threw none away there, so what it
does on a real picture is known only from the three second passes above
that it would have refused.
