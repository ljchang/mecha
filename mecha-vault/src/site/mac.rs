//! The wall on a Mac: a Linux VM of the vault's own, started through a
//! helper program (`mecha-vault-vm`) that holds one VM for one session
//! (docs/SITE-SESSIONS-DESIGN.md §3). The VM has two consoles, three disks
//! and a random source, and no network, socket or shared folder.

use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{bail, Context, Result};

use super::{Browser, SiteId, Wall};
use crate::HostPattern;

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

/// A site's browser and the lock that keeps it the only one on its disk.
pub struct Session {
    pub browser: Browser,
    _only: File,
}

impl Disks {
    /// Start `site`'s browser, making its disk if this is its first.
    pub async fn open(&self, site: &SiteId, hosts: Vec<HostPattern>) -> Result<Session> {
        let (wall, only) = self.wall(site)?;
        Ok(Session {
            browser: Browser::start(wall, hosts).await?,
            _only: only,
        })
    }

    pub(super) fn wall(&self, site: &SiteId) -> Result<(Wall, File)> {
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
        let wall = Wall {
            child,
            browser: BROWSER.into(),
            dictionaries: Some(DICTIONARIES.into()),
            no_sandbox: false,
        };
        Ok((wall, only))
    }

    /// The site's lock, or a refusal while another session holds it. Two
    /// VMs writing one filesystem would destroy it.
    fn only(&self, site: &SiteId) -> Result<File> {
        let at = site.file(&self.sites, "lock");
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&at)
            .with_context(|| format!("opening {}", at.display()))?;
        // SAFETY: the descriptor is open for the call.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            bail!("this site already has a session");
        }
        Ok(file)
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
