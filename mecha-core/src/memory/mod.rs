//! Opt-in, synthetic-data memory prototype. No live connectors or default tool registration.
//! Explicit storage selection supports synthetic fixtures and keyed SQLCipher stores.
pub mod chat_observation;
pub mod concept;
pub(crate) mod concept_graph;
#[cfg(feature = "memory-prototype")]
#[allow(dead_code)] // The miner will be the first producer.
pub(crate) mod concept_manifest;
pub mod context;
pub mod decision;
pub mod durable;
pub mod durable_action;
pub mod durable_decision;
pub mod evaluation;
pub mod experience;
pub mod fixture;
mod forget;
mod kept;
pub use kept::{Kept, HIDDEN_APPRAISALS, HIDDEN_FROM_RECALL};
pub mod guard_coverage;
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
pub mod model_evaluation;
pub mod plan_assessment;
pub mod plan_extraction;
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
mod transcript;
pub use model::*;
pub use recall::{RecallHit, RecallQuery};
#[cfg(target_os = "macos")]
pub(crate) use storage::check_macos_private_metadata;
#[cfg(feature = "memory-prototype")]
pub(crate) use storage::sqlite_contention;
pub use storage::{KeyFilePolicy, StorageAccess};
pub use store::Memory;
pub use transcript::transcript_source;

#[cfg(test)]
mod evaluation_tests;
#[cfg(test)]
mod recall_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transcript_tests;

#[cfg(test)]
mod model_evaluation_tests;

#[cfg(test)]
mod context_tests;

#[cfg(test)]
mod concept_tests;

#[cfg(test)]
mod plan_assessment_tests;

#[cfg(test)]
mod guard_coverage_tests;

#[cfg(test)]
mod plan_extraction_tests;

#[cfg(test)]
mod durable_tests;

#[cfg(test)]
mod durable_decision_tests;

#[cfg(test)]
mod decision_tests;

#[cfg(test)]
mod durable_action_tests;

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
