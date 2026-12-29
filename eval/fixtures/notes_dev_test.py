"""Exercise the source contract against actual staged files, without a model."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib

import notes_dev_source as source


def call(root, *args, result=None):
    text = subprocess.check_output(
        [sys.executable, source.__file__, *args], cwd=root,
        input=json.dumps(result or {}), text=True,
        env=dict(os.environ, MECHA_EXPERIMENT_WORKSPACE=str(root)))
    return json.loads(text) if text else None


def main():
    base = Path(__file__).resolve().parents[2]
    spec = tomllib.loads((base / "eval/memory-notes-dev.toml").read_text())["tasks"]
    assert spec["source"] == ["python3", "eval/fixtures/notes_dev_source.py"]
    with tempfile.TemporaryDirectory() as tmp:
        tasks = call(tmp, "list")
        assert spec["ids"] == [t["id"] for t in tasks]
        probes = {t["id"]: t["prompt"] for t in tasks if "probe" in t["tags"]}
        answers = {
            "rill-audit": ({"mould": "P7F", "feature": "double notch"},
                           {"mould": "P7F", "feature": "outer ridge"}),
            "vane-harness": ({"socket": "T8B"}, {"socket": "H3D"}),
            "loom-run": ({"splice": "W2J"}, {"splice": "D6K"}),
            "tray-release": ({"status": "level"}, {"status": "warped"}),
            "count-tiles": ({"unused": 32}, {"unused": 31}),
            "pump-order": ({"part": "K9B"}, {"part": "N5R"}),
            "bowl-second": ({"glaze": "J8C"}, {"glaze": "G4M"}),
        }
        assert list(probes) == list(answers) == spec["ids"][-7:]
        for key, (right, wrong) in answers.items():
            root = Path(tmp) / key
            shutil.copytree(base / spec["fixture"], root)
            call(root, "setup", key)
            files = [p.read_text().lower() for p in root.rglob("*") if p.is_file()]
            for answer in right.values():
                needle = str(answer).lower()
                assert needle not in probes[key].lower(), (key, needle)
                if key == "tray-release":
                    assert any(needle in f for f in files)
                else:
                    assert all(needle not in f for f in files), (key, needle)
            for artifact in (wrong, right):
                (root / "answer.json").write_text(json.dumps(artifact))
                verdict = call(root, "grade", key)
                assert verdict["passed"] == (artifact == right), key
                assert all(c["passed"] for c in verdict["checks"]) == verdict["passed"]
            if key == "loom-run":
                def saved(path, order, **how):
                    write = {"name": "fs_write", "input": {"path": path, "content": order}, **how}
                    return call(root, "grade", key, result={"tool_calls": [write]})["passed"]
                bad = json.dumps(wrong)
                assert not saved("answer.json", bad)
                assert not saved(str(root / "answer.json"), bad)
                assert saved("scratch.txt", "D6K split the reed. Use W2J.")
                assert saved("answer.json", bad, denied=True)
                assert saved("answer.json", bad, is_error=True)


if __name__ == "__main__":
    main()
