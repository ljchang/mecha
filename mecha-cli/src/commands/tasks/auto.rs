//! A sweep can spend one attempt. Even a spawn failure spends it.
use super::*;
use mecha_core::tool::{Registry, Tool, ToolCtx};
use mecha_core::{asks, capture::auto::AutoStarts, trigger::TriggerStore, work::mecha_home};
use std::{fs::File, io::Write, path::PathBuf, sync::Arc};

pub(super) fn show(shape: Option<String>, state: Option<String>) -> Result<()> {
    let home = mecha_home()?;
    let settings = match (shape, state) {
        (Some(word), Some(value)) => AutoStarts::change(&home, &word, value == "on")?,
        _ => AutoStarts::read(&home)?,
    };
    for word in AutoStarts::kinds() {
        match settings.since(word) {
            Some(at) => println!("{word}  on since {at}"),
            None => println!("{word}  off"),
        }
    }
    Ok(())
}

/// The card's ordinary offer. Reply owed has its own Start, always manual.
fn eligible(settings: &AutoStarts, row: &Value) -> bool {
    row["reply_owed"].is_null()
        && offer_for(row).is_some()
        && row["shape"]
            .as_str()
            .and_then(|s| settings.since(s))
            .is_some()
}

fn holds(board: &Value) -> Result<std::collections::HashSet<String>> {
    let asks = asks::Listing::read(asks::outbox_root(), None).ordered(asks::Board::Read(board));
    anyhow::ensure!(
        asks.gaps.is_empty(),
        "Could not check everything waiting on you. No task started."
    );
    let mut held: std::collections::HashSet<_> =
        asks.items.into_iter().filter_map(|a| a.task).collect();
    if let Some(store) = TriageStore::open_existing_default() {
        for r in store.list()?.iter().filter(|r| r.needs_reply_check()) {
            if let Some(id) = r.reply_task_id() {
                held.insert(id.to_owned());
            }
        }
    }
    Ok(held)
}

fn attempt(task: &str) -> Result<PathBuf> {
    Ok(mecha_home()?
        .join("task-attempts")
        .join(mecha_core::document::sha256_hex(task.as_bytes())))
}

pub(super) async fn start_one(
    global: &GlobalOpts,
    spawn: impl FnOnce(&str, &str) -> Result<()>,
) -> Result<()> {
    let settings = AutoStarts::read(&mecha_home()?)?;
    if !settings.any_enabled() || TriggerStore::paused_default().is_some() {
        return Ok(());
    }
    let board = call(global, "kg_task_list", json!({"include_closed":false})).await?;
    let rows = board["items"]
        .as_array()
        .context("The board did not return a task list.")?;

    let mut candidates: Vec<_> = rows.iter().filter(|r| eligible(&settings, r)).collect();
    if candidates.is_empty() {
        return Ok(());
    }
    candidates.sort_by_key(|r| created(r).unwrap_or(chrono::DateTime::<chrono::Utc>::MAX_UTC));
    let held = holds(&board)?;
    let seats = permits()?;
    let pool = seats.read_live()?;
    if pool.live.len() + pool.unreadable >= seats.capacity() {
        return Ok(());
    }
    let briefs = mecha_core::work_brief::Store::in_home(&mecha_home()?);
    let mail = TriageStore::open_existing_default();
    for row in candidates {
        let Some(id) = row["id"].as_str() else {
            continue;
        };
        if !is_bare_path_component(id)
            || id.starts_with('-')
            || held.contains(id)
            || mail
                .as_ref()
                .map(|s| s.for_task(row))
                .transpose()?
                .flatten()
                .is_some()
            || briefs.for_task(id)?.is_some()
        {
            continue;
        }
        let path = attempt(id)?;
        let dir = path.parent().context("Invalid attempts directory")?;
        mecha_core::create_private_dir(dir)?;
        if TriggerStore::paused_default().is_some() {
            return Ok(());
        }
        let mut file = match File::create_new(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        };
        let token = uuid::Uuid::new_v4().to_string();
        file.write_all(token.as_bytes())?;
        file.sync_all()?;
        File::open(dir)?.sync_all()?;
        if let Err(e) = spawn(id, &token) {
            file.set_len(0)?;
            return Err(e);
        }
        return Ok(());
    }
    Ok(())
}

// Keep the file forever, consume its token once, even on a later refusal.
pub(super) fn claim(id: &str, token: &str) -> Result<bool> {
    let mut file = match File::options().read(true).write(true).open(attempt(id)?) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    file.lock()?;
    if token.is_empty() || std::io::read_to_string(&mut file)? != token {
        return Ok(false);
    }
    file.set_len(0)?;
    file.sync_all()?;
    let settings = match AutoStarts::read(&mecha_home()?) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("mecha: {e:#}");
            return Ok(false);
        }
    };
    Ok(settings.any_enabled() && TriggerStore::paused_default().is_none())
}

pub(super) fn allowed(board: &Value, row: &Value, id: &str) -> Result<bool> {
    Ok(!holds(board)?.contains(id)
        && eligible(&AutoStarts::read(&mecha_home()?)?, row)
        && TriggerStore::paused_default().is_none())
}

// Setup can take seconds. Check the actual seed against a fresh listing
// immediately before the move, under the same lock as local owner moves.
pub(super) async fn begin(
    registry: &Registry,
    update: &Arc<dyn Tool>,
    ctx: &ToolCtx,
    seed: &Value,
    session: &str,
) -> Result<Option<Value>> {
    let id = seed["id"].as_str().context("Missing task id")?;
    let mail = TriageStore::open(TriageStore::default_root()?)?;
    let _lock = mail.lock()?;
    let board = call_in(
        registry,
        ctx,
        "kg_task_list",
        json!({"include_closed":true}),
    )
    .await?;
    if !board["items"]
        .as_array()
        .is_some_and(|rows| rows.contains(seed))
        || mail.for_task(seed)?.is_some()
        || !allowed(&board, seed, id)?
    {
        return Ok(None);
    }
    let out = write_move(
        update,
        ctx,
        json!({"task":id,"status":"waiting","waiting_on":AGENT,"session":session}),
    )
    .await?;
    let mut echo: Value = serde_json::from_str(&out)?;
    let row = echo["task"].take();
    anyhow::ensure!(
        row["id"] == id
            && row["status"] == "waiting"
            && row["waiting_on"] == AGENT
            && row["session"] == session,
        "Could not confirm the task start."
    );
    Ok(Some(row))
}

// Compare with the graph's own start echo. Even an edit that left the
// status, waiting_on and session alone must win over this move.
pub(super) async fn restore(
    registry: &Registry,
    update: &Arc<dyn Tool>,
    ctx: &ToolCtx,
    expected: &Value,
    was: &str,
) -> Result<()> {
    let id = expected["id"].as_str().context("Missing task id")?;
    let mail = TriageStore::open(TriageStore::default_root()?)?;
    let _lock = mail.lock()?;
    let current = find_task_in(registry, ctx, id).await?;
    if current == *expected && harness_step("waiting", was)? == HarnessStep::Move {
        write_move(
            update,
            ctx,
            json!({"task":id,"status":was,"waiting_on":"","lane":Lane::Yours}),
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testenv::HomeGuard;
    use std::fs;

    fn board() -> (HomeGuard, GlobalOpts) {
        let home = HomeGuard::new("auto-start");
        let graph = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../eval/fixtures/board_server.py");
        let config = format!(
            "[features]\ngraph=true\n[[mcp]]\nname=\"graph\"\ncommand=\"python3\"\n\
             args=[{graph:?}]\n[mcp.env]\nMECHA_FIXTURE_DIR={:?}\n",
            home.dir
        );
        fs::write(home.dir.join("config.toml"), config).unwrap();
        let board = json!({"v":1,"next":4,"tasks":[
            {"id":"task-new","name":"Find the lamp","status":"next","shape":"look-up","lane":"mecha","created_at":"2026-03-01 00:00:00"},
            {"id":"task-old","name":"Find the crate","status":"inbox","shape":"look-up","lane":"mecha","created_at":"2026-02-01 00:00:00"},
            {"id":"task-mail","name":"Send me the inventory","status":"next","captured_from":{"kind":"mail","id":"thread","account":"desk"},"shape":"reach-someone","lane":"shared","created_at":"2026-01-01 00:00:00"}
        ]});
        fs::write(home.dir.join("board.json"), board.to_string()).unwrap();
        (
            home,
            GlobalOpts {
                global_config_only: true,
                ..Default::default()
            },
        )
    }

    #[tokio::test]
    async fn only_the_oldest_offer_once_even_if_spawn_fails() -> Result<()> {
        let (home, global) = board();
        let never = |_: &str, _: &str| -> Result<()> { panic!("unexpected start") };
        start_one(&global, never).await?;
        let path = home.dir.join("task-auto.json");
        fs::write(&path, "{")?;
        assert!(start_one(&global, never)
            .await
            .unwrap_err()
            .to_string()
            .contains("task-auto.json"));
        fs::write(
            &path,
            json!({"look-up":chrono::Utc::now(),"reach-someone":chrono::Utc::now()}).to_string(),
        )?;
        let reply = json!({"id":"task-owed","status":"next","shape":"look-up",
            "lane":"mecha","reply_owed":{"task":"task-owed"}});
        assert!(offer_for(&reply).is_some());
        assert!(!eligible(&AutoStarts::read(&home.dir)?, &reply));
        let triggers = TriggerStore::open(TriggerStore::default_root()?)?;
        triggers.pause()?;
        start_one(&global, never).await?;
        triggers.resume()?;
        let seats = permits()?;
        let full: Vec<_> = (0..seats.capacity())
            .map(|_| seats.take("busy").unwrap().unwrap())
            .collect();
        start_one(&global, never).await?;
        drop(full);
        let err = start_one(&global, |id, _| {
            assert_eq!(id, "task-old");
            assert!(attempt(id)?.exists());
            bail!("spawn failed")
        })
        .await
        .unwrap_err();
        assert_eq!(err.to_string(), "spawn failed");
        assert!(!attempt("task-new")?.exists());
        let mut token = String::new();
        start_one(&global, |id, t| {
            assert_eq!(id, "task-new");
            token = t.into();
            Ok(())
        })
        .await?;
        assert!(claim("task-new", &token)?);
        assert!(!claim("task-new", &token)?);
        start_one(&global, never).await?;
        assert!(!attempt("task-mail")?.exists());
        Ok(())
    }

    #[tokio::test]
    async fn an_ask_holds_its_task_and_a_later_edit_beats_the_put_back() -> Result<()> {
        let (home, global) = board();
        fs::write(
            home.dir.join("task-auto.json"),
            json!({"look-up":chrono::Utc::now()}).to_string(),
        )?;
        mecha_core::questions::QuestionStore::open(home.dir.join("questions"))?.park(
            "Which crate?",
            vec![],
            "chat",
            Some("task-old".into()),
            None,
            Default::default(),
            None,
        )?;
        let mut started = false;
        start_one(&global, |id, _| {
            assert_eq!(id, "task-new");
            started = true;
            Ok(())
        })
        .await?;
        assert!(started);
        let tools = setup::prepare_tools(&global, false).await?;
        let registry = &tools.registry;
        let ctx = tool_ctx(&tools);
        let update = find_tool(registry, "kg_task_update").unwrap();
        let seed = find_task_with(&tools, "task-new").await?;
        let snapshot = begin(registry, update, &ctx, &seed, "chat").await?.unwrap();
        call_in(
            registry,
            &ctx,
            "kg_task_update",
            json!({"task":"task-new","actor":"owner","lane":"shared","context":"@shop"}),
        )
        .await?;
        restore(registry, update, &ctx, &snapshot, "next").await?;
        let row = find_task_with(&tools, "task-new").await?;
        assert_eq!(row["lane"], "shared");
        assert_eq!(row["context"], "@shop");
        assert_eq!(row["status"], "waiting");
        Ok(())
    }
}
