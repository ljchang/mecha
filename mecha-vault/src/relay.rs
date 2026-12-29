//! The relay: what mecha starts to reach the vault.
//!
//! mecha's client for a server only starts a child and speaks to it on
//! its standard streams, and the vault is a service behind a socket. So
//! mecha starts this, and this forwards. It holds no credential, no
//! file, and nothing between two messages: each one opens its own
//! connection to the vault, so a vault started again, or a relay, costs
//! nothing.
//!
//! **One tool, and a run can say a month with it and nothing else.**
//! `invoice_fetch { period }` has no vendor, no address and no file
//! name in its arguments, and one with any other argument is refused
//! here, before the vault is asked. That is what the tool's class in
//! mecha rests on: nothing a model writes chooses where a request goes.
//!
//! **Some methods are for mecha's own code and are not tools.** A
//! model reaches a server only through the tools the server lists, and
//! these are not listed: setting a month's need list ([`NEED`]), saying
//! which files were written ([`SAVED`]), signing in to a site the owner set
//! up ([`SIGN_IN`], [`SIGN_IN_WITH`]), and reading the vendors whose
//! definitions are approved, to match a statement's lines against
//! ([`VENDORS`]).
//!
//! The socket is at one path, never read from the environment: mecha
//! clears a server's environment, so a path built from it would point
//! at nothing.

use crate::client::{Client, Refused};
use crate::definition::plain_segment;
use crate::fetch::Period;
use crate::month::{Rows, SavedFile, VendorState};
use crate::store::Standing;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::{Condvar, Mutex};

/// Where the vault's socket is: one path per system, the only place a
/// client looks. A Mac has no `/run`; its socket is launchd's, flat in
/// `/var/run`, which macOS empties at boot and launchd makes again
/// (`VAULT-DESIGN.md` §12.2).
#[cfg(not(target_os = "macos"))]
pub const SOCKET: &str = "/run/mecha-vault/vault.sock";
#[cfg(target_os = "macos")]
pub const SOCKET: &str = "/var/run/mecha-vault.sock";

/// The one tool.
pub const TOOL: &str = "invoice_fetch";

/// Where a file part carries its name. mecha's own key for it.
pub const FILENAME_KEY: &str = "mecha-factory.ai/filename";

/// Where a file part carries what to say back once it is written: the
/// object to hand to [`SAVED`] as it is.
pub const SAVED_KEY: &str = "mecha-factory.ai/saved";

/// Sets a month's need list. `{ "period": "YYYY-MM", "vendors": [..] }`.
pub const NEED: &str = "mecha/vault/need";

/// Says which files were written. `{ "files": [..] }`, each the object
/// a file part carried under [`SAVED_KEY`].
pub const SAVED: &str = "mecha/vault/saved";

/// The vendors whose definition is the one approved, with the text a
/// card statement shows for each.
pub const VENDORS: &str = "mecha/vault/vendors";

/// Has the vault sign in to a site the owner set up. `{ "site": name }`.
pub const SIGN_IN: &str = "mecha/vault/sign-in";

/// Says which of the fields it read is which. `{ "turn": .., "form": .. }`.
pub const SIGN_IN_WITH: &str = "mecha/vault/sign-in/with";

pub const EMAILED: &str = "mecha/vault/sign-in/emailed";

/// The names of the sites the owner set up. `{}`.
pub const SITES: &str = "mecha/vault/sites";

/// Opens a site to be read. `{ "site": name }`.
pub const READ: &str = "mecha/vault/read";

/// One act on its page. `{ "turn": .., "step": .. }`.
pub const READ_STEP: &str = "mecha/vault/read/step";

/// Closes it. `{ "turn": .. }`.
pub const READ_END: &str = "mecha/vault/read/end";

pub const HELD: &str = "mecha/vault/held";
pub const ANSWER: &str = "mecha/vault/held/answer";
pub const REFUSE: &str = "mecha/vault/held/refuse";

fn held(socket: &Path, method: &str, params: &Value) -> Result<Value, Value> {
    let mut params = params.clone();
    let fields = params
        .as_object_mut()
        .ok_or_else(|| bad_params("a site is required"))?;
    let op = match method {
        HELD => "held",
        ANSWER => "held_answer",
        REFUSE => "held_refuse",
        _ => unreachable!(),
    };
    fields.insert("op".into(), op.into());
    let request = serde_json::from_value(params)
        .map_err(|_| bad_params("a site and the answer asked for are required"))?;
    Client::connect(socket)
        .and_then(|mut client| client.held(&request))
        .map_err(|e| failed(&e))
}

fn tools() -> Value {
    json!([{
        "name": TOOL,
        "description": "Fetch the invoices for one month's card charges from the vendors the \
            owner's statement for that month shows. Takes the month the charges are in and \
            nothing else: which vendors, and where each is asked, are not this call's to say. \
            Answers a line for each vendor and saves each invoice as a PDF. A vendor still \
            being fetched says so; call again with the same month to collect it.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "period": {
                    "type": "string",
                    "pattern": "^[0-9]{4}-(0[1-9]|1[0-2])$",
                    "description": "The month the charges are in, written YYYY-MM."
                }
            },
            "required": ["period"],
            "additionalProperties": false
        },
        // Not read-only: it writes files and uses the owner's tokens.
        // And not open-world: no argument names a destination.
        "annotations": {"readOnlyHint": false, "openWorldHint": false}
    }])
}

fn text(text: impl Into<String>, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text.into()}], "isError": is_error})
}

fn word(refused: &Refused) -> String {
    serde_json::to_value(refused.kind)
        .ok()
        .and_then(|kind| kind.as_str().map(str::to_string))
        .unwrap_or_else(|| "unknown".into())
}

/// Hundredths as `41.07`.
fn money(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let cents = cents.unsigned_abs();
    format!("{sign}{}.{:02}", cents / 100, cents % 100)
}

/// The tool's answer for a month: a line for each vendor, and each file
/// as a part mecha saves. Never an error because a vendor failed.
fn month_result(month: Period, rows: &Rows) -> Value {
    use base64::Engine as _;
    let mut said = format!("Invoices for the card charges in {month}.\n");
    if rows.is_empty() {
        said.push_str("The owner's statement for that month shows no vendor to fetch from.\n");
    }
    let mut parts = Vec::new();
    for (row, files) in rows {
        // The name becomes part of a file's name.
        if !plain_segment(&row.vendor) {
            said.push_str("A vendor's row was left out: its name is not a plain name.\n");
            continue;
        }
        let standing = match &row.state {
            VendorState::Fetched => "fetched".to_string(),
            VendorState::NoInvoice => {
                "its list was read whole and has no invoice for that month's charge".into()
            }
            VendorState::InProgress => {
                "still being fetched; call again with the same month to collect it".into()
            }
            VendorState::Broken { kind, message } => {
                let kind = serde_json::to_value(kind).unwrap_or_default();
                format!(
                    "not fetched ({}): {message}",
                    kind.as_str().unwrap_or("unknown")
                )
            }
            VendorState::Unknown => "in a state this relay does not know".into(),
        };
        said.push_str(&format!("{}: {standing}\n", row.vendor));
        for (named, file) in row.files.iter().zip(files) {
            let name = format!("{}-{}-{}.pdf", row.vendor, named.period, named.id);
            let amount = named.amount_cents.map_or("amount not read".into(), money);
            said.push_str(&format!(
                "  {name}: invoice {} for {}, {amount}\n",
                named.id, named.period
            ));
            parts.push(json!({
                "type": "resource",
                "resource": {
                    "uri": format!("attachment:///{name}"),
                    "mimeType": "application/pdf",
                    "blob": base64::engine::general_purpose::STANDARD.encode(file),
                    "_meta": {
                        FILENAME_KEY: name,
                        SAVED_KEY: {
                            "period": month.to_string(),
                            "vendor": row.vendor,
                            "id": named.id,
                        },
                    },
                }
            }));
        }
        if row.later > 0 {
            said.push_str(&format!(
                "  {} more fetched and kept; call again with the same month for them\n",
                row.later
            ));
        }
        if row.saved > 0 {
            said.push_str(&format!("  {} saved by an earlier call\n", row.saved));
        }
    }
    let mut result = text(said, false);
    result["content"]
        .as_array_mut()
        .expect("built above")
        .extend(parts);
    result
}

fn call(socket: &Path, arguments: &Value) -> Value {
    // One argument, and it is the month. Anything else is refused here:
    // a call that names a vendor or an address has asked for something
    // this tool does not do.
    let period = match arguments.as_object() {
        Some(given) if given.len() == 1 => given.get("period").and_then(Value::as_str),
        _ => None,
    };
    let Some(period) = period.and_then(|period| Period::parse(period).ok()) else {
        return text(
            format!(
                "{TOOL} takes one argument, period, a month written YYYY-MM, and nothing else."
            ),
            true,
        );
    };
    let rows = Client::connect(socket).and_then(|mut client| client.month(period));
    match rows {
        Ok(rows) => month_result(period, &rows),
        Err(refused) => text(
            format!("Nothing was fetched ({}): {refused}", word(&refused)),
            true,
        ),
    }
}

/// A refusal from the vault as an error a caller's code can read.
fn failed(refused: &Refused) -> Value {
    json!({"code": -32000, "message": refused.message, "data": {"kind": word(refused)}})
}

fn bad_params(why: &str) -> Value {
    json!({"code": -32602, "message": why})
}

fn need(socket: &Path, params: &Value) -> Result<Value, Value> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Need {
        period: Period,
        vendors: Vec<String>,
    }
    let need: Need = serde_json::from_value(params.clone())
        .map_err(|_| bad_params("need takes a period and a list of vendors"))?;
    let stored = Client::connect(socket)
        .and_then(|mut client| client.need(need.period, &need.vendors))
        .map_err(|refused| failed(&refused))?;
    Ok(json!({"period": need.period.to_string(), "vendors": stored}))
}

fn sign_in(socket: &Path, params: &Value) -> Result<Value, Value> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct SignIn {
        site: String,
    }
    let asked: SignIn = serde_json::from_value(params.clone())
        .map_err(|_| bad_params("a sign-in takes a site's name"))?;
    let step = Client::connect(socket).and_then(|mut client| client.sign_in(&asked.site));
    Ok(json!(step.map_err(|refused| failed(&refused))?))
}

fn sign_in_with(socket: &Path, params: &Value) -> Result<Value, Value> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct With {
        turn: String,
        form: crate::site::signin::Form,
    }
    let with: With = serde_json::from_value(params.clone())
        .map_err(|_| bad_params("a sign-in goes on with its turn and a form"))?;
    let step =
        Client::connect(socket).and_then(|mut client| client.sign_in_with(&with.turn, with.form));
    Ok(json!(step.map_err(|refused| failed(&refused))?))
}

fn emailed(socket: &Path, params: &Value) -> Result<Value, Value> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Given {
        turn: String,
        value: String,
    }
    let bad = || bad_params("give the sign-in's turn and one emailed value");
    let given: Given = serde_json::from_value(params.clone()).map_err(|_| bad())?;
    let secret = crate::Secret::new(given.value.into_bytes()).map_err(|_| bad())?;
    let step = Client::connect(socket).and_then(|mut client| client.emailed(&given.turn, &secret));
    Ok(json!(step.map_err(|refused| failed(&refused))?))
}

fn sites(socket: &Path) -> Result<Value, Value> {
    let names = Client::connect(socket).and_then(|mut client| client.sites());
    Ok(json!({"sites": names.map_err(|refused| failed(&refused))?}))
}

/// A reading's three methods. Which is asked is the method and never a field.
fn read(socket: &Path, method: &str, params: &Value) -> Result<Value, Value> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Site {
        site: String,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Act {
        turn: String,
        step: crate::site::Step,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct End {
        turn: String,
    }
    let bad = |_| bad_params("a reading takes a site's name, or its turn and a step");
    let mut client = Client::connect(socket).map_err(|refused| failed(&refused))?;
    let params = params.clone();
    let read = match method {
        READ => client.read_site(&serde_json::from_value::<Site>(params).map_err(bad)?.site),
        READ_STEP => {
            let act: Act = serde_json::from_value(params).map_err(bad)?;
            client.read_step(&act.turn, act.step)
        }
        _ => client.read_end(&serde_json::from_value::<End>(params).map_err(bad)?.turn),
    };
    Ok(json!(read.map_err(|refused| failed(&refused))?))
}

fn saved(socket: &Path, params: &Value) -> Result<Value, Value> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Written {
        period: Period,
        vendor: String,
        id: String,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Saved {
        files: Vec<Written>,
    }
    let saved: Saved = serde_json::from_value(params.clone())
        .map_err(|_| bad_params("saved takes the files that were written"))?;
    let mut months: Vec<(Period, Vec<SavedFile>)> = Vec::new();
    for file in saved.files {
        let named = SavedFile {
            vendor: file.vendor,
            id: file.id,
        };
        match months.iter_mut().find(|(month, _)| *month == file.period) {
            Some((_, files)) => files.push(named),
            None => months.push((file.period, vec![named])),
        }
    }
    let mut noted = 0;
    if months.is_empty() {
        return Ok(json!({"noted": noted}));
    }
    let mut client = Client::connect(socket).map_err(|refused| failed(&refused))?;
    for (month, files) in months {
        client
            .saved(month, &files)
            .map_err(|refused| failed(&refused))?;
        noted += files.len();
    }
    Ok(json!({"noted": noted}))
}

/// The vendors a statement's lines are matched against: each whose
/// definition is there and is the one its entry is approved for. What
/// could not be read is counted and never left out silently.
fn vendors(socket: &Path) -> Result<Value, Value> {
    let mut client = Client::connect(socket).map_err(|refused| failed(&refused))?;
    let definitions = client.definitions().map_err(|refused| failed(&refused))?;
    let listing = client.list().map_err(|refused| failed(&refused))?;
    let mut approved = Vec::new();
    let mut not_approved = Vec::new();
    for definition in &definitions.found {
        // One that is for lookups alone has no charge to match.
        if definition.invoices().is_none() {
            continue;
        }
        let digest = definition.digest();
        let is_approved = definition.handle().is_ok_and(|handle| {
            listing.entries.iter().any(|listed| {
                listed.entry.handle == handle
                    && matches!(&listed.standing,
                        Standing::Approved { definition, .. } if *definition == digest)
            })
        });
        if is_approved {
            approved.push(json!({
                "vendor": definition.vendor,
                "name": definition.name,
                "descriptors": definition.descriptors,
                "charged": definition.charged,
            }));
        } else {
            not_approved.push(definition.vendor.clone());
        }
    }
    let unreadable = definitions.unreadable.len()
        + usize::from(definitions.directory.is_some())
        + listing.unreadable.len();
    Ok(json!({
        "vendors": approved,
        "not_approved": not_approved,
        "unreadable": unreadable,
    }))
}

/// Answers one message, or `None` for one that takes no answer.
fn answer(socket: &Path, message: &Value) -> Option<Value> {
    let id = message.get("id").filter(|id| !id.is_null())?.clone();
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "mecha-vault-relay", "version": env!("CARGO_PKG_VERSION")}
        })),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => match params.get("name").and_then(Value::as_str) {
            Some(TOOL) => Ok(call(
                socket,
                params.get("arguments").unwrap_or(&Value::Null),
            )),
            other => Err(json!({
                "code": -32601,
                "message": format!("no such tool: {}", other.unwrap_or_default())
            })),
        },
        NEED => need(socket, &params),
        SAVED => saved(socket, &params),
        VENDORS => vendors(socket),
        SIGN_IN => sign_in(socket, &params),
        SIGN_IN_WITH => sign_in_with(socket, &params),
        EMAILED => emailed(socket, &params),
        SITES => sites(socket),
        HELD | ANSWER | REFUSE => held(socket, method, &params),
        READ | READ_STEP | READ_END => read(socket, method, &params),
        other => Err(json!({"code": -32601, "message": format!("unsupported method: {other}")})),
    };
    Some(match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
    })
}

/// The most messages being answered at once. Past it the reader waits
/// for one to end before it takes the next line. Small on purpose: one
/// answer can hold a month's files three times over while it is written
/// (the bytes, their base64, the line), near 90 MB at the vault's bound,
/// and the vault joins calls for one month whatever their number, so a
/// larger figure buys memory and little else.
const AT_ONCE: usize = 4;

/// One answer's place among [`AT_ONCE`], given back when it is dropped,
/// so an answer that panicked gives its place back too and the reader
/// is never left waiting on places nothing will return.
struct Place<'a>(&'a (Mutex<usize>, Condvar));

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let (count, ended) = self.0;
        *count.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        ended.notify_one();
    }
}

/// Reads messages a line at a time and answers each, until the input
/// ends. A line that is not a message is passed over.
///
/// **Each message is answered on its own, and an answer does not wait
/// for the one before it.** mecha's client sends a turn's calls
/// together and shares one relay between chats, and a call for a month
/// can wait on the vault for most of the time mecha allows a server. So
/// a second call queued behind a first could only run out of time,
/// though it is the call the vault would have joined to the first's
/// fetch. The relay holds nothing between messages, so answering them
/// side by side costs only the order of the answers, and each carries
/// the id it answers.
pub fn serve(input: impl BufRead, output: impl Write + Send, socket: &Path) -> io::Result<()> {
    let output = Mutex::new(output);
    let failed: Mutex<Option<io::Error>> = Mutex::new(None);
    let answering = (Mutex::new(0usize), Condvar::new());
    std::thread::scope(|scope| {
        for line in input.lines() {
            let line = match line {
                Ok(line) => line,
                Err(e) => {
                    failed
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get_or_insert(e);
                    break;
                }
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            let (count, ended) = &answering;
            let mut now = count.lock().unwrap_or_else(|e| e.into_inner());
            while *now >= AT_ONCE {
                now = ended.wait(now).unwrap_or_else(|e| e.into_inner());
            }
            *now += 1;
            drop(now);
            let (output, failed, answering) = (&output, &failed, &answering);
            scope.spawn(move || {
                let _place = Place(answering);
                if let Some(reply) = answer(socket, &message) {
                    // One whole line at a time, so two answers never
                    // share one.
                    let mut out = output.lock().unwrap_or_else(|e| e.into_inner());
                    let written = out
                        .write_all(reply.to_string().as_bytes())
                        .and_then(|()| out.write_all(b"\n"))
                        .and_then(|()| out.flush());
                    if let Err(e) = written {
                        failed
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get_or_insert(e);
                    }
                }
            });
        }
    });
    match failed.into_inner().unwrap_or_else(|e| e.into_inner()) {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::tests::{mine, place, ready, served, text as definition, vendor};
    use crate::month::tests::listed;
    use std::io::Cursor;

    /// Sends these one at a time, each after the last was answered, the
    /// way mecha's own code sends what must happen in order.
    fn relay(socket: &Path, lines: &[String]) -> Vec<Value> {
        lines
            .iter()
            .flat_map(|line| together(socket, std::slice::from_ref(line)))
            .collect()
    }

    /// Sends these together, as a turn's calls arrive, and returns what
    /// was answered.
    fn together(socket: &Path, lines: &[String]) -> Vec<Value> {
        let mut out = Vec::new();
        serve(Cursor::new(lines.join("\n")), &mut out, socket).unwrap();
        let mut answers: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        // An answer does not wait for the one before it, so they are
        // put back in the order they were asked.
        answers.sort_by_key(|answer| answer["id"].as_u64());
        answers
    }

    fn rpc(id: u64, method: &str, params: Value) -> String {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
    }

    fn call(id: u64, arguments: Value) -> String {
        rpc(
            id,
            "tools/call",
            json!({"name": TOOL, "arguments": arguments}),
        )
    }

    fn said(answer: &Value) -> &str {
        answer["result"]["content"][0]["text"].as_str().unwrap()
    }

    /// What mecha's class for the tool rests on: one tool, one argument,
    /// and a call that names anything else is refused before the vault
    /// is asked.
    #[test]
    fn the_one_tool_takes_a_month_and_nothing_else() {
        let nowhere = Path::new("/nonexistent/mecha-vault/vault.sock");
        let answers = relay(
            nowhere,
            &[
                rpc(1, "initialize", json!({})),
                // A notification takes no answer, and a line that is
                // not a message is passed over.
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
                "not a message".to_string(),
                rpc(2, "tools/list", json!({})),
                call(3, json!({"period": "2026-12", "vendor": "acme-cloud"})),
                call(
                    4,
                    json!({"period": "2026-12", "url": "https://files.example.com/x"}),
                ),
                call(5, json!({})),
                call(6, json!({"period": "December"})),
                call(7, json!(["2026-12"])),
                call(8, json!({"vendor": "acme-cloud"})),
                call(9, json!({"period": "2026-12"})),
                rpc(10, "resources/list", json!({})),
                rpc(
                    11,
                    "tools/call",
                    json!({"name": "vault_get", "arguments": {}}),
                ),
            ],
        );
        assert_eq!(answers.len(), 11);
        assert_eq!(
            answers[0]["result"]["serverInfo"]["name"],
            "mecha-vault-relay"
        );

        let tools = answers[1]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        let tool = &tools[0];
        assert_eq!(tool["name"], TOOL);
        let schema = &tool["inputSchema"];
        let properties: Vec<&String> = schema["properties"].as_object().unwrap().keys().collect();
        assert_eq!(
            properties,
            ["period"],
            "a second field is a second thing to say"
        );
        assert_eq!(schema["required"], json!(["period"]));
        assert_eq!(schema["additionalProperties"], json!(false));
        // Either hint set the other way would change the tool's class
        // in mecha, or claim it writes nothing.
        assert_eq!(tool["annotations"]["openWorldHint"], json!(false));
        assert_eq!(tool["annotations"]["readOnlyHint"], json!(false));

        for refused in &answers[2..8] {
            assert_eq!(refused["result"]["isError"], json!(true), "{refused}");
            assert!(said(refused).contains("nothing else"), "{refused}");
            assert!(
                !said(refused).contains("reach the vault"),
                "the vault was not asked"
            );
        }
        // The one call that is a month does reach for the vault.
        assert_eq!(answers[8]["result"]["isError"], json!(true));
        assert!(said(&answers[8]).contains("cannot reach the vault"));
        assert_eq!(answers[9]["error"]["code"], json!(-32601));
        assert_eq!(answers[10]["error"]["code"], json!(-32601));
    }

    /// mecha sends a turn's calls together. A second call is answered
    /// while the vault is still holding the first's answer, and is not
    /// queued behind it to run out of time.
    #[test]
    fn a_second_call_does_not_wait_for_the_first() {
        use crate::proto::Response;
        use std::io::Read;
        use std::sync::Arc;
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("s.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        // A vault that holds each answer until two calls are with it,
        // and gives up waiting after a while so a relay that sends one
        // at a time fails this test without hanging it.
        let held = Arc::new((Mutex::new((0usize, 0usize)), Condvar::new()));
        let seen = held.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (Ok(mut stream), seen) = (stream, seen.clone()) else {
                    return;
                };
                std::thread::spawn(move || {
                    let mut len = [0u8; 4];
                    stream.read_exact(&mut len).unwrap();
                    let mut request = vec![0u8; u32::from_be_bytes(len) as usize];
                    stream.read_exact(&mut request).unwrap();
                    let (state, arrived) = &*seen;
                    let mut now = state.lock().unwrap();
                    now.0 += 1;
                    now.1 = now.1.max(now.0);
                    arrived.notify_all();
                    let (mut now, _) = arrived
                        .wait_timeout_while(now, std::time::Duration::from_secs(3), |now| now.1 < 2)
                        .unwrap();
                    now.0 -= 1;
                    drop(now);
                    let text = serde_json::to_vec(&Response::Month { vendors: vec![] }).unwrap();
                    stream
                        .write_all(&(text.len() as u32).to_be_bytes())
                        .unwrap();
                    stream.write_all(&text).unwrap();
                });
            }
        });
        let answers = together(
            &socket,
            &[
                call(1, json!({"period": "2026-11"})),
                call(2, json!({"period": "2026-12"})),
            ],
        );
        assert_eq!(answers.len(), 2);
        for answer in &answers {
            assert_eq!(answer["result"]["isError"], json!(false), "{answer}");
        }
        assert!(said(&answers[0]).contains("2026-11") && said(&answers[1]).contains("2026-12"));
        assert_eq!(
            held.0.lock().unwrap().1,
            2,
            "both were with the vault at once"
        );
    }

    /// The two keys are half of an agreement with mecha's saving code,
    /// which this crate cannot share a constant with. Written out here,
    /// so a change to either is a failing test on this side as well.
    #[test]
    fn the_keys_mecha_reads_are_spelled_as_mecha_spells_them() {
        assert_eq!(FILENAME_KEY, "mecha-factory.ai/filename");
        assert_eq!(SAVED_KEY, "mecha-factory.ai/saved");
        assert_eq!(SAVED, "mecha/vault/saved");
        assert_eq!(HELD, "mecha/vault/held");
        assert_eq!(ANSWER, "mecha/vault/held/answer");
        assert_eq!(REFUSE, "mecha/vault/held/refuse");
        assert_eq!(SIGN_IN, "mecha/vault/sign-in");
        assert_eq!(EMAILED, "mecha/vault/sign-in/emailed");
        assert_eq!(SIGN_IN_WITH, "mecha/vault/sign-in/with");
        assert_eq!(SITES, "mecha/vault/sites");
        assert_eq!(READ, "mecha/vault/read");
        assert_eq!(READ_STEP, "mecha/vault/read/step");
        assert_eq!(READ_END, "mecha/vault/read/end");
        assert_eq!(TOOL, "invoice_fetch");
    }

    /// A month comes back as a line for each vendor and each file as a
    /// part mecha saves, with what to say back once it is written. Said
    /// back, the files are not sent again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_month_is_lines_and_files_and_what_was_written_is_said_back() {
        use base64::Engine as _;
        let v = vendor(listed).await;
        let tmp = tempfile::tempdir().unwrap();
        let (socket, _stop) = served(ready(tmp.path(), v.port, mine(tmp.path())), tmp.path()).await;
        let (first, second) = tokio::task::spawn_blocking(move || {
            let first = relay(
                &socket,
                &[
                    call(1, json!({"period": "2026-12"})),
                    rpc(
                        2,
                        NEED,
                        json!({"period": "2026-12", "vendors": ["other-co", "acme-cloud"]}),
                    ),
                    call(3, json!({"period": "2026-12"})),
                ],
            );
            // What mecha's code does after it writes the files: hand
            // back each part's own object.
            let written: Vec<Value> = first[2]["result"]["content"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|part| part["type"] == "resource")
                .map(|part| part["resource"]["_meta"][SAVED_KEY].clone())
                .collect();
            let second = relay(
                &socket,
                &[
                    rpc(4, SAVED, json!({"files": written})),
                    call(5, json!({"period": "2026-12"})),
                    rpc(
                        6,
                        SAVED,
                        json!({"files": [{"period": "2026-12", "vendor": "acme-cloud", "id": "inv-99"}]}),
                    ),
                    rpc(7, NEED, json!({"period": "2026-12", "vendors": [], "to": "x"})),
                    rpc(8, SAVED, json!({"files": []})),
                ],
            );
            (first, second)
        })
        .await
        .unwrap();

        // A month with no list is an error the run can act on, by name.
        assert_eq!(first[0]["result"]["isError"], json!(true));
        assert!(
            said(&first[0]).contains("(no_need_list)"),
            "{}",
            said(&first[0])
        );
        assert_eq!(
            first[1]["result"]["vendors"],
            json!(["acme-cloud", "other-co"])
        );

        // One vendor fetched and one not: a line each, and not an error.
        let result = &first[2]["result"];
        assert_eq!(result["isError"], json!(false));
        let text = said(&first[2]);
        assert!(text.contains("acme-cloud: fetched\n"), "{text}");
        assert!(text.contains("acme-cloud-2026-11-inv-11.pdf: invoice inv-11 for 2026-11, 41.07"));
        assert!(
            text.contains("other-co: not fetched (no_definition)"),
            "{text}"
        );
        let parts: Vec<&Value> = result["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|part| part["type"] == "resource")
            .collect();
        assert_eq!(parts.len(), 2);
        let file = &parts[0]["resource"];
        assert_eq!(file["_meta"][FILENAME_KEY], "acme-cloud-2026-11-inv-11.pdf");
        assert_eq!(file["uri"], "attachment:///acme-cloud-2026-11-inv-11.pdf");
        assert_eq!(file["mimeType"], "application/pdf");
        assert_eq!(
            file["_meta"][SAVED_KEY],
            json!({"period": "2026-12", "vendor": "acme-cloud", "id": "inv-11"})
        );
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(file["blob"].as_str().unwrap())
            .unwrap();
        assert_eq!(bytes, b"%PDF-1.7 november");

        assert_eq!(second[0]["result"]["noted"], json!(2));
        let after = &second[1]["result"];
        assert_eq!(
            after["content"].as_array().unwrap().len(),
            1,
            "no file twice"
        );
        assert!(said(&second[1]).contains("2 saved by an earlier call"));
        // A refusal from the vault reaches mecha's code with its word.
        assert_eq!(second[2]["error"]["data"]["kind"], "invalid");
        assert_eq!(second[3]["error"]["code"], json!(-32602));
        assert_eq!(second[4]["result"]["noted"], json!(0));
    }

    /// The vendors mecha matches a statement against are the ones whose
    /// definition is the one that was approved, and what could not be
    /// read is counted.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_vendors_to_match_are_the_ones_approved_as_they_are_now() {
        let v = vendor(listed).await;
        let tmp = tempfile::tempdir().unwrap();
        let (socket, _stop) = served(ready(tmp.path(), v.port, mine(tmp.path())), tmp.path()).await;
        let dir = tmp.path().join("vendors");
        let port = v.port;
        let (approved, changed, broken) = tokio::task::spawn_blocking(move || {
            let ask = || relay(&socket, &[rpc(1, VENDORS, json!({}))]).remove(0);
            let approved = ask();
            // Root replaces the definition: other text for a statement.
            place(
                &dir,
                &definition(port, |v| v["descriptors"] = json!(["SOMEONE*ELSE"])),
            );
            let changed = ask();
            place(&dir, "{");
            (approved, changed, ask())
        })
        .await
        .unwrap();
        assert_eq!(
            approved["result"],
            json!({
                "vendors": [{
                    "vendor": "acme-cloud",
                    "name": "Acme Cloud",
                    "descriptors": ["ACME*CLOUD", "ACMECLOUD.EXAMPLE"],
                    "charged": "next_month",
                }],
                "not_approved": [],
                "unreadable": 0,
            })
        );
        // The text the owner did not approve is not matched with.
        assert_eq!(changed["result"]["vendors"], json!([]));
        assert_eq!(changed["result"]["not_approved"], json!(["acme-cloud"]));
        assert_eq!(broken["result"]["vendors"], json!([]));
        assert_eq!(broken["result"]["unreadable"], json!(1));
    }
}
