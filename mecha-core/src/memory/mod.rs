//! Session memory, source authority and encrypted storage.
pub mod chat_observation;
pub mod concept;
pub(crate) mod concept_graph;
#[cfg(feature = "memory-prototype")]
#[allow(dead_code)] // The miner will be the first producer.
pub(crate) mod concept_manifest;
pub mod context;
mod durable;
mod durable_action;
mod durable_decision;
#[cfg(test)]
pub(crate) mod fixture;
mod forget;
mod kept;
pub use kept::{Kept, HIDDEN_APPRAISALS, HIDDEN_FROM_RECALL};
pub mod host_capture;
pub mod hybrid;
pub mod interpretation;
pub(crate) mod interpretation_reader;
#[cfg(test)]
mod kept_tests;
mod model;
mod unique;
pub(crate) use unique::UniqueValue;
pub(crate) mod ordinary_observation;
pub use ordinary_observation::{
    SemanticAssessment, ORDINARY_OBSERVATION_PROTOCOL, ORDINARY_RECORDER_VERSION,
};
mod recall;
mod recovery;
pub use recovery::{restore_encrypted, BackupReport, RestoreAuthority, RestoreReport};
mod sql;

/// Apply the same searchable-token bounds before host-controlled runs start.
pub(crate) fn validate_recall_query(text: &str) -> anyhow::Result<String> {
    sql::fts_expression(text)
}

mod storage;
mod store;
#[cfg(test)]
mod transcript;
pub use model::*;
pub use recall::{RecallHit, RecallQuery};
#[cfg(target_os = "macos")]
pub(crate) use storage::check_macos_private_metadata;
#[cfg(feature = "memory-prototype")]
pub(crate) use storage::sqlite_contention;
pub use storage::{KeyFilePolicy, StorageAccess};
pub use store::Memory;
#[cfg(test)]
pub(crate) use transcript::transcript_source;

#[cfg(test)]
mod recall_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transcript_tests;

#[cfg(test)]
mod context_tests;

#[cfg(test)]
mod concept_tests;

#[cfg(test)]
mod durable_tests;

#[cfg(test)]
mod host_capture_tests;

#[cfg(test)]
mod interpretation_tests;

#[cfg(test)]
mod support_tests;

#[cfg(test)]
pub(crate) mod storage_tests;

#[cfg(test)]
mod ordinary_observation_tests;

#[cfg(test)]
mod task_tests;

mod task;
#[cfg(feature = "memory-prototype")]
pub(crate) use task::TaskOperationConflict;
pub use task::{
    TaskCommit, TaskDraft, TaskOperation, TaskOperationId, TaskReceipt, TaskRef, TaskRevision,
    TaskSession, TaskStatus, TaskView,
};

pub(crate) mod plan;
#[cfg(test)]
mod plan_tests;
