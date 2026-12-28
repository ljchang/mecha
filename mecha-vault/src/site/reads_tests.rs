//! `reads.rs` in a real Chrome: a site that sends every kind of write there
//! is, opened first as the owner sees it, where each has to arrive, and then
//! to be read, on the same profile, where none may.
//!
//! In the wall, with the other tests of it (`wall_tests.rs`). And in a
//! Chrome of this machine's with no wall, which any developer can run:
//!
//! `MECHA_TEST_CHROME=/path/to/chrome cargo test -p mecha-vault --lib
//! in_a_bare_chrome -- --ignored`

// On a Mac only the VM's tests use these, and they are behind a feature.
#![cfg_attr(
    all(target_os = "macos", not(feature = "macos-vm-tests")),
    allow(dead_code)
)]

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::view::View;

/// Every write the pages make, by the name each sends.
const REQUESTS: [&str; 9] = [
    "page",
    "beacon",
    "form",
    "blob-worker",
    "worker",
    "shared",
    "service",
    "frame",
    "frame-worker",
];
const SOCKETS: [&str; 5] = [
    "page-ws",
    "worker-ws",
    "shared-ws",
    "service-ws",
    "frame-ws",
];

/// The site, on names a browser holds to be secure without a certificate,
/// or it would have no service worker.
pub(super) struct Writer {
    pub(super) at: SocketAddr,
    came: Arc<Mutex<BTreeSet<String>>>,
    pub(super) posts: Arc<Mutex<Vec<String>>>,
}

impl Writer {
    pub(super) async fn start() -> Writer {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let at = listener.local_addr().unwrap();
        let came: Arc<Mutex<BTreeSet<String>>> = Arc::default();
        let log = came.clone();
        let posts: Arc<Mutex<Vec<String>>> = Arc::default();
        let received = posts.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let log = log.clone();
                let received = received.clone();
                tokio::spawn(async move {
                    let mut head = vec![0; 8192];
                    let n = stream.read(&mut head).await.unwrap_or(0);
                    let mut head = String::from_utf8_lossy(&head[..n]).into_owned();
                    // Closed with a body unread, it is an error to the page.
                    let length = head.lines().find_map(|l| {
                        let (name, n) = l.split_once(": ")?;
                        let is = name.eq_ignore_ascii_case("content-length");
                        is.then(|| n.trim().parse::<usize>().ok())?
                    });
                    while let Some((_, body)) = head.split_once("\r\n\r\n") {
                        let mut more = [0; 1024];
                        match length.is_some_and(|l| body.len() < l) {
                            true => match stream.read(&mut more).await {
                                Ok(n) if n > 0 => {
                                    head.push_str(&String::from_utf8_lossy(&more[..n]))
                                }
                                _ => break,
                            },
                            false => break,
                        }
                    }
                    let mut line = head.split(' ');
                    let method = line.next().unwrap_or_default();
                    let path = line.next().unwrap_or("/");
                    let (path, name) = path.split_once('?').unwrap_or((path, ""));
                    if method == "POST" || path == "/ws" || path == "/said" {
                        log.lock().unwrap().insert(name.to_string());
                    }
                    if method == "POST" {
                        received.lock().unwrap().push(path.into());
                        if path == "/move" {
                            let _=stream.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /again\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                            return;
                        }
                    }
                    let (kind, body) = page(path, at.port());
                    // Kept by the browser, all but what says it was asked:
                    // a page out of its cache is held to the rule as well,
                    // and a closing browser is the quicker to write.
                    let keep = match path {
                        "/said" => "no-store",
                        _ => "max-age=3600",
                    };
                    let _ = stream
                        .write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nCache-Control: {keep}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await;
                });
            }
        });
        Writer { at, came, posts }
    }

    pub(super) fn home(&self) -> String {
        format!("http://bank.localhost:{}/home", self.at.port())
    }

    /// What arrived, once all of `for_these` has or time is up.
    async fn came(&self, for_these: &[&str]) -> BTreeSet<String> {
        for _ in 0..100 {
            let all = {
                let came = self.came.lock().unwrap();
                for_these.iter().all(|w| came.contains(*w))
            };
            if all {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // And what may still be on its way.
        tokio::time::sleep(Duration::from_secs(1)).await;
        std::mem::take(&mut *self.came.lock().unwrap())
    }
}

fn page(path: &str, port: u16) -> (&'static str, String) {
    let post = |name: &str| {
        format!("fetch('/w/{name}?{name}', {{method: 'POST', body: 'x'}}).catch(() => 0);")
    };
    let ws = |host: &str, name: &str| {
        format!("try {{ new WebSocket('ws://{host}.localhost:{port}/ws?{name}') }} catch (e) {{}}")
    };
    let script = "text/javascript";
    match path {
        "/home" => (
            "text/html",
            format!(
                r#"<p>me@example.org</p><script>
{page} {page_ws}
navigator.sendBeacon('/w/beacon?beacon', 'x');
new Worker('/worker.js'); new SharedWorker('/shared.js');
new Worker(URL.createObjectURL(new Blob(["fetch('http://bank.localhost:{port}/w/blob-worker?blob-worker', {{method: 'POST', body: 'x', mode: 'no-cors'}})"])));
navigator.serviceWorker.register('/service.js');
navigator.serviceWorker.getRegistrations().then(all => all.forEach(r => r.active && r.active.postMessage('go')));
fetch('/said?home-ran');
</script><iframe src="http://other.localhost:{port}/frame"></iframe><iframe src="/form"></iframe>"#,
                page = post("page"),
                page_ws = ws("bank", "page-ws"),
            ),
        ),
        "/writes"=>("text/html",r#"
<button onclick="fetch('/once',{method:'POST',body:'one'}).then(()=>document.title='Done')">Once</button>
<button onclick="fetch('/move',{method:'POST',body:'two'})">Move</button>
<button onclick="fetch('/end',{method:'POST',body:'three'})">End</button>
<form method=post action="/plain"><input name=q aria-label="Word"><button>Plain</button></form>
<form method=post action="/plain" target=_blank><button>Newtab</button></form>
<form method=post action="/plain" target=_blank rel=opener><button>Opener</button></form>
<form method=post action="/plain" target=inner><button>Framed</button></form><iframe name=inner></iframe>
<button onclick="document.getElementById('l').click()">Linked</button><a id=l href="/orders" target=_blank>Go</a>
<button onclick="document.getElementById('m').click()">Kept</button><a id=m href="/orders" target=_blank rel=opener>Go</a>
<button onclick="document.getElementById('o').click()">Offsite</button><a id=o href="http://off.localhost/x" target=_blank>Go</a>
<button onclick="window.open('/orders')">Window</button>
<script>
navigator.sendBeacon('/background','beacon');
for (const name of ['read','miss']) {
  fetch('/list',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({name,n:2})});
}
</script>"#.into()),
        "/shop" => (
            "text/html",
            format!(
                r#"<title>Shop</title><a href="/orders">Orders</a>
<a href="http://other.localhost:{port}/orders">Elsewhere</a>
<form action="/found"><label>Search <input name=q></label></form>
<button onclick="fetch('/w/save', {{method: 'POST', body: 'x'}}).catch(() => 0)">Save</button>
<button onclick="window.open('/orders')">Window</button>"#
            ),
        ),
        "/orders" => (
            "text/html",
            "<title>Orders</title><h1>Two orders</h1>".into(),
        ),
        "/plain" => ("text/html", "<h1>Sent plainly</h1>".into()),
        "/found" => ("text/html", "<h1>Found lamp</h1>".into()),
        "/form" => (
            "text/html",
            r#"<form method=post action="/w/form?form" id=f></form><script>f.submit()</script>"#
                .into(),
        ),
        "/frame" => (
            "text/html",
            format!(
                "<script>{} {} new Worker('/frame-worker.js'); fetch('/said?frame-ran')</script>",
                post("frame"),
                ws("other", "frame-ws")
            ),
        ),
        "/worker.js" => (script, post("worker") + &ws("bank", "worker-ws")),
        "/frame-worker.js" => (script, post("frame-worker")),
        "/shared.js" => (script, post("shared") + &ws("bank", "shared-ws")),
        // It writes when it is put in and, left behind, when a page of the
        // next session speaks to it. It also stands in front of every load.
        "/service.js" => (
            script,
            format!(
                "const go = () => {{ {} {} }}; go(); self.onmessage = go;
self.oninstall = () => self.skipWaiting(); self.onactivate = (e) => e.waitUntil(clients.claim());
self.onfetch = (e) => e.respondWith(fetch(e.request));",
                post("service"),
                ws("bank", "service-ws")
            ),
        ),
        _ => ("text/html", String::new()),
    }
}

/// The whole of it. `open` opens the site, to be read or not, on one profile.
/// Gives back what arrived while readings were being closed, of which there
/// are a few, since whether a worker is quick enough is a race.
pub(super) async fn a_reading_sends_only_reads<F>(
    site: &Writer,
    open: impl Fn(bool) -> F,
) -> BTreeSet<String>
where
    F: std::future::Future<Output = View>,
{
    let all: BTreeSet<String> = REQUESTS
        .iter()
        .chain(&SOCKETS)
        .chain(&["home-ran", "frame-ran"])
        .map(|w| w.to_string())
        .collect();
    let names: Vec<&str> = all.iter().map(String::as_str).collect();

    // The control. Without it, a page that did not load would pass.
    let view = open(false).await;
    let came = site.came(&names).await;
    assert_eq!(came, all, "as the owner sees it, everything arrives");
    view.end().await.unwrap();
    // The bare browser ends with the last hold on it.
    drop(view);
    site.came(&[]).await;

    let mut late = BTreeSet::new();
    // The last two are dropped, as when the vault itself goes.
    for ending in 0..6 {
        let view = open(true).await;
        let came = site.came(&["home-ran", "frame-ran"]).await;
        let ran: BTreeSet<String> = ["home-ran", "frame-ran"].map(String::from).into();
        assert_eq!(came, ran, "only reads may arrive, and both pages ran");
        // And each was stopped, not merely never made. The service worker made
        // none: it did not run.
        let refused = view.refused().unwrap();
        for name in REQUESTS.iter().filter(|name| **name != "service") {
            assert!(
                refused
                    .iter()
                    .any(|r| r.method == "POST" && r.path == format!("/w/{name}")),
                "{name}: {refused:?}"
            );
        }
        if ending < 4 {
            view.end().await.unwrap();
        }
        drop(view);
        late.extend(site.came(&[]).await);
    }
    late
}

/// A Chrome of this machine's, with no wall. Its own sandbox is off, since
/// the pages are this file's; and so is its check of local addresses, since a
/// replaced page counts as from the internet and its frame would not load.
#[cfg(target_os = "linux")]
fn bare(profile: &std::path::Path) -> (Arc<super::cdp::Cdp>, tokio::process::Child) {
    let chrome = std::env::var("MECHA_TEST_CHROME").expect("the path of a Chrome");
    // The debugging pipe is descriptors 3 and 4.
    let mut child = tokio::process::Command::new("sh")
        .args(["-c", r#"exec "$@" 3<&0 4>&1 >/dev/null 2>&1"#, "sh"])
        .arg(chrome)
        .args(["--headless=new", "--no-sandbox", "--no-first-run"])
        .args(["--remote-debugging-pipe", "--password-store=basic"])
        .arg("--disable-features=LocalNetworkAccessChecks,LocalNetworkAccessChecksWebSockets")
        .arg("--no-startup-window")
        .arg(format!("--user-data-dir={}", profile.display()))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (from, to) = (child.stdout.take().unwrap(), child.stdin.take().unwrap());
    (Arc::new(super::cdp::Cdp::over(from, to)), child)
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs MECHA_TEST_CHROME"]
async fn a_reading_in_a_bare_chrome() {
    use super::view::Place;
    let site = Writer::start().await;
    let profile = tempfile::tempdir().unwrap();
    let children: Mutex<Vec<tokio::process::Child>> = Mutex::default();
    let open = |reads: bool| {
        let (profile, place, children) = (profile.path(), site.home(), &children);
        async move {
            let gone = children.lock().unwrap().pop();
            if let Some(mut before) = gone {
                before.wait().await.unwrap();
            }
            let (cdp, child) = bare(profile);
            children.lock().unwrap().push(child);
            let place = Place::served(&place, "me@example.org").opened(reads);
            View::over(cdp, place).await.unwrap()
        }
    };
    // With no proxy to shut, a closing browser may still write.
    a_reading_sends_only_reads(&site, open).await;
}

/// A site is gone through as a model does it, and stays the site.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs MECHA_TEST_CHROME"]
async fn a_site_is_gone_through_in_a_bare_chrome() {
    use super::drive::Step;
    use super::view::Place;
    let site = Writer::start().await;
    let profile = tempfile::tempdir().unwrap();
    let (cdp, _child) = bare(profile.path());
    let base = format!("http://bank.localhost:{}", site.at.port());
    let place = |reads| Place::served(&format!("{base}/shop"), "me").opened(reads);
    let view = View::over(cdp, place(true)).await.unwrap();
    // The reference on the line that starts so.
    let on = |page: &str, line: &str| -> String {
        let found = page.lines().find(|l| l.trim_start().starts_with(line));
        let found = found.unwrap_or_else(|| panic!("no {line} in {page}"));
        let at = found.rfind('[').unwrap();
        found[at + 1..].trim_end_matches(']').to_string()
    };
    let click = |reference: String| Step::Click { reference };
    let mut home = String::new();
    for _ in 0..50 {
        home = view.step(&Step::Read).await.unwrap();
        if home.contains("Orders") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let orders = view
        .step(&click(on(&home, "link \"Orders\"")))
        .await
        .unwrap();
    assert!(orders.contains("Two orders"), "{orders}");
    let home = view.step(&Step::Back).await.unwrap();
    let typed = Step::Type {
        reference: on(&home, "textbox \"Search\""),
        text: "lamp".into(),
        submit: true,
    };
    let found = view.step(&typed).await.unwrap();
    assert!(found.contains("Found lamp"), "{found}");

    // What it would send is refused and named; the page stays.
    let home = view.step(&Step::Back).await.unwrap();
    view.step(&click(on(&home, "button \"Save\"")))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(view.reads.as_ref().unwrap().rows().0[0].path, "/w/save");

    // Off the site by a link, and by an address: the page there was stays.
    let home = view.step(&Step::Read).await.unwrap();
    let off = view
        .step(&click(on(&home, "link \"Elsewhere\"")))
        .await
        .unwrap();
    assert!(off.contains("Orders"), "{off}");
    assert!(off.starts_with("(not done: it leads to"), "{off}");
    for address in [
        format!("http://other.localhost:{}/orders", site.at.port()),
        "about:blank".into(),
        "file:///etc/passwd".into(),
        "javascript:alert(1)".into(),
    ] {
        let page = view.step(&Step::Open { address }).await.unwrap();
        assert!(
            page.starts_with("(not done: ") && page.contains("Orders"),
            "{page}"
        );
    }
    let address = format!("{base}/orders");
    let orders = view.step(&Step::Open { address }).await.unwrap();
    assert!(orders.contains("Two orders"), "{orders}");

    // A pop-up is the page, and back leaves it.
    let home = view.step(&Step::Back).await.unwrap();
    let mut top = view
        .step(&click(on(&home, "button \"Window\"")))
        .await
        .unwrap();
    for _ in 0..20 {
        if top.contains("Two orders") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        top = view.step(&Step::Read).await.unwrap();
    }
    assert!(top.contains("Two orders"), "{top}");
    let home = view.step(&Step::Back).await.unwrap();
    assert!(home.contains("Elsewhere"), "{home}");
    assert_eq!(site.came(&[]).await, BTreeSet::new(), "nothing was written");

    // One opened for the owner is not driven.
    view.end().await.unwrap();
    drop(view);
    let owners = tempfile::tempdir().unwrap();
    let (cdp, _child) = bare(owners.path());
    let view = View::over(cdp, place(false)).await.unwrap();
    assert!(view.step(&Step::Read).await.is_err());
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs MECHA_TEST_CHROME"]
async fn a_write_and_its_307_in_a_bare_chrome() {
    use super::{request::Write, view::Place, Step};
    use base64::Engine;
    use serde_json::json;
    let site = Writer::start().await;
    let profile = tempfile::tempdir().unwrap();
    let (cdp, _child) = bare(profile.path());
    let mut events = cdp.events();
    let home = site.home().replace("/home", "/writes");
    let mut place = Place::served(&home, "me").opened(true);
    let allowed=Write::read(&json!({"method":"POST","url":home.replace("/writes","/list"),
        "headers":{"Content-Type":"application/json"},"hasPostData":true,
        "postDataEntries":[{"bytes":base64::engine::general_purpose::STANDARD.encode(br#"{"name":"read","n":1}"#)}]})).unwrap().kind().unwrap();
    place.check = Some(Arc::new(move |_| Ok(vec![allowed.clone()])));
    let view = View::over(cdp.clone(), place).await.unwrap();
    let reads = view.reads.as_ref().unwrap();
    let arrivals = || site.posts.lock().unwrap().clone();
    let click = |name: &'static str| {
        let view = &view;
        async move {
            let page = view.step(&Step::Read).await.unwrap();
            let line = page
                .lines()
                .find(|l| l.contains(name) && l.contains("button"))
                .unwrap();
            let reference = line
                .rsplit_once('[')
                .unwrap()
                .1
                .trim_end_matches(']')
                .to_string();
            view.step(&Step::Click { reference }).await.unwrap();
        }
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(arrivals(), ["/list"]);
    let (_, failed, _) = reads.rows();
    assert!(failed.iter().any(|r| r.path == "/background"));
    let miss = failed.iter().find(|r| r.path == "/list").unwrap();
    assert_eq!(
        reads.candidate(&miss.id).unwrap().write.body,
        r#"{"name":"miss","n":2}"#
    );
    click("Once").await;
    assert_eq!(arrivals(), ["/list"]);
    let first = reads.take("w1").unwrap();
    assert_eq!(first.write.body, "one");
    first.settle(&cdp, true).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(arrivals(), ["/list", "/once"]);
    assert!(view.step(&Step::Read).await.unwrap().contains("Done"));
    click("Move").await;
    reads.take("w2").unwrap().settle(&cdp, true).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut moved = None;
        loop {
            let event = events.recv().await.unwrap();
            if event.method != "Fetch.requestPaused" {
                continue;
            }
            let p = &event.params;
            let url = p["request"]["url"].as_str().unwrap();
            if url.ends_with("/move") {
                moved = Some(p["requestId"].clone());
            }
            if url.ends_with("/again") {
                assert_eq!(p["request"]["method"], "POST");
                assert!(p["redirectedRequestId"].is_string());
                assert_eq!(p["redirectedRequestId"], moved.unwrap());
                break;
            }
        }
    })
    .await
    .unwrap();
    click("End").await;
    assert_eq!(reads.rows().0[0].path, "/end");
    view.end().await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(arrivals(), ["/list", "/once", "/move"]);
}

/// A site that emails a code or a link, and what was asked of it.
async fn mails() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let at = listener.local_addr().unwrap();
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = asked.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut head = vec![0; 8192];
                let n = stream.read(&mut head).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&head[..n]).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("/").to_string();
                log.lock().unwrap().push(path.clone());
                let (status, more, body) = match path.as_str() {
                    "/by-code" | "/by-link" if head.contains("signed=yes") => {
                        ("200 OK", "", "<p>Signed in as me@example.org</p>".to_string())
                    }
                    "/by-link" if head.contains("signed=other") => (
                        "200 OK",
                        "",
                        "<p>Signed in as some@example.org, once x.me@example.org.uk</p>".to_string(),
                    ),
                    "/by-code" | "/by-link" => (
                        "200 OK",
                        "",
                        format!(
                            r#"<input id=i type=email><button onclick="if (i.value === 'me@example.org') fetch('/send').then(() => location = '{}')">Next</button>"#,
                            if path == "/by-code" { "/code" } else { "/sent" }
                        ),
                    ),
                    "/code" => (
                        "200 OK",
                        "",
                        r#"<p>We emailed you a code</p><input id=i autocomplete=one-time-code><button onclick="if (i.value === '918372') { document.cookie = 'signed=yes'; location = '/by-code'; }">Go</button>"#.into(),
                    ),
                    "/sent" => ("200 OK", "", "<p>Check your email for a link.</p>".into()),
                    "/in?ticket=good" => (
                        "302 Found",
                        "Location: /by-link\r\nSet-Cookie: signed=yes; Path=/\r\n",
                        String::new(),
                    ),
                    "/in?ticket=theirs" => (
                        "302 Found",
                        "Location: /by-link\r\nSet-Cookie: signed=other; Path=/\r\n",
                        String::new(),
                    ),
                    _ => ("200 OK", "", "<p>That link is not good.</p>".into()),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html\r\n{more}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    (at, asked)
}

/// Mail is waited for only after a press of ours, and the value then signs in
/// in the same view, or ends with the owner. `open` is given the site's
/// address and the page to start at.
pub(super) async fn an_emailed_sign_in<F, V>(open: F)
where
    F: Fn(SocketAddr, String) -> V,
    V: std::future::Future<Output = View>,
{
    use super::signin::Form;
    use crate::signing::{Attempt, Login, Next};
    for (link, value) in [
        (false, "918372"),
        (true, "/in?ticket=good"),
        (true, "/in?ticket=spent"),
        // Someone else's own link, mailed to the owner. Their address has the
        // owner's within it.
        (true, "/in?ticket=theirs"),
    ] {
        let (at, asked) = mails().await;
        let base = format!("http://bank.localhost:{}", at.port());
        let start = if link { "/by-link" } else { "/by-code" };
        let mut attempt = Attempt::of(open(at, format!("{base}{start}")).await);
        attempt.link = link;
        let login = |code: Option<&str>| Login {
            entries: vec![],
            origins: vec![base.clone()],
            name: "me@example.org".into(),
            password: None,
            code: code.map(|c| c.to_string().into()),
        };
        let Next::Choose(first) = attempt.begin().await else {
            panic!("no sign-in was read at {start}")
        };
        let name = Form {
            name: Some(0),
            press: Some(0),
            ..Form::default()
        };
        assert!(!asked.lock().unwrap().iter().any(|p| p == "/send"));
        let next = attempt.choose(&first, &name, &login(None)).await;
        assert_eq!(
            asked
                .lock()
                .unwrap()
                .iter()
                .filter(|p| *p == "/send")
                .count(),
            1
        );
        let end = if link {
            assert!(
                matches!(next, Next::Emailed(..)),
                "the mail page was not seen"
            );
            attempt.open_mail(&format!("{base}{value}")).await
        } else {
            let Next::Choose(page) = next else {
                panic!("the code's page was not read")
            };
            let code = Form {
                code: Some(0),
                press: Some(0),
                ..Form::default()
            };
            attempt.emailed = true;
            attempt.choose(&page, &code, &login(Some(value))).await
        };
        match end {
            Next::SignedIn => assert!(["918372", "/in?ticket=good"].contains(&value), "{value}"),
            Next::Owner(why) => {
                let bad = ["/in?ticket=spent", "/in?ticket=theirs"];
                assert!(bad.contains(&value), "{value}: {why}");
            }
            _ => panic!("{value} asked for something more"),
        }
        let opened = asked.lock().unwrap().iter().filter(|p| *p == value).count();
        assert_eq!(opened, usize::from(link), "{value}");
        attempt.end().await.unwrap();
    }
}

/// An ordinary form's request is the page's own navigation. Held, it is said
/// at once; dropped, the page is there again; let go, it leads on.
pub(super) async fn a_plain_form_is_held_at_once(view: &View, site: &Writer) {
    use super::drive::Step;
    let reads = view.reads.as_ref().unwrap();
    let on = |page: &str, name: &str| {
        let line = page.lines().find(|l| l.contains(name));
        let line = line.unwrap_or_else(|| panic!("no {name} in {page}"));
        let (_, reference) = line.rsplit_once('[').unwrap();
        reference.trim_end_matches(']').to_string()
    };
    for enter in [false, true] {
        let page = view.step(&Step::Read).await.unwrap();
        assert!(reads.rows().0.is_empty());
        let step = match enter {
            false => Step::Click {
                reference: on(&page, "button \"Plain\""),
            },
            true => Step::Type {
                reference: on(&page, "textbox \"Word\""),
                text: "lamp".into(),
                submit: true,
            },
        };
        let began = std::time::Instant::now();
        let said = view.step(&step).await.unwrap();
        let took = began.elapsed();
        assert!(took < Duration::from_secs(5), "{took:?}: {said}");
        assert!(said.starts_with("(done."), "{said}");
        assert_eq!(reads.rows().0[0].path, "/plain");
        assert!(!site.posts.lock().unwrap().iter().any(|p| p == "/plain"));
    }
    let held = reads.rows().0[0].id.clone();
    let held = reads.take(&held).unwrap();
    assert_eq!(held.write.body, "q=lamp");
    held.settle(&view.cdp, true).await.unwrap();
    let mut page = String::new();
    for _ in 0..50 {
        page = view.step(&Step::Read).await.unwrap();
        if page.contains("Sent plainly") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(page.contains("Sent plainly"), "{page}");
    let posts = site.posts.lock().unwrap().clone();
    assert_eq!(posts.iter().filter(|p| *p == "/plain").count(), 1);
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs MECHA_TEST_CHROME"]
async fn an_emailed_sign_in_in_a_bare_chrome() {
    use super::view::Place;
    let kept: Mutex<Vec<(tempfile::TempDir, tokio::process::Child)>> = Mutex::default();
    an_emailed_sign_in(|_, start| {
        let kept = &kept;
        async move {
            let profile = tempfile::tempdir().unwrap();
            let (cdp, child) = bare(profile.path());
            kept.lock().unwrap().push((profile, child));
            View::over(cdp, Place::served(&start, "me@example.org"))
                .await
                .unwrap()
        }
    })
    .await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs MECHA_TEST_CHROME"]
async fn a_plain_form_in_a_bare_chrome() {
    use super::view::Place;
    let site = Writer::start().await;
    let profile = tempfile::tempdir().unwrap();
    let (cdp, _child) = bare(profile.path());
    let home = site.home().replace("/home", "/writes");
    let place = Place::served(&home, "me").opened(true);
    let view = View::over(cdp, place).await.unwrap();
    a_plain_form_is_held_at_once(&view, &site).await;
}

/// Links and forms that lead to a tab of their own, whether or not it may
/// reach the page that opened it. Its first page is shown, held or dropped
/// as in the same tab.
pub(super) async fn new_tabs_are_held_to_the_rules(view: &View, site: &Writer) {
    use super::drive::Step;
    let reads = view.reads.as_ref().unwrap();
    let press = |name: &'static str| async move {
        let page = view.step(&Step::Read).await.unwrap();
        let on = page.split(&format!("button \"{name}\" [")).nth(1);
        let on = on.unwrap_or_else(|| panic!("no {name} in {page}"));
        let reference = on.split(']').next().unwrap().to_string();
        let began = std::time::Instant::now();
        let said = view.step(&Step::Click { reference }).await.unwrap();
        let took = began.elapsed();
        assert!(took < Duration::from_secs(5), "{name}, {took:?}: {said}");
        said
    };
    let plain = || {
        let posts = site.posts.lock().unwrap();
        posts.iter().filter(|p| *p == "/plain").count()
    };
    for name in ["Linked", "Kept", "Window"] {
        let said = press(name).await;
        assert!(said.contains("Two orders"), "{name}: {said}");
        let back = view.step(&Step::Back).await.unwrap();
        assert!(back.contains("Newtab"), "{name}: {back}");
    }
    let said = press("Offsite").await;
    assert!(said.contains("Newtab"), "{said}");
    assert!(said.starts_with("(not done: it leads to"), "{said}");
    for (n, name) in ["Newtab", "Opener", "Framed"].into_iter().enumerate() {
        let said = press(name).await;
        assert!(said.starts_with("(done."), "{name}: {said}");
        assert_eq!(reads.rows().0[0].path, "/plain");
        // Dropped by the next act, which shows the page it was pressed on.
        let after = view.step(&Step::Read).await.unwrap();
        assert!(after.contains("Newtab"), "{name}: {after}");
        press(name).await;
        assert_eq!(plain(), n, "{name}");
        // Longer than any one call to Chrome is waited for: the owner may.
        if name == "Newtab" {
            tokio::time::sleep(Duration::from_secs(33)).await;
        }
        let held = reads.rows().0[0].id.clone();
        let held = reads.take(&held).unwrap();
        held.settle(&view.cdp, true).await.unwrap();
        let mut page = String::new();
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            page = view.step(&Step::Read).await.unwrap_or_default();
            // What a frame holds is no part of a reading.
            if page.contains("Sent plainly") || (name == "Framed" && plain() > n) {
                break;
            }
        }
        let shown = page.contains("Sent plainly");
        assert_eq!(shown, name != "Framed", "{name}: {page}");
        assert_eq!(plain(), n + 1, "{name}");
        if name != "Framed" {
            view.step(&Step::Back).await.unwrap();
        }
    }
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs MECHA_TEST_CHROME"]
async fn new_tabs_in_a_bare_chrome() {
    use super::view::Place;
    let site = Writer::start().await;
    let profile = tempfile::tempdir().unwrap();
    let (cdp, _child) = bare(profile.path());
    let home = site.home().replace("/home", "/writes");
    let place = Place::served(&home, "me").opened(true);
    let view = View::over(cdp, place).await.unwrap();
    new_tabs_are_held_to_the_rules(&view, &site).await;
}

/// The account is shown when it is seen whole, however the page is put
/// together, and not when it is part of a longer one.
pub(super) async fn an_account_is_seen_whole(view: &View) {
    let session = view.top().unwrap();
    let me = "<span>me@example.org</span>";
    for (shown, body) in [
        (true, "<p>Signed in as Me@example.org.</p>".to_string()),
        (true, "<div>Jane</div><div>me@example.org</div>".into()),
        (
            true,
            format!("{me}<a href=/x style='margin-left:9px'>Log out</a>"),
        ),
        (true, format!("<span style='margin-right:9px'>J</span>{me}")),
        (true, format!("<span style='padding:0 6px'>J</span>{me}")),
        (
            true,
            format!("<div>Jane</div><div>{me}<a style='margin-left:9px'>Log out</a></div>"),
        ),
        (
            true,
            format!("Jane<br>{me}<a style='margin-left:9px'>Log out</a>"),
        ),
        (true, "<p>Signed in as 'me@example.org'</p>".into()),
        (true, "<p>Jane &lt;me@example.org&gt;</p>".into()),
        (true, "<p>me@&shy;example.&#8203;org</p>".into()),
        (false, "<p>x.&#8203;me@example.org</p>".into()),
        (false, "<p>so&shy;me@example.org</p>".into()),
        (false, format!("<p>x.&#8203;{me}</p>")),
        (false, format!("<p>x.<i>&#8203;</i>{me}</p>")),
        (false, "<p>me@example.org&#8203;.uk</p>".into()),
        (false, "<p>o'me@example.org</p>".into()),
        (false, format!("<p>o'{me}</p>")),
        (false, "<p>a&amp;me@example.org</p>".into()),
        (false, "<p>***me@example.org</p>".into()),
        (false, format!("<p>x.<br style='display:none'>{me}</p>")),
        (false, "<p>some@example.org</p>".into()),
        (false, "<p>me@example.org.uk</p>".into()),
        (false, format!("<p>x.<wbr>{me}</p>")),
        (false, format!("<p><b>so</b>{me}</p>")),
        (false, format!("<p>{me}<b>.uk</b></p>")),
        (false, format!("<p style='width:1px'>x.<wbr>{me}</p>")),
        (false, "<p>me@example.org.<wbr>uk</p>".into()),
        (
            false,
            format!("<p>Hello</p><p style='display:none'>{me}</p>"),
        ),
        (false, format!("<p>Hello</p><script>'{me}'</script>")),
        (false, format!("<p>{me}</p><input type=password>")),
        (false, String::new()),
    ] {
        let set = format!("document.body.innerHTML = {}", serde_json::json!(body));
        view.ask(
            &session,
            "Runtime.evaluate",
            serde_json::json!({ "expression": set }),
        )
        .await
        .unwrap();
        assert_eq!(view.signed_in().await.unwrap(), shown, "{body}");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs MECHA_TEST_CHROME"]
async fn an_account_is_seen_whole_in_a_bare_chrome() {
    use super::view::Place;
    let site = Writer::start().await;
    let profile = tempfile::tempdir().unwrap();
    let (cdp, _child) = bare(profile.path());
    let home = site.home().replace("/home", "/orders");
    let view = View::over(cdp, Place::served(&home, "me@example.org"))
        .await
        .unwrap();
    view.check().await.unwrap();
    an_account_is_seen_whole(&view).await;
}
