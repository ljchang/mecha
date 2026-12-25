//! Read a signed-off legacy appraisal against its original audit bytes.
use super::*;
use crate::{
    memory::host_capture::{
        ArtifactCheck, ArtifactObservation, CheckVerdict, ConfirmedCriterion, ContentStatus,
        ExternalBinding, ExternalSourceGuard, SourceStatus,
    },
    message::Block,
    session::Record,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::PathBuf};
const AUTHORITY: &str = "mecha-synthetic-appraisal-v1";
const TRANSCRIPT_MAX: usize = 2 * 1024 * 1024;
const ARTIFACT_MAX: usize = 1024 * 1024;

fn strict_record(text: &str) -> Result<Record> {
    let value: crate::memory::UniqueValue = serde_json::from_str(text)?;
    Ok(serde_json::from_value(value.0)?)
}

// A program's printed output can contain memory read through nested host
// calls. This slice reconstructs direct native GoalMemory provenance only.
// Use the same refusal at admission and for bindings issued by older builds.
fn check_execution_record(record: &Record) -> Result<()> {
    let unsupported = match record {
        Record::Program { .. } => true,
        Record::Message(message) => message.content.iter().any(
            |block| matches!(block, Block::ToolUse { name, .. } if name == crate::tool::code::NAME),
        ),
        _ => false,
    };
    ensure!(!unsupported, "capture refused");
    Ok(())
}

// Run before SessionEvidence assembly: that seam loads native Program blobs
// from its legacy default store, which this explicit-input adapter must never
// discover for an unsupported execution format.
fn check_execution_text(text: &str) -> Result<()> {
    for line in text.lines() {
        check_execution_record(&strict_record(line)?)?;
    }
    Ok(())
}

/// One explicit, private host directory. It contains full audits, not reader data.
#[derive(Clone, Debug)]
pub(crate) struct LocalAuthority {
    root: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frozen {
    version: String,
    transcript: PathBuf,
    artifact: PathBuf,
    criterion: ConfirmedCriterion,
    expected_rows: Vec<BTreeMap<String, String>>,
    seed: String,
    session_id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HostAudit {
    version: String,
    confirmation: String,
    frozen_digest: String,
    prefix_digest: String,
    transcript: String,
    artifact_digest: Option<String>,
    artifact_verdict: CheckVerdict,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    artifact_evidence: Option<ArtifactObservation>,
    appraisal: crate::appraisal::Appraisal,
    joined: serde_json::Value,
    taint: Option<crate::agent::Taint>,
    origin: crate::learning::Origin,
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn safe<T>(result: Result<T>) -> Result<T> {
    result.map_err(|_| anyhow::anyhow!("host capture unavailable"))
}
fn pin_path(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "host capture unavailable");
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("host capture unavailable"))?;
    let name = path
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("host capture unavailable"))?;
    let canonical = fs::canonicalize(parent)?.join(name);
    if let Ok(metadata) = fs::symlink_metadata(&canonical) {
        ensure!(
            metadata.is_file() && !metadata.file_type().is_symlink(),
            "host capture unavailable"
        );
    }
    Ok(canonical)
}
impl LocalAuthority {
    pub fn create(root: &Path) -> Result<Self> {
        safe((|| {
            use std::os::unix::fs::DirBuilderExt;
            let root = pin_path(root)?;
            fs::DirBuilder::new().mode(0o700).create(&root)?;
            write_once(&root.join("authority"), AUTHORITY.as_bytes())?;
            Self::open(&root)
        })())
    }
    fn open(root: &Path) -> Result<Self> {
        safe((|| {
            let root = fs::canonicalize(root)?;
            ensure!(
                bounded_read(&root.join("authority"), 128)? == AUTHORITY.as_bytes(),
                "host capture unavailable"
            );
            Ok(Self { root })
        })())
    }
    fn file(&self, id: &str, suffix: &str) -> Result<PathBuf> {
        ensure!(is_digest(id), "host capture unavailable");
        Ok(self.root.join(format!("{id}.{suffix}")))
    }
    fn frozen(&self, id: &str) -> Result<(Frozen, Vec<u8>)> {
        let bytes = bounded_read(&self.file(id, "confirmation")?, TRANSCRIPT_MAX)?;
        ensure!(digest(&bytes) == id, "host capture unavailable");
        let frozen: Frozen = serde_json::from_slice(&bytes)?;
        ensure!(frozen.version == AUTHORITY, "host capture unavailable");
        Ok((frozen, bytes))
    }
    pub fn withdraw(&self, locator: &str) -> Result<()> {
        safe(write_once(&self.file(locator, "withdrawn")?, b"withdrawn"))
    }
    fn checked(&self, binding: &ExternalBinding) -> Result<bool> {
        ensure!(
            bounded_read(&self.root.join("authority"), 128)? == AUTHORITY.as_bytes(),
            "host capture unavailable"
        );
        ensure!(
            binding.authority == AUTHORITY
                && is_digest(&binding.locator)
                && is_digest(&binding.revision),
            "host capture unavailable"
        );
        match fs::symlink_metadata(self.file(&binding.locator, "withdrawn")?) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Ok(false),
        };
        let bytes = bounded_read(&self.file(&binding.locator, "audit")?, AUDIT_MAX)?;
        ensure!(
            digest(&bytes) == binding.revision,
            "host capture unavailable"
        );
        let audit: HostAudit = serde_json::from_slice(&bytes)?;
        let (frozen, frozen_bytes) = self.frozen(&audit.confirmation)?;
        ensure!(
            audit.version == AUTHORITY
                && audit.frozen_digest == digest(&frozen_bytes)
                && audit.prefix_digest == digest(audit.transcript.as_bytes()),
            "host capture unavailable"
        );
        ensure!(
            digest(serde_json::to_string(&(&audit.confirmation, &audit.prefix_digest))?.as_bytes())
                == binding.locator
                && audit.transcript.starts_with(&frozen.seed),
            "host capture unavailable"
        );
        let current = bounded_read(&frozen.transcript, TRANSCRIPT_MAX)?;
        ensure!(
            current.starts_with(audit.transcript.as_bytes()),
            "host capture unavailable"
        );
        // Older captures may predate the program refusal. Recheck the exact
        // authenticated pinned bytes; do not let an existing receipt bypass
        // the execution-format boundary. No appraisal or blob loading occurs.
        check_execution_text(&audit.transcript)?;
        // A matching byte prefix is insufficient: native late results,
        // failures and rewrites can amend the meaning of earlier records.
        // This slice certifies one completed range, so only cost summaries may
        // follow it; unsupported semantic appends conservatively withhold.
        let appended = std::str::from_utf8(&current[audit.transcript.len()..])?;
        ensure!(
            appended.is_empty() || appended.ends_with('\n'),
            "host capture unavailable"
        );
        for line in appended.lines() {
            ensure!(
                matches!(strict_record(line)?, Record::Summary { .. }),
                "host capture unavailable"
            );
        }
        let check = if let Some(observation) = audit.artifact_evidence {
            let current = artifact_observation(&frozen.artifact, &frozen.expected_rows);
            ensure!(current == observation, "host capture unavailable");
            ArtifactCheck {
                artifact_digest: current.artifact_digest,
                verdict: current.verdict,
            }
        } else {
            artifact_check(&frozen.artifact, &frozen.expected_rows)
        };
        ensure!(
            check.artifact_digest == audit.artifact_digest
                && check.verdict == audit.artifact_verdict,
            "host capture unavailable"
        );
        Ok(true)
    }
}
impl ExternalSourceGuard for LocalAuthority {
    fn check(&self, binding: &ExternalBinding) -> SourceStatus {
        match self.checked(binding) {
            Ok(true) => SourceStatus::Checked,
            Ok(false) => SourceStatus::Withheld,
            Err(_) => SourceStatus::Unavailable,
        }
    }
}
fn artifact_check(path: &Path, expected: &[BTreeMap<String, String>]) -> ArtifactCheck {
    match bounded_read(path, ARTIFACT_MAX) {
        Ok(bytes) => ArtifactCheck {
            artifact_digest: Some(digest(&bytes)),
            verdict: if serde_json::from_slice::<crate::memory::UniqueValue>(&bytes)
                .ok()
                .and_then(|value| {
                    serde_json::from_value::<Vec<BTreeMap<String, String>>>(value.0).ok()
                })
                .is_some_and(|actual| actual == expected)
            {
                CheckVerdict::Passed
            } else {
                CheckVerdict::Failed
            },
        },
        Err(error) => ArtifactCheck {
            artifact_digest: None,
            verdict: if matches!(
                error.kind(),
                std::io::ErrorKind::InvalidInput
                    | std::io::ErrorKind::InvalidData
                    | std::io::ErrorKind::PermissionDenied
            ) || error.raw_os_error() == Some(libc::ELOOP)
                || error.raw_os_error() == Some(libc::ENOTDIR)
            {
                CheckVerdict::Refused
            } else {
                CheckVerdict::Unavailable
            },
        },
    }
}

// One descriptor-safe read supplies both the checker and reader selection. A
// checker-limit overflow has no complete-file digest: its bytes were not read.
fn artifact_observation(path: &Path, expected: &[BTreeMap<String, String>]) -> ArtifactObservation {
    let read = (|| -> std::io::Result<Option<Vec<u8>>> {
        let file = open_nofollow(path, false)?;
        if file.metadata()?.len() > ARTIFACT_MAX as u64 {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        file.take((ARTIFACT_MAX + 1) as u64)
            .read_to_end(&mut bytes)?;
        Ok((bytes.len() <= ARTIFACT_MAX).then_some(bytes))
    })();
    match read {
        Ok(Some(bytes)) => {
            let verdict = if serde_json::from_slice::<crate::memory::UniqueValue>(&bytes)
                .ok()
                .and_then(|v| serde_json::from_value::<Vec<BTreeMap<String, String>>>(v.0).ok())
                .is_some_and(|actual| actual == expected)
            {
                CheckVerdict::Passed
            } else {
                CheckVerdict::Failed
            };
            let (content_status, artifact_text) = match std::str::from_utf8(&bytes) {
                Err(_) => (ContentStatus::NonUtf8, None),
                Ok(text) if bytes.len() <= 2048 => (ContentStatus::Complete, Some(text.to_owned())),
                Ok(_) => (ContentStatus::Oversized, None),
            };
            ArtifactObservation {
                content_status,
                artifact_text,
                artifact_digest: Some(digest(&bytes)),
                verdict,
            }
        }
        Ok(None) => ArtifactObservation {
            content_status: ContentStatus::Oversized,
            artifact_text: None,
            artifact_digest: None,
            verdict: CheckVerdict::Refused,
        },
        Err(error) => {
            let content_status =
                if matches!(error.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR))
                    || matches!(
                        error.kind(),
                        std::io::ErrorKind::InvalidInput
                            | std::io::ErrorKind::InvalidData
                            | std::io::ErrorKind::PermissionDenied
                    )
                {
                    ContentStatus::Refused
                } else if error.kind() == std::io::ErrorKind::NotFound {
                    ContentStatus::Missing
                } else {
                    ContentStatus::Unavailable
                };
            let verdict = if content_status == ContentStatus::Refused {
                CheckVerdict::Refused
            } else {
                CheckVerdict::Unavailable
            };
            ArtifactObservation {
                content_status,
                artifact_text: None,
                artifact_digest: None,
                verdict,
            }
        }
    }
}
