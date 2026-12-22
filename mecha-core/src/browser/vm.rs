//! The browser's wall on a Mac: a Linux VM with no network device, one per
//! run, from Apple's `container` (`BROWSER-DESIGN.md` §12, BRM1).
//!
//! **Every base and every download is pinned.** The `container` CLI by
//! path and version, the VM's kernel by the sha256 of its file, its init
//! image by digest, and the browser's image by the hash of what it is built
//! from: base images by digest, Chrome for Testing (BRM3) and its
//! spellcheck dictionary by sha256, and the inside program from the same
//! sources mecha-core compiles (`super::inside`). **Not pinned: the Debian
//! packages Chrome links** (`apt-get install` resolves names against the
//! archive, signed but live), so two builds of one tag can differ in those
//! libraries; the tag names what was asked for, not every byte that came.
//!
//! **One VM per run, reaped by name.** A killed `container run` client
//! leaves its VM running (research M-C9), so each VM is named for its run
//! and labelled with its owner's pid and that process's start time. The
//! sweep deletes a VM only when its owner is provably gone, and leaves and
//! reports one it cannot read.
//!
//! The arguments, the sweep's decision and the image's build context are
//! pure and tested on every platform; running any of them is macOS only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::inside::{Inside, INSIDE_ENV};

/// The `container` release this is measured against (§12.2).
pub const CONTAINER_VERSION: &str = "1.8.0";
/// Where an administrator's install puts it: Apple's package, then
/// Homebrew's. Never `PATH`.
pub const CONTAINER_PATHS: [&str; 2] = ["/usr/local/bin/container", "/opt/homebrew/bin/container"];
/// The kernel `container` 1.8.0 installs as its default, identified by its
/// own bytes: Kata 4.3.1's `vmlinux-6.18.56-208-debug`.
pub const KERNEL_NAME: &str = "vmlinux-6.18.56-208-debug";
pub const KERNEL_SHA256: &str = "98a1005f8cc395e99b85775b9dce2b239190520b102bf549f4225104dcd7f511";
/// The VM's init, by digest: a tag can be moved, a digest cannot.
pub const VMINIT: &str = "ghcr.io/apple/containerization/vminit:0.60.1@sha256:30b01c0bc96b66d49db90bbd47e9e50b7f095cbf9a9c4bff0a6a84717ee998b9";
/// The image's repository; its tag is the hash of the build context.
pub const IMAGE_REPOSITORY: &str = "mecha-browser";
/// Where the image puts the browser, the dictionaries and the inside
/// program.
pub const BROWSER: &str = "/opt/chrome/chrome";
pub const DICTIONARIES: &str = "/opt/dictionaries";
pub const INSIDE_PROGRAM: &str = "/usr/local/bin/mecha-browser-inside";
/// The only policy directory Chrome for Testing reads (§12.4).
pub const POLICY_DIR: &str = "/etc/opt/chrome_for_testing/policies/managed";

/// A VM's name is this and its run's id.
pub const NAME_PREFIX: &str = "mecha-browser-";
pub const LABEL_PID: &str = "mecha.browser.pid";
pub const LABEL_STARTED: &str = "mecha.browser.started";

/// The VM's memory and processors. Chrome for Testing peaked at 255 to
/// 308 MB in the guest on a real page (§12.4), and the tmpfs that holds
/// the profile is counted in the same memory.
pub const MEMORY: &str = "1g";
pub const CPUS: &str = "2";
pub const TMPFS: &str = "/tmp:size=256m";

/// How long a start waits for the VM's first answer. One boot took 0.65 s
/// and sixteen at once ended by 9.1 s (§12.4); this is that with margin.
pub const BOOT_TIMEOUT: Duration = Duration::from_secs(60);

/// What a run's VM is started from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vm {
    /// The pinned `container` CLI.
    pub container: PathBuf,
    /// The pinned kernel's file.
    pub kernel: PathBuf,
    /// The browser's image, `IMAGE_REPOSITORY:<context hash>`.
    pub image: String,
}

/// The process a VM belongs to: its pid, and when it started, so that a
/// reused pid is not taken for the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub pid: u32,
    pub started: String,
}

impl Vm {
    /// `container run`'s arguments for one run's VM (research §3 option
    /// A): no network device and no DNS, a read-only root with a sized
    /// tmpfs, no capability, not root, the pinned kernel and init, and the
    /// inside program told what to do by its one variable. Nothing of the
    /// Mac is shared: no volume, no mount, no socket and no port.
    pub fn args(&self, name: &str, owner: &Owner, inside: &Inside) -> Result<Vec<String>> {
        let told = serde_json::to_string(inside).context("writing the VM's instructions")?;
        let kernel = self
            .kernel
            .to_str()
            .context("the kernel's path is not UTF-8")?
            .to_string();
        Ok([
            "run",
            "--rm",
            "-i",
            "--name",
            name,
            "--label",
            &format!("{LABEL_PID}={}", owner.pid),
            "--label",
            &format!("{LABEL_STARTED}={}", owner.started),
            "-k",
            &kernel,
            "--init-image",
            VMINIT,
            "--network",
            "none",
            "--no-dns",
            "--read-only",
            "--tmpfs",
            TMPFS,
            "--cap-drop",
            "ALL",
            "--user",
            "65534:65534",
            "--memory",
            MEMORY,
            "--cpus",
            CPUS,
            "-e",
            "HOME=/tmp",
            "-e",
            &format!("{INSIDE_ENV}={told}"),
            &self.image,
            INSIDE_PROGRAM,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect())
    }
}

/// One VM as `container list --all --format json` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Listed {
    pub id: String,
    #[serde(default)]
    pub configuration: Configuration,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Configuration {
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

/// The list, read. Anything that is not that list is an error, never an
/// empty list: a reaper that cannot read refuses the start.
pub fn parse_list(json: &str) -> Result<Vec<Listed>> {
    serde_json::from_str(json).context("reading `container list --all --format json`")
}

/// What the sweep does with one VM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fate {
    /// Not a browser VM of mecha's.
    NotOurs,
    /// Its owner is alive: a run in flight.
    Live,
    /// Its owner is provably gone: delete it.
    Reap,
    /// Its owner cannot be read: left running, and reported.
    Unreadable(String),
}

/// Decide one VM's fate from its labels and two questions about its owner:
/// is the pid alive, and when did the process with that pid start.
pub fn fate(
    listed: &Listed,
    alive: impl Fn(u32) -> bool,
    started: impl Fn(u32) -> Option<String>,
) -> Fate {
    let labels = &listed.configuration.labels;
    let named = listed.id.starts_with(NAME_PREFIX);
    let (pid, when) = (labels.get(LABEL_PID), labels.get(LABEL_STARTED));
    if !named && pid.is_none() && when.is_none() {
        return Fate::NotOurs;
    }
    let (Some(pid), Some(when)) = (pid, when) else {
        return Fate::Unreadable(format!("`{}` has no owner labels", listed.id));
    };
    let Ok(pid) = pid.parse::<u32>() else {
        return Fate::Unreadable(format!("`{}` names an owner `{pid}`", listed.id));
    };
    // Only a VM mecha named is ever deleted: the labels alone are not
    // proof enough for the one thing here that deletes.
    if !named {
        return Fate::Unreadable(format!(
            "`{}` carries the browser's labels and not its name",
            listed.id
        ));
    }
    if !alive(pid) {
        return Fate::Reap;
    }
    match started(pid) {
        Some(now) if &now == when => Fate::Live,
        // The pid is someone else's now.
        Some(_) => Fate::Reap,
        None => Fate::Unreadable(format!(
            "`{}`: the start time of its owner, pid {pid}, cannot be read",
            listed.id
        )),
    }
}

/// What one sweep did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Swept {
    /// Deleted: their owners were gone.
    pub reaped: Vec<String>,
    /// Left running, with why.
    pub left: Vec<(String, String)>,
}

/// The browser's image, as files to build it from.
pub struct BuildContext {
    pub files: Vec<(&'static str, Vec<u8>)>,
}

/// The Containerfile: three stages, each from a base pinned by digest. The
/// inside program is built from source, Chrome for Testing and its
/// dictionary are fetched by sha256, and the final image holds the
/// browser, the dictionary, the inside program and the policy.
pub const CONTAINERFILE: &str = include_str!("image/Containerfile");

impl BuildContext {
    /// Everything the image is built from.
    pub fn new() -> Result<BuildContext> {
        let policy = serde_json::to_vec_pretty(&super::chrome::policy())?;
        Ok(BuildContext {
            files: vec![
                ("Containerfile", CONTAINERFILE.as_bytes().to_vec()),
                ("policy.json", policy),
                (
                    "inside/Cargo.toml",
                    include_str!("image/inside.Cargo.toml").as_bytes().to_vec(),
                ),
                (
                    "inside/Cargo.lock",
                    include_str!("image/inside.Cargo.lock").as_bytes().to_vec(),
                ),
                (
                    "inside/src/main.rs",
                    include_str!("image/main.rs").as_bytes().to_vec(),
                ),
                (
                    "inside/src/relay.rs",
                    include_str!("relay.rs").as_bytes().to_vec(),
                ),
                (
                    "inside/src/inside.rs",
                    include_str!("inside.rs").as_bytes().to_vec(),
                ),
            ],
        })
    }

    /// The image's tag: the hash of every file's path and bytes, so a
    /// change to any of them is a new image, and an unchanged mecha reuses
    /// the one it built.
    pub fn tag(&self) -> String {
        let mut h = Sha256::new();
        for (path, bytes) in &self.files {
            h.update((path.len() as u64).to_be_bytes());
            h.update(path.as_bytes());
            h.update((bytes.len() as u64).to_be_bytes());
            h.update(bytes);
        }
        let hex: String = h
            .finalize()
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("{IMAGE_REPOSITORY}:{hex}")
    }

    /// Write the files under `dir`.
    pub fn write(&self, dir: &Path) -> Result<()> {
        for (path, bytes) in &self.files {
            let at = dir.join(path);
            if let Some(parent) = at.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&at, bytes).with_context(|| format!("writing {}", at.display()))?;
        }
        Ok(())
    }
}

/// A run's VM, deleted by name when this is dropped: `--rm` is the
/// client's job, and a killed client never does it (M-C9).
#[derive(Debug)]
pub struct Run {
    container: PathBuf,
    name: String,
}

/// The VMs this process has started and not yet tried to delete. A VM of
/// this process's that is not here has ended its call, so the sweep may
/// reap it though its owner (this process) is alive: a delete that failed
/// at the end of a call is not left for the life of a long `serve`.
fn in_use() -> &'static std::sync::Mutex<std::collections::BTreeSet<String>> {
    static IN_USE: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<String>>> =
        std::sync::OnceLock::new();
    IN_USE.get_or_init(Default::default)
}

/// Mark a VM this process starts by another door than [`Vm::run_args`] as
/// in use, for the life of the process: the Mac tests, which start VMs
/// under this process's labels themselves. Unmarked, the sweep of any
/// launch beside them would take such a VM for one whose call has ended.
#[cfg(all(test, target_os = "macos", feature = "macos-vm-tests"))]
pub(crate) fn mark_in_use(name: &str) {
    in_use()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(name.to_string());
}

/// Whether a VM `fate` found live is this process's own and has ended its
/// call: labelled with pid `me` and not among `still_in_use`.
pub fn finished_here(listed: &Listed, me: u32, still_in_use: impl Fn(&str) -> bool) -> bool {
    listed
        .configuration
        .labels
        .get(LABEL_PID)
        .map(String::as_str)
        == Some(me.to_string().as_str())
        && !still_in_use(&listed.id)
}

/// Whether a delete failed only because there was no such VM, which is
/// how `container` 1.7.1 answers for one `--rm` has already removed
/// (measured 2026-12-18: `Error: notFound: "container with ID … not
/// found"`, exit 1).
fn already_gone(stderr: &[u8]) -> bool {
    String::from_utf8_lossy(stderr).contains("notFound")
}

impl Run {
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let (container, name) = (self.container.clone(), std::mem::take(&mut self.name));
        // Released once its delete has been tried, not before: a sweep
        // between would race this delete for the same VM.
        // Off this thread, which may be the runtime's: a delete waits for
        // the VM to stop. A process that exits first leaves it to the next
        // start's sweep.
        // A delete that fails leaves a VM running until this process's
        // next sweep (before its next browse) reaps it as one whose call
        // has ended, or the next start's does; it is said, never dropped.
        std::thread::spawn(move || {
            let deleted = std::process::Command::new(container)
                .args(["delete", "--force", &name])
                .env_clear()
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .output();
            in_use()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&name);
            match deleted.map(|out| (out.status, already_gone(&out.stderr))) {
                Ok((status, _)) if status.success() => {}
                // `--rm` got there first: a client that ended by itself
                // removes its VM, and the delete then finds none.
                Ok((_, true)) => {}
                Ok((status, false)) => tracing::warn!(
                    "browser VM {name} was not deleted at the end of its call ({status}); \
                     it runs until this mecha's next browse or the next start sweeps it"
                ),
                Err(e) => tracing::warn!(
                    "browser VM {name} was not deleted at the end of its call ({e}); \
                     it runs until this mecha's next browse or the next start sweeps it"
                ),
            }
        });
    }
}

/// Why a Mac's browser cannot start. Two reasons are a pin of mecha's
/// that stopped matching a fact of the machine, and the owner ruled that a
/// start then goes on without `browse` and says so, rather than refusing:
/// `Image` (2026-12-16, BRM4), the usual one, since the image's tag
/// follows mecha's own sources and an upgrade names an image not built
/// yet; and `Version` (2026-12-18, BRM8), a `container` that is not the
/// pinned version, which is never run past its `--version`. Every other
/// reason is the wall's, and refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unready {
    /// The wall itself: the arch, a `container` that is missing or cannot
    /// say its version, its service, the kernel, or a question about the
    /// image that could not be asked.
    Wall(String),
    /// Only the image is not built.
    Image(String),
    /// `container` is there and says it is another version than the pin.
    Version(String),
}

impl Unready {
    /// Why a start goes on without `browse`, for the two reasons that do
    /// not refuse it (BRM4, BRM8); `None` for the wall's, which do.
    pub fn skips_browse(&self) -> Option<&str> {
        match self {
            Unready::Image(why) | Unready::Version(why) => Some(why),
            Unready::Wall(_) => None,
        }
    }
}

impl std::fmt::Display for Unready {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unready::Wall(why) | Unready::Image(why) | Unready::Version(why) => f.write_str(why),
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::*;

#[cfg(target_os = "macos")]
mod mac {
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;

    use super::*;

    /// When `pid` started, as `<seconds>.<microseconds>` since the epoch,
    /// read from the kernel. `None` when it cannot be read.
    pub fn process_started(pid: u32) -> Option<String> {
        let pid = libc::c_int::try_from(pid).ok()?;
        // SAFETY: proc_bsdinfo is plain data; zeroed is a valid value.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: writes at most `size` bytes into `info`, which we own.
        let got = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        (got == size).then(|| format!("{}.{:06}", info.pbi_start_tvsec, info.pbi_start_tvusec))
    }

    /// This process, as a VM's owner.
    pub fn this_owner() -> Result<Owner> {
        let pid = std::process::id();
        let started = process_started(pid)
            .context("this process's start time cannot be read, so its VM could not be labelled")?;
        Ok(Owner { pid, started })
    }

    fn command(container: &Path) -> Command {
        let mut c = Command::new(container);
        // Nothing of the owner's environment reaches `container` (M-C8).
        c.env_clear().stdin(Stdio::null());
        c
    }

    /// The pinned CLI: present at one of its paths and reporting its
    /// version (start condition 1).
    fn pinned_container() -> std::result::Result<PathBuf, Unready> {
        let paths: Vec<PathBuf> = CONTAINER_PATHS.iter().map(PathBuf::from).collect();
        pinned_container_among(&paths)
    }

    /// `Version` only for a `container` that ran and named another
    /// version: one that is missing, cannot be run, fails, or says
    /// something that is not a version is the wall's (BRM8).
    pub(super) fn pinned_container_among(
        paths: &[PathBuf],
    ) -> std::result::Result<PathBuf, Unready> {
        let path = paths.iter().find(|p| p.is_file()).cloned().ok_or_else(|| {
            Unready::Wall(format!(
                "no `container` at {} (install Apple's `container` {CONTAINER_VERSION})",
                CONTAINER_PATHS.join(" or ")
            ))
        })?;
        let out = command(&path)
            .arg("--version")
            .output()
            .map_err(|e| Unready::Wall(format!("`{}` could not be run: {e}", path.display())))?;
        let said = String::from_utf8_lossy(&out.stdout);
        const SAYS: &str = "container CLI version ";
        let wanted = format!("{SAYS}{CONTAINER_VERSION} ");
        if out.status.success() && said.starts_with(&wanted) {
            return Ok(path);
        }
        let why = format!(
            "`{}` is not `container` {CONTAINER_VERSION}: it says {:?}",
            path.display(),
            said.trim()
        );
        let another = out.status.success()
            && said
                .strip_prefix(SAYS)
                .and_then(|rest| rest.chars().next())
                .is_some_and(|c| c.is_ascii_digit());
        Err(if another {
            Unready::Version(format!(
                "{why}; the browser runs only on the version it was measured on, \
                 so `browse` waits for mecha's pin to move or for {CONTAINER_VERSION} to be installed again"
            ))
        } else {
            Unready::Wall(why)
        })
    }

    /// Its service is running (start condition 2).
    pub(super) fn service_running(container: &Path) -> std::result::Result<(), String> {
        let out = command(container)
            .args(["system", "status"])
            .output()
            .map_err(|e| format!("`container system status` could not be run: {e}"))?;
        let said = String::from_utf8_lossy(&out.stdout);
        let running = said.lines().any(|line| {
            let mut words = line.split_whitespace();
            words.next() == Some("status") && words.next() == Some("running")
        });
        if out.status.success() && running {
            Ok(())
        } else {
            Err("`container`'s service is not running (`container system start`)".into())
        }
    }

    /// The pinned kernel, found where `container` keeps its kernels and
    /// proven by its sha256.
    fn pinned_kernel() -> std::result::Result<PathBuf, String> {
        let home = dirs::home_dir().ok_or("no home directory to find the VM's kernel in")?;
        let path = home
            .join("Library/Application Support/com.apple.container/kernels")
            .join(KERNEL_NAME);
        kernel_is_pinned(path)
    }

    pub(super) fn kernel_is_pinned(path: PathBuf) -> std::result::Result<PathBuf, String> {
        let fix = "`container system kernel set --recommended` installs it";
        let sha = crate::fetch::sha256_file(&path).map_err(|e| {
            format!("the VM's pinned kernel {KERNEL_NAME} is not there ({e:#}); {fix}")
        })?;
        if sha != KERNEL_SHA256 {
            return Err(format!(
                "{} is not the pinned kernel (sha256 {sha}); {fix}",
                path.display()
            ));
        }
        Ok(path)
    }

    /// The VM once the wall is found, or why not. **Only an image that
    /// `container` says it does not hold is `Image`**: the browser's, or the
    /// VM's init image, which moves with its pin and not with the browser's
    /// tag, so an upgrade can leave the first current and the second absent
    /// (review of #1202). `enable` gets both. It is the one case a start
    /// goes on without `browse` (BRM4); a list that fails or cannot be read
    /// is the wall's, and refuses the start.
    pub(super) fn with_the_image(
        container: PathBuf,
        kernel: PathBuf,
        image: String,
    ) -> std::result::Result<Vm, Unready> {
        let held = images_held(&container).map_err(Unready::Wall)?;
        if !held.contains(&browser_image(&image)) {
            return Err(Unready::Image(format!(
                "the browser's image {image} is not built (`mecha features enable browser` builds it)"
            )));
        }
        if !held.contains(&vminit_image()) {
            return Err(Unready::Image(
                "the VM's init image is not downloaded (`mecha features enable browser` \
                 downloads it)"
                    .into(),
            ));
        }
        Ok(Vm {
            container,
            kernel,
            image,
        })
    }

    /// The browser's image as the list names it.
    fn browser_image(tag: &str) -> String {
        format!("docker.io/library/{tag}")
    }

    /// The init image as the list names it: by digest, without the tag.
    pub(super) fn vminit_image() -> String {
        let (tagged, digest) = VMINIT.split_once('@').unwrap_or((VMINIT, ""));
        let name = tagged.rsplit_once(':').map_or(tagged, |(name, _)| name);
        format!("{name}@{digest}")
    }

    /// The name of every image `container` holds.
    fn images_held(container: &Path) -> std::result::Result<Vec<String>, String> {
        let out = command(container)
            .args(["image", "list", "--format", "json"])
            .output()
            .map_err(|e| format!("`container image list` could not be run: {e}"))?;
        if !out.status.success() {
            return Err("`container image list` failed".into());
        }
        let listed: serde_json::Value = serde_json::from_slice(&out.stdout)
            .map_err(|e| format!("`container image list` said something unreadable: {e}"))?;
        // Anything but a list is not an answer: read as "not held", it
        // would skip `browse` where the wall's rule refuses the start.
        let images = listed
            .as_array()
            .ok_or("`container image list` did not answer with a list")?;
        Ok(images
            .iter()
            .filter_map(|i| i.pointer("/configuration/name")?.as_str())
            .map(str::to_owned)
            .collect())
    }

    /// Every VM `container` lists, read and never changed, for `doctor`.
    /// Any `container` at a pinned path is asked, whatever its version: a
    /// Mac that moved off the pin no longer starts or sweeps a browser, and
    /// that is when a VM left by an earlier run most needs naming (review of
    /// #1123). The read is the same command on any version and
    /// `parse_list` refuses what it cannot read. `Ok(None)` when no
    /// `container` is there or its service is not running, so no VM runs.
    pub fn listed_now() -> std::result::Result<Option<(PathBuf, Vec<Listed>)>, String> {
        let Some(container) = CONTAINER_PATHS
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
        else {
            return Ok(None);
        };
        // Silence only for a service that says it is stopped; a status that
        // fails or that this cannot read goes on to the list, which either
        // answers or is a finding (review of #1123).
        if service_said(&container) == Some(false) {
            return Ok(None);
        }
        let out = command(&container)
            .args(["list", "--all", "--format", "json"])
            .output()
            .map_err(|e| format!("`container list` could not be run: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "`container list` failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let listed =
            parse_list(&String::from_utf8_lossy(&out.stdout)).map_err(|e| format!("{e:#}"))?;
        Ok(Some((container, listed)))
    }

    /// What `container system status` says of the service: running, or
    /// stopped, or `None` when it fails or says something this cannot read.
    fn service_said(container: &Path) -> Option<bool> {
        let out = command(container)
            .args(["system", "status"])
            .output()
            .ok()?;
        let said = String::from_utf8_lossy(&out.stdout);
        let state = said.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some("status")).then(|| words.next().map(str::to_owned))?
        })?;
        match state.as_str() {
            "running" if out.status.success() => Some(true),
            "stopped" | "unregistered" | "not-running" => Some(false),
            _ => None,
        }
    }

    impl Vm {
        /// The pinned `container`, its service, the pinned kernel and the
        /// browser's image, or the reason a browser cannot start here.
        /// Asked once per process (§12.3); the answer is kept, except an
        /// image `container` does not hold, which is asked again: a long `mecha serve`
        /// must see the image `mecha features enable browser` builds. What
        /// is asked again is the image alone, one `container image list`:
        /// the rest, the kernel's hash with it, is kept from the first ask.
        pub fn find() -> std::result::Result<Vm, String> {
            Self::find_why().map_err(|why| why.to_string())
        }

        /// [`Vm::find`], saying whether the image is all that is missing.
        pub fn find_why() -> std::result::Result<Vm, Unready> {
            static FOUND: OnceLock<std::result::Result<Vm, Unready>> = OnceLock::new();
            if let Some(kept) = FOUND.get() {
                return kept.clone();
            }
            let answer = match Self::wall_kept() {
                Ok((container, kernel)) => Self::with_this_build(container, kernel),
                Err(why) => Err(why),
            };
            match answer {
                // Only a found VM is kept. Every other answer comes from
                // the image query, which is asked again: an image not
                // built yet (BRM4), and a query that failed or could not
                // be read, which is `container`'s moment and not this
                // process's verdict. Kept, that one would refuse every
                // agent a long `serve` builds afterwards, image or no.
                // The wall's own answers are kept by `wall_kept`.
                Ok(vm) => FOUND.get_or_init(|| Ok(vm)).clone(),
                Err(why) => Err(why),
            }
        }

        /// [`Vm::all_but_the_image`], asked once per process and kept.
        fn wall_kept() -> std::result::Result<(PathBuf, PathBuf), Unready> {
            static WALL: OnceLock<std::result::Result<(PathBuf, PathBuf), Unready>> =
                OnceLock::new();
            WALL.get_or_init(Self::all_but_the_image).clone()
        }

        /// The sweep for a start whose image is not built (BRM4). That
        /// start registers no `browse`, so no call's sweep would follow,
        /// and it is the start right after an upgrade, when a VM left by
        /// a killed client of the build before is likeliest; unswept, it
        /// holds its memory until the image is built and a page is asked
        /// for. The sweep needs `container` and its service, never the
        /// image.
        pub fn sweep_without_the_image() -> std::result::Result<Swept, String> {
            let (container, _) = Self::wall_kept().map_err(|why| why.to_string())?;
            sweep_with(&container)
        }

        /// Whether `container` holds the image this build of mecha names.
        fn with_this_build(
            container: PathBuf,
            kernel: PathBuf,
        ) -> std::result::Result<Vm, Unready> {
            let image = BuildContext::new()
                .map_err(|e| Unready::Wall(format!("{e:#}")))?
                .tag();
            with_the_image(container, kernel, image)
        }

        /// Every start condition the Mac answers but the image: Apple
        /// silicon, the pinned CLI, its service and the pinned kernel. What
        /// building the image cannot fix, so asked before a build.
        pub fn all_but_the_image() -> std::result::Result<(PathBuf, PathBuf), Unready> {
            if !cfg!(target_arch = "aarch64") {
                return Err(Unready::Wall("the browser's VM needs Apple silicon".into()));
            }
            let container = pinned_container()?;
            service_running(&container).map_err(Unready::Wall)?;
            Ok((container, pinned_kernel().map_err(Unready::Wall)?))
        }

        /// [`Vm::find`] asked again, not the answer it kept: for the
        /// command that has just built the image, where an answer kept from
        /// before the build would be stale.
        pub fn find_now() -> std::result::Result<Vm, String> {
            Self::find_why_now().map_err(|why| why.to_string())
        }

        /// [`Vm::find_now`], saying whether the image is all that is missing.
        pub fn find_why_now() -> std::result::Result<Vm, Unready> {
            let (container, kernel) = Self::all_but_the_image()?;
            Self::with_this_build(container, kernel)
        }

        /// The labels every VM has, asked (start condition 3), and each
        /// browser VM whose owner is gone deleted. A query that fails is
        /// an error, which refuses the start.
        pub fn sweep(&self) -> std::result::Result<Swept, String> {
            sweep_with(&self.container)
        }
    }

    /// [`Vm::sweep`], with the `container` to ask.
    pub(super) fn sweep_with(container: &Path) -> std::result::Result<Swept, String> {
        {
            let out = command(container)
                .args(["list", "--all", "--format", "json"])
                .output()
                .map_err(|e| format!("the reaper's query could not be run: {e}"))?;
            if !out.status.success() {
                return Err(format!(
                    "the reaper's query failed, and a VM is never started that could not be reaped: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            let listed =
                parse_list(&String::from_utf8_lossy(&out.stdout)).map_err(|e| format!("{e:#}"))?;
            let mut swept = Swept::default();
            for vm in &listed {
                let me = std::process::id();
                let busy = |id: &str| {
                    in_use()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .contains(id)
                };
                let fate = match fate(vm, crate::process_alive, process_started) {
                    Fate::Live if finished_here(vm, me, busy) => Fate::Reap,
                    other => other,
                };
                match fate {
                    Fate::NotOurs | Fate::Live => {}
                    Fate::Reap => {
                        // A delete that finds none is one another sweep
                        // or `--rm` beat between the list and here: gone,
                        // which is all a reap asks.
                        let deleted = command(container)
                            .args(["delete", "--force", &vm.id])
                            .stdout(Stdio::null())
                            .output()
                            .is_ok_and(|out| out.status.success() || already_gone(&out.stderr));
                        if deleted {
                            swept.reaped.push(vm.id.clone());
                        } else {
                            swept.left.push((vm.id.clone(), "its delete failed".into()));
                        }
                    }
                    Fate::Unreadable(why) => swept.left.push((vm.id.clone(), why)),
                }
            }
            for (id, why) in &swept.left {
                tracing::warn!("browser VM {id} left running: {why}");
            }
            Ok(swept)
        }
    }

    impl Vm {
        /// This run's arguments, and the guard that deletes its VM.
        pub fn run_args(&self, inside: &Inside) -> Result<(Vec<String>, Run)> {
            let name = format!("{NAME_PREFIX}{}", uuid::Uuid::new_v4().simple());
            let args = self.args(&name, &this_owner()?, inside)?;
            // In use before the VM exists, so no sweep can list it first.
            in_use()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(name.clone());
            Ok((
                args,
                Run {
                    container: self.container.clone(),
                    name,
                },
            ))
        }
    }

    /// Pull the pinned init image, unless `container` holds it. Left to the
    /// first `container run`, the pull (61.5 MB) counts against that VM's
    /// [`BOOT_TIMEOUT`]: the first run on 1.8.0 was refused at 60 s with the
    /// pull at 82% (2026-12-21). Presence is asked of `container` alone, so
    /// a Mac that holds it asks no registry.
    pub(super) fn hold_vminit(container: &Path) -> Result<()> {
        let held = images_held(container).map_err(anyhow::Error::msg)?;
        if held.contains(&vminit_image()) {
            return Ok(());
        }
        let status = command(container)
            .args(["image", "pull", VMINIT])
            .status()
            .context("running `container image pull`")?;
        anyhow::ensure!(
            status.success(),
            "pulling the VM's init image ({VMINIT}) failed ({status})"
        );
        Ok(())
    }

    /// Whether `container` holds this build's browser image, whatever else
    /// a start still lacks: what [`build_image`] would build, and so what
    /// `enable` asks the owner about. A missing init image alone is a
    /// download by digest (review of #1202). An answer that cannot be had is
    /// "not held", which asks.
    pub fn image_is_built() -> bool {
        let Ok(container) = pinned_container() else {
            return false;
        };
        BuildContext::new().is_ok_and(|c| holds_browser_image(&container, &c.tag()))
    }

    pub(super) fn holds_browser_image(container: &Path, tag: &str) -> bool {
        images_held(container).is_ok_and(|held| held.contains(&browser_image(tag)))
    }

    /// Pull the VM's init image and build the browser's, each unless it is
    /// here. They are the one step with a network (§12.3). Progress goes to
    /// this terminal.
    pub fn build_image() -> Result<String> {
        let container = pinned_container().map_err(anyhow::Error::msg)?;
        service_running(&container).map_err(anyhow::Error::msg)?;
        hold_vminit(&container)?;
        let context = BuildContext::new()?;
        let tag = context.tag();
        if images_held(&container)
            .map_err(anyhow::Error::msg)?
            .contains(&browser_image(&tag))
        {
            return Ok(tag);
        }
        let dir = std::env::temp_dir().join(format!(
            "mecha-browser-image-{}",
            uuid::Uuid::new_v4().simple()
        ));
        crate::create_private_dir(&dir)?;
        let built = (|| {
            context.write(&dir)?;
            let status = Command::new(&container)
                .env_clear()
                .args(["build", "--tag", &tag, "--file"])
                .arg(dir.join("Containerfile"))
                .arg(&dir)
                .status()
                .context("running `container build`")?;
            anyhow::ensure!(status.success(), "`container build` failed ({status})");
            Ok(tag)
        })();
        let _ = std::fs::remove_dir_all(&dir);
        built
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vm() -> Vm {
        Vm {
            container: "/usr/local/bin/container".into(),
            kernel: "/kernels/vmlinux".into(),
            image: "mecha-browser:0123".into(),
        }
    }

    fn inside() -> Inside {
        Inside {
            browser: BROWSER.into(),
            args: vec!["--headless=new".into()],
            probe: true,
            dictionaries: Some(DICTIONARIES.into()),
        }
    }

    fn owner() -> Owner {
        Owner {
            pid: 4242,
            started: "1765900000.123456".into(),
        }
    }

    /// The VM gets no network, no Mac file and no privilege, and the
    /// pinned kernel and init: research §3 option A's flags, read here
    /// because the Mac's own tests run on no CI.
    #[test]
    fn a_runs_vm_has_no_network_no_mac_file_and_no_privilege() {
        let args = vm().args("mecha-browser-x", &owner(), &inside()).unwrap();
        let pair = |flag: &str| {
            let at = args
                .iter()
                .position(|a| a == flag)
                .unwrap_or_else(|| panic!("no {flag}"));
            args[at + 1].clone()
        };
        assert_eq!(args[..3], ["run", "--rm", "-i"]);
        assert_eq!(pair("--network"), "none");
        assert_eq!(pair("--cap-drop"), "ALL");
        assert_eq!(pair("--user"), "65534:65534");
        assert_eq!(pair("--tmpfs"), TMPFS);
        assert_eq!(pair("-k"), "/kernels/vmlinux");
        assert_eq!(pair("--init-image"), VMINIT);
        assert!(VMINIT.contains("@sha256:"), "the init is pinned by digest");
        for flag in ["--no-dns", "--read-only"] {
            assert!(args.iter().any(|a| a == flag), "missing {flag}");
        }
        // Nothing of the Mac's crosses but standard input and output.
        for shared in [
            "-v",
            "--volume",
            "--mount",
            "-p",
            "--publish",
            "--publish-socket",
            "--ssh",
            "--network=default",
        ] {
            assert!(!args.iter().any(|a| a == shared), "{shared} in {args:?}");
        }
        // Exactly two variables, and the instructions read back.
        let env: Vec<&String> = args
            .windows(2)
            .filter(|w| w[0] == "-e")
            .map(|w| &w[1])
            .collect();
        assert_eq!(env.len(), 2, "{env:?}");
        assert_eq!(env[0], "HOME=/tmp");
        let told = env[1].strip_prefix(&format!("{INSIDE_ENV}=")).unwrap();
        assert_eq!(serde_json::from_str::<Inside>(told).unwrap(), inside());
        // The owner, by pid and start time, and the name.
        assert_eq!(pair("--name"), "mecha-browser-x");
        let labels: Vec<String> = args
            .windows(2)
            .filter(|w| w[0] == "--label")
            .map(|w| w[1].clone())
            .collect();
        assert_eq!(
            labels,
            [
                format!("{LABEL_PID}=4242"),
                format!("{LABEL_STARTED}=1765900000.123456")
            ]
        );
        assert_eq!(
            args[args.len() - 2..],
            ["mecha-browser:0123", INSIDE_PROGRAM]
        );
    }

    fn listed(id: &str, labels: &[(&str, &str)]) -> Listed {
        Listed {
            id: id.into(),
            configuration: Configuration {
                labels: labels
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            },
        }
    }

    /// A live owner's VM is this process's to reap only once its call has
    /// ended; another process's, or one still in use, is left.
    #[test]
    fn a_vm_of_this_process_whose_call_ended_is_reaped() {
        let mine = listed(
            "mecha-browser-a",
            &[(LABEL_PID, "10"), (LABEL_STARTED, "100.000001")],
        );
        assert!(finished_here(&mine, 10, |_| false));
        assert!(!finished_here(&mine, 10, |id| id == "mecha-browser-a"));
        assert!(!finished_here(&mine, 11, |_| false));
    }

    #[test]
    fn the_sweep_reaps_only_a_vm_whose_owner_is_provably_gone() {
        let ours = |pid: &str, when: &str| {
            listed(
                "mecha-browser-1",
                &[(LABEL_PID, pid), (LABEL_STARTED, when)],
            )
        };
        let alive = |pid: u32| pid == 10;
        let started = |pid: u32| (pid == 10).then(|| "100.000001".to_string());
        // Someone else's VM is never touched.
        assert_eq!(
            fate(
                &listed("buildkit", &[("com.apple.container.plugin", "builder")]),
                alive,
                started
            ),
            Fate::NotOurs
        );
        // The owner is alive and is the process that started it.
        assert_eq!(fate(&ours("10", "100.000001"), alive, started), Fate::Live);
        // Gone.
        assert_eq!(fate(&ours("11", "100.000001"), alive, started), Fate::Reap);
        // The pid lives on in another process.
        assert_eq!(fate(&ours("10", "99.000000"), alive, started), Fate::Reap);
        // What cannot be read is left, never reaped.
        assert!(matches!(
            fate(&ours("10", "100.000001"), alive, |_| None),
            Fate::Unreadable(_)
        ));
        assert!(matches!(
            fate(&ours("ten", "100.000001"), alive, started),
            Fate::Unreadable(_)
        ));
        assert!(matches!(
            fate(&listed("mecha-browser-2", &[]), alive, started),
            Fate::Unreadable(_)
        ));
        assert!(matches!(
            fate(&listed("other", &[(LABEL_PID, "11")]), alive, started),
            Fate::Unreadable(_)
        ));
        // Both labels and a dead owner, and not mecha's name: left, never
        // deleted.
        assert!(matches!(
            fate(
                &listed("other", &[(LABEL_PID, "999999"), (LABEL_STARTED, "1.0")]),
                alive,
                started
            ),
            Fate::Unreadable(_)
        ));
    }

    /// A delete that finds no VM is one `--rm` beat, not a VM left
    /// running; any other failure is.
    #[test]
    fn a_delete_that_finds_no_vm_is_not_a_vm_left() {
        assert!(already_gone(
            b"Error: notFound: \"container with ID mecha-browser-1 not found\"\n"
        ));
        assert!(!already_gone(b"Error: internalError: \"XPC timeout\"\n"));
        assert!(!already_gone(b""));
    }

    /// The shape `container` 1.7.1 prints, cut down; anything else is an
    /// error, never an empty list.
    #[test]
    fn the_list_is_read_or_refused() {
        let json = r#"[{"id":"mecha-browser-1","status":{"state":"running"},
            "configuration":{"id":"mecha-browser-1","labels":{"mecha.browser.pid":"1","mecha.browser.started":"2.000000"}}},
            {"id":"buildkit","status":{},"configuration":{"labels":{}}}]"#;
        let listed = parse_list(json).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].configuration.labels[LABEL_PID], "1");
        assert!(parse_list("").is_err());
        assert!(parse_list("{}").is_err());
    }

    /// Every base is pinned by digest and every download by sha256, so the
    /// image's tag (a hash of this file) names one image.
    #[test]
    fn the_image_is_built_from_pins_only() {
        let mut froms = 0;
        for line in CONTAINERFILE.lines().map(str::trim) {
            if let Some(rest) = line.strip_prefix("FROM ") {
                froms += 1;
                assert!(rest.contains("@sha256:"), "unpinned base: {line}");
            }
            if line.starts_with("ADD ") {
                assert!(
                    line.contains("--checksum=sha256:"),
                    "unpinned download: {line}"
                );
            }
            assert!(!line.contains(":latest"), "{line}");
        }
        assert_eq!(froms, 3);
        // The browser is unpacked as a directory, `/opt/chrome`, whose
        // `chrome` is the program.
        let browser_dir = BROWSER.strip_suffix("/chrome").unwrap();
        assert_eq!(browser_dir, "/opt/chrome");
        for path in [browser_dir, DICTIONARIES, INSIDE_PROGRAM, POLICY_DIR] {
            assert!(CONTAINERFILE.contains(path), "{path}");
        }
        // The inside program is built by the toolchain the workspace pins,
        // so moving one moves the other or this fails.
        let channel = include_str!("../../../rust-toolchain.toml")
            .lines()
            .find_map(|l| l.trim().strip_prefix("channel = "))
            .unwrap()
            .trim_matches('"');
        assert!(
            CONTAINERFILE.contains(&format!("docker.io/library/rust:{channel}-alpine@sha256:")),
            "the image's Rust is not the workspace's {channel}"
        );
        assert!(
            CONTAINERFILE.contains("--locked"),
            "the inside program builds from its lock"
        );
    }

    #[test]
    fn the_tag_follows_every_file_of_the_context() {
        let context = BuildContext::new().unwrap();
        let tag = context.tag();
        assert!(tag.starts_with("mecha-browser:") && tag.len() == "mecha-browser:".len() + 16);
        assert_eq!(BuildContext::new().unwrap().tag(), tag);
        let mut changed = BuildContext::new().unwrap();
        changed.files[1].1.push(b' ');
        assert_ne!(changed.tag(), tag);
        let dir = crate::testdir::TestDir::new("browser-image");
        context.write(&dir).unwrap();
        assert!(dir.join("inside/src/relay.rs").is_file());
        assert!(dir.join("Containerfile").is_file());
    }

    /// The inside program's build uses exactly the versions mecha-core is
    /// built with: each package its lock holds is in the workspace's lock,
    /// at the same version and checksum.
    #[test]
    fn the_inside_programs_lock_is_the_workspaces() {
        fn packages(lock: &str) -> BTreeMap<(String, String), Option<String>> {
            let parsed: toml::Value = toml::from_str(lock).unwrap();
            parsed["package"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    (
                        (
                            p["name"].as_str().unwrap().to_string(),
                            p["version"].as_str().unwrap().to_string(),
                        ),
                        p.get("checksum").and_then(|c| c.as_str()).map(String::from),
                    )
                })
                .collect()
        }
        let workspace = packages(include_str!("../../../Cargo.lock"));
        let inside = packages(include_str!("image/inside.Cargo.lock"));
        for (key, checksum) in &inside {
            if key.0 == "mecha-browser-inside" {
                continue;
            }
            assert_eq!(
                workspace.get(key),
                Some(checksum),
                "{} {} is not the workspace's; regenerate image/inside.Cargo.lock from it",
                key.0,
                key.1
            );
        }
        for name in ["tokio", "libc", "serde", "serde_json", "anyhow"] {
            assert!(inside.keys().any(|(n, _)| n == name), "{name} not locked");
        }
    }
}

/// The start conditions the Mac answers (§12.3, 1, 2 and 7), each failing
/// alone against a stand-in `container` or kernel, beside the one that
/// passes.
#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use super::mac::{
        hold_vminit, holds_browser_image, kernel_is_pinned, pinned_container_among,
        process_started, service_running, vminit_image, with_the_image,
    };
    use super::Unready;
    use crate::testdir::TestDir;

    /// The real reader behind the sweep's reused-pid check: a process reads
    /// the same start time twice, another process reads its own, and a pid
    /// whose process has gone reads nothing, so the sweep never takes a
    /// stranger for the owner and never reaps on a read that failed.
    #[test]
    fn the_start_time_reader_tells_one_process_from_another() {
        let me = process_started(std::process::id()).expect("our own start time");
        assert_eq!(
            process_started(std::process::id()).as_deref(),
            Some(me.as_str())
        );
        let (secs, micros) = me.split_once('.').expect("seconds.micros");
        assert!(secs.parse::<u64>().unwrap() > 1_600_000_000, "{me}");
        assert_eq!(micros.len(), 6, "{me}");
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let theirs = process_started(child.id()).expect("the child's start time");
        assert_ne!(theirs, me);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(process_started(child.id()), None);
    }

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// The VM tests (`browser::vm_tests`) are compiled only with
    /// `macos-vm-tests`, so a run that asked for every backend and forgot
    /// the feature would build none of them and pass. This test is built
    /// exactly then, and makes that run fail by name.
    #[test]
    #[cfg(not(feature = "macos-vm-tests"))]
    fn requiring_every_backend_on_a_mac_requires_the_vm_tests() {
        // Only a Mac that has the pinned `container` can run them: a CI
        // runner, which cannot, sets the variable for its other backends
        // and must not go red here.
        if !super::CONTAINER_PATHS
            .iter()
            .any(|p| Path::new(p).is_file())
        {
            return;
        }
        assert!(
            std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none(),
            "MECHA_TEST_REQUIRE_BACKENDS is set and the browser's VM tests were left out: \
             run with --features macos-vm-tests"
        );
    }

    /// The sweep asks `container` alone, so a start whose image is not
    /// built can run it: a VM whose owner is gone is deleted by name, and
    /// one that is not the browser's is left.
    #[test]
    fn the_sweep_needs_only_container_and_deletes_a_vm_whose_owner_is_gone() {
        let dir = TestDir::new("browser-vm");
        let deleted = dir.join("deleted");
        let body = format!(
            r#"case "$1" in
list) echo '[{{"id":"mecha-browser-gone","status":{{"state":"running"}},"configuration":{{"id":"mecha-browser-gone","labels":{{"mecha.browser.pid":"2147483646","mecha.browser.started":"2.000000"}}}}}},{{"id":"buildkit","status":{{}},"configuration":{{"labels":{{}}}}}}]' ;;
delete) echo "$3" >> '{}' ;;
esac"#,
            deleted.display()
        );
        let swept = super::mac::sweep_with(&script(&dir, "container", &body)).unwrap();
        assert_eq!(swept.reaped, ["mecha-browser-gone"]);
        assert!(swept.left.is_empty(), "{:?}", swept.left);
        assert_eq!(
            std::fs::read_to_string(&deleted).unwrap().trim(),
            "mecha-browser-gone"
        );
    }

    /// BRM4: an image `container` says it does not hold skips `browse` for
    /// the start; anything else wrong with the list refuses the start.
    #[test]
    fn only_an_image_not_built_skips_browse_and_an_unreadable_list_refuses() {
        let dir = TestDir::new("browser-vm");
        let ask = |body: &str| {
            with_the_image(
                script(&dir, "container", body),
                dir.join("kernel"),
                "mecha-browser:abc".into(),
            )
        };
        let browser = r#"{"configuration":{"name":"docker.io/library/mecha-browser:abc"}}"#;
        let init = format!(r#"{{"configuration":{{"name":"{}"}}}}"#, vminit_image());
        assert!(ask(&format!("echo '[{browser},{init}]'")).is_ok());
        // An upgrade that moved the init's pin and not the browser's tag.
        let old = init.replace("@sha256:", "@sha256:0");
        for list in [format!("[{browser}]"), format!("[{browser},{old}]")] {
            match ask(&format!("echo '{list}'")) {
                Err(Unready::Image(why)) => {
                    assert!(why.contains("init image") && why.contains("features enable browser"))
                }
                got => panic!("an init image not held is Image: {got:?}"),
            }
        }
        let other = r#"echo '[{"configuration":{"name":"docker.io/library/mecha-browser:old"}}]'"#;
        match ask(other) {
            Err(Unready::Image(why)) => assert!(why.contains("features enable browser"), "{why}"),
            got => panic!("an image not built is Image: {got:?}"),
        }
        assert!(matches!(ask("echo '[]'"), Err(Unready::Image(_))));
        for broken in ["exit 1", "echo 'not json'", "echo '{}'"] {
            match ask(broken) {
                Err(Unready::Wall(_)) => {}
                got => panic!("{broken}: a list that cannot be read refuses: {got:?}"),
            }
        }
    }

    /// What `enable` asks the owner about is the build alone: an upgrade
    /// that moved only the init's pin leaves nothing to build, and `doctor`'s
    /// remedy runs with nobody to answer (review of #1202).
    #[test]
    fn an_absent_init_image_leaves_the_browser_image_built() {
        let dir = TestDir::new("browser-vm");
        let built = |list: &str| {
            let fake = script(&dir, "container", &format!("echo '{list}'"));
            holds_browser_image(&fake, "mecha-browser:abc")
        };
        let row = |name: &str| format!(r#"[{{"configuration":{{"name":"{name}"}}}}]"#);
        assert!(built(&row("docker.io/library/mecha-browser:abc")));
        assert!(!built(&row("docker.io/library/mecha-browser:old")));
        assert!(!built(&row(&vminit_image())));
        assert!(!built("{}"));
    }

    /// The init image is pulled by its pin when `container` does not hold
    /// it, never when it does, and a pull that fails is an error.
    #[test]
    fn the_init_image_is_pulled_only_when_not_held() {
        let dir = TestDir::new("browser-vm");
        let init = format!(r#"[{{"configuration":{{"name":"{}"}}}}]"#, vminit_image());
        let asked = |name: &str, list: &str, pulls: u8| {
            let log = dir.join(format!("{name}.log"));
            let fake = script(
                &dir,
                name,
                &format!(
                    "echo \"$*\" >> '{}'\n[ \"$2\" = list ] && echo '{list}' && exit 0\nexit {pulls}",
                    log.display()
                ),
            );
            let got = hold_vminit(&fake);
            (got, std::fs::read_to_string(log).unwrap())
        };
        let query = "image list --format json\n";
        let pull = format!("image pull {}\n", super::VMINIT);
        let (got, said) = asked("held", &init, 1);
        got.unwrap();
        assert_eq!(said, query);
        let (got, said) = asked("absent", "[]", 0);
        got.unwrap();
        assert_eq!(said, format!("{query}{pull}"));
        let (got, _) = asked("offline", "[]", 1);
        assert!(got.unwrap_err().to_string().contains("init image"));
        // A list that cannot be read is not "absent".
        let (got, said) = asked("unreadable", "{}", 0);
        assert!(got.is_err());
        assert_eq!(said, query);
    }

    #[test]
    fn condition_1_only_the_pinned_container_is_taken() {
        let dir = TestDir::new("browser-vm");
        let pinned = script(
            &dir,
            "pinned",
            &format!(
                "echo 'container CLI version {} (build: release)'",
                super::CONTAINER_VERSION
            ),
        );
        assert_eq!(
            pinned_container_among(std::slice::from_ref(&pinned)),
            Ok(pinned.clone())
        );
        let other = script(
            &dir,
            "other",
            "echo 'container CLI version 1.8.01 (build: release)'",
        );
        // BRM8: another version is `Version`, which a start goes on
        // without `browse` for; everything else about the CLI is the
        // wall's, and refuses.
        match pinned_container_among(&[other]).unwrap_err() {
            Unready::Version(why) => assert!(why.contains("is not `container` 1.8.0"), "{why}"),
            got => panic!("another version is Version: {got:?}"),
        }
        match pinned_container_among(&[dir.join("absent")]).unwrap_err() {
            Unready::Wall(why) => assert!(why.contains("no `container` at"), "{why}"),
            got => panic!("a missing CLI is the wall's: {got:?}"),
        }
        // The first path present is the one asked, as `find` asks them.
        for (name, body) in [
            ("broken", "exit 1"),
            ("silent", "true"),
            ("else", "echo 'container CLI version unknown'"),
            (
                "failing",
                "echo 'container CLI version 1.8.0 (build: release)'; exit 1",
            ),
        ] {
            match pinned_container_among(&[script(&dir, name, body), pinned.clone()]).unwrap_err() {
                Unready::Wall(why) => assert!(why.contains("is not `container`"), "{why}"),
                got => panic!("{name}: a CLI that names no version is the wall's: {got:?}"),
            }
        }
    }

    #[test]
    fn condition_2_a_stopped_service_refuses_the_start() {
        let dir = TestDir::new("browser-vm");
        let running = script(&dir, "running", "echo 'status running'");
        assert_eq!(service_running(&running), Ok(()));
        for (name, body) in [
            ("stopped", "echo 'status stopped'"),
            ("failed", "echo 'status running'; exit 1"),
            ("silent", "true"),
        ] {
            let err = service_running(&script(&dir, name, body)).unwrap_err();
            assert!(err.contains("not running"), "{name}: {err}");
        }
    }

    #[test]
    fn condition_7_only_the_pinned_kernel_is_taken() {
        let dir = TestDir::new("browser-vm");
        let other = dir.join(super::KERNEL_NAME);
        std::fs::write(&other, b"not the pinned kernel").unwrap();
        let err = kernel_is_pinned(other).unwrap_err();
        assert!(err.contains("is not the pinned kernel"), "{err}");
        let err = kernel_is_pinned(dir.join("absent")).unwrap_err();
        assert!(err.contains("is not there"), "{err}");
        // The control: this Mac's own kernel, when it has the pinned one.
        if let Some(home) = dirs::home_dir() {
            let real = home
                .join("Library/Application Support/com.apple.container/kernels")
                .join(super::KERNEL_NAME);
            if real.exists() {
                assert_eq!(kernel_is_pinned(real.clone()), Ok(real));
            }
        }
    }
}
