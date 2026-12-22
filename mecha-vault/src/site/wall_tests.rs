//! Step 1's gate (docs/SITE-SESSIONS-DESIGN.md §4) against the real wall and
//! a real browser. Neither runs on a pull request.
//!
//! On a Mac, the vault's own VM: `--features macos-vm-tests`, with the
//! directory `scripts/vault/build-disks-macos.sh` was given in
//! `$MECHA_VAULT_DISKS`. On Linux, the installed service: `--features
//! linux-site-tests`, as the user `mecha-vault`, whose socket it is. What is
//! missing fails.
//!
//! They are unit tests because they serve pages on this machine's loopback,
//! which takes the proxy's waiver, and that exists only under `cfg(test)`.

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
}

#[cfg(target_os = "linux")]
struct Walls;

#[cfg(target_os = "linux")]
impl Walls {
    fn new() -> Walls {
        Walls
    }

    async fn wall(&self, id: &str) -> anyhow::Result<super::Wall> {
        // The service keeps its profiles, so each run brings its own names.
        let id = SiteId::parse(&format!("test-{id}-{}", std::process::id())).unwrap();
        let stream = tokio::net::UnixStream::connect(super::linux::SOCKET).await?;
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
