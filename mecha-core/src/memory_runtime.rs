//! Dispatch a harness read with the run's own guards and no model.
use crate::agent::{Agent, RunContext};
use crate::config::AgentConfig;
use crate::message::{CompletionRequest, CompletionResponse};
use crate::provider::{Provider, StreamSink};
use crate::tool::Registry;
use anyhow::Result;
use async_trait::async_trait;

/// A private registry for a harness read. The caller dispatches with
/// the run's context, including its hooks, approver and security settings.
pub(crate) fn host_reader(registry: Registry, cx: &RunContext) -> Result<Agent> {
    Agent::new(
        Box::new(NoInference),
        registry,
        cx.approver.clone(),
        (*cx.tools).clone(),
        AgentConfig::default(),
        None,
    )
}

/// Agent construction requires a provider, but this path never requests a turn.
struct NoInference;

#[async_trait]
impl Provider for NoInference {
    fn id(&self) -> &str {
        "host-read-only"
    }
    fn default_model(&self) -> &str {
        "none"
    }
    fn local(&self) -> bool {
        true
    }
    async fn complete(
        &self,
        _: &CompletionRequest,
        _: Option<&StreamSink>,
    ) -> Result<CompletionResponse> {
        anyhow::bail!("durable guarded reads cannot invoke a model")
    }
}
