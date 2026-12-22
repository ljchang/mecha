//! A signed-in site's browser: one browser, for one site, that reaches the
//! site's hosts and nothing else (docs/SITE-SESSIONS-DESIGN.md).
//!
//! What starts it is the wall, and there is one per system ([`mac`]). What
//! drives it is the same on both, and is mecha-core's own source, compiled
//! here from the same files. **It is not linked**: the vault names no crate
//! of the agent's (`tests/no_edge.rs`), and compiling the files keeps the
//! proxy's one waiver, which lets a test serve pages on loopback, inside
//! `cfg(test)`, where a shared crate would have to export it.

#[path = "../../../mecha-core/src/browser/cdp.rs"]
#[allow(dead_code)]
mod cdp;
#[path = "../../../mecha-core/src/browser/flags.rs"]
mod flags;
#[path = "../../../mecha-core/src/browser/inside.rs"]
#[allow(dead_code, unused_imports)]
mod inside;
#[path = "../../../mecha-core/src/browser/proxy.rs"]
#[allow(dead_code)]
mod proxy;
#[path = "../../../mecha-core/src/browser/relay.rs"]
#[allow(dead_code)]
mod relay;

#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(target_os = "macos")]
pub mod updates;
#[cfg(all(test, target_os = "macos", feature = "macos-vm-tests"))]
mod vm_tests;

use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use crate::HostPattern;
use cdp::Cdp;
use inside::{Inside, PROFILE, RELAY_PORT};
use proxy::{Policy, Proxy};
use relay::Driver;

/// What the far side says once it can hear. **Nothing is sent before it.**
/// Bytes written to a VM's console before the guest has opened it are lost
/// (docs/SITE-SESSIONS-DESIGN.md §3.1), so the inside speaks first.
pub const READY: &[u8] = b"MECHA-SITE-READY\n";
/// The most read while waiting for [`READY`].
const MAX_BEFORE_READY: usize = 4096;
/// How long a wall has to come up, a VM's boot included.
const START_LIMIT: Duration = Duration::from_secs(30);
/// How long a browser has to close by itself, and a VM to write its disk
/// out and power off, before it is killed.
const END_LIMIT: Duration = Duration::from_secs(10);
/// How much of what the wall said is kept for an error.
const SAID: usize = 4096;

/// The managed policy the browser runs under, as its image carries it.
pub fn browser_policy() -> Value {
    flags::policy()
}

/// A file held by one holder at a time, for as long as this lives.
#[derive(Debug)]
pub struct Lock(std::fs::File);

impl Lock {
    /// `None` when another holds it.
    pub fn take(at: &std::path::Path) -> std::io::Result<Option<Lock>> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(at)?;
        // SAFETY: the descriptor is open for the call.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(Lock(file)));
        }
        match std::io::Error::last_os_error() {
            e if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            e => Err(e),
        }
    }
}

impl Drop for Lock {
    /// Let go in words and not by closing: a child being started at this
    /// moment has a copy of the descriptor until it runs its own program,
    /// and would hold the lock that long.
    fn drop(&mut self) {
        // SAFETY: the descriptor is open for the call.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// A started wall: the process that is it, whose standard input and output
/// are the one way in and out.
pub struct Wall {
    pub child: tokio::process::Child,
    /// The browser, as the wall sees it.
    pub browser: String,
    pub dictionaries: Option<String>,
    /// Chrome's own sandbox is dropped only by a wall that cannot hold it.
    pub no_sandbox: bool,
    /// What keeps this the only session on the site's profile. Let go only
    /// once the wall's process has been waited for.
    pub only: Lock,
}

/// A site's browser, running. Dropping it kills the wall.
pub struct Browser {
    cdp: Arc<Cdp>,
    proxy: Arc<Proxy>,
    stop: CancellationToken,
    wall: Option<tokio::task::JoinHandle<bool>>,
}

impl Browser {
    /// Drive the browser behind `wall`, letting it reach `hosts` and no
    /// other. An empty list is refused here, which no caller can go round,
    /// and by whoever opens a site before there is a wall ([`some_hosts`]).
    pub async fn start(wall: Wall, hosts: Vec<HostPattern>) -> Result<Browser> {
        some_hosts(&hosts)?;
        Self::start_with(
            wall,
            Policy::only(move |host| hosts.iter().any(|h| h.matches(host))),
        )
        .await
    }

    async fn start_with(wall: Wall, policy: Policy) -> Result<Browser> {
        let Wall {
            mut child,
            browser,
            dictionaries,
            no_sandbox,
            only,
        } = wall;
        let from = child.stdout.take().context("the wall has no output")?;
        let to = child.stdin.take().context("the wall has no input")?;
        let mut stderr = child.stderr.take().context("the wall has no errors")?;
        // The last of what it says is what explains a start that failed.
        let said: Arc<Mutex<Vec<u8>>> = Arc::default();
        tokio::spawn({
            let said = said.clone();
            async move {
                let mut chunk = [0; 1024];
                while let Ok(n @ 1..) = stderr.read(&mut chunk).await {
                    let mut said = said.lock().unwrap_or_else(|e| e.into_inner());
                    said.extend_from_slice(&chunk[..n]);
                    let over = said.len().saturating_sub(SAID);
                    said.drain(..over);
                }
            }
        });
        // One task has the wall and its lock from here on, whatever becomes
        // of this start: a wall is ended by asking `stop`, and the lock goes
        // only after its process has been waited for. The guard asks for a
        // start that fails, or whose caller gives up on it.
        let stop = CancellationToken::new();
        let unless_started = stop.clone().drop_guard();
        let mut wall = tokio::spawn({
            let stop = stop.clone();
            async move {
                let ended = tokio::select! {
                    _ = stop.cancelled() => None,
                    status = child.wait() => status.ok(),
                };
                if ended.is_none() {
                    // Killed and waited for.
                    let _ = child.kill().await;
                }
                stop.cancel();
                drop(only);
                ended.is_some_and(|status| status.success())
            }
        });
        let told = Inside {
            browser,
            args: flags::browser_args(RELAY_PORT, PROFILE, no_sandbox),
            probe: !no_sandbox,
            dictionaries,
        };
        let connected = tokio::time::timeout(
            START_LIMIT,
            Self::connect(from, to, told, policy, stop.clone()),
        )
        .await
        .unwrap_or_else(|_| {
            Err(anyhow::anyhow!(
                "the site's browser did not start within {} s",
                START_LIMIT.as_secs()
            ))
        });
        match connected {
            Ok((cdp, proxy)) => Ok(Browser {
                cdp,
                proxy,
                stop: unless_started.disarm(),
                wall: Some(wall),
            }),
            Err(e) => {
                stop.cancel();
                let _ = (&mut wall).await;
                tokio::time::sleep(Duration::from_millis(100)).await;
                let said = said.lock().unwrap_or_else(|e| e.into_inner());
                let text = String::from_utf8_lossy(&said)
                    .trim()
                    .escape_debug()
                    .to_string();
                Err(match text.is_empty() {
                    true => e,
                    false => anyhow::anyhow!("{e:#} (the wall said: \"{text}\")"),
                })
            }
        }
    }

    async fn connect(
        mut from: impl AsyncRead + Unpin + Send + 'static,
        mut to: impl AsyncWrite + Unpin + Send + 'static,
        told: Inside,
        policy: Policy,
        stop: CancellationToken,
    ) -> Result<(Arc<Cdp>, Arc<Proxy>)> {
        ready(&mut from).await?;
        let told = serde_json::to_vec(&told)?;
        to.write_all(&(told.len() as u32).to_be_bytes()).await?;
        to.write_all(&told).await?;
        to.flush().await?;

        let carried = stop.child_token();
        let proxy = Arc::new(Proxy::new(policy, carried.clone()));
        let handler = proxy.clone();
        let (driver, wire) =
            Driver::outside_within(from, to, START_LIMIT, move |s| handler.serve(s)).await?;
        tokio::spawn(async move {
            tokio::select! {
                _ = stop.cancelled() => {}
                _ = driver.run() => {}
            }
            carried.cancel();
            // The pipe closing by itself is a browser that ended, and a VM
            // then writes its disk out. One that takes longer is killed.
            let _ = tokio::time::timeout(END_LIMIT, stop.cancelled()).await;
            stop.cancel();
        });
        let (from, to) = tokio::io::split(wire);
        let cdp = Arc::new(Cdp::over(from, to));
        // Asked, not assumed: a browser that did not start says nothing.
        cdp.call(None, "Browser.getVersion", json!({}))
            .await
            .context("the site's browser did not answer")?;
        Ok((cdp, proxy))
    }

    /// What drives a site comes later (design §4); until then only the
    /// checks and tests call it.
    #[allow(dead_code)]
    async fn call(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value> {
        self.cdp.call(session, method, params).await
    }

    /// Go to `url` in a tab of its own and give back the page's text.
    #[cfg(target_os = "macos")]
    async fn text_of(&self, url: &str) -> Result<String> {
        let made = self
            .call(None, "Target.createTarget", json!({"url": "about:blank"}))
            .await?;
        let attached = self
            .call(
                None,
                "Target.attachToTarget",
                json!({"targetId": made["targetId"], "flatten": true}),
            )
            .await?;
        let session = attached["sessionId"].as_str().context("no session")?;
        let went = self
            .call(Some(session), "Page.navigate", json!({ "url": url }))
            .await?;
        if let Some(error) = went["errorText"].as_str() {
            return Ok(format!("failed: {error}"));
        }
        for _ in 0..100 {
            let read = self
                .call(
                    Some(session),
                    "Runtime.evaluate",
                    json!({"expression": "location.href !== 'about:blank' && document.readyState === 'complete' ? document.body.innerText : ''"}),
                )
                .await?;
            match read["result"]["value"].as_str() {
                Some(text) if !text.is_empty() => return Ok(text.to_string()),
                _ => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
        bail!("{url} never loaded")
    }

    /// The hosts it was refused since the last call, with why.
    pub fn refusals(&self) -> Vec<(String, &'static str)> {
        self.proxy
            .refusals()
            .into_iter()
            .map(|r| (format!("{}:{}", r.host, r.port), r.reason.describe()))
            .collect()
    }

    /// Close the browser and wait for its profile to be written out. An
    /// error is a session that was killed instead, whose last moments may
    /// not be on the disk.
    pub async fn end(mut self) -> Result<()> {
        let _ =
            tokio::time::timeout(END_LIMIT, self.cdp.call(None, "Browser.close", json!({}))).await;
        let mut wall = self.wall.take().context("the browser had already ended")?;
        match tokio::time::timeout(END_LIMIT * 2, &mut wall).await {
            Ok(Ok(true)) => Ok(()),
            Ok(_) => bail!("the site's browser did not close by itself and was killed"),
            Err(_) => {
                self.stop.cancel();
                bail!("the site's browser did not close and was killed")
            }
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        // Asked and not aborted: the task kills the wall, waits for it, and
        // only then lets the profile go. If the process is ending instead,
        // the wall ends with it.
        self.stop.cancel();
    }
}

/// A site with an empty list is a mistake, and not a site that reaches
/// nothing. Asked before a wall is started, so that none has to be ended,
/// and again by [`Browser::start`].
fn some_hosts(hosts: &[HostPattern]) -> Result<()> {
    if hosts.is_empty() {
        bail!("the site lists no hosts, so its browser could reach nothing");
    }
    Ok(())
}

/// Read up to and including [`READY`], a byte at a time, so that nothing
/// after it is taken.
async fn ready(from: &mut (impl AsyncRead + Unpin)) -> Result<()> {
    let mut seen = Vec::new();
    while !seen.ends_with(READY) {
        if seen.len() >= MAX_BEFORE_READY {
            bail!("the wall said something else where it says it is ready");
        }
        let byte = from
            .read_u8()
            .await
            .context("the wall ended as it started")?;
        seen.push(byte);
    }
    Ok(())
}

/// `vm_tests` is compiled only with `macos-vm-tests`, so a run that asked
/// for every backend and forgot the feature would build none of it and pass.
/// This is built exactly then, and fails by name.
#[cfg(all(test, target_os = "macos", not(feature = "macos-vm-tests")))]
#[test]
fn requiring_every_backend_on_a_mac_requires_the_sites_vm_tests() {
    // Only a Mac that has the disks can run them.
    let built = std::env::var_os("MECHA_VAULT_DISKS").map(std::path::PathBuf::from);
    if !built.is_some_and(|at| at.join("blank.ext4").is_file()) {
        return;
    }
    assert!(
        std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none(),
        "a site's VM tests were left out: run with --features macos-vm-tests"
    );
}

/// The program in the VM is another build, which nothing here compiles, so
/// the word both sides wait on is held together by this.
#[cfg(test)]
#[test]
fn the_vms_first_program_says_the_ready_this_side_waits_for() {
    let said = format!(
        "const READY: &[u8] = b{:?};",
        std::str::from_utf8(READY).unwrap()
    );
    assert!(include_str!("../../disk/init.rs").contains(&said), "{said}");
}

/// A site's name on this machine: what its profile is filed under. Closed
/// to letters, digits and dashes, because it becomes a file's name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SiteId(String);

impl SiteId {
    pub fn parse(s: &str) -> Result<SiteId> {
        let ok = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        if s.is_empty() || s.len() > 64 || s.starts_with('-') || !s.bytes().all(ok) {
            bail!("a site's id is 1 to 64 lower-case letters, digits and dashes, and does not start with a dash");
        }
        Ok(SiteId(s.to_string()))
    }

    #[cfg(target_os = "macos")]
    fn file(&self, dir: &std::path::Path, extension: &str) -> std::path::PathBuf {
        dir.join(format!("{}.{extension}", self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alive(pid: u32) -> bool {
        // SAFETY: signal 0 only asks.
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }

    /// A wall that is a shell, and the id of it.
    fn shell(does: &str, at: &std::path::Path) -> (Wall, u32) {
        let child = tokio::process::Command::new("/bin/sh")
            .args(["-c", does])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        let wall = Wall {
            child,
            browser: "/nonexistent".into(),
            dictionaries: None,
            no_sandbox: false,
            only: Lock::take(at).unwrap().unwrap(),
        };
        (wall, pid)
    }

    /// Two VMs on one site's disk would destroy it, and a start that failed
    /// is the one most likely to be tried again at once.
    #[tokio::test]
    async fn a_start_that_fails_or_is_given_up_lets_the_lock_go_after_the_wall_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("lock");
        let says_other = "head -c 5000 /dev/zero; exec sleep 60";
        let (wall, pid) = shell(says_other, &at);
        assert!(Browser::start_with(wall, Policy::only(|_| false))
            .await
            .is_err());
        assert!(!alive(pid), "the start failed and its wall is running");
        assert!(Lock::take(&at).unwrap().is_some());

        let (wall, pid) = shell("exec sleep 60", &at);
        let start = Browser::start_with(wall, Policy::only(|_| false));
        assert!(tokio::time::timeout(Duration::from_millis(100), start)
            .await
            .is_err());
        let mut tries = 0;
        while Lock::take(&at).unwrap().is_none() {
            tries += 1;
            assert!(tries < 200, "the lock was never let go");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!alive(pid), "the lock was let go and the wall is running");
    }

    /// Whoever holds a wall already: it is refused, and the wall is ended.
    #[tokio::test]
    async fn no_browser_is_started_for_a_site_with_no_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let (wall, pid) = shell("exec sleep 60", &dir.path().join("lock"));
        let Err(e) = Browser::start(wall, Vec::new()).await else {
            panic!("it started");
        };
        assert!(e.to_string().contains("lists no hosts"), "{e:#}");
        for _ in 0..100 {
            if !alive(pid) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the wall was left running");
    }

    /// A copy of the descriptor stands in for a child on its way to running
    /// its own program.
    #[test]
    fn a_lock_let_go_is_free_though_a_copy_of_it_is_still_open() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("lock");
        let held = Lock::take(&at).unwrap().unwrap();
        assert!(Lock::take(&at).unwrap().is_none());
        let _copy = held.0.try_clone().unwrap();
        drop(held);
        assert!(Lock::take(&at).unwrap().is_some());
    }

    #[test]
    fn a_sites_id_is_a_file_name_and_nothing_more() {
        for good in ["a", "bank-1", &"x".repeat(64)] {
            assert!(SiteId::parse(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "-a",
            "a/b",
            "..",
            "a.b",
            "A",
            "a b",
            "a\0",
            &"x".repeat(65),
        ] {
            assert!(SiteId::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn nothing_after_ready_is_taken_with_it() {
        let mut from: &[u8] = b"boot noise\r\nMECHA-SITE-READY\nrest";
        ready(&mut from).await.unwrap();
        assert_eq!(from, b"rest");
        // A wall that ends, or that never stops talking, is an error.
        assert!(ready(&mut &b"MECHA-SITE-REA"[..]).await.is_err());
        assert!(ready(&mut &vec![b'x'; 9000][..]).await.is_err());
    }
}

/// The disks' recipe and the open browser's image are built from the same
/// pins, so moving one moves the other or this fails.
#[cfg(test)]
#[test]
fn the_disks_and_the_open_browsers_image_have_the_same_pins() {
    let pins = |recipe: &str| {
        let mut pins: Vec<String> = recipe
            .split_whitespace()
            .filter(|w| w.contains("sha256:") || w.starts_with("https://"))
            .map(String::from)
            .collect();
        pins.sort();
        pins.dedup();
        pins
    };
    let theirs = pins(include_str!(
        "../../../mecha-core/src/browser/image/Containerfile"
    ));
    assert_eq!(theirs.len(), 6, "{theirs:?}");
    assert_eq!(pins(include_str!("../../disk/Containerfile")), theirs);
}
