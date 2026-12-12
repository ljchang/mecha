//! One message as a PDF: what a person gets from "print this email", made
//! by a headless browser this machine already has.
//!
//! A receipt that arrives as an email's body is not a file, so it cannot
//! be attached to anything. `mail_message_pdf` renders the message's own
//! HTML and hands the PDF back the way `mail_attachment_get` hands back an
//! attachment: bytes for mecha to save in the chat's folder.
//!
//! **The message is outside content, and it is being run through a browser.**
//! Three things hold that:
//!
//! - **The markup is cut to a list** ([`page`], through `ammonia`): no
//!   script, no frame, no form, no `meta` (a refresh is a navigation, and a
//!   navigation to `file:` would print a local file into something about to
//!   be mailed out), no `link`, no `style` element, no inline style that
//!   names a URL. In the page the browser gets, a `src` is a `data:`
//!   picture or it is gone.
//! - **The page forbids the rest itself**: a `Content-Security-Policy` in
//!   the head mecha writes, ahead of anything of the sender's, allows inline
//!   style and `data:` pictures and nothing else.
//! - **The browser has no route out** ([`browser_args`]): every name
//!   resolves to nothing and every request is sent to a proxy on a port
//!   nothing listens on.
//!
//! **Pictures are in the PDF because this server fetches them first**
//! ([`fetch_picture`]; the owner, 2026-12-12: a
//! receipt that is a picture, or one whose logo is missing, is not a
//! document to hand a finance office). A browser left to fetch them looks
//! each name up again and follows redirects nobody vetted, which is the
//! road to an address on this machine's own network. So each picture is
//! asked for here, one hop at a time: `https` to a public-looking name
//! ([`public_picture`]), the name resolved once, every address it resolved
//! to checked ([`is_internal`]), the connection pinned to those addresses,
//! and a redirect is a new hop put through the same checks. What comes
//! back must call itself a picture and fit the caps, and it is written into
//! the page as `data:`.
//!
//! The cost is the one opening the message in a mail program with pictures
//! on has: the sender learns it was opened, when, and from what address. No
//! cookie goes with the request, and every address is the sender's, fixed
//! before any model saw the message; what a model chooses is which message
//! is opened. That is why mecha declares the tool a blind sender
//! (`effect::fetches_fixed`), not a silent one.
//!
//! A picture attached inside the message (`cid:`, a part named by its
//! `Content-ID`) costs no such thing: the handler reads it from the mailbox
//! ([`inside_wanted`] says which) and it is written in the same way, under
//! the same kinds and sizes.
//!
//! The browser is found, never installed ([`find_browser`]); with none the
//! tool refuses and names what to install.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::types::Email;

/// How long a render may take before the browser is killed.
const RENDER_TIMEOUT: Duration = Duration::from_secs(60);

/// The environment variable that names the browser outright.
pub const BROWSER_ENV: &str = "MECHA_PDF_BROWSER";

/// Chrome and Chromium, by the names and places they are installed under.
/// Chrome first: a snap-confined Chromium cannot read a file in the
/// system's temp directory, which is where the page is written.
const BROWSERS: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
];

/// The browser to render with: [`BROWSER_ENV`] when it names a file, else
/// the first of [`BROWSERS`] found, by path or on `PATH`.
pub fn find_browser() -> Option<PathBuf> {
    if let Some(named) = std::env::var_os(BROWSER_ENV).filter(|v| !v.is_empty()) {
        let path = PathBuf::from(named);
        return path.is_file().then_some(path);
    }
    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    BROWSERS.iter().find_map(|name| {
        let direct = Path::new(name);
        if direct.is_absolute() {
            return direct.is_file().then(|| direct.to_path_buf());
        }
        dirs.iter().map(|d| d.join(name)).find(|p| p.is_file())
    })
}

/// What the page lets load: inline style and `data:` pictures. Written in
/// the head ahead of the sender's markup, so nothing of theirs precedes it.
const POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; \
                      base-uri 'none'; form-action 'none'";

/// Text as text: the five characters markup is made of, replaced.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Whether `src` is a picture written into the markup as `data:`, of a
/// kind [`picture_type`] admits. So not SVG, here as there: it is markup.
fn carried_picture(src: &str) -> bool {
    let lower = src.trim_start().to_ascii_lowercase();
    lower
        .strip_prefix("data:")
        .and_then(|rest| rest.split([';', ',']).next())
        .is_some_and(|kind| picture_type(kind).is_some())
}

/// What a pass of [`cleaned`] does with a picture's address.
#[derive(Clone)]
enum Pictures {
    /// Note each picture's address, on the web or inside the message
    /// (`cid:`), as the sender wrote it and in the order met. The markup
    /// this pass returns is not used.
    Find(Arc<Mutex<(Vec<String>, HashSet<String>)>>),
    /// The page a browser is given: a `data:` picture stands, an address
    /// in the map is replaced by the `data:` picture fetched for it, and
    /// any other is dropped.
    Write(Arc<HashMap<String, String>>),
}

/// The sender's markup, cut to what a printed message needs.
fn cleaned(html: &str, pictures: Pictures) -> String {
    let mut builder = ammonia::Builder::default();
    builder
        .add_tags(["center", "font"])
        .add_generic_attributes([
            "style",
            "align",
            "valign",
            "width",
            "height",
            "bgcolor",
            "border",
            "cellpadding",
            "cellspacing",
            "colspan",
            "rowspan",
            "dir",
        ])
        .add_tag_attributes("font", ["color", "size", "face"])
        // `data:` for a picture carried in the message; the rest are a
        // link's, which is text in a PDF until a reader chooses to follow it.
        .url_schemes(HashSet::from(["data", "http", "https", "mailto", "cid"]))
        // A relative address has nothing to be relative to but the file
        // the browser is printing, so `rebate.html` or `/etc/passwd` would
        // be written into the PDF as a `file:` link on this machine.
        .url_relative(ammonia::UrlRelative::Deny)
        .attribute_filter(move |element, attribute, value| {
            // A picture is a `data:` one, or (on the first pass only) an
            // address this server may fetch. Anything else is dropped, so
            // its `alt` text stands in for it. `srcset` goes: one list of
            // many addresses is not worth parsing for a printed page.
            // The address is read here, off the parsed attribute, and never
            // found again in the markup as text: a message's prose can
            // spell ` src="…"` too.
            if attribute == "src" {
                if carried_picture(value) {
                    return Some(value.into());
                }
                return match &pictures {
                    // Every picture on the web is noted, the ones this
                    // server will not ask for too: they are counted as
                    // missing, since "none to fetch" and "some refused"
                    // are different things to tell a reader.
                    Pictures::Find(found) => {
                        let lower = value.trim_start().to_ascii_lowercase();
                        if lower.starts_with("https:")
                            || lower.starts_with("http:")
                            || lower.starts_with("cid:")
                        {
                            let mut found = found.lock().unwrap();
                            if found.1.insert(value.to_string()) {
                                found.0.push(value.to_string());
                            }
                        }
                        None
                    }
                    Pictures::Write(fetched) => fetched.get(value).map(|data| data.clone().into()),
                };
            }
            // `data:` is for a picture. As a link it is a page of the
            // sender's writing, opened from the PDF.
            // `cid:` is admitted above for a picture's `src` alone, and as
            // a link it points at nothing a PDF holds.
            if attribute == "href" {
                let lower = value.trim_start().to_ascii_lowercase();
                if lower.starts_with("data:") || lower.starts_with("cid:") {
                    return None;
                }
            }
            if element == "img" && attribute == "srcset" {
                return None;
            }
            // Inline style is the layout, kept unless it names an address:
            // `url(...)` is a fetch this filter does not read, and a
            // backslash is how CSS spells one without the letters.
            if attribute == "style" {
                let lower = value.to_ascii_lowercase();
                return (!lower.contains("url")
                    && !lower.contains('\\')
                    && !lower.contains("image"))
                .then(|| value.into());
            }
            Some(value.into())
        });
    builder.clean(html).to_string()
}

/// Whether `src` is an address this server may ask a picture of (the
/// first of [`fetch_picture`]'s checks, and the cheap one): `https`, port 443,
/// no user or password, and a host that is a public-looking name. An
/// address written as numbers, `localhost`, a one-word name and a name
/// under a private suffix are all this machine's own network or one beside
/// it, and a message must not be able to make a request there.
pub fn public_picture(src: &str) -> bool {
    const PRIVATE: &[&str] = &[
        "localhost",
        "local",
        "internal",
        "intranet",
        "lan",
        "home",
        "corp",
        "test",
        "invalid",
        "arpa",
        "onion",
        "ts.net",
    ];
    let Ok(url) = url::Url::parse(src.trim()) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|p| p != 443)
    {
        return false;
    }
    let Some(url::Host::Domain(host)) = url.host() else {
        return false;
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host.contains('.')
        && !PRIVATE
            .iter()
            .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
}

/// How many of a message's pictures are in the page: the ones on the web,
/// and the ones attached inside the message.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    pub fetched: usize,
    pub missed: usize,
    pub inside: usize,
    pub inside_missed: usize,
}

/// A picture attached inside the message, as the mailbox gave it.
#[derive(Debug, Clone)]
pub struct Inside {
    /// Its `Content-ID`, with or without the angle brackets.
    pub content_id: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// The `Content-ID` a `cid:` address or a part's header names, bare:
/// `cid:logo@x`, `<logo@x>` and `logo@x` are one picture.
pub fn content_id(written: &str) -> Option<String> {
    let written = written.trim();
    let bare = match written.get(..4) {
        Some(scheme) if scheme.eq_ignore_ascii_case("cid:") => &written[4..],
        _ => written,
    };
    let bare = bare.trim().trim_start_matches('<').trim_end_matches('>');
    (!bare.is_empty()).then(|| bare.to_string())
}

/// The addresses the body's pictures have, as written and in order.
fn pictures_named(email: &Email) -> Vec<String> {
    let found = Arc::new(Mutex::new((Vec::new(), HashSet::new())));
    cleaned(&email.body_html, Pictures::Find(Arc::clone(&found)));
    let named = std::mem::take(&mut found.lock().unwrap().0);
    named
}

fn is_inside(src: &str) -> bool {
    src.trim_start()
        .get(..4)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("cid:"))
}

/// The `Content-ID`s of the pictures the body shows from inside the
/// message: what the handler asks the mailbox for, and nothing else of the
/// message's parts. At most [`MAX_PICTURES`].
pub fn inside_wanted(email: &Email) -> Vec<String> {
    let mut seen = HashSet::new();
    pictures_named(email)
        .iter()
        .filter(|src| is_inside(src))
        .filter_map(|src| content_id(src))
        .filter(|id| seen.insert(id.clone()))
        .take(MAX_PICTURES)
        .collect()
}

/// The most pictures fetched for one message, the most bytes for one and
/// for all of them, and the time one hop and the whole pass may take.
pub const MAX_PICTURES: usize = 60;
pub const MAX_PICTURE: usize = 4 << 20;
pub const MAX_PICTURES_TOTAL: usize = 16 << 20;
const MAX_HOPS: usize = 4;
/// How many pictures are being fetched at one moment.
const PICTURES_AT_ONCE: usize = 8;
const HOP_TIMEOUT: Duration = Duration::from_secs(8);
/// The whole pass. A picture still out when it ends is left out.
const PASS_TIMEOUT: Duration = Duration::from_secs(30);
/// One picture's whole chain of hops. Each picture has its own clock and
/// they run side by side, so a slow one costs itself and no other, and
/// the pass takes this long at most.
const PICTURE_TIMEOUT: Duration = Duration::from_secs(20);

/// Addresses a message has no business making this machine ask.
/// `http_fetch`'s list in mecha-core (`tool::builtin::is_internal`, a
/// private function) with three more: multicast in both families, and an
/// IPv4 address inside the NAT64 prefix.
pub fn is_internal(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                // 169.254.0.0/16, which includes the cloud metadata endpoint.
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                // 100.64.0.0/10, carrier-grade NAT and tailnets.
                || (v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]))
                || v4.octets()[0] == 0
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // fc00::/7 unique-local, fe80::/10 link-local.
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
                // An IPv4 address in IPv6 clothes is checked as IPv4:
                // mapped (::ffff:a.b.c.d) and NAT64 (64:ff9b::/96).
                || v6.to_ipv4_mapped().is_some_and(|v4| is_internal(&IpAddr::V4(v4)))
                || (v6.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0]
                    && is_internal(&IpAddr::V4(std::net::Ipv4Addr::new(
                        (v6.segments()[6] >> 8) as u8,
                        v6.segments()[6] as u8,
                        (v6.segments()[7] >> 8) as u8,
                        v6.segments()[7] as u8,
                    ))))
        }
    }
}

/// The kinds of picture written into the page. Not SVG: it is markup, and
/// this is the one place the sender's bytes go in without being cut.
fn picture_type(content_type: &str) -> Option<&'static str> {
    match content_type
        .split(';')
        .next()?
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        _ => None,
    }
}

/// The operator's word on which hosts may be asked at all: `[security]
/// blocked_domains` and `allowed_domains`, read as `http_fetch` reads
/// them (`tool::builtin::check_url`). A host matches an entry by being it
/// or a name under it; blocked is checked first, and a non-empty allowed
/// list admits only what is on it.
#[derive(Debug, Default, Clone)]
pub struct Domains {
    pub blocked: Vec<String>,
    pub allowed: Vec<String>,
}

impl Domains {
    pub fn admits(&self, address: &str) -> bool {
        let Some(host) = url::Url::parse(address.trim()).ok().and_then(|u| {
            u.host_str()
                .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
        }) else {
            return false;
        };
        let matches = |pattern: &String| {
            let pattern = pattern.trim_start_matches('.').to_ascii_lowercase();
            host == pattern || host.ends_with(&format!(".{pattern}"))
        };
        !self.blocked.iter().any(matches)
            && (self.allowed.is_empty() || self.allowed.iter().any(matches))
    }
}

/// What one pass may still take in, across all its pictures: bytes are
/// drawn from it as they arrive, so the total is a cap on what is
/// fetched and held, not only on what is written into the page.
pub struct Budget(AtomicUsize);

impl Budget {
    pub fn new(bytes: usize) -> Self {
        Self(AtomicUsize::new(bytes))
    }

    /// Take `n` bytes, or nothing when fewer are left.
    fn take(&self, n: usize) -> bool {
        let mut left = self.0.load(Ordering::SeqCst);
        loop {
            let Some(after) = left.checked_sub(n) else {
                return false;
            };
            match self
                .0
                .compare_exchange(left, after, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return true,
                Err(now) => left = now,
            }
        }
    }
}

/// The checks a hop is put through. Production's are [`public_picture`],
/// the system's resolver and [`is_internal`]; a test brings its own so
/// the mechanics (no redirect followed unseen, the connection pinned to
/// the addresses that were checked) can be measured against a listener.
struct Vetting<A, R> {
    allowed: A,
    resolve: R,
    internal: fn(&IpAddr) -> bool,
}

/// Fetch one picture, a hop at a time. Each hop is vetted as the first
/// was: the address by [`public_picture`], the name resolved once here,
/// every address it resolved to by [`is_internal`], and the connection
/// pinned to those addresses so nothing resolves the name a second time.
/// A redirect is followed by hand, as a new hop. `None` for anything
/// else; the caller leaves the picture out.
pub async fn fetch_picture(
    src: &str,
    budget: &Budget,
    domains: &Domains,
) -> Option<(&'static str, Vec<u8>)> {
    let vetting = Vetting {
        // Every hop, so a redirect cannot lead off the operator's lists.
        allowed: |at: &str| public_picture(at) && domains.admits(at),
        resolve: |host: String, port: u16| async move {
            tokio::net::lookup_host((host.as_str(), port))
                .await
                .map(|found| found.collect::<Vec<SocketAddr>>())
                .unwrap_or_default()
        },
        internal: is_internal,
    };
    fetch_vetted(src, budget, &vetting).await
}

async fn fetch_vetted<A, R, Fut>(
    src: &str,
    budget: &Budget,
    vetting: &Vetting<A, R>,
) -> Option<(&'static str, Vec<u8>)>
where
    A: Fn(&str) -> bool,
    R: Fn(String, u16) -> Fut,
    Fut: std::future::Future<Output = Vec<SocketAddr>>,
{
    let mut at = url::Url::parse(src.trim()).ok()?;
    for _ in 0..MAX_HOPS {
        if !(vetting.allowed)(at.as_str()) {
            return None;
        }
        let host = at.host_str()?.to_string();
        let addrs = (vetting.resolve)(host.clone(), at.port_or_known_default()?).await;
        if addrs.is_empty() || addrs.iter().any(|a| (vetting.internal)(&a.ip())) {
            return None;
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(&host, &addrs)
            .no_proxy()
            .timeout(HOP_TIMEOUT)
            .build()
            .ok()?;
        let mut response = client
            .get(at.clone())
            .header(reqwest::header::ACCEPT, "image/*")
            .send()
            .await
            .ok()?;
        if response.status().is_redirection() {
            let to = response
                .headers()
                .get(reqwest::header::LOCATION)?
                .to_str()
                .ok()?;
            at = at.join(to).ok()?;
            continue;
        }
        if !response.status().is_success() {
            return None;
        }
        let kind = picture_type(
            response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)?
                .to_str()
                .ok()?,
        )?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if bytes.len() + chunk.len() > MAX_PICTURE || !budget.take(chunk.len()) {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        return (!bytes.is_empty()).then_some((kind, bytes));
    }
    None
}

/// Fetch the pictures at `wanted` with `fetch`, a few at a time, and
/// return each one that came back as the `data:` picture to write in its
/// place. Each picture has its own clock and the pass has one over all of
/// them; one that is slow, or still waiting its turn when the pass ends,
/// is left out and costs no other.
async fn fetched_pictures<F, Fut>(
    wanted: &[String],
    most: usize,
    most_bytes: usize,
    fetch: F,
) -> HashMap<String, String>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Option<(&'static str, Vec<u8>)>>,
{
    use base64::Engine;
    use futures::StreamExt;
    let ends = tokio::time::Instant::now() + PASS_TIMEOUT;
    let asked: Vec<String> = wanted.iter().take(most).cloned().collect();
    let got: Vec<Option<(&'static str, Vec<u8>)>> =
        futures::stream::iter(asked.into_iter().map(|src| {
            let one = fetch(src);
            async move {
                tokio::time::timeout_at(ends, tokio::time::timeout(PICTURE_TIMEOUT, one))
                    .await
                    .ok()?
                    .ok()?
            }
        }))
        .buffered(PICTURES_AT_ONCE)
        .collect()
        .await;
    let mut total = 0usize;
    let mut written = HashMap::new();
    for (src, got) in wanted.iter().zip(got) {
        let Some((kind, bytes)) = got else { continue };
        if total + bytes.len() > most_bytes {
            continue;
        }
        total += bytes.len();
        written.insert(
            src.clone(),
            format!(
                "data:{kind};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&bytes)
            ),
        );
    }
    written
}

/// The message's body as the browser gets it. One pass over the markup
/// finds the pictures this server may fetch, `fetch` gets them, and the
/// pass that writes the page puts each in as `data:` and drops every
/// address it has no picture for. A picture inside the message is one of
/// `inside`, matched by its `Content-ID`. A message with no HTML body is
/// its text, set as written.
async fn body<F, Fut>(email: &Email, inside: &[Inside], fetch: F) -> (String, Tally)
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Option<(&'static str, Vec<u8>)>>,
{
    if email.body_html.trim().is_empty() {
        return (
            format!(
                "<pre style=\"white-space:pre-wrap;font-family:inherit\">{}</pre>",
                escape(&email.body_text)
            ),
            Tally::default(),
        );
    }
    let (attached, on_the_web): (Vec<String>, Vec<String>) = pictures_named(email)
        .into_iter()
        .partition(|src| is_inside(src));
    let wanted: Vec<String> = on_the_web
        .iter()
        .filter(|src| public_picture(src))
        .cloned()
        .collect();
    // The mailbox's pictures first, under the kinds and sizes a fetched one
    // is held to (the bytes are the sender's either way), and out of the
    // same count and the same total: they cost no request, and what they
    // leave is what the web's pictures may use.
    let mut written = HashMap::new();
    let mut total = 0usize;
    let mut placed = 0usize;
    for src in &attached {
        use base64::Engine;
        let Some(id) = content_id(src) else { continue };
        let Some(picture) = inside
            .iter()
            .find(|p| content_id(&p.content_id).as_deref() == Some(id.as_str()))
        else {
            continue;
        };
        let Some(kind) = picture_type(&picture.mime_type) else {
            continue;
        };
        if placed == MAX_PICTURES
            || picture.bytes.len() > MAX_PICTURE
            || total + picture.bytes.len() > MAX_PICTURES_TOTAL
        {
            continue;
        }
        total += picture.bytes.len();
        placed += 1;
        written.insert(
            src.clone(),
            format!(
                "data:{kind};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&picture.bytes)
            ),
        );
    }
    let from_the_web = fetched_pictures(
        &wanted,
        MAX_PICTURES - placed,
        MAX_PICTURES_TOTAL - total,
        fetch,
    )
    .await;
    let fetched = from_the_web.len();
    written.extend(from_the_web);
    let tally = Tally {
        fetched,
        missed: on_the_web.len() - fetched,
        inside: placed,
        inside_missed: attached.len() - placed,
    };
    (
        cleaned(&email.body_html, Pictures::Write(Arc::new(written))),
        tally,
    )
}

/// The page the browser prints, with the message's web pictures fetched
/// ([`fetch_picture`]) and written into it. `domains` is the operator's
/// lists; `None` is "they could not be read", and then no picture is
/// asked for at all and every one is counted missing. `inside` is the
/// pictures the mailbox gave for [`inside_wanted`].
pub async fn page(email: &Email, domains: Option<&Domains>, inside: &[Inside]) -> (String, Tally) {
    // What arrives from the web is drawn from what the mailbox's pictures
    // can have left of the page's total.
    let held: usize = inside.iter().map(|p| p.bytes.len()).sum();
    let budget = Budget::new(MAX_PICTURES_TOTAL.saturating_sub(held));
    let budget = &budget;
    let (body, tally) = body(email, inside, |src| async move {
        fetch_picture(&src, budget, domains?).await
    })
    .await;
    (framed(email, &body), tally)
}

/// mecha's head and policy, the message's envelope, then the body.
fn framed(email: &Email, body: &str) -> String {
    let from = if email.from_name.trim().is_empty() {
        email.from_address.clone()
    } else {
        format!("{} <{}>", email.from_name, email.from_address)
    };
    let row = |label: &str, value: &str| {
        if value.trim().is_empty() {
            String::new()
        } else {
            format!("<div><b>{label}:</b> {}</div>", escape(value))
        }
    };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{POLICY}\">\
         <title>{title}</title></head>\
         <body style=\"font-family:Arial,Helvetica,sans-serif\">\
         <div style=\"font-size:12px;border-bottom:1px solid #999;\
         padding:0 0 8px;margin:0 0 12px\">{from}{to}{cc}{date}{subject}</div>\
         {body}</body></html>",
        title = escape(&email.subject),
        from = row("From", &from),
        to = row("To", &email.to_addresses.join(", ")),
        cc = row("Cc", &email.cc_addresses.join(", ")),
        date = row("Date", &email.date_received),
        subject = row("Subject", &email.subject),
    )
}

/// The file's name: the subject, tamed, or `message` when nothing is left.
pub fn file_name(email: &Email) -> String {
    let mut name = String::new();
    for c in email.subject.chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c);
        } else if !name.is_empty() && !name.ends_with('_') {
            name.push('_');
        }
        if name.len() >= 80 {
            break;
        }
    }
    let name = name.trim_end_matches('_');
    format!("{}.pdf", if name.is_empty() { "message" } else { name })
}

/// The browser's arguments: headless, a profile of its own, no route to
/// any network, one page printed to one file.
fn browser_args(profile: &Path, page: &Path, out: &Path) -> Vec<String> {
    vec![
        "--headless=new".into(),
        "--disable-gpu".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-extensions".into(),
        "--disable-background-networking".into(),
        "--disable-sync".into(),
        // No name resolves, and every request goes to a port nothing
        // listens on: with either alone an address written as numbers, or
        // a name the proxy would have resolved, still had a way out.
        "--host-resolver-rules=MAP * ~NOTFOUND".into(),
        "--proxy-server=127.0.0.1:9".into(),
        "--proxy-bypass-list=<-loopback>".into(),
        format!("--user-data-dir={}", profile.display()),
        "--no-pdf-header-footer".into(),
        format!("--print-to-pdf={}", out.display()),
        format!("file://{}", page.display()),
    ]
}

/// Render `html` to a PDF with `browser`. The page, the browser's profile
/// and the PDF live in a directory made for this one render and removed
/// after it. An error is a sentence for the model to read.
pub async fn render(browser: &Path, html: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let dir = std::env::temp_dir().join(format!(
        "mecha-mail-pdf-{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    let made = make_private(&dir);
    let result = match made {
        Ok(()) => render_in(browser, html, max_bytes, &dir).await,
        Err(e) => Err(format!("a folder to render in could not be made: {e}")),
    };
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn make_private(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)
}

async fn render_in(
    browser: &Path,
    html: &str,
    max_bytes: usize,
    dir: &Path,
) -> Result<Vec<u8>, String> {
    let (page, out, profile) = (
        dir.join("message.html"),
        dir.join("message.pdf"),
        dir.join("profile"),
    );
    std::fs::write(&page, html).map_err(|e| format!("the page could not be written: {e}"))?;
    let mut child = tokio::process::Command::new(browser)
        .args(browser_args(&profile, &page, &out))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("`{}` could not be started: {e}", browser.display()))?;
    match tokio::time::timeout(RENDER_TIMEOUT, child.wait()).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => return Err(format!("the browser did not finish: {e}")),
        Err(_) => {
            let _ = child.kill().await;
            return Err(format!(
                "the browser took longer than {} s and was stopped",
                RENDER_TIMEOUT.as_secs()
            ));
        }
    }
    // The file, not the exit status, is the answer: a browser that exits
    // zero with no PDF made nothing.
    let bytes = std::fs::read(&out)
        .map_err(|_| format!("`{}` made no PDF from the message", browser.display()))?;
    if !bytes.starts_with(b"%PDF-") {
        return Err("what the browser wrote is not a PDF".into());
    }
    if bytes.len() > max_bytes {
        return Err(format!(
            "the PDF is {} MB, over the {} MB a file may be",
            bytes.len().div_ceil(1 << 20),
            max_bytes >> 20
        ));
    }
    Ok(bytes)
}

/// What to say when there is no browser.
pub fn no_browser() -> String {
    if let Some(named) = std::env::var_os(BROWSER_ENV).filter(|v| !v.is_empty()) {
        return format!(
            "`{BROWSER_ENV}` names {}, which is not a file, so no PDF was made. Nothing was \
             fetched or written",
            Path::new(&named).display()
        );
    }
    format!(
        "no browser was found to make the PDF with: install Google Chrome or Chromium, or \
         name one as `{BROWSER_ENV}` in this server's `env` in mecha's config (a shell export \
         does not reach it). Nothing was fetched or written"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn email(subject: &str, html: &str, text: &str) -> Email {
        serde_json::from_value(serde_json::json!({
            "id": "gmail-1", "provider": "fixture", "provider_id": "1",
            "thread_id": "t", "message_id": null, "subject": subject,
            "from_address": "billing@air.example", "sender_known": true,
            "from_name": "Air <b>Example</b>",
            "to_addresses": ["ines@example.edu"], "cc_addresses": [], "bcc_addresses": [],
            "date_received": "2026-11-14T10:00:00Z", "date_known": true,
            "provider_arrival_at": "2026-11-14T10:00:00Z", "attachment_presence": false,
            "body_text": text, "body_html": html, "snippet": "", "labels": [],
            "is_read": true, "is_starred": false, "has_attachments": false,
            "list_unsubscribe": null, "is_draft": false, "direction_evidence": "not_draft"
        }))
        .unwrap()
    }

    /// A fetcher that answers for one address and records every one it
    /// was asked for.
    fn one_picture(
        asked: &std::sync::Mutex<Vec<String>>,
    ) -> impl Fn(String) -> std::future::Ready<Option<(&'static str, Vec<u8>)>> + '_ {
        move |src| {
            asked.lock().unwrap().push(src.clone());
            std::future::ready(
                (src == "https://img.air.example/logo.png?a=1&b=2")
                    .then(|| ("image/png", b"\x89PNG-bytes".to_vec())),
            )
        }
    }

    /// The page for `email` with no picture fetched at all.
    async fn offline(email: &Email) -> String {
        let (body, _) = body(email, &[], |_| std::future::ready(None)).await;
        framed(email, &body)
    }

    /// Everything that could run, navigate or fetch is gone, and what a
    /// receipt needs to read as one stays. The one web picture that passes
    /// is fetched by this server and written in; the browser's page asks
    /// the web for nothing.
    #[tokio::test]
    async fn the_page_keeps_the_layout_and_nothing_that_runs_or_fetches() {
        let html = r##"<html><head>
            <meta http-equiv="refresh" content="0;url=file:///etc/passwd">
            <link rel="stylesheet" href="https://t.example/s.css">
            <style>@import url(https://t.example/i.css);</style>
            <script>fetch('https://t.example/x')</script></head>
            <body onload="steal()">
            <table width="600" bgcolor="#eeeeee"><tr><td style="color:#c00" align="right">Total $871.80</td></tr></table>
            <img src="http://t.example/pixel.gif" alt="Air Example">
            <img src="https://img.air.example/logo.png?a=1&amp;b=2" srcset="https://t.example/2x.png 2x" alt="mark">
            <img src="https://img.air.example/logo.png?a=1&amp;b=2" alt="again">
            <img src="https://img.air.example/gone.png" alt="gone">
            <a href="data:text/html,hello">page</a>
            <a href="rebate.html">rebate</a> <a href="/etc/passwd">local</a> <a href="//t.example/x">proto</a>
            <p>to embed it write &lt;img src="https://prose.example/t.png"&gt; or src="https://prose.example/u.png" here</p>
            <img src="https://127.0.0.1/admin" alt="n">
            <img src="https://localhost/x.png" alt="l">
            <img src="https://box.tail1234.ts.net:8443/x.png" alt="t">
            <td style="background:url(https://t.example/bg.png)">bg</td>
            <td style="background:u\72l(https://t.example/bg2.png)">bg2</td>
            <img src="file:///home/ines/.ssh/id_ed25519" alt="key">
            <img src="data:image/png;base64,iVBORw0KGgo=" alt="logo">
            <img src="data:image/svg+xml,%3Csvg%20onload%3D1%3E" alt="vector">
            <img src="data:text/html;base64,PGI+" alt="notpic">
            <iframe src="file:///etc/hosts"></iframe>
            <object data="file:///etc/hosts"></object>
            <form action="https://t.example/f"><input name="a"></form>
            <a href="javascript:alert(1)">bad</a> <a href="https://air.example/r">receipt</a>
            </body></html>"##;
        let asked = std::sync::Mutex::new(Vec::new());
        let message = email("Your Flight Receipt", html, "");
        let (body, tally) = body(&message, &[], one_picture(&asked)).await;
        let page = framed(&message, &body);
        // Asked once each, as the sender wrote them, and nothing else:
        // not the http pixel, not an address on this machine, not a file.
        assert_eq!(
            *asked.lock().unwrap(),
            [
                "https://img.air.example/logo.png?a=1&b=2",
                "https://img.air.example/gone.png"
            ]
        );
        // One fetched; missing are the one that did not come back and the
        // four this server would not ask for (http, 127.0.0.1, localhost,
        // the tailnet name).
        assert_eq!(
            tally,
            Tally {
                inside: 0,
                inside_missed: 0,
                fetched: 1,
                missed: 5
            }
        );
        assert_eq!(
            page.matches("data:image/png;base64,iVBORw0KGgo=").count(),
            1
        );
        let written = format!("src=\"data:image/png;base64,{}\"", {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.encode(b"\x89PNG-bytes")
        });
        assert_eq!(page.matches(&written).count(), 2, "both uses: {page}");
        for gone in [
            "https://img",
            "data:text",
            "rebate.html",
            "passwd",
            "href=\"/",
            "svg",
            "refresh",
            "file:",
            "<script",
            "fetch(",
            "<style",
            "@import",
            "<link",
            "onload",
            "t.example",
            "127.0.0.1",
            "localhost",
            "ts.net",
            "srcset",
            "background",
            "<iframe",
            "<object",
            "<form",
            "<input",
            "javascript:",
        ] {
            assert!(!page.contains(gone), "{gone} survived: {page}");
        }
        for kept in [
            "Total $871.80",
            "width=\"600\"",
            "bgcolor=\"#eeeeee\"",
            "style=\"color:#c00\"",
            "alt=\"Air Example\"",
            "data:image/png;base64,iVBORw0KGgo=",
            "alt=\"gone\"",
            "href=\"https://air.example/r\"",
        ] {
            assert!(page.contains(kept), "{kept} was lost: {page}");
        }
        // The policy is mecha's, and it is ahead of the sender's markup.
        let policy = page.find("Content-Security-Policy").unwrap();
        assert!(policy < page.find("Total $871.80").unwrap());
        assert!(page.contains("default-src 'none'"));
        assert!(page.contains("img-src data:;"));
    }

    /// The caps hold: past the count nothing is asked for, and a picture
    /// that would take the page past its size is left out.
    #[tokio::test]
    async fn pictures_are_fetched_up_to_the_caps() {
        let many: String = (0..MAX_PICTURES + 5)
            .map(|n| format!("<img src=\"https://img.air.example/{n}.png\">"))
            .collect();
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let (body, tally) = body(&email("s", &many, ""), &[], |_| {
            asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::future::ready(Some(("image/png", vec![0u8; MAX_PICTURES_TOTAL / 10])))
        })
        .await;
        assert_eq!(
            asked.load(std::sync::atomic::Ordering::SeqCst),
            MAX_PICTURES
        );
        assert_eq!(tally.fetched, 10);
        assert_eq!(tally.missed, MAX_PICTURES + 5 - 10);
        // What is fetched is capped as it arrives, not only what is
        // written: the budget gives out bytes once.
        let budget = Budget::new(10);
        assert!(budget.take(6));
        assert!(!budget.take(6), "more than is left is refused whole");
        assert!(budget.take(4));
        assert!(!budget.take(1));
        assert_eq!(body.matches("data:image/png").count(), 10);
        assert!(!body.contains("https://"), "nothing is left to ask for");
    }

    /// One picture that never answers costs itself: the others are in the
    /// page, and the pass ends when that picture's own clock does.
    #[tokio::test(start_paused = true)]
    async fn a_picture_that_never_answers_does_not_lose_the_others() {
        let html = "<img src=\"https://img.air.example/slow.png\">\
                    <img src=\"https://img.air.example/a.png\">\
                    <img src=\"https://img.air.example/b.png\">";
        let started = tokio::time::Instant::now();
        let (body, tally) = body(&email("s", html, ""), &[], |src: String| async move {
            if src.ends_with("slow.png") {
                std::future::pending::<()>().await;
            }
            Some(("image/gif", b"GIF89a".to_vec()))
        })
        .await;
        assert_eq!(
            tally,
            Tally {
                inside: 0,
                inside_missed: 0,
                fetched: 2,
                missed: 1
            }
        );
        assert_eq!(body.matches("data:image/gif").count(), 2, "{body}");
        assert!(!body.contains("slow.png"));
        assert_eq!(started.elapsed(), PICTURE_TIMEOUT);
    }

    /// A server on this machine that answers every request with `reply`,
    /// and counts the requests it got.
    async fn answering(reply: String) -> (u16, Arc<AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&hits);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                counted.fetch_add(1, Ordering::SeqCst);
                let mut request = [0u8; 2048];
                let _ = socket.read(&mut request).await;
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        (port, hits)
    }

    /// The two mechanics the guard rests on, measured against listeners:
    /// the connection goes to the addresses that were checked (a name no
    /// resolver but the vetting's knows is reached), and a redirect is a
    /// new hop put through the checks, never followed unseen (one that
    /// the checks refuse is not asked, though it would have answered).
    #[tokio::test]
    async fn a_hop_is_pinned_to_what_was_checked_and_a_redirect_is_checked_too() {
        let picture = "HTTP/1.1 200 OK\r\nContent-Type: image/gif\r\nContent-Length: 6\r\n\
                       Connection: close\r\n\r\nGIF89a"
            .to_string();
        let (inside, inside_hits) = answering(picture.clone()).await;
        let (direct, _) = answering(picture.clone()).await;
        let (hopping, _) = answering(format!(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{inside}/in.gif\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        ))
        .await;
        let (onward, _) = answering(format!(
            "HTTP/1.1 302 Found\r\nLocation: http://second.pictures.invalid:{direct}/b.gif\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        ))
        .await;
        // A name is allowed, an address written as numbers is not; the
        // name resolves, here and nowhere else, to this machine.
        let vetting = Vetting {
            allowed: |at: &str| at.contains(".pictures.invalid"),
            resolve: |_host: String, port: u16| async move {
                vec![SocketAddr::from(([127, 0, 0, 1], port))]
            },
            internal: |_: &IpAddr| false,
        };
        let budget = Budget::new(1 << 20);
        let get = |port: u16| {
            let src = format!("http://first.pictures.invalid:{port}/a.gif");
            let (budget, vetting) = (&budget, &vetting);
            async move { fetch_vetted(&src, budget, vetting).await }
        };
        assert_eq!(get(direct).await, Some(("image/gif", b"GIF89a".to_vec())));
        assert_eq!(
            get(onward).await,
            Some(("image/gif", b"GIF89a".to_vec())),
            "a redirect to an allowed name is followed, as a hop"
        );
        assert_eq!(get(hopping).await, None);
        assert_eq!(
            inside_hits.load(Ordering::SeqCst),
            0,
            "the address the redirect named was never asked"
        );
        // And every address a name resolves to is checked.
        let wary = Vetting {
            allowed: vetting.allowed,
            resolve: vetting.resolve,
            internal: |_: &IpAddr| true,
        };
        assert_eq!(
            fetch_vetted(
                &format!("http://first.pictures.invalid:{direct}/a.gif"),
                &budget,
                &wary
            )
            .await,
            None
        );
    }

    /// The operator's lists hold here as they do for `http_fetch`, and
    /// before any name is looked up: a blocked host is not asked, and with
    /// an allowed list only a host on it is. With no lists readable, the
    /// page asks for no picture at all.
    #[tokio::test]
    async fn the_operators_domain_lists_hold_for_a_picture() {
        let lists = |blocked: &[&str], allowed: &[&str]| Domains {
            blocked: blocked.iter().map(|s| s.to_string()).collect(),
            allowed: allowed.iter().map(|s| s.to_string()).collect(),
        };
        let open = lists(&[], &[]);
        assert!(open.admits("https://img.air.example/a.png"));
        let blocked = lists(&["Air.Example"], &[]);
        assert!(!blocked.admits("https://img.air.example/a.png"));
        assert!(!blocked.admits("https://air.example./a.png"));
        assert!(blocked.admits("https://notair.example/a.png"));
        let only = lists(&["bad.cdn.example"], &[".cdn.example"]);
        assert!(only.admits("https://x.cdn.example/a.png"));
        assert!(
            !only.admits("https://bad.cdn.example/a.png"),
            "blocked wins"
        );
        assert!(!only.admits("https://img.air.example/a.png"));
        assert!(!only.admits("not a url"));
        let message = email(
            "s",
            "<img src=\"https://img.air.example/a.png\" alt=\"a\">",
            "",
        );
        let (page, tally) = page(&message, None, &[]).await;
        assert_eq!(tally.fetched, 0);
        assert_eq!(tally.missed, 1);
        assert!(page.contains("alt=\"a\"") && !page.contains("img.air.example"));
    }

    /// What comes back must call itself a picture of a kind written in.
    #[tokio::test]
    async fn a_picture_inside_the_message_is_written_in_by_its_content_id() {
        let html = r#"<p>Receipt</p>
            <img src="cid:logo@shop.example" alt="logo">
            <img src="CID:scan%201" alt="scan">
            <img src="cid:drawing" alt="drawing">
            <img src="cid:huge" alt="huge">
            <img src="cid:absent" alt="absent">
            <a href="cid:logo@shop.example">see</a>"#;
        let message = email("s", html, "");
        assert_eq!(
            inside_wanted(&message),
            ["logo@shop.example", "scan%201", "drawing", "huge", "absent"]
        );
        let picture = |id: &str, kind: &str, bytes: Vec<u8>| Inside {
            content_id: id.into(),
            mime_type: kind.into(),
            bytes,
        };
        let inside = [
            // The header's spelling, brackets and all.
            picture("<logo@shop.example>", "image/png", b"PNGBYTES".to_vec()),
            picture("scan%201", "IMAGE/JPEG; name=x", b"JPEGBYTES".to_vec()),
            // Markup, whatever the mailbox calls it.
            picture("drawing", "image/svg+xml", b"<svg onload=x>".to_vec()),
            picture("huge", "image/png", vec![0; MAX_PICTURE + 1]),
            // Not named by the body: never written.
            picture("unasked", "image/png", b"UNASKED".to_vec()),
        ];
        let (body, tally) = body(&message, &inside, |_| std::future::ready(None)).await;
        assert_eq!(
            tally,
            Tally {
                fetched: 0,
                missed: 0,
                inside: 2,
                inside_missed: 3
            }
        );
        assert!(
            body.contains("data:image/png;base64,UE5HQllURVM="),
            "{body}"
        );
        assert!(
            body.contains("data:image/jpeg;base64,SlBFR0JZVEVT"),
            "{body}"
        );
        assert_eq!(body.matches("src=").count(), 2, "{body}");
        assert!(!body.contains("cid:") && !body.contains("CID:"), "{body}");
        assert!(
            !body.contains("svg") && !body.contains("VU5BU0tFRA"),
            "{body}"
        );
        for alt in ["drawing", "huge", "absent"] {
            assert!(body.contains(&format!("alt=\"{alt}\"")), "{alt}: {body}");
        }
    }

    #[tokio::test]
    async fn the_pictures_inside_and_on_the_web_share_one_count_and_one_total() {
        let big = MAX_PICTURES_TOTAL / 4;
        let html: String = (0..4)
            .map(|n| {
                format!(r#"<img src="cid:in{n}"><img src="https://img.shop.example/{n}.png">"#)
            })
            .collect();
        let inside: Vec<Inside> = (0..3)
            .map(|n| Inside {
                content_id: format!("in{n}"),
                mime_type: "image/png".into(),
                bytes: vec![0; big],
            })
            .collect();
        let (_, tally) = body(&email("s", &html, ""), &inside, |_| async move {
            Some(("image/png", vec![0; big]))
        })
        .await;
        assert_eq!(
            tally,
            Tally {
                fetched: 1,
                missed: 3,
                inside: 3,
                inside_missed: 1
            },
            "three quarters inside leaves one quarter for the web"
        );
    }

    #[test]
    fn only_a_picture_is_written_into_the_page() {
        assert_eq!(picture_type("image/png"), Some("image/png"));
        assert_eq!(picture_type("IMAGE/JPEG; charset=x"), Some("image/jpeg"));
        for no in [
            "image/svg+xml",
            "text/html",
            "application/pdf",
            "",
            "image/",
        ] {
            assert_eq!(picture_type(no), None, "{no}");
        }
    }

    /// The addresses a picture is never asked of, however the name that
    /// led there was spelled.
    #[test]
    fn an_address_on_this_machine_or_its_network_is_internal() {
        for inside in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.9",
            "192.168.1.1",
            "169.254.169.254",
            "100.100.100.100",
            "0.0.0.0",
            "224.0.0.1",
            "::1",
            "::",
            "fc00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "ff02::1",
        ] {
            assert!(is_internal(&inside.parse().unwrap()), "{inside}");
        }
        for outside in [
            "93.184.216.34",
            "2606:2800:220:1:248:1893:25c8:1946",
            "64:ff9b::5db8:d822",
        ] {
            assert!(!is_internal(&outside.parse().unwrap()), "{outside}");
        }
    }

    /// A hop that is not `https` to a public name ends the fetch before
    /// any name is looked up, the first hop included.
    #[tokio::test]
    async fn a_picture_is_not_asked_of_an_address_that_fails_the_first_check() {
        for no in [
            "https://127.0.0.1/x.png",
            "https://localhost/x.png",
            "http://img.air.example/x.png",
            "https://nas.local/x.png",
            "not a url",
        ] {
            let budget = Budget::new(1 << 20);
            assert!(
                fetch_picture(no, &budget, &Domains::default())
                    .await
                    .is_none(),
                "{no}"
            );
        }
    }

    /// A picture is asked for from a public name over https, and from
    /// nowhere that names this machine or its network.
    #[test]
    fn a_picture_is_asked_for_only_from_a_public_host_over_https() {
        for yes in [
            "https://img.air.example/logo.png",
            " https://cdn.air.example:443/a/b.png?x=1",
            "https://IMG.Air.Example./logo.png",
        ] {
            assert!(public_picture(yes), "{yes}");
        }
        for no in [
            "http://img.air.example/logo.png",
            "https://127.0.0.1/x.png",
            "https://2130706433/x.png",
            "https://[::1]/x.png",
            "https://10.0.0.5/x.png",
            "https://localhost/x.png",
            "https://printer/x.png",
            "https://nas.local/x.png",
            "https://box.tail1234.ts.net/x.png",
            "https://svc.internal/x.png",
            "https://img.air.example:8443/x.png",
            "https://user:pw@img.air.example/x.png",
            "file:///etc/passwd",
            "//img.air.example/x.png",
            "cid:part1",
            "not a url",
        ] {
            assert!(!public_picture(no), "{no}");
        }
    }

    /// The envelope is text: a display name cannot write markup into it.
    #[tokio::test]
    async fn the_envelope_is_escaped_and_a_text_message_is_set_as_written() {
        let page = offline(&email(
            "Re: <img src=x onerror=1>",
            "",
            "Paid <b>in full</b>\n  two spaces",
        ))
        .await;
        assert!(page.contains("Air &lt;b&gt;Example&lt;/b&gt; &lt;billing@air.example&gt;"));
        assert!(!page.contains("<img"));
        assert!(page.contains("Paid &lt;b&gt;in full&lt;/b&gt;"));
        assert!(page.contains("<b>To:</b> ines@example.edu"));
        assert!(!page.contains("<b>Cc:</b>"), "an empty row is left out");
    }

    #[test]
    fn the_file_is_named_for_the_subject() {
        let named = |s: &str| file_name(&email(s, "", ""));
        assert_eq!(
            named("Your Flight Receipt - INES 02DEC26"),
            "Your_Flight_Receipt_INES_02DEC26.pdf"
        );
        assert_eq!(named("../../etc/passwd"), "etc_passwd.pdf");
        assert_eq!(named("  ???  "), "message.pdf");
        assert!(named(&"long ".repeat(60)).len() <= 85);
    }

    /// The route out is closed by the arguments themselves.
    #[test]
    fn the_browser_is_given_no_network() {
        let args = browser_args(
            Path::new("/p"),
            Path::new("/d/m.html"),
            Path::new("/d/m.pdf"),
        );
        for wanted in [
            "--host-resolver-rules=MAP * ~NOTFOUND",
            "--proxy-server=127.0.0.1:9",
            "--proxy-bypass-list=<-loopback>",
            "--print-to-pdf=/d/m.pdf",
            "--user-data-dir=/p",
        ] {
            assert!(args.iter().any(|a| a == wanted), "{wanted}: {args:?}");
        }
        assert_eq!(args.last().unwrap(), "file:///d/m.html");
    }

    /// A real browser, where this machine has one: the PDF is a PDF. And
    /// the browser's own confinement is measured, on markup that skipped
    /// the cut and carries no policy: a picture on a listener on this
    /// machine is never asked for. Skipped with a line when there is no
    /// browser, and a failure when the run requires its backends.
    #[tokio::test]
    async fn a_message_is_printed_by_a_real_browser() {
        let _one_at_a_time = RENDERS.lock().await;
        let Some(browser) = find_browser() else {
            if std::env::var("MECHA_TEST_REQUIRE_BROWSER").as_deref() == Ok("1") {
                panic!("no browser, and MECHA_TEST_REQUIRE_BROWSER=1");
            }
            eprintln!("skipped: no Chrome or Chromium on this machine");
            return;
        };
        let html = offline(&email(
            "Your Flight Receipt",
            "<table><tr><td>Total $871.80</td></tr></table>",
            "",
        ))
        .await;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let raw = format!(
            "<html><body><p>x</p><img src=\"http://127.0.0.1:{port}/a.png\">\
             <img src=\"http://localhost:{port}/b.png\"></body></html>"
        );
        render(&browser, &raw, 25 << 20).await.unwrap();
        assert!(
            matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "the browser reached a listener on this machine"
        );
        let bytes = render(&browser, &html, 25 << 20).await.unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(bytes.len() > 1000, "{} bytes", bytes.len());
        let small = render(&browser, &html, 10).await.unwrap_err();
        assert!(small.contains("over the"), "{small}");
    }

    #[tokio::test]
    async fn a_browser_that_makes_nothing_is_an_error_and_leaves_nothing() {
        let _one_at_a_time = RENDERS.lock().await;
        let before = leftovers();
        // A program that runs and writes nothing: `true`, which a Mac keeps
        // in `/usr/bin`.
        let nothing = ["/bin/true", "/usr/bin/true"]
            .into_iter()
            .map(Path::new)
            .find(|p| p.exists())
            .expect("a `true` on this machine");
        let err = render(nothing, "<p>x</p>", 1 << 20).await.unwrap_err();
        assert!(err.contains("made no PDF"), "{err}");
        let err = render(Path::new("/no/such/browser"), "<p>x</p>", 1 << 20)
            .await
            .unwrap_err();
        assert!(err.contains("could not be started"), "{err}");
        assert_eq!(leftovers(), before, "the render's folder is removed");
    }

    /// The tests that render count this process's folders in the temp
    /// directory, so they take turns.
    static RENDERS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn leftovers() -> usize {
        let mine = format!("mecha-mail-pdf-{}-", std::process::id());
        std::fs::read_dir(std::env::temp_dir())
            .map(|d| {
                d.filter_map(Result::ok)
                    .filter(|e| e.file_name().to_string_lossy().starts_with(&mine))
                    .count()
            })
            .unwrap_or(0)
    }
}
