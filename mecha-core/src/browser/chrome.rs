//! Starting the browser a model drives, and where it runs.
//!
//! **In a jail with no network of its own.** The browser is real Chrome,
//! inside `bwrap --unshare-all`: no route to anything, this machine's
//! loopback included. The inside relay gives Chrome a loopback proxy and
//! carries each connection over stdio to the vetting proxy outside.
//! Even a page that gets past Chrome's flags has no other route out.
//!
//! **`--no-sandbox`, inside the jail.** Chrome's own sandbox wants user
//! namespaces, which AppArmor refuses a nested process on this kind of
//! machine, and `hud::render` met the same thing. The jail is the boundary:
//! a renderer that is broken out of finds a filesystem with nothing of the
//! owner's in it and only the relay on its loopback.
//!
//! **Nothing of the profile outlives the run.** The profile is in the
//! jail's own tmpfs, which goes when the process does. There is no
//! directory to forget to delete.
//!
//! The inside program alone sets up Chrome's debugging descriptors. It
//! runs unchanged behind either bwrap or the future Linux VM.
//! Core's real-browser tests strip the test helper's libtest banner before
//! HELLO. The CLI's `browser_jail` tests use the production wire unchanged.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use super::cdp::Cdp;
use super::proxy::{Policy, Proxy, Refusal};
use super::relay::{Driver, Opener};

/// A browser to use instead of the first one found.
pub const BROWSER_ENV: &str = "MECHA_BROWSER";
/// What the relay inside the jail is told, as JSON. Set by the jail's own
/// arguments and by nothing else.
pub const INSIDE_ENV: &str = "MECHA_BROWSER_INSIDE";
/// The command of this binary that runs inside the jail.
pub const INSIDE_COMMAND: &str = "browser-inside";

/// The loopback port inside the jail. It is the jail's own loopback, so it
/// collides with nothing outside.
const RELAY_PORT: u16 = 3128;
const POLICY_SUBDIR: &str = "policy";
/// Where Chrome and Chromium each read managed policy.
const POLICY_DIRS: [&str; 3] = [
    "/etc/opt/chrome/policies/managed",
    "/etc/chromium/policies/managed",
    // Where a build named `chromium-browser` looks (review of #1090): a
    // `BROWSERS` name with no directory here would run with no policy, and
    // only a machine that ships it would know.
    "/etc/chromium-browser/policies/managed",
];

/// The browser's own errands, switched off by managed policy.
///
/// A browser a model drives asks the network for what a page asks and
/// nothing else. Left alone, Chrome 158 asked for three things no page
/// did, each through the proxy to its maker: a connection to the default
/// search engine, a check of whether an assistant mode applies, and Safe
/// Browsing's key for real-time lookups, which send a prefix of each
/// address visited. Command-line features to stop each are renamed from
/// release to release; policy is the documented and stable way, and the
/// jail is what lets this process supply it. A test with a real browser
/// fails if anything is asked for that the page did not ask.
///
/// Safe Browsing off means no warning page for a known bad site. The
/// reader here is a model that would not heed one, and what protects the
/// owner from a bad page is the jail and the proxy.
fn policy() -> serde_json::Value {
    json!({
        "DefaultSearchProviderEnabled": false,
        "SearchSuggestEnabled": false,
        "SafeBrowsingProtectionLevel": 0,
        "BrowserNetworkTimeQueriesEnabled": false,
        "ComponentUpdatesEnabled": false,
        "MetricsReportingEnabled": false,
        "UrlKeyedAnonymizedDataCollectionEnabled": false,
        "DomainReliabilityAllowed": false,
        "NetworkPredictionOptions": 2,
        "AlternateErrorPagesEnabled": false,
        "BackgroundModeEnabled": false,
        "SyncDisabled": true,
        "BrowserSignin": 0,
        "TranslateEnabled": false,
        "SpellCheckServiceEnabled": false,
        "PasswordManagerEnabled": false,
        "AutofillAddressEnabled": false,
        "AutofillCreditCardEnabled": false,
        "GenAiDefaultSettings": 2,
        "PrivacySandboxAdTopicsEnabled": false,
        "PrivacySandboxSiteEnabledAdsEnabled": false,
        "PrivacySandboxAdMeasurementEnabled": false,
        "PrivacySandboxPromptEnabled": false,
        "PromotionalTabsEnabled": false,
        "DefaultBrowserSettingEnabled": false,
    })
}

const BROWSERS: [&str; 6] = [
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
];

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// A full Chrome on this machine: provided, never installed. Not the
/// stripped headless shell, so that what a site sees is the browser a
/// person would use.
pub fn find_browser() -> Option<PathBuf> {
    if let Some(named) = std::env::var_os(BROWSER_ENV) {
        let named = PathBuf::from(named);
        return named.is_file().then_some(named);
    }
    BROWSERS.iter().find_map(|name| {
        let path = Path::new(name);
        if path.is_absolute() {
            path.is_file().then(|| path.to_path_buf())
        } else {
            which(name)
        }
    })
}

/// What a launch needs from this machine.
#[derive(Debug, Clone)]
pub struct Launcher {
    /// The browser, as found. Its directory is what the jail is given.
    pub browser: PathBuf,
    pub bwrap: PathBuf,
    /// The program that runs the relay inside the jail: this binary.
    pub helper: PathBuf,
    /// Its arguments.
    pub helper_args: Vec<String>,
}

impl Launcher {
    /// Everything found, or the reason a browser cannot be started here.
    /// The reason is what a model and the owner are told.
    pub fn find() -> std::result::Result<Launcher, String> {
        audit_arch().map_err(|e| e.to_string())?;
        let browser = find_browser().ok_or_else(|| {
            format!("no Chrome or Chromium on this machine (set {BROWSER_ENV} to name one)")
        })?;
        let bwrap = which("bwrap").ok_or_else(|| {
            "no `bwrap` on PATH, and a browser is never run unconfined".to_string()
        })?;
        let helper = std::env::current_exe()
            .map_err(|e| format!("this binary's own path could not be read: {e}"))?;
        Ok(Launcher {
            browser,
            bwrap,
            helper,
            helper_args: vec![INSIDE_COMMAND.to_string()],
        })
    }

    /// Whether `bwrap` can make a jail here, asked by making one. Present
    /// is not working: a machine whose AppArmor refuses user namespaces has
    /// the binary and no jail, and the browser's own failure to start would
    /// not say so.
    pub fn preflight(&self) -> std::result::Result<(), String> {
        audit_arch().map_err(|e| e.to_string())?;
        let out = std::process::Command::new(&self.bwrap)
            .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("`{}` could not be run: {e}", self.bwrap.display()))?;
        if out.status.success() {
            return Ok(());
        }
        Err(format!(
            "`bwrap` cannot make a jail on this machine, and a browser is never run unconfined: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// What the relay inside the jail needs to know.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Inside {
    /// The browser, as the jail sees it.
    browser: String,
    args: Vec<String>,
}

/// Chrome's flags. Pure, so a test can read them.
fn browser_args(port: u16) -> Vec<String> {
    [
        "--headless=new",
        // See the module note: the jail is the sandbox.
        "--no-sandbox",
        "--disable-gpu",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-sync",
        "--mute-audio",
        "--window-size=1280,900",
        // Chrome resolves nothing: a name goes to the proxy as a name. The
        // one exclusion is the proxy's own address, which the rule would
        // otherwise fail too, leaving no way out at all. In the jail that
        // address is a loopback with only the relay on it.
        "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1",
        // Loopback is proxied too. Chrome does not proxy it unless told.
        "--proxy-bypass-list=<-loopback>",
        // A page can open a peer connection to a bare address over UDP,
        // with no name to resolve and no proxy in the path.
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--disable-quic",
        "--user-data-dir=/tmp/profile",
        "--remote-debugging-pipe",
    ]
    .iter()
    .map(|s| s.to_string())
    .chain([
        format!("--proxy-server=http://127.0.0.1:{port}"),
        "about:blank".to_string(),
    ])
    .collect()
}

/// The browser as the jail sees it. A distribution's `google-chrome` is a
/// wrapper script beside the real binary; the binary is what is run.
fn browser_inside(browser: &Path) -> String {
    let real = browser
        .canonicalize()
        .unwrap_or_else(|_| browser.to_path_buf());
    let dir = real.parent().unwrap_or(Path::new("/"));
    let name = if dir.join("chrome").is_file() {
        "chrome".into()
    } else {
        real.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "chrome".into())
    };
    format!("/browser/{name}")
}

/// `bwrap`'s arguments. Pure, so a test can read what the jail is given:
/// the system read-only, the browser's own directory, this binary,
/// managed policy and nothing of the owner's.
fn jail_args(launcher: &Launcher, scratch: &Path, inside: &Inside) -> Result<Vec<String>> {
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let mut a: Vec<String> = [
        // Every namespace, the network among them.
        "--unshare-all",
        // In the argv, so that a test can see no key is inherited.
        "--clearenv",
        "--die-with-parent",
        "--new-session",
        "--ro-bind",
        "/usr",
        "/usr",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--tmpfs",
        "/dev/shm",
        "--tmpfs",
        "/run",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    // The top-level system directories as this machine has them, asked and
    // not assumed (`hud::render::sandbox_args` has the incident).
    for dir in ["/bin", "/sbin", "/lib", "/lib32", "/lib64"] {
        match std::fs::symlink_metadata(dir) {
            Ok(meta) if meta.file_type().is_symlink() => {
                if let Ok(target) = std::fs::read_link(dir) {
                    a.extend(["--symlink".into(), s(&target), dir.into()]);
                }
            }
            Ok(_) => a.extend(["--ro-bind".into(), dir.into(), dir.into()]),
            Err(_) => {}
        }
    }
    if Path::new("/etc/fonts").exists() {
        a.extend(["--ro-bind".into(), "/etc/fonts".into(), "/etc/fonts".into()]);
    }
    for dir in POLICY_DIRS {
        a.extend([
            "--ro-bind".into(),
            s(&scratch.join(POLICY_SUBDIR)),
            dir.into(),
        ]);
    }
    // Check the very directory we bind. Either PATH or MECHA_BROWSER can
    // name a symlink, and a read-only bind still gives a renderer every byte.
    let browser = launcher
        .browser
        .canonicalize()
        .context("resolving the browser for its jail")?;
    let browser_dir = browser
        .parent()
        .context("the browser has no parent directory")?;
    let mecha = crate::work::mecha_home()?;
    let home =
        dirs::home_dir().context("cannot determine the owner's home for the browser jail")?;
    // A home inside the bound directory is the whole of it; for the mecha
    // home, a directory inside it is enough (`~/.mecha/vault/chrome`).
    for (name, path, inside_too) in [
        ("mecha home", Some(mecha), true),
        ("owner's home", Some(home), false),
        ("mecha home", crate::work::owner_mecha_home(), true),
        ("owner's home", crate::work::owner_home(), false),
    ] {
        let Some(path) = path else { continue };
        let path = crate::work::as_it_would_resolve(&std::path::absolute(path)?);
        if path.starts_with(browser_dir) {
            bail!("refusing a browser directory that contains the {name}. Set {BROWSER_ENV} to a browser in its own directory");
        }
        if inside_too && browser_dir.starts_with(&path) {
            bail!("refusing a browser directory inside the {name}. Set {BROWSER_ENV} to a browser in its own directory");
        }
    }
    a.extend([
        "--ro-bind".into(),
        browser_dir
            .to_str()
            .context("the browser directory is not UTF-8")?
            .into(),
        "/browser".into(),
        "--ro-bind".into(),
        s(&launcher.helper),
        "/mecha".into(),
        "--setenv".into(),
        "PATH".into(),
        "/usr/bin:/bin".into(),
        "--setenv".into(),
        "HOME".into(),
        "/tmp".into(),
        "--setenv".into(),
        INSIDE_ENV.into(),
        serde_json::to_string(inside).unwrap_or_default(),
        "--".into(),
        "/mecha".into(),
    ]);
    a.extend(launcher.helper_args.iter().cloned());
    Ok(a)
}

/// A pipe whose two ends are clear of descriptors 3 and 4 and closed on
/// exec. A new pipe is often *already* 3 and 4, and `dup2` of a descriptor
/// onto itself leaves its close-on-exec flag set, which hands the child
/// nothing.
fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut ends = [0i32; 2];
    // SAFETY: `ends` is two ints, as `pipe2` writes.
    if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both were just returned open by `pipe2` and are owned here.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
    let lift = |fd: OwnedFd| -> io::Result<OwnedFd> {
        // SAFETY: `fd` is open; `F_DUPFD_CLOEXEC` returns a new descriptor
        // at or above 20, owned by the caller.
        let high = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 20) };
        if high < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `high` is the new, open descriptor.
        Ok(unsafe { OwnedFd::from_raw_fd(high) })
    };
    Ok((lift(read)?, lift(write)?))
}

fn nonblocking(fd: &OwnedFd) -> io::Result<()> {
    // SAFETY: `fd` is open; these calls read and set its status flags.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// A running browser, its wire, and its way out. Dropping it ends all
/// three.
pub struct Chrome {
    cdp: Arc<Cdp>,
    proxy: Arc<Proxy>,
    wall: tokio::task::JoinHandle<()>,
    scratch: PathBuf,
}

impl Chrome {
    /// Start a browser that reaches what `policy` admits and nothing else.
    pub async fn launch(
        launcher: &Launcher,
        policy: Policy,
        stop: CancellationToken,
    ) -> Result<Chrome> {
        let scratch = std::env::temp_dir().join(format!(
            "mecha-browser-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        crate::create_private_dir(&scratch)?;
        let launched = Self::launch_in(launcher, policy, stop, &scratch).await;
        if launched.is_err() {
            let _ = std::fs::remove_dir_all(&scratch);
        }
        launched
    }

    async fn launch_in(
        launcher: &Launcher,
        policy: Policy,
        stop: CancellationToken,
        scratch: &Path,
    ) -> Result<Chrome> {
        let policy_dir = scratch.join(POLICY_SUBDIR);
        crate::create_private_dir(&policy_dir)?;
        std::fs::write(
            policy_dir.join("mecha.json"),
            serde_json::to_vec_pretty(&self::policy())?,
        )
        .context("writing the browser's policy")?;
        let stop = stop.child_token();
        let proxy = Arc::new(Proxy::new(policy, stop.clone()));
        let inside = Inside {
            browser: browser_inside(&launcher.browser),
            args: browser_args(RELAY_PORT),
        };

        let mut child = tokio::process::Command::new(&launcher.bwrap)
            .args(jail_args(launcher, scratch, &inside)?)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("starting {}", launcher.bwrap.display()))?;
        let mut stderr = child.stderr.take().context("browser relay stderr")?;
        const LIMIT: usize = 4096;
        let mut said = Vec::new();
        let result = {
            // Drain even after the cap, or a noisy helper can block before
            // HELLO. Chrome itself never inherits this pipe.
            let drain = async {
                let _ = (&mut stderr)
                    .take(LIMIT as u64)
                    .read_to_end(&mut said)
                    .await;
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            };
            let start = Self::connect(launcher, child, proxy, stop, scratch);
            tokio::pin!(start, drain);
            tokio::select! {
                _ = &mut drain => start.await,
                result = &mut start => {
                    // The last diagnostic can race EOF on stdout. Don't
                    // wait forever for an inherited stderr to close.
                    if result.is_err() {
                        let _ = tokio::time::timeout(std::time::Duration::from_millis(250), drain).await;
                    }
                    result
                }
            }
        };
        if result.is_ok() {
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            });
        }
        result.map_err(|err| {
            let mut text = String::from_utf8_lossy(&said)
                .trim()
                .escape_debug()
                .to_string();
            text.truncate(text.floor_char_boundary(LIMIT));
            if text.is_empty() {
                err
            } else {
                anyhow::anyhow!("{err:#} (browser startup stderr: \"{text}\")")
            }
        })
    }

    async fn connect(
        _launcher: &Launcher,
        mut child: tokio::process::Child,
        proxy: Arc<Proxy>,
        stop: CancellationToken,
        scratch: &Path,
    ) -> Result<Chrome> {
        let from = child.stdout.take().context("browser relay stdout")?;
        let to = child.stdin.take().context("browser relay stdin")?;
        #[cfg(test)]
        let from = tests::after_test_banner(_launcher, from).await?;
        let handler = proxy.clone();
        let (driver, cdp) = Driver::outside(from, to, move |stream| handler.serve(stream)).await?;
        let wall = tokio::spawn(async move {
            tokio::select! {
                _ = stop.cancelled() => {}
                _ = driver.run() => {}
            }
            stop.cancel();
            // Also kill an otherwise live wall on malformed input or pipe
            // failure. kill_on_drop covers cancellation of this task.
            let _ = child.kill().await;
        });
        let (from, to) = tokio::io::split(cdp);
        let chrome = Chrome {
            cdp: Arc::new(Cdp::over(from, to)),
            proxy,
            wall,
            scratch: scratch.to_path_buf(),
        };
        // Asked, not assumed: a browser that did not start says nothing,
        // and the first real call would then fail with a page's words.
        chrome
            .cdp
            .call(None, "Browser.getVersion", json!({}))
            .await
            .context("the browser did not start")?;
        Ok(chrome)
    }

    pub fn cdp(&self) -> &Cdp {
        &self.cdp
    }

    /// The wire, shared with a [`super::page::Page`] that outlives a borrow.
    pub fn cdp_handle(&self) -> Arc<Cdp> {
        Arc::clone(&self.cdp)
    }

    /// What the proxy refused since the last call.
    pub fn refusals(&self) -> Vec<Refusal> {
        self.proxy.refusals()
    }
}

impl Drop for Chrome {
    fn drop(&mut self) {
        self.wall.abort();
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

fn audit_arch() -> Result<u32> {
    if cfg!(target_arch = "x86_64") {
        Ok(0xc000_003e) // AUDIT_ARCH_X86_64
    } else if cfg!(all(target_arch = "aarch64", target_endian = "little")) {
        Ok(0xc000_00b7) // AUDIT_ARCH_AARCH64
    } else {
        bail!(
            "unsupported audit architecture for the browser seccomp filter: {}",
            std::env::consts::ARCH
        )
    }
}

/// The VM has no network, but vsock would still reach its host. Apply the
/// same restriction on Linux, before spawning Chrome. TSYNC includes any
/// threads Tokio already started. A positive return names a thread that
/// could not be synchronized and is also a failure.
///
/// `io_uring_setup` is refused too: since Linux 5.19 `IORING_OP_SOCKET`
/// makes a socket inside the kernel without the `socket` syscall this
/// filter reads, so a filter that allowed io_uring would deny vsock only to
/// a caller that did not know the other door. The browser does not use it.
fn install_filter() -> Result<()> {
    use libc::{sock_filter, sock_fprog};
    let arch = audit_arch()?;
    let load = |offset| sock_filter {
        code: (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16,
        jt: 0,
        jf: 0,
        k: offset,
    };
    let equal = |value, yes, no| sock_filter {
        code: (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16,
        jt: yes,
        jf: no,
        k: value,
    };
    let ret = |action| sock_filter {
        code: (libc::BPF_RET | libc::BPF_K) as u16,
        jt: 0,
        jf: 0,
        k: action,
    };
    let mut instructions = [
        load(4), // seccomp_data.arch
        equal(arch, 1, 0),
        ret(libc::SECCOMP_RET_KILL_PROCESS),
        load(0), // seccomp_data.nr
        // x32 shares the x86_64 audit architecture and sets bit 30.
        sock_filter {
            code: (libc::BPF_ALU | libc::BPF_AND | libc::BPF_K) as u16,
            jt: 0,
            jf: 0,
            k: if cfg!(target_arch = "x86_64") {
                !0x4000_0000
            } else {
                u32::MAX
            },
        },
        // io_uring makes sockets without passing through `socket`.
        equal(libc::SYS_io_uring_setup as u32, 4, 0),
        equal(libc::SYS_socket as u32, 0, 2),
        load(16), // low word of seccomp_data.args[0], the int domain
        equal(libc::AF_VSOCK as u32, 1, 0),
        ret(libc::SECCOMP_RET_ALLOW),
        ret(libc::SECCOMP_RET_ERRNO | libc::EPERM as u32),
    ];
    let program = sock_fprog {
        len: instructions.len() as u16,
        filter: instructions.as_mut_ptr(),
    };
    // SAFETY: prctl takes integer arguments here. The kernel copies the
    // program and its live array during the synchronous seccomp syscall.
    unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(io::Error::last_os_error()).context("PR_SET_NO_NEW_PRIVS");
        }
        match libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_SET_MODE_FILTER,
            libc::SECCOMP_FILTER_FLAG_TSYNC,
            &program,
        ) {
            0 => Ok(()),
            -1 => Err(io::Error::last_os_error()).context("installing browser seccomp"),
            tid => bail!("browser seccomp failed to synchronize thread {tid}"),
        }
    }
}

/// The relay, and the browser under it. Runs inside the jail
/// [`Chrome::launch`] builds, and only there: it is told what to do by
/// [`INSIDE_ENV`], which nothing but the jail's arguments sets. Returns the
/// browser's exit code.
pub async fn run_inside() -> Result<i32> {
    use std::os::fd::AsFd;
    use tokio::net::unix::pipe::{Receiver, Sender};

    let told = std::env::var(INSIDE_ENV)
        .with_context(|| format!("{INSIDE_ENV} is not set: this runs only inside the jail"))?;
    let inside: Inside = serde_json::from_str(&told).context("reading the jail's instructions")?;
    install_filter().context("installing the browser AF_VSOCK seccomp filter")?;
    let stdin = io::stdin().as_fd().try_clone_to_owned()?;
    let stdout = io::stdout().as_fd().try_clone_to_owned()?;
    nonblocking(&stdin)?;
    nonblocking(&stdout)?;
    let (driver, cdp, mut opener) = Driver::inside(
        Receiver::from_owned_fd(stdin)?,
        Sender::from_owned_fd(stdout)?,
    )
    .await?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", RELAY_PORT))
        .await
        .context("binding the relay inside the jail")?;

    // Ours to write and the browser's to read (3), and the reverse (4).
    let (calls_read, calls_write) = pipe().context("making the browser's pipe")?;
    let (replies_read, replies_write) = pipe().context("making the browser's pipe")?;
    let (theirs_in, theirs_out) = (calls_read.as_raw_fd(), replies_write.as_raw_fd());

    let mut command = tokio::process::Command::new(&inside.browser);
    command
        .args(&inside.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // SAFETY: only `dup2`, which is async-signal-safe, between fork and
    // exec. Both sources are at or above 20, so neither is its own
    // target, and `dup2` clears close-on-exec on 3 and 4.
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(theirs_in, 3) < 0 || libc::dup2(theirs_out, 4) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("starting {}", inside.browser))?;
    // The child has its copies; these would otherwise hold the pipe
    // open after it is gone.
    drop((calls_read, replies_write));

    nonblocking(&calls_write)?;
    nonblocking(&replies_read)?;
    let to =
        tokio::net::unix::pipe::Sender::from_owned_fd(calls_write).context("the browser's pipe")?;
    let from = tokio::net::unix::pipe::Receiver::from_owned_fd(replies_read)
        .context("the browser's pipe")?;

    let (mut calls, mut replies) = tokio::io::split(cdp);
    let (mut from, mut to) = (from, to);
    let connections = async {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                // One aborted connection, or a moment without descriptors,
                // is not a browser that is gone. Asking again at once does
                // not clear either.
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                continue;
            };
            relay_connection(&mut opener, socket)?;
        }
    };
    // EOF on either debugging pipe means there is no browser left to
    // drive. Do not wait for the other direction, even if it is blocked.
    tokio::select! {
        status = child.wait() => Ok(status?.code().unwrap_or(1)),
        result = driver.run() => { result?; bail!("browser relay stopped") }
        result = connections => result,
        result = tokio::io::copy(&mut calls, &mut to) => { result?; bail!("browser CDP input closed") }
        result = tokio::io::copy(&mut from, &mut replies) => { result?; bail!("browser CDP output closed") }
    }
}

fn relay_connection(
    opener: &mut Opener,
    mut socket: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
) -> io::Result<()> {
    let mut stream = match opener.open() {
        Ok(stream) => stream,
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
        Err(e) => return Err(e),
    };
    tokio::spawn(async move {
        let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
    });
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::Value;
    use std::net::SocketAddr;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn launcher() -> Launcher {
        Launcher {
            browser: PathBuf::from("/bin/sh"),
            bwrap: PathBuf::from("/usr/bin/bwrap"),
            helper: PathBuf::from("/home/owner/bin/mecha"),
            helper_args: vec![INSIDE_COMMAND.into()],
        }
    }

    #[test]
    fn the_browser_is_started_resolving_nothing_and_proxying_everything() {
        let args = browser_args(3128);
        for needed in [
            "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1",
            "--proxy-server=http://127.0.0.1:3128",
            "--proxy-bypass-list=<-loopback>",
            "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
            "--disable-quic",
            "--remote-debugging-pipe",
            "--user-data-dir=/tmp/profile",
        ] {
            assert!(args.iter().any(|a| a == needed), "missing {needed}");
        }
        // A debugging port is the thing the pipe exists to avoid.
        assert!(!args
            .iter()
            .any(|a| a.starts_with("--remote-debugging-port")));
    }

    /// The jail is given no network, no environment, and nothing of the
    /// owner's but this binary, read-only, and the managed policy.
    #[test]
    fn the_jail_holds_nothing_of_the_owners() {
        let inside = Inside {
            browser: "/browser/chrome".into(),
            args: browser_args(RELAY_PORT),
        };
        let scratch = Path::new("/tmp/scratch-1");
        let args = jail_args(&launcher(), scratch, &inside).unwrap();
        assert_eq!(args[0], "--unshare-all");
        assert!(args.iter().any(|a| a == "--clearenv"));
        assert!(args.iter().any(|a| a == "--die-with-parent"));
        assert!(!args.iter().any(|a| a == "--share-net"));
        // Every bind, as (flag, source).
        let binds: Vec<(&str, &str)> = args
            .windows(2)
            .filter(|w| w[0] == "--bind" || w[0] == "--ro-bind")
            .map(|w| (w[0].as_str(), w[1].as_str()))
            .collect();
        let writable: Vec<&str> = binds
            .iter()
            .filter(|(flag, _)| *flag == "--bind")
            .map(|(_, src)| *src)
            .collect();
        assert!(writable.is_empty(), "writable binds: {writable:?}");
        // The policy is read-only, at every place a browser looks.
        for dir in POLICY_DIRS {
            let at = args.iter().position(|a| a == dir).unwrap();
            assert_eq!(args[at - 2..at], ["--ro-bind", "/tmp/scratch-1/policy"]);
        }
        // And every Linux name `find` may pick has one: a browser found by
        // a name with no directory bound would run with no policy at all.
        for name in BROWSERS.iter().filter(|n| !n.starts_with('/')) {
            let dir = match *name {
                "google-chrome" | "google-chrome-stable" => "/etc/opt/chrome/policies/managed",
                other => &format!("/etc/{other}/policies/managed"),
            };
            assert!(POLICY_DIRS.contains(&dir), "{name}: no policy at {dir}");
        }
        assert!(
            binds
                .iter()
                .all(|(_, src)| !src.starts_with("/home") || *src == "/home/owner/bin/mecha"),
            "{binds:?}"
        );
        // The relay is told what to do by the jail's arguments.
        let at = args.iter().position(|a| a == INSIDE_ENV).unwrap();
        let told: Inside = serde_json::from_str(&args[at + 1]).unwrap();
        assert_eq!(told, inside);
        assert_eq!(args[args.len() - 2..], ["/mecha", INSIDE_COMMAND]);

        // The browser itself can be what would bring the home into the jail.
        let home = crate::work::tests::HomeGuard::new();
        let mut unsafe_launcher = launcher();
        unsafe_launcher.browser = home.dir().join("chrome");
        std::fs::write(&unsafe_launcher.browser, b"").unwrap();
        let err = jail_args(&unsafe_launcher, scratch, &inside).unwrap_err();
        assert!(err.to_string().contains("mecha home"), "{err}");

        // A PATH entry in a subdirectory can point straight back into the home.
        let bin = home.dir().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let link = bin.join("chrome");
        std::os::unix::fs::symlink(&unsafe_launcher.browser, &link).unwrap();
        unsafe_launcher.browser = link;
        assert!(jail_args(&unsafe_launcher, scratch, &inside).is_err());

        // A browser kept inside the mecha home would bring that part of it.
        let kept = home.dir().join("vault");
        std::fs::create_dir(&kept).unwrap();
        unsafe_launcher.browser = kept.join("chrome");
        std::fs::write(&unsafe_launcher.browser, b"").unwrap();
        let err = jail_args(&unsafe_launcher, scratch, &inside).unwrap_err();
        assert!(err.to_string().contains("inside the mecha home"), "{err}");
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    #[test]
    fn seccomp_changes_vsock_to_eperm_in_a_child() {
        const CHILD: &str = "MECHA_TEST_BROWSER_SECCOMP_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "browser::chrome::tests::seccomp_changes_vsock_to_eperm_in_a_child",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success() && stderr.contains("filtered vsock denied"),
                "{stderr}"
            );
            return;
        }

        fn probe(domain: i32) -> Option<i32> {
            // SAFETY: socket takes three integers and returns an owned fd
            // on success. Capture errno immediately on failure.
            let fd = unsafe { libc::socket(domain, libc::SOCK_STREAM, 0) };
            if fd == -1 {
                return io::Error::last_os_error().raw_os_error();
            }
            // SAFETY: the successful socket is owned here.
            drop(unsafe { OwnedFd::from_raw_fd(fd) });
            None
        }
        fn ring() -> Option<i32> {
            // io_uring_params is 120 bytes; zeroed asks for nothing special.
            let mut params = [0u8; 120];
            // SAFETY: io_uring_setup reads and writes the params buffer we
            // own for the duration of the call, and returns an fd we own.
            let fd = unsafe { libc::syscall(libc::SYS_io_uring_setup, 1u32, params.as_mut_ptr()) };
            if fd < 0 {
                return io::Error::last_os_error().raw_os_error();
            }
            // SAFETY: the successful ring is owned here.
            drop(unsafe { OwnedFd::from_raw_fd(fd as i32) });
            None
        }
        let before = probe(libc::AF_VSOCK);
        let ring_before = ring();
        install_filter().unwrap();
        assert_eq!(probe(libc::AF_VSOCK), Some(libc::EPERM));
        assert_eq!(
            ring(),
            Some(libc::EPERM),
            "io_uring would make sockets past the filter"
        );
        assert_eq!(probe(libc::AF_UNIX), None);
        eprintln!("filtered vsock denied");
        assert_ne!(before, Some(libc::EPERM), "the host already denies vsock");
        // Where the host allows io_uring, the filter is what refuses it. A
        // host that disables it (kernel.io_uring_disabled) leaves no control.
        if ring_before.is_none() {
            eprintln!("io_uring control: allowed before the filter");
        }
    }

    #[test]
    fn a_pipe_is_clear_of_the_descriptors_the_browser_reads() {
        let (read, write) = pipe().unwrap();
        assert!(read.as_raw_fd() >= 20 && write.as_raw_fd() >= 20);
    }

    #[tokio::test]
    async fn a_full_relay_refuses_one_socket_then_accepts_another() {
        use crate::browser::relay::MAX_LIVE;
        use tokio::io::{duplex, split};

        tokio::time::timeout(Duration::from_secs(5), async {
            let (a, b) = duplex(4096);
            let (ar, aw) = split(a);
            let (br, bw) = split(b);
            let (tx, mut peers) = tokio::sync::mpsc::unbounded_channel();
            let ((inside, mut cdp, mut opener), (outside, mut other)) = tokio::try_join!(
                Driver::inside(ar, aw),
                Driver::outside(br, bw, move |s| tx.send(s).unwrap())
            )
            .unwrap();
            tokio::spawn(inside.run());
            tokio::spawn(outside.run());

            // CDP holds the first slot. Keep both ends of every other stream live.
            let mut held = Vec::new();
            for _ in 1..MAX_LIVE {
                held.push((opener.open().unwrap(), peers.recv().await.unwrap()));
            }
            let (mut client, socket) = duplex(16);
            relay_connection(&mut opener, socket).unwrap();
            assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
            cdp.write_u8(7).await.unwrap();
            assert_eq!(other.read_u8().await.unwrap(), 7);

            // Wait for RESET to reach the inside before trying the next socket.
            let (mut local, peer) = held.pop().unwrap();
            drop(peer);
            assert_eq!(
                local.read_u8().await.unwrap_err().kind(),
                io::ErrorKind::ConnectionReset
            );
            let (mut client, socket) = duplex(16);
            relay_connection(&mut opener, socket).unwrap();
            client.write_u8(8).await.unwrap();
            assert_eq!(peers.recv().await.unwrap().read_u8().await.unwrap(), 8);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn launch_reports_bounded_startup_stderr_before_and_after_hello() {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        let dir = crate::testdir::TestDir::new("browser-startup");
        for (phase, handshake, expected) in [
            ("early", "", "HELLO failed"),
            (
                "late",
                "/bin/dd bs=1 count=22 2>/dev/null",
                "the browser did not start",
            ),
        ] {
            let mut launcher = launcher();
            launcher.bwrap = dir.join(phase);
            let mut script = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o700)
                .open(&launcher.bwrap)
                .unwrap();
            // Echo the outside's HELLO for the second case. Write more than
            // a pipe can hold before exiting, including terminal control bytes.
            writeln!(script, "#!/bin/sh\n{handshake}\nprintf 'fixture refusal\\033[31m\\n%02097152dEND' 1 >&2\nexit 1").unwrap();
            drop(script);
            let err = tokio::time::timeout(
                Duration::from_secs(5),
                Chrome::launch(&launcher, Policy::new(&[], &[]), CancellationToken::new()),
            )
            .await
            .unwrap()
            .err()
            .expect("the fixture refused startup");
            let why = format!("{err:#}");
            assert!(
                why.contains(expected) && why.contains("fixture refusal"),
                "{why}"
            );
            assert!(!why.contains('\x1b') && !why.contains("END"));
            assert!(why.len() < 5000, "unbounded error of {} bytes", why.len());
        }
    }

    #[tokio::test]
    async fn the_relay_refuses_to_run_outside_the_jail() {
        // No instructions at all, which is every run but the jail's.
        if std::env::var_os(INSIDE_ENV).is_none() {
            assert!(run_inside().await.is_err());
        }
    }

    /// Not a test: the relay, when this test binary is the jail's helper.
    /// Outside the jail the variable is unset and this returns at once.
    #[tokio::test]
    async fn inside_the_jail() {
        if std::env::var_os(INSIDE_ENV).is_some() {
            let code = run_inside().await.unwrap_or(1);
            std::process::exit(code);
        }
    }

    // Only libtest prints a banner before entering the helper. Consume
    // exactly its --quiet prefix here, never in the protocol decoder.
    // LineWriter flushes its newline before the relay writes fd 1 directly.
    // process::exit in inside_the_jail skips libtest's trailing summary.
    pub(super) async fn after_test_banner(
        launcher: &Launcher,
        mut from: tokio::process::ChildStdout,
    ) -> Result<tokio::process::ChildStdout> {
        if launcher.helper_args.iter().any(|arg| arg == "--quiet") {
            const BANNER: &[u8] = b"\nrunning 1 test\n";
            let mut bytes = [0; BANNER.len()];
            tokio::time::timeout(Duration::from_secs(10), from.read_exact(&mut bytes)).await??;
            anyhow::ensure!(bytes == BANNER, "unexpected libtest banner: {bytes:?}");
        }
        Ok(from)
    }

    /// A launcher whose helper is this test binary, or `None` where this
    /// machine has no browser or no working `bwrap`. With
    /// `MECHA_TEST_REQUIRE_BACKENDS=1` a missing one is a failure, because
    /// in CI a skipped test reads exactly like a passing one.
    pub(crate) fn real_launcher() -> Option<Launcher> {
        let require = std::env::var("MECHA_TEST_REQUIRE_BACKENDS").as_deref() == Ok("1");
        match Launcher::find().and_then(|l| l.preflight().map(|()| l)) {
            Ok(found) => Some(Launcher {
                helper_args: [
                    "--exact",
                    "browser::chrome::tests::inside_the_jail",
                    "--quiet",
                    "--test-threads=1",
                ]
                .iter()
                .map(|s| s.to_string())
                .collect(),
                ..found
            }),
            Err(why) => {
                assert!(!require, "this machine cannot start a browser: {why}");
                eprintln!("skipped: {why}");
                None
            }
        }
    }

    /// An origin that answers every request with `body`, and counts them.
    async fn origin(body: &'static str) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        tokio::spawn({
            let hits = std::sync::Arc::clone(&hits);
            async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        return;
                    };
                    hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    tokio::spawn(async move {
                        let mut buf = [0u8; 4096];
                        let _ = stream.read(&mut buf).await;
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(reply.as_bytes()).await;
                        let _ = stream.shutdown().await;
                    });
                }
            }
        });
        (port, hits)
    }

    async fn page(chrome: &Chrome) -> String {
        let target = chrome
            .cdp()
            .call(None, "Target.createTarget", json!({"url": "about:blank"}))
            .await
            .unwrap();
        let attached = chrome
            .cdp()
            .call(
                None,
                "Target.attachToTarget",
                json!({"targetId": target["targetId"], "flatten": true}),
            )
            .await
            .unwrap();
        let session = attached["sessionId"].as_str().unwrap().to_string();
        chrome
            .cdp()
            .call(Some(&session), "Page.enable", json!({}))
            .await
            .unwrap();
        session
    }

    async fn open(chrome: &Chrome, session: &str, url: &str) {
        let mut events = chrome.cdp().events();
        chrome
            .cdp()
            .call(Some(session), "Page.navigate", json!({"url": url}))
            .await
            .unwrap();
        let loaded = async {
            loop {
                match events.recv().await {
                    Ok(e) if e.method == "Page.loadEventFired" => return,
                    Ok(_) => {}
                    Err(_) => return,
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(20), loaded).await;
    }

    async fn eval(chrome: &Chrome, session: &str, expression: &str) -> Value {
        chrome
            .cdp()
            .call(
                Some(session),
                "Runtime.evaluate",
                json!({"expression": expression, "awaitPromise": true, "returnByValue": true}),
            )
            .await
            .unwrap()["result"]["value"]
            .take()
    }

    /// The whole path, with a real browser: a page on an admitted host
    /// loads through the relay and the proxy and is read back; a script on
    /// that page cannot reach this machine by number, by name or by a host
    /// the policy resolves to it; each refusal is kept; and nothing of the
    /// profile is left behind.
    #[tokio::test]
    async fn a_real_browser_reaches_an_admitted_host_and_nothing_on_this_machine() {
        let Some(launcher) = real_launcher() else {
            return;
        };
        let (port, hits) =
            origin("<title>fixture page</title><p id=x>read through the proxy</p>").await;
        let (secret_port, secret_hits) = origin("the model server").await;

        // `site.example` is the fixture, admitted on purpose; every other
        // name and every number is vetted by the real list.
        let policy = Policy::for_tests(
            move |host, port| match host.as_str() {
                "site.example" | "rebind.example" => {
                    vec![SocketAddr::from(([127, 0, 0, 1], port))]
                }
                other => other
                    .parse::<std::net::IpAddr>()
                    .map(|ip| vec![SocketAddr::new(ip, port)])
                    .unwrap_or_default(),
            },
            |host| host == "site.example",
        );
        let chrome = Chrome::launch(&launcher, policy, CancellationToken::new())
            .await
            .unwrap();
        let scratch = chrome.scratch.clone();
        let session = page(&chrome).await;

        open(&chrome, &session, &format!("http://site.example:{port}/")).await;
        assert_eq!(
            eval(&chrome, &session, "document.title").await,
            "fixture page"
        );
        assert_eq!(
            eval(
                &chrome,
                &session,
                "document.getElementById('x').textContent"
            )
            .await,
            "read through the proxy"
        );
        assert!(hits.load(std::sync::atomic::Ordering::SeqCst) >= 1);
        // The browser asked the proxy for the page and for nothing of its
        // own: every other name is refused by this test's resolver, so an
        // errand to an update or metrics host would be in this list.
        tokio::time::sleep(Duration::from_secs(6)).await;
        let own = chrome.refusals();
        assert!(
            own.is_empty(),
            "the browser asked for hosts no page did: {own:?}"
        );

        // From that page, three ways at a service on this machine.
        for target in [
            format!("http://127.0.0.1:{secret_port}/"),
            format!("http://localhost:{secret_port}/"),
            format!("http://rebind.example:{secret_port}/"),
        ] {
            // What the page is told is not the measure: the proxy's 403
            // is an answer, and a script sees an opaque one. The measure is
            // below: the service was never connected to.
            eval(
                &chrome,
                &session,
                &format!(
                    "fetch('{target}', {{mode: 'no-cors'}}).then(() => 'answered').catch(() => 'failed')"
                ),
            )
            .await;
        }
        assert_eq!(
            secret_hits.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a page reached a service on this machine"
        );
        let refused: Vec<String> = chrome.refusals().into_iter().map(|r| r.host).collect();
        for host in ["127.0.0.1", "localhost", "rebind.example"] {
            assert!(
                refused.iter().any(|h| h == host),
                "{host} not in {refused:?}"
            );
        }

        drop(chrome);
        assert!(!scratch.exists(), "the run left its scratch directory");
    }
}
