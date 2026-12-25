//! The monty backend: programs run in `monty-pool` workers, each worker a
//! pinned `monty` binary ([`super::worker`]) inside the sandbox.
//!
//! **The pool is a third process class** beside llama-server seats and
//! sandboxed MCP servers (CODE-MODE-DESIGN.md §7), and it gets the whole of
//! `mcp::McpClient::connect`'s treatment:
//! - **The environment is cleared.** `monty-pool` spawns its workers with
//!   `env_clear`, and the launcher clears it again on top — bwrap
//!   `--clearenv`, or `env -i` ahead of `sandbox-exec` — so no provider key
//!   reaches a worker by either route.
//! - **The worker is confined, with no network and no filesystem beyond its
//!   own binary.** On Linux bwrap unshares every namespace it can, binds the
//!   pinned binary read-only at `/monty` and nothing else — no `/usr`, no
//!   `/proc`, no `/dev`, a read-only empty root. The Linux worker is a static
//!   musl build, which is what makes that possible. On a Mac `sandbox-exec`
//!   runs it under its own Seatbelt profile
//!   ([`crate::sandbox::seatbelt::worker_profile`]): deny by default, exec of
//!   the binary, the root's listing and one named sysctl — no other read, no
//!   write, no network, no service.
//! - **No mounts, and every `OsCall` and `NameLookup` is refused.** Monty's
//!   files, environment, clock-driven sleeps and unknown imports all arrive
//!   as `OsCall`s. An unknown import is answered `NotHandled`, so it stays
//!   monty's own `ModuleNotFoundError` and `except ImportError:` catches it.
//!   Every other one is a `PermissionError` that says a program has no files,
//!   environment, network or sleep and names the functions it was given
//!   (`os_refusal`): monty's bare `Permission denied: '/notes'` read as a
//!   sandbox fault (#791).
//!   The one exception is a text read of a file by a program given `fs_read`
//!   (`open(path)`, a `pathlib` `read_text`): it is answered by a host call
//!   to `fs_read`, not by anything the worker can see (R12), and a listing
//!   by a program given `fs_list` (`os.listdir`, `os.walk`, `glob`,
//!   `os.path.exists`) is answered by `fs_list` calls the same way (R13).
//!   A `NameLookup` (an undefined name) is answered `Undefined`. Registered
//!   functions are globals, so no lookup is ever needed to reach one.
//! - **`preflight` runs a program through the real confinement**, and a
//!   sandbox this backend cannot use refuses at construction: the silently
//!   degrading guard is the one shape this module must never take. Under
//!   Seatbelt it also asks the kernel what the running worker's profile
//!   denies (`sandbox::seatbelt::live`), so a launcher that ran the worker
//!   bare fails the start rather than passing it.
//!
//! **Which confinement is the platform's, not a setting.** On Linux it is
//! `[sandbox] kind = "bwrap"`, which also carries `memory_mb` and `cpus` to
//! the worker; docker would leave a killed worker's container running (the
//! pool kills one pid, `docker run`'s client), landlock cannot close the
//! network and applies its rules in a `pre_exec` the pool does not expose,
//! and `none` is no second wall, so each refuses by name. On a Mac it is
//! Seatbelt whatever `[sandbox]` names: `[sandbox]` is `shell`'s table and
//! cannot name Seatbelt (`SEATBELT_IS_DOCUMENTS_ONLY`), the profile is fixed
//! in code, and no value loosens it or runs the worker bare.
//!
//! **A Mac has no memory wall outside the worker.** There are no cgroups, so
//! `[sandbox] memory_mb` never reaches it, and the bound is monty's own
//! allocator ceiling (`Backstops::max_memory`) alone (CODE-MODE-DESIGN.md
//! §5).

use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use monty_pool::{
    on_print_sync, Checkout, Pool, PoolConfig, PoolError, ReplConfig, ResumeValue, TurnEvent,
};
use monty_types::scan::{scan_reply, EntryInfo, ScanEntry};
use monty_types::{
    CallArgs, ExcType, FileMode, MontyException, MontyFileHandle, MontyObject, NameLookupResult,
    NamedValues, ObjectRef, OsPolicy, ResourceLimits, SleepMode,
};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::watchdog::{self, Watchdog};
use super::worker::VerifiedWorker;
use super::{
    ran_and_failed, registrable, Backstop, Backstops, Builtin, End, ExternalCall, FileTools,
    Finished, HostRaise, Interpreter, Program, Raised, Step, Tag, Value,
};
use crate::sandbox::{Backend, Sandbox};

/// `sandbox-exec`, and `env`, which clears what the launcher's `/bin/sh`
/// would export ahead of it. System paths, so no `PATH` is searched.
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";
const ENV: &str = "/usr/bin/env";

/// How a worker is confined; see the module docs for why the other backends
/// refuse.
#[derive(Debug, Clone)]
pub enum Confinement {
    /// `launcher` is what starts bwrap — bwrap itself, or `systemd-run`
    /// carrying the sandbox's memory and CPU limits — with every program in
    /// it resolved to an absolute path, because the worker's environment is
    /// empty and has no `PATH` to search.
    Bwrap { launcher: Vec<String> },
    /// macOS: `sandbox_exec` runs the worker under
    /// [`crate::sandbox::seatbelt::worker_profile`], behind `env -i`.
    Seatbelt { sandbox_exec: PathBuf },
}

impl Confinement {
    /// Whether a program arms a [`Watchdog`] over its worker: Seatbelt has
    /// no `--die-with-parent`, so nothing else ends a worker whose mecha was
    /// `SIGKILL`ed (`CODE-MODE-DESIGN.md` §7).
    fn watchdog(&self) -> bool {
        matches!(self, Confinement::Seatbelt { .. })
    }

    /// The confinement this platform gives a worker, or a refusal naming why
    /// it gives none. On Linux that is the configured sandbox, and `none`
    /// refuses too: the sandbox is the second wall (§7), because round 1 of
    /// Hack Monty was an escape. On a Mac it is [`Self::seatbelt`] whatever
    /// `sandbox` names — `[sandbox]` is `shell`'s, and its one value that
    /// could name Seatbelt is a load error.
    pub fn for_sandbox(sandbox: &Sandbox) -> Result<Self> {
        if cfg!(target_os = "macos") {
            return Self::seatbelt();
        }
        match sandbox.backend() {
            Backend::Bwrap => {
                if !cfg!(target_os = "linux") {
                    bail!(
                        "bwrap is Linux-only; code mode has no worker sandbox on this platform yet"
                    );
                }
                let launcher = sandbox
                    .bwrap_launcher()
                    .into_iter()
                    .map(|a| match a.as_str() {
                        "bwrap" | "systemd-run" => on_path(&a)
                            .map(|p| p.display().to_string())
                            .with_context(|| format!("`{a}` is not on PATH")),
                        _ => Ok(a),
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(Confinement::Bwrap { launcher })
            }
            Backend::None => bail!(
                "code mode runs its interpreter only inside a sandbox, and [sandbox] kind is \
                 \"none\"; set kind = \"bwrap\""
            ),
            Backend::Docker => bail!(
                "code mode cannot confine its interpreter with docker yet: the pool kills a \
                 worker by its pid, which under docker is the client, not the container; \
                 set [sandbox] kind = \"bwrap\""
            ),
            Backend::Landlock => bail!(
                "code mode cannot confine its interpreter with landlock: it cannot close the \
                 network, and its rules apply in a pre_exec the worker pool does not expose; \
                 set [sandbox] kind = \"bwrap\""
            ),
            Backend::Seatbelt => bail!(
                "the seatbelt sandbox is macOS's own; here code mode's interpreter is confined \
                 by [sandbox] kind = \"bwrap\""
            ),
        }
    }

    /// macOS's confinement for a worker: `sandbox-exec` with the worker's
    /// own profile. Refuses anywhere else, and where `sandbox-exec` is gone.
    pub fn seatbelt() -> Result<Self> {
        if !cfg!(target_os = "macos") {
            bail!("the seatbelt sandbox is macOS's own; it does not run here");
        }
        let sandbox_exec = PathBuf::from(SANDBOX_EXEC);
        if !sandbox_exec.is_file() {
            bail!("{SANDBOX_EXEC} is missing, so code mode has no worker sandbox here");
        }
        Ok(Confinement::Seatbelt { sandbox_exec })
    }

    /// Seatbelt through an explicit `sandbox-exec` — for a test that needs
    /// one which fails, or one that ignores its profile. Not a construction
    /// path, as [`Self::bwrap_at`] is not.
    #[doc(hidden)]
    pub fn seatbelt_at(program: impl Into<PathBuf>) -> Self {
        Confinement::Seatbelt {
            sandbox_exec: program.into(),
        }
    }

    /// bwrap at an explicit path — for a test that needs one which fails.
    /// Not a construction path: it skips [`Self::for_sandbox`]'s backend and
    /// platform gate, so every caller outside the tests goes through that.
    #[doc(hidden)]
    pub fn bwrap_at(program: impl Into<PathBuf>) -> Self {
        Confinement::Bwrap {
            launcher: vec![program.into().display().to_string()],
        }
    }

    /// The full argv that starts one worker, up to the worker's own
    /// arguments (`monty-pool` appends `subprocess`).
    fn argv(&self, worker: &Path) -> Result<Vec<String>> {
        let launcher = match self {
            Confinement::Bwrap { launcher } => launcher,
            // `env -i` execs `sandbox-exec`, which applies the profile and
            // execs the worker: one process from the launcher's shell to the
            // program, so the pid the pool holds is the confined worker.
            // There is no `--die-with-parent` here; the program's
            // [`Watchdog`] stands in for it.
            Confinement::Seatbelt { sandbox_exec } => {
                return Ok(vec![
                    ENV.into(),
                    "-i".into(),
                    sandbox_exec.display().to_string(),
                    "-p".into(),
                    crate::sandbox::seatbelt::worker_profile(worker)?,
                    worker.display().to_string(),
                ])
            }
        };
        let mut a = launcher.clone();
        a.extend(
            [
                "--die-with-parent",
                "--new-session",
                "--unshare-all",
                // Named again: `--disable-userns` requires it spelled out.
                "--unshare-user",
                "--disable-userns",
                "--clearenv",
                "--ro-bind",
            ]
            .map(String::from),
        );
        a.push(worker.display().to_string());
        a.extend(
            [
                "/monty",
                "--remount-ro",
                "/",
                "--chdir",
                "/",
                "--",
                "/monty",
            ]
            .map(String::from),
        );
        Ok(a)
    }

    /// The running worker's confinement, read from the kernel rather than
    /// believed from the argv. bwrap's is proven by the worker starting at
    /// all inside an empty root; Seatbelt's by asking what the profile on
    /// the live process denies.
    fn check_live(&self, pid: u32) -> Result<()> {
        match self {
            Confinement::Bwrap { .. } => Ok(()),
            Confinement::Seatbelt { .. } => seatbelt_holds(pid),
        }
    }
}

/// The preflight's reading of a Seatbelt worker: under a profile, and one
/// that denies `/etc`, the home, a write to `/dev/null`, a shell and the
/// network, and grants its one read — the control. Each is a question to the kernel, and an answer
/// it will not give fails the start like a wrong one.
#[cfg(target_os = "macos")]
fn seatbelt_holds(pid: u32) -> Result<()> {
    use crate::sandbox::seatbelt::live;
    if live::is_sandboxed(pid) != Some(true) {
        bail!("process {pid} is not under a Seatbelt profile");
    }
    // Each operation is one the kernel answers both ways, measured against
    // an unsandboxed process on macOS 26: `process-exec` has to be asked
    // as `process-exec*` (the bare name is an error), and a path that does
    // not exist reads as denied even unsandboxed, so every path asked about
    // exists — a write is asked of `/dev/null`.
    let mut probes: Vec<(&str, PathBuf)> = vec![
        ("file-write-data", PathBuf::from("/dev/null")),
        ("process-exec*", PathBuf::from("/bin/sh")),
    ];
    // Only paths that resolve, as the kernel matches them (`/etc` is
    // `/private/etc`): an unresolved one would read as denied for free, and
    // the probes above stand without either (review of #769).
    if let Ok(passwd) = Path::new("/etc/passwd").canonicalize() {
        probes.push(("file-read-data", passwd));
    }
    if let Some(home) = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .and_then(|h| PathBuf::from(h).canonicalize().ok())
    {
        probes.push(("file-read-data", home));
    }
    for (op, path) in &probes {
        if live::denies_path(pid, op, path) != Some(true) {
            bail!(
                "the worker's profile does not deny {op} on {}",
                path.display()
            );
        }
    }
    if live::denies(pid, "network-outbound") != Some(true) {
        bail!("the worker's profile does not deny the network");
    }
    // The profile grants no mach-lookup. Asked of the one service macOS CI
    // measured both ways (`code_interpreter.rs`'s live check): denied to the
    // worker, allowed to the unsandboxed test.
    const SERVICE: &str = "com.apple.system.notification_center";
    if live::denies_service(pid, SERVICE) != Some(true) {
        bail!("the worker's profile does not deny mach-lookup of {SERVICE}");
    }
    // The control: the one read the profile grants must read as allowed on
    // the same process, or a check that answered "denied" to everything
    // would have passed every probe above (review of #769).
    if live::denies_path(pid, "file-read-data", Path::new("/")) != Some(false) {
        bail!("the kernel does not read the worker's own profile back: its one granted read is not allowed");
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn seatbelt_holds(_pid: u32) -> Result<()> {
    bail!("the seatbelt sandbox is macOS's own; it does not run here")
}

/// `name` on mecha's own `PATH` — read once here, at construction, because
/// the worker has none.
fn on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join(name))
            .find(|c| c.is_file())
    })
}

/// A private directory holding the launcher script and the workers' stderr,
/// removed with the interpreter. `monty-pool` takes one binary path and
/// appends `subprocess`, so the confinement has to be an executable; it is
/// written here, mode 0700, by mecha alone.
#[derive(Debug)]
struct Launcher {
    dir: PathBuf,
    script: PathBuf,
    log: PathBuf,
}

impl Launcher {
    fn write(argv: &[String]) -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("mecha-monty-{}", uuid::Uuid::new_v4()));
        let mut builder = std::fs::DirBuilder::new();
        // Created 0700, never chmodded after: no window where it is open.
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&dir)
            .with_context(|| format!("creating {}", dir.display()))?;
        let script = dir.join("worker");
        let log = dir.join("worker.log");
        let mut body = String::from("#!/bin/sh\nexec");
        for a in argv {
            body.push(' ');
            body.push_str(&sh_quote(a));
        }
        body.push_str(" \"$@\" 2>>");
        body.push_str(&sh_quote(&log.display().to_string()));
        body.push('\n');
        std::fs::write(&script, body)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(Launcher { dir, script, log })
    }

    /// The last lines a worker wrote to stderr, for a refusal's message.
    /// Reads only the file's last 4 KiB, however long a worker has run.
    fn log_tail(&self) -> String {
        use std::io::{Read, Seek, SeekFrom};
        let mut text = String::new();
        if let Ok(mut f) = std::fs::File::open(&self.log) {
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            let _ = f.seek(SeekFrom::Start(len.saturating_sub(4096)));
            let mut bytes = Vec::new();
            let _ = f.read_to_end(&mut bytes);
            text = String::from_utf8_lossy(&bytes).into_owned();
        }
        let lines: Vec<&str> = text.lines().rev().take(5).collect();
        lines.into_iter().rev().collect::<Vec<_>>().join("\n")
    }
}

impl Drop for Launcher {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// How many programs one worker process runs before the pool retires it:
/// one. The pool serves every conversation in the process, so a worker
/// that ran a second program could run it for a different conversation,
/// with a different taint, owner-facing posture or trust context, inside
/// the process that had held the first one's state; a program that escaped
/// the interpreter once (Hack Monty round 1) would then be waiting for the
/// next one. Pinning workers to a conversation would keep reuse, but one
/// process per program is the stronger boundary and costs about 4 ms of
/// cold start per program (`CODE-MODE-DESIGN.md` §10, M1), against passes
/// and tool reads measured in tenths of a second (review of #765).
pub const PROGRAMS_PER_WORKER: u32 = 1;

/// Programs in `monty-pool` workers.
///
/// Field order is load-bearing: fields drop in declaration order, so the
/// pool (and its workers) goes before the launcher's directory is removed.
pub struct Monty {
    pool: Pool,
    repl: ReplConfig,
    backstops: Backstops,
    confinement: Confinement,
    /// What a program's [`Watchdog`] reads start times with: [`watchdog::PS`],
    /// or a test's stand-in.
    watchdog_ps: String,
    launcher: Launcher,
}

impl Monty {
    #[cfg(test)]
    pub(crate) fn fix_instant(&mut self, unix_seconds: i64) {
        self.repl.os_policy.datetime = monty_types::DateTimeSource::Fixed {
            unix_seconds,
            microsecond: 0,
        };
    }

    /// A pool of up to `max_workers` confined workers. Nothing is spawned
    /// until the first program (or [`Interpreter::preflight`]) needs one.
    pub async fn new(
        worker: &VerifiedWorker,
        confinement: &Confinement,
        backstops: Backstops,
        max_workers: usize,
    ) -> Result<Self> {
        // Hashed again here, so "verified" means "at this pool's start",
        // not whenever a `VerifiedWorker` was last made.
        let worker = super::worker::verify(worker.path())?;
        let launcher = Launcher::write(&confinement.argv(worker.path())?)?;
        let mut cfg = PoolConfig::subprocess(&launcher.script);
        cfg.min_processes = 0;
        cfg.max_processes = max_workers.max(1);
        // Unset by default, and the one deadline the pool enforces from
        // outside the worker: per protocol turn, so the program's own wall
        // clock (which spans turns) is this module's, below.
        cfg.request_timeout = Some(backstops.wall_clock);
        cfg.checkout_timeout = Some(Duration::from_secs(60));
        // One program per worker (`PROGRAMS_PER_WORKER`): a worker is never
        // handed back to serve another.
        cfg.max_checkouts_per_worker = Some(PROGRAMS_PER_WORKER);
        let pool = Pool::new(cfg)
            .await
            .map_err(|e| anyhow::anyhow!("starting the monty pool: {e}"))?;
        let limits = ResourceLimits::default()
            .max_feed_duration(backstops.wall_clock)
            .max_memory(backstops.max_memory)
            .max_recursion_depth(backstops.max_recursion_depth)
            // One above the backstop: this module counts suspensions itself
            // and kills the worker at the first one past the limit, so a
            // program cannot raise the pool's message and be believed. The
            // pool's own budget stays behind it, one call later.
            .max_suspensions(
                usize::try_from(backstops.max_suspensions.saturating_add(1)).unwrap_or(usize::MAX),
            );
        let repl = ReplConfig {
            limits: Some(limits),
            os_policy: OsPolicy {
                // Keep Python's naive arithmetic and UTC day boundaries.
                // The code tool labels this zone on the way out.
                timezone: monty_types::SandboxTimeZone::utc(),
                // A sleep goes to the host, which refuses it like any OsCall.
                sleep: SleepMode::CallHost,
                ..OsPolicy::default()
            },
            ..ReplConfig::default()
        };
        Ok(Monty {
            pool,
            repl,
            backstops,
            confinement: confinement.clone(),
            watchdog_ps: watchdog::PS.into(),
            launcher,
        })
    }
}

#[async_trait]
impl Interpreter for Monty {
    fn name(&self) -> &'static str {
        "monty"
    }

    /// A program that stops at a host call, so the live worker's
    /// confinement is read while it runs, and then finishes.
    async fn preflight(&self) -> Result<()> {
        let ran = async {
            let (mut p, step) = self
                .start("21 * probe()", &["probe".into()], CancellationToken::new())
                .await?;
            if !matches!(&step, Step::Call(c) if c.name == "probe") {
                bail!("a preflight program reached {step:?} instead of its call");
            }
            let pid = p.worker_pid().context("a preflight worker with no pid")?;
            // A refusal drops `p`, which kills the worker.
            self.confinement.check_live(pid)?;
            match p.resume(Value::from(2)).await? {
                Step::Done(Finished {
                    end: End::Complete { value: Some(v), .. },
                    ..
                }) if v == 42 => Ok(()),
                other => bail!("a preflight program ended {other:?}"),
            }
        };
        match tokio::time::timeout(Duration::from_secs(30), ran).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => bail!(
                "the monty worker does not run inside the sandbox: {e:#}{}; refusing to run \
                 programs unconfined",
                match self.launcher.log_tail() {
                    t if t.is_empty() => String::new(),
                    t => format!(" (worker stderr: {t})"),
                }
            ),
            Err(_) => bail!("the monty worker did not answer within 30 s inside the sandbox"),
        }
    }

    async fn start(
        &self,
        source: &str,
        externals: &[String],
        cancel: CancellationToken,
    ) -> Result<(Box<dyn Program>, Step)> {
        let files = FileTools::named(externals);
        self.start_with(source, externals, files, cancel).await
    }

    async fn start_with(
        &self,
        source: &str,
        externals: &[String],
        files: FileTools,
        cancel: CancellationToken,
    ) -> Result<(Box<dyn Program>, Step)> {
        self.start_with_page(source, externals, files, None, cancel)
            .await
    }

    async fn start_with_page(
        &self,
        source: &str,
        externals: &[String],
        files: FileTools,
        page: Option<super::Page>,
        cancel: CancellationToken,
    ) -> Result<(Box<dyn Program>, Step)> {
        for name in externals {
            if !registrable(name) {
                bail!("`{name}` cannot be registered as an external function");
            }
        }
        let started = Instant::now();
        let deadline = started + self.backstops.wall_clock;
        // A Stop while every worker is busy ends the program here, rather
        // than waiting out `checkout_timeout` (review of #765).
        let mut checkout = tokio::select! {
            c = self.pool.checkout(&self.repl) => Some(c.map_err(|e| anyhow::anyhow!("checking out a monty worker: {e}"))?),
            _ = cancel.cancelled() => None,
            _ = tokio::time::sleep_until(deadline) => bail!("no monty worker within the program's wall clock"),
        };
        // Before the worker runs a line: a refusal drops the checkout, which
        // kills the worker, and the program never starts. Raced against the
        // Stop and the wall clock as the checkout is, so a handshake slowed
        // by a starved fork cannot hold either (review of #772).
        let guarded = match &checkout {
            Some(co) if self.confinement.watchdog() => {
                Some(co.pid().context("a monty worker with no pid")?)
            }
            _ => None,
        };
        let watchdog = match guarded {
            Some(pid) => tokio::select! {
                w = Watchdog::arm(pid, std::process::id(), &self.watchdog_ps) => Some(w?),
                _ = cancel.cancelled() => {
                    checkout = None;
                    None
                }
                _ = tokio::time::sleep_until(deadline) => {
                    bail!("the monty worker's watchdog did not arm within the program's wall clock")
                }
            },
            None => None,
        };
        let cancelled_waiting = checkout.is_none();
        let externals: BTreeSet<String> = externals.iter().cloned().collect();
        let mut inputs: Vec<(String, MontyObject)> = externals
            .iter()
            .map(|n| (n.clone(), MontyObject::function(n.clone(), None)))
            .collect();
        if let Some(input) = page {
            inputs.push(("page".into(), MontyObject::string(input.page)));
            inputs.push(("page_text".into(), MontyObject::string(input.page_text)));
        }
        let mut program = MontyProgram::new(checkout, externals, self.backstops, started, cancel);
        // Only a tool the program was given, in the shape the shims need.
        program.files = FileTools {
            read: files.read && program.externals.contains("fs_read"),
            list: files.list && program.externals.contains("fs_list"),
        };
        program.watchdog = watchdog;
        let step = if cancelled_waiting {
            program.end(End::Cancelled, false).await
        } else {
            program
                .run(Req::Feed(source.to_string(), NamedValues::from(inputs)))
                .await?
        };
        Ok((Box::new(program), step))
    }
}

#[derive(Default)]
struct Printed {
    text: String,
    dropped: u64,
}

/// What the next protocol turn sends.
enum Req {
    Feed(String, NamedValues),
    Resume(ResumeValue),
    Undefined,
}

/// How a protocol turn came back.
enum Turned {
    Event(TurnEvent),
    Pool(PoolError),
    Deadline,
    Cancelled,
}

struct MontyProgram {
    /// `None` once the program is over: finished back to the pool, or
    /// dropped, which kills the worker.
    checkout: Option<Checkout>,
    externals: BTreeSet<String>,
    backstops: Backstops,
    printed: Arc<Mutex<Printed>>,
    started: Instant,
    deadline: Instant,
    cancel: CancellationToken,
    /// Every suspension the pool handed this program, refused or answered:
    /// the suspension backstop's count, kept by the host.
    suspensions: u64,
    /// A call is waiting on the host.
    pending: bool,
    /// A listing being answered through `fs_list`, between its calls.
    walk: Option<Walk>,
    /// Every directory this program has listed, by the path monty gave,
    /// with its names: a probe of a path in one answers from it, without
    /// listing the parent again (review of #811: `os.walk` and `isfile` per
    /// file was a listing per file). Each came through the gate already.
    listed: HashMap<String, Vec<String>>,
    /// Names held in `listed`; past [`SCAN_ENTRIES`] nothing more is kept.
    listed_names: usize,
    /// Which file tools answer the program's own file calls.
    files: FileTools,
    /// What ends the worker if mecha dies first, under Seatbelt. Dropped
    /// with the program, it runs until the worker has gone.
    watchdog: Option<Watchdog>,
}

impl MontyProgram {
    fn new(
        checkout: Option<Checkout>,
        externals: BTreeSet<String>,
        backstops: Backstops,
        started: Instant,
        cancel: CancellationToken,
    ) -> Self {
        MontyProgram {
            checkout,
            externals,
            backstops,
            printed: Arc::new(Mutex::new(Printed::default())),
            started,
            deadline: started + backstops.wall_clock,
            cancel,
            suspensions: 0,
            pending: false,
            walk: None,
            listed: HashMap::new(),
            listed_names: 0,
            files: FileTools::default(),
            watchdog: None,
        }
    }

    /// One protocol turn, bounded by the program's wall clock and its
    /// cancellation token. On cancel the turn gets the grace period to reach
    /// a boundary (so what it printed by then arrives); either way the
    /// caller then drops the checkout, which kills the worker.
    async fn turn(&mut self, req: Req) -> Turned {
        let Self {
            checkout,
            printed,
            deadline,
            cancel,
            backstops,
            ..
        } = self;
        let Some(co) = checkout.as_mut() else {
            return Turned::Pool(PoolError::Finished);
        };
        let sink = Arc::clone(printed);
        let cap = backstops.max_printed_bytes;
        let mut on_print = on_print_sync(move |_stream, text| {
            let mut p = sink.lock().unwrap_or_else(|e| e.into_inner());
            let room = cap.saturating_sub(p.text.len());
            if text.len() <= room {
                p.text.push_str(text);
            } else {
                let mut cut = room;
                while !text.is_char_boundary(cut) {
                    cut -= 1;
                }
                p.text.push_str(&text[..cut]);
                p.dropped += (text.len() - cut) as u64;
            }
        });
        let fut = async {
            match req {
                Req::Feed(src, inputs) => {
                    co.feed_with_cwd(src, inputs, vec![], Some(WORKSPACE), true, &mut on_print)
                        .await
                }
                Req::Resume(v) => co.resume(v, &mut on_print).await,
                Req::Undefined => {
                    co.resume_name_lookup(NameLookupResult::Undefined, &mut on_print)
                        .await
                }
            }
        };
        tokio::pin!(fut);
        tokio::select! {
            biased;
            r = &mut fut => match r {
                Ok(e) => Turned::Event(e),
                Err(e) => Turned::Pool(e),
            },
            _ = cancel.cancelled() => {
                let _ = tokio::time::timeout(backstops.cancel_grace, &mut fut).await;
                Turned::Cancelled
            }
            _ = tokio::time::sleep_until(*deadline) => Turned::Deadline,
        }
    }

    /// Drive the program until it calls a registered function or ends.
    async fn run(&mut self, mut req: Req) -> Result<Step> {
        loop {
            if self.cancel.is_cancelled() {
                return Ok(self.end(End::Cancelled, false).await);
            }
            if Instant::now() >= self.deadline {
                let b = Backstop::WallClock(self.backstops.wall_clock);
                return Ok(self.end(End::Backstop(b), false).await);
            }
            let event = match self.turn(req).await {
                Turned::Event(e) => e,
                Turned::Pool(e) => return self.failed(e).await,
                Turned::Deadline => {
                    let b = Backstop::WallClock(self.backstops.wall_clock);
                    return Ok(self.end(End::Backstop(b), false).await);
                }
                Turned::Cancelled => return Ok(self.end(End::Cancelled, false).await),
            };
            // The suspension backstop, counted here rather than believed from
            // a message: the first suspension past the limit kills the worker.
            if !matches!(
                event,
                TurnEvent::Complete(_) | TurnEvent::ResolveFutures { .. }
            ) {
                self.suspensions += 1;
                if self.suspensions > self.backstops.max_suspensions {
                    let b = Backstop::Suspensions(self.backstops.max_suspensions);
                    return Ok(self.end(End::Backstop(b), false).await);
                }
            }
            req = match event {
                TurnEvent::FunctionCall {
                    function_name,
                    args,
                    object_id,
                    ..
                } => {
                    // Registered functions are plain globals; a call routed to
                    // a host object, or under any other name, has no handler.
                    if object_id.is_some() || !self.externals.contains(&function_name) {
                        Req::Resume(ResumeValue::Error(MontyException::new(
                            ExcType::NameError,
                            Some(format!("name '{function_name}' is not defined")),
                        )))
                    } else {
                        match call_args(&args) {
                            Ok((args, kwargs)) => {
                                self.pending = true;
                                return Ok(Step::Call(ExternalCall {
                                    name: function_name,
                                    args,
                                    kwargs,
                                }));
                            }
                            Err(why) => Req::Resume(ResumeValue::Error(MontyException::new(
                                ExcType::TypeError,
                                Some(format!("{function_name}(): {why}")),
                            ))),
                        }
                    }
                }
                // Files, the environment, sleeps, imports: no handler, and a
                // refusal that says where the data is. Monty's own bare
                // `PermissionError: Permission denied: '/notes'` read as a
                // sandbox fault, and a model went probing paths (#791).
                // An unknown import is an `OsCall` too, and stays monty's own
                // `ModuleNotFoundError`, so `except ImportError:` still
                // catches it (review of #791).
                TurnEvent::OsCall { function_name, .. } if function_name == "import" => {
                    Req::Resume(ResumeValue::NotHandled)
                }
                // A program given `fs_read` may open a file to read its text:
                // `open` is answered with a handle, and every read of one
                // (`read`, `readlines`, `readline`, a `for` loop, a
                // `pathlib` `read_text`) arrives as a `Path.read_text` of the
                // whole file, which goes to `fs_read` as the program's own
                // call would, through the same guard, limits and taint. Any
                // other mode, and a program without `fs_read`, is refused
                // below. A program runs in `WORKSPACE`, so a relative path
                // arrives under it and goes to `fs_read` relative again, and
                // an absolute one (a spill file, a grant) goes as written:
                // rooted at `/`, the two could not be told apart, and M5's
                // `open()` of a spill file was read inside the workspace
                // (M4: `open()` was 24 of 43 raised programs).
                TurnEvent::OsCall {
                    function_name,
                    args,
                    ..
                } if self.files.read
                    && matches!(function_name.as_str(), "open" | "Path.read_text")
                    && args.args().next().and_then(os_path).is_some() =>
                {
                    let path = args.args().next().and_then(os_path).unwrap_or_default();
                    // The mode is the second positional or the `mode` keyword; a
                    // keyword is not in `args()`, and an absent one is `r`.
                    let mode = args
                        .kwargs()
                        .find(|(k, _)| k.as_str() == Some("mode"))
                        .map(|(_, v)| v)
                        .or_else(|| args.args().nth(1))
                        .map_or(Some("r"), |m| m.as_str());
                    let text_read = mode
                        .and_then(|m| m.parse::<FileMode>().ok())
                        .is_some_and(|m| m == FileMode::Read(false));
                    if function_name == "open" {
                        if text_read {
                            Req::Resume(ResumeValue::Return(MontyObject::file_handle(
                                MontyFileHandle {
                                    path,
                                    mode: FileMode::Read(false),
                                    position: 0,
                                },
                            )))
                        } else {
                            Req::Resume(ResumeValue::Error(MontyException::new(
                                ExcType::PermissionError,
                                Some(format!(
                                    "a program may open a file only to read its text, in mode \
                                     'r', and cannot write files or read bytes; reach data \
                                     through the functions it was given: {}",
                                    given_functions(&self.externals)
                                )),
                            )))
                        }
                    } else {
                        self.pending = true;
                        return Ok(Step::Call(ExternalCall {
                            name: "fs_read".to_string(),
                            args: Vec::new(),
                            kwargs: vec![(
                                "path".to_string(),
                                Value::String(workspace_path(&path)),
                            )],
                        }));
                    }
                }
                // A program given `fs_list` may list the workspace the way
                // Python does: `os.listdir` and `Path.iterdir` arrive as
                // `Path.iterdir`; `os.walk`, `os.scandir` and `Path.glob` and
                // `rglob` as one `Path.scan` of the subtree, which monty walks
                // or globs itself; `os.path.exists`, `isfile` and `isdir` as
                // `Path.exists`, `is_file` and `is_dir`. Each is answered by
                // `fs_list` calls (one per directory a scan reaches), so the
                // guard, the tool-read limit and the taint are the tool's, as
                // `open` is the read's (M5: 14 programs raised walking a tree).
                TurnEvent::OsCall {
                    function_name,
                    args,
                    ..
                } if self.files.list
                    && matches!(
                        function_name.as_str(),
                        "Path.iterdir"
                            | "Path.scan"
                            | "Path.exists"
                            | "Path.is_file"
                            | "Path.is_dir"
                    )
                    && args.args().next().and_then(os_path).is_some() =>
                {
                    let path = args.args().next().and_then(os_path).unwrap_or_default();
                    let (walk, dir) = match function_name.as_str() {
                        "Path.iterdir" => (Walk::List { dir: path.clone() }, path),
                        "Path.scan" => {
                            let max_depth = args
                                .kwargs()
                                .find(|(k, _)| k.as_str() == Some("max_depth"))
                                .and_then(|(_, v)| v.as_int())
                                .and_then(|d| u32::try_from(d).ok());
                            let walk = Walk::Scan {
                                root: path.clone(),
                                max_depth,
                                at: (String::new(), 0),
                                queue: VecDeque::new(),
                                entries: vec![ScanEntry {
                                    path: String::new(),
                                    info: DIRECTORY,
                                }],
                            };
                            (walk, path)
                        }
                        probe => match path.rsplit_once('/') {
                            Some((parent, name)) if !name.is_empty() && path != WORKSPACE => {
                                let parent = dir_key(if parent.is_empty() { "/" } else { parent });
                                if let Some(names) = self.listed.get(&parent) {
                                    let yes = probed(names, name, probe);
                                    req = Req::Resume(ResumeValue::Return(MontyObject::bool(yes)));
                                    continue;
                                }
                                let walk = Walk::Probe {
                                    parent: parent.clone(),
                                    name: name.to_string(),
                                    what: probe.to_string(),
                                };
                                (walk, parent)
                            }
                            // `/` and the workspace itself are directories
                            _ => {
                                let yes = probe != "Path.is_file";
                                req = Req::Resume(ResumeValue::Return(MontyObject::bool(yes)));
                                continue;
                            }
                        },
                    };
                    self.walk = Some(walk);
                    self.pending = true;
                    return Ok(Step::Call(list_call(&dir)));
                }
                TurnEvent::OsCall { .. } => Req::Resume(ResumeValue::Error(MontyException::new(
                    ExcType::PermissionError,
                    Some(os_refusal(&self.externals)),
                ))),
                TurnEvent::NameLookup { .. } => Req::Undefined,
                // Only an answer of `Future` creates one, and this host never
                // gives that answer.
                TurnEvent::ResolveFutures { .. } => {
                    self.checkout = None;
                    bail!("the monty worker asked to resolve futures this host never created");
                }
                TurnEvent::Complete(obj) => {
                    let value = to_json(obj.as_ref(), 0).ok();
                    let repr = obj.py_repr();
                    return Ok(self.end(End::Complete { value, repr }, true).await);
                }
            };
        }
    }

    /// A pool error, sorted: a backstop, the program's own uncaught
    /// exception, or the backend failing (`Err`).
    async fn failed(&mut self, e: PoolError) -> Result<Step> {
        match e {
            PoolError::Runtime(exc) => {
                let worker_gone = self.checkout.as_ref().is_none_or(|c| c.pid().is_none());
                if let Some(b) = self.backstop(&exc, worker_gone) {
                    return Ok(self.end(End::Backstop(b), false).await);
                }
                let raised = Raised {
                    exc_type: exc.exc_type().to_string(),
                    message: exc.message().map(str::to_string),
                    traceback: exc.to_string(),
                };
                Ok(self.end(End::Raised(raised), !worker_gone).await)
            }
            // The pool killed the worker at `request_timeout`.
            PoolError::Timeout { .. } => {
                let b = Backstop::WallClock(self.backstops.wall_clock);
                Ok(self.end(End::Backstop(b), false).await)
            }
            // The worker vanished mid-program: the sandbox's cgroup limit
            // (`[sandbox] memory_mb` below `max_memory`) SIGKILLs it before
            // monty's own check fires, or the program crashed it. Either way
            // the program brought it about, so it ends the program rather
            // than reading as the backend failing. A worker that announced
            // its own fatal error (version skew, say) is the backend's.
            PoolError::Crashed {
                status,
                cause: monty_pool::CrashCause::Vanished { .. },
            } => {
                #[cfg(unix)]
                let signal = status.and_then(|s| std::os::unix::process::ExitStatusExt::signal(&s));
                #[cfg(not(unix))]
                let signal: Option<i32> = {
                    let _ = status;
                    None
                };
                Ok(self
                    .end(End::Backstop(Backstop::WorkerKilled { signal }), false)
                    .await)
            }
            other => {
                self.checkout = None;
                bail!("the monty worker failed: {other}")
            }
        }
    }

    /// Whether an exception is a backstop rather than the program's own.
    /// A program can raise a built-in with any message, so a message alone
    /// is checked against what the host can see for itself: the clock for a
    /// time limit, a dead worker for the allocator's kill. The suspension
    /// budget never arrives here: [`Self::run`] counts it and kills first.
    /// The interpreter's own heap check is the one read from its message
    /// (which carries the configured limit), so a program that raises that
    /// message verbatim is misreported as the memory backstop — a
    /// misleading line, not a bypass, since it ends the program either way.
    fn backstop(&self, exc: &MontyException, worker_gone: bool) -> Option<Backstop> {
        let msg = exc.message().unwrap_or_default();
        let b = &self.backstops;
        match exc.exc_type() {
            ExcType::MemoryError
                if worker_gone
                    || (msg.starts_with("memory limit exceeded:")
                        && msg.ends_with(&format!("> {} bytes", b.max_memory))) =>
            {
                Some(Backstop::Memory(b.max_memory))
            }
            ExcType::TimeoutError
                if msg.contains("time limit exceeded")
                    && self.started.elapsed() >= b.wall_clock =>
            {
                Some(Backstop::WallClock(b.wall_clock))
            }
            _ => None,
        }
    }

    /// End the program: hand a clean worker back to the pool, or drop the
    /// checkout, which kills it — after a backstop the heap has no
    /// correctness guarantee, and a cancelled turn's state is unknowable.
    async fn end(&mut self, end: End, reusable: bool) -> Step {
        self.pending = false;
        if let Some(co) = self.checkout.take() {
            // The hand-back is a protocol turn too, so it is bounded: a
            // worker that does not reset within the grace period is dropped
            // with the timed-out future, which kills it (review of #765).
            if reusable {
                let _ = tokio::time::timeout(self.backstops.cancel_grace, co.finish()).await;
            }
        }
        let p = self.printed.lock().unwrap_or_else(|e| e.into_inner());
        Step::Done(Finished {
            printed: p.text.clone(),
            printed_dropped: p.dropped,
            end,
        })
    }

    fn take_pending(&mut self) -> Result<()> {
        if self.checkout.is_none() {
            bail!("this program is over");
        }
        if !std::mem::take(&mut self.pending) {
            bail!("this program is not waiting on a call");
        }
        Ok(())
    }
}

#[async_trait]
impl Program for MontyProgram {
    async fn resume(&mut self, value: Value) -> Result<Step> {
        if let Some(walk) = self.walk.take() {
            self.take_pending()?;
            if let Some(names) = names_of(&value) {
                // A directory listed again replaces its entry, and its count.
                let key = dir_key(&walk.listed_dir());
                let held = self.listed.get(&key).map_or(0, Vec::len);
                if self.listed_names - held + names.len() <= SCAN_ENTRIES {
                    self.listed_names = self.listed_names - held + names.len();
                    let names = names.into_iter().map(str::to_string).collect();
                    self.listed.insert(key, names);
                }
            }
            return match walk.answer(&value) {
                // A scan's listings go straight back to the host, past the
                // checks `run` makes per event, so the wall clock is read here.
                Walked::Next(..) if Instant::now() >= self.deadline => {
                    let b = Backstop::WallClock(self.backstops.wall_clock);
                    Ok(self.end(End::Backstop(b), false).await)
                }
                Walked::Next(walk, dir) => {
                    self.walk = Some(walk);
                    self.pending = true;
                    Ok(Step::Call(list_call(&dir)))
                }
                Walked::Reply(obj) => self.run(Req::Resume(ResumeValue::Return(obj))).await,
                Walked::Fail(why) => {
                    let exc = MontyException::new(ExcType::RuntimeError, Some(why));
                    self.run(Req::Resume(ResumeValue::Error(exc))).await
                }
            };
        }
        // Converted before the pending call is taken, so a host value that
        // cannot cross leaves the call still answerable.
        let obj = from_json(&value, 0)?;
        self.take_pending()?;
        self.run(Req::Resume(ResumeValue::Return(obj))).await
    }

    async fn raise(&mut self, raise: HostRaise) -> Result<Step> {
        // A probe whose parent cannot be listed is a path that is not there,
        // as `os.path.exists` says of one it cannot reach. Only `fs_list`
        // running and failing: a refusal by the gate (a hook, a denial, a
        // policy), a spent limit or a stop still raises, or a denied or
        // stopped probe would read as a missing file.
        let walk = self.walk.take();
        let failed = format!("{} {}", Tag::ToolError.prefix(), ran_and_failed("fs_list"));
        if matches!(walk, Some(Walk::Probe { .. })) && raise.message.starts_with(&failed) {
            self.take_pending()?;
            let no = MontyObject::bool(false);
            return self.run(Req::Resume(ResumeValue::Return(no))).await;
        }
        self.take_pending()?;
        let exc = match raise.exc {
            Builtin::RuntimeError => ExcType::RuntimeError,
            Builtin::ValueError => ExcType::ValueError,
            Builtin::TypeError => ExcType::TypeError,
            Builtin::KeyError => ExcType::KeyError,
            Builtin::IndexError => ExcType::IndexError,
            Builtin::PermissionError => ExcType::PermissionError,
        };
        let exc = MontyException::new(exc, Some(raise.message));
        self.run(Req::Resume(ResumeValue::Error(exc))).await
    }

    /// The pool's child: the sandbox's launcher, whose process group (it
    /// starts a new session) holds the worker.
    fn worker_pid(&self) -> Option<u32> {
        self.checkout.as_ref().and_then(Checkout::pid)
    }
}

/// The functions a program was given, by name: the first 32, then a count.
fn given_functions(externals: &BTreeSet<String>) -> String {
    const SHOWN: usize = 32;
    let given: Vec<&str> = externals.iter().map(String::as_str).take(SHOWN).collect();
    let more = externals.len().saturating_sub(SHOWN);
    let mut out = if given.is_empty() {
        "none".to_string()
    } else {
        given.join(", ")
    };
    if more > 0 {
        out.push_str(&format!(", and {more} more"));
    }
    out
}

/// What a program that reached for the operating system is told: it has no
/// files, environment, network or sleep, and the functions it was given are
/// the way to its data. Their names are the program's own externals, so the
/// backend names no tool. The file functions lead, when the program has
/// them: listed alphabetically they came after `docs__*`, `document_read` and
/// `find`, and `open()` was how 19 of 27 first programs failed in M2.
fn os_refusal(externals: &BTreeSet<String>) -> String {
    let files = match (externals.contains("fs_read"), externals.contains("fs_list")) {
        (true, true) => {
            "read a file with fs_read(path=...), which returns its text as a str, and list a \
             directory with fs_list(path=...); "
        }
        (true, false) => "read a file with fs_read(path=...), which returns its text as a str; ",
        _ => "",
    };
    format!(
        "a program has no files, environment, network or sleep; {files}reach data through \
         the functions it was given: {}",
        given_functions(externals)
    )
}

/// Nesting deeper than this does not cross the boundary either way.
const MAX_DEPTH: usize = super::VALUE_DEPTH;

/// The directory a program runs in, as monty sees it: not a real path, so
/// that a relative path arrives under it and an absolute one does not. Its
/// name is what `os.getcwd()` would say, were `os` not refused.
const WORKSPACE: &str = "/.mecha-workspace";

/// A path monty resolved, as `fs_read` takes it: under [`WORKSPACE`],
/// relative to the run's workspace; anything else, as written.
fn workspace_path(path: &str) -> String {
    match path.strip_prefix(WORKSPACE) {
        Some("") => ".".to_string(),
        Some(rest) if rest.starts_with('/') => rest[1..].to_string(),
        _ => path.to_string(),
    }
}

/// What a directory is, to a scan.
const DIRECTORY: EntryInfo = EntryInfo {
    is_dir: true,
    is_file: false,
    is_symlink: false,
};

/// A listing answered through `fs_list`: one call, or for a scan, one per
/// directory it reaches, before the program resumes.
enum Walk {
    /// `Path.iterdir`: the entries' paths, under `dir` as monty gave it.
    List { dir: String },
    /// `Path.exists`, `is_file` or `is_dir`, from the parent's listing.
    Probe {
        parent: String,
        name: String,
        what: String,
    },
    /// `Path.scan`: the tree under `root` to `max_depth`, breadth first;
    /// `at` is the directory (relative to `root`, and its depth) just listed.
    Scan {
        root: String,
        max_depth: Option<u32>,
        at: (String, u32),
        queue: VecDeque<(String, u32)>,
        entries: Vec<ScanEntry>,
    },
}

/// What one `fs_list` answer does to a walk.
enum Walked {
    /// List this directory next.
    Next(Walk, String),
    /// The OS call's answer.
    Reply(MontyObject),
    /// The answer was not a listing.
    Fail(String),
}

impl Walk {
    /// The directory the call now waiting listed, as monty gave its path.
    fn listed_dir(&self) -> String {
        match self {
            Walk::List { dir } => dir.clone(),
            Walk::Probe { parent, .. } => parent.clone(),
            Walk::Scan { root, at, .. } => join(root, &at.0),
        }
    }

    fn answer(self, value: &Value) -> Walked {
        let Some(names) = names_of(value) else {
            return Walked::Fail("`fs_list` did not return a list of names".to_string());
        };
        match self {
            // As `Path(dir).iterdir()` names them: relative when `dir` was,
            // so they read as a scan's do and never show `WORKSPACE`.
            Walk::List { dir } => Walked::Reply(MontyObject::list(names.iter().map(|n| {
                let path = join(&dir, n.trim_end_matches('/'));
                MontyObject::path(match workspace_path(&path) {
                    p if p.starts_with('/') => p,
                    p => p.trim_start_matches("./").to_string(),
                })
            }))),
            Walk::Probe { name, what, .. } => {
                Walked::Reply(MontyObject::bool(probed(&names, &name, &what)))
            }
            Walk::Scan {
                root,
                max_depth,
                at: (rel, depth),
                mut queue,
                mut entries,
            } => {
                let within = |d: u32| max_depth.is_none_or(|m| d <= m);
                for n in &names {
                    let is_dir = n.ends_with('/');
                    let child = join(&rel, n.trim_end_matches('/'));
                    let child = child.trim_start_matches('/').to_string();
                    if within(depth + 1) {
                        entries.push(ScanEntry {
                            path: child.clone(),
                            info: EntryInfo {
                                is_dir,
                                is_file: !is_dir,
                                is_symlink: false,
                            },
                        });
                    }
                    if is_dir && max_depth.is_none_or(|m| depth + 1 < m) {
                        queue.push_back((child, depth + 1));
                    }
                }
                // Bounded as the host's own helpers are: the byte pool sees
                // each listing's text, not the entries built from them.
                if entries.len() > SCAN_ENTRIES {
                    return Walked::Fail(format!(
                        "{} pieces: a scan of `{}` would return more than {SCAN_ENTRIES} \
                         entries; walk a smaller directory",
                        Tag::LimitError.prefix(),
                        workspace_path(&root)
                    ));
                }
                match queue.pop_front() {
                    Some(next) => {
                        let dir = join(&root, &next.0);
                        let walk = Walk::Scan {
                            root,
                            max_depth,
                            at: next,
                            queue,
                            entries,
                        };
                        Walked::Next(walk, dir)
                    }
                    None => Walked::Reply(scan_reply(entries)),
                }
            }
        }
    }
}

/// The entries one scan may return, and the names a program's listings may
/// keep: the host helpers' `PIECES`, for the same reason.
const SCAN_ENTRIES: usize = 1 << 17;

/// A listing's names, when the answer is one.
fn names_of(value: &Value) -> Option<Vec<&str>> {
    value
        .as_array()?
        .iter()
        .map(|n| n.as_str())
        .collect::<Option<Vec<&str>>>()
}

/// A probe's answer from its parent's names (a directory's end in `/`).
fn probed<S: AsRef<str>>(names: &[S], name: &str, what: &str) -> bool {
    let found = names
        .iter()
        .map(AsRef::as_ref)
        .find(|n| n.trim_end_matches('/') == name);
    let is_dir = found.is_some_and(|n| n.ends_with('/'));
    match what {
        "Path.is_dir" => is_dir,
        "Path.is_file" => found.is_some() && !is_dir,
        _ => found.is_some(),
    }
}

/// A directory's path as a key: no trailing slash, `/` for the root.
fn dir_key(path: &str) -> String {
    match path.trim_end_matches('/') {
        "" => "/".to_string(),
        p => p.to_string(),
    }
}

/// `dir/name`, without doubling a slash.
fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() || dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// The `fs_list` call that lists `dir`, a path as monty resolved it.
fn list_call(dir: &str) -> ExternalCall {
    ExternalCall {
        name: "fs_list".to_string(),
        args: Vec::new(),
        kwargs: vec![("path".to_string(), Value::String(workspace_path(dir)))],
    }
}

/// The path an OS call was given. Monty hands a `PosixPath`, resolved against
/// the program's directory, whose repr is `PosixPath('<the path>')` with no
/// escaping, which the worker test holds for 1.7.0 with a path that has a
/// quote in it.
fn os_path(o: ObjectRef<'_>) -> Option<String> {
    if o.type_name() != "PosixPath" {
        return None;
    }
    o.py_repr()
        .strip_prefix("PosixPath('")?
        .strip_suffix("')")
        .map(str::to_string)
}

/// A call's positional and keyword arguments, as JSON.
type Args = (Vec<Value>, Vec<(String, Value)>);

fn call_args(args: &CallArgs) -> std::result::Result<Args, String> {
    let positional = args
        .args()
        .enumerate()
        .map(|(i, a)| to_json(a, 0).map_err(|t| format!("argument {} is {t}", i + 1)))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let keyword = args
        .kwargs()
        .map(|(k, v)| {
            let k = k
                .as_str()
                .ok_or("a keyword that is not a string")?
                .to_string();
            let v = to_json(v, 0).map_err(|t| format!("argument `{k}` is {t}"))?;
            Ok((k, v))
        })
        .collect::<std::result::Result<Vec<_>, String>>()?;
    Ok((positional, keyword))
}

/// A program value as JSON, or a description of why it has none ("a set").
fn to_json(o: ObjectRef<'_>, depth: usize) -> std::result::Result<Value, String> {
    if depth > MAX_DEPTH {
        return Err(format!("nested deeper than {MAX_DEPTH}"));
    }
    let t = o.type_name();
    let unsupported = || format!("a {t}, which has no JSON form");
    match t {
        "NoneType" => Ok(Value::Null),
        "bool" => o.as_bool().map(Value::Bool).ok_or_else(unsupported),
        "int" => o
            .as_int()
            .map(Value::from)
            .ok_or_else(|| "an int too large for 64 bits".into()),
        "float" => o
            .as_float()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .ok_or_else(|| "a float that is not finite".into()),
        "str" => o
            .as_str()
            .map(|s| Value::String(s.to_string()))
            .ok_or_else(unsupported),
        "list" | "tuple" => o
            .items()
            .ok_or_else(unsupported)?
            .into_iter()
            .map(|i| to_json(i, depth + 1))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map(Value::Array),
        "dict" => {
            let mut m = serde_json::Map::new();
            for (k, v) in o.pairs().ok_or_else(unsupported)? {
                let k = k.as_str().ok_or("a dict with a key that is not a string")?;
                m.insert(k.to_string(), to_json(v, depth + 1)?);
            }
            Ok(Value::Object(m))
        }
        _ => Err(unsupported()),
    }
}

fn from_json(v: &Value, depth: usize) -> Result<MontyObject> {
    if depth > MAX_DEPTH {
        bail!("a host value nested deeper than {MAX_DEPTH}");
    }
    Ok(match v {
        Value::Null => MontyObject::none(),
        Value::Bool(b) => MontyObject::bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => MontyObject::int(i),
            None => MontyObject::float(n.as_f64().context("a number with no float form")?),
        },
        Value::String(s) => MontyObject::string(s.clone()),
        Value::Array(a) => MontyObject::list(
            a.iter()
                .map(|x| from_json(x, depth + 1))
                .collect::<Result<Vec<_>>>()?,
        ),
        Value::Object(m) => MontyObject::dict(
            m.iter()
                .map(|(k, x)| Ok((MontyObject::string(k.clone()), from_json(x, depth + 1)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// The integration tests' process helpers (`/proc`, libproc), shared so the
/// unit tests below ask the kernel the same way.
#[cfg(test)]
use super::test_process;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::SandboxConfig;

    use super::test_process as process;

    fn sandbox(kind: Backend) -> Sandbox {
        Sandbox::new(SandboxConfig {
            kind,
            ..Default::default()
        })
    }

    /// The pinned worker for the tests that drive this module's internals:
    /// `MECHA_MONTY_WORKER`, or fetched with `MECHA_TEST_FETCH_MONTY=1` (as
    /// CI does). A skip otherwise, and a failure under
    /// `MECHA_TEST_REQUIRE_BACKENDS=1`.
    async fn worker_for_tests() -> Option<VerifiedWorker> {
        let found = if let Some(p) = std::env::var_os("MECHA_MONTY_WORKER") {
            super::super::worker::verify(Path::new(&p)).ok()
        } else if std::env::var_os("MECHA_TEST_FETCH_MONTY").is_some() {
            let home = std::env::temp_dir().join("mecha-test-monty-home");
            super::super::worker::ensure(&home, &mut |_| {}).await.ok()
        } else {
            None
        };
        // bwrap on Linux, Seatbelt on a Mac: the platform's confinement.
        let confined = Confinement::for_sandbox(&sandbox(Backend::Bwrap)).is_ok();
        if found.is_none() || !confined {
            assert!(
                std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none(),
                "the pinned monty worker or its sandbox is unavailable, and MECHA_TEST_REQUIRE_BACKENDS is set"
            );
            eprintln!("SKIPPED: the pinned monty worker or its sandbox is unavailable");
            return None;
        }
        found
    }

    /// The hand-back is a protocol turn too. A worker stopped after it sent
    /// `Complete` and before it answered the pool's `Reset` must not hold the
    /// caller for `request_timeout` (600 s): the hand-back is bounded by the
    /// grace period, and the worker is killed with the dropped future
    /// (review of #765). Driven through this module's internals, because the
    /// window between `Complete` and the hand-back is too narrow to hit from
    /// outside.
    #[tokio::test]
    async fn a_worker_stopped_before_its_hand_back_does_not_hold_the_caller() {
        let Some(w) = worker_for_tests().await else {
            return;
        };
        let backstops = Backstops {
            cancel_grace: Duration::from_secs(1),
            ..Backstops::default()
        };
        let conf = Confinement::for_sandbox(&sandbox(Backend::Bwrap)).unwrap();
        let interp = Monty::new(&w, &conf, backstops, 1).await.unwrap();
        let co = interp.pool.checkout(&interp.repl).await.unwrap();
        let launcher = co.pid().unwrap();
        let mut p = MontyProgram::new(
            Some(co),
            BTreeSet::new(),
            backstops,
            Instant::now(),
            CancellationToken::new(),
        );
        let feed = Req::Feed("1".into(), NamedValues::from(Vec::new()));
        assert!(matches!(
            p.turn(feed).await,
            Turned::Event(TurnEvent::Complete(_))
        ));
        let tree = process::tree(launcher);
        for pid in &tree {
            // SAFETY: plain signal syscalls on processes this test's pool spawned.
            unsafe { libc::kill(*pid as i32, libc::SIGSTOP) };
        }
        // A stop is pending until the kernel delivers it; wait until every
        // process reads stopped, so the hand-back below cannot be answered.
        let stopped = |pid: &u32| process::state(*pid) == Some(process::State::Stopped);
        for _ in 0..100 {
            if tree.iter().all(stopped) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            tree.iter().all(stopped),
            "the worker never stopped: {tree:?}"
        );
        let t = Instant::now();
        let step = tokio::time::timeout(
            Duration::from_secs(30),
            p.end(
                End::Complete {
                    value: None,
                    repr: "1".into(),
                },
                true,
            ),
        )
        .await
        .expect("a stopped worker held the hand-back past the grace period");
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
        assert!(matches!(step, Step::Done(_)));
        // Killed, not left stopped and checked out. Under bwrap the inner
        // process goes by its parent-death signal, a beat after the outer.
        for _ in 0..50 {
            if tree.iter().all(|p| process::is_gone(*p)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        for pid in tree {
            assert!(
                process::is_gone(pid),
                "process {pid} outlived its hand-back: {:?}",
                process::state(pid)
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn every_backend_but_bwrap_refuses_to_confine_a_worker() {
        for kind in [
            Backend::None,
            Backend::Docker,
            Backend::Landlock,
            Backend::Seatbelt,
        ] {
            assert!(
                Confinement::for_sandbox(&sandbox(kind)).is_err(),
                "{kind:?}"
            );
        }
    }

    /// On a Mac the worker's confinement is Seatbelt whatever `[sandbox]`
    /// names: `shell`'s table never chooses it, and no value runs it bare.
    #[cfg(target_os = "macos")]
    #[test]
    fn on_a_mac_every_sandbox_kind_gives_the_worker_seatbelt() {
        for kind in [
            Backend::None,
            Backend::Bwrap,
            Backend::Docker,
            Backend::Landlock,
            Backend::Seatbelt,
        ] {
            assert!(
                matches!(
                    Confinement::for_sandbox(&sandbox(kind)),
                    Ok(Confinement::Seatbelt { .. })
                ),
                "{kind:?}"
            );
        }
    }

    /// Off a Mac, Seatbelt refuses by name rather than standing in for bwrap.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn seatbelt_refuses_off_a_mac() {
        let err = Confinement::seatbelt().unwrap_err().to_string();
        assert!(err.contains("macOS"), "{err}");
    }

    /// The Seatbelt argv clears the environment ahead of `sandbox-exec`, and
    /// hands it the worker's own profile and the worker, nothing more.
    #[test]
    fn the_seatbelt_worker_starts_behind_env_i_under_its_own_profile() {
        let argv = Confinement::seatbelt_at("/usr/bin/sandbox-exec")
            .argv(Path::new("/opt/m/monty"))
            .unwrap();
        let profile = crate::sandbox::seatbelt::worker_profile(Path::new("/opt/m/monty")).unwrap();
        assert_eq!(
            argv,
            vec![
                "/usr/bin/env".to_string(),
                "-i".into(),
                "/usr/bin/sandbox-exec".into(),
                "-p".into(),
                profile,
                "/opt/m/monty".into(),
            ]
        );
        assert!(Confinement::seatbelt_at("/x")
            .argv(Path::new("relative"))
            .is_err());
    }

    /// The worker's argv binds its binary and nothing else, unshares the
    /// network with everything, and clears the environment.
    #[test]
    fn the_worker_sees_its_binary_and_nothing_else() {
        let argv = Confinement::bwrap_at("/usr/bin/bwrap")
            .argv(Path::new("/opt/m/monty"))
            .unwrap();
        let binds: Vec<_> = argv
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                a.contains("bind")
                    || a.as_str() == "--proc"
                    || a.as_str() == "--dev"
                    || a.as_str() == "--tmpfs"
            })
            .map(|(i, a)| (a.as_str(), argv[i + 1].as_str()))
            .collect();
        assert_eq!(binds, vec![("--ro-bind", "/opt/m/monty")]);
        for flag in [
            "--unshare-all",
            "--clearenv",
            "--die-with-parent",
            "--disable-userns",
        ] {
            assert!(
                argv.iter().any(|a| a == flag),
                "{flag} missing from {argv:?}"
            );
        }
        assert!(!argv.iter().any(|a| a == "--share-net"));
        assert_eq!(argv.last().map(String::as_str), Some("/monty"));
    }

    #[test]
    fn the_launcher_quotes_every_argument() {
        let l = Launcher::write(&["/x/b'w rap".into(), "--ro-bind".into()]).unwrap();
        let body = std::fs::read_to_string(&l.script).unwrap();
        assert!(
            body.starts_with("#!/bin/sh\nexec '/x/b'\\''w rap' '--ro-bind' \"$@\" 2>>'"),
            "{body}"
        );
        let dir = l.dir.clone();
        drop(l);
        assert!(
            !dir.exists(),
            "the private directory outlived the interpreter"
        );
    }

    /// The gate that decides whether the guard exists at all (review of
    /// #772): a Seatbelt program arms a watchdog and a bwrap one does not,
    /// and either launcher is the bare `exec` it always was.
    #[test]
    fn only_seatbelt_arms_a_watchdog() {
        let seatbelt = Confinement::seatbelt_at(SANDBOX_EXEC);
        let bwrap = Confinement::bwrap_at("/usr/bin/bwrap");
        assert!(seatbelt.watchdog());
        assert!(!bwrap.watchdog());
        let worker = Path::new("/x/monty");
        for c in [&seatbelt, &bwrap] {
            let l = Launcher::write(&c.argv(worker).unwrap()).unwrap();
            let body = std::fs::read_to_string(&l.script).unwrap();
            assert!(body.starts_with("#!/bin/sh\nexec "), "{body}");
            assert!(!body.contains("lstart") && !body.contains("kill"), "{body}");
        }
    }

    /// The processes now running whose arguments name `needle`: pid, parent
    /// and process group. `ps ax` is spelled the BSD way, which both
    /// platforms' `ps` read.
    fn processes_naming(needle: &str) -> Vec<(u32, u32, i32)> {
        let out = std::process::Command::new(super::watchdog::PS)
            .args(["ax", "-o", "pid=,ppid=,pgid=,args="])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.contains(needle))
            .filter_map(|l| {
                let mut f = l.split_whitespace();
                Some((
                    f.next()?.parse().ok()?,
                    f.next()?.parse().ok()?,
                    f.next()?.parse().ok()?,
                ))
            })
            .collect()
    }

    /// A program under Seatbelt arms its watchdog before it runs, as this
    /// process's child in a group of its own, and the watchdog is gone once
    /// the program's worker is; a bwrap program arms none. Seatbelt is
    /// stood in for by a `sandbox-exec` that only `exec`s the worker, so this
    /// runs off a Mac too, with the worker unconfined (a test, never a run).
    #[tokio::test]
    async fn a_seatbelt_program_is_watched_and_a_bwrap_one_is_not() {
        let Some(w) = worker_for_tests().await else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("mecha-fake-sbx-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let fake = dir.join("sandbox-exec");
        std::fs::write(&fake, "#!/bin/sh\nshift 2\nexec \"$@\"\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let me = std::process::id();
        for (conf, watched) in [
            (Confinement::seatbelt_at(&fake), true),
            (
                Confinement::for_sandbox(&sandbox(Backend::Bwrap)).unwrap(),
                false,
            ),
        ] {
            if !watched && cfg!(target_os = "macos") {
                // A Mac has no bwrap; its half of the gate is the test above.
                continue;
            }
            let interp = Monty::new(&w, &conf, Backstops::default(), 1)
                .await
                .unwrap();
            let (program, step) = interp
                .start("hold()\n1", &["hold".into()], CancellationToken::new())
                .await
                .unwrap();
            assert!(matches!(step, Step::Call(_)), "{step:?}");
            let worker = program.worker_pid().unwrap();
            let dogs = processes_naming(&format!("mecha-watchdog {worker} {me}"));
            if !watched {
                assert!(
                    dogs.is_empty(),
                    "a bwrap program armed a watchdog: {dogs:?}"
                );
                continue;
            }
            let [(dog, parent, group)] = dogs[..] else {
                panic!("not one watchdog over worker {worker}: {dogs:?}")
            };
            assert_eq!(parent, me, "the watchdog is this process's child");
            assert_eq!(group, dog as i32, "the watchdog leads its own group");
            // SAFETY: a plain query of this process.
            assert_ne!(group, unsafe { libc::getpgrp() });
            // Dropping the program kills the worker, and the loop follows it.
            drop(program);
            let t = std::time::Instant::now();
            while !test_process::is_gone(dog) && t.elapsed() < Duration::from_secs(5) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(
                test_process::is_gone(dog),
                "the watchdog outlived its worker"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Seatbelt interpreter whose watchdog's handshake hangs: Seatbelt
    /// stood in for as above, and a `ps` that records its pid in the
    /// returned file and then never answers.
    async fn hung_handshake(w: &VerifiedWorker, backstops: Backstops) -> (Monty, PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("mecha-fake-sbx-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let (fake, ps, pids) = (dir.join("sandbox-exec"), dir.join("ps"), dir.join("pids"));
        std::fs::write(&fake, "#!/bin/sh\nshift 2\nexec \"$@\"\n").unwrap();
        std::fs::write(
            &ps,
            format!(
                "#!/bin/sh\necho $$ >>{}\nexec /bin/sleep 300\n",
                sh_quote(&pids.display().to_string())
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            for f in [&fake, &ps] {
                std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        let mut interp = Monty::new(w, &Confinement::seatbelt_at(&fake), backstops, 1)
            .await
            .unwrap();
        interp.watchdog_ps = ps.display().to_string();
        (interp, dir, pids)
    }

    /// The hung `ps` a handshake recorded, once there is one.
    fn hung_pid(pids: &Path) -> Option<u32> {
        std::fs::read_to_string(pids)
            .ok()?
            .lines()
            .find_map(|l| l.trim().parse().ok())
    }

    /// Whether the group kill reached the hung `ps` within 10 s: gone, or a
    /// `SIGKILL` pending. Killed here if not, so a failing test leaves nothing
    /// behind, and the error says what it was last seen doing.
    async fn hung_ps_gone(pid: u32) -> Result<(), String> {
        // Killed is the claim, gone or a `SIGKILL` pending: how soon the
        // kernel finishes it is the scheduler's (see `watchdog`'s own test).
        let t = std::time::Instant::now();
        let mut seen = String::new();
        while !test_process::is_killed(pid) && t.elapsed() < Duration::from_secs(10) {
            seen = format!(
                "{:?}, stat {:?}",
                test_process::state(pid),
                test_process::stat_line(pid)
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if test_process::is_killed(pid) {
            return Ok(());
        }
        let left = format!("last seen as {seen}");
        // SAFETY: a plain signal to the stand-in this test started.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        Err(left)
    }

    /// A Stop during the watchdog's handshake ends the program `Cancelled`
    /// at once, as a Stop while waiting for a worker does, rather than
    /// waiting out the handshake, and the abandoned handshake's hung `ps`
    /// goes with it (reviews of #772 and #780). The Stop is sent once the
    /// stand-in has recorded its pid, so it lands in the handshake and not
    /// in the checkout before it, however long the worker takes to spawn.
    #[tokio::test]
    async fn a_stop_during_the_watchdogs_handshake_ends_the_program() {
        let Some(w) = worker_for_tests().await else {
            return;
        };
        let (interp, dir, pids) = hung_handshake(&w, Backstops::default()).await;
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let in_handshake = pids.clone();
        let stopper = tokio::spawn(async move {
            let t = std::time::Instant::now();
            while hung_pid(&in_handshake).is_none() && t.elapsed() < Duration::from_secs(60) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            stop.cancel();
            std::time::Instant::now()
        });
        let (_program, step) = interp.start("1", &[], cancel).await.unwrap();
        let returned = std::time::Instant::now();
        let stopped = stopper.await.unwrap();
        let hung = hung_pid(&pids).expect("the handshake never reached its ps");
        assert!(
            matches!(&step, Step::Done(f) if f.end == End::Cancelled),
            "{step:?}"
        );
        assert!(
            returned.duration_since(stopped) < Duration::from_secs(3),
            "the Stop waited out the handshake: {:?}",
            returned.duration_since(stopped)
        );
        if let Err(left) = hung_ps_gone(hung).await {
            panic!("the abandoned handshake's ps outlived the Stop: {left}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A handshake still hanging when the program's wall clock runs out
    /// refuses the program, by a message apart from the checkout's own
    /// deadline, and its hung `ps` goes with it (review of #780).
    #[tokio::test]
    async fn a_handshake_past_the_wall_clock_refuses_the_program() {
        let Some(w) = worker_for_tests().await else {
            return;
        };
        let backstops = Backstops {
            wall_clock: Duration::from_secs(4),
            ..Backstops::default()
        };
        let (interp, dir, pids) = hung_handshake(&w, backstops).await;
        let e = interp
            .start("1", &[], CancellationToken::new())
            .await
            .err()
            .expect("a program ran with no watchdog armed");
        assert!(
            format!("{e:#}").contains("watchdog did not arm within the program's wall clock"),
            "{e:#}"
        );
        let hung = hung_pid(&pids).expect("the handshake never reached its ps");
        if let Err(left) = hung_ps_gone(hung).await {
            panic!("the abandoned handshake's ps outlived the refusal: {left}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn values_cross_as_json_and_nothing_else_does() {
        let v = serde_json::json!({"a": [1, 2.5, "x", null, true], "b": {"c": -3}});
        let o = from_json(&v, 0).unwrap();
        assert_eq!(to_json(o.as_ref(), 0).unwrap(), v);
        let set = MontyObject::set([MontyObject::int(1)]);
        assert!(to_json(set.as_ref(), 0).unwrap_err().contains("a set"));
        let bytes = MontyObject::bytes(b"x".to_vec());
        assert!(to_json(bytes.as_ref(), 0).is_err());
    }
}
