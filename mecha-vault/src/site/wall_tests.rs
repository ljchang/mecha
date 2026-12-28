//! Step 1's gate (docs/SITE-SESSIONS-DESIGN.md §4) against the real wall and
//! a real browser. Neither runs on a pull request.
//!
//! On a Mac, the vault's own VM: `--features macos-vm-tests`, with the
//! directory `scripts/vault/build-disks-macos.sh` was given in
//! `$MECHA_VAULT_DISKS`. On Linux, the installed service: `--features
//! linux-site-tests`, as the user `mecha-vault`, whose socket it is. What is
//! missing fails. `$MECHA_SITE_SOCKET` names another socket, for a service
//! with no unit around it: that is no wall, and shows only that the browser
//! runs.
//!
//! They are unit tests because they serve pages on this machine's loopback,
//! which takes the proxy's waiver, and that exists only under `cfg(test)`.

use serde_json::json;
use std::net::SocketAddr;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[cfg(target_os = "macos")]
use super::mac::Disks;
use super::proxy::Policy;
#[cfg(target_os = "macos")]
use super::Process;
use super::{Browser, SiteId};
use crate::HostPattern;

const PAGE: &str = r#"<html><body><p id=o></p><script>
o.textContent = "before: " + localStorage.getItem("k");
localStorage.setItem("k", "signed in");
document.cookie = "session=kept; max-age=99999";
</script></body></html>"#;

/// Where this system's walls come from, with no site in them yet.
#[cfg(target_os = "macos")]
struct Walls(Disks, #[allow(dead_code)] tempfile::TempDir);

#[cfg(target_os = "macos")]
impl Walls {
    fn new() -> Walls {
        let dir = tempfile::tempdir().unwrap();
        Walls(disks(dir.path()), dir)
    }

    async fn wall(&self, id: &str) -> anyhow::Result<super::Wall> {
        self.0.wall(&SiteId::parse(id).unwrap())
    }

    async fn window(&self, id: &str) -> anyhow::Result<super::Wall> {
        self.wall(id).await
    }
}

#[cfg(target_os = "linux")]
struct Walls;

#[cfg(target_os = "linux")]
impl Walls {
    fn new() -> Walls {
        Walls
    }

    async fn wall(&self, id: &str) -> anyhow::Result<super::Wall> {
        let at = std::env::var("MECHA_SITE_SOCKET");
        self.at(at.as_deref().unwrap_or(super::linux::SOCKET), id)
            .await
    }

    async fn window(&self, id: &str) -> anyhow::Result<super::Wall> {
        self.at(super::linux::WINDOW_SOCKET, id).await
    }

    async fn at(&self, socket: &str, id: &str) -> anyhow::Result<super::Wall> {
        // The service keeps its profiles, so each run brings its own names. A
        // process's number comes round again when the machine restarts, and a
        // new site was then found signed in.
        static RUN: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            let now = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap();
            format!("{}-{}", now.as_secs(), std::process::id())
        });
        let id = SiteId::parse(&format!("test-{id}-{}", *RUN)).unwrap();
        let stream = tokio::net::UnixStream::connect(socket).await?;
        Ok(super::linux::wall(stream, &id))
    }
}

impl Walls {
    async fn open(&self, id: &str, at: SocketAddr) -> anyhow::Result<Browser> {
        Browser::start_with(self.wall(id).await?, policy(at)).await
    }
}

#[cfg(target_os = "macos")]
fn disks(sites: &std::path::Path) -> Disks {
    let built =
        PathBuf::from(std::env::var_os("MECHA_VAULT_DISKS").expect(
            "MECHA_VAULT_DISKS: the directory scripts/vault/build-disks-macos.sh was given",
        ));
    let at = |name: &str| built.join(name);
    Disks {
        helper: at("mecha-vault-vm"),
        kernel: at("kernel"),
        system: at("system.erofs"),
        browser: at("browser.erofs"),
        blank: at("blank.ext4"),
        sites: sites.to_path_buf(),
    }
}

/// A site on this machine's loopback, and the `Host` and cookie of each request
/// that reached it.
async fn site() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let at = listener.local_addr().unwrap();
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    tokio::spawn({
        let asked = asked.clone();
        async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let asked = asked.clone();
                tokio::spawn(async move {
                    let mut head = vec![0; 8192];
                    let n = stream.read(&mut head).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&head[..n]).into_owned();
                    // Asked for by the browser and not by the test, at a
                    // moment of its own. One for a refused host would still
                    // be a refusal, which each host's own check sees.
                    if !head.starts_with("GET /favicon.ico") {
                        asked.lock().unwrap().push(head);
                    }
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{PAGE}",
                        PAGE.len()
                    );
                    let _ = stream.write_all(reply.as_bytes()).await;
                });
            }
        }
    });
    (at, asked)
}

/// A site's own list, `bank.example` and one name that resolves inside,
/// where every name resolves to the fixture and all but that one may be on
/// loopback. So what keeps a name out is the list and not the resolver.
fn policy(at: SocketAddr) -> Policy {
    let hosts = ["bank.example", "inside.example"].map(|h| HostPattern::parse(h).unwrap());
    Policy::only(move |host| hosts.iter().any(|h| h.matches(host))).serving(
        move |_, _| std::future::ready(vec![at]),
        |host| host != "inside.example",
    )
}

#[cfg(target_os = "macos")]
async fn open(disks: &Disks, id: &str, at: SocketAddr) -> Browser {
    let wall = disks.wall(&SiteId::parse(id).unwrap()).unwrap();
    Browser::start_with(wall, policy(at)).await.unwrap()
}

async fn text_of(browser: &Browser, url: &str) -> String {
    browser.text_of(url).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn it_reaches_its_own_hosts_and_nothing_else() {
    let (at, asked) = site().await;
    let browser = Walls::new().open("bank", at).await.unwrap();
    let port = at.port();
    // The control: the listed name loads, from the same server.
    let page = text_of(&browser, &format!("http://bank.example:{port}/")).await;
    assert_eq!(page, "before: null");
    let reached = asked.lock().unwrap().len();
    browser.refusals();
    for (host, why) in [
        ("other.example", "not on the allowed list"),
        ("sub.bank.example", "not on the allowed list"),
        ("bank.example.evil.example", "not on the allowed list"),
        ("127.0.0.1", "not on the allowed list"),
        ("[::1]", "not on the allowed list"),
        ("192.168.64.1", "not on the allowed list"),
        ("100.100.100.100", "not on the allowed list"),
        ("inside.example", "this machine or its own networks"),
    ] {
        let text = text_of(&browser, &format!("http://{host}:{port}/")).await;
        assert!(text.contains("mecha refused"), "{host}: {text}");
        let refused = browser.refusals();
        assert!(
            refused.iter().any(|(_, said)| said.contains(why)),
            "{host}: {refused:?}"
        );
    }
    let asked = asked.lock().unwrap();
    assert_eq!(
        asked.len(),
        reached,
        "a refused host was reached: {asked:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_is_kept_for_its_site_and_no_other() {
    let walls = Walls::new();
    let (at, asked) = site().await;
    let url = format!("http://bank.example:{}/", at.port());
    let browser = walls.open("one", at).await.unwrap();
    assert_eq!(text_of(&browser, &url).await, "before: null");
    // One session at a time on a site's disk.
    assert!(walls.open("one", at).await.is_err());
    browser.end().await.unwrap();

    let (again, other) = tokio::join!(walls.open("one", at), walls.open("two", at));
    let (again, other) = (again.unwrap(), other.unwrap());
    asked.lock().unwrap().clear();
    assert_eq!(text_of(&again, &url).await, "before: signed in");
    let cookie = |asked: &[String]| asked.iter().any(|a| a.contains("session=kept"));
    assert!(cookie(&asked.lock().unwrap()), "{asked:?}");
    asked.lock().unwrap().clear();
    assert_eq!(text_of(&other, &url).await, "before: null");
    assert!(
        !asked.lock().unwrap()[0].contains("session=kept"),
        "{asked:?}"
    );
}

/// Many sites sign in with a cookie that is to end with the browser. The
/// vault's ends after every visit, so it is kept, on the site's own disk
/// alone. The tabs that were open are not: one would load before the rules
/// on what a tab may open are in place, and lie on top of the one shown.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_that_would_end_with_the_browser_is_kept_and_its_tabs_are_not() {
    use super::view::{Place, View};
    // Names no other test has: on Linux the tests share their sites' disks.
    let walls = Walls::new();
    let (at, asked) = site().await;
    let url = format!("http://bank.example:{}/", at.port());
    let visit = |id: &'static str| {
        let (walls, url) = (&walls, &url);
        let place = Place::served(url, "me@example.org");
        async move {
            let browser = walls.open(id, at).await.unwrap();
            let cdp = browser.cdp.clone();
            let view = View::of(browser, place).await.unwrap();
            let targets = || async {
                let all = cdp.call(None, "Target.getTargets", json!({})).await;
                all.unwrap()["targetInfos"].as_array().unwrap().clone()
            };
            let mut tries = 0;
            while !targets().await.iter().any(|t| t["url"] == json!(url)) {
                tries += 1;
                assert!(tries < 100, "{id}: the site was never on show");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            // Long enough for a tab that should not be there to come.
            tokio::time::sleep(Duration::from_secs(1)).await;
            let all = targets().await;
            let pages = all.into_iter().filter(|t| t["type"] == "page");
            (view, cdp, pages.collect::<Vec<_>>())
        }
    };
    let on_site = |pages: &[serde_json::Value]| {
        let on = pages.iter().filter(|t| t["url"] == json!(url));
        on.map(|t| t["targetId"].clone()).collect::<Vec<_>>()
    };
    let (view, cdp, first) = visit("kept-one").await;
    let to = json!({"targetId": on_site(&first)[0], "flatten": true});
    let on = cdp.call(None, "Target.attachToTarget", to).await.unwrap();
    let sets = json!({"expression": "document.cookie = 'brief=yes'"});
    let set = cdp.call(on["sessionId"].as_str(), "Runtime.evaluate", sets);
    set.await.unwrap();
    view.end().await.unwrap();

    for which in ["second", "third"] {
        for (id, kept) in [("kept-one", true), ("kept-two", false)] {
            asked.lock().unwrap().clear();
            let (view, _, pages) = visit(id).await;
            assert_eq!(pages.len(), first.len(), "{which}, {id}: {pages:?}");
            let asked = std::mem::take(&mut *asked.lock().unwrap());
            assert_eq!(asked.len(), 1, "{which}, {id}: {asked:?}");
            assert_eq!(asked[0].contains("brief=yes"), kept, "{which}, {id}");
            view.end().await.unwrap();
        }
    }
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn a_forgotten_site_starts_signed_out() {
    let walls = Walls::new();
    let (at, asked) = site().await;
    let url = format!("http://bank.example:{}/", at.port());
    for (forget, before) in [(false, "null"), (true, "signed in"), (false, "null")] {
        asked.lock().unwrap().clear();
        let browser = walls.open("one", at).await.unwrap();
        assert_eq!(text_of(&browser, &url).await, format!("before: {before}"));
        let sent = asked.lock().unwrap()[0].contains("session=kept");
        assert_eq!(sent, before == "signed in");
        browser.end().await.unwrap();
        if forget {
            super::mac::forget(&walls.0.sites, &SiteId::parse("one").unwrap()).unwrap();
        }
    }
}

#[cfg(target_os = "macos")]
fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only asks.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

#[cfg(target_os = "macos")]
async fn gone(pid: u32) -> bool {
    for _ in 0..60 {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_session_or_a_killed_vault_leaves_no_vm() {
    let dir = tempfile::tempdir().unwrap();
    let disks = disks(dir.path());
    let (at, _) = site().await;
    let wall = disks.wall(&SiteId::parse("one").unwrap()).unwrap();
    let Process::Child { child, .. } = &wall.process else {
        panic!("a VM is a child");
    };
    let pid = child.id().unwrap();
    let browser = Browser::start_with(wall, policy(at)).await.unwrap();
    assert!(alive(pid));
    drop(browser);
    // The profile is let go only after the VM has been waited for: whoever
    // gets the lock next finds the last VM gone.
    let id = SiteId::parse("one").unwrap();
    let mut tries = 0;
    let next = loop {
        match disks.wall(&id) {
            Ok(next) => break next,
            Err(_) if tries < 60 => tries += 1,
            Err(e) => panic!("the lock was never let go: {e:#}"),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(!alive(pid), "the lock was let go while its VM was running");
    // And what that one left is a disk the next can use.
    let next = Browser::start_with(next, policy(at)).await.unwrap();
    next.end().await.unwrap();

    // A parent that dies by SIGKILL, as the vault might: here a shell, which
    // says its child's id and waits.
    let wall = disks.wall(&SiteId::parse("two").unwrap()).unwrap();
    // It was wanted for its disk. Waited for, so that one VM has it at a time.
    let Process::Child { mut child, only } = wall.process else {
        panic!("a VM is a child");
    };
    child.kill().await.unwrap();
    drop(only);
    let mut parent = tokio::process::Command::new("/bin/sh")
        .args([
            "-c",
            "\"$@\" </dev/null >/dev/null 2>&1 & echo $!; wait",
            "sh",
        ])
        .args([&disks.helper, &disks.kernel, &disks.system, &disks.browser])
        .arg(dir.path().join("two.disk"))
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = String::new();
    let mut out = tokio::io::BufReader::new(parent.stdout.take().unwrap());
    tokio::io::AsyncBufReadExt::read_line(&mut out, &mut said)
        .await
        .unwrap();
    let pid: u32 = said.trim().parse().unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(alive(pid), "the control: it runs while its parent does");
    parent.kill().await.unwrap();
    assert!(gone(pid).await, "a killed vault's VM is still running");
}

/// A real update, from Google itself, onto an older browser: the whole of
/// it but the version placed at install, which is made out to be old.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn the_browser_updates_itself_from_google_and_then_runs_a_site() {
    use super::updates::{Browsers, Source, Updated, Version};
    let (dir, sites) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let browsers = Browsers {
        placed: disks(sites.path()),
        placed_version: Version::parse("1.0.0.0").unwrap(),
        dir: dir.path().to_path_buf(),
    };
    let Updated::To(version) = browsers.update(&Source::google()).await.unwrap() else {
        panic!("there was nothing to fetch");
    };
    let (now, disks) = browsers.current().unwrap();
    assert_eq!(now, version);
    assert_ne!(disks.browser, browsers.placed.browser);
    let (at, _) = site().await;
    let browser = open(&disks, "one", at).await;
    let url = format!("http://bank.example:{}/", at.port());
    assert_eq!(text_of(&browser, &url).await, "before: null");
    browser.end().await.unwrap();
    // And the next look finds nothing to do.
    let again = browsers.update(&Source::google()).await.unwrap();
    assert_eq!(again, Updated::Already(version));
}

/// A download that is not a browser is dropped, and the one before stays.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn a_build_that_is_not_a_browser_leaves_the_one_before() {
    use super::updates::{Browsers, Source, Version};
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut head = [0; 4096];
            let _ = stream.read(&mut head).await;
            let body = r#"{"channels":{"Stable":{"version":"999.0.0.0"}}}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    let (dir, sites) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let placed_version = Version::parse("1.0.0.0").unwrap();
    let browsers = Browsers {
        placed: disks(sites.path()),
        placed_version,
        dir: dir.path().to_path_buf(),
    };
    let from = Source {
        net: crate::attach::Net::fixed(vec![("google.example", "127.0.0.1".parse().unwrap())]),
        listing: format!("http://google.example:{port}/"),
        builds: format!("http://google.example:{port}"),
    };
    let e = browsers.update(&from).await.unwrap_err();
    assert!(format!("{e:#}").contains("could not be unpacked"), "{e:#}");
    assert_eq!(browsers.current().unwrap().0, placed_version);
    assert!(!dir.path().join("work").exists());
}

/// Closing the connection ends the instance: the site can be opened again,
/// which its lock would refuse while anything of the last one lived.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_session_leaves_no_service() {
    let walls = Walls::new();
    let (at, _) = site().await;
    let browser = walls.open("dropped", at).await.unwrap();
    assert!(walls.open("dropped", at).await.is_err(), "the control");
    drop(browser);
    for _ in 0..100 {
        if let Ok(again) = walls.open("dropped", at).await {
            return again.end().await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the last session still has the site");
}

/// What Chrome says of its own sandbox, and what it asks for by itself.
#[tokio::test(flavor = "multi_thread")]
async fn the_browser_keeps_its_sandbox_and_asks_for_nothing() {
    let (at, _) = site().await;
    let browser = Walls::new().open("sandbox", at).await.unwrap();
    let page = text_of(&browser, "chrome://sandbox").await;
    assert!(page.contains("You are adequately sandboxed."), "{page}");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(browser.refusals(), []);
}

/// A site that has to be signed in to, on `bank.example`, and a content
/// host beside it. Gives back what was asked of it, a line each.
async fn signing_in() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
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
                let host = head
                    .lines()
                    .find_map(|l| l.strip_prefix("Host: "))
                    .unwrap_or("")
                    .to_string();
                log.lock().unwrap().push(format!("{host} {path}"));
                let port = at.port();
                let (more, body) = match path.as_str() {
                    "/home" if head.contains("signed=yes") => {
                        ("", "<p>Signed in as Me@example.org</p>".to_string())
                    }
                    "/home" if host.starts_with("steps.") => {
                        ("", r#"<p>Welcome</p><button>Accept</button><a href="/steps">Sign in</a>"#.into())
                    }
                    "/home" => ("Location: /login\r\n", String::new()),
                    // A name, then a password on the same page, then a code.
                    "/steps" => (
                        "",
                        r#"<input id=i name=user><button id=b>Next</button>
<script>b.onclick = () => {
  if (i.type !== 'password') { if (i.value !== 'me@example.org') return; i.value = ''; i.type = 'password'; i.name = 'pass'; b.innerText = 'Sign in'; return; }
  location = i.value === 'canary-typed' ? '/code' : '/steps';
};</script>"#
                            .to_string(),
                    ),
                    "/code" => (
                        "",
                        r#"<input id=i name=otp><button onclick="if (i.value === '287082') { document.cookie = 'signed=yes'; location = '/home'; }">Go</button>"#
                            .to_string(),
                    ),
                    "/file" => (
                        "Content-Disposition: attachment; filename=x.pdf\r\n",
                        "x".into(),
                    ),
                    "/login" => (
                        "",
                        format!(
                            r#"<style>*{{margin:0}} a,input,button{{display:block;width:100%;height:60px}}</style>
<form onsubmit="if (p.value==='canary-typed') {{ document.cookie='signed=yes; max-age=9999'; location='/home' }} return false">
<input id=p type=password></form>
<a href="http://cdn.example:{port}/page">content</a>
<a href="/file">file</a>
<button onclick="window.open('/popup')">pop</button>
<p>We will write to me@example.org</p>"#
                        ),
                    ),
                    // Says what is typed into it, as a page may, and stays.
                    "/echo" => (
                        "",
                        r#"<title>Acme</title><p>me@example.org</p><label>Email <input id=n name=user></label>
<div id=h></div><button onclick="fetch('/sent')">Sign in</button>
<script>const s = h.attachShadow({mode: 'open'}); s.innerHTML = '<input type=password placeholder=Password>';
for (const i of [n, s.firstChild]) i.oninput = (e) => fetch('/typed?' + e.isTrusted + i.value);</script>"#
                            .to_string(),
                    ),
                    "/many" => ("", r#"<iframe src="/login"></iframe>"#.repeat(35)),
                    // A frame of the same site and another origin.
                    "/beside" => (
                        "",
                        format!(
                            r#"<input name=user><iframe src="http://ads.bank.example:{port}/echo"></iframe>"#
                        ),
                    ),
                    "/framed" => (
                        "",
                        r#"<p>me@example.org</p><iframe src="/login"></iframe>"#.to_string(),
                    ),
                    other => ("", format!("<p>this is {other}</p>")),
                };
                let status = if more.starts_with("Location") {
                    "302 Found"
                } else {
                    "200 OK"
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

/// The live view against a real browser: the owner signs in by hand, and
/// nothing else is let happen meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn the_owner_signs_in_by_hand_and_the_rules_stay_on() {
    use super::view::{Hand, Look, Place, View};
    let (at, asked) = signing_in().await;
    let policy = || {
        Policy::only(|host| ["bank.example", "cdn.example"].contains(&host))
            .serving(move |_, _| std::future::ready(vec![at]), |_| true)
    };
    let base = format!("http://bank.example:{}", at.port());
    let place = Place::served(&format!("{base}/home"), "me@example.org");
    let walls = Walls::new();
    let start = |place: Place| {
        let walls = &walls;
        async move {
            let wall = walls.wall("signing").await.unwrap();
            let browser = Browser::start_with(wall, policy()).await.unwrap();
            View::of(browser, place).await.unwrap()
        }
    };
    const SIZE: (u32, u32) = (400, 640);
    async fn at_page(view: &View, ends: &str) -> Look {
        let mut last = String::new();
        for _ in 0..60 {
            if let Ok(look) = view.look(SIZE).await {
                if look.address.ends_with(ends) {
                    return look;
                }
                last = look.address;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("never at {ends}: {last}");
    }
    let click = |row: f64| Hand::Click {
        x: 0.5,
        y: (row * 60.0 + 30.0) / 640.0,
    };
    let count = |line: &str| {
        let asked = asked.lock().unwrap();
        asked.iter().filter(|a| a.starts_with(line)).count()
    };

    let view = start(place.clone()).await;
    let look = at_page(&view, "/login").await;
    assert!(look.picture.unwrap().starts_with(&[0xff, 0xd8]), "a JPEG");
    assert!(!look.signed_in, "the sign-in page names the account too");

    // A content host is not opened: the request is stopped here.
    view.act(&click(1.0)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(count("cdn.example"), 0, "{asked:?}");
    at_page(&view, "/login").await;
    // A file is asked for and not kept; the page stays.
    view.act(&click(2.0)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        count("bank.example") > 1 && asked.lock().unwrap().iter().any(|a| a.ends_with(" /file"))
    );
    at_page(&view, "/login").await;
    // A pop-up is on top, under the same rules.
    view.act(&click(3.0)).await.unwrap();
    at_page(&view, "/popup").await;
    view.act(&Hand::Back).await.unwrap();
    at_page(&view, "/login").await;
    assert!(view.act(&Hand::Back).await.is_err(), "nothing before it");
    view.end().await.unwrap();

    // Signing in, and the profile keeps it.
    let view = start(place.clone()).await;
    at_page(&view, "/login").await;
    assert!(view.check().await.unwrap().is_some(), "not signed in yet");
    at_page(&view, "/login").await;
    view.act(&click(0.0)).await.unwrap();
    view.type_text("canary-typed").await.unwrap();
    let key = "Enter".to_string();
    view.act(&Hand::Key { key }).await.unwrap();
    assert!(at_page(&view, "/home").await.signed_in);
    view.end().await.unwrap();
    let view = start(place).await;
    assert!(at_page(&view, "/home").await.signed_in, "it was not kept");
    view.end().await.unwrap();
}

/// The vault signs in by itself, against a real browser: only into the
/// field that was read, only where the entry is for, and nothing is read
/// of a page once it has been given a value.
#[tokio::test(flavor = "multi_thread")]
async fn a_password_goes_only_where_it_is_for_and_is_never_read_back() {
    use super::signin::{Form, Values};
    use super::view::{Place, View};
    let (at, asked) = signing_in().await;
    let base = format!("http://bank.example:{}", at.port());
    let walls = Walls::new();
    let start = |path: &str| {
        let place = Place::served(&format!("{base}{path}"), "me@example.org");
        let walls = &walls;
        async move {
            let wall = walls.wall("filling").await.unwrap();
            let policy = Policy::only(|host| host.ends_with("bank.example"))
                .serving(move |_, _| std::future::ready(vec![at]), |_| true);
            let browser = Browser::start_with(wall, policy).await.unwrap();
            View::of(browser, place).await.unwrap()
        }
    };
    async fn read(view: &View, fields: usize) -> super::signin::Reading {
        let mut last = String::new();
        for _ in 0..60 {
            match view.read_sign_in().await {
                Ok(read) if read.fields.len() == fields => return read,
                other => last = format!("{other:?}"),
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("never read: {last}");
    }
    let values = |origin: &str| Values {
        origins: vec![origin.to_string()],
        name: "me@example.org",
        password: Some("canary-typed"),
        code: None,
    };
    let typed = || {
        let asked = asked.lock().unwrap();
        let of = asked.iter().filter(|a| a.contains(" /typed"));
        of.cloned().collect::<Vec<_>>()
    };

    let view = start("/echo").await;
    let page = read(&view, 2).await;
    assert_eq!(
        (page.title.as_str(), page.fields[0].label.as_str()),
        ("Acme", "Email")
    );
    assert_eq!(
        (page.fields[1].kind.as_str(), page.fields[1].hint.as_str()),
        ("password", "Password")
    );
    assert_eq!(page.presses[0].text, "Sign in");
    // Its password field is in a shadow root, and it still asks for one.
    assert!(!view.look((400, 640)).await.unwrap().signed_in);
    let whole = |name, password| Form {
        name: Some(name),
        password: Some(password),
        code: None,
        press: Some(0),
    };
    // Another site's entry; then the password in the field for the name.
    for (form, origin) in [
        (whole(0, 1), "http://elsewhere.example"),
        (whole(1, 0), &base),
    ] {
        view.fill(&form, &values(origin)).await.unwrap_err();
        assert!(
            view.fill(&form, &values(&base)).await.is_err(),
            "read once, filled once"
        );
        assert!(view.read_sign_in().await.is_err(), "not read after a try");
        view.check().await.unwrap();
        read(&view, 2).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(typed(), Vec::<String>::new());
    view.fill(&whole(0, 1), &values(&base)).await.unwrap();
    for _ in 0..50 {
        if asked.lock().unwrap().iter().any(|a| a.ends_with(" /sent")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // As a hand's typing: the page is told, and the browser vouches for it.
    let said = typed().join(" ");
    assert!(
        said.contains("trueme@example.org") && said.contains("truecanary-typed"),
        "{said}"
    );
    let again = view.read_sign_in().await.unwrap_err().to_string();
    assert!(again.contains("not read again"), "{again}");
    view.end().await.unwrap();

    // A sign-in form in a frame: naming the account is not being signed in,
    // and the frame's field is found.
    let view = start("/framed").await;
    read(&view, 1).await;
    assert!(!view.look((400, 640)).await.unwrap().signed_in);
    view.end().await.unwrap();

    // A code goes in either kind of field: some sites hide it.
    for at in [0, 1] {
        let view = start("/echo").await;
        read(&view, 2).await;
        let form = Form {
            code: Some(at),
            press: Some(0),
            ..Form::default()
        };
        let mut with = values(&base);
        with.code = Some("287082");
        view.fill(&form, &with).await.unwrap();
        view.end().await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let codes = typed().iter().filter(|t| t.ends_with("true287082")).count();
    assert_eq!(codes, 2);

    // A page says how many frames it has, and not how many are read.
    let view = start("/many").await;
    read(&view, 29).await;
    assert!(!view.look((400, 640)).await.unwrap().signed_in);
    view.end().await.unwrap();

    // Nothing is pressed where nothing may be typed.
    let view = start("/beside").await;
    let page = read(&view, 3).await;
    assert!(page.presses[0].origin.contains("ads."), "{page:?}");
    let before = asked.lock().unwrap().len();
    let form = Form {
        name: Some(0),
        press: Some(0),
        ..Form::default()
    };
    let refused = view.fill(&form, &values(&base)).await.unwrap_err();
    assert!(
        format!("{refused:#}").contains("not one the entry is for"),
        "{refused:#}"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent = asked.lock().unwrap()[before..].join(" ");
    assert!(!sent.contains("/sent"), "{sent}");
    view.end().await.unwrap();

    // The whole of it: no hand, and signed in.
    let view = start("/home").await;
    read(&view, 1).await;
    let form = Form {
        password: Some(0),
        ..Form::default()
    };
    view.fill(&form, &values(&base)).await.unwrap();
    let mut signed = false;
    for _ in 0..60 {
        signed = view.look((400, 640)).await.is_ok_and(|l| l.signed_in);
        if signed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(signed);
    view.end().await.unwrap();
}

/// Nobody there: a name, a password on the same page, a code on the next,
/// and signed in. A password that is not taken is not tried twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_in_steps_ends_signed_in_or_with_the_owner() {
    use super::signin::Form;
    use super::view::{Place, View};
    use crate::signing::{Attempt, Login, Next};
    let (at, _) = signing_in().await;
    let base = format!("http://steps.bank.example:{}", at.port());
    let walls = Walls::new();
    for password in ["wrong", "canary-typed"] {
        let wall = walls.wall("steps").await.unwrap();
        let policy = Policy::only(|host| host == "steps.bank.example")
            .serving(move |_, _| std::future::ready(vec![at]), |_| true);
        let browser = Browser::start_with(wall, policy).await.unwrap();
        let place = Place::served(&format!("{base}/home"), "me@example.org");
        let mut attempt = Attempt::of(View::of(browser, place).await.unwrap());
        let mut next = attempt.begin().await;
        let mut asked = Vec::new();
        let end = loop {
            let reading = match next {
                Next::Choose(reading) => reading,
                Next::SignedIn => break "signed in".to_string(),
                Next::Owner(why) => break why,
                Next::Emailed(..) => panic!("this site has no email rule"),
            };
            // The start page has nothing to fill in, and a link.
            let Some(first) = reading.fields.first() else {
                assert_eq!(reading.presses[1].text, "Sign in");
                let form = Form {
                    press: Some(1),
                    ..Form::default()
                };
                asked.push("link".into());
                let login = Login {
                    entries: vec![],
                    origins: vec!["https://elsewhere.example".into()],
                    name: String::new(),
                    password: None,
                    code: None,
                };
                next = attempt.choose(&reading, &form, &login).await;
                continue;
            };
            let name = first.name.clone();
            let mut form = Form {
                press: Some(0),
                ..Form::default()
            };
            match name.as_str() {
                "user" => form.name = Some(0),
                "pass" => form.password = Some(0),
                _ => form.code = Some(0),
            }
            asked.push(name);
            if let Err(why) = attempt.may_give(&form) {
                break why;
            }
            let login = Login {
                entries: vec![],
                origins: vec![base.clone()],
                name: "me@example.org".into(),
                password: Some(crate::seal::Secret::new(password.as_bytes().to_vec()).unwrap()),
                code: Some("287082".to_string().into()),
            };
            next = attempt.choose(&reading, &form, &login).await;
        };
        attempt.end().await.unwrap();
        if password == "wrong" {
            assert_eq!(asked, ["link", "user", "pass", "user", "pass"], "{end}");
            assert!(end.contains("may be wrong"), "{end}");
        } else {
            assert_eq!(asked, ["link", "user", "pass", "otp"], "{end}");
            assert_eq!(end, "signed in");
        }
    }
}

/// `reads_tests`, in the wall. Each case is a site of its own, since the one
/// before may be signed in.
#[tokio::test(flavor = "multi_thread")]
async fn a_code_or_a_link_from_the_mail_signs_in() {
    use super::view::{Place, View};
    let walls = Walls::new();
    let opened = std::sync::atomic::AtomicUsize::new(0);
    super::reads_tests::an_emailed_sign_in(|at, start| {
        let n = opened.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let walls = &walls;
        async move {
            let wall = walls.wall(&format!("mailed{n}")).await.unwrap();
            let policy = Policy::only(|h| h == "bank.localhost")
                .serving(move |_, _| std::future::ready(vec![at]), |_| true);
            let browser = Browser::start_with(wall, policy).await.unwrap();
            let place = Place::served(&start, "me@example.org");
            View::of(browser, place).await.unwrap()
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_is_seen_whole_or_not_at_all() {
    use super::view::{Place, View};
    let site = super::reads_tests::Writer::start().await;
    let at = site.at;
    let walls = Walls::new();
    let policy = Policy::only(|h| h == "bank.localhost")
        .serving(move |_, _| std::future::ready(vec![at]), |_| true);
    let wall = walls.wall("whole").await.unwrap();
    let browser = Browser::start_with(wall, policy).await.unwrap();
    let place = Place::served(&site.home().replace("/home", "/orders"), "me@example.org");
    let view = View::of(browser, place).await.unwrap();
    view.check().await.unwrap();
    super::reads_tests::an_account_is_seen_whole(&view).await;
    view.end().await.unwrap();
}

/// The look follows the link to the sign-in in a private window, types
/// nothing, and writes down the hosts it met.
#[tokio::test]
async fn a_look_finds_the_sign_in_in_a_real_browser() {
    use super::view::{Place, View, Visit};
    let (at, asked) = signing_in().await;
    let base = format!("http://steps.bank.example:{}", at.port());
    let (visit, seen) = Visit::looking("https://steps.bank.example/home");
    let policy = visit
        .reach
        .policy()
        .serving(move |_, _| std::future::ready(vec![at]), |_| true);
    let walls = Walls::new();
    let wall = walls.wall(&visit.id).await.unwrap();
    let browser = Browser::start_with(wall, policy).await.unwrap();
    // The pages of this site are not https, so the place is its own.
    let place = Place::served(&format!("{base}/home"), "").in_private();
    let view = View::of(browser, place).await.unwrap();
    let found = view.find_sign_in().await;
    view.end().await.unwrap();
    assert_eq!(found.unwrap(), Some(base));
    assert!(seen.lock().unwrap().asked.contains("steps.bank.example"));
    let asked = asked.lock().unwrap();
    assert!(asked.iter().any(|a| a.ends_with(" /steps")), "{asked:?}");
}

/// Looks at real sites, by the addresses in `$MECHA_VAULT_LOOK`: what the
/// form would be filled in with. Nothing is typed anywhere.
#[tokio::test]
#[ignore = "network: looks at the sites it is given"]
async fn a_real_site_is_looked_at() {
    use super::view::{View, Visit};
    let walls = Walls::new();
    let all = std::env::var("MECHA_VAULT_LOOK").expect("addresses, a space between");
    for address in all.split(' ') {
        let from = std::time::Instant::now();
        let (visit, seen) = Visit::looking(address);
        let wall = walls.wall(&visit.id).await.unwrap();
        let browser = Browser::start(wall, visit.reach).await.unwrap();
        let view = View::of(browser, visit.place).await.unwrap();
        let at = view.find_sign_in().await;
        view.end().await.unwrap();
        let host = reqwest::Url::parse(address).unwrap();
        let host = host.host_str().unwrap().to_string();
        let found = super::find::propose(&host, at.unwrap(), &seen.lock().unwrap());
        println!("{address} {:?} {found:#?}", from.elapsed());
    }
}

/// A box from another site, inside the page: it is as large as the page
/// makes it, a click given to the view lands where it was aimed, and its
/// worker is not left waiting. What it asks for off the list is told.
#[tokio::test]
async fn a_click_reaches_a_box_another_site_put_in_the_page() {
    use super::view::{Hand, Place, View};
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
                let body = match path.as_str() {
                    "/home" => format!(r#"<style>*{{margin:0}}</style><iframe src="http://check.example:{}/box" style="border:0;width:300px;height:100px"></iframe>"#, at.port()),
                    "/box" => r#"<style>*{margin:0} input{width:60px;height:60px}</style><input type=checkbox id=c>
<script>const w = new Worker(URL.createObjectURL(new Blob(['postMessage(1)']))); w.onmessage = () => fetch('/worker');
for (const k of ['mousemove','mousedown','mouseup','click','keydown']) document.addEventListener(k, (e) => fetch('/' + k + '-' + e.isTrusted));
c.onchange = () => { fetch('/ticked-' + c.checked); for (const u of ['https://more.example/', 'http://192.168.64.1/']) fetch(u, { mode: 'no-cors' }).catch(() => 0); };
addEventListener('mousedown', (e) => fetch('/down-' + e.clientX + ',' + e.clientY + '-in-' + innerWidth + 'x' + innerHeight));</script>"#.to_string(),
                    _ => String::new(),
                };
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
            });
        }
    });
    let policy = Policy::only(|h| ["bank.example", "check.example"].contains(&h))
        .serving(move |_, _| std::future::ready(vec![at]), |_| true);
    let walls = Walls::new();
    let browser = Browser::start_with(walls.wall("box").await.unwrap(), policy)
        .await
        .unwrap();
    let place = Place::served(&format!("http://bank.example:{}/home", at.port()), "me");
    let view = View::of(browser, place).await.unwrap();
    for _ in 0..40 {
        if asked.lock().unwrap().iter().any(|a| a == "/worker") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let more = "more.example".to_string();
    assert!(!view.unlisted().contains(&more), "before the click");
    // A click is a fraction of the picture last taken.
    view.look((700, 800)).await.unwrap();
    view.act(&Hand::Click {
        x: 30.0 / 700.0,
        y: 30.0 / 800.0,
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    for _ in 0..2 {
        let told = view.unlisted();
        assert!(told.contains(&more), "{told:?}");
        assert!(told.contains(&"192.168.64.1".to_string()), "{told:?}");
    }
    view.end().await.unwrap();
    let asked = asked.lock().unwrap();
    for said in ["/ticked-true", "/down-30,30-in-300x100"] {
        assert!(asked.iter().any(|a| a == said), "{said}: {asked:?}");
    }
}

/// `reads_tests`, in the wall: nothing but a read leaves a site opened to be
/// read, and nothing is left from the owner's own look at it that could.
#[tokio::test(flavor = "multi_thread")]
async fn a_reading_sends_only_reads() {
    use super::view::{Place, View};
    let site = super::reads_tests::Writer::start().await;
    let at = site.at;
    let walls = Walls::new();
    let open = |reads: bool| {
        let (walls, home) = (&walls, site.home());
        async move {
            let policy = Policy::only(|h| ["bank.localhost", "other.localhost"].contains(&h))
                .serving(move |_, _| std::future::ready(vec![at]), |_| true);
            let wall = walls.wall("reads").await.unwrap();
            let browser = Browser::start_with(wall, policy).await.unwrap();
            let place = Place::served(&home, "me@example.org").opened(reads);
            View::of(browser, place).await.unwrap()
        }
    };
    let late = super::reads_tests::a_reading_sends_only_reads(&site, open).await;
    assert!(late.is_empty(), "closing a reading let out {late:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_form_is_held_at_once_and_sent_once() {
    use super::view::{Place, View};
    let site = super::reads_tests::Writer::start().await;
    let at = site.at;
    let walls = Walls::new();
    let policy = Policy::only(|h| h == "bank.localhost")
        .serving(move |_, _| std::future::ready(vec![at]), |_| true);
    let wall = walls.wall("plain").await.unwrap();
    let browser = Browser::start_with(wall, policy).await.unwrap();
    let home = site.home().replace("/home", "/writes");
    let place = Place::served(&home, "me@example.org").opened(true);
    let view = View::of(browser, place).await.unwrap();
    super::reads_tests::a_plain_form_is_held_at_once(&view, &site).await;
    view.end().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_tab_runs_and_is_held_to_the_rules() {
    use super::view::{Place, View};
    let site = super::reads_tests::Writer::start().await;
    let at = site.at;
    let walls = Walls::new();
    let policy = Policy::only(|h| h == "bank.localhost")
        .serving(move |_, _| std::future::ready(vec![at]), |_| true);
    let wall = walls.wall("tabs").await.unwrap();
    let browser = Browser::start_with(wall, policy).await.unwrap();
    let home = site.home().replace("/home", "/writes");
    let place = Place::served(&home, "me@example.org").opened(true);
    let view = View::of(browser, place).await.unwrap();
    super::reads_tests::new_tabs_are_held_to_the_rules(&view, &site).await;
    view.end().await.unwrap();
}

/// A write left waiting when its reading ends, or is dropped, is not sent.
/// One that was let go arrives, so the silence after it means something.
#[tokio::test(flavor = "multi_thread")]
async fn a_write_still_held_at_the_end_never_leaves() {
    use super::view::{Place, View};
    use super::Step;
    let site = super::reads_tests::Writer::start().await;
    let at = site.at;
    let walls = Walls::new();
    let home = site.home().replace("/home", "/writes");
    for ended in [true, false] {
        site.posts.lock().unwrap().clear();
        let policy = Policy::only(|h| h == "bank.localhost")
            .serving(move |_, _| std::future::ready(vec![at]), |_| true);
        let wall = walls.wall("held").await.unwrap();
        let browser = Browser::start_with(wall, policy).await.unwrap();
        let place = Place::served(&home, "me@example.org").opened(true);
        let view = View::of(browser, place).await.unwrap();
        let press = |name: &'static str| {
            let view = &view;
            async move {
                let page = view.step(&Step::Read).await.unwrap();
                let line = page
                    .lines()
                    .find(|l| l.contains(name) && l.contains("button"));
                let (_, reference) = line.unwrap().rsplit_once('[').unwrap();
                let reference = reference.trim_end_matches(']').to_string();
                view.step(&Step::Click { reference }).await.unwrap();
            }
        };
        let reads = view.reads.as_ref().unwrap();
        press("Once").await;
        let once = reads.take(&reads.rows().0[0].id).unwrap();
        once.settle(&view.cdp, true).await.unwrap();
        let sent = || site.posts.lock().unwrap().clone();
        for _ in 0..50 {
            if !sent().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(sent(), ["/once"]);
        press("End").await;
        assert_eq!(reads.rows().0[0].path, "/end");
        if ended {
            view.end().await.unwrap();
        } else {
            drop(view);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(sent(), ["/once"], "ended: {ended}");
    }
}

/// What keeps WebTransport in, which the reading rule does not: there is no
/// device in the VM for it to leave by. On Linux it is the service's own
/// network namespace.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_vm_has_no_device_but_its_own_loopback() {
    let (at, _) = site().await;
    let browser = Walls::new().open("devices", at).await.unwrap();
    let listed = text_of(&browser, "file:///sys/class/net/").await;
    let devices: Vec<&str> = listed
        .lines()
        .skip_while(|l| !l.contains("Date Modified"))
        .skip(1)
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    assert_eq!(devices, ["lo/"], "{listed}");
}

/// A sign-in as a site serves one, and what reached the server: each request's
/// host, its first line with what was typed, and its cookies.
async fn window_site() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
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
                let field = |name: &str| {
                    let line = head.lines().find_map(|l| l.strip_prefix(name));
                    line.unwrap_or_default().to_string()
                };
                let line = head.lines().next().unwrap_or_default();
                let (host, cookie) = (field("Host: "), field("Cookie: "));
                log.lock().unwrap().push(format!("{host} {line} {cookie}"));
                let port = at.port();
                let page = if line.starts_with("GET /away") {
                    // All of the page is a link to where only its picture
                    // may come from.
                    format!(
                        "<img src='http://files.example:{port}/picture'>\
                         <a href='http://files.example:{port}/page' \
                         style='position:fixed;inset:0;font-size:60px'>away</a>"
                    )
                } else if line.starts_with("GET /many") {
                    // Which only a page that was clicked may ask.
                    "<h1>Many</h1><script>onbeforeunload = e => e.preventDefault()</script>".into()
                } else if line.starts_with("GET /in") {
                    "<h1>Signed in</h1>".into()
                } else {
                    "<form action=/in><input name=who autofocus><input name=word type=password>\
                     <button>Sign in</button></form>"
                        .into()
                };
                let mut cookies = String::new();
                if line.starts_with("GET /in") {
                    cookies += "Set-Cookie: session=yes\r\n\
                                Set-Cookie: lasting=yes; Max-Age=9999\r\n";
                } else if line.starts_with("GET /many") {
                    cookies += "Set-Cookie: session=yes\r\n";
                    for n in 0..MANY {
                        cookies += &format!("Set-Cookie: many{n}=yes; Max-Age=9999\r\n");
                    }
                }
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n{cookies}\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{page}",
                    page.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    (at, asked)
}

/// Enough cookies that writing them out takes a moment.
const MANY: usize = 150;

/// Waits for a request that has all of `parts`, and gives it.
async fn came(asked: &Mutex<Vec<String>>, parts: &[&str]) -> Option<String> {
    for _ in 0..100 {
        let all = asked.lock().unwrap().clone();
        let found = all
            .into_iter()
            .find(|a| parts.iter().all(|p| a.contains(p)));
        if found.is_some() {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    None
}

/// The bank's window, starting at `path`, where a main page may be on `own`.
async fn window(
    walls: &Walls,
    id: &str,
    at: SocketAddr,
    path: &str,
    own: &[&str],
) -> super::window::Window {
    let port = at.port();
    let list = ["bank.example", "files.example"].map(|h| HostPattern::parse(h).unwrap());
    let policy = Policy::only(move |host| list.iter().any(|h| h.matches(host)))
        .serving(move |_, _| std::future::ready(vec![at]), |_| true);
    let own = own.iter().map(|h| format!("^http://{h}:{port}/")).collect();
    let start = format!("http://bank.example:{port}{path}");
    let wall = walls.window(id).await.unwrap();
    super::window::Window::start_with(wall, policy, own, start, (1100, 760))
        .await
        .unwrap()
}

/// The owner signs in with a mouse and a keyboard, and the vault's own browser
/// is signed in after, by a cookie that lasts and by one that would have ended
/// with the window. Another site's is not.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_owner_signs_in_to_in_a_window_the_vault_is_signed_in_to() {
    use super::view::Hand;
    let walls = Walls::new();
    let (at, asked) = window_site().await;
    let shown = window(&walls, "window-one", at, "/", &["bank.example"]).await;
    came(&asked, &["bank.example", "GET / "]).await.unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(shown.unlisted(), Vec::<String>::new());
    let first = shown.look(None).await.unwrap();
    let jpeg = first.jpeg.expect("a first look has a picture");
    assert!(jpeg.starts_with(&[0xff, 0xd8]) && jpeg.ends_with(&[0xff, 0xd9]));

    // Every letter a window has a key for, its own first and then the ones put
    // on spare keys.
    let words: [String; 2] = [
        (' '..='~').collect(),
        super::screen::LETTERS.chars().collect(),
    ];
    // One it has none for, and then nothing of it is typed.
    assert!(shown.type_text("no漢").await.is_err());
    assert!(shown.type_text("no\n").await.is_err());
    shown.type_text(&words[0]).await.unwrap();
    let key = |key: &str| Hand::Key { key: key.into() };
    shown.act(key("Tab")).await.unwrap();
    // What is written over is gone.
    shown.type_text("wrong").await.unwrap();
    shown.act(key("SelectAll")).await.unwrap();
    shown.type_text(&words[1]).await.unwrap();
    let mut tries = 0;
    while shown.look(Some(first.seen)).await.unwrap().jpeg.is_none() {
        tries += 1;
        assert!(tries < 100, "what was typed is not in the picture");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    shown.act(key("Enter")).await.unwrap();
    let sent = came(&asked, &["GET /in?"]).await.expect("nothing was sent");
    let query = sent.split(' ').nth(2).unwrap();
    let url = reqwest::Url::parse(&format!("http://x{query}")).unwrap();
    let typed: Vec<_> = url.query_pairs().map(|(_, v)| v.into_owned()).collect();
    assert_eq!(typed, words);
    // Nor has Chrome asked its maker about the password.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(shown.unlisted(), Vec::<String>::new());
    shown.end().await.unwrap();
    assert!(shown.look(None).await.is_err(), "it goes on after its end");

    for (id, signed_in) in [("window-one", true), ("window-two", false)] {
        asked.lock().unwrap().clear();
        let browser = Browser::start_with(walls.wall(id).await.unwrap(), policy(at))
            .await
            .unwrap();
        browser
            .text_of(&format!("http://bank.example:{}/in", at.port()))
            .await
            .unwrap();
        let request = came(&asked, &["GET /in "]).await.unwrap();
        for cookie in ["session=yes", "lasting=yes"] {
            assert_eq!(request.contains(cookie), signed_in, "{id}: {request}");
        }
        browser.end().await.unwrap();
    }
}

/// Closing a window by a signal lost the owner's sign-in in three of four
/// tries. Every other page asks whether to leave it, which holds a window open.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_site_set_last_is_there_the_next_time() {
    use super::view::Hand;
    let walls = Walls::new();
    let round = async |kind: &str, n: usize| {
        let id = format!("last-{kind}-{n}");
        let (at, asked) = window_site().await;
        let url = |path: &str| format!("http://bank.example:{}{path}", at.port());
        if kind == "window" {
            let shown = window(&walls, &id, at, "/many", &["bank.example"]).await;
            came(&asked, &["GET /many"]).await.unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            if n % 2 == 1 {
                shown.act(Hand::Click { x: 0.5, y: 0.6 }).await.unwrap();
            }
            shown.end().await.unwrap();
        } else {
            let browser = walls.open(&id, at).await.unwrap();
            browser.text_of(&url("/many")).await.unwrap();
            browser.end().await.unwrap();
        }
        let browser = walls.open(&id, at).await.unwrap();
        browser.text_of(&url("/in")).await.unwrap();
        browser.end().await.unwrap();
        let sent = came(&asked, &["GET /in "]).await.unwrap();
        (
            id,
            sent.contains("session=yes"),
            sent.matches("many").count(),
        )
    };
    let mut kept = Vec::new();
    for n in 0..4 {
        let (one, two) = tokio::join!(round("window", n), round("usual", n));
        kept.extend([one, two]);
    }
    assert!(
        kept.iter().all(|(_, session, n)| *session && *n == MANY),
        "{kept:?}"
    );
}

/// A host the site's pages only fetch from is fetched from and never opened,
/// from the first page a new profile shows and in one that was there before.
#[tokio::test(flavor = "multi_thread")]
async fn a_window_opens_the_sites_own_pages_and_no_other() {
    use super::view::Hand;
    let walls = Walls::new();
    let (at, asked) = window_site().await;
    // The last is the control: the same click goes where it may.
    for (own, goes) in [
        (&["bank.example"][..], false),
        (&["bank.example"], false),
        (&["bank.example", "files.example"], true),
    ] {
        asked.lock().unwrap().clear();
        let shown = window(&walls, "window-away", at, "/away", own).await;
        let picture = came(&asked, &["files.example", "GET /picture"]).await;
        assert!(picture.is_some(), "the page's own picture did not come");
        tokio::time::sleep(Duration::from_millis(700)).await;
        shown.act(Hand::Click { x: 0.5, y: 0.6 }).await.unwrap();
        let went = came(&asked, &["files.example", "GET /page"]).await;
        assert_eq!(went.is_some(), goes, "{own:?}");
        // Nor was the page refused the last time asked for again by itself.
        let first = asked.lock().unwrap()[0].clone();
        assert!(first.contains("GET /away"), "{own:?}: {first}");
        shown.end().await.unwrap();
    }
}

/// The usual service has not the window's policy, and an instance cannot
/// choose one: what is asked of the wrong one never opens the site.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_window_without_its_policy_opens_nothing() {
    let walls = Walls::new();
    let (at, asked) = window_site().await;
    let start = format!("http://bank.example:{}/", at.port());
    let wall = walls.wall("window-none").await.unwrap();
    let own = vec!["^http://".to_string()];
    let opened = super::window::Window::start_with(wall, policy(at), own, start, (1100, 760)).await;
    let why = format!("{:#}", opened.err().expect("it opened"));
    assert!(why.contains("did not take the rule"), "{why}");
    assert_eq!(asked.lock().unwrap().len(), 0);
}
