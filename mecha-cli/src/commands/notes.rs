//! Switching the writer off leaves the owner's
//! readout and the forget walk available.
use crate::GlobalOpts;
use anyhow::Result;
use mecha_core::config::Config;
use mecha_core::feature::{self, Feature};

#[derive(clap::Subcommand, Debug)]
pub enum Args {
    /// Read idle sessions with the local model. Does nothing while switched off.
    Write {
        /// Count eligible sessions without asking the model or keeping anything.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// List topics, or print all current entries as JSON.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Print one topic by id with its sources.
    Show { topic: String },
    /// Show counts across the sessions read.
    Stats,
}

// Check before taking a router hold or following a loaded model. A nightly
// command that is switched off must not even probe the server.
fn enabled() -> Result<bool> {
    // Memory off switches this off too, and the nightly says nothing.
    Ok(feature::switched_on(
        &Config::load_global()?,
        Feature::WorkNotes,
    ))
}

pub fn preflight() -> Result<bool> {
    if !enabled()? {
        return Ok(false);
    }
    if let Some(why) = feature::unbuilt(Feature::WorkNotes) {
        anyhow::bail!("{why}");
    }
    super::features::require(Feature::WorkNotes)?;
    Ok(true)
}

pub async fn execute(global: &GlobalOpts, args: Args) -> Result<()> {
    #[cfg(not(feature = "memory-prototype"))]
    {
        let _ = (global, args);
        anyhow::bail!("work notes need a build with the cargo feature `memory-prototype`")
    }
    #[cfg(feature = "memory-prototype")]
    run(global, args).await
}

#[cfg(feature = "memory-prototype")]
async fn run(global: &GlobalOpts, args: Args) -> Result<()> {
    use mecha_core::{memory_home, memory_session::SessionMemory, work_notes};
    let home = mecha_core::work::mecha_home()?;
    anyhow::ensure!(
        memory_home::store(&home) != memory_home::Store::Absent,
        "no memory store yet, run `{}` first",
        memory_home::INIT_COMMAND
    );
    let memory = SessionMemory::open_for_recovery(&memory_home::request(&home)?)?;
    match args {
        Args::Write {
            dry_run,
            limit,
            json,
        } => {
            let provider;
            let model;
            let binding = if dry_run {
                None
            } else {
                let cfg = Config::load_global()?;
                let (_, entry) = cfg.provider(global.provider.as_deref())?;
                anyhow::ensure!(
                    work_notes::local(entry),
                    "work notes require a local provider on this machine"
                );
                provider = mecha_core::provider::build(entry)?;
                model = global
                    .model
                    .clone()
                    .or_else(|| entry.model.clone())
                    .unwrap_or_else(|| provider.default_model().into());
                Some((provider.as_ref(), model.as_str()))
            };
            let report = work_notes::write(&memory, binding, limit, || {
                super::distill::take_seat("work notes")
            })
            .await?;
            if json {
                println!("{}", serde_json::to_string(&report)?);
            } else if dry_run {
                println!("dry run, {} eligible sessions", report.selected);
            } else {
                println!(
                    "{} sessions selected, {} entries kept, {} failed reads",
                    report.selected, report.entries, report.failed
                );
            }
            if report.unreadable > 0 {
                eprintln!("{} unreadable transcripts", report.unreadable);
            }
        }
        Args::Stats => {
            let stats = memory.notes_kept()?.stats();
            let share = if stats.sessions_read == 0 {
                "—".into()
            } else {
                format!(
                    "{:.1}%",
                    100. * stats.quarantined as f64 / stats.sessions_read as f64
                )
            };
            println!(
                "{} sessions read, {} quarantined ({share}), {} with nothing",
                stats.sessions_read, stats.quarantined, stats.nothing
            );
            for (name, counts) in [
                ("operations", stats.operations),
                ("entries", stats.kinds),
                ("dropped", stats.dropped),
            ] {
                println!("{name} {}", serde_json::to_string(&counts)?);
            }
        }
        Args::List { json } => {
            let notes = memory.notes_kept()?.current();
            if json {
                println!("{}", clean(&serde_json::to_string(&notes)?));
            } else {
                for note in notes {
                    println!("{}", heading(&note));
                }
            }
        }
        Args::Show { topic } => {
            let notes = memory.notes_kept()?.current();
            let note = notes
                .iter()
                .find(|n| n.topic.id == topic)
                .ok_or_else(|| anyhow::anyhow!("no such topic, see `mecha notes list`"))?;
            println!("{}", heading(note));
            for entry in &note.entries {
                println!("{}", line(entry));
            }
        }
    }
    Ok(())
}

#[cfg(feature = "memory-prototype")]
fn clean(text: &str) -> String {
    crate::logs::strip_ansi_and_controls(text).replace('\t', " ")
}

#[cfg(feature = "memory-prototype")]
fn heading(note: &mecha_core::work_notes::Note) -> String {
    let topic = &note.topic;
    let outside = note
        .entries
        .iter()
        .filter(|e| e.origin == mecha_core::work_notes::Origin::Quarantined)
        .count();
    let name = match &note.outside_name {
        Some(name) if outside == note.entries.len() => format!("[QUARANTINED] {name}"),
        _ => topic.name.clone(),
    };
    clean(&format!(
        "{}  {name}  {}  ({} entries, {outside} quarantined)",
        topic.id,
        topic.summary,
        note.entries.len()
    ))
}

#[cfg(feature = "memory-prototype")]
fn line(entry: &mecha_core::work_notes::Entry) -> String {
    let source = &entry.source;
    let label = match entry.origin {
        mecha_core::work_notes::Origin::Clean => "clean",
        mecha_core::work_notes::Origin::Quarantined => "QUARANTINED",
    };
    clean(&format!(
        "[{label}] {:?} {}  {}  ({} message {}{}{})",
        entry.kind,
        entry.id,
        entry.text,
        entry.session,
        source.message,
        source
            .call
            .as_ref()
            .map_or(String::new(), |c| format!(" call {c}")),
        source
            .quote
            .as_ref()
            .map_or(String::new(), |q| format!(" “{q}”"))
    ))
}

#[cfg(all(test, feature = "memory-prototype"))]
#[test]
fn work_notes_quarantine_is_visible_and_cannot_be_erased() {
    use mecha_core::session::Record;
    use mecha_core::work_notes::{Kept, Writer};
    let record = Record::Message(mecha_core::message::Message::user("fixture"));
    let text = serde_json::to_string(&record).unwrap();
    let p=Writer::new("fixture",&text,&Kept::default()).unwrap().finish(
        r#"{"operations":[{"op":"add","kind":"open","name":"test","text":"\u001b[2Jline\r\n\t\u202eend","source":{"message":0}}]}"#,
        chrono::Utc::now());
    let rendered = line(&p.records[0].entry);
    assert!(rendered.starts_with("[QUARANTINED]"));
    assert!(!rendered.chars().any(char::is_control));
    assert!(!rendered.contains('\u{202e}'));
}

#[tokio::test]
async fn work_notes_leave_the_prompt_and_tool_list_alone() -> Result<()> {
    let home = crate::testenv::HomeGuard::new("work-notes");
    let workspace = home.dir.join("work");
    std::fs::create_dir(&workspace)?;
    let opts = GlobalOpts {
        global_config_only: true,
        workspace: Some(workspace),
        ..Default::default()
    };
    let mut surfaces = vec![];
    for on in [false, true] {
        std::fs::write(
            home.dir.join("config.toml"),
            format!(
                r#"
default_provider = "fixture"
[providers.fixture]
kind = "openai-compatible"
base_url = "http://127.0.0.1:9/v1"
model = "fixture"
[sandbox]
kind = "none"
[features]
memory = true
work_notes = {on}
"#
            ),
        )?;
        assert_eq!(enabled()?, on);
        if !on {
            assert!(!preflight()?);
        } else if !mecha_core::memory_home::BUILT {
            assert!(preflight()
                .unwrap_err()
                .to_string()
                .contains("memory-prototype"));
        }
        let agent = crate::setup::prepare(&opts, false).await?.agent;
        let tools = agent.registry().specs();
        assert!(!tools.is_empty() && tools.iter().all(|t| t.name != "note"));
        surfaces.push((
            agent.system().map(str::to_owned),
            serde_json::to_value(tools)?,
        ));
    }
    assert_eq!(surfaces[0], surfaces[1]);
    std::fs::write(
        home.dir.join("config.toml"),
        "[features]\nwork_notes = true\nmemory = false\n",
    )?;
    assert!(!preflight()?, "off with the memory it needs, not an error");
    Ok(())
}
