//! What a brand-new user actually walks into.
//!
//! **Nothing is more expensive than an install that does not work**, and it
//! is the one path the rest of the suite cannot see: every unit test starts
//! from a `Config` somebody constructed, and every integration test in
//! `mecha-core` starts from a fixture. Neither runs the binary the way a
//! person runs it on the day they first hear about this — no config, no
//! credentials, no stores, nothing on disk at all.
//!
//! So these drive the **real binary** against an isolated `MECHA_HOME`, and
//! assert the first-run contract rather than any one message: that it starts,
//! that it says what it needs in a shape a script can read, that the
//! credential-free commands work with nothing configured, and that a person
//! who says "no thanks" to an integration is not asked again forever.
//!
//! Three rules these keep, each of which is why a previous version of some
//! test elsewhere was useless:
//!
//! - **Loopback only, and never a dependency.** These used to claim "no
//!   network, ever", which stopped being true the moment `setup` grew its
//!   local-server probe — and the condition that probe fires on is precisely
//!   the credential-free one these tests construct. What holds instead: the
//!   only address it can touch is `127.0.0.1:8080`, nothing leaves the
//!   machine, and no test *needs* a server, because one that did would be
//!   skipped on exactly the machines it is for.
//! - **Nothing depends on the developer's machine.** Provider credentials are
//!   removed from the child's environment, and every assertion about
//!   *status* is confined to steps whose answer comes from `MECHA_HOME` and
//!   `HOME` (both empty and ours) rather than from `PATH` (which is not) — a
//!   contributor with `mecha-mail` installed and one without must both pass.
//!   The probe makes this sharper rather than looser: whether anything is
//!   serving on :8080 is a fact about the developer's box, so the one
//!   assertion that would differ is written branch-agnostically and the two
//!   branches are pinned in `onboarding.rs`'s pure tests instead — see
//!   `the_blocking_step_offers_a_way_out_rather_than_a_viewer`.
//! - **The home is unique per test.** These write files; sharing a directory
//!   would make them order-dependent, which is the kind of flake that gets a
//!   suite ignored.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A `MECHA_HOME` nobody else is using, plus a working directory that does
/// **not** contain it — removed when the test ends.
///
/// The two are siblings on purpose. `work.rs` refuses a workspace containing
/// the mecha home, because a path jail rooted over `~/.mecha` would cover the
/// OAuth tokens, every transcript and the learning store — so a test that
/// left the child in whatever directory cargo happened to run it from would
/// pass or fail on where `TMPDIR` points, which is not a property of the code
/// under test. Naming the working directory also makes these tests run the
/// way the docs tell a person to run mecha: from a project directory.
struct Home {
    root: PathBuf,
    home: PathBuf,
    work: PathBuf,
}

impl Home {
    fn new(tag: &str) -> Home {
        let root =
            std::env::temp_dir().join(format!("mecha-first-run-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, work) = (root.join("home"), root.join("work"));
        std::fs::create_dir_all(&home).expect("creating an isolated MECHA_HOME");
        std::fs::create_dir_all(&work).expect("creating a workspace beside it");
        Home { root, home, work }
    }
    fn path(&self) -> &Path {
        &self.home
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Run the real `mecha` binary against `home`.
///
/// `CARGO_BIN_EXE_mecha` is cargo's own path to the binary this crate built,
/// so there is no question of testing a stale install — the thing under test
/// is the thing that was just compiled, which is the distinction
/// `CLAUDE.md`'s "a fresh mtime is not a fresh build" rule is about.
fn mecha(home: &Home, args: &[&str]) -> Output {
    run(home, args, false, false)
}

/// The same, with a hosted provider selected and a credential for it in the
/// environment — for the tests whose subject is what a *finished* install
/// looks like. Selected, not defaulted: since ruling F12 the default is a
/// local server on :8080, and whether one answers there is a fact about the
/// developer's machine.
fn mecha_with_key(home: &Home, args: &[&str]) -> Output {
    run(home, args, true, true)
}

/// A hosted provider selected and **no** credential for it: the install
/// whose provider step is a missing key, whatever serves on :8080.
fn mecha_hosted(home: &Home, args: &[&str]) -> Output {
    run(home, args, false, true)
}

fn run(home: &Home, args: &[&str], with_key: bool, hosted: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mecha"));
    cmd.args(args)
        .current_dir(&home.work)
        .env("MECHA_HOME", home.path())
        // The mail and docs account stores are found by the mail crate's
        // rule — `$MECHA_MAIL_DIR`, else `~/.mecha/{mail,docs}` under the
        // real home — never under `MECHA_HOME` (`onboarding::mail_store_dir`).
        // So the home is ours too, or a developer's authorised mailbox turns
        // `docs` from missing into done on their machine only.
        .env("HOME", home.path())
        // `HOME` covers only the fallback arm; an explicitly set variable
        // walks past it. doctor reads the legacy stores by these too.
        .env_remove("MECHA_MAIL_DIR")
        .env_remove("MECHA_GOOGLE_DIR")
        .env_remove("MECHA_OUTLOOK_DIR")
        .env_remove("MECHA_QUESTIONS_DIR")
        // A developer's own key would make `provider-credential` disappear
        // and the test pass for the wrong reason on their machine and fail
        // in CI. Removed rather than blanked: an empty value is a
        // *configured* empty on some code paths.
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        // Likewise a provider or model chosen in the developer's shell.
        .env_remove("MECHA_PROVIDER")
        .env_remove("MECHA_MODEL")
        // Nothing here should ever open an editor. If a code path tries,
        // `true` exits 0 having touched nothing, so the test reports the
        // wrong outcome rather than hanging a CI job forever.
        .env("VISUAL", "true")
        .env("EDITOR", "true");
    if hosted {
        cmd.env("MECHA_PROVIDER", "anthropic");
    }
    if with_key {
        // Never used to reach anything: `setup` only checks that the
        // variable the provider names resolves, and the selected provider is
        // not `local`, so nothing on this path opens a socket.
        cmd.env("ANTHROPIC_API_KEY", "not-a-real-key");
    }
    cmd.output().expect("running the mecha binary")
}

fn steps(out: &Output) -> Vec<serde_json::Value> {
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("`mecha setup --json` did not emit JSON ({e}):\n{text}"))
}

/// Fail on a sentence carrying its source literal's indentation.
///
/// **This is the fourth time that defect has landed in this branch**, and the
/// unit test added for it — `onboarding`'s
/// `no_step_detail_carries_its_source_indentation` — could not see three of
/// them, because it walks `plan()`'s step details and these are `setup`'s own
/// printed output. So the check moves to where the bytes actually reach a
/// person: applied to a captured line rather than to the whole of stdout,
/// because several blocks here are column-aligned on purpose and a blanket
/// scan would fail on those.
///
/// The cause is always the same — a `\`-continued string literal that lost
/// its backslash — and the symptom always reads as a bug to the one person
/// least able to tell it is cosmetic.
fn assert_reads_as_prose(line: &str) {
    assert!(
        !line.contains("   "),
        "this line carries indentation from its source literal: {line:?}"
    );
}

fn line_containing<'a>(text: &'a str, needle: &str) -> &'a str {
    text.lines()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no line containing {needle:?} in:\n{text}"))
}

fn step<'a>(steps: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    steps
        .iter()
        .find(|s| s["id"] == id)
        .unwrap_or_else(|| panic!("no step `{id}` in {steps:#?}"))
}

/// The whole point: a person with nothing configured runs one command and is
/// told what to do, in a shape both they and a script can read.
#[test]
fn a_fresh_install_says_what_it_needs() {
    let home = Home::new("needs");
    let out = mecha(&home, &["setup", "--json"]);
    // **The plan on stdout, and the exit code says whether anything is
    // outstanding** — doctor's contract, which `setup --json` documented and
    // did not keep until this was fixed. A fresh install has work to do, so
    // this is the non-zero case, and the payload is still there to parse.
    assert!(
        !out.status.success(),
        "a fresh install has outstanding work, so `--json` exits non-zero too"
    );
    let steps = steps(&out);

    // Every step a new install is entitled to be told about. Asserted by id
    // rather than by count, so adding one is not a test change and dropping
    // one is.
    for id in [
        "config-file",
        "local-server",
        "mail",
        "docs",
        "slack",
        "graph",
        "charter",
    ] {
        let s = step(&steps, id);
        assert!(
            s["title"].as_str().is_some_and(|t| !t.is_empty()),
            "`{id}` has no title"
        );
        assert!(
            s["detail"].as_str().is_some_and(|d| !d.is_empty()),
            "`{id}` says nothing about itself"
        );
    }

    // Ordered by what blocks what: somewhere to put settings, then something
    // that can answer, then everything those two make testable. A new user
    // wiring up mail against a provider that cannot answer is an hour spent
    // on the wrong end. Since ruling F12 the something is a local server.
    let order: Vec<&str> = steps
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .take(2)
        .collect();
    assert_eq!(
        order,
        ["config-file", "local-server"],
        "the blocking steps come first: {steps:#?}"
    );
    // Never a hosted provider's key: a fresh install does not default to one.
    assert!(
        steps.iter().all(|s| s["id"] != "provider-credential"),
        "{steps:#?}"
    );
}

/// The step that blocks every other one carries a **path forward**, not a
/// viewer.
///
/// It used to offer `mecha config show`, which displays a file and fixes
/// nothing — the one step that makes all the others untestable was the one
/// with no way out of it.
///
/// **Asserted branch-agnostically on purpose.** Which shape this takes
/// depends on whether a local server happens to be running on the
/// developer's own machine, and a test that pinned one branch would pass
/// here and fail in CI, or the reverse. Both branches are pinned exactly in
/// `onboarding.rs`'s unit tests, which own the `Facts` and so can choose.
/// What is machine-independent — and what actually matters — is that
/// whichever branch you land in leaves you with something to do.
#[test]
fn the_blocking_step_offers_a_way_out_rather_than_a_viewer() {
    let home = Home::new("blocking");

    // A fresh install: the local server is the blocking step (ruling F12).
    let s = steps(&mecha(&home, &["setup", "--json"]));
    let local = step(&s, "local-server");
    let argv = |step: &serde_json::Value| -> Vec<String> {
        step["remedy"]["argv"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
            .unwrap_or_default()
    };
    match local["status"].as_str().unwrap() {
        // Nothing answers here: the way out installs one, in setup's own verb
        // — on Linux and macOS, where `setup chat` runs.
        "missing" if cfg!(any(target_os = "linux", target_os = "macos")) => {
            assert_eq!(argv(local), ["mecha", "setup", "chat"])
        }
        "missing" => assert!(argv(local).is_empty(), "{local:#}"),
        // The developer's own server answers and the default names no model:
        // writing down what it serves is the way out. Never "done" — a table
        // naming nothing does not agree with a server (review of #627).
        "wrong" => assert_eq!(argv(local), ["mecha", "setup", "--write"]),
        // Something answers on :8080 that names no model: not agreement.
        "unknown" => assert!(argv(local).is_empty(), "{local:#}"),
        other => panic!("`local-server` is {other}: {local:#}"),
    }
    assert_ne!(local["status"], "declined");

    // A hosted provider selected without its key.
    let s = steps(&mecha_hosted(&home, &["setup", "--json"]));
    let step = step(&s, "provider-credential");
    let detail = step["detail"].as_str().unwrap();

    match step["remedy"]["argv"].as_array() {
        // A server is running here: writing it down is a real remedy, and it
        // is `setup`'s own verb rather than a viewer.
        Some(argv) => assert_eq!(
            argv.iter().map(|v| v.as_str().unwrap()).collect::<Vec<_>>(),
            ["mecha", "setup", "--write"],
            "the only runnable answer to this step is writing down what answered"
        ),
        // Nothing is running: the fix is a secret, which no command may set
        // on somebody's behalf, so the detail carries the exact variable and
        // both ways forward instead. The default's own `local` entry is not
        // a provider anybody configured, so it is never named as the way out
        // (review of #627).
        None => {
            assert!(
                detail.contains("ANTHROPIC_API_KEY"),
                "name the variable rather than describing it: {detail}"
            );
            assert!(
                detail.contains("never the key itself"),
                "say where the secret does not go: {detail}"
            );
            assert!(
                detail.contains("locally"),
                "name the other way out, which is what this project is for: {detail}"
            );
            assert!(
                !detail.contains("already have a local provider"),
                "the default's entry is not one the owner configured: {detail}"
            );
        }
    }

    // Whichever branch, it is never something you can wave away.
    assert_ne!(step["status"], "declined");
}

/// **The exit code carries the plan's verdict, and `--json` is not exempt.**
///
/// `doctor --json` prints its findings and then falls through to the shared
/// exit check; `setup --json` returned early and skipped it, so the
/// documented *"exit 1 when anything is outstanding, like doctor"* was false.
/// The cost was not a wrong answer but a silent one: every
/// `! mecha setup --json` written against the documented contract was
/// vacuous, because `set -e` does not apply to an inverted command — so the
/// assertion neither failed nor passed, it was ignored. A machine-readable
/// plan whose exit code says nothing makes every caller parse to learn what a
/// status byte could have told them.
#[test]
fn the_json_plan_carries_the_same_exit_code_as_the_human_one() {
    let home = Home::new("jsonexit");

    // Outstanding work: both spellings agree, and the payload is still there
    // to parse alongside the non-zero status.
    let plain = mecha(&home, &["setup"]);
    let json = mecha(&home, &["setup", "--json"]);
    assert!(!plain.status.success());
    assert!(
        !json.status.success(),
        "`--json` must not be the one spelling that reports success on an unfinished install"
    );
    assert!(!steps(&json).is_empty(), "and the plan is still on stdout");

    // Nothing outstanding: both exit 0. Built the same way as the
    // finished-install test — a config file is created, the optional extras
    // declined, and a credential supplied.
    assert!(mecha(&home, &["config", "init"]).status.success());
    let missing: Vec<String> = steps(&mecha_with_key(&home, &["setup", "--json"]))
        .iter()
        .filter(|s| s["status"] == "missing")
        .map(|s| s["id"].as_str().unwrap().to_string())
        .collect();
    std::fs::write(
        home.path().join("setup-declined.json"),
        serde_json::json!({ "declined": missing }).to_string(),
    )
    .unwrap();

    assert!(mecha_with_key(&home, &["setup"]).status.success());
    assert!(
        mecha_with_key(&home, &["setup", "--json"]).status.success(),
        "an answered install exits 0 in both spellings, or `--json` is useless as a check"
    );
}

/// A new install is told the config file exists, and where.
///
/// `Config::load_global` tolerating its absence is right — mecha must work
/// before anybody has written one — and is also exactly why nobody ever
/// learned about the file that every other step is fixed by editing.
#[test]
fn a_fresh_install_is_told_where_its_settings_live() {
    let home = Home::new("configfile");
    let s = steps(&mecha(&home, &["setup", "--json"]));
    assert_eq!(
        step(&s, "config-file")["remedy"]["argv"],
        serde_json::json!(["mecha", "config", "init"])
    );

    // And once it exists it is not a step any more — a checklist that keeps
    // listing what you have already done is one people stop reading.
    assert!(mecha(&home, &["config", "init"]).status.success());
    assert!(
        !steps(&mecha(&home, &["setup", "--json"]))
            .iter()
            .any(|s| s["id"] == "config-file"),
        "a file that exists is not outstanding work"
    );
}

/// **No setup path ever writes a secret**, and the config it produces holds
/// the *name* of an environment variable rather than a key.
///
/// This is the invariant that makes the no-server branch of the blocking step
/// advice rather than a command: a config file people can read, copy, share
/// and commit is only safe because there was never a key in it. Asserted
/// against a run that *has* a key in its environment, so a path that copied
/// one would have had one to copy.
#[test]
fn no_setup_path_ever_writes_a_key_into_the_config() {
    let home = Home::new("nosecret");
    let out = Command::new(env!("CARGO_BIN_EXE_mecha"))
        .args(["config", "init"])
        .current_dir(&home.work)
        .env("MECHA_HOME", home.path())
        .env("ANTHROPIC_API_KEY", "sk-secret-value-that-must-not-land")
        .output()
        .expect("running the mecha binary");
    assert!(out.status.success());

    let body = std::fs::read_to_string(home.path().join("config.toml")).unwrap();
    assert!(
        !body.contains("sk-secret-value-that-must-not-land"),
        "a key from the environment reached the config file"
    );
    assert!(
        body.contains("api_key_env"),
        "the config names the variable, which is the whole mechanism"
    );
    assert!(
        !body.contains("api_key ="),
        "there is no key-valued field, only a variable name"
    );
}

/// The gap this whole change closes: a fresh install was never told the
/// charter exists. `doctor` returns early on a file that is absent (right —
/// never having written one is not a fault), so nothing named the feature
/// to the person it is for.
#[test]
fn a_fresh_install_is_told_about_its_charter() {
    let home = Home::new("charter-offer");
    let charter = step(&steps(&mecha(&home, &["setup", "--json"])), "charter").clone();

    assert_eq!(charter["status"], "missing");
    // Named, never run: setup opens no editor for it (an editor mid-setup
    // ended setup wherever the editor left it, 2026-10-12).
    assert!(charter["remedy"].is_null(), "{charter}");
    assert!(
        charter["detail"]
            .as_str()
            .is_some_and(|d| d.contains("mecha charter edit")),
        "{charter}"
    );
    // The offer describes what a charter is; it must not read as a
    // suggested priority. A priority mecha proposed is one a model could
    // later argue from.
    let detail = charter["detail"].as_str().unwrap();
    assert!(
        detail.contains("in your own words"),
        "the offer should say whose words these are: {detail}"
    );
}

/// `mecha charter edit` creates the template and **authors no priority**.
/// This is the invariant every charter surface exists to keep, asserted here
/// against the real binary rather than against a helper.
#[test]
fn charter_edit_creates_a_template_that_holds_no_priorities() {
    let home = Home::new("charter-edit");
    let path = home.path().join("charter.toml");
    assert!(!path.exists(), "the fixture starts with no charter");

    // `$EDITOR` is `true`: it exits 0 having changed nothing, so what lands
    // on disk is exactly what mecha wrote and nothing a person typed.
    let out = mecha(&home, &["charter", "edit"]);
    assert!(
        out.status.success(),
        "`mecha charter edit` failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let body = std::fs::read_to_string(&path).expect("the template was created");
    for line in body.lines() {
        assert!(
            line.trim().is_empty() || line.trim_start().starts_with('#'),
            "mecha wrote an uncommented line into a charter: {line:?}"
        );
    }

    // And a run would get nothing from it — a template, not a starter set of
    // opinions. `mecha charter` must say so rather than failing.
    let show = mecha(&home, &["charter"]);
    assert!(
        show.status.success(),
        "`mecha charter` failed on a template-only file:\n{}",
        String::from_utf8_lossy(&show.stderr)
    );
    let json = mecha(&home, &["charter", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).expect("charter --json");
    assert_eq!(v["lines"].as_array().map(Vec::len), Some(0));
    assert_eq!(v["exists"], true, "the file is there, it just has no lines");
}

/// A charter that does not parse must fail loudly rather than degrading a
/// person to un-chartered runs silently.
#[test]
fn a_charter_that_does_not_load_exits_nonzero_and_says_why() {
    let home = Home::new("charter-broken");
    // `[[lines]]`, not `[[line]]` — the typo `deny_unknown_fields` turns
    // into a load error rather than a silently empty charter.
    std::fs::write(home.path().join("charter.toml"), "[[lines]]\nid = \"a\"\n").unwrap();

    let out = mecha(&home, &["charter"]);
    assert!(!out.status.success(), "a broken charter must not exit 0");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("did not load"),
        "say what happened: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Even failing, `--json` puts the error in the payload — a scripted
    // consumer gets the reason, not just a status code.
    let json = mecha(&home, &["charter", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).expect("charter --json");
    assert!(v["error"].as_str().is_some_and(|e| !e.is_empty()));

    // And setup reports it as a fault rather than as something absent.
    assert_eq!(
        step(&steps(&mecha(&home, &["setup", "--json"])), "charter")["status"],
        "wrong"
    );
}

/// Declining is remembered, and a declined step stops being outstanding —
/// the difference between a finished install and a permanent defect list.
#[test]
fn a_declined_step_is_remembered_and_stops_being_outstanding() {
    let home = Home::new("decline");
    let before = steps(&mecha(&home, &["setup", "--json"]));
    assert_eq!(step(&before, "slack")["status"], "missing");
    assert!(step(&before, "slack")["remedy"].is_object());

    std::fs::write(
        home.path().join("setup-declined.json"),
        r#"{"declined": ["slack"]}"#,
    )
    .unwrap();

    let after = steps(&mecha(&home, &["setup", "--json"]));
    let slack = step(&after, "slack");
    assert_eq!(slack["status"], "declined");
    assert!(
        slack["remedy"].is_null(),
        "a remedy is an offer, and this one has been answered"
    );
    assert_eq!(
        slack["detail"],
        step(&before, "slack")["detail"],
        "a decline changes whether a step is asked for, never what it says"
    );
}

/// The end-to-end shape of the feature: once every outstanding step has been
/// answered — done or declined — a scripted `mecha setup` exits **0**.
///
/// Before `Declined` existed this was unreachable for anybody who did not
/// want all four integrations, so a setup check in somebody's own CI was
/// permanently red over choices they had already made.
#[test]
fn setup_exits_zero_once_everything_outstanding_has_been_answered() {
    let home = Home::new("all-declined");
    // A config file is not something anybody declines — it is something they
    // create, and a finished install has one. Doing it here rather than
    // declining it is the point: only *optional* things are declinable, so
    // this test would otherwise be asserting that a required step can be
    // waved away.
    assert!(mecha(&home, &["config", "init"]).status.success());

    let out = mecha_with_key(&home, &["setup"]);
    assert!(
        !out.status.success(),
        "a fresh install has outstanding work and must exit non-zero"
    );

    // A credential is in the environment, so what remains outstanding is
    // exactly the optional half — which is the state this test is about.
    // Which steps those are depends on the machine (`mecha-mail` may or may
    // not be on PATH), so they are read off the run rather than hardcoded.
    let missing: Vec<String> = steps(&mecha_with_key(&home, &["setup", "--json"]))
        .iter()
        .filter(|s| s["status"] == "missing")
        .map(|s| s["id"].as_str().unwrap().to_string())
        .collect();
    assert!(!missing.is_empty(), "a fresh install has missing steps");
    assert!(
        !missing.contains(&"provider-credential".to_string()),
        "a key is in the environment, so the provider step is satisfied"
    );
    std::fs::write(
        home.path().join("setup-declined.json"),
        serde_json::json!({ "declined": missing }).to_string(),
    )
    .unwrap();

    let out = mecha_with_key(&home, &["setup"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "an install whose every open question has been answered must exit 0:\n{text}"
    );
    assert!(text.contains("Nothing outstanding"), "and say so:\n{text}");
    // The way back is printed rather than left to be discovered.
    assert!(
        text.contains("--undecline"),
        "a decision nobody can find their way back out of is one to hesitate over:\n{text}"
    );
    // The closing advice is prose, unlike the aligned command list above it.
    //
    // **Anchored on the *continued* line, not the first one.** The message is
    // one `\`-continuation, so the defect can only land on the line *after*
    // it — checking the line that ends `…the workspace is` passes whether or
    // not the backslash survives, which made this guard unable to fail on the
    // thing it was added for. Both lines are checked now, so neither end of
    // the join can rot.
    assert_reads_as_prose(line_containing(&text, "the workspace is"));
    assert_reads_as_prose(line_containing(&text, "the jail, and one rooted"));
}

/// **The step that makes everything else work cannot be declined**, not even
/// by editing the store by hand.
///
/// Found by running the flow: `declinable` was inferred from "missing", and a
/// provider with no credential is missing — so declining everything reported
/// `Nothing outstanding.` on an install that could not answer a prompt. The
/// worst possible failure for this feature, because it turns a checklist that
/// nags into a checklist that lies.
#[test]
fn a_credential_cannot_be_declined_even_by_editing_the_store() {
    let home = Home::new("undeclinable");
    std::fs::write(
        home.path().join("setup-declined.json"),
        r#"{"declined": ["provider-credential", "mail", "docs", "slack", "graph", "charter"]}"#,
    )
    .unwrap();

    let s = steps(&mecha_hosted(&home, &["setup", "--json"]));
    assert_eq!(
        step(&s, "provider-credential")["status"],
        "missing",
        "a credential is not a feature somebody can decline"
    );

    // The genuinely optional ones still honour it, so this cannot pass on a
    // decline that never worked at all.
    assert_eq!(step(&s, "slack")["status"], "declined");

    // And the install is still reported as unfinished.
    assert!(
        !mecha_hosted(&home, &["setup"]).status.success(),
        "an install that cannot answer a prompt is not a finished one"
    );
}

/// The offer text is prose, not a wrapped source literal. A run of spaces in
/// the middle of a sentence reads as a bug to the one person least able to
/// tell it is cosmetic.
#[test]
fn no_step_detail_carries_its_source_indentation() {
    let home = Home::new("prose");
    for s in steps(&mecha(&home, &["setup", "--json"])) {
        let detail = s["detail"].as_str().unwrap();
        assert!(
            !detail.contains("   "),
            "`{}` carries a run of spaces from its source literal: {detail:?}",
            s["id"]
        );
    }
}

/// `mecha features` on a fresh install is the light install: it exits 0 —
/// features being off is not a failure — and no row is `unknown` or
/// `unready`, which on an empty home could only mean a store read the wrong
/// place or a config that failed to load. Rows that depend on `PATH` (the
/// front door on a machine with `factory-publish`) may be on; the web app,
/// whose answer comes only from our empty config, is off.
#[test]
fn features_on_a_fresh_install_exits_zero_with_nothing_unknown() {
    let home = Home::new("features");
    let out = mecha(&home, &["features", "--json"]);
    assert!(
        out.status.success(),
        "exit {:?}: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let rows: serde_json::Value = serde_json::from_slice(&out.stdout).expect("--json is JSON");
    let rows = rows.as_array().expect("an array of rows");
    assert!(!rows.is_empty());
    for row in rows {
        let state = row["state"].as_str().expect("every row names its state");
        assert!(
            matches!(state, "on" | "off" | "blocked"),
            "`{}` is {state} on a fresh install: {row}",
            row["id"]
        );
    }
    let web = rows.iter().find(|r| r["id"] == "web").expect("a web row");
    assert_eq!(web["state"], "off");
    assert!(web["fix"].is_string(), "an off row says how to turn it on");
}

/// `--undecline` puts a step back, so "never" is a preference rather than a
/// door that locks behind you.
#[test]
fn undecline_puts_a_step_back() {
    let home = Home::new("undecline");
    std::fs::write(
        home.path().join("setup-declined.json"),
        r#"{"declined": ["slack", "docs"]}"#,
    )
    .unwrap();

    assert!(mecha(&home, &["setup", "--undecline", "slack"])
        .status
        .success());
    let s = steps(&mecha(&home, &["setup", "--json"]));
    assert_eq!(step(&s, "slack")["status"], "missing");
    assert_eq!(step(&s, "docs")["status"], "declined", "one at a time");

    assert!(mecha(&home, &["setup", "--undecline", "all"])
        .status
        .success());
    let s = steps(&mecha(&home, &["setup", "--json"]));
    assert_eq!(step(&s, "docs")["status"], "missing");
}

/// An `--undecline` that restored nothing says so, rather than announcing an
/// undo it never performed.
#[test]
fn undecline_of_an_unknown_id_does_not_claim_to_have_restored_it() {
    let home = Home::new("undecline-typo");
    std::fs::write(
        home.path().join("setup-declined.json"),
        r#"{"declined": ["slack"]}"#,
    )
    .unwrap();

    let out = mecha(&home, &["setup", "--undecline", "slak"]);
    assert!(out.status.success(), "a typo is not a crash");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        said.contains("was not declined"),
        "grade the message off the write, not off the argument: {said}"
    );
    assert_reads_as_prose(line_containing(&said, "was not declined"));
    // And the real decline is untouched by the failed attempt.
    assert_eq!(
        step(&steps(&mecha(&home, &["setup", "--json"])), "slack")["status"],
        "declined"
    );
}

/// `mecha charter --json edit` is refused rather than silently dropping the
/// flag.
///
/// clap accepts parent arguments before a subcommand, so this parsed, set
/// `json`, and then `execute` matched on the subcommand and never read it —
/// the same silent no-op `setup`'s own arg block argues against.
///
/// The first attempt at the fix was `#[arg(conflicts_with = "cmd")]`, which
/// matches nothing, because a subcommand is not an argument id: it kept the
/// exact behaviour it was meant to refuse while reading as handled. That is
/// why this asserts the **refusal** and not merely that the flag is declared.
#[test]
fn charter_json_and_a_subcommand_cannot_be_combined() {
    let home = Home::new("charter-json-sub");

    let out = mecha(&home, &["charter", "--json", "edit"]);
    assert!(!out.status.success(), "the pair must not be accepted");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("cannot be used with"),
        "clap should explain it: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // A refused command acts on neither half.
    assert!(
        !home.path().join("charter.toml").exists(),
        "no template was created by a command that was refused"
    );

    // And each works alone.
    assert!(mecha(&home, &["charter", "edit"]).status.success());
    let json = mecha(&home, &["charter", "--json"]);
    assert!(json.status.success());
    assert!(serde_json::from_slice::<serde_json::Value>(&json.stdout).is_ok());
}

/// **A meaningless flag pair is refused, not silently resolved.**
///
/// `--undecline` used to sit below the `--json` and `--write` returns, so
/// `mecha setup --json --undecline all` printed a plan, exited 1, and
/// undeclined nothing — the worst way for a flag to not work, since the exit
/// code even looked like the failure it was not. `--json --write` had the
/// identical shape.
///
/// Rather than pick a winner in the body, the parser refuses the pair. Each
/// verb still works alone, and nothing is left to be discovered by somebody
/// wondering why their command did nothing.
#[test]
fn a_meaningless_flag_pair_is_refused_rather_than_silently_resolved() {
    let home = Home::new("flag-conflict");
    std::fs::write(
        home.path().join("setup-declined.json"),
        r#"{"declined": ["slack"]}"#,
    )
    .unwrap();

    for pair in [
        vec!["setup", "--json", "--undecline", "all"],
        vec!["setup", "--json", "--write"],
        vec!["setup", "--write", "--undecline", "all"],
        // `--minimal` and a named feature (step 4a): each a verb of its own.
        vec!["setup", "--minimal", "--json"],
        vec!["setup", "--minimal", "--write"],
        vec!["setup", "--minimal", "--undecline", "all"],
        vec!["setup", "mail", "--minimal"],
        vec!["setup", "mail", "--write"],
        vec!["setup", "mail", "--undecline", "all"],
    ] {
        let out = mecha(&home, &pair);
        assert!(!out.status.success(), "{pair:?} must not be accepted");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("cannot be used with"),
            "clap should explain the conflict for {pair:?}"
        );
    }

    // Refusing the pair must not have acted on either half.
    assert_eq!(
        step(&steps(&mecha(&home, &["setup", "--json"])), "slack")["status"],
        "declined",
        "a refused command changes nothing"
    );

    // And alone it works.
    assert!(mecha(&home, &["setup", "--undecline", "all"])
        .status
        .success());
    assert_eq!(
        step(&steps(&mecha(&home, &["setup", "--json"])), "slack")["status"],
        "missing"
    );
}

/// An unreadable decline store is a read failure, not an empty list — and it
/// is said out loud, because a checklist that had quietly stopped honouring
/// your answers is the worse half of this feature.
#[test]
fn an_unreadable_decline_store_says_so_rather_than_forgetting_silently() {
    let home = Home::new("decline-broken");
    std::fs::write(home.path().join("setup-declined.json"), "{not json").unwrap();

    // **Both spellings**, which is the half the first version of this test
    // missed: it drove `mecha setup` only, so the warning being unreachable
    // from `--json` — the surface this change made scriptable — would have
    // passed it unchanged. With a corrupt store, `--json` reports every
    // declined step as `missing`, and nothing in the payload separates
    // *you declined nothing* from *your declines could not be read*.
    for args in [vec!["setup"], vec!["setup", "--json"]] {
        let out = mecha(&home, &args);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(
            said.contains("could not be read"),
            "{args:?}: a store that could not be read must not read as an empty one:\n{said}"
        );
    }

    // And it goes to stderr, so a script's stdout is still a parseable array.
    let out = mecha(&home, &["setup", "--json"]);
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("could not be read"),
        "the notice must not land in the JSON payload"
    );
    assert!(
        !steps(&out).is_empty(),
        "and the payload is still valid JSON"
    );
}

/// The cheapest end-to-end check there is: the binary starts and the tool
/// registry builds with **no provider configured at all**. This is the
/// command a new user is pointed at first, so it must work before anything
/// else does.
#[test]
fn tools_runs_with_nothing_configured() {
    let home = Home::new("tools");
    let out = mecha(&home, &["tools"]);
    assert!(
        out.status.success(),
        "`mecha tools` must work before any credential exists:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let json = mecha(&home, &["tools", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).expect("tools --json");
    // Named rather than "some array somewhere": an `||` over two shapes
    // passes whichever one the code drifts to, which is a test that stops
    // asserting the moment it would matter.
    let tools = v.as_array().expect("`mecha tools --json` emits an array");
    assert!(!tools.is_empty(), "the registry came back empty");
    assert!(
        tools.iter().any(|t| t["name"] == "fs_read"),
        "the builtin tools are what work without a provider: {tools:#?}"
    );
}

/// `offered_to_personas` in `--json` is `null` only where the *name* is what
/// cannot be told apart — an offered server that is unprefixed. A tool no
/// persona can ever be given (one that writes, or one that aims) is a
/// definite `false` whichever server it came from (review of #668, pass 4).
#[test]
fn a_tool_no_persona_can_be_given_is_never_offered_as_unknown() {
    let home = Home::new("tools-personas");
    std::fs::write(
        home.path().join("config.toml"),
        r#"
[tools]
enabled = ["fs_read", "fs_write", "http_fetch"]

[[mcp]]
name = "unprefixed"
command = "true"
prefix_tools = false
personas = true
"#,
    )
    .expect("writing the config");
    let json = mecha(&home, &["tools", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap_or_else(|e| {
        panic!(
            "tools --json ({e}):\n{}",
            String::from_utf8_lossy(&json.stderr)
        )
    });
    let tools = v.as_array().expect("`mecha tools --json` emits an array");
    let offered = |name: &str| {
        tools
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("`{name}` is not in the registry: {tools:#?}"))
            ["offered_to_personas"]
            .clone()
    };
    // Admissible, and the unprefixed server could have served one by that
    // name: unknown, honestly.
    assert_eq!(offered("fs_read"), serde_json::Value::Null);
    // Writes, or aims: no persona is given either, so the answer is known.
    assert_eq!(offered("fs_write"), serde_json::Value::Bool(false));
    assert_eq!(offered("http_fetch"), serde_json::Value::Bool(false));
}

/// `doctor` reads every store in one pass, and on a fresh install every one
/// of them is absent. Absent must not read as broken, or the first thing a
/// new user sees is a wall of alarm about stores nobody has created yet.
#[test]
fn doctor_is_quiet_about_stores_that_do_not_exist_yet() {
    let home = Home::new("doctor");
    let out = mecha(&home, &["doctor", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("`mecha doctor --json` did not emit JSON ({e})"));
    // `unwrap_or_default()` here would turn a shape change into a silent
    // pass, since an empty list satisfies the assertion below trivially.
    let findings = v.as_array().expect("`mecha doctor --json` emits an array");
    let broken: Vec<_> = findings
        .iter()
        .filter(|f| f["severity"] == "broken")
        .collect();
    assert!(
        broken.is_empty(),
        "a fresh install has nothing broken about it, only things absent: {broken:#?}"
    );
}

/// And the trap a new user is most likely to walk into unaided: starting
/// mecha from the directory that holds `~/.mecha`.
///
/// It must **refuse**, because a path jail rooted there covers the OAuth
/// tokens, every session transcript and the learning store. Asserted here
/// rather than only in `work.rs`'s unit test because the thing that matters
/// is that a person meets a sentence explaining it, not that a function
/// returns `Err`.
#[test]
fn a_workspace_containing_the_mecha_home_is_refused_with_a_reason() {
    let home = Home::new("jail");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mecha"));
    let out = cmd
        .args(["tools"])
        // The parent of both: it contains the mecha home, which is exactly
        // the shape `mecha chat` from `$HOME` used to have.
        .current_dir(&home.root)
        .env("MECHA_HOME", home.path())
        .env_remove("ANTHROPIC_API_KEY")
        .output()
        .expect("running the mecha binary");

    assert!(!out.status.success(), "a jail over ~/.mecha must not start");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("contains the mecha home"),
        "explain it rather than just failing: {said}"
    );
    assert!(
        said.contains("project directory"),
        "and say what to do instead: {said}"
    );
}

#[test]
fn questions_list_points_to_show_and_show_warns_before_the_clean_plan() {
    let home = Home::new("questions-plan");
    let dir = home.path().join("questions");
    std::fs::create_dir(&dir).unwrap();
    // No taint snapshot. The warning must survive an older writer too.
    std::fs::write(
        dir.join("q-lamps.json"),
        r#"{"id":"q-lamps","status":"open","kind":"plan","session_id":"crates",
        "question":"A plan with 2 steps and 1 question waits for your approval.",
        "task_id":"task-crates","options":["Approve"],"asked_at":"2026-12-24",
        "plan":{"steps":[{"by":"mecha","text":"Count\ncr\u202eates"},
                         {"by":"owner","text":"Check\u001blamps"}],
                "questions":["Which\tgas\u200bkets?"]}}"#,
    )
    .unwrap();
    let list = mecha(&home, &["questions", "list"]);
    assert!(list.status.success(), "{list:?}");
    let line = String::from_utf8(list.stdout).unwrap();
    assert!(line.contains("A plan with 2 steps and 1 question waits for your approval.  (task-crates) (see `mecha questions show lamps`)"), "{line}");
    assert!(!line.contains("Approve") && !line.contains("Count"));

    let show = mecha(&home, &["questions", "show", "lamps"]);
    assert!(show.status.success(), "{show:?}");
    assert!(String::from_utf8(show.stderr)
        .unwrap()
        .contains("⚠ third-party content was in this conversation when the question was asked."));
    let body = String::from_utf8(show.stdout).unwrap();
    assert!(body.contains("1. mecha · Count crates\n2. you · Check lamps\nmecha could not answer:\n- Which gaskets?\n\n  - Approve"), "{body}");
}

#[test]
fn dismiss_keeps_the_record_out_of_the_queue_and_refuses_an_answer() {
    use mecha_core::questions::QuestionStore;
    let home = Home::new("dismiss-question");
    let store = QuestionStore::open(home.path().join("questions")).unwrap();
    let q = store
        .park(
            "Which file?",
            vec![],
            "s",
            Some("task".into()),
            None,
            Default::default(),
            None,
        )
        .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_mecha"))
            .args(args)
            .current_dir(&home.work)
            .env("MECHA_HOME", home.path())
            .env("HOME", home.path())
            .env_remove("MECHA_QUESTIONS_DIR")
            .env_remove(mecha_core::closure::POSTURE_ENV)
            .env("MECHA_GRAPH_BIN", home.path().join("absent"))
            .output()
            .unwrap()
    };
    let depth = || {
        let rows = run(&["review", "queues", "--json"]);
        assert!(rows.status.success(), "{rows:?}");
        let rows: Vec<serde_json::Value> = serde_json::from_slice(&rows.stdout).unwrap();
        rows.into_iter()
            .find(|r| r["queue"] == "blocked questions")
            .unwrap()["depth"]
            .clone()
    };
    assert_eq!(depth(), 1);
    #[cfg(target_os = "linux")]
    {
        use mecha_core::{closure::RunPosture, shell_registry::ShellRegistry};
        let registry = ShellRegistry::open(home.path().join("runs/shells")).unwrap();
        for posture in [RunPosture::Interactive, RunPosture::Delegated] {
            let _registration = registry
                .register(std::process::id(), Some(posture), Some("test"))
                .unwrap();
            for verb in ["dismiss", "abandon"] {
                let refused = run(&["questions", verb, &q.id]);
                assert!(!refused.status.success());
                assert!(String::from_utf8_lossy(&refused.stderr).contains("Only the owner"));
                assert!(store.get(&q.id).unwrap().is_open());
            }
            let refused = run(&["questions", "answer", &q.id, "--unattended", "small"]);
            assert!(!refused.status.success());
            assert!(String::from_utf8_lossy(&refused.stderr).contains("Only the owner can answer"));
            assert!(store.get(&q.id).unwrap().is_open());
            assert!(!home.path().join("taskruns/task.running").exists());
        }
    }
    let result = run(&["questions", "dismiss", "--", QuestionStore::short(&q.id)]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(depth(), 0);
    let refused = run(&["questions", "answer", &q.id, "small"]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("dismissed"));
    assert_eq!(store.get(&q.id).unwrap().status, "dismissed");
    assert!(!home.path().join("taskruns/task.running").exists());
}

#[test]
fn refused_question_resume_keeps_the_answer_available_and_leaves_no_running_marker() {
    use mecha_core::{
        questions::QuestionStore,
        session::{Session, SessionKind, SessionMeta},
        workflow::{Workflow, WorkflowStore},
    };
    let home = Home::new("question-workflow-refusal");
    std::fs::write(
        home.path().join("config.toml"),
        r#"
default_provider = "fixture"
[providers.fixture]
kind = "openai-compatible"
base_url = "http://127.0.0.1:9"
model = "fixture"
max_retries = 0
[tools]
enabled = ["fs_read", "fs_write"]
[outbox]
tools = ["fs_write"]
"#,
    )
    .unwrap();
    let workflows = WorkflowStore::at(home.path().join("workflows"));
    let questions = QuestionStore::open(home.path().join("questions")).unwrap();
    let now = chrono::Utc::now();
    workflows
        .create(Workflow::new(
            "predecessor".into(),
            "Not finished".into(),
            home.work.clone(),
            now,
        ))
        .unwrap();
    for id in ["cancelled", "blocked-dependency"] {
        let session = Session::create(
            &home.path().join("sessions"),
            SessionMeta {
                id: Session::new_id(),
                created_at: now,
                provider: "fixture".into(),
                model: "fixture".into(),
                workspace: home.work.clone(),
                title: None,
                kind: Some(SessionKind::Test),
            },
        )
        .unwrap();
        session
            .append_messages(&[
                mecha_core::message::Message::user("Please prepare the document"),
                mecha_core::message::Message::assistant(vec![mecha_core::message::Block::text(
                    "Which format?",
                )]),
            ])
            .unwrap();
        let mut workflow = Workflow::new(id.into(), id.into(), home.work.clone(), now);
        if id == "cancelled" {
            workflow.closed_at = Some(now);
            workflow.state = "cancelled".into();
        } else {
            workflow.depends_on.push("predecessor".into());
        }
        workflows.create(workflow).unwrap();
        let q = questions
            .park(
                "Which format?",
                vec![],
                &session.meta.id,
                Some(id.into()),
                Some(home.work.clone()),
                Default::default(),
                None,
            )
            .unwrap();
        let original = std::fs::read(home.path().join(format!("questions/{}.json", q.id))).unwrap();
        let out = mecha(&home, &["questions", "answer", &q.id, "Markdown"]);
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "workflow must refuse the run");
        assert!(
            error.contains(if id == "cancelled" {
                "workflow is cancelled"
            } else {
                "dependency predecessor must be completed"
            }),
            "unexpected refusal: {error}"
        );
        assert_eq!(
            std::fs::read(home.path().join(format!("questions/{}.json", q.id))).unwrap(),
            original,
            "refusal must not consume the answer"
        );
        assert!(
            !home.path().join(format!("taskruns/{id}.running")).exists(),
            "refusal must not leave a running marker"
        );
        assert!(questions.get(&q.id).unwrap().is_open());
        questions
            .answer(&q.id, "Markdown")
            .expect("the same question remains answerable after the refusal");
    }
}

#[test]
fn reject_all_continues_past_uncertain_delivery_and_reports_partial_failure() {
    use mecha_core::outbox::{OutboxKind, OutboxStore};
    let home = Home::new("reject-all-uncertain");
    let store = OutboxStore::open(home.path().join("outbox")).unwrap();
    for body in ["first", "second", "third"] {
        store
            .stage(
                "mail_send",
                OutboxKind::Message,
                serde_json::json!({"body":body}),
                Default::default(),
                Default::default(),
            )
            .unwrap();
    }
    let items = store.items().unwrap();
    let uncertain = &items[1].id;
    store.begin_delivery(uncertain).unwrap();
    let prior = std::fs::read(store.root().join(format!("{uncertain}.json"))).unwrap();
    let out = mecha(&home, &["outbox", "reject", "--all"]);
    assert!(
        !out.status.success(),
        "partial failure must have a failing exit status"
    );
    for item in &items {
        let current = store.item_exact(&item.id).unwrap().unwrap();
        if &item.id == uncertain {
            assert!(current.delivery_uncertain());
            assert_eq!(current.status, "pending");
        } else {
            assert_eq!(
                current.status, "rejected",
                "an uncertain item must not prevent later rejections"
            );
        }
    }
    assert_eq!(
        std::fs::read(store.root().join(format!("{uncertain}.json"))).unwrap(),
        prior,
        "rejection must not erase delivery uncertainty"
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("2 rejected, 1 failed"));
    assert!(String::from_utf8_lossy(&out.stderr).contains(uncertain));
}

/// FEATURES-DESIGN.md §9 step 4: setup iterates the registry. A fresh
/// install is offered every optional feature as a declinable step — through
/// its switch, which reads off whatever is on `PATH`, so this holds on any
/// contributor's machine; `mecha setup <feature>` narrows to one, a part
/// naming its parent; a typo is refused by name; and `--minimal` declines
/// them all in one pass while writing no config at all.
#[test]
fn setup_offers_every_feature_and_minimal_declines_them_without_touching_config() {
    let home = Home::new("setup-registry");
    let features = [
        "web",
        "slack",
        "mail",
        "docs",
        "graph",
        "search",
        "documents",
        "image",
        "video",
        "personas",
        "voice",
        "frontdoor",
        "messages",
        "system",
        "browser",
        // Built in by default since #781: the newest question setup asks.
        "code",
    ];
    let plan = steps(&mecha(&home, &["setup", "--json"]));
    for id in features {
        let s = step(&plan, id);
        assert_eq!(s["status"], "missing", "{id}: {s}");
        assert_eq!(s["optional"], true, "{id}: {s}");
    }
    // Incognito is the web app's, never a question of its own (F15).
    assert!(plan.iter().all(|s| s["id"] != "incognito"), "{plan:#?}");

    let one = steps(&mecha(&home, &["setup", "ocr", "--json"]));
    assert_eq!(one.len(), 1, "{one:?}");
    assert_eq!(one[0]["id"], "documents");

    let typo = mecha(&home, &["setup", "nope"]);
    assert!(!typo.status.success());
    assert!(
        String::from_utf8_lossy(&typo.stderr).contains("`nope` is not a feature"),
        "{}",
        String::from_utf8_lossy(&typo.stderr)
    );

    let config = home.path().join("config.toml");
    let before = std::fs::read(&config).ok();
    let out = mecha(&home, &["setup", "--minimal"]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("declined"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(
        std::fs::read(&config).ok(),
        before,
        "--minimal writes no config"
    );
    let after = steps(&mecha(&home, &["setup", "--json"]));
    for id in features {
        assert_eq!(step(&after, id)["status"], "declined", "{id}");
    }

    // Naming a declined feature offers it again — where there is an offer.
    // Under `--json` nothing is offered, so it stays a recorded answer, exit
    // 0 (review of #461); a plain run shows it outstanding with its command,
    // and the decline is still on disk afterwards.
    let named = mecha(&home, &["setup", "mail", "--json"]);
    assert!(named.status.success(), "a recorded answer is not a failure");
    assert_eq!(steps(&named)[0]["status"], "declined");
    let named = mecha(&home, &["setup", "mail"]);
    let out = String::from_utf8_lossy(&named.stdout);
    assert!(out.contains("[not set up]"), "{out}");
    assert!(out.contains("→ mecha features enable mail"), "{out}");
    assert!(String::from_utf8_lossy(&named.stderr).contains("offered again"));
    assert_eq!(
        step(&steps(&mecha(&home, &["setup", "--json"])), "mail")["status"],
        "declined"
    );

    // A switch written `false`: the plan names its way back as the switch,
    // not `--undecline`, and naming it offers that command.
    std::fs::write(&config, "[features]\nslack = false\n").unwrap();
    let plan = steps(&mecha(&home, &["setup", "--json"]));
    assert_eq!(
        step(&plan, "slack")["undo"],
        serde_json::json!(["mecha", "features", "enable", "slack"])
    );
    let out = mecha(&home, &["setup", "slack"]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("→ mecha features enable slack"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// The closing note names each kind of "no" with its own way back, as its
/// own group set apart from `Next:`. The defect was a **switch-only** decline
/// printing `mecha features enable <id>` flush against `mecha doctor`, so
/// that is the state staged: every feature switched off in `[features]`, a
/// charter written rather than declined, a credential so nothing blocks — and
/// no decline file at all, so the `--undecline` line (whose own leading
/// newline hid the defect in the first version of this test) never prints
/// (review of #464).
#[test]
fn the_closing_note_names_each_way_back() {
    let home = Home::new("closing-undo");
    let switches: String = [
        "web",
        "slack",
        "mail",
        "mail_rules",
        "docs",
        "invoices",
        "graph",
        "search",
        "documents",
        "image",
        "video",
        "personas",
        "voice",
        "frontdoor",
        // Once a `false` here read as unanswered and stayed outstanding.
        "messages",
        "system",
        "browser",
        // Built in by default since code mode's interpreter shipped, so a
        // no is an answer it needs too.
        "code",
        // A step in a build with the store; a no is its answer there, and a
        // build without it has no step to answer.
        "memory",
        "corrections",
        "recall",
        "followups",
        "github",
        "image_learning",
    ]
    .iter()
    .map(|id| format!("{id} = false\n"))
    .collect();
    std::fs::write(
        home.path().join("config.toml"),
        format!("[features]\n{switches}"),
    )
    .unwrap();
    std::fs::write(
        home.path().join("charter.toml"),
        "[[line]]\nid = \"first\"\ntext = \"tell the truth early\"\n",
    )
    .unwrap();
    let out = mecha_with_key(&home, &["setup"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "nothing outstanding:\n{text}");
    assert!(!home.path().join("setup-declined.json").exists());
    assert!(
        !text.contains("--undecline"),
        "no answer given in setup:\n{text}"
    );
    let lines: Vec<&str> = text.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.contains("mecha features enable <id>"))
        .unwrap_or_else(|| panic!("the switch's way back is named:\n{text}"));
    assert!(
        lines[at - 1].trim().is_empty(),
        "set apart from `Next:`, not a fourth item of it:\n{text}"
    );
}

/// `mecha system read` with a name that is not a measurement says so on
/// stdout and exits non-zero. Its answer has no trailing newline and
/// `exit_with` skips main's flush, so it once printed nothing (review of #660).
#[test]
fn a_refused_system_read_prints_why() {
    let home = Home::new("system-read-refused");
    let out = mecha(&home, &["system", "read", "disk.free"]);
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("No measurement is named"), "stdout: {text:?}");
    assert!(
        text.contains("disk.root.used"),
        "the names are listed: {text}"
    );
}
