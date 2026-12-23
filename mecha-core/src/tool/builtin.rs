//! Built-in tools. No server required — these are ordinary Rust functions.
//!
//! Every filesystem path here arrives as model output, so it goes through
//! [`ToolCtx::resolve`] before it reaches the filesystem. Shell commands are
//! likewise untrusted: they run under the approval gate, not around it.

use super::{Capabilities, DenialCause, Egress, Tool, ToolCtx, ToolOutput};
use crate::grant::Access;
use crate::sandbox::Sandbox;
use anyhow::Result;
use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{json, Value};
use std::sync::Arc;

pub fn all(sandbox: Arc<Sandbox>) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(FsRead),
        Arc::new(FsWrite),
        Arc::new(FsEdit),
        Arc::new(FsList),
        Arc::new(Shell::new(sandbox)),
        Arc::new(HttpFetch),
        Arc::new(super::todo::TodoTool::new()),
        Arc::new(super::goal_context::GoalContext),
    ]
}

/// Model output can be enormous; truncate at a size that stays readable in
/// context instead of blowing the window on one file.
const MAX_OUTPUT_BYTES: usize = 200_000;

/// The most a cut `fs_read`'s notice adds beside its path: the fixed text
/// and four numbers (size, limit, line, line) of at most 20 digits each,
/// with room to spare.
const NOTICE_BYTES: usize = 512;

/// `raw` as lossy text of at most `cap` bytes, and how many of `raw`'s bytes
/// it shows. Nothing is appended: every caller says a cut **first**, because
/// the dispatch's cap (`cap_result`) keeps a result's head, and a note after
/// the text lands in the part it spills (`fs_read`'s incident, 2026-11-01).
/// The count is of `raw`, because each invalid sequence decodes to a
/// three-byte U+FFFD: cutting the decoded text and counting it, a 100 KB PNG
/// was "100000 bytes, the first 200000 shown" (review of #798).
fn lossy_prefix(raw: &[u8], cap: usize) -> (String, usize) {
    let mut text = String::with_capacity(raw.len().min(cap));
    let mut used = 0;
    for chunk in raw.utf8_chunks() {
        let valid = chunk.valid();
        let room = cap - text.len();
        if valid.len() > room {
            let mut cut = room;
            while !valid.is_char_boundary(cut) {
                cut -= 1;
            }
            text.push_str(&valid[..cut]);
            return (text, used + cut);
        }
        text.push_str(valid);
        used += valid.len();
        if !chunk.invalid().is_empty() {
            if cap - text.len() < char::REPLACEMENT_CHARACTER.len_utf8() {
                return (text, used);
            }
            text.push(char::REPLACEMENT_CHARACTER);
            used += chunk.invalid().len();
        }
    }
    (text, used)
}

fn arg_str<'a>(input: &'a Value, key: &str) -> Result<&'a str> {
    input
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("missing required string argument `{key}`"))
}

pub struct FsRead;

#[async_trait]
impl Tool for FsRead {
    fn repeatable_read(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "fs_read"
    }

    /// A path outside the workspace asks the owner, Claude Code's way
    /// ([`ToolCtx::ask_for_path`]); a yes opens its folder for the rest of
    /// the conversation before this call runs.
    fn needs_a_person(&self, input: &Value, ctx: &ToolCtx) -> Option<super::PersonAsk> {
        ctx.ask_for_path(self.name(), input.get("path")?.as_str()?, Access::Read)
    }

    fn description(&self) -> &str {
        "Read a UTF-8 text file from the workspace. Use `offset` and `limit` (1-indexed lines) \
         to read part of a large file."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Path relative to the workspace root, or absolute inside it or inside a directory the owner granted."},
                "offset": {"type": "integer", "description": "First line to return, 1-indexed."},
                "limit": {"type": "integer", "description": "Maximum number of lines to return."}
            },
            "required": ["path"]
        })
    }

    fn read_only(&self) -> bool {
        true
    }

    fn capabilities(&self) -> Capabilities {
        // Your files are the definition of private data.
        Capabilities::default().private()
    }

    fn effect(&self) -> Option<crate::tool::effect::Effect> {
        Some(crate::tool::effect::Effect::Read)
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let path = ctx.resolve_for(arg_str(&input, "path")?, Access::Read)?;
        let offset = input
            .get("offset")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1);
        // Skipped lines cost I/O outside the returned-byte budget.
        if ctx.wait_check && offset > 1 {
            return Ok(ToolOutput::err(
                "A task check must read from the start of a file.",
            ));
        }
        let limit = input.get("limit").and_then(Value::as_u64);
        // A program's read goes to the program, not the context window the
        // turn cap protects (only what the program prints comes back), so it
        // may hold the file up to the program's own host-byte limit
        // (`CODE-MODE-DESIGN.md` §3, §5).
        //
        // The notice is prepended, so a program's cut read leaves room for
        // it: capped at the room alone, every cut read came to the room plus
        // the notice, and the host-byte charge refused it whole where the
        // program used to get the first 200 KB (review of #796). The room is
        // the path as the notice *shows* it: `display` writes each byte of a
        // non-UTF-8 name as a three-byte U+FFFD, so the raw length undercounts.
        let shown = path.display().to_string();
        let cap = match ctx.program_room {
            Some(room) => room
                .min(crate::tool::code::defaults::HOST_BYTES)
                .saturating_sub(NOTICE_BYTES + shown.len()),
            None => MAX_OUTPUT_BYTES,
        };
        // A program with less room than the notice reads nothing. Read anyway,
        // it was cut at byte 0 of line 1 and told that line alone was too
        // long for fs_read, about a file of short lines (review of #796).
        if cap == 0 && ctx.program_room.is_some() {
            // Without the path, so the refusal fits a room a long path would
            // not, rather than be charged and raised as the limit (review of
            // #798).
            return Ok(ToolOutput::err(
                "The file was not read: this program has too little left of its limit on \
                 tool results to hold any of it.",
            ));
        }
        let text = match read_file_window(&path, offset, limit, cap).await {
            Ok((text, None)) => text,
            // **The cut is said first, with the file's size.** It used to be a
            // line after the text, and the dispatch's 24 KB cap keeps the head:
            // the note landed in the spill file's tail, the marker said "the
            // first 24000 of 200068 bytes", and a model reading on through the
            // spill took its end for the file's. It reported a 1.5 MB log as
            // two days long with no failures in it (2026-11-01).
            Ok((_, Some(_))) if ctx.wait_check => {
                return Ok(ToolOutput::err(
                    "The file exceeds the check's remaining tool bytes.",
                ));
            }
            Ok((text, Some(line))) => {
                let size = tokio::fs::metadata(&path)
                    .await
                    .map(|m| m.len().to_string())
                    .unwrap_or_else(|_| "an unknown number of".into());
                // A cut inside the line the read began on kept no whole line,
                // so its offset would repeat this read: one line is longer
                // than the limit, and `fs_read` has no byte offset to get
                // past it (a minified JSON log, a one-line CSV). Saying "read
                // on with offset N" there loops (review of #796).
                let on = if line == offset {
                    format!(
                        "line {line} alone is longer than that, so no offset gets past it \
                         with fs_read"
                    )
                } else {
                    format!("read on with offset {line}")
                };
                // Inside a program the text is the program's to search; to a
                // turn, a program is how to search all of it at once.
                // The path as the model wrote it, so the call can be copied;
                // `...` past a length the notice's reserve was not sized for.
                let on = if ctx.code_offered && ctx.program_room.is_none() {
                    let asked = arg_str(&input, "path")?;
                    let path = if asked.len() <= 160 && !asked.contains(['"', '\\', '\n']) {
                        format!("\"{asked}\"")
                    } else {
                        "...".to_string()
                    };
                    format!(
                        "{on}, or search all of it in one step with `code`, as in \
                         grep(fs_read(path={path}), pattern)"
                    )
                } else {
                    on
                };
                format!(
                    "[truncated: {} is {size} bytes, and this read stopped at its {cap}-byte \
                     limit partway through line {line}. This is not the whole file: {on}.]\n\n\
                     {text}",
                    shown
                )
            }
            Err(e) => {
                // **A binary file is a different failure and has to say so.**
                // `read_to_string` reports "stream did not contain valid
                // UTF-8", which names the mechanism and not the problem, so a
                // model handed a screenshot reads it as "that read failed"
                // and retries the same idea through `shell` — measured
                // 2026-08-21, where `file` and `ls -la` each cost the user an
                // approval card on a phone before the run concluded what the
                // first error already knew. The convention this repository
                // states for tool errors is that the error says what to do
                // instead; this one said nothing.
                //
                // Named by extension rather than by sniffing, because the
                // answer only has to be good enough to redirect: what a model
                // needs here is "stop trying to read this as text", and for
                // an image, who *can* look at it.
                if e.kind() == std::io::ErrorKind::InvalidData {
                    let size = tokio::fs::metadata(&path)
                        .await
                        .map(|m| m.len())
                        .unwrap_or(0);
                    let what = crate::message::image_media_type(&path)
                        .map(|m| format!("an image ({m})"))
                        .unwrap_or_else(|| "a binary file".to_string());
                    let advice = if crate::message::image_media_type(&path).is_some() {
                        " Nothing you can call will turn it into text. If it was attached to \
                         this conversation you can already see it; if image_view is among your \
                         tools, it can show you the picture; otherwise say so rather than \
                         describing it."
                    } else if crate::office::has_office_extension(&path) {
                        " If document_read is among your tools, it reads spreadsheets and Word \
                         files as text."
                    } else {
                        ""
                    };
                    return Ok(ToolOutput::err(format!(
                        "{} is {what}, {size} bytes — not a UTF-8 text file, so there is nothing \
                         here to read.{advice}",
                        path.display(),
                    )));
                }
                return Ok(ToolOutput::err(format!(
                    "cannot read {}: {e}",
                    path.display()
                )));
            }
        };

        Ok(ToolOutput::ok(text))
    }
}

async fn read_file_window(
    path: &std::path::Path,
    offset: u64,
    limit: Option<u64>,
    cap: usize,
) -> std::io::Result<(String, Option<u64>)> {
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    // A workspace can contain a FIFO. Open without waiting for its writer,
    // then reject anything that is not a regular file before reading it.
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK);
    let file = options.open(path).await?;
    let meta = file.metadata().await?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    // Sized once, to the file or the cap and the byte past it: grown by
    // doubling, a program's 64 MB read held a 128 MB buffer (review of #796).
    // An offset or a `limit` reads a window of unknown size, so it grows as
    // before rather than hold a whole file's room for its tail or ten lines.
    let size = usize::try_from(meta.len()).unwrap_or(usize::MAX);
    let capacity = if offset == 1 && limit.is_none() {
        size.min(cap).saturating_add(1)
    } else {
        0
    };
    read_text_window(
        &mut tokio::io::BufReader::new(file),
        offset,
        limit,
        cap,
        capacity,
    )
    .await
}

/// Skip unwanted lines without allocating them; stop after the requested
/// lines or one byte beyond `cap`, even for a single huge line. The text
/// comes back with the line the cut fell on, if one did, for the caller to
/// say first; nothing is appended to the text. `capacity` sizes the buffer,
/// which becomes the text without a copy.
async fn read_text_window<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    offset: u64,
    limit: Option<u64>,
    cap: usize,
    capacity: usize,
) -> std::io::Result<(String, Option<u64>)> {
    use tokio::io::AsyncBufReadExt;
    let selected = offset != 1 || limit.is_some();
    let mut line = 1u64;
    let mut remaining = limit.unwrap_or(u64::MAX);
    let mut bytes = Vec::with_capacity(capacity);
    while remaining > 0 && bytes.len() <= cap {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            break;
        }
        let newline = buf.iter().position(|&b| b == b'\n');
        let mut take = newline.map_or(buf.len(), |i| i + 1);
        if line >= offset {
            take = take.min(cap + 1 - bytes.len());
            bytes.extend_from_slice(&buf[..take]);
            if newline.is_some_and(|i| i + 1 == take) {
                remaining -= 1;
            }
        }
        if newline.is_some_and(|i| i + 1 == take) {
            line = line.saturating_add(1);
        }
        reader.consume(take);
    }
    let truncated = bytes.len() > cap;
    if truncated {
        bytes.truncate(cap);
    }
    // A cap may bisect a UTF-8 character. Only that incomplete suffix is
    // dropped; an invalid sequence in the returned region is still an error.
    match std::str::from_utf8(&bytes) {
        Ok(_) => {}
        Err(e) if truncated && e.error_len().is_none() => bytes.truncate(e.valid_up_to()),
        Err(e) => return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
    }
    let text = String::from_utf8(bytes).expect("validated above");
    // The line to read on from, as the loop counted it: the line the cut
    // bisected (reading on overlaps a little, the safe direction), or, when
    // the cut fell just before a newline, the first line not read. Counting
    // the kept text's newlines instead named the line before in that case,
    // and for a first line that fitted to its last byte said no offset got
    // past it, where offset 2 read on (review of #796).
    let cut = truncated.then_some(line);
    let text = if selected {
        text.lines().collect::<Vec<_>>().join("\n")
    } else {
        text
    };
    Ok((text, cut))
}

/// Create or replace a file without following a symlink at its final
/// component.
///
/// `ToolCtx::resolve` already refuses a symlink it can see, but approval is
/// sequential and execution concurrent, so a link planted by a sibling call
/// in the same turn (`shell: ln -s ~/.mecha/… x` beside `fs_write x`) can
/// appear between the check and the open. `O_NOFOLLOW` makes the open itself
/// refuse, so the jail does not depend on nothing changing in between. The
/// directory components are still followed — those are the canonicalized
/// root, and a race on them is a race the kernel wins for us only with
/// `openat2`, which is not portable to the macOS this also builds on.
pub(crate) async fn write_no_follow(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW);
    let mut file = options.open(path).await?;
    file.write_all(bytes).await?;
    file.flush().await
}

pub struct FsWrite;

#[async_trait]
impl Tool for FsWrite {
    fn name(&self) -> &str {
        "fs_write"
    }

    /// A path outside the workspace asks the owner, Claude Code's way
    /// ([`ToolCtx::ask_for_path`]); a yes opens its folder for the rest of
    /// the conversation before this call runs.
    fn needs_a_person(&self, input: &Value, ctx: &ToolCtx) -> Option<super::PersonAsk> {
        ctx.ask_for_path(self.name(), input.get("path")?.as_str()?, Access::Write)
    }

    fn description(&self) -> &str {
        "Create a file or replace its entire contents. To change part of an existing file, \
         prefer fs_edit."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "content": {"type": "string"}
            },
            "required": ["path", "content"]
        })
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default().destructive()
    }

    /// Writes inside the jail only; `destructive` is its capability, and the
    /// resolver puts `Workspace` ahead of that row.
    fn effect(&self) -> Option<crate::tool::effect::Effect> {
        Some(crate::tool::effect::Effect::Workspace)
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let path = ctx.resolve_for(arg_str(&input, "path")?, Access::Write)?;
        let content = arg_str(&input, "content")?;
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        match write_no_follow(&path, content.as_bytes()).await {
            Ok(()) => Ok(ToolOutput::ok(format!(
                "wrote {} bytes to {}",
                content.len(),
                path.display()
            ))),
            Err(e) => Ok(ToolOutput::err(format!(
                "cannot write {}: {e}",
                path.display()
            ))),
        }
    }
}

pub struct FsEdit;

#[async_trait]
impl Tool for FsEdit {
    fn name(&self) -> &str {
        "fs_edit"
    }

    /// A path outside the workspace asks the owner, Claude Code's way
    /// ([`ToolCtx::ask_for_path`]); a yes opens its folder for the rest of
    /// the conversation before this call runs.
    fn needs_a_person(&self, input: &Value, ctx: &ToolCtx) -> Option<super::PersonAsk> {
        ctx.ask_for_path(self.name(), input.get("path")?.as_str()?, Access::Write)
    }

    fn description(&self) -> &str {
        "Replace one exact occurrence of `old` with `new` in a file. Fails if `old` appears \
         zero times or more than once, so include enough surrounding context to be unique."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "old": {"type": "string", "description": "Exact text to replace, including indentation."},
                "new": {"type": "string"}
            },
            "required": ["path", "old", "new"]
        })
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default().destructive()
    }

    /// As `fs_write`.
    fn effect(&self) -> Option<crate::tool::effect::Effect> {
        Some(crate::tool::effect::Effect::Workspace)
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let path = ctx.resolve_for(arg_str(&input, "path")?, Access::Write)?;
        let old = arg_str(&input, "old")?;
        let new = arg_str(&input, "new")?;

        let text = match tokio::fs::read_to_string(&path).await {
            Ok(t) => t,
            Err(e) => {
                return Ok(ToolOutput::err(format!(
                    "cannot read {}: {e}",
                    path.display()
                )))
            }
        };

        // Ambiguity here silently edits the wrong line, so refuse instead.
        match text.matches(old).count() {
            0 => return Ok(ToolOutput::err("`old` does not appear in the file")),
            1 => {}
            n => {
                return Ok(ToolOutput::err(format!(
                    "`old` appears {n} times; include more surrounding context to make it unique"
                )))
            }
        }

        write_no_follow(&path, text.replacen(old, new, 1).as_bytes()).await?;
        Ok(ToolOutput::ok(format!("edited {}", path.display())))
    }
}

pub struct FsList;

#[async_trait]
impl Tool for FsList {
    fn repeatable_read(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "fs_list"
    }

    /// A path outside the workspace asks the owner, Claude Code's way
    /// ([`ToolCtx::ask_for_path`]); a yes opens its folder for the rest of
    /// the conversation before this call runs.
    fn needs_a_person(&self, input: &Value, ctx: &ToolCtx) -> Option<super::PersonAsk> {
        ctx.ask_for_path(self.name(), input.get("path")?.as_str()?, Access::Read)
    }

    fn description(&self) -> &str {
        "List the entries of a directory. Directories are suffixed with `/`."
    }

    fn lists_names(&self) -> bool {
        true
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Defaults to the workspace root; absolute inside it or inside a directory the owner granted."}
            }
        })
    }

    fn read_only(&self) -> bool {
        true
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default().private()
    }

    fn effect(&self) -> Option<crate::tool::effect::Effect> {
        Some(crate::tool::effect::Effect::Read)
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let raw = input.get("path").and_then(Value::as_str).unwrap_or(".");
        let path = ctx.resolve_for(raw, Access::Read)?;
        let mut entries = match tokio::fs::read_dir(&path).await {
            Ok(e) => e,
            Err(e) => {
                return Ok(ToolOutput::err(format!(
                    "cannot list {}: {e}",
                    path.display()
                )))
            }
        };

        let mut out = Vec::new();
        let mut room = if ctx.wait_check {
            ctx.program_room.unwrap_or(0)
        } else {
            usize::MAX
        };
        while let Some(entry) = entries.next_entry().await? {
            let is_dir = entry.file_type().await.map(|t| t.is_dir()).unwrap_or(false);
            let name = entry.file_name().to_string_lossy().to_string();
            // Bound the listing before collecting and sorting a whole
            // directory a program cannot hold.
            let bytes = name.len() + usize::from(is_dir) + usize::from(!out.is_empty());
            let Some(left) = room.checked_sub(bytes) else {
                return Ok(ToolOutput::err(
                    "Directory listing exceeds the program's remaining tool bytes.",
                ));
            };
            room = left;
            out.push(if is_dir { format!("{name}/") } else { name });
        }
        out.sort();
        Ok(ToolOutput::ok(if out.is_empty() {
            "(empty directory)".to_string()
        } else {
            out.join("\n")
        }))
    }
}

/// Runs commands, confined by whatever [`Sandbox`] it was built with.
///
/// The policy lives on the tool rather than in [`ToolCtx`] because it decides
/// the tool's *capabilities*, and `capabilities()` has no context to consult.
/// The workspace still comes from the context at call time, so per-run jails —
/// an eval case's private copy of a fixture — are confined to that copy.
pub struct Shell {
    sandbox: Arc<Sandbox>,
}

impl Shell {
    pub fn new(sandbox: Arc<Sandbox>) -> Self {
        Shell { sandbox }
    }
}

#[async_trait]
impl Tool for Shell {
    fn name(&self) -> &str {
        "shell"
    }

    /// Confined, it says what it cannot see. A model reading an empty `ls ~`
    /// from inside the sandbox concluded the owner's folders did not exist,
    /// searched `/` for them and told the owner so (2026-10-18). Chosen once
    /// from the sandbox the tool was built with, so the bytes are stable for
    /// the life of the agent and the cached prefix is untouched turn to turn.
    fn description(&self) -> &str {
        if self.sandbox.is_enabled() {
            "Run a shell command in the workspace and return its combined stdout and stderr. \
             The command runs to completion; long-running or interactive commands will time \
             out. It runs confined: it sees the workspace, any directory the owner granted, \
             and a read-only system. Everything else, the owner's home included, is hidden \
             from it, not absent, so an empty `ls` or a fruitless `find` outside the \
             workspace means nothing. To reach a directory there, ask the owner with \
             `request_access` if you have it."
        } else {
            "Run a shell command in the workspace and return its combined stdout and stderr. \
             The command runs to completion; long-running or interactive commands will time out."
        }
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string"},
                "cwd": {"type": "string", "description": "Working directory, defaults to the workspace root."}
            },
            "required": ["command"]
        })
    }

    /// Two facts, both the sandbox's: what a command writes stays in the
    /// workspace (bwrap or docker with no `writable` mount — and
    /// `Sandbox::preflight` stops a run whose sandbox does not work), and
    /// nothing in it reaches the network. A `writable` mount lets code
    /// delete outside the workspace, where a `forbid` on `rm` cannot see
    /// it (review of #1001), and a backend that only narrows the network
    /// does not close it; neither earns this. A `readable` mount does not
    /// lose it: what is read there has no way out. Asked of the sandbox
    /// the call will run in, grants mounted, as `call` builds it: a write
    /// grant is a `writable` mount by another door, and keeps the floor;
    /// a read grant does not.
    fn confines_commands(&self, ctx: &ToolCtx) -> bool {
        let sandbox = self.sandbox.with_grants(&ctx.grants.all());
        sandbox.writes_stay_in_workspace() && !sandbox.can_reach_network()
    }

    fn capabilities(&self) -> Capabilities {
        // Unconfined, `shell` is universal: it reads your machine, it can
        // `curl` data out, and it can delete things. Taint tracking cannot see
        // inside a command, so it is deliberately NOT marked as an untrusted
        // *source* — the mitigation for that is the sandbox, not a label.
        //
        // Confined without a network, it stops being an exfiltration route, and
        // *that* is the claim the sandbox earns: the interlock can stop
        // refusing outbound-looking work that provably cannot go anywhere. It
        // narrows only because something else enforces it — see
        // `Sandbox::preflight`, which refuses to start if it doesn't.
        //
        // `private_data` stays true regardless. A confined shell still reads
        // the workspace, and `fs_read` — which reads exactly the same files —
        // is marked private on the grounds that your files are the definition
        // of private data. Narrowing it here would open a hole rather than
        // close one: `shell: cat secrets` would set no taint where
        // `fs_read: secrets` does, and the cheapest way around the interlock
        // would be to use the more dangerous tool.
        Capabilities {
            private_data: true,
            untrusted_input: false,
            // `Chosen`: an unconfined shell can `curl` any host the model
            // names, which is the complete channel. Confinement removes the
            // route entirely rather than narrowing its class.
            egress: if self.sandbox.can_reach_network() {
                Egress::Chosen
            } else {
                Egress::None
            },
            destructive: true,
        }
    }

    // Which condition set `external_send` decides the remedy, and only this
    // tool knows: no sandbox at all and a sandbox sharing the host's network
    // produce the same capability bit with different one-line fixes. Confined
    // without a network the bit is off, the interlock never fires on this
    // tool, and there is rightly nothing to say.
    fn denial_remedy(&self, _cause: DenialCause) -> Option<String> {
        // The same answer to both controls, and deliberately so: confinement
        // removes the route rather than narrowing its class, so `can_send()`
        // goes false and the leak guard stops firing along with the interlock.
        // `web_search` is the tool where the two answers differ.
        if !self.sandbox.is_enabled() {
            Some(
                "The durable fix is confinement, not looser policy: add `[sandbox]` \
                 with `kind = \"bwrap\"` or `\"docker\"` and `network = false` to \
                 ~/.mecha/config.toml. A confined shell cannot send, so local \
                 commands stop tripping this interlock entirely."
                    .into(),
            )
        } else if self.sandbox.backend() == crate::sandbox::Backend::Landlock {
            // Before the generic network branch, because a landlocked shell
            // reports reachable regardless of `network`, and "set network =
            // false" would be advice the operator may have already followed.
            Some(
                "The landlock sandbox confines files but cannot close the network \
                 (UDP is not restrictable), so shell still counts as a send route \
                 whatever `network` is set to. The interlock relaxation needs \
                 `kind = \"bwrap\"` or `\"docker\"` with `network = false`."
                    .into(),
            )
        } else if self.sandbox.can_reach_network() {
            Some(
                "The sandbox is on but shares the host's network (`network = true`), \
                 which is why shell still counts as a send route. Setting \
                 `network = false` in `[sandbox]` exempts local commands from this \
                 interlock."
                    .into(),
            )
        } else {
            None
        }
    }

    /// Jailed to the workspace when confined. Unconfined, or confined with a
    /// network, its egress is `Chosen`, which resolves `Irreversible` first.
    fn effect(&self) -> Option<crate::tool::effect::Effect> {
        Some(crate::tool::effect::Effect::Workspace)
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let command = arg_str(&input, "command")?;
        // Through the grants, like the file tools: the sandbox mounts every
        // grant below, and a shell that could not `cd` into a directory the
        // same call mounts would be the disagreement `with_grants` exists to
        // end, reached from the other side (review of #711). Read is enough
        // to stand in a directory; what the command may write there is the
        // mount's to say.
        let cwd = match input.get("cwd").and_then(Value::as_str) {
            Some(c) => ctx.resolve_for(c, Access::Read)?,
            None => ctx.workspace.clone(),
        };

        // A sandbox that cannot be built refuses the call. Running the command
        // unconfined instead would silently break the promise the capabilities
        // above are making on its behalf.
        // Every command learns whether a person is in the run that ran it —
        // how `mecha tasks set` refuses a closure from a run with nobody
        // present (`closure::decide`). Unstamped reads as `unknown`, which
        // refuses; the value is a fact about the run, never a secret.
        let posture = ctx
            .run_posture
            .map(|p| p.as_str())
            .unwrap_or(crate::closure::RunPosture::UNKNOWN);
        // The owner's grants, mounted for this call: a live one may have
        // arrived since the last (`Sandbox::with_grants`).
        let granted = ctx.grants.all();
        let sandbox = if granted.is_empty() {
            None
        } else {
            Some(self.sandbox.with_grants(&granted))
        };
        let sandbox = sandbox.as_ref().unwrap_or(&self.sandbox);
        let mut command = match sandbox.command_with_env(
            command,
            &ctx.workspace,
            &cwd,
            &[(crate::closure::POSTURE_ENV, posture)],
        ) {
            Ok(c) => c,
            Err(e) => {
                return Ok(ToolOutput::err(format!(
                    "refusing to run: the {} sandbox could not be set up ({e:#}). \
                     Nothing was executed.",
                    sandbox.backend().as_str()
                )))
            }
        };

        // Streams are drained with a cap rather than collected with
        // `output()`: a command can print without bound, and the harness must
        // not buffer without bound on its behalf. `kill_on_drop` also closes
        // an older hole — without it, a timed-out command kept running after
        // the run had reported it dead.
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);

        // **Every command is registered, harness-side, with its run's
        // posture** (`shell_registry`; `APPRAISAL-WIRING-DESIGN.md` 1b-2).
        // `mecha tasks set` reads the posture from here, where the command
        // text cannot reach, not from `POSTURE_ENV`, which it can set. A
        // registry that cannot be opened, or a registration that cannot be
        // written, refuses the call: an unregistered command is
        // indistinguishable from the owner's own terminal to the closure
        // check, and the silently-degrading guard says a protection that
        // cannot run stops the run. Declared before the child so it is
        // dropped after it: the entry outlives the process it names.
        // Under every guard home (`shell_registry::write_roots`), so a harness
        // that itself runs under a `MECHA_HOME` is still found by a command
        // that redirects again (review of #294).
        // An incognito chat names its own root instead (`ToolCtx::shell_registry`).
        let roots = match &ctx.shell_registry {
            // Outside the jail, or a command could edit its own entry
            // (`ToolCtx::shell_registry`'s contract) — refused in every build,
            // since a guard that cannot hold must stop the run.
            Some(root) if root.starts_with(&ctx.workspace) => {
                return Ok(ToolOutput::err(
                    "refusing to run: the shell registry is inside the workspace, so a \
                     command could edit its own entry. Nothing was executed.",
                ))
            }
            Some(root) => Ok(vec![root.clone()]),
            None => crate::shell_registry::write_roots(),
        };
        let registries = match roots.and_then(|roots| {
            roots
                .into_iter()
                .map(crate::shell_registry::ShellRegistry::open)
                .collect::<Result<Vec<_>>>()
        }) {
            // No registry to write to is no protection: refused like one
            // that could not be opened (review of #294).
            Ok(r) if !r.is_empty() => r,
            Ok(_) => {
                return Ok(ToolOutput::err(
                    "refusing to run: no shell registry to register the command in. \
                     Nothing was executed.",
                ))
            }
            Err(e) => {
                return Ok(ToolOutput::err(format!(
                    "refusing to run: the shell registry could not be opened ({e:#}). \
                     Nothing was executed."
                )))
            }
        };
        let mut _registrations: Vec<crate::shell_registry::Registration> = Vec::new();
        let mut child = match command.spawn() {
            Ok(c) => c,
            Err(e) => return Ok(ToolOutput::err(format!("cannot run command: {e}"))),
        };
        // A child with no pid has already been reaped — but it may have left
        // a grandchild, which is what the registry exists to place, so it is
        // refused like a registration that failed (review of #294). tokio
        // answers `None` only after the child was awaited, so this is a shape
        // guarantee, not a live path.
        let registered = match child.id() {
            Some(pid) => registries
                .iter()
                .map(|r| {
                    r.register(pid, ctx.run_posture, ctx.call_id.as_deref())
                        .map_err(|e| format!("{e:#}"))
                })
                .collect::<std::result::Result<Vec<_>, _>>(),
            None => Err("the command exited before it could be named".to_string()),
        };
        match registered {
            Ok(r) => _registrations = r,
            Err(e) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Ok(ToolOutput::err(format!(
                    "refusing to run: the command could not be registered ({e}); it \
                     was stopped as soon as it started."
                )));
            }
        }
        let out_pipe = child.stdout.take();
        let err_pipe = child.stderr.take();

        let fut = async {
            tokio::join!(
                drain_capped(out_pipe, MAX_OUTPUT_BYTES),
                drain_capped(err_pipe, MAX_OUTPUT_BYTES),
                child.wait(),
            )
        };
        let ((stdout, out_total), (stderr, err_total), status) =
            match tokio::time::timeout(ctx.shell_timeout, fut).await {
                Err(_) => {
                    return Ok(ToolOutput::err(format!(
                        "command timed out after {}s",
                        ctx.shell_timeout.as_secs()
                    )))
                }
                Ok(v) => v,
            };
        let status = match status {
            Ok(s) => s,
            Err(e) => return Ok(ToolOutput::err(format!("cannot run command: {e}"))),
        };

        let (mut body, out_shown) = lossy_prefix(&stdout, MAX_OUTPUT_BYTES);
        if !stderr.is_empty() && !body.is_empty() && !body.ends_with('\n') {
            body.push('\n');
        }
        let (err_text, err_shown) =
            lossy_prefix(&stderr, MAX_OUTPUT_BYTES.saturating_sub(body.len()));
        body.push_str(&err_text);
        let cut = out_total > out_shown as u64 || err_total > err_shown as u64;
        if body.trim().is_empty() {
            body.push_str("(no output)");
        }
        // **The cut is said first, with what the command really wrote.** It
        // was a line after the text, which the dispatch's head cut moves into
        // the spill file — the shape that read a 1.5 MB log as "0 failures"
        // through `fs_read` (2026-11-01). Each stream is counted, because
        // stderr comes second and a full stdout leaves none of it shown: an
        // error the model is not told it missed reads as a clean run.
        if cut {
            let wrote = if err_total == 0 {
                format!(
                    "the command wrote {out_total} bytes, and only the first {out_shown} are shown"
                )
            } else {
                format!(
                    "the command wrote {out_total} bytes to stdout (the first {out_shown} shown) \
                     and {err_total} to stderr (the first {err_shown} shown)"
                )
            };
            body = format!(
                "[truncated: {wrote}. This is not all of it: redirect the output to a file and \
                 read that with fs_read, or narrow the command.]\n\n{body}"
            );
        }

        let code = status.code().unwrap_or(-1);
        if code != 0 {
            body = format!("exit status {code}\n{body}");
        }
        Ok(ToolOutput {
            deferred: None,
            program: None,
            reads: Vec::new(),
            content: body,
            is_error: code != 0,
            failure_kind: matches!(code, 126 | 127)
                .then_some(super::ToolFailureKind::ShellNotRunnable),
            external: false,
            refusal: false,
            not_dispatched: false,
            closes: None,
            image: None,
        })
    }
}

/// Read a child's stream to EOF, keeping at most `cap` bytes and discarding
/// the rest as it arrives. Discarding matters as much as capping: a reader
/// that simply stopped would fill the pipe and deadlock the child against a
/// harness that has already decided not to keep the output.
async fn drain_capped(
    pipe: Option<impl tokio::io::AsyncRead + Unpin>,
    cap: usize,
) -> (Vec<u8>, u64) {
    use tokio::io::AsyncReadExt;
    let Some(mut pipe) = pipe else {
        return (Vec::new(), 0);
    };
    let mut kept = Vec::new();
    // Every byte the pipe carried, kept or not: the cut notice says how much
    // the command wrote, not how much was held.
    let mut total = 0u64;
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let take = n.min(cap.saturating_sub(kept.len()));
                kept.extend_from_slice(&buf[..take]);
                total += n as u64;
            }
        }
    }
    (kept, total)
}

pub mod page;

pub struct HttpFetch;

#[async_trait]
impl Tool for HttpFetch {
    fn name(&self) -> &str {
        "http_fetch"
    }

    fn description(&self) -> &str {
        "Fetch a URL over HTTP(S) and return the response body as text."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {"type": "string"}
            },
            "required": ["url"]
        })
    }

    fn read_only(&self) -> bool {
        // Read-only with respect to *your* data — but see `capabilities`: a GET
        // is also an exfiltration channel, because the payload fits in the URL.
        true
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default().untrusted().sends()
    }

    /// A GET. Its egress is `Chosen` — the model picks the host and the
    /// payload fits in a query string — which resolves `Irreversible`.
    fn effect(&self) -> Option<crate::tool::effect::Effect> {
        Some(crate::tool::effect::Effect::Read)
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let url = arg_str(&input, "url")?;
        Ok(match fetch_vetted(url, ctx).await? {
            Fetched::Done(out) => out,
            Fetched::Redirect { status, target } => ToolOutput::err(format!(
                "{status} redirect to {} — not followed. Call http_fetch again with that URL if you want it.",
                target.as_deref().unwrap_or("(no location header)")
            ))
            .from_outside(),
        })
    }
}

/// What one vetted GET came back with.
pub(crate) enum Fetched {
    /// A body, or a failure — either way the answer to give the model.
    Done(ToolOutput),
    /// The server asked to be fetched somewhere else, and nothing followed
    /// it. The target is the server's words, not a vetted URL: whoever
    /// follows it must vet it again, hop by hop.
    Redirect {
        status: reqwest::StatusCode,
        /// `None` when the header is missing or not UTF-8. A value both
        /// callers must handle rather than a placeholder string: `web_open`
        /// resolves the target against the page, and "(no location header)"
        /// is a perfectly good relative path (found in review of #276).
        target: Option<String>,
    },
}

/// The client one vetted hop is made with: no redirect followed, and the
/// connection pinned to the addresses `check_url` passed.
fn vetted_client_builder(
    vetted: Option<&(String, Vec<std::net::SocketAddr>)>,
) -> reqwest::ClientBuilder {
    let mut builder = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        // Following a redirect re-opens everything check_url just closed:
        // a public host can 302 straight to 169.254.169.254.
        .redirect(reqwest::redirect::Policy::none());
    // Pin the connection to the addresses that passed the private-IP
    // check. Without this the client re-resolves the hostname itself, and
    // a DNS answer with TTL 0 can hand the check a public address and the
    // connection 169.254.169.254 — the classic rebinding TOCTOU.
    if let Some((host, addrs)) = vetted {
        builder = builder
            .resolve_to_addrs(host, addrs)
            // A proxy named in the environment resolves the host itself,
            // so the pin above is never consulted and the check is advice
            // again: the same hole, opened by `HTTPS_PROXY` in place of
            // DNS. With the guard on, the connection is made from here.
            // With it off there is no pin to lose, and a proxy is used as
            // before.
            .no_proxy();
    }
    builder
}

fn vetted_client(
    vetted: Option<&(String, Vec<std::net::SocketAddr>)>,
) -> reqwest::Result<reqwest::Client> {
    vetted_client_builder(vetted).build()
}

/// One GET of `url`, vetted by `check_url` and pinned to the addresses that
/// passed it, with redirects reported rather than followed.
///
/// Shared by `http_fetch`, which hands a redirect back to the model, and
/// `web_open`, which follows it — each hop through this function again, so
/// every hop is vetted and pinned like the first.
pub(crate) async fn fetch_vetted(url: &str, ctx: &ToolCtx) -> Result<Fetched> {
    let vetted = match check_url(url, ctx).await {
        Ok(v) => v,
        Err(e) => return Ok(Fetched::Done(ToolOutput::err(e.to_string()))),
    };

    let client = vetted_client(vetted.as_ref())?;
    // Every failure past this point is `from_outside`: the redirect
    // target is a header the remote server chose, and a transport error's
    // text can carry what the far end said. An error built clean let
    // attacker-chosen text enter the conversation untainted.
    //
    // Chosen, not overlooked: a DNS failure or a refused connection is
    // reqwest's own words with no packet from the far end, and marking it
    // external over-taints — one fetch at an unreachable host arms the
    // untrusted leg for the rest of the conversation. It stays marked
    // because a TLS alert *can* carry server-chosen strings and the two are
    // not told apart from `reqwest::Error` without matching on its kinds,
    // and over-taint fails closed. The loop's own errors follow the other
    // rule (`run_tools`: an `Err` before the wire is never external);
    // this tool touched the wire, so it marks.
    let resp = match client.get(url).send().await {
        Ok(r) => r,
        Err(e) => {
            return Ok(Fetched::Done(
                ToolOutput::err(format!("request failed: {e}")).from_outside(),
            ))
        }
    };

    Ok(chat_response(resp).await)
}

async fn chat_response(resp: reqwest::Response) -> Fetched {
    if resp.status().is_redirection() {
        let target = resp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        return Fetched::Redirect {
            status: resp.status(),
            target,
        };
    }

    let status = resp.status();
    // Read at most one byte past the cap, then stop — `.text()` buffers
    // however much the server chooses to send, and the server is the
    // untrusted side of this call. The notice below marks the cut.
    let format = page::TextFormat::from_headers(resp.headers());
    let length = resp.content_length();
    let mut whole = true;
    let mut raw: Vec<u8> = Vec::new();
    let mut body_stream = resp.bytes_stream();
    while let Some(chunk) = body_stream.next().await {
        match chunk {
            Ok(c) => raw.extend_from_slice(&c),
            Err(e) => {
                // A body that broke partway is still what the far end
                // sent — a malformed chunk, a bad encoding — and the
                // conversation may already hold part of a hostile page.
                return Fetched::Done(
                    ToolOutput::err(format!("reading the response body failed: {e}"))
                        .from_outside(),
                );
            }
        }
        if raw.len() > MAX_OUTPUT_BYTES {
            whole = false;
            break;
        }
    }
    let (body, shown) = match format {
        Some(format) => format.chat_prefix(&raw),
        None => lossy_prefix(&raw, MAX_OUTPUT_BYTES),
    };
    // **The cut is said first**, as `fs_read`'s is: the dispatch keeps a
    // result's head, and a note after the body moved into the spill file.
    // The size is what is known, never the bytes held: a read that stopped
    // early knows only the server's Content-Length, if it sent one, or that
    // there was more (the old note gave the bytes held as the body's size).
    let notice = if shown < raw.len() {
        let size = match (whole, length) {
            (true, _) => format!("{} bytes", raw.len()),
            (false, Some(n)) if n >= raw.len() as u64 => {
                format!("{n} bytes by its Content-Length")
            }
            (false, _) => format!("more than {} bytes", raw.len()),
        };
        format!(
            "[truncated: the body is {size}, and only the first {shown} are shown. This is not \
             the whole response, and http_fetch cannot fetch the rest of it.]\n"
        )
    } else {
        String::new()
    };
    // The body is third-party content even on a 4xx — an injection hides
    // just as well in an error page.
    Fetched::Done(ToolOutput {
        deferred: None,
        program: None,
        reads: Vec::new(),
        content: format!("HTTP {status}\n{notice}\n{body}"),
        is_error: !status.is_success(),
        failure_kind: None,
        external: true,
        refusal: false,
        not_dispatched: false,
        closes: None,
        image: None,
    })
}

/// Also checked before a chat offers a sample, without doing DNS.
pub(super) fn check_domain(host: &str, policy: &crate::config::SecurityConfig) -> Result<()> {
    let matches = |pattern: &str| {
        let pattern = pattern.trim_start_matches('.').to_ascii_lowercase();
        host == pattern || host.ends_with(&format!(".{pattern}"))
    };

    if policy.blocked_domains.iter().any(|d| matches(d)) {
        anyhow::bail!("{host} is on the blocked-domain list");
    }
    if !policy.allowed_domains.is_empty() && !policy.allowed_domains.iter().any(|d| matches(d)) {
        anyhow::bail!("{host} is not on the allowed-domain list");
    }

    Ok(())
}

/// Refuse a URL before any packet leaves. Model output decides where this
/// request goes, so "it's just a GET" is not a defense: the LAN, localhost,
/// and cloud metadata endpoints are all reachable from here by default.
///
/// Returns the host and the addresses that passed the private-IP check, so
/// the caller can pin the connection to exactly those — a check that lets the
/// client resolve again afterwards is only advice. `None` when the private-IP
/// guard is off and there is nothing to pin.
async fn check_url(
    url: &str,
    ctx: &ToolCtx,
) -> Result<Option<(String, Vec<std::net::SocketAddr>)>> {
    let parsed = reqwest::Url::parse(url).map_err(|e| anyhow::anyhow!("invalid url: {e}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => anyhow::bail!("scheme {other:?} is not allowed (use http or https)"),
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("url has no host"))?
        .to_ascii_lowercase();

    let policy = &ctx.security;
    check_domain(&host, policy)?;

    if policy.block_private_ips {
        // Resolve first and check every address: a hostname under the
        // attacker's control can point at 127.0.0.1 or the metadata service.
        let port = parsed.port_or_known_default().unwrap_or(80);
        // A URL spells an IPv6 address in brackets and the resolver takes
        // it bare. Asked with the brackets on, every IPv6 literal failed
        // to resolve, a public one included, so none was ever judged.
        let name = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host.as_str());
        let addrs = tokio::net::lookup_host((name, port))
            .await
            .map_err(|e| anyhow::anyhow!("cannot resolve {host}: {e}"))?;

        let mut vetted = Vec::new();
        for addr in addrs {
            // One list, shared with the mail renderer and the vault, so the
            // three cannot come to disagree (`mecha-netguard`).
            if mecha_netguard::is_internal(&addr.ip()) {
                anyhow::bail!(
                    "{host} resolves to the internal address {} — refused",
                    addr.ip()
                );
            }
            vetted.push(addr);
        }
        if vetted.is_empty() {
            anyhow::bail!("{host} did not resolve to any address");
        }
        return Ok(Some((host, vetted)));
    }

    Ok(None)
}

/// Summarise the middle of the transcript now, rather than when the threshold
/// says so.
///
/// **The one tool whose whole effect is on the harness.** It rewrites nothing
/// itself — a tool has no access to the transcript — it sets the flag the loop
/// reads between turns, on `cancel`'s precedent. `docs/GOAL-SYSTEM-DESIGN.md`
/// §7's table puts the compaction threshold in the row with **no adversary**,
/// where a disposition may take over from a constant outright; this is that
/// takeover, and the model is the disposition.
///
/// Three decisions:
///
/// - **It only ever adds a compaction.** The loop's condition is `asked ||
///   over(...)`, so the structural floor is untouched and no reasoning the
///   model does — or is steered into by something it read — can make a run
///   compact *later* than it would have. §7.3's monotonicity, and the reason
///   handing this decision over is safe rather than merely convenient. The
///   lever an attacker gets points at "compact too eagerly", which is
///   annoying and visible.
/// - **It is not approved and not `destructive`.** Compaction is lossy but not
///   irreversible: the loop snapshots each pre-rewrite state onto
///   `Conversation::rewritten`, the session records them, and `recall`
///   searches the union of everything the transcript ever held. A
///   confirmation on a routine reversible action is what teaches people to
///   approve without reading, which is what the outbox's confirmations then
///   have to fight.
/// - **No arguments.** Nothing about *how* to compact is the model's to
///   choose — the cut point has to be legal, and `compact.rs` is the pure,
///   unit-tested code that decides where. All the model contributes is
///   *when*, which is the part it knows and the harness does not: how much of
///   its own plan is left.
pub struct CompactTool;

#[async_trait]
impl Tool for CompactTool {
    fn name(&self) -> &str {
        "compact"
    }

    // `todo` is deliberately not named here: it is an ordinary builtin, so
    // `[tools] disabled` or a `--tool` allowlist can leave it out, and pointing
    // the model at an absent tool spends a turn on a call that can only fail.
    // The reading rides on `todo`'s own result when both are present, and needs
    // no announcement when they are not.
    //
    // **`recall` was named here and is not any more, on the same rule and for
    // a heavier reason.** It is registered only by the session-recording
    // front-ends — `chat`, the TUI, and `mecha run --resume` — so a trigger, a
    // fresh `mecha run`, a Slack thread and `mecha serve` all get `compact`
    // without it. Naming it there spends a turn on a call that cannot succeed,
    // which is the `todo` argument; but it also asserted the thing that makes
    // this tool safe to leave unapproved — that the summary is *recoverable* —
    // to exactly the runs where it is not. A description is a promise about
    // the surface, and this one could not keep it on most of them.
    fn description(&self) -> &str {
        "Summarise the earlier part of this conversation to free context, before starting \
         the next step of your plan. Takes effect before your next turn: earlier tool \
         results are replaced by a summary, so do this at a boundary — after finishing a \
         step, not in the middle of one."
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    fn read_only(&self) -> bool {
        true
    }

    fn capabilities(&self) -> Capabilities {
        // Reaches nobody and reads nothing of the user's: it acts on the
        // conversation the model is already holding. Not `destructive`
        // either — see the type docs.
        Capabilities::default()
    }

    async fn call(&self, _input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let Some(flag) = &ctx.compact_requested else {
            // An expected failure the model can route around, per the
            // convention: say what is true rather than erroring the run.
            return Ok(ToolOutput::err(
                "compaction is not enabled for this run, so there is nothing to request; \
                 continue without it.",
            ));
        };
        flag.store(true, std::sync::atomic::Ordering::Relaxed);
        Ok(ToolOutput::ok(
            "Requested. The transcript will be summarised before your next turn.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::{Backend, SandboxConfig};
    use crate::tool::ToolCtx;

    fn shell_with(kind: Backend, network: bool) -> Shell {
        Shell::new(Arc::new(Sandbox::new(SandboxConfig {
            kind,
            network,
            ..SandboxConfig::default()
        })))
    }

    /// Only a sandbox that is on and closes the network lets `shell` say
    /// its commands are confined, which is what lifts the approval rules'
    /// inline-eval floor. Landlock narrows the network without closing it.
    #[test]
    fn shell_says_its_commands_are_confined_only_behind_a_closed_sandbox() {
        assert!(shell_with(Backend::Bwrap, false).confines_commands(&ToolCtx::default()));
        assert!(shell_with(Backend::Docker, false).confines_commands(&ToolCtx::default()));
        assert!(!shell_with(Backend::Bwrap, true).confines_commands(&ToolCtx::default()));
        assert!(!shell_with(Backend::None, false).confines_commands(&ToolCtx::default()));
        assert!(!shell_with(Backend::Landlock, false).confines_commands(&ToolCtx::default()));
        let mounting = |writable: &[&str], readable: &[&str]| {
            Shell::new(Arc::new(Sandbox::new(SandboxConfig {
                kind: Backend::Bwrap,
                network: false,
                writable: writable.iter().map(std::path::PathBuf::from).collect(),
                readable: readable.iter().map(std::path::PathBuf::from).collect(),
                ..SandboxConfig::default()
            })))
        };
        // Code that can write outside the workspace can delete there.
        assert!(!mounting(&["/srv/projects"], &[]).confines_commands(&ToolCtx::default()));
        // The owner's grants are mounts made per call: a write grant is a
        // place outside the workspace, a read grant is not.
        use crate::grant::{Access, Grant, Grants, Source};
        let granting = |access| ToolCtx {
            grants: Grants::standing(vec![Grant {
                path: "/srv/papers".into(),
                access,
                source: Source::Config,
            }]),
            ..ToolCtx::default()
        };
        let shell = shell_with(Backend::Bwrap, false);
        assert!(!shell.confines_commands(&granting(Access::Write)));
        assert!(shell.confines_commands(&granting(Access::Read)));
        // A toolchain mounted read-only changes nothing it can do.
        assert!(mounting(&[], &["/opt/toolchain"]).confines_commands(&ToolCtx::default()));
    }

    /// The built-ins' effect classes (`tool::effect`, ROLLOUT-DESIGN.md
    /// §3.2). Each row also states what `read_only()` says, because a class
    /// derived from it is the naive build this axis exists to replace: it
    /// would call `http_fetch` a read and `shell` and `fs_write` the same
    /// thing.
    #[test]
    fn the_builtins_declare_their_effect_class() {
        use crate::tool::effect::{class_of, EffectClass};
        let cases: [(&dyn Tool, bool, EffectClass); 7] = [
            (&FsRead, true, EffectClass::Read),
            (&FsList, true, EffectClass::Read),
            (&FsWrite, false, EffectClass::Workspace),
            (&FsEdit, false, EffectClass::Workspace),
            // A GET the model aims: `read_only()`, and `Chosen`.
            (&HttpFetch, true, EffectClass::Irreversible),
            // Confined with no network: jailed to the workspace, ahead of
            // its `destructive`.
            (
                &shell_with(Backend::Bwrap, false),
                false,
                EffectClass::Workspace,
            ),
            // Unconfined: `Chosen`, ahead of `Workspace`.
            (
                &shell_with(Backend::None, false),
                false,
                EffectClass::Irreversible,
            ),
        ];
        for (tool, read_only, class) in cases {
            assert_eq!(tool.read_only(), read_only, "{}", tool.name());
            assert_eq!(class_of(tool, false), class, "{}", tool.name());
        }
        // Confined but with a network is still a channel the model aims.
        assert_eq!(
            class_of(&shell_with(Backend::Bwrap, true), false),
            EffectClass::Irreversible
        );
        // `todo` and `compact` act on the run's own state, which no class
        // in §3.2 names: undeclared, and owed a ruling, not a guess.
        assert_eq!(
            class_of(&super::super::todo::TodoTool::new(), false),
            EffectClass::Undeclared
        );
        assert_eq!(class_of(&CompactTool, false), EffectClass::Undeclared);
    }

    /// A background run's approver in its own folder (the owner's ruling,
    /// 2026-12-12): what stays inside the folder goes ahead, and every other
    /// call that would have asked is the machine's no.
    #[tokio::test]
    async fn a_work_folder_approver_passes_what_stays_in_the_folder_and_nothing_else() {
        use crate::tool::{Approver, Decision, WorkFolderApprover};
        let input = serde_json::json!({});
        let approver = WorkFolderApprover {
            routed: Vec::new(),
            commands_confined: true,
        };
        let passes: [&dyn Tool; 3] = [&FsWrite, &FsEdit, &shell_with(Backend::Bwrap, false)];
        for tool in passes {
            assert_eq!(
                approver.approve(tool, &input).await,
                Decision::Allow,
                "{}",
                tool.name()
            );
        }
        // A shell the sandbox does not hold, one with a network, and tools
        // nobody has classified: refused, and as policy, never as the owner.
        let refused: [&dyn Tool; 4] = [
            &shell_with(Backend::None, false),
            &shell_with(Backend::Bwrap, true),
            &super::super::todo::TodoTool::new(),
            &CompactTool,
        ];
        for tool in refused {
            match approver.approve(tool, &input).await {
                Decision::Blocked(why) => assert!(why.contains("nobody is at this run"), "{why}"),
                other => panic!("{} was not refused: {other:?}", tool.name()),
            }
        }
        // A name the operator routed is the outbox's, whatever it declares.
        let routing = WorkFolderApprover {
            routed: vec!["fs_write".into()],
            commands_confined: true,
        };
        assert!(matches!(
            routing.approve(&FsWrite, &input).await,
            Decision::Blocked(_)
        ));
        // A sandbox with a writable mount outside the workspace: `shell`
        // still resolves `Workspace`, since its class keys on the network,
        // and its commands can delete there. Refused, and the file tools,
        // which the jail bounds, are not (review of #1021).
        let mounted = Shell::new(Arc::new(Sandbox::new(SandboxConfig {
            kind: Backend::Bwrap,
            network: false,
            writable: vec![std::path::PathBuf::from("/srv/projects")],
            ..SandboxConfig::default()
        })));
        assert_eq!(
            crate::tool::effect::class_of(&mounted, false),
            crate::tool::effect::EffectClass::Workspace,
            "the class alone would have passed it"
        );
        assert!(!mounted.confines_commands(&ToolCtx::default()));
        let loose = WorkFolderApprover {
            routed: Vec::new(),
            commands_confined: mounted.confines_commands(&ToolCtx::default()),
        };
        assert!(matches!(
            loose.approve(&mounted, &input).await,
            Decision::Blocked(_)
        ));
        assert_eq!(loose.approve(&FsWrite, &input).await, Decision::Allow);
        // The whole passing set over the built-ins, in a sandbox that holds
        // `shell`: a fourth name here is a tool every background task run
        // calls with nobody asked, so adding one is a decision, made here.
        let confined = Arc::new(Sandbox::new(SandboxConfig {
            kind: Backend::Bwrap,
            network: false,
            ..SandboxConfig::default()
        }));
        let passing: Vec<String> = all(confined)
            .into_iter()
            .filter(|t| !t.read_only() && approver.passes(t.as_ref()))
            .map(|t| t.name().to_string())
            .collect();
        assert_eq!(passing, ["fs_write", "fs_edit", "shell"], "{passing:?}");
        // A server's tool is never passed, whatever class it resolves: the
        // first-party table gives two mail tools this class.
        struct FromServer;
        #[async_trait::async_trait]
        impl Tool for FromServer {
            fn name(&self) -> &str {
                "mail_attachment_get"
            }
            fn description(&self) -> &str {
                "saves an attachment"
            }
            fn input_schema(&self) -> Value {
                serde_json::json!({ "type": "object" })
            }
            fn effect(&self) -> Option<crate::tool::effect::Effect> {
                Some(crate::tool::effect::Effect::Workspace)
            }
            fn provided_by_a_server(&self) -> bool {
                true
            }
            async fn call(&self, _: Value, _: &ToolCtx) -> Result<ToolOutput> {
                Ok(ToolOutput::ok("saved"))
            }
        }
        assert_eq!(
            crate::tool::effect::class_of(&FromServer, false),
            crate::tool::effect::EffectClass::Workspace
        );
        assert!(matches!(
            approver.approve(&FromServer, &input).await,
            Decision::Blocked(_)
        ));
        // An approval rule's allow is still the yes nobody is here to give.
        assert_eq!(approver.permit(&CompactTool, &input).await, Decision::Allow);
        // And every question for a person is refused, a grant among them.
        assert!(matches!(
            approver.escalate_access(&FsWrite, &input, "outside").await,
            Decision::Blocked(_)
        ));
        assert!(matches!(
            approver.consult(&FsWrite, &input, "a rule asks").await,
            Decision::Blocked(_)
        ));
    }

    /// `shell` may stand in a granted directory, as the file tools may read
    /// it: the call mounts the grant, and a `cwd` the same call refused
    /// would leave the mount unreachable (review of #711). Without the grant
    /// the jail still refuses it.
    #[tokio::test]
    async fn shell_may_stand_in_a_granted_directory_and_nowhere_else() {
        use crate::grant::{Access, Grant, Grants, Source};
        let ws = std::env::temp_dir().join(format!("mecha-cwd-ws-{}", uuid::Uuid::new_v4()));
        let papers = std::env::temp_dir().join(format!("mecha-cwd-g-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&papers).unwrap();
        let papers = papers.canonicalize().unwrap();
        let shell = shell_with(Backend::None, false);
        let input = json!({"command": "pwd", "cwd": papers.display().to_string()});
        let jailed = ToolCtx {
            workspace: ws.clone(),
            shell_timeout: std::time::Duration::from_secs(5),
            ..ToolCtx::default()
        };
        assert!(shell.call(input.clone(), &jailed).await.is_err());

        let granted = ToolCtx {
            grants: Grants::standing(vec![Grant {
                path: papers.clone(),
                access: Access::Read,
                source: Source::Config,
            }]),
            ..jailed
        };
        let out = shell.call(input, &granted).await.unwrap();
        assert!(!out.is_error, "{}", out.content);
        assert!(
            out.content.contains(&papers.display().to_string()),
            "{}",
            out.content
        );
        std::fs::remove_dir_all(&ws).ok();
        std::fs::remove_dir_all(&papers).ok();
    }

    /// The race `ToolCtx::resolve` cannot close on its own: a link that
    /// appears between the containment check and the open. The open itself
    /// must refuse to follow, or a same-turn `shell` sibling can redirect a
    /// write anywhere the process can reach.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_writer_refuses_to_follow_a_symlink_planted_after_the_check() {
        let dir = std::env::temp_dir().join(format!("mecha-nofollow-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("outside").join("planted.txt");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let err = write_no_follow(&link, b"payload").await.unwrap_err();
        assert!(!target.exists(), "the target must not be created: {err}");

        // An ordinary path is unaffected.
        write_no_follow(&dir.join("plain.txt"), b"ok")
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("plain.txt")).unwrap(),
            "ok"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn confining_the_shell_closes_the_send_route_and_nothing_else() {
        let loose = shell_with(Backend::None, false).capabilities();
        assert!(loose.private_data && loose.destructive);
        assert_eq!(
            loose.egress,
            Egress::Chosen,
            "an unconfined shell can curl any host the model names"
        );

        // The one thing the sandbox earns: with no network, a command cannot
        // carry anything off the machine, so it is no longer a trifecta sink.
        let confined = shell_with(Backend::Bwrap, false).capabilities();
        assert!(!confined.can_send(), "no network means no way out");
        assert!(confined.destructive, "it can still destroy the workspace");

        // Confined *with* a network is a way out again.
        assert!(shell_with(Backend::Bwrap, true).capabilities().can_send());
    }

    /// Every command learns the posture of the run that ran it, and an
    /// unstamped run reads as `unknown` — the value `mecha tasks set` refuses.
    #[tokio::test]
    async fn every_command_sees_its_runs_posture_and_unstamped_reads_unknown() {
        let dir = std::env::temp_dir().join(format!("mecha-posture-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let shell = shell_with(Backend::None, false);
        let echo = serde_json::json!({"command": "printf %s \"$MECHA_RUN_POSTURE\""});
        let mut ctx = ToolCtx {
            workspace: dir.clone(),
            ..ToolCtx::default()
        };
        let out = shell.call(echo.clone(), &ctx).await.unwrap();
        assert!(out.content.contains("unknown"), "{}", out.content);
        ctx.run_posture = Some(crate::closure::RunPosture::Delegated);
        let out = shell.call(echo, &ctx).await.unwrap();
        assert!(out.content.contains("delegated"), "{}", out.content);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The command is registered, harness-side, while it runs — by its own
    /// pid, with the run's posture — and the entry is gone once it exits
    /// (`shell_registry`, 1b-2). The command reads its own entry: `$$` is
    /// the registered child's pid for an unconfined `sh -c`.
    #[tokio::test]
    async fn every_command_is_registered_with_its_posture_while_it_runs() {
        let dir = std::env::temp_dir().join(format!("mecha-shellreg-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = crate::shell_registry::ShellRegistry::default_root().unwrap();
        let shell = shell_with(Backend::None, false);
        let ctx = ToolCtx {
            workspace: dir.clone(),
            run_posture: Some(crate::closure::RunPosture::Delegated),
            ..ToolCtx::default()
        };
        // The harness registers the command just *after* spawning it, so a
        // command that reads its entry at once can get there first (1 in ~40
        // parallel runs, 2026-09-25). Wait for it, bounded: the claim under
        // test is "registered while it runs", not "before its first
        // instruction" — which the product does not promise today.
        let read_own = serde_json::json!({
            "command": format!(
                "echo \"pid=$$\"; f='{}'/$$.json; i=0; \
                 while [ ! -f \"$f\" ] && [ $i -lt 40 ]; do sleep 0.05; i=$((i+1)); done; cat \"$f\"",
                root.display()
            )
        });
        let out = shell.call(read_own, &ctx).await.unwrap();
        assert!(!out.is_error, "{}", out.content);
        assert!(
            out.content.contains("\"posture\":\"delegated\""),
            "{}",
            out.content
        );
        let pid: u32 = out
            .content
            .lines()
            .find_map(|l| l.strip_prefix("pid="))
            .and_then(|p| p.trim().parse().ok())
            .expect("the command printed its pid");
        assert!(
            !root.join(format!("{pid}.json")).exists(),
            "the registration is removed when the command is done"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A context that names its own registry root (an incognito room's) is
    /// registered there and only there: the default root never sees the pid.
    #[tokio::test]
    async fn a_named_registry_root_replaces_the_guard_homes() {
        let base = std::env::temp_dir().join(format!("mecha-shellroot-{}", uuid::Uuid::new_v4()));
        let (dir, own) = (base.join("ws"), base.join("shells"));
        std::fs::create_dir_all(&dir).unwrap();
        let default = crate::shell_registry::ShellRegistry::default_root().unwrap();
        let shell = shell_with(Backend::None, false);
        let ctx = ToolCtx {
            workspace: dir.clone(),
            run_posture: Some(crate::closure::RunPosture::Interactive),
            shell_registry: Some(own.clone()),
            ..ToolCtx::default()
        };
        let read_own = serde_json::json!({
            "command": format!(
                "f='{}'/$$.json; i=0; \
                 while [ ! -f \"$f\" ] && [ $i -lt 40 ]; do sleep 0.05; i=$((i+1)); done; \
                 cat \"$f\"; if [ -f '{}'/$$.json ]; then echo LEAKED; fi",
                own.display(),
                default.display()
            )
        });
        let out = shell.call(read_own, &ctx).await.unwrap();
        assert!(!out.is_error, "{}", out.content);
        assert!(
            out.content.contains("\"posture\":\"interactive\""),
            "{}",
            out.content
        );
        assert!(!out.content.contains("LEAKED"), "{}", out.content);
        std::fs::remove_dir_all(&base).ok();
    }

    #[tokio::test]
    async fn a_registry_root_inside_the_workspace_is_refused() {
        let dir = std::env::temp_dir().join(format!("mecha-shellin-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let shell = shell_with(Backend::None, false);
        let ctx = ToolCtx {
            workspace: dir.clone(),
            shell_registry: Some(dir.join("shells")),
            ..ToolCtx::default()
        };
        let out = shell
            .call(serde_json::json!({"command": "touch ran"}), &ctx)
            .await
            .unwrap();
        assert!(
            out.is_error && out.content.contains("inside the workspace"),
            "{}",
            out.content
        );
        assert!(!dir.join("ran").exists(), "nothing was executed");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_remedy_names_the_condition_that_set_the_bit() {
        // Unconfined: the fix is enabling the sandbox, and the remedy must
        // say so concretely enough to act on — section and the flag.
        let r = shell_with(Backend::None, false)
            .denial_remedy(DenialCause::Injection)
            .unwrap();
        assert!(r.contains("[sandbox]") && r.contains("network = false"));

        // Confined but sharing the host network: the sandbox is already on,
        // so advising the operator to enable it would be the same class of
        // dead-end advice this method exists to end. Only the flag.
        let r = shell_with(Backend::Bwrap, true)
            .denial_remedy(DenialCause::Injection)
            .unwrap();
        assert!(r.contains("network = false"));
        assert!(
            !r.contains("kind ="),
            "the sandbox is on; do not advise enabling it"
        );

        // Confined without a network: external_send is off, the interlock
        // never fires on this tool, and a remedy here would be advice for a
        // refusal that cannot happen.
        assert!(shell_with(Backend::Docker, false)
            .denial_remedy(DenialCause::Injection)
            .is_none());
    }

    #[test]
    fn a_confined_shell_is_still_private_because_it_still_reads_your_files() {
        // The hole this guards: if a sandboxed `shell` stopped counting as
        // private, `shell: cat secrets.txt` would set no taint while
        // `fs_read: secrets.txt` — the same bytes, the safer tool — would. The
        // cheapest route around the interlock must never be the more dangerous
        // tool.
        for (kind, network) in [
            (Backend::None, false),
            (Backend::Bwrap, false),
            (Backend::Docker, false),
        ] {
            assert!(
                shell_with(kind, network).capabilities().private_data,
                "{kind:?} shell reads the workspace, exactly as fs_read does"
            );
        }
        assert!(
            FsRead.capabilities().private_data,
            "the rule this is matching"
        );
    }

    fn ctx(dir: &std::path::Path) -> ToolCtx {
        ToolCtx {
            workspace: dir.to_path_buf(),
            shell_timeout: std::time::Duration::from_secs(5),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn escaping_the_workspace_is_refused() {
        let dir = std::env::temp_dir().join(format!("mecha-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = ctx(&dir);

        assert!(ctx.resolve("../../etc/passwd").is_err());
        assert!(ctx.resolve("/etc/passwd").is_err());
        assert!(ctx.resolve("notes.md").is_ok());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_command_that_floods_stdout_is_capped_not_buffered() {
        let dir = std::env::temp_dir().join(format!("mecha-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let shell = shell_with(Backend::None, false);

        // 1 MB of output against a 200 KB cap. The old `output()` collector
        // kept all of it in memory; a `yes` running to the timeout kept
        // gigabytes.
        let out = shell
            .call(
                json!({"command": "yes flood | head -c 1000000"}),
                &ctx(&dir),
            )
            .await
            .unwrap();

        assert!(!out.is_error, "{}", out.content);
        assert!(
            out.content.len() <= MAX_OUTPUT_BYTES + 300,
            "kept {} bytes",
            out.content.len()
        );
        // Said first, with what the command wrote rather than what was kept,
        // so the dispatch's head cut keeps it.
        let head = "[truncated: the command wrote 1000000 bytes, and only the first 200000 \
                    are shown. This is not all of it";
        assert!(out.content.starts_with(head), "{}", &out.content[..300]);
        let capped = crate::tool::cap_result(out.content.clone(), 24_000, None, "shell", "t");
        assert!(capped.starts_with(head));

        // A full stdout leaves no room for stderr, and the notice says so:
        // an error the model is not told it missed reads as a clean run.
        let out = shell
            .call(
                json!({"command": "yes flood | head -c 300000; echo boom >&2; exit 3"}),
                &ctx(&dir),
            )
            .await
            .unwrap();
        assert!(out.is_error);
        assert!(
            out.content.starts_with(
                "exit status 3\n[truncated: the command wrote 300000 bytes to stdout (the \
                 first 200000 shown) and 5 to stderr (the first 0 shown)."
            ),
            "{}",
            &out.content[..300]
        );

        // `LC_ALL=C`, or macOS's `tr` writes \377 as a two-byte UTF-8 `ÿ`.
        // Bytes that are not UTF-8 decode three to one, so 100 KB of them
        // overruns the cap as text: the notice counts the command's bytes,
        // never the decoded ones (review of #798: "the first 200000" of 100000).
        let out = shell
            .call(
                json!({"command": "head -c 100000 /dev/zero | LC_ALL=C tr '\\0' '\\377'"}),
                &ctx(&dir),
            )
            .await
            .unwrap();
        assert!(
            out.content.starts_with(
                "[truncated: the command wrote 100000 bytes, and only the first 66666 are shown."
            ),
            "{}",
            &out.content[..200]
        );

        // Output under the cap carries no notice.
        let out = shell
            .call(json!({"command": "echo fine"}), &ctx(&dir))
            .await
            .unwrap();
        assert_eq!(out.content, "fine\n");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn an_oversized_response_body_is_cut_at_the_cap_not_buffered_whole() {
        use tokio::io::AsyncWriteExt;

        // A local server that answers with 1 MB. The client must stop reading
        // at the cap — `.text()` would buffer whatever the server sent.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let (mut sock, _) = listener.accept().await.unwrap();
            // Read the request head before answering, so the client never
            // sees a response racing its own send.
            let mut req = Vec::new();
            let mut tmp = [0u8; 4096];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match sock.read(&mut tmp).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&tmp[..n]),
                }
            }
            let body = vec![b'a'; 1_000_000];
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = sock.write_all(head.as_bytes()).await;
            let _ = sock.write_all(&body).await;
            let _ = sock.shutdown().await;
        });

        // Loopback is the test server, so the private-IP guard steps aside.
        let ctx = ToolCtx {
            security: crate::config::SecurityConfig {
                block_private_ips: false,
                ..Default::default()
            },
            ..ToolCtx::default()
        };
        let out = HttpFetch
            .call(json!({"url": format!("http://{addr}/big")}), &ctx)
            .await
            .unwrap();

        assert!(out.external, "not an HTTP response: {}", out.content);
        assert!(
            out.content.len() <= MAX_OUTPUT_BYTES + 300,
            "kept {} bytes",
            out.content.len()
        );
        // Said first, under the status line, with the server's length rather
        // than the bytes held: the old note gave those as the body's size.
        assert!(
            out.content.starts_with(
                "HTTP 200 OK\n[truncated: the body is 1000000 bytes by its Content-Length, and \
                 only the first 200000 are shown. This is not the whole response"
            ),
            "{}",
            &out.content[..300]
        );
        let capped = crate::tool::cap_result(out.content.clone(), 24_000, None, "http_fetch", "t");
        assert!(capped.starts_with("HTTP 200 OK\n[truncated: the body is 1000000 bytes"));
    }

    #[tokio::test]
    async fn internal_addresses_are_refused_and_public_ones_come_back_pinned() {
        let ctx = ToolCtx::default();

        // Names and literals that resolve internally are refused outright.
        for url in [
            "http://localhost/x",
            "http://127.0.0.1/x",
            "http://169.254.169.254/meta",
            // Refused since the list became `mecha-netguard`'s: this
            // tool's own copy let a multicast address through, and an
            // internal IPv4 address behind the NAT64 prefix.
            "http://224.0.0.1/x",
            "http://[ff02::1]/x",
            "http://[64:ff9b::a00:1]/x",
            "http://[64:ff9b::a9fe:a9fe]/meta",
        ] {
            let err = check_url(url, &ctx).await.unwrap_err().to_string();
            assert!(err.contains("internal"), "{url}: {err}");
        }

        // An IPv6 literal is judged like any other address. It used to
        // fail before the check, brackets and all, as a name nobody had.
        let err = check_url("http://[::1]/x", &ctx)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("internal"), "{err}");
        let (host, addrs) = check_url("http://[2606:2800:220:1:248:1893:25c8:1946]:8080/x", &ctx)
            .await
            .unwrap()
            .expect("the guard is on, so there is a pin");
        assert_eq!(host, "[2606:2800:220:1:248:1893:25c8:1946]");
        assert_eq!(
            addrs,
            vec!["[2606:2800:220:1:248:1893:25c8:1946]:8080".parse().unwrap()]
        );

        // The NAT64 prefix in front of a public address is still public.
        assert!(check_url("http://[64:ff9b::5db8:d822]/x", &ctx)
            .await
            .is_ok());

        // A public literal passes, and the vetted addresses come back so the
        // caller can pin the connection to them — returning only Ok(()) here
        // is the rebinding hole: the client would resolve again on its own.
        let vetted = check_url("http://93.184.216.34/x", &ctx).await.unwrap();
        let (host, addrs) = vetted.expect("the private-IP guard is on, so there is a pin");
        assert_eq!(host, "93.184.216.34");
        assert_eq!(addrs, vec!["93.184.216.34:80".parse().unwrap()]);

        // With the guard off there is nothing to pin — the old behaviour.
        let open = ToolCtx {
            security: crate::config::SecurityConfig {
                block_private_ips: false,
                ..Default::default()
            },
            ..ToolCtx::default()
        };
        assert!(check_url("http://127.0.0.1/x", &open)
            .await
            .unwrap()
            .is_none());
    }

    /// A pinned connection goes to the address that was vetted, whatever
    /// proxy the environment names. The proxy would resolve the host
    /// itself, and the check would have vetted an address nothing
    /// connects to.
    ///
    /// The environment is the child's alone: this test runs itself again
    /// with the proxy variables set, since setting them here would hand a
    /// proxy to every other test in the process.
    #[tokio::test]
    async fn a_pinned_connection_ignores_a_proxy_from_the_environment() {
        const CHILD: &str = "MECHA_HTTP_FETCH_PROXY_TEST_CHILD";
        if let Ok(direct) = std::env::var(CHILD) {
            let addr: std::net::SocketAddr = direct.parse().unwrap();
            let vetted = ("pinned.example".to_string(), vec![addr]);
            let status = vetted_client(Some(&vetted))
                .unwrap()
                .get(format!("http://pinned.example:{}/x", addr.port()))
                .send()
                .await
                .unwrap()
                .status();
            assert_eq!(status, 200);
            return;
        }

        async fn listener() -> (
            std::net::SocketAddr,
            std::sync::Arc<std::sync::atomic::AtomicUsize>,
            tokio::task::JoinHandle<()>,
        ) {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let seen = count.clone();
            let task = tokio::spawn(async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let mut buf = [0; 4096];
                    let _ = socket.read(&mut buf).await;
                    let _ = socket
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .await;
                }
            });
            (addr, count, task)
        }

        let (direct, reached, direct_task) = listener().await;
        let (proxy, proxied, proxy_task) = listener().await;
        let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "tool::builtin::tests::a_pinned_connection_ignores_a_proxy_from_the_environment",
                "--nocapture",
            ])
            .env(CHILD, direct.to_string())
            .env("NO_PROXY", "")
            .env("no_proxy", "");
        for key in [
            "HTTP_PROXY",
            "http_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
        ] {
            command.env(key, format!("http://{proxy}"));
        }
        let output = command.output().await.unwrap();
        direct_task.abort();
        proxy_task.abort();
        let ord = std::sync::atomic::Ordering::SeqCst;
        assert_eq!(proxied.load(ord), 0, "the request went to the proxy");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(reached.load(ord), 1, "the vetted address was not reached");
    }

    #[tokio::test]
    async fn edit_refuses_ambiguous_matches() {
        let dir = std::env::temp_dir().join(format!("mecha-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f.txt"), "a\na\n").unwrap();

        let out = FsEdit
            .call(json!({"path": "f.txt", "old": "a", "new": "b"}), &ctx(&dir))
            .await
            .unwrap();
        assert!(out.is_error);
        assert!(out.content.contains("appears 2 times"));

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod read_window_tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, BufReader};

    #[tokio::test]
    async fn fs_read_does_not_decode_bytes_beyond_the_requested_lines() {
        let root = std::env::temp_dir().join(format!("mecha-read-window-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("mixed.txt"), b"wanted\n\xff").unwrap();
        let ctx = ToolCtx {
            workspace: root.clone(),
            ..ToolCtx::default()
        };
        let out = FsRead
            .call(json!({"path": "mixed.txt", "limit": 1}), &ctx)
            .await
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(out.content, "wanted");
    }

    #[tokio::test]
    async fn a_requested_line_returns_without_waiting_for_the_rest_of_the_file() {
        let (reader, mut writer) = tokio::io::duplex(64);
        writer.write_all(b"skip\r\nwanted\r\n").await.unwrap();
        // The writer remains open. Reading the whole stream would time out.
        let text = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            read_text_window(&mut BufReader::new(reader), 2, Some(1), MAX_OUTPUT_BYTES, 0),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(text, ("wanted".to_string(), None));
    }

    /// A file past the turn cap says so first, with its real size and the
    /// line to read on from, so the dispatch's head cut cannot hide it: the
    /// note used to follow the text, landed in the spill file's tail, and a
    /// model reported a 1.5 MB log as two days long (2026-11-01). The offset
    /// it names continues the read, and a program's read gets the whole file.
    #[tokio::test]
    async fn a_cut_read_says_so_first_and_a_program_reads_the_whole_file() {
        let dir = std::env::temp_dir().join(format!("mecha-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let body: String = (1..=40_000)
            .map(|i| format!("line {i:05} of the log\n"))
            .collect();
        std::fs::write(dir.join("big.log"), &body).unwrap();
        let ctx = |dir: &std::path::Path| ToolCtx {
            workspace: dir.to_path_buf(),
            ..Default::default()
        };
        let read =
            |input: Value, ctx: ToolCtx| async move { FsRead.call(input, &ctx).await.unwrap() };

        let out = read(json!({"path": "big.log"}), ctx(&dir)).await;
        let head = format!(
            "[truncated: {} is {} bytes, and this read stopped at its 200000-byte limit \
             partway through line ",
            dir.join("big.log").canonicalize().unwrap().display(),
            body.len()
        );
        assert!(out.content.starts_with(&head), "{}", &out.content[..300]);
        // After the dispatch's own cap, the note is still what the model reads.
        let capped = crate::tool::cap_result(out.content.clone(), 24_000, None, "fs_read", "t");
        assert!(capped.starts_with(&head));
        let line: u64 = out.content[head.len()..]
            .split('.')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(out
            .content
            .contains(&format!("read on with offset {line}.]")));
        let next = read(
            json!({"path": "big.log", "offset": line, "limit": 1}),
            ctx(&dir),
        )
        .await;
        let last_kept = out.content.trim_end().lines().last().unwrap();
        assert!(
            last_kept.len() <= next.content.len() && next.content.starts_with(last_kept),
            "offset {line} reads on from the cut: kept {last_kept:?}, next {:?}",
            next.content
        );

        // One line longer than the limit: its offset is the read just made,
        // so the notice says no offset gets past it rather than loop.
        std::fs::write(dir.join("one.json"), "x".repeat(300_000)).unwrap();
        let one = read(json!({"path": "one.json"}), ctx(&dir)).await;
        assert!(
            one.content.contains("line 1 alone is longer than that")
                && !one.content.contains("read on with offset"),
            "{}",
            &one.content[..300]
        );
        // A first line that fits the limit to its last byte, newline aside:
        // the cut is on the boundary, and the notice reads on from line 2.
        std::fs::write(dir.join("edge.log"), "a".repeat(200_000) + "\nsecond\n").unwrap();
        let edge = read(json!({"path": "edge.log"}), ctx(&dir)).await;
        assert!(
            edge.content.contains("read on with offset 2."),
            "{}",
            &edge.content[..300]
        );
        let on = read(json!({"path": "edge.log", "offset": 2}), ctx(&dir)).await;
        assert_eq!(on.content, "second");

        // In a run that offers `code`, the cut points at a program as the way
        // to search all of it, with the path as the model wrote it; inside a
        // program, where the text is already the program's, it does not.
        let offered = ToolCtx {
            code_offered: true,
            ..ctx(&dir)
        };
        let pointed = read(json!({"path": "big.log"}), offered.clone()).await;
        let note = pointed.content.lines().next().unwrap();
        assert!(
            note.ends_with(
                "or search all of it in one step with `code`, as in \
                 grep(fs_read(path=\"big.log\"), pattern).]"
            ),
            "{note}"
        );
        let in_program = ToolCtx {
            program_room: Some(250_000),
            ..offered
        };
        let inside = read(json!({"path": "big.log"}), in_program).await;
        assert!(
            !inside.content.contains("with `code`"),
            "{}",
            &inside.content[..300]
        );
        let later = read(
            json!({"path": "big.log", "offset": 7, "limit": 1}),
            ctx(&dir),
        )
        .await;
        assert!(
            !later.content.starts_with("[truncated"),
            "a short read is not cut"
        );

        let program = ToolCtx {
            program_room: Some(64 << 20),
            ..ctx(&dir)
        };
        let whole = read(json!({"path": "big.log"}), program).await;
        assert_eq!(whole.content, body, "a program's read is the whole file");
        // A program with little room left reads only that much, cut and
        // said, and notice and text together fit the room, so the program
        // can hold the handle the charge would otherwise refuse.
        let short = ToolCtx {
            program_room: Some(1000),
            ..ctx(&dir)
        };
        let cut = read(json!({"path": "big.log"}), short).await;
        assert!(
            cut.content.starts_with("[truncated:"),
            "{}",
            &cut.content[..200]
        );
        assert!(cut.content.len() <= 1000, "{} bytes", cut.content.len());
        assert!(
            cut.content.contains("line 00001 of the log"),
            "the read kept text"
        );
        // Less room than the notice: nothing is read, and the refusal says
        // why, rather than that line 1 alone is longer than the limit.
        let none = ToolCtx {
            program_room: Some(300),
            ..ctx(&dir)
        };
        let none = read(json!({"path": "big.log"}), none).await;
        assert!(none.is_error, "{}", none.content);
        assert!(none.content.contains("was not read"), "{}", none.content);
        assert!(!none.content.contains("alone is longer"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_lossy_prefix_counts_the_bytes_it_shows() {
        assert_eq!(lossy_prefix(b"ok", 10), ("ok".to_string(), 2));
        // Never bisects a character, and counts the bytes behind it.
        assert_eq!(
            lossy_prefix("h\u{e9}llo".as_bytes(), 2),
            ("h".to_string(), 1)
        );
        assert_eq!(
            lossy_prefix("h\u{e9}llo".as_bytes(), 3),
            ("h\u{e9}".to_string(), 3)
        );
        // Each invalid byte is a three-byte U+FFFD: the text fits the cap,
        // and the count is of the raw bytes it stands for.
        let (text, shown) = lossy_prefix(&[0xff; 100_000], 200_000);
        assert!(text.len() <= 200_000);
        assert_eq!(shown, 66_666);
        let (text, shown) = lossy_prefix(b"ab\xffcd", 4);
        assert_eq!((text.as_str(), shown), ("ab", 2), "no room for the U+FFFD");
    }

    /// The notice's room is the path as it is shown: `display` writes each
    /// byte of a non-UTF-8 name as a three-byte U+FFFD, so counted raw, a
    /// cut read under such a workspace overran the program's room. Linux
    /// only: APFS refuses a name that is not UTF-8, so macOS cannot make one.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_cut_reads_notice_fits_the_room_under_a_non_utf8_path() {
        use std::os::unix::ffi::OsStrExt;
        let root = std::env::temp_dir().join(format!("mecha-test-{}", uuid::Uuid::new_v4()));
        let dir = root.join(std::ffi::OsStr::from_bytes(&[0xff; 200]));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("big.log"), "line of the log\n".repeat(1000)).unwrap();
        let ctx = ToolCtx {
            workspace: dir.clone(),
            program_room: Some(5000),
            ..Default::default()
        };
        let out = FsRead.call(json!({"path": "big.log"}), &ctx).await.unwrap();
        assert!(
            out.content.starts_with("[truncated:"),
            "{}",
            &out.content[..100]
        );
        assert!(out.content.len() <= 5000, "{} bytes", out.content.len());
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_huge_single_line_is_capped_before_reading_the_tail() {
        let data = "é".repeat(MAX_OUTPUT_BYTES);
        let mut reader = data.as_bytes();
        let (result, cut) = read_text_window(&mut reader, 1, None, MAX_OUTPUT_BYTES, 0)
            .await
            .unwrap();
        assert!(result.starts_with(&"é".repeat(MAX_OUTPUT_BYTES / 2)));
        assert_eq!(cut, Some(1), "the cut fell on the only line");
        assert_eq!(reader.len(), data.len() - MAX_OUTPUT_BYTES - 1);
    }

    #[tokio::test]
    async fn window_semantics_match_lines_and_full_reads_preserve_newlines() {
        let data = "one\r\n\r\nthree\nfour";
        for offset in 1..=6 {
            for limit in [None, Some(0), Some(1), Some(3), Some(10)] {
                let (actual, cut) =
                    read_text_window(&mut data.as_bytes(), offset, limit, MAX_OUTPUT_BYTES, 0)
                        .await
                        .unwrap();
                assert_eq!(cut, None);
                let expected = if offset == 1 && limit.is_none() {
                    data.to_owned()
                } else {
                    data.lines()
                        .skip(offset as usize - 1)
                        .take(limit.unwrap_or(100) as usize)
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                assert_eq!(actual, expected, "offset={offset}, limit={limit:?}");
            }
        }
        assert!(
            read_text_window(&mut b"\xff".as_slice(), 1, None, MAX_OUTPUT_BYTES, 0)
                .await
                .is_err()
        );
        assert_eq!(
            read_text_window(&mut b"ok\n\xff".as_slice(), 1, Some(1), MAX_OUTPUT_BYTES, 0)
                .await
                .unwrap()
                .0,
            "ok"
        );
        // The cap falls inside a multibyte character and must not call it binary.
        let data = "€".repeat(MAX_OUTPUT_BYTES);
        let (_, cut) = read_text_window(&mut data.as_bytes(), 1, None, MAX_OUTPUT_BYTES, 0)
            .await
            .unwrap();
        assert!(cut.is_some());
    }
}
