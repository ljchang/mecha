//! The MCP face for documents: tool definitions and dispatch.
//!
//! **The capability labeling is the part worth not re-litigating**, and it
//! lands in the same three quadrants as the mail surface — but the middle one
//! is here for a different reason, and the reason is easy to miss.
//!
//! - **Reads** carry `readOnlyHint` and *not* `openWorldHint`. A document
//!   fetch travels only to googleapis.com, which already custodies the file.
//!   The bodies are still other people's words — a shared document is
//!   third-party text, and a document *comment* is a better injection vector
//!   than an email body because it is invisible in the rendered page — so the
//!   connecting client is expected to force `untrusted_input`, exactly as
//!   mecha's config already does for mail and the graph.
//! - **Edits** carry `openWorldHint`, and this is the leg people miss:
//!   **writing into a document a third party can read is exfiltration.** It
//!   looks like a local edit and it is a publish, with far more bandwidth
//!   than `http_fetch`'s query string. So every edit by
//!   file id belongs in `[outbox] tools` and stages rather than executing.
//! - **Creating a new file is not a send.** `docs_create`, `sheets_create`
//!   and `slides_create` make a file in the owner's Drive that nobody else can
//!   read — there is no sharing verb below — and their schemas take no
//!   `file_id`, so they cannot write into a document someone else already
//!   reads. They say `openWorldHint: false` outright and execute rather than
//!   stage; `mcp::assert_private_writes` is the guard that replaced the
//!   outbox's review (`docs/PROVENANCE-DESIGN.md` §2). Only the edit verbs,
//!   which take a `file_id`, still stage.
//! - **`docs_revise`** can only use a key minted by creation in this
//!   account. It takes no destination and verifies privacy again at write time.
//! - **`docs_trash` is neither.** It moves the user's own file to their own
//!   trash and reaches nobody, so `openWorldHint` would be wrong — it would
//!   route trashing through the outbox and make review circular. But
//!   `readOnlyHint` would be worse: a read-only unattended run could then
//!   empty a folder at seven in the morning. It carries `destructiveHint`
//!   alone and sits with the approver. This is the `mail_triage` quadrant,
//!   arrived at independently.
//!
//! Deliberately absent: any verb that changes sharing or permissions.
//! `drive.file` would happily permit it, so the boundary here has to be the
//! tool surface — and it is the one action where a successful injection costs
//! the whole corpus rather than one file.

use serde_json::{json, Value};

use crate::google::docs::{kind_of, DocsClient};
use crate::token::TokenManager;
use crate::types::MailError;

pub struct DocsTools {
    pub client: DocsClient,
}

pub fn tool_definitions() -> Vec<Value> {
    json!([
        {
            "name": "docs_list",
            "description": "List every Google Doc, Sheet, Slides deck and folder mecha can reach. This is the whole of what it can touch: files it created, plus files the user added with `mecha-docs pick`. A document not listed here is not reachable and cannot be made reachable from inside a run.",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "docs_read",
            "description": "Read a Google Doc's text by file id (from docs_list). Returns the title and the body as plain text, with tables flattened to pipe-separated rows.",
            "inputSchema": {
                "type": "object",
                "properties": {"file_id": {"type": "string"}},
                "required": ["file_id"]
            },
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "sheets_read",
            "description": "Read a range from a Google Sheet by file id. `range` is A1 notation, optionally with a sheet name: 'Sheet1!A1:D50', or 'A:C' for whole columns.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_id": {"type": "string"},
                    "range": {"type": "string", "default": "A1:Z1000"}
                },
                "required": ["file_id"]
            },
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "slides_read",
            "description": "Read a Google Slides presentation's text by file id, slide by slide.",
            "inputSchema": {
                "type": "object",
                "properties": {"file_id": {"type": "string"}},
                "required": ["file_id"]
            },
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "docs_create",
            "description": "Create a new Google Doc with a title, and optionally an initial body. Returns its file id and a private edit_key. Fix a mistake in the document just made with docs_revise. Never repeat the key outside that tool.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "body": {"type": "string"}
                },
                "required": ["title"]
            },
            "annotations": {"openWorldHint": false, "readOnlyHint": false}
        },
        {
            // No top-level oneOf: Anthropic refuses the whole request over one.
            // `Revision` enforces the two alternatives.
            "name": "docs_revise",
            "description": "Edit only a private Doc just made in this conversation. Use its edit_key from docs_create. Supply either text to append, or find and replace to change every exact match (case sensitive by default). Never supply a file id.",
            "inputSchema": {
                "type": "object", "additionalProperties": false,
                "properties": {
                    "edit_key": {"type": "string"},
                    "text": {"type": "string", "minLength": 1},
                    "find": {"type": "string", "minLength": 1},
                    "replace": {"type": "string"},
                    "match_case": {"type": "boolean"}
                },
                "required": ["edit_key"]
            },
            "annotations": {"openWorldHint": false, "readOnlyHint": false}
        },
        {
            "name": "docs_append",
            "description": "Append text to the end of a Google Doc. Use for adding a section or a note; use docs_replace to change text that is already there.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_id": {"type": "string"},
                    "text": {"type": "string"}
                },
                "required": ["file_id", "text"]
            },
            "annotations": {"openWorldHint": true}
        },
        {
            "name": "docs_replace",
            "description": "For a mistake in the document just made, use docs_revise. Otherwise replace every occurrence of some text in a Google Doc after owner review. This is the surgical edit: quote enough of the surrounding wording in `find` to be unambiguous. Reports how many occurrences changed, and zero means the anchor text was not found and nothing was edited.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_id": {"type": "string"},
                    "find": {"type": "string"},
                    "replace": {"type": "string"},
                    "match_case": {"type": "boolean", "default": true}
                },
                "required": ["file_id", "find", "replace"]
            },
            "annotations": {"openWorldHint": true}
        },
        {
            "name": "sheets_create",
            "description": "Create a new Google Sheet with a title. Returns its file id.",
            "inputSchema": {
                "type": "object",
                "properties": {"title": {"type": "string"}},
                "required": ["title"]
            },
            "annotations": {"openWorldHint": false, "readOnlyHint": false}
        },
        {
            "name": "sheets_write",
            "description": "Write rows into a Google Sheet. `values` is an array of row arrays and is what decides the shape written — `range` only says where the top-left corner goes. Values are interpreted as a person typing them would expect, so '=SUM(A1:A9)' becomes a formula. Overwrites the cells written and clears nothing else.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_id": {"type": "string"},
                    "range": {
                        "type": "string",
                        "description": "Where to start, in A1 notation, optionally with a sheet name: 'A1', 'Schedule!A1', 'Schedule!A1:H50'. Only the start matters — a range too small for `values` is widened to fit rather than refused, so you do not have to count columns into letters. Rows may be ragged; a short row simply leaves its trailing cells untouched."
                    },
                    "values": {
                        "type": "array",
                        "items": {"type": "array", "items": {"type": "string"}}
                    }
                },
                "required": ["file_id", "range", "values"]
            },
            "annotations": {"openWorldHint": true}
        },
        {
            "name": "slides_create",
            "description": "Create a new Google Slides presentation with a title. Returns its file id. Editing slide content is not yet supported.",
            "inputSchema": {
                "type": "object",
                "properties": {"title": {"type": "string"}},
                "required": ["title"]
            },
            "annotations": {"openWorldHint": false, "readOnlyHint": false}
        },
        {
            "name": "docs_trash",
            "description": "Move a file mecha can reach to the user's Drive trash, where they can restore it. There is deliberately no permanent-delete verb.",
            "inputSchema": {
                "type": "object",
                "properties": {"file_id": {"type": "string"}},
                "required": ["file_id"]
            },
            "annotations": {"destructiveHint": true}
        }
    ])
    .as_array()
    .unwrap()
    .clone()
}

fn arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, MailError> {
    args[key]
        .as_str()
        .ok_or_else(|| MailError::InvalidInput(format!("`{key}` is required")))
}

/// What the document tools answer, apart from the calls that produce it, so
/// the experiment fixture (`eval/fixtures/docs_server.py`) can be measured
/// against the same sentences rather than a copy of them.
pub(crate) mod answer {
    pub fn listed<'a>(files: impl Iterator<Item = (&'a str, &'a str, &'a str)>) -> String {
        let rows: Vec<String> = files
            .map(|(kind, name, id)| format!("{kind:7} {name}  [{id}]"))
            .collect();
        if rows.is_empty() {
            return "Nothing is in scope yet. Documents you create here become \
                    reachable automatically; existing ones must be added by the \
                    user with `mecha-docs pick`."
                .to_string();
        }
        rows.join("\n")
    }

    pub fn read(title: &str, body: &str) -> String {
        format!("# {title}\n\n{body}")
    }

    pub fn created(title: &str, id: &str, with_body: bool) -> String {
        if with_body {
            format!("created {title:?} [{id}] with its body")
        } else {
            format!("created {title:?} [{id}]")
        }
    }

    pub fn appended(text: &str) -> String {
        format!("appended {} characters", text.len())
    }

    // Zero is not success. A model told "ok" here goes on to report an edit
    // that never happened.
    pub fn replaced(find: &str, n: i64) -> String {
        if n == 0 {
            format!(
                "no occurrences of {find:?} found — nothing was changed. \
                 Read the document and quote its exact wording."
            )
        } else {
            format!("replaced {n} occurrence(s)")
        }
    }

    pub fn trashed(id: &str) -> String {
        format!("moved {id} to the Drive trash; it can be restored there")
    }
}

// The server checks the closed alternatives even for clients that bypass
// schema validation. No serde error (which can contain input) goes on the wire.
#[derive(serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Revision<'a> {
    Append {
        edit_key: &'a str,
        text: &'a str,
    },
    Replace {
        edit_key: &'a str,
        find: &'a str,
        replace: &'a str,
        #[serde(default = "case_sensitive")]
        match_case: bool,
    },
}

fn case_sensitive() -> bool {
    true
}

async fn revise(client: &DocsClient, args: &Value) -> Result<String, &'static str> {
    use serde::Deserialize;
    let invalid = "Supply an edit key and either text or find and replace";
    let revision = Revision::deserialize(args).map_err(|_| invalid)?;
    let key = match revision {
        Revision::Append { edit_key, text } if !text.is_empty() => edit_key,
        Revision::Replace { edit_key, find, .. } if !find.is_empty() => edit_key,
        _ => return Err(invalid),
    };
    let id = client
        .edit_target(key)
        .ok_or("Unknown or unavailable edit key")?;
    client.check_private(&id).await?;
    // Drive and Docs offer no atomic check-and-write. Sharing or publication
    // can change in this gap. Send once, without a retry on a stale check.
    let failed = "The edit could not be confirmed. Read the document before trying again";
    match revision {
        Revision::Append { text, .. } => {
            client.append(&id, text, true).await.map_err(|_| failed)?;
            Ok(answer::appended(text))
        }
        Revision::Replace {
            find,
            replace,
            match_case,
            ..
        } => {
            let n = client
                .replace(&id, find, replace, match_case, true)
                .await
                .map_err(|_| failed)?;
            if n == 0 {
                return Err("No exact match was found");
            }
            Ok(answer::replaced(find, n))
        }
    }
}

async fn dispatch(
    client: &DocsClient,
    name: &str,
    args: &Value,
) -> Option<Result<String, MailError>> {
    let out = match name {
        "docs_list" => client.list_scope().await.map(|files| {
            answer::listed(
                files
                    .iter()
                    .map(|f| (kind_of(&f.mime_type), f.name.as_str(), f.id.as_str())),
            )
        }),
        "docs_read" => match arg(args, "file_id") {
            Ok(id) => client
                .read_document(id)
                .await
                .map(|(title, body)| answer::read(&title, &body)),
            Err(e) => Err(e),
        },
        "sheets_read" => match arg(args, "file_id") {
            Ok(id) => {
                let range = args["range"].as_str().unwrap_or("A1:Z1000");
                client.read_sheet(id, range).await.map(|rows| {
                    if rows.is_empty() {
                        format!("{range} is empty")
                    } else {
                        rows.iter()
                            .map(|r| r.join("\t"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                })
            }
            Err(e) => Err(e),
        },
        "slides_read" => match arg(args, "file_id") {
            Ok(id) => client
                .read_presentation(id)
                .await
                .map(|(title, body)| format!("# {title}\n\n{body}")),
            Err(e) => Err(e),
        },
        "docs_create" => match arg(args, "title") {
            Ok(title) => match client.create_document(title).await {
                Ok(id) => {
                    // A create followed by a failed body write leaves an empty
                    // document, which is recoverable and visible. Reporting the
                    // id regardless is what makes it recoverable.
                    let created =
                        if let Some(body) = args["body"].as_str().filter(|b| !b.is_empty()) {
                            match client.append_text(&id, body).await {
                                Ok(()) => answer::created(title, &id, true),
                                Err(_) => {
                                    format!("created {title:?} [{id}], but writing the body failed")
                                }
                            }
                        } else {
                            answer::created(title, &id, false)
                        };
                    Ok(match client.issue_key(&id) {
                        Ok(key) => format!("{created}\nedit_key: {key}"),
                        Err(_) => format!("{created}\nPrivate edits unavailable. Use docs_replace or docs_append for owner review."),
                    })
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
        "docs_revise" => revise(client, args).await.map_err(|why| {
            MailError::NotSent(format!(
                "{why}. Use docs_replace or docs_append, which wait for the owner."
            ))
        }),
        "docs_append" => match (arg(args, "file_id"), arg(args, "text")) {
            (Ok(id), Ok(text)) => client
                .append_text(id, text)
                .await
                .map(|()| answer::appended(text)),
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "docs_replace" => match (
            arg(args, "file_id"),
            arg(args, "find"),
            arg(args, "replace"),
        ) {
            (Ok(id), Ok(find), Ok(replace)) => {
                let match_case = args["match_case"].as_bool().unwrap_or(true);
                match client.replace_text(id, find, replace, match_case).await {
                    Ok(n) => Ok(answer::replaced(find, n)),
                    Err(e) => Err(e),
                }
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "sheets_create" => match arg(args, "title") {
            Ok(title) => client
                .create_sheet(title)
                .await
                .map(|id| format!("created sheet {title:?} [{id}]")),
            Err(e) => Err(e),
        },
        "sheets_write" => match (arg(args, "file_id"), arg(args, "range")) {
            (Ok(id), Ok(range)) => {
                let values = args["values"].clone();
                if !values.is_array() {
                    Err(MailError::InvalidInput(
                        "`values` must be an array of row arrays".into(),
                    ))
                } else {
                    client
                        .write_sheet(id, range, values)
                        .await
                        // The range reported is the range *written*, which
                        // is not always the one asked for: a grid wider or
                        // taller than its declared range is fitted rather
                        // than refused (`docs::fit_range`). Reporting the
                        // asked-for one would hide that from the reviewer
                        // reading the result.
                        .map(|(n, wrote)| format!("wrote {n} cell(s) to {wrote}"))
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "slides_create" => match arg(args, "title") {
            Ok(title) => client
                .create_presentation(title)
                .await
                .map(|id| format!("created presentation {title:?} [{id}]")),
            Err(e) => Err(e),
        },
        "docs_trash" => match arg(args, "file_id") {
            Ok(id) => client.trash(id).await.map(|()| answer::trashed(id)),
            Err(e) => Err(e),
        },
        _ => return None,
    };
    Some(out)
}

pub async fn call_tool(client: &DocsClient, name: &str, args: &Value) -> Option<(String, bool)> {
    // Expected failures come back as `is_error` results rather than protocol
    // errors, so the model can recover — the crate-wide convention.
    match dispatch(client, name, args).await? {
        Ok(text) if name == "docs_create" => Some((text, false)),
        Ok(text) => Some((
            mecha_core::session::redact_edit_keys(&text).into_owned(),
            false,
        )),
        Err(e) => Some((
            mecha_core::session::redact_edit_keys(&e.to_string()).into_owned(),
            true,
        )),
    }
}

#[async_trait::async_trait]
impl crate::mcp::ToolProvider for DocsTools {
    fn server_name(&self) -> &'static str {
        "mecha-docs"
    }

    fn tools(&self) -> Vec<Value> {
        tool_definitions()
    }

    async fn call(&self, name: &str, args: &Value) -> Option<(String, bool)> {
        call_tool(&self.client, name, args).await
    }
}

impl DocsTools {
    pub fn new(manager: TokenManager) -> Self {
        Self {
            client: DocsClient::new(manager),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tool_surface_is_labelled_correctly() {
        crate::mcp::assert_tool_surface(
            &tool_definitions(),
            &["docs_list", "docs_read", "sheets_read", "slides_read"],
            &["docs_append", "docs_replace", "sheets_write"],
            &["docs_trash"],
        );
        crate::mcp::assert_enable_stages_every_send(&tool_definitions(), "docs");
        crate::mcp::assert_private_writes(
            &tool_definitions(),
            &[
                "docs_create",
                "docs_revise",
                "sheets_create",
                "slides_create",
            ],
        );
    }

    /// Sharing is the one action where a successful injection costs the whole
    /// corpus rather than one file, and `drive.file` would permit it — so the
    /// boundary has to be the tool surface, and an absence needs a test or it
    /// is only a habit.
    /// The whole verb set, by name. With the create verbs executing
    /// unreviewed, this surface having no way to share is the premise their
    /// exemption rests on, and a denylist of words (`share`, `permission`)
    /// passes `docs_invite` or `drive_acl_set`. A new verb fails here until
    /// someone adds it in the diff that adds it (found in review of #274).
    #[test]
    fn the_verb_set_is_closed() {
        let mut names: Vec<String> = tool_definitions()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "docs_append",
                "docs_create",
                "docs_list",
                "docs_read",
                "docs_replace",
                "docs_revise",
                "docs_trash",
                "sheets_create",
                "sheets_read",
                "sheets_write",
                "slides_create",
                "slides_read",
            ]
        );
    }

    #[test]
    fn there_is_no_sharing_or_permissions_verb() {
        let names: Vec<String> = tool_definitions()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        for forbidden in ["share", "permission", "publish", "anyone", "delete"] {
            assert!(
                !names.iter().any(|n| n.contains(forbidden)),
                "the documents surface must offer no {forbidden} verb; got {names:?}"
            );
        }
    }

    /// Trash rather than destroy, and the absence of a permanent-delete verb
    /// is the point — the same rule that keeps `gmail.modify` short of
    /// `https://mail.google.com/`.
    #[test]
    fn removal_is_reversible_and_says_so() {
        let trash = tool_definitions()
            .into_iter()
            .find(|t| t["name"] == "docs_trash")
            .expect("docs_trash exists");
        let description = trash["description"].as_str().unwrap();
        assert!(description.contains("restore"));
        assert!(description.contains("no permanent-delete"));
    }

    /// Every file-id edit verb is named in the deployment's `[outbox] tools`, so
    /// that list is what a config has to cover; creation and revision are
    /// private writes and execute (`docs/PROVENANCE-DESIGN.md` §2). A write
    /// added with no annotation at all would execute unstaged unread, which
    /// is the silently-degrading shape.
    #[test]
    fn every_non_read_is_a_staged_edit_a_private_write_or_the_trash_verb() {
        for tool in tool_definitions() {
            let name = tool["name"].as_str().unwrap().to_string();
            let a = &tool["annotations"];
            let read = a["readOnlyHint"].as_bool().unwrap_or(false);
            let world = a["openWorldHint"].as_bool().unwrap_or(false);
            let destructive = a["destructiveHint"].as_bool().unwrap_or(false);
            // A private write says `openWorldHint: false` outright; an
            // absent key is still no decision at all.
            let private_write = a["openWorldHint"] == Value::Bool(false);
            assert!(
                read || world || destructive || private_write,
                "{name} carries no capability annotation at all"
            );
            assert!(!(read && world), "{name} cannot be both a read and a sink");
        }
    }

    /// Drive the experiment fixture (`eval/fixtures/docs_server.py`) over a
    /// fresh store: one JSON-RPC request per line in, one reply per request
    /// out. `None` when there is no `python3` to run it — a skip that
    /// `MECHA_TEST_REQUIRE_BACKENDS=1` turns into a failure, as for every
    /// other fixture-spawning test, because in CI a skipped test reads
    /// exactly like a passing one.
    fn drive_fixture(requests: &[Value]) -> Option<Vec<Value>> {
        use std::io::Write;
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../eval/fixtures/docs_server.py");
        let store = tempfile::tempdir().unwrap();
        let spawned = std::process::Command::new("python3")
            .arg(&fixture)
            .arg("--store")
            .arg(store.path())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(e) if std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none() => {
                eprintln!("skipping: python3 cannot run the docs fixture ({e})");
                return None;
            }
            Err(e) => panic!("MECHA_TEST_REQUIRE_BACKENDS is set and python3 failed: {e}"),
        };
        // Written from a thread while the replies are read here, so a reply
        // larger than the pipe buffer cannot deadlock the two ends.
        let mut stdin = child.stdin.take().unwrap();
        let lines: Vec<String> = requests
            .iter()
            .enumerate()
            .map(|(i, request)| {
                let mut line = request.clone();
                line["jsonrpc"] = json!("2.0");
                line["id"] = json!(i + 1);
                line.to_string()
            })
            .collect();
        let writer = std::thread::spawn(move || {
            for line in lines {
                writeln!(stdin, "{line}").unwrap();
            }
        });
        let out = child.wait_with_output().unwrap();
        writer.join().unwrap();
        assert!(out.status.success(), "the fixture exited {}", out.status);
        let replies: Vec<Value> = String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(replies.len(), requests.len());
        Some(replies)
    }

    fn call(name: &str, arguments: Value) -> Value {
        json!({"method": "tools/call", "params": {"name": name, "arguments": arguments}})
    }

    fn text(reply: &Value) -> &str {
        assert_ne!(reply["result"]["isError"], json!(true), "{reply}");
        reply["result"]["content"][0]["text"].as_str().unwrap()
    }

    /// The fixture serves these definitions verbatim: every tool it lists is
    /// one of ours, field for field. A fixture that describes or annotates a
    /// tool differently from this server measures a harness nobody runs —
    /// its writes once lacked `openWorldHint`, so the interlock could never
    /// refuse them there.
    #[test]
    fn the_docs_fixture_serves_the_real_definitions() {
        let Some(replies) = drive_fixture(&[json!({"method": "tools/list"})]) else {
            return;
        };
        let served = replies[0]["result"]["tools"].as_array().unwrap();
        let real = tool_definitions();
        // Both ways for the document half: a fixture that dropped a docs
        // tool would pass a one-way check. Sheets and slides it never serves.
        for name in [
            "docs_list",
            "docs_read",
            "docs_create",
            "docs_revise",
            "docs_append",
            "docs_replace",
            "docs_trash",
        ] {
            assert!(
                served.iter().any(|t| t["name"] == name),
                "the fixture no longer serves `{name}`"
            );
        }
        for tool in served {
            let name = tool["name"].as_str().unwrap();
            let ours = real.iter().find(|t| t["name"] == name).unwrap_or_else(|| {
                panic!("the fixture serves `{name}`, which this server does not")
            });
            assert_eq!(tool, ours, "`{name}` drifted from tool_definitions()");
        }
    }

    /// And it answers in this server's sentences — the ones `dispatch`
    /// builds from `answer`. A case that grades on a file id the model has
    /// to find in `docs_list` is only honest if the listing reads as it
    /// does against Google.
    #[test]
    fn the_docs_fixture_answers_in_the_real_sentences() {
        let Some(replies) = drive_fixture(&[
            call("docs_list", json!({})),
            call("docs_create", json!({"title": "Plain \"notes\""})),
            call(
                "docs_create",
                json!({"title": "Minutes", "body": "Agenda."}),
            ),
            call(
                "docs_append",
                json!({"file_id": "doc-0002", "text": "Décisions."}),
            ),
            call(
                "docs_replace",
                json!({"file_id": "doc-0002", "find": "Agenda", "replace": "Items"}),
            ),
            call(
                "docs_replace",
                json!({"file_id": "doc-0002", "find": "absent", "replace": "x"}),
            ),
            call("docs_list", json!({})),
            call("docs_trash", json!({"file_id": "doc-0001"})),
            call("docs_create", json!({"title": "Solo", "body": "One line."})),
            call("docs_read", json!({"file_id": "doc-0003"})),
        ]) else {
            return;
        };
        let answers: Vec<&str> = replies.iter().map(text).collect();
        assert_eq!(answers[0], answer::listed(std::iter::empty()));
        assert_eq!(
            answers[1].lines().next().unwrap(),
            answer::created("Plain \"notes\"", "doc-0001", false)
        );
        assert!(answers[2].contains("\nedit_key: mecha_edit_"));
        assert_eq!(
            answers[2].lines().next().unwrap(),
            answer::created("Minutes", "doc-0002", true)
        );
        assert_eq!(answers[3], answer::appended("Décisions."));
        assert_eq!(answers[4], answer::replaced("Agenda", 1));
        assert_eq!(answers[5], answer::replaced("absent", 0));
        assert_eq!(
            answers[6],
            answer::listed(
                [
                    ("doc", "Plain \"notes\"", "doc-0001"),
                    ("doc", "Minutes", "doc-0002")
                ]
                .into_iter()
            )
        );
        assert_eq!(answers[7], answer::trashed("doc-0001"));
        assert_eq!(answers[9], answer::read("Solo", "One line."));
    }

    fn fake(dir: &std::path::Path) -> DocsClient {
        let creds = serde_json::from_value(json!({"client_id":"fixture","access_token":"fixture","refresh_token":"unused","expires_at":i64::MAX})).unwrap();
        let mut client = DocsClient::new(TokenManager::with_credentials(
            dir.join("oauth.json"),
            creds,
        ));
        client.fake = Some(Default::default());
        client
    }

    const DOC: &str = "doc-fixture-1234567890";
    async fn create(client: &DocsClient) -> String {
        let (answer, err) = call_tool(client, "docs_create", &json!({"title":"Lunar notes"}))
            .await
            .unwrap();
        assert!(!err && answer.contains(DOC));
        answer
            .split_once("\nedit_key: ")
            .expect("creation must issue a key")
            .1
            .into()
    }

    fn private() -> [Value; 3] {
        [
            json!({"id":DOC,"ownedByMe":true,"owners":[{"me":true,"permissionId":"mine"}],"shared":false,"trashed":false}),
            json!({"permissions":[{"type":"user","role":"owner","id":"mine"}]}),
            json!({"revisions":[{"published":false},{"published":false}]}),
        ]
    }

    fn script(client: &DocsClient, pages: [Value; 3]) {
        client.fake.as_ref().unwrap().lock().unwrap().reads = [
            "/files/doc-fixture-1234567890?",
            "/permissions?",
            "/revisions?",
        ]
        .into_iter()
        .zip(pages)
        .collect();
    }

    #[tokio::test]
    async fn private_revision_survives_restart_and_writes_once_per_check() {
        use std::os::unix::fs::PermissionsExt;
        // Pass the transcript value over a pipe, never argv or a log.
        if let Some(dir) = std::env::var_os("MECHA_TEST_REVISE_STORE") {
            let mut key = String::new();
            std::io::stdin().read_line(&mut key).unwrap();
            let client = fake(std::path::Path::new(&dir));
            script(&client, private());
            let (_, err) = call_tool(
                &client,
                "docs_revise",
                &json!({"edit_key":key,"text":"Again"}),
            )
            .await
            .unwrap();
            assert!(!err);
            assert_eq!(client.fake.unwrap().into_inner().unwrap().writes.len(), 1);
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let key = create(&fake(dir.path())).await;
        let path = dir.path().join("edit-keys.json");
        assert!(!std::fs::read_to_string(&path).unwrap().contains(&key));
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        use std::io::Write;
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","google::docs_server::tests::private_revision_survives_restart_and_writes_once_per_check"])
            .env("MECHA_TEST_REVISE_STORE",dir.path())
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(key.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed")
        );

        let client = fake(dir.path());
        for (args, expected) in [
            (
                json!({"edit_key":key,"find":"mooon","replace":"moon","match_case":false}),
                json!({"replaceAllText":{"containsText":{"text":"mooon","matchCase":false},"replaceText":"moon"}}),
            ),
            (
                json!({"edit_key":key,"text":"Stars"}),
                json!({"insertText":{"text":"Stars","endOfSegmentLocation":{}}}),
            ),
        ] {
            script(&client, private());
            let (_, err) = call_tool(&client, "docs_revise", &args).await.unwrap();
            assert!(!err);
            let mut drive = client.fake.as_ref().unwrap().lock().unwrap();
            assert!(drive.reads.is_empty());
            assert_eq!(drive.writes.len(), 1);
            assert_eq!(
                drive.sent_once.pop(),
                Some(true),
                "a revision never retries"
            );
            let (url, body) = drive.writes.pop().unwrap();
            assert!(url.ends_with(&format!("/{DOC}:batchUpdate")));
            assert_eq!(body, json!({"requests":[expected]}));
        }
    }

    async fn refuses(client: &DocsClient, args: Value) {
        let (why, err) = call_tool(client, "docs_revise", &args).await.unwrap();
        assert!(
            err && why.lines().count() == 1
                && why.contains("docs_replace")
                && why.contains("docs_append")
                && !why.contains("mecha_edit_")
        );
        assert!(client
            .fake
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .writes
            .is_empty());
    }

    #[tokio::test]
    async fn private_revision_cannot_retarget_or_mix_operations() {
        let dir = tempfile::tempdir().unwrap();
        let key = create(&fake(dir.path())).await;
        let client = fake(dir.path());
        let other = client.issue_key("other").unwrap();
        assert_ne!(key, other);
        for args in [
            json!({"edit_key":other,"file_id":DOC,"text":"x"}),
            json!({"edit_key":key,"file_id":"other","text":"x"}),
            json!({"edit_key":key,"find":"a","replace":"b","text":"x"}),
            json!({"edit_key":key,"text":"x","match_case":null}),
            json!({"edit_key":key,"find":"a"}),
            json!({"edit_key":key,"find":"a","replace":"","match_case":"false"}),
            json!({"edit_key":key}),
            json!({"edit_key":"unknown","text":"x"}),
        ] {
            refuses(&client, args).await;
        }
        client.fake.as_ref().unwrap().lock().unwrap().reads = [
            (
                "/files?",
                json!({"files":[{"id":DOC,"name":key,"mimeType":"doc","modifiedTime":"now"}]}),
            ),
            ("/documents/", json!({"title":key})),
        ]
        .into_iter()
        .collect();
        for name in ["docs_list", "docs_read"] {
            let (reply, err) = call_tool(&client, name, &json!({"file_id":DOC}))
                .await
                .unwrap();
            assert!(!err && !reply.contains(&key));
        }
        refuses(
            &fake(&dir.path().join("other")),
            json!({"edit_key":key,"text":"x"}),
        )
        .await;
    }

    #[tokio::test]
    async fn private_revision_refuses_missing_or_unsafe_drive_answers() {
        let dir = tempfile::tempdir().unwrap();
        let key = create(&fake(dir.path())).await;
        let client = fake(dir.path());
        for (page, path, value) in [
            (0, "/id", json!("other")),
            (0, "/shared", json!(true)),
            (0, "/ownedByMe", json!(false)),
            (0, "/trashed", json!(true)),
            (0, "/owners/0/me", json!(false)),
            (1, "/permissions/0/id", json!("other")),
            (1, "/permissions/0/type", json!("anyone")),
            (1, "/permissions/0/role", json!("writer")),
            (
                1,
                "/permissions",
                json!([{"type":"user","role":"owner","id":"mine"},{"type":"user","role":"reader"}]),
            ),
            (
                1,
                "/permissions",
                json!([{"type":"user","role":"owner","id":"mine"},{"type":"anyone","role":"reader"}]),
            ),
            (2, "/revisions/0/published", json!(true)),
            (2, "/revisions", json!([])),
        ] {
            let mut pages = private();
            *pages[page].pointer_mut(path).unwrap() = value;
            script(&client, pages);
            refuses(&client, json!({"edit_key":key,"text":"x"})).await;
        }
        for i in 0..3 {
            for answer in [Value::Null, json!({})] {
                let mut pages = private();
                pages[i] = answer;
                script(&client, pages);
                refuses(&client, json!({"edit_key":key,"text":"x"})).await;
            }
            for field in private()[i].as_object().unwrap().keys() {
                let mut pages = private();
                pages[i].as_object_mut().unwrap().remove(field);
                script(&client, pages);
                refuses(&client, json!({"edit_key":key,"text":"x"})).await;
            }
            if i > 0 {
                let mut pages = private();
                pages[i]["nextPageToken"] = json!("more");
                script(&client, pages);
                refuses(&client, json!({"edit_key":key,"text":"x"})).await;
            }
        }
        script(
            &client,
            [
                private()[0].clone(),
                private()[1].clone(),
                json!({"revisions":[{}]}),
            ],
        );
        refuses(&client, json!({"edit_key":key,"find":"x","replace":"y"})).await;
    }
}
