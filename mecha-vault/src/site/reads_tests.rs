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
}

impl Writer {
    pub(super) async fn start() -> Writer {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let at = listener.local_addr().unwrap();
        let came: Arc<Mutex<BTreeSet<String>>> = Arc::default();
        let log = came.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let log = log.clone();
                tokio::spawn(async move {
                    let mut head = vec![0; 8192];
                    let n = stream.read(&mut head).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&head[..n]).into_owned();
                    let mut line = head.split(' ');
                    let method = line.next().unwrap_or_default();
                    let path = line.next().unwrap_or("/");
                    let (path, name) = path.split_once('?').unwrap_or((path, ""));
                    if method == "POST" || path == "/ws" || path == "/said" {
                        log.lock().unwrap().insert(name.to_string());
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
        Writer { at, came }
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
    let refused = view.refused().unwrap();
    assert!(refused.iter().any(|r| r.path == "/w/save"), "{refused:?}");

    // Off the site by a link, and by an address: the page there was stays.
    let home = view.step(&Step::Read).await.unwrap();
    let off = view
        .step(&click(on(&home, "link \"Elsewhere\"")))
        .await
        .unwrap();
    assert!(off.contains("Orders"), "{off}");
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
