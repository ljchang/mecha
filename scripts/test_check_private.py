"""The guard that keeps conversation text out of this repository
(`check-private.py`), measured both ways (review of #557).

CI has no conversations, so the guard always passes there; this builds a
made-up store under a scratch MECHA_HOME and a scratch git repository, and
checks that a sentence from the store is refused, the same sentence already in
the repository is excused, a persona's name and a real session id are refused,
an unreadable range fails closed, and an empty store passes saying so. Nothing
here reads the machine's real conversations or journal. Run:
`python3 scripts/test_check_private.py`."""

import json
import shutil
import sqlite3
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
GUARD = os.path.join(HERE, "check-private.py")
SAID = "The lighthouse keeper painted every second stair a pale blue colour."
SESSION = "20990101T000000-0a1b2c3d"
# Said too, and never on main in the merge tests: what a branch adds itself.
ALSO = "The orchard gate was left open so the goats could find the clover field."


def git(repo, *args):
    return subprocess.run(["git", "-C", repo, *args], capture_output=True, text=True, check=True).stdout


class Guard(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = self.tmp.name
        self.home = os.path.join(root, "home")
        persona = os.path.join(self.home, "personas", "quillon")
        os.makedirs(os.path.join(persona, "sessions"))
        open(os.path.join(persona, "persona.toml"), "w").write(
            'name = "quillon"\ndisplay = "Quillon Marsh"\ncharacter = "tessaly"\n')
        with open(os.path.join(persona, "sessions", f"{SESSION}.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": SESSION}) + "\n")
            f.write(json.dumps({"record": "message", "role": "assistant",
                                "content": [{"type": "text", "text": SAID}]}) + "\n")
            f.write(json.dumps({"record": "message", "role": "assistant",
                                "content": [{"type": "text", "text": ALSO}]}) + "\n")
        self.repo = os.path.join(root, "repo")
        os.makedirs(self.repo)
        git(self.repo, "init", "-q")
        git(self.repo, "config", "user.email", "t@example.com")
        git(self.repo, "config", "user.name", "t")
        open(os.path.join(self.repo, "README"), "w").write("start\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "start")

    def tearDown(self):
        self.tmp.cleanup()

    def run_guard(self, *args, home=None, cwd=None):
        env = dict(os.environ, MECHA_HOME=home or self.home, CHECK_PRIVATE_JOURNAL="0")
        return subprocess.run([sys.executable, GUARD, *args], cwd=cwd or self.repo, env=env,
                              capture_output=True, text=True)

    def stage(self, name, text):
        open(os.path.join(self.repo, name), "w").write(text)
        git(self.repo, "add", name)

    def test_a_sentence_from_a_conversation_is_refused_and_not_printed(self):
        self.stage("fixture.py", f"X = {SAID!r}\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("fixture.py:1: words said in a conversation", r.stdout)
        self.assertNotIn("lighthouse", r.stdout)

    def test_a_prompt_logs_words_are_refused_and_its_template_is_not(self):
        # The owner's saved picture prompts: the chat's words in them are
        # read, the compiler's own sentences (in the repository by design)
        # are not.
        words = "the ferryman ties a crimson ribbon around the old brass bell"
        template = "Each of the two people from the images appears exactly once"
        log = os.path.join(self.home, "personas", "quillon", "sessions", f"{SESSION}.prompts.log")
        with open(log, "w") as f:
            f.write(json.dumps({"prompt": f"{words}. {template}.", "words": [words]}) + "\n")
        self.stage("fixture.py", f"X = {words!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)
        git(self.repo, "reset", "-q")
        self.stage("compile.py", f"T = {template!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 0)

    def test_a_short_quoted_phrase_is_refused(self):
        self.stage("fixture.py", 'X = "every second stair"\n')
        self.assertEqual(self.run_guard("--staged").returncode, 1)

    def test_a_recent_quoted_date_is_a_stamp_and_an_old_one_or_a_number_is_not(self):
        # A day a chat named is still the day a row was measured; a
        # birthday has the same shape and is persona data, and a phone
        # number has the digits-and-dashes look. Both are refused.
        import datetime
        today = datetime.date.today().isoformat()
        log = os.path.join(self.home, "personas", "quillon", "sessions", f"{SESSION}.jsonl")
        with open(log, "a") as f:
            for said in (f'it is "{today}" today', 'born "2019-04-02" at home',
                         'call "555-867-5309" tonight'):
                f.write(json.dumps({"record": "message", "role": "user",
                                    "content": [{"type": "text", "text": said}]}) + "\n")
        self.stage("row.rs", f'date: "{today}",\n')
        self.assertEqual(self.run_guard("--staged").returncode, 0)
        for refused in ('born: "2019-04-02",\n', 'phone: "555-867-5309",\n'):
            git(self.repo, "reset", "-q")
            self.stage("row.rs", refused)
            self.assertEqual(self.run_guard("--staged").returncode, 1, refused)

    def test_text_already_in_the_repository_is_excused(self):
        # The harness's own sentences are spoken in conversations too.
        self.stage("a.py", f"X = {SAID!r}\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "already here")
        self.stage("b.py", f"Y = {SAID!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 0)

    def test_a_persona_name_and_a_real_session_id_are_refused(self):
        self.stage("doc.md", "A note about Quillon.\n")
        self.assertIn("of the owner's personas", self.run_guard("--staged").stdout)
        git(self.repo, "reset", "-q")
        self.stage("doc.md", f"see {SESSION}\n")
        self.assertIn("session id", self.run_guard("--staged").stdout)

    def test_a_sentence_split_across_two_files_is_not_excused(self):
        # The repository "says" a run only within one file: words that meet
        # only across a file boundary excuse nothing (review of #557).
        half = SAID.split()
        self.stage("a.md", "notes\n" + " ".join(half[:4]) + "\n")
        self.stage("b.md", " ".join(half[4:]) + "\nmore\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "split")
        self.stage("c.py", f"Y = {SAID!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)

    def test_a_sentence_wrapped_across_added_lines_is_refused(self):
        # Prose is wrapped: the sentence crosses a line break in what is added.
        half = SAID.split()
        self.stage("doc.md", "/// " + " ".join(half[:5]) + "\n/// " + " ".join(half[5:]) + "\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("doc.md:1-2", r.stdout)

    def test_a_commit_message_is_checked(self):
        msg = os.path.join(self.tmp.name, "COMMIT_EDITMSG")
        open(msg, "w").write(f"Fix the fixture\n\nIt said: {SAID}\n# a git comment\n")
        r = self.run_guard("--message", msg)
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("commit message:1-3", r.stdout)
        open(msg, "w").write("Fix the fixture\n\nIt said something made up.\n")
        self.assertEqual(self.run_guard("--message", msg).returncode, 0)

    def test_a_text_is_checked_headings_included(self):
        # `--message` skips `#` lines as git's; a markdown prompt's headings
        # are not git's, so `--text` reads them (DRIVER-DESIGN.md D3b).
        doc = os.path.join(self.tmp.name, "prompt.md")
        open(doc, "w").write(f"# {SAID}\n\nMake the change.\n")
        self.assertEqual(self.run_guard("--message", doc).returncode, 0)
        r = self.run_guard("--text", doc)
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("text:1", r.stdout)
        self.assertNotIn("lighthouse", r.stdout)
        open(doc, "w").write("# Count the bytes\n\nMake the change.\n")
        self.assertEqual(self.run_guard("--text", doc).returncode, 0)

    def test_a_text_that_is_missing_or_unnamed_is_refused(self):
        # check-prompts reads any non-zero exit as "not admitted".
        for args in (["--text"], ["--text", os.path.join(self.repo, "absent.md")]):
            r = self.run_guard(*args)
            self.assertEqual(r.returncode, 2, (args, r.stdout, r.stderr))
            self.assertIn("refusing", r.stdout)

    def test_a_committed_text_does_not_excuse_itself(self):
        # Checked after it lands, a prompt is in HEAD; its own copy must not
        # count as the repository already saying it (review of #852).
        self.stage("prompt.md", f"# {SAID}\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "add")
        r = self.run_guard("--text", os.path.join(self.repo, "prompt.md"))
        self.assertEqual(r.returncode, 1, r.stdout)
        # The repository's other files still excuse what they say.
        self.stage("harness.md", f"{SAID}\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "harness")
        self.assertEqual(self.run_guard("--text", os.path.join(self.repo, "prompt.md")).returncode, 0)

    def test_a_committed_text_does_not_excuse_itself_from_any_directory(self):
        # The exclusion is the toplevel's path, so it must hold wherever the
        # guard runs from, not only at the toplevel (review of #852, pass 2).
        for d in ("bank", "elsewhere"):
            os.makedirs(os.path.join(self.repo, d), exist_ok=True)
        self.stage("bank/prompt.md", f"# {SAID}\n")
        self.stage("elsewhere/keep.md", "Nothing to say.\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "add")
        prompt = os.path.join(self.repo, "bank", "prompt.md")
        for cwd in ("bank", "elsewhere"):
            r = self.run_guard("--text", prompt, cwd=os.path.join(self.repo, cwd))
            self.assertEqual(r.returncode, 1, (cwd, r.stdout))
        # And another file anywhere in the tree still excuses it, from below.
        self.stage("harness.md", f"{SAID}\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "harness")
        self.assertEqual(self.run_guard("--text", prompt, cwd=os.path.join(self.repo, "bank")).returncode, 0)

    def test_a_push_reads_every_commit_not_only_the_ends(self):
        # Added in one --no-verify commit and rewritten in the next: the
        # range's endpoint diff is clean, and the push must still refuse.
        base = git(self.repo, "rev-parse", "HEAD").strip()
        self.stage("wip.py", f"X = {SAID!r}\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "wip")
        self.stage("wip.py", 'X = "The ferry leaves at noon."\n')
        git(self.repo, "commit", "-q", "--no-verify", "-m", "tidy")
        r = self.run_guard("--range", f"{base}..HEAD")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("wip.py (in ", r.stdout)

    def test_a_pushed_commit_message_is_checked(self):
        base = git(self.repo, "rev-parse", "HEAD").strip()
        self.stage("ok.py", 'X = "The ferry leaves at noon."\n')
        git(self.repo, "commit", "-q", "--no-verify", "-m", f"Fix it\n\nIt said: {SAID}")
        r = self.run_guard("--range", f"{base}..HEAD")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("commit message of", r.stdout)

    def test_a_file_with_a_non_ascii_name_is_read(self):
        # git quotes such paths in a diff header unless told not to.
        self.stage("café.md", f"{SAID}\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("café.md:1", r.stdout)

    def test_how_a_persona_is_addressed_and_drawn_is_refused(self):
        for text in ("Talking with Marsh today.\n", "Draw tessaly by the sea.\n"):
            git(self.repo, "reset", "-q")
            self.stage("doc.md", text)
            self.assertIn("of the owner's personas", self.run_guard("--staged").stdout, text)

    def test_an_added_line_starting_with_plus_plus_is_content(self):
        # Inside a hunk, "++ b/x" is a line of text, not a diff header.
        self.stage("notes.md", "++ b/elsewhere\n++ just a line\n" + SAID + "\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("notes.md:1-3", r.stdout)

    def test_required_conversations_refuse_when_missing(self):
        empty = os.path.join(self.tmp.name, "empty")
        os.makedirs(empty)
        env = dict(os.environ, MECHA_HOME=empty, CHECK_PRIVATE_JOURNAL="0", CHECK_PRIVATE_REQUIRE="1")
        r = subprocess.run([sys.executable, GUARD, "--staged"], cwd=self.repo, env=env,
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 2, r.stdout)

    def test_an_unreadable_journal_refuses(self):
        # Pre-#547 call words exist only in the journal: failing to read it
        # is not an empty journal.
        fake = os.path.join(self.tmp.name, "bin")
        os.makedirs(fake)
        jc = os.path.join(fake, "journalctl")
        open(jc, "w").write("#!/bin/sh\necho 'Failed to open journal: permission denied' >&2\nexit 2\n")
        os.chmod(jc, 0o755)
        self.stage("fixture.py", 'X = "The ferry leaves at noon."\n')
        env = dict(os.environ, MECHA_HOME=self.home, CHECK_PRIVATE_JOURNAL="1",
                   PATH=fake + os.pathsep + os.environ["PATH"])
        r = subprocess.run([sys.executable, GUARD, "--staged"], cwd=self.repo, env=env,
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 2, r.stdout)
        self.assertIn("voice journal could not be read", r.stdout)

    def test_a_fact_in_a_persona_memory_is_refused(self):
        # Memory holds paraphrases written from chats: in no transcript.
        fact = "Keeps two hives of bees on the roof garden behind the library."
        db = os.path.join(self.home, "personas", "quillon", "memory.db")
        con = sqlite3.connect(db)
        con.execute("CREATE VIRTUAL TABLE recall_fts USING fts5 (uid UNINDEXED, text)")
        con.execute("INSERT INTO recall_fts VALUES ('f1', ?)", (fact,))
        con.commit()
        con.close()
        self.stage("fixture.py", f"X = {fact!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)

    def test_a_sentence_in_a_runs_notes_is_refused(self):
        # A run's notes (`Record::Notes`) hold what no message does since #572,
        # the persona's Core among them.
        core = "Grew up above a clockmaker's shop and still winds every clock on Sundays."
        path = os.path.join(self.home, "personas", "quillon", "sessions", f"{SESSION}.jsonl")
        with open(path, "a") as f:
            f.write(json.dumps({"record": "notes",
                                "notes": [f"(A reminder from the harness of who you are: {core})"]}) + "\n")
        self.stage("fixture.py", f"X = {core!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)

    def test_a_note_is_exempt_only_by_its_harness_prefix(self):
        # Only the calendar reference and the voice note are mecha's own
        # notes. A memory note that happens to contain the mailbox delivery
        # phrase is still the owner's material, and still read.
        fact = "Keeps the spare greenhouse key under the blue watering can."
        path = os.path.join(self.home, "personas", "quillon", "sessions", f"{SESSION}.jsonl")
        with open(path, "a") as f:
            f.write(json.dumps({"record": "notes", "notes": [
                f"(Remembered: another mecha agent on this machine, not the user, once said {fact})"]}) + "\n")
        self.stage("fixture.py", f"X = {fact!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)

    def test_a_scene_notes_opening_is_mecha_s_and_its_body_is_read(self):
        # IMAGE-SCENE-DESIGN.md §5.5: the scene note's opening sentence is the
        # harness's own wording, which lives in scene.rs; the place and the
        # clothes after it come from the chat.
        opening = ("(Where things stand in your pictures now, from the harness: what your last "
                   "picture showed. Clothes and places come from here now, not from a remembered day.)")
        body = " Place: a lighthouse kitchen with copper pans over a cast iron stove."
        path = os.path.join(self.home, "personas", "quillon", "sessions", f"{SESSION}.jsonl")
        with open(path, "a") as f:
            f.write(json.dumps({"record": "notes", "notes": [opening + body]}) + "\n")
        self.stage("scene.rs", f"const X: &str = {opening!r};\n")
        self.assertEqual(self.run_guard("--staged").returncode, 0)
        self.stage("fixture.py", f"X = {body!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)

    def test_an_unreadable_persona_memory_refuses(self):
        db = os.path.join(self.home, "personas", "quillon", "memory.db")
        open(db, "wb").write(b"not a database at all, just bytes " * 40)
        self.stage("fixture.py", 'X = "The ferry leaves at noon."\n')
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 2, r.stdout)
        self.assertIn("persona memory", r.stdout)

    def test_a_required_hook_that_cannot_run_refuses(self):
        # The hook, without the script beside it.
        hook = os.path.join(self.repo, "commit-msg")
        shutil.copy(os.path.join(HERE, "..", ".githooks", "commit-msg"), hook)
        msg = os.path.join(self.tmp.name, "MSG")
        open(msg, "w").write("A message.\n")
        for require, want in (("1", 1), ("", 0)):
            env = dict(os.environ, CHECK_PRIVATE_REQUIRE=require)
            r = subprocess.run(["bash", hook, msg], cwd=self.repo, env=env, capture_output=True, text=True)
            self.assertEqual(r.returncode, want, (require, r.stdout))

    def test_a_diff_prefix_config_does_not_block(self):
        # diff.noprefix drops the a/ b/ prefixes the parser reads.
        git(self.repo, "config", "diff.noprefix", "true")
        self.stage("fixture.py", 'X = "The ferry leaves at noon."\n')
        self.assertEqual(self.run_guard("--staged").returncode, 0)
        git(self.repo, "reset", "-q")
        self.stage("fixture.py", f"X = {SAID!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)

    def test_a_call_into_a_web_chat_is_in_the_corpus(self):
        # Calls speak into ordinary chats; the voice block marks the turn.
        heard = "Can you move the dentist booking to the second week of May."
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions)
        with open(os.path.join(sessions, "20990102T000000-1b2c3d4e.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "x", "kind": "web"}) + "\n")
            f.write(json.dumps({"record": "message", "role": "user", "content": [{"type": "text",
                    "text": "Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\n" + heard}]}) + "\n")
        self.stage("fixture.py", f"X = {heard!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)

    def test_only_the_spoken_turns_of_a_web_chat_count(self):
        # A chat a call spoke into is mostly the owner typing (often about
        # mecha itself); only the spoken turn and its reply are voice data.
        heard = "Please put the swim lesson on Saturday morning at nine."
        reply = "Done, the swim lesson is on Saturday morning at nine sharp."
        typed = "Run the release checklist and then tag the next version."
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        def msg(role, text):
            return json.dumps({"record": "message", "role": role,
                               "content": [{"type": "text", "text": text}]}) + "\n"
        with open(os.path.join(sessions, "20990103T000000-2c3d4e5f.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "y", "kind": "web"}) + "\n")
            f.write(msg("user", typed))
            f.write(msg("assistant", "Tagged the next version after the checklist passed."))
            f.write(msg("user", "Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\n" + heard))
            f.write(msg("assistant", reply))
        for text, want in ((heard, 1), (reply, 1), (typed, 0)):
            git(self.repo, "reset", "-q")
            self.stage("fixture.py", f"X = {text!r}\n")
            self.assertEqual(self.run_guard("--staged").returncode, want, text)

    def test_a_spoken_turn_marked_by_its_voice_note_counts(self):
        # Since 2026-10-06 a spoken turn's guidance is a run note recorded
        # ahead of the owner's message, and the message holds only the words:
        # the note marks the turn. Without reading it, a chat with calls in it
        # would be skipped whole (no block anywhere in the file).
        heard = "Move the gutter cleaning to the Thursday after next please."
        reply = "The gutter cleaning is on the Thursday after next now."
        typed = "Bump the crate version and write the changelog entry."
        note = "(From the harness: this turn is spoken. Pretend this fixture is guidance.)"
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        def msg(role, text):
            return json.dumps({"record": "message", "role": role,
                               "content": [{"type": "text", "text": text}]}) + "\n"
        with open(os.path.join(sessions, "20990107T000000-6a7b8c9d.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "n", "kind": "web"}) + "\n")
            f.write(msg("user", typed))
            f.write(msg("assistant", "Bumped and logged."))
            f.write(json.dumps({"record": "notes", "notes": [note]}) + "\n")
            f.write(msg("user", heard))
            f.write(msg("assistant", reply))
        for text, want in ((heard, 1), (reply, 1), (typed, 0)):
            git(self.repo, "reset", "-q")
            self.stage("fixture.py", f"X = {text!r}\n")
            self.assertEqual(self.run_guard("--staged").returncode, want, text)

    def test_the_harness_words_around_a_spoken_turn_are_not_conversation(self):
        # The voice block a spoken turn was stored behind before 2026-10-06,
        # and the voice note and calendar reference recorded as notes since,
        # are mecha's own text: staging their wording is not quoting a call.
        # The owner's words beside them still are.
        heard = "Can you check whether the library returns are due this week."
        block = ("Voice mode: everything you write is spoken aloud in this made-up fixture, "
                 "which stands for the block the harness wrote and nobody ever said.")
        note = ("(From the harness: this turn is spoken. A pretend note whose wording "
                "was invented for this test and appears in no conversation.)")
        reading = "Calendar reference from the harness clock: an invented reading for a made-up morning."
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        def msg(role, text):
            return json.dumps({"record": "message", "role": role,
                               "content": [{"type": "text", "text": text}]}) + "\n"
        with open(os.path.join(sessions, "20990108T000000-7b8c9d0e.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "h", "kind": "web"}) + "\n")
            f.write(msg("user", block + "\n\n" + heard))
            f.write(msg("assistant", "Two books are due on Friday."))
            f.write(json.dumps({"record": "notes", "notes": [note, reading]}) + "\n")
            f.write(msg("user", "And the overdue one from last month as well."))
        for text, want in ((block, 0), (note, 0), (reading, 0), (heard, 1)):
            git(self.repo, "reset", "-q")
            self.stage("fixture.py", f"X = {text!r}\n")
            self.assertEqual(self.run_guard("--staged").returncode, want, text)

    def test_a_spoken_turn_that_calls_a_tool_keeps_its_reply_and_later_directed_turns_count(self):
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        first = "Book the piano tuner for the first Tuesday of next month."
        reply = "The piano tuner is booked for the first Tuesday of next month."
        later = "And tell the neighbours the tuner arrives in the afternoon please."
        later_reply = "I will let the neighbours know the tuner comes in the afternoon."
        steer = "Actually make it the second Tuesday because the first one is busy."
        def rec(role, *blocks):
            return json.dumps({"record": "message", "role": role, "content": list(blocks)}) + "\n"
        t = lambda x: {"type": "text", "text": x}
        with open(os.path.join(sessions, "20990104T000000-3d4e5f6a.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "z", "kind": "web"}) + "\n")
            f.write(rec("user", t("Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\n" + first)))
            f.write(rec("assistant", {"type": "tool_use", "id": "t1", "name": "cal", "input": {}}))
            f.write(rec("user", {"type": "tool_result", "tool_use_id": "t1", "content": "ok"},
                        t(steer)))  # a sentence said mid-turn, folded beside the result
            f.write(rec("assistant", t(reply)))
            f.write(rec("user", t(later)))  # a later spoken turn: no block
            f.write(rec("assistant", t(later_reply)))
            f.write(json.dumps({"record": "spoken_direction", "turn": "x", "sentence": later_reply}) + "\n")
        for text in (steer, reply, later, later_reply):
            git(self.repo, "reset", "-q")
            self.stage("fixture.py", f"X = {text!r}\n")
            self.assertEqual(self.run_guard("--staged").returncode, 1, text)

    def test_a_barge_in_folded_into_a_rewrite_counts_and_one_word_directions_bind_nothing(self):
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        typed = "Rebase the branch onto main and rerun the whole test suite."
        heard = "Book the boiler service for the morning of the twelfth."
        barge = "Wait, make that the afternoon of the twelfth instead please."
        t = lambda x: {"type": "text", "text": x}
        msg = lambda role, *b: {"role": role, "content": list(b)}
        typed_reply = "Sure. I rebased onto main and the suite is green again."
        with open(os.path.join(sessions, "20990106T000000-5f6a7b8c.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "v", "kind": "web"}) + "\n")
            for m in (msg("user", t(typed)), msg("assistant", t(typed_reply)),
                      msg("user", t("Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\n" + heard)),
                      msg("assistant", {"type": "tool_use", "id": "t1", "name": "cal", "input": {}}),
                      msg("user", {"type": "tool_result", "tool_use_id": "t1", "content": "ok"})):
                f.write(json.dumps({"record": "message", **m}) + "\n")
            # The barge-in, as the recorder writes it: folded into the tail,
            # and present only in the rewritten list.
            f.write(json.dumps({"record": "rewrite", "messages": [
                msg("user", t(typed)), msg("assistant", t(typed_reply)),
                msg("user", t("Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\n" + heard)),
                msg("assistant", {"type": "tool_use", "id": "t1", "name": "cal", "input": {}}),
                msg("user", {"type": "tool_result", "tool_use_id": "t1", "content": "ok"}, t(barge))]}) + "\n")
            f.write(json.dumps({"record": "spoken_direction", "turn": "x", "sentence": "Sure."}) + "\n")
        for text, want in ((barge, 1), (typed, 0), (typed_reply, 0)):
            git(self.repo, "reset", "-q")
            self.stage("fixture.py", f"X = {text!r}\n")
            self.assertEqual(self.run_guard("--staged").returncode, want, text)

    def test_a_title_counts_once_a_turn_was_spoken_and_a_summary_never(self):
        # A rename after a spoken turn can be written from it, whichever turn
        # opened the chat (`title::due` renames at turns 1, 3 and 8; review
        # of #559, passes 6 and 7); one before any spoken turn is typed words.
        # A summary paraphrases typed and spoken turns alike (pass 4).
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        spoken_title = "Lighthouse open day with the harbour society"
        typed_title = "Profiling the release build and slow tests"
        renamed = "Swim lessons moved to the Saturday morning"
        summary = "The owner asked to move the open day to the last weekend of June."
        voice = "Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\nhello"
        def user(text):
            return json.dumps({"record": "message", "role": "user",
                               "content": [{"type": "text", "text": text}]}) + "\n"
        with open(os.path.join(sessions, "20990105T000000-4e5f6a7b.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "w", "kind": "web", "title": spoken_title}) + "\n")
            f.write(user(voice))
            f.write(json.dumps({"record": "rewrite", "messages": [{"role": "user", "content": [{"type": "text",
                    "text": "[Earlier turns were compacted to fit the context window. What happened in them:]\n" + summary}]}]}) + "\n")
        with open(os.path.join(sessions, "20990105T000001-4e5f6a7c.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "u", "kind": "web", "title": "New chat about profiling"}) + "\n")
            f.write(user("Profile the release build and find the slow tests."))
            f.write(json.dumps({"record": "title", "title": typed_title}) + "\n")
            f.write(user(voice))
            f.write(json.dumps({"record": "title", "title": renamed}) + "\n")
        for text, want in ((spoken_title, 1), (renamed, 1), (typed_title, 0), (summary, 0)):
            git(self.repo, "reset", "-q")
            self.stage("fixture.py", f"X = {text!r}\n")
            self.assertEqual(self.run_guard("--staged").returncode, want, text)

    def test_a_call_whose_block_is_only_in_the_system_prompt_is_read_whole(self):
        # Standalone `mecha voice-serve` carries the voice block in the
        # system prompt, and under MECHA_SESSION_KIND=test its kind reads
        # "test": the mark is in a config record and no owner turn (pass 7).
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        heard = "Remind me to collect the dry cleaning on the way home tonight."
        t = lambda x: {"type": "text", "text": x}
        with open(os.path.join(sessions, "20990112T000000-1f2a3b4c.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "vs", "kind": "test"}) + "\n")
            f.write(json.dumps({"record": "config", "system_prompt":
                    "You are mecha.\n\nVoice mode: everything you write is spoken aloud by a text-to-speech voice."}) + "\n")
            f.write(json.dumps({"record": "message", "role": "user", "content": [t(heard)]}) + "\n")
        self.stage("fixture.py", f"X = {heard!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)

    def test_the_mark_in_a_tool_result_does_not_read_a_chat_whole(self):
        # A session that read the voice code (or this guard) holds the mark
        # in a tool result; that is not a call, and its typed prose stays
        # out of the corpus (review of #559, pass 8).
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        typed = "Read the voice module and tell me where the block is prepended."
        t = lambda x: {"type": "text", "text": x}
        with open(os.path.join(sessions, "20990114T000000-3b4c5d6e.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "d", "kind": "web"}) + "\n")
            for role, blocks in (("user", [t(typed)]),
                                 ("assistant", [{"type": "tool_use", "id": "t1", "name": "fs_read", "input": {}}]),
                                 ("user", [{"type": "tool_result", "tool_use_id": "t1", "content":
                                            "const VOICE_BLOCK = \"Voice mode: everything you write is spoken aloud by a text-to-speech voice.\""}])):
                f.write(json.dumps({"record": "message", "role": role, "content": blocks}) + "\n")
        self.stage("fixture.py", f"X = {typed!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 0)

    def test_a_voice_session_is_read_whole(self):
        # The only path that reads a real call whole is its kind: a later
        # turn (no block, no direction) and a tool result are both out of
        # spoken_turns' reach by design, so losing the whole-read must fail
        # here (review of #559, pass 9).
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        later = "Then move the plumber to Thursday afternoon after the school run."
        fetched = "The plumber can come on Thursday afternoon between two and four."
        t = lambda x: {"type": "text", "text": x}
        with open(os.path.join(sessions, "20990115T000000-4c5d6e7f.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "vc", "kind": "voice"}) + "\n")
            for role, blocks in (("user", [t("Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\nhi")]),
                                 ("assistant", [t("Hello there.")]),
                                 ("user", [t(later)]),
                                 ("assistant", [{"type": "tool_use", "id": "t1", "name": "cal", "input": {}}]),
                                 ("user", [{"type": "tool_result", "tool_use_id": "t1", "content": fetched}])):
                f.write(json.dumps({"record": "message", "role": role, "content": blocks}) + "\n")
        for text in (later, fetched):
            git(self.repo, "reset", "-q")
            self.stage("fixture.py", f"X = {text!r}\n")
            self.assertEqual(self.run_guard("--staged").returncode, 1, text)

    def test_an_extension_is_replayed_but_not_read_as_said(self):
        # `Record::Extend` folds harness text onto the last recorded message;
        # the replay applies it, so a later fold is still recognised, and
        # never reads it as speech (pass 7).
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        heard = "Order more coffee beans before the weekend please."
        brief = "Situation brief from the harness: the owner keeps a standing order for oat milk deliveries."
        barge = "Actually make it two bags of the dark roast this time."
        t = lambda x: {"type": "text", "text": x}
        msg = lambda role, *b: {"role": role, "content": list(b)}
        voiced = msg("user", t("Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\n" + heard))
        call = msg("assistant", {"type": "tool_use", "id": "t1", "name": "shop", "input": {}})
        result = msg("user", {"type": "tool_result", "tool_use_id": "t1", "content": "ok"})
        with open(os.path.join(sessions, "20990113T000000-2a3b4c5d.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "e", "kind": "web"}) + "\n")
            f.write(json.dumps({"record": "message", **voiced}) + "\n")
            f.write(json.dumps({"record": "extend", "index": 0, "blocks": [t(brief)]}) + "\n")
            for m in (call, result):
                f.write(json.dumps({"record": "message", **m}) + "\n")
            extended = msg("user", voiced["content"][0], t(brief))
            f.write(json.dumps({"record": "rewrite", "messages": [
                extended, call, msg("user", result["content"][0], t(barge))]}) + "\n")
        for text, want in ((brief.split(": ", 1)[1], 0), (barge, 1)):
            git(self.repo, "reset", "-q")
            self.stage("fixture.py", f"X = {text!r}\n")
            self.assertEqual(self.run_guard("--staged").returncode, want, text)

    def test_a_rewrite_yields_only_a_fold_and_only_inside_a_stretch(self):
        # Pass 4 of #559: a compaction's carried state is new user text in a
        # rewrite and is not speech; a typed turn folded after a cancelled
        # tool turn has a barge-in's shape and is not speech either.
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        carried = "[Live state, carried past the compaction and current as of now:]\nThe release branch has four commits awaiting the benchmark rerun."
        typed_fold = "Skip the flaky test for now and push the branch to origin."
        t = lambda x: {"type": "text", "text": x}
        msg = lambda role, *b: {"role": role, "content": list(b)}
        head = [msg("user", t("Tag the release once the benchmark has finished running.")),
                msg("assistant", {"type": "tool_use", "id": "t1", "name": "shell", "input": {}}),
                msg("user", {"type": "tool_result", "tool_use_id": "t1", "content": "ok"})]
        with open(os.path.join(sessions, "20990107T000000-6a7b8c9d.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "s", "kind": "web"}) + "\n")
            for m in head:
                f.write(json.dumps({"record": "message", **m}) + "\n")
            f.write(json.dumps({"record": "rewrite", "messages": head[:2] + [
                msg("user", {"type": "tool_result", "tool_use_id": "t1", "content": "ok"}, t(typed_fold))]}) + "\n")
            f.write(json.dumps({"record": "rewrite", "messages": [
                msg("user", t(carried)), msg("assistant", t("Carrying on with the release."))]}) + "\n")
            # A call later spoke into the chat, so it is read for spoken turns.
            f.write(json.dumps({"record": "message", "role": "user", "content": [t(
                "Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\nhi")]}) + "\n")
        for text in (carried.split("\n", 1)[1], typed_fold):
            git(self.repo, "reset", "-q")
            self.stage("fixture.py", f"X = {text!r}\n")
            self.assertEqual(self.run_guard("--staged").returncode, 0, text)

    def test_turns_after_a_mid_run_compaction_are_read_from_the_rewrite(self):
        # `Session::record_run` writes a run that compacted itself as one
        # rewrite: the compacted state plus every turn after the compaction,
        # which appear nowhere else (review of #559, pass 5).
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        typed = "Rerun the benchmark on the release branch before the tag goes out."
        heard = "Find a free evening next week for dinner with the book club."
        reply = "Thursday evening is free next week, so the book club dinner fits there."
        t = lambda x: {"type": "text", "text": x}
        msg = lambda role, *b: {"role": role, "content": list(b)}
        voiced = msg("user", t("Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\n" + heard))
        call = msg("assistant", {"type": "tool_use", "id": "t1", "name": "cal", "input": {}})
        result = msg("user", {"type": "tool_result", "tool_use_id": "t1", "content": "ok"})
        with open(os.path.join(sessions, "20990109T000000-8c9d0e1f.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "c", "kind": "web"}) + "\n")
            for m in (msg("user", t(typed)), msg("assistant", t("Benchmark rerun and green.")), voiced, call, result):
                f.write(json.dumps({"record": "message", **m}) + "\n")
            head = msg("user", t(typed), t("\n\n[Earlier turns were compacted to fit the context window. What happened in them:]\nA benchmark rerun."))
            f.write(json.dumps({"record": "rewrite", "messages": [
                head, msg("assistant", t("Benchmark rerun and green.")), voiced, call, result,
                msg("assistant", t(reply))]}) + "\n")
        for text, want in ((reply, 1), (typed, 0)):
            git(self.repo, "reset", "-q")
            self.stage("fixture.py", f"X = {text!r}\n")
            self.assertEqual(self.run_guard("--staged").returncode, want, text)

    def test_the_documented_gap_a_later_undirected_turn_is_out_of_reach(self):
        # The trade spoken_turns makes, pinned so it cannot widen unseen: only
        # a call's first turn carries the voice block, so a later turn whose
        # reply was not directed is not in the corpus, either side. If this
        # starts failing, the gap narrowed — update the docstring with it.
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        later = "Then remind me to water the tomatoes on Sunday evening please."
        later_reply = "I will remind you to water the tomatoes on Sunday evening."
        t = lambda x: {"type": "text", "text": x}
        with open(os.path.join(sessions, "20990110T000000-9d0e1f2a.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "g", "kind": "web"}) + "\n")
            for role, text in (("user", "Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\nhi"),
                               ("assistant", "Hello there."), ("user", later), ("assistant", later_reply)):
                f.write(json.dumps({"record": "message", "role": role, "content": [t(text)]}) + "\n")
        for text in (later, later_reply):
            git(self.repo, "reset", "-q")
            self.stage("fixture.py", f"X = {text!r}\n")
            self.assertEqual(self.run_guard("--staged").returncode, 0, text)

    def test_a_listen_tap_binds_nothing_and_a_summary_does_not_ride_with_a_turn(self):
        # A Listen tap records a direction for a typed reply read aloud
        # (`LISTEN_TURN`): neither it nor the typed turn it answers is
        # speech. And when a directed reply pulls in the turn it answers,
        # a compaction summary folded into that turn stays out (pass 6).
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        typed = "Explain why the compaction cut must land on an assistant message."
        tapped = "Because an orphaned tool result after the cut is rejected by the provider."
        summary = "Earlier the owner profiled the release build and trimmed the slow tests."
        later = "And book the vet for the cat on the Friday after next please."
        reply = "The vet is booked for the cat on the Friday after next, in the morning."
        t = lambda x: {"type": "text", "text": x}
        with open(os.path.join(sessions, "20990111T000000-0e1f2a3b.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "l", "kind": "web"}) + "\n")
            for role, blocks in (("user", [t(typed)]), ("assistant", [t(tapped)]),
                                 ("user", [t("Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\nhi")]),
                                 ("assistant", [t("Hello there.")]),
                                 ("user", [t(later), t("\n\n[Earlier turns were compacted to fit the context window. What happened in them:]\n" + summary)]),
                                 ("assistant", [t(reply)])):
                f.write(json.dumps({"record": "message", "role": role, "content": blocks}) + "\n")
            f.write(json.dumps({"record": "spoken_direction", "turn": "listen:abc", "sentence": tapped}) + "\n")
            f.write(json.dumps({"record": "spoken_direction", "turn": "c1", "sentence": reply}) + "\n")
        for text, want in ((typed, 0), (tapped, 0), (summary, 0), (later, 1), (reply, 1)):
            git(self.repo, "reset", "-q")
            self.stage("fixture.py", f"X = {text!r}\n")
            self.assertEqual(self.run_guard("--staged").returncode, want, text)

    def test_a_picture_sent_without_words_closes_a_spoken_stretch(self):
        sessions = os.path.join(self.home, "sessions")
        os.makedirs(sessions, exist_ok=True)
        after = "That photo shows the release dashboard with every benchmark passing."
        t = lambda x: {"type": "text", "text": x}
        with open(os.path.join(sessions, "20990108T000000-7b8c9d0e.jsonl"), "w") as f:
            f.write(json.dumps({"record": "meta", "id": "p", "kind": "web"}) + "\n")
            for role, blocks in (("user", [t("Voice mode: everything you write is spoken aloud by a text-to-speech voice.\n\nhi")]),
                                 ("assistant", [t("Hello there.")]),
                                 ("user", [{"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}}]),
                                 ("assistant", [t(after)])):
                f.write(json.dumps({"record": "message", "role": role, "content": blocks}) + "\n")
        self.stage("fixture.py", f"X = {after!r}\n")
        self.assertEqual(self.run_guard("--staged").returncode, 0)

    def test_the_guard_excuses_its_own_file_in_a_push(self):
        base = git(self.repo, "rev-parse", "HEAD").strip()
        os.makedirs(os.path.join(self.repo, "scripts"))
        self.stage("scripts/check-private.py", f"# e.g. {SAID}\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "guard")
        self.assertEqual(self.run_guard("--range", f"{base}..HEAD").returncode, 0)

    def test_a_name_with_an_apostrophe_already_in_the_repo_is_excused(self):
        persona = os.path.join(self.home, "personas", "quillon", "persona.toml")
        open(persona, "w").write('name = "quillon"\ndisplay = "Ann O\'Hara"\n')
        self.stage("a.md", "Written by Ann O'Hara.\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "already")
        self.stage("b.md", "Ann O'Hara again.\n")
        self.assertEqual(self.run_guard("--staged").returncode, 0)

    def write_registry(self, text, where="loras.toml"):
        open(os.path.join(self.home, where), "w").write(text)

    def test_a_lora_registry_file_name_or_specific_trigger_is_refused(self):
        self.write_registry('[[lora]]\nname = "glimmer_v2"\nabout = "x"\nmodel = "h3"\n'
                            'file = "sub/glimmerpass_h3.safetensors"\ntrigger = "a slow glimmer"\n')
        for text in ("uses glimmerpass_h3 here", "the GLIMMER_V2 entry", "try A Slow Glimmer now"):
            git(self.repo, "reset", "-q")
            self.stage("doc.md", text + "\n")
            r = self.run_guard("--staged")
            self.assertEqual(r.returncode, 1, (text, r.stdout))
            self.assertIn("LoRA registry", r.stdout)
            self.assertNotIn("glimmer", r.stdout.lower())
        # A whole phrase only: a longer word that contains it is not it.
        git(self.repo, "reset", "-q")
        self.stage("doc.md", "glimmerpass_h3x\n")
        self.assertEqual(self.run_guard("--staged").returncode, 0)

    def test_a_lora_trigger_wrapped_across_lines_is_refused(self):
        self.write_registry('[[lora]]\nname = "x"\nabout = "x"\nmodel = "h3"\n'
                            'file = "q.safetensors"\ntrigger = "a slow glimmer"\n')
        self.stage("doc.rs", "// the words are a slow\n// glimmer at dusk\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("doc.rs:1-2: text from the owner's LoRA registry", r.stdout)

    def test_a_lora_registry_does_not_stand_in_for_required_conversations(self):
        empty = os.path.join(self.tmp.name, "empty")
        os.makedirs(empty)
        open(os.path.join(empty, "loras.toml"), "w").write(
            '[[lora]]\nname = "x_1"\nabout = "x"\nmodel = "h3"\nfile = "q.safetensors"\n')
        self.stage("doc.md", "The ferry leaves at noon.\n")
        env = dict(os.environ, MECHA_HOME=empty, CHECK_PRIVATE_JOURNAL="0", CHECK_PRIVATE_REQUIRE="1")
        r = subprocess.run([sys.executable, GUARD, "--staged"], cwd=self.repo, env=env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 2, r.stdout)
        # Without the requirement it still checks the registry.
        self.stage("doc.md", "see x_1\n")
        r = self.run_guard("--staged", home=empty)
        self.assertEqual(r.returncode, 1, r.stdout)

    def test_a_plain_lora_name_only_warns_and_names_the_field(self):
        self.write_registry('[[lora]]\nname = "lantern"\nabout = "x"\nmodel = "h3"\nfile = "q.safetensors"\n')
        self.stage("doc.md", "A lantern on the pier.\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertIn("LoRA registry `name`", r.stdout)
        self.assertNotIn("lantern", r.stdout)

    def test_the_old_lora_file_the_config_names_is_read(self):
        self.write_registry('[[lora]]\nname = "x"\nabout = "x"\nfile = "oldstem_fl.safetensors"\n', "old.toml")
        open(os.path.join(self.home, "config.toml"), "w").write(
            f'[video]\nloras = "{os.path.join(self.home, "old.toml")}"\n')
        self.stage("doc.md", "oldstem_fl\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)

    def test_an_unreadable_lora_registry_refuses(self):
        self.write_registry("[[lora]\n")
        self.stage("doc.md", "The ferry leaves at noon.\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 2, r.stdout)
        self.assertIn("LoRA registry", r.stdout)

    def merge_main_with_said(self):
        """A main that took SAID after this branch forked, as when a harness
        line reaches a transcript once deployed; returns the branch's tip
        before the merge."""
        git(self.repo, "branch", "-M", "work")
        fork = git(self.repo, "rev-parse", "HEAD").strip()
        git(self.repo, "checkout", "-q", "-b", "main")
        self.stage("harness.py", f"NOTE = {SAID!r}\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "main's own")
        git(self.repo, "checkout", "-q", "work")
        self.stage("mine.py", 'X = "The ferry leaves at noon."\n')
        git(self.repo, "commit", "-q", "--no-verify", "-m", "mine")
        return fork

    def test_text_merged_in_from_main_is_the_repositorys(self):
        # Pre-commit, mid-merge: main's lines came with MERGE_HEAD.
        self.merge_main_with_said()
        git(self.repo, "merge", "-q", "--no-commit", "--no-ff", "main")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 0, r.stdout)
        # A resolution that writes conversation words main does not hold is
        # still read; main's own are excused wherever they land.
        self.stage("resolved.py", f"Y = {ALSO!r}\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("resolved.py:1:", r.stdout)

    def test_a_push_after_merging_main_skips_mains_commits(self):
        fork = self.merge_main_with_said()
        git(self.repo, "merge", "-q", "--no-verify", "--no-ff", "-m", "merge main", "main")
        main = git(self.repo, "rev-parse", "main").strip()
        # Without the public branch the range holds main's commit, refused:
        # what the exemption changes, not a range that was clean anyway.
        self.assertEqual(self.run_guard("--range", f"{fork}..HEAD").returncode, 1)
        r = self.run_guard("--range", f"{fork}..HEAD", "--public", main)
        self.assertEqual(r.returncode, 0, r.stdout)
        # The branch's own commit after the merge is still read.
        self.stage("later.py", f"Z = {ALSO!r}\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "later")
        r = self.run_guard("--range", f"{fork}..HEAD", "--public", main)
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("later.py (in ", r.stdout)

    def test_a_merge_resolution_in_a_push_is_read(self):
        fork = self.merge_main_with_said()
        git(self.repo, "merge", "-q", "--no-commit", "--no-ff", "main")
        self.stage("resolved.py", f"Y = {ALSO!r}\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "merge main")
        main = git(self.repo, "rev-parse", "main").strip()
        r = self.run_guard("--range", f"{fork}..HEAD", "--public", main)
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("resolved.py (in ", r.stdout)
        self.assertNotIn("harness.py", r.stdout)

    def test_an_unreadable_public_branch_fails_closed(self):
        r = self.run_guard("--range", "HEAD..HEAD", "--public", "no-such-ref")
        self.assertEqual(r.returncode, 2, r.stdout)
        r = self.run_guard("--range", "HEAD..HEAD", "--public")
        self.assertEqual(r.returncode, 2, r.stdout)
        self.assertIn("needs a ref", r.stdout)

    def test_a_first_commit_is_read_against_an_unborn_head(self):
        fresh = os.path.join(self.tmp.name, "fresh")
        os.makedirs(fresh)
        git(fresh, "init", "-q")
        open(os.path.join(fresh, "first.py"), "w").write(f"X = {SAID!r}\n")
        git(fresh, "add", "first.py")
        env = dict(os.environ, MECHA_HOME=self.home, CHECK_PRIVATE_JOURNAL="0")
        r = subprocess.run([sys.executable, GUARD, "--staged"], cwd=fresh, env=env,
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("first.py:1:", r.stdout)

    def people_store(self):
        """quillon's People tab with one person and an alias, and a household
        in life.toml."""
        pdir = os.path.join(self.home, "personas", "quillon")
        db = sqlite3.connect(os.path.join(pdir, "world.db"))
        db.execute("CREATE TABLE people (uid TEXT, name TEXT, aliases TEXT)")
        db.execute("INSERT INTO people VALUES ('u1', 'Orrin', '[\"Rinny\"]')")
        db.commit()
        db.close()
        with open(os.path.join(pdir, "life.toml"), "w") as f:
            f.write('[[household]]\nperson = "Brisa"\nrelation = "housemate"\n')

    def test_a_name_from_a_personas_life_is_refused(self):
        self.people_store()
        for name, text in [("people.py", "X = 'Orrin came by.'\n"),
                           ("alias.py", "X = 'Rinny says hi.'\n"),
                           ("house.py", "X = 'Brisa cooked.'\n")]:
            self.stage(name, text)
            r = self.run_guard("--staged")
            self.assertEqual(r.returncode, 1, r.stdout)
            self.assertIn("the name of someone in a persona's life", r.stdout)
            self.assertNotIn(text.split("'")[1].split()[0], r.stdout)
            git(self.repo, "rm", "-q", "--cached", name)
        # Case kept: a lowercase word is not the person.
        self.stage("word.py", "X = 'the orrin and the brisa'\n")
        self.assertEqual(self.run_guard("--staged").returncode, 0)

    def test_a_common_name_is_not_excused_by_its_lowercase_word(self):
        # The word is already in the repository; the person is not.
        self.stage("prose.py", "X = 'a larkin of rain'\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "a word")
        pdir = os.path.join(self.home, "personas", "quillon")
        db = sqlite3.connect(os.path.join(pdir, "world.db"))
        db.execute("CREATE TABLE people (uid TEXT, name TEXT, aliases TEXT)")
        db.execute("INSERT INTO people VALUES ('u1', 'Larkin', 5)")
        db.commit()
        db.close()
        self.stage("fixture.py", "X = 'Larkin came by.'\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("the name of someone in a persona's life", r.stdout)
        # Even spelled so already in the repository: a person's name is never
        # excused, since ordinary first names are in any repository's prose.
        git(self.repo, "commit", "-q", "--no-verify", "-m", "the name")
        self.stage("again.py", "Y = 'Larkin again.'\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 1, r.stdout)

    def test_a_name_stored_in_lowercase_still_refuses_its_capital(self):
        pdir = os.path.join(self.home, "personas", "quillon")
        db = sqlite3.connect(os.path.join(pdir, "world.db"))
        db.execute("CREATE TABLE people (uid TEXT, name TEXT, aliases TEXT)")
        db.execute("INSERT INTO people VALUES ('u1', 'corwin', '[]')")
        db.commit()
        db.close()
        self.stage("fixture.py", "X = 'Corwin came by.'\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 1, r.stdout)

    def test_a_name_waiting_in_a_draft_is_refused_too(self):
        pdir = os.path.join(self.home, "personas", "quillon")
        with open(os.path.join(pdir, "people.draft.json"), "w") as f:
            json.dump({"people": [{"name": "Tamsin", "aliases": ["Tam"]}]}, f)
        with open(os.path.join(pdir, "life.previous.toml"), "w") as f:
            f.write('[[household]]\nperson = "Ferrand"\nrelation = "partner"\n')
        for name, text in [("a.py", "X = 'Tamsin waved.'\n"), ("b.py", "X = 'Ferrand left.'\n")]:
            self.stage(name, text)
            r = self.run_guard("--staged")
            self.assertEqual(r.returncode, 1, r.stdout)
            git(self.repo, "rm", "-q", "--cached", name)

    def test_what_the_owner_wrote_of_a_persona_and_its_people_is_refused(self):
        pdir = os.path.join(self.home, "personas", "quillon")
        with open(os.path.join(pdir, "identity.md"), "w") as f:
            f.write("## Core\nShe keeps bees on a rooftop above the old cannery by the harbour.\n")
        db = sqlite3.connect(os.path.join(pdir, "world.db"))
        db.execute("CREATE TABLE people (uid TEXT, name TEXT, aliases TEXT, role TEXT, description TEXT)")
        db.execute("INSERT INTO people VALUES ('u1', 'Orrin', '[]', 'cousin', 'Repairs clocks in a shop that smells of lamp oil and cedar.')")
        db.commit()
        db.close()
        for name, text in [("a.py", "X = 'keeps bees on a rooftop above the old cannery'\n"),
                           ("b.py", "X = 'repairs clocks in a shop that smells of lamp oil'\n")]:
            self.stage(name, text)
            r = self.run_guard("--staged")
            self.assertEqual(r.returncode, 1, r.stdout)
            self.assertIn("words said in a conversation", r.stdout)
            git(self.repo, "rm", "-q", "--cached", name)

    def test_a_display_word_already_in_the_repository_is_excused_and_said(self):
        # "marsh" (from quillon's display "Quillon Marsh") is an ordinary word.
        self.stage("prose.py", "X = 'the tide over the marsh'\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "a word")
        self.stage("start.py", "X = 'Marsh grass bends in the wind.'\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertIn("the repository already uses", r.stdout)

    def test_a_saved_version_and_a_drafts_prose_are_read(self):
        pdir = os.path.join(self.home, "personas", "quillon")
        os.makedirs(os.path.join(pdir, "versions", "abc"))
        with open(os.path.join(pdir, "versions", "abc", "people.md"), "w") as f:
            f.write("Orla mends fishing nets on the jetty every Sunday at dawn.\n")
        with open(os.path.join(pdir, "people.draft.json"), "w") as f:
            json.dump({"people": [{"name": "Petra", "aliases": [],
                       "description": "Teaches the fiddle in a barn near the river crossing."}]}, f)
        for name, text in [("a.py", "X = 'mends fishing nets on the jetty every Sunday'\n"),
                           ("b.py", "X = 'teaches the fiddle in a barn near the river'\n")]:
            self.stage(name, text)
            r = self.run_guard("--staged")
            self.assertEqual(r.returncode, 1, r.stdout)
            git(self.repo, "rm", "-q", "--cached", name)

    def test_a_name_in_a_script_without_case_is_refused(self):
        pdir = os.path.join(self.home, "personas", "quillon")
        db = sqlite3.connect(os.path.join(pdir, "world.db"))
        db.execute("CREATE TABLE people (uid TEXT, name TEXT, aliases TEXT)")
        db.execute("INSERT INTO people VALUES ('u1', '\u05e0\u05d5\u05e2\u05d4', '[]')")
        db.commit()
        db.close()
        self.stage("fixture.py", "X = '\u05e0\u05d5\u05e2\u05d4 came by.'\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("(column 6)", r.stdout)

    def test_a_removed_person_named_in_a_saved_version_stays_refused(self):
        pdir = os.path.join(self.home, "personas", "quillon")
        os.makedirs(os.path.join(pdir, "versions", "v1"))
        with open(os.path.join(pdir, "versions", "v1", "people.md"), "w") as f:
            f.write("Closest to you:\n- Oswin (your brother), also called Oz. Builds kites.\n"
                    "Others in your life: Pelham (your neighbour), Quenby.\n"
                    "Between them: Oswin and Pelham: friend, tense; Oswin and Quenby: friend, no longer.\n")
        for name, text in [("a.py", "X = 'Oswin waved.'\n"), ("b.py", "X = 'Oz waved.'\n"),
                           ("c.py", "X = 'Pelham waved.'\n"), ("d.py", "X = 'Quenby waved.'\n")]:
            self.stage(name, text)
            r = self.run_guard("--staged")
            self.assertEqual(r.returncode, 1, (text, r.stdout))
            git(self.repo, "rm", "-q", "--cached", name)
        # A tie's notes are words, not people.
        self.stage("e.py", "X = 'Tense, and No longer friends.'\n")
        self.assertEqual(self.run_guard("--staged").returncode, 0)

    def test_a_shout_is_not_the_name_and_the_owner_may_allow_a_word(self):
        pdir = os.path.join(self.home, "personas", "quillon")
        db = sqlite3.connect(os.path.join(pdir, "world.db"))
        db.execute("CREATE TABLE people (uid TEXT, name TEXT, aliases TEXT)")
        db.execute("INSERT INTO people VALUES ('u1', 'Maxim', '[]')")
        db.execute("INSERT INTO people VALUES ('u2', 'Grove', '[]')")
        db.commit()
        db.close()
        self.stage("a.py", "X = MAXIM_LIMIT  # MAXIM\n")
        self.assertEqual(self.run_guard("--staged").returncode, 0)
        git(self.repo, "rm", "-q", "--cached", "a.py")
        self.stage("b.py", "X = 'Grove of oaks'\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)
        with open(os.path.join(self.home, "check-private.allow"), "w") as f:
            f.write("# words that may stay\nGrove\n")
        self.assertEqual(self.run_guard("--staged").returncode, 0)

    def test_a_removed_personas_people_stay_refused(self):
        gone = os.path.join(self.home, "personas", "removed", "ferrow-20991231T235959Z-0a1b2c3d")
        os.makedirs(gone)
        open(os.path.join(gone, "persona.toml"), "w").write('display = "Ferrow"\n')
        db = sqlite3.connect(os.path.join(gone, "world.db"))
        db.execute("CREATE TABLE people (uid TEXT, name TEXT, aliases TEXT)")
        db.execute("INSERT INTO people VALUES ('u1', 'Thessaly', '[]')")
        db.commit()
        db.close()
        self.stage("a.py", "X = 'Thessaly waved.'\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)
        git(self.repo, "rm", "-q", "--cached", "a.py")
        # The removed persona's own name, from its folder's front.
        self.stage("b.py", "X = load('ferrow')\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("the name of one of the owner's personas", r.stdout)

    def test_a_name_stored_with_odd_capitals_refuses_its_plain_capital(self):
        pdir = os.path.join(self.home, "personas", "quillon")
        db = sqlite3.connect(os.path.join(pdir, "world.db"))
        db.execute("CREATE TABLE people (uid TEXT, name TEXT, aliases TEXT)")
        db.execute("INSERT INTO people VALUES ('u1', 'DeVantry', '[]')")
        db.commit()
        db.close()
        self.stage("a.py", "X = 'Devantry waved.'\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)

    def test_a_multi_part_character_id_is_excused_only_by_itself(self):
        toml = os.path.join(self.home, "personas", "quillon", "persona.toml")
        with open(toml, "w") as f:
            f.write('name = "quillon"\ndisplay = "Quillon Marsh"\ncharacter = "brine-ledger"\n')
        self.stage("prose.py", "X = 'the brine and the ledger'\n")
        git(self.repo, "commit", "-q", "--no-verify", "-m", "words")
        self.stage("a.py", "X = 'draw brine-ledger here'\n")
        self.assertEqual(self.run_guard("--staged").returncode, 1)

    def test_every_text_in_the_world_store_and_the_week_files_is_read(self):
        pdir = os.path.join(self.home, "personas", "quillon")
        db = sqlite3.connect(os.path.join(pdir, "world.db"))
        db.execute("CREATE TABLE state (key TEXT, value TEXT)")
        db.execute("INSERT INTO state VALUES ('job', 'Runs the night ferry between the two islands every winter.')")
        db.commit()
        db.close()
        with open(os.path.join(pdir, "routine.notes.md"), "w") as f:
            f.write("- choir practice in the old granary on Thursday evenings\n")
        for name, text in [("a.py", "X = 'runs the night ferry between the two islands'\n"),
                           ("b.py", "X = 'choir practice in the old granary on Thursday'\n")]:
            self.stage(name, text)
            r = self.run_guard("--staged")
            self.assertEqual(r.returncode, 1, r.stdout)
            git(self.repo, "rm", "-q", "--cached", name)

    def test_an_unreadable_people_store_refuses(self):
        pdir = os.path.join(self.home, "personas", "quillon")
        open(os.path.join(pdir, "world.db"), "w").write("not a database")
        self.stage("ok.py", "X = 'The ferry leaves at noon.'\n")
        r = self.run_guard("--staged")
        self.assertEqual(r.returncode, 2, r.stdout)
        self.assertIn("people store", r.stdout)

    def test_made_up_text_passes(self):
        self.stage("fixture.py", 'X = "The ferry leaves at noon."\n')
        self.assertEqual(self.run_guard("--staged").returncode, 0)

    def test_an_unreadable_range_fails_closed(self):
        r = self.run_guard("--range", "0123456789abcdef0123456789abcdef01234567..HEAD")
        self.assertEqual(r.returncode, 2, r.stdout)
        self.assertIn("refusing", r.stdout)

    def test_no_conversations_passes_and_says_so(self):
        self.stage("fixture.py", f"X = {SAID!r}\n")
        empty = os.path.join(self.tmp.name, "empty")
        os.makedirs(empty)
        r = self.run_guard("--staged", home=empty)
        self.assertEqual(r.returncode, 0)
        self.assertIn("no conversations", r.stdout)


if __name__ == "__main__":
    unittest.main()
