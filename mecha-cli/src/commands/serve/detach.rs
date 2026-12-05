//! Where a detached run lives, so that it outlives this process.
//!
//! A run `mecha serve` starts and does not wait for — a task worked in the
//! background, an answered question's resume, a job's *Run now*, a drafted
//! reply, a front-door triage — is this process's child, and under systemd a
//! child sits in its parent's cgroup. The shipped unit stops with
//! `KillMode=mixed`: the main process is signalled, and once it has exited
//! everything left in the cgroup is killed. So every restart and every
//! deploy ended those runs mid-work (review of #938). The owner's ruling,
//! 2026-12-05: a background run outlives a restart of `mecha-serve`.
//!
//! **Systemd kills by cgroup, so the run gets one of its own.**
//! `systemd-run --user --scope` asks the user manager for a transient scope
//! and then execs the command in place inside it. Two things follow from
//! "in place": the pid this process spawned *is* the run's pid, which is
//! what `mail::spawn_watched` compares a run marker against, and the run
//! keeps the stdio it was handed, which is how its refusal is still read.
//!
//! **Decided once, at startup, and only where there is something to
//! outlive** ([`decide`]). A `serve` in a terminal is in no service's
//! cgroup, and nothing there is stopped by a unit. Where this process *is*
//! in a service and a scope cannot be made, runs are launched as they always
//! were and startup says so on stderr: the run still happens, and what was
//! lost is named rather than discovered at the next deploy.
//!
//! What a scope does not change: the run's stop is still its marker
//! (`mecha tasks stop`, the card's *stop*), a `serve` that restarts finds a
//! run in flight through the same marker files it always read, and a user
//! manager that itself goes away (a logout without linger, a reboot) still
//! takes the run with it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// How this process starts a run it will not wait for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Launcher {
    /// As a plain child: nothing here ends it with this process, or nothing
    /// could be done about it.
    Plain,
    /// In a transient scope of its own, through this `systemd-run`.
    Scope { systemd_run: PathBuf },
}

static LAUNCHER: OnceLock<Launcher> = OnceLock::new();

/// The launcher [`init`] decided on; [`Launcher::Plain`] in a process that
/// never asked, which is every test that does not ask on purpose.
pub(super) fn launcher() -> &'static Launcher {
    LAUNCHER.get().unwrap_or(&Launcher::Plain)
}

/// Decide how detached runs are launched, once, and say so where the answer
/// costs the owner something. Blocking: the probe waits on a child for up
/// to [`PROBE_WINDOW`], so an async caller runs it off its workers.
pub(super) fn init() {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok();
    let (launcher, lost) = decide(cfg!(target_os = "linux"), cgroup.as_deref(), probe);
    if let Some(why) = lost {
        eprintln!(
            "warning: background runs started from this server will end when its service \
             stops — no scope of their own could be made for them.\n  {why}"
        );
    }
    tracing::debug!(?launcher, "how detached runs are launched");
    let _ = LAUNCHER.set(launcher);
}

/// The decision, apart from the machine it is made on: the launcher, and
/// the reason when a run that should outlive this process will not.
///
/// A cgroup that cannot be read is treated as a service's — unknown is not
/// "nothing to outlive" — and the scope is tried. Off Linux there is no
/// systemd to ask and no cgroup to be killed by; whether launchd ends these
/// children with its job is not measured, and nothing here claims it.
fn decide(
    linux: bool,
    cgroup: Option<&str>,
    probe: impl FnOnce() -> Result<PathBuf, String>,
) -> (Launcher, Option<String>) {
    if !linux || !cgroup.is_none_or(in_a_service) {
        return (Launcher::Plain, None);
    }
    match probe() {
        Ok(systemd_run) => (Launcher::Scope { systemd_run }, None),
        Err(why) => (Launcher::Plain, Some(why)),
    }
}

/// Whether `/proc/self/cgroup` places this process in a systemd service:
/// the unit is the last segment of the path, and a service's stop is what
/// kills the cgroup. A terminal's `serve` sits in a `.scope`, which nothing
/// stops as a unit.
fn in_a_service(cgroup: &str) -> bool {
    cgroup.lines().any(|line| {
        // `0::/user.slice/…/mecha-serve.service` (v2), or
        // `1:name=systemd:/…/mecha-serve.service` (v1).
        let path = line.splitn(3, ':').nth(2).unwrap_or("");
        path.trim_end_matches('/')
            .rsplit('/')
            .next()
            .is_some_and(|unit| unit.ends_with(".service"))
    })
}

/// How long the user manager is given to make the probe's scope.
const PROBE_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);

/// Ask for a scope and run nothing in it: the one way to know that this
/// process can reach a user manager that will make one. `systemd-run`
/// refuses to start the command when it cannot create the scope, so a clean
/// exit is the answer.
fn probe() -> Result<PathBuf, String> {
    let systemd_run = PathBuf::from("systemd-run");
    let mut cmd = std::process::Command::new(&systemd_run);
    cmd.args(scope_flags(&unit_name()))
        .arg("true")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("`systemd-run` could not be started: {e}"))?;
    let deadline = std::time::Instant::now() + PROBE_WINDOW;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "`systemd-run --user --scope` did not answer in {} s",
                    PROBE_WINDOW.as_secs()
                ));
            }
            Err(e) => return Err(format!("waiting on `systemd-run`: {e}")),
        }
    };
    if status.success() {
        return Ok(systemd_run);
    }
    let mut said = String::new();
    if let Some(mut err) = child.stderr.take() {
        let _ = std::io::Read::read_to_string(&mut err, &mut said);
    }
    let line = said.lines().rev().map(str::trim).find(|l| !l.is_empty());
    Err(match line {
        Some(l) => format!("`systemd-run --user --scope` refused: {l}"),
        None => format!("`systemd-run --user --scope` failed ({status})"),
    })
}

/// A unit name nobody else has: a scope's name is unique per manager, and a
/// second run under a taken one is refused.
fn unit_name() -> String {
    format!("mecha-run-{}", uuid::Uuid::new_v4())
}

/// Everything before the command. `--quiet` because `systemd-run` otherwise
/// announces the unit on stderr, which is the file a refusing run's reason
/// is read from; `--collect` so a run that failed leaves no unit behind.
///
/// **`--expand-environment=no`, said outright.** `systemd-run` can expand
/// `${VAR}` in the command's arguments, and with `--scope` it does so
/// itself, from this process's environment. Every detached argv carries the
/// owner's prose — a note, an answer to a question, a job's name — and a
/// `${HOME}` in it would be rewritten, an unset name emptied, and a secret's
/// name resolved into the run's argv and conversation. For `--scope` the
/// default was off through systemd 255 and is on in later releases, so the
/// behaviour is not left to the version (review of #944). The flag arrived
/// in 254: an older `systemd-run` refuses it, the startup probe shares these
/// flags and sees the refusal, and the run launches plainly with a warning.
fn scope_flags(unit: &str) -> Vec<OsString> {
    [
        "--user",
        "--scope",
        "--quiet",
        "--collect",
        "--expand-environment=no",
        "--description=mecha background run",
        "--unit",
        unit,
        "--",
    ]
    .into_iter()
    .map(OsString::from)
    .collect()
}

impl Launcher {
    /// The program to spawn and its arguments, for running `exe args…`
    /// detached.
    pub(super) fn command(&self, exe: &Path, args: &[String]) -> (PathBuf, Vec<OsString>) {
        let args = args.iter().map(OsString::from);
        match self {
            Launcher::Plain => (exe.to_path_buf(), args.collect()),
            Launcher::Scope { systemd_run } => {
                let mut argv = scope_flags(&unit_name());
                argv.push(through_another(exe, std::process::id()).into_os_string());
                argv.extend(args);
                (systemd_run.clone(), argv)
            }
        }
    }
}

/// `exe` as another program must name it to exec it.
///
/// This binary re-launches itself as `/proc/self/exe` (`exe::self_exe`), so
/// that a binary replaced on disk keeps running the version it is. Handed
/// to `systemd-run`, `self` is `systemd-run`: it would exec itself with a
/// run's arguments. The same link by this process's pid says what was
/// meant, and keeps the property.
fn through_another(exe: &Path, pid: u32) -> PathBuf {
    if exe == Path::new("/proc/self/exe") {
        PathBuf::from(format!("/proc/{pid}/exe"))
    } else {
        exe.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICE: &str =
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/mecha-serve.service\n";
    const TERMINAL: &str =
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/vte-spawn-1f.scope\n";

    fn scope() -> Launcher {
        Launcher::Scope {
            systemd_run: PathBuf::from("systemd-run"),
        }
    }

    #[test]
    fn a_service_is_told_from_a_terminal_by_its_unit() {
        assert!(in_a_service(SERVICE));
        assert!(!in_a_service(TERMINAL));
        // The user manager is a service every user process is *under*; only
        // the last segment is the unit this process is in.
        assert!(!in_a_service(
            "0::/user.slice/user-1000.slice/session-3.scope\n"
        ));
        assert!(in_a_service(
            "1:name=systemd:/system.slice/mecha-serve.service\n"
        ));
        assert!(!in_a_service(""));
        assert!(!in_a_service("0::/\n"));
    }

    #[test]
    fn a_scope_is_made_only_where_a_service_would_end_the_run() {
        let never = || -> Result<PathBuf, String> { panic!("nothing to outlive: not asked") };
        assert_eq!(decide(true, Some(TERMINAL), never), (Launcher::Plain, None));
        assert_eq!(decide(false, Some(SERVICE), never), (Launcher::Plain, None));
        assert_eq!(
            decide(true, Some(SERVICE), || Ok(PathBuf::from("systemd-run"))),
            (scope(), None)
        );
    }

    #[test]
    fn a_scope_that_cannot_be_made_is_said_and_the_run_still_launches() {
        let (launcher, lost) = decide(true, Some(SERVICE), || Err("no user bus".into()));
        assert_eq!(launcher, Launcher::Plain);
        assert_eq!(lost.as_deref(), Some("no user bus"));
    }

    #[test]
    fn a_cgroup_that_cannot_be_read_is_not_nothing_to_outlive() {
        assert_eq!(
            decide(true, None, || Ok(PathBuf::from("systemd-run"))),
            (scope(), None)
        );
    }

    #[test]
    fn a_plain_launch_is_the_command_itself() {
        let (program, argv) = Launcher::Plain.command(
            Path::new("/proc/self/exe"),
            &["tasks".into(), "work".into()],
        );
        assert_eq!(program, PathBuf::from("/proc/self/exe"));
        assert_eq!(argv, ["tasks", "work"]);
    }

    #[test]
    fn a_scoped_launch_names_this_binary_by_pid_and_ends_its_own_flags() {
        let (program, argv) = scope().command(
            Path::new("/proc/self/exe"),
            &["tasks".into(), "work".into(), "--unattended".into()],
        );
        assert_eq!(program, PathBuf::from("systemd-run"));
        let argv: Vec<String> = argv
            .into_iter()
            .map(|a| a.into_string().expect("utf-8"))
            .collect();
        let cut = argv.iter().position(|a| a == "--").expect("a `--`");
        let flags = &argv[..cut];
        assert!(flags.contains(&"--user".to_string()), "{flags:?}");
        assert!(flags.contains(&"--scope".to_string()), "{flags:?}");
        // Without it the unit's announcement is the last line on the file a
        // refusal is read from.
        assert!(flags.contains(&"--quiet".to_string()), "{flags:?}");
        assert!(flags.contains(&"--collect".to_string()), "{flags:?}");
        // The owner's prose rides in this argv: `${HOME}` in a note is a
        // note, on every systemd.
        assert!(
            flags.contains(&"--expand-environment=no".to_string()),
            "{flags:?}"
        );
        let unit = &flags[flags.iter().position(|a| a == "--unit").expect("--unit") + 1];
        assert!(unit.starts_with("mecha-run-"), "{unit}");
        // `self` would be systemd-run by the time the link is followed.
        assert_eq!(
            &argv[cut + 1..],
            [
                format!("/proc/{}/exe", std::process::id()).as_str(),
                "tasks",
                "work",
                "--unattended"
            ]
        );
    }

    #[test]
    fn two_launches_do_not_share_a_unit() {
        let unit = |l: &Launcher| {
            let (_, argv) = l.command(Path::new("mecha"), &[]);
            let at = argv.iter().position(|a| a == "--unit").expect("--unit");
            argv[at + 1].clone()
        };
        assert_ne!(unit(&scope()), unit(&scope()));
    }

    #[test]
    fn a_binary_named_by_path_is_left_as_it_is() {
        assert_eq!(
            through_another(Path::new("/usr/bin/mecha"), 7),
            PathBuf::from("/usr/bin/mecha")
        );
        assert_eq!(
            through_another(Path::new("/proc/self/exe"), 7),
            PathBuf::from("/proc/7/exe")
        );
    }

    /// The real launcher on this machine, or `None` where no user manager
    /// answers — which `MECHA_TEST_REQUIRE_BACKENDS` turns into a failure,
    /// as for every test that needs a backend.
    #[cfg(target_os = "linux")]
    fn real_scope() -> Option<Launcher> {
        match probe() {
            Ok(systemd_run) => Some(Launcher::Scope { systemd_run }),
            Err(why) => {
                assert!(
                    std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none(),
                    "MECHA_TEST_REQUIRE_BACKENDS is set and no scope can be made: {why}"
                );
                eprintln!("skipped: no user manager to make a scope ({why})");
                None
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn cgroup_of(pid: u32) -> String {
        std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default()
    }

    /// Wait until `pid` is the program it was asked to become: `systemd-run`
    /// moves itself into the scope and then execs, so for a moment the pid
    /// is still `systemd-run`.
    #[cfg(target_os = "linux")]
    fn became(pid: u32, comm: &str) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            let now = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            if now.trim() == comm {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        false
    }

    /// Measured, not asserted about an argv: the child this process spawned
    /// is the command itself, under the pid it was spawned with, in a scope
    /// that is not this process's cgroup.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_scoped_child_keeps_its_pid_and_leaves_this_cgroup() {
        let Some(launcher) = real_scope() else { return };
        let (program, argv) = launcher.command(Path::new("/usr/bin/sleep"), &["30".into()]);
        let mut child = std::process::Command::new(program)
            .args(argv)
            .stdin(std::process::Stdio::null())
            .spawn()
            .expect("spawn");
        let pid = child.id();
        let arrived = became(pid, "sleep");
        let theirs = cgroup_of(pid);
        let _ = child.kill();
        let _ = child.wait();
        assert!(arrived, "pid {pid} never became the command");
        assert!(
            theirs.trim_end().ends_with(".scope") && theirs.contains("mecha-run-"),
            "{theirs}"
        );
        assert_ne!(theirs, cgroup_of(std::process::id()));
    }

    /// The owner's words arrive as they were written. `systemd-run` expands
    /// `${VAR}` in a scope's command by default on newer releases, from this
    /// process's environment; a note is not a template.
    #[cfg(target_os = "linux")]
    #[test]
    fn prose_in_the_arguments_is_not_expanded() {
        let Some(launcher) = real_scope() else { return };
        let said = "pay ${HOME} to ${MECHA_TEST_NOT_SET}, $USER";
        let (program, argv) =
            launcher.command(Path::new("/usr/bin/printf"), &["%s".into(), said.into()]);
        let out = std::process::Command::new(program)
            .args(argv)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("spawn");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), said);
    }

    /// The `/proc/self/exe` trap, run for real: through `systemd-run`, the
    /// link by pid still execs *this* binary. The test harness lists its
    /// tests when asked, which no other program on the path would do.
    #[cfg(target_os = "linux")]
    #[test]
    fn this_binary_is_what_runs_in_the_scope() {
        let Some(launcher) = real_scope() else { return };
        let (program, argv) = launcher.command(
            Path::new("/proc/self/exe"),
            &[
                "--list".into(),
                "--exact".into(),
                "commands::serve::detach::tests::this_binary_is_what_runs_in_the_scope".into(),
            ],
        );
        let out = std::process::Command::new(program)
            .args(argv)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("spawn");
        let listed = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && listed.contains("this_binary_is_what_runs_in_the_scope"),
            "status {:?}\nstdout: {listed}\nstderr: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// The property itself, end to end: a service stopped with the shipped
    /// unit's `KillMode=mixed` takes a plain child with it and leaves a
    /// scoped one running.
    ///
    /// The service is this test binary, run as a transient unit and asked
    /// for [`the_service_half`], which launches one child each way through
    /// the code under test and reports their pids.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_scoped_run_outlives_the_service_that_started_it() {
        if real_scope().is_none() {
            return;
        }
        let report =
            std::env::temp_dir().join(format!("mecha-test-detach-{}", uuid::Uuid::new_v4()));
        let unit = format!("mecha-test-serve-{}", uuid::Uuid::new_v4());
        let started = std::process::Command::new("systemd-run")
            .args(["--user", "--quiet", "--collect", "--unit", &unit])
            .args(["-p", "KillMode=mixed"])
            .arg(format!("--setenv={REPORT_TO}={}", report.display()))
            .arg("--")
            .arg(std::env::current_exe().expect("current_exe"))
            .args(["--exact", "--ignored", "--nocapture"])
            .arg("commands::serve::detach::tests::the_service_half")
            .status()
            .expect("systemd-run");
        assert!(started.success(), "the transient service did not start");
        let stop = || {
            let _ = std::process::Command::new("systemctl")
                .args(["--user", "stop", &unit])
                .status();
        };

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let pids = loop {
            let said = std::fs::read_to_string(&report).unwrap_or_default();
            let pids: Vec<u32> = said.lines().filter_map(|l| l.parse().ok()).collect();
            if pids.len() == 2 {
                let _ = std::fs::remove_file(&report);
                break pids;
            }
            if std::time::Instant::now() >= deadline {
                stop();
                let _ = std::fs::remove_file(&report);
                panic!("the service half never reported its children: {said:?}");
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let (plain, scoped) = (pids[0], pids[1]);
        let alive = |pid: u32| std::path::Path::new(&format!("/proc/{pid}")).exists();
        let both_started = alive(plain) && alive(scoped);

        stop();
        // `stop` returns once the unit is down, and the kill of what was
        // left in its cgroup is part of that; a moment for the reaping.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while alive(plain) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let (plain_after, scoped_after) = (alive(plain), alive(scoped));
        // SAFETY: `kill` on a pid this test started, or one already gone.
        unsafe {
            libc::kill(scoped as libc::pid_t, libc::SIGKILL);
            libc::kill(plain as libc::pid_t, libc::SIGKILL);
        }

        assert!(both_started, "a child was gone before the stop");
        // The negative is not vacuous: the same stop did end the plain one.
        assert!(!plain_after, "the plain child outlived the service");
        assert!(scoped_after, "the scoped child died with the service");
    }

    /// Where [`the_service_half`] writes the pids it started.
    #[cfg(target_os = "linux")]
    const REPORT_TO: &str = "MECHA_TEST_DETACH_REPORT";

    /// Not a test of its own: the body of the transient service in
    /// [`a_scoped_run_outlives_the_service_that_started_it`]. It decides as
    /// `init` does — from its own cgroup, which is a service's here — and
    /// launches a child each way, then waits to be stopped.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run by a_scoped_run_outlives_the_service_that_started_it, as a service"]
    fn the_service_half() {
        let Some(report) = std::env::var_os(REPORT_TO) else {
            return;
        };
        let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok();
        let (launcher, lost) = decide(true, cgroup.as_deref(), probe);
        assert_eq!(lost, None);
        assert!(matches!(launcher, Launcher::Scope { .. }), "{cgroup:?}");
        let launch = |l: &Launcher| {
            let (program, argv) = l.command(Path::new("/usr/bin/sleep"), &["120".into()]);
            std::process::Command::new(program)
                .args(argv)
                .stdin(std::process::Stdio::null())
                .spawn()
                .expect("spawn")
                .id()
        };
        let plain = launch(&Launcher::Plain);
        let scoped = launch(&launcher);
        assert!(became(scoped, "sleep"));
        std::fs::write(report, format!("{plain}\n{scoped}\n")).expect("report");
        std::thread::sleep(std::time::Duration::from_secs(120));
    }
}
