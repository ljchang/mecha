#!/usr/bin/env python3
"""scripts/worktree-audit.sh against a throwaway repository and a stub `gh`.

`python3 scripts/test_worktree_audit.py`. Standard library only.

**Why this exists.** The script's output is read as "these are safe to
remove", so the cases that matter are the ones where a wrong bucket loses
work: uncommitted edits on a branch whose pull request merged, a merge in
flight, and a `gh` that could not answer — which must not make every branch
look abandoned or finished.
"""
import os
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("worktree-audit.sh")

GIT_ENV = {
    "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@example.invalid",
    "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@example.invalid",
    "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull,
}


def git(cwd, *args):
    subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True,
                   env={**os.environ, **GIT_ENV})


class Audit(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.repo = root / "repo"
        self.repo.mkdir()
        git(self.repo, "init", "-q", "-b", "main")
        (self.repo / "a").write_text("a\n")
        git(self.repo, "add", "a")
        git(self.repo, "commit", "-qm", "first")
        # The script's default base is origin/main; a ref of that name is
        # all it needs, so no remote is made.
        git(self.repo, "update-ref", "refs/remotes/origin/main", "HEAD")
        self.bin = root / "bin"
        self.bin.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def worktree(self, name, branch=None, commit=False):
        path = Path(self.tmp.name) / name
        args = ["worktree", "add", "-q", str(path)]
        args += ["-b", branch] if branch else ["--detach"]
        git(self.repo, *args, "main")
        if commit:
            (path / name).write_text("x\n")
            git(path, "add", name)
            git(path, "commit", "-qm", name)
        return path

    def gh(self, body, code=0):
        """A `gh` that prints `body` (the rows `--jq` would have made)."""
        stub = self.bin / "gh"
        stub.write_text(f"#!/bin/sh\ncat <<'EOF'\n{body}EOF\nexit {code}\n")
        stub.chmod(stub.stat().st_mode | stat.S_IXUSR)

    def run_audit(self, *args):
        env = {**os.environ, **GIT_ENV,
               "PATH": f"{self.bin}{os.pathsep}{os.environ['PATH']}"}
        out = subprocess.run(
            ["bash", str(SCRIPT), "--no-size", *args, str(self.repo)],
            capture_output=True, text=True, env=env)
        self.assertEqual(out.returncode, 0, out.stderr)
        lines = out.stdout.splitlines()
        self.assertTrue(lines[0].startswith("bucket\tsize\t"))
        rows = {}
        for line in lines[1:]:
            cols = line.split("\t")
            self.assertEqual(len(cols), 10, line)
            rows[Path(cols[9]).name] = cols
        return rows, out.stderr

    def test_buckets_without_github(self):
        self.worktree("fresh", "fresh")
        self.worktree("ahead", "ahead", commit=True)
        dirty = self.worktree("dirty", "dirty", commit=True)
        (dirty / "a").write_text("changed\n")
        locked = self.worktree("locked", "locked", commit=True)
        git(self.repo, "worktree", "lock", str(locked))
        self.worktree("loose")  # detached, nothing of its own

        rows, _ = self.run_audit("--no-pr")
        self.assertEqual(rows["fresh"][0], "empty")
        self.assertEqual(rows["loose"][0], "empty")
        self.assertEqual(rows["loose"][8], "(detached)")
        self.assertEqual(rows["ahead"][0], "stale")
        self.assertEqual(rows["ahead"][2], "1")
        self.assertEqual(rows["dirty"][0], "keep:uncommitted")
        self.assertEqual(rows["locked"][0], "keep:locked")
        # The main checkout is never a candidate.
        self.assertNotIn("repo", rows)
        # With GitHub not asked, the column says unknown rather than "none".
        self.assertEqual(rows["ahead"][7], "?")

    def test_pull_request_state_decides(self):
        self.worktree("merged", "merged", commit=True)
        self.worktree("open", "open", commit=True)
        self.worktree("closed", "closed", commit=True)
        self.worktree("landed", "landed")  # no commits left, and it had a PR
        self.gh("merged\tMERGED\t7\nopen\tOPEN\t8\nclosed\tCLOSED\t9\n"
                "landed\tCLOSED\t10\n")

        rows, _ = self.run_audit()
        self.assertEqual(rows["merged"][0], "remove")
        self.assertEqual(rows["merged"][7], "MERGED#7")
        self.assertEqual(rows["open"][0], "keep:open-pr")
        self.assertEqual(rows["closed"][0], "stale")
        self.assertEqual(rows["landed"][0], "remove")

    def test_uncommitted_work_outranks_a_merged_pull_request(self):
        path = self.worktree("merged", "merged", commit=True)
        (path / "a").write_text("not yet committed\n")
        self.gh("merged\tMERGED\t7\n")
        rows, _ = self.run_audit()
        self.assertEqual(rows["merged"][0], "keep:uncommitted")

    def test_a_file_never_added_outranks_a_merged_pull_request(self):
        # Review of #1075: `remove` read only tracked edits, and a file
        # nobody ran `git add` on is lost with the worktree just the same.
        path = self.worktree("merged", "merged", commit=True)
        (path / "notes.txt").write_text("never added\n")
        self.gh("merged\tMERGED\t7\n")
        rows, _ = self.run_audit()
        self.assertEqual(rows["merged"][0], "keep:untracked")
        self.assertEqual(rows["merged"][4], "1")

    def test_an_ignored_file_that_is_not_build_output_outranks_a_merged_pull_request(self):
        # Review of #1075: `git status` does not list ignored files, and a
        # local config or a results directory is in no commit either.
        (self.repo / ".gitignore").write_text(
            "/mecha.toml\ntarget/\ntarget-musl/\n.cargo-musl/\n.venv/\n__pycache__/\nresults/\n")
        git(self.repo, "add", ".gitignore")
        git(self.repo, "commit", "-qm", "ignore")
        git(self.repo, "update-ref", "refs/remotes/origin/main", "HEAD")
        self.gh("built\tMERGED\t7\nlocal\tMERGED\t8\noutputs\tMERGED\t9\n")

        built = self.worktree("built", "built", commit=True)
        (built / "target").mkdir()
        (built / "target" / "big").write_text("rebuilt by cargo\n")
        for name in ("target-musl", ".cargo-musl", ".venv"):
            (built / name).mkdir()
            (built / name / "big").write_text("rebuilt\n")
        (built / "scripts").mkdir()
        (built / "scripts" / "__pycache__").mkdir()
        (built / "scripts" / "__pycache__" / "x.pyc").write_text("x")
        local = self.worktree("local", "local", commit=True)
        (local / "mecha.toml").write_text("[agent]\n")
        (local / "target").mkdir()
        (local / "target" / "big").write_text("rebuilt by cargo\n")
        results = self.worktree("outputs", "outputs", commit=True)
        (results / "results").mkdir()
        (results / "results" / "run.json").write_text("{}\n")

        rows, _ = self.run_audit()
        self.assertEqual(rows["built"][0], "remove")
        self.assertEqual(rows["built"][5], "0")
        self.assertEqual(rows["local"][0], "keep:ignored")
        self.assertEqual(rows["local"][5], "1")
        self.assertEqual(rows["outputs"][0], "keep:ignored")

    def test_a_worktree_git_cannot_read_is_never_removable(self):
        # Review of #1075: a `git status` that failed counted as zero edits.
        path = self.worktree("merged", "merged", commit=True)
        (path / "notes.txt").write_text("never added\n")
        gitdir = subprocess.run(
            ["git", "rev-parse", "--absolute-git-dir"], cwd=path,
            capture_output=True, text=True, check=True).stdout.strip()
        Path(gitdir, "index").write_bytes(b"not an index")
        self.gh("merged\tMERGED\t7\n")
        rows, _ = self.run_audit()
        self.assertEqual(rows["merged"][0], "keep:unknown")
        self.assertEqual(rows["merged"][3], "?")

    def test_a_directory_git_cannot_look_inside_is_never_removable(self):
        if os.geteuid() == 0:
            self.skipTest("root reads every directory")
        path = self.worktree("merged", "merged", commit=True)
        closed = path / "closed"
        closed.mkdir()
        (closed / "notes.txt").write_text("never added\n")
        self.gh("merged\tMERGED\t7\n")
        closed.chmod(0)
        try:
            rows, _ = self.run_audit()
        finally:
            closed.chmod(0o700)  # or the temporary directory cannot be removed
        self.assertEqual(rows["merged"][0], "keep:unknown")

    def test_a_merge_in_flight_is_kept(self):
        path = self.worktree("merging", "merging", commit=True)
        gitdir = subprocess.run(
            ["git", "rev-parse", "--absolute-git-dir"], cwd=path,
            capture_output=True, text=True, check=True).stdout.strip()
        Path(gitdir, "MERGE_HEAD").write_text("0" * 40 + "\n")
        self.gh("merging\tMERGED\t7\n")
        rows, _ = self.run_audit()
        self.assertEqual(rows["merging"][0], "keep:mid-merge")

    def test_a_gh_that_fails_is_said_and_nothing_is_called_removable(self):
        self.worktree("ahead", "ahead", commit=True)
        self.gh("ahead\tMERGED\t7\n", code=1)
        rows, err = self.run_audit()
        self.assertIn("gh pr list failed", err)
        self.assertEqual(rows["ahead"][0], "stale")
        self.assertEqual(rows["ahead"][7], "?")

    def test_the_newest_pull_request_for_a_branch_wins(self):
        self.worktree("reused", "reused", commit=True)
        # gh lists newest first: the branch name was used again after #3.
        self.gh("reused\tOPEN\t12\nreused\tMERGED\t3\n")
        rows, _ = self.run_audit()
        self.assertEqual(rows["reused"][0], "keep:open-pr")


if __name__ == "__main__":
    unittest.main()
