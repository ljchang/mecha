//! The whole of a page with a real browser: read, click a link, go back,
//! type and submit, choose. Skipped where this machine has no browser or
//! no working `bwrap`, unless `MECHA_TEST_REQUIRE_BACKENDS=1`.

use super::page::*;
use crate::browser::chrome::tests::real_launcher;
use crate::browser::chrome::Chrome;
use crate::browser::proxy::Policy;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const HOME: &str = r#"<!doctype html><title>Home</title>
<h1>Fixture shop</h1>
<p>Plain words on the page.</p>
<a href="/second">Second page</a>
<form action="/search">
  <label>Query <input name="q"></label>
  <label>Size <select name="size"><option value="s">Small</option><option value="l">Large</option></select></label>
  <button type="button" onclick="document.getElementById('out').textContent = 'size ' + document.querySelector('select').value">Show size</button>
</form>
<p id="out">nothing yet</p>"#;
const SECOND: &str = "<!doctype html><title>Second</title><h1>The second page</h1>";

/// Serves the shop and a pair of pages with a parser-blocking script.
async fn origin() -> u16 {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("/").to_string();
                let mut mime = "text/html";
                let body = if path == "/slow.js" {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    mime = "application/javascript";
                    "// done".into()
                } else if path == "/frames" || path == "/noframe" {
                    let frame = if path == "/frames" {
                        "<iframe src='/inner'></iframe>"
                    } else {
                        ""
                    };
                    format!("<!doctype html><h1>Top</h1>{frame}<script src='/slow.js'></script><p>after the slow script</p>")
                } else if path == "/" {
                    HOME.to_string()
                } else if path == "/asks" {
                    "<!doctype html><title>Asks</title><script>alert('welcome')</script>\
                     <button onclick=\"document.title = confirm('Cancel it?') ? 'gone' : 'kept'\">\
                     Cancel order</button>"
                        .to_string()
                } else if path == "/second" {
                    SECOND.to_string()
                } else if let Some(q) = path.strip_prefix("/search?") {
                    format!("<!doctype html><title>Results</title><h1>Searched {q}</h1>")
                } else {
                    String::new()
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    port
}

fn reference(reading: &Reading, line_start: &str) -> String {
    let line = reading
        .text
        .lines()
        .find(|l| l.trim_start().starts_with(line_start))
        .unwrap_or_else(|| panic!("no line {line_start:?} in\n{}", reading.text));
    let open = line.rfind('[').unwrap();
    line[open + 1..line.len() - 1].to_string()
}

#[tokio::test]
async fn a_page_is_read_and_driven() {
    let Some(launcher) = real_launcher() else {
        return;
    };
    let port = origin().await;
    let policy = Policy::for_tests(
        move |host, port| match host.as_str() {
            "shop.example" => vec![SocketAddr::from(([127, 0, 0, 1], port))],
            _ => Vec::new(),
        },
        |host| host == "shop.example",
    );
    let chrome = Chrome::launch(&launcher, policy, CancellationToken::new())
        .await
        .unwrap();
    let mut page = Page::open(chrome.cdp_handle()).await.unwrap();
    let home = format!("http://shop.example:{port}/");

    for path in ["noframe", "frames"] {
        let start = std::time::Instant::now();
        page.goto(&format!("{home}{path}")).await.unwrap();
        let elapsed = start.elapsed();
        let reading = page.read().await.unwrap();
        let saw_late_text = reading.text.contains("after the slow script");
        eprintln!("/{path}: goto took {elapsed:?}, saw late text = {saw_late_text}");
        assert!(saw_late_text && !reading.load_timed_out, "{reading:?}");
    }

    // A box holds the page until it is answered, and nobody is there to.
    let start = std::time::Instant::now();
    page.goto(&format!("{home}asks")).await.unwrap();
    let reading = page.read().await.unwrap();
    assert_eq!(reading.boxes, ["welcome"]);
    page.click(&reference(&reading, "button \"Cancel order\""))
        .await
        .unwrap();
    let reading = page.read().await.unwrap();
    assert_eq!(reading.boxes, ["Cancel it?"]);
    assert_eq!(reading.title, "kept");
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "it was waited for"
    );

    page.goto(&home).await.unwrap();
    let reading = page.read().await.unwrap();
    assert_eq!(reading.title, "Home");
    assert!(
        reading.text.contains("heading \"Fixture shop\" level=1"),
        "{}",
        reading.text
    );
    assert!(
        reading.text.contains("text \"Plain words on the page.\""),
        "{}",
        reading.text
    );
    assert!(
        reading.text.contains("text \"nothing yet\""),
        "{}",
        reading.text
    );

    for role in ["button", "link", "combobox"] {
        let reading = page.read().await.unwrap();
        let target = reference(&reading, role);
        let err = page.type_text(&target, "oops", false).await.unwrap_err();
        assert!(
            err.to_string().contains("cannot take text"),
            "{role}: {err}"
        );
    }
    let reading = page.read().await.unwrap();

    // A link, and back.
    let link = reference(&reading, "link \"Second page\"");
    page.click(&link).await.unwrap();
    let reading = page.read().await.unwrap();
    assert_eq!(reading.title, "Second", "{}", reading.text);
    // References are the last reading's; this one has none named e1.
    assert!(page.click(&link).await.is_err());
    page.back().await.unwrap();
    let reading = page.read().await.unwrap();
    assert_eq!(reading.title, "Home");

    // Choose, then a button that reads the choice.
    let size = reference(&reading, "combobox \"Size\"");
    assert!(page.choose(&size, "Medium").await.is_err());
    // Any action, even one that failed, ends the references.
    assert!(page.choose(&size, "Large").await.is_err());
    let reading = page.read().await.unwrap();
    let size = reference(&reading, "combobox \"Size\"");
    page.choose(&size, "Large").await.unwrap();
    let reading = page.read().await.unwrap();
    let show = reference(&reading, "button \"Show size\"");
    page.click(&show).await.unwrap();
    let reading = page.read().await.unwrap();
    assert!(reading.text.contains("text \"size l\""), "{}", reading.text);

    // Typing ends the references too, submitted or not.
    let query = reference(&reading, "textbox \"Query\"");
    page.type_text(&query, "blue", false).await.unwrap();
    assert!(page.type_text(&query, "red", false).await.is_err());
    let reading = page.read().await.unwrap();
    assert!(reading.text.contains("value=\"blue\""), "{}", reading.text);

    // Type and submit, replacing what was there.
    let query = reference(&reading, "textbox \"Query\"");
    page.type_text(&query, "red shoes", true).await.unwrap();
    let reading = page.read().await.unwrap();
    assert_eq!(reading.title, "Results", "{}", reading.text);
    assert!(
        reading.text.contains("Searched q=red+shoes"),
        "{}",
        reading.text
    );

    // An address that never touches the network is refused here.
    assert!(page.goto("file:///etc/passwd").await.is_err());
    // One the proxy refuses: over https the tunnel is refused and the
    // page does not load; over http the proxy's refusal is the page.
    // Either way the proxy kept it, which is what the tool reports.
    let err = page.goto("https://elsewhere.example/").await.unwrap_err();
    assert!(err.to_string().contains("did not load"), "{err}");
    page.goto("http://elsewhere.example/").await.unwrap();
    let reading = page.read().await.unwrap();
    assert!(
        reading.text.contains("mecha refused elsewhere.example:80"),
        "{}",
        reading.text
    );
    let refused: Vec<(String, u16)> = chrome
        .refusals()
        .into_iter()
        .map(|r| (r.host, r.port))
        .collect();
    assert!(
        refused.contains(&("elsewhere.example".into(), 443)),
        "{refused:?}"
    );
    assert!(
        refused.contains(&("elsewhere.example".into(), 80)),
        "{refused:?}"
    );
}
