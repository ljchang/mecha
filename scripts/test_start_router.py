#!/usr/bin/env python3
"""scripts/start-router.sh's model lookup, against throwaway Hugging Face caches.

`python3 scripts/test_start_router.py`. Standard library only, like
test_model_idle.py beside it.

**Why this exists.** The router's presets are written from whatever the cache
holds, and the lookup only ever fails on a machine with the right cache shape:
the first version took "the first snapshot, then the file", and lost the
Qwen3.8 preset the day a second snapshot appeared; its replacement ended the
script silently under `set -euo pipefail` whenever a file was absent. Each
case below builds a cache of that shape and reads the generated models.ini.
The weights are empty files: nothing is loaded, because `LLAMA_SERVER` is a
stub that prints its arguments.
"""
import hashlib
import os
import re
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("start-router.sh")

PROD = "unsloth--Qwen3.6-35B-A3B-MTP-GGUF"
PROD_FILE = "Qwen3.6-35B-A3B-UD-Q4_K_M.gguf"
Q38 = "unsloth--Qwen3.8-27B-GGUF"


class Cache:
    """A throwaway hub: `put(repo, rev, name)` makes snapshots/<rev>/<name> a
    symlink into blobs/, the way huggingface_hub lays files out."""

    def __init__(self, root):
        self.root = Path(root)

    def put(self, repo, rev, name, dangling=False, age=0):
        blobs = self.root / f"models--{repo}" / "blobs"
        snap = self.root / f"models--{repo}" / "snapshots" / rev
        blobs.mkdir(parents=True, exist_ok=True)
        snap.mkdir(parents=True, exist_ok=True)
        blob = blobs / f"{rev}-{name.replace('/', '-')}"
        if not dangling:
            blob.write_bytes(b"")
        link = snap / name
        link.parent.mkdir(parents=True, exist_ok=True)
        link.symlink_to(os.path.relpath(blob, link.parent))
        stamp = time.time() - age
        os.utime(link, (stamp, stamp), follow_symlinks=False)
        return link

    def production(self):
        self.put(PROD, "r1", PROD_FILE)
        self.put(PROD, "r1", "mmproj-BF16.gguf")


class StartRouter(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = Path(self.tmp.name)
        self.cache = Cache(base / "hub with a space")
        self.cache.root.mkdir()
        self.runtime = base / "run"
        self.runtime.mkdir()
        self.stub = base / "llama-server"
        self.stub.write_text("#!/bin/sh\necho started \"$@\"\n")
        self.stub.chmod(0o755)
        # Never the operator's ~/models: a real graft there must not decide a case.
        self.grafts = base / "grafts"
        self.grafts.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def run_script(self, **extra):
        env = dict(
            os.environ,
            HF_HUB=str(self.cache.root),
            XDG_RUNTIME_DIR=str(self.runtime),
            LLAMA_SERVER=str(self.stub),
            MECHA_GRAFT_DIR=str(self.grafts),
        )
        # The operator's own pick must not decide a case.
        env.pop("MECHA_ROUTER_STARTUP_MODEL", None)
        env.update(extra)
        out = subprocess.run(["bash", str(SCRIPT)], env=env, capture_output=True, text=True, timeout=30)
        ini = self.runtime / "mecha-router" / "models.ini"
        return out.returncode, out.stdout, out.stderr, ini.read_text() if ini.exists() else ""

    def section(self, ini, name):
        """The key = value lines of one preset section."""
        lines, inside = {}, False
        for line in ini.splitlines():
            if line.startswith("["):
                inside = line == f"[{name}]"
            elif inside and " = " in line:
                k, v = line.split(" = ", 1)
                lines[k] = v
        return lines

    def test_an_empty_cache_stops_with_the_download_line(self):
        code, out, err, _ = self.run_script()
        self.assertEqual(code, 1)
        self.assertIn("production model missing: hf download", err)
        self.assertNotIn("started", out)

    def test_a_missing_optional_model_is_skipped_with_a_warning_not_a_silent_exit(self):
        # Under set -euo pipefail, a lookup that fails on an absent file used
        # to end the script here with no message at all.
        self.cache.production()
        code, out, err, ini = self.run_script()
        self.assertEqual(code, 0, err)
        self.assertIn("started", out)
        self.assertIn("skipping qwen3.8-27b", err)
        self.assertIn("[qwen3.6-35b-a3b]", ini)

    def test_a_file_in_an_older_snapshot_is_found_when_a_newer_one_exists(self):
        # The day this broke: the Q4_K_M and its projector in one snapshot, a
        # newer file fetched into a second. First-snapshot lookup lost both.
        self.cache.production()
        self.cache.put(Q38, "old", "Qwen3.8-27B-Q4_K_M.gguf", age=100)
        self.cache.put(Q38, "old", "mmproj-BF16.gguf", age=100)
        self.cache.put(Q38, "new", "some-other-file.gguf")
        code, _, err, ini = self.run_script()
        self.assertEqual(code, 0, err)
        preset = self.section(ini, "qwen3.8-27b")
        self.assertTrue(preset.get("model", "").endswith("/old/Qwen3.8-27B-Q4_K_M.gguf"), preset)
        self.assertTrue(preset.get("mmproj", "").endswith("/old/mmproj-BF16.gguf"), preset)
        self.assertIn("serving the withdrawn Q4_K_M", err)

    def test_a_fallback_without_its_projector_is_skipped_not_called_served(self):
        # Once said "serving the withdrawn Q4_K_M" and then "skipping" in one run.
        self.cache.production()
        self.cache.put(Q38, "old", "Qwen3.8-27B-Q4_K_M.gguf")
        _, _, err, ini = self.run_script()
        self.assertNotIn("[qwen3.8-27b]", ini)
        self.assertIn("skipping qwen3.8-27b", err)
        self.assertNotIn("serving the withdrawn", err)

    def test_production_pins_reasoning_preserve_rather_than_inherit_the_builds_default(self):
        # llama.cpp flipped this default (#28174); Qwen3.6's template drops
        # old thinking unless told, so leaving it unset changed production.
        self.cache.production()
        _, _, err, ini = self.run_script()
        self.assertEqual(self.section(ini, "qwen3.6-35b-a3b").get("reasoning-preserve"), "true", err)

    def startup(self, ini):
        """Every section that loads at start."""
        found, name = [], None
        for line in ini.splitlines():
            if line.startswith("["):
                name = line.strip("[]")
            elif line == "load-on-startup = true":
                found.append(name)
        return found

    def test_the_startup_model_is_production_or_the_one_named(self):
        self.cache.production()
        self.cache.put(Q38, "r1", "Qwen3.8-27B-UD-Q4_K_XL.gguf")
        self.cache.put(Q38, "r1", "mmproj-BF16.gguf")
        _, _, err, plain = self.run_script()
        self.assertEqual(self.startup(plain), ["qwen3.6-35b-a3b"], err)
        code, out, err, named = self.run_script(MECHA_ROUTER_STARTUP_MODEL="qwen3.8-27b")
        self.assertEqual(code, 0, err)
        self.assertIn("started", out)
        self.assertEqual(self.startup(named), ["qwen3.8-27b"])
        # Only that line moved.
        rest = lambda ini: [l for l in ini.splitlines() if l != "load-on-startup = true"]
        self.assertEqual(rest(named), rest(plain))

    def test_a_startup_model_that_is_not_here_keeps_production_and_says_so(self):
        self.cache.production()
        for name in ["qwen3.8-27b", "qwen3.6"]:  # not installed, and only part of a name
            code, out, err, ini = self.run_script(MECHA_ROUTER_STARTUP_MODEL=name)
            self.assertEqual(code, 0, err)
            self.assertIn("started", out)
            self.assertEqual(self.startup(ini), ["qwen3.6-35b-a3b"])
            self.assertIn(f"names {name}, which has no preset here", err)

    def test_the_newest_copy_of_a_file_wins(self):
        self.cache.production()
        self.cache.put(Q38, "a", "Qwen3.8-27B-UD-Q4_K_XL.gguf", age=500)
        self.cache.put(Q38, "b", "Qwen3.8-27B-UD-Q4_K_XL.gguf", age=0)
        self.cache.put(Q38, "a", "mmproj-BF16.gguf")
        _, _, err, ini = self.run_script()
        self.assertTrue(self.section(ini, "qwen3.8-27b")["model"].endswith("/b/Qwen3.8-27B-UD-Q4_K_XL.gguf"), err)

    def test_a_dangling_snapshot_entry_is_not_a_model(self):
        # A pruned blob leaves the symlink behind; `ls` still lists it.
        self.cache.put(PROD, "r1", PROD_FILE, dangling=True)
        self.cache.put(PROD, "r1", "mmproj-BF16.gguf")
        code, _, err, _ = self.run_script()
        self.assertEqual(code, 1)
        self.assertIn("production model missing", err)

    def test_an_f16_projector_is_used_when_there_is_no_bf16(self):
        self.cache.put(PROD, "r1", PROD_FILE)
        self.cache.put(PROD, "r1", "mmproj-F16.gguf")
        code, _, err, ini = self.run_script()
        self.assertEqual(code, 0, err)
        self.assertTrue(self.section(ini, "qwen3.6-35b-a3b")["mmproj"].endswith("mmproj-F16.gguf"))

    def test_no_projector_prints_a_fetch_line_into_a_real_snapshot(self):
        self.cache.put(PROD, "r1", PROD_FILE)
        code, _, err, _ = self.run_script()
        self.assertEqual(code, 1)
        self.assertIn("vision tower is not on disk", err)
        self.assertIn('/snapshots/r1")', err, "the fetch line must name the snapshot that holds the weights")

    def test_every_qwen_preset_floors_its_image_tokens_and_gemma_does_not(self):
        # Qwen's projector lets an image shrink to 8 tokens and the build warns
        # grounding needs 1024 (llama.cpp #16842); Gemma sizes its own images,
        # so the line must not reach it the way a shared [*] entry would.
        g = "unsloth--gemma-4-26B-A4B-it-GGUF"
        self.cache.production()
        for name in ("gemma-4-26B-A4B-it-UD-Q4_K_M.gguf", "mmproj-BF16.gguf", "mtp-gemma-4-26B-A4B-it.gguf"):
            self.cache.put(g, "w", name)
        hh = "HauhauCS--Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive"
        self.cache.put(hh, "r", "Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive-Q4_K_M.gguf")
        self.cache.put(hh, "r", "mmproj-Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive-f16.gguf")
        _, _, err, ini = self.run_script()
        for qwen in ("qwen3.6-35b-a3b", "qwen3.6-35b-a3b-uncensored"):
            self.assertEqual(self.section(ini, qwen).get("image-min-tokens"), "1024", (qwen, err))
        # The negatives must not pass on a section that was never written.
        gemma, shared = self.section(ini, "gemma-4-26b-a4b"), self.section(ini, "*")
        self.assertTrue(gemma and shared, err)
        self.assertNotIn("image-min-tokens", gemma, err)
        self.assertNotIn("image-min-tokens", shared, err)

    def test_gemmas_draft_comes_from_its_weights_snapshot(self):
        g = "unsloth--gemma-4-26B-A4B-it-GGUF"
        self.cache.production()
        self.cache.put(g, "w", "gemma-4-26B-A4B-it-UD-Q4_K_M.gguf", age=100)
        self.cache.put(g, "w", "mmproj-BF16.gguf", age=100)
        self.cache.put(g, "other", "mtp-gemma-4-26B-A4B-it.gguf")
        _, _, err, ini = self.run_script()
        self.assertNotIn("[gemma-4-26b-a4b]", ini, "a draft from another revision must not be paired")
        self.assertIn("skipping gemma-4-26b-a4b", err)
        self.cache.put(g, "w", "mtp-gemma-4-26B-A4B-it.gguf")
        _, _, err, ini = self.run_script()
        self.assertTrue(self.section(ini, "gemma-4-26b-a4b")["model-draft"].endswith("/w/mtp-gemma-4-26B-A4B-it.gguf"), err)

    def test_a_matched_gemma_pair_in_an_older_snapshot_survives_newer_weights(self):
        # Weights re-fetched into a newer snapshot must not orphan the matched
        # weights + draft pair still in the older one.
        g = "unsloth--gemma-4-26B-A4B-it-GGUF"
        self.cache.production()
        self.cache.put(g, "old", "gemma-4-26B-A4B-it-UD-Q4_K_M.gguf", age=100)
        self.cache.put(g, "old", "mtp-gemma-4-26B-A4B-it.gguf", age=100)
        self.cache.put(g, "old", "mmproj-BF16.gguf", age=100)
        self.cache.put(g, "new", "gemma-4-26B-A4B-it-UD-Q4_K_M.gguf", age=0)
        _, _, err, ini = self.run_script()
        preset = self.section(ini, "gemma-4-26b-a4b")
        self.assertTrue(preset.get("model", "").endswith("/old/gemma-4-26B-A4B-it-UD-Q4_K_M.gguf"), err)
        self.assertTrue(preset.get("model-draft", "").endswith("/old/mtp-gemma-4-26B-A4B-it.gguf"), err)

    HH36 = "HauhauCS--Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive"
    HH36_FILE = "Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive-Q4_K_M.gguf"

    def uncensored36(self, rev="r"):
        self.cache.production()
        self.cache.put(self.HH36, rev, self.HH36_FILE)
        self.cache.put(self.HH36, rev, "mmproj-Qwen3.6-35B-A3B-Uncensored-HauhauCS-Aggressive-f16.gguf")

    def graft_for(self, rev):
        """The name start-router.sh expects for a graft of this cache's blobs."""
        b = f"{rev}-{self.HH36_FILE}"[:12]
        d = f"r1-{PROD_FILE}"[:12]
        g = hashlib.sha256(SCRIPT.with_name("mtp-graft.py").read_bytes()).hexdigest()[:8]
        return self.grafts / f"{self.HH36_FILE[:-5]}+mtp-{b}-{d}-g{g}.gguf"

    def assertNoBlankInside(self, ini, name, err):
        # section() tolerates blanks; the preset parser is not shown to, and a
        # blank read as a break would drop every key after it unnoticed.
        body = ini.split(f"[{name}]\n", 1)[1].split("\n[", 1)[0].rstrip("\n")
        self.assertNotIn("\n\n", body, err)

    def test_the_uncensored_qwen36_speculates_only_from_a_graft_of_its_own_blobs(self):
        self.uncensored36()
        _, _, err, ini = self.run_script()
        preset = self.section(ini, "qwen3.6-35b-a3b-uncensored")
        self.assertTrue(preset.get("model", "").endswith(f"/r/{self.HH36_FILE}"), err)
        self.assertNotIn("spec-type", preset, "the downloaded file has no head; draft-mtp fails its start")
        self.assertNotIn("spec-draft-n-max", preset, err)
        self.assertEqual(preset.get("reasoning-preserve"), "true", "keys after the spec lines survive")
        self.assertNoBlankInside(ini, "qwen3.6-35b-a3b-uncensored", err)
        self.assertIn("mtp-graft.py", err, "the fallback must say how to build the head")
        self.assertIn(str(self.graft_for("r")), err, "the build line must write the name that will be looked up")

        # An empty file under the name is a placeholder, not weights: the graft
        # *is* the model here, so serving it would fail the child's start.
        self.graft_for("r").write_bytes(b"")
        _, _, err, ini = self.run_script()
        preset = self.section(ini, "qwen3.6-35b-a3b-uncensored")
        self.assertTrue(preset.get("model", "").endswith(f"/r/{self.HH36_FILE}"), err)
        self.assertNotIn("spec-type", preset, err)

        self.graft_for("r").write_bytes(b"GGUF")
        _, _, err, ini = self.run_script()
        preset = self.section(ini, "qwen3.6-35b-a3b-uncensored")
        self.assertEqual(preset.get("model"), str(self.graft_for("r")), err)
        self.assertEqual(preset.get("spec-type"), "draft-mtp", err)
        self.assertEqual(preset.get("spec-draft-n-max"), "2", err)
        self.assertEqual(preset.get("reasoning-preserve"), "true", err)
        self.assertNoBlankInside(ini, "qwen3.6-35b-a3b-uncensored", err)
        self.assertNotIn("serving without MTP", err)

    def test_a_requant_of_production_retires_the_graft_too(self):
        # The donor is the half the head comes from: a re-quant of
        # production's file under the same name must not keep the old head.
        self.uncensored36()
        self.graft_for("r").write_bytes(b"GGUF")
        self.cache.put(PROD, "r2", PROD_FILE)
        _, _, err, ini = self.run_script()
        preset = self.section(ini, "qwen3.6-35b-a3b-uncensored")
        self.assertTrue(preset.get("model", "").endswith(f"/r/{self.HH36_FILE}"), err)
        self.assertNotIn("spec-type", preset, err)
        self.assertIn(f"+mtp-r-Qwen3.6-35-r2-Qwen3.6-3", err, "the build line names the new donor blob")

    def test_a_graft_of_superseded_weights_is_not_served(self):
        # A re-upload under the same file name is a new blob: the graft built
        # from the old one must not ride on under the unchanged alias.
        self.uncensored36(rev="old")
        self.graft_for("old").write_bytes(b"GGUF")
        self.cache.put(self.HH36, "new", self.HH36_FILE)
        _, _, err, ini = self.run_script()
        preset = self.section(ini, "qwen3.6-35b-a3b-uncensored")
        self.assertTrue(preset.get("model", "").endswith(f"/new/{self.HH36_FILE}"), err)
        self.assertNotIn("spec-type", preset, err)
        self.assertIn(str(self.graft_for("new")), err)

    INK = "unsloth--Inkling-2-Mini-GGUF"
    INK_FILE = "Mainline_Support/Inkling-2-Mini-UD-Q4_K_XL.gguf_file"

    def inkling_graft_for(self, rev):
        """The name start-router.sh expects for an uncensored graft of this base blob."""
        b = f"{rev}-{self.INK_FILE.replace('/', '-')}"[:12]
        g = hashlib.sha256(SCRIPT.with_name("inkling-uncensor-graft.py").read_bytes()).hexdigest()[:8]
        return self.grafts / f"Inkling-2-Mini-Uncensored-UD-Q4_K_XL-{b}-ou4e5f06d7-g{g}.gguf"

    def test_inkling_is_served_from_the_mainline_file_and_its_twin_only_from_a_graft(self):
        self.cache.production()
        self.cache.put(self.INK, "r", self.INK_FILE)
        self.cache.put(self.INK, "r", "mmproj-BF16.gguf")
        _, _, err, ini = self.run_script()
        preset = self.section(ini, "inkling-2-mini")
        self.assertTrue(preset.get("model", "").endswith(f"/r/{self.INK_FILE}"), err)
        self.assertTrue(preset.get("mmproj", "").endswith("/r/mmproj-BF16.gguf"), err)
        self.assertEqual(preset.get("ctx-size"), "245760", err)
        self.assertEqual(preset.get("reasoning-preserve"), "true", err)
        self.assertEqual(preset.get("top-k"), "0", err)
        self.assertNotIn("spec-type", preset, "no drafter is in llama.cpp yet")
        self.assertNoBlankInside(ini, "inkling-2-mini", err)
        # The graft is the weights: none, or an empty placeholder, is no preset.
        self.assertNotIn("[inkling-2-mini-uncensored]", ini)
        self.assertIn(str(self.inkling_graft_for("r")), err, "the build line must write the name that will be looked up")
        self.inkling_graft_for("r").write_bytes(b"")
        _, _, err, ini = self.run_script()
        self.assertNotIn("[inkling-2-mini-uncensored]", ini, err)

        self.inkling_graft_for("r").write_bytes(b"GGUF")
        _, _, err, ini = self.run_script()
        twin = self.section(ini, "inkling-2-mini-uncensored")
        self.assertEqual(twin.get("model"), str(self.inkling_graft_for("r")), err)
        self.assertEqual({k: v for k, v in twin.items() if k != "model"},
                         {k: v for k, v in self.section(ini, "inkling-2-mini").items() if k != "model"})
        self.assertNotIn("skipping inkling", err)

    def test_an_inkling_graft_of_a_superseded_base_is_not_served(self):
        self.cache.production()
        self.cache.put(self.INK, "old", self.INK_FILE, age=100)
        self.cache.put(self.INK, "old", "mmproj-BF16.gguf", age=100)
        self.inkling_graft_for("old").write_bytes(b"GGUF")
        self.cache.put(self.INK, "new", self.INK_FILE)
        _, _, err, ini = self.run_script()
        self.assertTrue(self.section(ini, "inkling-2-mini").get("model", "").endswith(f"/new/{self.INK_FILE}"), err)
        self.assertNotIn("[inkling-2-mini-uncensored]", ini, err)
        self.assertIn(str(self.inkling_graft_for("new")), err)

    Q4 = "unsloth--Qwen4-35B-A3B-GGUF"
    Q4_FILES = ("UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf",
                "UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00002-of-00002.gguf",
                "mmproj-BF16.gguf")
    # The draft lives at its own pinned revision, never beside the weights.
    Q4_DRAFT = "MTP/mtp-Qwen4-35B-A3B-Q8_0.gguf"
    Q4_DRAFT_REV = re.search(r"^QWEN4_DRAFT_REV=([0-9a-f]{40})$", SCRIPT.read_text(), re.M).group(1)

    def qwen4(self, rev="r", age=0):
        for f in self.Q4_FILES:
            self.cache.put(self.Q4, rev, f, age=age)
        self.qwen4_draft()

    def qwen4_draft(self, rev=None):
        rev = rev or self.Q4_DRAFT_REV
        link = self.cache.root / f"models--{self.Q4}" / "snapshots" / rev / self.Q4_DRAFT
        if not link.is_symlink():
            self.cache.put(self.Q4, rev, self.Q4_DRAFT)

    def qwen4_graft_for(self, rev):
        """The name start-router.sh expects for an uncensored graft of this base blob (part 1)."""
        return self.qwen4_graft_of(rev, rev)

    def qwen4_graft_of(self, rev1, rev2):
        b = f"{rev1}-{self.Q4_FILES[0].replace('/', '-')}"[:12]
        b2 = f"{rev2}-{self.Q4_FILES[1].replace('/', '-')}"[:12]
        g = hashlib.sha256(SCRIPT.with_name("qwen4-uncensor-graft.py").read_bytes()).hexdigest()[:8]
        return self.grafts / f"Qwen4-35B-A3B-Uncensored-UD-Q4_K_XL-{b}+{b2}-ou0b86787a-g{g}-00001-of-00002.gguf"

    def test_a_qwen4_graft_over_a_superseded_part_2_is_not_served(self):
        # A re-upload of the per-layer table alone: part 1's blob is the same,
        # but the graft links the old table, so it must not be served.
        self.cache.production()
        self.qwen4("r", age=100)
        g = self.qwen4_graft_for("r")
        g.write_bytes(b"GGUF")
        Path(str(g).replace("-00001-of-00002.gguf", "-00002-of-00002.gguf")).write_bytes(b"GGUF")
        _, _, err, ini = self.run_script()
        self.assertIn("[qwen4-35b-a3b-uncensored]", ini, err)
        snap = self.cache.root / f"models--{self.Q4}" / "snapshots"
        new = snap / "new"
        new.mkdir()
        for f in self.Q4_FILES:
            (new / f).parent.mkdir(parents=True, exist_ok=True)
            if f == self.Q4_FILES[1]:
                self.cache.put(self.Q4, "new", f)
            else:
                (new / f).symlink_to(os.readlink(snap / "r" / f) if os.path.isabs(os.readlink(snap / "r" / f))
                                     else os.path.relpath((snap / "r" / f).resolve(), (new / f).parent))
        _, _, err, ini = self.run_script()
        self.assertNotIn("[qwen4-35b-a3b-uncensored]", ini, err)
        self.assertIn(str(self.qwen4_graft_of("r", "new")), err)

    def test_qwen4s_twin_is_served_only_from_a_whole_graft_with_the_bases_draft_and_projector(self):
        self.cache.production()
        self.qwen4()
        _, _, err, ini = self.run_script()
        base = self.section(ini, "qwen4-35b-a3b")
        self.assertTrue(base.get("model", "").endswith(f"/r/{self.Q4_FILES[0]}"), err)
        self.assertTrue(base.get("model-draft", "").endswith(f"/{self.Q4_DRAFT_REV}/{self.Q4_DRAFT}"), err)
        self.assertEqual(base.get("lazy-mode"), "on", err)
        self.assertNoBlankInside(ini, "qwen4-35b-a3b", err)
        # The graft is the weights: none, an empty placeholder, or a part 1 with
        # no part 2 beside it (llama-server opens it by name) is no preset.
        self.assertNotIn("[qwen4-35b-a3b-uncensored]", ini)
        g = self.qwen4_graft_for("r")
        self.assertIn(str(g), err, "the build line must write the name that will be looked up")
        self.assertIn("qwen4-uncensor-graft.py", err)
        g.write_bytes(b"")
        _, _, err, ini = self.run_script()
        self.assertNotIn("[qwen4-35b-a3b-uncensored]", ini, err)
        g.write_bytes(b"GGUF")
        _, _, err, ini = self.run_script()
        self.assertNotIn("[qwen4-35b-a3b-uncensored]", ini, err)

        p2 = Path(str(g).replace("-00001-of-00002.gguf", "-00002-of-00002.gguf"))
        p2.write_bytes(b"")
        _, _, err, ini = self.run_script()
        self.assertNotIn("[qwen4-35b-a3b-uncensored]", ini, "an empty part 2 is a placeholder too")
        p2.write_bytes(b"GGUF")
        _, _, err, ini = self.run_script()
        twin = self.section(ini, "qwen4-35b-a3b-uncensored")
        self.assertEqual(twin.get("model"), str(g), err)
        self.assertEqual({k: v for k, v in twin.items() if k != "model"},
                         {k: v for k, v in base.items() if k != "model"})
        self.assertNoBlankInside(ini, "qwen4-35b-a3b-uncensored", err)
        self.assertNotIn("skipping qwen4", err)

    def test_a_qwen4_graft_whose_part_2_link_dangles_is_skipped_by_name(self):
        # Part 2 links the base's blob; a cache prune that took the blob leaves part 1 whole
        # and the link dangling. The twin must go, and the warning must say why.
        self.cache.production()
        self.qwen4()
        g = self.qwen4_graft_for("r")
        g.write_bytes(b"GGUF")
        p2 = Path(str(g).replace("-00001-of-00002.gguf", "-00002-of-00002.gguf"))
        gone = g.parent / "pruned-blob"
        gone.write_bytes(b"GGUF")
        p2.symlink_to(gone)
        _, _, err, ini = self.run_script()
        self.assertIn("[qwen4-35b-a3b-uncensored]", ini, err)
        gone.unlink()
        _, _, err, ini = self.run_script()
        self.assertNotIn("[qwen4-35b-a3b-uncensored]", ini, err)
        self.assertIn(f"its graft's part 2 ({p2}) is missing or dangling", err)
        self.assertNotIn("no graft at", err, "part 1 is there: the build-from-nothing line would mislead")
        # The line it prints is the whole repair: run it, and the twin is back.
        m = re.search(r"restore it: (ln -sfn '([^']+)' '[^']+')", err)
        fix, target = m.group(1), Path(m.group(2))
        self.assertEqual(target, (self.cache.root / f"models--{self.Q4}" / "snapshots" / "r" / self.Q4_FILES[1]).resolve())
        target.write_bytes(b"GGUF")  # the fake cache's blobs are empty; the real table is 11 GB
        subprocess.run(["sh", "-c", fix], check=True)
        _, _, err, ini = self.run_script()
        self.assertIn("[qwen4-35b-a3b-uncensored]", ini, err)
        self.assertNotIn("skipping qwen4", err)

    def test_qwen4s_draft_is_read_from_its_pinned_revision_only(self):
        # A draft is measured beside the weights it runs with, so one in the
        # weights' own snapshot, or in a newer upload, is never the one served.
        self.cache.production()
        for f in self.Q4_FILES:
            self.cache.put(self.Q4, "r", f, age=100)
        self.qwen4_draft("r")
        self.qwen4_draft("newer")
        _, _, err, ini = self.run_script()
        self.assertNotIn("[qwen4-35b-a3b]", ini, err)
        self.assertNotIn("[qwen4-35b-a3b-uncensored]", ini, err)
        self.assertIn(f"{self.Q4_DRAFT} --revision {self.Q4_DRAFT_REV}", err, "the skip must name the fetch that fixes it")
        # The pinned draft, in a snapshot newer than the weights' and holding
        # nothing else: the weights still come from theirs.
        self.qwen4_draft()
        _, _, err, ini = self.run_script()
        base = self.section(ini, "qwen4-35b-a3b")
        self.assertTrue(base.get("model", "").endswith(f"/r/{self.Q4_FILES[0]}"), err)
        self.assertTrue(base.get("mmproj", "").endswith("/r/mmproj-BF16.gguf"), err)
        self.assertTrue(base.get("model-draft", "").endswith(f"/{self.Q4_DRAFT_REV}/{self.Q4_DRAFT}"), err)
        self.assertNotIn("skipping qwen4-35b-a3b:", err)

    def test_a_qwen4_graft_of_a_superseded_base_is_not_served(self):
        self.cache.production()
        self.qwen4("old", age=100)
        old = self.qwen4_graft_for("old")
        old.write_bytes(b"GGUF")
        Path(str(old).replace("-00001-of-00002.gguf", "-00002-of-00002.gguf")).write_bytes(b"GGUF")
        self.qwen4("new")
        _, _, err, ini = self.run_script()
        self.assertTrue(self.section(ini, "qwen4-35b-a3b").get("model", "").endswith(f"/new/{self.Q4_FILES[0]}"), err)
        self.assertNotIn("[qwen4-35b-a3b-uncensored]", ini, err)
        self.assertIn(str(self.qwen4_graft_for("new")), err)

    def test_the_two_uncensored_qwen38_builds_get_their_own_presets(self):
        hh = "HauhauCS--Qwen3.8-27B-Uncensored-HauhauCS-Aggressive-MTP-GGUF"
        hu = "huihui-ai--Huihui-Qwen3.8-27B-abliterated-GGUF"
        self.cache.production()
        self.cache.put(hh, "r", "Qwen3.8-27B-Uncensored-HauhauCS-Aggressive-Q4_K_P.gguf")
        self.cache.put(hh, "r", "mmproj-Qwen3.8-27B-Uncensored-HauhauCS-Aggressive-BF16.gguf")
        self.cache.put(hu, "r", "Huihui-Qwen3.8-27B-abliterated-UD-Q4_K_XL.gguf")
        self.cache.put(hu, "r", "mmproj-model-bf16.gguf")
        code, _, err, ini = self.run_script()
        self.assertEqual(code, 0, err)
        for name, model, proj in [
            ("qwen3.8-27b-uncensored", "Aggressive-Q4_K_P.gguf", "Aggressive-BF16.gguf"),
            ("qwen3.8-27b-abliterated", "abliterated-UD-Q4_K_XL.gguf", "mmproj-model-bf16.gguf"),
        ]:
            preset = self.section(ini, name)
            self.assertTrue(preset.get("model", "").endswith(model), (name, preset))
            self.assertTrue(preset.get("mmproj", "").endswith(proj), (name, preset))
            self.assertEqual(preset.get("spec-type"), "draft-mtp", name)
            self.assertEqual(preset.get("temp"), "1.0", name)
            self.assertEqual(preset.get("reasoning-preserve"), "true", name)
            self.assertEqual(preset.get("image-min-tokens"), "1024", name)
    GL = "meta-models--Muse-Glimmer-1.5-30B-GGUF"
    GL_FILES = ("Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf",
                "mmproj-Muse-Glimmer-1.5-30B-INT4.gguf",
                "dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf")
    GL_REV = re.search(r"^GLIMMER_REV=([0-9a-f]{40})$", SCRIPT.read_text(), re.M).group(1)

    def test_glimmer_is_served_whole_from_its_pinned_revision_only(self):
        # Weights, projector and drafter were measured together: all three
        # from the pinned revision, or no preset and the fetch that fixes it.
        self.cache.production()
        for f in self.GL_FILES:
            self.cache.put(self.GL, "newer", f)
        _, _, err, ini = self.run_script()
        self.assertNotIn("[muse-glimmer-1.5-30b]", ini, "another revision's files are not the measured ones")
        self.assertIn(f"--revision {self.GL_REV}", err, "the skip must name the fetch that fixes it")
        for f in self.GL_FILES[:2]:
            self.cache.put(self.GL, self.GL_REV, f)
        self.cache.put(self.GL, self.GL_REV, self.GL_FILES[2], dangling=True)
        _, _, err, ini = self.run_script()
        self.assertNotIn("[muse-glimmer-1.5-30b]", ini, "a drafter that is a dangling link is not on disk")
        blob = self.cache.root / f"models--{self.GL}" / "blobs" / f"{self.GL_REV}-{self.GL_FILES[2]}"
        blob.write_bytes(b"")
        _, _, err, ini = self.run_script()
        sec = self.section(ini, "muse-glimmer-1.5-30b")
        for key, f in zip(("model", "mmproj", "model-draft"), self.GL_FILES):
            self.assertTrue(sec.get(key, "").endswith(f"/{self.GL_REV}/{f}"), err)
        self.assertEqual(sec.get("spec-type"), "draft-dflash2", err)
        self.assertIn(sec.get("reasoning-effort"), ("low", "medium", "high"), "the template's default is its highest level")
        self.assertNoBlankInside(ini, "muse-glimmer-1.5-30b", err)
        self.assertNotIn("skipping muse-glimmer", err)


class SingleModelScripts(unittest.TestCase):
    """The single-model start scripts are the rollbacks, and a projector they
    cannot find must stop them: mmproj_or_die's own exit ends only its $(...)
    subshell, and none of them sets -e, so without `|| exit 1` they carried on
    to `--mmproj ""` — a text-only server (found on review)."""

    SCRIPTS = [
        ("start-moe-mtp.sh", PROD, PROD_FILE),
        ("start-gemma26.sh", "unsloth--gemma-4-26B-A4B-it-GGUF", "gemma-4-26B-A4B-it-UD-Q4_K_M.gguf"),
        ("start-e4b.sh", "unsloth--gemma-4-E4B-it-qat-GGUF", None),
    ]

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = Path(self.tmp.name)
        self.cache = Cache(base / "hub")
        self.cache.root.mkdir()
        self.stub = base / "llama-server"
        self.stub.write_text("#!/bin/sh\necho started \"$@\"\n")
        self.stub.chmod(0o755)

    def tearDown(self):
        self.tmp.cleanup()

    def run_script(self, name):
        env = dict(os.environ, HF_HUB=str(self.cache.root), LLAMA_SERVER=str(self.stub))
        out = subprocess.run(
            ["bash", str(SCRIPT.with_name(name))], env=env, capture_output=True, text=True, timeout=30
        )
        return out.returncode, out.stdout, out.stderr

    def test_the_qwen_rollbacks_floor_image_tokens_too(self):
        # A rollback must serve what the router preset does, or rolling back
        # quietly changes how images are read (#361).
        self.cache.put(PROD, "r1", PROD_FILE)
        self.cache.put(PROD, "r1", "mmproj-BF16.gguf")
        self.cache.put(Q38, "r1", "Qwen3.8-27B-UD-Q4_K_XL.gguf")
        self.cache.put(Q38, "r1", "mmproj-BF16.gguf")
        for name in ("start-moe-mtp.sh", "start-qwen38.sh"):
            with self.subTest(script=name):
                code, out, err = self.run_script(name)
                self.assertEqual(code, 0, err)
                self.assertIn("--image-min-tokens 1024", out, out)

    def test_a_missing_projector_stops_the_rollback_before_the_server(self):
        for name, repo, weights in self.SCRIPTS:
            with self.subTest(script=name):
                # The weights (where the script names one), and no projector.
                if weights:
                    self.cache.put(repo, "r1", weights)
                else:
                    (self.cache.root / f"models--{repo}" / "snapshots" / "r1").mkdir(parents=True, exist_ok=True)
                code, out, err = self.run_script(name)
                self.assertNotEqual(code, 0, err)
                self.assertNotIn("started", out, "no server may start without its projector")
                self.assertIn("vision tower is not on disk", err)


if __name__ == "__main__":
    unittest.main()
