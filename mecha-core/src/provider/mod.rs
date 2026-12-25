//! Model providers.
//!
//! A provider translates [`CompletionRequest`] onto some wire protocol and
//! translates the reply back into [`CompletionResponse`]. Everything above this
//! layer — the agent loop, tools, sessions — is provider-agnostic.

pub mod anthropic;
pub mod openai;
pub mod preflight;
pub mod retry;
pub mod router;
pub(crate) mod sse;

use crate::message::{CompletionRequest, CompletionResponse, Usage};
use anyhow::Result;
use async_trait::async_trait;
use tokio::sync::mpsc::UnboundedSender;

/// What to ask a local reasoning model for, when nothing better is known.
///
/// **The number is the vendor's, and the reason it is a constant is that four
/// call sites had four different literals.** Qwen3.6-35B-A3B's card asks for
/// an output length of 32,768 tokens for most queries (81,920 for hard ones);
/// Qwen3.8-27B goes further and budgets the two halves separately — 262,144
/// for reasoning content, 131,072 for the final response. Both are far above
/// anything this repository was asking for: the reflector, the distiller and
/// the eval judge all sat at 4,096 against a server running
/// `--reasoning-budget 4096`, which leaves *nothing* for an answer once
/// thinking has run.
///
/// **Measured on this box before being adopted** (2026-08-29, qwen3.6-35b-a3b,
/// eight samples on a deliberation-shaped task):
///
/// | max_tokens | completion tokens | empty replies |
/// |---|---|---|
/// | 2048 | 2048, `finish_reason: length` | **1 of 1** |
/// | 4096 | 1453–2876 | 0 of 5 |
/// | 16384 | 2154–2855 | 0 of 2 |
/// | 32768 | 2187–2707 | 0 of 2 |
///
/// The distribution does **not** move with the cap. An early two-sample read
/// suggested reasoning expands to fill the budget; eight samples say that was
/// variance. So this is a pure safety margin — raising it costs no latency and
/// buys headroom on exactly the inputs that overflow, which are the long ones.
/// A modest task already spent 70% of 4,096 in its worst sample; the followup
/// probe in `mecha validate`, which re-asks a whole mid-task conversation,
/// overflowed on nearly every call and had its silence graded as a bad answer.
///
/// Not a floor for every provider — an Anthropic request is priced per token
/// and bounded differently. This is the local-server contract, where the cap
/// is free until it binds.
pub const LOCAL_MAX_TOKENS: u32 = 32_768;

/// Incremental output, emitted only when a sink is supplied.
#[derive(Debug, Clone)]
pub enum StreamEvent {
    TextDelta(String),
    ThinkingDelta(String),
    /// A tool call has begun; arguments are still streaming.
    ToolUseStart {
        name: String,
    },
    /// Everything known about this turn's token usage *so far*, cumulative.
    ///
    /// Emitted as it arrives rather than only at the end, because cancelling a
    /// run drops the provider future and with it the final frame that carries
    /// the totals. Without this, a run interrupted on its first turn reports
    /// zero tokens — and the tokens were spent. Input is usually known from the
    /// very first frame, which is the expensive half when a cached prefix is in
    /// play.
    Usage(Usage),
}

pub type StreamSink = UnboundedSender<StreamEvent>;

#[async_trait]
pub trait Provider: Send + Sync {
    /// Stable identifier used in config and `--provider`.
    fn id(&self) -> &str;

    /// Model used when the caller doesn't name one.
    fn default_model(&self) -> &str;

    /// Whether this provider will actually put an image in front of a model.
    ///
    /// Asked by whatever is about to *build* an image block — the Slack
    /// connector, the TUI — so it can name a file instead of reading and
    /// base64-encoding one that would only be rendered as text anyway. The
    /// encoders degrade correctly without this; what it saves is a megabyte
    /// of base64 written into a transcript for nothing.
    ///
    /// Defaults to `false`, so a provider added later is text-only until
    /// somebody says otherwise — the direction that fails safe, on the
    /// `unrouted_domains` reasoning: forgetting costs a feature that does
    /// not fire, and the alternative costs a failed request.
    fn vision(&self) -> bool {
        false
    }

    /// Whether this endpoint is configured to enforce a response schema.
    fn structured_output(&self) -> bool {
        false
    }

    /// Whether a request sent here stays on this machine: the config's
    /// `kind` is `local` and [`router::is_loopback`] holds for its base URL
    /// (a base URL that does not parse is not local). Computed when the
    /// provider is built, where the config is in hand, and asked for every
    /// [`CompletionRequest::local_only`] request — a code-mode sub-call
    /// (`CODE-MODE-DESIGN.md` §4, R8), which hands a handle's bytes to
    /// whatever model answers. A provider that is not local refuses such a
    /// request by name ([`LocalOnlyRefused`]).
    ///
    /// **No default body, on purpose.** `false` would silently kill the
    /// feature on the owner's own router; `true` would decide R8 by
    /// omission. So the compiler finds every implementation, the two
    /// wrappers included (`Halting`, [`Failover`]). An in-process test
    /// double answers `true`: it sends nothing off the box.
    fn local(&self) -> bool;

    /// Whether changing `CompletionRequest::effort` changes the wire request.
    /// Unknown adapters opt out so a measurement cannot compare identical arms.
    fn supports_effort(&self) -> bool {
        false
    }

    /// The JSON body [`complete`](Self::complete) would send for `req`,
    /// `stream` as a `sink` would set it: what a replay records to say
    /// exactly what was sent, sampler fields and all. `None` for a provider
    /// that builds no body; a wrapper answers for the provider it sends
    /// through.
    fn wire_body(&self, _req: &CompletionRequest, _stream: bool) -> Option<serde_json::Value> {
        None
    }

    /// A router hold vouches only for the primary's resident model. Even
    /// another local provider can select a different model on that router.
    /// Only terminal providers and test doubles can use the default safely. Wrappers must forward this method.
    #[cfg(feature = "memory-prototype")]
    async fn complete_primary(&self, req: &CompletionRequest) -> Result<CompletionResponse> {
        self.complete(req, None).await
    }

    /// Run one turn. With `sink`, stream and emit deltas as they arrive; the
    /// accumulated response is still returned.
    async fn complete(
        &self,
        req: &CompletionRequest,
        sink: Option<&StreamSink>,
    ) -> Result<CompletionResponse>;
}

/// Recording wrappers must distinguish an ordinary non-streaming call
/// from a held request, even though neither takes a stream sink.
pub(crate) enum CompletionRoute<'a> {
    Normal(Option<&'a StreamSink>),
    #[cfg(feature = "memory-prototype")]
    Primary,
}

impl CompletionRoute<'_> {
    pub(crate) fn streaming(&self) -> bool {
        matches!(self, Self::Normal(Some(_)))
    }
}

/// A provider that is not local refused a [`CompletionRequest::local_only`]
/// request (R8). Not a [`retry::ProviderError`]: nothing about it is
/// transient, so nothing retries it, and a [`Failover`] never sends it on to
/// a fallback that is not local either.
#[derive(Debug, Clone)]
pub struct LocalOnlyRefused {
    /// The refusing provider's [`Provider::id`].
    pub provider: String,
}

impl std::fmt::Display for LocalOnlyRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "provider `{}` refused a local-only request: it is not local (a `local` \
             provider on a loopback address), and this request's bytes must not leave the \
             machine",
            self.provider
        )
    }
}

impl std::error::Error for LocalOnlyRefused {}

/// The refusal a provider that is not local owes a `local_only` request, or
/// `Ok` when the request may go. Every provider that sends anywhere calls it
/// before it sends.
pub fn refuse_unless_local(p: &dyn Provider, req: &CompletionRequest) -> Result<()> {
    if req.local_only && !p.local() {
        return Err(anyhow::Error::new(LocalOnlyRefused {
            provider: p.id().to_string(),
        }));
    }
    Ok(())
}

/// Build a provider from a config entry.
pub fn build(cfg: &crate::config::ProviderConfig) -> Result<Box<dyn Provider>> {
    let inner: Box<dyn Provider> = match cfg.kind.as_str() {
        "anthropic" => Box::new(anthropic::Anthropic::from_config(cfg)?),
        "openai" | "openai-compatible" | "local" => {
            Box::new(openai::OpenAiCompatible::from_config(cfg)?)
        }
        other => {
            anyhow::bail!("unknown provider kind {other:?} (expected: anthropic, openai, local)")
        }
    };
    Ok(Box::new(Halting {
        inner,
        halted: &HALTED,
    }))
}

/// Why this process stopped sending model requests, once it has.
static HALTED: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Stop every model request this process would make from now on — each one
/// fails at once, naming `reason`, rather than reaching the server.
///
/// For a process that is one run when the owner switched the model with
/// `--now` (REMOTE-SURFACE-DESIGN §14 D13). Its interrupt stops the run in
/// flight, but a loop that runs one agent per item (`frontdoor triage`, mail
/// drafting) starts the next item on the binding it built at startup, and
/// that item's first request loads the old model back over the switch. One
/// flag at the one place every provider is built reaches all of them.
pub fn halt(reason: impl Into<String>) {
    let _ = HALTED.set(reason.into());
}

/// What every provider [`build`] returns: the provider itself, and the
/// [`halt`] check ahead of each request. Not a retryable error — a halted
/// request is not transient, and failing over would send it elsewhere.
///
/// **Delegate every `Provider` method, including the ones with a default
/// body.** A method left to its default here silently replaces the real
/// provider's answer for every request in every process — the shape of the
/// `Failover::vision` incident. A new trait method must be forwarded here too.
struct Halting {
    inner: Box<dyn Provider>,
    /// Which flag it checks: [`HALTED`] in every build, a test's own in tests
    /// (setting the process's would halt every later test).
    halted: &'static std::sync::OnceLock<String>,
}

#[async_trait]
impl Provider for Halting {
    #[cfg(feature = "memory-prototype")]
    async fn complete_primary(&self, req: &CompletionRequest) -> Result<CompletionResponse> {
        if let Some(reason) = self.halted.get() {
            anyhow::bail!("this process no longer sends model requests: {reason}");
        }
        self.inner.complete_primary(req).await
    }

    fn id(&self) -> &str {
        self.inner.id()
    }
    fn default_model(&self) -> &str {
        self.inner.default_model()
    }
    fn vision(&self) -> bool {
        self.inner.vision()
    }
    fn structured_output(&self) -> bool {
        self.inner.structured_output()
    }
    fn local(&self) -> bool {
        self.inner.local()
    }
    fn supports_effort(&self) -> bool {
        self.inner.supports_effort()
    }
    fn wire_body(&self, req: &CompletionRequest, stream: bool) -> Option<serde_json::Value> {
        self.inner.wire_body(req, stream)
    }
    async fn complete(
        &self,
        req: &CompletionRequest,
        sink: Option<&StreamSink>,
    ) -> Result<CompletionResponse> {
        if let Some(reason) = self.halted.get() {
            anyhow::bail!("this process no longer sends model requests: {reason}");
        }
        self.inner.complete(req, sink).await
    }
}

/// Tries the primary, and on a *transient* exhaustion tries each fallback in
/// order — turn-local, so the next call starts from the primary again.
///
/// Two rules carry the design:
///
/// - **Only errors carrying a [`retry::ProviderError`] in their chain are
///   eligible, and only transient ones.** The providers attach that marker
///   exactly when nothing of the attempt was consumed — a mid-stream failure
///   has already shown the user deltas, and re-issuing it would replay half
///   an answer. `Invalid`/`ContextOverflow` fail identically everywhere, and
///   `Auth`/`Billing` are the primary's problem, not a routing decision.
/// - **Each fallback answers as itself.** The request's model name is
///   rewritten to the fallback's own default — sending one server's model
///   name to another server was a real recorded bug (`mecha replay -p`).
pub struct Failover {
    primary: Box<dyn Provider>,
    fallbacks: Vec<(String, Box<dyn Provider>)>,
}

/// The longest silence a provider connection may go without delivering a
/// byte before the request is failed: a stall, not a long answer.
///
/// Both clients used to put one 900 s `timeout` on the *whole* exchange,
/// streamed body included. At `LOCAL_MAX_TOKENS = 32_768` and ~60 tok/s a long
/// answer runs ~550 s before prefill and queue wait, so a legitimate answer
/// died mid-stream as a plain error and the partial text was discarded.
/// Per-read is the right shape for a stream: the server is either sending
/// tokens or it is not. Ten minutes, not five: a cold prefill at 170k tokens
/// on llama-server is ~120 s of silence before the first token *uncontended*,
/// and `docs/LLAMA-SERVER.md` measured a ~2.85× slowdown under contention on
/// this hardware, which puts the worst legitimate silence near 350 s. This is
/// the one place the change trades a bound rather than only widening one —
/// the old 900 s exchange cap also covered the pre-first-token wait — so the
/// margin errs long. A stall that lasts ten minutes is a dead connection.
pub const STALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// The whole-exchange cap on a *non-streaming* request, where the body arrives
/// at once and a per-read timeout would count the entire generation as one
/// read — so this is the only bound that path has.
///
/// Thirty minutes, not fifteen. The non-streaming path is not the rare one:
/// `mecha batch` and `mecha eval` set no cancel token and pass no sink, and
/// the distiller, the reflector and the eval judge call `complete(req, None)`
/// at `LOCAL_MAX_TOKENS` — the ~550 s generation the stall bound's own
/// arithmetic cites, before a contended prefill (~350 s) and queue wait. The
/// old 900 s could be exceeded by a legitimate answer there, and a timeout on
/// this path classifies as `Transport` and is retried, re-issuing a generation
/// the server had already finished — no tool ran, so nothing duplicates, but
/// with `max_retries = 3` and no overall budget in `send_with_retry` the worst
/// case is four caps in a row, ~2 h, on the one path that by construction has
/// no cancel token. The PR review named the scope; the cap now clears the
/// worst legitimate case with margin, a request still silent after half an
/// hour is a dead server, and the retry-budget question is the retry
/// policy's to answer, not this constant's.
pub const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1800);

/// Time allowed to open the connection, separately from the reads.
pub const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// The far cap on a *streaming* exchange. A stream is bounded per read so a
/// long answer survives, but a connection that keeps emitting bytes without
/// ever finishing — SSE `ping` frames, a proxy keepalive — never trips the
/// stall bound and would hold the turn forever. An hour: a 128k-token answer
/// at ~50 tok/s is ~43 minutes, and nothing legitimate runs longer.
pub const STREAM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3600);

/// The two HTTP clients a provider needs, chosen per request by whether the
/// body streams.
///
/// Two, because reqwest's `read_timeout` is a *client* setting and applies
/// to the wait for the response head as well as to the body — and
/// `RequestBuilder::timeout` overrides only the client's total deadline,
/// never the read timeout. So one client with `read_timeout(STALL)` bounded a
/// non-streaming request at `min(whole, stall)`, where the entire generation
/// is one silent read: the PR review of the first version found the
/// non-streaming cap had *tightened* from 900 s to 300 s in exactly the
/// "long answer, not a stall" case the change existed to fix, and the
/// resulting error classified as transient and retried a generation the
/// server had already finished. The streaming client bounds each read; the
/// whole-exchange client bounds the exchange and has no per-read bound at
/// all.
#[derive(Clone)]
pub struct HttpClients {
    /// For a request whose body arrives at once: the whole exchange is
    /// capped, and silence before the head is generation, not a stall.
    /// Private, so `for_body` is the one place the choice is made.
    whole: reqwest::Client,
    /// For a streamed request: each read is capped at the stall bound, and
    /// the exchange only at the far cap a never-finishing stream needs.
    stream: reqwest::Client,
}

impl HttpClients {
    /// Opt-in transport for local experiments: neither proxies nor redirects
    /// may move a request away from the caller-validated loopback endpoint.
    pub(crate) fn loopback_only() -> reqwest::Result<Self> {
        Ok(Self {
            whole: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(CONNECT_TIMEOUT)
                .timeout(REQUEST_TIMEOUT)
                .build()?,
            stream: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(CONNECT_TIMEOUT)
                .read_timeout(STALL_TIMEOUT)
                .timeout(STREAM_TIMEOUT)
                .build()?,
        })
    }

    pub fn build() -> reqwest::Result<Self> {
        Self::with(
            CONNECT_TIMEOUT,
            STALL_TIMEOUT,
            REQUEST_TIMEOUT,
            STREAM_TIMEOUT,
        )
    }

    /// The constructor the test drives with short durations. Crate-private
    /// for the same reason `plain()` is test-only: nothing outside has a
    /// reason to choose its own bounds.
    pub(crate) fn with(
        connect: std::time::Duration,
        stall: std::time::Duration,
        whole: std::time::Duration,
        stream_cap: std::time::Duration,
    ) -> reqwest::Result<Self> {
        Ok(HttpClients {
            whole: reqwest::Client::builder()
                .connect_timeout(connect)
                .timeout(whole)
                .build()?,
            // Per read for the stall, and a far total cap so a connection
            // that never stops emitting bytes cannot hold a turn forever.
            stream: reqwest::Client::builder()
                .connect_timeout(connect)
                .read_timeout(stall)
                .timeout(stream_cap)
                .build()?,
        })
    }

    /// Two default clients with no timeouts, for tests that measure counts
    /// and outcomes rather than wall clock. Test-only on purpose: a `pub`
    /// constructor that removes every bound is the silently-degrading-guard
    /// shape, and nothing outside a test has a reason to want one.
    #[cfg(test)]
    pub fn plain() -> Self {
        HttpClients {
            whole: reqwest::Client::new(),
            stream: reqwest::Client::new(),
        }
    }

    /// The client for this body: the streaming one when it says `stream:
    /// true`, the whole-exchange one otherwise.
    pub fn for_body(&self, body: &serde_json::Value) -> &reqwest::Client {
        if body.get("stream").and_then(serde_json::Value::as_bool) == Some(true) {
            &self.stream
        } else {
            &self.whole
        }
    }
}

#[cfg(test)]
mod timeout_tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A server that reads the request, stays silent for `quiet`, then
    /// answers with a tiny 200. The silence stands in for a generation that
    /// has not produced its first byte yet.
    async fn quiet_server(quiet: Duration) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    tokio::time::sleep(quiet).await;
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        )
                        .await;
                });
            }
        });
        format!("http://{addr}/")
    }

    /// The guarantee, measured against a socket rather than a builder field:
    /// a non-streaming request survives silence longer than the stall bound
    /// (the generation is one read, and only the exchange is capped), while
    /// a streaming request on the same silent socket fails at the stall
    /// bound.
    #[tokio::test]
    async fn silence_before_the_head_is_a_stall_only_for_a_stream() {
        let url = quiet_server(Duration::from_millis(600)).await;
        let clients = HttpClients::with(
            Duration::from_secs(5),
            Duration::from_millis(200),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .unwrap();

        let whole = clients.whole.post(&url).body("{}").send().await;
        assert!(
            whole.is_ok(),
            "a non-streaming request must not be bounded per read: {whole:?}"
        );

        let stream = clients.stream.post(&url).body("{}").send().await;
        let err = stream.expect_err("a stream that goes quiet past the stall bound must fail");
        assert!(err.is_timeout(), "{err}");
    }

    /// And the whole-exchange cap still exists: a socket quieter than the
    /// cap fails the non-streaming request.
    #[tokio::test]
    async fn a_non_streaming_request_still_has_an_exchange_cap() {
        let url = quiet_server(Duration::from_millis(800)).await;
        let clients = HttpClients::with(
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_millis(200),
            Duration::from_secs(5),
        )
        .unwrap();
        let err = clients
            .whole
            .post(&url)
            .body("{}")
            .send()
            .await
            .expect_err("the exchange cap must fire");
        assert!(err.is_timeout(), "{err}");
    }

    /// A server that answers the headers and then drips one chunk every
    /// 50 ms without ever finishing — SSE `ping` frames, a proxy keepalive.
    async fn dripping_server() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    if sock
                        .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                        .await
                        .is_err()
                    {
                        return;
                    }
                    loop {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        if sock.write_all(b"1\r\nx\r\n").await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        format!("http://{addr}/")
    }

    /// The stall bound cannot see a connection that keeps emitting bytes; the
    /// far exchange cap is what ends it.
    #[tokio::test]
    async fn a_stream_that_never_finishes_is_ended_by_the_far_cap() {
        let url = dripping_server().await;
        // A cap of 1.5 s against a 50 ms drip: wide enough that a contended
        // runner polls several chunks before it fires, so the `chunks > 0`
        // assertion measures the guarantee and not the scheduler.
        let clients = HttpClients::with(
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_millis(1500),
        )
        .unwrap();
        let resp = clients.stream.post(&url).body("{}").send().await.unwrap();
        let mut body = resp.bytes_stream();
        let mut chunks = 0usize;
        loop {
            match futures::StreamExt::next(&mut body).await {
                Some(Ok(_)) => chunks += 1,
                Some(Err(e)) => {
                    assert!(e.is_timeout(), "{e}");
                    break;
                }
                None => panic!("the drip ended on its own"),
            }
            assert!(chunks < 1_000, "the cap never fired");
        }
        assert!(chunks > 0, "bytes were flowing when the cap fired");
    }

    #[test]
    fn the_body_picks_the_client() {
        let c = HttpClients::plain();
        assert!(std::ptr::eq(
            c.for_body(&serde_json::json!({"stream": true})),
            &c.stream
        ));
        assert!(std::ptr::eq(c.for_body(&serde_json::json!({})), &c.whole));
        assert!(std::ptr::eq(
            c.for_body(&serde_json::json!({"stream": false})),
            &c.whole
        ));
    }
}

impl Failover {
    pub fn new(primary: Box<dyn Provider>, fallbacks: Vec<(String, Box<dyn Provider>)>) -> Self {
        Failover { primary, fallbacks }
    }
}

fn failover_worthy(e: &anyhow::Error) -> bool {
    e.downcast_ref::<retry::ProviderError>()
        .is_some_and(retry::ProviderError::transient)
}

#[async_trait]
impl Provider for Failover {
    #[cfg(feature = "memory-prototype")]
    async fn complete_primary(&self, req: &CompletionRequest) -> Result<CompletionResponse> {
        refuse_unless_local(self.primary.as_ref(), req)?;
        self.primary.complete_primary(req).await
    }

    fn supports_effort(&self) -> bool {
        self.primary.supports_effort() && self.fallbacks.iter().all(|(_, p)| p.supports_effort())
    }

    fn structured_output(&self) -> bool {
        self.primary.structured_output()
    }

    /// The primary's, like `structured_output`: a `local_only` request goes
    /// to the primary only if it is local, and to a fallback only if that
    /// one is too (`complete`).
    fn local(&self) -> bool {
        self.primary.local()
    }

    fn id(&self) -> &str {
        self.primary.id()
    }

    fn default_model(&self) -> &str {
        self.primary.default_model()
    }

    /// The primary's answer, like `id` and `default_model`. Inheriting the
    /// trait default (`false`) meant configuring any `fallbacks` silently
    /// turned every attached image into a `[image: …]` placeholder — a
    /// feature that degraded another as a side effect, with nothing in the
    /// transcript to say why.
    fn vision(&self) -> bool {
        self.primary.vision()
    }

    /// The primary's body: a fallback answers only when the primary could
    /// not, and then under its own model name.
    fn wire_body(&self, req: &CompletionRequest, stream: bool) -> Option<serde_json::Value> {
        self.primary.wire_body(req, stream)
    }

    async fn complete(
        &self,
        req: &CompletionRequest,
        sink: Option<&StreamSink>,
    ) -> Result<CompletionResponse> {
        anyhow::ensure!(
            req.response_schema.is_none() || self.structured_output(),
            "primary provider does not support structured output"
        );
        refuse_unless_local(self.primary.as_ref(), req)?;
        let mut last = match self.primary.complete(req, sink).await {
            Ok(response) => return Ok(response),
            Err(e) if failover_worthy(&e) => e,
            Err(e) => return Err(e),
        };

        for (name, provider) in &self.fallbacks {
            if req.response_schema.is_some() && !provider.structured_output() {
                tracing::warn!(fallback = %name, "skipping fallback without structured output support");
                continue;
            }
            // A local-only request (a code-mode sub-call, R8) never leaves
            // the machine through a fallback, exactly as a schema never goes
            // to a fallback that cannot enforce it.
            if req.local_only && !provider.local() {
                tracing::warn!(fallback = %name, "skipping a fallback that is not local for a local-only request");
                continue;
            }
            tracing::warn!(
                error = %last,
                fallback = %name,
                "provider failed transiently after retries; falling back"
            );
            let fb_req = CompletionRequest {
                model: provider.default_model().to_string(),
                ..req.clone()
            };
            match provider.complete(&fb_req, sink).await {
                Ok(response) => return Ok(response),
                Err(e) if failover_worthy(&e) => last = e,
                Err(e) => return Err(e),
            }
        }
        Err(last.context(format!(
            "the primary and {} fallback(s) all failed transiently",
            self.fallbacks.len()
        )))
    }
}

#[cfg(test)]
mod failover_tests {
    use super::*;
    use crate::message::{Block, Message, StopReason};
    use retry::ProviderError;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// Fails every call with the given error; counts how often it was asked.
    struct Failing {
        error: fn() -> anyhow::Error,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Provider for Failing {
        fn local(&self) -> bool {
            true
        }
        fn id(&self) -> &str {
            "failing"
        }
        fn default_model(&self) -> &str {
            "primary-model"
        }
        async fn complete(
            &self,
            _req: &CompletionRequest,
            _sink: Option<&StreamSink>,
        ) -> Result<CompletionResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err((self.error)())
        }
    }

    /// Answers, and records the model name it was asked for.
    struct Recording {
        model_seen: Arc<Mutex<Option<String>>>,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Provider for Recording {
        fn local(&self) -> bool {
            true
        }
        fn id(&self) -> &str {
            "recording"
        }
        fn default_model(&self) -> &str {
            "fallback-model"
        }
        async fn complete(
            &self,
            req: &CompletionRequest,
            _sink: Option<&StreamSink>,
        ) -> Result<CompletionResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            *self.model_seen.lock().unwrap() = Some(req.model.clone());
            Ok(CompletionResponse {
                message: Message::assistant(vec![Block::text("from the fallback")]),
                stop_reason: StopReason::EndTurn,
                usage: Usage::default(),
                refusal: None,
                model: "fallback-model".into(),
                malformed_tool_args: 0,
            })
        }
    }

    fn req() -> CompletionRequest {
        CompletionRequest {
            response_schema: None,
            model: "primary-model".into(),
            system: None,
            messages: vec![Message::user("hi")],
            tools: Vec::new(),
            max_tokens: 64,
            effort: None,
            thinking: false,
            cache_prompt: false,
            think: None,
            think_budget: None,
            local_only: false,
            trailing_notes: 0,
            tool_choice: crate::message::ToolChoice::Auto,
        }
    }

    type Rig = (
        Failover,
        Arc<AtomicUsize>,
        Arc<Mutex<Option<String>>>,
        Arc<AtomicUsize>,
    );

    fn rig(error: fn() -> anyhow::Error) -> Rig {
        let primary_calls = Arc::new(AtomicUsize::new(0));
        let fallback_calls = Arc::new(AtomicUsize::new(0));
        let model_seen = Arc::new(Mutex::new(None));
        let failover = Failover::new(
            Box::new(Failing {
                error,
                calls: Arc::clone(&primary_calls),
            }),
            vec![(
                "small".into(),
                Box::new(Recording {
                    model_seen: Arc::clone(&model_seen),
                    calls: Arc::clone(&fallback_calls),
                }) as Box<dyn Provider>,
            )],
        );
        (failover, primary_calls, model_seen, fallback_calls)
    }

    #[cfg(feature = "memory-prototype")]
    #[tokio::test]
    async fn control_requests_stay_on_the_primary_through_both_recorders() {
        // Record only the route. The inner capture records the actual answer.
        struct RecordedProvider {
            inner: Box<dyn Provider>,
            events: Mutex<Vec<&'static str>>,
        }
        #[async_trait]
        impl Provider for RecordedProvider {
            fn id(&self) -> &str {
                self.inner.id()
            }
            fn default_model(&self) -> &str {
                self.inner.default_model()
            }
            fn local(&self) -> bool {
                self.inner.local()
            }
            async fn complete(
                &self,
                req: &CompletionRequest,
                sink: Option<&StreamSink>,
            ) -> Result<CompletionResponse> {
                self.inner.complete(req, sink).await
            }
            async fn complete_primary(
                &self,
                req: &CompletionRequest,
            ) -> Result<CompletionResponse> {
                self.events.lock().unwrap().push("request_started");
                let result = self.inner.complete_primary(req).await;
                self.events
                    .lock()
                    .unwrap()
                    .push(if result.is_ok() { "response" } else { "error" });
                result
            }
        }
        let (failover, calls, _, fallback) = rig(|| ProviderError::Overloaded.into());
        let log = Arc::new(Mutex::new(Vec::new()));
        let capture = crate::persona::replay::Capture {
            inner: Box::new(failover),
            overlay: Arc::default(),
            max_tokens: None,
            requests: 2,
            cancel_after_last: false,
            cancel: Default::default(),
            log: log.clone(),
        };
        let provider = RecordedProvider {
            inner: Box::new(capture),
            events: Mutex::default(),
        };
        assert!(provider.complete_primary(&req()).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(fallback.load(Ordering::SeqCst), 0);
        assert!(log.lock().unwrap()[0].response.is_err());
        assert_eq!(
            *provider.events.lock().unwrap(),
            ["request_started", "error"]
        );
        // The ordinary non-streaming path still allows the fallback.
        assert!(provider.complete(&req(), None).await.is_ok());
        assert_eq!(fallback.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "memory-prototype")]
    #[tokio::test]
    async fn a_held_request_never_falls_back_even_locally() {
        let (primary, calls, _, fallback) = rig(|| ProviderError::Overloaded.into());
        let provider = Halting {
            inner: Box::new(primary),
            halted: &HALTED,
        };
        let mut request = req();
        request.local_only = true;
        assert!(provider.complete_primary(&request).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(fallback.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_transient_exhaustion_falls_back_and_the_fallback_answers_as_itself() {
        let (failover, _, model_seen, _) =
            rig(|| anyhow::Error::new(ProviderError::Overloaded).context("anthropic 529: busy"));

        let response = failover.complete(&req(), None).await.unwrap();

        assert_eq!(response.message.text(), "from the fallback");
        // The recorded bug this guards: sending one server's model name to
        // another server. The fallback must be asked for its own model.
        assert_eq!(
            model_seen.lock().unwrap().as_deref(),
            Some("fallback-model")
        );
    }

    #[tokio::test]
    async fn terminal_classes_never_fall_back() {
        // An invalid request fails identically everywhere; auth is the
        // primary's problem, not a routing decision. The fallback must not
        // even be consulted.
        for error in [
            (|| anyhow::Error::new(ProviderError::Invalid("bad".into()))) as fn() -> anyhow::Error,
            || anyhow::Error::new(ProviderError::Auth),
            || anyhow::Error::new(ProviderError::ContextOverflow),
        ] {
            let (failover, primary_calls, _, fallback_calls) = rig(error);
            let err = failover.complete(&req(), None).await.unwrap_err();
            assert!(err.downcast_ref::<ProviderError>().is_some());
            assert_eq!(primary_calls.load(Ordering::SeqCst), 1);
            assert_eq!(
                fallback_calls.load(Ordering::SeqCst),
                0,
                "the fallback was consulted"
            );
        }
    }

    /// Sees images; never called.
    struct Sighted;

    #[async_trait]
    impl Provider for Sighted {
        fn local(&self) -> bool {
            true
        }
        fn id(&self) -> &str {
            "sighted"
        }
        fn default_model(&self) -> &str {
            "sighted-model"
        }
        fn vision(&self) -> bool {
            true
        }
        async fn complete(
            &self,
            _req: &CompletionRequest,
            _sink: Option<&StreamSink>,
        ) -> Result<CompletionResponse> {
            unreachable!("vision() is a static property")
        }
    }

    /// Wrapping a vision-capable primary in a `Failover` must not blind it:
    /// `Agent::vision` asks the outermost provider, and the trait default is
    /// `false`.
    #[test]
    fn a_failover_sees_what_its_primary_sees() {
        let failover = Failover::new(Box::new(Sighted), vec![]);
        assert!(failover.vision());
        let blind = Failover::new(
            Box::new(Failing {
                error: || anyhow::anyhow!("never called"),
                calls: Arc::new(AtomicUsize::new(0)),
            }),
            vec![],
        );
        assert!(!blind.vision(), "and it invents nothing the primary lacks");
    }

    #[tokio::test]
    async fn an_unclassified_error_never_falls_back_because_it_may_be_mid_stream() {
        // Errors without a ProviderError in the chain are mid-stream failures:
        // deltas may already be on the user's screen, and a fallback would
        // replay half an answer as a whole one.
        let (failover, _, _, fallback_calls) = rig(|| anyhow::anyhow!("stream aborted mid-body"));

        let err = failover.complete(&req(), None).await.unwrap_err();
        assert!(err.to_string().contains("stream aborted"));
        assert_eq!(fallback_calls.load(Ordering::SeqCst), 0);
    }
}

#[cfg(test)]
mod schema_failover_tests {
    use super::*;
    struct Endpoint {
        schema: bool,
        fail: bool,
    }
    #[async_trait]
    impl Provider for Endpoint {
        fn local(&self) -> bool {
            true
        }
        fn id(&self) -> &str {
            "endpoint"
        }
        fn default_model(&self) -> &str {
            "fallback-model"
        }
        fn structured_output(&self) -> bool {
            self.schema
        }
        async fn complete(
            &self,
            req: &CompletionRequest,
            _: Option<&StreamSink>,
        ) -> Result<CompletionResponse> {
            assert!(self.schema, "an unsupported fallback must never be called");
            if self.fail {
                return Err(retry::ProviderError::Overloaded.into());
            }
            assert_eq!(req.model, "fallback-model");
            assert_eq!(
                req.response_schema,
                Some(serde_json::json!({"type":"object"}))
            );
            Ok(CompletionResponse {
                message: crate::message::Message::assistant(vec![crate::message::Block::text(
                    "{}",
                )]),
                stop_reason: crate::message::StopReason::EndTurn,
                usage: Usage::default(),
                refusal: None,
                model: req.model.clone(),
                malformed_tool_args: 0,
            })
        }
    }
    #[tokio::test]
    async fn failover_preserves_the_schema_and_skips_incompatible_endpoints() {
        let p = Failover::new(
            Box::new(Endpoint {
                schema: true,
                fail: true,
            }),
            vec![
                (
                    "incompatible".into(),
                    Box::new(Endpoint {
                        schema: false,
                        fail: false,
                    }),
                ),
                (
                    "compatible".into(),
                    Box::new(Endpoint {
                        schema: true,
                        fail: false,
                    }),
                ),
            ],
        );
        let request = crate::quarantine::QuarantinedPass::new("primary-model", 100)
            .response_schema(Some(serde_json::json!({"type":"object"})))
            .ask("JSON please");
        assert!(p.structured_output());
        assert_eq!(
            p.complete(&request, None).await.unwrap().model,
            "fallback-model"
        );
    }
}

#[cfg(test)]
mod local_only_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// An endpoint that is local or not, failing transiently or answering,
    /// counting how often it was asked.
    struct Site {
        local: bool,
        fail: bool,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Provider for Site {
        fn id(&self) -> &str {
            if self.local {
                "here"
            } else {
                "elsewhere"
            }
        }
        fn default_model(&self) -> &str {
            "m"
        }
        fn local(&self) -> bool {
            self.local
        }
        async fn complete(
            &self,
            req: &CompletionRequest,
            _: Option<&StreamSink>,
        ) -> Result<CompletionResponse> {
            refuse_unless_local(self, req)?;
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err(retry::ProviderError::Overloaded.into());
            }
            Ok(CompletionResponse {
                message: crate::message::Message::assistant(vec![crate::message::Block::text(
                    self.id(),
                )]),
                stop_reason: crate::message::StopReason::EndTurn,
                usage: Usage::default(),
                refusal: None,
                model: "m".into(),
                malformed_tool_args: 0,
            })
        }
    }

    fn endpoint(local: bool, fail: bool) -> (Box<dyn Provider>, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        (
            Box::new(Site {
                local,
                fail,
                calls: Arc::clone(&calls),
            }),
            calls,
        )
    }

    fn local_only() -> CompletionRequest {
        let r = crate::quarantine::QuarantinedPass::new("m", 16)
            .local_only()
            .ask("q");
        assert!(r.local_only);
        r
    }

    /// `Failover` skips a fallback that is not local for a local-only
    /// request, as it skips one without structured output for a schema; an
    /// ordinary request still fails over to it.
    #[tokio::test]
    async fn a_local_only_request_never_fails_over_off_the_machine() {
        let (primary, _) = endpoint(true, true);
        let (remote, remote_calls) = endpoint(false, false);
        let (near, near_calls) = endpoint(true, false);
        let f = Failover::new(
            primary,
            vec![("remote".into(), remote), ("near".into(), near)],
        );
        assert!(f.local(), "the primary's answer");
        let r = f.complete(&local_only(), None).await.unwrap();
        assert_eq!(r.message.text(), "here");
        assert_eq!(remote_calls.load(Ordering::SeqCst), 0);
        assert_eq!(near_calls.load(Ordering::SeqCst), 1);

        // The control: the same chain, an ordinary request, reaches the
        // remote fallback first.
        let (primary, _) = endpoint(true, true);
        let (remote, remote_calls) = endpoint(false, false);
        let f = Failover::new(primary, vec![("remote".into(), remote)]);
        let plain = crate::quarantine::QuarantinedPass::new("m", 16).ask("q");
        assert_eq!(
            f.complete(&plain, None).await.unwrap().message.text(),
            "elsewhere"
        );
        assert_eq!(remote_calls.load(Ordering::SeqCst), 1);
    }

    /// A primary that is not local refuses by name and is never asked, and
    /// nothing falls over: the refusal is not transient.
    #[tokio::test]
    async fn a_remote_primary_refuses_a_local_only_request_by_name() {
        let (primary, primary_calls) = endpoint(false, false);
        let (near, near_calls) = endpoint(true, false);
        let f = Failover::new(primary, vec![("near".into(), near)]);
        assert!(!f.local());
        let err = f.complete(&local_only(), None).await.unwrap_err();
        assert!(err.downcast_ref::<LocalOnlyRefused>().is_some(), "{err:#}");
        assert_eq!(primary_calls.load(Ordering::SeqCst), 0);
        assert_eq!(near_calls.load(Ordering::SeqCst), 0);
    }

    /// `Halting`, around every provider `build` returns, forwards `local()`:
    /// left to a default it would answer for every provider in the process.
    #[test]
    fn halting_forwards_local() {
        static FLAG: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        for local in [true, false] {
            let (inner, _) = endpoint(local, false);
            let h = Halting {
                inner,
                halted: &FLAG,
            };
            assert_eq!(h.local(), local);
        }
        // And `build` computes it from the config.
        let built = build(&crate::config::ProviderConfig {
            kind: "local".into(),
            base_url: Some("http://127.0.0.1:8080".into()),
            ..Default::default()
        })
        .unwrap();
        assert!(built.local());
        let remote = build(&crate::config::ProviderConfig {
            kind: "anthropic".into(),
            api_key: Some("k".into()),
            ..Default::default()
        })
        .unwrap();
        assert!(!remote.local());
    }
}

#[cfg(test)]
mod halt_tests {
    use super::*;

    struct Answers;
    #[async_trait]
    impl Provider for Answers {
        fn local(&self) -> bool {
            true
        }
        fn id(&self) -> &str {
            "answers"
        }
        fn default_model(&self) -> &str {
            "m"
        }
        async fn complete(
            &self,
            _: &CompletionRequest,
            _: Option<&StreamSink>,
        ) -> Result<CompletionResponse> {
            Ok(CompletionResponse {
                message: crate::message::Message::assistant(vec![crate::message::Block::text(
                    "ok",
                )]),
                stop_reason: crate::message::StopReason::EndTurn,
                usage: Usage::default(),
                refusal: None,
                model: "m".into(),
                malformed_tool_args: 0,
            })
        }
    }

    /// Once halted, no request reaches the provider — and the refusal is not
    /// a transient `ProviderError`, so nothing retries it or fails it over.
    #[tokio::test]
    async fn a_halted_process_sends_no_model_request() {
        static FLAG: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let p = Halting {
            inner: Box::new(Answers),
            halted: &FLAG,
        };
        let req = CompletionRequest {
            response_schema: None,
            model: "m".into(),
            system: None,
            messages: vec![crate::message::Message::user("hi")],
            tools: vec![],
            max_tokens: 16,
            effort: None,
            thinking: false,
            cache_prompt: false,
            think: None,
            think_budget: None,
            local_only: false,
            trailing_notes: 0,
            tool_choice: crate::message::ToolChoice::Auto,
        };
        assert!(p.complete(&req, None).await.is_ok());
        FLAG.set("switched with --now".into()).unwrap();
        let err = p.complete(&req, None).await.unwrap_err();
        assert!(err.to_string().contains("switched with --now"), "{err}");
        assert!(err.downcast_ref::<retry::ProviderError>().is_none());
        assert_eq!(p.id(), "answers", "the wrapper is transparent otherwise");
    }
}

#[cfg(test)]
mod local_transport_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    #[tokio::test]
    async fn strict_local_transport_never_follows_a_redirect() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let response = if String::from_utf8_lossy(&buf[..n]).contains(" /start ") {
                    format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{address}/end\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".into()
                };
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let clients = HttpClients::loopback_only().unwrap();
        let response = clients
            .for_body(&serde_json::json!({}))
            .post(format!("http://{address}/start"))
            .body("synthetic evidence")
            .send()
            .await
            .unwrap();
        server.abort();
        assert_eq!(response.status(), reqwest::StatusCode::TEMPORARY_REDIRECT);
    }
}
