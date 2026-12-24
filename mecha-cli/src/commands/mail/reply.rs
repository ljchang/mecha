//! The MCP and command boundaries for Reply after. The store lock spans
//! lookup, creation and linkage, including recovery of an interrupted call.
use super::{mail_capture, resolve_account, resolve_thread, Record, TriageStore};
use crate::commands::{actor, outbox, tasks};
use crate::{setup, GlobalOpts};
use anyhow::{ensure, Context, Result};
use chrono::{NaiveDate, Utc};
use mecha_core::capture::{self, Lane};
use mecha_core::closure::{self, Actor};
use mecha_core::mail_triage::reply::{Finish, Locked, Reply, Return, CLOSED, OWED};
use serde_json::{json, Value};

#[derive(Debug, clap::Args)]
pub struct Target {
    pub thread: String,
    #[arg(long)]
    pub account: Option<String>,
    /// Refuse a stale tap after a different task took over the thread.
    #[arg(long, hide = true)]
    pub task: Option<String>,
}

#[derive(Debug, clap::Args)]
pub struct After {
    #[command(flatten)]
    pub target: Target,
    /// What must happen first. Omit for the standard wording.
    #[arg(long)]
    pub first: Option<String>,
    #[arg(long, hide = true, conflicts_with = "first")]
    pub first_stdin: bool,
    #[arg(long, default_value="me", value_parser=["me", "mecha", "both"])]
    pub who: String,
    /// Come back late after this date (YYYY-MM-DD).
    #[arg(long)]
    pub due: Option<NaiveDate>,
}

fn owner() -> Result<()> {
    ensure!(
        actor::acting_actor() == Actor::Owner,
        "Only the owner can change an owed reply."
    );
    Ok(())
}

fn resolve(store: &TriageStore, target: &Target) -> Result<Record> {
    let id = resolve_thread(store, &target.thread)?;
    let account = resolve_account(store, &id, target.account.as_deref())?;
    ensure!(!account.contains('/'), "Invalid account");
    store
        .get(&account, &id)
        .filter(|r| r.account == account && r.thread_id == id)
        .context("No matching thread in that account")
}

pub async fn after(global: &GlobalOpts, args: After) -> Result<()> {
    owner()?;
    let line = if args.first_stdin {
        Some(std::io::read_to_string(std::io::stdin())?)
    } else {
        args.first
    };
    let store = TriageStore::open(TriageStore::default_root()?)?;
    let initial = resolve(&store, &args.target)?;
    ensure!(
        initial.state == OWED || initial.can_reply_after(),
        "Reply after is unavailable for this thread."
    );
    let owed = initial.reply()?.is_some_and(|link| link.linked);
    ensure!(
        !owed || (line.is_none() && args.due.is_none()),
        "A reply is already owed on this thread, and its line and date stand. Drop it first to start again."
    );
    let prepared = if owed {
        None
    } else {
        Some(setup::prepare_tools(global, false).await?)
    };
    let lock = store.lock()?;
    let mut r = resolve(&store, &args.target)?;
    let lane = match args.who.as_str() {
        "both" => Lane::Shared,
        "mecha" => Lane::Mecha,
        _ => Lane::Yours,
    };
    let mut link = match r.reply()? {
        Some(link) => link,
        None => Reply::new(&r, line.as_deref(), lane, args.due, Utc::now())?,
    };
    if let Some(expected) = args.target.task {
        ensure!(link.task.as_ref() == Some(&expected), "Task link changed.");
    }
    if !link.linked {
        let prepared = prepared.as_ref().context("Thread changed. Refresh Mail.")?;
        link_task(prepared, &lock, &mut r, &mut link).await?;
        drop(lock);
        if let Some(id) = link.task.as_deref() {
            super::bind_work(prepared, &r, id).await;
        }
    }
    println!("{}", json!({"task":link.task, "state":OWED}));
    Ok(())
}

async fn link_task(
    prepared: &setup::PreparedTools,
    lock: &Locked<'_>,
    r: &mut Record,
    link: &mut Reply,
) -> Result<()> {
    if link.linked {
        return Ok(());
    }
    let _capture = super::capture_ticket(r)?;
    let board = tasks::call_with(prepared, "kg_task_list", json!({})).await?;
    let existing = open_on(&board, r)?;
    if let Some(id) = &link.task {
        ensure!(
            existing == Some(id.as_str()),
            "Could not verify the linked open task"
        );
    }
    if let Some(id) = existing {
        link.task = Some(id.to_owned());
    } else {
        // If the child dies in create, the next lookup finds the pointer.
        let mut args = mail_capture(r, None, "@email");
        if let Some(date) = link.due {
            args["due"] = json!(date);
        }
        tasks::stamp(
            &mut args,
            closure::LogWords {
                actor: "owner",
                surface: "mail",
            },
        );
        lock.save(r, link)?;
        let created = tasks::call_with(prepared, "kg_task_create", args).await?;
        link.task = Some(
            created["id"]
                .as_str()
                .filter(|s| mecha_core::wait::valid_mail_pointer(s))
                .context("Task created without an id. Refresh Mail to recover.")?
                .into(),
        );
    }
    lock.save(r, link)?;
    let id = link.task.as_deref().context("missing task id")?;
    let mut row = tasks::find_task_with(prepared, id).await?;
    ensure!(
        r.carries(&row) && tasks::open_task(&row),
        "Task no longer matches this thread"
    );
    let mut args = json!({"task":id,"lane":link.lane});
    if row["shape"].is_null() {
        args["shape"] = json!(capture::mail_shape(r.verdict.as_ref().map(|v| v.proposed)));
    }
    if let Some(date) = link.due {
        args["due"] = json!(date);
    }
    tasks::stamp(
        &mut args,
        closure::LogWords {
            actor: "owner",
            surface: "mail",
        },
    );
    if row["lane"] != args["lane"]
        || row["shape"].is_null()
        || (existing.is_some() && link.due.is_some())
    {
        tasks::call_with(prepared, "kg_task_update", args).await?;
        row = tasks::find_task_with(prepared, id).await?;
    }
    ensure!(
        row["lane"] == json!(link.lane) && r.carries(&row) && tasks::open_task(&row),
        "Could not verify the lane. Update mecha-graph and refresh Mail."
    );
    lock.linked(r, link)
}

pub(crate) fn open_on<'a>(board: &'a Value, r: &Record) -> Result<Option<&'a str>> {
    for row in board["items"]
        .as_array()
        .context("Board returned no task list")?
    {
        if !r.carries(row) {
            continue;
        }
        if row["status"]
            .as_str()
            .is_some_and(closure::is_closed_status)
        {
            continue;
        }
        ensure!(tasks::open_task(row), "Unknown task status");
        return Ok(Some(
            row["id"]
                .as_str()
                .filter(|v| mecha_core::wait::valid_mail_pointer(v))
                .context("Missing or invalid task id")?,
        ));
    }
    ensure!(
        board["truncated"] != true,
        "Board was truncated. Cannot rule out an existing task."
    );
    Ok(None)
}

pub async fn act(global: &GlobalOpts, target: Target, how: Option<Finish>) -> Result<()> {
    owner()?;
    let store = TriageStore::open(TriageStore::default_root()?)?;
    let lock = store.lock()?;
    let mut r = resolve(&store, &target)?;
    let link = match r.reply() {
        Err(_) if how == Some(Finish::Dropped) => {
            ensure!(
                target
                    .task
                    .as_deref()
                    .is_none_or(|id| id == r.reply_task_id().unwrap_or("*")),
                "The linked task changed. Refresh Mail."
            );
            let Some(link) = lock.repair_for_drop(&mut r)? else {
                eprintln!("Released the reply. No readable task id. The board was left unchanged.");
                return Ok(());
            };
            Some(link)
        }
        other => other?,
    };
    drop(lock);
    let Some(link) = link else {
        ensure!(
            r.rest.contains_key(CLOSED),
            "There is no reply owed on this thread."
        );
        return Ok(());
    };
    let id = link
        .task
        .as_deref()
        .context("Refresh Mail to finish linking this task.")?;
    ensure!(
        target.task.as_deref().is_none_or(|t| t == id),
        "The linked task changed. Refresh Mail."
    );
    tasks::reply_action(global, id, how).await
}

pub fn seen(target: Target, latest: chrono::DateTime<Utc>) -> Result<()> {
    owner()?;
    let store = TriageStore::open_existing_default().context("Mail is unavailable")?;
    let lock = store.lock()?;
    let mut row = resolve(&store, &target)?;
    lock.seen(
        &mut row,
        target.task.as_deref().context("Missing task id")?,
        latest,
    )
}

/// A sweep only reads local records in the common case. A graph call
/// is necessary for an unfinished link or a close, never to start work.
pub async fn refresh(global: &GlobalOpts) -> Result<()> {
    if std::env::var_os("MECHA_PRE_TASK_CLOSE").is_some() {
        return Ok(());
    }
    let Some(store) = TriageStore::open_existing_default() else {
        return Ok(());
    };
    let rows = store.list()?;
    if !rows.iter().any(Record::needs_reply_check) || actor::acting_actor() != Actor::Owner {
        return Ok(());
    }
    let items = outbox::open_store()?.items()?;
    let today = mecha_core::config::Config::load_global()?
        .agent
        .timezone()
        .map_or_else(
            || chrono::Local::now().date_naive(),
            |tz| Utc::now().with_timezone(&tz).date_naive(),
        );
    for row in rows.iter().filter(|r| r.needs_reply_check()) {
        let one = async {
            let prepared = if matches!(
                row.reply(),
                Ok(Some(link)) if !link.linked && link.closing != Some(Finish::Unknown)
            ) {
                Some(setup::prepare_tools(global, false).await?)
            } else {
                None
            };
            let lock = store.lock()?;
            let mut r = store
                .get(&row.account, &row.thread_id)
                .context("Missing thread")?;
            lock.flush(&mut r)?;
            // The listing reports unreadable links once and retains their rows.
            let Ok(Some(mut link)) = r.reply() else {
                return Ok(());
            };
            if link.closing == Some(Finish::Unknown) {
                return Ok(());
            }
            if !link.linked {
                let Some(prepared) = prepared.as_ref() else {
                    return Ok(());
                };
                link_task(prepared, &lock, &mut r, &mut link).await?;
            }
            let unique = rows.iter().filter(|s| s.thread_id == row.thread_id).count() == 1;
            let sent = link.sent(&r, &items, unique);
            if let Some(how) = link.closing.or_else(|| sent.map(|_| Finish::Sent)) {
                let id = link.task.as_deref().context("Missing reply task")?;
                drop(lock);
                return tasks::reply_action(global, id, Some(how)).await;
            }
            if let Some(draft) = link.staged(&r, &items, unique) {
                lock.return_once(&mut r, &mut link, Return::Draft, Some(&draft.id))?;
            } else if link.due.is_some_and(|date| date < today) {
                lock.return_once(&mut r, &mut link, Return::Late, None)?;
            }
            drop(lock);
            if let (Some(prepared), Some(id)) = (prepared.as_ref(), link.task.as_deref()) {
                super::bind_work(prepared, &r, id).await;
            }
            Ok(())
        }
        .await;
        if let Err(e) = one {
            eprintln!(
                "Could not refresh reply {}: {e:#}",
                super::handle(&row.thread_id)
            );
        }
    }
    Ok(())
}

pub async fn observe(global: &GlobalOpts) {
    if let Err(e) = refresh(global).await {
        eprintln!("Could not refresh owed replies: {e:#}");
    }
}

pub fn attach(board: &mut Value) -> Result<()> {
    let store = TriageStore::open_existing_default();
    let mut warned = false;
    for row in board["items"].as_array_mut().into_iter().flatten() {
        if let Some(o) = row.as_object_mut() {
            o.remove(OWED);
            o.remove(CLOSED);
        }
        let Some(store) = &store else { continue };
        let p = &row["captured_from"];
        let (Some(a), Some(t)) = (p["account"].as_str(), p["id"].as_str()) else {
            continue;
        };
        if p["kind"] != "mail" || a.contains('/') {
            continue;
        }
        let Some(r) = store.get(a, t).filter(|r| r.carries(row)) else {
            continue;
        };
        let Ok(link) = r.reply() else {
            if !warned {
                eprintln!("Mail has an unreadable reply link. Open Mail and choose Drop reply to release it.");
                warned = true;
            }
            continue;
        };
        if let Some(link) = link.filter(|l| l.linked && row["id"] == json!(l.task)) {
            row[OWED] = json!(link);
            row["lane"] = json!(link.lane);
        }
        if !tasks::open_task(row) {
            if let Some(end) = r.rest.get(CLOSED).filter(|c| c["task"] == row["id"]) {
                row[CLOSED] = end["how"].clone();
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record() -> Record {
        serde_json::from_value(json!({"account":"desk","thread_id":"maple","state":"classified",
        "from":"desk@example.org", "date":"2026-12-20T03:12:00Z","subject":"outside subject",
        "verdict":{"bucket":"respond","urgency":"week","proposed":"reply","request_type":"meeting","one_line":"outside summary"}})).unwrap()
    }

    #[test]
    fn a_partial_board_or_another_mailbox_is_not_a_match() {
        let r = record();
        let mut board = json!({"items":[{"id":"oak","status":"next","captured_from":{"kind":"mail","account":"other","id":"maple"}}]});
        assert_eq!(open_on(&board, &r).unwrap(), None);
        board["truncated"] = json!(true);
        assert!(open_on(&board, &r).is_err());
        board["items"][0]["captured_from"]["account"] = json!("desk");
        assert_eq!(open_on(&board, &r).unwrap(), Some("oak"));
        board["items"][0]["status"] = json!("done");
        assert!(open_on(&board, &r).is_err());
    }
}
