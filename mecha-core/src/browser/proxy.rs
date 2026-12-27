//! The one way out of a browser a model drives: a forward proxy that
//! decides where a connection may go.
//!
//! The browser is started so that it resolves nothing itself and sends
//! every connection here (`BROWSER-DESIGN.md` §3). So this file is the
//! boundary, and four rules carry it:
//!
//! - **A name is not a destination.** The proxy resolves the host itself,
//!   refuses when *any* answer is an address on this machine or its
//!   networks ([`mecha_netguard::is_internal`]), and connects only to the
//!   addresses it vetted. A public name that answers with a local address
//!   is otherwise on nobody's list by name and on the model server in fact.
//! - **Always on.** There is no setting that lets this proxy reach an
//!   internal address. `[security] block_private_ips` loosens `http_fetch`
//!   for an owner who fetches from their own network; a live third-party
//!   page running script is a different thing to let loose there.
//! - **A refusal is said twice.** The browser gets a `403` naming the host
//!   and the reason, and the refusal is kept ([`Proxy::refusals`]) so the
//!   tool can tell the model and the owner what was refused. A page that
//!   silently lost a request reads as a broken page.
//! - **It holds nothing.** No credential, no cache, no cookie. It carries an
//!   encrypted connection and sees a host and a port.

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use futures::future::BoxFuture;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
#[cfg(test)]
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

/// The most of a request's head the proxy reads before giving up. A browser's
/// `CONNECT` is a few hundred bytes; a plain request's cookies can be more.
const MAX_HEAD: usize = 32 * 1024;
/// How long a browser has to send its request's head.
const HEAD_TIMEOUT: Duration = Duration::from_secs(15);
/// How long one upstream address has to answer.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Connections carried at once. A page opens a handful per host.
const MAX_CONNECTIONS: usize = 96;
/// Refusals kept for the tool to report. The oldest are dropped.
const MAX_REFUSALS: usize = 64;

/// Why a connection was not made. Closed, so a result can name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The host is on the owner's blocked list.
    Blocked,
    /// The owner keeps an allowed list and the host is not on it.
    NotAllowed,
    /// The name resolved to an address on this machine or its networks.
    Internal,
    /// The name did not resolve.
    Unresolved,
    /// Not a request a browser's proxy is asked to carry.
    Malformed,
    /// A request head longer than the proxy reads.
    TooLarge,
    /// The browser took longer than the proxy waits to send a request.
    Slow,
    /// The proxy was already carrying as many connections as it will.
    Busy,
}

impl Reason {
    pub fn describe(self) -> &'static str {
        match self {
            Reason::Blocked => "the host is on the blocked list",
            Reason::NotAllowed => "the host is not on the allowed list",
            Reason::Internal => "it resolves to an address on this machine or its own networks",
            Reason::Unresolved => "the name did not resolve",
            Reason::Malformed => "the request was not one a browser sends its proxy",
            Reason::TooLarge => "the request's head was longer than the proxy reads",
            Reason::Slow => "the browser was too slow sending its request",
            Reason::Busy => "the proxy was carrying as many connections as it will",
        }
    }
}

/// One refused connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub host: String,
    pub port: u16,
    pub reason: Reason,
}

/// Whether a site's own list names a host.
type Names = Arc<dyn Fn(&str) -> bool + Send + Sync>;

type Resolve = Arc<dyn Fn(String, u16) -> BoxFuture<'static, Vec<SocketAddr>> + Send + Sync>;

// The waiver exists only under `cfg(test)`: the Mac's VM tests are unit
// tests of this crate (`browser::vm_tests`) for that reason, so no build
// that is not a test build can spell it, their feature on or off.
#[cfg(test)]
type Waived = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Where the browser may connect.
#[derive(Clone)]
pub struct Policy {
    /// `[security] blocked_domains`: a host or any name under it.
    blocked: Vec<String>,
    /// `[security] allowed_domains`: when not empty, only these.
    allowed: Vec<String>,
    /// A site session's hosts, when it is one ([`Policy::only`]).
    only: Option<Names>,
    resolve: Resolve,
    internal: fn(&IpAddr) -> bool,
    /// Hosts a test serves on loopback and admits by name. Exists only in
    /// this crate's tests.
    #[cfg(test)]
    waived: Option<Waived>,
}

impl Policy {
    /// The system's resolver and the one list of internal addresses. This is
    /// the only constructor outside tests.
    pub fn new(blocked: &[String], allowed: &[String]) -> Self {
        let lower = |list: &[String]| -> Vec<String> {
            list.iter()
                .map(|d| d.trim().trim_matches('.').to_ascii_lowercase())
                .collect()
        };
        Policy {
            // An empty entry would match nothing here, and is dropped.
            blocked: lower(blocked)
                .into_iter()
                .filter(|d| !d.is_empty())
                .collect(),
            // Kept, empty or not: an allowlist the owner wrote stays one, and
            // an entry that lowers to nothing admits nothing. Dropped, a list
            // of only such entries would be empty, and an empty list admits
            // everything. `http_fetch` takes the same input the same way.
            allowed: lower(allowed),
            only: None,
            resolve: Arc::new(|host, port| {
                Box::pin(async move {
                    match tokio::net::lookup_host((host.as_str(), port)).await {
                        Ok(addrs) => addrs.collect(),
                        Err(_) => Vec::new(),
                    }
                })
            }),
            internal: mecha_netguard::is_internal,
            #[cfg(test)]
            waived: None,
        }
    }

    /// A site session's: the hosts `names` says yes to and no other, so a
    /// list with nothing on it admits nothing. The name is asked whole, in
    /// lower case and with no trailing dot; what counts as under a name is
    /// the caller's to say.
    pub fn only(names: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        let mut policy = Policy::new(&[], &[]);
        policy.only = Some(Arc::new(names));
        policy
    }

    /// For this crate's tests with a real browser: names resolve as the
    /// test says, and a host `waived` names may be on loopback, where the
    /// test's fixture is. Every other host meets the real list.
    // The Linux browser tests drive a real proxy this way, and the Mac's
    // VM tests (`browser::vm_tests`).
    #[cfg(all(
        test,
        any(
            target_os = "linux",
            all(feature = "macos-vm-tests", target_os = "macos")
        )
    ))]
    pub(crate) fn for_tests(
        resolve: impl Fn(String, u16) -> Vec<SocketAddr> + Send + Sync + 'static,
        waived: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self::for_tests_async(
            move |host, port| std::future::ready(resolve(host, port)),
            waived,
        )
    }

    /// A fixture that also visits public sites must be able to await DNS.
    #[cfg(all(
        test,
        any(
            target_os = "linux",
            all(feature = "macos-vm-tests", target_os = "macos")
        )
    ))]
    pub(crate) fn for_tests_async<F>(
        resolve: impl Fn(String, u16) -> F + Send + Sync + 'static,
        waived: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Self
    where
        F: std::future::Future<Output = Vec<SocketAddr>> + Send + 'static,
    {
        Policy::new(&[], &[]).serving(resolve, waived)
    }

    /// This policy with a test's names, so that a site's own list
    /// ([`Policy::only`]) is still what admits them.
    #[cfg(all(
        test,
        any(
            target_os = "linux",
            all(feature = "macos-vm-tests", target_os = "macos")
        )
    ))]
    pub(crate) fn serving<F>(
        mut self,
        resolve: impl Fn(String, u16) -> F + Send + Sync + 'static,
        waived: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Self
    where
        F: std::future::Future<Output = Vec<SocketAddr>> + Send + 'static,
    {
        self.resolve = Arc::new(move |host, port| Box::pin(resolve(host, port)));
        self.waived = Some(Arc::new(waived));
        self
    }

    /// The addresses a connection to `host:port` may use, or why not.
    async fn vet(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, Reason> {
        // A trailing dot is the same name to a resolver and a different
        // string to a suffix match, so `ads.example.` would walk past a
        // blocked `ads.example`.
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let under = |list: &[String]| {
            list.iter()
                .any(|d| host == *d || host.ends_with(&format!(".{d}")))
        };
        if port == 0 || host.is_empty() {
            return Err(Reason::Malformed);
        }
        if under(&self.blocked) {
            return Err(Reason::Blocked);
        }
        if !self.allowed.is_empty() && !under(&self.allowed) {
            return Err(Reason::NotAllowed);
        }
        if self.only.as_ref().is_some_and(|names| !names(&host)) {
            return Err(Reason::NotAllowed);
        }
        let addrs = (self.resolve)(host.clone(), port).await;
        if addrs.is_empty() {
            return Err(Reason::Unresolved);
        }
        // Any, not all: a name with one public answer and one local one is
        // a name that can be steered to the local one.
        #[cfg(test)]
        let waived = self.waived.as_ref().is_some_and(|w| w(&host));
        #[cfg(not(test))]
        let waived = false;
        if !waived && addrs.iter().any(|a| (self.internal)(&a.ip())) {
            return Err(Reason::Internal);
        }
        Ok(addrs)
    }
}

/// A running proxy. Dropping it, or cancelling the token it was started
/// with, ends it and every connection it carries.
pub struct Proxy {
    policy: Policy,
    seats: Arc<Semaphore>,
    stop: CancellationToken,
    refusals: Arc<Mutex<Vec<Refusal>>>,
    #[cfg(test)]
    addr: Option<SocketAddr>,
}

impl Proxy {
    pub fn new(policy: Policy, stop: CancellationToken) -> Self {
        Self {
            policy,
            seats: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            stop: stop.child_token(),
            refusals: Arc::default(),
            #[cfg(test)]
            addr: None,
        }
    }

    /// Hand off immediately. Neither DNS nor a stalled client may hold
    /// up the reader that delivers CDP and the other connections.
    pub fn serve<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(&self, mut stream: S) {
        let seat = self.seats.clone().try_acquire_owned();
        let policy = self.policy.clone();
        let refusals = self.refusals.clone();
        let stop = self.stop.clone();
        tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = stop.cancelled() => {}
                _ = async {
                    let Ok(_seat) = seat else {
                        refuse(&mut stream, &refusals, "(not read)", 0, Reason::Busy).await;
                        return;
                    };
                    carry(stream, &policy, &refusals).await;
                } => {}
            }
        });
    }

    // Only the direct HTTP tests need a real listening socket.
    #[cfg(test)]
    async fn start(policy: Policy, stop: CancellationToken) -> std::io::Result<Arc<Self>> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let mut proxy = Self::new(policy, stop);
        proxy.addr = Some(listener.local_addr()?);
        let proxy = Arc::new(proxy);
        let weak = Arc::downgrade(&proxy);
        let stop = proxy.stop.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => return,
                    accepted = listener.accept() => {
                        let (Ok((stream, _)), Some(proxy)) = (accepted, weak.upgrade()) else { return };
                        proxy.serve(stream);
                    }
                }
            }
        });
        Ok(proxy)
    }

    /// Carry nothing more, what is under way included. The browser runs on.
    pub fn shut(&self) {
        self.stop.cancel();
    }

    /// What was refused since the last call, oldest first.
    pub fn refusals(&self) -> Vec<Refusal> {
        std::mem::take(&mut *self.refusals.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// What a request's head asks for.
#[derive(Debug, PartialEq, Eq)]
enum Ask {
    /// `CONNECT host:port`: carry bytes both ways.
    Tunnel { host: String, port: u16 },
    /// `GET http://host/path`: a plain request, forwarded with `head`
    /// rewritten for an origin server.
    Plain {
        host: String,
        port: u16,
        head: Vec<u8>,
    },
}

/// Read one request head, up to the blank line. `Ok` is the head and
/// whatever of the body came with it. `Err(true)` is a head over the limit,
/// which is answered; `Err(false)` is a client that went away, which has
/// nobody to answer.
async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> Result<(Vec<u8>, Vec<u8>), bool> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(end + 4);
            return Ok((buf, rest));
        }
        if buf.len() >= MAX_HEAD {
            return Err(true);
        }
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return Err(false),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

/// `host:port` or `[v6]:port`.
fn split_authority(authority: &str) -> Option<(String, u16)> {
    let (host, port) = authority.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    (!host.is_empty() && !host.contains(['/', '@', ' '])).then(|| (host.to_string(), port))
}

fn parse(head: &[u8]) -> Option<Ask> {
    let text = std::str::from_utf8(head).ok()?;
    // A bare line feed or carriage return inside a line is a second header
    // to most servers and one line to the split below, which is how a
    // `Proxy-` header would ride past the strip. Refused whole.
    let mut lines = text.split("\r\n");
    if lines.clone().any(|line| line.contains(['\n', '\r'])) {
        return None;
    }
    let mut first = lines.next()?.split(' ');
    let (method, target, version) = (first.next()?, first.next()?, first.next()?);
    if first.next().is_some() || !version.starts_with("HTTP/1.") {
        return None;
    }
    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = split_authority(target)?;
        return Some(Ask::Tunnel { host, port });
    }
    // A proxy is sent the absolute form. Anything else is a client that
    // thinks this is an origin server.
    let url = reqwest::Url::parse(target).ok()?;
    if url.scheme() != "http" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let host = url.host_str()?;
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
        .to_string();
    let port = url.port_or_known_default()?;
    let mut path = url.path().to_string();
    if let Some(q) = url.query() {
        path.push('?');
        path.push_str(q);
    }
    // One request a connection: the next one could name another host, and
    // this connection is tied to the addresses vetted for this one.
    //
    // `Host` is written from the address that was vetted, never carried
    // from the client (RFC 9110 §7.2). Carried, a request to an allowed
    // name could ask the server behind it for any other name it also
    // serves, and the owner's lists would have vetted the wrong one.
    let authority = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str()?),
        None => url.host_str()?.to_string(),
    };
    let mut out = format!("{method} {path} {version}\r\nHost: {authority}\r\n");
    for line in lines {
        if line.is_empty() {
            break;
        }
        let name = line.split(':').next().unwrap_or("").trim();
        if name.eq_ignore_ascii_case("connection")
            || name.eq_ignore_ascii_case("host")
            || name.to_ascii_lowercase().starts_with("proxy-")
        {
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str("Connection: close\r\n\r\n");
    Some(Ask::Plain {
        host,
        port,
        head: out.into_bytes(),
    })
}

async fn refuse<S: AsyncWrite + Unpin>(
    stream: &mut S,
    refusals: &Mutex<Vec<Refusal>>,
    host: &str,
    port: u16,
    reason: Reason,
) {
    {
        let mut kept = refusals.lock().unwrap_or_else(|e| e.into_inner());
        if kept.len() >= MAX_REFUSALS {
            kept.remove(0);
        }
        kept.push(Refusal {
            host: host.to_string(),
            port,
            reason,
        });
    }
    let body = format!("mecha refused {host}:{port}: {}\n", reason.describe());
    let status = match reason {
        Reason::Malformed => "400 Bad Request",
        Reason::TooLarge => "431 Request Header Fields Too Large",
        Reason::Slow => "408 Request Timeout",
        Reason::Busy => "503 Service Unavailable",
        _ => "403 Forbidden",
    };
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(reply.as_bytes()).await;
    // The write half is closed before the socket is dropped, so the FIN
    // follows the refusal. Dropped with bytes unread (a refused `POST`'s
    // body, or a head the `Busy` path never read), the socket then resets,
    // and that reset arrives after the refusal rather than in its place.
    let _ = stream.shutdown().await;
}

/// The first vetted address that answers.
async fn connect(addrs: &[SocketAddr]) -> Option<TcpStream> {
    for addr in addrs {
        if let Ok(Ok(upstream)) =
            tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await
        {
            return Some(upstream);
        }
    }
    None
}

/// One connection from the browser, start to end.
async fn carry<S>(mut stream: S, policy: &Policy, refusals: &Mutex<Vec<Refusal>>)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (head, rest) = match tokio::time::timeout(HEAD_TIMEOUT, read_head(&mut stream)).await {
        Ok(Ok(read)) => read,
        Ok(Err(false)) => return,
        // Too long, or too slow, kept apart: a page with a very large cookie
        // meets the first, a stalled browser the second, and each is told
        // and kept like any other refusal.
        Ok(Err(true)) => {
            refuse(&mut stream, refusals, "(not read)", 0, Reason::TooLarge).await;
            return;
        }
        Err(_) => {
            refuse(&mut stream, refusals, "(not read)", 0, Reason::Slow).await;
            return;
        }
    };
    let Some(ask) = parse(&head) else {
        refuse(&mut stream, refusals, "(unreadable)", 0, Reason::Malformed).await;
        return;
    };
    let (host, port) = match &ask {
        Ask::Tunnel { host, port } | Ask::Plain { host, port, .. } => (host.clone(), *port),
    };
    let addrs = match policy.vet(&host, port).await {
        Ok(addrs) => addrs,
        Err(reason) => {
            refuse(&mut stream, refusals, &host, port, reason).await;
            return;
        }
    };
    let Some(mut upstream) = connect(&addrs).await else {
        let _ = stream
            .write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        let _ = stream.shutdown().await;
        return;
    };
    let opened = match ask {
        Ask::Tunnel { .. } => {
            stream
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .await
        }
        Ask::Plain { head, .. } => upstream.write_all(&head).await,
    };
    if opened.is_err() || upstream.write_all(&rest).await.is_err() {
        let _ = stream.shutdown().await;
        return;
    }
    let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A policy whose names resolve as the test says. `internal` is the real
    /// list unless the test serves a fixture on loopback, which it then has
    /// to say.
    fn policy(
        names: &'static [(&'static str, &'static [&'static str])],
        internal: fn(&IpAddr) -> bool,
    ) -> Policy {
        let mut policy = Policy::new(&[], &[]);
        policy.resolve = Arc::new(move |host, port| {
            Box::pin(async move {
                names
                    .iter()
                    .find(|(name, _)| *name == host)
                    .map(|(_, ips)| {
                        ips.iter()
                            .map(|ip| SocketAddr::new(ip.parse().unwrap(), port))
                            .collect()
                    })
                    .unwrap_or_default()
            })
        });
        policy.internal = internal;
        policy
    }

    fn nothing_is_internal(_: &IpAddr) -> bool {
        false
    }

    /// An origin server that answers one request with what it was sent.
    async fn origin() -> (u16, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (head, _) = read_head(&mut stream).await.unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi")
                .await
                .unwrap();
            let _ = stream.shutdown().await;
            head
        });
        (port, served)
    }

    async fn ask(proxy: &Proxy, request: String) -> String {
        let mut stream = TcpStream::connect(proxy.addr.unwrap()).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reply = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut reply)).await;
        String::from_utf8_lossy(&reply).into_owned()
    }

    #[test]
    fn a_request_head_is_read_as_a_tunnel_or_a_plain_request_or_nothing() {
        assert_eq!(
            parse(b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n"),
            Some(Ask::Tunnel {
                host: "example.com".into(),
                port: 443
            })
        );
        assert_eq!(
            parse(b"CONNECT [2001:db8::1]:8443 HTTP/1.1\r\n\r\n"),
            Some(Ask::Tunnel {
                host: "2001:db8::1".into(),
                port: 8443
            })
        );
        let Some(Ask::Plain { host, port, head }) = parse(
            b"GET http://example.com/a?b=1 HTTP/1.1\r\nHost: example.com\r\nProxy-Connection: keep-alive\r\nConnection: keep-alive\r\nAccept: */*\r\n\r\n",
        ) else {
            panic!("a plain request");
        };
        assert_eq!((host.as_str(), port), ("example.com", 80));
        assert_eq!(
            String::from_utf8(head).unwrap(),
            "GET /a?b=1 HTTP/1.1\r\nHost: example.com\r\nAccept: */*\r\nConnection: close\r\n\r\n"
        );
        // The server is asked for the name that was vetted, whatever the
        // client's `Host` said, and for one when the client sent none.
        for (request, want) in [
            (
                &b"GET http://example.com/ HTTP/1.1\r\nHost: other.example\r\nhost: third.example\r\n\r\n"[..],
                "GET / HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n",
            ),
            (
                b"GET http://example.com:8080/ HTTP/1.1\r\n\r\n",
                "GET / HTTP/1.1\r\nHost: example.com:8080\r\nConnection: close\r\n\r\n",
            ),
            (
                b"GET http://[2001:db8::1]:8080/ HTTP/1.1\r\n\r\n",
                "GET / HTTP/1.1\r\nHost: [2001:db8::1]:8080\r\nConnection: close\r\n\r\n",
            ),
        ] {
            let Some(Ask::Plain { head, .. }) = parse(request) else {
                panic!("a plain request");
            };
            assert_eq!(String::from_utf8(head).unwrap(), want);
        }
        // Not the absolute form, not http, a user in the address, no port.
        for bad in [
            &b"GET /a HTTP/1.1\r\n\r\n"[..],
            b"GET ftp://example.com/a HTTP/1.1\r\n\r\n",
            b"GET http://user@example.com/ HTTP/1.1\r\n\r\n",
            b"CONNECT example.com HTTP/1.1\r\n\r\n",
            b"CONNECT example.com:443 HTTP/2\r\n\r\n",
            b"\xff\xfe\r\n\r\n",
            // A bare line feed would carry a second header past the strip.
            b"GET http://example.com/ HTTP/1.1\r\nX: y\nProxy-Authorization: s\r\n\r\n",
        ] {
            assert_eq!(parse(bad), None, "{}", String::from_utf8_lossy(bad));
        }
    }

    /// The real list, with names the test controls: loopback, a private
    /// address, a tailnet address and a link-local one are each refused,
    /// written as a name and written as a number, and a name with one
    /// public answer and one local one is refused for the local one.
    #[tokio::test]
    async fn an_internal_address_is_refused_by_name_and_by_number() {
        let names: &[(&str, &[&str])] = &[
            ("local.example", &["127.0.0.1"]),
            ("lan.example", &["192.168.1.10"]),
            ("tailnet.example", &["100.100.1.2"]),
            ("mixed.example", &["93.184.216.34", "10.0.0.5"]),
            ("127.0.0.1", &["127.0.0.1"]),
            ("2130706433", &["127.0.0.1"]),
            ("::1", &["::1"]),
            ("169.254.169.254", &["169.254.169.254"]),
        ];
        let policy = policy(names, mecha_netguard::is_internal);
        for (name, _) in names {
            assert_eq!(policy.vet(name, 443).await, Err(Reason::Internal), "{name}");
        }
        assert_eq!(
            policy.vet("nowhere.example", 443).await,
            Err(Reason::Unresolved)
        );
        assert_eq!(policy.vet("local.example", 0).await, Err(Reason::Malformed));
    }

    /// The production constructor cannot be talked out of the list: loopback
    /// through the system's own resolver, by name and by number.
    #[tokio::test]
    async fn the_real_policy_refuses_this_machine() {
        let policy = Policy::new(&[], &[]);
        for host in ["localhost", "127.0.0.1", "2130706433", "0.0.0.0", "::1"] {
            let got = policy.vet(host, 8080).await;
            assert_eq!(got, Err(Reason::Internal), "{host}");
        }
    }

    /// A signed-in site's list: whole names, as its caller matches them, an
    /// empty one admits nothing, and being listed does not make an internal
    /// address reachable.
    #[tokio::test]
    async fn a_sites_list_admits_its_names_and_nothing_else() {
        let names: &[(&str, &[&str])] = &[
            ("bank.example", &["93.184.216.34"]),
            ("sub.bank.example", &["93.184.216.34"]),
            ("inside.example", &["127.0.0.1"]),
        ];
        let listing = |listed: &'static [&'static str]| {
            let mut site = policy(names, mecha_netguard::is_internal);
            site.only = Policy::only(move |host| listed.contains(&host)).only;
            site
        };
        let site = listing(&["bank.example", "inside.example"]);
        assert!(site.vet("bank.example", 443).await.is_ok());
        for other in ["sub.bank.example", "93.184.216.34", "127.0.0.1"] {
            let got = site.vet(other, 443).await;
            assert_eq!(got, Err(Reason::NotAllowed), "{other}");
        }
        assert_eq!(site.vet("inside.example", 443).await, Err(Reason::Internal));
        let empty = listing(&[]).vet("bank.example", 443).await;
        assert_eq!(empty, Err(Reason::NotAllowed));
    }

    #[tokio::test]
    async fn the_owners_lists_are_kept() {
        let names: &[(&str, &[&str])] = &[
            ("ads.example", &["93.184.216.34"]),
            ("x.ads.example", &["93.184.216.34"]),
            ("notads.example", &["93.184.216.34"]),
            ("docs.example", &["93.184.216.34"]),
        ];
        let mut blocking = policy(names, mecha_netguard::is_internal);
        blocking.blocked = vec!["ads.example".into()];
        assert_eq!(blocking.vet("ADS.example", 443).await, Err(Reason::Blocked));
        // The same name with its root dot is the same name.
        assert_eq!(
            blocking.vet("ads.example.", 443).await,
            Err(Reason::Blocked)
        );
        assert_eq!(
            Policy::new(&["Ads.Example.".into()], &[]).blocked,
            ["ads.example"]
        );
        assert_eq!(
            blocking.vet("x.ads.example", 443).await,
            Err(Reason::Blocked)
        );
        assert!(blocking.vet("notads.example", 443).await.is_ok());

        // An allowlist the owner wrote is one even when no entry survives
        // lowering: it admits nothing, never everything.
        for degenerate in [".", "", " "] {
            let written = Policy::new(&[], &[degenerate.into()]);
            assert_eq!(
                written.vet("docs.example", 443).await,
                Err(Reason::NotAllowed),
                "{degenerate:?}"
            );
        }

        let mut allowing = policy(names, mecha_netguard::is_internal);
        allowing.allowed = vec!["docs.example".into()];
        assert!(allowing.vet("docs.example", 443).await.is_ok());
        assert_eq!(
            allowing.vet("ads.example", 443).await,
            Err(Reason::NotAllowed)
        );
    }

    /// Both kinds of request reach an origin the policy admits, and the
    /// plain one arrives rewritten for an origin server.
    #[tokio::test]
    async fn an_admitted_host_is_carried_both_ways() {
        let names: &[(&str, &[&str])] = &[("site.example", &["127.0.0.1"])];
        let proxy = Proxy::start(policy(names, nothing_is_internal), CancellationToken::new())
            .await
            .unwrap();

        let (port, served) = origin().await;
        let reply = ask(
            &proxy,
            format!("GET http://site.example:{port}/page?q=1 HTTP/1.1\r\nHost: site.example:{port}\r\nProxy-Connection: keep-alive\r\n\r\n"),
        )
        .await;
        assert!(reply.ends_with("hi"), "{reply}");
        let head = String::from_utf8(served.await.unwrap()).unwrap();
        assert!(head.starts_with("GET /page?q=1 HTTP/1.1\r\n"), "{head}");
        assert!(!head.to_ascii_lowercase().contains("proxy-"), "{head}");

        let (port, served) = origin().await;
        let reply = ask(
            &proxy,
            format!("CONNECT site.example:{port} HTTP/1.1\r\n\r\nGET /tunnelled HTTP/1.1\r\n\r\n"),
        )
        .await;
        assert!(
            reply.starts_with("HTTP/1.1 200 Connection established\r\n\r\n"),
            "{reply}"
        );
        assert!(reply.ends_with("hi"), "{reply}");
        let head = String::from_utf8(served.await.unwrap()).unwrap();
        assert!(head.starts_with("GET /tunnelled "), "{head}");
        assert!(proxy.refusals().is_empty());
    }

    /// A refusal reaches the browser as a 403 naming the host, the origin is
    /// never connected to, and the refusal is kept for the tool to report.
    #[tokio::test]
    async fn a_refused_host_is_told_and_remembered_and_never_reached() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let names: &[(&str, &[&str])] = &[("local.example", &["127.0.0.1"])];
        let proxy = Proxy::start(
            policy(names, mecha_netguard::is_internal),
            CancellationToken::new(),
        )
        .await
        .unwrap();

        for request in [
            format!("CONNECT local.example:{port} HTTP/1.1\r\n\r\n"),
            format!("GET http://local.example:{port}/ HTTP/1.1\r\n\r\n"),
            format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n"),
        ] {
            let reply = ask(&proxy, request).await;
            assert!(reply.starts_with("HTTP/1.1 403 Forbidden"), "{reply}");
            assert!(reply.contains("mecha refused"), "{reply}");
        }
        let reply = ask(&proxy, "GET / HTTP/1.1\r\n\r\n".into()).await;
        assert!(reply.starts_with("HTTP/1.1 400 "), "{reply}");

        let refused = proxy.refusals();
        assert_eq!(refused.len(), 4);
        assert_eq!(refused[0].host, "local.example");
        assert_eq!(refused[0].port, port);
        assert_eq!(refused[0].reason, Reason::Internal);
        assert_eq!(refused[3].reason, Reason::Malformed);
        assert!(proxy.refusals().is_empty(), "a refusal is reported once");

        // A head over the limit is answered and kept, not dropped, as its
        // own reason. Well over it, so bytes are left unread.
        let mut long = "GET http://example.com/ HTTP/1.1\r\nCookie: ".to_string();
        long.push_str(&"a".repeat(2 * MAX_HEAD));
        let reply = ask(&proxy, long).await;
        assert!(reply.starts_with("HTTP/1.1 431 "), "{reply}");
        let refused = proxy.refusals();
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].reason, Reason::TooLarge);

        // Nothing ever connected to the origin.
        let reached = tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
        assert!(reached.is_err(), "the refused origin was connected to");
    }

    /// A refusal outlives the bytes the client was still sending. A refused
    /// `POST` carries a body the proxy never reads, and a socket dropped
    /// with bytes unread resets; the refusal's FIN must come first. The
    /// client here reads late, as a busy browser does.
    #[tokio::test]
    async fn a_refusal_is_not_lost_to_the_body_behind_it() {
        let names: &[(&str, &[&str])] = &[("local.example", &["127.0.0.1"])];
        let proxy = Proxy::start(
            policy(names, mecha_netguard::is_internal),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let body = vec![b'x'; 256 * 1024];
        let stream = TcpStream::connect(proxy.addr.unwrap()).await.unwrap();
        let (mut read, mut write) = stream.into_split();
        let head = format!(
            "POST http://local.example/form HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let sending = tokio::spawn(async move {
            let _ = write.write_all(head.as_bytes()).await;
            let _ = write.write_all(&body).await;
            write
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut reply = Vec::new();
        let read_back =
            tokio::time::timeout(Duration::from_secs(5), read.read_to_end(&mut reply)).await;
        let reply = String::from_utf8_lossy(&reply);
        assert!(
            reply.starts_with("HTTP/1.1 403 Forbidden"),
            "{read_back:?}: {reply:?}"
        );
        // Ended by a close, not a reset: what already arrived stays readable
        // after a reset on this machine's loopback, so the close is what is
        // measured. Linux only, where the browser runs (macOS resets a socket
        // closed with unread bytes behind it; the refusal above still arrives).
        #[cfg(target_os = "linux")]
        assert!(
            matches!(read_back, Ok(Ok(_))),
            "the connection was reset: {read_back:?}"
        );
        drop(sending.await);
        assert_eq!(proxy.refusals()[0].reason, Reason::Internal);
    }

    /// Shut, it carries nothing, and nothing else of the run's has ended.
    #[tokio::test]
    async fn a_shut_proxy_carries_nothing_and_ends_nothing_else() {
        let run = CancellationToken::new();
        let proxy = Proxy::new(policy(&[], mecha_netguard::is_internal), run.clone());
        proxy.shut();
        let (mut ours, theirs) = tokio::io::duplex(1024);
        proxy.serve(theirs);
        let _ = ours
            .write_all(b"CONNECT a.example:443 HTTP/1.1\r\n\r\n")
            .await;
        let mut said = Vec::new();
        let _ = ours.read_to_end(&mut said).await;
        assert!(said.is_empty() && !run.is_cancelled());
    }

    /// Ending the run ends the proxy: the port stops answering.
    #[tokio::test]
    async fn a_stopped_proxy_carries_nothing() {
        let stop = CancellationToken::new();
        let proxy = Proxy::start(policy(&[], mecha_netguard::is_internal), stop.clone())
            .await
            .unwrap();
        let addr = proxy.addr.unwrap();
        stop.cancel();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut alive = false;
        if let Ok(mut stream) = TcpStream::connect(addr).await {
            let _ = stream
                .write_all(b"CONNECT a.example:443 HTTP/1.1\r\n\r\n")
                .await;
            let mut reply = Vec::new();
            let _ =
                tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut reply)).await;
            alive = !reply.is_empty();
        }
        assert!(!alive, "a stopped proxy answered");
    }
}
