//! `mecha embedder` — the embedding models mecha can serve on `:8081`, and
//! switching between them (`mecha_core::embedder`). The owner's verb only:
//! a switch re-embeds every store, so no model and no tool makes one.

use anyhow::{bail, Context, Result};
use mecha_core::embedder::{self, Entry};
use std::path::PathBuf;

#[derive(clap::Args, Debug)]
pub struct Args {
    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    /// The catalog: each model, what it costs, and which one this machine
    /// serves (default).
    List,
    /// Serve another model: fetch its pinned files, record it for the
    /// launcher, stop the running server so the next request starts the new
    /// one, point the graph at it, and re-embed the graph. Every other store
    /// re-embeds as it is next used.
    Use {
        /// The model's id, as `mecha embedder list` shows it.
        id: String,
        /// Load the model's picture half even with image learning off. With
        /// image learning on it is loaded without this.
        #[arg(long)]
        pictures: bool,
        /// Leave the graph's re-embed to its next scheduled `embed`.
        #[arg(long)]
        no_reembed: bool,
    },
}

pub async fn execute(args: Args) -> Result<()> {
    let home = mecha_core::sidecar::Machinery::real()?.mecha_home;
    match args.cmd.unwrap_or(Cmd::List) {
        Cmd::List => list(&home),
        Cmd::Use {
            id,
            pictures,
            no_reembed,
        } => use_(&home, &id, pictures, no_reembed).await,
    }
}

fn list(home: &std::path::Path) -> Result<()> {
    // A record this mecha cannot read (an entry since retired) is said, not
    // fatal: `list` is how the owner finds what to `use` instead (review of
    // #987).
    // The record's picture half too: what the server loads now, which each
    // row's "with pictures" figure does not say (review of #1004 — a text-only
    // record under image learning showed nowhere for a day).
    let (served, choice) = match embedder::chosen(home) {
        Ok(e) => (Some(e), embedder::read_choice(home)?),
        Err(err) => {
            println!("{err:#}\n");
            (None, None)
        }
    };
    let recorded = served.is_none() || choice.is_some();
    for e in embedder::ENTRIES {
        let mark = if served.is_some_and(|s| s.id == e.id) {
            "*"
        } else {
            " "
        };
        let pictures = e
            .gpu_mib_pictures
            .map(|m| format!(", {:.1} GiB with pictures", m as f64 / 1024.0))
            .unwrap_or_default();
        let ready = if e.thresholds.is_some() {
            ""
        } else {
            " (cut-offs not measured yet: cannot be chosen)"
        };
        println!(
            "{mark} {:<17} {} — {:.1} GiB{pictures}, {} dims, {}{ready}",
            e.id,
            e.summary,
            e.gpu_mib as f64 / 1024.0,
            e.dims,
            e.licence
        );
    }
    if let (Some(served), Some(choice)) = (served, &choice) {
        // The switch too, where the config reads: with image learning on
        // and no picture half, "image learning switches it on" would send
        // the owner to a switch already thrown (review of #1007). A config
        // that does not load is another command's to say, and is not "off":
        // the line then says what the record says and advises nothing.
        let wanted = mecha_core::config::Config::load_global()
            .map(|cfg| embedder::pictures_wanted(&cfg))
            .ok();
        println!("\n{}", picture_line(served, choice.pictures, wanted));
    }
    if let (false, Some(served)) = (recorded, served) {
        println!(
            "\nNo record: the launcher serves {}, as before the catalog. `mecha embedder use <id>` chooses.",
            served.id
        );
    }
    Ok(())
}

async fn use_(home: &std::path::Path, id: &str, pictures: bool, no_reembed: bool) -> Result<()> {
    let Some(e): Option<&Entry> = embedder::entry(id) else {
        bail!(
            "no embedder `{id}` — the catalog has {}",
            embedder::ENTRIES
                .iter()
                .map(|e| e.id)
                .collect::<Vec<_>>()
                .join(", ")
        );
    };
    if pictures && e.projector.is_none() {
        bail!("{} has no picture half", e.id);
    }
    // The picture half follows image learning (`embedder::pictures_wanted`):
    // a switch of models with the feature on must not drop it by leaving a
    // flag out.
    let wanted = embedder::pictures_wanted(&mecha_core::config::Config::load_global()?);
    let followed = !pictures && wanted && e.projector.is_some();
    if followed {
        eprintln!("image learning is on, so the picture half is loaded too");
    }
    // Said here as `features enable` says it: the switch stays on over a
    // server that will refuse a picture (review of #1004).
    if wanted && e.projector.is_none() {
        eprintln!(
            "image learning is on, and {} has no picture half: the embeddings server will be \
             text only",
            e.id
        );
    }
    let pictures = pictures || followed;
    let hub = mecha_core::fetch::hub_dir()?;
    let config = mecha_core::config::Config::global_path()
        .context("no home directory to find mecha's config in")?;
    let graph_config = std::env::var_os("MECHA_GRAPH_CONFIG")
        .map(PathBuf::from)
        .or_else(|| dirs_home().map(|h| h.join(".mecha-graph").join("config.toml")))
        .context("no home directory to find the graph's config in")?;
    // The width before, to know whether stores must re-embed. A record this
    // mecha cannot read must not block the command that replaces it: its
    // width is unknown, so everything re-embeds (review of #987).
    let before = embedder::chosen(home).ok();
    let mut say = |s: &str| eprintln!("{s}");
    let done = embedder::switch(home, &hub, e, pictures, &config, &graph_config, &mut say).await?;
    if done.mcp_env {
        eprintln!(
            "pointed the graph's [[mcp]] entry in {} at {}",
            config.display(),
            e.alias
        );
    }
    if done.graph_config {
        eprintln!(
            "pointed {} at {} (the old file is kept beside it)",
            graph_config.display(),
            e.alias
        );
    }
    if before.is_some_and(|b| b.dims == e.dims) {
        println!("{} is served; nothing was embedded at another width.", e.id);
        return Ok(());
    }
    if no_reembed {
        println!(
            "{} is recorded. The graph re-embeds at its next `mecha-graph embed`; until then its searches refuse.",
            e.id
        );
        return Ok(());
    }
    eprintln!("re-embedding the graph (`mecha-graph embed`)…");
    match std::process::Command::new("mecha-graph")
        .arg("embed")
        .status()
    {
        Ok(s) if s.success() => println!(
            "{} is served and the graph is re-embedded. Document, persona and recall indexes \
             re-embed as they are next used.",
            e.id
        ),
        Ok(s) => bail!("`mecha-graph embed` exited {s}; run it again to finish the re-embed"),
        Err(err) => println!(
            "{} is recorded, but `mecha-graph` could not be run ({err}); run `mecha-graph embed` \
             to re-embed the graph.",
            e.id
        ),
    }
    Ok(())
}

/// What `list` says of the served model's picture half: `pictures` from the
/// record, `wanted` from the image learning switch (`None` where the config
/// did not load, and the switch is unknown).
fn picture_line(served: &Entry, pictures: bool, wanted: Option<bool>) -> String {
    let id = served.id;
    match (served.projector.is_some(), pictures, wanted) {
        (false, _, Some(true)) => format!(
            "{id} has no picture half: the server is text only, though image learning is on."
        ),
        (false, _, _) => format!("{id} has no picture half: the server is text only."),
        (true, true, _) => {
            format!("{id}'s picture half is loaded with it (the record names its projector).")
        }
        (true, false, Some(true)) => format!(
            "{id}'s picture half is not loaded, though image learning is on: `mecha embedder \
             use {id}` records it."
        ),
        (true, false, Some(false)) => format!(
            "{id}'s picture half is not loaded: switching image learning on loads it, or \
             `mecha embedder use {id} --pictures`."
        ),
        (true, false, None) => format!("{id}'s picture half is not loaded."),
    }
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The last line of `list` never sends the owner to a switch already
    /// thrown, and never offers a picture half a model does not have.
    #[test]
    fn the_picture_line_reads_the_record_and_the_switch() {
        let gemma = &embedder::EMBEDDINGGEMMA_2;
        let (on, off) = (Some(true), Some(false));
        assert!(picture_line(gemma, true, on).contains("is loaded"));
        assert!(picture_line(gemma, true, off).contains("is loaded"));
        let said = picture_line(gemma, false, off);
        assert!(said.contains("switching image learning on") && said.contains("--pictures"));
        let said = picture_line(gemma, false, on);
        assert!(said.contains("though image learning is on"), "{said}");
        assert!(
            said.contains("`mecha embedder use embeddinggemma-2`"),
            "{said}"
        );
        assert!(
            !said.contains("--pictures") && !said.contains("switching"),
            "{said}"
        );
        // A config that did not load is not "off": no advice about a switch
        // that may already be thrown.
        let said = picture_line(gemma, false, None);
        assert!(said.ends_with("is not loaded."), "{said}");
        let harrier = &embedder::HARRIER;
        assert!(picture_line(harrier, false, off).ends_with("text only."));
        assert!(picture_line(harrier, false, None).ends_with("text only."));
        assert!(picture_line(harrier, false, on).contains("though image learning is on"));
    }
}
