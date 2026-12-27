//! `reads.rs` in a real Chrome: a site that sends every kind of write there
//! is, opened first as the owner sees it, where each has to arrive, and then
//! to be read, on the same profile, where none may.
//!
//! In the wall, with the other tests of it (`wall_tests.rs`). And in a
//! Chrome of this machine's with no wall, which any developer can run:
//!
//! `MECHA_TEST_CHROME=/path/to/chrome cargo test -p mecha-vault --lib
//! a_reading_in_a_bare_chrome -- --ignored`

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
                    let _ = stream
                        .write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
pub(super) async fn a_reading_sends_only_reads<F>(site: &Writer, open: impl Fn(bool) -> F)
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
    view.end().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs MECHA_TEST_CHROME"]
async fn a_reading_in_a_bare_chrome() {
    use super::cdp::Cdp;
    use super::view::Place;
    let chrome = std::env::var("MECHA_TEST_CHROME").expect("the path of a Chrome");
    let site = Writer::start().await;
    let profile = tempfile::tempdir().unwrap();
    let children: Mutex<Vec<tokio::process::Child>> = Mutex::default();
    let open = |reads: bool| {
        let (chrome, profile, place) = (chrome.clone(), profile.path(), site.home());
        let children = &children;
        async move {
            let gone = children.lock().unwrap().pop();
            if let Some(mut before) = gone {
                before.wait().await.unwrap();
            }
            // The debugging pipe is descriptors 3 and 4. Its own sandbox is
            // off, since these pages are this test's; and Chrome's check of
            // local addresses is off, since a replaced page counts as from
            // the internet and its frame would not load.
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
            let cdp = Arc::new(Cdp::over(
                child.stdout.take().unwrap(),
                child.stdin.take().unwrap(),
            ));
            children.lock().unwrap().push(child);
            View::over(cdp, Place::served(&place, "me@example.org").to_read(reads))
                .await
                .unwrap()
        }
    };
    a_reading_sends_only_reads(&site, open).await;
}
