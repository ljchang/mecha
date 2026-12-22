//! Step 1's gate on a Mac (docs/SITE-SESSIONS-DESIGN.md §4), in the vault's
//! own VM: the disks are what `scripts/vault/build-disks-macos.sh` left in
//! `$MECHA_VAULT_DISKS`. Not run on a pull request, whose runners cannot
//! start a VM. Run with `--features macos-vm-tests`; missing disks fail.
//!
//! They are unit tests because they serve pages on this Mac's loopback,
//! which takes the proxy's waiver, and that exists only under `cfg(test)`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::mac::Disks;
use super::proxy::Policy;
use super::{Browser, SiteId};
use crate::HostPattern;

const PAGE: &str = r#"<html><body><p id=o></p><script>
o.textContent = "before: " + localStorage.getItem("k");
localStorage.setItem("k", "signed in");
document.cookie = "session=kept; max-age=99999";
</script></body></html>"#;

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

/// A site on this Mac's loopback, and the `Host` and cookie of each request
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

async fn open(disks: &Disks, id: &str, at: SocketAddr) -> Browser {
    let wall = disks.wall(&SiteId::parse(id).unwrap()).unwrap();
    Browser::start_with(wall, policy(at)).await.unwrap()
}

/// Go to `url` in a tab of its own and give back the page's text.
async fn text_of(browser: &Browser, url: &str) -> String {
    let made = browser
        .call(None, "Target.createTarget", json!({"url": "about:blank"}))
        .await
        .unwrap();
    let session = browser
        .call(
            None,
            "Target.attachToTarget",
            json!({"targetId": made["targetId"], "flatten": true}),
        )
        .await
        .unwrap()["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let went: Value = browser
        .call(Some(&session), "Page.navigate", json!({ "url": url }))
        .await
        .unwrap();
    if let Some(error) = went["errorText"].as_str() {
        return format!("failed: {error}");
    }
    for _ in 0..100 {
        let read = browser
            .call(
                Some(&session),
                "Runtime.evaluate",
                json!({"expression": "location.href !== 'about:blank' && document.readyState === 'complete' ? document.body.innerText : ''"}),
            )
            .await
            .unwrap();
        match read["result"]["value"].as_str() {
            Some(text) if !text.is_empty() => return text.to_string(),
            _ => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    panic!("{url} never loaded")
}

#[tokio::test(flavor = "multi_thread")]
async fn it_reaches_its_own_hosts_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let (at, asked) = site().await;
    let browser = open(&disks(dir.path()), "bank", at).await;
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
    let dir = tempfile::tempdir().unwrap();
    let disks = disks(dir.path());
    let (at, asked) = site().await;
    let url = format!("http://bank.example:{}/", at.port());
    let browser = open(&disks, "one", at).await;
    assert_eq!(text_of(&browser, &url).await, "before: null");
    // One session at a time on a site's disk.
    assert!(disks.wall(&SiteId::parse("one").unwrap()).is_err());
    browser.end().await.unwrap();

    let (again, other) = tokio::join!(open(&disks, "one", at), open(&disks, "two", at));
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

fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only asks.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

async fn gone(pid: u32) -> bool {
    for _ in 0..60 {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_session_or_a_killed_vault_leaves_no_vm() {
    let dir = tempfile::tempdir().unwrap();
    let disks = disks(dir.path());
    let (at, _) = site().await;
    let wall = disks.wall(&SiteId::parse("one").unwrap()).unwrap();
    let pid = wall.child.id().unwrap();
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
    drop(wall);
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
