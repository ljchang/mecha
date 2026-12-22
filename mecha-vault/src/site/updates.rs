//! The vault keeps its own browser current on a Mac (SS3,
//! docs/SITE-SESSIONS-DESIGN.md §3): it fetches Google's stable build of
//! Chrome for Testing itself, with nobody there and without root.
//!
//! No hash of mecha's is over those bytes, so what stands in for one is
//! where they come from and what they do. They come from two hosts named
//! here, over HTTPS, by the vetted hop every request of the vault's takes.
//! They are unpacked in a VM with no network and nothing of a site's. The
//! result then has to start, be the version it was fetched as, hold its own
//! sandbox, and ask for nothing. An older build than the one in use is
//! refused, and a build that fails leaves the one before in place.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;

use super::mac::Disks;
use super::proxy::Policy;
use super::{Browser, Lock, SiteId};
use crate::attach::{self, Limits, Net};

/// `disk/init.rs`'s, said when the unpacked disk has been written out.
const UNPACKED: &[u8] = b"MECHA-SITE-UNPACKED\n";
const LISTING_LIMITS: Limits = Limits {
    max_bytes: 1 << 20,
    hop: Duration::from_secs(60),
};
/// Four times today's build, on a slow line.
const BUILD_LIMITS: Limits = Limits {
    max_bytes: 800 << 20,
    hop: Duration::from_secs(60 * 60),
};
const UNPACK_LIMIT: Duration = Duration::from_secs(120);
/// How long a new build is left on a blank page to see what it asks for.
const WATCHED: Duration = Duration::from_secs(5);
/// A disk image is read in sectors, and a file is made up to one.
const SECTOR: u64 = 4096;

/// Chrome's four numbers, compared as numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 4]);

impl Version {
    pub fn parse(s: &str) -> Result<Version> {
        let parts: Vec<u32> = s
            .split('.')
            .map(|p| match p.bytes().all(|b| b.is_ascii_digit()) {
                true => p.parse().ok(),
                false => None,
            })
            .collect::<Option<_>>()
            .context("a version is four numbers")?;
        let parts = <[u32; 4]>::try_from(parts)
            .ok()
            .context("a version is four numbers")?;
        Ok(Version(parts))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [a, b, c, d] = self.0;
        write!(f, "{a}.{b}.{c}.{d}")
    }
}

/// Where builds come from. A test names its own.
pub struct Source {
    pub(super) net: Net,
    pub(super) listing: String,
    pub(super) builds: String,
}

impl Source {
    /// Google's own listing and its own store.
    pub fn google() -> Source {
        Source {
            net: Net::system(),
            listing: "https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions.json".into(),
            builds: "https://storage.googleapis.com/chrome-for-testing-public".into(),
        }
    }

    /// The version Google calls stable. The listing gives a version and
    /// nothing else that is used: the build's address is made here.
    async fn stable(&self) -> Result<Version> {
        let mut listing = Vec::new();
        attach::save(&self.net, &self.listing, &LISTING_LIMITS, &mut listing)
            .await
            .context("asking which browser is current")?;
        let listing: Value = serde_json::from_slice(&listing).context("the listing")?;
        let version = listing["channels"]["Stable"]["version"]
            .as_str()
            .context("the listing names no stable version")?;
        Version::parse(version)
    }

    async fn build(&self, version: Version, to: &mut File) -> Result<u64> {
        let url = format!(
            "{}/{version}/linux-arm64/chrome-linux-arm64.zip",
            self.builds
        );
        attach::save(&self.net, &url, &BUILD_LIMITS, to)
            .await
            .context("fetching the browser")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Updated {
    Already(Version),
    To(Version),
}

/// The browsers the vault has: the one placed at install, which is root's
/// file, and the ones it fetched since, in its own folder.
pub struct Browsers {
    /// `browser` is the disk placed at install.
    pub placed: Disks,
    pub placed_version: Version,
    /// The vault's own folder for what it fetches, `0700`.
    pub dir: PathBuf,
}

impl Browsers {
    fn disk(&self, version: Version) -> PathBuf {
        self.dir.join(format!("{version}.disk"))
    }

    /// The build in use. The one placed at install is the oldest there can
    /// be: a newer install wins over an older fetch. A record that cannot
    /// be read is an error, since going back to an old browser quietly is
    /// what a refused downgrade is there to stop.
    pub fn current(&self) -> Result<(Version, Disks)> {
        let fetched = match std::fs::read_to_string(self.dir.join("current")) {
            Ok(said) => Some(Version::parse(said.trim()).context("which browser is in use")?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e).context("which browser is in use"),
        };
        let Some(version) = fetched.filter(|v| *v > self.placed_version) else {
            return Ok((self.placed_version, self.placed.clone()));
        };
        let browser = self.disk(version);
        if !browser.is_file() {
            bail!("the browser in use, {version}, is missing");
        }
        Ok((
            version,
            Disks {
                browser,
                ..self.placed.clone()
            },
        ))
    }

    /// Bring the browser up to date. A session already running keeps the
    /// disk it was started from, even once its file is gone.
    pub async fn update(&self, from: &Source) -> Result<Updated> {
        let _only = self.only()?;
        let (now, _) = self.current()?;
        let stable = from.stable().await?;
        if stable == now {
            return Ok(Updated::Already(now));
        }
        if stable < now {
            bail!("the listing offers {stable}, which is older than the {now} in use");
        }
        // Everything is made in here, and goes with it if any step fails.
        let work = self.dir.join("work");
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir(&work).context("making the update's folder")?;
        let made = self.make(from, stable, &work).await;
        let placed = made.and_then(|disk| {
            std::fs::rename(&disk, self.disk(stable))?;
            self.record(&work, stable)
        });
        let _ = std::fs::remove_dir_all(&work);
        placed?;
        self.prune(stable, now);
        Ok(Updated::To(stable))
    }

    /// Start the browser in use once, as a new build is started before it
    /// is used, and say which it is.
    pub async fn prove(&self) -> Result<Version> {
        let _only = self.only()?;
        let (version, disks) = self.current()?;
        let work = self.dir.join("work");
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir(&work).context("making the check's folder")?;
        let proven = self.check(&disks.browser, version, &work).await;
        let _ = std::fs::remove_dir_all(&work);
        proven.map(|()| version)
    }

    async fn make(&self, from: &Source, version: Version, work: &Path) -> Result<PathBuf> {
        let zip = work.join("zip");
        let mut file = File::create(&zip)?;
        let bytes = from.build(version, &mut file).await?;
        file.set_len(bytes.next_multiple_of(SECTOR))?;
        drop(file);
        let disk = work.join("disk");
        std::fs::copy(&self.placed.blank, &disk).context("making the browser's disk")?;
        self.unpack(&zip, bytes, &disk).await?;
        self.check(&disk, version, work)
            .await
            .with_context(|| format!("the fetched browser, {version}, is not used"))?;
        File::open(&disk)?.sync_all()?;
        Ok(disk)
    }

    async fn unpack(&self, zip: &Path, bytes: u64, disk: &Path) -> Result<()> {
        let d = &self.placed;
        let mut child = tokio::process::Command::new(&d.helper)
            .args([d.kernel.as_path(), &d.system, zip, disk])
            .arg(bytes.to_string())
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("starting the VM that unpacks a browser")?;
        let (out, err) = (child.stdout.take(), child.stderr.take());
        let (Some(out), Some(err)) = (out, err) else {
            bail!("the VM has no output");
        };
        // Bounded, so a guest that never stops talking ends at the limit.
        let (mut said, mut why) = (Vec::new(), Vec::new());
        let ran = tokio::time::timeout(UNPACK_LIMIT, async {
            let (mut out, mut err) = (out.take(4096), err.take(64 * 1024));
            let _ = tokio::join!(out.read_to_end(&mut said), err.read_to_end(&mut why));
            child.wait().await
        })
        .await;
        let _ = child.kill().await;
        let ended = matches!(ran, Ok(Ok(status)) if status.success());
        if !ended || !said.ends_with(UNPACKED) {
            let from = why.len().saturating_sub(1024);
            bail!(
                "the browser could not be unpacked: \"{}\"",
                String::from_utf8_lossy(&why[from..]).trim().escape_debug()
            );
        }
        Ok(())
    }

    /// Start it once, as a site's session is started but with no host it
    /// may reach, on a profile that is thrown away.
    async fn check(&self, disk: &Path, version: Version, work: &Path) -> Result<()> {
        let disks = Disks {
            browser: disk.to_path_buf(),
            sites: work.to_path_buf(),
            ..self.placed.clone()
        };
        let wall = disks.wall(&SiteId::parse("check")?)?;
        let browser = Browser::start_with(wall, Policy::only(|_| false)).await?;
        let said = browser.call(None, "Browser.getVersion", json!({})).await?;
        let product = said["product"].as_str().unwrap_or_default();
        if product.rsplit('/').next() != Some(version.to_string().as_str()) {
            bail!("it says it is \"{}\"", product.escape_debug());
        }
        let page = browser.text_of("chrome://sandbox").await?;
        if page.starts_with("failed: ") {
            bail!(
                "it could not open its sandbox page, {}",
                page.escape_debug()
            );
        }
        if !page.contains("You are adequately sandboxed.") {
            bail!("it does not hold its own sandbox");
        }
        tokio::time::sleep(WATCHED).await;
        if let Some((host, _)) = browser.refusals().first() {
            bail!("it asked for {} by itself", host.escape_debug());
        }
        browser.end().await
    }

    /// Which build is in use, replaced whole.
    fn record(&self, work: &Path, version: Version) -> Result<()> {
        let new = work.join("current");
        let mut file = File::create(&new)?;
        writeln!(file, "{version}")?;
        file.sync_all()?;
        std::fs::rename(&new, self.dir.join("current")).context("recording the browser in use")
    }

    /// Keep the build in use and the one before it.
    fn prune(&self, now: Version, before: Version) {
        let Ok(held) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for entry in held.flatten() {
            let name = entry.file_name();
            let version = name
                .to_str()
                .and_then(|n| n.strip_suffix(".disk"))
                .and_then(|v| Version::parse(v).ok());
            if version.is_some_and(|v| v != now && v != before) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// One update at a time.
    fn only(&self) -> Result<Lock> {
        Lock::take(&self.dir.join("lock"))
            .context("the updates' lock")?
            .context("an update is already running")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};
    use tokio::io::AsyncWriteExt;

    fn browsers(dir: &Path) -> Browsers {
        let nowhere = PathBuf::from("/nonexistent");
        Browsers {
            placed: Disks {
                helper: nowhere.clone(),
                kernel: nowhere.clone(),
                system: nowhere.clone(),
                browser: nowhere.clone(),
                blank: nowhere.clone(),
                sites: nowhere,
            },
            placed_version: Version::parse("150.0.7000.10").unwrap(),
            dir: dir.to_path_buf(),
        }
    }

    /// Google, as one listener that gives every request the same answer.
    async fn source(answer: String) -> Source {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut head = [0; 4096];
                let _ = stream.read(&mut head).await;
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        Source {
            net: Net::fixed(vec![("google.example", IpAddr::V4(Ipv4Addr::LOCALHOST))]),
            listing: format!("http://google.example:{port}/listing"),
            builds: format!("http://google.example:{port}/builds"),
        }
    }

    fn listing(version: &str) -> String {
        let body = json!({"channels": {"Stable": {"version": version}}}).to_string();
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn versions_are_four_numbers_compared_as_numbers() {
        let v = |s: &str| Version::parse(s).unwrap();
        assert!(v("159.0.8154.112") > v("159.0.8154.99"));
        assert!(v("160.0.0.0") > v("99.9.9.9"));
        assert_eq!(v("159.0.8154.112").to_string(), "159.0.8154.112");
        for bad in [
            "",
            "1.2.3",
            "1.2.3.4.5",
            "1.2.3.x",
            "1.2.3.+4",
            "../1.2.3",
            "1.2..3",
        ] {
            assert!(Version::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn an_older_build_is_refused_and_the_same_one_is_not_fetched() {
        let dir = tempfile::tempdir().unwrap();
        let browsers = browsers(dir.path());
        let same = browsers
            .update(&source(listing("150.0.7000.10")).await)
            .await
            .unwrap();
        assert_eq!(same, Updated::Already(browsers.placed_version));
        let older = browsers
            .update(&source(listing("150.0.7000.9")).await)
            .await
            .unwrap_err();
        assert!(older.to_string().contains("older"), "{older:#}");
        // The control: a newer one gets as far as being fetched and made.
        let newer = browsers
            .update(&source(listing("150.0.7000.11")).await)
            .await
            .unwrap_err();
        assert!(
            format!("{newer:#}").contains("making the browser's disk"),
            "{newer:#}"
        );
        assert!(!dir.path().join("work").exists());
        assert_eq!(browsers.current().unwrap().0, browsers.placed_version);
    }

    /// A redirect would be somebody else's bytes, and an internal address
    /// somebody else's server.
    #[tokio::test]
    async fn a_build_comes_from_the_named_host_at_a_public_address_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let browsers = browsers(dir.path());
        let moved = source(
            "HTTP/1.1 302 Found\r\nLocation: http://other.example/\r\nContent-Length: 0\r\n\r\n"
                .into(),
        )
        .await;
        let e = browsers.update(&moved).await.unwrap_err();
        assert!(format!("{e:#}").contains("another redirect"), "{e:#}");
        let mut inside = source(listing("151.0.0.0")).await;
        inside.net = inside.net.refusing_internal();
        let e = browsers.update(&inside).await.unwrap_err();
        assert!(format!("{e:#}").contains("its networks"), "{e:#}");
    }

    #[test]
    fn a_newer_install_wins_and_a_lost_browser_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let browsers = browsers(dir.path());
        let v = |s: &str| Version::parse(s).unwrap();
        let record = |s: &str| std::fs::write(dir.path().join("current"), s).unwrap();
        assert_eq!(browsers.current().unwrap().0, browsers.placed_version);
        record("149.0.0.0\n");
        assert_eq!(browsers.current().unwrap().0, browsers.placed_version);
        record("151.0.0.0\n");
        assert!(browsers.current().is_err());
        std::fs::write(browsers.disk(v("151.0.0.0")), b"").unwrap();
        let (version, disks) = browsers.current().unwrap();
        assert_eq!(version, v("151.0.0.0"));
        assert_eq!(disks.browser, browsers.disk(version));
        record("not a version");
        assert!(browsers.current().is_err());
    }

    #[test]
    fn the_build_in_use_and_the_one_before_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let browsers = browsers(dir.path());
        let v = |s: &str| Version::parse(s).unwrap();
        let (a, b, c) = (v("151.0.0.0"), v("152.0.0.0"), v("153.0.0.0"));
        for version in [a, b, c] {
            std::fs::write(browsers.disk(version), b"").unwrap();
        }
        browsers.prune(c, b);
        assert!(!browsers.disk(a).exists());
        assert!(browsers.disk(b).exists() && browsers.disk(c).exists());
    }

    #[test]
    fn the_vms_first_program_says_what_an_unpacking_waits_for() {
        let said = format!(
            "const UNPACKED: &[u8] = b{:?};",
            std::str::from_utf8(UNPACKED).unwrap()
        );
        assert!(include_str!("../../disk/init.rs").contains(&said), "{said}");
    }
}
