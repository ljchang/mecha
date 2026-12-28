//! A signed-in site's browser: one browser, for one site, that reaches the
//! site's hosts and nothing else (docs/SITE-SESSIONS-DESIGN.md).
//!
//! What starts it is the wall, and there is one per system (`mac`, `linux`). What
//! drives it is the same on both, and is mecha-core's own source, compiled
//! here from the same files. **It is not linked**: the vault names no crate
//! of the agent's (`tests/no_edge.rs`), and compiling the files keeps the
//! proxy's one waiver, which lets a test serve pages on loopback, inside
//! `cfg(test)`, where a shared crate would have to export it.

#[path = "../../../mecha-core/src/browser/act.rs"]
mod act;
#[path = "../../../mecha-core/src/browser/cdp.rs"]
#[allow(dead_code)]
mod cdp;
#[path = "../../../mecha-core/src/browser/flags.rs"]
mod flags;
#[path = "../../../mecha-core/src/browser/inside.rs"]
#[allow(dead_code, unused_imports)]
mod inside;
#[path = "../../../mecha-core/src/browser/page.rs"]
#[allow(dead_code)]
mod page;
#[path = "../../../mecha-core/src/browser/proxy.rs"]
#[allow(dead_code)]
mod proxy;
#[path = "../../../mecha-core/src/browser/relay.rs"]
#[allow(dead_code)]
mod relay;
#[allow(dead_code)]
mod screen;

mod drive;
pub mod find;
#[cfg(target_os = "macos")]
pub mod keep;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod reads;
#[cfg(test)]
mod reads_tests;
pub mod request;
pub mod signin;
#[cfg(target_os = "macos")]
pub mod updates;
pub mod view;
#[cfg(all(
    test,
    any(
        all(target_os = "macos", feature = "macos-vm-tests"),
        all(target_os = "linux", feature = "linux-site-tests")
    )
))]
mod wall_tests;
pub mod window;

use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use cdp::Cdp;
pub use drive::Step;
use inside::{Inside, PROFILE, RELAY_PORT};
use proxy::{Policy, Proxy};
use relay::Driver;
use view::Reach;

/// What the far side says once it can hear. **Nothing is sent before it.**
/// Bytes written to a VM's console before the guest has opened it are lost
/// (docs/SITE-SESSIONS-DESIGN.md §3.1), so the inside speaks first.
pub const READY: &[u8] = b"MECHA-SITE-READY\n";
/// `disk/init.rs`'s, said when an unpacked browser has been written out.
pub const UNPACKED: &[u8] = b"MECHA-SITE-UNPACKED\n";
/// The most read while waiting for [`READY`].
const MAX_BEFORE_READY: usize = 4096;
/// How sharp a page is drawn, for the owner to read on any screen.
pub const DOTS: u32 = 2;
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

/// Another session has the site, which passes: the one refusal of its
/// profile that is worth trying again.
#[derive(Debug)]
pub struct Busy;

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("this site already has a session")
    }
}

impl std::error::Error for Busy {}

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

impl Lock {
    /// Let what this process starts hold it too: it is then free only when
    /// the last of them has ended.
    #[cfg(target_os = "linux")]
    fn hand_on(&self) -> std::io::Result<()> {
        // SAFETY: the descriptor is open for both calls.
        unsafe {
            let flags = libc::fcntl(self.0.as_raw_fd(), libc::F_GETFD);
            if flags < 0
                || libc::fcntl(self.0.as_raw_fd(), libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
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

/// What a wall is to the vault, and the one way in and out of it.
pub enum Process {
    /// The vault's own child, by its standard input and output.
    Child {
        child: tokio::process::Child,
        /// What keeps this the only session on the site's profile. Let go
        /// only once the child has been waited for.
        only: Lock,
    },
    /// A service systemd started for this connection. It holds the site's
    /// lock itself, and ends when the connection does.
    Service(tokio::net::UnixStream),
}

/// The last a service says, once its browser has ended by itself and written
/// its profile out: a socket has no exit status to say it with. To the relay
/// it is an empty control frame, which ends it.
#[allow(dead_code)]
pub const ENDED_WELL: &[u8; 9] = b"\0\0\0\0\x03\0\0\0\0";

/// What came last out of a service, and whether all of it was read.
#[derive(Default)]
struct Last {
    bytes: std::collections::VecDeque<u8>,
    whole: bool,
}

/// A service's output, remembering its end.
struct Heard<R>(R, Arc<Mutex<Last>>);

impl<R: AsyncRead + Unpin> AsyncRead for Heard<R> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let (before, room) = (buf.filled().len(), buf.remaining());
        std::task::ready!(std::pin::Pin::new(&mut self.0).poll_read(cx, buf))?;
        let new = &buf.filled()[before..];
        let mut last = self.1.lock().unwrap_or_else(|e| e.into_inner());
        last.whole = new.is_empty() && room > 0;
        let from = new.len().saturating_sub(ENDED_WELL.len());
        last.bytes.extend(&new[from..]);
        let over = last.bytes.len().saturating_sub(ENDED_WELL.len());
        last.bytes.drain(..over);
        std::task::Poll::Ready(Ok(()))
    }
}

type FromWall = Box<dyn AsyncRead + Unpin + Send>;
type ToWall = Box<dyn AsyncWrite + Unpin + Send>;

/// What is left of a [`Process`] once its ends are taken: how it is waited
/// for, and how it is ended.
enum Held {
    Child(tokio::process::Child, #[allow(dead_code)] Lock),
    Service(std::os::unix::net::UnixStream, Arc<Mutex<Last>>),
}

impl Process {
    /// Its two ends, what it says on the side, and the rest.
    fn take(self) -> Result<(FromWall, ToWall, Option<tokio::process::ChildStderr>, Held)> {
        match self {
            Process::Child { mut child, only } => {
                let from = child.stdout.take().context("the wall has no output")?;
                let to = child.stdin.take().context("the wall has no input")?;
                let said = child.stderr.take();
                Ok((Box::new(from), Box::new(to), said, Held::Child(child, only)))
            }
            Process::Service(stream) => {
                let held = stream.as_fd().try_clone_to_owned()?.into();
                let (from, to) = stream.into_split();
                let last = Arc::default();
                let from = Heard(from, Arc::clone(&last));
                let held = Held::Service(held, last);
                Ok((Box::new(from), Box::new(to), None, held))
            }
        }
    }
}

impl Held {
    /// Until it has ended by itself, and whether it ended well.
    async fn ended(&mut self) -> bool {
        match self {
            Held::Child(child, _) => child.wait().await.is_ok_and(|status| status.success()),
            // Asked for a hang-up and nothing else, so that what is still
            // to be read is left for whoever reads it.
            Held::Service(stream, last) => loop {
                let mut asked = libc::pollfd {
                    fd: stream.as_raw_fd(),
                    events: 0,
                    revents: 0,
                };
                // SAFETY: one descriptor, open for the call, and no wait.
                if unsafe { libc::poll(&mut asked, 1, 0) } > 0 {
                    // Hung up. Its last words may still be being read.
                    for _ in 0..20 {
                        let (well, whole) = {
                            let last = last.lock().unwrap_or_else(|e| e.into_inner());
                            (last.bytes.iter().eq(ENDED_WELL), last.whole)
                        };
                        if well || whole {
                            return well;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    return false;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            },
        }
    }

    async fn kill(&mut self) {
        match self {
            // Killed and waited for.
            Held::Child(child, _) => {
                let _ = child.kill().await;
            }
            Held::Service(stream, _) => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
    }
}

/// A started wall.
pub struct Wall {
    pub process: Process,
    /// Whose it is, for a wall that is told only once it has started.
    pub site: Option<SiteId>,
    /// The browser, as the wall sees it.
    pub browser: String,
    pub dictionaries: Option<String>,
    /// Chrome's own sandbox is dropped only by a wall that cannot hold it.
    pub no_sandbox: bool,
}

/// What a wall is told of the browser to run: [`Inside`], as JSON.
type Telling = Result<Vec<u8>>;

/// A wall that is up and has answered, whatever runs in it.
struct Begun<T> {
    talk: T,
    proxy: Arc<Proxy>,
    stop: CancellationToken,
    wall: tokio::task::JoinHandle<bool>,
}

/// A site's browser, running. Dropping it kills the wall.
pub struct Browser {
    cdp: Arc<Cdp>,
    proxy: Arc<Proxy>,
    stop: CancellationToken,
    wall: Option<tokio::task::JoinHandle<bool>>,
}

impl Browser {
    /// Drive the browser behind `wall`, letting it reach what `reach` says
    /// and no other. An empty list is refused here, which no caller can go round,
    /// and by whoever opens a site before there is a wall ([`some_hosts`]).
    pub async fn start(wall: Wall, reach: Reach) -> Result<Browser> {
        some_hosts(&reach)?;
        Self::start_with(wall, reach.policy()).await
    }

    async fn start_with(wall: Wall, policy: Policy) -> Result<Browser> {
        let tell = |browser, dictionaries, no_sandbox| {
            Ok(serde_json::to_vec(&Inside {
                browser,
                args: [
                    format!("--force-device-scale-factor={DOTS}"),
                    // Cookies that end with the browser are kept for the next
                    // visit. With no window at the start, the old tabs are not
                    // opened again with them (a test holds both).
                    "--restore-last-session".to_string(),
                    "--no-startup-window".to_string(),
                ]
                .into_iter()
                .chain(flags::browser_args(RELAY_PORT, PROFILE, no_sandbox))
                .collect(),
                probe: !no_sandbox,
                dictionaries,
            })?)
        };
        let begun = begin(wall, tell, policy, |wire| async move {
            let (from, to) = tokio::io::split(wire);
            let cdp = Arc::new(Cdp::over(from, to));
            // Asked, not assumed: a browser that did not start says nothing.
            cdp.call(None, "Browser.getVersion", json!({}))
                .await
                .context("the site's browser did not answer")?;
            Ok(cdp)
        })
        .await?;
        Ok(Browser {
            cdp: begun.talk,
            proxy: begun.proxy,
            stop: begun.stop,
            wall: Some(begun.wall),
        })
    }

    /// What drives a site comes later (design §4); until then only the
    /// checks and tests call it.
    #[allow(dead_code)]
    async fn call(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value> {
        self.cdp.call(session, method, params).await
    }

    /// Go to `url` in a tab of its own and give back the page's text.
    #[cfg(any(target_os = "macos", all(test, feature = "linux-site-tests")))]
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

    /// The hosts refused since the last call for not being on the site's list.
    /// It empties what [`Browser::refusals`] reads, so a view has this one
    /// reader.
    fn unlisted(&self) -> impl Iterator<Item = String> {
        let refused = self.proxy.refusals().into_iter();
        refused
            .filter(|r| r.reason == proxy::Reason::NotAllowed)
            .map(|r| r.host)
    }

    /// Close the browser and wait for its profile to be written out. An
    /// error is a session that was killed instead, whose last moments may
    /// not be on the disk.
    pub async fn end(mut self) -> Result<()> {
        let _ =
            tokio::time::timeout(END_LIMIT, self.cdp.call(None, "Browser.close", json!({}))).await;
        let wall = self.wall.take().context("the browser had already ended")?;
        written_out(wall, &self.stop).await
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

/// Starts `wall` and has `greet` hear from what runs in it, which is all
/// within the start's limit. What is told is asked of `tell`, by the browser's
/// place, its dictionaries, and whether its sandbox is dropped.
async fn begin<T, G: std::future::Future<Output = Result<T>>>(
    wall: Wall,
    tell: impl FnOnce(String, Option<String>, bool) -> Telling,
    policy: Policy,
    greet: impl FnOnce(relay::Stream) -> G,
) -> Result<Begun<T>> {
    let Wall {
        process,
        site,
        browser,
        dictionaries,
        no_sandbox,
    } = wall;
    let (from, to, stderr, mut held) = process.take()?;
    // The last of what it says is what explains a start that failed.
    let said: Arc<Mutex<Vec<u8>>> = Arc::default();
    tokio::spawn({
        let said = said.clone();
        async move {
            let Some(mut stderr) = stderr else { return };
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
                well = held.ended() => Some(well),
            };
            if ended.is_none() {
                held.kill().await;
            }
            stop.cancel();
            drop(held);
            ended.unwrap_or(false)
        }
    });
    let told = tell(browser, dictionaries, no_sandbox)?;
    let connected = tokio::time::timeout(
        START_LIMIT,
        connect(from, to, site, told, policy, stop.clone(), greet),
    )
    .await
    .unwrap_or_else(|_| {
        Err(anyhow::anyhow!(
            "the site's browser did not start within {} s",
            START_LIMIT.as_secs()
        ))
    });
    match connected {
        Ok((talk, proxy)) => Ok(Begun {
            talk,
            proxy,
            stop: unless_started.disarm(),
            wall,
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

async fn connect<T, G: std::future::Future<Output = Result<T>>>(
    mut from: impl AsyncRead + Unpin + Send + 'static,
    mut to: impl AsyncWrite + Unpin + Send + 'static,
    site: Option<SiteId>,
    told: Vec<u8>,
    policy: Policy,
    stop: CancellationToken,
    greet: impl FnOnce(relay::Stream) -> G,
) -> Result<(T, Arc<Proxy>)> {
    ready(&mut from).await?;
    for said in site.map(|s| s.0.into_bytes()).into_iter().chain([told]) {
        to.write_all(&(said.len() as u32).to_be_bytes()).await?;
        to.write_all(&said).await?;
    }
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
    Ok((greet(wire).await?, proxy))
}

/// Waits for a wall whose browser was asked to close.
async fn written_out(
    mut wall: tokio::task::JoinHandle<bool>,
    stop: &CancellationToken,
) -> Result<()> {
    match tokio::time::timeout(END_LIMIT * 2, &mut wall).await {
        Ok(Ok(true)) => Ok(()),
        Ok(_) => bail!("the site's browser did not close by itself and was killed"),
        Err(_) => {
            stop.cancel();
            bail!("the site's browser did not close and was killed")
        }
    }
}

/// A site with an empty list is a mistake, and not a site that reaches
/// nothing. Asked before a wall is started, so that none has to be ended,
/// and again by [`Browser::start`].
fn some_hosts(reach: &Reach) -> Result<()> {
    if matches!(reach, Reach::Only(hosts) if hosts.is_empty()) {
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

/// `wall_tests` is compiled on a Mac only with `macos-vm-tests`, so a run that asked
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

/// The same on Linux, where the service being there says it can be run.
#[cfg(all(test, target_os = "linux", not(feature = "linux-site-tests")))]
#[test]
fn requiring_every_backend_on_linux_requires_the_sites_wall_tests() {
    if !std::path::Path::new(linux::SOCKET).exists() {
        return;
    }
    assert!(
        std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none(),
        "a site's wall tests were left out: run with --features linux-site-tests"
    );
}

/// The program in the VM is another build, which nothing here compiles, so
/// the words both sides wait on are held together by this. It is here and
/// not beside the Mac's updater so that it runs on every system.
#[cfg(test)]
#[test]
fn the_vms_first_program_says_the_words_this_side_waits_for() {
    for (name, word) in [("READY", READY), ("UNPACKED", UNPACKED)] {
        let word = std::str::from_utf8(word).unwrap();
        let said = format!("const {name}: &[u8] = b{word:?};");
        assert!(include_str!("../../disk/init.rs").contains(&said), "{said}");
    }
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
            process: Process::Child {
                child,
                only: Lock::take(at).unwrap().unwrap(),
            },
            site: None,
            browser: "/nonexistent".into(),
            dictionaries: None,
            no_sandbox: false,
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

    /// A service that hangs up is an error and not a wait, and one that says
    /// something else is hung up on.
    #[tokio::test]
    async fn a_service_ends_with_its_connection_from_either_end() {
        let wall = |stream| Wall {
            process: Process::Service(stream),
            site: Some(SiteId::parse("one").unwrap()),
            browser: String::new(),
            dictionaries: None,
            no_sandbox: false,
        };
        let limit = Duration::from_secs(5);
        let (ours, theirs) = tokio::net::UnixStream::pair().unwrap();
        drop(theirs);
        let start = Browser::start_with(wall(ours), Policy::only(|_| false));
        assert!(tokio::time::timeout(limit, start).await.unwrap().is_err());

        let (ours, mut theirs) = tokio::net::UnixStream::pair().unwrap();
        theirs.write_all(&[b'x'; MAX_BEFORE_READY]).await.unwrap();
        let start = Browser::start_with(wall(ours), Policy::only(|_| false));
        assert!(tokio::time::timeout(limit, start).await.unwrap().is_err());
        let mut rest = Vec::new();
        let read = tokio::time::timeout(limit, theirs.read_to_end(&mut rest)).await;
        assert!(read.is_ok(), "the connection is still open");
    }

    /// A socket says nothing of how its other end died, so only a service
    /// that said it ended well did, whatever it was in the middle of. On
    /// Linux only, where there is a service: a Mac's `poll` does not tell of
    /// this hang-up.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_service_that_was_killed_did_not_end_well() {
        for (says, well) in [
            (&b"half a fra"[..], false),
            (&b""[..], false),
            (&ENDED_WELL[..], true),
            (&[b"half a fra", &ENDED_WELL[..]].concat()[..], true),
            (&[&ENDED_WELL[..], b"more"].concat()[..], false),
        ] {
            let (ours, mut theirs) = tokio::net::UnixStream::pair().unwrap();
            let (mut from, _to, _, mut held) = Process::Service(ours).take().unwrap();
            theirs.write_all(says).await.unwrap();
            drop(theirs);
            let read = tokio::spawn(async move {
                let mut all = Vec::new();
                from.read_to_end(&mut all).await.unwrap();
                all
            });
            let ended = tokio::time::timeout(Duration::from_secs(5), held.ended());
            assert_eq!(ended.await.expect("it never ended"), well, "{says:?}");
            assert_eq!(read.await.unwrap(), says, "what was read is changed");
        }
    }

    /// Written by hand, since the relay's frames are its own: to the relay
    /// these bytes are one whole frame that it does not go on after.
    #[tokio::test]
    async fn the_relay_ends_at_a_services_last_word() {
        let (ours, mut theirs) = tokio::io::duplex(4096);
        let (from, to) = tokio::io::split(ours);
        let hello = [&[0u8; 8][..], b"\x0dMECHA-RELAY\0\x01"].concat();
        theirs.write_all(&hello).await.unwrap();
        theirs.write_all(ENDED_WELL).await.unwrap();
        let (driver, _cdp) = relay::Driver::outside(from, to, |_| {}).await.unwrap();
        // The other end stays open, so only the word can end it.
        let ended = tokio::time::timeout(Duration::from_secs(5), driver.run()).await;
        let e = ended.expect("the relay went on").unwrap_err();
        assert!(e.to_string().contains("control frame"), "{e}");
    }

    /// The site is named first, and the instructions follow.
    #[tokio::test]
    async fn a_service_is_told_whose_it_is_and_then_what_to_run() {
        let (ours, mut theirs) = tokio::net::UnixStream::pair().unwrap();
        let wall = Wall {
            process: Process::Service(ours),
            site: Some(SiteId::parse("bank-1").unwrap()),
            browser: String::new(),
            dictionaries: None,
            no_sandbox: false,
        };
        let start = tokio::spawn(Browser::start_with(wall, Policy::only(|_| false)));
        theirs.write_all(READY).await.unwrap();
        let mut said = Vec::new();
        for _ in 0..2 {
            let mut one = vec![0; theirs.read_u32().await.unwrap() as usize];
            theirs.read_exact(&mut one).await.unwrap();
            said.push(one);
        }
        assert_eq!(said[0], b"bank-1");
        let told: Inside = serde_json::from_slice(&said[1]).unwrap();
        assert!(told.probe, "the service checks its wall before Chrome runs");
        // The second is what makes the first safe: without it the last visit's
        // tabs come back before any rule is on them.
        for needed in ["--restore-last-session", "--no-startup-window"] {
            assert!(told.args.iter().any(|a| a == needed), "no {needed}");
        }
        drop(theirs);
        assert!(start.await.unwrap().is_err());
    }

    /// Whoever holds a wall already: it is refused, and the wall is ended.
    #[tokio::test]
    async fn no_browser_is_started_for_a_site_with_no_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let (wall, pid) = shell("exec sleep 60", &dir.path().join("lock"));
        let Err(e) = Browser::start(wall, Reach::Only(Vec::new())).await else {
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

/// The first program of a Mac's VM is a build of its own, and uses exactly the
/// versions the workspace's lock holds.
#[cfg(test)]
#[test]
fn the_first_programs_lock_is_the_workspaces() {
    let packages = |lock: &'static str| {
        let of = |package: &'static str, field: &str| {
            let line = package.lines().find_map(|l| l.strip_prefix(field));
            line.map(|l| l.trim_matches([' ', '=', '"']))
        };
        let all = lock.split("[[package]]").skip(1);
        all.map(|p| (of(p, "name"), of(p, "version"), of(p, "checksum")))
            .collect::<std::collections::BTreeSet<_>>()
    };
    let workspace = packages(include_str!("../../../Cargo.lock"));
    let first = packages(include_str!("../../disk/init.Cargo.lock"));
    for package in &first {
        let ours = package.0 == Some("mecha-browser-inside");
        assert!(ours || workspace.contains(package), "{package:?}");
    }
    for name in ["tokio", "x11rb", "jpeg-encoder", "libc"] {
        assert!(first.iter().any(|p| p.0 == Some(name)), "{name}");
    }
}
