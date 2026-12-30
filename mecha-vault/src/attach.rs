//! Attach: a token goes on a request to its entry's one host, and nothing
//! comes back but the answer.
//!
//! The caller names a method and a path, never a host. Everything else is
//! the entry's: where the request goes, which requests it may be, and how
//! the token is carried (docs/VAULT-DESIGN.md §3).
//!
//! **Every hop is vetted the same way.** The vault resolves the name
//! itself, refuses it when any answer is an internal address
//! (`mecha-netguard`), and pins the connection to the addresses it vetted,
//! so the name is never resolved a second time between the check and the
//! connection. No proxy is used and no redirect is followed by the client.
//!
//! **A redirect or a returned link is a new hop, and the key never
//! follows it off the entry's host.** Back to the entry's own host, it is
//! a new request, checked against the entry's list like the first. To
//! another host it is taken only when the entry lists that host, only as
//! a `GET`, only once, and with nothing attached: [`link`] takes no
//! secret, so there is none in scope to send.

use crate::entry::{Carried, Entry, Kind, Method, Origin};
use crate::seal::Secret;
use crate::sigv4::{self, Scope, Signed};
use crate::store::written_as;
use reqwest::header::{HeaderName, HeaderValue, CONTENT_TYPE, LOCATION};
use reqwest::Url;
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::time::Duration;
use zeroize::Zeroizing;

/// Requests to the entry's own host in one call: the first, and the
/// redirects on that host it may be answered with.
const OWN_HOST_HOPS: usize = 3;

type Resolving = Pin<Box<dyn Future<Output = Vec<SocketAddr>> + Send>>;

/// How a name becomes a connection. Production's is [`Net::system`]; a
/// test brings its own so that what reaches a listener can be measured.
pub struct Net {
    resolve: Box<dyn Fn(String, u16) -> Resolving + Send + Sync>,
    internal: fn(&IpAddr) -> bool,
    scheme: &'static str,
    /// Whether a link may name a port. Never in production: a listed host
    /// is listed for the scheme's own port.
    any_port: bool,
}

impl Net {
    /// `https`, the system's resolver, and the one list of internal
    /// addresses.
    pub fn system() -> Net {
        Net {
            resolve: Box::new(|host, port| {
                Box::pin(async move {
                    tokio::net::lookup_host((host.as_str(), port))
                        .await
                        .map(|found| found.collect())
                        .unwrap_or_default()
                })
            }),
            internal: mecha_netguard::is_internal,
            scheme: "https",
            any_port: false,
        }
    }
}

#[cfg(test)]
impl Net {
    /// Plain HTTP to fixed addresses, for a test that listens on loopback.
    pub(crate) fn fixed(names: Vec<(&'static str, IpAddr)>) -> Net {
        Net {
            resolve: Box::new(move |host, port| {
                let found: Vec<SocketAddr> = names
                    .iter()
                    .filter(|(name, _)| *name == host)
                    .map(|(_, ip)| SocketAddr::new(*ip, port))
                    .collect();
                Box::pin(async move { found })
            }),
            internal: |_| false,
            scheme: "http",
            any_port: true,
        }
    }

    /// The same, with the real list of internal addresses.
    #[cfg(target_os = "macos")]
    pub(crate) fn refusing_internal(self) -> Net {
        Net {
            internal: mecha_netguard::is_internal,
            ..self
        }
    }
}

/// What one call may take.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// The most bytes of an answer's body that are read.
    pub max_bytes: usize,
    /// How long one hop may take, connection to last byte.
    pub hop: Duration,
}

/// What came back. The status is the server's and is not judged here: a
/// 404 is an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
    /// The host that answered: the entry's, or the one hop's.
    pub host: String,
}

/// Why nothing was sent, or why what came back was not used. None of
/// these holds a value or a server's own prose. Two hold something a
/// server chose: `NotListed` after a redirect on the entry's own host
/// names the path the server sent the request to, and the hop refusals
/// name the host. Both have been through `Url`, so they are a
/// percent-encoded path and a host name and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The entry is not one this request is made with: a password is
    /// filled, a signing key signs, and a token does neither.
    NotAttached(Kind),
    /// The entry does not list this request.
    NotListed { method: Method, target: String },
    /// The value cannot be written as a header.
    Unsendable,
    /// The value is one that is traded for a pass, and no pass was given:
    /// it goes on no request itself.
    OnlyTraded,
    /// The vendor did not trade the secret for a pass. `status` is 200
    /// when what it sent was not one.
    NoPass { status: u16 },
    /// The answer has the key in it, so it is not handed over.
    HoldsKey,
    /// The name did not resolve.
    Unresolved { host: String },
    /// The name resolves to this machine or its networks.
    Internal { host: String },
    /// A redirect or a link that cannot be read as one: no target, not
    /// this scheme, a port, or a name and password in it.
    BadHop,
    /// A redirect or a link to a host the entry does not list.
    HopNotListed { host: String },
    /// The one hop answered with another redirect.
    SecondHop { host: String },
    /// A redirect that asks for the request to be sent again as it was,
    /// which only a `GET` may be.
    HopKeepsMethod,
    /// More redirects on the entry's own host than one call takes.
    TooManyHops,
    /// The answer is larger than the caller will take.
    TooLarge { limit: usize },
    /// The request could not be made, or the answer could not be read.
    Transport { host: String, why: String },
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::NotAttached(kind) => write!(f, "a {kind} is not sent on a request"),
            Refused::NotListed { method, target } => {
                write!(f, "the entry does not list {method} {target}")
            }
            Refused::Unsendable => f.write_str("the value cannot be written as a header"),
            Refused::OnlyTraded => {
                f.write_str("the value is only traded for a pass, and goes on no request itself")
            }
            Refused::NoPass { status: 200 } => {
                f.write_str("the vendor's answer to the sign-in is not a pass")
            }
            Refused::NoPass { status } => {
                write!(f, "the vendor did not accept the sign-in (status {status})")
            }
            Refused::HoldsKey => {
                f.write_str("the vendor's answer has the key in it, so it is not handed over")
            }
            Refused::Unresolved { host } => write!(f, "{host} did not resolve"),
            Refused::Internal { host } => write!(
                f,
                "{host} resolves to an address on this machine or its networks"
            ),
            Refused::BadHop => f.write_str("the redirect or link cannot be followed"),
            Refused::HopNotListed { host } => {
                write!(f, "the entry does not list {host} as a host to follow to")
            }
            Refused::SecondHop { host } => write!(f, "{host} answered with another redirect"),
            Refused::HopKeepsMethod => {
                f.write_str("the redirect asks for the request to be sent again as it was")
            }
            Refused::TooManyHops => f.write_str("too many redirects on the entry's host"),
            Refused::TooLarge { limit } => write!(f, "the answer is larger than {limit} bytes"),
            Refused::Transport { host, why } => write!(f, "the request to {host} failed: {why}"),
        }
    }
}

impl std::error::Error for Refused {}

impl Refused {
    /// The same refusal in words that hold nothing a server chose: no
    /// host, since the host of a redirect is the server's text, no
    /// target, and none of a transport error's own words. What crosses
    /// the socket is this, never `Display`.
    pub fn in_fixed_words(&self) -> String {
        match self {
            Refused::NotAttached(_)
            | Refused::Unsendable
            | Refused::OnlyTraded
            | Refused::NoPass { .. }
            | Refused::HoldsKey
            | Refused::BadHop
            | Refused::HopKeepsMethod
            | Refused::TooManyHops
            | Refused::TooLarge { .. } => self.to_string(),
            Refused::NotListed { method, .. } => {
                format!("the entry does not list a {method} request that was to be made")
            }
            Refused::Unresolved { .. } => "a host a request was for did not resolve".into(),
            Refused::Internal { .. } => {
                "a host a request was for resolves to an address on this machine or its networks"
                    .into()
            }
            Refused::HopNotListed { .. } => {
                "the vendor sent the request on to a host the entry does not list".into()
            }
            Refused::SecondHop { .. } => {
                "the host the vendor sent the request on to answered with another redirect".into()
            }
            Refused::Transport { .. } => "a request failed before its answer was read".into(),
        }
    }
}

/// One request to one URL, vetted and pinned. `headers` has the one the
/// token rides in, when this hop has one. `body` is a type and its bytes,
/// and only a sign-in or a signed request has one.
async fn hop(
    net: &Net,
    url: &Url,
    method: Method,
    headers: &[(HeaderName, HeaderValue)],
    body: Option<(&'static str, &[u8])>,
    limits: &Limits,
) -> Result<reqwest::Response, Refused> {
    let host = url.host_str().ok_or(Refused::BadHop)?.to_string();
    let port = url.port_or_known_default().ok_or(Refused::BadHop)?;
    let addrs = (net.resolve)(host.clone(), port).await;
    if addrs.is_empty() {
        return Err(Refused::Unresolved { host });
    }
    // Every answer, not the first: a name with one public address and one
    // internal one is how the second gets connected to.
    if addrs.iter().any(|a| (net.internal)(&a.ip())) {
        return Err(Refused::Internal { host });
    }
    let failed = |e: reqwest::Error| Refused::Transport {
        host: host.clone(),
        // The URL holds the path and query; the error's own words do not
        // need it, and it is the caller's to log or not.
        why: e.without_url().to_string(),
    };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&host, &addrs)
        // A proxy would resolve the name itself, and the addresses vetted
        // above would not be the ones connected to.
        .no_proxy()
        .https_only(net.scheme == "https")
        .timeout(limits.hop)
        .user_agent("mecha-vault")
        .build()
        .map_err(failed)?;
    let method = reqwest::Method::from_bytes(method.as_str().as_bytes())
        .expect("every method an entry lists is one");
    let mut request = client.request(method, url.clone());
    for (name, value) in headers {
        request = request.header(name, value);
    }
    if let Some((of, body)) = body {
        // The client's copy is not wiped, like a header's.
        request = request.header(CONTENT_TYPE, of).body(body.to_vec());
    }
    request.send().await.map_err(failed)
}

/// The redirects that are followed. Narrower than "any 3xx" on purpose: a
/// `300` or a `305` with a `Location` comes back as an answer and is not
/// followed.
fn redirects(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

async fn answer(
    mut response: reqwest::Response,
    host: &str,
    limits: &Limits,
) -> Result<Answer, Refused> {
    let too_large = Refused::TooLarge {
        limit: limits.max_bytes,
    };
    // Said up front, it is refused before a byte is read.
    if response
        .content_length()
        .is_some_and(|len| len > limits.max_bytes as u64)
    {
        return Err(too_large);
    }
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let mut body = Vec::new();
    loop {
        let chunk = response.chunk().await.map_err(|e| Refused::Transport {
            host: host.to_string(),
            why: e.without_url().to_string(),
        })?;
        let Some(chunk) = chunk else { break };
        if body.len() + chunk.len() > limits.max_bytes {
            return Err(too_large);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Answer {
        status,
        content_type,
        body,
        host: host.to_string(),
    })
}

/// A pass a client secret was traded for. Its own type, so that a secret
/// which is only ever traded cannot be sent in the pass's place.
pub(crate) struct Pass(Secret);

impl Pass {
    /// Whether these bytes hold the pass.
    pub(crate) fn is_in(&self, bytes: &[u8]) -> bool {
        holds(bytes, &self.0)
    }
}

/// Whether an answer holds a value, as it was sent or in a form an answer
/// would write it in. A backstop for a vendor that echoes a request back,
/// not a search for every encoding of it.
pub(crate) fn holds(bytes: &[u8], secret: &Secret) -> bool {
    let has = |form: &[u8]| bytes.windows(form.len()).any(|w| w == form);
    has(secret.expose())
        || std::str::from_utf8(secret.expose())
            .is_ok_and(|value| written_as(value).iter().any(|form| has(form.as_bytes())))
}

/// What goes in the entry's header: the stored value, or a pass.
pub(crate) enum Value<'a> {
    Stored(&'a Secret),
    Pass(&'a Pass),
}

fn origin_url(net: &Net, origin: &Origin, target: &str) -> Result<Url, Refused> {
    let at = match (net.scheme, origin.port()) {
        ("https", 443) | ("http", 80) => format!("{}://{}{target}", net.scheme, origin.host()),
        (scheme, port) => format!("{scheme}://{}:{port}{target}", origin.host()),
    };
    // What the entry's rules let through is plain segments and plain query
    // values, so this parses to the host it was built from. Checked all
    // the same, since the token goes where this says.
    let url = Url::parse(&at).map_err(|_| Refused::BadHop)?;
    if url.host_str() != Some(origin.host()) || !url.username().is_empty() {
        return Err(Refused::BadHop);
    }
    Ok(url)
}

/// Appends a form value, percent-encoded, to a buffer that is wiped.
fn form_value(form: &mut Zeroizing<Vec<u8>>, value: &[u8]) {
    for &b in value {
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-') {
            form.push(b);
        } else {
            let hex = |n: u8| b"0123456789ABCDEF"[n as usize];
            form.extend([b'%', hex(b >> 4), hex(b & 15)]);
        }
    }
}

/// Trades the entry's client secret for a pass, by OAuth's client
/// credentials grant: one `POST` to the one path the entry was sealed
/// with, on its own host. No redirect is followed, since the secret is in
/// the body. Gives the pass and the seconds the vendor says it lasts.
pub(crate) async fn trade(
    net: &Net,
    entry: &Entry,
    client_id: &str,
    secret: &Secret,
    limits: &Limits,
) -> Result<(Pass, u64), Refused> {
    let kind = entry.handle.kind();
    let (Kind::ApiToken, Some(Carried::Traded(path)), Some(origin)) =
        (kind, entry.carried.as_ref(), entry.origins.first())
    else {
        return Err(Refused::NotAttached(kind));
    };
    let url = origin_url(net, origin, path)?;
    // Room for the longest there is, so that it never grows and leaves a
    // copy of the secret behind.
    let room = 128 + 3 * (client_id.len() + secret.expose().len());
    let mut form = Zeroizing::new(Vec::with_capacity(room));
    form.extend_from_slice(b"grant_type=client_credentials&client_id=");
    form_value(&mut form, client_id.as_bytes());
    form.extend_from_slice(b"&client_secret=");
    form_value(&mut form, secret.expose());
    let body = ("application/x-www-form-urlencoded", form.as_slice());
    let response = hop(net, &url, Method::Post, &[], Some(body), limits).await?;
    let status = response.status().as_u16();
    if status != 200 {
        // Its words are not read: they can quote what was sent.
        return Err(Refused::NoPass { status });
    }
    let limits = Limits {
        max_bytes: limits.max_bytes.min(64 * 1024),
        ..*limits
    };
    let body = Zeroizing::new(answer(response, origin.host(), &limits).await?.body);
    #[derive(serde::Deserialize)]
    struct Granted {
        access_token: String,
        #[serde(default)]
        expires_in: u64,
    }
    let not_one = Refused::NoPass { status };
    let granted: Granted = serde_json::from_slice(&body).map_err(|_| not_one.clone())?;
    // One word of plain characters, so it is one header and nothing more.
    if !granted.access_token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(not_one);
    }
    let pass = Secret::new(granted.access_token.into_bytes()).map_err(|_| not_one)?;
    Ok((Pass(pass), granted.expires_in))
}

/// Sends one request the entry lists, with its token attached.
///
/// `target` is a path and, after a `?`, a query. The host is the entry's.
/// The caller has the entry and its value from the store, which hands
/// them over only for an approved entry.
pub async fn send(
    net: &Net,
    entry: &Entry,
    secret: &Secret,
    method: Method,
    target: &str,
    limits: &Limits,
) -> Result<Answer, Refused> {
    send_with(
        net,
        entry,
        Value::Stored(secret),
        &BTreeMap::new(),
        method,
        target,
        limits,
    )
    .await
}

/// The same, with a pass where the entry's secret is traded for one, and
/// with `fixed`: headers its definition states, which go to the entry's
/// own host as the token does and on no other hop.
pub(crate) async fn send_with(
    net: &Net,
    entry: &Entry,
    value: Value<'_>,
    fixed: &BTreeMap<String, String>,
    method: Method,
    target: &str,
    limits: &Limits,
) -> Result<Answer, Refused> {
    let kind = entry.handle.kind();
    let (Kind::ApiToken, Some(carried), Some(origin)) =
        (kind, entry.carried.as_ref(), entry.origins.first())
    else {
        return Err(Refused::NotAttached(kind));
    };
    let secret = match (carried, value) {
        (Carried::Traded(_), Value::Pass(Pass(pass))) => pass,
        // The stored value of such an entry is never put on a request.
        (Carried::Traded(_), Value::Stored(_)) => return Err(Refused::OnlyTraded),
        (_, Value::Stored(secret)) => secret,
        (_, Value::Pass(_)) => return Err(Refused::Unsendable),
    };
    let name =
        HeaderName::from_bytes(carried.header().as_bytes()).map_err(|_| Refused::Unsendable)?;
    let mut line = Zeroizing::new(carried.prefix().as_bytes().to_vec());
    line.extend_from_slice(secret.expose());
    // A value with a line break in it would be a second header.
    let mut value = HeaderValue::from_bytes(&line).map_err(|_| Refused::Unsendable)?;
    // Kept out of the client's own debug output. The header's bytes are
    // the client's to hold and are not wiped; a process that can read the
    // vault's memory is outside what any of this protects against.
    value.set_sensitive(true);
    let mut headers = vec![(name, value)];
    for (name, value) in fixed {
        headers.push((
            HeaderName::from_bytes(name.as_bytes()).map_err(|_| Refused::Unsendable)?,
            HeaderValue::from_str(value).map_err(|_| Refused::Unsendable)?,
        ));
    }

    let mut method = method;
    let mut target = target.to_string();
    for _ in 0..OWN_HOST_HOPS {
        // Checked on every pass: a redirect on the entry's own host is a
        // new request, and gets no more than the first one would.
        if !entry.admits(method, &target) {
            return Err(Refused::NotListed { method, target });
        }
        let url = origin_url(net, origin, &target)?;
        let response = hop(net, &url, method, &headers, None, limits).await?;
        let status = response.status().as_u16();
        if !redirects(status) {
            return answer(response, origin.host(), limits).await;
        }
        let to = response
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|to| url.join(to).ok())
            .ok_or(Refused::BadHop)?;
        // 307 and 308 ask for the same request again, body and all. Only
        // a read is sent twice on a server's say-so.
        if matches!(status, 307 | 308) && !matches!(method, Method::Get | Method::Head) {
            return Err(Refused::HopKeepsMethod);
        }
        let own = to.scheme() == url.scheme()
            && to.host_str() == url.host_str()
            && to.port_or_known_default() == url.port_or_known_default();
        if !own {
            return link_hop(net, entry, to, limits).await;
        }
        if method != Method::Head {
            method = Method::Get;
        }
        target = match to.query() {
            Some(query) => format!("{}?{query}", to.path()),
            None => to.path().to_string(),
        };
    }
    Err(Refused::TooManyHops)
}

/// Sends one signed request: a `POST` of `body` to the entry's host, with
/// `target` as the operation. The secret signs it and is not in it. No
/// redirect is followed; one is an answer like another. The operation and
/// the body are the vault's own ([`crate::aws`]), never a caller's.
pub(crate) async fn signed(
    net: &Net,
    entry: &Entry,
    secret: &Secret,
    scope: &Scope<'_>,
    (target, body): (&'static str, &[u8]),
    now: u64,
    limits: &Limits,
) -> Result<Answer, Refused> {
    const OF: &str = "application/x-amz-json-1.0";
    let kind = entry.handle.kind();
    let (Kind::SigningKey, Some(origin)) = (kind, entry.origins.first()) else {
        return Err(Refused::NotAttached(kind));
    };
    if !entry.admits(Method::Post, "/") {
        return Err(Refused::NotListed {
            method: Method::Post,
            target: "/".into(),
        });
    }
    let url = origin_url(net, origin, "/")?;
    // As the client writes it: the port only where it is not the scheme's.
    let host = match url.port() {
        Some(port) => format!("{}:{port}", origin.host()),
        None => origin.host().to_string(),
    };
    let stamp = sigv4::stamp(now);
    let line = sigv4::authorization(
        secret,
        scope,
        &stamp,
        &Signed {
            method: "POST",
            path: "/",
            query: "",
            headers: &[
                ("content-type", OF),
                ("host", &host),
                ("x-amz-date", &stamp),
                ("x-amz-target", target),
            ],
            body,
        },
    );
    let value = |text: &str| HeaderValue::from_str(text).map_err(|_| Refused::Unsendable);
    let mut signature = value(&line)?;
    signature.set_sensitive(true);
    let headers = [
        (HeaderName::from_static("authorization"), signature),
        (HeaderName::from_static("x-amz-date"), value(&stamp)?),
        (HeaderName::from_static("x-amz-target"), value(target)?),
    ];
    let response = hop(net, &url, Method::Post, &headers, Some((OF, body)), limits).await?;
    answer(response, origin.host(), limits).await
}

/// Fetches a link an answer returned: the file an invoice endpoint points
/// at, on a file store's host. It is the off-host hop, by the same code:
/// a host the entry lists, a `GET`, once, and nothing attached. There is
/// no secret among the arguments.
pub async fn link(net: &Net, entry: &Entry, url: &str, limits: &Limits) -> Result<Answer, Refused> {
    let url = Url::parse(url).map_err(|_| Refused::BadHop)?;
    link_hop(net, entry, url, limits).await
}

async fn link_hop(net: &Net, entry: &Entry, url: Url, limits: &Limits) -> Result<Answer, Refused> {
    let port_ok = net.any_port || url.port().is_none();
    if url.scheme() != net.scheme
        || !url.username().is_empty()
        || url.password().is_some()
        || !port_ok
    {
        return Err(Refused::BadHop);
    }
    let host = url.host_str().ok_or(Refused::BadHop)?.to_string();
    if !entry.hops.iter().any(|listed| listed.matches(&host)) {
        return Err(Refused::HopNotListed { host });
    }
    let response = hop(net, &url, Method::Get, &[], None, limits).await?;
    if redirects(response.status().as_u16()) {
        return Err(Refused::SecondHop { host });
    }
    answer(response, &host, limits).await
}

/// A fetch of the vault's own, with no entry behind it: its browser. The
/// URL is one the vault wrote, no redirect is followed, and the hop is
/// vetted like every other. Only a `200` is written, and its length given.
#[cfg(target_os = "macos")]
pub(crate) async fn save(
    net: &Net,
    url: &str,
    limits: &Limits,
    to: &mut impl std::io::Write,
) -> Result<u64, Refused> {
    let url = Url::parse(url).map_err(|_| Refused::BadHop)?;
    if url.scheme() != net.scheme
        || !url.username().is_empty()
        || url.password().is_some()
        || (!net.any_port && url.port().is_some())
    {
        return Err(Refused::BadHop);
    }
    let host = url.host_str().ok_or(Refused::BadHop)?.to_string();
    let failed = |why: String| Refused::Transport {
        host: host.clone(),
        why,
    };
    let mut response = hop(net, &url, Method::Get, &[], None, limits).await?;
    let status = response.status().as_u16();
    if redirects(status) {
        return Err(Refused::SecondHop { host });
    }
    if status != 200 {
        return Err(failed(format!("it answered {status}")));
    }
    let too_large = Refused::TooLarge {
        limit: limits.max_bytes,
    };
    // Said up front, it is refused before a byte is read.
    if response
        .content_length()
        .is_some_and(|len| len > limits.max_bytes as u64)
    {
        return Err(too_large);
    }
    let mut written = 0u64;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| failed(e.without_url().to_string()))?
    {
        written += chunk.len() as u64;
        if written > limits.max_bytes as u64 {
            return Err(too_large);
        }
        to.write_all(&chunk).map_err(|e| failed(e.to_string()))?;
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::{EntryId, Handle, HostPattern, NewEntry, Use};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const CANARY: &str = "canary-token-3b9e17c4d2";

    /// One request as a listener saw it.
    #[derive(Debug, Clone)]
    struct Seen {
        method: String,
        target: String,
        headers: Vec<(String, String)>,
    }

    impl Seen {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_str())
        }
    }

    type Log = Arc<Mutex<Vec<Seen>>>;

    /// A listener that records every request and answers with whatever
    /// `reply` returns: a whole HTTP response, as text.
    async fn server(reply: impl Fn(&Seen) -> String + Send + Sync + 'static) -> (u16, Log) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log: Log = Arc::default();
        let seen = log.clone();
        let reply = Arc::new(reply);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let seen = seen.clone();
                let reply = reply.clone();
                tokio::spawn(async move {
                    let mut bytes = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => bytes.extend_from_slice(&buf[..n]),
                        }
                    }
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    let mut lines = text.split("\r\n");
                    let mut first = lines.next().unwrap_or_default().split(' ');
                    let request = Seen {
                        method: first.next().unwrap_or_default().to_string(),
                        target: first.next().unwrap_or_default().to_string(),
                        headers: lines
                            .filter_map(|l| l.split_once(": "))
                            .map(|(n, v)| (n.to_ascii_lowercase(), v.to_string()))
                            .collect(),
                    };
                    let response = reply(&request);
                    seen.lock().unwrap().push(request);
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (port, log)
    }

    fn ok(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn redirect(status: u16, to: &str) -> String {
        format!("HTTP/1.1 {status} Moved\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    }

    /// Names to addresses, as a test says, and a count of how often it
    /// was asked.
    fn test_net(
        names: &[(&'static str, IpAddr)],
        internal: fn(&IpAddr) -> bool,
    ) -> (Net, Arc<AtomicUsize>) {
        let names: Vec<(&'static str, IpAddr)> = names.to_vec();
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let net = Net {
            resolve: Box::new(move |host, port| {
                count.fetch_add(1, Ordering::SeqCst);
                let found: Vec<SocketAddr> = names
                    .iter()
                    .filter(|(name, _)| *name == host)
                    .map(|(_, ip)| SocketAddr::new(*ip, port))
                    .collect();
                Box::pin(async move { found })
            }),
            internal,
            scheme: "http",
            any_port: true,
        };
        (net, asked)
    }

    const LOCAL: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    fn nothing_is_internal(_: &IpAddr) -> bool {
        false
    }

    fn limits() -> Limits {
        Limits {
            max_bytes: 1 << 16,
            hop: Duration::from_secs(5),
        }
    }

    fn entry(port: u16) -> Entry {
        let new = NewEntry {
            handle: Handle::parse("acme-cloud/api_token").unwrap(),
            username: Some("lab@example.org".into()),
            origins: vec![Origin::parse(&format!("https://api.example.com:{port}")).unwrap()],
            uses: vec![
                Use::parse("GET /v2/invoices?page").unwrap(),
                Use::parse("GET /v2/invoices/*/pdf").unwrap(),
                Use::parse("POST /v2/exports").unwrap(),
            ],
            hops: vec![HostPattern::parse("*.files.example.com").unwrap()],
            carried: Some(Carried::Bearer),
        };
        Entry::make(new, EntryId([7; 16]), 1).unwrap()
    }

    fn token() -> Secret {
        Secret::new(CANARY.as_bytes().to_vec()).unwrap()
    }

    fn count(log: &Log) -> usize {
        log.lock().unwrap().len()
    }

    #[tokio::test]
    async fn a_listed_request_carries_the_token_to_the_entrys_host() {
        let (port, log) = server(|_| ok("%PDF-1.7 an invoice")).await;
        let (net, asked) = test_net(&[("api.example.com", LOCAL)], nothing_is_internal);
        let got = send(
            &net,
            &entry(port),
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await
        .unwrap();
        assert_eq!(got.status, 200);
        assert_eq!(got.body, b"%PDF-1.7 an invoice");
        assert_eq!(got.content_type.as_deref(), Some("application/pdf"));
        assert_eq!(got.host, "api.example.com");

        let seen = log.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            (seen[0].method.as_str(), seen[0].target.as_str()),
            ("GET", "/v2/invoices/inv-1/pdf")
        );
        assert_eq!(
            seen[0].header("authorization"),
            Some(format!("Bearer {CANARY}").as_str())
        );
        assert_eq!(seen[0].header("user-agent"), Some("mecha-vault"));
        // The vault asked for the name once. `api.example.com` has no
        // such address anywhere else, so a connection that reached this
        // listener went where that one answer said.
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    /// The connection goes to the address that was vetted. This resolver
    /// answers with the listener the first time and with an address
    /// nothing listens at every time after, so a second resolution
    /// between the check and the connection would fail the request.
    #[tokio::test]
    async fn the_connection_goes_to_the_address_that_was_vetted() {
        let (port, log) = server(|_| ok("%PDF-1.7")).await;
        let asked = Arc::new(AtomicUsize::new(0));
        let asks = asked.clone();
        let net = Net {
            resolve: Box::new(move |_, port| {
                let nth = asks.fetch_add(1, Ordering::SeqCst);
                let ip: IpAddr = match nth {
                    0 => LOCAL,
                    _ => "127.0.0.9".parse().unwrap(),
                };
                Box::pin(async move { vec![SocketAddr::new(ip, port)] })
            }),
            internal: nothing_is_internal,
            scheme: "http",
            any_port: true,
        };
        let e = entry(port);
        let pdf = "/v2/invoices/inv-1/pdf";
        send(&net, &e, &token(), Method::Get, pdf, &limits())
            .await
            .unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(count(&log), 1);
        // And the second answer is one nothing listens at: a request that
        // is given it fails, so the first did not get there by luck.
        let refused = send(&net, &e, &token(), Method::Get, pdf, &limits()).await;
        assert!(
            matches!(refused, Err(Refused::Transport { .. })),
            "{refused:?}"
        );
        assert_eq!(count(&log), 1);
    }

    #[tokio::test]
    async fn a_token_in_a_header_of_its_own_goes_bare() {
        let (port, log) = server(|_| ok("{}")).await;
        let (net, _) = test_net(&[("api.example.com", LOCAL)], nothing_is_internal);
        let mut entry = entry(port);
        entry.carried = Some(Carried::parse("header:x-api-key").unwrap());
        send(
            &net,
            &entry,
            &token(),
            Method::Get,
            "/v2/invoices?page=2",
            &limits(),
        )
        .await
        .unwrap();
        let seen = log.lock().unwrap().clone();
        assert_eq!(seen[0].header("x-api-key"), Some(CANARY));
        assert_eq!(seen[0].header("authorization"), None);
        assert_eq!(seen[0].target, "/v2/invoices?page=2");
    }

    #[tokio::test]
    async fn a_request_the_entry_does_not_list_is_refused_with_nothing_sent() {
        let (port, log) = server(|_| ok("never")).await;
        let (net, asked) = test_net(&[("api.example.com", LOCAL)], nothing_is_internal);
        for (method, target) in [
            (Method::Delete, "/v2/invoices/inv-1/pdf"),
            (Method::Get, "/v2/account/keys"),
            (Method::Get, "/v2/invoices?cursor=x"),
            (Method::Get, "/v2/invoices/../account"),
            (Method::Get, "/v2/invoices/a%2Fb/pdf"),
            (Method::Get, "//evil.example.net/v2/invoices"),
            (Method::Get, "@evil.example.net/v2/invoices"),
            (Method::Get, "/v2/invoices#x"),
        ] {
            let refused = send(&net, &entry(port), &token(), method, target, &limits()).await;
            assert!(
                matches!(refused, Err(Refused::NotListed { .. })),
                "{method} {target}: {refused:?}"
            );
        }
        assert_eq!(count(&log), 0);
        assert_eq!(
            asked.load(Ordering::SeqCst),
            0,
            "a name was resolved for a refused request"
        );
    }

    #[tokio::test]
    async fn a_redirect_to_an_unlisted_host_is_refused_with_nothing_sent_to_it() {
        let (elsewhere, elsewhere_log) = server(|_| ok("stolen")).await;
        let (port, log) =
            server(move |_| redirect(302, &format!("http://files.example.net:{elsewhere}/x")))
                .await;
        let (net, _) = test_net(
            &[("api.example.com", LOCAL), ("files.example.net", LOCAL)],
            nothing_is_internal,
        );
        let refused = send(
            &net,
            &entry(port),
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await;
        assert_eq!(
            refused,
            Err(Refused::HopNotListed {
                host: "files.example.net".into()
            })
        );
        assert_eq!(count(&log), 1);
        assert_eq!(count(&elsewhere_log), 0);
    }

    /// The hop that is allowed, measured as closely as the one that is
    /// not: once, as a `GET`, and with nothing of the entry's on it.
    #[tokio::test]
    async fn a_redirect_to_a_listed_host_is_followed_once_as_a_get_with_nothing_attached() {
        let (files, files_log) = server(|_| ok("%PDF-1.7 the file")).await;
        let (port, log) = server(move |_| {
            redirect(
                302,
                &format!("http://eu.files.example.com:{files}/signed?sig=abc"),
            )
        })
        .await;
        let (net, asked) = test_net(
            &[("api.example.com", LOCAL), ("eu.files.example.com", LOCAL)],
            nothing_is_internal,
        );
        let got = send(
            &net,
            &entry(port),
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await
        .unwrap();
        assert_eq!(got.body, b"%PDF-1.7 the file");
        assert_eq!(got.host, "eu.files.example.com");
        assert_eq!(
            asked.load(Ordering::SeqCst),
            2,
            "each hop resolves its own name, once"
        );

        assert_eq!(count(&log), 1);
        let seen = files_log.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            (seen[0].method.as_str(), seen[0].target.as_str()),
            ("GET", "/signed?sig=abc")
        );
        assert_eq!(seen[0].header("authorization"), None);
        assert_eq!(seen[0].header("cookie"), None);
        assert_eq!(seen[0].header("referer"), None);
        let everything = format!("{:?}", seen[0]);
        assert!(
            !everything.contains(CANARY),
            "the hop carried the token: {everything}"
        );
        assert!(!everything.contains("lab@example.org"));
    }

    #[tokio::test]
    async fn a_second_redirect_from_the_hop_is_refused() {
        let (third, third_log) = server(|_| ok("never")).await;
        let (files, files_log) =
            server(move |_| redirect(302, &format!("http://us.files.example.com:{third}/again")))
                .await;
        let (port, _) =
            server(move |_| redirect(302, &format!("http://eu.files.example.com:{files}/signed")))
                .await;
        let (net, _) = test_net(
            &[
                ("api.example.com", LOCAL),
                ("eu.files.example.com", LOCAL),
                ("us.files.example.com", LOCAL),
            ],
            nothing_is_internal,
        );
        let refused = send(
            &net,
            &entry(port),
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await;
        assert_eq!(
            refused,
            Err(Refused::SecondHop {
                host: "eu.files.example.com".into()
            })
        );
        assert_eq!(count(&files_log), 1);
        // Listed or not, the second host is never asked.
        assert_eq!(count(&third_log), 0);
    }

    #[tokio::test]
    async fn a_redirect_that_asks_for_a_write_to_be_sent_again_is_refused() {
        let (files, files_log) = server(|_| ok("never")).await;
        for status in [307, 308] {
            let (port, log) = server(move |_| {
                redirect(
                    status,
                    &format!("http://eu.files.example.com:{files}/signed"),
                )
            })
            .await;
            let (net, _) = test_net(
                &[("api.example.com", LOCAL), ("eu.files.example.com", LOCAL)],
                nothing_is_internal,
            );
            let refused = send(
                &net,
                &entry(port),
                &token(),
                Method::Post,
                "/v2/exports",
                &limits(),
            )
            .await;
            assert_eq!(refused, Err(Refused::HopKeepsMethod), "{status}");
            assert_eq!(count(&log), 1);
        }
        assert_eq!(count(&files_log), 0);
    }

    /// A redirect back to the entry's own host is a new request. It is
    /// checked against the entry's list like the first, and the token
    /// goes with it only when it passes.
    #[tokio::test]
    async fn a_redirect_on_the_entrys_own_host_is_checked_like_a_first_request() {
        // To a path the entry lists: followed, token and all.
        let (port, log) = server(|seen| match seen.target.as_str() {
            "/v2/invoices/latest/pdf" => redirect(302, "/v2/invoices/inv-9/pdf"),
            _ => ok("%PDF-1.7 nine"),
        })
        .await;
        let (net, _) = test_net(&[("api.example.com", LOCAL)], nothing_is_internal);
        let got = send(
            &net,
            &entry(port),
            &token(),
            Method::Get,
            "/v2/invoices/latest/pdf",
            &limits(),
        )
        .await
        .unwrap();
        assert_eq!(got.body, b"%PDF-1.7 nine");
        let seen = log.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].target, "/v2/invoices/inv-9/pdf");
        assert!(seen.iter().all(|s| s.header("authorization").is_some()));

        // To a path it does not list: refused, and the second request is
        // never made.
        let (port, log) = server(|_| redirect(302, "/v2/account/keys")).await;
        let refused = send(
            &net,
            &entry(port),
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await;
        assert!(
            matches!(&refused, Err(Refused::NotListed { target, .. }) if target == "/v2/account/keys"),
            "{refused:?}"
        );
        assert_eq!(count(&log), 1);

        // And a host that only ever redirects to itself is given up on.
        let (port, log) = server(|_| redirect(302, "/v2/invoices/inv-1/pdf")).await;
        let refused = send(
            &net,
            &entry(port),
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await;
        assert_eq!(refused, Err(Refused::TooManyHops));
        assert_eq!(count(&log), OWN_HOST_HOPS);
    }

    /// With the real list of internal addresses, an entry whose own host
    /// answers with one is refused before anything is sent, and so is a
    /// hop. The listener is on loopback, so a request that got through
    /// would be seen.
    #[tokio::test]
    async fn a_name_that_resolves_inside_is_refused_on_the_first_request_and_on_a_hop() {
        let (port, log) = server(|_| ok("a local service")).await;
        for inside in [
            "127.0.0.1",
            "10.0.0.5",
            "192.168.1.10",
            "100.100.100.100",
            "169.254.169.254",
            "::1",
        ] {
            let (net, _) = test_net(
                &[("api.example.com", inside.parse().unwrap())],
                mecha_netguard::is_internal,
            );
            let refused = send(
                &net,
                &entry(port),
                &token(),
                Method::Get,
                "/v2/invoices/inv-1/pdf",
                &limits(),
            )
            .await;
            assert_eq!(
                refused,
                Err(Refused::Internal {
                    host: "api.example.com".into()
                }),
                "{inside}"
            );
        }
        assert_eq!(count(&log), 0);

        // One public answer and one internal one is still internal.
        let asked = |_: String, port: u16| -> Resolving {
            Box::pin(async move {
                vec![
                    SocketAddr::new("93.184.216.34".parse().unwrap(), port),
                    SocketAddr::new("127.0.0.1".parse().unwrap(), port),
                ]
            })
        };
        let mixed = Net {
            resolve: Box::new(asked),
            internal: mecha_netguard::is_internal,
            scheme: "http",
            any_port: true,
        };
        let refused = send(
            &mixed,
            &entry(port),
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await;
        assert!(
            matches!(refused, Err(Refused::Internal { .. })),
            "{refused:?}"
        );
        assert_eq!(count(&log), 0);

        // On a hop: the entry's host is fine, and the listed host it
        // redirects to is a local service by another name.
        fn only_the_hop_is_inside(ip: &IpAddr) -> bool {
            *ip == "127.0.0.2".parse::<IpAddr>().unwrap()
        }
        let (api, api_log) =
            server(move |_| redirect(302, &format!("http://eu.files.example.com:{port}/signed")))
                .await;
        let (net, _) = test_net(
            &[
                ("api.example.com", LOCAL),
                ("eu.files.example.com", "127.0.0.2".parse().unwrap()),
            ],
            only_the_hop_is_inside,
        );
        let refused = send(
            &net,
            &entry(api),
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await;
        assert_eq!(
            refused,
            Err(Refused::Internal {
                host: "eu.files.example.com".into()
            })
        );
        assert_eq!(count(&api_log), 1);
        assert_eq!(count(&log), 0);

        // A name nothing answers for.
        let (net, _) = test_net(&[], nothing_is_internal);
        let refused = send(
            &net,
            &entry(port),
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await;
        assert_eq!(
            refused,
            Err(Refused::Unresolved {
                host: "api.example.com".into()
            })
        );
    }

    #[tokio::test]
    async fn a_returned_link_is_fetched_like_a_hop() {
        let (files, files_log) = server(|_| ok("%PDF-1.7 linked")).await;
        let (net, _) = test_net(
            &[
                ("eu.files.example.com", LOCAL),
                ("files.example.net", LOCAL),
                ("api.example.com", LOCAL),
            ],
            nothing_is_internal,
        );
        let entry = entry(1);
        let got = link(
            &net,
            &entry,
            &format!("http://eu.files.example.com:{files}/signed?sig=abc"),
            &limits(),
        )
        .await
        .unwrap();
        assert_eq!(got.body, b"%PDF-1.7 linked");
        let seen = files_log.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].header("authorization"), None);

        for (url, want) in [
            (
                format!("http://files.example.net:{files}/x"),
                Refused::HopNotListed {
                    host: "files.example.net".into(),
                },
            ),
            // The entry's own host is not a host to follow to unless it
            // is listed as one: a link there would go without the token
            // and outside the entry's list.
            (
                format!("http://api.example.com:{files}/v2/account/keys"),
                Refused::HopNotListed {
                    host: "api.example.com".into(),
                },
            ),
            (
                format!("https://eu.files.example.com:{files}/x"),
                Refused::BadHop,
            ),
            (
                format!("http://user:pw@eu.files.example.com:{files}/x"),
                Refused::BadHop,
            ),
            (
                format!("http://user@eu.files.example.com:{files}/x"),
                Refused::BadHop,
            ),
            ("file:///etc/passwd".to_string(), Refused::BadHop),
            ("not a url".to_string(), Refused::BadHop),
            (
                format!("http://127.0.0.1:{files}/x"),
                Refused::HopNotListed {
                    host: "127.0.0.1".into(),
                },
            ),
        ] {
            assert_eq!(
                link(&net, &entry, &url, &limits()).await,
                Err(want),
                "{url}"
            );
        }
        assert_eq!(count(&files_log), 1, "a refused link reached the listener");
    }

    /// What production runs with: `https`, no port in a link, and the one
    /// list of internal addresses.
    #[tokio::test]
    async fn the_systems_net_is_https_with_no_port_and_the_shared_list() {
        let system = Net::system();
        assert_eq!(system.scheme, "https");
        assert!(!system.any_port);
        assert!((system.internal)(&LOCAL));
        assert!((system.internal)(&"100.64.0.1".parse().unwrap()));
        assert!(!(system.internal)(&"93.184.216.34".parse().unwrap()));

        let entry = entry(443);
        for url in [
            "http://eu.files.example.com/x",
            "https://eu.files.example.com:8443/x",
            "https://eu.files.example.com:80/x",
        ] {
            assert_eq!(
                link(&system, &entry, url, &limits()).await,
                Err(Refused::BadHop),
                "{url}"
            );
        }
        // The token's own request is built for the scheme's port, with no
        // port written, when the entry's origin has none.
        let (net, _) = test_net(&[], nothing_is_internal);
        let refused = send(
            &net,
            &entry,
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await;
        assert_eq!(
            refused,
            Err(Refused::Unresolved {
                host: "api.example.com".into()
            })
        );
    }

    #[tokio::test]
    async fn an_answer_over_the_limit_is_refused_however_it_is_sent() {
        let small = Limits {
            max_bytes: 16,
            hop: Duration::from_secs(5),
        };
        let (net, _) = test_net(&[("api.example.com", LOCAL)], nothing_is_internal);

        // Said up front.
        let (port, _) = server(|_| ok(&"x".repeat(17))).await;
        let refused = send(
            &net,
            &entry(port),
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &small,
        )
        .await;
        assert_eq!(refused, Err(Refused::TooLarge { limit: 16 }));

        // Not said: the body runs until the connection closes.
        let (port, _) = server(|_| {
            format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{}",
                "x".repeat(4096)
            )
        })
        .await;
        let refused = send(
            &net,
            &entry(port),
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &small,
        )
        .await;
        assert_eq!(refused, Err(Refused::TooLarge { limit: 16 }));

        // Exactly at the limit is taken.
        let (port, _) = server(|_| ok(&"x".repeat(16))).await;
        let got = send(
            &net,
            &entry(port),
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &small,
        )
        .await
        .unwrap();
        assert_eq!(got.body.len(), 16);
    }

    #[tokio::test]
    async fn only_a_token_is_attached_and_no_refusal_holds_a_value() {
        let (port, log) = server(|_| ok("never")).await;
        let (net, _) = test_net(&[("api.example.com", LOCAL)], nothing_is_internal);
        let mut said = String::new();

        // A value with a line break would be a second header.
        let broken = Secret::new(format!("{CANARY}\r\nx-injected: 1").into_bytes()).unwrap();
        let refused = send(
            &net,
            &entry(port),
            &broken,
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await;
        assert_eq!(refused, Err(Refused::Unsendable));
        let refused = refused.unwrap_err();
        said.push_str(&format!("{refused:?} {refused}"));

        // A signing key is not carried; nothing is sent for one.
        let mut signing = entry(port);
        signing.handle = Handle::parse("acme-cloud/signing_key").unwrap();
        signing.carried = None;
        let refused = send(
            &net,
            &signing,
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await;
        assert_eq!(refused, Err(Refused::NotAttached(Kind::SigningKey)));
        let refused = refused.unwrap_err();
        said.push_str(&format!("{refused:?} {refused}"));

        // A connection that fails says which host and not what was sent.
        let closed = entry(1);
        let refused = send(
            &net,
            &closed,
            &token(),
            Method::Get,
            "/v2/invoices/inv-1/pdf",
            &limits(),
        )
        .await;
        assert!(
            matches!(refused, Err(Refused::Transport { .. })),
            "{refused:?}"
        );
        let refused = refused.unwrap_err();
        said.push_str(&format!("{refused:?} {refused}"));

        assert_eq!(count(&log), 0);
        assert!(!said.contains(CANARY), "{said}");
        assert!(
            !said.contains("/v2/invoices"),
            "a transport error named the path: {said}"
        );
    }
}
