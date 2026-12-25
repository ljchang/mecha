//! Fixture-only qualification harness for the same module compiled by core.
#[path = "../../../mecha-core/src/memory/mod.rs"]
pub mod memory;
// `memory` asks it which records bear on a question.
#[path = "../../../mecha-core/src/relevance.rs"]
pub mod relevance;
