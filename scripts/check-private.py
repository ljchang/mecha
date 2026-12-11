#!/usr/bin/env python3
"""Refuse to commit or push a persona chat's or a voice call's words.

The owner's ruling (2026-10-04): no persona chat or voice call text belongs in
this public repository — not in tests, docs or anywhere — only on the machine
that holds the conversations. Twice that rule was broken by hand: real lines
from a persona chat became test fixtures, and a call's transcript became a
research doc. This is the check that would have caught both.

It reads the conversations where they live (`~/.mecha`), never a list of
phrases kept in the repository, which would itself be the leak:

- every persona chat (`~/.mecha/personas/<name>/sessions/*.jsonl`): every
  message's text, thinking, tool calls and tool results, and each spoken
  sentence;
- every voice session (`~/.mecha/sessions/*.jsonl` of kind voice), whole,
  and the spoken turns of any other session a call spoke into (a web chat, a
  test session, one from before `kind` existed): each turn that opens with
  the voice block, and the reply that answers it;
- every persona's memory (`memory.db`): the facts and episodes written from
  its chats, which are paraphrases rather than quotations;
- the voice worker's journal lines that carried words (until #547 stopped
  them).

Then it looks at the text being added — each run of consecutive added lines
read as one passage, since prose here is wrapped and a sentence crosses lines
— in the staged diff (`--staged`, the
pre-commit hook), a commit range (`--range A..B`, the pre-push hook) or a
commit message (`--message FILE`, the commit-msg hook), or any other text that
will be published (`--text FILE`: every line, `#` lines included, which is
how a driven task's prompt is checked before admission) — for:

1. a run of `SHINGLE` words that was said in a conversation;
2. a quoted phrase of three or more words that was said in one;
3. a real persona or voice session id;
4. the name of one of the owner's own personas, or of someone in a
   persona's life: a person on its People tab (`world.db`'s `people`, with
   their aliases) or in its household (`life.toml`), matched as a whole
   word with its capital, since these are ordinary first names (the owner's
   ruling, 2026-11-03: no persona data in a public repository). An ordinary
   word that is also someone's name can be allowed knowingly in
   `~/.mecha/check-private.allow`, one per line, kept beside the store and
   never in a repository;
5. text from the owner's LoRA registry (`~/.mecha/loras.toml`, and while it is
   still read the old file `[video] loras` names): every file stem, and every
   `name` or `trigger` that is specific (more than one word, or holding `_`,
   `-` or a digit), as a whole phrase. A single plain word is only a warning
   naming which registry field matched, since LoRA names are ordinary nouns
   and refusing one would refuse unrelated commits with no way to see why
   (the owner's ruling, 2026-10-23: no LoRA of theirs in a public repository).

Text already in the repository before the change is never flagged: the harness's own
sentences (the call note, the outbox read-back) are spoken in conversations
too, and they come from the code. Text merged in from main is the repository's too
(the owner's ruling, 2026-10-06): a merge's lines are read only where they
are new against every parent, a push skips the commits already on the public
branch (`--public REF`, which the pre-push hook passes as the remote's
default branch), and both count that branch's text, or the commit being
merged, as already said. On a machine with no `~/.mecha` (CI, a
fresh clone) there is nothing to compare against, and it passes, saying so.
Nothing it finds is printed beyond the file, the line number and which check
fired: the words stay where they are. It reads text only: a recording or other
binary file shows in a diff as "Binary files differ" and is never scanned —
`.gitignore` and the CI no-logs job hold that line.

On the machine that holds the conversations, set `CHECK_PRIVATE_REQUIRE=1`
in the environment the hooks run in: a missing or moved store then refuses
instead of passing.
"""

import glob
import json
import sqlite3
import tomllib
import os
import re
import subprocess
import sys

SHINGLE = 6
HOME = os.path.expanduser("~")
MECHA = os.environ.get("MECHA_HOME", f"{HOME}/.mecha")
ISO_DATE = re.compile(r"\d{4}-\d{2}-\d{2}")
STAMP_DAYS = 60


def is_recent_stamp(raw, today=None):
    """A quoted ISO date within STAMP_DAYS before today (or tomorrow, for a
    clock a zone ahead)."""
    import datetime
    if not ISO_DATE.fullmatch(raw):
        return False
    try:
        day = datetime.date.fromisoformat(raw)
    except ValueError:
        return False
    today = today or datetime.date.today()
    return -1 <= (today - day).days <= STAMP_DAYS
QUOTE = re.compile(r'"([^"\n]{6,240})"|“([^”\n]{6,240})”|\'([^\'\n]{12,240})\'')
# The opening of the voice block every spoken turn carries
# (`voice::VOICE_BLOCK` / `VOICE_BLOCK_STREAMING`).
VOICE_MARK = "Voice mode: everything you write is spoken aloud"
# Since 2026-10-06 a spoken turn carries its guidance as a run note
# (`voice::VOICE_NOTE`), recorded as a `notes` line ahead of the owner's
# message, and the message holds only what was said: the note's opening is
# what marks the turn as spoken now.
# A hand copy of the opening of `voice::VOICE_NOTE` and
# `VOICE_NOTE_STREAMING` in mecha-cli/src/voice/mod.rs, whose test pins the
# literal: reword one and reword the other.
VOICE_NOTE_STEM = "(From the harness: this turn is spoken."
# The calendar reference's opening (`date_context::REFERENCE_STEM`).
REFERENCE_STEM = "Calendar reference from the harness clock:"
# The header a compaction summary opens with (`compact::SUMMARY_HEADER`).
SUMMARY_HEADER = "[Earlier turns were compacted to fit the context window. What happened in them:]"
# Harness text that can ride in a user message of a chat that is not a
# persona's (persona chats are read whole, so the persona stems
# `title::is_derived` also matches are left out): the compaction sentinels
# (`compact::SUMMARY_HEADER`, `CARRIED_HEADER`), the tool picture caption
# (`agent::TOOL_IMAGE_STEM`), the calendar reference
# (`date_context::REFERENCE_STEM`), the situation brief (`brief::BRIEF_STEM`),
# and the loop's own voices in `agent::is_harness_voice` — boredom's notice,
# the plan step's escalation and check feedback, the criterion observation,
# the two nudges and the two plan-check sentences — plus a mailbox delivery
# (`mailbox::DELIVERY_STEM`). Matched as prefixes; a stale one fails toward
# refusing, never toward passing.
DERIVED_STEMS = (SUMMARY_HEADER, "[Live state, carried past the compaction", "[picture returned by ",
                 REFERENCE_STEM, "Situation brief from the harness",
                 "Nothing is being learned here:", "A second opinion on your plan:",
                 "Harness check feedback: ", "Harness observations of owner-bound task criteria.",
                 "You have used your entire tool budget", "Your previous turn ended without producing anything",
                 "A declared plan check was not run", "The declared plan check did not establish completion",
                 VOICE_NOTE_STEM)
DELIVERY_STEM = "another mecha agent on this machine, not the user"
# The opening both scene notes share (`scene::SCENE_STEM` and
# `UNTRUSTED_SCENE_STEM` in mecha-core/src/scene.rs; IMAGE-SCENE-DESIGN.md
# §5.5). Only the note's own sentence, up to its first ")", is the harness's;
# the place and the clothes after it come from the chat, and are read.
SCENE_NOTE_STEM = "(Where things stand in your pictures now"
SESSION_ID = re.compile(r"\b(\d{8}T\d{6}-[0-9a-f]{8})\b")


def words(text):
    return re.findall(r"[a-z0-9]+", text.lower().replace("’", "").replace("'", ""))


def grams(w, n):
    return {" ".join(w[i:i + n]) for i in range(len(w) - n + 1)}


def strings(o):
    """Every string with a space in it: words, never a base64 image or a
    signature."""
    if isinstance(o, str):
        if " " in o:
            yield o
    elif isinstance(o, dict):
        for k, v in o.items():
            if k not in ("data", "signature"):
                yield from strings(v)
    elif isinstance(o, list):
        for v in o:
            yield from strings(v)


def spoken(o):
    """Everything a conversation holds: every message's blocks at any depth
    (text, thinking, a tool call's arguments — a picture's prompt — and a
    tool's result, which can carry what a persona remembers about the owner;
    a compaction `rewrite` carries whole messages inside it), each spoken
    direction's sentence, and a run's notes."""
    if isinstance(o, dict):
        if o.get("record") == "spoken_direction":
            yield o.get("sentence", "")
        # A session's title is model-written from the owner's first words.
        if o.get("record") in ("meta", "title") and isinstance(o.get("title"), str):
            yield o["title"]
        # A run's notes (`Record::Notes`): what the harness told the model for
        # one run, kept out of the messages since #572. They carry what used to
        # ride the owner's message, among it the persona's `## Core`
        # (`safety::reanchor_text`), which no other source here covers.
        if o.get("record") == "notes":
            # Less the harness's own reading and guidance — the calendar
            # reference and a spoken turn's voice note, by their prefixes
            # alone: `derived()` also matches a delivery phrase anywhere in a
            # text, which would let a memory note quoting it go unread.
            for n in o.get("notes") or []:
                if not isinstance(n, str) or n.startswith((VOICE_NOTE_STEM, REFERENCE_STEM)):
                    continue
                # A scene note: its opening sentence is mecha's, so editing
                # that wording is never refused as chat text (#567's lesson);
                # what follows it is read.
                if n.startswith(SCENE_NOTE_STEM) and ")" in n:
                    n = n[n.index(")") + 1:]
                yield n
            return
        if o.get("role") in ("user", "assistant", "tool") and "content" in o:
            yield from strings(o["content"])
            return
        for v in o.values():
            yield from spoken(v)
    elif isinstance(o, list):
        for v in o:
            yield from spoken(v)


def read_journal():
    """The voice worker's journal lines that carried words, or nothing. Words
    from before #547 exist nowhere else, so a journal that cannot be read is
    refused rather than taken as empty (review of #557); a machine with no
    journalctl at all (CI, another OS) has no such journal and reads empty."""
    cmd = ["journalctl", "--user", "-u", "mecha-voice-worker", "--no-pager", "-o", "cat",
           "--grep", "Generating TTS|Transcription:"]
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, errors="replace", timeout=60)
    except FileNotFoundError:
        return ""
    except subprocess.TimeoutExpired:
        print("check-private: the voice journal did not answer within 60 s; refusing rather than passing unread.")
        sys.exit(2)
    # journalctl exits 1 with nothing on stderr when no line matches --grep.
    if r.returncode != 0 and (r.returncode != 1 or r.stderr.strip()):
        print("check-private: the voice journal could not be read; refusing rather than passing unread.")
        print(r.stderr.strip())
        sys.exit(2)
    return r.stdout


def read_memory(db):
    """Every recallable fact and episode a persona's memory holds
    (`personas/<name>/memory.db`): model-written paraphrases of its chats,
    which need not appear verbatim in any transcript (review of #557).
    `recall_fts` indexes all of them; an older store without it is read
    column by column. A store that exists and cannot be read is refused."""
    try:
        con = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
        tables = [r[0] for r in con.execute("SELECT name FROM sqlite_master WHERE type = 'table'")]
        if "recall_fts" in tables:
            return [r[0] for r in con.execute("SELECT text FROM recall_fts") if isinstance(r[0], str)]
        out = []
        for t in tables:
            if t.startswith(("sqlite_", "recall_fts", "vectors")):
                continue
            for row in con.execute(f'SELECT * FROM "{t}"'):
                out.extend(v for v in row if isinstance(v, str) and " " in v)
        return out
    except sqlite3.Error as e:
        print(f"check-private: the persona memory {db} could not be read ({e}); refusing rather than passing unread.")
        sys.exit(2)


def without_voice_block(text):
    """An owner turn as said: a spoken turn recorded before 2026-10-06 is
    the voice block, a blank line, then the words, and the block is the
    harness's own text — read as said, it made every later edit near the
    block's wording look like conversation."""
    if text.lstrip().startswith(VOICE_MARK):
        return text.split("\n\n", 1)[1] if "\n\n" in text else ""
    return text


def derived(text):
    """Harness text that rides in a user message (`title::is_derived` and the
    folds it names): a compaction's summary or carried state, a tool's
    picture caption, a mailbox delivery, the calendar reference, the
    situation brief. Never the owner's words."""
    text = text.strip()
    return text.startswith(DERIVED_STEMS) or DELIVERY_STEM in text


def block_key(b):
    """A block as a replay compares it: what it says and which call it
    belongs to, never a picture's bytes or a tool result's body."""
    if not isinstance(b, dict):
        return str(b)
    return (b.get("type"), b.get("text"), b.get("id"), b.get("tool_use_id"))


def message_key(m):
    """A message as a replay compares it, less the harness text a door or a
    compaction folds into it — so the head `compact::rebuild` gave a summary
    and carried state is still the head the owner sent."""
    return (m.get("role"), tuple(block_key(b) for b in m.get("content") or []
                                 if not (isinstance(b, dict) and b.get("type") == "text"
                                         and derived(b.get("text", "")))))


def folded(before, after):
    """The text a door folded into the tail, or None: `after` is `before`
    with exactly one text block (and any pictures sent with it) appended to
    its last message, a user message, and nothing else changed. That is the
    shape `serve::chat::begin_turn` records as a rewrite when a turn arrives
    while the conversation already ends on a user message — a barge-in that
    cancelled a tool turn, or a message after a failed run. A compaction
    rewrites the head and never has this shape."""
    if not before or len(before) != len(after):
        return None
    old, new = before[-1], after[-1]
    if old.get("role") != "user" or new.get("role") != "user":
        return None
    if any(a.get("role") != b.get("role") or list(map(block_key, a.get("content") or [])) != list(map(block_key, b.get("content") or []))
           for a, b in zip(before[:-1], after[:-1])):
        return None
    was, now = old.get("content") or [], new.get("content") or []
    if len(now) <= len(was) or list(map(block_key, now[:len(was)])) != list(map(block_key, was)):
        return None
    head, *rest = now[len(was):]
    if not isinstance(head, dict) or head.get("type") != "text":
        return None
    if any(isinstance(b, dict) and b.get("type") == "text" for b in rest):
        return None
    return head.get("text", "")


def user_texts(records):
    """Every text block of every owner-side message, recorded or rewritten."""
    for r in records:
        msgs = [r] if r.get("record") == "message" else r.get("messages") or [] if r.get("record") == "rewrite" else []
        for m in msgs:
            if isinstance(m, dict) and m.get("role") == "user":
                for b in m.get("content") or []:
                    if isinstance(b, dict) and b.get("type") == "text":
                        yield b.get("text", "")


def spoken_turns(records):
    """What was said aloud in a chat a call spoke into (review of #559),
    replayed in order the way `Session::read` does:

    - every spoken direction's sentence — a direction is only ever written
      for a sentence that was spoken;
    - each spoken turn — one that carries the voice block (recorded before
      2026-10-06, the first turn of a stretch only) or follows a voice-note
      `notes` line (since): the owner's words, the assistant's replies and the arguments
      it passed to tools, through its tool turns, a turn folded into its
      tail (a barge-in) and any of it recorded only inside a compaction's
      rewrite — but
      not what a tool returned, which is a file or a page, not speech, nor
      harness text folded beside it;
    - each reply containing a directed sentence, and the owner's turn it
      answers — which is how a later turn of a call is found, since only the
      first turn of a spoken stretch carries the block;
    - every rename recorded after a turn read as spoken, and the header's
      title when the chat opened spoken.

    What stays out of reach, and is the trade for not reading the owner's
    typing as speech:

    - a later turn of a call whose reply was not directed — the owner's
      words in it and the reply both — and, even when it was directed,
      what was said into its tool turns. A direction is asked for only when the
      worker's TTS honours `instructions` (`voice::direct`), so on any other
      engine no direction is written and *every* turn of a call after its
      first is out of reach. The worker journal held those until #547
      stopped it carrying words; nothing does now;
    - a compaction summary, which paraphrases typed and spoken turns alike;
    - a Listen tap's reply, which was typed and only read aloud;
    - a sentence the owner typed into a spoken stretch's tool turn reads as
      spoken (over-inclusion, the safe direction)."""
    def text_of(content):
        return " ".join(b.get("text", "") for b in content or []
                        if isinstance(b, dict) and b.get("type") == "text")

    directed = set()
    for r in records:
        if r.get("record") == "spoken_direction" and r.get("sentence"):
            # A Listen tap is recorded as a direction too (`serve::listen`,
            # under `voice_direction::LISTEN_TURN`), on any reply of any
            # chat: a typed reply read aloud, not a call — and its sentence
            # is the whole reply. It binds nothing and is not speech here
            # (review of #559, pass 6); a persona's is read whole anyway.
            if str(r.get("turn", "")).startswith("listen:"):
                continue
            yield r["sentence"]
            sentence = " ".join(words(r["sentence"]))
            # Only a sentence long enough to tell replies apart marks one as
            # spoken: "Sure." is in half of them (review of #559, pass 3).
            if len(sentence.split()) >= 3:
                directed.add(sentence)
    # `heard`: has a turn been read as spoken yet — a title recorded after
    # one can have been written from it. `opened`: was the first owner turn
    # spoken — the header's title is written before any turn.
    state = {"in_stretch": False, "last_user": None, "heard": False, "opened": None,
             "spoken_next": False}

    def turn(m):
        """One message entering the conversation, as said or not."""
        text = text_of(m.get("content"))
        if m.get("role") == "user":
            # A tool-results turn goes on with the stretch: steering and a
            # queued sentence are folded into it beside the results, since
            # nothing can sit between a tool_use and its result
            # (`agent::is_plain_user_text`, the same distinction). Its folded
            # words were said; what the tool returned was not (a file or a
            # page), so only the text blocks count, less harness text.
            results = any(isinstance(b, dict) and b.get("type") == "tool_result"
                          for b in m.get("content") or [])
            if not results:
                # Any turn the owner sends decides the stretch, a picture
                # with no words included (review of #559, pass 4).
                state["in_stretch"] = VOICE_MARK in text or state["spoken_next"]
                state["spoken_next"] = False
                state["heard"] = state["heard"] or state["in_stretch"]
                if state["opened"] is None:
                    state["opened"] = state["in_stretch"]
                # What the owner said, less what a door or a compaction
                # folded beside it (review of #559, pass 6).
                state["last_user"] = " ".join(
                    without_voice_block(b.get("text", "")) for b in m.get("content") or []
                    if isinstance(b, dict) and b.get("type") == "text" and not derived(b.get("text", "")))
            if state["in_stretch"]:
                for b in m.get("content") or []:
                    if isinstance(b, dict) and b.get("type") == "text" and not derived(b.get("text", "")):
                        yield without_voice_block(b.get("text", ""))
        elif m.get("role") == "assistant":
            said = " ".join(words(text))
            if state["in_stretch"]:
                yield from spoken(m)
            elif said and any(f" {d} " in f" {said} " for d in directed):
                # A directed reply: it was spoken, and so was what it answers.
                state["heard"] = True
                yield from spoken(m)
                if state["last_user"] is not None:
                    yield state["last_user"]

    convo = []
    seen = set()
    header = []
    for r in records:
        kind = r.get("record")
        if kind == "meta" and isinstance(r.get("title"), str):
            header.append(r["title"])
        elif kind == "title" and isinstance(r.get("title"), str):
            # `title::due` renames at owner turns 1, 3 and 8 from the owner's
            # turns oldest-first, a spoken one included — so a rename after a
            # spoken turn can be written from it, whichever turn opened the
            # chat. One before any is typed words only, and a title runs to
            # 48 characters, enough for a shingle (review of #559, pass 7).
            if state["heard"]:
                yield r["title"]
        elif kind == "notes":
            # A spoken turn's voice note, recorded ahead of the owner's
            # message it guides: that message was said (2026-10-06).
            if any(isinstance(n, str) and n.startswith(VOICE_NOTE_STEM) for n in r.get("notes") or []):
                state["spoken_next"] = True
        elif kind == "extend":
            # Harness text folded onto the last message (`Record::Extend`):
            # kept for the replay, never read as said.
            index = r.get("index")
            if isinstance(index, int) and index + 1 == len(convo) and isinstance(r.get("blocks"), list):
                convo[-1] = dict(convo[-1], content=list(convo[-1].get("content") or []) + r["blocks"])
                seen.add(message_key(convo[-1]))
        elif kind == "rewrite":
            after = [m for m in r.get("messages") or [] if isinstance(m, dict)]
            text = folded(convo, after)
            if text is not None:
                # A fold goes on with the turn it joins, as steering does;
                # one that carries the voice block opens a stretch (review of
                # #559, pass 4: a compaction's new text is not a barge-in).
                if text.strip() and not derived(text):
                    state["in_stretch"] = state["in_stretch"] or VOICE_MARK in text or state["spoken_next"]
                    state["spoken_next"] = False
                    state["heard"] = state["heard"] or state["in_stretch"]
                    state["last_user"] = without_voice_block(text)
                    if state["in_stretch"]:
                        yield without_voice_block(text)
            else:
                # A compaction. `Session::record_run` writes a run that
                # compacted itself as the compacted state *plus* every turn
                # the loop produced after it, in this one record — those
                # turns are nowhere else (review of #559, pass 5). The head
                # it rebuilt (summary, carried state) is harness text, and
                # the turns it kept were read when they were recorded.
                for m in after:
                    k = message_key(m)
                    if k[1] and k not in seen:
                        yield from turn(m)
            convo = after
            seen.update(message_key(m) for m in after)
        elif kind == "message":
            convo.append(r)
            seen.add(message_key(r))
            yield from turn(r)
    if state["opened"]:
        yield from header


def persona_glob(rel):
    """`rel` under every persona folder, the live ones and the ones the owner
    removed: `persona::remove` moves a whole folder to
    `personas/removed/<name>-<stamp>-<id>/`, and its chats, profile and people
    are no less persona data there (review of #841)."""
    return glob.glob(f"{MECHA}/personas/*/{rel}") + glob.glob(f"{MECHA}/personas/removed/*/{rel}")


def corpus():
    """(shingles, short phrases, session ids, persona names) from ~/.mecha."""
    said = []
    ids = set()
    names = set()
    for toml in persona_glob("persona.toml"):
        d = os.path.dirname(toml) + "/"
        base = os.path.basename(d.rstrip("/"))
        if "/personas/removed/" in toml:
            # `persona::remove` names the folder `{name}-{stamp}-{id8}`, and
            # persona.toml carries no name, so the name is the folder's
            # front (review of #841).
            m = re.fullmatch(r"(.+)-\d{8}T\d{6}Z-[0-9a-f]{8}", base)
            if m:
                names.add(m.group(1).lower())
        else:
            names.add(base.lower())
        # How the persona is addressed and drawn, which is what a fixture
        # or a doc would spell (review of #557): `display` and its words,
        # and `character`.
        try:
            text = open(toml, errors="replace").read()
        except OSError:
            text = ""
        for key in ("display", "character"):
            m = re.search(rf'^\s*{key}\s*=\s*"([^"]*)"', text, re.M)
            if m and m.group(1).strip():
                value = m.group(1).strip().lower()
                names.add(value)
                # A display's words are how a persona is addressed; a
                # character is a library id, matched whole, since its
                # parts are often this project's own words.
                if key == "display":
                    names.update(w for w in words(value) if len(w) >= 4)
    # Read whole: every persona chat, and every session that is a call.
    whole = persona_glob("sessions/*.jsonl")
    # Read for their spoken turns only: any other session a call spoke into
    # (a web chat, a test session, one from before `kind` existed). The rest
    # of such a chat is the owner typing — often mecha's own development —
    # and taking it whole made ordinary repository prose ("cargo test -p
    # mecha-core") read as conversation (review of #557, follow-up).
    partly = []
    for f in glob.glob(f"{MECHA}/sessions/*.jsonl"):
        try:
            with open(f, errors="replace") as fh:
                kind = json.loads(fh.readline()).get("kind")
                if kind == "voice":
                    whole.append(f)
                else:
                    rest = fh.read()
                    if VOICE_MARK in rest or VOICE_NOTE_STEM in rest:
                        partly.append(f)
        except (OSError, ValueError) as e:
            print(f"check-private: the session {f} could not be read ({e}); refusing rather than passing unread.")
            sys.exit(2)
    whole_set = set(whole)
    for f in whole + partly:
        ids.add(os.path.basename(f)[: -len(".jsonl")])
        with open(f, errors="replace") as fh:
            # Streamed when read whole: a transcript holds pictures, and only
            # the replay needs the records at once (review of #559, pass 6).
            records = []
            for line in fh:
                try:
                    r = json.loads(line)
                except ValueError:
                    continue
                if f in whole_set:
                    said.extend(spoken(r))
                elif isinstance(r, dict):
                    records.append(r)
        if f in whole_set:
            continue
        # The block in the system prompt and in no owner turn: a standalone
        # `mecha voice-serve`, whose kind reads "test" rather than "voice"
        # under `MECHA_SESSION_KIND=test`. Every turn of it was spoken, so it
        # is read whole rather than found empty (review of #559, pass 7) —
        # but only on that shape: the mark in a tool result or a reply is a
        # session that read the voice code or this guard (pass 8).
        voiced_prompt = any(r.get("record") == "config" and VOICE_MARK in str(r.get("system_prompt") or "")
                            for r in records)
        if voiced_prompt and not any(VOICE_MARK in text for text in user_texts(records)):
            for r in records:
                said.extend(spoken(r))
        else:
            said.extend(spoken_turns(records))
    # The owner's saved picture prompts: only their chat-derived `words`, never
    # the compiler's own sentences, which the repository holds by design.
    for f in persona_glob("sessions/*.prompts.log") + glob.glob(f"{MECHA}/sessions/*.prompts.log"):
        try:
            with open(f, errors="replace") as fh:
                for line in fh:
                    try:
                        r = json.loads(line)
                    except ValueError:
                        continue
                    if isinstance(r, dict):
                        said.extend(w for w in (r.get("words") or []) if isinstance(w, str))
        except OSError as e:
            print(f"check-private: the prompt log {f} could not be read ({e}); refusing rather than passing unread.")
            sys.exit(2)
    for db in persona_glob("memory.db") + glob.glob(f"{MECHA}/personas/shared.db"):
        said.extend(read_memory(db))
    said.extend(persona_prose())
    # The worker journal is this machine's; a test of the check itself sets
    # CHECK_PRIVATE_JOURNAL=0 and reads only the store it built.
    if os.environ.get("CHECK_PRIVATE_JOURNAL", "1") == "0":
        journal = ""
    else:
        journal = read_journal()
    for line in journal.splitlines():
        m = re.search(r"(?:Generating TTS|Transcription:) \[(.*)\]", line)
        if m:
            said.append(m.group(1))
    shingles, phrases = set(), set()
    for text in said:
        w = words(text)
        shingles |= grams(w, SHINGLE)
        for n in range(3, SHINGLE):
            phrases |= grams(w, n)
    # Persona folders with no chats yet still have names to refuse.
    return shingles, phrases, ids, names, bool(whole or partly or names)


def persona_prose():
    """What the owner wrote of each persona and its people, read as text a
    fixture could copy: `identity.md` and `motivation.md`, and each person's
    role and description and each tie event's label and context in
    `world.db`. Matched by runs of words, like a conversation (the owner's
    ruling, 2026-11-03: no persona data; review of #841). A store that
    exists and does not read refuses."""
    out = []
    # The live files and every saved version of them: a version keeps the
    # profile and the rendered people section after a person is forgotten
    # (review of #841).
    patterns = ["identity.md", "motivation.md", "story.toml", "routine.toml",
                "routine.notes.md", "life.toml", "routine.draft.toml", "life.draft.toml"]
    patterns += [f"versions/*/{name}" for name in ("identity.md", "motivation.md", "people.md")]
    patterns += ["versions/*/relationships/*.md"]
    files = [f for pattern in patterns for f in persona_glob(pattern)]
    # The owner's notes about themselves (the store's and each group's) and
    # the relationship templates a persona names; a starter template is the
    # repository's own text and in_head excuses it (review of #841).
    files += glob.glob(f"{MECHA}/personas/about-me.md") + glob.glob(f"{MECHA}/personas/groups/*/about-me.md")
    files += glob.glob(f"{MECHA}/personas/relationships/*.md")
    for f in files:
        try:
            with open(f, errors="replace") as fh:
                out.append(fh.read())
        except OSError as e:
            print(f"check-private: {f} could not be read ({e}); refusing rather than passing unread.")
            sys.exit(2)
    for db in persona_glob("world.db"):
        try:
            conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
            try:
                # Every text value of every table, as memory.db is read: a
                # column added by a later migration (a fact, an event's
                # title, a plan) is read without this list growing (review
                # of #841). Ids and closed words make no run of six.
                tables = [r[0] for r in conn.execute(
                    "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")]
                for table in tables:
                    for row in conn.execute(f'SELECT * FROM "{table}"'):
                        out.extend(v for v in row if isinstance(v, str))
            finally:
                conn.close()
        except sqlite3.Error as e:
            print(f"check-private: the people store {db} could not be read ({e}); refusing rather than passing unread.")
            sys.exit(2)
    # A proposal's prose, waiting on the owner, as its names are.
    for f in persona_glob("people.draft.json"):
        try:
            with open(f, errors="replace") as fh:
                draft = json.load(fh)
        except (OSError, ValueError) as e:
            print(f"check-private: the people draft {f} could not be read ({e}); refusing rather than passing unread.")
            sys.exit(2)
        for p in (draft.get("people") if isinstance(draft, dict) else None) or []:
            if isinstance(p, dict):
                out.extend(v for k in ("role", "description", "label")
                           if isinstance(v := p.get(k), str))
    return out


def people_names():
    """Everyone in a persona's life, by name: the People tab (`world.db`'s
    `people`, name and aliases) and the household in `life.toml`. A store
    that exists and does not read refuses, never passes unread: a persona's
    people are exactly what a fixture would borrow (the owner's ruling,
    2026-11-03)."""
    out = set()
    for db in persona_glob("world.db"):
        try:
            conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
            try:
                has = conn.execute(
                    "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'people'"
                ).fetchone()
                if has:
                    for name, aliases in conn.execute("SELECT name, aliases FROM people"):
                        if isinstance(name, str) and name.strip():
                            out.add(name.strip())
                        try:
                            listed = json.loads(aliases or "[]")
                        except (ValueError, TypeError):
                            listed = []
                        # Only a list: a bare string would iterate as letters.
                        for a in listed if isinstance(listed, list) else []:
                            if isinstance(a, str) and a.strip():
                                out.add(a.strip())
            finally:
                conn.close()
        except sqlite3.Error as e:
            print(f"check-private: the people store {db} could not be read ({e}); refusing rather than passing unread.")
            sys.exit(2)
    # The profile, a waiting draft of it and the one it replaced: a name is
    # in a persona's life before approval and after removal too (review of
    # #841).
    for pattern in ("life.toml", "life.draft.toml", "life.previous.toml"):
        for f in persona_glob(pattern):
            try:
                with open(f, "rb") as fh:
                    life = tomllib.load(fh)
            except (OSError, ValueError) as e:
                print(f"check-private: the life profile {f} could not be read ({e}); refusing rather than passing unread.")
                sys.exit(2)
            for h in life.get("household", []) or []:
                if isinstance(h, dict) and isinstance(h.get("person"), str) and h["person"].strip():
                    out.add(h["person"].strip())
    # People a model proposed from identity.md, waiting on the owner.
    for f in persona_glob("people.draft.json"):
        try:
            with open(f, errors="replace") as fh:
                draft = json.load(fh)
        except (OSError, ValueError) as e:
            print(f"check-private: the people draft {f} could not be read ({e}); refusing rather than passing unread.")
            sys.exit(2)
        for p in (draft.get("people") if isinstance(draft, dict) else None) or []:
            if not isinstance(p, dict):
                continue
            for n in [p.get("name")] + (p.get("aliases") if isinstance(p.get("aliases"), list) else []):
                if isinstance(n, str) and n.strip():
                    out.add(n.strip())
    # Everyone a saved version named: a person removed from the People tab
    # leaves world.db but stays in each snapshot of the rendered section
    # (`network::prompt_section`), so the name stays refused (review of
    # #841).
    for f in persona_glob("versions/*/people.md"):
        try:
            with open(f, errors="replace") as fh:
                out.update(section_names(fh.read()))
        except OSError as e:
            print(f"check-private: {f} could not be read ({e}); refusing rather than passing unread.")
            sys.exit(2)
    # The owner's own list of words that may stay, kept beside the store and
    # never in a repository: an ordinary word that is also someone's name
    # ("Max"), allowed knowingly rather than by --no-verify.
    allowed = set()
    allow = f"{MECHA}/check-private.allow"
    if os.path.exists(allow):
        try:
            with open(allow, errors="replace") as fh:
                allowed = {l.strip() for l in fh if l.strip() and not l.startswith("#")}
        except OSError as e:
            print(f"check-private: {allow} could not be read ({e}); refusing rather than passing unread.")
            sys.exit(2)
    # A one-letter name would refuse every line holding that letter alone.
    return {n for n in out if len(n) >= 2 and n not in allowed}


def section_names(text):
    """The people a rendered people section names, read by its own headings
    (`network::prompt_section`): a close person's line (`- Name (role),
    also called A, B. ...`), the comma lists after "Others in your life:"
    and "No longer in your life:" (`Name (role)`, an `ended ...` note
    skipped), and the pairs after "Between them:" (`A and B: tie, tense`,
    names only: a tie's notes are words, not people; review of #841)."""
    def top_level(rest, sep):
        depth, part, parts = 0, "", []
        i = 0
        while i < len(rest):
            ch = rest[i]
            depth += ch == "("
            depth -= ch == ")"
            if depth == 0 and rest.startswith(sep, i):
                parts.append(part)
                part = ""
                i += len(sep)
                continue
            part += ch
            i += 1
        parts.append(part)
        return [p.strip() for p in parts if p.strip()]

    out = set()
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("- "):
            body = line[2:]
            out.add(re.split(r" \(|,|\. ", body, maxsplit=1)[0].strip().rstrip("."))
            m = re.search(r"also called ([^.(]*)", body)
            if m:
                out.update(a.strip() for a in m.group(1).split(",") if a.strip())
        elif line.startswith(("Others in your life: ", "No longer in your life: ")):
            rest = line.split(": ", 1)[1].rstrip(".")
            for part in top_level(rest, ", "):
                if not part.startswith("ended "):
                    out.add(part.split(" (", 1)[0].strip())
        elif line.startswith("Between them: "):
            rest = line.split(": ", 1)[1].rstrip(".")
            for pair in top_level(rest, "; "):
                out.update(n.strip() for n in pair.split(":", 1)[0].split(" and ") if n.strip())
    return {n for n in out if n and len(n.split()) <= 4}


def lora_registry():
    """(phrases that refuse, {word: field} that only warn) from the owner's
    LoRA registry. A registry that exists and cannot be read is a refusal
    (exit 2), as an unreadable session store is, never a pass."""
    paths = [f"{MECHA}/loras.toml"]
    config = f"{MECHA}/config.toml"
    if os.path.exists(config):
        try:
            with open(config, "rb") as fh:
                old = tomllib.load(fh).get("video", {}).get("loras")
        except (OSError, ValueError) as e:
            print(f"check-private: {config} could not be read ({e}), so the old LoRA registry it names is unknown; refusing rather than passing unread.")
            sys.exit(2)
        if isinstance(old, str):
            paths.append(os.path.expanduser(old))
    refuse, warn = set(), {}
    for path in paths:
        if not os.path.exists(path):
            continue
        try:
            with open(path, "rb") as fh:
                entries = tomllib.load(fh).get("lora", [])
        except (OSError, ValueError) as e:
            print(f"check-private: the LoRA registry {path} could not be read ({e}); refusing rather than passing unread.")
            sys.exit(2)
        for e in entries if isinstance(entries, list) else []:
            if not isinstance(e, dict):
                continue
            for key in ("file", "frames", "references"):
                v = e.get(key)
                if isinstance(v, str) and v.strip():
                    stem = os.path.basename(v.strip())
                    stem = stem[: -len(".safetensors")] if stem.endswith(".safetensors") else stem
                    if stem:
                        refuse.add(stem.lower())
            for key in ("name", "trigger"):
                v = e.get(key)
                if not isinstance(v, str) or not v.strip():
                    continue
                v = v.strip().lower()
                if len(v.split()) > 1 or re.search(r"[_\-0-9]", v):
                    refuse.add(v)
                else:
                    warn.setdefault(v, key)
    return refuse, warn


def phrase_in(phrase, line):
    """`phrase` as a whole phrase in `line`, any case."""
    return re.search(rf"(?<![A-Za-z0-9_]){re.escape(phrase)}(?![A-Za-z0-9_])", line, re.I) is not None


def run_git(cmd):
    """A git command's output; one that fails is refused, never read as
    "nothing added" (review of #557 — the silently-degrading guard)."""
    r = subprocess.run(cmd, capture_output=True, text=True, errors="replace")
    if r.returncode != 0:
        print(f"check-private: `{' '.join(cmd)}` failed; refusing rather than passing unread.")
        print(r.stderr.strip())
        sys.exit(2)
    return r.stdout


def diff_lines(out, where=""):
    """(path, line number, text) for every line a unified diff adds. Header
    lines are recognised only outside a hunk — inside one, an added line
    whose own text starts "++ " is content, not a header (review of #557). A
    `+++` header it cannot read is refused: only `/dev/null` means nothing
    added."""
    path, num, new_left, old_left = None, 0, 0, 0
    for line in out.splitlines():
        if new_left or old_left:
            if line.startswith("+"):
                if path:
                    yield path, num, line[1:]
                num += 1
                new_left -= 1
            elif line.startswith("-"):
                old_left -= 1
            elif line.startswith("\\"):
                pass  # "\ No newline at end of file"
            else:
                num += 1
                new_left -= 1
                old_left -= 1
            continue
        if line.startswith("+++ "):
            target = line[4:]
            if target.startswith("b/"):
                path = target[2:]
            elif target == "/dev/null":
                path = None
            else:
                print(f"check-private: cannot read the diff header {target!r}{where}; refusing.")
                sys.exit(2)
        elif line.startswith("@@"):
            m = re.match(r"@@ -\d+(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", line)
            if not m:
                print(f"check-private: cannot read the hunk header {line!r}{where}; refusing.")
                sys.exit(2)
            old_left = int(m.group(1)) if m.group(1) is not None else 1
            num = int(m.group(2))
            new_left = int(m.group(3)) if m.group(3) is not None else 1


# Prefixes and helpers pinned, so no one's git config (diff.noprefix,
# diff.mnemonicPrefix, an external diff driver) changes what is parsed
# (review of #557).
DIFF = ["git", "-c", "core.quotepath=false", "diff", "--unified=0", "--no-color",
        "--no-ext-diff", "--src-prefix=a/", "--dst-prefix=b/"]


def added_lines(args):
    """(path, line number, text) for every line the change adds: the staged
    diff; with `--message FILE` (the commit-msg hook), every line of a
    commit message, which goes public as surely as a diff; with `--range
    A..B` (the pre-push hook), every commit's own diff *and message*, one by
    one — an endpoint diff would never read text added and then rewritten
    inside the range, which is exactly a `--no-verify` WIP branch (review of
    #557)."""
    if args and args[0] == "--text":
        # A prompt written for a driven task (DRIVER-DESIGN.md D3b): markdown,
        # so its headings start with `#`, and `--message` would skip them as
        # git's own instruction lines.
        with open(args[1], errors="replace") as fh:
            for num, line in enumerate(fh, 1):
                yield "text", num, line.rstrip("\n")
        return
    if args and args[0] == "--message":
        with open(args[1], errors="replace") as fh:
            for num, line in enumerate(fh, 1):
                if not line.startswith("#"):  # git's own instructions
                    yield "commit message", num, line.rstrip("\n")
        return
    if args and args[0] == "--range":
        # A commit already on the public branch is the repository's own, not
        # this push's: a branch that merged main carries main's commits in
        # its range, and they went public when main took them.
        public = ["--not", *PUBLIC] if PUBLIC else []
        commits = run_git(["git", "rev-list", "--reverse", args[1]] + public).split()
        for c in commits:
            short = c[:8]
            parents = run_git(["git", "rev-list", "--parents", "-n", "1", c]).split()[1:]
            bases = parents or ["4b825dc642cb6eb9a060e54bf8d69288fbee4904"]
            # Each commit's lines are their own passages: a run that exists
            # only by joining two commits' lines is not what the push adds.
            diffs = [run_git(DIFF + [b, c]) for b in bases]
            for path, num, text in new_against_all(diffs, f" in {short}"):
                yield f"{path} (in {short})", num, text
            message = run_git(["git", "log", "-n", "1", "--format=%B", c])
            for num, line in enumerate(message.splitlines(), 1):
                yield f"commit message of {short}", num, line
        return
    # A merge being committed: only what the resolution adds against every
    # side, so the text merged in from main is not read as this change's.
    # Outside one, the bare form, which also reads a first commit's index
    # against an unborn HEAD.
    heads = merging()
    if heads:
        yield from new_against_all([run_git(DIFF + ["--cached", h]) for h in ["HEAD"] + heads])
    else:
        yield from diff_lines(run_git(DIFF + ["--cached"]))


def new_against_all(diffs, where=""):
    """The lines every one of `diffs` adds — each a diff from one parent into
    the same tree, so a line's number names the same line in all of them. One
    diff is a plain commit's; more is a merge's, and a line any parent already
    had came in with that parent: the text a branch merges in from main is
    main's, not the branch's (the owner's ruling, 2026-10-06). What a
    resolution writes that no side had is read."""
    first = list(diff_lines(diffs[0], where))
    for other in diffs[1:]:
        keep = {(p, n) for p, n, _ in diff_lines(other, where)}
        first = [(p, n, t) for p, n, t in first if (p, n) in keep]
    yield from first


def merging():
    """The commits being merged in while a merge is in progress
    (`MERGE_HEAD`, one per line for an octopus), or none."""
    path = run_git(["git", "rev-parse", "--git-path", "MERGE_HEAD"]).strip()
    try:
        with open(path) as fh:
            return [h for h in fh.read().split() if h]
    except FileNotFoundError:
        return []


BASE = ["HEAD"]
# The public branch a push goes beside (`--public REF`, the pre-push hook's
# `<remote>/HEAD`), or none.
PUBLIC = []
# `--text FILE`: the checked file's own path in the repository, if it is one.
# Its committed copy is never "what the repository already says", or a
# prompt checked after it lands would excuse itself (review of #852).
SELF = []


def in_head(normalised, head_cache={}):
    """Whether the repository already says this before the change — the
    harness's own words. `HEAD` for a commit, and while a merge is in
    progress each commit being merged in; the range's base for a push, whose
    `HEAD` is the change itself, and the public branch it goes beside — text
    on main is the repository's own, though this branch's base predates it
    (the owner's ruling, 2026-10-06). Each tree's files are read as one run
    of words — prose here is wrapped at ~80 columns, and a wrapped harness
    sentence is still the repository's — but files are kept apart by a
    separator no word can match: a run that only exists by straddling two
    files is not something the repository says (review of #557)."""
    for rev in BASE + PUBLIC:
        if rev not in head_cache:
            head_cache[rev] = tree_words(rev)
        if f" {normalised} " in f" {head_cache[rev]} ":
            return True
    return False


def in_head_exact(text, cache={}):
    """Whether the repository already holds `text` exactly (any case): a
    multi-part id ("brine-ledger") is excused only by itself, never by its
    parts appearing apart (review of #841)."""
    if text not in cache:
        cache[text] = any(
            # `:/` and `top`: SELF is the toplevel's path, and a bare pathspec
            # is the cwd's (review of #852, pass 2).
            subprocess.run(["git", "grep", "-q", "-I", "-i", "-F", "-e", text, rev, "--", ":/",
                            *[f":(top,exclude){p}" for p in SELF]],
                           capture_output=True).returncode == 0
            for rev in BASE + PUBLIC)
    return cache[text]


def tree_words(rev):
    """Every file of `rev` as one run of words, files apart."""
    # Per file: `git grep -h` gives no file boundaries, so ask with them.
    listing = subprocess.run(["git", "grep", "--full-name", "-I", "-z", "-e", "", rev, "--", ":/"],
                             capture_output=True, text=True, errors="replace").stdout
    files = {}
    for rec in listing.split("\n"):
        # `<rev>:<path>\0<line>` with -z: path and text split on the NUL.
        if "\0" not in rec:
            continue
        path, text = rec.split("\0", 1)
        if path.split(":", 1)[-1] in SELF:
            continue
        files.setdefault(path, []).append(text)
    return " | ".join(" ".join(words(" ".join(lines))) for lines in files.values())


def main(args):
    while "--public" in args:
        i = args.index("--public")
        if i + 1 >= len(args):
            print("check-private: --public needs a ref; refusing.")
            return 2
        PUBLIC.append(run_git(["git", "rev-parse", "--verify", f"{args[i + 1]}^{{commit}}"]).strip())
        args = args[:i] + args[i + 2:]
    if args and args[0] == "--text" and (len(args) < 2 or not os.path.isfile(args[1])):
        print("check-private: --text needs a file that exists; refusing.")
        return 2
    if args and args[0] == "--text":
        top = run_git(["git", "rev-parse", "--show-toplevel"]).strip()
        rel = os.path.relpath(os.path.realpath(args[1]), os.path.realpath(top))
        if not rel.startswith(".."):
            SELF.append(rel)
    if args and args[0] == "--range":
        BASE[0] = args[1].split("..")[0]
    elif not args or args[0] == "--staged":
        BASE.extend(merging())
    shingles, phrases, ids, names, found = corpus()
    people = people_names()
    # A store with people and no persona.toml still has names to refuse.
    found = found or bool(people)
    lora_refuse, lora_warn = lora_registry()
    if not found:
        # On the machine that holds the conversations, set
        # CHECK_PRIVATE_REQUIRE=1: a mistyped MECHA_HOME or a hook run as
        # another user then refuses instead of passing (review of #557), as
        # MECHA_TEST_REQUIRE_BACKENDS does for skipped tests. A LoRA registry
        # found there does not stand in for the conversations (review of
        # #749).
        if os.environ.get("CHECK_PRIVATE_REQUIRE") == "1":
            print(f"check-private: no conversations under {MECHA}, and CHECK_PRIVATE_REQUIRE=1; refusing.")
            return 2
        if not (lora_refuse or lora_warn):
            print("check-private: no conversations on this machine to compare against; passing.")
            return 0
    findings = []
    # The guard's own file, under whatever label the mode gives its path.
    lines = [(p, n, t) for p, n, t in added_lines(args)
             if not p.split(" (in ")[0].endswith("check-private.py")]
    # Passages: runs of consecutive added lines in one file, read as one text,
    # so a sentence wrapped across lines — which prose here always is — is
    # still a run of words and a quote (review of #557). Ids and names are
    # line-local and checked per line.
    # Names excused because the repository already spells them: one warning
    # per name at the end, never one per line.
    excused = {}
    passages = []
    for p, n, t in lines:
        if passages and passages[-1][0] == p and passages[-1][2] == n - 1:
            passages[-1][2] = n
            passages[-1][3].append(t)
        else:
            passages.append([p, n, n, [t]])
    for p, first, last, texts in passages:
        text = " ".join(texts)
        where = f"{first}" if first == last else f"{first}-{last}"
        hit = None
        for g in grams(words(text), SHINGLE) & shingles:
            if not in_head(g):
                hit = "words said in a conversation or written of a persona"
                break
        if not hit:
            for m in QUOTE.finditer(text):
                raw = next(x for x in m.groups() if x)
                # A measurement's stamp is not something said: the day a
                # row is measured is a day a chat names (2026-12-11). Only
                # the exact ISO shape — a phone number is digits and dashes
                # too — and only a recent day: a birthday or an
                # anniversary is persona data, and a stamp is written
                # within weeks of the day it records (review of #987).
                if is_recent_stamp(raw):
                    continue
                q = " ".join(words(raw))
                if 3 <= len(q.split()) < SHINGLE and q in phrases and not in_head(q):
                    hit = "a quoted phrase said in a conversation"
                    break
        # Registry text by the passage's words, so a trigger wrapped across
        # two lines, or behind a comment marker on each, is still a phrase
        # (review of #749).
        if not hit and lora_refuse:
            said = f" {' '.join(words(text))} "
            for phrase in lora_refuse:
                w = " ".join(words(phrase))
                if w and f" {w} " in said and not in_head(w):
                    hit = "text from the owner's LoRA registry"
                    break
        if hit:
            findings.append((p, where, hit))
    for p, n, t in lines:
        hit = None
        for sid in SESSION_ID.findall(t):
            if sid in ids:
                hit = "a real persona or voice session id"
                break
        if not hit:
            for name in names:
                if not re.search(rf"\b{re.escape(name)}\b", t, re.I):
                    continue
                # Excused when the repository already holds the word in any
                # case, since a display's longer words are often ordinary
                # English ("Marsh"), and a refusal that cannot name its word
                # cannot be acted on; but said when excused, so a real use
                # is looked at, never passed silently (review of #841).
                single = re.fullmatch(r"\w+", name) is not None
                if in_head(name) if single else in_head_exact(name):
                    excused.setdefault(name, []).append(f"{p}:{n}")
                    continue
                hit = "the name of one of the owner's personas"
                break
        if not hit:
            # A capitalised use only: "Will" is a person, "will" a word,
            # whatever case the store happened to spell the name in (review
            # of #841).
            for name in people:
                # Unicode word edges, so a name inside a longer word is not
                # it, in any script (review of #841).
                pattern = rf"(?<!\w){re.escape(name)}(?!\w)"
                cased = name.upper() != name.lower()
                # A name in a script with case is a person only when
                # capitalised; one without case (Hebrew, Arabic, CJK) has no
                # capital to test, so any use is the name, never passed.
                # Cased: any capitalised spelling (DeShawn stored, Deshawn
                # written) except a shout (u32::MAX for a person named Max),
                # unless the name was stored in capitals; never the
                # lowercase word.
                shout_ok = name.isupper()
                spots = [m for m in re.finditer(pattern, t, re.I)
                         if not cased or (m.group(0)[:1].isupper()
                                          and (shout_ok or len(m.group(0)) < 2 or not m.group(0).isupper()))]
                if not spots:
                    continue
                person_col = spots[0].start() + 1
                # Never excused by the repository already using the word: an
                # ordinary first name (Max, Grace, May) is in its prose, and
                # an excuse would pass exactly the names this exists for. A
                # made-up name that collides is renamed (review of #841).
                # The column, so a sentence-initial ordinary word that is also
                # someone's name can be told from a real use (review of #841).
                hit = f"the name of someone in a persona's life (column {person_col})"
                break
        if hit:
            findings.append((p, n, hit))
        else:
            for word, field in lora_warn.items():
                if phrase_in(word, t) and not in_head(word):
                    print(f"check-private: warning: {p}:{n} has a word that is a LoRA registry `{field}`; check it is not one of the owner's LoRAs.")
                    break
    for name, where in sorted(excused.items()):
        shown = ", ".join(where[:3]) + (f" and {len(where) - 3} more" if len(where) > 3 else "")
        print(f"check-private: warning: `{name}`, a persona's name the repository already uses, appears at {shown}; check each is the made-up one.")
    if not findings:
        return 0
    print("check-private: refusing — this change carries conversation text, persona data or LoRA")
    print("registry text (owner's rulings, 2026-10-04, 2026-10-23 and 2026-11-03: none belongs in")
    print("this repository).")
    for path, num, hit in findings[:40]:
        print(f"  {path}:{num}: {hit}")
    print("Replace it with made-up text of the same shape. The words are not printed here.")
    print(f"An ordinary word that is also someone's name may be allowed in {MECHA}/check-private.allow (one per line).")
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
