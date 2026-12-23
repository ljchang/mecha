//! The owner marks a mail as a month's card statement
//! (`docs/VAULT-DESIGN.md` §7, V19).
//!
//! Two steps, both the owner's and neither a tool. **Read** shows what
//! the mail says about a month: the vendors it shows a charge from,
//! which is the need list as it would be sent. **Mark** sends it. The
//! list is the object under review, shown as itself before anything
//! leaves, and a mark is refused if the message is no longer the one
//! that was shown.
//!
//! No model is on the way. The mail program answers the message's
//! tables (`mecha-mail tables`), the vault's relay answers the approved
//! vendors, and `statement::read` matches cells.
//!
//! **mecha keeps which mails were marked and the vendors each showed**
//! (`statement::Marks`), and the need list handed to the vault is
//! always every vendor a month's marks showed: a statement comes a week
//! to a mail, and the vault's list is replaced whole each time.

use super::mail::{mail_program_at, mail_program_path, MailProgramError};
use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use mecha_core::config::Config;
use mecha_core::statement::{self, Mark, Marked, Marks, Month, Reading, Vendors};
use serde::Deserialize;
use serde_json::json;

/// Which message, and which month it is a statement for.
#[derive(Deserialize)]
pub struct Asked {
    account: String,
    thread: String,
    /// One message of a longer thread, by the id a read answered.
    #[serde(default)]
    message: Option<String>,
    month: String,
    /// On a mark: the body's hash as the read showed it.
    #[serde(default)]
    sha256: Option<String>,
    /// On a mark: the month's list as the read showed it would stand
    /// (`need_after`). The list is what the owner looked at.
    #[serde(default)]
    need: Option<Vec<String>>,
    /// On a mark: how much of the vault's own files the read said could
    /// not be read.
    #[serde(default)]
    unreadable: usize,
}

/// What `mecha-mail tables` answers.
#[derive(Deserialize)]
struct Tables {
    account: String,
    thread: String,
    message: String,
    #[serde(default)]
    from: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    received: String,
    sha256: String,
    tables: Vec<Vec<Vec<String>>>,
}

/// Why a statement was not read or not marked. Each is one line the
/// page shows as it stands.
#[derive(Debug)]
enum Refused {
    /// The request itself.
    Asked(String),
    Mail(MailProgramError),
    /// The vault or its relay.
    Vault(String),
    /// The message has no rows to read as a statement.
    NothingRead,
    /// The message is not the one that was shown.
    Changed,
    /// The list is not the one that was shown.
    ListChanged,
    /// mecha's own record of the month.
    Store(String),
    /// Recorded here, and the vault was not told.
    NotTold(String),
}

impl Refused {
    fn into_response(self) -> Response {
        let (status, why) = match self {
            Refused::Asked(why) => (StatusCode::BAD_REQUEST, why),
            Refused::Mail(e) => return e.into_response(),
            Refused::Vault(why) => (StatusCode::BAD_GATEWAY, why),
            Refused::NothingRead => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "This message has no table with anything in it, so it was not read as a \
                 statement. Nothing was marked."
                    .to_string(),
            ),
            Refused::Changed => (
                StatusCode::CONFLICT,
                "The message is not the one that was shown: its body changed, or another \
                 message was named. Read it again before marking it."
                    .to_string(),
            ),
            Refused::ListChanged => (
                StatusCode::CONFLICT,
                "The list is not the one that was shown: the vault's approved vendors, or the \
                 month's other marked mails, changed since the read. Nothing was marked. Read \
                 it again."
                    .to_string(),
            ),
            Refused::Store(why) => (StatusCode::INTERNAL_SERVER_ERROR, why),
            Refused::NotTold(why) => (
                StatusCode::BAD_GATEWAY,
                format!(
                    "Recorded here, but the vault was not told ({why}). Mark a mail for the \
                     month again to send its list."
                ),
            ),
        };
        (status, format!("{why}\n")).into_response()
    }
}

/// A message read as a statement for a month.
struct Seen {
    month: Month,
    tables: Tables,
    reading: Reading,
    vendors: Vendors,
}

fn month_of(text: &str) -> Result<Month, Refused> {
    Month::parse(text).ok_or_else(|| Refused::Asked("the month is written YYYY-MM".into()))
}

/// Reads the message's tables with the mail program and matches them
/// against the vendors the vault says are approved.
async fn see(program: &std::path::Path, config: &Config, asked: &Asked) -> Result<Seen, Refused> {
    let month = month_of(&asked.month)?;
    // The ids go after `--` or as a flag's value: they are a provider's
    // text, and one that starts with a dash must not be read as a flag.
    let mut args = vec!["tables", "--account", asked.account.as_str()];
    let message;
    if let Some(id) = &asked.message {
        message = format!("--message={id}");
        args.push(&message);
    }
    args.extend(["--", asked.thread.as_str()]);
    let out = mail_program_at(program, &args)
        .await
        .map_err(Refused::Mail)?;
    let tables: Tables = serde_json::from_slice(&out).map_err(|e| {
        Refused::Mail(MailProgramError::Failed(format!(
            "the mail program's answer could not be read: {e}"
        )))
    })?;
    let vendors = statement::vendors(config).await.map_err(Refused::Vault)?;
    let reading =
        statement::read(&tables.tables, &vendors.vendors, month).ok_or(Refused::NothingRead)?;
    Ok(Seen {
        month,
        tables,
        reading,
        vendors,
    })
}

/// The month's need list were this reading marked: what its other
/// marks showed, and this one in place of any earlier mark of the same
/// message.
fn need_with(marked: &Marked, seen: &Seen) -> Vec<String> {
    let (mut with, _) = others(marked, seen);
    with.marks.push(mark_of(seen, String::new()));
    with.need()
}

/// The month's marks without this message's own, and whether it had
/// one. What a read is set beside is the *other* mails: a mail counted
/// against itself would be said to add nothing to a list it alone made.
fn others(marked: &Marked, seen: &Seen) -> (Marked, bool) {
    let mut rest = marked.clone();
    rest.marks.retain(|kept| {
        (&kept.account, &kept.thread, &kept.message)
            != (
                &seen.tables.account,
                &seen.tables.thread,
                &seen.tables.message,
            )
    });
    let had = rest.marks.len() != marked.marks.len();
    (rest, had)
}

fn mark_of(seen: &Seen, marked_at: String) -> Mark {
    Mark {
        account: seen.tables.account.clone(),
        thread: seen.tables.thread.clone(),
        message: seen.tables.message.clone(),
        sha256: seen.tables.sha256.clone(),
        marked_at,
        vendors: seen.reading.need(),
    }
}

/// What the page shows before a mark: the reading, what could not be
/// matched and why, and the month's list as it would stand.
fn shown(seen: &Seen, marked: &Marked) -> serde_json::Value {
    let (rest, already) = others(marked, seen);
    json!({
        "month": seen.month.to_string(),
        "account": seen.tables.account,
        "thread": seen.tables.thread,
        "message": seen.tables.message,
        "from": seen.tables.from,
        "subject": seen.tables.subject,
        "received": seen.tables.received,
        "sha256": seen.tables.sha256,
        "vendors": seen.reading.vendors,
        "rows": seen.reading.rows,
        "unmatched_in_month": seen.reading.unmatched_in_month,
        "other_months": seen.reading.other_months,
        "not_approved": seen.vendors.not_approved,
        "unreadable": seen.vendors.unreadable,
        // The month's other marked mails, and whether this one is marked.
        "marked": {"marks": rest.marks.len(), "need": rest.need()},
        "already_marked": already,
        "need_after": need_with(marked, seen),
    })
}

async fn read_at(
    program: &std::path::Path,
    config: &Config,
    marks: &Marks,
    asked: &Asked,
) -> Result<serde_json::Value, Refused> {
    let seen = see(program, config, asked).await?;
    let marked = marks.read(seen.month).map_err(Refused::Store)?;
    Ok(shown(&seen, &marked))
}

/// One mark or unmark at a time in this server, held from the record's
/// change to the vault's answer. Without it two marks could change the
/// record in one order and reach the vault in the other, and the vault
/// would hold a list short of what the record adds up to with nothing
/// to say so. Two servers on one home are not held apart by this.
static TELLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Marks the message, if it and the list are still what was shown, and
/// hands the vault the month's whole list.
///
/// **What the owner looked at is the list**, and the list comes of three
/// things: the message, the vendors the vault says are approved, and
/// the month's other marks. So the mark names all of it (the message
/// and its hash, the list, and how much of the vault's files did not
/// read) and is refused when any differs from this reading.
///
/// The record is written first, and the list is derived from it, so a
/// vault that could not be told is told by marking again, and is never
/// left holding a list mecha has no record of.
async fn mark_at(
    program: &std::path::Path,
    config: &Config,
    marks: &Marks,
    asked: &Asked,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<serde_json::Value, Refused> {
    let (Some(message), Some(shown_hash), Some(shown_need)) =
        (&asked.message, &asked.sha256, &asked.need)
    else {
        return Err(Refused::Asked(
            "a mark names the message, and the hash and the list its read showed".into(),
        ));
    };
    let seen = see(program, config, asked).await?;
    if seen.tables.sha256 != *shown_hash || seen.tables.message != *message {
        return Err(Refused::Changed);
    }
    let _telling = TELLING.lock().await;
    let before = marks.read(seen.month).map_err(Refused::Store)?;
    if need_with(&before, &seen) != *shown_need || seen.vendors.unreadable != asked.unreadable {
        return Err(Refused::ListChanged);
    }
    let marked = marks
        .add(seen.month, mark_of(&seen, now.to_rfc3339()))
        .map_err(Refused::Store)?;
    let need = marked.need();
    statement::set_need(config, seen.month, &need)
        .await
        .map_err(Refused::NotTold)?;
    Ok(json!({
        "ok": true,
        "month": seen.month.to_string(),
        "marks": marked.marks.len(),
        "need": need,
    }))
}

/// Takes a mark back. The vault is handed what the month's other marks
/// add up to. **With no mark left it is told nothing**: an empty list
/// says the month needs no invoice, which nobody has read a statement
/// to say, and the vault has no way to be told a month has no list. So
/// its list stays as it was, and the answer says so.
async fn unmark_at(
    config: &Config,
    marks: &Marks,
    asked: &Asked,
) -> Result<serde_json::Value, Refused> {
    let month = month_of(&asked.month)?;
    let Some(message) = &asked.message else {
        return Err(Refused::Asked("which message's mark is not named".into()));
    };
    let _telling = TELLING.lock().await;
    let (marked, was) = marks
        .remove(month, &asked.account, &asked.thread, message)
        .map_err(Refused::Store)?;
    if !was {
        return Err(Refused::Asked(format!(
            "that message is not marked for {month}"
        )));
    }
    let need = marked.need();
    let vault = if marked.marks.is_empty() {
        "kept"
    } else {
        statement::set_need(config, month, &need)
            .await
            .map_err(Refused::NotTold)?;
        "told"
    };
    Ok(json!({
        "ok": true,
        "month": month.to_string(),
        "marks": marked.marks.len(),
        "need": need,
        // `told`: the vault holds `need`. `kept`: no mark is left, and
        // the vault still holds the list it had.
        "vault": vault,
    }))
}

/// The mail program beside this one, the global config, and the marks
/// under the mecha home: what a request works with.
fn at_hand() -> Result<(std::path::PathBuf, Config, Marks), Refused> {
    let executable = std::env::current_exe().map_err(|e| {
        Refused::Mail(MailProgramError::Failed(format!(
            "this server could not find its own program: {e}"
        )))
    })?;
    let program = mail_program_path(&executable).map_err(Refused::Mail)?;
    // The global file only: this is the owner's door, and a project's
    // file has no say in which program is the vault's relay.
    let config = Config::load_global()
        .map_err(|e| Refused::Store(format!("the configuration did not load: {e}")))?;
    let home = mecha_core::work::mecha_home()
        .map_err(|e| Refused::Store(format!("there is no mecha home: {e}")))?;
    Ok((program, config, Marks::under(&home)))
}

/// `POST /api/invoices/statement/read`: what a mail says about a month.
/// It changes nothing; it is a POST because it reads a mailbox and asks
/// the vault, which a page that merely loads must not cause.
pub async fn read(Json(asked): Json<Asked>) -> Response {
    let answer = match at_hand() {
        Ok((program, config, marks)) => read_at(&program, &config, &marks, &asked).await,
        Err(refused) => Err(refused),
    };
    match answer {
        Ok(shown) => Json(shown).into_response(),
        Err(refused) => refused.into_response(),
    }
}

/// `POST /api/invoices/statement/mark`: the owner's yes to what a read
/// showed.
pub async fn mark(Json(asked): Json<Asked>) -> Response {
    let answer = match at_hand() {
        Ok((program, config, marks)) => {
            mark_at(&program, &config, &marks, &asked, chrono::Utc::now()).await
        }
        Err(refused) => Err(refused),
    };
    match answer {
        Ok(done) => Json(done).into_response(),
        Err(refused) => refused.into_response(),
    }
}

/// `POST /api/invoices/statement/unmark`: a mark taken back.
pub async fn unmark(Json(asked): Json<Asked>) -> Response {
    let answer = match at_hand() {
        Ok((_, config, marks)) => unmark_at(&config, &marks, &asked).await,
        Err(refused) => Err(refused),
    };
    match answer {
        Ok(done) => Json(done).into_response(),
        Err(refused) => refused.into_response(),
    }
}

#[derive(Deserialize)]
pub struct MonthQuery {
    month: String,
}

/// `GET /api/invoices/statement?month=`: which mails are marked for a
/// month and the list they add up to. mecha's own record; neither the
/// mailbox nor the vault is asked.
pub async fn marked(Query(q): Query<MonthQuery>) -> Response {
    let answer = month_of(&q.month).and_then(|month| {
        let home = mecha_core::work::mecha_home()
            .map_err(|e| Refused::Store(format!("there is no mecha home: {e}")))?;
        let marked = Marks::under(&home).read(month).map_err(Refused::Store)?;
        Ok(json!({"month": month.to_string(), "need": marked.need(), "marks": marked.marks}))
    });
    match answer {
        Ok(marked) => Json(marked).into_response(),
        Err(refused) => refused.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A made-up mail program: `tables` answers one message, whose body
    /// hash is whatever the file `hash` beside it holds.
    const MAIL: &str = r#"#!/usr/bin/env python3
import json, os, sys
here = os.path.dirname(os.path.abspath(__file__))
with open(os.path.join(here, "mail-args.jsonl"), "a") as f:
    f.write(json.dumps(sys.argv[1:]) + "\n")
thread = sys.argv[-1]
tables = [[["Date", "Merchant", "Amount"],
           ["12/03/2026", "ACME*CLOUD SEATTLE", "$41.07"],
           ["12/05/2026", "A SHOP NOBODY APPROVED", "$3.50"],
           ["11/28/2026", "ACME*CLOUD SEATTLE", "$40.00"]]]
if thread == "t-other":
    tables = [[["12/09/2026", "OTHER CO", "$9.00"]]]
if thread == "t-empty":
    tables = []
print(json.dumps({"account": "work", "thread": thread, "message": "<m1@x>",
    "from": "lab@example.org", "subject": "Card charges", "received": "2026-12-07T09:00:00Z",
    "sha256": open(os.path.join(here, "hash")).read().strip(), "tables": tables}))
"#;

    /// A made-up relay: the approved vendors, and a need list taken
    /// unless the file `deaf` is beside it.
    const RELAY: &str = r#"#!/usr/bin/env python3
import json, os, sys
here = os.path.dirname(os.path.abspath(__file__))
for line in sys.stdin:
    msg = json.loads(line)
    if "id" not in msg:
        continue
    method = msg.get("method")
    reply = {"jsonrpc": "2.0", "id": msg["id"]}
    if method == "initialize":
        reply["result"] = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                           "serverInfo": {"name": "mecha-vault-relay", "version": "0"}}
    elif method == "mecha/vault/vendors":
        reply["result"] = {"vendors": [
            {"vendor": "acme-cloud", "name": "Acme Cloud", "descriptors": ["ACME*CLOUD"]},
            {"vendor": "other-co", "name": "Other Co", "descriptors": ["OTHER CO"]}],
            "not_approved": ["quiet-co"],
            "unreadable": 2 if os.path.exists(os.path.join(here, "short")) else 0}
    elif method == "mecha/vault/need":
        # `slow`: a list of one vendor takes its time, so a later call
        # with more can overtake it.
        if os.path.exists(os.path.join(here, "slow")) and len(msg["params"]["vendors"]) == 1:
            import time
            time.sleep(0.6)
        if os.path.exists(os.path.join(here, "deaf")):
            reply["error"] = {"code": -32000, "message": "refused (store)"}
        else:
            with open(os.path.join(here, "need.jsonl"), "a") as f:
                f.write(json.dumps(msg["params"]) + "\n")
            reply["result"] = msg["params"]
    else:
        reply["result"] = {}
    sys.stdout.write(json.dumps(reply) + "\n")
    sys.stdout.flush()
"#;

    /// A directory of one test's own, removed when the test ends.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct World {
        /// The relay's start reads the config under `MECHA_HOME`, so without
        /// a home of its own a test reads whichever one another test set.
        _home: crate::testenv::HomeGuard,
        dir: Scratch,
        mail: std::path::PathBuf,
        config: Config,
        marks: Marks,
    }

    fn world() -> World {
        let home = crate::testenv::HomeGuard::new("invoices");
        let made = std::env::temp_dir().join(format!("mecha-invoices-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&made).unwrap();
        let dir = Scratch(made.canonicalize().unwrap());
        let script = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let mail = script("mecha-mail", MAIL);
        let relay = script("mecha-vault-relay", RELAY);
        std::fs::write(dir.path().join("hash"), "a".repeat(64)).unwrap();
        let mut config = Config::default();
        config.mcp.push(mecha_core::config::McpServerConfig {
            name: "vault".into(),
            command: relay.display().to_string(),
            from_operator: true,
            ..Default::default()
        });
        let marks = Marks::under(&dir.path().join("home"));
        World {
            _home: home,
            dir,
            mail,
            config,
            marks,
        }
    }

    fn asked(thread: &str, month: &str, shown: Option<&str>) -> Asked {
        Asked {
            account: "work".into(),
            thread: thread.into(),
            message: shown.map(|_| "<m1@x>".to_string()),
            month: month.into(),
            sha256: shown.map(str::to_string),
            need: None,
            unreadable: 0,
        }
    }

    /// A mark of December's statement, naming what its read showed.
    fn marking(thread: &str, hash: &str, need: &[&str]) -> Asked {
        Asked {
            need: Some(need.iter().map(|v| v.to_string()).collect()),
            ..asked(thread, "2026-12", Some(hash))
        }
    }

    fn needs(w: &World) -> Vec<serde_json::Value> {
        std::fs::read_to_string(w.dir.path().join("need.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn now() -> chrono::DateTime<chrono::Utc> {
        "2026-12-13T12:00:00Z".parse().unwrap()
    }

    /// A read shows the need list as it would be sent and sends
    /// nothing; the mark sends it, and a second mail for the month adds
    /// to the list where it would otherwise replace it.
    #[tokio::test]
    async fn a_read_shows_the_list_and_a_mark_sends_the_months_whole_list() {
        let w = world();
        let shown = read_at(&w.mail, &w.config, &w.marks, &asked("t-1", "2026-12", None))
            .await
            .unwrap();
        assert_eq!(shown["vendors"][0]["vendor"], "acme-cloud");
        assert_eq!(shown["vendors"][0]["in_month"], 1);
        assert_eq!(shown["unmatched_in_month"], 1);
        assert_eq!(shown["other_months"], 1);
        assert_eq!(shown["not_approved"], json!(["quiet-co"]));
        assert_eq!(shown["need_after"], json!(["acme-cloud"]));
        assert_eq!(shown["marked"], json!({"marks": 0, "need": []}));
        assert_eq!(shown["already_marked"], false);
        assert_eq!(shown["message"], "<m1@x>");
        // Nothing of a row is in what the page is handed.
        assert!(!shown.to_string().contains("NOBODY APPROVED"), "{shown}");
        assert!(needs(&w).is_empty(), "a read sends nothing");
        assert!(w
            .marks
            .read(Month::parse("2026-12").unwrap())
            .unwrap()
            .marks
            .is_empty());

        let hash = "a".repeat(64);
        let done = mark_at(
            &w.mail,
            &w.config,
            &w.marks,
            &marking("t-1", &hash, &["acme-cloud"]),
            now(),
        )
        .await
        .unwrap();
        assert_eq!(done["need"], json!(["acme-cloud"]));
        assert_eq!(
            needs(&w),
            [json!({"period": "2026-12", "vendors": ["acme-cloud"]})]
        );

        // The next week's mail: the list is both, and the read says so
        // before the mark.
        let shown = read_at(
            &w.mail,
            &w.config,
            &w.marks,
            &asked("t-other", "2026-12", None),
        )
        .await
        .unwrap();
        assert_eq!(shown["marked"], json!({"marks": 1, "need": ["acme-cloud"]}));
        assert_eq!(shown["need_after"], json!(["acme-cloud", "other-co"]));
        mark_at(
            &w.mail,
            &w.config,
            &w.marks,
            &marking("t-other", &hash, &["acme-cloud", "other-co"]),
            now(),
        )
        .await
        .unwrap();
        assert_eq!(
            needs(&w)[1],
            json!({"period": "2026-12", "vendors": ["acme-cloud", "other-co"]})
        );
        // The ids reached the mail program as values, never as flags.
        let args = std::fs::read_to_string(w.dir.path().join("mail-args.jsonl")).unwrap();
        let last: Vec<String> = serde_json::from_str(args.lines().last().unwrap()).unwrap();
        assert_eq!(
            last,
            [
                "tables",
                "--account",
                "work",
                "--message=<m1@x>",
                "--",
                "t-other"
            ]
        );

        // Read again once marked, a mail is not counted against itself:
        // what it is set beside is the month's other mails.
        let again = read_at(&w.mail, &w.config, &w.marks, &asked("t-1", "2026-12", None))
            .await
            .unwrap();
        assert_eq!(again["marked"], json!({"marks": 1, "need": ["other-co"]}));
        assert_eq!(again["already_marked"], true);
        assert_eq!(again["need_after"], json!(["acme-cloud", "other-co"]));
    }

    /// A mark is the owner's yes to what was shown. A message whose
    /// body is not the one shown is refused, and nothing is recorded or
    /// sent.
    #[tokio::test]
    async fn a_message_that_changed_since_it_was_shown_is_not_marked() {
        let w = world();
        let shown = "a".repeat(64);
        std::fs::write(w.dir.path().join("hash"), "b".repeat(64)).unwrap();
        let refused = mark_at(
            &w.mail,
            &w.config,
            &w.marks,
            &marking("t-1", &shown, &["acme-cloud"]),
            now(),
        )
        .await
        .unwrap_err();
        assert!(matches!(refused, Refused::Changed), "{refused:?}");
        // Nor is a mark that names no hash, or a month that is not one.
        let bare = mark_at(
            &w.mail,
            &w.config,
            &w.marks,
            &asked("t-1", "2026-12", None),
            now(),
        )
        .await
        .unwrap_err();
        assert!(matches!(bare, Refused::Asked(_)), "{bare:?}");
        let month = read_at(
            &w.mail,
            &w.config,
            &w.marks,
            &asked("t-1", "December", None),
        )
        .await
        .unwrap_err();
        assert!(matches!(month, Refused::Asked(_)), "{month:?}");
        assert!(needs(&w).is_empty());
        assert!(w
            .marks
            .read(Month::parse("2026-12").unwrap())
            .unwrap()
            .marks
            .is_empty());
    }

    /// A message with no rows is not a statement with no charges: it is
    /// refused, and the month's list is not replaced with nothing.
    #[tokio::test]
    async fn a_message_with_nothing_to_read_is_refused_and_sends_no_empty_list() {
        let w = world();
        let hash = "a".repeat(64);
        let read = read_at(
            &w.mail,
            &w.config,
            &w.marks,
            &asked("t-empty", "2026-12", None),
        )
        .await
        .unwrap_err();
        assert!(matches!(read, Refused::NothingRead), "{read:?}");
        let marked = mark_at(
            &w.mail,
            &w.config,
            &w.marks,
            &marking("t-empty", &hash, &[]),
            now(),
        )
        .await
        .unwrap_err();
        assert!(matches!(marked, Refused::NothingRead), "{marked:?}");
        assert!(needs(&w).is_empty());
    }

    /// A mark taken back leaves the vault holding what the other marks
    /// add up to. Taking back the last one sends nothing: an empty list
    /// would say the month needs no invoice.
    #[tokio::test]
    async fn a_mark_taken_back_sends_the_rest_and_the_last_one_sends_nothing() {
        let w = world();
        let hash = "a".repeat(64);
        let both = ["acme-cloud", "other-co"];
        for (thread, need) in [("t-1", &both[..1]), ("t-other", &both[..])] {
            mark_at(
                &w.mail,
                &w.config,
                &w.marks,
                &marking(thread, &hash, need),
                now(),
            )
            .await
            .unwrap();
        }
        let done = unmark_at(&w.config, &w.marks, &asked("t-1", "2026-12", Some(&hash)))
            .await
            .unwrap();
        assert_eq!(done["need"], json!(["other-co"]));
        assert_eq!(done["vault"], "told");
        assert_eq!(
            needs(&w).last().unwrap(),
            &json!({"period": "2026-12", "vendors": ["other-co"]})
        );
        let sent = needs(&w).len();

        // Not marked, so nothing to take back, and nothing sent.
        let again = unmark_at(&w.config, &w.marks, &asked("t-1", "2026-12", Some(&hash)))
            .await
            .unwrap_err();
        assert!(matches!(again, Refused::Asked(_)), "{again:?}");

        let last = unmark_at(
            &w.config,
            &w.marks,
            &marking("t-other", &hash, &["acme-cloud", "other-co"]),
        )
        .await
        .unwrap();
        assert_eq!(
            (&last["vault"], &last["marks"]),
            (&json!("kept"), &json!(0))
        );
        assert_eq!(needs(&w).len(), sent, "no empty list was sent");
    }

    /// The list is what the owner looked at. A mark whose list is not
    /// the one this reading gives is refused, and nothing is recorded or
    /// sent: another mail marked since, a vendor's approval changed, or
    /// a vault that now says its own files did not all read.
    #[tokio::test]
    async fn a_list_that_changed_since_it_was_shown_is_not_marked() {
        let w = world();
        let hash = "a".repeat(64);
        let december = Month::parse("2026-12").unwrap();
        // Read t-1 (its list would be acme-cloud alone), and then
        // another mail is marked before the yes arrives.
        mark_at(
            &w.mail,
            &w.config,
            &w.marks,
            &marking("t-other", &hash, &["other-co"]),
            now(),
        )
        .await
        .unwrap();
        let stale = mark_at(
            &w.mail,
            &w.config,
            &w.marks,
            &marking("t-1", &hash, &["acme-cloud"]),
            now(),
        )
        .await
        .unwrap_err();
        assert!(matches!(stale, Refused::ListChanged), "{stale:?}");

        // The vault now says two of its files did not read, which the
        // read that was shown did not say.
        std::fs::write(w.dir.path().join("short"), "").unwrap();
        let short = mark_at(
            &w.mail,
            &w.config,
            &w.marks,
            &marking("t-1", &hash, &["acme-cloud", "other-co"]),
            now(),
        )
        .await
        .unwrap_err();
        assert!(matches!(short, Refused::ListChanged), "{short:?}");
        // Shown with that said, it is the owner's to mark.
        let told = Asked {
            unreadable: 2,
            ..marking("t-1", &hash, &["acme-cloud", "other-co"])
        };
        mark_at(&w.mail, &w.config, &w.marks, &told, now())
            .await
            .unwrap();

        // A mark that names no list is not one.
        let bare = Asked {
            need: None,
            ..marking("t-1", &hash, &[])
        };
        let refused = mark_at(&w.mail, &w.config, &w.marks, &bare, now())
            .await
            .unwrap_err();
        assert!(matches!(refused, Refused::Asked(_)), "{refused:?}");

        // Two refusals: one mark before them, one after, and no more.
        assert_eq!(needs(&w).len(), 2);
        assert_eq!(w.marks.read(december).unwrap().marks.len(), 2);
    }

    /// Two marks in flight together: the vault is last told the list
    /// the record adds up to, however slow the first call to it is.
    #[tokio::test]
    async fn two_marks_at_once_leave_the_vault_the_list_the_record_adds_up_to() {
        let w = world();
        let hash = "a".repeat(64);
        let december = Month::parse("2026-12").unwrap();
        std::fs::write(w.dir.path().join("slow"), "").unwrap();
        let first = marking("t-1", &hash, &["acme-cloud"]);
        let second = marking("t-other", &hash, &["acme-cloud", "other-co"]);
        // The first says when it has ended, so the second's wait ends on
        // that and not on a clock: a first mark that ends with nothing on
        // record would otherwise leave the wait spinning for ever (a CI
        // job hung 2 h 20 min on it), and a clock short enough to notice
        // would fail a first mark that is only slow behind the other
        // tests' turns at `TELLING`.
        let ended = std::sync::atomic::AtomicBool::new(false);
        let one = async {
            let result = mark_at(&w.mail, &w.config, &w.marks, &first, now()).await;
            ended.store(true, std::sync::atomic::Ordering::SeqCst);
            result
        };
        let two = async {
            // Started once the first is on record, while its slow call
            // to the vault is still out.
            while w.marks.read(december).unwrap().marks.is_empty() {
                if ended.load(std::sync::atomic::Ordering::SeqCst) {
                    return Err("the first mark ended with nothing on record".to_string());
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            mark_at(&w.mail, &w.config, &w.marks, &second, now())
                .await
                .map_err(|e| format!("the second mark: {e:?}"))
        };
        // A backstop only. The calls in `mark_at` have deadlines of their
        // own, which name the call that stalled: `mail_program_at` 90 s,
        // and each ask of the vault two `McpClient` requests of 120 s (the
        // `initialize` and the call), asked twice a mark, so about 570 s
        // a mark and the second behind the first. This sits above both
        // marks' worth, so it speaks only for what has no deadline (the
        // wait for `TELLING`) or if one is lost. It goes over the `join!`,
        // not over the first mark alone: a timeout on the first would
        // stop polling it without `ended` being set, and the second's
        // wait would spin for ever.
        let both = tokio::time::timeout(std::time::Duration::from_secs(1200), async {
            tokio::join!(one, two)
        });
        let (one, two) = both.await.expect("the marks did not end within 1200 s");
        if let Err(why) = &two {
            panic!("{why}; the first mark ended with {one:?}");
        }
        one.unwrap();
        assert_eq!(
            needs(&w).last().unwrap()["vendors"],
            json!(w.marks.read(december).unwrap().need())
        );
        assert_eq!(needs(&w).len(), 2);
    }

    /// A vault that could not be told leaves the mark on record, says
    /// so, and marking again sends the list.
    #[tokio::test]
    async fn a_vault_that_was_not_told_is_said_and_marking_again_tells_it() {
        let w = world();
        let hash = "a".repeat(64);
        std::fs::write(w.dir.path().join("deaf"), "").unwrap();
        let refused = mark_at(
            &w.mail,
            &w.config,
            &w.marks,
            &marking("t-1", &hash, &["acme-cloud"]),
            now(),
        )
        .await
        .unwrap_err();
        assert!(matches!(refused, Refused::NotTold(_)), "{refused:?}");
        let december = Month::parse("2026-12").unwrap();
        assert_eq!(w.marks.read(december).unwrap().marks.len(), 1);

        std::fs::remove_file(w.dir.path().join("deaf")).unwrap();
        mark_at(
            &w.mail,
            &w.config,
            &w.marks,
            &marking("t-1", &hash, &["acme-cloud"]),
            now(),
        )
        .await
        .unwrap();
        assert_eq!(w.marks.read(december).unwrap().marks.len(), 1);
        assert_eq!(
            needs(&w),
            [json!({"period": "2026-12", "vendors": ["acme-cloud"]})]
        );

        // With no relay entry, the read says what writes one.
        let none = read_at(
            &w.mail,
            &Config::default(),
            &w.marks,
            &asked("t-1", "2026-12", None),
        )
        .await
        .unwrap_err();
        let Refused::Vault(why) = none else {
            panic!("{none:?}")
        };
        assert!(why.contains("mecha features enable invoices"), "{why}");
    }
}
