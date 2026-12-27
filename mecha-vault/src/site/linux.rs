//! The wall on Linux: a unit of its own, apart from the vault's
//! (docs/SITE-SESSIONS-DESIGN.md §3.3). The vault's unit refuses what
//! Chrome needs, and it holds the key, so it is not the one loosened.
//!
//! systemd starts one instance per connection to a socket only the vault's
//! user can open, and the connection is that instance's standard input and
//! output. This file is both ends: [`open`] is the vault's, and [`inside`]
//! is the instance's, run by `mecha-vault-site`.

use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use landlock::{
    Access, AccessFs, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus,
    ABI,
};

use super::inside::{self, INSIDE_ENV, PROFILE};
use super::screen;
use super::view::Reach;
use super::{Browser, Lock, Process, SiteId, Wall, ENDED_WELL, READY};

/// Where systemd listens. The installer's unit names the same path.
pub const SOCKET: &str = "/run/mecha-vault-site/site.sock";
/// Where systemd listens for a sign-in window: the same service under the
/// window's own policy, which a unit binds and an instance cannot choose.
pub const WINDOW_SOCKET: &str = "/run/mecha-vault-site/window.sock";
/// In the unit's own `/tmp`, beside [`PROFILE`].
const HOME: &str = "/tmp/home";
/// The vault's instructions are Chrome's flags and a few small fields.
const MAX_TOLD: usize = 64 * 1024;
/// For a browser somewhere of its own: `Environment=` in a drop-in of the
/// unit (`systemctl edit mecha-vault-site@.service`), which an install keeps.
/// It must still be a build that reads one of the policy folders the unit
/// binds.
const BROWSER_ENV: &str = "MECHA_SITE_BROWSER";
const BROWSERS: &[&str] = &[
    "/usr/bin/google-chrome-stable",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
];
/// What an instance may read: the system, and nothing of any site's.
const READS: &[&str] = &[
    "/usr",
    "/etc",
    "/opt",
    "/lib",
    "/lib64",
    "/bin",
    "/sbin",
    "/sys",
    "/var/cache/fontconfig",
];
/// And write: the unit's own `/tmp`, `/dev` and `/proc`.
const WRITES: &[&str] = &["/tmp", "/dev", "/proc"];

/// Start `site`'s browser, letting it reach `hosts` and no other.
pub async fn open(socket: &Path, site: &SiteId, reach: Reach) -> Result<Browser> {
    super::some_hosts(&reach)?;
    let stream = tokio::net::UnixStream::connect(socket)
        .await
        .with_context(|| {
            format!(
                "reaching the site browser's service at {}",
                socket.display()
            )
        })?;
    Browser::start(wall(stream, site), reach).await
}

/// Open `site` in a window for the owner to sign in to.
pub async fn open_window(
    site: &crate::enrolled::Site,
    size: super::window::Size,
) -> Result<super::window::Window> {
    let id = SiteId::parse(&site.name)?;
    let stream = tokio::net::UnixStream::connect(WINDOW_SOCKET)
        .await
        .context(
        "the service for sign-in windows is not installed; run the vault's installer with --site",
    )?;
    super::window::Window::open(wall(stream, &id), site, size).await
}

pub(super) fn wall(stream: tokio::net::UnixStream, site: &SiteId) -> Wall {
    Wall {
        process: Process::Service(stream),
        site: Some(site.clone()),
        // The instance finds its own, which the vault's unit need not see.
        browser: String::new(),
        dictionaries: None,
        no_sandbox: false,
    }
}

/// Told in place of what to run: the site is to be forgotten.
const FORGET: &str = "forget";
const FORGOTTEN: &[u8] = b"MECHA-SITE-FORGOTTEN\n";
const BUSY: &[u8] = b"MECHA-SITE-BUSY\n";
/// The unit that listens at [`SOCKET`], as the installer places it.
const UNIT: &str = "/etc/systemd/system/mecha-vault-site.socket";
/// How long the service has to delete a profile.
const FORGETS: std::time::Duration = std::time::Duration::from_secs(15);

/// Has the service delete what `site`'s browser kept, its sign-in with it.
/// Only its own word for it counts: a service of before this knows no such
/// request, and ends saying nothing. Where the service was never installed
/// no browser ran, and there is nothing to delete.
pub async fn forget(site: &SiteId) -> Result<()> {
    forget_at(Path::new(SOCKET), Path::new(UNIT), site).await
}

async fn forget_at(socket: &Path, unit: &Path, site: &SiteId) -> Result<()> {
    let missing = |at: &Path| matches!(at.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    if missing(socket) && missing(unit) {
        return Ok(());
    }
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let asked = async {
        let mut stream = tokio::net::UnixStream::connect(socket)
            .await
            .context("reaching the site browser's service")?;
        super::ready(&mut stream).await?;
        for said in [site.0.as_str(), FORGET] {
            stream.write_all(&(said.len() as u32).to_be_bytes()).await?;
            stream.write_all(said.as_bytes()).await?;
        }
        let mut answer = Vec::new();
        stream.take(64).read_to_end(&mut answer).await?;
        if answer == BUSY {
            bail!(super::Busy);
        }
        if answer != FORGOTTEN {
            bail!("the site browser's service did not delete the site's profile; its log says why");
        }
        Ok(())
    };
    tokio::time::timeout(FORGETS, asked)
        .await
        .context("the site browser's service did not answer")?
}

/// Deletes the site's profile. Refused while a session has it. The lock's
/// file stays, empty: one that was deleted could be held by two at once.
fn forget_here(state: &Path, site: &SiteId) -> Result<()> {
    let only = Lock::take(&site.file(state, "lock")).context("the site's lock")?;
    let _only = only.ok_or(super::Busy)?;
    match std::fs::remove_dir_all(site.file(state, "profile")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).context("deleting the site's profile")
        }
        _ => Ok(()),
    }
}

/// The whole of an instance's life, from its first word to the browser's
/// exit code. Called before there is a second thread: what is shut here is
/// shut for this thread and what it starts.
pub fn inside() -> Result<i32> {
    let state = PathBuf::from(
        std::env::var_os("STATE_DIRECTORY").context("this runs only as its systemd unit")?,
    );
    let mut out = std::io::stdout().lock();
    out.write_all(READY)?;
    out.flush()?;
    drop(out);
    let site = SiteId::parse(&frame()?)?;
    let told = frame()?;
    if told == FORGET {
        let says = match forget_here(&state, &site) {
            Ok(()) => FORGOTTEN,
            Err(e) if e.is::<super::Busy>() => BUSY,
            Err(e) => return Err(e),
        };
        std::io::stdout().write_all(says)?;
        std::io::stdout().flush()?;
        return Ok(0);
    }
    let mut told: serde_json::Value = serde_json::from_str(&told).context("the instructions")?;
    told["browser"] = browser()?.into();

    // Held by this process and, since its descriptor is handed on, by the
    // browser: whichever ends last lets the profile go.
    let only = Lock::take(&site.file(&state, "lock"))
        .context("the site's lock")?
        .context("this site already has a session")?;
    only.hand_on()?;
    let profile = profile(&state, &site)?;
    std::os::unix::fs::symlink(&profile, PROFILE).context("placing the site's profile")?;
    shut_out_of_everything_but(&profile)?;
    home_at(Path::new(HOME))?;

    std::env::set_var(INSIDE_ENV, serde_json::to_string(&told)?);
    let runtime = tokio::runtime::Runtime::new()?;
    let ended = match screen::told()? {
        Some(window) => runtime.block_on(screen::run_window(window)),
        None => runtime.block_on(inside::run_inside()),
    };
    // Never let go in words: the browser may still be writing.
    std::mem::forget(only);
    if matches!(ended, Ok(0)) {
        // Nothing else writes here any more: the relay is gone.
        drop(runtime);
        let mut out =
            std::fs::File::from(std::os::fd::AsFd::as_fd(&std::io::stdout()).try_clone_to_owned()?);
        let _ = blocking(&out);
        let _ = out.write_all(ENDED_WELL);
    }
    ended
}

/// The relay left the connection not waiting, for a loop that has ended.
fn blocking(fd: &impl std::os::fd::AsRawFd) -> std::io::Result<()> {
    // SAFETY: the descriptor is open for both calls.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK) < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// One length and that many bytes, from the vault, with nothing after them
/// taken.
fn frame() -> Result<String> {
    // Unbuffered, since what follows is the relay's to read.
    let mut from =
        std::fs::File::from(std::os::fd::AsFd::as_fd(&std::io::stdin()).try_clone_to_owned()?);
    let mut len = [0; 4];
    from.read_exact(&mut len)
        .context("the vault said nothing")?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_TOLD {
        bail!("the instructions are {len} bytes");
    }
    let mut told = vec![0; len];
    from.read_exact(&mut told)?;
    String::from_utf8(told).context("the instructions")
}

fn browser() -> Result<String> {
    if let Ok(named) = std::env::var(BROWSER_ENV) {
        if !Path::new(&named).is_file() {
            bail!("there is no browser at {named}");
        }
        // Said here, where it can be: past Landlock it only fails to start.
        let real = Path::new(&named).canonicalize()?;
        if !READS.iter().any(|at| real.starts_with(at)) {
            bail!("{named} is outside what a site's browser may read ({READS:?})");
        }
        return Ok(named);
    }
    BROWSERS
        .iter()
        .find(|at| Path::new(at).is_file())
        .map(|at| at.to_string())
        .context("there is no Chrome on this machine")
}

/// Gives the browser a home of its own. This user has none, and Google's
/// Chrome does not start without one: its crash reporter has nowhere to
/// write. What it writes can hold a page, so it is not kept beside the
/// profile: it goes with the unit's own `/tmp`.
fn home_at(home: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(home)
        .context("making the browser's home")?;
    std::env::set_var("HOME", home);
    for elsewhere in ["XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"] {
        std::env::remove_var(elsewhere);
    }
    Ok(())
}

/// The site's folder, made if there is none, and in either case this
/// user's alone.
fn profile(state: &Path, site: &SiteId) -> Result<PathBuf> {
    let at = site.file(state, "profile");
    match std::fs::DirBuilder::new().mode(0o700).create(&at) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            return Err(e).context("making the site's profile")
        }
        _ => {}
    }
    let meta = at.symlink_metadata()?;
    // SAFETY: always succeeds.
    let me = unsafe { libc::geteuid() };
    if !meta.is_dir() || meta.uid() != me || meta.mode() & 0o077 != 0 {
        bail!("the site's profile is not a folder that only this service can read");
    }
    Ok(at)
}

/// Every site's profile is this same user's, so the user is not what keeps
/// one site from another. Landlock is, for this process and all it starts,
/// and it cannot be undone. A kernel that has none of it refuses.
fn shut_out_of_everything_but(profile: &Path) -> Result<()> {
    let abi = ABI::V5;
    let mut rules = Ruleset::default()
        .handle_access(AccessFs::from_all(abi))?
        .create()?;
    let read = READS
        .iter()
        .map(|at| (Path::new(at), AccessFs::from_read(abi)));
    let write = WRITES
        .iter()
        .map(Path::new)
        .chain([profile])
        .map(|at| (at, AccessFs::from_all(abi)));
    for (at, access) in read.chain(write) {
        // Not every system has every one of them, and a path left out is
        // one that stays shut.
        if let Ok(fd) = PathFd::new(at) {
            rules = rules.add_rule(PathBeneath::new(fd, access))?;
        }
    }
    let shut = rules.restrict_self()?;
    if shut.ruleset == RulesetStatus::NotEnforced {
        bail!("this kernel cannot keep one site's browser from another's profile (no Landlock)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In a thread of its own, which is as far as it reaches. The folders
    /// are in the source tree because `/tmp` is one an instance may write:
    /// there, both sites' would stay open and this would prove nothing.
    #[test]
    fn one_sites_instance_reads_its_own_profile_and_no_other() {
        // A kernel, or a container's filter, without Landlock.
        // SAFETY: asks for the version and changes nothing.
        let version = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<u8>(),
                0usize,
                1u32,
            )
        };
        if version < 1 {
            assert!(
                std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none(),
                "this kernel has no Landlock"
            );
            return;
        }
        let state = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let at = |id: &str| profile(state.path(), &SiteId::parse(id).unwrap()).unwrap();
        let (one, two) = (at("one"), at("two"));
        for dir in [&one, &two] {
            std::fs::write(dir.join("Cookies"), b"signed in").unwrap();
        }
        // The control: the same user reads both.
        assert!(std::fs::read(two.join("Cookies")).is_ok());
        std::thread::spawn(move || {
            shut_out_of_everything_but(&one).unwrap();
            assert!(std::fs::read(one.join("Cookies")).is_ok());
            std::fs::write(one.join("new"), b"").unwrap();
            let e = std::fs::read(two.join("Cookies")).unwrap_err();
            assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
            assert!(std::fs::write(two.join("new"), b"").is_err());
            // And so for what it starts.
            let out = std::process::Command::new("/bin/cat")
                .arg(two.join("Cookies"))
                .output()
                .unwrap();
            assert!(!out.status.success() && out.stdout.is_empty());
        })
        .join()
        .unwrap();
    }

    #[test]
    fn a_forgotten_site_keeps_nothing_and_the_others_keep_theirs() {
        let state = tempfile::tempdir().unwrap();
        let id = |s: &str| SiteId::parse(s).unwrap();
        let (one, two) = (id("one"), id("two"));
        for site in [&one, &two] {
            let at = profile(state.path(), site).unwrap();
            std::fs::create_dir(at.join("Default")).unwrap();
            std::fs::write(at.join("Default/Cookies"), b"signed in").unwrap();
        }
        let there = |s: &SiteId| s.file(state.path(), "profile").exists();
        let held = Lock::take(&one.file(state.path(), "lock")).unwrap();
        let e = forget_here(state.path(), &one).unwrap_err();
        assert!(e.is::<crate::site::Busy>(), "{e:#}");
        assert!(there(&one));
        drop(held);
        forget_here(state.path(), &one).unwrap();
        assert!(!there(&one) && there(&two));
        forget_here(state.path(), &one).unwrap();
    }

    /// Anything but the service's own word is a profile that may be there.
    #[tokio::test]
    async fn a_site_is_forgotten_only_when_the_service_says_so() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let none = Path::new("/nonexistent/unit");
        for (says, done, busy) in [
            (FORGOTTEN, true, false),
            (&b""[..], false, false),
            (ENDED_WELL, false, false),
            (BUSY, false, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let at = dir.path().join("s");
            let listener = tokio::net::UnixListener::bind(&at).unwrap();
            let service = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                stream.write_all(READY).await.unwrap();
                let mut told = [0; 4 + 3 + 4 + 6];
                stream.read_exact(&mut told).await.unwrap();
                stream.write_all(says).await.unwrap();
                told
            });
            let site = SiteId::parse("one").unwrap();
            let went = forget_at(&at, none, &site).await;
            assert_eq!(went.is_ok(), done, "{says:?}");
            assert_eq!(went.is_err_and(|e| e.is::<crate::site::Busy>()), busy);
            assert_eq!(&service.await.unwrap(), b"\0\0\0\x03one\0\0\0\x06forget");
        }
        // Never installed, and installed but not listening, are not the same.
        let dir = tempfile::tempdir().unwrap();
        let (socket, unit) = (dir.path().join("none"), dir.path().join("unit"));
        let site = SiteId::parse("one").unwrap();
        forget_at(&socket, &unit, &site).await.unwrap();
        std::fs::write(&unit, b"").unwrap();
        assert!(forget_at(&socket, &unit, &site).await.is_err());
    }

    #[test]
    fn a_profile_others_can_read_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let state = tempfile::tempdir().unwrap();
        let site = SiteId::parse("one").unwrap();
        let at = profile(state.path(), &site).unwrap();
        assert_eq!(profile(state.path(), &site).unwrap(), at);
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(profile(state.path(), &site).is_err());
    }
}
