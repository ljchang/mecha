//! The embedder catalog: the text-and-picture embedding models mecha can serve
//! on `:8081`, each a whole serving decision — its pinned files, the flags its
//! server needs, the wording its queries and passages are given, and the
//! cosine cut-offs measured on its scale. Chosen 2026-12-11 from the bake-off
//! the user docs report (*Models and context → Embedding models*).
//!
//! **One served at a time, chosen by a record, never by an upgrade.** The
//! launcher reads [`record_path`] when it starts. With no record it serves
//! harrier exactly as before the catalog existed, so installing a new mecha
//! never changes what an existing machine embeds with: a switch re-embeds
//! every store, and only `mecha embedder use` makes one. A new install writes
//! the record for [`DEFAULT`].
//!
//! **The picture half follows image learning** (the owner's ruling of
//! 2026-12-11): the record names a model's projector while image learning is
//! switched on, and not otherwise, because a loaded projector costs about
//! 1 GiB that a machine drawing no pictures should not pay. The launcher is a
//! shell script and cannot read the switch, so whoever writes the switch
//! rewrites the record ([`follow_image_learning`]) and `mecha embedder use`
//! asks the same question ([`pictures_wanted`]). The switch was first written
//! with nothing following it: image learning went on the evening the catalog
//! shipped and the server stayed text only until the owner asked why.
//!
//! **Everything that differs between models lives on the entry**, because
//! each of these was a silent failure when it was a constant somewhere else:
//! `--pooling last` (required for the decoder families, wrong for Gemma's
//! mean-pooled encoder), the physical batch (Gemma is bidirectional, so a
//! passage must fit one batch whole, and llama-server refuses one that does
//! not), the prompt wording (a wrong one retrieves worse and reports
//! nothing), and the cut-offs (a cosine threshold describes one model's
//! spread of scores).
//!
//! **The three models return different vector lengths** (1,024, 768 and
//! 2,560; `the_widths_tell_the_models_apart`), which is what lets a store
//! that kept only a vector find the cut-offs that belong to it
//! ([`thresholds_for_width`]) and notice a switch at all.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

use crate::recommend::HubFile;

/// How a model wants its inputs worded. Part of what a vector means: a
/// passage embedded one way and a query another are not comparable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prompt {
    /// Qwen3-Embedding and harrier: passages bare, the query side
    /// `Instruct: {instruction}\nQuery: {text}`.
    Instruct,
    /// EmbeddingGemma, from its model card: passages `title: none | text: …`,
    /// searches `task: search result | query: …`.
    Gemma,
    /// WeMM on stock llama-server, from its export template: a user turn,
    /// the instruction at its head on the query side only, `<embedding>` last.
    WemmChat,
}

impl Prompt {
    /// A passage to be found.
    pub fn passage(self, text: &str) -> String {
        match self {
            Prompt::Instruct => text.to_string(),
            Prompt::Gemma => format!("title: none | text: {text}"),
            Prompt::WemmChat => format!("<|im_start|>user\n{text}<|im_end|><embedding>"),
        }
    }

    /// A search, or a message looking for memories: `instruction` says which.
    /// Gemma's card has no free-text instruction; both are a search there.
    pub fn query(self, instruction: &str, text: &str) -> String {
        match self {
            Prompt::Instruct => format!("Instruct: {instruction}\nQuery: {text}"),
            Prompt::Gemma => format!("task: search result | query: {text}"),
            Prompt::WemmChat => {
                format!("<|im_start|>user\n{instruction}.\n{text}<|im_end|><embedding>")
            }
        }
    }

    /// The query side as a template with `{instruction}` and `{text}` once
    /// each, for the checked path (`embed::EncodingProfileSpec`). Gemma's
    /// "instruction" is its card's task name ([`Prompt::checked_instruction`]).
    pub fn query_template(self) -> &'static str {
        match self {
            Prompt::Instruct => "Instruct: {instruction}\nQuery: {text}",
            Prompt::Gemma => "task: {instruction} | query: {text}",
            Prompt::WemmChat => "<|im_start|>user\n{instruction}.\n{text}<|im_end|><embedding>",
        }
    }

    /// The instruction the checked path fills `{instruction}` with.
    pub fn checked_instruction(self, instruction: &str) -> String {
        match self {
            Prompt::Gemma => "search result".to_string(),
            Prompt::Instruct | Prompt::WemmChat => instruction.to_string(),
        }
    }

    /// The passage side as a template with `{text}` once.
    pub fn passage_template(self) -> &'static str {
        match self {
            Prompt::Instruct => "{text}",
            Prompt::Gemma => "title: none | text: {text}",
            Prompt::WemmChat => "<|im_start|>user\n{text}<|im_end|><embedding>",
        }
    }
}

/// The cosine cut-offs measured on one model's scale, and how.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    /// Recall of earlier sessions (`tool::spans`): the least likeness a
    /// passage needs to be handed over.
    pub recall_floor: f32,
    /// The same, for a passage the harness hands a chat unasked, which must
    /// also share uncommon words with it (`crate::relevance`).
    pub handover_floor: f32,
    /// A persona's memory (`persona::memory`): the least cosine a
    /// meaning-only hit needs to be recalled.
    pub persona_min: f32,
    /// Where the numbers came from.
    pub measured: &'static str,
}

/// One model mecha can serve on `:8081`.
#[derive(Debug, Clone, Copy)]
pub struct Entry {
    /// What `mecha embedder use` takes, and the record names.
    pub id: &'static str,
    /// What the server is started as (`--alias`), what a client asks it for
    /// and what the graph is told (`MECHA_GRAPH_EMBED_MODEL`).
    pub alias: &'static str,
    /// The width of its vectors, measured.
    pub dims: usize,
    pub repo: &'static str,
    pub revision: &'static str,
    /// The text model.
    pub weights: HubFile,
    /// The picture half, loaded only while image learning is on
    /// ([`pictures_wanted`]) or the owner asked for it by hand. `None`: text
    /// only.
    pub projector: Option<HubFile>,
    /// Flags after `-m`, `--mmproj`, the port and the alias: pooling,
    /// context and batch.
    pub flags: &'static str,
    /// Characters the graph sends per passage (`MECHA_GRAPH_EMBED_MAX_CHARS`);
    /// `None` keeps the graph's own default. Gemma's batch must hold a
    /// passage whole, so it is held to what the batch was measured with.
    pub graph_max_chars: Option<usize>,
    pub prompt: Prompt,
    /// `None` until measured: such an entry cannot be chosen.
    pub thresholds: Option<Thresholds>,
    /// GPU memory loaded, text only and with the projector, MiB, measured on
    /// the GB10 with `flags` (2026-12-11 sweep, 2026-12-10 bake-off).
    pub gpu_mib: u32,
    pub gpu_mib_pictures: Option<u32>,
    pub licence: &'static str,
    /// One line for `mecha embedder list`.
    pub summary: &'static str,
}

pub const HARRIER: Entry = Entry {
    id: "harrier",
    alias: "harrier-oss-v1-0.6b",
    dims: 1024,
    repo: "mradermacher/harrier-oss-v1-0.6b-GGUF",
    revision: "d79decec1ab9442e969e79804515b9c31683d30e",
    weights: HubFile {
        path: "harrier-oss-v1-0.6b.f16.gguf",
        sha256: "f3af313d8f58b59f282bdf7299a6ad738efdcb0644e7a98ee6deb106336e717a",
        bytes: 1_198_183_680,
    },
    projector: None,
    // `--pooling last` is required: a decoder-only embedder, and the
    // default pooling returns plausible vectors that retrieve worse.
    flags: "--pooling last -c 32768",
    graph_max_chars: None,
    prompt: Prompt::Instruct,
    thresholds: Some(Thresholds {
        recall_floor: 0.55,
        // Not measured apart from the recall floor.
        handover_floor: 0.55,
        persona_min: 0.5,
        measured: "recall: development texts, 2026-11; persona: set by hand, not measured",
    }),
    gpu_mib: 5_243,
    gpu_mib_pictures: None,
    licence: "MIT",
    summary: "text only; mecha's embedder from August to December 2026",
};

pub const EMBEDDINGGEMMA_2: Entry = Entry {
    id: "embeddinggemma-2",
    alias: "embeddinggemma-2",
    dims: 768,
    repo: "ggml-org/embeddinggemma-2-GGUF",
    revision: "6ea3e3a309d12a4779cfda98b8c19800d2d5da71",
    weights: HubFile {
        path: "embeddinggemma-2-BF16.gguf",
        sha256: "68bae29d62fb8c7d23e98d21fd4662753ddd636e6b62b8a70dfe059a9844f216",
        bytes: 557_950_176,
    },
    projector: Some(HubFile {
        path: "mmproj-embeddinggemma-2-BF16.gguf",
        sha256: "cc8d7eb30a9984c5128d6b1ccdec7510bfce213dc92a840be0d20e2a62b26bcd",
        bytes: 982_074_816,
    }),
    // Its own (mean) pooling, never `last`. Bidirectional, so llama-server
    // refuses a passage longer than the physical batch: 512 (the default)
    // refused a 1,354-token one and 2,048 a real graph episode; 8,192 holds
    // the 8,000 characters mecha sends at no cost in speed (2026-12-11 sweep:
    // 108 episodes/s at 4,096, 8,192 and 16,384).
    flags: "-c 8192 -ub 8192 -b 8192",
    graph_max_chars: Some(8_000),
    prompt: Prompt::Gemma,
    thresholds: Some(Thresholds {
        recall_floor: 0.72,
        // 75 of the owner's turns labelled blind, 2026-12-24, then read
        // over the turns left out of them.
        handover_floor: 0.75,
        persona_min: 0.645,
        measured: "rate-matched to harrier's cut-offs on the owner's own stores, 2026-12-11: \
                   recall 300 turns x 2,057 passages, persona memory 601 turns x 437 records",
    }),
    gpu_mib: 1_652,
    gpu_mib_pictures: Some(2_723),
    licence: "Apache-2.0",
    summary: "the default: text and pictures, fastest and smallest",
};

pub const WEMM_OMNI_5B: Entry = Entry {
    id: "wemm-omni-5b",
    alias: "wemm-embedding-omni-5b",
    dims: 2560,
    repo: "tencent/WeMM-Embedding-Omni-5B-GGUF",
    revision: "927a5e4b8c20fe9ffc4892abbe5228cbdf3d6605",
    weights: HubFile {
        path: "language-Q8_0.gguf",
        sha256: "31bc6b49db84246fc36d4bb21265de2fe640fb9e19729c165c764b1bb1dd526c",
        bytes: 6_299_782_464,
    },
    projector: Some(HubFile {
        path: "mmproj.gguf",
        sha256: "7e51075546c12bd72eaec18159a28f404bde2ba978021ac8a0b0038122128f0a",
        bytes: 672_422_944,
    }),
    // A decoder: `last` pooling, as harrier. The repository's
    // `frontend.safetensors` is Tencent's own runtime's; llama-server does
    // not need it.
    flags: "--pooling last -c 16384 -ub 4096 -b 4096",
    graph_max_chars: None,
    prompt: Prompt::WemmChat,
    thresholds: Some(Thresholds {
        recall_floor: 0.642,
        // Not measured apart from the recall floor.
        handover_floor: 0.642,
        persona_min: 0.592,
        measured: "rate-matched to harrier's cut-offs on the owner's own stores, 2026-12-11: \
                   recall 300 turns x 2,057 passages, persona memory 601 turns x 437 records",
    }),
    // Measured with the projector loaded (2026-12-10); text only, unmeasured.
    gpu_mib: 8_487,
    gpu_mib_pictures: Some(8_487),
    licence: "Apache-2.0",
    summary: "the best text retrieval, seven times slower than the default",
};

/// Every entry, in the order `mecha embedder list` shows them.
pub const ENTRIES: &[Entry] = &[EMBEDDINGGEMMA_2, WEMM_OMNI_5B, HARRIER];

/// What a new install serves.
pub const DEFAULT: Entry = EMBEDDINGGEMMA_2;

/// What a machine with no record serves: the launcher's own default, so an
/// upgrade never switches an embedder under stored vectors.
pub const UNRECORDED: Entry = HARRIER;

pub fn entry(id: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.id == id)
}

/// The entry a server answers as, by its alias.
pub fn by_alias(alias: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.alias == alias)
}

/// The cut-offs of the model a server named: a catalog entry's own, and
/// harrier's for a model outside the catalog (or one not yet measured),
/// which is what every store used before the catalog (review of #987: a
/// stranger at an entry's width must not get that entry's numbers).
pub fn thresholds_of(entry: Option<&Entry>) -> Thresholds {
    entry
        .and_then(|e| e.thresholds)
        .or(UNRECORDED.thresholds)
        .expect("harrier's thresholds are set")
}

/// A query's vector, with the cut-offs of the model that made it.
#[derive(Debug, Clone, Copy)]
pub struct QueryVector<'a> {
    pub vec: &'a [f32],
    pub thresholds: Thresholds,
}

impl<'a> QueryVector<'a> {
    /// The cut-offs by width alone, for a vector whose maker was not asked
    /// (see [`thresholds_for_width`]).
    pub fn by_width(vec: &'a [f32]) -> Self {
        Self {
            vec,
            thresholds: thresholds_for_width(vec.len()),
        }
    }
}

/// The cut-offs that belong to vectors of this width, for when the server
/// was not asked what it serves: [`crate::embed::Embedder::thresholds`]
/// answers by the name it gave. A width no entry has is a server mecha did
/// not choose: it gets harrier's, which is what every store used before the
/// catalog, rather than none.
pub fn thresholds_for_width(dims: usize) -> Thresholds {
    ENTRIES
        .iter()
        .find(|e| e.dims == dims)
        .and_then(|e| e.thresholds)
        .or(UNRECORDED.thresholds)
        .expect("harrier's thresholds are set")
}

/// The record the launcher reads, in the mecha home.
pub fn record_path(mecha_home: &Path) -> PathBuf {
    mecha_home.join("embedder.choice")
}

/// What a record says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub pictures: bool,
}

/// The record's text: `KEY=VALUE` lines the launcher reads by an allowlist,
/// never by sourcing it.
pub fn render_record(e: &Entry, pictures: bool) -> String {
    let projector = match (pictures, e.projector) {
        (true, Some(p)) => p.path,
        _ => "",
    };
    format!(
        "# Written by `mecha embedder use`; the embeddings launcher reads it at start.\n\
         EMBED_ID={}\n\
         EMBED_REPO={}\n\
         EMBED_REVISION={}\n\
         EMBED_FILE={}\n\
         EMBED_MMPROJ={}\n\
         EMBED_ALIAS={}\n\
         EMBED_FLAGS={}\n",
        e.id, e.repo, e.revision, e.weights.path, projector, e.alias, e.flags
    )
}

/// The record in `mecha_home`, if there is one. A record naming no entry is
/// an error, not "none": the launcher would refuse it too.
pub fn read_choice(mecha_home: &Path) -> Result<Option<Choice>> {
    let path = record_path(mecha_home);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let field = |k: &str| {
        text.lines()
            // The last line wins, as the launcher's `while read` reads it,
            // so `embedder list` names what :8081 serves.
            .rev()
            .find_map(|l| l.strip_prefix(k).and_then(|v| v.strip_prefix('=')))
            .map(str::to_string)
    };
    let id = field("EMBED_ID").context("the embedder record names no EMBED_ID")?;
    if entry(&id).is_none() {
        bail!(
            "the embedder record {} names `{id}`, which is not in mecha's catalog — \
             `mecha embedder use <id>` replaces it",
            path.display()
        );
    }
    Ok(Some(Choice {
        id,
        pictures: field("EMBED_MMPROJ").is_some_and(|v| !v.is_empty()),
    }))
}

/// The entry this machine serves: its record's, or [`UNRECORDED`].
pub fn chosen(mecha_home: &Path) -> Result<&'static Entry> {
    Ok(match read_choice(mecha_home)? {
        Some(c) => entry(&c.id).expect("read_choice checked it"),
        None => &UNRECORDED,
    })
}

/// Write the record, refusing an entry whose cut-offs were never measured.
pub fn write_choice(mecha_home: &Path, e: &Entry, pictures: bool) -> Result<()> {
    if e.thresholds.is_none() {
        bail!(
            "{} has no measured cut-offs yet, so it cannot be served: its scores would be \
             read against another model's thresholds",
            e.id
        );
    }
    let path = record_path(mecha_home);
    let tmp = path.with_extension("choice.tmp");
    std::fs::write(&tmp, render_record(e, pictures))
        .with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("writing {}", path.display()))
}

/// Whether this machine's embeddings server should load its picture half:
/// image learning switched on (module doc). The switch and never the
/// feature's readout, as tool registration asks it: a server that reloads
/// when an unrelated setting is mistyped would be a second surprise.
pub fn pictures_wanted(cfg: &crate::config::Config) -> bool {
    crate::feature::switched_on(cfg, crate::feature::Feature::ImageLearning)
}

/// What [`follow_image_learning`] found, or did to the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Followed {
    /// Nothing to change: the record already agrees, or image learning is
    /// off and there is nothing here to take out.
    Unchanged,
    /// Image learning is on and there is no record: mecha chose no embedder
    /// here, and whatever answers on the port loads no picture half of
    /// mecha's. Nothing is written. Said apart from `Unchanged`, because
    /// "it agrees" and "it cannot agree" are opposite findings, and the
    /// second is the silence this follows the switch to end (review of
    /// #1004).
    NoRecord,
    /// Image learning is on and the recorded model has no picture half:
    /// the server stays text only whatever the switch says.
    TextOnly { id: &'static str },
    /// The record now names the picture half; the server reads it at its
    /// next start ([`stop_server`]).
    Loaded { id: &'static str },
    /// The record no longer names it.
    Dropped { id: &'static str },
    /// Wanted, and the projector is not in the cache: nothing was written,
    /// because a record naming a file that is not there is a server that
    /// cannot start. Fetch `file`, then ask again.
    Missing { id: &'static str, file: HubFile },
    /// The record is not what this mecha writes for its model (an older
    /// pin, or edited by hand): left as it is, since rewriting it could
    /// name weights that were never fetched. `mecha embedder use <id>`
    /// rewrites it whole. Every setting is compared, so a field added to
    /// [`render_record`] makes every older record foreign until then: add
    /// one with a way for the old records to follow.
    Foreign { id: &'static str },
}

/// Make the record's picture half agree with image learning, after a write
/// to the feature switches: `was` and `now` are [`pictures_wanted`] before
/// and after it. On is kept on by every write (it loses nothing, and repairs
/// a record written before this existed); off is applied only by the write
/// that turned image learning off, so a picture half the owner asked for by
/// hand (`mecha embedder use <id> --pictures`) survives an unrelated switch.
/// Writes the record only: the caller stops the server.
pub fn follow_image_learning(
    mecha_home: &Path,
    hub: &Path,
    was: bool,
    now: bool,
) -> Result<Followed> {
    if !was && !now {
        return Ok(Followed::Unchanged);
    }
    let Some(choice) = read_choice(mecha_home)? else {
        return Ok(if now {
            Followed::NoRecord
        } else {
            Followed::Unchanged
        });
    };
    let e = entry(&choice.id).expect("read_choice checked it");
    let Some(projector) = e.projector else {
        return Ok(if now {
            Followed::TextOnly { id: e.id }
        } else {
            Followed::Unchanged
        });
    };
    if choice.pictures == now {
        return Ok(Followed::Unchanged);
    }
    let path = record_path(mecha_home);
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    // Its settings, not its comment: a later mecha may word the header anew.
    let settings = |t: &str| -> Vec<String> {
        t.lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .map(str::to_string)
            .collect()
    };
    if settings(&text) != settings(&render_record(e, choice.pictures)) {
        return Ok(Followed::Foreign { id: e.id });
    }
    if now
        && crate::fetch::cached(hub, e.repo, e.revision, &projector, false)?
            != crate::fetch::Cached::Verified
    {
        return Ok(Followed::Missing {
            id: e.id,
            file: projector,
        });
    }
    write_choice(mecha_home, e, now)?;
    Ok(if now {
        Followed::Loaded { id: e.id }
    } else {
        Followed::Dropped { id: e.id }
    })
}

/// Stop the running embeddings server so its next request starts the
/// launcher again, which reads the record. The socket stays and holds the
/// port. `false`: it was not stopped, and `say` was told what to do instead.
pub fn stop_server(say: crate::install::Say<'_>) -> bool {
    if !cfg!(target_os = "linux") {
        say("restart the embeddings agent (or wait ten idle minutes) so it reads the record");
        return false;
    }
    match crate::engine_gate::systemctl("stop", &["llama-embed.service"]) {
        Ok(()) => true,
        Err(err) => {
            say(&format!(
                "could not stop llama-embed.service ({err:#}); restart your embeddings server so it reads the record"
            ));
            false
        }
    }
}

/// What the graph must be told about an entry, as environment names and
/// values: mecha-graph reads the same keys from its config's `[llm]` table
/// (`embed_model`, `embed_dims`, `embed_max_chars`). `None`: the graph's
/// own default, so the key is removed.
pub fn graph_settings(e: &Entry) -> [(&'static str, &'static str, Option<String>); 3] {
    [
        (
            "MECHA_GRAPH_EMBED_MODEL",
            "embed_model",
            Some(e.alias.to_string()),
        ),
        (
            "MECHA_GRAPH_EMBED_DIMS",
            "embed_dims",
            Some(e.dims.to_string()),
        ),
        (
            "MECHA_GRAPH_EMBED_MAX_CHARS",
            "embed_max_chars",
            e.graph_max_chars.map(|n| n.to_string()),
        ),
    ]
}

/// What this machine serves, or will once its embeddings server is
/// installed: the record; else harrier where an embeddings install predates
/// the record (an upgrade never switches the embedder by itself); else the
/// default. One answer for the install and for the graph entry it is written
/// beside, so the two cannot disagree (review of #987).
pub fn serving(mecha_home: &Path) -> Result<(Entry, bool)> {
    if let Some(c) = read_choice(mecha_home)? {
        let e = entry(&c.id).with_context(|| format!("the record names `{}`", c.id))?;
        return Ok((*e, c.pictures));
    }
    let before = crate::sidecar::Manifest::read(mecha_home)?
        .entries
        .iter()
        .any(|e| e.sidecar == "embed-server" && !e.wrote.is_empty());
    Ok((if before { UNRECORDED } else { DEFAULT }, false))
}

/// The graph's embedder settings for what this machine serves
/// ([`serving`]), as a new `[[mcp]]` entry's environment carries them.
pub fn graph_env(mecha_home: &Path) -> Result<Vec<(&'static str, String)>> {
    let (e, _) = serving(mecha_home)?;
    Ok(graph_settings(&e)
        .into_iter()
        .filter_map(|(k, _, v)| v.map(|v| (k, v)))
        .collect())
}

/// Point every graph `[[mcp]]` entry in mecha's config that already carries
/// an `env` table at `e`. An entry with no `env` reads the graph's own config
/// ([`update_graph_config`]), so none is added. Returns whether the file
/// changed; comments and order are kept.
pub fn update_mcp_env(config: &Path, e: &Entry) -> Result<bool> {
    let text = match std::fs::read_to_string(config) {
        Ok(t) => t,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err).with_context(|| format!("reading {}", config.display())),
    };
    let mut doc: toml_edit::DocumentMut = text.parse().with_context(|| {
        format!(
            "{} is not valid TOML; nothing was changed",
            config.display()
        )
    })?;
    let mut changed = false;
    if let Some(entries) = doc.get_mut("mcp").and_then(|m| m.as_array_of_tables_mut()) {
        for t in entries.iter_mut() {
            let graph = t.get("name").and_then(|n| n.as_str()) == Some("graph")
                || t.get("command")
                    .and_then(|c| c.as_str())
                    .and_then(|c| Path::new(c).file_name().map(|n| n == "mecha-graph-mcp"))
                    .unwrap_or(false);
            let Some(env) = graph
                .then(|| t.get_mut("env"))
                .flatten()
                .and_then(|v| v.as_table_like_mut())
            else {
                continue;
            };
            for (key, _, value) in graph_settings(e) {
                let now = env.get(key).and_then(|v| v.as_str()).map(str::to_string);
                if now == value {
                    continue;
                }
                match (value, env.get_mut(key)) {
                    (Some(v), Some(slot)) => *slot = toml_edit::value(v),
                    (Some(v), None) => {
                        env.insert(key, toml_edit::value(v));
                    }
                    (None, _) => {
                        env.remove(key);
                    }
                }
                changed = true;
            }
        }
    }
    if changed {
        write_beside(config, &doc.to_string())?;
    }
    Ok(changed)
}

/// Point the graph's own config (`MECHA_GRAPH_CONFIG`, or
/// `~/.mecha-graph/config.toml`), which its scheduled runs read, at `e`.
/// A config that does not exist is left so: the graph then reads what mecha
/// passes it. A copy of the old file is kept beside it.
pub fn update_graph_config(path: &Path, e: &Entry) -> Result<bool> {
    point_graph_config(path, e, true)
}

/// [`update_graph_config`], keeping a copy of the old file or not: a trial
/// store's copy is rebuilt from the environment, so it keeps none.
pub fn point_graph_config(path: &Path, e: &Entry, keep_copy: bool) -> Result<bool> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
    };
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| format!("{} is not valid TOML; nothing was changed", path.display()))?;
    if !doc.contains_key("llm") {
        doc.insert("llm", toml_edit::table());
    }
    let llm = doc["llm"]
        .as_table_like_mut()
        .with_context(|| format!("{}: [llm] is not a table", path.display()))?;
    let mut changed = false;
    for (_, key, value) in graph_settings(e) {
        // Compared as values, not as rendered items: a comment beside the
        // line is decor, and must not read as a difference (review of #987).
        let want: Option<toml_edit::Value> = match value {
            None => None,
            Some(v) if key == "embed_model" => Some(v.into()),
            Some(v) => Some(
                v.parse::<i64>()
                    .with_context(|| format!("{key} = {v:?} is not a number"))?
                    .into(),
            ),
        };
        let now = llm.get(key).and_then(|i| i.as_value());
        let same = match (now, &want) {
            (None, None) => true,
            (Some(a), Some(b)) => match (a.as_str(), b.as_str()) {
                (Some(x), Some(y)) => x == y,
                _ => a.as_integer().is_some() && a.as_integer() == b.as_integer(),
            },
            _ => false,
        };
        if same {
            continue;
        }
        match (want, llm.get_mut(key).and_then(|i| i.as_value_mut())) {
            // In place, keeping the line's own decor: the comment above it
            // and the one beside it both stay.
            (Some(v), Some(slot)) => {
                let decor = slot.decor().clone();
                *slot = v;
                *slot.decor_mut() = decor;
            }
            (Some(v), None) => {
                llm.insert(key, toml_edit::Item::Value(v));
            }
            (None, _) => {
                llm.remove(key);
            }
        }
        changed = true;
    }
    if changed {
        if keep_copy {
            let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
            let backup = path.with_extension(format!("toml.bak-embedder-{stamp}"));
            std::fs::copy(path, &backup)
                .with_context(|| format!("keeping a copy at {}", backup.display()))?;
        }
        write_beside(path, &doc.to_string())?;
    }
    Ok(changed)
}

/// What [`switch`] did, for the command to report.
#[derive(Debug, Default)]
pub struct Switched {
    /// The server was stopped, so its next request starts the new model.
    pub stopped: bool,
    pub mcp_env: bool,
    pub graph_config: bool,
}

/// Make `e` this machine's embedder: fetch its pinned files, write the
/// record the launcher reads, stop the running server so the next request
/// starts the new model, and point the graph at it. What is embedded already
/// is left to each store: the graph's tables are rebuilt by its next `embed`
/// (the caller runs it), and mecha's own indexes drop vectors of another
/// width as they meet them.
pub async fn switch(
    mecha_home: &Path,
    hub: &Path,
    e: &Entry,
    pictures: bool,
    mecha_config: &Path,
    graph_config: &Path,
    say: crate::install::Say<'_>,
) -> Result<Switched> {
    // Before any download: refused here costs nothing. `write_choice`
    // refuses the same entry; this says it where the switch starts.
    anyhow::ensure!(
        e.thresholds.is_some(),
        "{} has no measured cut-offs yet, so it cannot be served",
        e.id
    );
    let mut files = vec![e.weights];
    if pictures {
        files.extend(e.projector);
    }
    for f in &files {
        if crate::fetch::cached(hub, e.repo, e.revision, f, false)?
            == crate::fetch::Cached::Verified
        {
            say(&format!("{}/{} is in the cache", e.repo, f.path));
        } else {
            say(&format!(
                "fetching {}/{} ({:.0} MiB)",
                e.repo,
                f.path,
                f.bytes as f64 / 1_048_576.0
            ));
            crate::fetch::fetch_hub_file(hub, e.repo, e.revision, f, &mut |_| {}).await?;
        }
    }
    // Both files the switch edits must parse before anything changes: one
    // that fails after the record is written would leave :8081 serving the
    // new model with the graph told the old one (review of #987).
    for path in [mecha_config, graph_config] {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                text.parse::<toml_edit::DocumentMut>().with_context(|| {
                    format!("{} is not valid TOML; nothing was changed", path.display())
                })?;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
        }
    }
    write_choice(mecha_home, e, pictures)?;
    say(&format!(
        "recorded {} in {}",
        e.id,
        record_path(mecha_home).display()
    ));
    let mut done = Switched {
        stopped: stop_server(say),
        ..Switched::default()
    };
    done.mcp_env = update_mcp_env(mecha_config, e)?;
    done.graph_config = update_graph_config(graph_config, e)?;
    Ok(done)
}

/// Replace a file by writing beside it and renaming over it.
fn write_beside(path: &Path, text: &str) -> Result<()> {
    let tmp = path.with_extension("tmp-embedder");
    std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    // The old file's mode, carried: both files this rewrites can hold a key
    // or a token, and a fresh file is 0644 & umask (review of #987).
    if let Ok(meta) = std::fs::metadata(path) {
        std::fs::set_permissions(&tmp, meta.permissions())
            .with_context(|| format!("keeping the mode of {}", path.display()))?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(what: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("mecha-embedder-{what}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_widths_tell_the_models_apart() {
        let mut dims: Vec<usize> = ENTRIES.iter().map(|e| e.dims).collect();
        dims.sort();
        dims.dedup();
        assert_eq!(dims.len(), ENTRIES.len(), "two entries share a width");
    }

    #[test]
    fn ids_and_aliases_are_unique_and_plain() {
        for (i, a) in ENTRIES.iter().enumerate() {
            for b in &ENTRIES[i + 1..] {
                assert_ne!(a.id, b.id);
                assert_ne!(a.alias, b.alias);
            }
            let projector = a.projector.map_or("", |p| p.path);
            for s in [
                a.id,
                a.alias,
                a.repo,
                a.revision,
                a.weights.path,
                projector,
                a.flags,
            ] {
                assert!(
                    s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || " -_./".contains(c)),
                    "{s:?} would not survive the launcher's allowlist"
                );
            }
        }
    }

    #[test]
    fn every_entry_is_measured() {
        for e in ENTRIES {
            assert!(e.thresholds.is_some(), "{} has no measured cut-offs", e.id);
        }
    }

    #[test]
    fn pooling_follows_the_family() {
        // The silent one: `last` on Gemma's encoder, or none on a decoder.
        for e in ENTRIES {
            let last = e.flags.contains("--pooling last");
            match e.prompt {
                Prompt::Gemma => assert!(!last, "{}: Gemma pools by its own mean", e.id),
                Prompt::Instruct | Prompt::WemmChat => {
                    assert!(last, "{}: a decoder needs --pooling last", e.id)
                }
            }
        }
    }

    #[test]
    fn gemma_holds_a_whole_passage_in_one_batch() {
        let e = EMBEDDINGGEMMA_2;
        let ub: usize = e
            .flags
            .split_whitespace()
            .skip_while(|f| *f != "-ub")
            .nth(1)
            .and_then(|n| n.parse().ok())
            .expect("-ub is set");
        // A character is at least a token's worth of text for this
        // tokenizer in practice; the prompt's own words ride on top.
        assert!(ub >= e.graph_max_chars.unwrap() + 64);
        assert!(ub >= crate::embed::MAX_CHARS + crate::embed::PASSAGE_WRAP_CHARS);
    }

    #[test]
    fn a_record_round_trips_and_pictures_need_a_projector() {
        let home = scratch("record");
        let home = home.as_path();
        assert_eq!(read_choice(home).unwrap(), None);
        assert_eq!(chosen(home).unwrap().id, "harrier");
        write_choice(home, &HARRIER, false).unwrap();
        assert_eq!(chosen(home).unwrap().id, "harrier");
        // A record naming an entry since retired: refused, with the fix.
        std::fs::write(record_path(home), "EMBED_ID=retired-model\n").unwrap();
        let err = format!("{:#}", chosen(home).unwrap_err());
        assert!(err.contains("mecha embedder use"), "{err}");
        // harrier has no picture half: asking for pictures records none.
        write_choice(home, &HARRIER, true).unwrap();
        assert!(!read_choice(home).unwrap().unwrap().pictures);
        let text = render_record(&EMBEDDINGGEMMA_2, true);
        assert!(
            text.contains("EMBED_MMPROJ=mmproj-embeddinggemma-2-BF16.gguf\n"),
            "{text}"
        );
        assert!(render_record(&EMBEDDINGGEMMA_2, false).contains("EMBED_MMPROJ=\n"));
    }

    /// A pinned file as the cache holds a verified one: a blob named by its
    /// sha256, of the pinned size (sparse: nothing is written), linked from
    /// the snapshot.
    #[cfg(unix)]
    fn in_cache(hub: &Path, e: &Entry, f: &HubFile) {
        let repo = hub.join(format!("models--{}", e.repo.replace('/', "--")));
        let snap = repo.join("snapshots").join(e.revision);
        std::fs::create_dir_all(&snap).unwrap();
        std::fs::create_dir_all(repo.join("blobs")).unwrap();
        let blob = repo.join("blobs").join(f.sha256);
        std::fs::File::create(&blob)
            .unwrap()
            .set_len(f.bytes)
            .unwrap();
        std::os::unix::fs::symlink(&blob, snap.join(f.path)).unwrap();
    }

    /// The owner's ruling of 2026-12-11, held where the record is written:
    /// image learning on names the projector, the write that turns it off
    /// drops it, and nothing else moves it. On the machine this was built
    /// for, image learning was switched on and the record stayed text only.
    #[cfg(unix)]
    #[test]
    fn the_picture_half_follows_image_learning() {
        let home = scratch("follow");
        let hub = home.join("hub");
        let home = home.as_path();
        let pictures = || read_choice(home).unwrap().unwrap().pictures;
        let id = EMBEDDINGGEMMA_2.id;
        let projector = EMBEDDINGGEMMA_2.projector.unwrap();

        // No record: mecha chose no embedder here, and writes none. Said
        // while image learning is on; nothing to say when it goes off.
        assert_eq!(
            follow_image_learning(home, &hub, false, true).unwrap(),
            Followed::NoRecord
        );
        assert_eq!(
            follow_image_learning(home, &hub, true, false).unwrap(),
            Followed::Unchanged
        );
        assert!(!record_path(home).exists());

        // On, and the projector was never fetched: nothing is written, since
        // the launcher refuses a record naming a file that is not there.
        write_choice(home, &EMBEDDINGGEMMA_2, false).unwrap();
        assert_eq!(
            follow_image_learning(home, &hub, false, true).unwrap(),
            Followed::Missing {
                id,
                file: projector
            }
        );
        assert!(!pictures());

        // Fetched: the record names it, and asking again changes nothing.
        in_cache(&hub, &EMBEDDINGGEMMA_2, &projector);
        assert_eq!(
            follow_image_learning(home, &hub, false, true).unwrap(),
            Followed::Loaded { id }
        );
        assert!(pictures());
        assert_eq!(
            follow_image_learning(home, &hub, true, true).unwrap(),
            Followed::Unchanged
        );

        // A record written text only while the switch was already on (this
        // machine's state): the next write of any switch repairs it.
        write_choice(home, &EMBEDDINGGEMMA_2, false).unwrap();
        assert_eq!(
            follow_image_learning(home, &hub, true, true).unwrap(),
            Followed::Loaded { id }
        );

        // The write that turns image learning off drops it.
        assert_eq!(
            follow_image_learning(home, &hub, true, false).unwrap(),
            Followed::Dropped { id }
        );
        assert!(!pictures());

        // Asked for by hand with image learning off: an unrelated switch
        // leaves it.
        write_choice(home, &EMBEDDINGGEMMA_2, true).unwrap();
        assert_eq!(
            follow_image_learning(home, &hub, false, false).unwrap(),
            Followed::Unchanged
        );
        assert!(pictures());

        // A model with no picture half cannot follow, and that is said,
        // never read as agreeing.
        write_choice(home, &HARRIER, false).unwrap();
        let before = std::fs::read_to_string(record_path(home)).unwrap();
        assert_eq!(
            follow_image_learning(home, &hub, false, true).unwrap(),
            Followed::TextOnly { id: HARRIER.id }
        );
        assert_eq!(
            follow_image_learning(home, &hub, true, false).unwrap(),
            Followed::Unchanged
        );
        assert_eq!(std::fs::read_to_string(record_path(home)).unwrap(), before);
        let _ = std::fs::remove_dir_all(home);
    }

    /// A record this mecha would not have written is left alone: rewriting
    /// it from the entry could name weights that were never fetched. A
    /// reworded header is not such a record.
    #[cfg(unix)]
    #[test]
    fn a_record_edited_by_hand_is_not_rewritten() {
        let home = scratch("foreign");
        let hub = home.join("hub");
        let home = home.as_path();
        in_cache(
            &hub,
            &EMBEDDINGGEMMA_2,
            &EMBEDDINGGEMMA_2.projector.unwrap(),
        );
        let ours = render_record(&EMBEDDINGGEMMA_2, false);
        let edited = ours.replace(EMBEDDINGGEMMA_2.revision, "an-older-revision");
        assert_ne!(edited, ours);
        std::fs::write(record_path(home), &edited).unwrap();
        assert_eq!(
            follow_image_learning(home, &hub, false, true).unwrap(),
            Followed::Foreign {
                id: EMBEDDINGGEMMA_2.id
            }
        );
        assert_eq!(std::fs::read_to_string(record_path(home)).unwrap(), edited);

        let reworded = ours.replacen("# Written by", "# Kept by", 1);
        assert_ne!(reworded, ours);
        std::fs::write(record_path(home), &reworded).unwrap();
        assert_eq!(
            follow_image_learning(home, &hub, false, true).unwrap(),
            Followed::Loaded {
                id: EMBEDDINGGEMMA_2.id
            }
        );
        let _ = std::fs::remove_dir_all(home);
    }

    /// The picture half is wanted exactly where image learning is switched
    /// on, its need for the image feature included.
    #[test]
    fn pictures_are_wanted_where_image_learning_is_on() {
        use crate::feature::{set_switch, Feature};
        let mut cfg = crate::config::Config::default();
        assert!(!pictures_wanted(&cfg));
        set_switch(&mut cfg, Feature::ImageLearning, true);
        assert!(!pictures_wanted(&cfg), "image learning needs image");
        set_switch(&mut cfg, Feature::Image, true);
        assert!(pictures_wanted(&cfg));
        set_switch(&mut cfg, Feature::Image, false);
        assert!(!pictures_wanted(&cfg));
    }

    #[test]
    fn an_unmeasured_entry_cannot_be_chosen() {
        let home = scratch("unmeasured");
        let home = home.as_path();
        let mut e = EMBEDDINGGEMMA_2;
        e.thresholds = None;
        assert!(write_choice(home, &e, false).is_err());
        assert!(!record_path(home).exists());
    }

    #[test]
    fn a_stranger_s_width_gets_harrier_s_cut_offs() {
        assert_eq!(thresholds_for_width(4096), HARRIER.thresholds.unwrap());
        assert_eq!(thresholds_for_width(1024), HARRIER.thresholds.unwrap());
    }

    #[test]
    fn prompts_are_the_measured_wording() {
        assert_eq!(Prompt::Instruct.passage("a"), "a");
        assert_eq!(
            Prompt::Instruct.query("find", "a"),
            "Instruct: find\nQuery: a"
        );
        assert_eq!(Prompt::Gemma.passage("a"), "title: none | text: a");
        assert_eq!(
            Prompt::Gemma.query("find", "a"),
            "task: search result | query: a"
        );
        assert_eq!(
            Prompt::WemmChat.query("find", "a"),
            "<|im_start|>user\nfind.\na<|im_end|><embedding>"
        );
    }
    #[test]
    fn a_switch_points_the_graph_where_it_reads() {
        let home = scratch("graph");
        let mecha = home.join("config.toml");
        std::fs::write(
            &mecha,
            "# mine\n[[mcp]]\nname = \"graph\"\ncommand = \"/x/mecha-graph-mcp\"\n\
             [mcp.env]\nMECHA_GRAPH_EMBED_URL = \"http://127.0.0.1:8081\"\n\
             MECHA_GRAPH_EMBED_MODEL = \"harrier-oss-v1-0.6b\"\nMECHA_GRAPH_EMBED_DIMS = \"1024\"\n\
             [[mcp]]\nname = \"other\"\ncommand = \"/x/other\"\n[mcp.env]\nK = \"v\"\n",
        )
        .unwrap();
        assert!(update_mcp_env(&mecha, &EMBEDDINGGEMMA_2).unwrap());
        let text = std::fs::read_to_string(&mecha).unwrap();
        assert!(text.starts_with("# mine\n"), "{text}");
        assert!(
            text.contains("MECHA_GRAPH_EMBED_MODEL = \"embeddinggemma-2\""),
            "{text}"
        );
        assert!(text.contains("MECHA_GRAPH_EMBED_DIMS = \"768\""), "{text}");
        assert!(
            text.contains("MECHA_GRAPH_EMBED_MAX_CHARS = \"8000\""),
            "{text}"
        );
        assert!(
            text.contains("K = \"v\""),
            "another server is untouched: {text}"
        );
        assert!(
            !update_mcp_env(&mecha, &EMBEDDINGGEMMA_2).unwrap(),
            "twice is once"
        );
        // Back to harrier: the cap goes, the graph's own default returns.
        assert!(update_mcp_env(&mecha, &HARRIER).unwrap());
        assert!(!std::fs::read_to_string(&mecha)
            .unwrap()
            .contains("MAX_CHARS"));

        let graph = home.join("graph.toml");
        std::fs::write(
            &graph,
            "[llm]\n# chosen by measurement\nembed_model = \"harrier-oss-v1-0.6b\"\nembed_dims = 1024\n",
        )
        .unwrap();
        assert!(update_graph_config(&graph, &EMBEDDINGGEMMA_2).unwrap());
        let text = std::fs::read_to_string(&graph).unwrap();
        assert!(
            text.contains("embed_model = \"embeddinggemma-2\""),
            "{text}"
        );
        assert!(text.contains("embed_dims = 768"), "{text}");
        assert!(text.contains("embed_max_chars = 8000"), "{text}");
        assert!(text.contains("# chosen by measurement"), "{text}");
        assert!(!update_graph_config(&graph, &EMBEDDINGGEMMA_2).unwrap());
        let kept = std::fs::read_dir(&home)
            .unwrap()
            .filter(|d| {
                d.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains("bak-embedder")
            })
            .count();
        assert_eq!(kept, 1, "the old graph config is kept once");
        assert!(!update_graph_config(&home.join("absent.toml"), &HARRIER).unwrap());

        // A comment beside a value is decor: the same values are no change,
        // and a changed value keeps the comment beside it (review of #987).
        let beside = home.join("beside.toml");
        let text = "[llm]\nembed_model = \"embeddinggemma-2\"\nembed_dims = 768 # measured\nembed_max_chars = 8000\n";
        std::fs::write(&beside, text).unwrap();
        assert!(!update_graph_config(&beside, &EMBEDDINGGEMMA_2).unwrap());
        assert_eq!(std::fs::read_to_string(&beside).unwrap(), text);
        assert!(update_graph_config(&beside, &HARRIER).unwrap());
        let now = std::fs::read_to_string(&beside).unwrap();
        assert!(now.contains("embed_dims = 1024 # measured"), "{now}");
    }

    /// A rewrite keeps the file's mode: the configs it edits can hold a key
    /// or a token (review of #987).
    #[cfg(unix)]
    #[test]
    fn a_rewrite_keeps_the_owner_s_mode() {
        use std::os::unix::fs::PermissionsExt;
        let home = scratch("mode");
        let graph = home.join("graph.toml");
        std::fs::write(&graph, "[llm]\nembed_model = \"harrier-oss-v1-0.6b\"\n").unwrap();
        std::fs::set_permissions(&graph, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(update_graph_config(&graph, &EMBEDDINGGEMMA_2).unwrap());
        let mode = std::fs::metadata(&graph).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(&home);
    }
    /// The launcher itself, run: a record is read by its allowlist and
    /// served, no record serves harrier, a value outside the plain set is
    /// refused, and a model that is not in the hub stops the start.
    /// `llama-server` is `echo`, so the argv is what comes out.
    #[test]
    fn the_launcher_serves_the_record_and_refuses_a_hostile_one() {
        let home = scratch("launcher");
        let hub = home.join("hub");
        let launcher = home.join("mecha-embed-server");
        std::fs::write(&launcher, crate::llama_units::EMBED_LAUNCHER).unwrap();
        let fetched = |e: &Entry, f: &crate::recommend::HubFile| {
            let snap = hub
                .join(format!("models--{}", e.repo.replace('/', "--")))
                .join("snapshots")
                .join(e.revision);
            std::fs::create_dir_all(&snap).unwrap();
            std::fs::write(snap.join(f.path), b"").unwrap();
        };
        let run = || {
            let out = std::process::Command::new("bash")
                .arg(&launcher)
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", &home)
                .env("MECHA_HOME", &home)
                .env("HF_HUB", &hub)
                .env("LLAMA_SERVER", "echo")
                .output()
                .unwrap();
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stdout).to_string(),
            )
        };
        // No record, nothing fetched: the start stops.
        assert!(!run().0);
        // No record: harrier, as before the catalog.
        fetched(&HARRIER, &HARRIER.weights);
        let (ok, argv) = run();
        assert!(ok && argv.contains("--alias harrier-oss-v1-0.6b"), "{argv}");
        assert!(argv.contains("--pooling last -c 32768"), "{argv}");
        // A record: its model, its flags, its projector.
        fetched(&EMBEDDINGGEMMA_2, &EMBEDDINGGEMMA_2.weights);
        fetched(&EMBEDDINGGEMMA_2, &EMBEDDINGGEMMA_2.projector.unwrap());
        write_choice(&home, &EMBEDDINGGEMMA_2, true).unwrap();
        let (ok, argv) = run();
        assert!(ok, "{argv}");
        assert!(argv.contains("--alias embeddinggemma-2"), "{argv}");
        assert!(argv.contains("-c 8192 -ub 8192 -b 8192"), "{argv}");
        assert!(
            argv.contains("--mmproj") && !argv.contains("--pooling"),
            "{argv}"
        );
        // A value outside the allowlist: refused, nothing started.
        let rec = record_path(&home);
        let text = std::fs::read_to_string(&rec).unwrap();
        std::fs::write(&rec, format!("{text}EMBED_FLAGS=-c 8192;touch pwned\n")).unwrap();
        let (ok, argv) = run();
        assert!(!ok && argv.is_empty(), "{argv}");
        assert!(!home.join("pwned").exists());
        let _ = std::fs::remove_dir_all(&home);
    }
    /// The site's Files table is the catalog's: each entry's repository,
    /// weights, projector and flags appear in its model's row, so a change
    /// of pin or flag fails here until the page says it too.
    #[test]
    fn the_site_s_files_table_is_the_catalog() {
        let page = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../website/docs/features/models/embeddings.md");
        let text = std::fs::read_to_string(&page).unwrap();
        let files = &text[text.find("### Files").expect("a Files table")..];
        for e in ENTRIES {
            let row = files
                .lines()
                .find(|l| l.starts_with('|') && l.contains(&format!("`{}`", e.repo)))
                .unwrap_or_else(|| panic!("no Files row for {}", e.repo));
            assert!(row.contains(&format!("`{}`", e.weights.path)), "{row}");
            if let Some(p) = e.projector {
                assert!(row.contains(&format!("`{}`", p.path)), "{row}");
            }
            assert!(
                row.contains(&format!("--embd-normalize 2 {}`", e.flags)),
                "{}'s flags are `{}`: {row}",
                e.id,
                e.flags
            );
        }
    }
}
