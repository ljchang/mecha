//! The wall on a Mac: a Linux VM of the vault's own, started through a
//! helper program (`mecha-vault-vm`) that holds one VM for one session
//! (docs/SITE-SESSIONS-DESIGN.md §3). The VM has two consoles, three disks
//! and a random source, and no network, socket or shared folder.

use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{bail, Context, Result};

use super::view::Reach;
use super::{Browser, Lock, Process, SiteId, Wall};

/// Where the browser and its dictionary are, inside the VM.
const BROWSER: &str = "/opt/chrome/chrome";
const DICTIONARIES: &str = "/opt/dictionaries";
/// macOS's own mark on a file its backups leave out, and the value
/// `tmutil addexclusion` writes: the property list string
/// `com.apple.backupd`.
const EXCLUDED: &std::ffi::CStr = c"com.apple.metadata:com_apple_backup_excludeItem";
const BY_BACKUPD: &[u8] = b"bplist00_\x10\x11com.apple.backupd\x08\0\0\0\0\0\0\x01\x01\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x1c";

/// What a session is started from. All but `sites` is only read.
#[derive(Debug, Clone)]
pub struct Disks {
    /// The program that holds a VM. It carries the one entitlement.
    pub helper: PathBuf,
    pub kernel: PathBuf,
    /// The system disk: everything but the browser.
    pub system: PathBuf,
    /// The browser's own disk, apart so that it can be replaced by itself.
    pub browser: PathBuf,
    /// An empty, formatted disk, copied for a site's first session.
    pub blank: PathBuf,
    /// The directory of the sites' disks: the vault's, `0700`.
    pub sites: PathBuf,
}

impl Disks {
    /// Start `site`'s browser, making its disk if this is its first.
    pub async fn open(&self, site: &SiteId, reach: Reach) -> Result<Browser> {
        super::some_hosts(&reach)?;
        Browser::start(self.wall(site)?, reach).await
    }

    /// Open `site` in a window for the owner to sign in to.
    pub async fn open_window(
        &self,
        site: &crate::enrolled::Site,
        size: super::window::Size,
    ) -> Result<super::window::Window> {
        let wall = self.wall(&SiteId::parse(&site.name)?)?;
        super::window::Window::open(wall, site, size).await
    }

    pub(super) fn wall(&self, site: &SiteId) -> Result<Wall> {
        let only = self.only(site)?;
        let disk = self.disk(site)?;
        let child = tokio::process::Command::new(&self.helper)
            .args([&self.kernel, &self.system, &self.browser, &disk])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("starting {}", self.helper.display()))?;
        Ok(Wall {
            process: Process::Child { child, only },
            site: None,
            browser: BROWSER.into(),
            dictionaries: Some(DICTIONARIES.into()),
            no_sandbox: false,
        })
    }

    fn only(&self, site: &SiteId) -> Result<Lock> {
        only(&self.sites, site)
    }

    /// The site's disk, made if there is none, and in either case checked:
    /// a plain file of this user's, that nobody else can read, marked to
    /// stay out of backups. It is a signed-in session, and is not sealed.
    fn disk(&self, site: &SiteId) -> Result<PathBuf> {
        let at = site.file(&self.sites, "disk");
        if at.symlink_metadata().is_err() {
            let building = site.file(&self.sites, "new");
            // Left by a start that died here; nothing was ever in it.
            let _ = std::fs::remove_file(&building);
            // A clone where the filesystem has them, so an empty disk takes
            // no room.
            std::fs::copy(&self.blank, &building).context("making the site's disk")?;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&building, std::fs::Permissions::from_mode(0o600))?;
            exclude(&building).context("keeping the site's disk out of backups")?;
            std::fs::rename(&building, &at)?;
        }
        let meta = at.symlink_metadata()?;
        // SAFETY: always succeeds.
        let me = unsafe { libc::geteuid() };
        if !meta.is_file() || meta.uid() != me || meta.mode() & 0o077 != 0 {
            bail!("the site's disk is not a plain file that only the vault can read");
        }
        if !is_excluded(&at) {
            bail!(
                "the site's disk is not kept out of Time Machine, and it holds a signed-in session"
            );
        }
        Ok(at)
    }
}

/// The site's lock, or a refusal while another session holds it. Two VMs
/// writing one filesystem would destroy it.
fn only(sites: &Path, site: &SiteId) -> Result<Lock> {
    let at = site.file(sites, "lock");
    let taken = Lock::take(&at).with_context(|| format!("opening {}", at.display()))?;
    Ok(taken.ok_or(super::Busy)?)
}

/// Deletes what `site`'s browser kept in `sites`, its sign-in with it.
/// It takes the folder and no [`Disks`], since a sign-in is there also when
/// the browser's own files are not. Refused while a session has the disk.
/// The lock's file stays, empty: one that was deleted could be held by two
/// at once.
pub fn forget(sites: &Path, site: &SiteId) -> Result<()> {
    if matches!(sites.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(());
    }
    let _only = only(sites, site)?;
    for kept in ["disk", "new"] {
        let at = site.file(sites, kept);
        match std::fs::remove_file(&at) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("deleting {}", at.display()));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Forgets every site that is not one of `enrolled`, and says how each
/// went. One that fails stops none of the others.
pub fn forget_all_but(sites: &Path, enrolled: &[String]) -> Result<Vec<(String, Result<()>)>> {
    let mut went = Vec::new();
    let found = match std::fs::read_dir(sites) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(went),
        found => found?,
    };
    for found in found {
        let name = found?.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".disk") else {
            continue;
        };
        // The vault's own end in a dash, as no site's name does.
        if !id.ends_with('-') && !enrolled.iter().any(|e| e == id) {
            let done = SiteId::parse(id).and_then(|id| forget(sites, &id));
            went.push((id.to_string(), done));
        }
    }
    Ok(went)
}

fn exclude(at: &Path) -> std::io::Result<()> {
    let file = OpenOptions::new().write(true).open(at)?;
    // SAFETY: the name is NUL-terminated, the value is `BY_BACKUPD`'s bytes
    // and length, and the descriptor is open for the call.
    let set = unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            EXCLUDED.as_ptr(),
            BY_BACKUPD.as_ptr().cast(),
            BY_BACKUPD.len(),
            0,
            0,
        )
    };
    match set {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// Whether the mark is there with the value macOS writes.
fn is_excluded(at: &Path) -> bool {
    let Ok(file) = File::open(at) else {
        return false;
    };
    let mut value = [0u8; 256];
    // SAFETY: the name is NUL-terminated and the buffer is `value`'s.
    let len = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            EXCLUDED.as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
            0,
            0,
        )
    };
    usize::try_from(len).is_ok_and(|len| value.get(..len) == Some(BY_BACKUPD))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disks(dir: &Path) -> Disks {
        let blank = dir.join("blank");
        std::fs::write(&blank, b"formatted").unwrap();
        let sites = dir.join("sites");
        std::fs::create_dir(&sites).unwrap();
        Disks {
            helper: "/nonexistent".into(),
            kernel: "/nonexistent".into(),
            system: "/nonexistent".into(),
            browser: "/nonexistent".into(),
            blank,
            sites,
        }
    }

    /// macOS's own answer is the test, and a file beside it is the control.
    /// In the home, since macOS leaves the temporary folders out anyway.
    #[test]
    fn a_sites_disk_is_private_and_macos_says_it_is_not_backed_up() {
        let home = std::env::var_os("HOME").expect("a home");
        let dir = tempfile::Builder::new()
            .prefix(".mecha-vault-test-")
            .tempdir_in(home)
            .unwrap();
        let disks = disks(dir.path());
        let site = SiteId::parse("a-site").unwrap();
        let at = disks.disk(&site).unwrap();
        assert_eq!(at.metadata().unwrap().mode() & 0o777, 0o600);
        let says = |at: &Path| {
            let out = std::process::Command::new("/usr/bin/tmutil")
                .arg("isexcluded")
                .arg(at)
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        assert!(says(&at).contains("[Excluded]"), "{}", says(&at));
        assert!(
            says(&disks.blank).contains("[Included]"),
            "{}",
            says(&disks.blank)
        );
        // Kept, not made again.
        std::fs::write(&at, b"signed in").unwrap();
        assert_eq!(disks.disk(&site).unwrap(), at);
        assert_eq!(std::fs::read(&at).unwrap(), b"signed in");
    }

    #[test]
    fn a_disk_that_lost_its_mark_or_its_mode_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let disks = disks(dir.path());
        let site = SiteId::parse("a-site").unwrap();
        let at = disks.disk(&site).unwrap();
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(disks
            .disk(&site)
            .unwrap_err()
            .to_string()
            .contains("only the vault"));
        std::fs::remove_file(&at).unwrap();
        std::fs::write(&at, b"").unwrap();
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(disks
            .disk(&site)
            .unwrap_err()
            .to_string()
            .contains("Time Machine"));
        std::fs::remove_file(&at).unwrap();
        std::os::unix::fs::symlink(&disks.blank, &at).unwrap();
        assert!(disks
            .disk(&site)
            .unwrap_err()
            .to_string()
            .contains("plain file"));
    }

    /// Refused before there is a VM, which here could not even start.
    #[tokio::test]
    async fn a_site_with_no_hosts_starts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let disks = disks(dir.path());
        let site = SiteId::parse("a-site").unwrap();
        let Err(e) = disks.open(&site, Reach::Only(Vec::new())).await else {
            panic!("it opened");
        };
        assert!(e.to_string().contains("lists no hosts"), "{e:#}");
        assert!(std::fs::read_dir(&disks.sites).unwrap().next().is_none());
    }

    #[test]
    fn a_forgotten_site_keeps_nothing_and_the_others_keep_theirs() {
        let dir = tempfile::tempdir().unwrap();
        let disks = disks(dir.path());
        let id = |s: &str| SiteId::parse(s).unwrap();
        let there = |s: &str| id(s).file(&disks.sites, "disk").exists();
        for site in ["one", "one-more", "gone"] {
            disks.disk(&id(site)).unwrap();
        }
        let held = disks.only(&id("one")).unwrap();
        assert!(forget(&disks.sites, &id("one"))
            .unwrap_err()
            .is::<crate::site::Busy>());
        assert!(there("one"));
        drop(held);
        forget(&disks.sites, &id("one")).unwrap();
        assert!(!there("one") && there("one-more"));
        forget(&disks.sites, &id("one")).unwrap();
        forget(&disks.sites, &id("never")).unwrap();

        for site in ["held", "looking-"] {
            disks.disk(&id(site)).unwrap();
        }
        let _held = disks.only(&id("held")).unwrap();
        let mut went = forget_all_but(&disks.sites, &["one-more".into()]).unwrap();
        went.sort_by(|a, b| a.0.cmp(&b.0));
        let went: Vec<_> = went.iter().map(|(n, d)| (n.as_str(), d.is_ok())).collect();
        assert_eq!(went, [("gone", true), ("held", false)]);
        assert!(!there("gone") && there("one-more"));
        assert!(there("looking-"), "the vault's own");
        forget(&dir.path().join("none"), &id("one")).unwrap();
    }

    #[test]
    fn a_site_has_one_session_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let disks = disks(dir.path());
        let (one, two) = (SiteId::parse("one").unwrap(), SiteId::parse("two").unwrap());
        let held = disks.only(&one).unwrap();
        assert!(disks.only(&one).is_err());
        assert!(disks.only(&two).is_ok());
        drop(held);
        assert!(disks.only(&one).is_ok());
    }
}
