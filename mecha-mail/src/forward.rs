//! `mail_forward`'s provider-neutral half: which message is forwarded and
//! which of its files go with it, who it goes to, and, for Gmail, the message
//! itself.
//!
//! **What a forward may carry is what the mail already held.** Files are named
//! by their number in the thread (the numbering `mail_get_thread` shows), and
//! each number is pinned to the name it was shown under, so a forward reviewed
//! as "Quote.pdf to finance" cannot leave carrying a different file because
//! the thread grew between staging and release. Nothing from the chat's folder,
//! or anywhere else on the machine, can ride along: the tool has no path
//! argument. All the files must come from one message, and that message is the
//! one forwarded, the way a mail client forwards.
//!
//! Outlook forwards natively (`createForward`), so its attachments never pass
//! through here; Gmail has no forward call, so its message is built here from
//! the original's text and the files fetched by number.

use base64::Engine as _;
use serde_json::Value;

use crate::types::{Attachment, AttachmentKind, Email, MailError};

/// The most a Gmail forward may carry in files, before encoding: Gmail's own
/// limit on what one message may attach.
pub(crate) const MAX_FORWARD_BYTES: usize = 25 * 1024 * 1024;

/// The most recipients one forward may name.
const MAX_RECIPIENTS: usize = 20;

/// One file the caller asked to forward: its number in the thread, and the
/// name it was shown under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub number: u64,
    pub name: String,
}

/// The `attachments` argument: a list of `{number, name}`. Required, because a
/// staged forward that does not say which files it carries cannot be reviewed
/// for them; an empty list forwards the message without its files.
pub fn wanted_of(value: Option<&Value>) -> Result<Vec<Wanted>, String> {
    let Some(value) = value else {
        return Err(
            "attachments is required: list each file to include as {number, name}, as \
             mail_get_thread shows it, or pass [] to forward the message without its files"
                .into(),
        );
    };
    let Some(items) = value.as_array() else {
        return Err("attachments must be a list of {number, name}".into());
    };
    let mut wanted: Vec<Wanted> = Vec::with_capacity(items.len());
    for item in items {
        let number = item
            .get("number")
            .and_then(Value::as_u64)
            .filter(|n| *n >= 1);
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty());
        let (Some(number), Some(name)) = (number, name) else {
            return Err(
                "each attachment needs its number (from 1) and the name mail_get_thread shows \
                 beside it"
                    .into(),
            );
        };
        if wanted.iter().any(|w| w.number == number) {
            return Err(format!("attachment {number} is listed twice"));
        }
        wanted.push(Wanted {
            number,
            name: name.to_string(),
        });
    }
    Ok(wanted)
}

/// What a forward sends: one message, and the files of it that go along.
#[derive(Debug)]
pub struct Target<'a> {
    pub message: &'a Email,
    pub files: Vec<(u64, &'a Attachment)>,
}

/// Choose the message and its files. `listed` is the thread's attachments in
/// numbered order, `emails` the thread's messages.
///
/// The files name their message; `message_id`, when also given, must be that
/// message. With no files, `message_id` is required: "the newest message" is
/// not a thing a reviewer can check once the thread has grown.
pub fn target<'a>(
    emails: &'a [Email],
    listed: &[(&'a Email, &'a Attachment)],
    message_id: Option<&str>,
    wanted: &[Wanted],
) -> Result<Target<'a>, String> {
    let named = match message_id {
        Some(mid) => Some(
            emails
                .iter()
                .find(|e| e.provider_id == mid || e.message_id.as_deref() == Some(mid))
                .ok_or_else(|| {
                    format!("no message `{mid}` in this thread; read it again with mail_get_thread")
                })?,
        ),
        None => None,
    };
    let mut files = Vec::with_capacity(wanted.len());
    let mut carrier: Option<&Email> = None;
    for w in wanted {
        let Some((email, attachment)) = usize::try_from(w.number - 1)
            .ok()
            .and_then(|i| listed.get(i))
        else {
            return Err(format!(
                "the thread has {} attachment(s), so there is no number {}; read it again \
                 with mail_get_thread",
                listed.len(),
                w.number
            ));
        };
        if !names_match(&w.name, attachment) {
            return Err(format!(
                "attachment {} is `{}`, not `{}`: the thread has changed since it was read, \
                 so nothing was forwarded; read it again with mail_get_thread",
                w.number,
                crate::unified::display_name(&attachment.name),
                w.name
            ));
        }
        match attachment.kind {
            AttachmentKind::File | AttachmentKind::Message => {}
            AttachmentKind::Link => {
                return Err(format!(
                    "attachment {}, `{}`, is a link to a file kept in OneDrive or SharePoint, \
                     not a file, so it cannot be forwarded as one",
                    w.number, w.name
                ))
            }
            AttachmentKind::Unknown => {
                return Err(format!(
                    "attachment {}, `{}`, is of a kind mecha cannot forward",
                    w.number, w.name
                ))
            }
        }
        match carrier {
            Some(c) if c.provider_id != email.provider_id => {
                return Err(
                    "those attachments come from more than one message; a forward carries one \
                     message and its own files, so forward each message separately"
                        .into(),
                )
            }
            _ => carrier = Some(email),
        }
        files.push((w.number, *attachment));
    }
    let message = match (named, carrier) {
        (Some(n), Some(c)) if n.provider_id != c.provider_id => {
            return Err(
                "message_id names a different message from the one those attachments are in".into(),
            )
        }
        (Some(m), _) | (None, Some(m)) => m,
        (None, None) => {
            return Err(
                "name the message to forward with message_id (mail_get_thread shows each \
                 message's id), or list the attachments it carries"
                    .into(),
            )
        }
    };
    Ok(Target { message, files })
}

/// Whether `shown` is this attachment's name as the model was shown it: the
/// thread listing's one-line form, the raw name, or an attached email's name
/// with the `.eml` `mail_attachment_get` gives its file.
fn names_match(shown: &str, a: &Attachment) -> bool {
    let shown = shown.trim();
    let listed = crate::unified::display_name(&a.name);
    shown == a.name.trim()
        || shown == listed
        || (a.kind == AttachmentKind::Message
            && shown
                .strip_suffix(".eml")
                .is_some_and(|stem| stem == listed || stem == a.name.trim()))
}

/// The `to` argument as addresses: comma- or semicolon-separated, each a bare
/// address or `Name <address>`. Anything that is not plainly one address is
/// refused rather than guessed at, because it becomes a header.
pub fn recipients(to: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for part in to.split([',', ';']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let address = match (part.rfind('<'), part.strip_suffix('>')) {
            (Some(open), Some(inner)) => inner[open + 1..].trim(),
            (None, None) => part,
            _ => return Err(format!("`{part}` is not an email address")),
        };
        if !plain_address(address) {
            return Err(format!("`{address}` is not an email address"));
        }
        if !out.iter().any(|a| a.eq_ignore_ascii_case(address)) {
            out.push(address.to_string());
        }
    }
    match out.len() {
        0 => Err("to names nobody: give at least one email address".into()),
        n if n > MAX_RECIPIENTS => Err(format!(
            "a forward goes to at most {MAX_RECIPIENTS} addresses; this names {n}"
        )),
        _ => Ok(out),
    }
}

/// One `local@domain`, with nothing a header or an address list could be
/// split on.
fn plain_address(a: &str) -> bool {
    let Some((local, domain)) = a.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains('@')
        && a.chars().all(|c| {
            c.is_ascii_graphic()
                && !matches!(
                    c,
                    '<' | '>' | '(' | ')' | ',' | ';' | ':' | '"' | '[' | ']' | '\\'
                )
        })
}

/// A forward's subject: the original's with one `Fwd:` in front.
pub fn forward_subject(original: &str) -> String {
    let s = original.trim();
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("fwd:") || lower.starts_with("fw:") {
        s.to_string()
    } else if s.is_empty() {
        "Fwd:".to_string()
    } else {
        format!("Fwd: {s}")
    }
}

pub(crate) fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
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

/// The body of a Gmail forward: the owner's note, the header block every mail
/// client writes, then the original as it came. Every field from the original
/// is escaped; its body is the sender's own HTML, forwarded as is.
pub fn forwarded_html(note_html: &str, original: &Email) -> String {
    let from = if original.from_name.trim().is_empty() {
        format!("&lt;{}&gt;", escape_html(&original.from_address))
    } else {
        format!(
            "<strong>{}</strong> &lt;{}&gt;",
            escape_html(&original.from_name),
            escape_html(&original.from_address)
        )
    };
    let mut block = format!(
        "---------- Forwarded message ---------<br>From: {from}<br>Date: {}<br>Subject: {}<br>",
        escape_html(&original.date_received),
        escape_html(&original.subject)
    );
    if !original.to_addresses.is_empty() {
        block.push_str(&format!(
            "To: {}<br>",
            escape_html(&original.to_addresses.join(", "))
        ));
    }
    if !original.cc_addresses.is_empty() {
        block.push_str(&format!(
            "Cc: {}<br>",
            escape_html(&original.cc_addresses.join(", "))
        ));
    }
    let body = if original.body_html.trim().is_empty() {
        format!(
            "<div style=\"white-space:pre-wrap\">{}</div>",
            escape_html(&original.body_text)
        )
    } else {
        original.body_html.clone()
    };
    format!("{note_html}<br><div>{block}</div><br>{body}")
}

/// A file a Gmail forward attaches.
#[derive(Debug, Clone)]
pub struct OutFile {
    pub name: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// The boundary between a Gmail forward's parts. Every part is base64, whose
/// alphabet has no `_` and puts `=` only at a line's end, so `=_` can never
/// begin a line of content.
const BOUNDARY: &str = "=_mecha_forward_7c1e";

/// A Gmail forward as RFC 5322 bytes: `multipart/mixed`, the HTML body and
/// each file base64-encoded, every header value single-line. `to` must
/// already be [`recipients`]' output.
pub fn gmail_forward_message(
    to: &[String],
    subject: &str,
    html: &str,
    in_reply_to: Option<&str>,
    files: &[OutFile],
) -> Result<Vec<u8>, MailError> {
    for value in to.iter().map(String::as_str).chain([subject]) {
        if value.chars().any(|c| c.is_control()) {
            return Err(MailError::InvalidInput(
                "a header value contains a control character".into(),
            ));
        }
    }
    let mut m = format!("To: {}\r\n", to.join(", "));
    if let Some(mid) = in_reply_to.filter(|m| crate::google::gmail::valid_reply_message_id(m)) {
        m.push_str(&format!("In-Reply-To: {mid}\r\nReferences: {mid}\r\n"));
    }
    m.push_str(&format!("Subject: {}\r\n", encoded_words(subject)));
    m.push_str("MIME-Version: 1.0\r\n");
    m.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"{BOUNDARY}\"\r\n\r\n"
    ));
    m.push_str(&format!("--{BOUNDARY}\r\n"));
    m.push_str("Content-Type: text/html; charset=utf-8\r\n");
    m.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
    m.push_str(&base64_lines(html.as_bytes()));
    for f in files {
        let ascii = ascii_filename(&f.name);
        m.push_str(&format!("--{BOUNDARY}\r\n"));
        m.push_str(&format!(
            "Content-Type: {}; name=\"{ascii}\"\r\n",
            safe_mime(&f.mime_type)
        ));
        m.push_str(&format!(
            "Content-Disposition: attachment; filename=\"{ascii}\"; filename*=utf-8''{}\r\n",
            percent_encoded(&f.name)
        ));
        m.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
        m.push_str(&base64_lines(&f.bytes));
    }
    m.push_str(&format!("--{BOUNDARY}--\r\n"));
    Ok(m.into_bytes())
}

/// Base64 in 76-column lines, each ending CRLF.
fn base64_lines(bytes: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut out = String::with_capacity(encoded.len() + encoded.len() / 38 + 2);
    for chunk in encoded.as_bytes().chunks(76) {
        // Base64 output is ASCII, so every chunk is valid UTF-8.
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push_str("\r\n");
    }
    if encoded.is_empty() {
        out.push_str("\r\n");
    }
    out
}

/// A header value as RFC 2047 encoded words when it is not plain ASCII,
/// folded so no word passes 75 characters.
fn encoded_words(s: &str) -> String {
    if s.is_ascii() {
        return s.to_string();
    }
    let mut words = Vec::new();
    let mut chunk = String::new();
    for c in s.chars() {
        if chunk.len() + c.len_utf8() > 45 {
            words.push(std::mem::take(&mut chunk));
        }
        chunk.push(c);
    }
    if !chunk.is_empty() {
        words.push(chunk);
    }
    words
        .iter()
        .map(|w| {
            format!(
                "=?UTF-8?B?{}?=",
                base64::engine::general_purpose::STANDARD.encode(w.as_bytes())
            )
        })
        .collect::<Vec<_>>()
        .join("\r\n ")
}

/// A sender's content type, if it is one `type/subtype` token pair; anything
/// else becomes `application/octet-stream`. Attached emails go as files too:
/// `message/rfc822` may not be base64-encoded, and theirs must be.
fn safe_mime(m: &str) -> &str {
    let token = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$&^_.+-".contains(c))
    };
    match m.trim().split_once('/') {
        Some((t, s)) if token(t) && token(s) && !t.eq_ignore_ascii_case("message") => m.trim(),
        _ => "application/octet-stream",
    }
}

/// The filename for clients that do not read RFC 2231: ASCII letters, digits
/// and `._- ` kept, everything else `_`.
fn ascii_filename(name: &str) -> String {
    let kept: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ') {
                c
            } else {
                '_'
            }
        })
        .take(120)
        .collect();
    match kept.trim() {
        "" => "attachment".to_string(),
        k => k.to_string(),
    }
}

/// RFC 2231's `attr-char` kept, every other byte `%XX`.
fn percent_encoded(name: &str) -> String {
    let mut out = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn email(id: &str, files: &[(&str, AttachmentKind)]) -> Email {
        let mut e: Email = serde_json::from_value(json!({
            "id": format!("gmail-{id}"), "provider": "gmail", "provider_id": id,
            "message_id": format!("<{id}@example.com>"), "subject": "Quote",
            "from_address": "vendor@example.com", "from_name": "A Vendor",
            "to_addresses": ["owner@example.edu"], "cc_addresses": [], "bcc_addresses": [],
            "date_received": "2026-12-01T12:00:00Z", "body_text": "See attached.",
            "body_html": "", "snippet": "", "labels": [], "is_read": true,
            "is_starred": false, "has_attachments": !files.is_empty(),
        }))
        .unwrap();
        e.attachments = files
            .iter()
            .map(|(name, kind)| Attachment {
                name: (*name).into(),
                mime_type: "application/pdf".into(),
                size: Some(10),
                kind: *kind,
                handle: format!("h-{name}"),
            })
            .collect();
        e
    }

    fn numbered(emails: &[Email]) -> Vec<(&Email, &Attachment)> {
        emails
            .iter()
            .flat_map(|e| e.attachments.iter().map(move |a| (e, a)))
            .collect()
    }

    fn w(number: u64, name: &str) -> Wanted {
        Wanted {
            number,
            name: name.into(),
        }
    }

    fn thread() -> Vec<Email> {
        vec![
            email("m1", &[("Quote.pdf", AttachmentKind::File)]),
            email("m2", &[]),
            email(
                "m3",
                &[
                    ("PO-1.pdf", AttachmentKind::File),
                    ("Terms", AttachmentKind::Message),
                    ("Shared folder", AttachmentKind::Link),
                ],
            ),
        ]
    }

    #[test]
    fn the_files_name_the_message_that_is_forwarded() {
        let t = thread();
        let listed = numbered(&t);
        let got = target(&t, &listed, None, &[w(2, "PO-1.pdf"), w(3, "Terms.eml")]).unwrap();
        assert_eq!(got.message.provider_id, "m3");
        let numbers: Vec<u64> = got.files.iter().map(|(n, _)| *n).collect();
        assert_eq!(numbers, vec![2, 3]);
    }

    #[test]
    fn a_name_that_no_longer_matches_its_number_forwards_nothing() {
        let t = thread();
        let listed = numbered(&t);
        let why = target(&t, &listed, None, &[w(2, "Quote.pdf")]).unwrap_err();
        assert!(why.contains("has changed"), "{why}");
        assert!(target(&t, &listed, None, &[w(9, "PO-1.pdf")]).is_err());
    }

    #[test]
    fn files_from_two_messages_are_refused() {
        let t = thread();
        let listed = numbered(&t);
        let why = target(&t, &listed, None, &[w(1, "Quote.pdf"), w(2, "PO-1.pdf")]).unwrap_err();
        assert!(why.contains("more than one message"), "{why}");
    }

    #[test]
    fn a_forward_with_no_files_must_name_its_message() {
        let t = thread();
        let listed = numbered(&t);
        assert!(target(&t, &listed, None, &[]).is_err());
        let got = target(&t, &listed, Some("m2"), &[]).unwrap();
        assert_eq!(got.message.provider_id, "m2");
        assert!(got.files.is_empty());
        // The RFC Message-ID names it too, as mail_get_thread prints it.
        let got = target(&t, &listed, Some("<m1@example.com>"), &[]).unwrap();
        assert_eq!(got.message.provider_id, "m1");
        assert!(target(&t, &listed, Some("nope"), &[]).is_err());
    }

    #[test]
    fn message_id_and_files_must_agree() {
        let t = thread();
        let listed = numbered(&t);
        assert!(target(&t, &listed, Some("m1"), &[w(2, "PO-1.pdf")]).is_err());
        assert!(target(&t, &listed, Some("m3"), &[w(2, "PO-1.pdf")]).is_ok());
    }

    #[test]
    fn a_link_is_not_a_file_to_forward() {
        let t = thread();
        let listed = numbered(&t);
        let why = target(&t, &listed, None, &[w(4, "Shared folder")]).unwrap_err();
        assert!(why.contains("link"), "{why}");
    }

    #[test]
    fn the_attachments_argument_is_required_and_exact() {
        assert!(wanted_of(None).is_err());
        assert_eq!(wanted_of(Some(&json!([]))).unwrap(), vec![]);
        assert_eq!(
            wanted_of(Some(&json!([{"number": 2, "name": " PO-1.pdf "}]))).unwrap(),
            vec![w(2, "PO-1.pdf")]
        );
        for bad in [
            json!("PO-1.pdf"),
            json!([2]),
            json!([{"number": 0, "name": "x"}]),
            json!([{"number": 2}]),
            json!([{"number": 2, "name": "a"}, {"number": 2, "name": "a"}]),
        ] {
            assert!(wanted_of(Some(&bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn recipients_are_plain_addresses_or_refused() {
        assert_eq!(
            recipients("a@example.com, Dana Lee <dana@example.org>; A@EXAMPLE.com").unwrap(),
            vec!["a@example.com".to_string(), "dana@example.org".to_string()]
        );
        for bad in [
            "",
            " , ",
            "not an address",
            "a@example.com\r\nBcc: x@example.net",
            "a@b",
            "a@@example.com",
            "Dana <dana@example.org",
            "a b@example.com",
            "\"x\"@example.com",
        ] {
            assert!(recipients(bad).is_err(), "{bad:?}");
        }
        let many = (0..21)
            .map(|i| format!("p{i}@example.com"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(recipients(&many).is_err());
    }

    #[test]
    fn a_subject_gets_one_fwd() {
        assert_eq!(forward_subject("Quote"), "Fwd: Quote");
        assert_eq!(forward_subject("FW: Quote"), "FW: Quote");
        assert_eq!(forward_subject("fwd: Quote"), "fwd: Quote");
        assert_eq!(forward_subject(""), "Fwd:");
    }

    #[test]
    fn the_original_is_quoted_with_every_field_escaped() {
        let mut e = email("m1", &[]);
        e.from_name = "<b>Mallory</b>".into();
        e.subject = "a & b".into();
        e.body_text = "line <one>".into();
        let html = forwarded_html("<p>FYI</p>", &e);
        assert!(html.starts_with("<p>FYI</p>"));
        assert!(html.contains("&lt;b&gt;Mallory&lt;/b&gt;"));
        assert!(html.contains("Subject: a &amp; b"));
        assert!(html.contains("line &lt;one&gt;"));
        e.body_html = "<p>original</p>".into();
        assert!(forwarded_html("", &e).ends_with("<p>original</p>"));
    }

    fn decode(lines: &str) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(lines.replace("\r\n", ""))
            .unwrap()
    }

    #[test]
    fn a_gmail_forward_is_multipart_with_each_file_encoded() {
        let files = vec![OutFile {
            name: "Café quote.pdf".into(),
            mime_type: "application/pdf".into(),
            bytes: b"%PDF-1.7 fixture".to_vec(),
        }];
        let raw = gmail_forward_message(
            &["dana@example.org".into()],
            "Fwd: Quote",
            "<p>FYI</p>",
            Some("<m1@example.com>"),
            &files,
        )
        .unwrap();
        let raw = String::from_utf8(raw).unwrap();
        assert!(raw.starts_with("To: dana@example.org\r\nIn-Reply-To: <m1@example.com>\r\n"));
        assert!(raw.contains("Subject: Fwd: Quote\r\n"));
        assert!(raw.contains(&format!("multipart/mixed; boundary=\"{BOUNDARY}\"")));
        assert!(raw.contains("filename=\"Caf_ quote.pdf\"; filename*=utf-8''Caf%C3%A9%20quote.pdf"));
        assert!(raw.ends_with(&format!("--{BOUNDARY}--\r\n")));
        let parts: Vec<&str> = raw.split(&format!("--{BOUNDARY}")).collect();
        // Preamble, the body, one file, and the closing `--`.
        assert_eq!(parts.len(), 4);
        let body = parts[1].split("\r\n\r\n").nth(1).unwrap();
        assert_eq!(decode(body), b"<p>FYI</p>");
        let file = parts[2].split("\r\n\r\n").nth(1).unwrap();
        assert_eq!(decode(file), b"%PDF-1.7 fixture");
        assert!(raw.lines().all(|l| l.len() <= 998));
    }

    #[test]
    fn a_header_or_type_from_the_sender_cannot_add_a_header() {
        assert!(gmail_forward_message(
            &["dana@example.org".into()],
            "Fwd: x\r\nBcc: mallory@example.net",
            "",
            None,
            &[],
        )
        .is_err());
        assert_eq!(safe_mime("application/pdf"), "application/pdf");
        assert_eq!(
            safe_mime("text/html\r\nX-Evil: 1"),
            "application/octet-stream"
        );
        assert_eq!(safe_mime("message/rfc822"), "application/octet-stream");
        assert_eq!(safe_mime("pdf"), "application/octet-stream");
        assert_eq!(ascii_filename("a\"b\r\n.pdf"), "a_b__.pdf");
        assert_eq!(ascii_filename("报告"), "__");
        assert_eq!(percent_encoded("a\"b"), "a%22b");
    }

    #[test]
    fn a_subject_outside_ascii_is_encoded_words() {
        let s = encoded_words("Fwd: Angebot für das Labor, mit Lieferung und Installation");
        assert!(s.starts_with("=?UTF-8?B?"));
        assert!(s.lines().all(|l| l.trim_start().len() <= 75), "{s}");
        assert_eq!(encoded_words("Fwd: Quote"), "Fwd: Quote");
    }
}
