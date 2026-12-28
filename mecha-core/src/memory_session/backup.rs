//! A nightly copy of the home store that can be put back.
//!
//! Three parts or nothing: the database opens only with its key, and its
//! records are read only through the authority's files, so a copy of the
//! database alone brings nothing back. A backup is the store's own layout
//! under `<home>/memory-backups/<time>/`, with a list of digests.
//!
//! **It is kept only once it has been opened with the key that was copied.**
//! A set nobody can open would otherwise push out seven that work.
//!
//! The key is beside the copy, as it is beside the live store: this guards
//! against a damaged or deleted store. It is on the same disk, so it does not
//! guard against losing the disk, and the folder is as private as the store.
use super::authority::{credentials, read, validate_identity};
use super::SessionMemoryRequest;
use crate::memory::{KeyFilePolicy, Memory, StorageAccess};
use crate::memory_experience_bridge::{open_nofollow, write_once};
use crate::memory_home::{self, Store, BACKUPS_KEPT, BACKUP_LIST};
use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const PROTOCOL: &str = "mecha-memory-backup-v1";
const PENDING: &str = ".pending-";
/// Some 150 bytes a file, and the store keeps a few files a session.
const LIST_MAX: usize = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct List {
    protocol: String,
    version: String,
    /// Every file but this one, by its path under the backup.
    files: BTreeMap<String, String>,
}

#[derive(Debug, Serialize)]
pub struct HomeBackup {
    pub name: String,
    pub path: PathBuf,
    pub files: usize,
    pub rows: u64,
    /// Older backups this one took the place of.
    pub removed: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct HomeRestore {
    pub name: String,
    pub path: PathBuf,
    pub files: usize,
}

/// Where the store's parts are under any root laid out as the store is.
fn parts(root: &Path, live: &SessionMemoryRequest) -> SessionMemoryRequest {
    let at = |path: &Path| {
        root.join(
            path.strip_prefix(live.authority.parent().expect("the memory directory"))
                .expect("the home store's parts are under its directory"),
        )
    };
    SessionMemoryRequest {
        db: at(&live.db),
        key_file: at(&live.key_file),
        authority: at(&live.authority),
        ..live.clone()
    }
}

/// The directories that hold those parts, and nothing else.
fn directories(parts: &SessionMemoryRequest) -> [&Path; 3] {
    [
        parts.db.parent().expect("a store directory"),
        parts.key_file.parent().expect("a key directory"),
        &parts.authority,
    ]
}

fn private_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .with_context(|| format!("creating {}", path.display()))
}

/// Read a file through a wiped buffer: one of them is the store's key, and
/// one is the whole database, which must not have to fit in memory. Gives
/// its digest, as [`List`] keeps it.
fn read_through(mut from: fs::File, mut to: impl Write) -> std::io::Result<String> {
    let mut buffer = Zeroizing::new([0u8; 64 * 1024]);
    let mut hash = Sha256::new();
    loop {
        let n = match from.read(&mut buffer[..]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hash.update(&buffer[..n]);
        to.write_all(&buffer[..n])?;
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Copy one file into a [`Stage`], where nothing else writes: a copy cut
/// short goes with the stage, so it needs no name of its own meanwhile.
fn copy(from: &Path, to: &Path) -> std::io::Result<String> {
    let from = open_nofollow(from, false)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)?;
    let digest = read_through(from, &mut file)?;
    file.sync_all()?;
    Ok(digest)
}

fn sync(dir: &Path) -> Result<()> {
    Ok(open_nofollow(dir, true)?.sync_all()?)
}

/// One backup or restore at a time, and nothing half-made left from one that
/// was cut short. Held on the directory, which is never deleted.
struct Working(fs::File);
impl Working {
    fn take(root: &Path) -> Result<Self> {
        let file = open_nofollow(root, true)?;
        file.try_lock()
            .context("another memory backup or restore is running")?;
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with(PENDING) {
                fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(Self(file))
    }
}
impl Drop for Working {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// A directory of this run's own, gone unless it was renamed into place.
struct Stage(PathBuf);
impl Stage {
    fn new(root: &Path, live: &SessionMemoryRequest) -> Result<(Self, SessionMemoryRequest)> {
        let stage = Self(root.join(format!("{PENDING}{}", uuid::Uuid::new_v4())));
        private_dir(&stage.0)?;
        let to = parts(&stage.0, live);
        for dir in directories(&to) {
            private_dir(dir)?;
        }
        Ok((stage, to))
    }
    fn publish(&self, parts: &SessionMemoryRequest, to: &Path) -> Result<()> {
        for dir in directories(parts) {
            sync(dir)?;
        }
        sync(&self.0)?;
        fs::rename(&self.0, to).with_context(|| format!("moving it to {}", to.display()))?;
        sync(to.parent().expect("a parent directory"))
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Open the copy as a reader of the store would: its own key, its own
/// identity, the whole database. `live` is the request its identity names.
fn opens(copy: &SessionMemoryRequest, live: &SessionMemoryRequest) -> Result<()> {
    let store = copy.db.parent().expect("a store directory");
    let instance = validate_identity(&copy.authority, live)?;
    let policy = KeyFilePolicy::new(&[store.into(), copy.authority.clone()])?;
    let storage =
        StorageAccess::load_key_file(&copy.key_file, &policy)?.admitting_home_store(store)?;
    let db = Memory::open_read_only_with_storage(&copy.db, storage)?;
    db.check_access(&live.access())?;
    db.check_integrity()?;
    ensure!(
        db.snapshot()?.instance == instance,
        "the database and the authority are not of one store"
    );
    Ok(())
}

/// Copy the home store. `None` when the home has none.
pub fn take(home: &Path, now: DateTime<Utc>) -> Result<Option<HomeBackup>> {
    match memory_home::store(home) {
        Store::Absent => return Ok(None),
        Store::Whole => {}
        Store::Partial => bail!("the memory store is incomplete, so it was not backed up"),
        Store::Unreadable => bail!("the memory store cannot be read, so it was not backed up"),
    }
    let live = memory_home::request(home)?;
    let root = memory_home::backups_dir(live.authority.ancestors().nth(2).expect("a home"));
    if fs::symlink_metadata(&root).is_err() {
        private_dir(&root)?;
    }
    let _working = Working::take(&root)?;
    let name = memory_home::backup_name(now);
    let path = root.join(&name);
    ensure!(
        fs::symlink_metadata(&path).is_err(),
        "a backup named {name} already exists"
    );
    let (stage, to) = Stage::new(&root, &live)?;

    // The database first. A record committed after it is copied leaves only
    // a file nothing names, and a session forgotten in between leaves a
    // record whose file is gone, which no reader will serve. The other order
    // would back up what was just forgotten, whole.
    let (_, storage) = credentials(&live, None)?;
    let source = Memory::open_read_only_with_storage(&live.db, storage.clone())?;
    let report = source.backup_encrypted(
        &to.db,
        storage.admitting_home_store(to.db.parent().expect("a store directory"))?,
    )?;
    copy(&live.key_file, &to.key_file).context("copying the store's key")?;
    for entry in fs::read_dir(&live.authority)? {
        let entry = entry?;
        // A file still being written is not one yet.
        if entry.file_name().to_string_lossy().starts_with(PENDING) {
            continue;
        }
        match copy(&entry.path(), &to.authority.join(entry.file_name())) {
            Ok(_) => {}
            // Forgotten since the walk began.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e).with_context(|| format!("copying {}", entry.path().display())),
        }
    }
    opens(&to, &live).context("the new backup does not open, so it was not kept")?;

    let mut files = BTreeMap::new();
    for dir in directories(&to) {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let relative = path.strip_prefix(&stage.0)?.to_str();
            files.insert(
                relative.context("a file name is not text")?.to_string(),
                read_through(open_nofollow(&path, false)?, std::io::sink())?,
            );
        }
    }
    let count = files.len();
    write_once(
        &stage.0.join(BACKUP_LIST),
        &serde_json::to_vec_pretty(&List {
            protocol: PROTOCOL.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            files,
        })?,
    )?;
    stage.publish(&to, &path)?;

    // Newest first, and never the one just made: a clock that was wrong once
    // must not make tonight's copy the oldest.
    let mut removed = Vec::new();
    let older = memory_home::backups(home)?;
    for old in older
        .iter()
        .rev()
        .filter(|old| old.name != name)
        .skip(BACKUPS_KEPT - 1)
    {
        fs::remove_dir_all(root.join(&old.name))
            .with_context(|| format!("removing the old backup {}", old.name))?;
        removed.push(old.name.clone());
    }
    Ok(Some(HomeBackup {
        name,
        path,
        files: count,
        rows: report.rows,
        removed,
    }))
}

/// Put a backup back where the store was. Only where no store is: what is
/// there, however damaged, is the owner's to move aside, never ours to
/// replace.
pub fn restore(home: &Path, name: &str) -> Result<HomeRestore> {
    let live = memory_home::request(home)?;
    let target = live.authority.parent().expect("the memory directory");
    let kept = memory_home::backups(home)?;
    ensure!(
        kept.iter().any(|b| b.name == name),
        "there is no memory backup named {name}"
    );
    let root = memory_home::backups_dir(target.parent().expect("a home"));
    let _working = Working::take(&root)?;
    ensure!(
        fs::symlink_metadata(target).is_err(),
        "{} is still there; stop mecha and move it aside first",
        target.display()
    );
    let from = root.join(name);
    let list: List = serde_json::from_slice(&read(&from.join(BACKUP_LIST), LIST_MAX)?)
        .context("the backup's list of files cannot be read")?;
    ensure!(
        list.protocol == PROTOCOL,
        "the backup is in a form this build does not know"
    );
    let (stage, to) = Stage::new(&root, &live)?;
    let source = parts(&from, &live);
    let mut found = 0;
    for (from_dir, to_dir) in directories(&source).into_iter().zip(directories(&to)) {
        for entry in fs::read_dir(from_dir)? {
            let path = entry?.path();
            let relative = path
                .strip_prefix(&from)?
                .to_str()
                .context("a file name is not text")?;
            let into = to_dir.join(path.file_name().expect("an entry has a name"));
            let digest = copy(&path, &into).with_context(|| format!("copying {relative}"))?;
            ensure!(
                list.files.get(relative) == Some(&digest),
                "{relative} is not as it was backed up"
            );
            found += 1;
        }
    }
    ensure!(
        found == list.files.len(),
        "the backup has lost {} of its files",
        list.files.len() - found
    );
    opens(&to, &live).context("the backup does not open")?;
    stage.publish(&to, target)?;
    Ok(HomeRestore {
        name: name.into(),
        path: target.into(),
        files: found,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_session::SessionMemory;
    use crate::work::tests::HomeGuard;
    use crate::work_notes::{Kept, Writer};
    use std::os::unix::fs::PermissionsExt;

    fn at(day: u32) -> DateTime<Utc> {
        format!("2026-05-{day:02}T10:00:00Z").parse().unwrap()
    }

    fn store(home: &Path) -> Result<SessionMemory> {
        SessionMemory::open_for_recovery(&memory_home::request(home)?)
    }

    fn note(memory: &SessionMemory, session: &str) -> Result<()> {
        use crate::session::Record;
        let text = [
            Record::Message(crate::message::Message::user("Build wheels")),
            Record::Taint(Default::default()),
        ]
        .map(|r| serde_json::to_string(&r).unwrap())
        .join("\n");
        let pass = Writer::new(session, &text, &Kept::default()).unwrap().finish(
            r#"{"operations":[{"op":"add","name":"Wheels","kind":"open","text":"axletree","source":{"message":0}}]}"#,
            Utc::now(),
        );
        memory.retain_notes(&pass)?;
        Ok(())
    }

    fn noted(home: &Path) -> Result<Vec<String>> {
        let mut found: Vec<_> = store(home)?
            .notes_kept()?
            .passes
            .into_iter()
            .map(|p| p.session)
            .collect();
        found.sort();
        Ok(found)
    }

    fn names(home: &Path) -> Vec<String> {
        let kept = memory_home::backups(home).unwrap();
        kept.into_iter().map(|b| b.name).collect()
    }

    fn pending(home: &Path) -> usize {
        fs::read_dir(memory_home::backups_dir(home))
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with(PENDING)
            })
            .count()
    }

    #[test]
    fn a_lost_store_comes_back_with_what_it_held_and_still_takes_writes() -> Result<()> {
        let guard = HomeGuard::new();
        let home = guard.dir();
        assert!(take(home, at(1))?.is_none(), "no store, nothing to copy");
        memory_home::initialize(home)?;
        note(&store(home)?, "early")?;
        let made = take(home, at(1))?.unwrap();
        assert!(made.rows > 0);
        for dir in ["", "store", "key", "authority"] {
            let mode = fs::metadata(made.path.join(dir))?.permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{dir}");
        }
        note(&store(home)?, "later")?;

        let refused = restore(home, &made.name).unwrap_err();
        assert!(refused.to_string().contains("still there"), "{refused:#}");
        assert_eq!(noted(home)?, ["early", "later"]);

        fs::rename(memory_home::dir(home), home.join("damaged"))?;
        assert!(restore(home, "20260502T100000Z").is_err());
        restore(home, &made.name)?;
        assert_eq!(noted(home)?, ["early"]);
        note(&store(home)?, "after")?;
        assert_eq!(noted(home)?, ["after", "early"]);
        assert_eq!(names(home), [made.name], "the backup is still there");
        assert_eq!(pending(home), 0);
        Ok(())
    }

    #[test]
    fn a_backup_that_changed_is_refused_and_nothing_is_put_in_place() -> Result<()> {
        let guard = HomeGuard::new();
        let home = guard.dir();
        memory_home::initialize(home)?;
        let made = take(home, at(1))?.unwrap();
        fs::rename(memory_home::dir(home), home.join("damaged"))?;
        let identity = made.path.join("authority/identity");
        let whole = fs::read(&identity)?;
        fs::write(&identity, b"{}")?;
        let changed = restore(home, &made.name).unwrap_err();
        assert!(changed.to_string().contains("not as it was"), "{changed:#}");
        fs::remove_file(&identity)?;
        let lost = restore(home, &made.name).unwrap_err();
        assert!(lost.to_string().contains("lost 1"), "{lost:#}");
        assert!(!memory_home::dir(home).exists());
        assert_eq!(pending(home), 0);
        write_once(&identity, &whole)?;
        restore(home, &made.name)?;
        Ok(())
    }

    /// Seven that work must not be pushed out by copies of a broken store.
    #[test]
    fn a_damaged_store_is_not_backed_up_and_costs_no_older_backup() -> Result<()> {
        let guard = HomeGuard::new();
        let home = guard.dir();
        let live = memory_home::initialize(home)?;
        for day in 1..=7 {
            take(home, at(day))?;
        }
        let before = names(home);
        assert_eq!(before.len(), BACKUPS_KEPT);

        let whole = fs::read(&live.db)?;
        let mut damaged = whole.clone();
        let middle = damaged.len() / 2;
        damaged[middle] ^= 0xff;
        fs::write(&live.db, &damaged)?;
        assert!(take(home, at(8)).is_err());
        fs::write(&live.db, &whole)?;

        // The key of another store: every file is there, and none of it opens.
        let key = fs::read(&live.key_file)?;
        fs::write(&live.key_file, "0".repeat(64))?;
        assert!(take(home, at(8)).is_err());
        fs::remove_file(&live.key_file)?;
        assert!(take(home, at(8)).is_err());
        write_once(&live.key_file, &key)?;
        assert_eq!(names(home), before);
        assert_eq!(pending(home), 0);

        let next = take(home, at(8))?.unwrap();
        assert_eq!(next.removed, before[..1]);
        assert_eq!(names(home).len(), BACKUPS_KEPT);
        Ok(())
    }

    #[test]
    fn only_backups_are_removed_and_never_the_one_just_made() -> Result<()> {
        let guard = HomeGuard::new();
        let home = guard.dir();
        memory_home::initialize(home)?;
        // Made while the clock was wrong: all of them newer than tonight's.
        for day in 11..=18 {
            take(home, at(day))?;
        }
        let root = memory_home::backups_dir(home);
        fs::create_dir(root.join("mine"))?;
        fs::create_dir(root.join("20260401T100000Z"))?;
        fs::create_dir(root.join(format!("{PENDING}cut-short")))?;
        let made = take(home, at(2))?.unwrap();
        assert!(names(home).contains(&made.name));
        assert_eq!(names(home).len(), BACKUPS_KEPT);
        assert!(root.join("mine").exists());
        assert!(root.join("20260401T100000Z").exists(), "it holds no list");
        assert_eq!(pending(home), 0);
        assert!(take(home, at(2)).is_err(), "never written over");

        let busy = Working::take(&root)?;
        assert!(take(home, at(20)).is_err());
        drop(busy);
        Ok(())
    }

    /// The identity names where the store lives, and every record is tied to
    /// it, so a copy carried to another home is refused before it is placed.
    #[test]
    fn a_backup_of_another_home_is_refused() -> Result<()> {
        let guard = HomeGuard::new();
        let home = guard.dir();
        memory_home::initialize(home)?;
        let made = take(home, at(1))?.unwrap();
        let other = home.join("other");
        fs::create_dir(&other)?;
        fs::rename(
            memory_home::backups_dir(home),
            memory_home::backups_dir(&other),
        )?;
        let refused = format!("{:#}", restore(&other, &made.name).unwrap_err());
        assert!(refused.contains("another mecha home"), "{refused}");
        assert!(!memory_home::dir(&other).exists());
        Ok(())
    }

    /// Keep a session and its note, do `between`, then forget it.
    fn forgotten(
        home: &Path,
        between: impl FnOnce() -> Result<()>,
    ) -> Result<crate::forget::Report> {
        struct NoGraph;
        impl crate::forget::GraphRedactor for NoGraph {
            fn redact_session(&self, _: &str) -> Result<crate::forget::GraphOutcome> {
                Ok(crate::forget::GraphOutcome::Absent)
            }
        }
        memory_home::initialize(home)?;
        let session = crate::session::Session::create(
            &crate::session::Session::default_dir()?,
            crate::session::SessionMeta {
                id: "early".into(),
                created_at: at(1),
                provider: "fixture".into(),
                model: "fixture".into(),
                workspace: home.join("work"),
                title: None,
                kind: None,
            },
        )?;
        note(&store(home)?, &session.meta.id)?;
        between()?;
        crate::forget::forget(&crate::forget::Roots::from_env()?, "early", &NoGraph)
    }

    #[test]
    fn backups_that_cannot_be_listed_do_not_keep_a_forgotten_transcript() -> Result<()> {
        let guard = HomeGuard::new();
        let home = guard.dir();
        let report = forgotten(home, || {
            Ok(fs::write(
                memory_home::backups_dir(home),
                "not a directory",
            )?)
        })?;
        assert!(report.complete, "{:?}", report.errors);
        assert!(
            report
                .residue
                .iter()
                .any(|r| r.contains("could not be listed")),
            "{:?}",
            report.residue
        );
        Ok(())
    }

    #[test]
    fn forgetting_a_session_says_what_the_backups_still_hold() -> Result<()> {
        let guard = HomeGuard::new();
        let home = guard.dir();
        let report = forgotten(home, || take(home, at(1)).map(drop))?;
        assert!(report.complete, "{:?}", report.errors);
        assert!(
            report
                .residue
                .iter()
                .any(|r| r.contains("1 nightly backup(s) of agent memory")),
            "{:?}",
            report.residue
        );
        Ok(())
    }
}
