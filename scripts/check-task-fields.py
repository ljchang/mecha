"""Run with python3 scripts/check-task-fields.py MECHA MECHA_GRAPH_MCP."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def check(mecha, server, root):
    home = root / "home"
    home.mkdir()
    work = root / "work"
    work.mkdir()
    paths = {"MECHA_HOME": str(home), "MECHA_GRAPH_DB": str(root / "graph.db")}
    # MCP starts with an allowlist, so point the child at the scratch DB too.
    (home / "config.toml").write_text(
        '[features]\ngraph = true\n[[mcp]]\nname = "graph"\n'
        f'command = {json.dumps(str(server))}\n[mcp.env]\n'
        + "".join(f"{k} = {json.dumps(v)}\n" for k, v in paths.items())
    )

    def tasks(*args):
        return subprocess.check_output(
            [mecha, "tasks", *args],
            cwd=work,
            env=dict(paths, HOME=str(root), PATH=os.environ["PATH"], MECHA_SESSION_KIND="test"),
            text=True,
        )

    tasks("add", "Check the gauge")
    if not Path(paths["MECHA_GRAPH_DB"]).is_file():
        raise AssertionError("the server did not create the scratch graph")
    (row,) = json.loads(tasks("list", "--json"))["items"]
    task = row["id"]
    expected = {"id": task}
    for key, arg, value in [
        ("notes", "Read twice", "Read twice"),
        ("now", "true", True),
        ("status", "working", "working"),
    ]:
        # Each edit reaches check_fields with the live update schema.
        stdout = tasks("set", task, "--" + key, arg)
        echo = json.loads(stdout)
        if echo["status"] != "updated" or '"notes"' in stdout or "Read twice" in stdout:
            raise AssertionError(f"unexpected update echo for {key}")
        expected[key] = value
        (row,) = json.loads(tasks("list", "--json"))["items"]
        if any(row[k] != v for k, v in expected.items()):
            raise AssertionError(f"read-back failed after setting {key}")
        print(f"{key} passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), Path(tmp))
