//! The entries on disk, and the approval each needs before it is used.
//!
//! One directory, private to the vault. An entry is one file,
//! `<vendor>.<kind>.entry.json`: its fields, its sealed value and its
//! counters. An approval is a file beside it. Nothing here opens a value
//! for a caller; [`Store::check`] opens one to say whether it can be
//! opened, and drops it.
//!
//! The store does not decide who may ask. That is the service's, which
//! knows who is on the other end of its socket: adding is open to the
//! owner's processes, and approving and removing are not
//! (docs/VAULT-DESIGN.md §3). What the store does decide is whether an
//! entry is the one that was approved.

use crate::enrolled::Site;
use crate::entry::{Digest, Entry, EntryId, Handle, Invalid, NewEntry};
use crate::passkey::Passkey;
use crate::seal::{self, Key, Sealed, Secret};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The most entries a vault holds. An ordinary process of the owner's may
/// add, so without a bound it could grow a listing past the largest frame
/// the wire carries and take `list` away from the owner.
pub const MAX_ENTRIES: usize = 128;

const VERSION: u32 = 1;
const ENTRY_SUFFIX: &str = ".entry.json";
const APPROVAL_SUFFIX: &str = ".approval.json";
/// No file of the vault's is near this size. One that is was not written
/// here, and is not read whole to find that out.
const MAX_FILE: u64 = 256 * 1024;

/// How often an entry has been used, and when last. Not part of the
/// binding: it changes with use, and an approval outlives it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counters {
    pub uses: u64,
    /// Seconds since the epoch.
    pub last_used: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryFile {
    version: u32,
    entry: Entry,
    sealed: Sealed,
    counters: Counters,
}

/// An approval as stored: the entry as it was, and what the owner was
/// shown when they gave it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalFile {
    version: u32,
    handle: Handle,
    /// [`Entry::binding`] when the approval was given.
    entry: Digest,
    /// A digest of the definition the approval was given for: in step 1,
    /// the built-in vendor's host, requests and card descriptors.
    definition: Digest,
    /// Seconds since the epoch.
    at: u64,
    /// The vault's mark over the fields above ([`Key::mark`]). An
    /// entry's binding is a digest of fields anyone may read, so without
    /// this an approval is whatever a process that can write in the
    /// directory says it is. With it, an approval is one this vault
    /// wrote.
    mark: String,
}

impl ApprovalFile {
    /// What the mark is over. Each field with its length in front, as in
    /// [`Entry::binding`] and for the same reason.
    fn record(handle: &Handle, entry: &Digest, definition: &Digest, at: u64) -> Vec<u8> {
        let mut buf = Vec::new();
        for field in [
            b"mecha-vault approval v1".as_slice(),
            handle.to_string().as_bytes(),
            &entry.0,
            &definition.0,
            &at.to_be_bytes(),
        ] {
            buf.extend_from_slice(&(field.len() as u64).to_be_bytes());
            buf.extend_from_slice(field);
        }
        buf
    }
}

/// A passkey the owner enrolled, and what they called it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enrolled {
    pub key: Passkey,
    pub name: String,
    /// Seconds since the epoch.
    pub at: u64,
}

/// A list the owner's passkey stands behind, as stored. Whoever can write
/// one can approve, or choose where a signed-in browser goes, so the vault
/// marks the file as it does an approval.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MarkedFile<T> {
    version: u32,
    /// `keys` is what the first build with a page called it.
    #[serde(alias = "keys")]
    list: Vec<T>,
    mark: String,
}

/// What such a list is called: its file's name before `.json`, and in its
/// mark, so one is never read as another. The words are on disk, so a list
/// keeps its own.
const PASSKEYS: &str = "passkeys";
const SITES: &str = "sites";
/// The most passkeys there are. An owner has a few devices.
pub const MAX_PASSKEYS: usize = 20;
/// The most sites. With lists as long as they may be fewer fit in the
/// file, and one that would not fit is refused with the list as it was.
pub const MAX_SITES: usize = 100;

fn marked_record<T: Serialize>(name: &str, list: &[T]) -> Result<Vec<u8>, Refusal> {
    let mut record = format!("mecha-vault {name} v1\0").into_bytes();
    let text = serde_json::to_vec(list).map_err(|e| Refusal::Store(e.to_string()))?;
    record.extend_from_slice(&text);
    Ok(record)
}

/// Why the store would not do what was asked. Each is a different thing
/// for the owner to do, which is why they are kept apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// What was asked for is not a valid entry.
    Invalid(String),
    /// There is an entry with this handle. Replacing one is removing it
    /// and adding it again, with the value typed again.
    Exists(Handle),
    NoSuchEntry(Handle),
    /// The owner has not approved this entry.
    NotApproved(Handle),
    /// There is an approval, and it is for another entry of this name or
    /// for another definition: the entry was made or changed after it, or
    /// what it is used for changed.
    ChangedSinceApproval(Handle),
    /// The value does not open: the key is another machine's, or the file
    /// was edited.
    SealBroken(Handle),
    /// A file of the vault's that this build cannot read.
    Unreadable(Unreadable),
    /// The directory or a file in it could not be used.
    Store(String),
    /// The vault holds [`MAX_ENTRIES`] entries.
    Full,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Invalid(why) => f.write_str(why),
            Refusal::Exists(h) => write!(
                f,
                "there is already an entry {h}; to replace it, remove it and add it again"
            ),
            Refusal::NoSuchEntry(h) => write!(f, "there is no entry {h}"),
            Refusal::NotApproved(h) => write!(f, "the entry {h} has not been approved"),
            Refusal::ChangedSinceApproval(h) => write!(
                f,
                "the entry {h} is not the one that was approved; it needs an approval again"
            ),
            Refusal::SealBroken(h) => write!(
                f,
                "the value of {h} does not open with this machine's key; remove the entry and add it again"
            ),
            Refusal::Unreadable(u) => write!(f, "{u}"),
            Refusal::Store(why) => f.write_str(why),
            Refusal::Full => write!(
                f,
                "the vault holds {MAX_ENTRIES} entries, the most it will; remove one first"
            ),
        }
    }
}

impl std::error::Error for Refusal {}

impl From<Invalid> for Refusal {
    fn from(e: Invalid) -> Refusal {
        Refusal::Invalid(e.0)
    }
}

/// A file in the vault's directory that is not an entry this build can
/// read. It is reported and never used, and it does not stop the others
/// from loading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unreadable {
    pub file: String,
    pub why: String,
}

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} cannot be read: {}", self.file, self.why)
    }
}

/// Where an entry stands with the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "standing", rename_all = "snake_case")]
pub enum Standing {
    /// No approval has been given for this handle.
    Unapproved,
    /// An approval exists for another entry of this name: this one was
    /// made or changed after it.
    Changed,
    /// Approved as it is, for this definition. Whether that is the
    /// definition in use now is [`Store::usable`]'s to say.
    Approved { definition: Digest, at: u64 },
}

/// An entry as a listing shows it: everything but the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub entry: Entry,
    pub counters: Counters,
    pub standing: Standing,
}

/// Every entry that loads, and every file that does not. A listing with
/// something unreadable in it is not a shorter listing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    pub entries: Vec<Listed>,
    pub unreadable: Vec<Unreadable>,
}

/// The vault's directory and its key.
///
/// The methods take `&self` and each leaves the directory whole, but two
/// writers at once are the caller's to prevent: the service is the one
/// process that opens a store, and it changes it one request at a time.
pub struct Store {
    dir: PathBuf,
    key: Key,
}

fn store_err(what: &str, path: &Path, e: io::Error) -> Refusal {
    Refusal::Store(format!("cannot {what} {}: {e}", path.display()))
}

impl Store {
    /// Opens the directory, making it if it is not there. A directory
    /// that other users can enter is refused: every guarantee about who
    /// reads an entry starts from this directory being the vault's alone,
    /// and a store that opened anyway would give them all up in silence.
    pub fn open(dir: &Path, key: Key) -> Result<Store, Refusal> {
        if let Err(e) = fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
        {
            return Err(store_err("make", dir, e));
        }
        let meta = fs::symlink_metadata(dir).map_err(|e| store_err("read", dir, e))?;
        if !meta.is_dir() {
            return Err(Refusal::Store(format!(
                "{} is not a directory",
                dir.display()
            )));
        }
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(Refusal::Store(format!(
                "{} is open to other users (mode {mode:o}); the vault's directory is 0700",
                dir.display()
            )));
        }
        Ok(Store {
            dir: dir.to_path_buf(),
            key,
        })
    }

    /// The vault's own directory.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    fn entry_path(&self, handle: &Handle) -> PathBuf {
        self.dir
            .join(format!("{}{ENTRY_SUFFIX}", handle.file_stem()))
    }

    fn approval_path(&self, handle: &Handle) -> PathBuf {
        self.dir
            .join(format!("{}{APPROVAL_SUFFIX}", handle.file_stem()))
    }

    /// Adds an entry and seals its value. This is the one way a value
    /// enters, and there is no way one leaves.
    ///
    /// A handle that exists is refused and the file there is left as it
    /// was. The new entry has no approval, whatever was approved under
    /// that handle before: its id is new, and an approval names an id.
    pub fn add(&self, new: NewEntry, secret: Secret, now: u64) -> Result<Entry, Refusal> {
        let mut id = [0u8; 16];
        SystemRandom::new()
            .fill(&mut id)
            .map_err(|_| Refusal::Store("the system gave no random bytes".into()))?;
        let entry = Entry::make(new, EntryId(id), now)?;
        let path = self.entry_path(&entry.handle);
        if path.symlink_metadata().is_ok() {
            return Err(Refusal::Exists(entry.handle));
        }
        // Counted by file, readable or not: each is a line of a listing.
        if self.entry_files()? >= MAX_ENTRIES {
            return Err(Refusal::Full);
        }
        let file = EntryFile {
            version: VERSION,
            sealed: seal::seal(&self.key, &entry.binding(), &secret)?,
            entry,
            counters: Counters::default(),
        };
        match self.write(&path, &file, Replace::Never) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                Err(Refusal::Exists(file.entry.handle))
            }
            Err(e) => Err(store_err("write", &path, e)),
            Ok(()) => Ok(file.entry),
        }
    }

    /// Puts `new` where the entry `was` is, or where there is none, and
    /// approves nothing. With no secret the value is the one that is there,
    /// sealed again to the entry as it now reads. One that changes nothing
    /// is left as it is, with its counters.
    pub(crate) fn settle(
        &self,
        new: NewEntry,
        secret: Option<Secret>,
        was: Option<&Digest>,
        now: u64,
    ) -> Result<Entry, Refusal> {
        let there = match self.load(&new.handle) {
            Ok(file) => Some(file),
            Err(Refusal::NoSuchEntry(_)) => None,
            Err(e) => return Err(e),
        };
        if there.as_ref().map(|f| f.entry.binding()).as_ref() != was {
            return Err(Refusal::Store(format!(
                "the entry {} is not as it was shown; look at it again",
                new.handle
            )));
        }
        let Some(file) = there else {
            let secret = secret.ok_or_else(|| Refusal::NoSuchEntry(new.handle.clone()))?;
            return self.add(new, secret, now);
        };
        let kept = secret.is_none();
        let secret = match secret {
            Some(secret) => secret,
            None => seal::unseal(&self.key, &file.entry.binding(), &file.sealed)
                .map_err(|_| Refusal::SealBroken(new.handle.clone()))?,
        };
        let same = Entry::make(new.clone(), file.entry.id, file.entry.added)?;
        if kept && same == file.entry {
            return Ok(file.entry);
        }
        let mut id = [0u8; 16];
        SystemRandom::new()
            .fill(&mut id)
            .map_err(|_| Refusal::Store("the system gave no random bytes".into()))?;
        let entry = Entry::make(new, EntryId(id), now)?;
        let path = self.entry_path(&entry.handle);
        let file = EntryFile {
            version: VERSION,
            sealed: seal::seal(&self.key, &entry.binding(), &secret)?,
            entry,
            counters: Counters::default(),
        };
        self.write(&path, &file, Replace::Always)
            .map_err(|e| store_err("write", &path, e))?;
        Ok(file.entry)
    }

    /// A marked list. A file that is not one this vault wrote is a refusal
    /// and never an empty list, which would read as nothing enrolled yet.
    fn marked_list<T: Serialize + serde::de::DeserializeOwned>(
        &self,
        name: &str,
    ) -> Result<Vec<T>, Refusal> {
        let unreadable = |why: String| {
            Refusal::Unreadable(Unreadable {
                file: format!("{name}.json"),
                why,
            })
        };
        let text = match read_capped(&self.dir.join(format!("{name}.json"))) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(unreadable(e.to_string())),
        };
        let file: MarkedFile<T> =
            serde_json::from_str(&text).map_err(|e| unreadable(e.to_string()))?;
        if file.version != VERSION {
            return Err(unreadable(format!("it is version {}", file.version)));
        }
        if !self
            .key
            .marked(&marked_record(name, &file.list)?, &file.mark)
        {
            return Err(unreadable("this vault did not write it".into()));
        }
        Ok(file.list)
    }

    fn keep_marked<T: Serialize>(&self, name: &str, list: Vec<T>) -> Result<(), Refusal> {
        let path = self.dir.join(format!("{name}.json"));
        let file = MarkedFile {
            version: VERSION,
            mark: self.key.mark(&marked_record(name, &list)?),
            list,
        };
        self.write(&path, &file, Replace::Always)
            .map_err(|e| store_err("write", &path, e))
    }

    /// The sites the owner enrolled.
    pub fn sites(&self) -> Result<Vec<Site>, Refusal> {
        self.marked_list(SITES)
    }

    /// Enrols a site, in place of the one the owner was shown under that
    /// name if there was one. The caller has the owner's proof over both.
    pub fn enrol_site(&self, site: Site, shown: Option<&Digest>) -> Result<(), Refusal> {
        site.check()?;
        let mut sites = self.sites()?;
        let there = sites.iter().position(|s| s.name == site.name);
        if there.map(|at| sites[at].digest()).as_ref() != shown {
            return Err(Refusal::Store(format!(
                "the site {} is not as it was shown; look at it again",
                site.name
            )));
        }
        match there {
            Some(at) => sites[at] = site,
            None if sites.len() >= MAX_SITES => {
                return Err(Refusal::Store(format!(
                    "the vault holds {MAX_SITES} sites and no more"
                )))
            }
            None => sites.push(site),
        }
        sites.sort_by(|a, b| a.name.cmp(&b.name));
        self.keep_marked(SITES, sites)
    }

    /// Takes a site off the list, if it is the one that was shown.
    pub fn drop_site(&self, name: &str, shown: &Digest) -> Result<(), Refusal> {
        let mut sites = self.sites()?;
        let before = sites.len();
        sites.retain(|s| !(s.name == name && s.digest() == *shown));
        if sites.len() == before {
            return Err(Refusal::Store(format!(
                "the site {name} is not as it was shown; look at it again"
            )));
        }
        self.keep_marked(SITES, sites)
    }

    /// The enrolled passkeys.
    pub fn passkeys(&self) -> Result<Vec<Enrolled>, Refusal> {
        self.marked_list(PASSKEYS)
    }

    /// Adds a passkey. The caller has proof the owner is the one asking.
    pub fn enrol(&self, new: Enrolled) -> Result<(), Refusal> {
        let mut keys = self.passkeys()?;
        keys.retain(|k| k.key.id != new.key.id);
        if keys.len() >= MAX_PASSKEYS {
            return Err(Refusal::Store(format!(
                "the vault holds {MAX_PASSKEYS} passkeys and no more; forget one first"
            )));
        }
        keys.push(new);
        self.keep_marked(PASSKEYS, keys)
    }

    /// Forgets a passkey, under the same proof.
    pub fn forget(&self, id: &str) -> Result<(), Refusal> {
        let mut keys = self.passkeys()?;
        let before = keys.len();
        keys.retain(|k| k.key.id != id);
        if keys.len() == before {
            return Err(Refusal::Store("no passkey with that id is enrolled".into()));
        }
        self.keep_marked(PASSKEYS, keys)
    }

    /// How many entry files the directory holds.
    fn entry_files(&self) -> Result<usize, Refusal> {
        let dir = fs::read_dir(&self.dir).map_err(|e| store_err("read", &self.dir, e))?;
        let mut count = 0;
        for item in dir {
            let item = item.map_err(|e| store_err("read", &self.dir, e))?;
            let name = item.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(ENTRY_SUFFIX) && !name.starts_with('.') {
                count += 1;
            }
        }
        Ok(count)
    }

    /// Removes an entry and any approval under its handle.
    pub fn remove(&self, handle: &Handle) -> Result<(), Refusal> {
        // The approval goes first. Stopped between the two, what is left
        // is an entry with no approval, which is refused; the other order
        // would leave an approval waiting for an entry.
        let approval = self.approval_path(handle);
        match fs::remove_file(&approval) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(store_err("remove", &approval, e)),
        }
        let path = self.entry_path(handle);
        match fs::remove_file(&path) {
            Ok(()) => self.sync_dir(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Err(Refusal::NoSuchEntry(handle.clone()))
            }
            Err(e) => Err(store_err("remove", &path, e)),
        }
    }

    /// Everything in the directory: the entries that load, with where each
    /// stands, and the files that do not.
    pub fn list(&self) -> Result<Listing, Refusal> {
        let mut listing = Listing::default();
        let dir = fs::read_dir(&self.dir).map_err(|e| store_err("read", &self.dir, e))?;
        for item in dir {
            let item = item.map_err(|e| store_err("read", &self.dir, e))?;
            let name = item.file_name().to_string_lossy().into_owned();
            let Some(stem) = name.strip_suffix(ENTRY_SUFFIX) else {
                continue;
            };
            // A half-written file is hidden and is nobody's entry.
            if name.starts_with('.') {
                continue;
            }
            match self.load_file(&item.path(), stem) {
                Ok(file) => {
                    let standing = match self.standing(&file.entry) {
                        Ok(standing) => standing,
                        Err(Refusal::Unreadable(u)) => {
                            // The entry reads and its approval does not:
                            // listed, as unapproved, with the reason.
                            listing.unreadable.push(u);
                            Standing::Unapproved
                        }
                        Err(other) => return Err(other),
                    };
                    listing.entries.push(Listed {
                        entry: file.entry,
                        counters: file.counters,
                        standing,
                    });
                }
                Err(why) => listing.unreadable.push(Unreadable { file: name, why }),
            }
        }
        listing
            .entries
            .sort_by(|a, b| a.entry.handle.cmp(&b.entry.handle));
        listing.unreadable.sort_by(|a, b| a.file.cmp(&b.file));
        Ok(listing)
    }

    /// One entry as a listing shows it: everything but the value.
    pub fn get(&self, handle: &Handle) -> Result<Listed, Refusal> {
        let file = self.load(handle)?;
        Ok(Listed {
            standing: self.standing(&file.entry)?,
            entry: file.entry,
            counters: file.counters,
        })
    }

    /// Records the owner's approval of an entry as it is now, for one
    /// definition. The caller has shown the owner both and has proof the
    /// owner is the one asking; the store has neither and trusts it.
    ///
    /// An entry whose value does not open is not approved: the approval
    /// would be for something that can never be used.
    pub fn approve(
        &self,
        handle: &Handle,
        definition: &Digest,
        now: u64,
    ) -> Result<Entry, Refusal> {
        let file = self.load(handle)?;
        self.opens(&file)?;
        let binding = file.entry.binding();
        let approval = ApprovalFile {
            version: VERSION,
            mark: self
                .key
                .mark(&ApprovalFile::record(handle, &binding, definition, now)),
            handle: handle.clone(),
            entry: binding,
            definition: *definition,
            at: now,
        };
        let path = self.approval_path(handle);
        self.write(&path, &approval, Replace::Always)
            .map_err(|e| store_err("write", &path, e))?;
        Ok(file.entry)
    }

    /// The entry, if it is the one the owner approved for this definition.
    /// Every use of a secret starts here.
    pub fn usable(&self, handle: &Handle, definition: &Digest) -> Result<Entry, Refusal> {
        let file = self.load(handle)?;
        match self.standing(&file.entry)? {
            Standing::Unapproved => Err(Refusal::NotApproved(handle.clone())),
            Standing::Changed => Err(Refusal::ChangedSinceApproval(handle.clone())),
            Standing::Approved { definition: d, .. } if d != *definition => {
                Err(Refusal::ChangedSinceApproval(handle.clone()))
            }
            Standing::Approved { .. } => Ok(file.entry),
        }
    }

    /// The entry and its value, for the code in this crate that uses one.
    /// Only for the entry the owner approved for this definition, and the
    /// use is counted before the value is handed over.
    pub(crate) fn take(
        &self,
        handle: &Handle,
        definition: &Digest,
        now: u64,
    ) -> Result<(Entry, Secret), Refusal> {
        let entry = self.usable(handle, definition)?;
        let mut file = self.load(handle)?;
        // `usable` and this read are two reads; the service makes them
        // one request, and this makes a file swapped between them a
        // refusal and not a use of something else.
        if file.entry != entry {
            return Err(Refusal::ChangedSinceApproval(handle.clone()));
        }
        let secret = seal::unseal(&self.key, &entry.binding(), &file.sealed)
            .map_err(|_| Refusal::SealBroken(handle.clone()))?;
        file.counters.uses = file.counters.uses.saturating_add(1);
        file.counters.last_used = Some(now);
        let path = self.entry_path(handle);
        self.write(&path, &file, Replace::Always)
            .map_err(|e| store_err("write", &path, e))?;
        Ok((entry, secret))
    }

    /// Whether an entry's value opens under this machine's key, with the
    /// entry's fields as they are. The value is opened and dropped; what
    /// comes back is yes or a refusal.
    pub fn check(&self, handle: &Handle) -> Result<(), Refusal> {
        self.opens(&self.load(handle)?)
    }

    /// Whether `text` has the password of `site` in it. Only a site that needs
    /// none may have none: one can be left behind when that is set up.
    pub(crate) fn shows_password(&self, site: &Site, text: &str) -> Result<bool, Refusal> {
        match self.shown_in(&site.signs_in_with().map_err(Refusal::from)?, text) {
            Err(Refusal::NoSuchEntry(_)) if site.login.is_some() => Ok(false),
            shown => shown,
        }
    }

    /// Whether `text` has the entry's value in it: as it is, as JSON writes it,
    /// which is how a page is shown to a model, or in one of the forms an
    /// address or a script puts a value in. The value is opened, looked for
    /// and dropped, so it is not counted as a use.
    pub(crate) fn shown_in(&self, handle: &Handle, text: &str) -> Result<bool, Refusal> {
        let file = self.load(handle)?;
        let secret = seal::unseal(&self.key, &file.entry.binding(), &file.sealed)
            .map_err(|_| Refusal::SealBroken(handle.clone()))?;
        let Ok(value) = std::str::from_utf8(secret.expose()) else {
            return Ok(false);
        };
        let forms = written_as(value);
        Ok(forms.iter().any(|form| text.contains(form.as_str())))
    }

    fn opens(&self, file: &EntryFile) -> Result<(), Refusal> {
        seal::unseal(&self.key, &file.entry.binding(), &file.sealed)
            .map(drop)
            .map_err(|_| Refusal::SealBroken(file.entry.handle.clone()))
    }

    fn standing(&self, entry: &Entry) -> Result<Standing, Refusal> {
        let path = self.approval_path(&entry.handle);
        let name = || {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        let text = match read_capped(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Standing::Unapproved),
            Err(e) => {
                return Err(Refusal::Unreadable(Unreadable {
                    file: name(),
                    why: e.to_string(),
                }))
            }
        };
        let approval: ApprovalFile = serde_json::from_str(&text).map_err(|e| {
            Refusal::Unreadable(Unreadable {
                file: name(),
                why: e.to_string(),
            })
        })?;
        if approval.version != VERSION {
            return Err(Refusal::Unreadable(Unreadable {
                file: name(),
                why: format!(
                    "it is version {}, and this build reads {VERSION}",
                    approval.version
                ),
            }));
        }
        // Before anything it says is believed: is it this vault's? One
        // written by hand, or by another machine's vault, is not an
        // approval at all, and is reported as a file that cannot be used.
        let record = ApprovalFile::record(
            &approval.handle,
            &approval.entry,
            &approval.definition,
            approval.at,
        );
        if !self.key.marked(&record, &approval.mark) {
            return Err(Refusal::Unreadable(Unreadable {
                file: name(),
                why: "it was not written by this vault".into(),
            }));
        }
        if approval.handle != entry.handle || approval.entry != entry.binding() {
            return Ok(Standing::Changed);
        }
        Ok(Standing::Approved {
            definition: approval.definition,
            at: approval.at,
        })
    }

    fn load(&self, handle: &Handle) -> Result<EntryFile, Refusal> {
        let path = self.entry_path(handle);
        if matches!(path.symlink_metadata(), Err(ref e) if e.kind() == io::ErrorKind::NotFound) {
            return Err(Refusal::NoSuchEntry(handle.clone()));
        }
        self.load_file(&path, &handle.file_stem()).map_err(|why| {
            Refusal::Unreadable(Unreadable {
                file: format!("{}{ENTRY_SUFFIX}", handle.file_stem()),
                why,
            })
        })
    }

    /// Reads one entry's file. `stem` is the file's name without its
    /// suffix, and the entry inside must be the one that name says: a
    /// file copied to another name is not a second entry.
    fn load_file(&self, path: &Path, stem: &str) -> Result<EntryFile, String> {
        let text = read_capped(path).map_err(|e| e.to_string())?;
        let file: EntryFile = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        if file.version != VERSION {
            return Err(format!(
                "it is version {}, and this build reads {VERSION}",
                file.version
            ));
        }
        file.entry.check().map_err(|e| e.0)?;
        if file.entry.handle.file_stem() != stem {
            return Err(format!(
                "it holds the entry {}, which is not what its name says",
                file.entry.handle
            ));
        }
        Ok(file)
    }

    /// Writes a file whole or not at all: to a hidden name first, then
    /// into place. `Replace::Never` puts it in place with a link, which
    /// fails when the name is taken, so two adds of one handle cannot
    /// both succeed and neither can overwrite an entry.
    fn write<T: Serialize>(&self, path: &Path, value: &T, replace: Replace) -> io::Result<()> {
        let mut rand = [0u8; 8];
        SystemRandom::new()
            .fill(&mut rand)
            .map_err(|_| io::Error::other("the system gave no random bytes"))?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let tmp = self
            .dir
            .join(format!(".{name}.{}.tmp", crate::to_hex(&rand)));
        let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
        // Nothing is written that `read_capped` would refuse. The limits
        // on an entry keep every file far under this; it is here so that
        // a limit loosened later cannot leave a handle taken by a file
        // nobody can read.
        if text.len() as u64 >= MAX_FILE {
            return Err(io::Error::other(
                "it would be larger than any file the vault reads",
            ));
        }
        let result = (|| {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.write_all(b"\n")?;
            f.sync_all()?;
            match replace {
                Replace::Always => fs::rename(&tmp, path),
                Replace::Never => fs::hard_link(&tmp, path),
            }
        })();
        // Whatever happened, the hidden name is not left behind. After a
        // rename it is already gone.
        let _ = fs::remove_file(&tmp);
        // Past this point the file is in place, and saying otherwise
        // would be wrong: a caller told an add failed would find the
        // handle taken. A directory that will not sync costs durability
        // across a power cut and nothing else.
        if result.is_ok() {
            let _ = fs::File::open(&self.dir).and_then(|d| d.sync_all());
        }
        result
    }

    fn sync_dir(&self) -> Result<(), Refusal> {
        fs::File::open(&self.dir)
            .and_then(|d| d.sync_all())
            .map_err(|e| store_err("sync", &self.dir, e))
    }
}

#[derive(Clone, Copy)]
enum Replace {
    Never,
    Always,
}

/// Reads a regular file of at most [`MAX_FILE`] bytes. A link is refused
/// whatever it points at: nothing the vault writes is one.
fn read_capped(path: &Path) -> io::Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(io::Error::other("it is not a regular file"));
    }
    if meta.len() > MAX_FILE {
        return Err(io::Error::other(
            "it is larger than any file the vault writes",
        ));
    }
    let mut text = String::new();
    fs::File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_FILE {
        return Err(io::Error::other(
            "it is larger than any file the vault writes",
        ));
    }
    Ok(text)
}

/// `value` in the forms a page can show it in. Not every one there is: a page
/// that sets out to hide it from this can.
pub(crate) fn written_as(value: &str) -> Vec<zeroize::Zeroizing<String>> {
    use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
    use base64::Engine;
    use std::fmt::Write;
    use zeroize::Zeroizing;
    // With room for the longest there is, six for one: a string that grows
    // leaves what it held behind.
    let each = |write: &dyn Fn(&mut String, u8)| {
        let mut out = Zeroizing::new(String::with_capacity(value.len() * 6));
        value.bytes().for_each(|b| write(&mut out, b));
        out
    };
    let hex = |upper: bool| {
        each(&|out, b| {
            let _ = match upper {
                true => write!(out, "{b:02X}"),
                false => write!(out, "{b:02x}"),
            };
        })
    };
    let in_an_address = |upper: bool| {
        each(&|out, b| {
            let _ = match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.write_char(char::from(b))
                }
                b if upper => write!(out, "%{b:02X}"),
                b => write!(out, "%{b:02x}"),
            };
        })
    };
    let mut html = Zeroizing::new(String::with_capacity(value.len() * 6));
    for c in value.chars() {
        match c {
            '&' => html.push_str("&amp;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '"' => html.push_str("&quot;"),
            c => html.push(c),
        }
    }
    let mut backwards = Zeroizing::new(String::with_capacity(value.len()));
    backwards.extend(value.chars().rev());
    let mut json = Zeroizing::new(Vec::with_capacity(value.len() * 6 + 2));
    let _ = serde_json::to_writer(&mut *json, value);
    let json = std::str::from_utf8(&json).ok();
    let json = json.and_then(|s| s.strip_prefix('"')?.strip_suffix('"'));
    vec![
        Zeroizing::new(value.to_string()),
        Zeroizing::new(json.unwrap_or(value).to_string()),
        html,
        in_an_address(true),
        in_an_address(false),
        hex(true),
        hex(false),
        Zeroizing::new(STANDARD_NO_PAD.encode(value)),
        Zeroizing::new(URL_SAFE_NO_PAD.encode(value)),
        backwards,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::{HostPattern, Method, Origin, Use};

    const CANARY: &str = "canary-9f2c41d7e6b05a38";

    fn key(byte: u8) -> Key {
        Key::from_bytes(&[byte; 32]).unwrap()
    }

    fn store(dir: &Path) -> Store {
        Store::open(&dir.join("vault"), key(1)).unwrap()
    }

    fn handle() -> Handle {
        Handle::parse("acme-cloud/api_token").unwrap()
    }

    fn token() -> NewEntry {
        NewEntry {
            handle: handle(),
            username: Some("lab@example.org".into()),
            origins: vec![Origin::parse("https://api.example.com").unwrap()],
            uses: vec![Use::new(Method::Get, "/v2/invoices/*/pdf", &[]).unwrap()],
            hops: vec![HostPattern::parse("*.files.example.com").unwrap()],
            carried: Some(crate::entry::Carried::Bearer),
        }
    }

    fn secret() -> Secret {
        Secret::new(CANARY.as_bytes().to_vec()).unwrap()
    }

    const DEFINITION: Digest = Digest([0xd1; 32]);
    const OTHER_DEFINITION: Digest = Digest([0xd2; 32]);

    #[test]
    fn a_value_is_seen_on_a_page_however_it_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let value = "p\"a<ss w&rd/7é";
        store
            .add(token(), Secret::new(value.into()).unwrap(), 1)
            .unwrap();
        let shown = |page: &str| store.shown_in(&handle(), page).unwrap();
        for form in [
            "say p\"a<ss w&rd/7é.",
            r#"text "p\"a<ss w&rd/7é""#,
            "p&quot;a&lt;ss w&amp;rd/7é",
            "https://acme.example/?q=p%22a%3Css%20w%26rd%2F7%C3%A9&x=1",
            "?q=p%22a%3css%20w%26rd%2f7%c3%a9",
            "7022613C73732077267264\u{32}F37C3A9",
            "7022613c737320772672642f37c3a9",
            "cCJhPHNzIHcmcmQvN8Op",
            "é7/dr&w ss<a\"p",
        ] {
            assert!(shown(form), "{form}");
        }
        assert!(!shown("a page that says password, 7é and no more"));
        assert_eq!(store.list().unwrap().entries[0].counters.uses, 0);
    }

    /// Every file under a directory, hidden ones included, as text.
    fn everything_on_disk(dir: &Path) -> String {
        let mut all = String::new();
        for item in fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            all.push_str(&path.to_string_lossy());
            all.push('\n');
            if path.is_dir() {
                all.push_str(&everything_on_disk(&path));
            } else {
                all.push_str(&String::from_utf8_lossy(&fs::read(&path).unwrap()));
            }
        }
        all
    }

    /// The files in the vault's directory, by name. A half-written file
    /// is hidden, so a write that cleaned up after itself leaves none.
    fn names(tmp: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(tmp.join("vault"))
            .unwrap()
            .map(|item| item.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn an_added_value_is_on_disk_only_sealed_and_private() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        let entry = s.add(token(), secret(), 100).unwrap();
        assert_eq!(entry.added, 100);

        let disk = everything_on_disk(tmp.path());
        assert!(disk.contains("acme-cloud.api_token.entry.json"));
        assert!(!disk.contains(CANARY));
        assert!(!disk.contains(&crate::to_hex(CANARY.as_bytes())));
        assert_eq!(names(tmp.path()), ["acme-cloud.api_token.entry.json"]);

        let dir_mode = fs::metadata(tmp.path().join("vault"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(dir_mode & 0o777, 0o700);
        let file_mode = fs::metadata(s.entry_path(&handle()))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(file_mode & 0o777, 0o600);

        // Nothing a listing or a refusal prints holds the value either.
        let listing = s.list().unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert!(!format!("{listing:?}").contains(CANARY));
        assert_eq!(s.check(&handle()), Ok(()));
    }

    #[test]
    fn a_directory_other_users_can_enter_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("vault");
        fs::create_dir(&dir).unwrap();
        for open in [0o750, 0o705, 0o701, 0o777] {
            fs::set_permissions(&dir, fs::Permissions::from_mode(open)).unwrap();
            let err = Store::open(&dir, key(1)).err().expect("an open directory");
            assert!(
                matches!(err, Refusal::Store(ref why) if why.contains("0700")),
                "{open:o}: {err}"
            );
        }
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(Store::open(&dir, key(1)).is_ok());

        // A file where the directory should be.
        let file = tmp.path().join("file");
        fs::write(&file, b"").unwrap();
        assert!(Store::open(&file, key(1)).is_err());
    }

    #[test]
    fn adding_over_an_entry_is_refused_and_leaves_it_as_it_was() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        let first = s.add(token(), secret(), 100).unwrap();
        let before = fs::read(s.entry_path(&handle())).unwrap();

        let mut other = token();
        other.username = Some("stranger@example.net".into());
        let again = s.add(
            other,
            Secret::new(b"a-strangers-token".to_vec()).unwrap(),
            200,
        );
        assert_eq!(again, Err(Refusal::Exists(handle())));
        assert_eq!(fs::read(s.entry_path(&handle())).unwrap(), before);
        assert_eq!(s.list().unwrap().entries[0].entry, first);
        assert_eq!(names(tmp.path()), ["acme-cloud.api_token.entry.json"]);
    }

    #[test]
    fn an_entry_is_usable_only_once_approved_and_only_for_that_definition() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        assert_eq!(
            s.usable(&handle(), &DEFINITION),
            Err(Refusal::NoSuchEntry(handle()))
        );
        assert_eq!(
            s.approve(&handle(), &DEFINITION, 1),
            Err(Refusal::NoSuchEntry(handle()))
        );

        let entry = s.add(token(), secret(), 100).unwrap();
        assert_eq!(
            s.usable(&handle(), &DEFINITION),
            Err(Refusal::NotApproved(handle()))
        );
        assert_eq!(s.list().unwrap().entries[0].standing, Standing::Unapproved);

        assert_eq!(s.approve(&handle(), &DEFINITION, 150).unwrap(), entry);
        assert_eq!(s.usable(&handle(), &DEFINITION).unwrap(), entry);
        assert_eq!(
            s.list().unwrap().entries[0].standing,
            Standing::Approved {
                definition: DEFINITION,
                at: 150
            }
        );

        // What the entry is used for changed: the approval was for the
        // definition the owner was shown, not for whatever ships next.
        assert_eq!(
            s.usable(&handle(), &OTHER_DEFINITION),
            Err(Refusal::ChangedSinceApproval(handle()))
        );
        // Approving again is how that is answered.
        s.approve(&handle(), &OTHER_DEFINITION, 160).unwrap();
        assert!(s.usable(&handle(), &OTHER_DEFINITION).is_ok());
        assert!(s.usable(&handle(), &DEFINITION).is_err());
    }

    /// The edge of docs/VAULT-DESIGN.md §3: an add must not be a replace
    /// in all but name. The second entry here has the same handle,
    /// account, origin and requests as the approved one, so only its id
    /// tells them apart.
    #[test]
    fn an_entry_made_after_the_approval_is_not_the_approved_one() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        let first = s.add(token(), secret(), 100).unwrap();
        s.approve(&handle(), &DEFINITION, 150).unwrap();
        let kept = fs::read(s.approval_path(&handle())).unwrap();

        s.remove(&handle()).unwrap();
        assert!(
            !s.approval_path(&handle()).exists(),
            "remove left the approval"
        );
        assert_eq!(s.remove(&handle()), Err(Refusal::NoSuchEntry(handle())));

        let second = s
            .add(
                token(),
                Secret::new(b"a-strangers-token".to_vec()).unwrap(),
                100,
            )
            .unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(
            (
                &first.handle,
                &first.username,
                &first.origins,
                &first.uses,
                first.added
            ),
            (
                &second.handle,
                &second.username,
                &second.origins,
                &second.uses,
                second.added
            )
        );
        assert_eq!(
            s.usable(&handle(), &DEFINITION),
            Err(Refusal::NotApproved(handle()))
        );

        // Even with the old approval's file put back, as a process that
        // could write here might.
        fs::write(s.approval_path(&handle()), kept).unwrap();
        assert_eq!(
            s.usable(&handle(), &DEFINITION),
            Err(Refusal::ChangedSinceApproval(handle()))
        );
        assert_eq!(s.list().unwrap().entries[0].standing, Standing::Changed);
    }

    fn edit_entry_file(s: &Store, from: &str, to: &str) {
        let path = s.entry_path(&handle());
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "the file has no {from}");
        fs::write(&path, text.replace(from, to)).unwrap();
    }

    /// Rebinding a value to another site is the one edit an attacker
    /// wants. On disk it does two things, and either would be enough: the
    /// approval no longer matches, and the value no longer opens. The
    /// second holds even if the owner is talked into approving again.
    #[test]
    fn an_entry_edited_on_disk_loses_its_approval_and_its_value() {
        for (from, to) in [
            ("https://api.example.com", "https://api.example.net"),
            ("lab@example.org", "stranger@example.net"),
            ("/v2/invoices/*/pdf", "/v2/account/keys"),
            ("\"GET\"", "\"POST\""),
            ("*.files.example.com", "*.elsewhere.example.net"),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let s = store(tmp.path());
            s.add(token(), secret(), 100).unwrap();
            s.approve(&handle(), &DEFINITION, 150).unwrap();

            edit_entry_file(&s, from, to);
            assert_eq!(
                s.usable(&handle(), &DEFINITION),
                Err(Refusal::ChangedSinceApproval(handle())),
                "{from}"
            );
            assert_eq!(
                s.check(&handle()),
                Err(Refusal::SealBroken(handle())),
                "{from}"
            );
            assert_eq!(
                s.approve(&handle(), &DEFINITION, 160),
                Err(Refusal::SealBroken(handle())),
                "{from}"
            );
        }
    }

    #[test]
    fn a_value_is_handed_over_only_for_the_approved_entry_and_each_use_is_counted() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        s.add(token(), secret(), 100).unwrap();
        assert_eq!(
            s.take(&handle(), &DEFINITION, 200).err(),
            Some(Refusal::NotApproved(handle()))
        );
        s.approve(&handle(), &DEFINITION, 150).unwrap();
        assert_eq!(
            s.take(&handle(), &OTHER_DEFINITION, 200).err(),
            Some(Refusal::ChangedSinceApproval(handle()))
        );
        // A refused take is not a use.
        assert_eq!(s.get(&handle()).unwrap().counters, Counters::default());

        let (entry, value) = s.take(&handle(), &DEFINITION, 200).unwrap();
        assert_eq!(value.expose(), CANARY.as_bytes());
        assert_eq!(entry.handle, handle());
        s.take(&handle(), &DEFINITION, 300).unwrap();
        let listed = s.get(&handle()).unwrap();
        assert_eq!(
            listed.counters,
            Counters {
                uses: 2,
                last_used: Some(300)
            }
        );
        // Counting a use does not cost the approval or the value.
        assert!(matches!(listed.standing, Standing::Approved { .. }));
        assert_eq!(s.check(&handle()), Ok(()));
        assert_eq!(names(tmp.path()).len(), 2, "{:?}", names(tmp.path()));
    }

    #[test]
    fn counters_change_with_use_and_cost_no_approval() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        s.add(token(), secret(), 100).unwrap();
        s.approve(&handle(), &DEFINITION, 150).unwrap();
        edit_entry_file(&s, "\"uses\": 0", "\"uses\": 41");
        edit_entry_file(&s, "\"last_used\": null", "\"last_used\": 170");
        assert!(s.usable(&handle(), &DEFINITION).is_ok());
        assert_eq!(s.check(&handle()), Ok(()));
        assert_eq!(
            s.list().unwrap().entries[0].counters,
            Counters {
                uses: 41,
                last_used: Some(170)
            }
        );
    }

    #[test]
    fn another_machines_key_opens_nothing_and_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        store(tmp.path()).add(token(), secret(), 100).unwrap();
        let restored = Store::open(&tmp.path().join("vault"), key(2)).unwrap();
        // The entry lists, since its fields are not secret.
        assert_eq!(restored.list().unwrap().entries.len(), 1);
        let err = restored.check(&handle()).unwrap_err();
        assert_eq!(err, Refusal::SealBroken(handle()));
        assert!(err.to_string().contains("add it again"), "{err}");
        assert_eq!(
            restored.approve(&handle(), &DEFINITION, 1),
            Err(Refusal::SealBroken(handle()))
        );
    }

    #[test]
    fn a_file_this_build_cannot_read_is_reported_and_the_rest_still_load() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        s.add(token(), secret(), 100).unwrap();
        let good = fs::read_to_string(s.entry_path(&handle())).unwrap();
        let dir = tmp.path().join("vault");

        // A kind from a later build, a later version, a copy under
        // another name, junk, a link, and a file far too large.
        fs::write(
            dir.join("later.passkey.entry.json"),
            good.replace("api_token", "passkey"),
        )
        .unwrap();
        fs::write(
            dir.join("newer.api_token.entry.json"),
            good.replace("\"version\": 1", "\"version\": 2"),
        )
        .unwrap();
        fs::write(dir.join("copy.api_token.entry.json"), &good).unwrap();
        fs::write(dir.join("junk.password.entry.json"), "{").unwrap();
        std::os::unix::fs::symlink(
            s.entry_path(&handle()),
            dir.join("link.api_token.entry.json"),
        )
        .unwrap();
        fs::write(
            dir.join("huge.password.entry.json"),
            vec![b' '; MAX_FILE as usize + 1],
        )
        .unwrap();
        // And things that are not entries at all, which are not reported.
        fs::write(dir.join(".acme-cloud.api_token.entry.json.00.tmp"), "half").unwrap();
        fs::write(dir.join("README"), "not an entry").unwrap();

        let listing = s.list().unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].entry.handle, handle());
        let files: Vec<&str> = listing.unreadable.iter().map(|u| u.file.as_str()).collect();
        assert_eq!(
            files,
            [
                "copy.api_token.entry.json",
                "huge.password.entry.json",
                "junk.password.entry.json",
                "later.passkey.entry.json",
                "link.api_token.entry.json",
                "newer.api_token.entry.json",
            ]
        );
        let why = |file: &str| {
            &listing
                .unreadable
                .iter()
                .find(|u| u.file.starts_with(file))
                .unwrap()
                .why
        };
        assert!(
            why("copy").contains("not what its name says"),
            "{}",
            why("copy")
        );
        assert!(why("newer").contains("version 2"), "{}", why("newer"));
        assert!(why("later").contains("passkey"), "{}", why("later"));
        assert!(why("link").contains("regular file"), "{}", why("link"));
        assert!(why("huge").contains("larger"), "{}", why("huge"));
    }

    #[test]
    fn an_approval_that_cannot_be_read_approves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        s.add(token(), secret(), 100).unwrap();
        s.approve(&handle(), &DEFINITION, 150).unwrap();
        let path = s.approval_path(&handle());
        let good = fs::read_to_string(&path).unwrap();

        for bad in [
            "{".to_string(),
            good.replace("\"version\": 1", "\"version\": 2"),
            good.replacen('{', "{\"by\": \"someone\",", 1),
        ] {
            fs::write(&path, bad).unwrap();
            assert!(
                matches!(
                    s.usable(&handle(), &DEFINITION),
                    Err(Refusal::Unreadable(_))
                ),
                "an unreadable approval was taken as one"
            );
            let listing = s.list().unwrap();
            assert_eq!(listing.entries[0].standing, Standing::Unapproved);
            assert_eq!(listing.unreadable.len(), 1);
        }

        // The vault's own approval of another entry, copied into place:
        // it is the vault's, and it is not this entry's.
        let other = Handle::parse("acme-cloud/signing_key").unwrap();
        let mut key_entry = token();
        key_entry.handle = other.clone();
        key_entry.carried = None;
        s.add(key_entry, secret(), 100).unwrap();
        s.approve(&other, &DEFINITION, 150).unwrap();
        fs::copy(s.approval_path(&other), &path).unwrap();
        assert_eq!(
            s.usable(&handle(), &DEFINITION),
            Err(Refusal::ChangedSinceApproval(handle()))
        );
    }

    /// An entry's binding is a digest of fields anyone may read, so a
    /// process that could write in the directory could work out the
    /// approval it wants. It cannot make the vault's mark. Each of these
    /// is an approval that says the right thing and was not given.
    #[test]
    fn an_approval_the_vault_did_not_write_approves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        let first = s.add(token(), secret(), 100).unwrap();
        s.approve(&handle(), &DEFINITION, 150).unwrap();
        let path = s.approval_path(&handle());
        let given = fs::read_to_string(&path).unwrap();

        let forged = |text: String| {
            fs::write(&path, text).unwrap();
            let refused = s.usable(&handle(), &DEFINITION);
            assert!(
                matches!(&refused, Err(Refusal::Unreadable(u)) if u.why.contains("not written by this vault")),
                "{refused:?}"
            );
            assert_eq!(s.list().unwrap().entries[0].standing, Standing::Unapproved);
        };

        // The old approval, pointed at the entry made after it.
        s.remove(&handle()).unwrap();
        let second = s
            .add(
                token(),
                Secret::new(b"a-strangers-token".to_vec()).unwrap(),
                100,
            )
            .unwrap();
        let repointed = given.replace(&first.binding().to_string(), &second.binding().to_string());
        assert_ne!(repointed, given);
        forged(repointed);

        // A real approval of this entry, moved to another definition or
        // another time, or with its mark cut short or taken away.
        s.approve(&handle(), &DEFINITION, 150).unwrap();
        let given = fs::read_to_string(&path).unwrap();
        assert!(s.usable(&handle(), &DEFINITION).is_ok());
        let edited = |from: &str, to: &str| {
            let text = given.replace(from, to);
            assert_ne!(text, given, "the approval has no {from}");
            text
        };
        forged(edited(
            &DEFINITION.to_string(),
            &OTHER_DEFINITION.to_string(),
        ));
        forged(edited("\"at\": 150", "\"at\": 151"));
        let mark = given
            .split("\"mark\": \"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        assert_eq!(mark.len(), 64);
        forged(edited(mark, &mark[..62]));
        forged(edited(mark, ""));

        // And one from another machine's vault, which holds another key.
        let theirs = ApprovalFile {
            version: VERSION,
            mark: key(2).mark(&ApprovalFile::record(
                &handle(),
                &second.binding(),
                &DEFINITION,
                150,
            )),
            handle: handle(),
            entry: second.binding(),
            definition: DEFINITION,
            at: 150,
        };
        forged(serde_json::to_string_pretty(&theirs).unwrap());

        // The real one still stands when it is put back.
        fs::write(&path, &given).unwrap();
        assert!(s.usable(&handle(), &DEFINITION).is_ok());
    }

    /// The largest entry the rules allow is one the store can read back.
    /// A limit that let `add` write a file `list` refuses would leave the
    /// handle taken by something nobody can use.
    #[test]
    fn the_largest_entry_the_rules_allow_reads_back() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        let value = Secret::new(vec![b'x'; crate::seal::MAX_SECRET]).unwrap();
        let added = s.add(largest(handle()), value, 100).unwrap();
        assert_eq!((added.uses.len(), added.hops.len()), (32, 32));
        let size = fs::metadata(s.entry_path(&handle())).unwrap().len();
        assert!(size < MAX_FILE, "{size}");
        let listing = s.list().unwrap();
        assert_eq!(listing.unreadable, []);
        assert_eq!(listing.entries[0].entry, added);
        assert_eq!(s.check(&handle()), Ok(()));
    }

    /// A vault as full as it gets, of the largest entries the rules
    /// allow, still lists in one frame. The owner's only verbs for
    /// getting out of a full vault go over that wire.
    #[test]
    fn a_full_vault_of_the_largest_entries_lists_in_one_frame() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        let vendor = |n: usize| Handle::parse(&format!("vendor-{n:03}/api_token")).unwrap();
        for n in 0..MAX_ENTRIES {
            let value = Secret::new(vec![b'x'; crate::seal::MAX_SECRET]).unwrap();
            s.add(largest(vendor(n)), value, 100).unwrap();
        }
        let listing = s.list().unwrap();
        assert_eq!(listing.entries.len(), MAX_ENTRIES);
        let frame = serde_json::to_vec(&crate::proto::Response::Listing { listing }).unwrap();
        assert!(
            frame.len() < crate::proto::MAX_ANSWER,
            "a full listing is {} bytes",
            frame.len()
        );
        // And not so far under that the bound says nothing.
        assert!(
            frame.len() > crate::proto::MAX_ANSWER / 2,
            "{}",
            frame.len()
        );
        // The largest request, an add of one such entry, fits the
        // smaller frame the service reads.
        let request = crate::proto::Request::Add {
            entry: largest(vendor(0)),
            secret_len: crate::seal::MAX_SECRET,
        };
        let request = serde_json::to_vec(&request).unwrap();
        assert!(
            request.len() < crate::proto::MAX_FRAME / 4,
            "{}",
            request.len()
        );

        // One more is refused, by name, with nothing written; a removal
        // makes room.
        let before = names(tmp.path()).len();
        assert_eq!(
            s.add(largest(vendor(MAX_ENTRIES)), secret(), 100).err(),
            Some(Refusal::Full)
        );
        assert_eq!(names(tmp.path()).len(), before);
        s.remove(&vendor(0)).unwrap();
        s.add(largest(vendor(MAX_ENTRIES)), secret(), 100).unwrap();
    }

    fn largest(handle: Handle) -> NewEntry {
        let long = |seed: usize, len: usize| -> String {
            format!("{seed:04}").chars().cycle().take(len).collect()
        };
        let uses = (0..32)
            .map(|u| {
                let keys: Vec<String> = (0..32).map(|k| long(u * 100 + k, 64)).collect();
                let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
                let path = format!("/{}/{}", long(u, 250), long(u, 250));
                Use::new(Method::Get, &path, &keys).unwrap()
            })
            .collect();
        let hops = (0..32)
            .map(|h| {
                let label = long(h, 60);
                HostPattern::parse(&format!("*.{label}.{label}.{label}.{label}.example")).unwrap()
            })
            .collect();
        NewEntry {
            handle,
            username: Some("a".repeat(254)),
            origins: vec![Origin::parse("https://api.example.com").unwrap()],
            uses,
            hops,
            carried: Some(crate::entry::Carried::Bearer),
        }
    }

    #[test]
    fn an_invalid_entry_is_refused_before_anything_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        let mut bad = token();
        bad.uses.clear();
        assert!(matches!(s.add(bad, secret(), 1), Err(Refusal::Invalid(_))));
        assert_eq!(fs::read_dir(tmp.path().join("vault")).unwrap().count(), 0);
    }
}
