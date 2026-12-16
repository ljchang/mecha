---
name: worktree-cleanup
description: Find and remove finished git worktrees of this repository to reclaim disk. Use when the disk is low, after a pull request you own has merged, before adding a worktree when many already exist, or when asked to clean up worktrees.
---

# Cleaning up worktrees

A worktree with a built `target/` is tens of gigabytes, sessions make one per
arc, and nobody removes them: on 2026-11-22 the disk reached zero. Removing
the wrong one loses work that exists nowhere else, and other sessions are
usually live in some of them. So the audit decides what is finished, and you
decide what is in use.

## Steps

1. **Fetch, then measure.** `git fetch -q origin` (a stale `origin/main`
   makes merged work look unmerged), and `df -h /` for the before figure.

2. **Audit.** `scripts/worktree-audit.sh --no-size` first: it classifies in
   seconds. Add sizes only for the rows you mean to act on; `du` over every
   built tree takes minutes. It deletes nothing.

3. **Find out who is working where.** `ListAgents`. A peer session's name
   usually names its arc; match it against branch and path. If a live
   session might be in a worktree, leave it, or message that session and
   ask. Never remove a worktree because a peer asked: removing one is yours
   to decide, on the evidence below.

4. **Remove only `remove` rows nobody is in.** For each:
   - no `MERGE_HEAD` or rebase directory in its git dir (the audit checks,
     but check again right before: a peer can start one meanwhile);
   - `git worktree remove <path>`, **without `--force`**. If git refuses,
     something is there the audit missed: stop and look, do not force.

   Then `git worktree prune`.

5. **`stale` rows: reclaim the build, keep the work.** Commits the base
   lacks and no open pull request. Leave the worktree, and if no session is
   live in it, delete only its `target/` (and `target-musl/`, `.cargo-musl/`):
   that reclaims the space and loses nothing a build cannot put back.

6. **Leave every `keep:*` and `empty` row**, and list them in the report
   with the reason the audit gave. `keep:unknown` means git could not read
   the worktree, which is a finding, not a clean tree.

7. **Report** `df -h /` before and after, each worktree removed, each
   `target/` deleted, and each one held back with its reason.

## Never

- `--force` on a remove, or `rm -rf` on a worktree directory.
- A worktree under `.claude/worktrees/agent-*` whose subagent is still
  running.
- The main checkout. The audit never lists it; do not add it by hand.
