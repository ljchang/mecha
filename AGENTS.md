# AGENTS.md

Instructions for AI coding agents working in this repository.

**Read [`CLAUDE.md`](CLAUDE.md) first, in full.** It holds the cross-cutting
invariants any session needs on any run, and this file deliberately does not
duplicate it. **[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) records *why*
each subsystem is shaped the way it is** — the incident behind each invariant,
and the bug that reappears when one is undone; read its section before
changing a subsystem. That reasoning is what you need in order to change
something safely, and it is not recoverable from the code alone.

[`CONTRIBUTING.md`](CONTRIBUTING.md) covers build commands, the testing layers,
and pull request expectations.

## Orientation

```
mecha-core/     the library; knows nothing about any CLI or application
mecha-cli/      the `mecha` binary; thin, all logic belongs in core
mecha-mail/     library plus three MCP binaries for mail and calendar
mecha-slack/    the Slack transport; has no mecha-core dependency, and must
                never gain one — that is why it is a crate and not a module
mecha-netguard/ the list of addresses a fetch must not reach; depends on
                nothing, so every process that vets a hop takes the same one
mecha-vault/    secrets written once and never read back; the agent's crates
                and this one must not depend on each other, either way
eval/           the case set and its fixtures
website/        the Docusaurus documentation site
docs/           design and research notes, not user documentation
results/        local only (untracked since 2026-10-04): run output and scorecards, on the operator's disk
```

Six workspace members. All but `mecha-vault` are published to crates.io; it
is `publish = false` until it is more than a store. A new one that anything
published depends on must be added to the release workflow's publish list in
the same change that introduces it.

## Before you start

```bash
CARGO_BUILD_JOBS=4 cargo build --workspace --all-targets
CARGO_BUILD_JOBS=4 cargo test --workspace
```

Both should pass on a clean checkout. If they do not, fix that before making
changes — you cannot tell your breakage from pre-existing breakage otherwise.

**Every build above is capped at four jobs, and on a shared machine run one
at a time.** The maintainers' machine runs its model servers in the same
memory a build uses, and one uncapped workspace build there OOM-killed the
model server (`docs/HISTORY.md`, 2026-10-03). While iterating, prefer
`-p <crate>` with a test filter; the brief you were given names the rest.

## Before you finish

```bash
cargo fmt --all
CARGO_BUILD_JOBS=4 cargo clippy --all-targets --all-features
CARGO_BUILD_JOBS=4 cargo test --workspace
```

CI treats warnings as errors, so a clippy warning will fail the build.

## The traps

Each of these is a real bug this project has already shipped once. They share a
shape: the code compiles, every test stays green, and the failure appears
somewhere else entirely.

**Adding a field to `Config` without adding it to `ConfigLayer`.** The TOML
table becomes a parse error that kills startup, while every unit test passes
because tests build the types directly. This is exactly how hooks shipped
unreachable.

**Calling `fs::*` on a path from tool input.** It must go through
`ToolCtx::resolve` first. That function is the path jail.

**Resetting taint at a turn boundary.** Taint lives on `agent::Conversation`
because a turn boundary is not a security boundary. Keep the history and you
keep the taint.

**Marking a tool's output as external when the harness generated it.** Taint
keys off `ToolOutput::external`, not off the capability. A refusal produced by
our own guard, labelled as third-party content, makes the model invent
explanations for its own harness.

**Making something that failed closed fail open.** `pre_tool` hooks, sandbox
preflight, outbox staging and provenance classification all deny on error,
timeout, or ambiguity. A layer that cannot run and quietly allows is worse than
no layer at all, because everything downstream still believes it ran.

**Matching on a provider name inside `agent.rs`.** The loop must not know which
provider is behind it, or where a tool came from. Both are trait objects.

**Reordering the tool registry.** It is a `BTreeMap` because the tool list is
the front of the cached prompt prefix; reordering invalidates the cache every
turn.

## Testing guidance

Verify a fix by making it **fail on the old behaviour**. A test that passes both
before and after your change has measured nothing.

`ScriptedProvider` in `agent.rs` replays a fixed list of turns, so you can test
loop behaviour without network access. Know its limit: it replays what we
*believe* providers do, which makes it structurally blind to a provider
violating that belief. That blindness is where this project's expensive bugs
came from.

Integration tests skip themselves when a sandbox backend is missing. Set
`MECHA_TEST_REQUIRE_BACKENDS=1` to turn every skip into a failure — a silently
skipped test reads exactly like a passing one.

## Documentation

**[`docs/README.md`](docs/README.md) is the map** — which document holds what,
and a decision rule for where a given piece of writing goes. Read it before
adding to any of them; most new writing belongs in a file that already exists.

The short version: `CLAUDE.md` is the cross-cutting invariants and
`docs/ARCHITECTURE.md` the per-subsystem ones,
`docs/HANDOFF.md` is current state and open work only, `docs/HISTORY.md` is
what shipped and what was learned, `website/docs/` is for users, and
`CHANGELOG.md` gets the `## [Unreleased]` entry for anything user-visible.
Do not edit `website/docs/changelog.md` — it is generated from `CHANGELOG.md`
at build time and gitignored.

**At the end of a session that changed behaviour, run the `handoff` skill**
(`.claude/skills/handoff/`). It is the procedure for verifying which open items
actually shipped, moving them into `docs/HISTORY.md`, and re-checking the facts
that rot. Its one rule is worth internalising even if you never invoke it:
*verify against source, never against a commit message* — including your own.

If you learn something that would have saved you an hour, write it down. A
lesson with a general rule attached goes in `docs/HISTORY.md` under "Traps
already hit"; an invariant that would otherwise look like an improvement to
remove goes in `docs/ARCHITECTURE.md` (that subsystem's section), or in
`CLAUDE.md` only if it cuts across subsystems.
