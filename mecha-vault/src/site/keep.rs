//! What the installed vault does with its browser on a Mac
//! (docs/SITE-SESSIONS-DESIGN.md §3): takes the files root placed, shows
//! once at each start that a browser runs from them, and brings it up to
//! date every day, with nobody there. What it finds is kept for whoever
//! asks (`mecha-vault browser`), since an update that stopped is otherwise
//! seen by nobody.

use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};

use super::mac::Disks;
use super::updates::{Browsers, Source, Updated, Version};
use crate::proto::BrowserStatus;

/// Where in the vault's state the sites' disks are.
pub const SITES: &str = "sites";
const DAY: u64 = 24 * 60 * 60;
/// After a failure. A build that keeps failing its checks is fetched again
/// each time, so this is not short.
const AGAIN: u64 = 6 * 60 * 60;
/// How often the time is looked at. One long sleep would not count the
/// hours a Mac is asleep.
const LOOK: Duration = Duration::from_secs(10 * 60);

/// What is known of the browser, shared with the service that is asked.
pub type Known = Arc<Mutex<BrowserStatus>>;

/// The browsers of a vault whose files are placed in `from`, and which
/// keeps its own in `state`. `whose` is the user the placed files must
/// belong to: root, except in a test.
pub fn browsers(from: &Path, state: &Path, whose: u32) -> Result<Browsers> {
    // A file in a folder others can write is theirs to replace.
    let folder = from
        .symlink_metadata()
        .with_context(|| format!("{} is not there", from.display()))?;
    if !folder.is_dir() || folder.uid() != whose || folder.mode() & 0o022 != 0 {
        bail!(
            "{} is not a folder that only its installer can write",
            from.display()
        );
    }
    let placed = |name: &str| -> Result<std::path::PathBuf> {
        let at = from.join(name);
        let meta = at
            .symlink_metadata()
            .with_context(|| format!("{} is not there", at.display()))?;
        if !meta.is_file() || meta.uid() != whose || meta.mode() & 0o022 != 0 {
            bail!(
                "{} is not a plain file that only its installer can write",
                at.display()
            );
        }
        Ok(at)
    };
    let version = std::fs::read_to_string(placed("browser.version")?)?;
    let own = |name: &str| -> Result<std::path::PathBuf> {
        let at = state.join(name);
        match std::fs::DirBuilder::new().mode(0o700).create(&at) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
                return Err(e).with_context(|| format!("making {}", at.display()));
            }
            _ => {}
        }
        let meta = at.symlink_metadata()?;
        // SAFETY: always succeeds.
        let me = unsafe { libc::geteuid() };
        if !meta.is_dir() || meta.uid() != me || meta.mode() & 0o077 != 0 {
            bail!("{} is not a folder of the vault's alone", at.display());
        }
        Ok(at)
    };
    Ok(Browsers {
        placed: Disks {
            helper: placed("mecha-vault-vm")?,
            kernel: placed("kernel")?,
            system: placed("system.erofs")?,
            browser: placed("browser.erofs")?,
            blank: placed("blank.ext4")?,
            sites: own(SITES)?,
        },
        placed_version: Version::parse(version.trim()).context("the placed browser's version")?,
        dir: own("browsers")?,
    })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn told(known: &Known, change: impl FnOnce(&mut BrowserStatus)) {
    change(&mut known.lock().unwrap_or_else(|e| e.into_inner()));
}

/// Show that the browser starts, then keep it current, for as long as the
/// service runs. Every failure is kept in `known` and written to the log,
/// and none ends the service: the vault's other work needs no browser.
pub async fn keep(browsers: Arc<Browsers>, known: Known) {
    let recorded = browsers.dir.join("checked");
    let checked = std::fs::read_to_string(&recorded)
        .ok()
        .and_then(|s| s.trim().parse().ok());
    told(&known, |k| k.checked_at = checked);
    try_it(&browsers, &known).await;
    let google = Source::google();
    let mut next = due(checked, now());
    loop {
        let at = now();
        if at >= next {
            if known.lock().unwrap_or_else(|e| e.into_inner()).starts != Some(true) {
                try_it(&browsers, &known).await;
            }
            next = match browsers.update(&google).await {
                Ok(updated) => {
                    let (Updated::Already(version) | Updated::To(version)) = updated;
                    if updated == Updated::To(version) {
                        eprintln!("mecha-vault: the browser is now {version}");
                    }
                    let _ = std::fs::write(&recorded, at.to_string());
                    told(&known, |k| {
                        k.in_use = Some(version.to_string());
                        k.checked_at = Some(at);
                        // One that was just checked starts.
                        if updated == Updated::To(version) {
                            k.starts = Some(true);
                        }
                        if k.starts != Some(false) {
                            k.trouble = None;
                        }
                    });
                    at + DAY
                }
                Err(e) => {
                    eprintln!("mecha-vault: the browser was not updated: {e:#}");
                    told(&known, |k| {
                        if k.starts != Some(false) {
                            k.trouble = Some(format!("it was not updated: {e:#}"));
                        }
                    });
                    now() + AGAIN
                }
            };
        }
        tokio::time::sleep(LOOK).await;
    }
}

async fn try_it(browsers: &Browsers, known: &Known) {
    match browsers.prove().await {
        Ok(version) => {
            eprintln!("mecha-vault: the browser starts, {version}");
            told(known, |k| {
                k.in_use = Some(version.to_string());
                k.starts = Some(true);
                k.trouble = None;
            });
        }
        Err(e) => {
            eprintln!("mecha-vault: the browser does not start: {e:#}");
            told(known, |k| {
                k.starts = Some(false);
                k.trouble = Some(format!("it does not start: {e:#}"));
            });
        }
    }
}

/// When to look next. A record from the future is a clock that was wrong,
/// and is not waited for.
fn due(checked: Option<u64>, now: u64) -> u64 {
    match checked {
        Some(at) if at <= now => at + DAY,
        _ => now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const NAMES: [&str; 6] = [
        "mecha-vault-vm",
        "kernel",
        "system.erofs",
        "browser.erofs",
        "blank.ext4",
        "browser.version",
    ];

    fn me() -> u32 {
        // SAFETY: always succeeds.
        unsafe { libc::geteuid() }
    }

    fn placed(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let (from, state) = (dir.join("from"), dir.join("state"));
        std::fs::create_dir(&from).unwrap();
        std::fs::create_dir(&state).unwrap();
        for name in NAMES {
            std::fs::write(from.join(name), "159.0.8154.112\n").unwrap();
        }
        (from, state)
    }

    #[test]
    fn the_vaults_own_folders_are_made_for_it_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (from, state) = placed(dir.path());
        for _ in 0..2 {
            let found = browsers(&from, &state, me()).unwrap();
            assert_eq!(found.placed_version.to_string(), "159.0.8154.112");
            for at in [&found.dir, &found.placed.sites] {
                assert_eq!(at.metadata().unwrap().mode() & 0o777, 0o700);
            }
        }
        let open = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(state.join("sites"), open).unwrap();
        let e = browsers(&from, &state, me()).err().unwrap();
        assert!(e.to_string().contains("the vault's alone"), "{e:#}");
    }

    #[test]
    fn a_placed_file_somebody_else_could_change_is_refused() {
        for name in NAMES {
            let dir = tempfile::tempdir().unwrap();
            let (from, state) = placed(dir.path());
            assert!(browsers(&from, &state, me() + 1).is_err(), "another's");
            let at = from.join(name);
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o666)).unwrap();
            assert!(browsers(&from, &state, me()).is_err(), "{name} open");
            std::fs::remove_file(&at).unwrap();
            assert!(browsers(&from, &state, me()).is_err(), "{name} missing");
            std::os::unix::fs::symlink(from.join("elsewhere"), &at).unwrap();
            assert!(browsers(&from, &state, me()).is_err(), "{name} a link");
        }
    }

    #[test]
    fn placed_files_in_a_folder_others_can_write_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (from, state) = placed(dir.path());
        assert!(browsers(&from, &state, me()).is_ok());
        std::fs::set_permissions(&from, std::fs::Permissions::from_mode(0o777)).unwrap();
        let e = browsers(&from, &state, me()).err().unwrap();
        assert!(e.to_string().contains("not a folder"), "{e:#}");
    }

    #[test]
    fn a_look_is_due_a_day_after_the_last_and_at_once_without_one() {
        assert_eq!(due(None, 1000), 1000);
        assert_eq!(due(Some(1000), 1500), 1000 + DAY);
        assert_eq!(due(Some(9000), 1000), 1000, "a clock that was wrong");
    }
}
