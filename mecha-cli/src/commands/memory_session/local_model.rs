//! Learning uses only the named resident model, with no autoload or retries.
use anyhow::{ensure, Context, Result};
use mecha_core::memory_session::learning::ModelReply;
use std::path::PathBuf;

pub(super) struct LocalMemoryModel {
    provider: mecha_core::provider::openai::OpenAiCompatible,
    holds: mecha_core::hold::Holds,
    pass: mecha_core::quarantine::QuarantinedPass,
    endpoint: String,
    model: String,
}
impl LocalMemoryModel {
    pub(super) fn new(endpoint: &str, model: &str, holds_dir: PathBuf, seed: u64) -> Result<Self> {
        use mecha_core::{
            config::{ProviderConfig, StructuredOutput},
            hold::Holds,
            provider::{openai::OpenAiCompatible, router},
            quarantine::QuarantinedPass,
        };
        ensure!(
            router::is_loopback(endpoint),
            "learning endpoint must be loopback"
        );
        let url = reqwest::Url::parse(endpoint)?;
        ensure!(
            url.scheme() == "http"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "expected plain loopback HTTP endpoint without credentials/query/fragment"
        );
        ensure!(!model.trim().is_empty(), "explicit model required");
        let provider = OpenAiCompatible::from_local_config(&ProviderConfig {
            kind: "local".into(),
            model: Some(model.into()),
            base_url: Some(endpoint.into()),
            temperature: Some(0.6),
            seed: Some(seed),
            max_retries: Some(0),
            structured_output: StructuredOutput::LlamaJson,
            ..Default::default()
        })?
        .without_autoload();
        Ok(Self {
            provider,
            holds: Holds::new(holds_dir),
            pass: QuarantinedPass::new(model, 8192).no_thinking().local_only(),
            endpoint: endpoint.into(),
            model: model.into(),
        })
    }
    pub(super) async fn complete_learning(
        &self,
        generation: mecha_core::memory::concept::ConceptGeneration,
        guard: mecha_core::memory_session::learning::LearningGuard,
    ) -> Result<ModelReply> {
        let mut reply = self
            .complete_with_guard(generation.prompt, Some(generation.response_schema), || {
                guard.check()
            })
            .await?;
        // The decoded provider Usage cannot distinguish an absent counter from
        // an explicit zero. Preserve each known positive count independently;
        // an absent counter is unknown.
        reply.input_tokens = reply.input_tokens.filter(|count| *count > 0);
        reply.output_tokens = reply.output_tokens.filter(|count| *count > 0);
        if reply.model != self.model {
            let mismatch = format!(
                "model identity mismatch: expected {:?}, received {:?}",
                self.model, reply.model
            );
            reply.error = Some(match reply.error {
                Some(error) => format!("{error}; {mismatch}"),
                None => mismatch,
            });
        }
        Ok(reply)
    }
    async fn complete_with_guard(
        &self,
        prompt: String,
        schema: Option<serde_json::Value>,
        check: impl FnOnce() -> Result<()>,
    ) -> Result<ModelReply> {
        use mecha_core::{
            message::StopReason,
            provider::{router, Provider},
        };
        let held = self
            .holds
            .try_hold(&self.endpoint, "memory learning")?
            .map_err(|_| anyhow::anyhow!("model switch pending; learning yields"))?;
        let cancel = tokio_util::sync::CancellationToken::new();
        let signal = cancel.clone();
        held.on_cancel(move || signal.cancel());
        let models = router::local_models(&self.endpoint)
            .await
            .context("cannot verify resident router model")?;
        ensure!(
            router::resident(&models) == Some(self.model.as_str()),
            "requested model is not resident; refusing to load/switch it"
        );
        let request = self.pass.clone().response_schema(schema).ask(prompt);
        // Discovery awaited above. Recheck the sources immediately before dispatch.
        check()?;
        let response = tokio::select! {
            _=cancel.cancelled()=>anyhow::bail!("learning cancelled for model switch"),
            response=tokio::time::timeout(std::time::Duration::from_secs(180),self.provider.complete(&request,None))=>response.context("model request exceeded 180 seconds")??,
        };
        Ok(ModelReply {
            text: response.message.text(),
            model: response.model,
            input_tokens: Some(response.usage.total_input()),
            output_tokens: Some(response.usage.output_tokens),
            error: (!matches!(response.stop_reason, StopReason::EndTurn))
                .then(|| format!("incomplete model response: {:?}", response.stop_reason)),
        })
    }
}

#[cfg(test)]
mod local_model_tests {
    use super::LocalMemoryModel;
    use axum::{http::StatusCode, Json, Router};
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    async fn call_resident_model(status: StatusCode) -> (anyhow::Result<String>, Vec<String>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let requests = seen.clone();
        let app = Router::new().fallback(move |request: axum::extract::Request| {
            let requests = requests.clone();
            async move {
                requests.lock().unwrap().push(format!(
                    "{} {}",
                    request.method(),
                    request.uri()
                ));
                match request.uri().path() {
                    "/props" => (StatusCode::OK, Json(json!({"role": "router"}))),
                    "/models" => (
                        StatusCode::OK,
                        Json(json!({"data": [{"id": "fixture-model", "status": {"value": "loaded"}}]})),
                    ),
                    "/v1/chat/completions" if status == StatusCode::OK => (
                        status,
                        Json(json!({"model": "fixture-model", "choices": [{"message": {"role": "assistant", "content": "fixture reply"}, "finish_reason": "stop"}]})),
                    ),
                    "/v1/chat/completions" => (
                        status,
                        Json(json!({"error": {"message": "model is no longer loaded", "type": "unavailable_error"}})),
                    ),
                    _ => (StatusCode::NOT_FOUND, Json(json!({}))),
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let holds =
            std::env::temp_dir().join(format!("mecha-memory-local-{}", uuid::Uuid::new_v4()));
        let model = LocalMemoryModel::new(&endpoint, "fixture-model", holds.clone(), 42).unwrap();
        let reply = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            model.complete_with_guard("authored fixture question".into(), None, || Ok(())),
        )
        .await;
        server.abort();
        std::fs::remove_dir_all(holds).unwrap();
        let requests = seen.lock().unwrap().clone();
        (
            reply.expect("local request should finish").map(|r| r.text),
            requests,
        )
    }

    #[tokio::test]
    async fn resident_inference_disables_autoload_on_the_actual_post() {
        let (reply, requests) = call_resident_model(StatusCode::OK).await;
        assert_eq!(reply.unwrap(), "fixture reply");
        assert_eq!(
            requests,
            [
                "GET /props",
                "GET /models",
                "POST /v1/chat/completions?autoload=false"
            ]
        );
    }

    #[tokio::test]
    async fn unavailable_after_resident_check_refuses_without_retry_or_load() {
        let (reply, requests) = call_resident_model(StatusCode::SERVICE_UNAVAILABLE).await;
        assert!(reply.unwrap_err().to_string().contains("503"));
        assert_eq!(
            requests,
            [
                "GET /props",
                "GET /models",
                "POST /v1/chat/completions?autoload=false"
            ]
        );
    }
}
