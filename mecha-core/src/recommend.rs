//! What each model mecha runs costs, where it runs, and how it holds memory —
//! the rows `hardware.md`'s *Beside the chat model* table is generated from,
//! and the sum `mecha features --probe` reports (FEATURES-DESIGN.md §6,
//! §10.4).
//!
//! **One slot per model, not per feature.** A model is often needed by more
//! than one feature — the embedder by `graph`, `documents` and `personas` —
//! and is loaded once however many of them are on, so a row keyed by one
//! feature either under-counts (the feature that charges it is off while
//! another that uses it is on) or double-counts. A [`Slot`] names every
//! feature that needs it, and is counted once if any of them is shown.
//!
//! **Evidence on every figure** ([`Peak`]): a number without a source or a
//! source without a number cannot be written, and an unmeasured figure is
//! `null`, never zero. A figure carried to a tier or a memory shape it was
//! not measured at is *arithmetic* there; a `Measured` figure always names
//! its machine, so a probe on another machine of the same tier and shape
//! still says where the number came from.
//!
//! **No server is asked.** The probe reads `/proc/meminfo` (or `sysctl` on
//! macOS) and runs `nvidia-smi` for the card's memory — a process, not a
//! socket — so it can never start a socket-activated server or load a model
//! (§4.3).

use crate::feature::Feature;
use serde::Serialize;

/// One figure's evidence. `mb` is MiB throughout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "evidence", rename_all = "snake_case")]
pub enum Peak {
    Measured {
        mb: u32,
        machine: &'static str,
        date: &'static str,
    },
    /// From `hardware.md`'s formula, or measured figures added up or carried
    /// to a machine they were not measured on.
    Arithmetic { mb: u32 },
    /// No number at all — never 0: `--json` carries no `mb` for it, and every
    /// sum it is in is `null`.
    Unmeasured,
}

impl Peak {
    pub fn mb(&self) -> Option<u32> {
        match self {
            Peak::Measured { mb, .. } | Peak::Arithmetic { mb } => Some(*mb),
            Peak::Unmeasured => None,
        }
    }

    /// The same number, as evidence on a machine it was not measured on.
    fn carried(&self) -> Peak {
        match self {
            Peak::Measured { mb, .. } => Peak::Arithmetic { mb: *mb },
            other => *other,
        }
    }
}

/// F5's two columns. `Unified`: one pool holds everything and the tier is
/// that pool. `Discrete`: the tier is the card's memory, and the cost is two
/// numbers, one per pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum Memory {
    Unified { peak: Peak },
    Discrete { gpu: Peak, host: Peak },
}

/// How a slot holds its memory, which decides whether it is in the resident
/// sum or only the everything-loaded one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Residency {
    /// From start to stop.
    Resident,
    /// Nothing until the first request; freed after ten idle minutes.
    OnDemand,
    /// Loaded on use and released by an idle timer beside the server — image
    /// generation, whose installed server brings `mecha-comfyui-idle` and
    /// whose hand-built one takes `mecha-comfyui-idle-reset`.
    ReleasedOnIdle,
    /// Only while working.
    PerRequest,
}

impl Residency {
    pub fn word(self) -> &'static str {
        match self {
            Residency::Resident => "Resident",
            Residency::OnDemand => "On demand",
            Residency::ReleasedOnIdle => "Released on idle",
            Residency::PerRequest => "Per request",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunsOn {
    Gpu,
    Cpu,
}

impl RunsOn {
    pub fn word(self) -> &'static str {
        match self {
            RunsOn::Gpu => "GPU",
            RunsOn::Cpu => "CPU",
        }
    }
}

/// Where a pinned model comes from (§10.4). Every variant carries a hash or
/// commit a reviewer committed — GitHub's per-asset `digest` and Hugging
/// Face's `X-Linked-Etag` are how a pin is *authored*, never what is trusted
/// at install time — and a size, so the plan's download total is a sum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    /// A release asset, per platform.
    ReleaseAsset {
        repo: &'static str,
        tag: &'static str,
        asset: &'static str,
        sha256: &'static str,
        bytes: u64,
    },
    /// A clone; `bytes` is the reviewed size of the checkout.
    GitCommit {
        url: &'static str,
        commit: &'static str,
        bytes: u64,
    },
    /// One repository at one revision, and every file the row needs from it.
    /// A row is never a projector-less model.
    HuggingFace {
        repo: &'static str,
        revision: &'static str,
        files: &'static [HubFile],
    },
    /// A `--require-hashes` lock, shipped in the binary.
    PythonLock { lock: &'static str, bytes: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct HubFile {
    pub path: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
}

impl Source {
    pub fn bytes(&self) -> u64 {
        match self {
            Source::ReleaseAsset { bytes, .. }
            | Source::GitCommit { bytes, .. }
            | Source::PythonLock { bytes, .. } => *bytes,
            Source::HuggingFace { files, .. } => files.iter().map(|f| f.bytes).sum(),
        }
    }
}

/// One model at one tier and memory shape.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Recommendation {
    /// 16, 32, 64 or 128 — `hardware.md`'s tiers (F5).
    pub tier_gb: u32,
    pub memory: Memory,
    pub model: &'static str,
    /// What the figure counts, in the page's words.
    pub counts: &'static str,
    /// Empty when the model comes with its sidecar's own install (a Python
    /// package that fetches it, a model inside a wheel) — step 7d/7f's.
    pub sources: &'static [Source],
    /// Memory the figure leaves out and nothing measured, named so the probe
    /// can say what its sum is missing rather than present a partial sum as
    /// whole.
    pub excludes: Option<&'static str>,
}

/// A model mecha runs, and every feature that needs it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Slot {
    pub id: &'static str,
    pub label: &'static str,
    /// Empty for the chat model: every feature needs it.
    pub needed_by: &'static [Feature],
    pub runs_on: RunsOn,
    pub residency: Residency,
    pub rows: &'static [Recommendation],
    /// A Mac's own rows, where the model differs there, chosen in place of
    /// `rows` on macOS (`rows_on`); empty where a Mac takes the same rows.
    /// Kept out of the page's table, which is the GB10's (FEATURES-DESIGN
    /// §12.3: the image model, int8 emulated on MPS).
    pub mac_rows: &'static [Recommendation],
}

/// The rows a machine running `os` picks from: a slot's Mac rows on macOS
/// when it has them, else its own.
pub fn rows_on(slot: &'static Slot, os: &str) -> &'static [Recommendation] {
    if os == "macos" && !slot.mac_rows.is_empty() {
        slot.mac_rows
    } else {
        slot.rows
    }
}

const GB10: &str = "DGX Spark (GB10)";

/// SAM 3.1, the segmenter picture edits run beside the image model
/// (`docs/SEGMENTATION-DESIGN.md` §3): ComfyUI's own fp16 repackaging, under
/// `checkpoints/` as ComfyUI's layout has it. A second source on both image
/// rows, so a Mac fetches it too. Its name is `imagegen::SEGMENT_MODEL`.
pub const SAM_SOURCE: Source = Source::HuggingFace {
    repo: "Comfy-Org/sam3.1",
    revision: "7bb8374780a725b4353ed31f3a9395c9742b5621",
    files: &[HubFile {
        path: "checkpoints/sam3.1_multiplex_fp16.safetensors",
        sha256: "9ba99c92703c2e8b4f47de2d34a539bb8e18923049e238b780d70dbe6368eb03",
        bytes: 1_745_546_848,
    }],
};

/// The image slot on a Mac (the owner, 2026-10-13: bf16 by default, the
/// turbo bf16 on demand). MPS has no int8 kernels: comfy-kitchen emulates the
/// ConvRot file's every op, 3.1 s a step against bf16's 1.7-2.0, so the
/// int8 picture took ~128 s and the bf16 ~79 s warm (FEATURES-DESIGN §12.3).
/// The text encoder and VAE are the GB10's files; the encoder runs on the CPU
/// there, its float8 scales having no MPS type.
const IMAGE_MAC: &[Recommendation] = &[Recommendation {
    tier_gb: 128,
    memory: Memory::Unified {
        // The process's peak on a load from cold, the 14 GB file read and
        // cast; MPS allocations are not all counted in RSS, so it is a floor.
        peak: Peak::Measured {
            mb: 33_485,
            machine: MAC_M5,
            date: "2026-10-13",
        },
    },
    model: "Qwen-Image 2.1 bf16, in ComfyUI on MPS",
    counts: "the process's peak from cold, 32.7 GiB as RSS while the 14 GB file is read and cast; ~13.6 GB loaded on MPS and ~6 GiB RSS warm — MPS allocations are not all counted in RSS, so a floor",
    sources: &[Source::HuggingFace {
        repo: "Comfy-Org/Qwen-Image-2.1",
        revision: "df94239739eef7205973a145ffa6f441f7b64e84",
        files: &[
            HubFile {
                path: "diffusion_models/qwen_image_2.1_bf16.safetensors",
                sha256: "89f4158d066cc33906a199fca85634f766892dd78f49b6698dabf187ac86c4bc",
                bytes: 14_230_280_616,
            },
            HubFile {
                path: "text_encoders/qwen3vl_8b_w4a8.safetensors",
                sha256: "7754425e55e7bea2bfde4dde59a4cc236cb44e5ee9c215ea66ef8d47012824eb",
                bytes: 6_312_105_364,
            },
            HubFile {
                path: "vae/qwen_image_2.1_vae_bf16.safetensors",
                sha256: "bb21f7473051e1ac368515dd3f2e15cd44d7a11748ee8823e1ddca3e4876b7c9",
                bytes: 675_509_688,
            },
        ],
    }, SAM_SOURCE],
    excludes: Some("what a loaded server holds between pictures: there is no idle reset on a Mac, so ~13.6 GB on MPS and ~6 GiB RSS stay until `[image] unload_after_secs` sends /free, and what /free gives back on MPS is not measured; the CPU text encoder's own memory, not measured apart from the process; and SAM 3.1's load for an edit that segments: 2.5 GB on the GB10, not measured on a Mac, where the gate asks the GB10's 3 GiB on top of this row's figure for a call that may segment"),
}];

const MAC_M5: &str = "MacBook Pro (M5 Max)";

const QWEN36_FILES: &[HubFile] = &[
    HubFile {
        path: "Qwen3.6-35B-A3B-UD-Q4_K_M.gguf",
        sha256: "0b21525e972670ed59e1812e170b27c26355381f0656ecc4e25617ece7dac58b",
        bytes: 22_663_387_424,
    },
    HubFile {
        path: "mmproj-BF16.gguf",
        sha256: "da63cb47a76763c712393f8a017070188a304fa39f8aeea6edc629ed7b975cfa",
        bytes: 902_822_528,
    },
];
const QWEN36: &[Source] = &[Source::HuggingFace {
    repo: "unsloth/Qwen3.6-35B-A3B-MTP-GGUF",
    revision: "5bc3e238d916f48a861bac2f8a1990a0e9b7e98d",
    files: QWEN36_FILES,
}];
const QWEN36_MODEL: &str = "Qwen3.6-35B-A3B Q4_K_M, with its vision projector";

/// The arithmetic chat rows, in MiB from the pinned files themselves (the
/// MTP file is larger than the ~20.7 GB generic figure on the page), plus
/// the KV cache at 22.0 KiB per token (`LLAMA-SERVER.md`, §What the KV
/// cache actually costs) — every term binary, so nothing mixes bases.
pub(crate) const QWEN36_FILES_MB: u32 =
    ((QWEN36_FILES[0].bytes + QWEN36_FILES[1].bytes) / 1_048_576) as u32;
/// `slots` adds each slot's ~64 MiB of recurrent (SSM) state, the
/// constant-size part of the cache beside the per-token figure.
const fn qwen36_with_cache_mb(tokens: u32, slots: u32) -> u32 {
    QWEN36_FILES_MB + tokens / 1024 * 22 + 64 * slots
}

/// How the chat model is served at a tier: the context the router gives it
/// (`ctx-size`, divided across `parallel` slots) and the host prompt cache.
/// One table, read by the rows' memory arithmetic and by the router's preset
/// (`router_unit`), so the figure the plan prices and the server that runs
/// are the same configuration — the prompt cache named beside the figure
/// rather than in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ChatGeometry {
    pub tier_gb: u32,
    /// `ctx-size`: every slot's window together.
    pub ctx: u32,
    /// `parallel`: the slots `ctx` is divided across.
    pub slots: u32,
    /// `cache-ram`, MiB: the router's host prompt cache. 16 GiB is what the
    /// GB10 runs; the smaller tiers' figures are halved per step down, chosen
    /// rather than measured. It is a cap the cache grows to, not a resident
    /// cost, so it is left out of the priced peak — and each row's `excludes`
    /// says how large it may grow, held to this figure by a test.
    pub cache_ram_mb: u32,
}

/// The GB10's geometry: a million tokens across four slots.
const CHAT_128: ChatGeometry = ChatGeometry {
    tier_gb: 128,
    ctx: 1_048_576,
    slots: 4,
    cache_ram_mb: 16_384,
};
/// One 256k slot.
const CHAT_64: ChatGeometry = ChatGeometry {
    tier_gb: 64,
    ctx: 262_144,
    slots: 1,
    cache_ram_mb: 8_192,
};
/// One 128k slot.
const CHAT_32: ChatGeometry = ChatGeometry {
    tier_gb: 32,
    ctx: 131_072,
    slots: 1,
    cache_ram_mb: 4_096,
};

pub const CHAT_GEOMETRY: &[ChatGeometry] = &[CHAT_128, CHAT_64, CHAT_32];

/// The chat geometry for a tier.
pub fn chat_geometry(tier_gb: u32) -> Option<ChatGeometry> {
    CHAT_GEOMETRY.iter().copied().find(|g| g.tier_gb == tier_gb)
}

const fn geometry_mb(g: ChatGeometry) -> u32 {
    qwen36_with_cache_mb(g.ctx, g.slots)
}

/// The name a new install's embeddings server serves its model under (the
/// launcher's `--alias`), the width of the vectors it returns, and the
/// characters the graph sends it per passage: the embedder catalog's default
/// (`embedder::DEFAULT`). What a reader of those vectors, the graph server,
/// must be told when its entry is first written (`feature::GRAPH_EMBED_ENV`);
/// a machine that switches later is told by `mecha embedder use`. Strings,
/// because they ride in an environment, held to the entry by
/// `the_embedder_s_width_follows_its_pin`.
pub const EMBED_ALIAS: &str = crate::embedder::DEFAULT.alias;
pub const EMBED_DIMS: &str = "768";
pub const EMBED_GRAPH_MAX_CHARS: &str = "8000";

/// The default's text model; its picture half is fetched only for image
/// learning, so it is not in what every install downloads.
const EMBED_SOURCES: &[Source] = &[Source::HuggingFace {
    repo: crate::embedder::DEFAULT.repo,
    revision: crate::embedder::DEFAULT.revision,
    files: &[crate::embedder::DEFAULT.weights],
}];
const OCR_SOURCES: &[Source] = &[Source::HuggingFace {
    repo: "PaddlePaddle/PaddleOCR-VL-1.6-GGUF",
    revision: "511b09642bb324401f15f97cc23bc67e8f0a291d",
    files: &[
        HubFile {
            path: "PaddleOCR-VL-1.6-GGUF.gguf",
            sha256: "f3ae46ec885050acf4b3d31944431e1fd90d50664fb09126af4a3c050ba14ee8",
            bytes: 935_769_056,
        },
        HubFile {
            path: "PaddleOCR-VL-1.6-GGUF-mmproj.gguf",
            sha256: "204d757d7610d9b3faab10d506d69e5b244e32bf765e2bab2d0167e65e0a058a",
            bytes: 881_770_560,
        },
    ],
}];

/// The speech slot's published files: the converted model and the codec
/// (`speech_unit`, step 7f).
const TTS_SOURCES: &[Source] = &[Source::HuggingFace {
    repo: crate::speech_unit::WEIGHTS_REPO,
    revision: crate::speech_unit::WEIGHTS_REVISION,
    files: &[
        HubFile {
            path: "breeze-tts2-Q6_K.gguf",
            sha256: "7fd2c236a959285ba4faff226a3500e61ad492a7cc2cc3d9716bf0ccf0b324c1",
            bytes: 2_825_553_728,
        },
        HubFile {
            path: "qwen-tokenizer-12hz-BF16.gguf",
            sha256: "cc04d7352ff4cb339435cdccf59cf38e6e92f3cf789bc94a6a1b467093bafa18",
            bytes: 358_980_384,
        },
    ],
}];

/// The registry. Order is the page's row order.
pub const SLOTS: &[Slot] = &[
    Slot {
        id: "chat",
        label: "chat",
        needed_by: &[],
        runs_on: RunsOn::Gpu,
        residency: Residency::Resident,
        mac_rows: &[],
        rows: &[
            // The pinned files and four 262k slots' cache, as the router
            // runs it. No reading of this file exists yet: on 2026-10-02 the
            // router's uncensored arm of the same base (HauhauCS Q4_K_M) read
            // 42,461 MiB on the GPU before #516 grafted an MTP head onto it
            // and 45,747 MiB after, which brackets this figure.
            Recommendation {
                tier_gb: 128,
                memory: Memory::Unified {
                    peak: Peak::Arithmetic { mb: geometry_mb(CHAT_128) },
                },
                model: QWEN36_MODEL,
                counts: "the pinned files and four 262k slots' cache; an uncensored build of the same base read 41.5 GiB on the GB10 before its MTP graft and 44.7 after",
                sources: QWEN36,
                excludes: Some(
                    "the chat server's process memory, and the router's prompt cache (`cache-ram`, up to 16 GiB)",
                ),
            },
            Recommendation {
                tier_gb: 128,
                memory: Memory::Discrete {
                    gpu: Peak::Arithmetic { mb: geometry_mb(CHAT_128) },
                    host: Peak::Unmeasured,
                },
                model: QWEN36_MODEL,
                counts: "the pinned files and four 262k slots' cache, on the card",
                sources: QWEN36,
                excludes: Some("the router's prompt cache (`cache-ram`, up to 16 GiB)"),
            },
            // The pinned files and one 262,144-token slot's cache.
            Recommendation {
                tier_gb: 64,
                memory: Memory::Unified { peak: Peak::Arithmetic { mb: geometry_mb(CHAT_64) } },
                model: QWEN36_MODEL,
                counts: "weights, one 256k slot's cache and the projector",
                sources: QWEN36,
                excludes: Some("the chat server's process memory, and the router's prompt cache (`cache-ram`, up to 8 GiB)"),
            },
            Recommendation {
                tier_gb: 64,
                memory: Memory::Discrete {
                    gpu: Peak::Arithmetic { mb: geometry_mb(CHAT_64) },
                    host: Peak::Unmeasured,
                },
                model: QWEN36_MODEL,
                counts: "weights, one 256k slot's cache and the projector",
                sources: QWEN36,
                excludes: Some("the router's prompt cache (`cache-ram`, up to 8 GiB)"),
            },
            // The pinned files and a 131,072-token cache.
            Recommendation {
                tier_gb: 32,
                memory: Memory::Unified { peak: Peak::Arithmetic { mb: geometry_mb(CHAT_32) } },
                model: QWEN36_MODEL,
                counts: "weights, a 128k cache and the projector",
                sources: QWEN36,
                excludes: Some("the chat server's process memory, and the router's prompt cache (`cache-ram`, up to 4 GiB)"),
            },
            Recommendation {
                tier_gb: 32,
                memory: Memory::Discrete {
                    gpu: Peak::Arithmetic { mb: geometry_mb(CHAT_32) },
                    host: Peak::Unmeasured,
                },
                model: QWEN36_MODEL,
                counts: "weights, a 128k cache and the projector",
                sources: QWEN36,
                excludes: Some("the router's prompt cache (`cache-ram`, up to 4 GiB)"),
            },
            // No 16 GB row: the page names a class of model there (an 8B or a
            // 14B at Q4), not one anybody here has pinned or run.
        ],
    },
    Slot {
        id: "embeddings",
        label: "embeddings",
        needed_by: &[
            Feature::Graph,
            Feature::Documents,
            Feature::Personas,
            Feature::Recall,
        ],
        runs_on: RunsOn::Gpu,
        residency: Residency::OnDemand,
        mac_rows: &[],
        rows: &[Recommendation {
            tier_gb: 128,
            memory: Memory::Unified {
                // 1,652 MiB GPU + 1,419 MiB process, read together after
                // embedding 3,000 passages at the catalog's flags (text only:
                // the picture half is loaded for image learning alone).
                peak: Peak::Measured { mb: 3_071, machine: GB10, date: "2026-12-11" },
            },
            model: "embeddinggemma-2 BF16, 8k context",
            counts: "loaded: GPU and process memory",
            sources: EMBED_SOURCES,
            excludes: None,
        },
        // The GB10's two readings, kept apart for a card: arithmetic there.
        Recommendation {
            tier_gb: 128,
            memory: Memory::Discrete {
                gpu: Peak::Arithmetic { mb: 1_652 },
                host: Peak::Arithmetic { mb: 1_419 },
            },
            model: "embeddinggemma-2 BF16, 8k context",
            counts: "the GB10's GPU and process readings, carried to a card",
            sources: EMBED_SOURCES,
            excludes: None,
        }],
    },
    Slot {
        id: "ocr",
        label: "OCR",
        needed_by: &[Feature::Ocr],
        runs_on: RunsOn::Gpu,
        residency: Residency::OnDemand,
        mac_rows: &[],
        rows: &[Recommendation {
            tier_gb: 128,
            memory: Memory::Unified {
                // 2,641 MiB GPU + 888 MiB process, read together.
                peak: Peak::Measured { mb: 3_529, machine: GB10, date: "2026-10-02" },
            },
            model: "PaddleOCR-VL 1.6 (GGUF and projector)",
            counts: "loaded: GPU and process memory",
            sources: OCR_SOURCES,
            excludes: None,
        },
        // The GB10's two readings, kept apart for a card: arithmetic there.
        Recommendation {
            tier_gb: 128,
            memory: Memory::Discrete {
                gpu: Peak::Arithmetic { mb: 2_641 },
                host: Peak::Arithmetic { mb: 888 },
            },
            model: "PaddleOCR-VL 1.6 (GGUF and projector)",
            counts: "the GB10's GPU and process readings, carried to a card",
            sources: OCR_SOURCES,
            excludes: None,
        }],
    },
    Slot {
        id: "layout",
        label: "layout",
        needed_by: &[Feature::Layout],
        runs_on: RunsOn::Cpu,
        residency: Residency::PerRequest,
        mac_rows: &[],
        rows: &[Recommendation {
            tier_gb: 128,
            memory: Memory::Unified {
                // Recorded as "1.1 GB" peak RSS, base unstated; read as GiB.
                peak: Peak::Measured { mb: 1_126, machine: GB10, date: "2026-09-29" },
            },
            model: "PP-DocLayoutV3 (ONNX)",
            counts: "peak process memory",
            sources: &[Source::HuggingFace {
                repo: "PaddlePaddle/PP-DocLayoutV3_onnx",
                revision: "46bbdf188bb0a772c08aed74882ce7e51a8f1ea6",
                files: &[HubFile {
                    path: "inference.onnx",
                    sha256: "45bf71750b00739a41fc209f132eb104a4d6b5bb29483c9078164d8b87cf28ba",
                    bytes: 130_502_049,
                }],
            }],
            excludes: None,
        }],
    },
    Slot {
        id: "image",
        label: "image generation",
        needed_by: &[Feature::Image],
        runs_on: RunsOn::Gpu,
        residency: Residency::ReleasedOnIdle,
        mac_rows: IMAGE_MAC,
        rows: &[Recommendation {
            tier_gb: 128,
            memory: Memory::Unified {
                // ~1.1 GiB after the idle reset + ~19.2 GiB for a load from
                // cold: the Q4's 18.5 (2026-10-02), plus the ~0.7 the int8
                // ConvRot file measured above the Q4, same method, same
                // pictures (2026-10-04); + 2,528 MB for SAM 3.1, which an
                // edit that segments loads beside it, its cold load measured
                // in ComfyUI's own process above a freed server (2026-10-16).
                peak: Peak::Arithmetic { mb: 23_318 },
            },
            model: "Qwen-Image 2.1 int8 ConvRot, in ComfyUI",
            counts: "peak, a picture from cold: ~1.1 idle after the reset and ~19.2 to load, + ~2.5 for SAM 3.1 when an edit segments (measured 2026-10-16; ~1.9 of it stays loaded); ~15.8 warm, ~14.4 loaded and idle (the Q4's measured figures, carried up by what the int8 file measured above it on 2026-10-04: ~0.7 from cold, ~0.8 warm)",
            sources: &[Source::HuggingFace {
                repo: "Comfy-Org/Qwen-Image-2.1",
                revision: "cb504a4090723e43f17ad01cec0359490e2de613",
                files: &[
                    HubFile {
                        path: "diffusion_models/qwen_image_2.1_int8_convrot.safetensors",
                        sha256: "cb74113cb03faecd79611b01fd7fd642f0aa60d6f0b95086abee214d75eaa57d",
                        bytes: 7_256_783_064,
                    },
                    HubFile {
                        path: "text_encoders/qwen3vl_8b_w4a8.safetensors",
                        sha256: "7754425e55e7bea2bfde4dde59a4cc236cb44e5ee9c215ea66ef8d47012824eb",
                        bytes: 6_312_105_364,
                    },
                    HubFile {
                        path: "vae/qwen_image_2.1_vae_bf16.safetensors",
                        sha256: "bb21f7473051e1ac368515dd3f2e15cd44d7a11748ee8823e1ddca3e4876b7c9",
                        bytes: 675_509_688,
                    },
                ],
            }, SAM_SOURCE],
            excludes: Some(
                "from the resident sum, the ~1.1 GiB ComfyUI holds between pictures after the idle reset",
            ),
        }],
    },
    Slot {
        id: "stt",
        label: "speech to text",
        needed_by: &[Feature::Voice],
        runs_on: RunsOn::Cpu,
        residency: Residency::Resident,
        mac_rows: &[],
        rows: &[Recommendation {
            tier_gb: 128,
            memory: Memory::Unified {
                peak: Peak::Measured { mb: 685, machine: GB10, date: "2026-10-02" },
            },
            model: "Parakeet TDT 0.6B v3 int8",
            counts: "process memory",
            sources: &[Source::ReleaseAsset {
                repo: "k2-fsa/sherpa-onnx",
                tag: "asr-models",
                asset: "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2",
                sha256: "5793d0fd397c5778d2cf2126994d58e9d56b1be7c04d13c7a15bb1b4eafb16bf",
                bytes: 487_170_055,
            }],
            excludes: None,
        }],
    },
    Slot {
        id: "tts",
        label: "speech",
        needed_by: &[Feature::Voice],
        runs_on: RunsOn::Gpu,
        residency: Residency::Resident,
        mac_rows: &[],
        rows: &[
            Recommendation {
                tier_gb: 128,
                memory: Memory::Unified {
                    // The peak while speaking one sentence through the
                    // adapter: 3,994 MiB GPU (fixed from load) + 155 MiB
                    // engine + 36 MiB adapter process, read together. At rest
                    // it is 4,062. Chatterbox, the default before, was 8,018.
                    peak: Peak::Measured { mb: 4_185, machine: GB10, date: "2026-10-03" },
                },
                model: "Breeze TTS 2 Q6_K, in qwentts.cpp",
                counts: "peak while speaking: GPU memory and the server's and adapter's process memory",
                // Converted from BreezeBlue/Breeze-TTS-2 (non-commercial
                // weights) into qwentts.cpp's GGUF and published for the
                // installer (step 7f, 2026-10-11). Q6_K is the owner's
                // default (VOICE-BREEZE-DESIGN §6, 2026-10-03) and what the
                // live server runs; Q5_K_M, the fallback, is published beside
                // it (review of #649).
                sources: TTS_SOURCES,
                excludes: None,
            },
            // The GB10's readings, kept apart for a card: arithmetic there.
            Recommendation {
                tier_gb: 128,
                memory: Memory::Discrete {
                    gpu: Peak::Arithmetic { mb: 3_994 },
                    host: Peak::Arithmetic { mb: 191 },
                },
                model: "Breeze TTS 2 Q6_K, in qwentts.cpp",
                counts: "the GB10's GPU and process readings, carried to a card",
                sources: TTS_SOURCES,
                excludes: None,
            },
        ],
    },
    Slot {
        id: "turn",
        label: "turn detection",
        needed_by: &[Feature::Voice],
        runs_on: RunsOn::Cpu,
        residency: Residency::Resident,
        mac_rows: &[],
        rows: &[Recommendation {
            tier_gb: 128,
            memory: Memory::Unified {
                peak: Peak::Measured { mb: 465, machine: GB10, date: "2026-10-02" },
            },
            model: "Silero VAD and smart-turn v3, in the voice worker",
            counts: "the worker's process memory",
            // Both models ship inside the pipecat wheel (step 7d's lock).
            sources: &[],
            excludes: None,
        }],
    },
];

const TIERS: [u32; 4] = [16, 32, 64, 128];

fn gib_figure(mb: u32) -> String {
    format!("{:.1}", mb as f64 / 1024.0)
}

/// `hardware.md`'s *Beside the chat model* table, generated from the 128 GB
/// unified rows — the page holds this text verbatim, and a test fails when
/// it does not.
pub fn beside_table() -> String {
    let mut out = String::from(
        "| Feature | Model | Runs on | How it holds memory | Cost on the GB10 (GiB) | What it counts | Evidence |\n\
         |---|---|---|---|---|---|---|\n",
    );
    for s in SLOTS {
        let Some(r) = s
            .rows
            .iter()
            .find(|r| r.tier_gb == 128 && matches!(r.memory, Memory::Unified { .. }))
        else {
            continue;
        };
        let Memory::Unified { peak } = r.memory else {
            unreachable!()
        };
        let who = if s.needed_by.is_empty() {
            "every feature".to_string()
        } else {
            s.needed_by
                .iter()
                .map(|f| format!("`{}`", f.id()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (cost, evidence) = match peak {
            Peak::Measured { mb, date, .. } => (gib_figure(mb), format!("Measured {date}")),
            Peak::Arithmetic { mb } => (format!("~{}", gib_figure(mb)), "Arithmetic".to_string()),
            Peak::Unmeasured => ("—".to_string(), "Unmeasured".to_string()),
        };
        let counts = match r.excludes {
            Some(x) => format!("{}; not counted: {}", r.counts, x),
            None => r.counts.to_string(),
        };
        out.push_str(&format!(
            "| {} — {who} | {} | {} | {} | {cost} | {counts} | {evidence} |\n",
            s.label,
            r.model,
            s.runs_on.word(),
            s.residency.word(),
        ));
    }
    out
}

/// The machine's memory, as the probe reads it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum Machine {
    /// One pool (a GB10, a Mac, or a computer with no card the probe can
    /// read). `gpu_unread` says the last case: a card may exist that only
    /// `nvidia-smi` could have described.
    Unified { total_mb: u64, gpu_unread: bool },
    /// `gpu_mb` is the **largest single card**, not the cards' sum: a model
    /// that must sit on one device (ComfyUI, the embeddings and OCR servers)
    /// cannot split across two, so two 24 GiB cards are not a 48 GiB tier.
    Discrete {
        gpu_mb: u64,
        cards: u32,
        host_mb: u64,
    },
}

impl Machine {
    /// The memory the tier is read from: the pool, or the card.
    fn tier_mb(&self) -> u64 {
        match self {
            Machine::Unified { total_mb, .. } => *total_mb,
            Machine::Discrete { gpu_mb, .. } => *gpu_mb,
        }
    }

    /// The largest tier the memory reaches, in decimal GB as sold — a GB10's
    /// 121.7 GiB is 130.7 GB, the 128 GB tier; a 24 GiB card is the 16 GB
    /// tier (a card between tiers takes the row at or below it).
    pub fn tier_gb(&self) -> Option<u32> {
        let bytes = self.tier_mb() * 1_048_576;
        TIERS
            .iter()
            .rev()
            .copied()
            .find(|t| bytes >= *t as u64 * 1_000_000_000)
    }

    /// Read without starting anything: `/proc/meminfo` or `sysctl`, and
    /// `nvidia-smi`'s total per card (`[N/A]` on a unified GB10).
    pub fn read() -> anyhow::Result<Machine> {
        let host_mb = host_total_mb()?;
        let gpu = nvidia_total_mb();
        Ok(match gpu {
            GpuRead::Cards(cards) => Machine::Discrete {
                gpu_mb: cards.iter().copied().max().unwrap_or(0),
                cards: cards.len() as u32,
                host_mb,
            },
            GpuRead::Unified => Machine::Unified {
                total_mb: host_mb,
                gpu_unread: false,
            },
            GpuRead::None => Machine::Unified {
                total_mb: host_mb,
                gpu_unread: !cfg!(target_os = "macos"),
            },
        })
    }
}

enum GpuRead {
    /// Each card's memory, in MiB.
    Cards(Vec<u64>),
    Unified,
    None,
}

fn nvidia_total_mb() -> GpuRead {
    match nvidia_smi("memory.total") {
        Some(text) => parse_nvidia_total(&text),
        None => GpuRead::None,
    }
}

/// One `nvidia-smi --query-gpu=<field>` reading, or `None` when it is not
/// there, fails, or outlives `system::source::FORK_TIMEOUT` — killed rather
/// than waited on. The engine's driver read (`engine::read_nvidia`) shares
/// it; the bounded runner is `mecha system`'s, so there is one.
pub(crate) fn nvidia_smi(field: &str) -> Option<String> {
    use crate::system::source;
    source::nvidia_smi(&format!("--query-gpu={field}"), source::FORK_TIMEOUT).out()
}

fn parse_nvidia_total(text: &str) -> GpuRead {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return GpuRead::None;
    }
    // The GB10 answers `[N/A]`: its GPU has no memory of its own. Only when
    // every card says so is the machine one pool; a card that reports its
    // memory beside one that does not is still a card.
    // Anything else unparseable (`[Insufficient Permissions]`, `[Unknown
    // Error]`) is a reading not got, never a claim about the memory's shape.
    let cards: Vec<u64> = lines.iter().filter_map(|l| l.parse().ok()).collect();
    if !cards.is_empty() {
        GpuRead::Cards(cards)
    } else if lines.iter().all(|l| *l == "[N/A]") {
        GpuRead::Unified
    } else {
        GpuRead::None
    }
}

/// The machine's memory in MB, through `mecha system` (`memory.total`):
/// `/proc/meminfo` here, `sysctl hw.memsize` on macOS.
fn host_total_mb() -> anyhow::Result<u64> {
    match crate::system::Reader::new().now(crate::system::Measurement::MemoryTotal) {
        crate::system::Reading::Observed { value } => Ok(value as u64 / 1_048_576),
        crate::system::Reading::Unread { why } => anyhow::bail!("{why}"),
        crate::system::Reading::NotHere => {
            anyhow::bail!("this machine's memory total is not readable here")
        }
    }
}

/// llmfit's endpoints (≤60 % Perfect, >98 % Too Tight); the band between is
/// mecha's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Band {
    Comfortable,
    Fits,
    Tight,
    TooTight,
}

impl Band {
    pub fn of(used_mb: u64, total_mb: u64) -> Band {
        let r = used_mb as f64 / total_mb.max(1) as f64;
        if r <= 0.60 {
            Band::Comfortable
        } else if r <= 0.85 {
            Band::Fits
        } else if r <= 0.98 {
            Band::Tight
        } else {
            Band::TooTight
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Band::Comfortable => "comfortable",
            Band::Fits => "fits",
            Band::Tight => "tight",
            Band::TooTight => "too tight",
        }
    }
}

/// One slot's line in the probe.
#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub slot: &'static str,
    pub label: &'static str,
    pub model: Option<&'static str>,
    pub residency: Residency,
    /// GPU pool (unified: the one pool).
    pub gpu: Peak,
    /// Host pool; `None` on a unified machine.
    pub host: Option<Peak>,
    /// The figure is the row for this tier and shape (`true`), or carried
    /// from another machine's row (`false`, and its evidence is arithmetic).
    pub own_row: bool,
    pub excludes: Option<&'static str>,
}

/// One pool's sum: `None` when any figure in it is unmeasured.
#[derive(Debug, Clone, Serialize)]
pub struct Sum {
    pub total_mb: u64,
    pub resident_mb: Option<u64>,
    pub loaded_mb: Option<u64>,
    pub band: Option<Band>,
    /// Beside a `None` sum, the known figures added up — a floor, never the
    /// sum — and the rows that are unmeasured, each for its own sum: the
    /// resident line names only resident rows.
    pub resident_floor: Floor,
    pub loaded_floor: Floor,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Floor {
    pub known_mb: u64,
    pub unknown: Vec<&'static str>,
}

impl Floor {
    fn take(&mut self, label: &'static str, p: &Peak) {
        match p.mb() {
            Some(mb) => self.known_mb += mb as u64,
            None => self.unknown.push(label),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Budget {
    pub machine: Machine,
    pub tier_gb: Option<u32>,
    pub lines: Vec<Line>,
    /// Unified: the pool. Discrete: the card.
    pub gpu: Sum,
    /// Discrete only.
    pub host: Option<Sum>,
    /// Named, never folded into a sum.
    pub not_counted: Vec<String>,
}

/// The slots a set of shown features needs: the chat model always, and each
/// other slot once if any feature that needs it is shown.
pub fn needed(shown: &[Feature]) -> Vec<&'static Slot> {
    SLOTS
        .iter()
        .filter(|s| s.needed_by.is_empty() || s.needed_by.iter().any(|f| shown.contains(f)))
        .collect()
}

/// The row a slot uses on this machine — its own for the tier and shape, or
/// the nearest one carried (`false`) — or none (the chat model below its
/// smallest tier). The probe's choice, for the install plan to share.
pub fn row_for(slot: &'static Slot, machine: &Machine) -> Option<(&'static Recommendation, bool)> {
    pick(slot, machine, machine.tier_gb())
}

/// [`row_for`] as a machine running `os` reads it.
pub fn row_for_os(
    slot: &'static Slot,
    machine: &Machine,
    os: &str,
) -> Option<(&'static Recommendation, bool)> {
    pick_on(slot, machine, machine.tier_gb(), os)
}

fn pick(
    slot: &'static Slot,
    machine: &Machine,
    tier: Option<u32>,
) -> Option<(&'static Recommendation, bool)> {
    pick_on(slot, machine, tier, std::env::consts::OS)
}

fn pick_on(
    slot: &'static Slot,
    machine: &Machine,
    tier: Option<u32>,
    os: &str,
) -> Option<(&'static Recommendation, bool)> {
    let rows = rows_on(slot, os);
    let discrete = matches!(machine, Machine::Discrete { .. });
    let shape_ok = |r: &Recommendation| matches!(r.memory, Memory::Discrete { .. }) == discrete;
    if let Some(t) = tier {
        if let Some(r) = rows.iter().find(|r| r.tier_gb == t && shape_ok(r)) {
            return Some((r, true));
        }
    }
    // No row of its own: the same model's nearest figure, carried — the
    // machine's shape first, then the nearest tier at or below this one,
    // else the smallest above. A chat model has rows per tier and gets none
    // below its smallest — the page names no model at 16 GB.
    if slot.needed_by.is_empty() {
        return None;
    }
    let same: Vec<&'static Recommendation> = rows.iter().filter(|r| shape_ok(r)).collect();
    let pool: Vec<&'static Recommendation> = if same.is_empty() {
        rows.iter().collect()
    } else {
        same
    };
    let t = tier.unwrap_or(0);
    pool.iter()
        .filter(|r| r.tier_gb <= t)
        .max_by_key(|r| r.tier_gb)
        .or_else(|| pool.iter().min_by_key(|r| r.tier_gb))
        .copied()
        .map(|r| (r, false))
}

fn add(acc: Option<u64>, p: &Peak) -> Option<u64> {
    Some(acc? + p.mb()? as u64)
}

/// What everything shown would hold, pool by pool (§6). A pool with an
/// unmeasured figure sums to `None` — per pool, never both.
pub fn budget(machine: Machine, shown: &[Feature]) -> Budget {
    let tier = machine.tier_gb();
    let mut lines = Vec::new();
    let mut not_counted = Vec::new();
    for slot in needed(shown) {
        let Some((r, own)) = pick(slot, &machine, tier) else {
            lines.push(Line {
                slot: slot.id,
                label: slot.label,
                model: None,
                residency: slot.residency,
                gpu: Peak::Unmeasured,
                host: matches!(machine, Machine::Discrete { .. }).then_some(Peak::Unmeasured),
                own_row: false,
                excludes: None,
            });
            continue;
        };
        let (gpu, host) = match (machine, r.memory) {
            (Machine::Unified { .. }, Memory::Unified { peak }) => (peak, None),
            (Machine::Unified { .. }, Memory::Discrete { gpu, host }) => {
                // Both pools are one here.
                let p = match (gpu.mb(), host.mb()) {
                    (Some(g), Some(h)) => Peak::Arithmetic { mb: g + h },
                    _ => Peak::Unmeasured,
                };
                (p, None)
            }
            (Machine::Discrete { .. }, Memory::Discrete { gpu, host }) => (gpu, Some(host)),
            // A unified figure on a card: placed whole in the pool it runs
            // on, which is arithmetic until somebody measures the split.
            // A one-pool figure on a card, with no split recorded: the whole
            // figure goes to the pool the model runs on, and the other pool's
            // share is unmeasured — never a zero, since a GPU server's figure
            // may hold process memory too. A CPU model holds no card memory:
            // that zero is a fact of where it runs, not an estimate.
            (Machine::Discrete { .. }, Memory::Unified { peak }) => match slot.runs_on {
                RunsOn::Gpu => (peak.carried(), Some(Peak::Unmeasured)),
                RunsOn::Cpu => (Peak::Arithmetic { mb: 0 }, Some(peak.carried())),
            },
        };
        let (gpu, host) = if own {
            (gpu, host)
        } else {
            (gpu.carried(), host.map(|h| h.carried()))
        };
        if let Some(x) = r.excludes {
            not_counted.push(format!("{}: {x}", slot.label));
        }
        lines.push(Line {
            slot: slot.id,
            label: slot.label,
            model: Some(r.model),
            residency: slot.residency,
            gpu,
            host,
            own_row: own,
            excludes: r.excludes,
        });
    }
    let sum = |total_mb: u64, pick: &dyn Fn(&Line) -> Option<Peak>| {
        let mut resident = Some(0u64);
        let mut loaded = Some(0u64);
        let mut resident_floor = Floor::default();
        let mut loaded_floor = Floor::default();
        for l in &lines {
            let Some(p) = pick(l) else { continue };
            loaded = add(loaded, &p);
            loaded_floor.take(l.label, &p);
            if l.residency == Residency::Resident {
                resident = add(resident, &p);
                resident_floor.take(l.label, &p);
            }
        }
        Sum {
            total_mb,
            resident_mb: resident,
            loaded_mb: loaded,
            band: loaded.map(|l| Band::of(l, total_mb)),
            resident_floor,
            loaded_floor,
        }
    };
    let (gpu, host) = match machine {
        Machine::Unified { total_mb, .. } => (sum(total_mb, &|l: &Line| Some(l.gpu)), None),
        Machine::Discrete {
            gpu_mb, host_mb, ..
        } => (
            sum(gpu_mb, &|l: &Line| Some(l.gpu)),
            Some(sum(host_mb, &|l: &Line| l.host)),
        ),
    };
    Budget {
        machine,
        tier_gb: tier,
        lines,
        gpu,
        host,
        not_counted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the graph is told is the default entry's: its alias, its
    /// measured width and its passage cap, so a change of default fails here
    /// until the strings are changed with it (review of #698).
    #[test]
    fn the_embedder_s_width_follows_its_pin() {
        let d = crate::embedder::DEFAULT;
        let Source::HuggingFace { files, repo, .. } = &EMBED_SOURCES[0] else {
            panic!("the embedder is a hub file")
        };
        assert_eq!(EMBED_SOURCES.len(), 1);
        assert_eq!((*repo, files[0]), (d.repo, d.weights));
        assert_eq!(EMBED_ALIAS, d.alias);
        assert_eq!(
            EMBED_DIMS,
            d.dims.to_string(),
            "the default's measured width"
        );
        assert_eq!(
            Some(EMBED_GRAPH_MAX_CHARS.parse::<usize>().unwrap()),
            d.graph_max_chars
        );
    }

    fn is_hex(s: &str, len: usize) -> bool {
        s.len() == len
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    }

    /// The page and the registry are one table (§6: "generated from the rows,
    /// or checked against them"). On failure, paste the printed table over
    /// the page's.
    #[test]
    fn the_hardware_page_holds_the_registry_table() {
        let page = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../website/docs/getting-started/hardware.md");
        let text = std::fs::read_to_string(&page).unwrap();
        let table = beside_table();
        assert!(
            text.contains(&table),
            "hardware.md's *Beside the chat model* table is not the registry's — replace it with:\n\n{table}"
        );
    }

    /// Every pin is a pin: a 64-hex sha256 (or a 40-hex revision), and a
    /// size, so §10.2's plan can sum a download and 7a can verify one.
    #[test]
    fn every_source_is_pinned_and_sized() {
        for s in SLOTS {
            for r in s.rows.iter().chain(s.mac_rows) {
                for src in r.sources {
                    assert!(src.bytes() > 0, "{}: a source with no size", s.id);
                    match src {
                        Source::ReleaseAsset { sha256, .. } => {
                            assert!(is_hex(sha256, 64), "{}", s.id)
                        }
                        Source::GitCommit { commit, .. } => assert!(is_hex(commit, 40), "{}", s.id),
                        Source::HuggingFace {
                            revision, files, ..
                        } => {
                            assert!(is_hex(revision, 40), "{}: revision", s.id);
                            assert!(!files.is_empty(), "{}: a repository with no files", s.id);
                            for f in *files {
                                assert!(is_hex(f.sha256, 64), "{}: {}", s.id, f.path);
                                assert!(f.bytes > 0, "{}: {}", s.id, f.path);
                            }
                        }
                        Source::PythonLock { lock, .. } => assert!(!lock.is_empty(), "{}", s.id),
                    }
                }
            }
        }
    }

    /// Every slot has the GB10 row the page is generated from, a unique id,
    /// and rows only at the page's tiers.
    #[test]
    fn every_slot_has_its_gb10_row_and_real_features() {
        let mut ids = std::collections::HashSet::new();
        for s in SLOTS {
            assert!(ids.insert(s.id), "two slots named {}", s.id);
            assert!(
                s.rows
                    .iter()
                    .any(|r| r.tier_gb == 128 && matches!(r.memory, Memory::Unified { .. })),
                "{} has no 128 GB unified row",
                s.id
            );
            for r in s.rows.iter().chain(s.mac_rows) {
                assert!(TIERS.contains(&r.tier_gb), "{}: tier {}", s.id, r.tier_gb);
            }
        }
    }

    #[test]
    fn the_tier_is_read_in_gb_as_sold() {
        // A GB10: 121.7 GiB of MemTotal is the 128 GB tier.
        let gb10 = Machine::Unified {
            total_mb: 124_610,
            gpu_unread: false,
        };
        assert_eq!(gb10.tier_gb(), Some(128));
        // A 24 GiB card takes the row below it.
        let card = Machine::Discrete {
            gpu_mb: 24_576,
            cards: 1,
            host_mb: 65_536,
        };
        assert_eq!(card.tier_gb(), Some(16));
        let small = Machine::Unified {
            total_mb: 8_192,
            gpu_unread: false,
        };
        assert_eq!(small.tier_gb(), None);
    }

    #[test]
    fn nvidia_smi_reads_cards_or_says_unified() {
        assert!(matches!(parse_nvidia_total("[N/A]\n"), GpuRead::Unified));
        assert!(matches!(
            parse_nvidia_total("[Insufficient Permissions]\n"),
            GpuRead::None
        ));
        assert!(matches!(
            parse_nvidia_total("[Unknown Error]\n"),
            GpuRead::None
        ));
        assert!(matches!(
            parse_nvidia_total("[N/A]\n24576\n"),
            GpuRead::Cards(ref c) if c == &[24_576]
        ));
        assert!(matches!(
            parse_nvidia_total("24576\n24576\n"),
            GpuRead::Cards(ref c) if c == &[24_576, 24_576]
        ));
        assert!(matches!(parse_nvidia_total(""), GpuRead::None));
    }

    /// A model several features need is counted once — and is counted
    /// whichever of them is the one that is on.
    #[test]
    fn a_shared_model_is_counted_once_whoever_needs_it() {
        let m = Machine::Unified {
            total_mb: 124_610,
            gpu_unread: false,
        };
        for shown in [
            &[Feature::Graph][..],
            &[Feature::Personas],
            &[Feature::Recall],
            &[Feature::Graph, Feature::Documents, Feature::Personas],
        ] {
            let b = budget(m, shown);
            assert_eq!(
                b.lines.iter().filter(|l| l.slot == "embeddings").count(),
                1,
                "{shown:?}"
            );
        }
        let none = budget(m, &[]);
        assert!(none.lines.iter().all(|l| l.slot == "chat"));
    }

    /// The GB10 with everything on: the resident sum is the resident rows,
    /// the loaded sum all of them, and what the figures leave out is named.
    #[test]
    fn the_gb10_sums_are_the_rows_and_name_what_they_leave_out() {
        let m = Machine::Unified {
            total_mb: 124_610,
            gpu_unread: false,
        };
        let b = budget(m, Feature::ALL);
        let resident: u64 = SLOTS
            .iter()
            .filter(|s| s.residency == Residency::Resident)
            .map(|s| {
                s.rows
                    .iter()
                    .find_map(|r| match r.memory {
                        Memory::Unified { peak } if r.tier_gb == 128 => peak.mb(),
                        _ => None,
                    })
                    .expect("a 128 GB unified row") as u64
            })
            .sum();
        assert_eq!(b.gpu.resident_mb, Some(resident));
        assert!(b.gpu.loaded_mb.unwrap() > resident);
        assert!(b.host.is_none());
        assert!(b.not_counted.iter().any(|n| n.contains("prompt cache")));
        assert!(b.lines.iter().all(|l| l.own_row || l.slot != "chat"));
    }

    /// §6: on a card, two sums against two totals, and a `null` is per pool —
    /// an unmeasured host figure nulls the host sum and leaves the GPU's.
    #[test]
    fn on_a_card_an_unmeasured_host_nulls_only_the_host_sum() {
        let m = Machine::Discrete {
            gpu_mb: 32_768,
            cards: 1,
            host_mb: 65_536,
        };
        let b = budget(m, &[Feature::Ocr]);
        assert_eq!(b.tier_gb, Some(32));
        assert!(b.gpu.loaded_mb.is_some(), "the GPU sum must stand");
        let host = b.host.unwrap();
        assert_eq!(
            host.loaded_mb, None,
            "the chat row's host figure is unmeasured"
        );
        assert_eq!(host.band, None);
        // OCR has no 32 GB card row: the 128 GB card row, carried — the
        // machine's shape first, so its measured split survives.
        let ocr = b.lines.iter().find(|l| l.slot == "ocr").unwrap();
        assert!(!ocr.own_row);
        assert_eq!(ocr.gpu, Peak::Arithmetic { mb: 2_641 });
        assert_eq!(ocr.host, Some(Peak::Arithmetic { mb: 888 }));
        assert_eq!(host.loaded_floor.unknown, vec!["chat"]);
        assert!(host.loaded_floor.known_mb >= 888);
    }

    /// A GPU model with no recorded split, on a card: the whole figure on
    /// the card and the host share unmeasured — never a zero, because a GPU
    /// server's figure may hold process memory too. A CPU model holds no
    /// card memory, and that zero is a fact, not an estimate.
    #[test]
    fn without_a_split_the_other_pool_is_unmeasured_not_zero() {
        let m = Machine::Discrete {
            gpu_mb: 65_536,
            cards: 1,
            host_mb: 131_072,
        };
        let b = budget(m, &[Feature::Image, Feature::Layout]);
        let image = b.lines.iter().find(|l| l.slot == "image").unwrap();
        assert!(matches!(image.gpu, Peak::Arithmetic { .. }));
        assert_eq!(image.host, Some(Peak::Unmeasured));
        let layout = b.lines.iter().find(|l| l.slot == "layout").unwrap();
        assert_eq!(layout.gpu, Peak::Arithmetic { mb: 0 });
        assert!(matches!(layout.host, Some(Peak::Arithmetic { .. })));
        assert!(b
            .host
            .unwrap()
            .loaded_floor
            .unknown
            .contains(&"image generation"));
    }

    /// The page names no chat model at 16 GB, so neither does the probe: the
    /// line is there, unmeasured, and the sum says it does not know.
    #[test]
    fn sixteen_gb_has_no_chat_row_and_the_sum_is_null() {
        let m = Machine::Unified {
            total_mb: 16_384,
            gpu_unread: false,
        };
        let b = budget(m, &[]);
        let chat = b.lines.iter().find(|l| l.slot == "chat").unwrap();
        assert_eq!(chat.model, None);
        assert_eq!(b.gpu.loaded_mb, None);
        assert_eq!(b.gpu.band, None);
        assert_eq!(b.gpu.loaded_floor.unknown, vec!["chat"]);
    }

    /// A 24 GiB card is the 16 GB tier — no chat row — yet the figures that
    /// are known still add up, as a floor beside the unknown sum.
    #[test]
    fn a_null_sum_still_reports_what_is_known() {
        let m = Machine::Discrete {
            gpu_mb: 24_576,
            cards: 1,
            host_mb: 65_536,
        };
        let b = budget(m, &[Feature::Graph, Feature::Image]);
        assert_eq!(b.gpu.loaded_mb, None);
        // The image figure is this system's row: a Mac reads its own
        // (bf16) row, having no discrete one, through `pick`'s fallback.
        let image = if std::env::consts::OS == "macos" {
            33_485
        } else {
            23_318
        };
        assert_eq!(b.gpu.loaded_floor.known_mb, 1_652 + image);
        // Each line's floor is its own: nothing resident is known here, and
        // image generation (released on idle) is not charged to it.
        assert_eq!(b.gpu.resident_floor.known_mb, 0);
        assert_eq!(b.gpu.resident_floor.unknown, vec!["chat"]);
    }

    /// A row's prose lands in markdown cells; a pipe would split a cell and
    /// break the generated table without the page test noticing why.
    #[test]
    fn no_row_prose_can_break_the_generated_table() {
        for s in SLOTS {
            assert!(
                !s.label.contains('|') && !s.label.contains('\n'),
                "{}",
                s.id
            );
            for r in s.rows.iter().chain(s.mac_rows) {
                for text in [r.model, r.counts, r.excludes.unwrap_or("")] {
                    assert!(
                        !text.contains('|') && !text.contains('\n'),
                        "{}: {text}",
                        s.id
                    );
                }
            }
        }
    }

    /// The arithmetic chat rows are the pinned files plus the cache, all in
    /// binary units: a 256k slot's cache is 5,632 MiB, never a decimal-GB
    /// figure converted.
    #[test]
    fn the_arithmetic_chat_rows_add_up_in_one_base() {
        assert_eq!(
            qwen36_with_cache_mb(262_144, 1) - QWEN36_FILES_MB,
            5_632 + 64
        );
        assert_eq!(
            qwen36_with_cache_mb(131_072, 1) - QWEN36_FILES_MB,
            2_816 + 64
        );
        assert_eq!(
            qwen36_with_cache_mb(1_048_576, 4) - QWEN36_FILES_MB,
            4 * (5_632 + 64)
        );
        assert_eq!(QWEN36_FILES_MB, 22_474);
    }

    /// The voice models follow the switch that runs them: `mecha
    /// voice-serve` needs only `voice`, so with the web app off — its parts
    /// blocked — the worker's models are still counted.
    #[test]
    fn voice_without_the_web_app_still_counts_its_models() {
        let ids: Vec<&str> = needed(&[Feature::Voice]).iter().map(|s| s.id).collect();
        for id in ["stt", "tts", "turn"] {
            assert!(ids.contains(&id), "{id} missing from {ids:?}");
        }
    }

    /// Two 24 GiB cards are two 24 GiB cards: the tier is read from the
    /// largest one, never their sum, so nothing is called fitting that no
    /// single card can hold.
    #[test]
    fn two_cards_are_read_by_the_largest_not_the_sum() {
        let m = Machine::Discrete {
            gpu_mb: 24_576,
            cards: 2,
            host_mb: 65_536,
        };
        assert_eq!(m.tier_gb(), Some(16));
    }

    #[test]
    fn bands_follow_llmfits_endpoints() {
        assert_eq!(Band::of(60, 100), Band::Comfortable);
        assert_eq!(Band::of(61, 100), Band::Fits);
        assert_eq!(Band::of(98, 100), Band::Tight);
        assert_eq!(Band::of(99, 100), Band::TooTight);
    }

    /// A Mac draws with the bf16 file (the owner's ruling, §12.3); every
    /// other system keeps the GB10's int8 row. The encoder and VAE are the
    /// same files either way, so a hub holds them once.
    #[test]
    fn a_mac_draws_with_the_bf16_image_model() {
        let slot = SLOTS.iter().find(|s| s.id == "image").unwrap();
        let m = Machine::Unified {
            total_mb: 131_072,
            gpu_unread: false,
        };
        let files = |os: &str| -> Vec<&'static str> {
            let (row, _) = row_for_os(slot, &m, os).unwrap();
            row.sources
                .iter()
                .flat_map(|s| match s {
                    Source::HuggingFace { files, .. } => files.iter().map(|f| f.path).collect(),
                    _ => Vec::new(),
                })
                .collect()
        };
        let mac = files("macos");
        let linux = files("linux");
        assert!(
            mac.contains(&"diffusion_models/qwen_image_2.1_bf16.safetensors"),
            "{mac:?}"
        );
        assert!(
            linux.contains(&"diffusion_models/qwen_image_2.1_int8_convrot.safetensors"),
            "{linux:?}"
        );
        assert_eq!(&mac[1..], &linux[1..], "the encoder and VAE are shared");
        // Every other slot reads the same on either system.
        for s in SLOTS.iter().filter(|s| s.id != "image") {
            assert!(s.mac_rows.is_empty(), "{}", s.id);
        }
    }
}
