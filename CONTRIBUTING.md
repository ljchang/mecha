# Contributing to mecha

Thanks for your interest. This document covers what you need to build the
project, what the review will look for, and the handful of invariants that are
easy to break by accident.

If you are an AI coding agent working in this repository, read
[`CLAUDE.md`](CLAUDE.md) first — the cross-cutting invariants — and then the
relevant section of [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), which
records *why* each subsystem is shaped the way it is: what you need in order
to change one safely.

## Build and test

```bash
cargo build --release          # ./target/release/mecha
cargo test --workspace         # unit + integration tests
cargo clippy --all-targets --all-features
cargo fmt --all
```

`MECHA_LOG=debug` turns on internal tracing, which goes to stderr.

`mecha tools` runs with no provider configured, which makes it the cheapest
end-to-end check that the binary starts and the tool registry builds.

CI runs the quick checks (format, clippy, the web tests, a smoke run) on every
push to a pull request. The test suite itself, on Linux and macOS, runs once
a maintainer labels the pull request `ready`, and the `full suite` check is
red until those jobs have run and passed; pushes to `main` always run
everything. On a pull request from a fork the maintainer also re-runs CI by
hand after labelling. The full run uses
the same commands, plus a job that installs `bubblewrap` and sets
`MECHA_TEST_REQUIRE_BACKENDS=1`. That variable turns every "backend missing, so
skip" into a failure, because in CI a silently skipped test reads exactly like
a passing one.

## The documentation site

The site lives in `website/` and is a Docusaurus project.

```bash
cd website
npm ci
npm start        # local preview at http://localhost:3000/
npm run build    # what CI builds; fails on broken links
```

`CHANGELOG.md` at the repository root is the single source of truth for release
history. `website/docs/changelog.md` is generated from it before every build and
is gitignored — edit the root file.

## Which document to write in

[`docs/README.md`](docs/README.md) maps every document to its job and gives a
decision rule for where a given piece of writing belongs. It is worth two
minutes before you add to any of them.

Two conventions carry most of the weight. `docs/HANDOFF.md` is bounded by
scope rather than by length — it holds current state and open work only, and
every item in it has been verified unbuilt against source. Completed work
moves to `docs/HISTORY.md` rather than being struck through, which is how that
file stayed readable after growing to 1,965 lines once already: what made it
unreadable was finished work nobody removed, not the line count.

The `handoff` skill (`.claude/skills/handoff/`) is the procedure for that move.
Run it at the end of a session that changed behaviour.

## Invariants

These are enforced structurally rather than by convention, and a change that
erodes one is the most expensive kind of defect this project can ship. Each cost
something to learn; `CLAUDE.md` and `docs/ARCHITECTURE.md` record the
incident behind most of them.

**Every model-supplied path goes through `ToolCtx::resolve`.** It canonicalizes
and proves containment in the workspace. Never call `fs::*` on a raw path from
tool input.

**Taint belongs to the conversation, not the run.** It lives on
`agent::Conversation` next to the messages, and the session file records it so
that resuming does not launder it. A turn boundary is not a security boundary.

**Any tool that reaches the network must call `.from_outside()`.** Taint keys off
`ToolOutput::external` — what this particular result actually was — rather than
off the capability declaring what the tool *could* return.

**The dispatch order is interlock, then hook, then approver.** A hook may narrow
policy and never loosen it, and a `pre_tool` denial never reaches the human:
mechanical policy is cheaper than an interruption, and a hook cannot be talked
into clicking yes.

**Things that fail closed must keep failing closed.** `pre_tool` hooks, sandbox
preflight, outbox staging and provenance classification all deny on error,
timeout, or ambiguity. A policy layer that cannot run and quietly allows is worse
than no policy layer, because everything downstream still believes it ran.

**The loop must not know which provider is behind it, or where a tool came
from.** Both are trait objects. Matching on a provider name inside `agent.rs`
means the abstraction is leaking.

**A tool result must exist for every `tool_use` id**, or the next request is a
400 and the run is over.

**A new field on `Config` is two edits, not one.** Files parse into
`ConfigLayer`, where every field is optional so a project file can override a
single setting. A field added to `Config` alone makes its whole TOML table a
parse error that kills startup — while every unit test stays green, because
tests build the types directly. `every_field_of_config_is_reachable_from_a_file`
exists to catch this.

**Tool order in the registry is stable** (`BTreeMap`) because the tool list sits
at the front of the cached prompt prefix. Reordering it invalidates the cache
every turn.

## Testing

Three layers, and the split is deliberate:

- **Unit tests** for anything that is a function of our own code: the request
  body, the stream decoder, session round-trips, the compaction cut. Free,
  deterministic, and they never expire. Note the limit — `ScriptedProvider`
  replays what we *believe* providers do, so it is structurally blind to a
  provider violating that belief, which is where this project's expensive bugs
  came from.
- **Integration tests** (`mecha-core/tests/`) for what is deterministic but needs
  real execution: docker actually confining a command, an MCP server actually
  receiving an environment.
- **Eval cases** for what only emerges with a real model in the loop. Expensive
  and non-deterministic; use them where the other two cannot reach.

Verify a fix by making it **fail on the old behaviour**. Where the assertion is
about the environment rather than about scripted state, check that the negative
is not vacuous — the confinement tests only mean something on a machine that
does have `~/.ssh` and can reach the network.

## Delegating to Codex

The owner's preference is that implementation work goes to Codex on
`gpt-6.3-astra` at effort `high` (`CLAUDE.md`); this is how to run it on
the maintainers' machine. Measured on Codex CLI 0.177.4; 0.154.0 did not
offer the model.

- **Run `codex exec` in the background, not the `codex-delegate` relay**,
  which cannot add writable directories and stops at ten minutes:
  `-C <worktree> -s workspace-write --ignore-user-config
  -c 'model="gpt-6.3-astra"' -c 'model_reasoning_effort="high"'
  -o <file> --json`, and read the `-o` file, not the event stream.
- **`--add-dir` grants write, so name only what the build needs**: a cargo
  target outside the worktree, if the lane uses one, and nothing else. The
  shared build lock is a file under `/tmp`, which `workspace-write` already
  lets Codex write (its default; `exclude_slash_tmp` turns that off), so it
  needs no `--add-dir`. Never the mecha home, never `$HOME`, never another
  worktree, and never `$CARGO_HOME`: it holds `credentials.toml`, the
  crates.io publish token (`docs/DRIVER-DESIGN.md` refuses to bind it for
  the same reason). A throwaway worktree gets its own target dir: a shared
  one bakes the worktree's path into test binaries (`docs/HISTORY.md`, the
  poisoned-cache entry).
- **Give it one branch and do the branch moves yourself.** It keeps `.git`
  read-only even under `--add-dir`, so a checkout, merge or commit is
  refused; tell it not to try, and commit its diff after reading it.
- **The brief carries the build rules**: the memory gate, `flock -o` on the
  shared cargo lock, four jobs, offline, `-p <crate>`. `AGENTS.md`, which
  Codex reads by itself, says the same.
- **Its sandbox bounds writes, not reads, and has no network.** Nothing
  stops it reading `~/.mecha` and sending what it read to its vendor in the
  next request; a line in the brief is a request, not a guard, and that
  exposure is the owner's to accept. It cannot push, and `bwrap` or
  real-browser tests may not run inside it: rerun those outside before you
  push.

## Pull requests

- Branch off `main`. Keep a pull request to one concern.
- **Parallel work never shares a working tree** — including two AI sessions.
  Use a git worktree per effort (`git worktree add ../mecha-<arc> -b
  <branch>`). The rule traces to a real afternoon in the sibling repository:
  two sessions in one tree, one stashed the other's changes to verify its own
  commit, and the only copy of code already running in production sat in a
  stash.
- **Remove a worktree when its pull request merges**; a built `target/` is
  tens of gigabytes and the disk has filled from them.
  `scripts/worktree-audit.sh` lists every worktree with its size, its pull
  request and whether it holds uncommitted work. It deletes nothing, and its
  `remove` is advice: another session may still be working there.
- Run `cargo fmt --all`, `cargo clippy --all-targets`, and `cargo test
  --workspace` before pushing. CI treats warnings as errors.
- **Enable the hooks once per clone: `git config core.hooksPath .githooks`.**
  `core.hooksPath` is local config and does not survive a clone, so this is
  opt-in per checkout. The pre-commit hook refuses a commit that CI's rustfmt
  job would reject; `--no-verify` skips it for a WIP commit on a branch. The
  same hooks refuse persona chat or voice call text, and persona data such as
  the names of the people in a persona's life (`scripts/check-private.py`,
  on a machine that holds the conversations; an ordinary word that is also
  someone's name is allowed in `~/.mecha/check-private.allow`, never by
  `--no-verify`): pre-commit over the staged diff,
  commit-msg over the message, and pre-push over everything being pushed, so a
  `--no-verify` commit is still checked before it leaves. Text merged in from
  main is never this change's: a merge is read only where it is new against
  every parent, and a push skips commits already on the remote's main, so
  merging main into a branch no longer needs a squashed replacement (a
  cherry-pick from main is not a merge, and is still read). On the machine
  that holds
  the conversations, export `CHECK_PRIVATE_REQUIRE=1` so a missing or moved
  store refuses rather than passing; everywhere else the check passes and says
  why. It
  exists because the line above was already the rule and did not hold — the
  tree drifted 105 sites across 20 files between 0.1.3 and 0.1.4, and four
  commits landed red, because a failing job nobody is watching is not a gate.
  Note what the fix is *not*: v0.1.3 is fmt-clean under the same rustfmt that
  found those 105 sites, so that drift was never the toolchain's.
- **The toolchain is pinned: `rust-toolchain.toml` names one exact version**,
  and a cargo in this tree uses it, as does every CI job (`rustup toolchain
  install`, no arguments) and the review agent. It was not, until a lint added
  upstream (`clippy::chunks_exact_to_as_chunks`) reached CI's floating
  `stable` two versions ahead of the machine the code was written on, and
  arrived on #551 as a red check nobody had seen locally — that time the
  drift *was* the toolchain's. The MSRV arm still tests the oldest promised
  Rust: it names that version in `RUSTUP_TOOLCHAIN`, which wins over the
  file, so the matrix does not collapse into testing one version twice.
  Moving the pin is a pull request of its own that runs fmt and clippy on the
  new version first; `mecha-core/tests/toolchain_pin.rs` fails if a workflow
  floats again or the MSRV arm leaves `rust-version`.
- Every commit builds and passes tests alone — history is bisectable and
  stays that way.
- Explain *why* in the description. The code shows what changed; the reasoning
  is the part reviewers cannot reconstruct.
- If you changed behaviour a user would notice, add an entry to the
  `## [Unreleased]` section of `CHANGELOG.md`.
- Claude reviews pull requests automatically. Its comments are advisory — a
  maintainer merges.
- Merge by rebase or fast-forward — linear history, no merge commits. Squash
  only when a branch's intermediate commits are not worth keeping.

Commit messages should say what changed and why in the subject line. The history
here favours a declarative sentence over a conventional-commits prefix.

## Versioning

The project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
While the major version is `0`, the minor version carries breaking changes.

`mecha-core` is a library, so its public API is part of the contract. Changing a
trait that an external implementor could depend on — `Provider`, `Tool`,
`Approver` — is a breaking change even when nothing inside this repository
notices.

### The minimum supported Rust version

`rust-version` in the workspace manifest is the oldest Rust that builds the
tree, and CI pins an arm to exactly that number so breaking it is a failure
rather than a discovery. Keep the two in step; they are one promise written
twice. It is not the toolchain the tree is developed and checked with — that
is `rust-toolchain.toml`'s, moved freely to current stable — and raising one
never raises the other.

**It moves when a dependency we want needs it to, and not otherwise.** Never
to use a new language or standard-library feature ourselves — that trades
somebody's ability to install mecha for a convenience, which is the wrong way
round. Raise it in the same pull request as the dependency that forced it,
and name that dependency in the message, so the number always has a reason
attached to it.

Two things follow from that rule, and they are why it is written down. Raise
it to the **minimum** the dependency needs, not to current stable: the
difference is headroom for anyone on a toolchain their distribution chose.
And expect the rule to get harder to apply over time rather than easier —
today the libraries here have no reverse dependencies on crates.io, so the
number costs nobody anything; the first crate that depends on `mecha-core` is
the moment it starts to.

*Raised to 1.89 on 2026-08-10 for `rustyline` 18, which uses `file_lock`.*
*Raised to 1.96 on 2026-10-31 for `monty-pool` 1.4 (code mode's interpreter,
on by default from then): every monty crate declares `rust-version` 1.96.*
*Raised to 1.98 on 2026-12-06 for `monty-pool` 1.7, whose crates declare 1.98.*

## Releases

A release is a **tag on main**, nothing else:

1. Move the `## [Unreleased]` entries in `CHANGELOG.md` under a new
   `## [X.Y.Z] - date` heading, **and update the link definitions at the
   bottom of the file** — add `[X.Y.Z]: …/releases/tag/vX.Y.Z` and repoint
   `[Unreleased]` to compare from `vX.Y.Z` (forgotten at 0.1.15 and again at
   0.1.18, which is why the workflow now refuses a tag without them) — and
   bump `version` in the workspace `Cargo.toml` (every crate inherits it).
   Every bump so far has been one commit straight on `main`, titled
   `X.Y.Z — <one line>`, with an annotated tag of the same subject.
2. Tag that commit `vX.Y.Z` and push the tag.
3. The `release` workflow first refuses, in seconds, a tag that does not
   match the workspace version or whose changelog lacks the `## [X.Y.Z]`
   section, the `[X.Y.Z]:` link definition, or an `[Unreleased]` comparing
   from `vX.Y.Z`; then re-runs the full test suite and clippy (a tag can be
   pushed from anywhere; "it was green when I looked" is not a gate); then
   packages every crate and builds each from its tarball, so a file a crate
   reaches outside its own directory fails before anything uploads; then
   publishes the crates to crates.io in dependency order: `mecha-netguard` →
   `mecha-core` → `mecha-mail` → `mecha-slack` → `mecha-cli`, and creates the GitHub
   release from the changelog section. A refused tag is recovered by
   fixing `main`, deleting the tag and pushing it again.

**A new workspace member that anything published depends on belongs in that
list in the same change that introduces it, not in a follow-up.** `mecha-slack`
was missing from it for one release cycle: cargo refuses to publish a crate
whose non-dev dependencies are not on the registry, so `mecha-cli` would have
failed *after* `mecha-core` and `mecha-mail` had already uploaded — and a
half-published version can be yanked but never unpublished.

The same workflow shape lives in the
[`mecha-factory`](https://github.com/ljchang/mecha-factory) repository, which
adds the production-box binary and deploy; its `CONTRIBUTING.md` is the
canonical description of the shared workflow.

Publishing uses crates.io **Trusted Publishing** (GitHub OIDC), so no
long-lived registry token exists anywhere. One-time setup per crate: the
first version is published by hand by an owner (`cargo login && cargo publish
-p <crate>` in dependency order — Trusted Publishing can only be configured
on a crate that already exists), then crates.io → Settings → Trusted
Publishing adds this repository and `release.yml`. A published version is
forever: yankable, never deletable or reusable.

## Security

Do not open a public issue for a vulnerability. See [`SECURITY.md`](SECURITY.md).

## License

By contributing, you agree that your contributions are licensed under the MIT
License, the same terms that cover the project.
