//! `mecha doctor` — read every store, report what is wrong, offer the way out.
//!
//! The human half of [`mecha_core::doctor`]. The core module does the reading;
//! this side renders the findings grouped by component (broken first), adds
//! the one check that is not a store — failed `mecha-*` systemd units — and,
//! when a person is actually at the terminal, offers each remedy as a y/N
//! question.
//!
//! **There is deliberately no `--yes` flag.** A doctor that applies fixes with
//! nobody watching is the silently-degrading-sandbox shape this codebase keeps
//! cataloguing: the whole value of the report is that a person read it before
//! anything changed. Unattended (non-TTY) invocations report and exit — never
//! prompt, never fix — which also makes `mecha doctor --json` safe to put on
//! a timer.
//!
//! A confirmed remedy is spawned inheriting the real terminal — never
//! `.output()`, which would hand an OAuth flow a pipe for a screen and a
//! closed stdin for a keyboard (the `self_cli_interactive` lesson).

use anyhow::{Context, Result};
use mecha_core::doctor::{self, Finding, Remedy, Severity};

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Machine output: the findings as JSON. Never prompts, even on a TTY.
    #[arg(long)]
    pub json: bool,
}

pub async fn execute(args: Args) -> Result<()> {
    let home = mecha_core::work::mecha_home()?;
    let mut findings = doctor::examine(&home, chrono::Utc::now());

    // The systemd check lives here rather than in core: it shells out, and
    // `examine` stays a function over store roots (the mecha home, and the
    // mail crate's, located by `MailStores::of_owner`). A dead-auth finding
    // reorders the advice — restarting a unit that will refail teaches
    // nothing — so the unit findings are built with that knowledge.
    let dead_auth = findings
        .iter()
        .any(|f| f.component == "mail" && f.severity == Severity::Broken);
    findings.extend(failed_units(dead_auth));
    // Not a store, so not in `examine`: whether `shell` runs confined, and
    // confined away from the mecha home — what the closure guard leans on
    // (1b-2). Read from the global config, the one every front-end layers
    // on; a config that does not load is `check_charter`'s kind of finding,
    // said here rather than skipped. **Global layer only:** `[sandbox]` is not
    // stripped from a project layer, so a directory's `mecha.toml` can set a
    // wider sandbox for sessions there, and this check does not see it
    // (review of #294) — doctor has no working directory to layer from.
    // The open browser's VMs no run holds, on a Mac (`BROWSER-DESIGN.md`
    // §12.3). Asked whatever the switch says: a VM outlives the switch.
    #[cfg(target_os = "macos")]
    findings.extend(doctor::check_browser_vms());
    match mecha_core::config::Config::load_global() {
        Ok(cfg) => {
            findings.extend(doctor::check_shell_confinement(&cfg.sandbox, &home));
            #[cfg(target_os = "macos")]
            if mecha_core::feature::switched_on(&cfg, mecha_core::feature::Feature::Browser) {
                findings.extend(doctor::check_browser_image());
            }
            findings.extend(doctor::check_mail_rule_shell(&home, &cfg));
            if mecha_core::feature::switched_on(&cfg, mecha_core::feature::Feature::MailRules) {
                findings.extend(mail_rules_timer());
            }
            // The collector's log, read only while the switch is on: off, its
            // last run's rows never change again and their remedy is a
            // command the binary refuses, so a finding about them could never
            // clear (review of #898). A collector switched on that never
            // wrote a log is said here too, where the switch is read.
            let github =
                mecha_core::feature::switched_on(&cfg, mecha_core::feature::Feature::Github);
            if github {
                findings.extend(doctor::check_github(
                    &mecha_core::github::db_path(&home),
                    chrono::Utc::now(),
                ));
            }
            findings.extend(doctor::check_github_never_ran(&home, github));
            // The embedder's record, and its picture half against the image
            // learning switch: the switch is the config's, so it is read here.
            findings.extend(doctor::check_embedder(
                &home,
                Some(mecha_core::embedder::pictures_wanted(&cfg)),
            ));
            // What the image server last said about segmenting, for the
            // server `[image]` names now and only while pictures are
            // switched on: the record is the tool's, and a switched-off
            // tool asks nothing that would clear it.
            if let Some(server) = cfg
                .image
                .as_ref()
                .filter(|_| {
                    mecha_core::feature::switched_on(&cfg, mecha_core::feature::Feature::Image)
                })
                .and_then(|image| mecha_core::imagegen::server_key(image).ok())
            {
                findings.extend(doctor::check_image_segmentation(
                    &home,
                    &server,
                    chrono::Utc::now(),
                ));
            }
            // The LoRA registry's files are checked against the folders
            // `[image]` and `[video]` name, so it reads the same config.
            findings.extend(doctor::check_loras(
                &home,
                cfg.image.as_ref(),
                cfg.video.as_ref(),
            ));
        }
        Err(e) => {
            findings.push(Finding {
                component: "sandbox".to_string(),
                severity: Severity::Attention,
                summary: "could not read the config to check shell confinement, the LoRA \
                          registry, the image server's segmentation, or the switches the \
                          GitHub and embeddings checks read"
                    .to_string(),
                detail: format!("{e:#}"),
                remedy: None,
            });
            // The embedder's record needs no config to be read: one this
            // build cannot use is said here too, and only the half that
            // compares it with the image learning switch is skipped (review
            // of #1007).
            findings.extend(doctor::check_embedder(&home, None));
        }
    }
    doctor::sort(&mut findings);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&findings)?);
    } else {
        render(&findings);
        vouched_note();
        legacy_learning_git_note();
        if interactive() {
            offer_remedies(&findings)?;
        }
    }

    if findings.is_empty() {
        Ok(())
    } else {
        // Findings are the diagnosis, not a malfunction of doctor itself, so
        // the exit code carries them without an error message on stderr.
        crate::exit_with(1);
    }
}

/// The findings regrouped for display: every finding of a component together,
/// components ordered by their worst finding, broken before attention within
/// each — the shape `render` prints. Public because the TUI's `/doctor` modal
/// and the Slack `doctor` command render the same report, and three surfaces
/// that disagree about what comes first would each be read as the whole truth.
pub fn grouped(mut findings: Vec<Finding>) -> Vec<Finding> {
    doctor::sort(&mut findings);
    let mut components: Vec<String> = Vec::new();
    for f in &findings {
        if !components.contains(&f.component) {
            components.push(f.component.clone());
        }
    }
    let mut out = Vec::with_capacity(findings.len());
    for component in components {
        // Stable within a component: the sorted order already put broken
        // before attention, and insertion order after that.
        out.extend(
            findings
                .iter()
                .filter(|f| f.component == component)
                .cloned(),
        );
    }
    out
}

/// Only a human at both ends of the terminal gets offered anything. A piped
/// doctor — cron, a script, `| tee` — reports and stops.
fn interactive() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// Grouped by component, components ordered by their worst finding, broken
/// before attention within each — the order is [`grouped`]'s, not a private
/// copy of it: three surfaces render this report, and a walk re-implemented
/// here is exactly how they drift.
fn render(findings: &[Finding]) {
    if findings.is_empty() {
        println!("nothing wrong that this doctor can see");
        return;
    }
    let ordered = grouped(findings.to_vec());
    let mut component: Option<&str> = None;
    for f in &ordered {
        if component != Some(f.component.as_str()) {
            component = Some(f.component.as_str());
            println!("{}:", f.component);
        }
        println!("  [{}] {}", f.severity.as_str(), f.summary);
        for line in f.detail.lines() {
            println!("      {line}");
        }
        if let Some(remedy) = &f.remedy {
            println!("      remedy: {}", shell_words(&remedy.argv));
        }
    }
    let broken = ordered
        .iter()
        .filter(|f| f.severity == Severity::Broken)
        .count();
    println!(
        "\n{} finding{}: {} broken, {} for attention",
        ordered.len(),
        if ordered.len() == 1 { "" } else { "s" },
        broken,
        ordered.len() - broken
    );
}

/// Offer each distinct remedy once. Seven stuck drafts all pointing at
/// `mecha outbox review` are one question, not seven.
fn offer_remedies(findings: &[Finding]) -> Result<()> {
    use std::io::Write;
    let mut offered: Vec<&[String]> = Vec::new();
    let stdin = std::io::stdin();
    for finding in findings {
        let Some(remedy) = &finding.remedy else {
            continue;
        };
        if offered.contains(&remedy.argv.as_slice()) {
            continue;
        }
        offered.push(&remedy.argv);

        println!("\n{}", remedy.description);
        print!("run `{}`? [y/N] ", shell_words(&remedy.argv));
        std::io::stdout().flush()?;
        if !affirmed(&mut stdin.lock()) {
            println!("skipped");
            continue;
        }
        run_remedy(remedy)?;
    }
    Ok(())
}

/// One y/N answer, where EOF is "no" — the outbox `send` convention: silence
/// is not consent. Factored over any reader so the decision is unit-testable.
fn affirmed(reader: &mut impl std::io::BufRead) -> bool {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) => {
            println!();
            false
        }
        Ok(_) => line.trim().eq_ignore_ascii_case("y"),
        Err(_) => false,
    }
}

/// Spawn the remedy inheriting the real terminal. `.status()` leaves stdin,
/// stdout and stderr connected, which is what an OAuth flow or an `$EDITOR`
/// inside `outbox review` needs — capturing them is the bug this comment
/// exists to prevent.
fn run_remedy(remedy: &Remedy) -> Result<()> {
    let (program, rest) = remedy
        .argv
        .split_first()
        .context("a remedy with an empty argv")?;
    // mecha's own servers resolve to the matching build, never a stale copy
    // (review of #699), as setup's remedies do.
    // A refusal is said and the loop goes on, as setup's does: one stale
    // copy must not cost the remedies after it.
    let program = match super::features::remedy_program(program) {
        Ok(p) => p,
        Err(why) => {
            println!("not run: {why}");
            return Ok(());
        }
    };
    let status = std::process::Command::new(program)
        .args(rest)
        .status()
        .with_context(|| format!("running `{}`", shell_words(&remedy.argv)))?;
    if status.success() {
        println!("`{}` finished", shell_words(&remedy.argv));
    } else {
        println!("`{}` exited with {status}", shell_words(&remedy.argv));
    }
    Ok(())
}

fn shell_words(argv: &[String]) -> String {
    argv.join(" ")
}

/// Failed `mecha-*` user units, best-effort. A machine without `systemctl` —
/// or without a user session bus — simply contributes nothing: doctor is an
/// observer, and an absent init system is not a finding.
fn failed_units(dead_auth: bool) -> Vec<Finding> {
    let output = match std::process::Command::new("systemctl")
        .args([
            "--user",
            "list-units",
            "--state=failed",
            "--no-legend",
            "--plain",
            "mecha-*",
        ])
        .output()
    {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
        // A failure to ask (no systemd, no session bus) is a silent skip by
        // design, not a finding about a component that may not exist.
        _ => return Vec::new(),
    };
    parse_failed_units(&output)
        .into_iter()
        .map(|unit| unit_finding(&unit, dead_auth))
        .collect()
}

/// Unit names from `--no-legend --plain` output: first column per line.
fn parse_failed_units(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let unit = line
                .trim_start_matches(['●', '×', '*', ' '])
                .split_whitespace()
                .next()?;
            unit.starts_with("mecha-").then(|| unit.to_string())
        })
        .collect()
}

/// The restart re-examination both tap surfaces share (SLACK-ACTIONS-DESIGN
/// §5, and F4): a restart is naturally idempotent against a *failed* unit but
/// disruptive against a *running* one — `mecha-triggers` restarted mid-run
/// cancels whatever it was doing — so the finding must still be true when the
/// press lands, not just when the card (or modal) was composed. Given the
/// unit's current failed-ness, `Some(line)` means skip the restart and say
/// this; `None` means run it. Lives here, beside the finding that composes
/// the remedy, because slack/ and tui/ must not import each other.
pub fn recovered_before_restart(unit: &str, is_failed: bool) -> Option<String> {
    (!is_failed).then(|| format!("{unit} already recovered — nothing was run"))
}

/// The recogniser the TUI's guard uses: the unit of a restart-shaped remedy
/// argv, or `None` for anything else — a non-restart remedy has no
/// re-examination to run.
pub fn restart_unit_of(argv: &[String]) -> Option<&str> {
    match argv {
        [systemctl, user, restart, unit]
            if systemctl == "systemctl" && user == "--user" && restart == "restart" =>
        {
            Some(unit)
        }
        _ => None,
    }
}

/// `systemctl --user is-failed <unit>` exits 0 exactly when the unit is
/// failed. A machine without systemd answers "not failed", which makes the
/// guard skip the restart and report "already recovered" — doctor would never
/// have composed the remedy there in the first place. The one probe both
/// surfaces run (the Slack executor wraps it in `spawn_blocking`).
pub fn unit_is_failed(unit: &str) -> bool {
    std::process::Command::new("systemctl")
        .args(["--user", "is-failed", unit])
        .stdin(std::process::Stdio::null())
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

fn unit_finding(unit: &str, dead_auth: bool) -> Finding {
    // Ordering matters: a unit that failed because a login is dead will fail
    // again on restart, and the retry teaches nothing. The remedy still
    // names the restart — it is the fix — but its description says what
    // comes first.
    let description = if dead_auth {
        format!(
            "re-authenticate the dead mail account first, then restart {unit} — \
             restarting a unit that will refail teaches nothing"
        )
    } else {
        format!("restart {unit}")
    };
    Finding {
        component: "systemd".to_string(),
        severity: Severity::Broken,
        summary: format!("unit {unit} has failed"),
        detail: format!("recent log: journalctl --user -u {unit} -n 20"),
        remedy: Some(Remedy {
            description,
            argv: vec![
                "systemctl".into(),
                "--user".into(),
                "restart".into(),
                unit.to_string(),
            ],
            needs_terminal: false,
        }),
    }
}

/// Name every `[[mcp]]` server the operator vouches for, one note per
/// switch: result claims believed (`trust_result_claims`,
/// docs/PROVENANCE-DESIGN.md §3), and offered to persona chats (`personas`,
/// BACKGROUND-JOBS-DESIGN.md §9). Not findings: each is a decision the
/// operator made, not distress, and a finding would make every run exit
/// non-zero. Printed so the switches that trust a server *more* are visible
/// wherever the operator looks at the machine's health. The global config
/// only, because that is the only layer allowed to set either.
fn vouched_note() {
    let Ok(config) = mecha_core::config::Config::load_global() else {
        return; // doctor never fails on its own examination
    };
    let names: Vec<&str> = config
        .mcp
        .iter()
        .filter(|s| s.trust_result_claims && !s.disabled)
        .map(|s| s.name.as_str())
        .collect();
    if !names.is_empty() {
        println!(
            "\nnote: believed when they say a failed send dispatched nothing \
             (trust_result_claims): {}",
            names.join(", ")
        );
    }
    // The other switch that vouches for a server: that it reads none of the
    // owner's private stores, so persona chats may be given its tools
    // (BACKGROUND-JOBS-DESIGN.md §9). A note, on the same rule.
    let offered: Vec<&str> = config
        .mcp
        .iter()
        .filter(|s| s.personas && !s.disabled)
        .map(|s| s.name.as_str())
        .collect();
    if !offered.is_empty() {
        println!(
            "\nnote: offered to persona chats, on your word that they read no private store \
             (personas): {}",
            offered.join(", ")
        );
    }
}

/// Name a learning store's leftover `.git` and what it holds. Not a finding,
/// on `vouched_note`'s rule: keeping that history is the owner's decision,
/// and a finding would keep every run red on an install that simply learned
/// something before 2026-09-28 (`doctor::legacy_learning_git`).
fn legacy_learning_git_note() {
    let Ok(root) = mecha_core::learning::LearningStore::default_root() else {
        return; // doctor never fails on its own examination
    };
    if let Some(git) = doctor::legacy_learning_git(&root) {
        println!(
            "\nnote: {} is left from before the learning store stopped using git. \
             Nothing writes to it, but its history keeps every reflection and rule \
             wording ever recorded, including deleted ones; nothing reads it. \
             Remove it with `rm -rf {}` once you have decided to.",
            git.display(),
            git.display()
        );
    }
}

fn mail_rules_timer() -> Vec<Finding> {
    mail_rules_timer_with(std::ffi::OsStr::new("systemctl"))
}

fn mail_rules_timer_with(systemctl: &std::ffi::OsStr) -> Vec<Finding> {
    let read = |unit: &str| {
        // A file just written can be busy for the instant another thread's
        // fork holds its descriptor; that clears on its own, and read as
        // "no systemctl" it hid a missing unit (CI, 2026-11-19). Retried
        // briefly, as `engine::run_within` does.
        let mut tries = 0;
        let output = loop {
            match std::process::Command::new(systemctl)
                .args([
                    "--user",
                    "show",
                    unit,
                    "--property=LoadState,ActiveState,Result",
                ])
                .output()
            {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 20 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                other => break other,
            }
        };
        output.ok().and_then(|output| {
            let properties = String::from_utf8_lossy(&output.stdout).into_owned();
            // A missing unit may return a nonzero status with LoadState.
            // No binary/bus produces no properties: skip like failed_units,
            // rather than treating an unavailable init system as broken.
            (output.status.success()
                || properties
                    .lines()
                    .any(|line| line.starts_with("LoadState=")))
            .then_some(properties)
        })
    };
    let timer = read("mecha-mail-rules.timer");
    let service = read("mecha-mail-rules.service");
    doctor::check_mail_rules_timer(true, timer.as_deref(), service.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_rules_timer_skips_unavailable_systemd_but_reports_missing_and_failed_units() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!(
            "doctor-systemctl-{}",
            mecha_core::session::Session::new_id()
        ));
        std::fs::create_dir(&root).unwrap();
        let executable = root.join("systemctl");
        let missing_binary = mail_rules_timer_with(executable.as_os_str());
        let run = |script: &str| {
            std::fs::write(&executable, script).unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
            mail_rules_timer_with(executable.as_os_str())
        };
        let no_bus = run("#!/bin/sh\nprintf 'Failed to connect to bus' >&2\nexit 1\n");
        // systemctl show can return properties for a missing unit with a nonzero exit.
        let missing =
            run("#!/bin/sh\nprintf 'LoadState=not-found\\nActiveState=inactive\\n'\nexit 4\n");
        let healthy = run("#!/bin/sh\ncase \"$3\" in *.timer) printf 'LoadState=loaded\\nActiveState=active\\n';; *) printf 'LoadState=loaded\\nActiveState=inactive\\nResult=success\\n';; esac\n");
        let failed = run("#!/bin/sh\ncase \"$3\" in *.timer) printf 'LoadState=loaded\\nActiveState=active\\n';; *) printf 'LoadState=loaded\\nActiveState=failed\\nResult=exit-code\\n';; esac\n");
        std::fs::remove_dir_all(root).unwrap();
        assert!(
            missing_binary.is_empty(),
            "no systemctl is not a timer finding"
        );
        assert!(no_bus.is_empty(), "no user bus is not a timer finding");
        assert_eq!(missing.len(), 2);
        assert!(missing
            .iter()
            .all(|finding| finding.summary.contains("unit missing")));
        assert!(healthy.is_empty());
        assert_eq!(failed.len(), 1);
        assert!(failed[0].summary.contains("unit failed"));
    }

    /// A `systemctl` still open for writing somewhere is busy for that
    /// instant; read as no systemctl at all, it hid a missing unit (CI,
    /// 2026-11-19). Held open here on purpose, longer than the race is.
    #[cfg(target_os = "linux")]
    #[test]
    fn mail_rules_timer_waits_out_a_systemctl_that_is_briefly_busy() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!(
            "doctor-busy-{}",
            mecha_core::session::Session::new_id()
        ));
        std::fs::create_dir(&root).unwrap();
        let executable = root.join("systemctl");
        std::fs::write(
            &executable,
            "#!/bin/sh\nprintf 'LoadState=not-found\\nActiveState=inactive\\n'\nexit 4\n",
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let held = std::fs::OpenOptions::new()
            .append(true)
            .open(&executable)
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            drop(held);
        });
        let missing = mail_rules_timer_with(executable.as_os_str());
        release.join().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(missing.len(), 2, "{missing:?}");
    }

    #[test]
    fn silence_is_not_consent_and_only_yes_is_yes() {
        assert!(affirmed(&mut "y\n".as_bytes()));
        assert!(affirmed(&mut "Y\n".as_bytes()));
        assert!(!affirmed(&mut "n\n".as_bytes()));
        assert!(
            !affirmed(&mut "yes\n".as_bytes()),
            "only a bare y, like the outbox"
        );
        assert!(
            !affirmed(&mut "\n".as_bytes()),
            "enter alone is the default: no"
        );
        assert!(
            !affirmed(&mut "".as_bytes()),
            "EOF is no — a piped doctor releases nothing"
        );
    }

    #[test]
    fn json_output_round_trips() {
        let findings = vec![
            Finding {
                component: "mail".into(),
                severity: Severity::Broken,
                summary: "mail auth for `personal` is dead".into(),
                detail: "permanent refresh failure since 2026-08-11".into(),
                remedy: Some(Remedy {
                    description: "re-authenticate".into(),
                    argv: vec!["mecha-mail".into(), "auth".into(), "personal".into()],
                    needs_terminal: true,
                }),
            },
            Finding {
                component: "outbox".into(),
                severity: Severity::Attention,
                summary: "2 drafts pending for more than 48h".into(),
                detail: String::new(),
                remedy: None,
            },
        ];
        let text = serde_json::to_string_pretty(&findings).unwrap();
        let back: Vec<Finding> = serde_json::from_str(&text).unwrap();
        assert_eq!(back, findings);
        // The severity is a word a script can match, not an index.
        assert!(text.contains("\"broken\""), "{text}");
        assert!(text.contains("\"attention\""), "{text}");
    }

    /// The display grouping every front-end shares: a component's findings
    /// stay together, the component with the broken finding leads, and broken
    /// outranks attention within a component.
    #[test]
    fn grouping_keeps_a_component_together_and_leads_with_what_is_broken() {
        let finding = |component: &str, severity: Severity, summary: &str| Finding {
            component: component.into(),
            severity,
            summary: summary.into(),
            detail: String::new(),
            remedy: None,
        };
        let scattered = vec![
            finding("outbox", Severity::Attention, "stuck drafts"),
            finding("mail", Severity::Broken, "dead auth"),
            finding("mail", Severity::Attention, "legacy login"),
            finding("frontdoor", Severity::Attention, "stale request"),
        ];
        let order: Vec<(String, Severity)> = grouped(scattered)
            .into_iter()
            .map(|f| (f.component, f.severity))
            .collect();
        assert_eq!(
            order,
            vec![
                ("mail".to_string(), Severity::Broken),
                ("mail".to_string(), Severity::Attention),
                ("frontdoor".to_string(), Severity::Attention),
                ("outbox".to_string(), Severity::Attention),
            ]
        );
    }

    #[test]
    fn failed_units_parse_from_plain_output_and_only_mecha_ones_count() {
        let output = "mecha-triggers.service loaded failed failed Mecha trigger daemon\n\
                      some-other.service loaded failed failed Unrelated\n\
                      ● mecha-frontdoor.service loaded failed failed Frontdoor drain\n";
        assert_eq!(
            parse_failed_units(output),
            vec!["mecha-triggers.service", "mecha-frontdoor.service"]
        );
        assert!(parse_failed_units("").is_empty());
    }

    /// F4's shared guard, failing on the old TUI behaviour: the /doctor
    /// modal used to spawn `systemctl restart` unconditionally from a stale
    /// confirm, killing a unit that had recovered mid-run. Both surfaces now
    /// route through this decision.
    #[test]
    fn a_recovered_unit_is_not_restarted_and_a_failed_one_is() {
        let skip = recovered_before_restart("mecha-triggers.service", false)
            .expect("a recovered unit skips the restart");
        assert!(skip.contains("already recovered"), "{skip}");
        assert!(skip.contains("mecha-triggers.service"), "{skip}");

        assert_eq!(
            recovered_before_restart("mecha-triggers.service", true),
            None,
            "a unit that is still failed is restarted"
        );
    }

    #[test]
    fn only_a_restart_shaped_remedy_names_a_unit_to_re_examine() {
        let argv = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            restart_unit_of(&argv(&[
                "systemctl",
                "--user",
                "restart",
                "mecha-x.service"
            ])),
            Some("mecha-x.service")
        );
        for other in [
            argv(&["systemctl", "restart", "mecha-x.service"]),
            argv(&["systemctl", "--user", "stop", "mecha-x.service"]),
            argv(&["mecha", "trigger", "run", "briefing"]),
            argv(&["systemctl", "--user", "restart", "mecha-x.service", "--now"]),
            argv(&[]),
        ] {
            assert_eq!(restart_unit_of(&other), None, "{other:?}");
        }
    }

    #[test]
    fn a_dead_auth_reorders_the_unit_advice() {
        let plain = unit_finding("mecha-triggers.service", false);
        assert!(!plain
            .remedy
            .as_ref()
            .unwrap()
            .description
            .contains("re-auth"));

        let with_auth = unit_finding("mecha-triggers.service", true);
        let remedy = with_auth.remedy.unwrap();
        assert!(
            remedy.description.contains("re-authenticate"),
            "{}",
            remedy.description
        );
        // The argv itself is unchanged: the restart is still the fix.
        assert_eq!(
            remedy.argv,
            vec!["systemctl", "--user", "restart", "mecha-triggers.service"]
        );
        assert!(with_auth
            .detail
            .contains("journalctl --user -u mecha-triggers.service -n 20"));
    }
}
