//! Text to vectors, from the loopback embeddings server (`:8081`, an
//! OpenAI-compatible `/v1/embeddings` on llama-server).
//!
//! Ported from mecha-graph's `embed` (the owner's direction of 2026-09-24:
//! the graph converges into mecha, and an overlapping mechanism is built in
//! core). What came with it, each a lesson there:
//!
//! - **The instruction rides on the query side only.** The Qwen3 and Harrier
//!   families embed a passage bare and a query as `Instruct: …\nQuery: …`;
//!   embedding both alike is a silent loss of quality, not an error.
//! - **A batch that overflows the server's context is split, not abandoned.**
//!   A batch of ordinary inputs can overflow where each fits; halving
//!   converges on the one input that does not.
//! - **Position is the only thing tying a vector to its input**, so a reply
//!   with a different count is refused rather than zipped short.
//!
//! What it does not carry: the graph's dimension bookkeeping for `sqlite-vec`
//! tables. Here a vector's length is recorded beside it and an index built by
//! another model is rebuilt, never compared (`persona::search`).

use anyhow::{anyhow, bail, Context, Result};
use std::time::Duration;

/// What an embedding is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    /// A passage to be found.
    Passage,
    /// A search for passages.
    Query,
    /// A message in a conversation, finding the memories it calls up — a
    /// persona's recall (PERSONA-DESIGN §9.7). Its own instruction, because
    /// the instruction is part of what the vector means.
    Recall,
}

/// The query-side instruction, in the Qwen3/Harrier form. Part of an
/// index's identity: change it and the stored passages were embedded for a
/// different question.
pub const QUERY_INSTRUCTION: &str =
    "Given a question about a document, retrieve the passages of it that answer the question";

/// The recall-side instruction: a message, and the memories of earlier
/// conversations it should bring to mind.
pub const RECALL_INSTRUCTION: &str =
    "Given a message in a conversation, retrieve the memories of earlier conversations that are relevant to it";

/// Characters kept per input — far under the server's window, and a passage
/// here is a chunk, not a document.
pub const MAX_CHARS: usize = 8_000;

/// The most a passage template's own wording may add to a passage: the
/// catalog's are 20 and 38 characters. Bounded so a passage at `MAX_CHARS`
/// still fits the server's physical batch with its wording on.
pub const PASSAGE_WRAP_CHARS: usize = 128;

/// Host-declared encoding identity. These labels describe the configured artifact;
/// an echoed alias is not proof of the server's weights or preprocessing.
#[derive(Debug, Clone)]
pub struct EncodingProfileSpec {
    pub expected_alias: String,
    pub artifact_revision: String,
    pub dimensions: usize,
    pub pooling: String,
    pub normalization: String,
    pub query_instruction: String,
    /// Exactly one `{instruction}` and one `{text}` placeholder.
    pub query_template: String,
    /// Exactly one `{text}` placeholder: `{text}` for a model that embeds a
    /// passage bare (`embedder::Prompt::passage_template`).
    pub passage_template: String,
    pub preprocessing_version: String,
    pub representation_version: String,
}

/// Validated, immutable encoding identity. No client-side normalization or
/// preprocessing is implied by its labels.
#[derive(Debug, Clone)]
pub struct EncodingProfile {
    spec: EncodingProfileSpec,
    id: String,
}

impl EncodingProfile {
    pub fn new(spec: EncodingProfileSpec) -> Result<Self> {
        if !(1..=8192).contains(&spec.dimensions) {
            bail!("embedding dimensions must be in 1..=8192");
        }
        let fields = [
            &spec.expected_alias,
            &spec.artifact_revision,
            &spec.pooling,
            &spec.normalization,
            &spec.query_instruction,
            &spec.query_template,
            &spec.preprocessing_version,
            &spec.representation_version,
        ];
        if fields.iter().any(|s| s.trim().is_empty() || s.len() > 8192) {
            bail!("encoding identity fields must be nonempty and at most 8192 bytes");
        }
        if spec.query_template.matches("{instruction}").count() != 1
            || spec.query_template.matches("{text}").count() != 1
        {
            bail!("query template requires exactly one instruction and text placeholder");
        }
        if spec.passage_template.matches("{text}").count() != 1
            || spec.passage_template.contains("{instruction}")
        {
            bail!("passage template requires exactly one text placeholder");
        }
        if spec.passage_template.chars().count() - "{text}".len() > PASSAGE_WRAP_CHARS {
            bail!("passage template's wording is at most {PASSAGE_WRAP_CHARS} characters");
        }
        use sha2::{Digest, Sha256};
        // A versioned JSON tuple is unambiguous even when labels contain delimiters.
        // A bare passage keeps the identity every profile had before passages
        // were worded, so no retained profile changes id by this field.
        let mut tuple = vec![
            serde_json::json!("mecha-encoding-v1"),
            serde_json::json!(spec.expected_alias),
            serde_json::json!(spec.artifact_revision),
            serde_json::json!(spec.dimensions),
            serde_json::json!(spec.pooling),
            serde_json::json!(spec.normalization),
            serde_json::json!(spec.query_instruction),
            serde_json::json!(spec.query_template),
            serde_json::json!(spec.preprocessing_version),
            serde_json::json!(spec.representation_version),
        ];
        if spec.passage_template != "{text}" {
            tuple.push(serde_json::json!(["passage", spec.passage_template]));
        }
        let identity = serde_json::to_vec(&tuple)?;
        let id = Sha256::digest(identity)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Ok(Self { spec, id })
    }

    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn expected_alias(&self) -> &str {
        &self.spec.expected_alias
    }
    pub fn artifact_revision(&self) -> &str {
        &self.spec.artifact_revision
    }
    pub fn dimensions(&self) -> usize {
        self.spec.dimensions
    }
    pub fn pooling(&self) -> &str {
        &self.spec.pooling
    }
    pub fn normalization(&self) -> &str {
        &self.spec.normalization
    }
    pub fn query_instruction(&self) -> &str {
        &self.spec.query_instruction
    }
    pub fn query_template(&self) -> &str {
        &self.spec.query_template
    }
    pub fn passage_template(&self) -> &str {
        &self.spec.passage_template
    }
    pub fn preprocessing_version(&self) -> &str {
        &self.spec.preprocessing_version
    }
    pub fn representation_version(&self) -> &str {
        &self.spec.representation_version
    }

    fn format(&self, input: &EmbeddingInput) -> Result<String> {
        // The caller's text is held to `MAX_CHARS`; a passage's wording rides
        // on top of it, bounded at construction, so a passage at the cap is
        // never refused for the profile's own words (review of #987).
        let limit = match input.task {
            Task::Passage => MAX_CHARS + PASSAGE_WRAP_CHARS,
            _ => MAX_CHARS,
        };
        // Check before allocation, including the otherwise unbounded caller text.
        if input.text.chars().take(MAX_CHARS + 1).count() > MAX_CHARS {
            bail!("checked embedding input exceeds scalar limit");
        }
        let formatted = match input.task {
            Task::Passage => {
                let (head, tail) = self
                    .passage_template()
                    .split_once("{text}")
                    .expect("validated at construction");
                format!("{head}{}{tail}", input.text)
            }
            Task::Recall => bail!("checked embeddings accept query and passage tasks only"),
            Task::Query => {
                // Substitute only tokens in the template, never placeholder-looking
                // text inside the instruction or user input.
                let template = self.query_template();
                let mut tokens = [
                    (
                        template.find("{instruction}").unwrap(),
                        "{instruction}",
                        self.query_instruction(),
                    ),
                    (
                        template.find("{text}").unwrap(),
                        "{text}",
                        input.text.as_str(),
                    ),
                ];
                tokens.sort_by_key(|x| x.0);
                let mut text = String::new();
                let mut start = 0;
                for (position, token, value) in tokens {
                    text.push_str(&template[start..position]);
                    text.push_str(value);
                    start = position + token.len();
                }
                text.push_str(&template[start..]);
                text
            }
        };
        if formatted.chars().take(limit + 1).count() > limit {
            bail!("formatted checked embedding input exceeds scalar limit");
        }
        Ok(formatted)
    }
}

#[derive(Debug, Clone)]
pub struct EmbeddingInput {
    pub text: String,
    pub task: Task,
}

/// Complete, ordered vectors and bounded transport accounting. No partial batch
/// escapes on failure. The server alias is reported separately from host identity.
#[derive(Debug)]
pub struct EmbeddedBatch {
    pub profile_id: String,
    pub server_model: Option<String>,
    pub vectors: Vec<Vec<f32>>,
    pub attempts: usize,
    pub request_bytes: usize,
    pub response_bytes: usize,
}

const CHECKED_BATCH: usize = 16;
const CHECKED_REQUEST_BYTES: usize = 262_144;
const CHECKED_RESPONSE_BYTES: usize = 8_388_608;
const CHECKED_ATTEMPTS: usize = 64;
const CHECKED_DURATION: Duration = Duration::from_secs(120);

fn checked_request(input: &[String], profile: &EncodingProfile) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(&serde_json::json!({
        "model": profile.expected_alias(), "input": input, "encoding_format": "float"
    }))?;
    if bytes.len() > CHECKED_REQUEST_BYTES {
        bail!("checked embedding request exceeds byte limit");
    }
    Ok(bytes)
}

fn checked_vectors(body: &[u8], count: usize, profile: &EncodingProfile) -> Result<Vec<Vec<f32>>> {
    let body: serde_json::Value =
        serde_json::from_slice(body).map_err(|_| anyhow!("invalid checked embedding JSON"))?;
    if body["model"].as_str() != Some(profile.expected_alias()) {
        bail!("checked embedding model alias mismatch");
    }
    let data = body["data"]
        .as_array()
        .ok_or_else(|| anyhow!("checked embedding data missing"))?;
    if data.len() != count {
        bail!("checked embedding count mismatch");
    }
    let mut ordered = vec![None; count];
    for item in data {
        let index = item["index"]
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .filter(|i| *i < count)
            .ok_or_else(|| anyhow!("invalid checked embedding index"))?;
        if ordered[index].is_some() {
            bail!("duplicate checked embedding index");
        }
        let raw = item["embedding"]
            .as_array()
            .ok_or_else(|| anyhow!("checked embedding vector missing"))?;
        if raw.len() != profile.dimensions() {
            bail!("checked embedding dimension mismatch");
        }
        let mut vector = Vec::with_capacity(raw.len());
        let mut norm = 0f64;
        for coordinate in raw {
            let value = coordinate
                .as_f64()
                .map(|v| v as f32)
                .filter(|v| v.is_finite())
                .ok_or_else(|| anyhow!("invalid checked embedding coordinate"))?;
            norm += f64::from(value).powi(2);
            vector.push(value);
        }
        if norm == 0.0 || !norm.is_finite() {
            bail!("invalid checked embedding norm");
        }
        ordered[index] = Some(vector);
    }
    ordered
        .into_iter()
        .map(|v| v.ok_or_else(|| anyhow!("missing checked embedding index")))
        .collect()
}

#[derive(Debug, Clone, Copy)]
struct Served {
    prompt: crate::embedder::Prompt,
    /// The catalog entry the server named; `None` for a model outside it.
    entry: Option<&'static crate::embedder::Entry>,
    width: Option<usize>,
}

/// A client for one embeddings server.
#[derive(Debug, Clone)]
pub struct Embedder {
    url: String,
    http: reqwest::Client,
    /// How the served model wants its inputs worded, asked of the server
    /// (`served_prompt`), and the width its vectors came back at. Kept
    /// until a reply comes back at another width: every catalog model has
    /// its own, so that is a switch (`mecha embedder use`), and a resident
    /// `mecha serve` asks again rather than word the new model's inputs the
    /// old one's way (review of #987).
    served: std::sync::Arc<std::sync::Mutex<Option<Served>>>,
}

impl Embedder {
    /// `url` must be loopback, for the reason the OCR server's must: what is
    /// embedded is the owner's material.
    pub fn new(url: &str) -> Result<Self> {
        let url = crate::document::ocr_url(url)
            // `ocr_url` names its own key; this is `embed_url`'s refusal.
            .map_err(|_| {
                anyhow!(
                    "[documents] embed_url `{url}` must be an http URL on this machine (loopback)"
                )
            })?
            .as_str()
            .trim_end_matches('/')
            .to_string();
        Ok(Embedder {
            url,
            http: reqwest::Client::builder()
                // The server is socket-activated: the first request waits
                // out a model load (CLAUDE.md, the local model server).
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .timeout(Duration::from_secs(120))
                .build()
                .context("building the embeddings client")?,
            served: Default::default(),
        })
    }

    /// The wording the served model wants, from the alias it answers as
    /// (`GET /v1/models`; CLAUDE.md: ask what is served, don't assert it).
    /// A catalog model gets its own; a server mecha did not choose gets the
    /// Qwen3/harrier form every client used before the catalog. A server that
    /// cannot be asked is an error, never a guess: a guess embeds every input
    /// of the wrong model's wording and nothing reports it. Kept only once
    /// known, so a server that was down is asked again.
    pub async fn served_prompt(&self) -> Result<crate::embedder::Prompt> {
        if let Some(known) = *self.served.lock().unwrap() {
            return Ok(known.prompt);
        }
        let prompt = async {
            let resp = self
                .http
                .get(format!("{}/v1/models", self.url))
                .send()
                .await
                .with_context(|| format!("the embeddings server at {} did not answer", self.url))?;
            if !resp.status().is_success() {
                bail!(
                    "the embeddings server at {} would not say what it serves ({})",
                    self.url,
                    resp.status()
                );
            }
            let body: serde_json::Value = resp
                .json()
                .await
                .context("the embeddings server's model list")?;
            let alias = body["data"][0]["id"]
                .as_str()
                .or_else(|| body["models"][0]["name"].as_str())
                .ok_or_else(|| anyhow!("the embeddings server at {} named no model", self.url))?;
            Ok(match crate::embedder::by_alias(alias) {
                Some(e) => (e.prompt, Some(e)),
                None => {
                    tracing::warn!(
                        alias,
                        "the embeddings server serves a model outside mecha's catalog; \
                             wording its inputs the Qwen3/harrier way"
                    );
                    (crate::embedder::Prompt::Instruct, None)
                }
            })
        }
        .await?;
        let (prompt, entry) = prompt;
        let mut slot = self.served.lock().unwrap();
        Ok(slot
            .get_or_insert(Served {
                prompt,
                entry,
                width: None,
            })
            .prompt)
    }

    /// The cut-offs for a vector this client made: the model's the server
    /// named, harrier's for one outside the catalog, and by width only if
    /// the server has not yet been asked (review of #987).
    pub fn thresholds(&self, width: usize) -> crate::embedder::Thresholds {
        match *self.served.lock().unwrap() {
            Some(s) => crate::embedder::thresholds_of(s.entry),
            None => crate::embedder::thresholds_for_width(width),
        }
    }

    /// Note the width a reply came back at. `false` when it differs from
    /// the last one: the server has been switched, so what it serves is
    /// forgotten and asked again, and the reply is not used (its inputs
    /// were worded for the old model).
    fn same_model(&self, width: usize) -> bool {
        let mut slot = self.served.lock().unwrap();
        match slot.as_mut() {
            Some(s) if s.width.is_some_and(|w| w != width) => {
                tracing::info!(
                    was = s.width,
                    now = width,
                    "the embeddings server answers at another width; asking what it serves"
                );
                *slot = None;
                false
            }
            Some(s) => {
                s.width = Some(width);
                true
            }
            None => true,
        }
    }

    /// Strict, mixed query/passage embeddings for invocation-local retrieval.
    /// All inputs and initial requests are validated before any HTTP request.
    /// Splits share one deadline and attempt budget; errors contain no server text.
    pub async fn embed_checked(
        &self,
        inputs: &[EmbeddingInput],
        profile: &EncodingProfile,
    ) -> Result<EmbeddedBatch> {
        self.checked_with_budget(inputs, profile, CHECKED_DURATION, CHECKED_ATTEMPTS)
            .await
    }

    async fn checked_with_budget(
        &self,
        inputs: &[EmbeddingInput],
        profile: &EncodingProfile,
        duration: Duration,
        max_attempts: usize,
    ) -> Result<EmbeddedBatch> {
        tokio::time::timeout(duration, async {
            if !crate::provider::router::is_literal_loopback(&self.url) {
                bail!("checked embeddings require literal loopback HTTP without credentials, query or fragment");
            }
            if inputs.len() > CHECKED_BATCH * max_attempts {
                bail!("checked embedding inputs exceed attempt budget");
            }
            let formatted: Vec<String> = inputs.iter().map(|input| profile.format(input)).collect::<Result<_>>()?;
            // Validate every initial request before sending the first. Split requests
            // are subsets, but checked again at their actual serialization boundary.
            for batch in formatted.chunks(CHECKED_BATCH) { checked_request(batch, profile)?; }
            let mut pending: Vec<&[String]> = formatted.chunks(CHECKED_BATCH).rev().collect();
            let mut result = EmbeddedBatch { profile_id: profile.id().into(), server_model: None,
                vectors: Vec::with_capacity(inputs.len()), attempts: 0, request_bytes: 0, response_bytes: 0 };
            while let Some(batch) = pending.pop() {
                if result.attempts == max_attempts { bail!("checked embedding attempt budget exhausted"); }
                let request = checked_request(batch, profile)?;
                result.attempts += 1;
                // Each total is bounded by attempts times its per-attempt cap.
                result.request_bytes += request.len();
                let mut response = self.http.post(format!("{}/v1/embeddings", self.url))
                    .header(reqwest::header::CONTENT_TYPE, "application/json").body(request)
                    .send().await.map_err(|_| anyhow!("checked embedding transport failed"))?;
                let status = response.status();
                if response.content_length().is_some_and(|n| n > CHECKED_RESPONSE_BYTES as u64) {
                    bail!("checked embedding response exceeds byte limit");
                }
                let mut body = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(|_| anyhow!("checked embedding response read failed"))? {
                    if chunk.len() > CHECKED_RESPONSE_BYTES - body.len() {
                        bail!("checked embedding response exceeds byte limit");
                    }
                    body.extend_from_slice(&chunk);
                }
                result.response_bytes += body.len();
                if !status.is_success() {
                    // Classification is internal only: never retain the server body
                    // in an error chain, even when it echoes private input.
                    let overflow = overflowed(&anyhow!(String::from_utf8_lossy(&body).into_owned()));
                    if (status.is_client_error() || status.is_server_error()) && overflow && batch.len() > 1 {
                        let (left, right) = batch.split_at(batch.len()/2);
                        pending.push(right); pending.push(left); continue;
                    }
                    bail!("checked embedding server returned HTTP {}", status.as_u16());
                }
                result.vectors.extend(checked_vectors(&body, batch.len(), profile)?);
                result.server_model = Some(profile.expected_alias().into());
            }
            Ok(result)
        }).await.map_err(|_| anyhow!("checked embedding operation deadline exceeded"))?
    }

    /// One vector per input, in order.
    pub async fn embed(&self, texts: &[String], task: Task) -> Result<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(texts.len());
        // Halving on overflow, iteratively: a stack of slices still to send.
        let mut todo = vec![texts];
        while let Some(batch) = todo.pop() {
            match self.once(batch, task).await {
                Ok(v) => out.push(v),
                Err(e) if batch.len() > 1 && overflowed(&e) => {
                    let (a, b) = batch.split_at(batch.len() / 2);
                    // Popped last-in first-out: push the second half first.
                    todo.push(b);
                    todo.push(a);
                }
                Err(e) => return Err(e),
            }
        }
        Ok(out.into_iter().flatten().collect())
    }

    /// The vector for recalling memories from a message (`Task::Recall`).
    pub async fn recall_query(&self, text: &str) -> Result<Vec<f32>> {
        self.embed(&[text.to_string()], Task::Recall)
            .await?
            .pop()
            .ok_or_else(|| anyhow!("the embeddings server returned nothing"))
    }

    /// The vector for a search.
    pub async fn query(&self, text: &str) -> Result<Vec<f32>> {
        self.embed(&[text.to_string()], Task::Query)
            .await?
            .pop()
            .ok_or_else(|| anyhow!("the embeddings server returned nothing"))
    }

    async fn once(&self, texts: &[String], task: Task) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let v = self.worded(texts, task).await?;
        let width = v.first().map_or(0, Vec::len);
        if self.same_model(width) {
            return Ok(v);
        }
        // Switched under us: once more, in the wording the new model wants.
        let v = self.worded(texts, task).await?;
        self.same_model(v.first().map_or(0, Vec::len));
        Ok(v)
    }

    async fn worded(&self, texts: &[String], task: Task) -> Result<Vec<Vec<f32>>> {
        let prompt = self.served_prompt().await?;
        let input: Vec<String> = texts
            .iter()
            .map(|t| {
                let t: String = t.chars().take(MAX_CHARS).collect();
                match task {
                    Task::Passage => prompt.passage(&t),
                    Task::Query => prompt.query(QUERY_INSTRUCTION, &t),
                    Task::Recall => prompt.query(RECALL_INSTRUCTION, &t),
                }
            })
            .collect();
        let resp = self
            .http
            .post(format!("{}/v1/embeddings", self.url))
            .json(&serde_json::json!({ "input": input }))
            .send()
            .await
            .with_context(|| format!("the embeddings server at {} did not answer", self.url))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            bail!(
                "the embeddings server answered {status}: {}",
                body.chars().take(300).collect::<String>()
            );
        }
        let body: serde_json::Value = resp.json().await.context("an embeddings reply")?;
        let data = body["data"]
            .as_array()
            .ok_or_else(|| anyhow!("an embeddings reply with no data"))?;
        if data.len() != input.len() {
            bail!("asked for {} embeddings, got {}", input.len(), data.len());
        }
        data.iter()
            .map(|item| {
                let raw = item["embedding"]
                    .as_array()
                    .ok_or_else(|| anyhow!("an embedding that is not a list"))?;
                // A non-number is refused, not skipped: a vector short by
                // one would be stored and silently never ranked.
                let v: Vec<f32> = raw
                    .iter()
                    .map(|x| x.as_f64().map(|f| f as f32))
                    .collect::<Option<_>>()
                    .ok_or_else(|| anyhow!("an embedding with a value that is not a number"))?;
                if v.is_empty() {
                    bail!("an empty embedding");
                }
                Ok(v)
            })
            .collect()
    }
}

/// The server's way of saying a batch was too long for its context.
fn overflowed(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}").to_lowercase();
    s.contains("context")
        && (s.contains("exceed") || s.contains("too large") || s.contains("too long"))
        || s.contains("input is too large")
        // An encoder's refusal of one input longer than its physical batch:
        // `input (N tokens) is too large to process` (review of #987).
        || (s.contains("input (") && s.contains("too large to process"))
}

/// Cosine similarity; `0.0` for vectors of different lengths or a zero one,
/// which a caller compares as "unrelated" rather than failing on.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0f32, 0f32, 0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

/// A vector as stored: little-endian `f32`s.
pub fn to_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// A stored vector back; `None` for a blob that is not whole `f32`s.
pub fn from_blob(b: &[u8]) -> Option<Vec<f32>> {
    b.len().is_multiple_of(4).then(|| {
        b.as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_and_blobs() {
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert_eq!(cosine(&[1.0, 0.0], &[0.0, 1.0]), 0.0);
        assert_eq!(cosine(&[1.0], &[1.0, 0.0]), 0.0, "different lengths");
        assert_eq!(cosine(&[0.0, 0.0], &[1.0, 0.0]), 0.0, "a zero vector");
        let v = vec![0.5, -1.25, 3.0];
        assert_eq!(from_blob(&to_blob(&v)).unwrap(), v);
        assert_eq!(from_blob(&[1, 2, 3]), None);
    }

    #[test]
    fn only_a_loopback_server_is_taken() {
        assert!(Embedder::new("http://127.0.0.1:8081").is_ok());
        assert!(Embedder::new("http://192.168.1.2:8081").is_err());
    }

    /// A server that answers the shape llama-server does: the query side
    /// carries the instruction, a passage does not, and an overflowing
    /// batch is split until each part fits.
    /// An embeddings server on a free port that answers `GET /v1/models` as
    /// `alias`, refuses a batch of more than two as a context overflow, and
    /// logs every batch it is sent.
    async fn mock_server(
        alias: &'static str,
    ) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>>) {
        let (port, seen, _) = switchable_server(alias).await;
        (port, seen)
    }

    /// A mock whose served model can be switched mid-life; a catalog
    /// model answers at its own width, anything else at two.
    #[allow(clippy::type_complexity)]
    async fn switchable_server(
        alias: &'static str,
    ) -> (
        u16,
        std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>>,
        std::sync::Arc<std::sync::Mutex<&'static str>>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let serving = std::sync::Arc::new(std::sync::Mutex::new(alias));
        let now = std::sync::Arc::clone(&serving);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
        let log = std::sync::Arc::clone(&seen);
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let log = std::sync::Arc::clone(&log);
                let alias = *now.lock().unwrap();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 8192];
                    let body = loop {
                        let n = sock.read(&mut chunk).await.unwrap();
                        buf.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&buf).to_string();
                        if let Some(at) = text.find("\r\n\r\n") {
                            let len: usize = text
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .map(|v| v.trim().parse().unwrap())
                                })
                                .unwrap_or(0);
                            if buf.len() >= at + 4 + len {
                                break text[at + 4..].to_string();
                            }
                        }
                    };
                    if buf.starts_with(b"GET ") {
                        let reply = serde_json::json!({"data": [{"id": alias}]}).to_string();
                        let _ = sock
                            .write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}", reply.len()).as_bytes())
                            .await;
                        return;
                    }
                    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
                    let input: Vec<String> = v["input"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|s| s.as_str().unwrap().to_string())
                        .collect();
                    log.lock().unwrap().push(input.clone());
                    let (status, reply) = if input.len() > 2 {
                        (
                            "500 Internal Server Error",
                            serde_json::json!({"error": {"message": "input (9292 tokens) exceeds the context size"}}),
                        )
                    } else {
                        ("200 OK", {
                            let width = crate::embedder::by_alias(alias).map_or(2, |e| e.dims);
                            serde_json::json!({"data": input.iter().enumerate().map(|(i, _)| {
                                    let mut v = vec![0.5f32; width];
                                    v[0] = i as f32 + 1.0;
                                    serde_json::json!({"embedding": v})
                                }).collect::<Vec<_>>()})
                        })
                    };
                    let reply = reply.to_string();
                    let _ = sock
                        .write_all(format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}", reply.len()).as_bytes())
                        .await;
                });
            }
        });
        (port, seen, serving)
    }

    /// A switch under a resident client: the reply at the new width is
    /// not used, the client asks what is served, and the input goes again
    /// in the new model's wording (review of #987).
    #[tokio::test]
    async fn a_switch_under_a_resident_client_is_noticed() {
        let (port, seen, serving) = switchable_server("harrier-oss-v1-0.6b").await;
        let e = Embedder::new(&format!("http://127.0.0.1:{port}")).unwrap();
        let v = e.query("q").await.unwrap();
        assert_eq!(v.len(), 1024);
        *serving.lock().unwrap() = "embeddinggemma-2";
        let v = e.query("q").await.unwrap();
        assert_eq!(v.len(), 768);
        let seen = seen.lock().unwrap().clone();
        assert!(
            seen[1][0].starts_with("Instruct: "),
            "the stale wording, refused"
        );
        assert_eq!(seen[2], ["task: search result | query: q"], "{seen:?}");
        // And it stays known: the next request is one request.
        e.query("r").await.unwrap();
    }

    /// The cut-offs follow the name the server gave, not the width: a
    /// model outside the catalog at an entry's width gets harrier's, not
    /// that entry's (review of #987).
    #[tokio::test]
    async fn a_stranger_at_a_catalog_width_gets_harrier_s_cut_offs() {
        use crate::embedder::{EMBEDDINGGEMMA_2, HARRIER};
        let (port, _, _) = switchable_server("some-768-wide-model").await;
        let e = Embedder::new(&format!("http://127.0.0.1:{port}")).unwrap();
        assert_eq!(
            e.thresholds(768),
            EMBEDDINGGEMMA_2.thresholds.unwrap(),
            "not yet asked: by width"
        );
        e.served_prompt().await.unwrap();
        assert_eq!(e.thresholds(768), HARRIER.thresholds.unwrap());
        let (port, _, _) = switchable_server("embeddinggemma-2").await;
        let g = Embedder::new(&format!("http://127.0.0.1:{port}")).unwrap();
        g.served_prompt().await.unwrap();
        assert_eq!(g.thresholds(768), EMBEDDINGGEMMA_2.thresholds.unwrap());
    }

    #[tokio::test]
    async fn queries_carry_the_instruction_and_an_overflow_splits() {
        let (port, seen) = mock_server("harrier-oss-v1-0.6b").await;
        let e = Embedder::new(&format!("http://127.0.0.1:{port}")).unwrap();
        e.query("what do urchins eat").await.unwrap();
        let passages: Vec<String> = (0..5).map(|i| format!("passage {i}")).collect();
        let got = e.embed(&passages, Task::Passage).await.unwrap();
        assert_eq!(got.len(), 5, "one vector per input, in order");
        let seen = seen.lock().unwrap().clone();
        assert!(
            seen[0][0].starts_with("Instruct: ")
                && seen[0][0].ends_with("Query: what do urchins eat")
        );
        assert!(
            seen[1..]
                .iter()
                .flatten()
                .all(|s| s.starts_with("passage ")),
            "{seen:?}"
        );
        assert_eq!(seen[1].len(), 5, "first the whole batch");
        // Then halves until each fits; what the server took, in order.
        let taken: Vec<&String> = seen[2..]
            .iter()
            .filter(|b| b.len() <= 2)
            .flatten()
            .collect();
        assert_eq!(taken, passages.iter().collect::<Vec<_>>(), "{seen:?}");
    }

    #[tokio::test]
    async fn the_served_model_words_its_own_inputs() {
        let (port, seen) = mock_server("embeddinggemma-2").await;
        let e = Embedder::new(&format!("http://127.0.0.1:{port}")).unwrap();
        e.query("what do urchins eat").await.unwrap();
        e.recall_query("the tide came in").await.unwrap();
        e.embed(&["a passage".to_string()], Task::Passage)
            .await
            .unwrap();
        let seen = seen.lock().unwrap().clone();
        assert_eq!(
            seen[0],
            ["task: search result | query: what do urchins eat"]
        );
        assert_eq!(seen[1], ["task: search result | query: the tide came in"]);
        assert_eq!(seen[2], ["title: none | text: a passage"]);

        // A model outside the catalog keeps the wording every client had.
        let (port, seen) = mock_server("someone-elses-embedder").await;
        let e = Embedder::new(&format!("http://127.0.0.1:{port}")).unwrap();
        e.embed(&["a passage".to_string()], Task::Passage)
            .await
            .unwrap();
        e.query("q").await.unwrap();
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen[0], ["a passage"]);
        assert!(seen[1][0].starts_with("Instruct: "));
    }

    /// The refusals that mean "too long", each of which halves a batch:
    /// a decoder's context overflow and an encoder's physical-batch
    /// refusal; anything else is not (review of #987).
    #[test]
    fn too_long_is_known_in_each_server_s_words() {
        let is = |m: &str| overflowed(&anyhow!(m.to_string()));
        assert!(is("input (9292 tokens) exceeds the context size"));
        assert!(is(
            "input (1354 tokens) is too large to process. increase the physical batch size"
        ));
        assert!(!is("the embeddings server answered 500: model not loaded"));
    }

    #[tokio::test]
    async fn a_server_that_cannot_say_what_it_serves_is_not_guessed_at() {
        // Nothing listens: no wording is assumed and nothing is embedded.
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let e = Embedder::new(&format!("http://127.0.0.1:{port}")).unwrap();
        assert!(e.embed(&["x".to_string()], Task::Passage).await.is_err());
        assert!(e.served.lock().unwrap().is_none(), "a failure is not kept");
    }
}

#[cfg(test)]
#[path = "embed_checked_tests.rs"]
mod checked_tests;
