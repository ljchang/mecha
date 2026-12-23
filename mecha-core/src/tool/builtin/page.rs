//! An addressed schedule makes one fixed request before running its program.
//! Keep this separate from the tools a program can call.
use super::{check_url, vetted_client_builder, MAX_OUTPUT_BYTES};
use crate::config::SecurityConfig;
use crate::interpreter::Page;
use crate::tool::ToolCtx;
use crate::wait::Failure;
use anyhow::{ensure, Result};
use encoding_rs::{Encoding, UTF_8};
use reqwest::{header, Url};
use std::future::Future;

const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
/// Two strings, allowing six JSON bytes per input byte (escaped controls
/// cost more than charset expansion), plus the Result envelope.
pub const MAX_REPLY_BYTES: usize = 2 * 6 * MAX_BODY_BYTES + 1024;
const PAGE_USER_AGENT: &str = "Mozilla/5.0 (compatible; PageWatch/1.0)";
const PAGE_ACCEPT: &str = "text/html, text/plain;q=0.9, */*;q=0.5";

/// At the authoring boundary only. Stored addresses must already be in this form.
pub fn normalize(raw: &str) -> Result<String> {
    ensure!(
        raw.chars().count() <= 500 && !raw.chars().any(char::is_control),
        "Keep the web address to 500 characters without control characters."
    );
    let url = Url::parse(raw).map_err(|_| anyhow::anyhow!("Enter a complete https address."))?;
    ensure!(
        raw.get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
            && !raw.contains('\\')
            && !raw[8..]
                .split(['/', '?', '#'])
                .next()
                .is_none_or(|s| s.is_empty() || s.contains('@'))
            && permitted(&url),
        "Use an https address without login details or a # fragment."
    );
    Ok(url.into())
}

fn permitted(url: &Url) -> bool {
    url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.as_str().len() <= 500
        && url.as_str().bytes().all(|b| b.is_ascii_graphic())
}

/// The same two fixed headers on every hop, with no cookies, credentials,
/// proxy or automatic redirects. Resolve and pin each connection anew.
pub async fn fetch(address: &str, security: &SecurityConfig) -> Result<Page, Failure> {
    fetch_with(address, security, |client, request| async move {
        client
            .execute(request)
            .await
            .map_err(|_| Failure::PageFetch)
    })
    .await
}

async fn fetch_with<F: Future<Output = Result<reqwest::Response, Failure>>>(
    address: &str,
    security: &SecurityConfig,
    mut send: impl FnMut(reqwest::Client, reqwest::Request) -> F,
) -> Result<Page, Failure> {
    let mut url = Url::parse(address).map_err(|_| Failure::PageBlocked)?;
    if !permitted(&url) || url.as_str() != address {
        return Err(Failure::PageBlocked);
    }
    let ctx = ToolCtx {
        security: SecurityConfig {
            block_private_ips: true,
            ..security.clone()
        },
        ..ToolCtx::default()
    };
    for hop in 0..=5 {
        let vetted = check_url(url.as_str(), &ctx)
            .await
            .map_err(|_| Failure::PageBlocked)?;
        let client = vetted_client_builder(vetted.as_ref())
            .retry(reqwest::retry::never())
            .referer(false)
            .no_proxy()
            // Don't advertise encodings even if another crate enables
            // automatic decompression through Cargo feature unification.
            .no_gzip()
            .no_brotli()
            .no_zstd()
            .no_deflate()
            .build()
            .map_err(|_| Failure::PageFetch)?;
        let request = client
            .get(url.clone())
            .header(header::USER_AGENT, PAGE_USER_AGENT)
            .header(header::ACCEPT, PAGE_ACCEPT)
            .build()
            .map_err(|_| Failure::PageFetch)?;
        let response = send(client, request).await?;
        let status = response.status();
        if !status.is_redirection() {
            return body(response).await;
        }
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .ok_or(Failure::PageMoved)?;
        let next = url.join(location).map_err(|_| Failure::PageMoved)?;
        if hop == 5
            || !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
            || next.host() != url.host()
            || !permitted(&next)
        {
            return Err(Failure::PageMoved);
        }
        url = next;
    }
    Err(Failure::PageMoved)
}

pub(in crate::tool) async fn body(mut response: reqwest::Response) -> Result<Page, Failure> {
    if !response.status().is_success() {
        return Err(Failure::PageStatus);
    }
    let format = TextFormat::from_headers(response.headers()).ok_or(Failure::PageType)?;
    if response
        .content_length()
        .is_some_and(|n| n > MAX_BODY_BYTES as u64)
    {
        return Err(Failure::PageLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Failure::PageFetch)? {
        if chunk.len() > MAX_BODY_BYTES - bytes.len() {
            return Err(Failure::PageLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    format.inputs(&bytes)
}

/// Shared by http_fetch (including web_open) and the watch. Only chat
/// puts a display limit and an HTTP status line around the decoded body.
pub(super) struct TextFormat {
    html: bool,
    declared: Option<&'static Encoding>,
}

impl TextFormat {
    pub(super) fn from_headers(headers: &header::HeaderMap) -> Option<Self> {
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .trim();
        // Keep a text media type even when a bad parameter prevents parsing
        // its charset. In that case the remaining detection steps still apply.
        let mime = content_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let html = matches!(mime.as_str(), "text/html" | "application/xhtml+xml");
        if !(html
            || mime.starts_with("text/")
            || matches!(mime.as_str(), "application/json" | "application/xml")
            || (mime.starts_with("application/")
                && (mime.ends_with("+json") || mime.ends_with("+xml"))))
        {
            return None;
        }
        let declared = content_type.parse::<mime::Mime>().ok().and_then(|m| {
            Encoding::for_label_no_replacement(m.get_param(mime::CHARSET)?.as_str().as_bytes())
        });
        Some(Self { html, declared })
    }

    fn encoding(&self, bytes: &[u8]) -> &'static Encoding {
        self.declared
            .or_else(|| Encoding::for_bom(bytes).map(|(encoding, _)| encoding))
            .or_else(|| {
                // Charset labels and markup are ASCII. Tokenize only this
                // prefix so comments and scripts cannot supply a fake tag.
                if !self.html {
                    return None;
                }
                let prefix = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]);
                tokenize_html(&prefix).charset
            })
            .unwrap_or(UTF_8)
    }

    fn decode<'a>(&self, bytes: &'a [u8]) -> std::borrow::Cow<'a, str> {
        // Remove a matching BOM without allowing a conflicting one to
        // override the HTTP declaration. Replace malformed input with U+FFFD.
        self.encoding(bytes).decode_with_bom_removal(bytes).0
    }

    pub(super) fn chat_prefix(&self, bytes: &[u8]) -> (String, usize) {
        if bytes.len() <= MAX_OUTPUT_BYTES {
            let decoded = self.decode(bytes);
            if decoded.len() <= MAX_OUTPUT_BYTES {
                return (decoded.into_owned(), bytes.len());
            }
        }
        // Count source bytes shown even when transcoding expands them.
        let encoding = self.encoding(bytes);
        if encoding == UTF_8 {
            let raw = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
            let (text, shown) = super::lossy_prefix(raw, MAX_OUTPUT_BYTES);
            return (text, shown + bytes.len() - raw.len());
        }
        let mut text = String::with_capacity(MAX_OUTPUT_BYTES);
        let (_, shown, _) = encoding.new_decoder_with_bom_removal().decode_to_string(
            &bytes[..bytes.len().min(MAX_OUTPUT_BYTES)],
            &mut text,
            bytes.len() <= MAX_OUTPUT_BYTES,
        );
        (text, shown)
    }

    fn inputs(&self, bytes: &[u8]) -> Result<Page, Failure> {
        let decoded = self.decode(bytes);
        if decoded.contains('\0') {
            return Err(Failure::PageType);
        }
        let page_text = if self.html {
            let raw = tokenize_html(&decoded).text;
            let mut text = String::new();
            for line in raw.lines().map(str::trim).filter(|line| !line.is_empty()) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(line);
            }
            text
        } else {
            decoded.to_string()
        };
        Ok(Page {
            page: decoded.into_owned(),
            page_text,
        })
    }
}

struct Html {
    text: String,
    charset: Option<&'static Encoding>,
}

// Tokenize only. No resource loads, script execution or recursive DOM walk.
fn tokenize_html(html: &str) -> Html {
    use html5ever::tokenizer::{
        states::RawKind, BufferQueue, StartTag, Token, TokenSink, TokenSinkResult, Tokenizer,
    };
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Text {
        raw: Cell<bool>,
        text: RefCell<String>,
        charset: Cell<Option<&'static Encoding>>,
    }
    impl TokenSink for Text {
        type Handle = ();
        fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
            match token {
                Token::CharacterTokens(s) if !self.raw.get() => self.text.borrow_mut().push_str(&s),
                Token::TagToken(tag) => {
                    let name = tag.name.as_ref();
                    if name == "meta" && tag.kind == StartTag && self.charset.get().is_none() {
                        let label = tag.attrs.iter().find(|attr| &*attr.name.local == "charset");
                        self.charset.set(label.and_then(|attr| {
                            Encoding::for_label_no_replacement(attr.value.as_bytes())
                        }));
                    }
                    if matches!(name, "script" | "style") {
                        self.raw.set(tag.kind == StartTag);
                        if self.raw.get() {
                            return TokenSinkResult::RawData(if name == "script" {
                                RawKind::ScriptData
                            } else {
                                RawKind::Rawtext
                            });
                        }
                    }
                    if matches!(
                        name,
                        "br" | "p"
                            | "div"
                            | "section"
                            | "li"
                            | "tr"
                            | "td"
                            | "th"
                            | "body"
                            | "title"
                            | "h1"
                            | "h2"
                            | "h3"
                            | "h4"
                            | "h5"
                            | "h6"
                    ) {
                        self.text.borrow_mut().push('\n');
                    }
                }
                _ => {}
            }
            TokenSinkResult::Continue
        }
    }
    let input = BufferQueue::default();
    input.push_back(html.into());
    let tokens = Tokenizer::new(Text::default(), Default::default());
    let _ = tokens.feed(&input);
    tokens.end();
    Html {
        text: tokens.sink.text.into_inner(),
        charset: tokens.sink.charset.get(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::builtin::{chat_response, Fetched};
    use std::future::ready;

    #[test]
    fn page_address_is_bounded_and_normalized_before_review() {
        assert_eq!(
            normalize("HTTPS://EXAMPLE.ORG:443/a/../café?q=@x").unwrap(),
            "https://example.org/caf%C3%A9?q=@x"
        );
        for bad in [
            "http://example.org/",
            "file:///x",
            "https://u:p@example.org/",
            "https://@example.org/",
            "https://example.org/#other",
            "https://ex\nample.org/",
            "https:///example.org/",
        ] {
            assert!(normalize(bad).is_err(), "{bad:?}");
        }
        let mut max = "https://example.org/".to_string();
        max.push_str(&"x".repeat(500 - max.len()));
        assert_eq!(normalize(&max).unwrap(), max);
        assert!(normalize(&(max.clone() + "x")).is_err());
        assert!(normalize(&format!("{}é", &max[..499])).is_err());
    }

    #[tokio::test]
    async fn page_get_is_bare_and_only_same_host_https_redirects_can_continue() {
        let url = "https://93.184.216.34/status?x=42";
        for (location, allowed) in [
            ("/next", true),
            ("https://93.184.216.34/next", true),
            ("http://93.184.216.34/next", false),
            ("//93.184.216.35/next", false),
            ("https://user@93.184.216.34/next", false),
            ("https://127.0.0.1/", false),
            ("https://169.254.169.254/", false),
        ] {
            let mut count = 0;
            let result = fetch_with(url, &SecurityConfig::default(), |_, request| {
                count += 1;
                assert_eq!(request.method(), reqwest::Method::GET);
                assert_eq!(request.url().as_str(), if count == 1 { url } else { "https://93.184.216.34/next" });
                assert!(request.body().is_none());
                assert_eq!(request.headers().len(), 2);
                assert_eq!(request.headers()["user-agent"], "Mozilla/5.0 (compatible; PageWatch/1.0)");
                assert_eq!(request.headers()["accept"], "text/html, text/plain;q=0.9, */*;q=0.5");
                let response = if count == 1 {
                    http::Response::builder().status(302).header("location", location)
                        .header("set-cookie", "track=me").body("").unwrap()
                } else {
                    http::Response::builder().header("content-type", "Text/HTML; charset=utf-8")
                        .body("<p>one &amp; two</p><script>secret()</script><style>b{}</style><div>three</div>").unwrap()
                };
                ready(Ok(response.into()))
            }).await;
            if allowed {
                assert_eq!(result.unwrap().page_text, "one & two\nthree");
                assert_eq!(count, 2);
            } else {
                assert_eq!(result, Err(Failure::PageMoved));
                assert_eq!(count, 1);
            }
        }
    }

    #[tokio::test]
    async fn page_request_on_the_wire_carries_only_the_reviewed_target() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(e)
                if e.kind() == std::io::ErrorKind::PermissionDenied
                    && std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none() =>
            {
                eprintln!("skipping wire check because loopback is unavailable: {e}");
                return;
            }
            Err(e) => panic!("loopback unavailable: {e}"),
        };
        let endpoint = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(socket.read_u8().await.unwrap());
            }
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nok",
                )
                .await
                .unwrap();
            String::from_utf8(head).unwrap()
        });
        // As in the http_fetch body test, only the local fixture can opt
        // out. Capture the production request immediately before transport.
        let ctx = ToolCtx {
            security: SecurityConfig {
                block_private_ips: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let target = format!("http://{endpoint}/stock?x=a%20b");
        assert!(check_url(&target, &ctx).await.unwrap().is_none());
        let answer = fetch_with(
            "https://93.184.216.34/stock?x=a%20b",
            &ctx.security,
            |client, mut request| async move {
                let url = request.url_mut();
                url.set_scheme("http").unwrap();
                url.set_ip_host(endpoint.ip()).unwrap();
                url.set_port(Some(endpoint.port())).unwrap();
                client
                    .execute(request)
                    .await
                    .map_err(|_| Failure::PageFetch)
            },
        )
        .await
        .unwrap();
        assert_eq!(answer.page, "ok");
        assert_eq!(answer.page_text, "ok");
        let request = server.await.unwrap();
        let host = endpoint.to_string();
        let mut lines = request.lines();
        assert_eq!(lines.next(), Some("GET /stock?x=a%20b HTTP/1.1"));
        let mut headers = lines
            .take_while(|line| !line.is_empty())
            .map(|line| {
                let (name, value) = line.split_once(':').unwrap();
                (name.to_ascii_lowercase(), value.trim())
            })
            .collect::<Vec<_>>();
        headers.sort_unstable();
        assert_eq!(
            headers,
            [
                ("accept".into(), "text/html, text/plain;q=0.9, */*;q=0.5"),
                ("host".into(), host.as_str()),
                (
                    "user-agent".into(),
                    "Mozilla/5.0 (compatible; PageWatch/1.0)"
                ),
            ]
        );
    }

    fn response(kind: &str, data: impl Into<reqwest::Body>) -> reqwest::Response {
        http::Response::builder()
            .header("content-type", kind)
            .body(data.into())
            .unwrap()
            .into()
    }

    #[tokio::test]
    async fn page_only_limits_the_body_before_decoding_and_extraction() {
        // Large, mostly invisible HTML. An extra byte inside the comment
        // does not change the extracted text, so only the body cap can fail.
        let cap = 2 * 1024 * 1024;
        let html = |size| {
            let padding = "x".repeat(size - "<!----><p>open</p>".len());
            format!("<!--{padding}--><p>open</p>")
        };
        assert_eq!(
            body(response("text/html", html(cap)))
                .await
                .unwrap()
                .page_text,
            "open"
        );
        assert_eq!(
            body(response("text/html", html(cap + 1))).await,
            Err(Failure::PageLarge)
        );
        // No declared length. The last chunk must fail even though the
        // preceding chunks already contained a complete, readable page.
        let chunks = futures::stream::iter([
            Ok::<_, std::io::Error>(html(cap).into_bytes()),
            Ok(vec![b' ']),
        ]);
        let streamed = response("text/html", reqwest::Body::wrap_stream(chunks));
        assert!(streamed.content_length().is_none());
        assert_eq!(body(streamed).await, Err(Failure::PageLarge));

        let exact = "é".repeat(100_001);
        let markup = format!("<p>{exact}</p>");
        let inputs = body(response("text/html", markup.clone())).await.unwrap();
        assert_eq!(inputs.page, markup);
        assert_eq!(inputs.page_text, exact);

        let expanded = body(response(
            "text/plain; charset=windows-1252",
            vec![0x80; cap],
        ))
        .await
        .unwrap();
        assert_eq!(expanded.page, "€".repeat(cap));
        assert_eq!(expanded.page_text, expanded.page);
    }

    #[tokio::test]
    async fn page_body_matches_chat_decoding_and_only_the_body_keeps_links() {
        for (kind, bytes, expected) in [
            (
                "text/html; charset=windows-1252",
                &b"<a href='/42'>\x80</a>"[..],
                "<a href='/42'>€</a>",
            ),
            (
                "text/html",
                &b"<meta charset=windows-1252><a href='/42'>\x80</a>"[..],
                "<meta charset=windows-1252><a href='/42'>€</a>",
            ),
            (
                "text/html",
                &b"\xef\xbb\xbf<a href='/42'>\xe2\x82\xac</a>"[..],
                "<a href='/42'>€</a>",
            ),
        ] {
            let Fetched::Done(chat) = chat_response(response(kind, bytes)).await else {
                panic!("unexpected redirect");
            };
            let inputs = body(response(kind, bytes)).await.unwrap();
            assert_eq!(inputs.page, expected);
            assert_eq!(chat.content, format!("HTTP 200 OK\n\n{}", inputs.page));
            assert_eq!(inputs.page_text, "€");
        }
    }

    #[tokio::test]
    async fn page_keeps_the_part_cut_from_chat_and_chat_counts_source_bytes() {
        let kind = "text/plain; charset=windows-1252";
        let bytes = vec![0x80; 100_000];
        let Fetched::Done(chat) = chat_response(response(kind, bytes.clone())).await else {
            panic!("unexpected redirect");
        };
        let (notice, shown) = chat.content.split_once("\n\n").unwrap();
        assert!(notice.contains("100000 bytes"));
        assert!(notice.contains(&format!("first {} are shown", shown.chars().count())));
        assert!(shown.len() <= MAX_OUTPUT_BYTES);
        let inputs = body(response(kind, bytes)).await.unwrap();
        assert_eq!(inputs.page, "€".repeat(100_000));
        assert!(inputs.page.starts_with(shown));
        assert_eq!(inputs.page_text, inputs.page);
    }

    #[tokio::test]
    async fn page_charset_prefers_header_then_bom_then_early_html_meta_then_utf8() {
        let conflicting = b"<meta charset=utf-8><p>\x80</p>";
        assert_eq!(
            body(response(
                "text/html; Charset=\"windows-1252\"",
                &conflicting[..]
            ))
            .await
            .unwrap()
            .page_text,
            "€"
        );
        // The UTF-8 declaration must win even over a conflicting UTF-16 BOM.
        assert_eq!(
            body(response("text/plain; charset=utf-8", &b"\xff\xfehi"[..]))
                .await
                .unwrap()
                .page_text,
            "��hi"
        );
        let utf16: Vec<u8> = "\u{feff}<meta charset=windows-1252><p>café</p>"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            body(response("text/html", utf16)).await.unwrap().page_text,
            "café"
        );
        assert_eq!(
            body(response("text/plain", &b"\xef\xbb\xbfhello"[..]))
                .await
                .unwrap()
                .page_text,
            "hello"
        );
        let meta = "<!--<meta charset=utf-8>--><META data-x='>' CHARSET='windows-1252'>";
        for (end, expected) in [(1024, "€"), (1025, "�")] {
            let mut bytes = " ".repeat(end - meta.len()).into_bytes();
            bytes.extend_from_slice(meta.as_bytes());
            bytes.push(0x80);
            assert_eq!(
                body(response("text/html; charset=unknown", bytes))
                    .await
                    .unwrap()
                    .page_text,
                expected
            );
        }
        assert_eq!(
            body(response("text/plain", "東京"))
                .await
                .unwrap()
                .page_text,
            "東京"
        );
        assert_eq!(
            body(response(
                "text/plain",
                &b"<meta charset=windows-1252>\x80"[..]
            ))
            .await
            .unwrap()
            .page_text,
            "<meta charset=windows-1252>�"
        );
    }

    #[tokio::test]
    async fn page_replaces_invalid_sequences_but_rejects_decoded_nuls() {
        for _ in 0..2 {
            assert_eq!(
                body(response("text/plain", &b"a\xffb\xe2\x82"[..]))
                    .await
                    .unwrap()
                    .page_text,
                "a�b�"
            );
        }
        assert_eq!(
            body(response("text/plain", "a\0b")).await,
            Err(Failure::PageType)
        );
        assert_eq!(
            body(response("text/html", "<script>\0</script><p>ok</p>")).await,
            Err(Failure::PageType)
        );
        assert_eq!(
            body(response("text/plain; charset=utf-16le", &b"a\0b\0"[..]))
                .await
                .unwrap()
                .page_text,
            "ab"
        );
    }

    #[tokio::test]
    async fn page_with_no_extracted_text_still_reaches_the_program() {
        for (kind, data) in [
            (
                "text/html",
                "<script>render()</script><style>body{}</style>",
            ),
            ("text/plain", "  \n "),
        ] {
            let inputs = body(response(kind, data)).await.unwrap();
            assert_eq!(inputs.page, data);
            assert!(inputs.page_text.trim().is_empty());
        }
    }

    #[test]
    fn page_moved_explains_how_to_find_the_new_address() {
        let moved = Failure::PageMoved.reason();
        assert!(moved.contains("browser") && moved.contains("address it ends at"));
    }

    #[tokio::test]
    async fn page_refuses_private_dns_and_incomplete_or_nontext_answers() {
        let policy = SecurityConfig {
            block_private_ips: false,
            ..Default::default()
        };
        for address in ["https://localhost/", "https://[::1]/", "https://127.0.0.1/"] {
            let result = fetch_with(address, &policy, |_, _| ready(Err(Failure::PageFetch))).await;
            assert_eq!(result, Err(Failure::PageBlocked));
        }
        for (status, kind, size, expected) in [
            (404, "text/html", 0, Failure::PageStatus),
            (200, "image/png", 10, Failure::PageType),
            (200, "text/plain", MAX_BODY_BYTES + 1, Failure::PageLarge),
        ] {
            let response = http::Response::builder()
                .status(status)
                .header("content-type", kind)
                .body(vec![b'x'; size])
                .unwrap();
            assert_eq!(body(response.into()).await, Err(expected));
        }
        let response = http::Response::builder()
            .header("content-type", "text/plain")
            .body(vec![b'x'; MAX_BODY_BYTES])
            .unwrap();
        assert_eq!(
            body(response.into()).await.unwrap().page.len(),
            MAX_BODY_BYTES
        );
        assert_eq!(
            serde_json::from_str::<Failure>(r#""future_page_error""#).unwrap(),
            Failure::Unavailable
        );
    }
}
