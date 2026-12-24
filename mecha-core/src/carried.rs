//! Files a staged send carries: pinned when the draft is staged, attached
//! when the owner releases it.
//!
//! `mail_send` and `mail_reply` take `attachments`, a list of paths in the
//! chat's folder. A private file the model chose, going to an address the
//! model chose, is what an injection wants, so nothing here trusts the call
//! (the owner's ruling of 2026-12-11 that a model may attach from the chat's
//! folder is a ruling that the *owner reviews it*, not that it is safe):
//!
//! - **The bytes are fixed at staging, by the harness** ([`pin`]). Each path
//!   goes through the run's jail, the file is read once, hashed, and copied
//!   into the outbox's own store under its hash. The staged arguments then
//!   name the file by `sha256`, with its name and size beside it: that is
//!   what the reviewer is shown, and it cannot change after they look. The
//!   chat's folder is not read again — it may be gone by the time a draft is
//!   released, and a release runs under a different root than the chat did
//!   (`Tool::fixed_workspace`).
//! - **Bytes leave only on a release** ([`attach`]). The one caller that
//!   holds the outbox's file store is the code releasing a reviewed draft
//!   (`ToolCtx::outbox_release`). A send that runs any other way — the tool
//!   not routed through the outbox, a program, a job — has no store to read,
//!   so a call with files is refused before the server is asked anything.
//! - **A model cannot write a pin.** [`pin`] takes paths and nothing else:
//!   an entry that already looks pinned is refused at staging, so the only
//!   pins that exist were written here from a file the jail admitted.
//! - **The server never opens a path.** It is handed `{name, mime_type,
//!   data}` and refuses an entry without bytes
//!   (`mecha-mail`, `forward::out_files`).
//!
//! "The run's jail" is the chat's folder and any read grant the owner made
//! (`ToolCtx::resolve_for`), as it is for the file tools.
//!
//! A conversation's delete takes its drafts' kept files with it
//! ([`forget`], called by `crate::forget`): a copy named by hash is found
//! by no search for the session, so it is removed by name.
//!
//! The loop learns only that some tool carries files
//! ([`crate::tool::Tool::carried_files_arg`]), never which.

use crate::tool::ToolCtx;
use base64::Engine as _;
use serde_json::{json, Value};
use sha2::Digest as _;
use std::path::{Path, PathBuf};

/// The argument a carrying tool names its files in.
pub const ARG: &str = "attachments";

/// The most one send's files may come to. Gmail's own limit, and the cap
/// the other direction already has (`mail_attachment_get`).
pub const MAX_BYTES: u64 = 25 * 1024 * 1024;
/// The most files one send carries.
pub const MAX_FILES: usize = 20;

/// Where an outbox keeps the files its drafts carry, by hash.
pub fn store_dir(outbox_root: &Path) -> PathBuf {
    outbox_root.join("files")
}

fn hex(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A content type from a file's extension, for the common office kinds;
/// anything else is bytes. Never read from the file: a wrong label here is
/// cosmetic, and the recipient's client decides for itself.
pub(crate) fn mime_of(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("txt" | "md") => "text/plain",
        Some("csv") => "text/csv",
        Some("html" | "htm") => "text/html",
        Some("json") => "application/json",
        Some("zip") => "application/zip",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

/// Pin the files `args[key]` names: each path resolved in `ctx`'s jail,
/// read, hashed and copied into `outbox_root`'s store, and the entry
/// replaced by `{path, name, size, sha256, mime_type}`.
///
/// `Err` is why the draft cannot be staged, in words for the model; nothing
/// is staged then (the loop fails closed on it).
pub fn pin(args: &mut Value, key: &str, ctx: &ToolCtx, outbox_root: &Path) -> Result<(), String> {
    let Some(list) = args.get(key).filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let Some(list) = list.as_array() else {
        return Err(format!("`{key}` must be a list of file paths"));
    };
    if list.len() > MAX_FILES {
        return Err(format!(
            "{} files is more than the {MAX_FILES} one message carries",
            list.len()
        ));
    }
    let mut files = Vec::new();
    for entry in list {
        let Some(raw) = entry.as_str() else {
            return Err(format!(
                "`{key}` takes file paths and nothing else: name each file by its path in \
                 this chat's folder"
            ));
        };
        let path = ctx
            .resolve_for(raw, crate::grant::Access::Read)
            .map_err(|e| format!("cannot attach `{raw}`: {e:#}"))?;
        files.push((raw.to_string(), path));
    }
    args[key] = Value::Array(pin_files(&files, &[], outbox_root)?);
    Ok(())
}

/// Pin files the **owner** named, by a command they typed or a form they
/// filled in: no jail, because the paths are the owner's own choice and not
/// a model's. Never reachable from a tool call. The pins are **added** to
/// any `args[key]` already holds (a new email has none; a draft in the
/// outbox may have the ones its run named), and the caps and the
/// one-name-each rule are asked of the whole list. No files leaves `args`
/// alone.
///
/// Each file is `(path, shown)`: `shown` is what the review says it came
/// from, the path itself unless the caller has a truer word (a browser
/// upload sits in a scratch directory nobody would recognise).
pub fn pin_owned(
    args: &mut Value,
    key: &str,
    paths: &[(PathBuf, Option<String>)],
    outbox_root: &Path,
) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    // Anything under the key that is not a pin stops this: a path a run
    // wrote before files were pinned, or a hand edit. Such a draft cannot
    // be released (`attach` refuses it), and dropping the entry here would
    // turn that refusal into a send without the file it promised
    // (review of #1000).
    let held: Vec<Value> = match &args[key] {
        Value::Null => Vec::new(),
        Value::Array(list) if list.iter().all(is_pin) => list.clone(),
        _ => {
            return Err(format!(
                "this draft's `{key}` holds something that was never pinned for review; \
                 take it out with `mecha outbox edit --json` before adding files"
            ))
        }
    };
    if held.len() + paths.len() > MAX_FILES {
        return Err(format!(
            "{} files is more than the {MAX_FILES} one message carries",
            held.len() + paths.len()
        ));
    }
    let files: Vec<(String, PathBuf)> = paths
        .iter()
        .map(|(p, shown)| {
            (
                shown.clone().unwrap_or_else(|| p.display().to_string()),
                p.clone(),
            )
        })
        .collect();
    let added = pin_files(&files, &held, outbox_root)?;
    args[key] = Value::Array(held.into_iter().chain(added).collect());
    Ok(())
}

/// Whether `entry` is a pin: a name, a size and a sha256, as [`pin`] writes.
fn is_pin(entry: &Value) -> bool {
    entry["name"].is_string()
        && entry["size"].is_u64()
        && entry["sha256"].as_str().is_some_and(is_sha256)
}

/// Take the file named `name` off a draft, the owner's act as
/// [`pin_owned`] is. `Some(sha256)` of the pin removed, for the caller to
/// hand to [`settled`] once the draft is written; `None` when no pin has
/// that name, and `args` is then untouched. An emptied list leaves the
/// key off, so the draft reads as one with no files.
pub fn unpin(args: &mut Value, key: &str, name: &str) -> Option<String> {
    let list = args.as_object_mut()?.get_mut(key)?.as_array_mut()?;
    // Without case, as two files are told apart when they are pinned.
    let at = list.iter().position(|e| {
        is_pin(e)
            && e["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
    })?;
    let gone = list.remove(at);
    if list.is_empty() {
        if let Some(map) = args.as_object_mut() {
            map.remove(key);
        }
    }
    gone["sha256"].as_str().map(str::to_string)
}

/// The argument a staged call to `tool` carries its files in, when the
/// tool is one of mecha's own that does ([`effect::carries_files`]) on a
/// server the operator configured; `None` for every other name. Asked by
/// the owner's attach, which has no registry to ask: a third-party server
/// that happens to call a tool `mail_send` must never be handed pins.
///
/// [`effect::carries_files`]: crate::tool::effect::carries_files
pub fn staged_arg(cfg: &crate::config::Config, tool: &str) -> Option<&'static str> {
    use crate::tool::effect::{carries_files, FirstParty};
    cfg.mcp.iter().filter(|s| s.from_operator).find_map(|s| {
        let server = FirstParty::of(s)?;
        let remote = if s.prefix_tools.unwrap_or(true) {
            tool.strip_prefix(&format!("{}__", s.name))?
        } else {
            tool
        };
        carries_files(server, remote).then_some(ARG)
    })
}

/// Read, hash and keep each `(as written, resolved)` file; the new pins.
/// `held` is the pins the draft already has: their names and sizes count
/// toward the one-name-each rule and the size cap, and they are not
/// returned.
fn pin_files(
    files: &[(String, PathBuf)],
    held: &[Value],
    outbox_root: &Path,
) -> Result<Vec<Value>, String> {
    // Every file is read and checked before any is kept. A refusal part-way
    // (a second file with the same name, the size cap) must leave no copy
    // behind: nothing would name it, so nothing could ever remove it
    // (review of #993).
    let mut read: Vec<(Value, Vec<u8>)> = Vec::new();
    let mut names: Vec<String> = held
        .iter()
        .filter_map(|e| e["name"].as_str().map(str::to_string))
        .collect();
    let mut total: u64 = held.iter().filter_map(|e| e["size"].as_u64()).sum();
    for (raw, path) in files {
        let meta = std::fs::metadata(path).map_err(|e| format!("cannot attach `{raw}`: {e}"))?;
        if !meta.is_file() {
            return Err(format!("cannot attach `{raw}`: it is not a file"));
        }
        if total.saturating_add(meta.len()) > MAX_BYTES {
            return Err(format!(
                "the files come to more than {} MB, which a mail provider refuses",
                MAX_BYTES >> 20
            ));
        }
        let bytes = std::fs::read(path).map_err(|e| format!("cannot attach `{raw}`: {e}"))?;
        // The file can grow between the look and the read; what was read is
        // what counts.
        total = total.saturating_add(bytes.len() as u64);
        if total > MAX_BYTES {
            return Err(format!("cannot attach `{raw}`: it grew past the size cap"));
        }
        let name = crate::workspace_files::tame_filename(raw, "attachment");
        // A recipient, and the provider's own read-back, tell files apart
        // by name.
        if names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            return Err(format!(
                "two of the files would be named `{name}`: rename one before attaching both"
            ));
        }
        let pin = json!({
            "path": raw,
            "name": name,
            "size": bytes.len(),
            "sha256": hex(&bytes),
            "mime_type": mime_of(&name),
        });
        names.push(name);
        read.push((pin, bytes));
    }
    let dir = store_dir(outbox_root);
    let mut pinned = Vec::new();
    for (pin, bytes) in read {
        let sha = pin["sha256"].as_str().unwrap_or_default();
        keep(&dir, sha, &bytes)
            .map_err(|e| format!("cannot keep `{}` for review: {e}", pin["name"]))?;
        pinned.push(pin);
    }
    Ok(pinned)
}

/// The hashes a draft's arguments pin, for a caller that must find its
/// files without the path jail (delete-conversation).
pub fn pins_of(args: &Value) -> Vec<String> {
    args[ARG]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["sha256"].as_str())
        .filter(|s| is_sha256(s))
        .map(str::to_string)
        .collect()
}

/// Keep the files when deciding whether the recipients alone changed.
/// Other tools may have an ordinary argument with the same name.
pub(crate) fn without_recipients(tool: &str, args: &Value) -> Value {
    let mut args = args.clone();
    if tool.rsplit("__").next() == Some("mail_reply") {
        if let Some(map) = args.as_object_mut() {
            map.remove("recipients");
        }
    }
    args
}

/// The words a writing lesson or an episode may quote. The owner's
/// addresses and the message they answered stay together under one key.
/// A new message or a forward still has its own `to` and `cc`.
pub fn words(tool: &str, args: &Value) -> Value {
    // By shape, not by key: a forward's `attachments` names which of the
    // message's files go, the owner cutting that set is a real edit to the
    // draft, and it holds no pin.
    let mut words = without_recipients(tool, args);
    // Every pin goes, whatever sits beside it: a list an owner's raw edit
    // left mixed still must not carry a path or a hash into mined text. A
    // list left empty goes too: taking the last file off leaves one by
    // `outbox edit --json` and none by `outbox attach --remove`.
    let Some(map) = words.as_object_mut() else {
        return words;
    };
    if let Some(list) = map.get_mut(ARG).and_then(Value::as_array_mut) {
        list.retain(|entry| !is_pin(entry));
        if list.is_empty() {
            map.remove(ARG);
        }
    }
    words
}

/// Every hash an outbox item names in a pin, wherever in the record it
/// sits: what it will send, what it was staged with, and any snapshot of
/// its arguments kept beside them (a forecast holds one). A file the owner
/// took off a draft is still named by those, which keeps its copy while the
/// draft is pending ([`settled`] reads the whole item); asking only the
/// current arguments when the draft resolves would then leave that copy
/// for good (review of #1000).
pub fn pins_of_item(item: &Value) -> Vec<String> {
    fn walk(v: &Value, all: &mut Vec<String>) {
        match v {
            Value::Object(map) => {
                if is_pin(v) {
                    if let Some(sha) = v["sha256"].as_str() {
                        if !all.iter().any(|s| s == sha) {
                            all.push(sha.to_string());
                        }
                    }
                }
                map.values().for_each(|v| walk(v, all));
            }
            Value::Array(items) => items.iter().for_each(|v| walk(v, all)),
            _ => {}
        }
    }
    let mut all = Vec::new();
    walk(item, &mut all);
    all
}

/// Remove the kept copies named by `hashes`, except any a draft still in
/// the outbox mentions. Mentions are found in each item's raw text, so an
/// item that does not parse still keeps its files: unknown is never
/// permission to delete. Returns how many files went.
pub fn forget(outbox_root: &Path, hashes: &[String]) -> anyhow::Result<usize> {
    let dir = store_dir(outbox_root);
    if hashes.is_empty() || !dir.is_dir() {
        return Ok(0);
    }
    let mut items = Vec::new();
    for entry in std::fs::read_dir(outbox_root)? {
        let path = entry?.path();
        if path.is_file() && path.extension().is_some_and(|e| e == "json") {
            items.push(std::fs::read_to_string(&path)?);
        }
    }
    let mut gone = 0;
    for sha in hashes.iter().filter(|s| is_sha256(s)) {
        if items.iter().any(|raw| raw.contains(sha.as_str())) {
            continue;
        }
        match std::fs::remove_file(dir.join(sha)) {
            Ok(()) => gone += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(gone)
}

/// Remove the kept copies named by `hashes` now that the draft holding
/// them is sent or rejected, except any a draft **still pending** pins. An
/// item that does not parse counts as pending: unknown is never permission
/// to delete. This is what bounds the store: a file is kept from staging
/// until its last draft is settled (or its conversation deleted, [`forget`]).
pub fn settled(outbox_root: &Path, hashes: &[String]) -> anyhow::Result<usize> {
    let dir = store_dir(outbox_root);
    if hashes.is_empty() || !dir.is_dir() {
        return Ok(0);
    }
    let mut waiting = Vec::new();
    for entry in std::fs::read_dir(outbox_root)? {
        let path = entry?.path();
        if path.is_file() && path.extension().is_some_and(|e| e == "json") {
            let raw = std::fs::read_to_string(&path)?;
            let pending = serde_json::from_str::<Value>(&raw)
                .map_or(true, |v| v["status"].as_str() == Some("pending"));
            if pending {
                waiting.push(raw);
            }
        }
    }
    let mut gone = 0;
    for sha in hashes.iter().filter(|s| is_sha256(s)) {
        if waiting.iter().any(|raw| raw.contains(sha.as_str())) {
            continue;
        }
        match std::fs::remove_file(dir.join(sha)) {
            Ok(()) => gone += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(gone)
}

/// Write `bytes` at `dir/<sha>` unless they are already there. Through a
/// sibling and a rename, so a reader never sees half a file.
fn keep(dir: &Path, sha: &str, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let at = dir.join(sha);
    if at.is_file() {
        return Ok(());
    }
    let tmp = dir.join(format!(".{sha}.{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, &at)
}

/// Why a call with files must not reach this server: its schema does not
/// take them. mecha's table says which tools carry files, but an installed
/// server older than the table ignores the argument and sends the message
/// without them, and the draft would resolve as sent (review of #992). So
/// the server's own schema is asked, and a call it cannot carry is refused.
pub fn server_refusal(args: &Value, key: &str, schema: &Value) -> Option<String> {
    let has_files = args.get(key).is_some_and(|v| match v {
        Value::Null => false,
        Value::Array(list) => !list.is_empty(),
        _ => true,
    });
    (has_files && schema["properties"].get(key).is_none()).then(|| {
        format!(
            "the installed mail server does not take `{key}` (it is older than this mecha), \
             so it would send the message without its files. Nothing was sent. Update the \
             mail server and restart mecha, then release the draft again."
        )
    })
}

fn is_set(args: &Value, key: &str) -> bool {
    // A null pin has always meant no pin. Any recipients key is an
    // edit, even a malformed one, so refuse it at the same doors.
    args.get(key)
        .is_some_and(|v| key == "recipients" || !v.is_null())
}

/// Why a call that sets a release-only argument must not reach its server
/// (`effect::release_only_arg`). `releasing` is whether this call is the
/// release of a reviewed draft (`ToolCtx::outbox_release`). Any other call
/// that sets it is refused: the argument is the release's word about what
/// the owner approved, and a model that could say it would be approving
/// for them. On a release, a server that does not say it takes the
/// argument (`server_takes`, read from the tool's `_meta`) is refused too,
/// as [`server_refusal`] refuses files: an older server would drop the
/// argument and send the message unheld.
pub fn release_only_refusal(
    args: &Value,
    keys: &[&str],
    releasing: bool,
    server_takes: &[&str],
) -> Option<String> {
    let key = keys
        .iter()
        .copied()
        .find(|key| is_set(args, key) && (!releasing || !server_takes.contains(key)))?;
    if !releasing {
        return Some(format!(
            "`{key}` is set when a reviewed draft is released, and never by a call. \
             Nothing was sent. Leave it out."
        ));
    }
    Some(format!(
        "the installed mail server does not take `{key}` (it is older than this mecha), \
         so it would send the message without holding it to what was reviewed. Nothing \
         was sent. Update the mail server and restart mecha, then release the draft \
         again."
    ))
}

/// A draft is not staged carrying a release-only argument: whatever a run
/// wrote there would reach the server on a release that sets none of its
/// own, as if the owner had said it.
pub fn release_only_at_staging(args: &Value, keys: &[&str]) -> Result<(), String> {
    if let Some(key) = keys.iter().find(|key| is_set(args, key)) {
        return Err(format!(
            "`{key}` is set when a reviewed draft is released, and never by a call. Leave it out."
        ));
    }
    Ok(())
}

/// Whether a `tools/list` entry says its server takes `key` from a release:
/// the entry's `_meta` lists it under [`RELEASE_ONLY_META`]. Said there and
/// not in the input schema, because the schema is what a model is shown,
/// by every mecha including one too old to know the argument is not a
/// model's to set (review of #1083).
pub fn server_takes_release_only(tool: &Value, key: &str) -> bool {
    tool["_meta"][RELEASE_ONLY_META]
        .as_array()
        .is_some_and(|keys| keys.iter().any(|k| k.as_str() == Some(key)))
}

/// The `_meta` key on a `tools/list` entry naming the arguments its server
/// takes from the release of a reviewed draft and from nothing else. The
/// mail server spells the same key; a test on each side pins the literal.
pub const RELEASE_ONLY_META: &str = "mecha-factory.ai/release-only";

/// How a draft's pinned files read to a reviewer at a terminal or by ear:
/// `receipt.pdf (2 KB, from attachments/receipt.pdf)`, one per line. `None`
/// for anything that is not a list of pins, which is then shown as written.
pub fn describe(value: &Value) -> Option<String> {
    let list = value.as_array().filter(|l| !l.is_empty())?;
    let mut lines = Vec::new();
    for entry in list {
        let (name, size) = (entry["name"].as_str()?, entry["size"].as_u64()?);
        entry["sha256"].as_str().filter(|s| is_sha256(s))?;
        let size = match size {
            s if s < 1024 => format!("{s} B"),
            s if s < 1024 * 1024 => format!("{} KB", (s + 512) / 1024),
            s => format!("{:.1} MB", s as f64 / (1024.0 * 1024.0)),
        };
        lines.push(match entry["path"].as_str().filter(|p| *p != name) {
            Some(path) => format!("{name} ({size}, from {path})"),
            None => format!("{name} ({size})"),
        });
    }
    Some(lines.join("\n"))
}

/// The bytes a pin names, read from `store` and checked against the pin's
/// hash and size: what a release attaches, and what the owner is shown
/// when they open the file on the draft, so the two cannot differ. `Err`
/// is a sentence with no ending, for the caller to finish.
pub fn kept(store: &Path, entry: &Value) -> Result<Vec<u8>, String> {
    let (Some(sha), Some(name)) = (
        entry["sha256"].as_str().filter(|s| is_sha256(s)),
        entry["name"].as_str(),
    ) else {
        return Err("a file on this draft was never pinned for review".into());
    };
    let bytes = std::fs::read(store.join(sha))
        .map_err(|e| format!("the reviewed copy of `{name}` could not be read ({e})"))?;
    if hex(&bytes) != sha || entry["size"].as_u64() != Some(bytes.len() as u64) {
        return Err(format!(
            "the kept copy of `{name}` is not the file that was reviewed"
        ));
    }
    Ok(bytes)
}

/// Put the pinned files' bytes on a call that is about to run: each entry
/// of `args[key]` gains `data`, read from `store` and checked against its
/// pin. `store` is `Some` only on the release of a reviewed draft.
///
/// `Err` is why nothing may be sent, before the server is asked anything.
pub fn attach(args: &mut Value, key: &str, store: Option<&Path>) -> Result<(), String> {
    let Some(list) = args.get_mut(key).filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let Some(list) = list.as_array_mut() else {
        return Err(format!(
            "`{key}` must be a list of files, so nothing was sent"
        ));
    };
    if list.is_empty() {
        return Ok(());
    }
    let Some(store) = store else {
        return Err(format!(
            "a message with files is sent only from a draft the owner has reviewed, and this \
             call is not the release of one, so nothing was sent. Route this tool through \
             `[outbox] tools` to send with `{key}`."
        ));
    };
    let mut total = 0u64;
    for entry in list.iter_mut() {
        let bytes = kept(store, entry).map_err(|why| format!("{why}, so nothing was sent"))?;
        total += bytes.len() as u64;
        if total > MAX_BYTES {
            return Err(format!(
                "the files come to more than {} MB, so nothing was sent",
                MAX_BYTES >> 20
            ));
        }
        entry["data"] = Value::String(base64::engine::general_purpose::STANDARD.encode(&bytes));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mecha-carried-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("chat/attachments")).unwrap();
        dir
    }

    fn ctx(dir: &Path) -> ToolCtx {
        ToolCtx {
            workspace: dir.join("chat"),
            ..Default::default()
        }
    }

    /// The whole road: a path becomes a pin with the file kept under its
    /// hash, and the release puts exactly those bytes on the call — even
    /// after the chat's copy has changed or gone.
    #[test]
    fn a_path_is_pinned_at_staging_and_its_reviewed_bytes_leave_at_release() {
        let dir = scratch("road");
        std::fs::write(dir.join("chat/attachments/receipt.pdf"), b"%PDF parking").unwrap();
        let outbox = dir.join("outbox");
        let mut args =
            json!({"to": "ines@example.edu", "attachments": ["attachments/receipt.pdf"]});
        pin(&mut args, "attachments", &ctx(&dir), &outbox).unwrap();
        let entry = args["attachments"][0].clone();
        assert_eq!(entry["name"], "receipt.pdf");
        assert_eq!(entry["size"], 12);
        assert_eq!(entry["mime_type"], "application/pdf");
        assert!(entry.get("data").is_none(), "a staged draft holds no bytes");
        let sha = entry["sha256"].as_str().unwrap().to_string();
        assert!(store_dir(&outbox).join(&sha).is_file());

        // The chat's copy is rewritten, then removed: the reviewed bytes go.
        std::fs::write(dir.join("chat/attachments/receipt.pdf"), b"something else").unwrap();
        std::fs::remove_dir_all(dir.join("chat")).unwrap();
        attach(&mut args, "attachments", Some(&store_dir(&outbox))).unwrap();
        let data = args["attachments"][0]["data"].as_str().unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        assert_eq!(bytes, b"%PDF parking");
        std::fs::remove_dir_all(dir).ok();
    }

    /// A server that does not declare the argument would drop the files and
    /// send anyway: refused, and only when there are files to lose.
    #[test]
    fn a_server_that_cannot_take_files_is_not_sent_a_message_with_them() {
        let old = json!({"type": "object", "properties": {"to": {"type": "string"}}});
        let new = json!({"type": "object", "properties": {"attachments": {"type": "array"}}});
        let with = json!({"attachments": [{"name": "a.pdf"}]});
        let why = server_refusal(&with, ARG, &old).unwrap();
        assert!(why.contains("Nothing was sent"), "{why}");
        assert!(server_refusal(&with, ARG, &new).is_none());
        for plain in [
            json!({}),
            json!({"attachments": []}),
            json!({"attachments": null}),
        ] {
            assert!(server_refusal(&plain, ARG, &old).is_none());
        }
    }

    /// A terminal and a voice call read the files, never a 64-character hash.
    /// A pin is found wherever the record names it, and a forward's list
    /// of the message's own files is not one.
    #[test]
    fn an_items_pins_are_found_in_every_snapshot_of_its_arguments() {
        let pin = |c: &str| json!({"name": "f.pdf", "path": "/x/f.pdf", "size": 1, "sha256": c.repeat(32)});
        let item = json!({
            "args": {"attachments": [pin("aa")]},
            "args_before": {"attachments": [pin("bb"), pin("aa")]},
            "predictions": [{"args": {"attachments": [pin("cc")]}}],
            "other": {"attachments": [{"number": 1, "name": "a.pdf"}]},
        });
        let mut found = pins_of_item(&item);
        found.sort();
        assert_eq!(found, ["aa".repeat(32), "bb".repeat(32), "cc".repeat(32)]);
    }

    /// The mined words hold no pin, alone or beside something else, and a
    /// forward's list of the message's own files stays.
    #[test]
    fn the_words_of_a_draft_hold_no_pin() {
        let pin = json!({"name": "f.pdf", "path": "/home/ines/f.pdf", "size": 1, "sha256": "ab".repeat(32)});
        let only = json!({"body": "hi", "attachments": [pin]});
        assert_eq!(words("mail_reply", &only), json!({"body": "hi"}));
        let mixed = json!({"body": "hi", "attachments": [pin, "/tmp/stray.txt"]});
        assert_eq!(
            words("mail_reply", &mixed),
            json!({"body": "hi", "attachments": ["/tmp/stray.txt"]})
        );
        let forward = json!({"to":"desk@example.edu", "cc":"team@example.com",
            "attachments": [{"number": 1, "name": "a.pdf"}]});
        assert_eq!(words("mail_forward", &forward), forward);
        let new = json!({"to":"desk@example.edu", "cc":"team@example.com"});
        assert_eq!(words("mail_send", &new), new);
        assert_eq!(words("mail_reply", &json!({"attachments": []})), json!({}));
    }

    #[test]
    fn pins_read_as_names_and_sizes() {
        let sha = "a".repeat(64);
        let pins = json!([
            {"path": "attachments/receipt.pdf", "name": "receipt.pdf", "size": 2048, "sha256": sha},
            {"path": "notes.txt", "name": "notes.txt", "size": 12, "sha256": sha},
        ]);
        assert_eq!(
            describe(&pins).unwrap(),
            "receipt.pdf (2 KB, from attachments/receipt.pdf)\nnotes.txt (12 B)"
        );
        assert!(describe(&json!(["attachments/receipt.pdf"])).is_none());
        assert!(describe(&json!([{"number": 4, "name": "Quote.pdf"}])).is_none());
        assert!(describe(&json!([])).is_none());
    }

    /// The owner adds a file to a draft that already has one: the first
    /// stays, the caps and the one-name rule are asked of both together, a
    /// refusal keeps nothing, and a file comes off by its name.
    #[test]
    fn the_owner_adds_to_and_takes_from_a_drafts_files() {
        let dir = scratch("owned-add");
        std::fs::write(dir.join("a.txt"), b"one").unwrap();
        std::fs::write(dir.join("b.txt"), b"two").unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/A.txt"), b"three").unwrap();
        let outbox = dir.join("outbox");
        let mut args = json!({"thread_id": "t1"});
        pin_owned(&mut args, ARG, &[(dir.join("a.txt"), None)], &outbox).unwrap();
        pin_owned(&mut args, ARG, &[(dir.join("b.txt"), None)], &outbox).unwrap();
        let names: Vec<&str> = args[ARG]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["a.txt", "b.txt"]);

        // A second `a.txt`, differing only in case, is refused against the
        // one already there, and its bytes are not kept.
        let kept = || std::fs::read_dir(store_dir(&outbox)).unwrap().count();
        let before = kept();
        let why = pin_owned(&mut args, ARG, &[(dir.join("sub/A.txt"), None)], &outbox).unwrap_err();
        assert!(why.contains("would be named"), "{why}");
        assert_eq!(kept(), before);
        assert_eq!(args[ARG].as_array().unwrap().len(), 2);

        // Something under the key that is not a pin refuses the add and
        // is left as it was: dropping it would send without it.
        let mut stale = json!({"thread_id": "t1", ARG: ["inbox/receipt.pdf"]});
        let why = pin_owned(&mut stale, ARG, &[(dir.join("b.txt"), None)], &outbox).unwrap_err();
        assert!(why.contains("never pinned"), "{why}");
        assert_eq!(stale[ARG], json!(["inbox/receipt.pdf"]));

        assert_eq!(unpin(&mut args, ARG, "missing.txt"), None);
        let sha = unpin(&mut args, ARG, "A.TXT").expect("a.txt was pinned");
        assert_eq!(sha, hex(b"one"));
        assert_eq!(args[ARG].as_array().unwrap().len(), 1);
        unpin(&mut args, ARG, "b.txt").unwrap();
        assert!(
            args.get(ARG).is_none(),
            "an emptied list leaves the key off"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    /// The owner's own files are pinned from wherever they are, and leave
    /// the same way a chat's do.
    #[test]
    fn the_owners_files_are_pinned_without_a_jail() {
        let dir = scratch("owned");
        std::fs::write(dir.join("budget.csv"), b"a,b").unwrap();
        let outbox = dir.join("outbox");
        let mut args = json!({"to": "ines@example.edu"});
        pin_owned(&mut args, ARG, &[], &outbox).unwrap();
        assert!(args.get(ARG).is_none(), "no files leaves the draft alone");
        pin_owned(&mut args, ARG, &[(dir.join("budget.csv"), None)], &outbox).unwrap();
        assert_eq!(args[ARG][0]["name"], "budget.csv");
        assert_eq!(args[ARG][0]["mime_type"], "text/csv");
        attach(&mut args, ARG, Some(&store_dir(&outbox))).unwrap();
        assert_eq!(args[ARG][0]["data"], "YSxi");
        assert!(pin_owned(&mut args, ARG, &[(dir.join("missing"), None)], &outbox).is_err());
        // An upload is shown under its own name, not the scratch path.
        let up = [(dir.join("budget.csv"), Some("budget.csv".to_string()))];
        let mut args = json!({"to": "ines@example.edu"});
        pin_owned(&mut args, ARG, &up, &outbox).unwrap();
        assert_eq!(args[ARG][0]["path"], "budget.csv");
        std::fs::remove_dir_all(dir).ok();
    }

    /// A draft that is sent or rejected gives up its kept files, unless a
    /// draft still waiting pins the same one.
    #[test]
    fn a_settled_drafts_files_go_unless_a_pending_draft_pins_them() {
        let dir = scratch("settled");
        let outbox = dir.join("outbox");
        let files = store_dir(&outbox);
        std::fs::create_dir_all(&files).unwrap();
        let (mine, shared) = ("a".repeat(64), "b".repeat(64));
        std::fs::write(files.join(&mine), b"1").unwrap();
        std::fs::write(files.join(&shared), b"2").unwrap();
        let item = |status: &str, sha: &str| {
            json!({"status": status, "args": {"attachments": [{"sha256": sha}]}}).to_string()
        };
        std::fs::write(outbox.join("done.json"), item("sent", &mine)).unwrap();
        std::fs::write(outbox.join("waiting.json"), item("pending", &shared)).unwrap();
        let gone = settled(&outbox, &[mine.clone(), shared.clone()]).unwrap();
        assert_eq!(gone, 1);
        assert!(!files.join(&mine).exists());
        assert!(
            files.join(&shared).exists(),
            "a pending draft lost its file"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    /// Outside a release there is no store, and a call with files stops
    /// before the server: an unrouted send cannot carry one.
    #[test]
    fn files_leave_only_on_a_release() {
        let mut args = json!({"attachments": ["attachments/receipt.pdf"]});
        let why = attach(&mut args, "attachments", None).unwrap_err();
        assert!(
            why.contains("reviewed") && why.contains("nothing was sent"),
            "{why}"
        );
        // No files, no refusal: an ordinary send is untouched.
        for mut plain in [
            json!({}),
            json!({"attachments": []}),
            json!({"attachments": null}),
        ] {
            let before = plain.clone();
            attach(&mut plain, "attachments", None).unwrap();
            assert_eq!(plain, before);
        }
    }

    /// A release-only argument reaches a server on a release and on nothing
    /// else, and only a server that says it takes it; it is never staged.
    #[test]
    fn a_release_only_argument_is_the_releases_alone() {
        let keys = &["expect_recipients", "recipients"];
        let held = json!({"body": "hi", "expect_recipients": {"to": ["priya@example.edu"]}});

        let why = release_only_refusal(&held, keys, false, keys).unwrap();
        assert_eq!(
            why,
            "`expect_recipients` is set when a reviewed draft is released, and never by a \
             call. Nothing was sent. Leave it out."
        );
        assert_eq!(release_only_refusal(&held, keys, true, keys), None);
        let why = release_only_refusal(&held, keys, true, &[]).unwrap();
        assert!(
            why.contains("older than this mecha") && why.contains("Nothing was sent."),
            "{why}"
        );
        // Not set is not held: an ordinary call is untouched on every path,
        // and an older server is no reason to refuse it.
        for plain in [json!({"body": "hi"}), json!({"expect_recipients": null})] {
            for releasing in [false, true] {
                assert_eq!(release_only_refusal(&plain, keys, releasing, &[]), None);
            }
            assert!(release_only_at_staging(&plain, keys).is_ok());
        }
        let why = release_only_at_staging(&held, keys).unwrap_err();
        assert!(why.contains("never by a call"), "{why}");
        let both = json!({"expect_recipients": {}, "recipients": {}});
        let why = release_only_refusal(&both, keys, true, &["expect_recipients"]).unwrap();
        assert!(why.contains("`recipients`"), "{why}");
        assert!(release_only_at_staging(&json!({"recipients":null}), keys).is_err());
    }

    /// A server says it takes the argument in the entry's `_meta`, where no
    /// model reads, and anything else there is "it does not".
    #[test]
    fn a_server_says_what_it_takes_from_a_release_outside_its_schema() {
        assert_eq!(RELEASE_ONLY_META, "mecha-factory.ai/release-only");
        let key = "expect_recipients";
        let says = |meta: Value| server_takes_release_only(&json!({"_meta": meta}), key);
        assert!(says(json!({RELEASE_ONLY_META: ["expect_recipients"]})));
        assert!(says(
            json!({RELEASE_ONLY_META: ["other", "expect_recipients"]})
        ));
        for no in [
            json!({}),
            json!({RELEASE_ONLY_META: []}),
            json!({RELEASE_ONLY_META: ["other"]}),
            json!({RELEASE_ONLY_META: "expect_recipients"}),
            json!({RELEASE_ONLY_META: true}),
            json!(null),
        ] {
            assert!(!says(no.clone()), "{no}");
        }
        // The schema naming it is not the server saying so.
        assert!(!server_takes_release_only(
            &json!({"inputSchema": {"properties": {"expect_recipients": {}}}}),
            key
        ));
    }

    /// The jail decides what may be pinned, and a model cannot hand in a
    /// pin of its own.
    #[test]
    fn what_cannot_be_pinned_is_refused_by_name() {
        let dir = scratch("refuse");
        std::fs::write(dir.join("secret.txt"), b"outside the chat").unwrap();
        std::fs::write(dir.join("chat/a.txt"), b"a").unwrap();
        std::fs::create_dir_all(dir.join("chat/sub")).unwrap();
        std::fs::write(dir.join("chat/sub/A.txt"), b"b").unwrap();
        let outbox = dir.join("outbox");
        for (bad, says) in [
            (json!(["../secret.txt"]), "cannot attach"),
            (json!(["missing.pdf"]), "cannot attach"),
            (json!(["sub"]), "not a file"),
            (
                json!([{"name": "x", "sha256": "0".repeat(64), "size": 1}]),
                "file paths and nothing else",
            ),
            (json!("a.txt"), "must be a list"),
            (json!(["a.txt", "sub/A.txt"]), "would be named"),
        ] {
            let mut args = json!({"attachments": bad});
            let why = pin(&mut args, "attachments", &ctx(&dir), &outbox).unwrap_err();
            assert!(why.contains(says), "{why}");
        }
        // And nothing was kept on the way to any refusal: the first file of
        // the same-name pair was read, and must not be left in the store.
        assert!(
            !store_dir(&outbox).exists()
                || std::fs::read_dir(store_dir(&outbox))
                    .unwrap()
                    .next()
                    .is_none(),
            "a refused draft left a kept copy nothing names"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    /// A kept copy that is not the reviewed file, or a pin that names no
    /// hash, sends nothing.
    #[test]
    fn a_kept_copy_that_changed_sends_nothing() {
        let dir = scratch("tamper");
        std::fs::write(dir.join("chat/a.txt"), b"reviewed").unwrap();
        let outbox = dir.join("outbox");
        let mut args = json!({"attachments": ["a.txt"]});
        pin(&mut args, "attachments", &ctx(&dir), &outbox).unwrap();
        let sha = args["attachments"][0]["sha256"]
            .as_str()
            .unwrap()
            .to_string();
        std::fs::write(store_dir(&outbox).join(&sha), b"swapped!").unwrap();
        let why = attach(&mut args.clone(), "attachments", Some(&store_dir(&outbox))).unwrap_err();
        assert!(why.contains("not the file that was reviewed"), "{why}");
        // A hash that is a path is not a hash.
        let mut forged =
            json!({"attachments": [{"name": "x", "sha256": "../../etc/passwd", "size": 1}]});
        let why = attach(&mut forged, "attachments", Some(&store_dir(&outbox))).unwrap_err();
        assert!(why.contains("never pinned"), "{why}");
        std::fs::remove_dir_all(dir).ok();
    }
}
