//! Where the owner's memory lives when no manifest names another place:
//! `<mecha home>/memory/`, three siblings that never contain one another.
//!
//! ```text
//! memory/store/agent.memory-prototype.sqlite   the encrypted database
//! memory/key/agent.key                         its key, in a directory of its own
//! memory/authority/                            the store's identity and per-run seals
//! memory-backups/<time>/                       nightly copies of all three
//! ```
//!
//! The key is beside the store rather than inside it because the key policy
//! refuses a key under the database's directory or the authority's
//! (`memory::KeyFilePolicy`), and the three are fixed in code rather than read
//! from configuration: a cloned repository's `mecha.toml` must not be able to
//! say where the owner's memory or its key is.
//!
//! The home is `work::mecha_home()`, so the store follows `MECHA_HOME`, and
//! that is deliberate: a redirected home gets a store of its own beside its
//! other state, and can never read or replace another home's — the session
//! layer admits only the directory of the home it was started in.
//!
//! The paths and [`initialized`] are in every build, so `mecha features` can
//! say what a build without the store would need; opening one is the cargo
//! feature `memory-prototype`'s ([`BUILT`]).

use chrono::{DateTime, NaiveDateTime, Utc};
use std::path::{Path, PathBuf};

/// Whether this binary can open a memory store at all: the cargo feature
/// `memory-prototype`. A build without it still knows the feature, and says
/// by name that it cannot run it (`feature::unbuilt`).
pub const BUILT: bool = cfg!(feature = "memory-prototype");

/// The command that creates the home store, as every surface prints it.
pub const INIT_COMMAND: &str = "mecha memory-session init";

/// `<home>/memory`.
pub fn dir(home: &Path) -> PathBuf {
    home.join("memory")
}

/// The database. Its directory is the one place under a mecha home the
/// session layer admits a live store to (`StorageAccess::admitting_home_store`);
/// `memory_session::backup` admits the copies it makes of it.
pub fn db(home: &Path) -> PathBuf {
    dir(home)
        .join("store")
        .join("agent.memory-prototype.sqlite")
}

/// The store's key file.
pub fn key_file(home: &Path) -> PathBuf {
    dir(home).join("key").join("agent.key")
}

/// The authority directory: the store's identity, and what each run sealed.
pub fn authority(home: &Path) -> PathBuf {
    dir(home).join("authority")
}

/// How many nightly copies of the store are kept. What the owner forgets
/// stays in the older ones until this many more have been made.
pub const BACKUPS_KEPT: usize = 7;

/// The file that names what a backup holds.
pub(crate) const BACKUP_LIST: &str = "backup.json";

/// The command that copies the store, as every surface prints it.
pub const BACKUP_COMMAND: &str = "mecha memory-session backup-home";

const BACKUP_NAME: &str = "%Y%m%dT%H%M%SZ";

/// `<home>/memory-backups`: beside the store and never in it, so moving a
/// damaged `memory/` aside leaves them where they are.
pub fn backups_dir(home: &Path) -> PathBuf {
    home.join("memory-backups")
}

/// A copy of the store, named for when it was made.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Backup {
    pub name: String,
    pub at: DateTime<Utc>,
}

pub fn backup_name(at: DateTime<Utc>) -> String {
    at.format(BACKUP_NAME).to_string()
}

/// The backups there are, oldest first. Anything else in the directory is
/// not one: this list is also what may be deleted. In every build, so the
/// doctor can say how old the newest is.
pub fn backups(home: &Path) -> std::io::Result<Vec<Backup>> {
    let dir = match std::fs::read_dir(backups_dir(home)) {
        Ok(dir) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    for found in dir {
        let found = found?;
        let Ok(name) = found.file_name().into_string() else {
            continue;
        };
        let Ok(at) = NaiveDateTime::parse_from_str(&name, BACKUP_NAME) else {
            continue;
        };
        let at = at.and_utc();
        if backup_name(at) == name
            && found.file_type()?.is_dir()
            && entry(&found.path().join(BACKUP_LIST))? == Some(true)
        {
            out.push(Backup { name, at });
        }
    }
    out.sort_by_key(|b| b.at);
    Ok(out)
}

/// What `home` holds of a memory store, from one read of its three paths.
///
/// Four answers kept apart, because each has a different next step and
/// `init` treats them differently: nothing (run `init`), all of it, some of
/// it (`init` refuses, so a row must not offer it), and could not be read —
/// which is a finding of its own, never an empty home.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Store {
    /// None of the three paths exists.
    #[default]
    Absent,
    /// The database, its key and the authority's identity, each a regular
    /// file. A symlink is not one: every opener of the three refuses a link,
    /// and a row that says on for a store nothing can open is the wrong
    /// answer.
    Whole,
    /// Something is at one of the paths, in any form, and it is not `Whole`.
    Partial,
    /// A path could not be read for a reason other than its absence.
    Unreadable,
}

/// One path, by the link and never its target: absent, a regular file,
/// something else, or unreadable.
fn entry(path: &Path) -> std::io::Result<Option<bool>> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta.is_file())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Read what `home` holds. No open, no key read: a page load asks this.
pub fn store(home: &Path) -> Store {
    let read = [
        entry(&db(home)),
        entry(&key_file(home)),
        entry(&authority(home).join("identity")),
        entry(&authority(home)),
    ];
    if read.iter().any(|r| r.is_err()) {
        return Store::Unreadable;
    }
    let [db, key, identity, authority] = read.map(|r| r.unwrap_or(None));
    // The authority must be a directory itself, not a link to one: its
    // opener refuses a link, and `identity` read through a linked parent
    // would otherwise make a store nothing can open read as whole (review
    // of #862).
    let authority_is_directory =
        std::fs::symlink_metadata(self::authority(home)).is_ok_and(|m| m.is_dir());
    if [db, key, identity] == [Some(true); 3] && authority_is_directory {
        Store::Whole
    } else if [db, key, identity, authority] == [None; 4] {
        Store::Absent
    } else {
        Store::Partial
    }
}

/// Whether `home` holds a whole store ([`Store::Whole`]).
pub fn initialized(home: &Path) -> bool {
    store(home) == Store::Whole
}

/// What a row says to do about a [`Store::Partial`] store.
pub const REPAIR: &str =
    "restore the missing file under the mecha home's memory/, or move memory/ aside and run \
     `mecha memory-session restore-home` for a backup or `mecha memory-session init` to start empty";

/// What a row says to do about a [`Store::Unreadable`] store.
pub const READABLE: &str =
    "make the mecha home's memory/ and what is under it readable by you again";

#[cfg(feature = "memory-prototype")]
mod open {
    use super::*;
    use crate::memory_session::{SessionMemory, SessionMemoryRequest, SESSION_MEMORY_PROTOCOL};
    use anyhow::{ensure, Context, Result};
    use std::os::unix::fs::DirBuilderExt;

    /// The home store's identity. Written into the store at `init` and
    /// compared on every open, so these are a wire format: changing one
    /// orphans every store made before the change.
    const DOMAIN: &str = "home";
    const ACCOUNT: &str = "assistant";
    const SCOPE: &str = "agent-experience";

    /// The request that names the home store, as a manifest would have.
    pub fn request(home: &Path) -> Result<SessionMemoryRequest> {
        let home = std::path::absolute(home).context("resolve the mecha home")?;
        Ok(SessionMemoryRequest {
            protocol: SESSION_MEMORY_PROTOCOL.into(),
            db: db(&home),
            key_file: key_file(&home),
            authority: authority(&home),
            domain: DOMAIN.into(),
            account: ACCOUNT.into(),
            scopes: [SCOPE.to_string()].into(),
        })
    }

    /// The code library the home store holds, as runs are offered it. A
    /// home with no store, or a store with no snapshot, offers nothing; a
    /// store that is there and cannot be opened is an error for the caller
    /// to say, because it may hold a library the run then goes without.
    pub fn library(home: &Path) -> Result<Option<crate::tool::library::Offering>> {
        Ok(folded_library(home)?.offering())
    }

    /// Replay needs the derived tier and gloss even for retired functions.
    pub fn folded_library(home: &Path) -> Result<crate::tool::library::Library> {
        match super::store(home) {
            Store::Absent => Ok(Default::default()),
            Store::Whole => {
                let memory = SessionMemory::open_for_recovery(&request(home)?)?;
                Ok(crate::tool::library::fold(memory.library_kept()?))
            }
            Store::Partial | Store::Unreadable => {
                anyhow::bail!("the memory store is there and cannot be opened")
            }
        }
    }

    /// Forget a session in the home store: its records and the
    /// authority's files for it. A home with no store holds nothing; a
    /// store that is there and cannot be opened is an error, never an
    /// empty answer, because it may hold the session.
    pub fn forget_session(home: &Path, session: &str) -> Result<usize> {
        match super::store(home) {
            Store::Absent => Ok(0),
            Store::Whole => {
                let memory = SessionMemory::open_for_recovery(&request(home)?)?;
                let done = memory.forget_session(session)?;
                Ok(done.records + done.files)
            }
            Store::Partial | Store::Unreadable => anyhow::bail!(
                "the memory store under {} is not whole, so what it holds of this \
                 session could not be removed",
                super::db(home).display()
            ),
        }
    }

    /// Create the home store: its private directories, a fresh key, the
    /// encrypted database and the authority. Refuses a home that already
    /// holds any of the three, whole or partial — a second `init` must never
    /// replace a key.
    pub fn initialize(home: &Path) -> Result<SessionMemoryRequest> {
        let request = request(home)?;
        // By the link, as `store` reads: a dangling symlink is something
        // here, and `init` refuses it rather than removing what it did not
        // make. An error other than absence is the caller's to see.
        for path in [&request.db, &request.key_file, &request.authority] {
            ensure!(
                super::entry(path)
                    .with_context(|| format!("reading {}", path.display()))?
                    .is_none(),
                "{} already exists — the home store is initialized once, and a \
                 partial one is repaired by hand, never built over",
                path.display()
            );
        }
        for directory in [
            request
                .authority
                .parent()
                .expect("the memory directory")
                .to_path_buf(),
            request
                .db
                .parent()
                .expect("a store directory")
                .to_path_buf(),
            request
                .key_file
                .parent()
                .expect("a key directory")
                .to_path_buf(),
        ] {
            if !directory.is_dir() {
                std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(&directory)
                    .with_context(|| format!("creating {}", directory.display()))?;
            }
        }
        // Every path was just proved absent, so a failure past this point
        // can only have left this call's own leftovers — a key written before
        // the database could be made, say. Take them back: a half-made store
        // is one `init` itself would then refuse.
        if let Err(error) = SessionMemory::initialize(&request) {
            let _ = std::fs::remove_file(&request.db);
            let _ = std::fs::remove_file(&request.key_file);
            let _ = std::fs::remove_dir_all(&request.authority);
            return Err(error);
        }
        Ok(request)
    }
}

#[cfg(feature = "memory-prototype")]
pub use open::{folded_library, forget_session, initialize, library, request};

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch directory removed when the test ends.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Scratch {
            let dir = std::env::temp_dir().join(format!("mecha-memhome-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(feature = "memory-prototype")]
    #[tokio::test]
    async fn task_memory_seed_arms_recall_but_the_same_run_prompt_stays_local() {
        use crate::{
            agent::Taint,
            jobs,
            memory_session::{SessionMemory, SessionMemoryStatus},
            message::{Block, Message},
            session::{Record, RunConfig, Session, SessionKind, SessionMeta},
            tool::ToolCtx,
        };
        use serde_json::{json, Value};

        for (kind, outside) in [(SessionKind::Run, false), (SessionKind::Task, true)] {
            let scratch = Scratch::new();
            let home = scratch.0.canonicalize().unwrap();
            let workspace = home.join("work");
            std::fs::create_dir(&workspace).unwrap();
            let request = initialize(&home).unwrap();
            let memory = SessionMemory::open(&request, &workspace).unwrap();
            let goal: crate::goal::GoalRef = "task:task-1".parse().unwrap();
            let begin = |kind, prompt: &str| {
                let session = Session::create(
                    &home.join("sessions"),
                    SessionMeta {
                        id: Session::new_id(),
                        created_at: chrono::Utc::now(),
                        provider: "fixture".into(),
                        model: "fixture".into(),
                        workspace: workspace.clone(),
                        title: None,
                        kind: Some(kind),
                    },
                )
                .unwrap();
                session
                    .append(&Record::GoalAnchor {
                        goal: Some(goal.clone()),
                    })
                    .unwrap();
                let run = memory.begin(&session, prompt, &goal).unwrap();
                session
                    .append(&Record::Config(RunConfig {
                        workspace: workspace.clone(),
                        tools: vec!["goal_context".into()],
                        ..Default::default()
                    }))
                    .unwrap();
                session
                    .append(&Record::Message(Message::user(prompt)))
                    .unwrap();
                (session, run)
            };
            let (session, run) = begin(kind, "Count the gaskets");
            if kind == SessionKind::Task {
                // The task kept the builtin. It has no tracked attempt.
                session
                    .append(&Record::Message(Message::assistant(vec![Block::ToolUse {
                        id: "check".into(),
                        name: "goal_context".into(),
                        input: json!({}),
                    }])))
                    .unwrap();
                let mut answer = Message::user("");
                answer.content = vec![Block::ToolResult {
                    tool_use_id: "check".into(),
                    content: "task:task-1".into(),
                    is_error: false,
                }];
                answer.tool_provenance.insert("check".into(), false);
                session.append(&Record::Message(answer)).unwrap();
            }
            session
                .append(&Record::Message(Message::assistant(vec![Block::text(
                    "Three.",
                )])))
                .unwrap();
            session
                .append(&Record::Taint(Taint {
                    private: outside,
                    untrusted: false,
                }))
                .unwrap();
            session
                .append(&Record::Outcome(Default::default()))
                .unwrap();
            assert_eq!(memory.finish(&run).status, SessionMemoryStatus::Retained);
            let seal: Value = serde_json::from_slice(
                &std::fs::read(request.authority.join(format!("{}.seal", run.run_id()))).unwrap(),
            )
            .unwrap();
            let passages = seal["payload"]["originals"].as_array().unwrap();
            assert_eq!(passages[0]["kind"], "UserRequest");
            assert_eq!(passages[0]["external"], outside);
            assert_eq!(passages.last().unwrap()["external"], outside);
            if kind == SessionKind::Task {
                assert_eq!(passages[1]["external"], true);
                assert_eq!(passages[2]["kind"], "ToolResult");
                assert_eq!(passages[2]["external"], false);
            }

            // Abandoning a task removes only its own incomplete recording,
            // including the tracked reader's input and result.
            let files = || {
                std::fs::read_dir(&request.authority)
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name())
                    .collect::<std::collections::BTreeSet<_>>()
            };
            let sealed = files();
            memory.abandon_unsealed(&run).unwrap();
            assert_eq!(files(), sealed);
            let (_, later) = begin(SessionKind::Task, "Check the crates");
            let tool = memory.goal_memory(&later).unwrap();
            let ctx = ToolCtx::default().with_workspace(workspace);
            let out = tool
                .call(json!({"memory":{"query":"gaskets"}}), &ctx)
                .await
                .unwrap();
            assert!(
                !out.is_error && out.content.contains("Count the gaskets"),
                "{}",
                out.content
            );
            let mut taint = Taint::default();
            jobs::arm(
                &out,
                &jobs::Terms {
                    caps: Some(tool.capabilities()),
                    ..Default::default()
                },
                &mut taint,
            );
            assert!(taint.private);
            assert_eq!(taint.untrusted, outside);
            assert!(request
                .authority
                .join(format!("{}.result-0", later.run_id()))
                .exists());
            memory.abandon_unsealed(&later).unwrap();
            assert_eq!(files(), sealed);
            assert!(tool.call(json!({}), &ctx).await.is_err());
            assert_eq!(
                memory.retry(run.run_id()).status,
                SessionMemoryStatus::Retained
            );
        }
    }

    #[test]
    fn the_three_paths_never_contain_one_another() {
        let home = Path::new("/h/.mecha");
        let (db, key, authority) = (db(home), key_file(home), authority(home));
        let store = db.parent().unwrap();
        assert!(!key.starts_with(store) && !key.starts_with(&authority));
        assert!(!db.starts_with(&authority) && !authority.starts_with(store));
        assert!(db.ends_with(".mecha/memory/store/agent.memory-prototype.sqlite"));
    }

    #[test]
    fn a_partial_store_is_not_initialized() {
        let scratch = Scratch::new();
        let home = scratch.0.as_path();
        assert_eq!(store(home), Store::Absent);
        for file in [db(home), key_file(home)] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, b"x").unwrap();
            assert!(!initialized(home));
        }
        std::fs::create_dir_all(authority(home)).unwrap();
        std::fs::write(authority(home).join("identity"), b"x").unwrap();
        assert!(initialized(home));
        // Relocated and left behind as a link: every opener refuses it, so
        // the row must not call it a store.
        let moved = home.join("moved.key");
        std::fs::rename(key_file(home), &moved).unwrap();
        std::os::unix::fs::symlink(&moved, key_file(home)).unwrap();
        assert_eq!(store(home), Store::Partial);
        // The same for the authority directory, whose identity file would
        // still be found through the link.
        std::fs::remove_file(key_file(home)).unwrap();
        std::fs::rename(&moved, key_file(home)).unwrap();
        assert_eq!(store(home), Store::Whole);
        let relocated = home.join("authority-elsewhere");
        std::fs::rename(authority(home), &relocated).unwrap();
        std::os::unix::fs::symlink(&relocated, authority(home)).unwrap();
        assert_eq!(store(home), Store::Partial);
    }

    /// Unreadable is its own answer, never an empty home: a directory the
    /// owner cannot search hides whether anything is in it.
    #[test]
    fn a_store_that_cannot_be_read_is_not_an_absent_one() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new();
        let home = scratch.0.as_path();
        std::fs::create_dir_all(dir(home).join("store")).unwrap();
        std::fs::write(db(home), b"x").unwrap();
        let locked = dir(home).join("store");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads through any mode; the assertion means something only
        // where the lock holds.
        let holds = std::fs::symlink_metadata(db(home)).is_err();
        let read = store(home);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        if holds {
            assert_eq!(read, Store::Unreadable);
        }
    }

    /// The whole path, on a home spelled as the real one is: `init` makes a
    /// store the session API opens, and a second `init` refuses. The home is
    /// this process's (`MECHA_HOME`, under the guard's lock), because that is
    /// the only home whose store the session layer admits — and the same
    /// request against a home that is not this process's is refused.
    #[cfg(feature = "memory-prototype")]
    #[test]
    fn init_makes_a_store_under_this_process_s_home_that_opens_and_is_made_once() {
        use crate::memory_session::SessionMemory;
        let guard = crate::work::tests::HomeGuard::new();
        let root = guard.dir().canonicalize().unwrap();
        let home = root.join(".mecha");
        std::fs::create_dir(&home).unwrap();
        let workspace = root.join("work");
        std::fs::create_dir(&workspace).unwrap();

        // Not this process's home yet: the spelling alone admits nothing,
        // and the refused attempt leaves no half-made store behind.
        let refused = initialize(&home).unwrap_err();
        assert!(
            format!("{refused:#}").contains("live Mecha directories"),
            "{refused:#}"
        );
        assert_eq!(store(&home), Store::Absent);

        std::env::set_var("MECHA_HOME", &home);
        let request = initialize(&home).unwrap();
        assert!(initialized(&home));
        assert_eq!(request, super::request(&home).unwrap());
        SessionMemory::open(&request, &workspace).unwrap();
        SessionMemory::open_for_recovery(&request).unwrap();

        // Forgetting a session reaches this store by the home alone.
        let episode = crate::tool::episodes::Episode {
            session: "s1".into(),
            call: "a".into(),
            tool: "gate_open".into(),
            failed_input: "{}".into(),
            errors: vec!["E9".into()],
            read_between: vec![],
            fixed_input: None,
            external: false,
            asked: None,
            concluded: None,
            relied_on: vec![],
            judged: None,
            did: vec![],
            seen: 1,
        };
        let memory = SessionMemory::open_for_recovery(&request).unwrap();
        memory
            .retain_episodes(std::slice::from_ref(&episode))
            .unwrap();
        assert_eq!(forget_session(&home, "s1").unwrap(), 1);
        assert_eq!(memory.episodes().unwrap().0, vec![]);
        assert_eq!(forget_session(&home, "s1").unwrap(), 0);

        // And the session forget walk asks it: a conversation the store
        // holds an episode of is purged there with the rest.
        struct NoGraph;
        impl crate::forget::GraphRedactor for NoGraph {
            fn redact_session(&self, _: &str) -> anyhow::Result<crate::forget::GraphOutcome> {
                Ok(crate::forget::GraphOutcome::Absent)
            }
        }
        let roots = crate::forget::Roots::under(&home);
        let id = "20261207T120000-0badcafe";
        crate::session::Session::create(
            &roots.sessions,
            crate::session::SessionMeta {
                id: id.into(),
                created_at: chrono::Utc::now(),
                provider: "scripted".into(),
                model: "m".into(),
                workspace: workspace.clone(),
                title: None,
                kind: Some(crate::session::SessionKind::Web),
            },
        )
        .unwrap();
        let mut walked = episode.clone();
        walked.session = id.into();
        memory.retain_episodes(&[walked]).unwrap();
        let report = crate::forget::forget(&roots, id, &NoGraph).unwrap();
        assert!(
            report.removed.contains(&("memory".to_string(), 1)),
            "{report:?}"
        );
        assert_eq!(memory.episodes().unwrap().0, vec![]);

        // A manifest cannot claim the home store's database with a key and
        // authority of its own: the admission is for the whole home request.
        let foreign = root.join("foreign");
        std::fs::create_dir(&foreign).unwrap();
        std::fs::set_permissions(
            &foreign,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let mut claim = request.clone();
        claim.key_file = foreign.join("k.key");
        claim.authority = foreign.join("authority");
        std::fs::rename(db(&home), root.join("aside.sqlite")).unwrap();
        let refused = SessionMemory::initialize(&claim).unwrap_err();
        assert!(
            format!("{refused:#}").contains("live Mecha directories"),
            "{refused:#}"
        );
        assert!(!db(&home).exists());
        std::fs::rename(root.join("aside.sqlite"), db(&home)).unwrap();

        // A dangling link where the key would go is something there: `init`
        // refuses it and leaves it, where following the link read it as
        // absent and the failed attempt then removed it.
        let other = root.join("other-home").join(".mecha");
        std::fs::create_dir_all(dir(&other).join("key")).unwrap();
        std::os::unix::fs::symlink(root.join("nowhere"), key_file(&other)).unwrap();
        std::env::set_var("MECHA_HOME", &other);
        assert_eq!(store(&other), Store::Partial);
        let refused = initialize(&other).unwrap_err().to_string();
        assert!(refused.contains("already exists"), "{refused}");
        assert!(std::fs::symlink_metadata(key_file(&other)).is_ok());
        std::env::set_var("MECHA_HOME", &home);

        let key = std::fs::read(key_file(&home)).unwrap();
        let again = initialize(&home).unwrap_err().to_string();
        assert!(again.contains("already exists"), "{again}");
        assert_eq!(std::fs::read(key_file(&home)).unwrap(), key);
    }
}
