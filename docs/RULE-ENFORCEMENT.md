# Which rule is held by what

`CLAUDE.md` states rules. This says, for each one a machine could check, what
checks it today — a type, a test, a CI step, a hook — or that nothing does.
A rule with nothing behind it is kept only by whoever read the prose that
day, and the incidents in `HISTORY.md` are mostly days somebody had not.

**How to use it.** When a correction repeats, do not add a sentence: find the
rule's row, and move it up the ladder as far as it will go.

1. **Structure** — one owner, one way, so the wrong thing cannot be written
   (`Decision`'s variants; `Registry`'s `BTreeMap`).
2. **A type, or a test over the source** whose failure names what to use
   instead (`every_field_of_config_is_reachable_from_a_file`; `no_edge.rs`).
3. **A test of the behaviour** that fails on the old behaviour.
4. **Prose**, last, and only for a judgment call.

A new cross-cutting rule in `CLAUDE.md` gets a row here in the same change.
A row is dropped when its mistake can no longer be made.

**What this was checked against.** Read, not run, at commit `06e9952c1`
(2026-12-14): the tests named exist under those names; that each fails on a
violation was not re-measured. Symbols are cited rather than lines. Three
facts sit under every row:

- **There is no lint configuration** — no `clippy.toml`, no
  `disallowed-methods`, no workspace `[lints]`. CI's one lint lever is
  `-D warnings`. Every "a lint could" below starts from nothing.
- **The git hooks are opt-in per clone** (`git config core.hooksPath
  .githooks`). A clone that skipped the line is unguarded and nothing says so.
- **The test jobs run when a pull request is labelled `ready`**, and on
  every push to `main`.

The idea of the table, and the ladder, are from the `correct` skill in pstack
(<https://github.com/cursor/plugins/tree/main/pstack>, MIT).

## Held

| Rule | Held by |
|---|---|
| Taint is the conversation's, and survives a turn boundary | The type: it lives on `agent::Conversation` beside the messages, so a run has none of its own. `agent.rs`: `taint_survives_a_turn_boundary`; `session.rs`: `taint_records_merge_so_a_later_clean_one_cannot_disarm_the_interlock` |
| Provenance gates learning | `appraisal_store.rs`: `a_tainted_sessions_reflection_stays_tainted`; `Origin` classifies unknown as untrusted |
| A staging failure refuses the call | `agent.rs`: `a_failed_staging_fails_closed`, beside `a_routed_call_is_staged_not_executed` |
| `mecha-vault` has no edge to the agent's crates, either way | `mecha-vault/tests/no_edge.rs` |
| The tool registry's order is stable | The type: `tool::Registry` keeps a private `BTreeMap` and iterates its values |
| The refusal prefix comes from the variant | The type `tool::Decision` (an approver returns a variant, never text), and `agent.rs`: `the_gate_refuses_as_dispatch_does` |
| The Anthropic provider never sends the sampling knobs | `provider/anthropic.rs`: `the_sampling_knobs_are_never_sent_whatever_the_request_asks_for`, `a_configured_temperature_is_refused_at_construction` |
| `setup` refuses a workspace containing the mecha home | `work.rs`: `a_workspace_containing_the_mecha_home_is_refused`; end to end in `mecha-cli/tests/first_run.rs` |
| `pre_tool` hooks fail closed | `hooks.rs`: `a_hook_that_hangs_fails_closed_at_its_timeout`, `an_undefined_exit_code_fails_closed`; `HookVerdict` has no third answer |
| An MCP server's environment is an allowlist | `mcp.rs`: `the_child_environment_is_an_allowlist_not_an_inheritance`; measured from inside the server in `tests/mcp_server.rs` |
| The compaction cut lands on an assistant message | `compact.rs`: `the_cut_lands_on_an_assistant_turn_and_at_or_after_the_target`, `a_cut_never_orphans_a_tool_result` |
| `mecha eval` forces off every lever | `commands/eval.rs`: `the_record_names_exactly_what_eval_forced` against `Lever::ALL`; `harness.rs`: `all_names_every_variant_serde_knows`; `setup::switch_off` is an exhaustive match |
| Rust is pinned and CI installs the pin | `mecha-core/tests/toolchain_pin.rs` |
| A test session is out of every corpus readout | `runlog.rs`: `a_test_session_is_out_of_every_corpus_readout_unless_asked_for_by_name` — for readers that go through `Corpus::scan` |
| The `full suite` check is red until every slow job has run | `mecha-core/tests/ci_gate.rs`: `the_full_suite_check_waits_on_every_job_the_label_gates` |
| Skills come only from the mecha home | `config.rs`: `a_project_layer_can_narrow_the_skill_set_but_never_widen_it`. Triggers have no config table at all, and `ConfigLayer` denies unknown fields |

## Held in part

| Rule | Held by | Not held |
|---|---|---|
| A new `Config` field is reachable from a file | `config.rs`: `every_field_of_config_is_reachable_from_a_file` for `Config` against `ConfigLayer`; `every_field_a_layer_can_read_is_a_field_a_layer_applies` for top-level sections; `every_field_a_nested_layer_can_read_is_a_field_apply_reads` for every other `*Layer` | The nested walk covers `Option` fields only, and matches by name, so two same-named fields on different layers vouch for each other (its comment says none collides today). And an `Option` field on `Config` defaulting to `None` is covered only once added to the first test's hand-kept `present` list |
| The interlock refuses a `Chosen` send once private and untrusted are both present | `agent.rs`: `the_interlock_refuses_a_chosen_send_after_the_brief_as_after_a_private_read` for the refusal itself; `a_blind_send_survives_the_armed_interlock` and `an_unrouted_send_still_hits_the_interlock` for the two ways round it | `Blind` is earned by a schema with no destination, and that is asserted by hand, a test per tool: `search.rs` has `the_search_tool_declares_both_trifecta_legs_it_touches` for `web_search` and `web_open_is_blind_because_its_schema_has_no_destination` for `web_open`. A third tool declaring `Blind` is covered by neither until its author writes one |
| A tool that reaches the network calls `.from_outside()` | A test per tool: `web_search`, `http_fetch`, MCP, the HUD's sources, the persona memory tools | No sweep: a new tool that forgets is silently clean, since taint keys off `external`. A table test over every tool whose `Capabilities` declare `untrusted_input` would hold them all |
| An unknown variant read from an append-only store degrades | Site by site, each with its own test (`#[serde(other)]`, the `lenient_*` deserializers in `session.rs`) | Nothing finds a new enum field on a stored record that has neither |
| Every modal sizes its list through `tui::list_height` | A tiny-terminal draw test per existing modal | A new modal is covered only if its author writes one. A test over `tui/*.rs` refusing `.clamp(` near `saturating_sub(4)` would hold them all |
| No persona text or data in the repository | `scripts/check-private.py` from `.githooks/` at commit, message and push | The comparison against the owner's conversations runs only on a clone that enabled the hooks; CI cannot see that store. What CI does hold, and no clone can skip: the `no-logs` job refuses tracked logs, recordings and `results/`, and runs the guard's own test on a made-up store. `mecha doctor` could say when `core.hooksPath` is unset |
| `timezone` is an IANA name, never an offset | `Config::validate` refuses what `chrono_tz` cannot parse | `Etc/GMT+5` and the legacy fixed-offset names are IANA names and offsets both, and `validate` asks only whether the name parses, so they are accepted |
| A refusal is read from the stop reason before the content | Decoding is tested in `provider/anthropic.rs` | Each caller checks `StopReason::Refusal` for itself; a new caller can skip it. An accessor that returns `Err` on a refusal would make skipping it impossible |
| A sandbox that fails preflight stops the run | `tests/sandbox_backends.rs`: `a_backend_that_cannot_run_fails_preflight_rather_than_degrading_to_unconfined` | The line in `setup.rs` that turns the failed preflight into a refused start has no test of its own |
| A new feature is registered everywhere | `feature.rs`: `every_variant_is_in_all`, the exhaustive matches, the web app's id test | `PANE_FEATURE`, and the owner-guard route list — `ARCHITECTURE.md` §Features says so itself |
| Skips become failures in CI | `MECHA_TEST_REQUIRE_BACKENDS=1` on the `voice`, `backends` and `seatbelt` jobs | Several test targets read the variable and never run under it in CI; nothing compares the list of readers with the jobs' arguments |

## Prose only

| Rule | Cheapest thing that would hold it |
|---|---|
| Every model-supplied path goes through `ToolCtx::resolve` | `resolve` returns a plain `PathBuf`, so nothing tells a jailed path from a raw one. A `Jailed` newtype only `resolve` can build, required by the file helpers. This is the path jail; it is the row most worth moving |
| `agent.rs` never matches on a provider name | `Provider::id()` is reachable, so a match compiles. None exists today. A test over the source of `agent.rs` refusing the provider names, comments stripped first: every mention there today is prose |
| `mecha-slack` has no `mecha-core` dependency | Cargo would accept the edge. One more case in `no_edge.rs`, whose manifest parser already reads this crate |
| `mecha-netguard` has no dependency at all | The same parser, asserting the table is empty |

## Not in the table

Rules that are judgment — verify a peer's claim, grade the artifact, the
reviewable object is the thing itself — stay prose, and belong in
`CLAUDE.md` for that reason. The rules about how sessions work together and
about running the review loop are procedure, held by nothing but the
session; the one part of that loop a test does hold has its row above.
