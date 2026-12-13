//! The owner's own acts on the skill store: read one `SKILL.md`, save an
//! edit of it, create a skill from text typed in the page, edit a draft's
//! `SKILL.md`, and install or discard a draft.
//!
//! **Nothing here is reachable by a model.** No tool calls into this module
//! and none may: the callers are the owner's guarded routes behind the web
//! settings page. The store's safety argument is that a skill is the owner's
//! own words ([`super`]), and that only holds while the owner is the one who
//! puts a skill there.
//!
//! A **draft** is a directory `<mecha home>/skill-drafts/<name>/` holding a
//! `SKILL.md` and optionally other files. Nothing loads from that directory:
//! [`super::SkillStore::load`] reads the store and nowhere else, so a draft
//! is text waiting to be read by a person. Installing one is a copy into the
//! store that the owner asks for after reading it.
//!
//! Rules, each structural:
//!
//! - **Validate before writing.** A saved edit, a created skill, an edited
//!   draft and an installed draft all go through [`Skill::parse`], the reader every run loads through, and
//!   the frontmatter `name` must equal the directory name. A refusal writes
//!   nothing and carries the parser's own sentence.
//! - **Regular files only, and never through a link.** Every entry is asked
//!   with `symlink_metadata` and opened with `O_NOFOLLOW`. A symlink, a
//!   device or a pipe anywhere in a draft refuses the whole install and is
//!   named, because a link copied into the store is a file outside it that
//!   a run would then read as the owner's words.
//! - **What was read is what is installed.** A draft is read into memory
//!   once; the digest the page showed, the validation and the copy all use
//!   those bytes. An install carries the digest its page read, and a draft
//!   that changed since is refused rather than installed unread.
//! - **A half-installed skill never loads.** `SKILL.md` is written last, so
//!   a destination that stops midway holds no `SKILL.md` and the loader
//!   skips it; a failed copy removes the destination as well.
//! - **A created skill is the owner's typing.** [`create_skill`] takes the
//!   text the owner typed into their own page and nothing else, so what it
//!   puts in the store is the owner's words in the plainest sense. It claims
//!   the name the way an install does and never writes over a skill.
//! - **Bounded.** A draft has a file count and a total size limit, stated in
//!   the refusal, and one level of subdirectory.

use super::Skill;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The most bytes a `SKILL.md` may hold to be saved or installed from the
/// page. A procedure is a few kilobytes; this is far above an honest one.
pub const MAX_SKILL_MD_BYTES: usize = 256 * 1024;
/// The most files one draft may hold, `SKILL.md` included.
pub const MAX_DRAFT_FILES: usize = 64;
/// The most bytes one draft may hold in all.
pub const MAX_DRAFT_BYTES: u64 = 4 * 1024 * 1024;
/// The most bytes of one bundled file a draft's view shows.
pub const MAX_SHOWN_BYTES: usize = 32 * 1024;
/// The most bytes of bundled text one draft's view shows in all. Past it a
/// file is listed by name and size and said to be not shown.
pub const MAX_SHOWN_TOTAL_BYTES: usize = 512 * 1024;
/// The most drafts one listing reads.
pub const MAX_DRAFTS_LISTED: usize = 50;
/// The most bundled file names an installed skill's row lists.
pub const MAX_BUNDLED_LISTED: usize = 100;

const SKILL_MD: &str = "SKILL.md";

/// `<mecha home>/skill-drafts`. Nothing loads from it.
pub fn drafts_dir() -> anyhow::Result<PathBuf> {
    Ok(crate::work::mecha_home()?.join("skill-drafts"))
}

/// Why an act was refused. The variant is what a route turns into a status;
/// the sentence is for the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The name is not a skill name. Nothing was looked up.
    BadName(String),
    /// No such skill or draft.
    NotFound(String),
    /// It exists already, or changed since the page read it.
    Conflict(String),
    /// The content is refused: it does not parse, is too large, or holds
    /// something that is not a regular file.
    Invalid(String),
    /// The filesystem refused.
    Io(String),
}

impl Refusal {
    pub fn message(&self) -> &str {
        match self {
            Refusal::BadName(m)
            | Refusal::NotFound(m)
            | Refusal::Conflict(m)
            | Refusal::Invalid(m)
            | Refusal::Io(m) => m,
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

fn io(what: &str, e: std::io::Error) -> Refusal {
    Refusal::Io(format!("{what}: {e}"))
}

fn checked_name(name: &str) -> Result<(), Refusal> {
    super::validate_name(name).map_err(|e| Refusal::BadName(format!("{e:#}")))
}

fn hex(digest: impl AsRef<[u8]>) -> String {
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// The digest of one `SKILL.md` as a page read it.
pub fn text_digest(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex(sha2::Sha256::digest(bytes))
}

/// A per-call suffix for a temp sibling, so two overlapping saves never
/// share one temp path (the charter save's rule, for the same reason).
fn stamp() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

/// What kind of thing a path is, without following a link.
enum Kind {
    Missing,
    File(u64),
    Dir,
    /// A symlink, a device, a pipe or a socket: named, never opened.
    Other(&'static str),
}

fn kind(path: &Path) -> std::io::Result<Kind> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Ok(Kind::Other("a symlink")),
        Ok(m) if m.is_file() => Ok(Kind::File(m.len())),
        Ok(m) if m.is_dir() => Ok(Kind::Dir),
        Ok(_) => Ok(Kind::Other("not a regular file")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Kind::Missing),
        Err(e) => Err(e),
    }
}

/// Read one regular file, never through a link, and never more than `cap`
/// bytes: `Ok(None)` when it holds more. The size is asked of the open
/// file, so a file that grew after it was listed is still bounded.
fn read_regular(path: &Path, cap: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        // `O_NONBLOCK` so a pipe swapped in after the listing cannot hang
        // the open; the regular-file check below then refuses it.
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Ok(None);
    }
    Ok(Some(bytes))
}

// ─── Installed skills ────────────────────────────────────────────────────

/// Why the store cannot be listed, if it cannot: it is there and is not a
/// directory, or it cannot be read. A store that is not there yet is no
/// skills, and is not a problem. The loader reads an unreadable store as an
/// empty one, so a surface that lists the store asks this beside it.
pub fn store_problem(store: &Path) -> Option<String> {
    // `metadata`, which follows a link: the store itself may be one.
    match std::fs::metadata(store) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(format!("{} could not be read: {e}", store.display())),
        Ok(m) if !m.is_dir() => Some(format!("{} is not a directory", store.display())),
        Ok(_) => std::fs::read_dir(store)
            .err()
            .map(|e| format!("{} could not be read: {e}", store.display())),
    }
}

/// One file bundled beside a `SKILL.md`, as a row lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundled {
    /// Relative to the skill's directory, `/`-separated.
    pub path: String,
    pub size: u64,
}

/// Whether a skill's directory in the store is a link to somewhere else.
/// The loader follows one, so the skill loads; the page neither reads nor
/// writes through it.
pub fn is_linked(skill_dir: &Path) -> bool {
    matches!(kind(skill_dir), Ok(Kind::Other(_)))
        || matches!(kind(&skill_dir.join(SKILL_MD)), Ok(Kind::Other(_)))
}

/// The names of the regular files beside an installed skill's `SKILL.md`,
/// sorted, and whether the list is short of everything there: past
/// [`MAX_BUNDLED_LISTED`], below two levels of folder, or holding something
/// that is not a regular file. A listing only; nothing is opened.
pub fn bundled_files(skill_dir: &Path) -> (Vec<Bundled>, bool) {
    fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<Bundled>, more: &mut bool) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            *more = true;
            return;
        };
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                *more = true;
                continue;
            };
            let rel = format!("{prefix}{name}");
            match kind(&entry.path()) {
                Ok(Kind::File(size)) => {
                    if rel == SKILL_MD || is_temp_sibling(&rel) {
                        continue;
                    }
                    out.push(Bundled { path: rel, size });
                }
                Ok(Kind::Dir) if depth < 2 => {
                    walk(&entry.path(), &format!("{rel}/"), depth + 1, out, more);
                }
                _ => *more = true,
            }
        }
    }
    if is_linked(skill_dir) {
        return (Vec::new(), true);
    }
    let mut out = Vec::new();
    let mut more = false;
    walk(skill_dir, "", 0, &mut out, &mut more);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    if out.len() > MAX_BUNDLED_LISTED {
        out.truncate(MAX_BUNDLED_LISTED);
        more = true;
    }
    (out, more)
}

fn is_temp_sibling(rel: &str) -> bool {
    rel.starts_with("SKILL.md.tmp.")
}

/// One installed skill's `SKILL.md`, as the editor reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillText {
    pub raw: String,
    /// What a save carries back as its `base`.
    pub digest: String,
    /// Why the loader refuses this file as it stands, if it does. A skill
    /// that does not load is still shown, so it can be repaired here.
    pub problem: Option<String>,
}

/// The directory and `SKILL.md` of an installed skill, proved to be a real
/// directory holding a regular file. A link at either is refused: the page
/// never reads or writes outside the store.
fn installed_paths(store: &Path, name: &str) -> Result<(PathBuf, PathBuf), Refusal> {
    checked_name(name)?;
    let dir = store.join(name);
    match kind(&dir).map_err(|e| io("reading the skill's directory", e))? {
        Kind::Dir => {}
        Kind::Missing => return Err(Refusal::NotFound(format!("no skill `{name}` in the store"))),
        Kind::Other(_) | Kind::File(_) => {
            return Err(Refusal::Invalid(format!(
                "skill `{name}` is a link to somewhere outside the store, or not a directory; \
                 read and edit it where it lives"
            )))
        }
    }
    let path = dir.join(SKILL_MD);
    match kind(&path).map_err(|e| io("reading SKILL.md", e))? {
        Kind::File(_) => Ok((dir, path)),
        Kind::Missing => Err(Refusal::NotFound(format!(
            "skill `{name}` holds no SKILL.md"
        ))),
        Kind::Other(_) | Kind::Dir => Err(Refusal::Invalid(format!(
            "the SKILL.md of `{name}` is a link or not a regular file; \
             read and edit it where it lives"
        ))),
    }
}

fn parse_as(raw: &str, dir: &Path, name: &str) -> Result<Skill, String> {
    let skill = Skill::parse(raw, dir).map_err(|e| format!("{e:#}"))?;
    if skill.name != name {
        return Err(format!(
            "frontmatter says `name: {}` but the directory is `{name}`; they have to match, \
             since the directory is how the skill is found and the name is how it is called",
            skill.name
        ));
    }
    Ok(skill)
}

/// Read one installed skill's `SKILL.md` as raw text.
pub fn read_skill_md(store: &Path, name: &str) -> Result<SkillText, Refusal> {
    let (dir, path) = installed_paths(store, name)?;
    let bytes = read_regular(&path, MAX_SKILL_MD_BYTES as u64)
        .map_err(|e| io("reading SKILL.md", e))?
        .ok_or_else(|| {
            Refusal::Invalid(format!(
                "the SKILL.md of `{name}` is over {MAX_SKILL_MD_BYTES} bytes, which is more than \
                 this page reads; edit it at a terminal"
            ))
        })?;
    let digest = text_digest(&bytes);
    let raw = String::from_utf8(bytes).map_err(|_| {
        Refusal::Invalid(format!(
            "the SKILL.md of `{name}` is not UTF-8 text, so it is not shown; edit it at a terminal"
        ))
    })?;
    let problem = parse_as(&raw, &dir, name).err();
    Ok(SkillText {
        raw,
        digest,
        problem,
    })
}

/// Save an edit of one installed skill's `SKILL.md`: validate, then write,
/// in that order. `base` is the digest the page read, and it is required: a
/// file that changed since is refused rather than overwritten from a stale
/// page, and there is no save that skips the comparison.
///
/// Edits only: a skill that is not in the store is not created here.
pub fn save_skill_md(store: &Path, name: &str, raw: &str, base: &str) -> Result<Skill, Refusal> {
    let (dir, path) = installed_paths(store, name)?;
    if raw.len() > MAX_SKILL_MD_BYTES {
        return Err(Refusal::Invalid(format!(
            "{} bytes is more than a SKILL.md may hold here ({MAX_SKILL_MD_BYTES} bytes)",
            raw.len()
        )));
    }
    let skill = parse_as(raw, &dir, name).map_err(Refusal::Invalid)?;
    let disk =
        read_regular(&path, MAX_SKILL_MD_BYTES as u64).map_err(|e| io("reading SKILL.md", e))?;
    if disk.as_deref().map(text_digest).as_deref() != Some(base) {
        return Err(Refusal::Conflict(format!(
            "the SKILL.md of `{name}` changed since this page read it; reload to see the \
             change, then edit again"
        )));
    }
    // Temp sibling and rename: the same directory, so the rename cannot
    // cross a filesystem, and a crash between the two leaves the old file
    // whole. The file keeps the permissions it had.
    let tmp = dir.join(format!("SKILL.md.tmp.{}", stamp()));
    let write = write_new(&tmp, raw.as_bytes())
        .and_then(|()| {
            let perms = std::fs::metadata(&path)?.permissions();
            std::fs::set_permissions(&tmp, perms)
        })
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(e) = write {
        let _ = std::fs::remove_file(&tmp);
        return Err(io("writing SKILL.md", e));
    }
    Ok(skill)
}

/// Create `path` and write `bytes`, private to the owner. Fails when
/// something is already there: nothing is ever written over.
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

// ─── Drafts ──────────────────────────────────────────────────────────────

/// One file of a draft, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftFile {
    /// Relative to the draft's directory, `/`-separated. `SKILL.md` or a
    /// name, or `<folder>/<name>`.
    pub path: String,
    pub bytes: Vec<u8>,
}

/// A whole draft, read into memory once. The digest, the validation and the
/// copy all use these bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub name: String,
    /// Sorted by path, `SKILL.md` included.
    pub files: Vec<DraftFile>,
    /// Over every file's path and bytes: what an install carries back.
    pub digest: String,
}

impl Draft {
    fn skill_md(&self) -> Option<&[u8]> {
        self.files
            .iter()
            .find(|f| f.path == SKILL_MD)
            .map(|f| f.bytes.as_slice())
    }
}

/// The draft's directory, proved to be a real directory.
fn draft_dir(drafts: &Path, name: &str) -> Result<PathBuf, Refusal> {
    checked_name(name)?;
    let dir = drafts.join(name);
    match kind(&dir).map_err(|e| io("reading the draft's directory", e))? {
        Kind::Dir => Ok(dir),
        Kind::Missing => Err(Refusal::NotFound(format!("no draft `{name}`"))),
        Kind::Other(what) => Err(Refusal::Invalid(format!(
            "draft `{name}` is {what}, not a directory, so it is not read"
        ))),
        Kind::File(_) => Err(Refusal::Invalid(format!(
            "draft `{name}` is a file, not a directory holding a SKILL.md"
        ))),
    }
}

/// Every file of a draft as `(relative path, absolute path, size)`, sorted,
/// with nothing opened. Refuses the whole draft, naming the entry, when
/// anything in it is not a regular file or a first-level folder, and when
/// it is past the count or size limit.
fn scan_draft(dir: &Path) -> Result<Vec<(String, PathBuf, u64)>, Refusal> {
    let mut out = Vec::new();
    let mut total = 0u64;
    let mut pending = vec![(dir.to_path_buf(), String::new(), 0usize)];
    while let Some((at, prefix, depth)) = pending.pop() {
        let entries = std::fs::read_dir(&at).map_err(|e| io("reading the draft", e))?;
        for entry in entries {
            let entry = entry.map_err(|e| io("reading the draft", e))?;
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                return Err(Refusal::Invalid(format!(
                    "the draft holds a file whose name is not UTF-8 (in `{}`)",
                    if prefix.is_empty() { "." } else { &prefix }
                )));
            };
            let rel = format!("{prefix}{name}");
            match kind(&entry.path()).map_err(|e| io("reading the draft", e))? {
                Kind::File(size) => {
                    total = total.saturating_add(size);
                    out.push((rel, entry.path(), size));
                }
                Kind::Dir if depth == 0 => {
                    pending.push((entry.path(), format!("{rel}/"), 1));
                }
                Kind::Dir => {
                    return Err(Refusal::Invalid(format!(
                        "`{rel}` is a folder inside a folder; a draft holds files and one level \
                         of folder"
                    )))
                }
                Kind::Other(what) => {
                    return Err(Refusal::Invalid(format!(
                        "`{rel}` is {what}; a draft holds regular files only, so none of it is \
                         installed"
                    )))
                }
                // Gone between the listing and the question: the draft is
                // changing under the read.
                Kind::Missing => {
                    return Err(Refusal::Conflict(format!(
                        "`{rel}` went away while the draft was being read; reload"
                    )))
                }
            }
            if out.len() > MAX_DRAFT_FILES {
                return Err(Refusal::Invalid(format!(
                    "the draft holds more than {MAX_DRAFT_FILES} files, the most one may hold"
                )));
            }
            if total > MAX_DRAFT_BYTES {
                return Err(Refusal::Invalid(format!(
                    "the draft holds more than {MAX_DRAFT_BYTES} bytes, the most one may hold"
                )));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Read a whole draft, strictly: regular files only, within the limits.
pub fn read_draft(drafts: &Path, name: &str) -> Result<Draft, Refusal> {
    use sha2::Digest;
    let dir = draft_dir(drafts, name)?;
    let listed = scan_draft(&dir)?;
    let mut files = Vec::with_capacity(listed.len());
    let mut left = MAX_DRAFT_BYTES;
    let mut hash = sha2::Sha256::new();
    for (rel, path, _) in listed {
        let bytes = match read_regular(&path, left) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                return Err(Refusal::Invalid(format!(
                    "the draft holds more than {MAX_DRAFT_BYTES} bytes, the most one may hold"
                )))
            }
            Err(e) => {
                return Err(Refusal::Invalid(format!(
                    "`{rel}` could not be read as a regular file ({e}), so none of the draft is \
                     installed"
                )))
            }
        };
        left -= bytes.len() as u64;
        hash.update(rel.as_bytes());
        hash.update([0u8]);
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
        files.push(DraftFile { path: rel, bytes });
    }
    Ok(Draft {
        name: name.to_string(),
        files,
        digest: hex(hash.finalize()),
    })
}

/// The draft's `SKILL.md`, validated by the reader every run loads through.
fn draft_skill(draft: &Draft, dest: &Path) -> Result<Skill, String> {
    let Some(bytes) = draft.skill_md() else {
        return Err("the draft holds no SKILL.md".into());
    };
    if bytes.len() > MAX_SKILL_MD_BYTES {
        return Err(format!(
            "its SKILL.md is {} bytes, more than one may hold here ({MAX_SKILL_MD_BYTES} bytes)",
            bytes.len()
        ));
    }
    let raw = std::str::from_utf8(bytes).map_err(|_| "its SKILL.md is not UTF-8 text")?;
    parse_as(raw, dest, &draft.name)
}

/// One draft in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftSummary {
    /// The directory's name. Not necessarily a skill name: see `problem`.
    pub name: String,
    /// The frontmatter's description, when the `SKILL.md` parses.
    pub description: Option<String>,
    /// Why this draft cannot be installed as it stands, if it cannot.
    pub problem: Option<String>,
    /// Whether the page can open it: its directory name is a skill name.
    pub openable: bool,
    pub files: usize,
    pub bytes: u64,
}

/// Every directory in the drafts folder, sorted by name, and whether the
/// list was cut at [`MAX_DRAFTS_LISTED`]. A missing folder is no drafts.
/// An unreadable one is an error, never an empty list.
pub fn list_drafts(drafts: &Path, store: &Path) -> Result<(Vec<DraftSummary>, bool), Refusal> {
    let entries = match std::fs::read_dir(drafts) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), false)),
        Err(e) => return Err(io("reading the drafts folder", e)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| io("reading the drafts folder", e))?;
        // A loose file in the folder is not a draft. A link is listed, so
        // the owner sees it and can discard it.
        match kind(&entry.path()) {
            Ok(Kind::Dir | Kind::Other(_)) => {}
            _ => continue,
        }
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    let more = names.len() > MAX_DRAFTS_LISTED;
    names.truncate(MAX_DRAFTS_LISTED);
    let out = names
        .into_iter()
        .map(|name| summarize(drafts, store, name))
        .collect();
    Ok((out, more))
}

fn summarize(drafts: &Path, store: &Path, name: String) -> DraftSummary {
    let mut summary = DraftSummary {
        name: name.clone(),
        description: None,
        problem: None,
        openable: false,
        files: 0,
        bytes: 0,
    };
    if let Err(e) = super::validate_name(&name) {
        summary.problem = Some(format!(
            "its folder name is not a skill name ({e:#}); rename or remove it at a terminal"
        ));
        return summary;
    }
    summary.openable = true;
    let dir = match draft_dir(drafts, &name) {
        Ok(dir) => dir,
        Err(e) => {
            summary.problem = Some(e.to_string());
            return summary;
        }
    };
    let listed = match scan_draft(&dir) {
        Ok(listed) => listed,
        Err(e) => {
            summary.problem = Some(e.to_string());
            return summary;
        }
    };
    summary.files = listed.len();
    summary.bytes = listed.iter().map(|(_, _, size)| size).sum();
    let Some((_, path, _)) = listed.iter().find(|(rel, _, _)| rel == SKILL_MD) else {
        summary.problem = Some("the draft holds no SKILL.md".into());
        return summary;
    };
    let parsed = match read_regular(path, MAX_SKILL_MD_BYTES as u64) {
        Ok(Some(bytes)) => match String::from_utf8(bytes) {
            Ok(raw) => parse_as(&raw, &store.join(&name), &name),
            Err(_) => Err("its SKILL.md is not UTF-8 text".into()),
        },
        Ok(None) => Err(format!(
            "its SKILL.md is more than one may hold here ({MAX_SKILL_MD_BYTES} bytes)"
        )),
        Err(e) => Err(format!("its SKILL.md could not be read: {e}")),
    };
    match parsed {
        Ok(skill) => summary.description = Some(skill.description),
        Err(why) => summary.problem = Some(why),
    }
    if summary.problem.is_none() && exists(&store.join(&name)) {
        summary.problem = Some(already_installed(&name));
    }
    summary
}

fn exists(path: &Path) -> bool {
    !matches!(kind(path), Ok(Kind::Missing))
}

fn already_installed(name: &str) -> String {
    format!(
        "a skill named `{name}` is already in the store; this page does not replace one. \
         Edit the installed skill, or discard this draft"
    )
}

/// How one bundled file of a draft is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// The whole file.
    Text(String),
    /// The first [`MAX_SHOWN_BYTES`] of it; the rest is installed unseen.
    Cut(String),
    /// Not UTF-8: name and size only.
    Binary,
    /// Text, past [`MAX_SHOWN_TOTAL_BYTES`] for the draft: name and size only.
    NotShown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownFile {
    pub path: String,
    pub size: u64,
    pub shown: Shown,
}

/// One draft as the page shows it before the owner decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftView {
    pub name: String,
    /// The `SKILL.md` text, when there is one and it is UTF-8.
    pub raw: Option<String>,
    /// What an install carries back. `None` when the draft could not be
    /// read whole, in which case it cannot be installed either.
    pub digest: Option<String>,
    /// The parsed skill, when it is valid.
    pub skill: Option<Skill>,
    /// Why this draft cannot be installed as it stands, if it cannot.
    pub problem: Option<String>,
    /// Every file but `SKILL.md`.
    pub files: Vec<ShownFile>,
}

fn floor_char_boundary(s: &str, max: usize) -> usize {
    let mut end = max.min(s.len());
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    end
}

/// Read one draft for the page. A draft that cannot be installed is still
/// described, with the reason, so the owner can discard it knowing why.
pub fn show_draft(drafts: &Path, store: &Path, name: &str) -> Result<DraftView, Refusal> {
    let draft = match read_draft(drafts, name) {
        Ok(draft) => draft,
        // Not a name, or not there: nothing to describe.
        Err(e @ (Refusal::BadName(_) | Refusal::NotFound(_))) => return Err(e),
        Err(e) => {
            return Ok(DraftView {
                name: name.to_string(),
                raw: None,
                digest: None,
                skill: None,
                problem: Some(e.to_string()),
                files: Vec::new(),
            })
        }
    };
    let dest = store.join(name);
    let (skill, mut problem) = match draft_skill(&draft, &dest) {
        Ok(skill) => (Some(skill), None),
        Err(why) => (None, Some(why)),
    };
    if problem.is_none() && exists(&dest) {
        problem = Some(already_installed(name));
    }
    let raw = draft
        .skill_md()
        .filter(|b| b.len() <= MAX_SKILL_MD_BYTES)
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::to_string);
    let mut budget = MAX_SHOWN_TOTAL_BYTES;
    let files = draft
        .files
        .iter()
        .filter(|f| f.path != SKILL_MD)
        .map(|f| {
            let shown = match std::str::from_utf8(&f.bytes) {
                Err(_) => Shown::Binary,
                Ok(_) if budget == 0 => Shown::NotShown,
                Ok(text) => {
                    let end = floor_char_boundary(text, MAX_SHOWN_BYTES.min(budget));
                    budget -= end;
                    if end < text.len() {
                        Shown::Cut(text[..end].to_string())
                    } else {
                        Shown::Text(text.to_string())
                    }
                }
            };
            ShownFile {
                path: f.path.clone(),
                size: f.bytes.len() as u64,
                shown,
            }
        })
        .collect();
    Ok(DraftView {
        name: name.to_string(),
        raw,
        digest: Some(draft.digest),
        skill,
        problem,
        files,
    })
}

/// What an install did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub skill: Skill,
    /// The skill is installed and its draft could not be removed: why.
    pub draft_left: Option<String>,
}

/// Install one draft into the store, then remove the draft.
///
/// `base` is the digest the page showed. A draft that changed since is
/// refused: the owner's tap is a yes to what they read, not to whatever is
/// in the folder by the time it lands.
pub fn install_draft(
    drafts: &Path,
    store: &Path,
    name: &str,
    base: &str,
) -> Result<Installed, Refusal> {
    let draft = read_draft(drafts, name)?;
    let dest = store.join(name);
    let skill = draft_skill(&draft, &dest).map_err(Refusal::Invalid)?;
    if draft.digest != base {
        return Err(Refusal::Conflict(format!(
            "draft `{name}` changed since this page read it; reload to read it again before \
             installing"
        )));
    }
    if exists(&dest) {
        return Err(Refusal::Conflict(already_installed(name)));
    }
    place(&dest, &draft.files)?;
    let draft_left = std::fs::remove_dir_all(drafts.join(name))
        .err()
        .map(|e| format!("the draft could not be removed afterwards: {e}"));
    Ok(Installed { skill, draft_left })
}

/// The description a starter `SKILL.md` carries until the owner writes
/// their own. A skill saved with it is refused.
pub const PLACEHOLDER_DESCRIPTION: &str =
    "Replace this line with what the skill does and when to use it.";

/// The `SKILL.md` a new skill's editor opens on.
pub fn starter(name: &str) -> String {
    format!(
        "---\nname: {name}\ndescription: {PLACEHOLDER_DESCRIPTION}\n---\n\
         # Steps\n\n1. Write the first step here.\n"
    )
}

/// Create a skill from text the owner typed: validate, claim the name, then
/// write. Never over an existing skill; a failure leaves no directory.
pub fn create_skill(store: &Path, name: &str, text: &str) -> Result<Skill, Refusal> {
    checked_name(name)?;
    if text.len() > MAX_SKILL_MD_BYTES {
        return Err(Refusal::Invalid(format!(
            "{} bytes is more than a SKILL.md may hold here ({MAX_SKILL_MD_BYTES} bytes)",
            text.len()
        )));
    }
    let dest = store.join(name);
    let skill = parse_as(text, &dest, name).map_err(Refusal::Invalid)?;
    if skill.description.trim() == PLACEHOLDER_DESCRIPTION {
        return Err(Refusal::Invalid(
            "the description is still the placeholder. Write what the skill does and when to \
             use it: the name and the description are all a run sees before it loads the skill, \
             so a run decides from that line alone"
                .into(),
        ));
    }
    // A folder with no `SKILL.md` is listed nowhere and still holds the
    // name, so the sentence is about the folder, not about a skill.
    let taken = || {
        Refusal::Conflict(format!(
            "a folder named `{name}` is already in the store, so the name is taken. Pick \
             another name, or edit the skill that is there"
        ))
    };
    if exists(&dest) {
        return Err(taken());
    }
    place(
        &dest,
        &[DraftFile {
            path: SKILL_MD.into(),
            bytes: text.as_bytes().to_vec(),
        }],
    )
    .map_err(|e| match e {
        Refusal::Conflict(_) => taken(),
        other => other,
    })?;
    Ok(skill)
}

/// Save an edit of a draft's `SKILL.md`: validate, then write. `base` is
/// the whole-draft digest the page read, so a draft that changed since is
/// refused. The text must parse and match the draft's name, as an install
/// would require. Bundled files are not written here.
pub fn save_draft_md(drafts: &Path, name: &str, text: &str, base: &str) -> Result<Skill, Refusal> {
    // The strict read: a link anywhere in the draft, its `SKILL.md`
    // included, refuses before anything is written.
    let draft = read_draft(drafts, name)?;
    if text.len() > MAX_SKILL_MD_BYTES {
        return Err(Refusal::Invalid(format!(
            "{} bytes is more than a SKILL.md may hold here ({MAX_SKILL_MD_BYTES} bytes)",
            text.len()
        )));
    }
    let dir = drafts.join(name);
    let skill = parse_as(text, &dir, name).map_err(Refusal::Invalid)?;
    if draft.digest != base {
        return Err(Refusal::Conflict(format!(
            "draft `{name}` changed since this page read it; reload to read it again, then edit"
        )));
    }
    if draft.skill_md().is_none() {
        return Err(Refusal::Invalid(format!(
            "draft `{name}` holds no SKILL.md to edit"
        )));
    }
    // Temp sibling and rename, as an installed skill's save. The rename
    // replaces the name itself, so it never writes through a link.
    let path = dir.join(SKILL_MD);
    let tmp = dir.join(format!("SKILL.md.tmp.{}", stamp()));
    let write = write_new(&tmp, text.as_bytes()).and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(e) = write {
        let _ = std::fs::remove_file(&tmp);
        return Err(io("writing the draft's SKILL.md", e));
    }
    Ok(skill)
}

/// Write a skill's files at `dest`, which must not exist. `SKILL.md` goes
/// last, so a destination that stops midway holds none and never loads; any
/// failure removes the destination as well.
fn place(dest: &Path, files: &[DraftFile]) -> Result<(), Refusal> {
    use std::os::unix::fs::DirBuilderExt;
    // A store made here is made private, like everything put in it. One
    // that is there already keeps the permissions its owner gave it.
    if let Some(store) = dest.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(store)
            .map_err(|e| io("creating the store", e))?;
    }
    let private = |path: &Path| std::fs::DirBuilder::new().mode(0o700).create(path);
    // `create`, never `create_all`: this is the claim on the name, and it
    // fails when another install or a terminal got there first.
    match private(dest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("?");
            return Err(Refusal::Conflict(already_installed(name)));
        }
        Err(e) => return Err(io("creating the skill's directory", e)),
    }
    let write_all = || -> std::io::Result<()> {
        for file in write_order(files) {
            let path = contained(dest, &file.path)?;
            if let Some(parent) = path.parent() {
                if parent != dest && !parent.is_dir() {
                    private(parent)?;
                }
            }
            write_new(&path, &file.bytes)?;
        }
        Ok(())
    };
    if let Err(e) = write_all() {
        let _ = std::fs::remove_dir_all(dest);
        return Err(io("writing the skill into the store", e));
    }
    Ok(())
}

/// The order a skill's files are written in: `SKILL.md` last.
fn write_order(files: &[DraftFile]) -> Vec<&DraftFile> {
    let (skill_md, rest): (Vec<_>, Vec<_>) = files.iter().partition(|f| f.path == SKILL_MD);
    rest.into_iter().chain(skill_md).collect()
}

/// `rel` under `dest`, proved to be one or two plain name components. The
/// paths come from this module's own listing, so this is a second lock and
/// not the first: nothing with `..`, a root or an empty part is ever joined.
fn contained(dest: &Path, rel: &str) -> std::io::Result<PathBuf> {
    let parts: Vec<&str> = rel.split('/').collect();
    let plain = |p: &&str| !p.is_empty() && *p != "." && *p != ".." && !p.contains('\\');
    if parts.is_empty() || parts.len() > 2 || !parts.iter().all(plain) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("`{rel}` is not a file name inside the skill"),
        ));
    }
    Ok(parts
        .iter()
        .fold(dest.to_path_buf(), |p, part| p.join(part)))
}

/// Delete one draft. A draft that is a link is unlinked, never followed.
pub fn discard_draft(drafts: &Path, name: &str) -> Result<(), Refusal> {
    checked_name(name)?;
    let dir = drafts.join(name);
    match kind(&dir).map_err(|e| io("reading the draft's directory", e))? {
        Kind::Missing => Err(Refusal::NotFound(format!("no draft `{name}`"))),
        Kind::Dir => std::fs::remove_dir_all(&dir).map_err(|e| io("removing the draft", e)),
        Kind::File(_) | Kind::Other(_) => {
            std::fs::remove_file(&dir).map_err(|e| io("removing the draft", e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch home: `skills/` and `skill-drafts/` under one temp
    /// directory, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("mecha-skill-owner-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(dir.join("skills")).unwrap();
            std::fs::create_dir_all(dir.join("skill-drafts")).unwrap();
            Scratch(dir)
        }
        fn store(&self) -> PathBuf {
            self.0.join("skills")
        }
        fn drafts(&self) -> PathBuf {
            self.0.join("skill-drafts")
        }
        fn write(&self, rel: &str, text: &str) {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn md(name: &str, description: &str) -> String {
        format!("---\nname: {name}\ndescription: {description}\n---\n# Steps\n\nWrite the notes.\n")
    }

    fn digest_of(s: &Scratch, name: &str) -> String {
        read_draft(&s.drafts(), name).unwrap().digest
    }

    #[test]
    fn a_saved_edit_lands_and_a_refused_one_leaves_the_old_bytes() {
        let s = Scratch::new();
        let old = md("weekly-notes", "Write the week's notes.");
        s.write("skills/weekly-notes/SKILL.md", &old);
        let read = read_skill_md(&s.store(), "weekly-notes").unwrap();
        assert_eq!(read.raw, old);
        assert_eq!(read.problem, None);

        let new = md("weekly-notes", "Write the week's notes on Friday.");
        let saved = save_skill_md(&s.store(), "weekly-notes", &new, &read.digest).unwrap();
        // Each refusal below carries the right digest: it is the content that is refused.
        let now = text_digest(new.as_bytes());
        assert_eq!(saved.description, "Write the week's notes on Friday.");
        let path = s.store().join("weekly-notes/SKILL.md");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), new);

        // Does not parse: refused with the parser's sentence, nothing written.
        let e = save_skill_md(&s.store(), "weekly-notes", "no frontmatter", &now).unwrap_err();
        assert!(matches!(e, Refusal::Invalid(_)), "{e:?}");
        // A renamed skill: the directory would no longer match.
        let e =
            save_skill_md(&s.store(), "weekly-notes", &md("monthly-notes", "d"), &now).unwrap_err();
        assert!(
            e.message().contains("the directory is `weekly-notes`"),
            "{e}"
        );
        // Over the size limit, whatever it parses as.
        let big = format!("{new}{}", "x".repeat(MAX_SKILL_MD_BYTES));
        let e = save_skill_md(&s.store(), "weekly-notes", &big, &now).unwrap_err();
        assert!(matches!(e, Refusal::Invalid(_)), "{e:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), new);
        // No temp sibling is left behind by a save or a refusal.
        let left: Vec<_> = std::fs::read_dir(s.store().join("weekly-notes"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["SKILL.md"]);
    }

    #[test]
    fn a_save_from_a_stale_page_is_refused() {
        let s = Scratch::new();
        s.write("skills/weekly-notes/SKILL.md", &md("weekly-notes", "one"));
        let read = read_skill_md(&s.store(), "weekly-notes").unwrap();
        // The file changes under the page, at a terminal.
        let theirs = md("weekly-notes", "two");
        s.write("skills/weekly-notes/SKILL.md", &theirs);
        let e = save_skill_md(
            &s.store(),
            "weekly-notes",
            &md("weekly-notes", "three"),
            &read.digest,
        )
        .unwrap_err();
        assert!(matches!(e, Refusal::Conflict(_)), "{e:?}");
        assert_eq!(
            std::fs::read_to_string(s.store().join("weekly-notes/SKILL.md")).unwrap(),
            theirs
        );
        // No digest is not a way round the comparison.
        let e = save_skill_md(&s.store(), "weekly-notes", &md("weekly-notes", "three"), "")
            .unwrap_err();
        assert!(matches!(e, Refusal::Conflict(_)), "{e:?}");
        assert_eq!(
            std::fs::read_to_string(s.store().join("weekly-notes/SKILL.md")).unwrap(),
            theirs
        );
    }

    #[test]
    fn a_save_never_creates_a_skill_and_never_takes_a_path_for_a_name() {
        let s = Scratch::new();
        let e =
            save_skill_md(&s.store(), "weekly-notes", &md("weekly-notes", "d"), "").unwrap_err();
        assert!(matches!(e, Refusal::NotFound(_)), "{e:?}");
        assert!(!s.store().join("weekly-notes").exists());
        for bad in [
            "../skill-drafts/x",
            "a/b",
            "/etc",
            "..",
            "",
            "Weekly",
            "a b",
            ".",
        ] {
            for result in [
                read_skill_md(&s.store(), bad).map(|_| ()),
                save_skill_md(&s.store(), bad, &md("x", "d"), "").map(|_| ()),
                read_draft(&s.drafts(), bad).map(|_| ()),
                install_draft(&s.drafts(), &s.store(), bad, "").map(|_| ()),
                discard_draft(&s.drafts(), bad),
            ] {
                assert!(
                    matches!(result, Err(Refusal::BadName(_))),
                    "{bad:?}: {result:?}"
                );
            }
        }
    }

    #[test]
    fn a_skill_that_does_not_load_is_still_read_with_the_reason() {
        let s = Scratch::new();
        s.write(
            "skills/weekly-notes/SKILL.md",
            "---\nname: weekly-notes\n---\nbody\n",
        );
        let read = read_skill_md(&s.store(), "weekly-notes").unwrap();
        assert!(read.raw.starts_with("---\nname: weekly-notes"));
        assert!(read.problem.is_some());
    }

    #[test]
    fn a_linked_skill_is_neither_read_nor_written_through() {
        let s = Scratch::new();
        let outside = s.0.join("elsewhere");
        let text = md("weekly-notes", "d");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("SKILL.md"), &text).unwrap();
        // The whole directory is a link out of the store.
        std::os::unix::fs::symlink(&outside, s.store().join("weekly-notes")).unwrap();
        assert!(is_linked(&s.store().join("weekly-notes")));
        assert!(matches!(
            read_skill_md(&s.store(), "weekly-notes"),
            Err(Refusal::Invalid(_))
        ));
        let edit = md("weekly-notes", "changed");
        assert!(matches!(
            save_skill_md(&s.store(), "weekly-notes", &edit, ""),
            Err(Refusal::Invalid(_))
        ));
        // A real directory whose SKILL.md is a link out of it.
        std::fs::create_dir_all(s.store().join("daily-notes")).unwrap();
        let target = outside.join("daily.md");
        let daily = md("daily-notes", "d");
        std::fs::write(&target, &daily).unwrap();
        std::os::unix::fs::symlink(&target, s.store().join("daily-notes/SKILL.md")).unwrap();
        assert!(is_linked(&s.store().join("daily-notes")));
        assert!(matches!(
            save_skill_md(&s.store(), "daily-notes", &md("daily-notes", "changed"), ""),
            Err(Refusal::Invalid(_))
        ));
        assert_eq!(
            std::fs::read_to_string(outside.join("SKILL.md")).unwrap(),
            text
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), daily);
    }

    #[test]
    fn a_store_that_cannot_be_listed_is_a_problem_and_a_missing_one_is_not() {
        let s = Scratch::new();
        assert_eq!(store_problem(&s.store()), None);
        assert_eq!(store_problem(&s.0.join("not-made-yet")), None);
        // A file where the store should be: the loader reads this as empty.
        s.write("a-file", "x");
        let (loaded, errors) = super::super::SkillStore::load(&s.0.join("a-file"));
        assert!(loaded.is_empty() && errors.is_empty());
        let why = store_problem(&s.0.join("a-file")).unwrap();
        assert!(why.contains("not a directory"), "{why}");
        // A store that is a link to a directory is a store.
        std::os::unix::fs::symlink(s.store(), s.0.join("linked-store")).unwrap();
        assert_eq!(store_problem(&s.0.join("linked-store")), None);
        // A directory that cannot be read. Root reads anything, so the
        // check means something only when the read is in fact refused.
        use std::os::unix::fs::PermissionsExt;
        let locked = s.0.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&locked).is_err() {
            assert!(store_problem(&locked)
                .unwrap()
                .contains("could not be read"));
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn bundled_files_are_listed_by_name_and_a_link_is_never_listed() {
        let s = Scratch::new();
        s.write("skills/weekly-notes/SKILL.md", &md("weekly-notes", "d"));
        s.write("skills/weekly-notes/template.md", "# Week\n");
        s.write(
            "skills/weekly-notes/references/style.md",
            "Short sentences.\n",
        );
        let (files, more) = bundled_files(&s.store().join("weekly-notes"));
        let names: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(names, ["references/style.md", "template.md"]);
        assert!(!more);
        std::os::unix::fs::symlink("/etc/hostname", s.store().join("weekly-notes/host")).unwrap();
        let (files, more) = bundled_files(&s.store().join("weekly-notes"));
        assert_eq!(files.len(), 2);
        assert!(more, "something there is not listed, and the row says so");
    }

    #[test]
    fn a_draft_installs_whole_and_the_draft_is_removed() {
        let s = Scratch::new();
        let text = md("weekly-notes", "Write the week's notes.");
        s.write("skill-drafts/weekly-notes/SKILL.md", &text);
        s.write("skill-drafts/weekly-notes/template.md", "# Week\n");
        s.write(
            "skill-drafts/weekly-notes/references/style.md",
            "Short sentences.\n",
        );

        let view = show_draft(&s.drafts(), &s.store(), "weekly-notes").unwrap();
        assert_eq!(view.raw.as_deref(), Some(text.as_str()));
        assert_eq!(view.problem, None);
        let shown: Vec<_> = view.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(shown, ["references/style.md", "template.md"]);
        assert_eq!(view.files[1].shown, Shown::Text("# Week\n".into()));

        // Nothing loads from the drafts folder.
        let (store, errors) = super::super::SkillStore::load(&s.store());
        assert!(store.is_empty() && errors.is_empty());

        let done = install_draft(
            &s.drafts(),
            &s.store(),
            "weekly-notes",
            view.digest.as_deref().unwrap(),
        )
        .unwrap();
        assert_eq!(done.skill.name, "weekly-notes");
        assert_eq!(done.draft_left, None);
        assert!(!s.drafts().join("weekly-notes").exists());
        let dest = s.store().join("weekly-notes");
        assert_eq!(
            std::fs::read_to_string(dest.join("SKILL.md")).unwrap(),
            text
        );
        assert_eq!(
            std::fs::read_to_string(dest.join("references/style.md")).unwrap(),
            "Short sentences.\n"
        );
        // The loader takes it, and it is private to the owner.
        let (store, errors) = super::super::SkillStore::load(&s.store());
        assert!(errors.is_empty(), "{errors:?}");
        assert!(store.get("weekly-notes").is_some());
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dest), 0o700);
        assert_eq!(mode(&dest.join("references")), 0o700);
        assert_eq!(mode(&dest.join("SKILL.md")), 0o600);
    }

    #[test]
    fn an_install_over_an_existing_skill_is_refused_and_changes_nothing() {
        let s = Scratch::new();
        let installed = md("weekly-notes", "the installed one");
        s.write("skills/weekly-notes/SKILL.md", &installed);
        s.write(
            "skill-drafts/weekly-notes/SKILL.md",
            &md("weekly-notes", "the draft"),
        );
        let view = show_draft(&s.drafts(), &s.store(), "weekly-notes").unwrap();
        assert!(view
            .problem
            .as_deref()
            .unwrap()
            .contains("already in the store"));
        let e = install_draft(
            &s.drafts(),
            &s.store(),
            "weekly-notes",
            &digest_of(&s, "weekly-notes"),
        )
        .unwrap_err();
        assert!(matches!(e, Refusal::Conflict(_)), "{e:?}");
        assert_eq!(
            std::fs::read_to_string(s.store().join("weekly-notes/SKILL.md")).unwrap(),
            installed
        );
        assert!(
            s.drafts().join("weekly-notes/SKILL.md").exists(),
            "the draft stays"
        );
    }

    #[test]
    fn a_draft_that_does_not_validate_is_refused_and_nothing_is_written() {
        let s = Scratch::new();
        // Does not parse.
        s.write(
            "skill-drafts/weekly-notes/SKILL.md",
            "---\nname: weekly-notes\n---\nbody\n",
        );
        // Parses, under another name.
        s.write(
            "skill-drafts/daily-notes/SKILL.md",
            &md("weekly-notes", "d"),
        );
        // No SKILL.md at all.
        s.write("skill-drafts/empty-notes/readme.md", "nothing\n");
        for name in ["weekly-notes", "daily-notes", "empty-notes"] {
            let view = show_draft(&s.drafts(), &s.store(), name).unwrap();
            assert!(view.problem.is_some(), "{name}");
            let e = install_draft(&s.drafts(), &s.store(), name, &digest_of(&s, name)).unwrap_err();
            assert!(matches!(e, Refusal::Invalid(_)), "{name}: {e:?}");
            assert!(!s.store().join(name).exists(), "{name}");
            assert!(s.drafts().join(name).exists(), "{name}: the draft stays");
        }
    }

    #[test]
    fn a_symlink_anywhere_in_a_draft_refuses_the_whole_install_by_name() {
        let s = Scratch::new();
        let secret = s.0.join("secret.txt");
        std::fs::write(&secret, "not for the store\n").unwrap();
        for (name, link) in [
            ("top-link", "notes.md"),
            ("deep-link", "references/notes.md"),
        ] {
            s.write(&format!("skill-drafts/{name}/SKILL.md"), &md(name, "d"));
            let at = s.drafts().join(name).join(link);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&secret, &at).unwrap();
            let e = read_draft(&s.drafts(), name).unwrap_err();
            assert!(matches!(e, Refusal::Invalid(_)), "{e:?}");
            assert!(e.message().contains(link), "the refusal names it: {e}");
            assert!(e.message().contains("symlink"), "{e}");
            let view = show_draft(&s.drafts(), &s.store(), name).unwrap();
            assert_eq!(view.digest, None, "nothing to say yes to");
            assert!(view.files.is_empty(), "the link's target is never shown");
            assert!(install_draft(&s.drafts(), &s.store(), name, "").is_err());
            assert!(!s.store().join(name).exists());
        }
        // A linked folder is refused the same way, and so is a linked SKILL.md.
        s.write("skill-drafts/dir-link/SKILL.md", &md("dir-link", "d"));
        std::os::unix::fs::symlink(&s.0, s.drafts().join("dir-link/references")).unwrap();
        assert!(read_draft(&s.drafts(), "dir-link").is_err());
        std::fs::create_dir_all(s.drafts().join("md-link")).unwrap();
        s.write("elsewhere.md", &md("md-link", "d"));
        std::os::unix::fs::symlink(
            s.0.join("elsewhere.md"),
            s.drafts().join("md-link/SKILL.md"),
        )
        .unwrap();
        assert!(read_draft(&s.drafts(), "md-link").is_err());
        // And a draft that is itself a link out of the folder.
        s.write("outside/SKILL.md", &md("whole-link", "d"));
        std::os::unix::fs::symlink(s.0.join("outside"), s.drafts().join("whole-link")).unwrap();
        let e = install_draft(&s.drafts(), &s.store(), "whole-link", "").unwrap_err();
        assert!(matches!(e, Refusal::Invalid(_)), "{e:?}");
        assert!(!s.store().join("whole-link").exists());
    }

    #[test]
    fn a_draft_past_its_limits_or_too_deep_is_refused_with_the_limit_said() {
        let s = Scratch::new();
        s.write("skill-drafts/many-files/SKILL.md", &md("many-files", "d"));
        for i in 0..MAX_DRAFT_FILES {
            s.write(&format!("skill-drafts/many-files/f{i}.md"), "x");
        }
        let e = read_draft(&s.drafts(), "many-files").unwrap_err();
        assert!(e.message().contains(&MAX_DRAFT_FILES.to_string()), "{e}");

        s.write("skill-drafts/too-big/SKILL.md", &md("too-big", "d"));
        s.write(
            "skill-drafts/too-big/data.txt",
            &"x".repeat(MAX_DRAFT_BYTES as usize),
        );
        let e = read_draft(&s.drafts(), "too-big").unwrap_err();
        assert!(e.message().contains(&MAX_DRAFT_BYTES.to_string()), "{e}");

        s.write("skill-drafts/too-deep/SKILL.md", &md("too-deep", "d"));
        s.write("skill-drafts/too-deep/a/b/c.md", "x");
        let e = read_draft(&s.drafts(), "too-deep").unwrap_err();
        assert!(e.message().contains("a/b"), "{e}");
        for name in ["many-files", "too-big", "too-deep"] {
            assert!(install_draft(&s.drafts(), &s.store(), name, "").is_err());
            assert!(!s.store().join(name).exists());
        }
    }

    #[test]
    fn a_draft_that_changed_since_it_was_read_is_not_installed() {
        let s = Scratch::new();
        s.write(
            "skill-drafts/weekly-notes/SKILL.md",
            &md("weekly-notes", "d"),
        );
        s.write("skill-drafts/weekly-notes/template.md", "# Week\n");
        let read = digest_of(&s, "weekly-notes");
        // A bundled file changes after the owner read the draft.
        s.write(
            "skill-drafts/weekly-notes/template.md",
            "# Something else\n",
        );
        let e = install_draft(&s.drafts(), &s.store(), "weekly-notes", &read).unwrap_err();
        assert!(matches!(e, Refusal::Conflict(_)), "{e:?}");
        assert!(!s.store().join("weekly-notes").exists());
        // So does a file added, or one moved to another name.
        let read = digest_of(&s, "weekly-notes");
        s.write("skill-drafts/weekly-notes/extra.md", "");
        assert_ne!(digest_of(&s, "weekly-notes"), read);
    }

    #[test]
    fn a_copy_that_fails_midway_leaves_no_destination() {
        let s = Scratch::new();
        let dest = s.store().join("weekly-notes");
        let file = |path: &str| DraftFile {
            path: path.into(),
            bytes: b"x".to_vec(),
        };
        // The second write of one name fails: nothing is ever written over.
        let e = place(&dest, &[file("SKILL.md"), file("a.md"), file("a.md")]).unwrap_err();
        assert!(matches!(e, Refusal::Io(_)), "{e:?}");
        assert!(!dest.exists(), "a half-installed skill must not stay");
        // A path that climbs is refused before anything is joined.
        for bad in ["../escape.md", "/abs.md", "a/b/c.md", "a//b", "./x"] {
            assert!(place(&dest, &[file(bad)]).is_err(), "{bad}");
            assert!(!dest.exists());
            assert!(!s.0.join("escape.md").exists());
        }
    }

    #[test]
    fn skill_md_is_written_last() {
        // A destination that stops midway holds no SKILL.md, so the loader
        // skips it: the order is the property, and the cleanup after a
        // failure would hide it from a test that only looked at the disk.
        let file = |path: &str| DraftFile {
            path: path.into(),
            bytes: b"x".to_vec(),
        };
        let files = [file("SKILL.md"), file("a.md"), file("references/b.md")];
        let order: Vec<_> = write_order(&files)
            .iter()
            .map(|f| f.path.as_str())
            .collect();
        assert_eq!(order, ["a.md", "references/b.md", "SKILL.md"]);
    }

    #[test]
    fn bundled_text_is_shown_bounded_and_binary_by_name_only() {
        let s = Scratch::new();
        s.write(
            "skill-drafts/weekly-notes/SKILL.md",
            &md("weekly-notes", "d"),
        );
        s.write(
            "skill-drafts/weekly-notes/long.md",
            &"é".repeat(MAX_SHOWN_BYTES),
        );
        std::fs::write(s.drafts().join("weekly-notes/logo.bin"), [0xff, 0xfe, 0x00]).unwrap();
        let view = show_draft(&s.drafts(), &s.store(), "weekly-notes").unwrap();
        let by = |p: &str| view.files.iter().find(|f| f.path == p).unwrap();
        assert_eq!(by("logo.bin").shown, Shown::Binary);
        assert_eq!(by("logo.bin").size, 3);
        match &by("long.md").shown {
            Shown::Cut(text) => {
                assert!(text.len() <= MAX_SHOWN_BYTES);
                assert!(
                    text.chars().all(|c| c == 'é'),
                    "cut on a character boundary"
                );
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(by("long.md").size, 2 * MAX_SHOWN_BYTES as u64);
    }

    #[test]
    fn the_list_names_every_draft_and_says_what_is_wrong_with_each() {
        let s = Scratch::new();
        s.write(
            "skill-drafts/weekly-notes/SKILL.md",
            &md("weekly-notes", "Write notes."),
        );
        s.write("skill-drafts/broken-notes/SKILL.md", "no frontmatter\n");
        s.write("skill-drafts/Not A Name/SKILL.md", &md("x", "d"));
        s.write("skill-drafts/loose-file.md", "not a draft\n");
        s.write("skills/taken-notes/SKILL.md", &md("taken-notes", "d"));
        s.write("skill-drafts/taken-notes/SKILL.md", &md("taken-notes", "d"));
        let (list, more) = list_drafts(&s.drafts(), &s.store()).unwrap();
        assert!(!more);
        let names: Vec<_> = list.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(
            names,
            ["Not A Name", "broken-notes", "taken-notes", "weekly-notes"]
        );
        let by = |n: &str| list.iter().find(|d| d.name == n).unwrap();
        assert_eq!(by("weekly-notes").problem, None);
        assert_eq!(
            by("weekly-notes").description.as_deref(),
            Some("Write notes.")
        );
        assert_eq!(by("weekly-notes").files, 1);
        assert!(by("broken-notes").problem.is_some());
        assert!(!by("Not A Name").openable);
        assert!(by("taken-notes")
            .problem
            .as_deref()
            .unwrap()
            .contains("already"));
        // No folder at all is no drafts, not an error.
        let (none, _) = list_drafts(&s.0.join("absent"), &s.store()).unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn a_discard_removes_the_draft_and_unlinks_a_link_without_following_it() {
        let s = Scratch::new();
        s.write(
            "skill-drafts/weekly-notes/SKILL.md",
            &md("weekly-notes", "d"),
        );
        s.write("skill-drafts/weekly-notes/references/style.md", "x");
        discard_draft(&s.drafts(), "weekly-notes").unwrap();
        assert!(!s.drafts().join("weekly-notes").exists());
        assert!(matches!(
            discard_draft(&s.drafts(), "weekly-notes"),
            Err(Refusal::NotFound(_))
        ));
        s.write("outside/keep.md", "kept\n");
        std::os::unix::fs::symlink(s.0.join("outside"), s.drafts().join("linked-notes")).unwrap();
        discard_draft(&s.drafts(), "linked-notes").unwrap();
        assert!(std::fs::symlink_metadata(s.drafts().join("linked-notes")).is_err());
        assert_eq!(
            std::fs::read_to_string(s.0.join("outside/keep.md")).unwrap(),
            "kept\n"
        );
    }
    #[test]
    fn a_created_skill_lands_private_and_the_loader_takes_it() {
        let s = Scratch::new();
        // No store yet: creating the first skill makes it, private.
        let store = s.0.join("fresh/skills");
        let text = md("weekly-notes", "Write the week's notes.");
        let made = create_skill(&store, "weekly-notes", &text).unwrap();
        assert_eq!(made.description, "Write the week's notes.");
        assert_eq!(
            std::fs::read_to_string(store.join("weekly-notes/SKILL.md")).unwrap(),
            text
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&store), 0o700, "a store made here is private");
        assert_eq!(mode(&s.0.join("fresh")), 0o700);
        assert_eq!(mode(&store.join("weekly-notes")), 0o700);
        assert_eq!(mode(&store.join("weekly-notes/SKILL.md")), 0o600);
        let (loaded, errors) = super::super::SkillStore::load(&store);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(loaded.get("weekly-notes").is_some());
        // A store that is there already keeps its own permissions.
        std::fs::set_permissions(s.store(), std::fs::Permissions::from_mode(0o755)).unwrap();
        create_skill(&s.store(), "daily-notes", &md("daily-notes", "d")).unwrap();
        assert_eq!(mode(&s.store()), 0o755);
    }

    #[test]
    fn a_create_over_an_existing_skill_is_refused_and_changes_nothing() {
        let s = Scratch::new();
        let old = md("weekly-notes", "the one already there");
        s.write("skills/weekly-notes/SKILL.md", &old);
        s.write("skills/weekly-notes/template.md", "# Week\n");
        let e =
            create_skill(&s.store(), "weekly-notes", &md("weekly-notes", "a new one")).unwrap_err();
        assert!(matches!(e, Refusal::Conflict(_)), "{e:?}");
        assert_eq!(
            std::fs::read_to_string(s.store().join("weekly-notes/SKILL.md")).unwrap(),
            old
        );
        assert!(s.store().join("weekly-notes/template.md").exists());
        // A directory with no SKILL.md is still a taken name.
        std::fs::create_dir_all(s.store().join("empty-notes")).unwrap();
        let e = create_skill(&s.store(), "empty-notes", &md("empty-notes", "d")).unwrap_err();
        assert!(matches!(e, Refusal::Conflict(_)), "{e:?}");
        assert!(!s.store().join("empty-notes/SKILL.md").exists());
    }

    #[test]
    fn a_create_that_is_refused_leaves_nothing() {
        let s = Scratch::new();
        let starter_text = starter("weekly-notes");
        // The starter parses; it is the placeholder that refuses it.
        assert!(Skill::parse(&starter_text, &s.store()).is_ok());
        let cases = [
            ("the starter, unedited", starter_text),
            ("no frontmatter", "just some text".to_string()),
            ("another name", md("monthly-notes", "d")),
            (
                "no description",
                "---\nname: weekly-notes\n---\nbody\n".to_string(),
            ),
            (
                "too large",
                format!(
                    "{}{}",
                    md("weekly-notes", "d"),
                    "x".repeat(MAX_SKILL_MD_BYTES)
                ),
            ),
        ];
        for (what, text) in cases {
            let e = create_skill(&s.store(), "weekly-notes", &text).unwrap_err();
            assert!(matches!(e, Refusal::Invalid(_)), "{what}: {e:?}");
            assert!(!s.store().join("weekly-notes").exists(), "{what}");
        }
        let e = create_skill(&s.store(), "weekly-notes", &starter("weekly-notes")).unwrap_err();
        assert!(e.message().contains("all a run sees"), "it says why: {e}");
        for bad in ["../x", "a/b", "", "Weekly", "."] {
            let e = create_skill(&s.store(), bad, &md("x", "d")).unwrap_err();
            assert!(matches!(e, Refusal::BadName(_)), "{bad:?}: {e:?}");
        }
        assert_eq!(std::fs::read_dir(s.store()).unwrap().count(), 0);
    }

    #[test]
    fn an_edited_draft_lands_and_its_digest_moves() {
        let s = Scratch::new();
        s.write(
            "skill-drafts/weekly-notes/SKILL.md",
            &md("weekly-notes", "one"),
        );
        s.write("skill-drafts/weekly-notes/template.md", "# Week\n");
        let read = digest_of(&s, "weekly-notes");
        let text = md("weekly-notes", "two");
        let saved = save_draft_md(&s.drafts(), "weekly-notes", &text, &read).unwrap();
        assert_eq!(saved.description, "two");
        let dir = s.drafts().join("weekly-notes");
        assert_eq!(std::fs::read_to_string(dir.join("SKILL.md")).unwrap(), text);
        assert_eq!(
            std::fs::read_to_string(dir.join("template.md")).unwrap(),
            "# Week\n",
            "a bundled file is not written"
        );
        let mut left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(left, ["SKILL.md", "template.md"], "no temp sibling stays");
        // The page has to read the draft again before it can install it.
        let now = digest_of(&s, "weekly-notes");
        assert_ne!(now, read);
        assert!(matches!(
            install_draft(&s.drafts(), &s.store(), "weekly-notes", &read),
            Err(Refusal::Conflict(_))
        ));
        install_draft(&s.drafts(), &s.store(), "weekly-notes", &now).unwrap();
        assert_eq!(
            std::fs::read_to_string(s.store().join("weekly-notes/SKILL.md")).unwrap(),
            text
        );
    }

    #[test]
    fn a_draft_edit_that_is_refused_writes_nothing() {
        let s = Scratch::new();
        let old = md("weekly-notes", "one");
        s.write("skill-drafts/weekly-notes/SKILL.md", &old);
        let read = digest_of(&s, "weekly-notes");
        let path = s.drafts().join("weekly-notes/SKILL.md");
        // A stale page, or no digest at all.
        for base in ["stale", ""] {
            let e = save_draft_md(
                &s.drafts(),
                "weekly-notes",
                &md("weekly-notes", "two"),
                base,
            )
            .unwrap_err();
            assert!(matches!(e, Refusal::Conflict(_)), "{base:?}: {e:?}");
        }
        // Text an install would refuse.
        for text in ["no frontmatter".to_string(), md("monthly-notes", "renamed")] {
            let e = save_draft_md(&s.drafts(), "weekly-notes", &text, &read).unwrap_err();
            assert!(matches!(e, Refusal::Invalid(_)), "{e:?}");
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        assert_eq!(
            std::fs::read_dir(s.drafts().join("weekly-notes"))
                .unwrap()
                .count(),
            1,
            "no temp sibling stays"
        );
        for bad in ["../skills/x", "a/b", ""] {
            let e = save_draft_md(&s.drafts(), bad, &old, &read).unwrap_err();
            assert!(matches!(e, Refusal::BadName(_)), "{bad:?}: {e:?}");
        }
        assert!(matches!(
            save_draft_md(&s.drafts(), "no-such", &md("no-such", "d"), &read),
            Err(Refusal::NotFound(_))
        ));
    }

    #[test]
    fn a_draft_whose_skill_md_is_a_link_is_never_written_through() {
        let s = Scratch::new();
        let outside = s.0.join("outside.md");
        let theirs = md("weekly-notes", "outside the drafts folder");
        std::fs::write(&outside, &theirs).unwrap();
        std::fs::create_dir_all(s.drafts().join("weekly-notes")).unwrap();
        std::os::unix::fs::symlink(&outside, s.drafts().join("weekly-notes/SKILL.md")).unwrap();
        let e = save_draft_md(&s.drafts(), "weekly-notes", &md("weekly-notes", "mine"), "")
            .unwrap_err();
        assert!(matches!(e, Refusal::Invalid(_)), "{e:?}");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), theirs);
        // So is a draft that is itself a link, and one with a link beside
        // its SKILL.md.
        s.write("elsewhere/SKILL.md", &md("linked-notes", "d"));
        std::os::unix::fs::symlink(s.0.join("elsewhere"), s.drafts().join("linked-notes")).unwrap();
        let e = save_draft_md(&s.drafts(), "linked-notes", &md("linked-notes", "mine"), "")
            .unwrap_err();
        assert!(matches!(e, Refusal::Invalid(_)), "{e:?}");
        assert_eq!(
            std::fs::read_to_string(s.0.join("elsewhere/SKILL.md")).unwrap(),
            md("linked-notes", "d")
        );
    }
}
