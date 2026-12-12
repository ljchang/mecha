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
//!   be mailed out), no `link`, no `style` element. `src` survives only as a
//!   `data:` URL, so no picture is fetched and none is read off this disk.
//! - **The page forbids the rest itself**: a `Content-Security-Policy` in
//!   the head mecha writes, ahead of anything of the sender's, allows inline
//!   style and `data:` pictures and nothing else.
//! - **The browser has no route out** ([`browser_args`]): every name
//!   resolves to nothing and every request is sent to a proxy on a port
//!   nothing listens on. A remote picture is how a sender learns a message
//!   was opened, and from where.
//!
//! So the PDF holds the message's words, its layout and its inline
//! pictures, under a From / To / Date / Subject head, and no remote logo.
//!
//! The browser is found, never installed ([`find_browser`]); with none the
//! tool refuses and names what to install.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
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
                      font-src data:; base-uri 'none'; form-action 'none'";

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

/// The sender's markup, cut to what a printed message needs.
fn cleaned(html: &str) -> String {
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
        .url_schemes(HashSet::from(["data", "http", "https", "mailto"]))
        .attribute_filter(|element, attribute, value| {
            // A picture is shown only from the message itself. Anything
            // else is dropped, so its `alt` text stands in for it.
            if attribute == "src" || (element == "img" && attribute == "srcset") {
                return value
                    .trim_start()
                    .to_ascii_lowercase()
                    .starts_with("data:image/")
                    .then(|| value.into());
            }
            Some(value.into())
        });
    builder.clean(html).to_string()
}

/// The page the browser prints: mecha's head and policy, the message's
/// envelope, then the message, cleaned. A message with no HTML body is
/// its text, set as written.
pub fn page(email: &Email) -> String {
    let body = if email.body_html.trim().is_empty() {
        format!(
            "<pre style=\"white-space:pre-wrap;font-family:inherit\">{}</pre>",
            escape(&email.body_text)
        )
    } else {
        cleaned(&email.body_html)
    };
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
            bytes.len() >> 20,
            max_bytes >> 20
        ));
    }
    Ok(bytes)
}

/// What to say when there is no browser.
pub fn no_browser() -> String {
    format!(
        "no browser was found to make the PDF with: install Google Chrome or Chromium, or \
         name one in `{BROWSER_ENV}`. Nothing was fetched or written"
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

    /// Everything that could run, navigate or fetch is gone, and what a
    /// receipt needs to read as one stays.
    #[test]
    fn the_page_keeps_the_layout_and_nothing_that_runs_or_fetches() {
        let html = r##"<html><head>
            <meta http-equiv="refresh" content="0;url=file:///etc/passwd">
            <link rel="stylesheet" href="https://t.example/s.css">
            <style>@import url(https://t.example/i.css);</style>
            <script>fetch('https://t.example/x')</script></head>
            <body onload="steal()">
            <table width="600" bgcolor="#eeeeee"><tr><td style="color:#c00" align="right">Total $871.80</td></tr></table>
            <img src="https://t.example/pixel.gif" alt="Air Example">
            <img src="file:///home/ines/.ssh/id_ed25519" alt="key">
            <img src="data:image/png;base64,iVBORw0KGgo=" alt="logo">
            <iframe src="file:///etc/hosts"></iframe>
            <object data="file:///etc/hosts"></object>
            <form action="https://t.example/f"><input name="a"></form>
            <a href="javascript:alert(1)">bad</a> <a href="https://air.example/r">receipt</a>
            </body></html>"##;
        let page = page(&email("Your Flight Receipt", html, ""));
        for gone in [
            "refresh",
            "file:",
            "<script",
            "fetch(",
            "<style",
            "@import",
            "<link",
            "onload",
            "t.example",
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
            "href=\"https://air.example/r\"",
        ] {
            assert!(page.contains(kept), "{kept} was lost: {page}");
        }
        // The policy is mecha's, and it is ahead of the sender's markup.
        let policy = page.find("Content-Security-Policy").unwrap();
        assert!(policy < page.find("Total $871.80").unwrap());
        assert!(page.contains("default-src 'none'"));
    }

    /// The envelope is text: a display name cannot write markup into it.
    #[test]
    fn the_envelope_is_escaped_and_a_text_message_is_set_as_written() {
        let page = page(&email(
            "Re: <img src=x onerror=1>",
            "",
            "Paid <b>in full</b>\n  two spaces",
        ));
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

    /// A real browser, where this machine has one: the PDF is a PDF, and a
    /// page that tries to pull in a local file and a remote one prints
    /// neither. Skipped with a line when there is no browser, and a failure
    /// when the run requires its backends.
    #[tokio::test]
    async fn a_message_is_printed_by_a_real_browser() {
        let Some(browser) = find_browser() else {
            if std::env::var("MECHA_TEST_REQUIRE_BROWSER").as_deref() == Ok("1") {
                panic!("no browser, and MECHA_TEST_REQUIRE_BROWSER=1");
            }
            eprintln!("skipped: no Chrome or Chromium on this machine");
            return;
        };
        let html = page(&email(
            "Your Flight Receipt",
            "<table><tr><td>Total $871.80</td></tr></table>\
             <meta http-equiv=\"refresh\" content=\"0;url=file:///etc/hostname\">\
             <iframe src=\"file:///etc/hostname\"></iframe>",
            "",
        ));
        let bytes = render(&browser, &html, 25 << 20).await.unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(bytes.len() > 1000, "{} bytes", bytes.len());
        let small = render(&browser, &html, 10).await.unwrap_err();
        assert!(small.contains("over the"), "{small}");
    }

    #[tokio::test]
    async fn a_browser_that_makes_nothing_is_an_error_and_leaves_nothing() {
        let before = leftovers();
        let err = render(Path::new("/bin/true"), "<p>x</p>", 1 << 20)
            .await
            .unwrap_err();
        assert!(err.contains("made no PDF"), "{err}");
        let err = render(Path::new("/no/such/browser"), "<p>x</p>", 1 << 20)
            .await
            .unwrap_err();
        assert!(err.contains("could not be started"), "{err}");
        assert_eq!(leftovers(), before, "the render's folder is removed");
    }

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
