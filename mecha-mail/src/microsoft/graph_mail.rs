//! Outlook mail over Microsoft Graph. Four rules here, each one a bug if
//! undone:
//!
//! 1. **Use Graph's reply or createReply endpoints.** Hand-injecting
//!    `In-Reply-To`/`References` via `internetMessageHeaders` does not work:
//!    those names are on Graph's reserved list and may be silently dropped,
//!    landing replies as new conversations. `/reply` makes Graph set the
//!    headers and `conversationId` itself.
//! 2. **`to` is split on commas**, exactly as cc and bcc are — otherwise a
//!    multi-recipient To becomes one malformed address.
//! 3. **`$search` for free text, `$filter` for structured**, never `$orderby`
//!    alongside an arbitrary `$filter` (that combination 400s with
//!    `InefficientFilter`).
//! 4. **HTML bodies go through [`crate::text`]**, not a char-scan tag stripper
//!    that leaves `<style>` contents in the text.
//!
//! Dropped: the delta/sync machinery (it serves a local cache we do not keep)
//! (folder moves are the mailbox-only triage verbs below).

use serde_json::{json, Value};

use crate::forward::OutFile;
use crate::http::send_with_retry;
use crate::types::{
    authentication_results, first_header, Attachment, AttachmentKind, Email, MailError,
};

const GRAPH: &str = "https://graph.microsoft.com/v1.0";

/// The fields worth asking for. Graph returns everything by default, which is
/// a lot of bytes per message.
/// `internetMessageHeaders` supplies rule prerequisites and `List-Unsubscribe`, which
/// is the deterministic bulk-mail signal the triage pre-filter keys on. Graph
/// exposes no bulk flag of its own, and without the header selected the field
/// parses as `None` for every message: the pre-filter would then hold for Gmail
/// and silently never fire for Outlook, which is the account the nightly
/// actually runs on. A rule that is inert on the mailbox it was written for is
/// worse than no rule, because the config reads as though it were working.
const SELECT: &str = "id,conversationId,internetMessageId,subject,bodyPreview,body,from,\
toRecipients,ccRecipients,bccRecipients,replyTo,receivedDateTime,isRead,isDraft,parentFolderId,hasAttachments,flag,\
internetMessageHeaders";

/// Successful and failed message mutations. For read-state verbs, `moved`
/// counts successful patches instead of folder moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MutationOutcome {
    pub moved: usize,
    pub failed: usize,
    pub failure_kind: Option<MutationFailureKind>,
}

/// Failure categories retained across partial mutations. Only an entirely
/// environmental failure set is exempt from the rule failure brake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationFailureKind {
    Environment,
    Action,
    Unknown,
}
impl MutationFailureKind {
    pub(crate) fn of(error: &MailError) -> Self {
        match error {
            MailError::HttpError(_)
            | MailError::AuthError(_)
            | MailError::AuthRevoked(_)
            | MailError::GmailQuota { .. } => Self::Environment,
            MailError::ApiError { status, .. }
                if *status == 401 || *status == 429 || *status >= 500 =>
            {
                Self::Environment
            }
            MailError::InvalidInput(_) | MailError::ApiError { .. } => Self::Action,
            MailError::ParseError(_) | MailError::NotSent(_) => Self::Unknown,
        }
    }
    fn combine(self, other: Self) -> Self {
        if self == Self::Unknown || other == Self::Unknown {
            Self::Unknown
        } else if self == Self::Action || other == Self::Action {
            Self::Action
        } else {
            Self::Environment
        }
    }
}

/// Result of a folder-scoped restore. Messages with an unknown destination
/// remain in the source folder. Failed moves are counted separately because
/// a transport failure does not prove whether the move happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RestoreOutcome {
    pub moved: usize,
    pub left_in_place: usize,
    pub failed: usize,
}

#[cfg(test)]
#[derive(Default)]
struct ScriptedReads {
    urls: Vec<String>,
    pages: std::collections::VecDeque<Result<Value, MailError>>,
}

#[derive(Clone)]
pub struct OutlookProvider {
    access_token: String,
    client: reqwest::Client,
    immutable_ids: bool,
    #[cfg(test)]
    scripted_reads: Option<std::sync::Arc<std::sync::Mutex<ScriptedReads>>>,
    #[cfg(test)]
    scripted_mailbox: Option<std::sync::Arc<std::sync::Mutex<tests::Mailbox>>>,
}

/// A reply's request body: the HTML, addressed as Graph derives it.
fn reply_body(body: &str) -> Value {
    json!({"message": {"body": {"contentType": "HTML", "content": body}}})
}

/// The Graph calls a reply to exactly one recipient is made of, behind a seam
/// so the sequence and its refusals are tested without a tenant.
///
/// Not `POST /reply` with `toRecipients`: Graph documents that parameter as
/// *adding* a recipient, and the reply as going to the message's `replyTo`
/// when it has one, so the sender-chosen `Reply-To` would still be answered
/// (review of #856, pass 7). A draft's recipients are replaced by `PATCH`
/// and read back before it is sent, so what leaves is what was checked.
trait DraftReply {
    async fn create_reply(&self, message_id: &str) -> Result<String, MailError>;
    async fn patch_draft(&self, draft: &str, patch: &Value) -> Result<(), MailError>;
    async fn draft_recipients(&self, draft: &str) -> Result<Value, MailError>;
    async fn send_draft(&self, draft: &str) -> Result<(), MailError>;
    async fn delete_draft(&self, draft: &str) -> Result<(), MailError>;
}

/// The recipients a reply is given when Graph's own choice is not the one
/// wanted: exactly these, replaced on the draft and read back before it is
/// sent.
///
/// Three callers. A mail rule's reply answers one sender and never the
/// message's `replyTo` ([`Exactly::one`]). A reply to the owner's own
/// message goes to that message's recipients: Graph answers a message's
/// sender, so left to it the reply to a thread whose newest message the
/// owner wrote is addressed to the owner alone, and reads "sent" (found in
/// real use, 2026-12-13). And a held reply goes to the list the owner
/// approved, either the rule's list or the one the owner chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exactly {
    pub to: Vec<String>,
    pub cc: Vec<String>,
}

impl Exactly {
    /// One recipient, and no Cc.
    pub fn one(address: &str) -> Self {
        Self {
            to: vec![address.trim().to_string()],
            cc: Vec::new(),
        }
    }
}

/// The patch that makes a reply draft answer `only` and nobody else.
fn only_patch(body: &str, only: &Exactly) -> Value {
    let list = |addresses: &[String]| -> Vec<Value> {
        addresses
            .iter()
            .map(|a| json!({"emailAddress": {"address": a}}))
            .collect()
    };
    json!({
        "toRecipients": list(&only.to),
        "ccRecipients": list(&only.cc),
        "bccRecipients": [],
        "body": {"contentType": "HTML", "content": body},
    })
}

/// Why a reply draft, read back, is not addressed to exactly `only`: its To
/// and its Cc, the same addresses whatever their order or case, at least
/// one To, and no Bcc. A list Graph did not return is unknown, and unknown
/// refuses.
fn recipients_refusal(read: &Value, only: &Exactly) -> Option<String> {
    let addresses = |field: &str| -> Option<Vec<String>> {
        read[field]
            .as_array()?
            .iter()
            .map(|r| {
                r["emailAddress"]["address"]
                    .as_str()
                    .map(|a| a.trim().to_string())
            })
            .collect()
    };
    // The same addresses: order and case are the mailbox's to choose.
    let same = |read: &[String], wanted: &[String]| {
        let key = |list: &[String]| {
            let mut list: Vec<String> = list.iter().map(|a| a.trim().to_lowercase()).collect();
            list.sort_unstable();
            list
        };
        key(read) == key(wanted)
    };
    match (
        addresses("toRecipients"),
        addresses("ccRecipients"),
        addresses("bccRecipients"),
    ) {
        (Some(to), Some(cc), Some(bcc))
            if bcc.is_empty() && !only.to.is_empty() && same(&to, &only.to) && same(&cc, &only.cc) =>
        {
            None
        }
        (Some(to), Some(cc), Some(bcc)) => Some(format!(
            "the reply draft is not addressed to exactly {:?} with cc {:?} (to: {to:?}, cc: {cc:?}, bcc: {bcc:?}), so it was not sent",
            only.to, only.cc
        )),
        _ => Some("the reply draft's recipients could not be read back, so it was not sent".into()),
    }
}

/// Send a draft that is ready, or clear away one that is not. **The one place
/// a draft is delivered**, because the two failures are opposite. Before the
/// delivery nothing left, so the draft is deleted (best effort: one left
/// behind is clutter) and the error says so. From the delivery on, the
/// message may have gone, and its id then names the copy in Sent Items: that
/// is the owner's evidence, so nothing here deletes it. A forward did, until
/// the review of #1218.
async fn deliver<T>(
    ops: &impl DraftReply,
    draft: &str,
    ready: Result<T, MailError>,
) -> Result<T, MailError> {
    let ready = match ready {
        Ok(ready) => ready,
        Err(e) => {
            let _ = ops.delete_draft(draft).await;
            return Err(e.before_sending());
        }
    };
    ops.send_draft(draft).await?;
    Ok(ready)
}

/// Reply to `message_id` addressed to `only` and nobody else: create the
/// draft, replace its recipients, read them back, send ([`deliver`]).
async fn reply_to_only(
    ops: &impl DraftReply,
    message_id: &str,
    body: &str,
    only: &Exactly,
) -> Result<(), MailError> {
    let draft = ops
        .create_reply(message_id)
        .await
        .map_err(MailError::before_sending)?;
    let ready = async {
        ops.patch_draft(&draft, &only_patch(body, only)).await?;
        let read = ops.draft_recipients(&draft).await?;
        if let Some(why) = recipients_refusal(&read, only) {
            return Err(MailError::InvalidInput(why));
        }
        Ok(())
    }
    .await;
    deliver(ops, &draft, ready).await
}

/// The further Graph calls a forward is made of, on the same draft seam.
///
/// `createForward` makes a draft that already holds the original's body and
/// every one of its attachments, so the files never pass through mecha: the
/// ones not chosen are deleted from the draft, and what is left is read back
/// before it is sent, recipients and files both, so what leaves is what the
/// owner approved.
trait DraftForward: DraftReply {
    async fn create_forward(&self, message_id: &str) -> Result<String, MailError>;
    /// The draft's attachment listing, every page: `id`, `name`, `isInline`.
    async fn draft_attachments(&self, draft: &str) -> Result<Vec<Value>, MailError>;
    async fn delete_attachment(&self, draft: &str, attachment: &str) -> Result<(), MailError>;
    /// The draft's HTML body, which `createForward` filled.
    async fn draft_body(&self, draft: &str) -> Result<String, MailError>;
}

/// The draft's own files, which a reader sees as attachments: inline ones
/// belong to the body (a signature's logo) and stay with it.
fn draft_files(listed: &[Value]) -> Vec<(&str, &str)> {
    listed
        .iter()
        .filter(|a| a["isInline"].as_bool() != Some(true))
        .map(|a| {
            (
                a["id"].as_str().unwrap_or_default(),
                a["name"].as_str().unwrap_or_default(),
            )
        })
        .collect()
}

/// Which of the draft's files to delete so that exactly `keep` remain, by
/// name. `Err` when the draft lacks a file it should carry, or when a kept
/// name is shared by files that are not all kept: the draft's ids are not the
/// original's, so a name is all that matches them, and two files of one name
/// cannot be told apart. Keeping one of them could send the other.
fn files_to_delete(listed: &[Value], keep: &[String]) -> Result<Vec<String>, String> {
    let files = draft_files(listed);
    for name in keep {
        let kept = keep.iter().filter(|k| *k == name).count();
        let held = files.iter().filter(|(_, n)| n == name).count();
        if held < kept {
            return Err(format!(
                "the forward draft does not carry `{name}`, so it was not sent"
            ));
        }
        if held > kept {
            return Err(format!(
                "the message has {held} files named `{name}`, which cannot be told apart, so \
                 forward all of them or none"
            ));
        }
    }
    Ok(files
        .iter()
        .filter(|(_, name)| !keep.iter().any(|k| k == name))
        .map(|(id, _)| id.to_string())
        .collect())
}

/// Why a forward draft, read back, does not carry exactly `keep`.
fn files_refusal(listed: &[Value], keep: &[String]) -> Option<String> {
    let mut have: Vec<&str> = draft_files(listed).into_iter().map(|(_, n)| n).collect();
    let mut want: Vec<&str> = keep.iter().map(String::as_str).collect();
    have.sort_unstable();
    want.sort_unstable();
    (have != want)
        .then(|| format!("the forward draft carries {have:?}, not {want:?}, so it was not sent"))
}

/// Why a forward draft, read back, is not addressed to exactly `to`: those
/// addresses in To, in any order, and no Cc or Bcc. Unknown refuses.
fn forward_recipients_refusal(read: &Value, to: &[String]) -> Option<String> {
    let addresses = |field: &str| -> Option<Vec<String>> {
        read[field]
            .as_array()?
            .iter()
            .map(|r| {
                r["emailAddress"]["address"]
                    .as_str()
                    .map(|a| a.trim().to_ascii_lowercase())
            })
            .collect()
    };
    let mut want: Vec<String> = to.iter().map(|a| a.trim().to_ascii_lowercase()).collect();
    want.sort_unstable();
    match (
        addresses("toRecipients"),
        addresses("ccRecipients"),
        addresses("bccRecipients"),
    ) {
        (Some(mut have), Some(cc), Some(bcc)) => {
            have.sort_unstable();
            (have != want || !cc.is_empty() || !bcc.is_empty()).then(|| {
                format!(
                    "the forward draft is not addressed to {want:?} alone (to: {have:?}, cc: \
                     {cc:?}, bcc: {bcc:?}), so it was not sent"
                )
            })
        }
        _ => {
            Some("the forward draft's recipients could not be read back, so it was not sent".into())
        }
    }
}

/// The owner's note at the top of a forward draft's body, inside `<body>`
/// when there is one.
fn with_note(body: &str, note_html: &str) -> String {
    if note_html.trim().is_empty() {
        return body.to_string();
    }
    let note = format!("<div>{note_html}</div><br>");
    // ASCII lowercasing keeps every byte offset where it was.
    let lower = body.to_ascii_lowercase();
    match lower
        .find("<body")
        .and_then(|at| lower[at..].find('>').map(|end| at + end + 1))
    {
        Some(after) => format!("{}{note}{}", &body[..after], &body[after..]),
        None => format!("{note}{body}"),
    }
}

/// Forward `message_id` to `to` with `note_html` on top, carrying exactly the
/// attachments named in `keep` ([`deliver`]).
async fn forward_to(
    ops: &impl DraftForward,
    message_id: &str,
    to: &[String],
    note_html: &str,
    keep: &[String],
) -> Result<(), MailError> {
    let draft = ops
        .create_forward(message_id)
        .await
        .map_err(MailError::before_sending)?;
    let ready = async {
        let listed = ops.draft_attachments(&draft).await?;
        let delete = files_to_delete(&listed, keep).map_err(MailError::InvalidInput)?;
        for id in &delete {
            ops.delete_attachment(&draft, id).await?;
        }
        let body = ops.draft_body(&draft).await?;
        let patch = json!({
            "toRecipients": to
                .iter()
                .map(|a| json!({"emailAddress": {"address": a}}))
                .collect::<Vec<_>>(),
            "ccRecipients": [],
            "bccRecipients": [],
            "body": {"contentType": "HTML", "content": with_note(&body, note_html)},
        });
        ops.patch_draft(&draft, &patch).await?;
        let read = ops.draft_recipients(&draft).await?;
        if let Some(why) = forward_recipients_refusal(&read, to) {
            return Err(MailError::InvalidInput(why));
        }
        let listed = ops.draft_attachments(&draft).await?;
        if let Some(why) = files_refusal(&listed, keep) {
            return Err(MailError::InvalidInput(why));
        }
        Ok(())
    }
    .await;
    deliver(ops, &draft, ready).await
}

/// The further Graph calls a send that carries files is made of, on the same
/// draft seam as a forward.
///
/// Not `sendMail` with the files inline: Graph caps that request at about
/// 4 MB, and one path is one thing to get right. A draft is made, each file
/// is put on it (an upload session past [`INLINE_FILE_BYTES`]), and the
/// draft's file list is read back before it is sent, so what leaves is the
/// set the owner reviewed. Any failure deletes the draft.
trait DraftFiles: DraftForward {
    /// A new draft from a message's JSON; its id.
    async fn create_draft(&self, message: &Value) -> Result<Value, MailError>;
    async fn create_reply_all(&self, message_id: &str) -> Result<String, MailError>;
    async fn add_file(&self, draft: &str, file: &OutFile) -> Result<(), MailError>;
}

/// A file up to this size is attached in one request; a larger one goes
/// through an upload session (Graph's own threshold is 3 MB).
/// Counted as sent: base64 makes the request a third larger, and 2.9 MB of
/// file is 3.9 MB of body, under Graph's 4 MB (review of #992).
const INLINE_FILE_BYTES: usize = 2_900_000;
/// An upload session's chunk: a multiple of 320 KiB, under Graph's 4 MB.
const UPLOAD_CHUNK_BYTES: usize = 10 * 320 * 1024;

/// What a send with files starts from.
enum Outgoing<'a> {
    /// A new message, as the JSON `POST /me/messages` takes.
    New(Value),
    /// A reply in `message_id`'s conversation; `only` gives it exactly
    /// those recipients, as [`reply_to_only`] does.
    Reply {
        message_id: &'a str,
        reply_all: bool,
        only: Option<&'a Exactly>,
    },
}

/// Why a draft, read back, does not carry exactly `files` by name. Sizes are
/// not compared: Graph reports an attachment's size with its own overhead.
fn out_files_refusal(listed: &[Value], files: &[OutFile]) -> Option<String> {
    let mut have: Vec<&str> = draft_files(listed).into_iter().map(|(_, n)| n).collect();
    let mut want: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
    have.sort_unstable();
    want.sort_unstable();
    (have != want).then(|| format!("the draft carries {have:?}, not {want:?}, so it was not sent"))
}

// Evidence for a wait, never a condition for delivery. The separate
// recipient check below still fails closed for a held reply.
fn draft_receipt(read: &Value, draft: &str) -> Option<crate::types::SentMail> {
    let thread = read["conversationId"]
        .as_str()
        .filter(|v| !v.trim().is_empty())?;
    let mut recipients = Vec::new();
    for field in ["toRecipients", "ccRecipients", "bccRecipients"] {
        for r in read[field].as_array()? {
            let address = r["emailAddress"]["address"].as_str()?.trim();
            if address.is_empty() || address.chars().any(char::is_control) {
                return None;
            }
            recipients.push(address.to_string());
        }
    }
    (!recipients.is_empty()).then(|| crate::types::SentMail {
        message_id: draft.into(),
        thread_id: thread.into(),
        recipients,
    })
}

/// Send `html` with `files`: make the draft, put the files on it, read the
/// file list back, send. Discard an unfinished draft on preparation failure.
/// Once dispatch begins, its outcome may be unknown.
async fn send_with_files(
    ops: &impl DraftFiles,
    what: Outgoing<'_>,
    html: &str,
    files: &[OutFile],
) -> Result<Option<crate::types::SentMail>, MailError> {
    let prepared = async {
        Ok::<_, MailError>(match &what {
            Outgoing::New(message) => {
                let made = ops.create_draft(message).await?;
                let id = made["id"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| {
                        MailError::ParseError("creating the draft returned no id".into())
                    })?;
                (id.to_string(), Some(made))
            }
            Outgoing::Reply {
                message_id,
                reply_all: true,
                ..
            } => (ops.create_reply_all(message_id).await?, None),
            Outgoing::Reply { message_id, .. } => (ops.create_reply(message_id).await?, None),
        })
    }
    .await;
    let (draft, created) = prepared.map_err(MailError::before_sending)?;
    let outcome = async {
        let read = if let Outgoing::Reply { only, .. } = &what {
            // The reply draft already quotes the message it answers: the
            // owner's words go on top of that, as a forward's note does.
            let body = with_note(&ops.draft_body(&draft).await?, html);
            match only {
                Some(only) => {
                    ops.patch_draft(&draft, &only_patch(&body, only)).await?;
                }
                None => {
                    let patch = json!({"body": {"contentType": "HTML", "content": body}});
                    ops.patch_draft(&draft, &patch).await?;
                }
            }
            let read = ops.draft_recipients(&draft).await;
            if let Some(only) = only {
                let read = read?;
                if let Some(why) = recipients_refusal(&read, only) {
                    return Err(MailError::InvalidInput(why));
                }
                Some(read)
            } else {
                read.ok()
            }
        } else {
            created
        };
        let sent = read.as_ref().and_then(|read| draft_receipt(read, &draft));
        for file in files {
            ops.add_file(&draft, file).await?;
        }
        let listed = ops.draft_attachments(&draft).await?;
        if let Some(why) = out_files_refusal(&listed, files) {
            return Err(MailError::InvalidInput(why));
        }
        Ok(sent)
    }
    .await;
    deliver(ops, &draft, outcome).await
}

impl DraftFiles for OutlookProvider {
    async fn create_draft(&self, message: &Value) -> Result<Value, MailError> {
        let resp = send_with_retry(
            self.request(reqwest::Method::POST, &format!("{GRAPH}/me/messages"))
                .json(message),
        )
        .await?;
        if !resp.status().is_success() {
            return Err(self.ok_or_err(resp).await.unwrap_err());
        }
        Ok(resp.json::<Value>().await?)
    }

    async fn create_reply_all(&self, message_id: &str) -> Result<String, MailError> {
        let resp = send_with_retry(
            self.request(
                reqwest::Method::POST,
                &format!(
                    "{GRAPH}/me/messages/{}/createReplyAll",
                    urlencode(message_id)
                ),
            )
            .json(&json!({})),
        )
        .await?;
        if !resp.status().is_success() {
            return Err(self.ok_or_err(resp).await.unwrap_err());
        }
        let draft = resp.json::<Value>().await.map_err(MailError::from)?;
        draft["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .ok_or_else(|| MailError::ParseError("createReplyAll returned no draft id".into()))
    }

    async fn add_file(&self, draft: &str, file: &OutFile) -> Result<(), MailError> {
        use base64::Engine as _;
        let attachments = format!("{GRAPH}/me/messages/{}/attachments", urlencode(draft));
        if file.bytes.len() <= INLINE_FILE_BYTES {
            let resp = send_with_retry(self.request(reqwest::Method::POST, &attachments).json(
                &json!({
                    "@odata.type": "#microsoft.graph.fileAttachment",
                    "name": file.name,
                    "contentType": file.mime_type,
                    "contentBytes": base64::engine::general_purpose::STANDARD.encode(&file.bytes),
                }),
            ))
            .await?;
            return self.ok_or_err(resp).await;
        }
        let resp = send_with_retry(
            self.request(
                reqwest::Method::POST,
                &format!("{attachments}/createUploadSession"),
            )
            .json(&json!({"AttachmentItem": {
                "attachmentType": "file",
                "name": file.name,
                "size": file.bytes.len(),
                "contentType": file.mime_type,
            }})),
        )
        .await?;
        if !resp.status().is_success() {
            return Err(self.ok_or_err(resp).await.unwrap_err());
        }
        let session = resp.json::<Value>().await.map_err(MailError::from)?;
        let url = session["uploadUrl"]
            .as_str()
            .filter(|u| u.starts_with("https://"))
            .ok_or_else(|| MailError::ParseError("the upload session has no URL".into()))?
            .to_string();
        let total = file.bytes.len();
        // The upload URL carries its own authorization; the account's token
        // is not sent to it.
        for (i, chunk) in file.bytes.chunks(UPLOAD_CHUNK_BYTES).enumerate() {
            let start = i * UPLOAD_CHUNK_BYTES;
            let resp = send_with_retry(
                self.client
                    .put(&url)
                    .header(reqwest::header::CONTENT_LENGTH, chunk.len())
                    .header(
                        reqwest::header::CONTENT_RANGE,
                        format!("bytes {start}-{}/{total}", start + chunk.len() - 1),
                    )
                    .body(chunk.to_vec()),
            )
            .await?;
            self.ok_or_err(resp).await?;
        }
        Ok(())
    }
}

impl DraftForward for OutlookProvider {
    async fn create_forward(&self, message_id: &str) -> Result<String, MailError> {
        let resp = send_with_retry(
            self.request(
                reqwest::Method::POST,
                &format!(
                    "{GRAPH}/me/messages/{}/createForward",
                    urlencode(message_id)
                ),
            )
            .json(&json!({})),
        )
        .await?;
        if !resp.status().is_success() {
            return Err(self.ok_or_err(resp).await.unwrap_err());
        }
        let draft = resp.json::<Value>().await.map_err(MailError::from)?;
        draft["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .ok_or_else(|| MailError::ParseError("createForward returned no draft id".into()))
    }

    async fn draft_attachments(&self, draft: &str) -> Result<Vec<Value>, MailError> {
        let url = format!(
            "{GRAPH}/me/messages/{}/attachments?$select=id,name,isInline,size",
            urlencode(draft)
        );
        message_pages(url, |url| async move { self.get_json(&url).await }).await
    }

    async fn delete_attachment(&self, draft: &str, attachment: &str) -> Result<(), MailError> {
        let resp = send_with_retry(self.request(
            reqwest::Method::DELETE,
            &format!(
                "{GRAPH}/me/messages/{}/attachments/{}",
                urlencode(draft),
                urlencode(attachment)
            ),
        ))
        .await?;
        self.ok_or_err(resp).await
    }

    async fn draft_body(&self, draft: &str) -> Result<String, MailError> {
        let read = self
            .get_json(&format!(
                "{GRAPH}/me/messages/{}?$select=body",
                urlencode(draft)
            ))
            .await?;
        match (
            read["body"]["contentType"].as_str(),
            read["body"]["content"].as_str(),
        ) {
            (Some(kind), Some(content)) if kind.eq_ignore_ascii_case("html") => {
                Ok(content.to_string())
            }
            (Some(_), Some(content)) => Ok(format!(
                "<div style=\"white-space:pre-wrap\">{}</div>",
                crate::forward::escape_html(content)
            )),
            _ => Err(MailError::ParseError(
                "the forward draft has no body".into(),
            )),
        }
    }
}

impl DraftReply for OutlookProvider {
    async fn create_reply(&self, message_id: &str) -> Result<String, MailError> {
        let resp = send_with_retry(
            self.request(
                reqwest::Method::POST,
                &format!("{GRAPH}/me/messages/{}/createReply", urlencode(message_id)),
            )
            .json(&json!({})),
        )
        .await?;
        if !resp.status().is_success() {
            return Err(self.ok_or_err(resp).await.unwrap_err());
        }
        let draft = resp.json::<Value>().await.map_err(MailError::from)?;
        draft["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .ok_or_else(|| MailError::ParseError("createReply returned no draft id".into()))
    }

    async fn patch_draft(&self, draft: &str, patch: &Value) -> Result<(), MailError> {
        let resp = send_with_retry(
            self.request(
                reqwest::Method::PATCH,
                &format!("{GRAPH}/me/messages/{}", urlencode(draft)),
            )
            .json(patch),
        )
        .await?;
        self.ok_or_err(resp).await
    }

    async fn draft_recipients(&self, draft: &str) -> Result<Value, MailError> {
        self.get_json(&format!(
            "{GRAPH}/me/messages/{}?$select=conversationId,toRecipients,ccRecipients,bccRecipients",
            urlencode(draft)
        ))
        .await
    }

    async fn send_draft(&self, draft: &str) -> Result<(), MailError> {
        let resp = crate::http::send_delivery(self.send_draft_request(draft)).await?;
        self.ok_or_err(resp).await
    }

    async fn delete_draft(&self, draft: &str) -> Result<(), MailError> {
        let resp = send_with_retry(self.request(
            reqwest::Method::DELETE,
            &format!("{GRAPH}/me/messages/{}", urlencode(draft)),
        ))
        .await?;
        self.ok_or_err(resp).await
    }
}

impl OutlookProvider {
    pub fn new(access_token: String) -> Self {
        Self {
            access_token,
            client: crate::http::client(),
            immutable_ids: false,
            #[cfg(test)]
            scripted_reads: None,
            #[cfg(test)]
            scripted_mailbox: None,
        }
    }

    /// Opt this mail client into Graph immutable ids for every request it
    /// makes, including pagination, moves and restores. New clients retain
    /// Graph's default ids. Callers must use the same mode across a ledger's
    /// reads and writes; no unified tool enables it by default.
    pub fn with_immutable_ids(mut self) -> Self {
        self.immutable_ids = true;
        self
    }

    fn request(&self, method: reqwest::Method, url: &str) -> reqwest::RequestBuilder {
        self.with_id_mode(self.client.request(method, url))
    }

    /// [`Self::request`] over the client that never repeats a delivery. The
    /// id mode is the provider's, not the client's: a draft made in one mode
    /// is not found by a send in the other (review of #1218).
    fn delivery_request(&self, url: &str) -> reqwest::RequestBuilder {
        self.with_id_mode(crate::http::delivery().post(url))
    }

    fn with_id_mode(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let request = request.bearer_auth(&self.access_token);
        if self.immutable_ids {
            request.header("Prefer", "IdType=\"ImmutableId\"")
        } else {
            request
        }
    }

    async fn get_json(&self, url: &str) -> Result<Value, MailError> {
        #[cfg(test)]
        if let Some(mailbox) = &self.scripted_mailbox {
            return mailbox.lock().unwrap().get(url);
        }
        // Inject only the I/O boundary so tests exercise the real provider
        // methods, including their decision to follow subsequent pages.
        #[cfg(test)]
        if let Some(script) = &self.scripted_reads {
            let mut script = script.lock().unwrap();
            script.urls.push(url.to_owned());
            return script.pages.pop_front().expect("unexpected Graph request");
        }
        let resp = send_with_retry(
            self.request(reqwest::Method::GET, url)
                // Required whenever $search is used; harmless otherwise.
                .header("ConsistencyLevel", "eventual"),
        )
        .await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            return Err(MailError::ApiError {
                status,
                message: super::auth::humanize_aadsts(&body),
            });
        }
        resp.json::<Value>().await.map_err(MailError::from)
    }

    /// Free-text search across the mailbox, KQL-ish: bare words, or
    /// `from:alice@x.com`, `subject:invoice`, `received>=2026-08-01`.
    ///
    /// Graph forbids `$orderby` with `$search`, so results come back in
    /// relevance order and are sorted here by date instead.
    pub async fn search(&self, query: &str, max_results: u32) -> Result<Vec<Email>, MailError> {
        let top = max_results.clamp(1, 100);
        let url = format!(
            "{GRAPH}/me/messages?$top={top}&$select={SELECT}&$search=%22{}%22",
            urlencode(query)
        );
        let json = self.get_json(&url).await?;
        let mut emails: Vec<Email> = json["value"]
            .as_array()
            .map(|arr| arr.iter().map(parse_outlook_message).collect())
            .unwrap_or_default();
        emails.sort_by_key(|e| std::cmp::Reverse(e.received_instant()));
        Ok(emails)
    }

    /// Most recent **inbox** messages, newest first. Scoped to the inbox
    /// folder because `/me/messages` spans every folder — Deleted Items,
    /// Sent, Drafts — and "what just came in" answered with the user's own
    /// sent replies and trashed mail reads as correct while being wrong.
    /// `$orderby` is legal here precisely because there is no `$filter` or
    /// `$search` beside it.
    pub async fn recent(&self, max_results: u32) -> Result<Vec<Email>, MailError> {
        let top = max_results.clamp(1, 100);
        let url = format!(
            "{GRAPH}/me/mailFolders/inbox/messages?$top={top}&$select={SELECT}&$orderby=receivedDateTime%20desc"
        );
        let json = self.get_json(&url).await?;
        Ok(json["value"]
            .as_array()
            .map(|arr| arr.iter().map(parse_outlook_message).collect())
            .unwrap_or_default())
    }

    /// Recent inbox conversation IDs only. Filter dates locally so missing
    /// or malformed arrivals remain visible to read_thread's fail-closed check.
    pub async fn rule_thread_ids(
        &self,
        max_results: u32,
        since: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<String>, MailError> {
        Ok(self
            .rule_message_hits(max_results, since, true)
            .await?
            .into_iter()
            .map(|hit| hit.thread_id)
            .collect())
    }

    pub async fn rule_test_hits(
        &self,
        since: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<crate::rules::RuleMessageHit>, MailError> {
        self.rule_message_hits(u32::MAX, since, false).await
    }

    async fn rule_message_hits(
        &self,
        max_results: u32,
        since: chrono::DateTime<chrono::Utc>,
        inbox_only: bool,
    ) -> Result<Vec<crate::rules::RuleMessageHit>, MailError> {
        let mut hits = Vec::new();
        let mut seen = 0;
        let scope = if inbox_only {
            "me/mailFolders/inbox/messages"
        } else {
            "me/messages"
        };
        let mut url = format!("{GRAPH}/{scope}?$top={}&$select=id,conversationId,receivedDateTime&$orderby=receivedDateTime%20desc", max_results.clamp(1, 100));
        let mut pages = std::collections::BTreeSet::new();
        while seen < max_results {
            crate::rules::check_rule_page(pages.len())?;
            validate_page_url(&url, &mut pages)?;
            let page = self.get_json(&url).await?;
            let messages = page["value"].as_array().ok_or_else(|| {
                MailError::ParseError("Graph message page has no value array".into())
            })?;
            let mut all_older = !messages.is_empty();
            for message in messages.iter().take((max_results - seen) as usize) {
                seen += 1;
                let arrival = message["receivedDateTime"]
                    .as_str()
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok());
                if arrival.is_none_or(|at| at >= since) {
                    all_older = false;
                    let id = message["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| MailError::ParseError("rule message has no id".into()))?;
                    let thread = message["conversationId"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            MailError::ParseError("rule message has no conversation id".into())
                        })?;
                    hits.push(crate::rules::RuleMessageHit {
                        id: id.into(),
                        thread_id: thread.into(),
                    });
                }
            }
            let next = next_page(&page)?;
            if all_older {
                break;
            }
            match next {
                Some(next) => url = next,
                None => break,
            }
        }
        Ok(hits)
    }

    /// Inbox identity is account-local; compare it to the fresh message read.
    pub async fn rule_inbox_id(&self) -> Result<String, MailError> {
        self.get_json(&format!("{GRAPH}/me/mailFolders/inbox?$select=id"))
            .await?["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| MailError::ParseError("inbox folder has no id".into()))
    }
    pub async fn rule_test_message(
        &self,
        id: &str,
        inbox: &str,
    ) -> Result<(Email, Option<bool>), MailError> {
        let raw = self
            .get_json(&format!(
                "{GRAPH}/me/messages/{}?$select={SELECT}",
                urlencode(id)
            ))
            .await?;
        let in_inbox = raw["parentFolderId"].as_str().map(|folder| folder == inbox);
        Ok((parse_outlook_message(&raw), in_inbox))
    }

    /// Walk the whole mailbox backwards in time, newest first, stopping once
    /// messages are older than `since` (RFC 3339).
    ///
    /// This is the corpus path, and it is a different shape from
    /// [`Self::search`] for two reasons Graph forces. `search` caps at 100 with
    /// no cursor at all, so it cannot reach a year; and `$search` forbids
    /// `$orderby`, so it cannot walk time in order. What works is `$orderby`
    /// **alone** — no `$filter` beside it, the same constraint `recent`
    /// documents — plus following `@odata.nextLink`, which
    /// `graph_calendar.rs` already does for `calendarView`.
    ///
    /// `/me/messages` rather than `/me/mailFolders/inbox/messages`: a corpus
    /// wants filed and sent mail too. Sent is the load-bearing part — whether
    /// a thread ever got a reply is only answerable if the replies are in the
    /// data, and "which requests did I never answer" is the question this
    /// corpus exists to ask.
    ///
    /// Envelope and preview only, never bodies. A year of full bodies is a
    /// second copy of the mailbox for an analysis that does not need one, and
    /// the bodies of any thread that turns out to matter can be fetched by id
    /// afterwards.
    ///
    /// `on_batch` is called per page so the caller can stream to disk instead
    /// of holding a year of mail in memory.
    pub async fn page_since<F>(&self, since: &str, on_batch: F) -> Result<usize, MailError>
    where
        F: FnMut(&[Email]) -> Result<(), MailError>,
    {
        corpus_since(
            since,
            on_batch,
            |url| async move { self.get_json(&url).await },
        )
        .await
    }

    pub async fn get_message(&self, message_id: &str) -> Result<Email, MailError> {
        let url = format!(
            "{GRAPH}/me/messages/{}?$select={SELECT}",
            urlencode(message_id)
        );
        Ok(parse_outlook_message(&self.get_json(&url).await?))
    }

    pub(crate) async fn sign_in(
        &self,
        q: &crate::signin::Query,
    ) -> Result<Vec<crate::signin::Message>, MailError> {
        use crate::signin::{incomplete, MAX};
        let since = chrono::DateTime::from_timestamp(q.since, 0)
            .ok_or_else(incomplete)?
            .to_rfc3339();
        let filter = urlencode(&format!(
            "receivedDateTime ge {since} and from/emailAddress/address eq '{}'",
            q.from.replace('\'', "''")
        ));
        let mut url = format!("{GRAPH}/me/messages?$filter={filter}&$select={SELECT}&$top={MAX}");
        let mut seen = std::collections::BTreeSet::new();
        let mut messages = Vec::new();
        let mut count = 0;
        loop {
            validate_page_url(&url, &mut seen)?;
            if seen.len() > MAX {
                return Err(incomplete());
            }
            let page = self.get_json(&url).await?;
            for raw in page["value"].as_array().ok_or_else(incomplete)? {
                count += 1;
                if count > MAX {
                    return Err(incomplete());
                }
                let m = parse_outlook_message(raw);
                if let Some(row) = q.candidate(m, crate::accounts::Provider::Outlook)? {
                    messages.push(row)
                }
            }
            let Some(next) = next_page(&page)? else { break };
            url = next;
        }
        Ok(messages)
    }

    pub(crate) async fn arrivals(
        &self,
        thread: &str,
        owner: &str,
        after: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<crate::arrival::Arrival>, MailError> {
        let filter = format!("conversationId eq '{}'", thread.replace('\'', "''"));
        // PidTagMessageClass distinguishes Exchange out-of-office templates.
        let url = format!("{GRAPH}/me/messages?$filter={}&$select=id,conversationId,from,isDraft,receivedDateTime,internetMessageHeaders&$expand=singleValueExtendedProperties($filter=id%20eq%20'String%200x001A')&$top=100",urlencode(&filter));
        let messages = message_pages(url, |url| async move { self.get_json(&url).await }).await?;
        crate::arrival::arrivals(&messages, thread, owner, after, parse_outlook_message)
    }

    /// A conversation. Graph has no thread resource — a "thread" is every
    /// message sharing a `conversationId`, which is a filter query.
    pub async fn get_thread(&self, conversation_id: &str) -> Result<Vec<Email>, MailError> {
        let filter = format!(
            "conversationId eq '{}'",
            conversation_id.replace('\'', "''")
        );
        let url = format!(
            "{GRAPH}/me/messages?$filter={}&$select={SELECT}&$top=100",
            urlencode(&filter)
        );
        let messages = message_pages(url, |url| async move { self.get_json(&url).await }).await?;
        let mut emails: Vec<Email> = messages.iter().map(parse_outlook_message).collect();
        // Oldest first, so a thread reads top to bottom.
        emails.sort_by_key(Email::received_instant);
        Ok(emails)
    }

    /// Fill `attachments` on every message Graph says has any, one listing
    /// per such message. Not part of `get_thread`: triage, rules and replies
    /// read threads too and need no listing, so only the readers that show
    /// or fetch attachments pay for it.
    pub async fn list_attachments(&self, emails: &mut [Email]) -> Result<(), MailError> {
        for email in emails.iter_mut().filter(|e| e.has_attachments) {
            let url = format!(
                "{GRAPH}/me/messages/{}/attachments?$select=id,name,contentType,size,isInline",
                urlencode(&email.provider_id)
            );
            let listed = message_pages(url, |url| async move { self.get_json(&url).await }).await?;
            email.attachments = attachments_of(&listed);
        }
        Ok(())
    }

    /// The pictures of one message that its body shows by `Content-ID`,
    /// for the ids in `wanted`. Graph's listing carries no `contentId` (it
    /// is a file attachment's property, not every attachment's), so the
    /// inline image files are listed and each is read whole, at most
    /// `max_count` of them and none Graph sizes over `max_each`; the ones
    /// the body does not name are dropped. Asked whatever `hasAttachments`
    /// says: Graph leaves a message of inline pictures alone out of it.
    /// One that would take the pictures kept past `max_total` is dropped,
    /// and every one still to read when `ends` passes is left out; what
    /// was read by then stands.
    pub async fn inline_pictures(
        &self,
        message_id: &str,
        wanted: &[String],
        max_each: usize,
        max_total: usize,
        max_count: usize,
        ends: tokio::time::Instant,
    ) -> Result<Vec<crate::pdf::Inside>, MailError> {
        use base64::Engine as _;
        let url = format!(
            "{GRAPH}/me/messages/{}/attachments?$select=id,name,contentType,size,isInline",
            urlencode(message_id)
        );
        let listed = message_pages(url, |url| async move { self.get_json(&url).await }).await?;
        let mut out: Vec<crate::pdf::Inside> = Vec::new();
        let mut held = 0usize;
        for id in inline_image_ids(&listed, max_each)
            .into_iter()
            .take(max_count)
        {
            if out.len() == wanted.len() || held >= max_total {
                break;
            }
            let url = format!(
                "{GRAPH}/me/messages/{}/attachments/{}",
                urlencode(message_id),
                urlencode(&id)
            );
            let json = match tokio::time::timeout_at(ends, self.get_json(&url)).await {
                Err(_) => break,
                Ok(Err(_)) => continue,
                Ok(Ok(json)) => json,
            };
            let Some(content_id) = json["contentId"].as_str().and_then(crate::pdf::content_id)
            else {
                continue;
            };
            if !wanted.contains(&content_id) || out.iter().any(|p| p.content_id == content_id) {
                continue;
            }
            let Some(bytes) = json["contentBytes"].as_str().and_then(|data| {
                base64::engine::general_purpose::STANDARD
                    .decode(data.trim())
                    .ok()
            }) else {
                continue;
            };
            if bytes.len() <= max_each.min(max_total - held) {
                held += bytes.len();
                out.push(crate::pdf::Inside {
                    content_id,
                    mime_type: json["contentType"]
                        .as_str()
                        .unwrap_or_default()
                        .to_ascii_lowercase(),
                    bytes,
                });
            }
        }
        Ok(out)
    }

    /// Fill `attachments` and `pictures` on the messages `wanted` names,
    /// one listing each. For the owner's reader, which shows a message's
    /// pictures: asked whatever `hasAttachments` says, since Graph leaves
    /// it false for a message that has inline pictures alone. A message
    /// not asked about keeps what it had, which from a thread read is
    /// nothing.
    pub async fn list_files(&self, emails: &mut [Email], wanted: FilesOf) -> Result<(), MailError> {
        let mut counted = 0usize;
        for (place, email) in emails.iter_mut().enumerate() {
            match wanted {
                FilesOf::Thread => {}
                FilesOf::Message(only) if only == place => {}
                FilesOf::Message(_) => continue,
                // The number counts across the thread, oldest first, so
                // every message before the one that holds it is listed
                // and none after.
                FilesOf::Attachment(number) if counted >= number => break,
                FilesOf::Attachment(_) => {}
            }
            let url = format!(
                "{GRAPH}/me/messages/{}/attachments?$select=id,name,contentType,size,isInline",
                urlencode(&email.provider_id)
            );
            let listed = message_pages(url, |url| async move { self.get_json(&url).await }).await?;
            // Numbered only where the thread read numbers them
            // (`list_attachments` asks a message that says it has
            // attachments and no other), so a number means the same file
            // on the page, in the prose and to `mail_attachment_get`. A
            // message's pictures are listed either way: Graph says "no
            // attachments" of a message whose only ones are inline.
            email.attachments = match email.has_attachments {
                true => attachments_of(&listed),
                false => Vec::new(),
            };
            email.pictures = pictures_of(&listed);
            counted += email.attachments.len();
        }
        Ok(())
    }

    /// One attachment's bytes: a file's `contentBytes`, or an attached
    /// email's MIME source through `$value`. A link has none.
    pub async fn attachment_bytes(
        &self,
        message_id: &str,
        attachment: &Attachment,
    ) -> Result<Vec<u8>, MailError> {
        use base64::Engine as _;
        let url = format!(
            "{GRAPH}/me/messages/{}/attachments/{}",
            urlencode(message_id),
            urlencode(&attachment.handle)
        );
        match attachment.kind {
            AttachmentKind::File => {
                let json = self.get_json(&url).await?;
                let data = json["contentBytes"].as_str().ok_or_else(|| {
                    MailError::ParseError("attachment has no contentBytes".into())
                })?;
                base64::engine::general_purpose::STANDARD
                    .decode(data.trim())
                    .map_err(|e| MailError::ParseError(format!("attachment did not decode: {e}")))
            }
            AttachmentKind::Message => {
                let resp =
                    send_with_retry(self.request(reqwest::Method::GET, &format!("{url}/$value")))
                        .await?;
                if !resp.status().is_success() {
                    let status = resp.status().as_u16();
                    let body = resp.text().await.unwrap_or_default();
                    return Err(MailError::ApiError {
                        status,
                        message: super::auth::humanize_aadsts(&body),
                    });
                }
                Ok(resp.bytes().await?.to_vec())
            }
            AttachmentKind::Link => Err(MailError::InvalidInput(format!(
                "`{}` is a link to a file kept in OneDrive or SharePoint, not a file in the \
                 message; it cannot be fetched here",
                attachment.name
            ))),
            AttachmentKind::Unknown => Err(MailError::InvalidInput(format!(
                "`{}` is an attachment of a kind mecha cannot fetch",
                attachment.name
            ))),
        }
    }

    /// Send a new message. `body` is HTML.
    pub async fn send_email(
        &self,
        to: &str,
        subject: &str,
        body: &str,
        cc: Option<&str>,
        bcc: Option<&str>,
    ) -> Result<(), MailError> {
        // The reminder and invitation callers have no reply wait. Keep
        // their single POST and avoid requiring draft access for them.
        let message = outgoing_message(to, subject, body, cc, bcc);
        let resp = crate::http::send_delivery(self.send_mail_request(message)).await?;
        self.ok_or_err(resp).await
    }

    fn send_draft_request(&self, draft: &str) -> reqwest::RequestBuilder {
        self.delivery_request(&format!("{GRAPH}/me/messages/{}/send", urlencode(draft)))
            .header(reqwest::header::CONTENT_LENGTH, "0")
    }

    fn send_mail_request(&self, message: Value) -> reqwest::RequestBuilder {
        self.delivery_request(&format!("{GRAPH}/me/sendMail"))
            .json(&json!({"message":message,"saveToSentItems":true}))
    }

    /// Reply to a message, in its conversation. Graph sets `In-Reply-To`,
    /// `References`, and `conversationId` itself — which is the whole reason
    /// this is a separate operation from [`Self::send_email`].
    /// `only`: address exactly these recipients and nobody else, whatever
    /// Graph would have chosen. That is the message's `replyTo` for a held
    /// reply that follows one, and never for a rule's reply to one sender.
    /// It goes through a draft whose recipients are replaced and read back
    /// before it is sent ([`reply_to_only`]).
    pub async fn reply(
        &self,
        message_id: &str,
        body: &str,
        reply_all: bool,
        only: Option<&Exactly>,
    ) -> Result<(), MailError> {
        if let Some(only) = only {
            if reply_all {
                return Err(MailError::InvalidInput(
                    "a reply to named recipients cannot be reply-all".into(),
                ));
            }
            return reply_to_only(self, message_id, body, only).await;
        }
        let verb = if reply_all { "replyAll" } else { "reply" };
        let resp = crate::http::send_delivery(
            self.delivery_request(&format!(
                "{GRAPH}/me/messages/{}/{verb}",
                urlencode(message_id)
            ))
            .json(&reply_body(body)),
        )
        .await?;
        self.ok_or_err(resp).await
    }

    /// A new message that carries files ([`send_with_files`]).
    pub async fn send_email_with_files(
        &self,
        to: &str,
        subject: &str,
        body: &str,
        cc: Option<&str>,
        bcc: Option<&str>,
        files: &[OutFile],
    ) -> Result<Option<crate::types::SentMail>, MailError> {
        let message = outgoing_message(to, subject, body, cc, bcc);
        send_with_files(self, Outgoing::New(message), body, files).await
    }

    /// A reply that carries files, in the message's conversation and
    /// addressed as [`Self::reply`] would address it ([`send_with_files`]).
    pub async fn reply_with_files(
        &self,
        message_id: &str,
        body: &str,
        reply_all: bool,
        only: Option<&Exactly>,
        files: &[OutFile],
    ) -> Result<Option<crate::types::SentMail>, MailError> {
        if only.is_some() && reply_all {
            return Err(MailError::InvalidInput(
                "a reply to named recipients cannot be reply-all".into(),
            ));
        }
        let what = Outgoing::Reply {
            message_id,
            reply_all,
            only,
        };
        send_with_files(self, what, body, files).await
    }

    /// Forward a message natively, its attachments carried by Graph rather
    /// than through mecha, to exactly `to`, with exactly the attachments
    /// named in `keep` ([`forward_to`]).
    pub async fn forward(
        &self,
        message_id: &str,
        to: &[String],
        note_html: &str,
        keep: &[String],
    ) -> Result<(), MailError> {
        forward_to(self, message_id, to, note_html, keep).await
    }

    /// The signed-in account's address.
    ///
    /// `GET /me` needs `User.Read`, which this crate deliberately does not
    /// request — mail and calendar do not need to read your directory
    /// profile, and asking for a scope you do not need is a consent prompt
    /// (and, in a managed tenant, possibly an admin approval) bought for
    /// nothing. So try it, and fall back to reading the From address off a
    /// message in Sent Items, which `Mail.Read` already covers.
    pub async fn profile_address(&self) -> Result<String, MailError> {
        if let Ok(json) = self
            .get_json(&format!("{GRAPH}/me?$select=mail,userPrincipalName"))
            .await
        {
            if let Some(addr) = json["mail"]
                .as_str()
                .or_else(|| json["userPrincipalName"].as_str())
            {
                return Ok(addr.to_string());
            }
        }

        let json = self
            .get_json(&format!(
                "{GRAPH}/me/mailFolders/sentitems/messages?$top=1&$select=from"
            ))
            .await?;
        json["value"][0]["from"]["emailAddress"]["address"]
            .as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| {
                MailError::ParseError(
                    "could not determine the account address (no User.Read scope, and \
                     Sent Items is empty)"
                        .into(),
                )
            })
    }

    // ── triage ────────────────────────────────────────────────────────────
    //
    // The asymmetry with Gmail lives here and cannot be abstracted away.
    // Gmail applies a label change to a whole thread in one call; **Graph has
    // no thread resource at all** — a conversation is every message sharing a
    // `conversationId`, which is a filter query (see `get_thread`). So every
    // verb below is: resolve the conversation to message ids, then act on
    // each.
    //
    // Two consequences worth stating rather than discovering. It is N+1
    // requests where Gmail is one. And it is **not atomic**: a failure
    // halfway leaves some messages moved and some not. The verbs therefore
    // report how many they touched and fail only if *every* message failed —
    // the same convention a fan-out read already uses, for the same reason.
    // A partly-archived conversation is visibly odd; a silently-half-archived
    // one reported as success is the failure that costs trust.

    /// The message ids in a conversation, optionally restricted to a source
    /// folder. Ids only — these verbs never need the bodies. An empty source
    /// folder returns zero ids; an absent whole conversation remains a 404.
    async fn conversation_message_ids(
        &self,
        conversation_id: &str,
        source_folder: Option<&str>,
    ) -> Result<Vec<String>, MailError> {
        let filter = format!(
            "conversationId eq '{}'",
            conversation_id.replace('\'', "''")
        );
        let collection = source_folder.map_or_else(
            || "me/messages".to_owned(),
            |folder| format!("me/mailFolders/{folder}/messages"),
        );
        let url = format!(
            "{GRAPH}/{collection}?$filter={}&$select=id&$top=100",
            urlencode(&filter)
        );
        let messages = message_pages(url, |url| async move { self.get_json(&url).await }).await?;
        let ids: Vec<String> = messages
            .iter()
            .map(|m| {
                m["id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| MailError::ParseError("conversation message has no id".into()))
            })
            .collect::<Result<_, _>>()?;
        if ids.is_empty() {
            if source_folder.is_some() {
                // Empty Inbox is a no-op only if the conversation exists.
                // This is an existence probe, never a source of move ids;
                // one result suffices, so do not follow its nextLink.
                let url = format!(
                    "{GRAPH}/me/messages?$filter={}&$select=id&$top=1",
                    urlencode(&filter)
                );
                let page = self.get_json(&url).await?;
                let messages = page["value"].as_array().ok_or_else(|| {
                    MailError::ParseError("Graph message page has no value array".into())
                })?;
                if let Some(message) = messages.first() {
                    message["id"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        .ok_or_else(|| {
                            MailError::ParseError("conversation message has no id".into())
                        })?;
                    return Ok(ids);
                }
            }
            return Err(MailError::ApiError {
                status: 404,
                message: format!("no messages in conversation {conversation_id}"),
            });
        }
        Ok(ids)
    }

    /// Apply an operation to the conversation's messages in the given scope,
    /// tolerating partial failure. Errors if every attempted operation failed,
    /// with the first real error; an empty source folder returns zero counts.
    async fn for_each_message<'a, F, Fut>(
        &'a self,
        conversation_id: &str,
        source_folder: Option<&str>,
        op: F,
    ) -> Result<MutationOutcome, MailError>
    where
        F: Fn(&'a Self, String) -> Fut,
        Fut: std::future::Future<Output = Result<(), MailError>>,
    {
        let ids = self
            .conversation_message_ids(conversation_id, source_folder)
            .await?;
        let total = ids.len();
        let mut first_err = None;
        let mut failure_kind: Option<MutationFailureKind> = None;
        let mut ok = 0usize;
        for id in ids {
            match op(self, id).await {
                Ok(()) => ok += 1,
                Err(e) => {
                    let kind = MutationFailureKind::of(&e);
                    let combined = failure_kind.map_or(kind, |previous| previous.combine(kind));
                    if first_err.is_none() || failure_kind != Some(combined) {
                        first_err = Some(e);
                    }
                    failure_kind = Some(combined);
                }
            }
        }
        match (ok, first_err) {
            (0, Some(e)) => Err(e),
            _ => {
                if ok < total {
                    tracing::warn!(
                        conversation = conversation_id,
                        touched = ok,
                        total,
                        "triage applied to part of the conversation"
                    );
                }
                Ok(MutationOutcome {
                    moved: ok,
                    failed: total - ok,
                    failure_kind,
                })
            }
        }
    }

    /// Move one message to a well-known folder.
    pub async fn move_message(&self, message_id: &str, folder: &str) -> Result<(), MailError> {
        self.mutate_message(self.move_message_request(message_id, folder))
            .await
    }

    /// Restore only the exact immutable message still in its source folder.
    /// Like P0's structured restore, nothing left in the source is success.
    pub async fn restore_rule_message(&self, id: &str, source: &str) -> Result<(), MailError> {
        let folder = self
            .get_json(&format!("{GRAPH}/me/mailFolders/{source}?$select=id"))
            .await?;
        let source_id = folder["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| MailError::ParseError("restore source folder has no id".into()))?;
        let message = self
            .get_json(&format!(
                "{GRAPH}/me/messages/{}?$select=id,parentFolderId",
                urlencode(id)
            ))
            .await?;
        if message["id"].as_str() != Some(id) {
            return Err(MailError::ParseError(
                "restore read returned a different message id".into(),
            ));
        }
        let current = message["parentFolderId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| MailError::ParseError("restore read has unknown folder".into()))?;
        if current != source_id {
            return Ok(());
        }
        self.move_message(id, "inbox").await
    }

    /// Patch exactly the authorized message, retaining immutable-ID preference.
    pub async fn set_message_read(&self, id: &str, read: bool) -> Result<(), MailError> {
        self.mutate_message(
            self.request(
                reqwest::Method::PATCH,
                &format!("{GRAPH}/me/messages/{}", urlencode(id)),
            )
            .json(&json!({"isRead":read})),
        )
        .await
    }

    async fn mutate_message(&self, request: reqwest::RequestBuilder) -> Result<(), MailError> {
        #[cfg(test)]
        if let Some(mailbox) = &self.scripted_mailbox {
            return mailbox.lock().unwrap().mutate(request.build()?);
        }
        let resp = send_with_retry(request).await?;
        self.ok_or_err(resp).await
    }

    fn move_message_request(&self, message_id: &str, folder: &str) -> reqwest::RequestBuilder {
        self.request(
            reqwest::Method::POST,
            &format!("{GRAPH}/me/messages/{}/move", urlencode(message_id)),
        )
        .json(&json!({ "destinationId": folder }))
    }

    async fn restore_thread(
        &self,
        conversation_id: &str,
        source_folder: &str,
        own_address: Option<&str>,
    ) -> Result<RestoreOutcome, MailError> {
        restore_conversation(
            conversation_id,
            source_folder,
            own_address,
            |url| async move { self.get_json(&url).await },
            |id, folder| async move { self.move_message(&id, folder).await },
        )
        .await
    }

    /// Restore only this conversation's messages currently in Archive.
    /// Drafts go to Drafts, owner-authored mail to Sent Items, other mail to
    /// Inbox. Without the own address, non-drafts stay in place and are counted.
    pub async fn unarchive_thread(
        &self,
        conversation_id: &str,
        own_address: Option<&str>,
    ) -> Result<RestoreOutcome, MailError> {
        self.restore_thread(conversation_id, "archive", own_address)
            .await
    }

    /// Restore only this conversation's messages currently in Deleted Items,
    /// using the same destination and unknown-address rules as unarchive.
    pub async fn untrash_thread(
        &self,
        conversation_id: &str,
        own_address: Option<&str>,
    ) -> Result<RestoreOutcome, MailError> {
        self.restore_thread(conversation_id, "deleteditems", own_address)
            .await
    }

    /// Move only this conversation's Inbox messages to Archive, matching
    /// Gmail's removal of INBOX. Sent Items, Drafts and other folders stay put.
    /// Well-known folder names work regardless of the mailbox's language.
    pub async fn archive_thread(
        &self,
        conversation_id: &str,
    ) -> Result<MutationOutcome, MailError> {
        self.for_each_message(conversation_id, Some("inbox"), |s, id| async move {
            s.move_message(&id, "archive").await
        })
        .await
    }

    /// Move only this conversation's Inbox mail to Junk Email. Gmail applies
    /// SPAM thread-wide, but Graph moves would also sweep in sent copies and
    /// drafts. Use Inbox as the inbound scope; already-filed mail stays put.
    pub async fn spam_thread(&self, conversation_id: &str) -> Result<MutationOutcome, MailError> {
        self.for_each_message(conversation_id, Some("inbox"), |s, id| async move {
            s.move_message(&id, "junkemail").await
        })
        .await
    }

    /// Move the whole conversation to Deleted Items, including Sent Items
    /// and Drafts, matching Gmail's threads.trash (no draft exclusion).
    /// Recoverable; nothing here can permanently delete.
    pub async fn trash_thread(&self, conversation_id: &str) -> Result<MutationOutcome, MailError> {
        self.for_each_message(conversation_id, None, |s, id| async move {
            s.move_message(&id, "deleteditems").await
        })
        .await
    }

    /// Set read state across the conversation. A PATCH on the message rather
    /// than a move, so this is the one verb that leaves the message where it
    /// is.
    pub async fn set_thread_read(
        &self,
        conversation_id: &str,
        read: bool,
    ) -> Result<MutationOutcome, MailError> {
        self.for_each_message(conversation_id, None, move |s, id| async move {
            s.mutate_message(
                s.request(
                    reqwest::Method::PATCH,
                    &format!("{GRAPH}/me/messages/{}", urlencode(&id)),
                )
                .json(&json!({ "isRead": read })),
            )
            .await
        })
        .await
    }

    async fn ok_or_err(&self, resp: reqwest::Response) -> Result<(), MailError> {
        if resp.status().is_success() {
            return Ok(());
        }
        let status = resp.status().as_u16();
        let body = resp.text().await.unwrap_or_default();
        Err(MailError::ApiError {
            status,
            message: super::auth::humanize_aadsts(&body),
        })
    }
}

/// A missing account address supplies no evidence that any From is foreign.
/// Draft status alone suffices for Drafts; all other ambiguous cases stay put.
fn restore_destination(message: &Value, own_address: Option<&str>) -> Option<&'static str> {
    match message["isDraft"].as_bool()? {
        true => Some("drafts"),
        false => {
            let own = own_address.map(str::trim).filter(|s| !s.is_empty())?;
            let sender = message["from"]["emailAddress"]["address"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            Some(if sender.eq_ignore_ascii_case(own) {
                "sentitems"
            } else {
                "inbox"
            })
        }
    }
}

/// The injected I/O lets tests exercise the same scoped listing, pagination,
/// routing and accounting as the public restore verbs without a mailbox.
async fn restore_conversation<F, Fetch, M, Move>(
    conversation_id: &str,
    source_folder: &str,
    own_address: Option<&str>,
    fetch: F,
    mut move_message: M,
) -> Result<RestoreOutcome, MailError>
where
    F: FnMut(String) -> Fetch,
    Fetch: std::future::Future<Output = Result<Value, MailError>>,
    M: FnMut(String, &'static str) -> Move,
    Move: std::future::Future<Output = Result<(), MailError>>,
{
    let filter = format!(
        "conversationId eq '{}'",
        conversation_id.replace('\'', "''")
    );
    let url = format!(
        "{GRAPH}/me/mailFolders/{source_folder}/messages?$filter={}&$select=id,isDraft,from&$top=100",
        urlencode(&filter)
    );
    let messages = message_pages(url, fetch).await?;
    // Validate all ids before the first move, so a malformed later message
    // cannot leave an otherwise valid restore half applied.
    let plan: Vec<_> = messages
        .iter()
        .map(|message| {
            let id = message["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| MailError::ParseError("restore message has no id".into()))?;
            Ok((id.to_owned(), restore_destination(message, own_address)))
        })
        .collect::<Result<_, MailError>>()?;
    let mut outcome = RestoreOutcome::default();
    let mut first_error = None;
    for (id, destination) in plan {
        let Some(destination) = destination else {
            outcome.left_in_place += 1;
            continue;
        };
        match move_message(id, destination).await {
            Ok(()) => outcome.moved += 1,
            Err(error) => {
                outcome.failed += 1;
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    if let Some(error) = first_error {
        if outcome.moved == 0 {
            return Err(error);
        }
        tracing::warn!(conversation = conversation_id, source_folder, moved = outcome.moved,
            left_in_place = outcome.left_in_place, failed = outcome.failed, %error, "restore applied to part of the source folder");
    }
    Ok(outcome)
}

/// Validate before fetching: `get_json` attaches the account's bearer token.
fn validate_page_url(
    url: &str,
    seen: &mut std::collections::BTreeSet<String>,
) -> Result<(), MailError> {
    if !url.starts_with(&format!("{GRAPH}/")) || !seen.insert(url.to_owned()) {
        return Err(MailError::ParseError(
            "invalid or repeated Graph nextLink".into(),
        ));
    }
    Ok(())
}

fn next_page(page: &Value) -> Result<Option<String>, MailError> {
    match page.get("@odata.nextLink") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(next)) => Ok(Some(next.clone())),
        Some(_) => Err(MailError::ParseError("invalid Graph nextLink".into())),
    }
}

/// Stream corpus pages through the same link validation as thread reads.
async fn corpus_since<B, F, Fut>(
    since: &str,
    mut on_batch: B,
    mut fetch: F,
) -> Result<usize, MailError>
where
    B: FnMut(&[Email]) -> Result<(), MailError>,
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<Value, MailError>>,
{
    let cutoff = chrono::DateTime::parse_from_rfc3339(since)
        .map_err(|_| MailError::InvalidInput("invalid corpus cutoff timestamp".into()))?;
    const CORPUS_SELECT: &str = "id,conversationId,subject,bodyPreview,from,toRecipients,\
ccRecipients,receivedDateTime,isRead,isDraft,parentFolderId,hasAttachments,internetMessageHeaders";
    let mut url = format!(
        "{GRAPH}/me/messages?$top=100&$select={CORPUS_SELECT}&$orderby=receivedDateTime%20desc"
    );
    let mut total = 0usize;
    let mut seen = std::collections::BTreeSet::new();
    loop {
        validate_page_url(&url, &mut seen)?;
        let json = fetch(url).await?;
        let page: Vec<Email> = json["value"]
            .as_array()
            .ok_or_else(|| MailError::ParseError("Graph message page has no value array".into()))?
            .iter()
            .map(parse_outlook_message)
            .collect();
        // Newest first, so the first message older than the cutoff ends
        // the walk — everything after it is older still.
        let keep: Vec<Email> = page
            .iter()
            .take_while(|e| e.received_instant().is_some_and(|at| at >= cutoff))
            .cloned()
            .collect();
        let reached_cutoff = keep.len() < page.len();
        if !keep.is_empty() {
            total += keep.len();
            on_batch(&keep)?;
        }
        if reached_cutoff {
            break;
        }
        match next_page(&json)? {
            Some(next) => url = next,
            None => break,
        }
    }
    Ok(total)
}

/// Which of a thread's messages [`OutlookProvider::list_files`] asks
/// about. Each is a request, and a page that shows a thread's pictures
/// fetches them one by one: a fetch that listed the whole thread each time
/// cost a request per message per picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilesOf {
    /// Every message: the listing itself.
    Thread,
    /// One message, by its place in the thread from 0.
    Message(usize),
    /// The messages up to the one holding the attachment of this number,
    /// counted from 1 across the thread.
    Attachment(usize),
}

/// A listing's inline image files, which [`attachments_of`] leaves out:
/// the pictures the body shows. Sorted by id, so the same message read
/// twice counts them the same.
fn pictures_of(listed: &[Value]) -> Vec<Attachment> {
    let mut out: Vec<Attachment> = listed
        .iter()
        .filter(|a| {
            a["@odata.type"].as_str() == Some("#microsoft.graph.fileAttachment")
                && a["isInline"].as_bool() == Some(true)
        })
        .filter_map(|a| {
            let mime_type = a["contentType"].as_str()?.to_ascii_lowercase();
            mime_type.starts_with("image/").then_some(())?;
            Some(Attachment {
                name: a["name"].as_str().unwrap_or_default().to_string(),
                mime_type,
                size: a["size"].as_u64(),
                kind: AttachmentKind::File,
                handle: a["id"].as_str()?.to_string(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.handle.cmp(&b.handle));
    out
}

/// The ids of a listing's inline image files, none sized over `max_each`
/// (Graph's size counts the encoding too, so a picture near the cap may be
/// left out), sorted so the same message read twice asks the same ones.
fn inline_image_ids(listed: &[Value], max_each: usize) -> Vec<String> {
    let mut ids: Vec<String> = listed
        .iter()
        .filter(|a| {
            a["@odata.type"].as_str() == Some("#microsoft.graph.fileAttachment")
                && a["isInline"].as_bool() == Some(true)
                && a["contentType"]
                    .as_str()
                    .is_some_and(|t| t.to_ascii_lowercase().starts_with("image/"))
                && a["size"]
                    .as_u64()
                    .is_none_or(|size| size <= max_each as u64)
        })
        .filter_map(|a| a["id"].as_str().map(str::to_string))
        .collect();
    ids.sort();
    ids
}

/// A Graph attachment listing as attachments: an inline file (a logo the
/// body embeds) left out, as Gmail's reader leaves out the same thing, and
/// sorted by name then id, since Graph promises no order and the same
/// message read twice must number its attachments the same.
fn attachments_of(listed: &[Value]) -> Vec<Attachment> {
    let mut out: Vec<Attachment> = listed
        .iter()
        .filter_map(|a| {
            // An unknown or missing type is listed and never fetched,
            // rather than dropped: a message Graph says has attachments must
            // not read as having none.
            let kind = match a["@odata.type"].as_str() {
                Some("#microsoft.graph.fileAttachment") => AttachmentKind::File,
                Some("#microsoft.graph.itemAttachment") => AttachmentKind::Message,
                Some("#microsoft.graph.referenceAttachment") => AttachmentKind::Link,
                _ => AttachmentKind::Unknown,
            };
            if kind == AttachmentKind::File && a["isInline"].as_bool() == Some(true) {
                return None;
            }
            Some(Attachment {
                name: a["name"].as_str().unwrap_or_default().to_string(),
                mime_type: a["contentType"]
                    .as_str()
                    .unwrap_or("application/octet-stream")
                    .to_ascii_lowercase(),
                // A link's size is the link's, not the file's.
                size: matches!(kind, AttachmentKind::File | AttachmentKind::Message)
                    .then(|| a["size"].as_u64())
                    .flatten(),
                kind,
                handle: a["id"].as_str()?.to_string(),
            })
        })
        .collect();
    out.sort_by(|a, b| (a.name.to_lowercase(), &a.handle).cmp(&(b.name.to_lowercase(), &b.handle)));
    out
}

/// Follow every page before returning a thread or acting on it. A failed or
/// malformed later page must not masquerade as a complete, owner-free thread.
async fn message_pages<F, Fut>(mut url: String, mut fetch: F) -> Result<Vec<Value>, MailError>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<Value, MailError>>,
{
    let mut messages = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    loop {
        validate_page_url(&url, &mut seen)?;
        let page = fetch(url).await?;
        let values = page["value"]
            .as_array()
            .ok_or_else(|| MailError::ParseError("Graph message page has no value array".into()))?;
        messages.extend(values.iter().cloned());
        match next_page(&page)? {
            None => break,
            Some(next) => url = next,
        }
    }
    Ok(messages)
}

fn outgoing_message(
    to: &str,
    subject: &str,
    body: &str,
    cc: Option<&str>,
    bcc: Option<&str>,
) -> Value {
    let mut message = json!({
        "subject": subject,
        "body": {"contentType": "HTML", "content": body},
        "toRecipients": recipients(to),
    });
    if let Some(cc) = cc.filter(|s| !s.is_empty()) {
        message["ccRecipients"] = json!(recipients(cc));
    }
    if let Some(bcc) = bcc.filter(|s| !s.is_empty()) {
        message["bccRecipients"] = json!(recipients(bcc));
    }
    message
}

/// Split a comma-separated address list into Graph recipient objects. Every
/// recipient field goes through this — `to` as much as cc and bcc.
fn recipients(list: &str) -> Vec<Value> {
    list.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|addr| json!({"emailAddress": {"address": addr}}))
        .collect()
}

/// Where an Outlook message asks for replies: Graph's own `replyTo`, which
/// is what Graph's reply follows and comes back with every read that
/// selects it, empty when there is none. `internetMessageHeaders` carries
/// no completeness guarantee (`headers_complete` is `None` for that
/// reason), so reading the header would take "dropped" for "none", and a
/// held reply would answer the sender where Graph would not.
/// The header is the fallback only for a read that did not return the
/// property at all.
fn outlook_reply_to(msg: &Value, headers: Option<&[Value]>) -> Option<String> {
    match msg["replyTo"].as_array() {
        Some(list) => {
            let addresses: Vec<&str> = list
                .iter()
                .filter_map(|r| r["emailAddress"]["address"].as_str())
                .map(str::trim)
                .filter(|a| !a.is_empty())
                .collect();
            if addresses.len() == list.len() {
                (!addresses.is_empty()).then(|| addresses.join(", "))
            } else {
                // An entry with no address: say what came, so it reads as
                // a request the rule cannot follow, never as none.
                Some(
                    list.iter()
                        .map(|r| r["emailAddress"].to_string())
                        .collect::<Vec<_>>()
                        .join(", "),
                )
            }
        }
        None => first_header(headers, "reply-to"),
    }
}

pub(crate) fn parse_outlook_message(msg: &Value) -> Email {
    let provider_id = msg["id"].as_str().unwrap_or_default().to_string();

    let addr_list = |key: &str| -> Vec<String> {
        msg[key]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|r| r["emailAddress"]["address"].as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    };

    // Graph gives one body with a contentType; the text/HTML split that
    // `crate::text::clean_body` expects is reconstructed here.
    let content = msg["body"]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let is_html = msg["body"]["contentType"]
        .as_str()
        .is_some_and(|t| t.eq_ignore_ascii_case("html"));
    let (body_text, body_html) = if is_html {
        (String::new(), content)
    } else {
        (content, String::new())
    };

    let parsed_date = msg["receivedDateTime"]
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| {
            dt.with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
        });
    let date_known = Some(parsed_date.is_some());
    let date_received =
        parsed_date.unwrap_or_else(|| chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string());

    let headers = msg["internetMessageHeaders"].as_array().map(Vec::as_slice);

    Email {
        id: format!("outlook-{provider_id}"),
        provider: "outlook".to_string(),
        provider_id,
        thread_id: msg["conversationId"].as_str().map(|s| s.to_string()),
        message_id: msg["internetMessageId"].as_str().map(|s| s.to_string()),
        subject: msg["subject"].as_str().unwrap_or_default().to_string(),
        subject_is_raw: false,
        from_address: msg["from"]["emailAddress"]["address"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        sender_known: msg["from"]["emailAddress"]["address"]
            .as_str()
            .map(|s| !s.is_empty()),
        from_name: msg["from"]["emailAddress"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        to_addresses: addr_list("toRecipients"),
        cc_addresses: addr_list("ccRecipients"),
        bcc_addresses: addr_list("bccRecipients"),
        date_received,
        date_known,
        provider_arrival_at: msg["receivedDateTime"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|at| at.with_timezone(&chrono::Utc)),
        attachment_presence: msg["hasAttachments"].as_bool(),
        body_text,
        body_html,
        snippet: msg["bodyPreview"].as_str().unwrap_or_default().to_string(),
        // Graph has no labels; folders are a different concept and unused here.
        labels: Vec::new(),
        is_read: msg["isRead"].as_bool().unwrap_or(false),
        is_starred: msg["flag"]["flagStatus"].as_str() == Some("flagged"),
        has_attachments: msg["hasAttachments"].as_bool().unwrap_or(false),
        // Listed separately (`list_attachments`), and only where wanted.
        attachments: Vec::new(),
        pictures: Vec::new(),
        list_unsubscribe: msg["internetMessageHeaders"].as_array().and_then(|hdrs| {
            hdrs.iter().find_map(|h| {
                let name = h["name"].as_str()?;
                name.eq_ignore_ascii_case("list-unsubscribe")
                    .then(|| h["value"].as_str().map(|s| s.to_string()))?
            })
        }),
        auto_submitted: first_header(headers, "auto-submitted"),
        precedence: first_header(headers, "precedence"),
        list_id: first_header(headers, "list-id"),
        reply_to: outlook_reply_to(msg, headers),
        headers: crate::types::header_values(headers),
        authentication_results: authentication_results(headers),
        // internetMessageHeaders exposes no completeness guarantee or
        // truncation marker we can rely on. A nonempty array is not proof
        // that a second provider-claiming instance was not dropped.
        headers_complete: None,
        // Observed duplicates invalidate the dedicated field too, even when
        // Graph does not guarantee completeness of the raw collection.
        subject_complete: if headers.is_some_and(|headers| {
            headers
                .iter()
                .filter(|h| {
                    h["name"]
                        .as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case("subject"))
                })
                .count()
                > 1
        }) {
            Some(false)
        } else {
            msg["subject"].as_str().map(|_| true)
        },
        recipients_complete: ["toRecipients", "ccRecipients", "bccRecipients"]
            .iter()
            .try_fold(true, |complete, field| {
                Some(
                    complete
                        && msg[field].as_array()?.iter().all(|recipient| {
                            recipient["emailAddress"]["address"]
                                .as_str()
                                .is_some_and(|address| !address.is_empty())
                        }),
                )
            }),
        is_draft: msg["isDraft"].as_bool(),
        direction_evidence: {
            use crate::types::DirectionEvidence;
            // Graph normally returns opaque folder IDs. Only a recognized
            // well-known name proves a folder here; otherwise use isDraft and
            // the owner's address set, never guess from an opaque ID.
            match msg["parentFolderId"]
                .as_str()
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("drafts") => Some(DirectionEvidence::Draft),
                Some("sentitems") => Some(DirectionEvidence::Sent),
                _ => msg["isDraft"].as_bool().map(|draft| {
                    if draft {
                        DirectionEvidence::Draft
                    } else {
                        DirectionEvidence::NotDraft
                    }
                }),
            }
        },
    }
}

pub(crate) fn urlencode(s: &str) -> String {
    crate::google::gmail::urlencode(s)
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn retrospective_listing_uses_all_folders_and_the_shared_page_ceiling() {
        let since = "2026-10-01T00:00:00Z".parse().unwrap();
        let mut provider = OutlookProvider::new("fixture-token".into()).with_immutable_ids();
        provider.scripted_reads = Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
            urls: Vec::new(), pages: [Ok(json!({"value":[{"id":"archived", "conversationId":"thread-archived", "receivedDateTime":"2026-10-15T00:00:00Z"}]}))].into()
        })));
        assert_eq!(
            provider.rule_test_hits(since).await.unwrap()[0].id,
            "archived"
        );
        let urls = provider
            .scripted_reads
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .urls
            .clone();
        assert_eq!(
            reqwest::Url::parse(&urls[0]).unwrap().path(),
            "/v1.0/me/messages"
        );
        let request = provider
            .request(reqwest::Method::GET, &urls[0])
            .build()
            .unwrap();
        assert_eq!(request.headers()["Prefer"], "IdType=\"ImmutableId\"");
        let mut pages: Vec<_> = (0..100).map(|n| Ok(json!({"value":[], "@odata.nextLink":format!("{GRAPH}/me/messages?$skiptoken=distinct-{n}")}))).collect();
        pages.push(Ok(json!({"value":[]})));
        provider.scripted_reads = Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
            urls: Vec::new(),
            pages: pages.into(),
        })));
        assert!(provider
            .rule_test_hits(since)
            .await
            .unwrap_err()
            .to_string()
            .contains("page ceiling"));
    }

    #[tokio::test]
    async fn rule_restore_retry_is_a_noop_after_message_was_restored() {
        use mecha_core::mail_rules::{MessageRef, RestoreAction};
        for action in [RestoreAction::Unarchive, RestoreAction::Untrash] {
            let provider = mailbox_provider().with_immutable_ids();
            let message = MessageRef {
                provider_message_id: "incoming".into(),
                ..Default::default()
            };
            crate::rules::outlook_restore(&provider, &message, action)
                .await
                .unwrap();
            let mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
            assert!(
                mailbox.writes.is_empty(),
                "already restored must be a nothing-to-do success"
            );
            mailbox.assert_folder("incoming", "inbox");
        }
    }

    #[tokio::test]
    async fn rule_restore_preserves_immutable_id_and_leaves_thread_siblings_untouched() {
        use mecha_core::mail_rules::{MessageRef, RestoreAction};
        for action in [
            RestoreAction::Unarchive,
            RestoreAction::Untrash,
            RestoreAction::Read,
            RestoreAction::Unread,
        ] {
            let provider = mailbox_provider().with_immutable_ids();
            if matches!(action, RestoreAction::Unarchive | RestoreAction::Untrash) {
                let mut mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
                let original = mailbox
                    .messages
                    .iter_mut()
                    .find(|m| m["id"] == "incoming")
                    .unwrap();
                original["fixtureFolder"] = json!(if action == RestoreAction::Unarchive {
                    "archive"
                } else {
                    "deleteditems"
                });
            }
            let message = MessageRef {
                provider_message_id: "incoming".into(),
                thread_id: "thread'1".into(),
                ..Default::default()
            };
            crate::rules::outlook_restore(&provider, &message, action)
                .await
                .unwrap();
            if matches!(action, RestoreAction::Unarchive | RestoreAction::Untrash) {
                crate::rules::outlook_restore(&provider, &message, action)
                    .await
                    .unwrap();
            }
            let mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
            assert_eq!(mailbox.writes.len(), 1);
            let request = &mailbox.writes[0];
            assert!(request
                .url()
                .path()
                .starts_with("/v1.0/me/messages/incoming"));
            assert_eq!(request.headers()["Prefer"], "IdType=\"ImmutableId\"");
            if matches!(action, RestoreAction::Unarchive | RestoreAction::Untrash) {
                mailbox.assert_folder("incoming", "inbox");
            }
            mailbox.assert_folder("sent", "sentitems");
            mailbox.assert_folder("incoming2", "inbox");
        }
    }

    #[tokio::test]
    async fn distinct_empty_rule_pages_hit_a_counted_ceiling() {
        let mut provider = OutlookProvider::new("fixture-token".into()).with_immutable_ids();
        let mut pages: Vec<_> = (0..100).map(|n| Ok(json!({"value":[], "@odata.nextLink":format!("{GRAPH}/me/messages?$skiptoken=page-{n}")}))).collect();
        pages.push(Ok(json!({"value":[]})));
        provider.scripted_reads = Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
            urls: Vec::new(),
            pages: pages.into(),
        })));
        let result = provider
            .rule_thread_ids(500, "2026-11-01T00:00:00Z".parse().unwrap())
            .await;
        assert!(
            matches!(result, Err(MailError::ParseError(ref why)) if why.contains("page ceiling")),
            "unbounded empty enumeration: {result:?}"
        );
        assert!(
            provider
                .scripted_reads
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .urls
                .len()
                <= 100
        );
    }

    #[tokio::test]
    async fn rule_listing_refuses_unsafe_links_before_authenticated_fetch() {
        let bad = "https://example.com/steal-token";
        let mut provider = OutlookProvider::new("fixture-token".into()).with_immutable_ids();
        provider.scripted_reads = Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
            urls: Vec::new(),
            pages: [
                Ok(json!({"value":[], "@odata.nextLink":bad})),
                Ok(json!({"value":[]})),
            ]
            .into(),
        })));
        let result = provider
            .rule_thread_ids(500, "2026-11-01T00:00:00Z".parse().unwrap())
            .await;
        let script = provider.scripted_reads.as_ref().unwrap().lock().unwrap();
        assert!(
            !script.urls.iter().any(|url| url == bad),
            "credential-bearing fetch reached untrusted origin"
        );
        assert_eq!(script.urls.len(), 1);
        assert!(matches!(result, Err(MailError::ParseError(_))));
    }

    #[tokio::test]
    async fn rule_listing_rejects_malformed_pages_and_repeated_links() {
        let initial = format!("{GRAPH}/me/mailFolders/inbox/messages?$top=100&$select=id,conversationId,receivedDateTime&$orderby=receivedDateTime%20desc");
        for page in [
            json!({}),
            json!({"value":null}),
            json!({"value":[], "@odata.nextLink":false}),
            json!({"value":[], "@odata.nextLink":initial}),
        ] {
            let mut provider = OutlookProvider::new("fixture-token".into()).with_immutable_ids();
            provider.scripted_reads =
                Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
                    urls: Vec::new(),
                    pages: [Ok(page.clone())].into(),
                })));
            let result = provider
                .rule_thread_ids(500, "2026-11-01T00:00:00Z".parse().unwrap())
                .await;
            assert!(
                matches!(result, Err(MailError::ParseError(_))),
                "incomplete enumeration became success: {page}: {result:?}"
            );
            assert_eq!(
                provider
                    .scripted_reads
                    .as_ref()
                    .unwrap()
                    .lock()
                    .unwrap()
                    .urls
                    .len(),
                1
            );
        }
    }

    #[tokio::test]
    async fn corpus_cutoff_compares_fractional_and_offset_instants() {
        for since in ["2026-11-01T12:00:00Z", "2026-11-01T13:00:00+01:00"] {
            let mut kept = Vec::new();
            let total = corpus_since(
                since,
                |batch| {
                    kept.extend(batch.iter().map(|e| e.provider_id.clone()));
                    Ok(())
                },
                |_| async {
                    Ok(json!({"value":[
                        {"id":"fractional", "receivedDateTime":"2026-11-01T12:00:00.123Z"},
                        {"id":"boundary", "receivedDateTime":"2026-11-01T12:00:00Z"},
                        {"id":"old", "receivedDateTime":"2026-11-01T11:59:59Z"}
                    ]}))
                },
            )
            .await
            .unwrap();
            assert_eq!(total, 2);
            assert_eq!(kept, ["fractional", "boundary"]);
        }
    }

    use super::*;
    use serde_json::json;

    // A mailbox at the HTTP boundary: reads select the requested conversation
    // and folder, and actual mutation requests update that same state.
    #[derive(Default)]
    pub(super) struct Mailbox {
        messages: Vec<Value>,
        reads: Vec<String>,
        writes: Vec<reqwest::Request>,
        fail_moves: std::collections::BTreeSet<String>,
        fail_later_page: bool,
        failure_status: Option<u16>,
    }

    impl Mailbox {
        pub(super) fn get(&mut self, url: &str) -> Result<Value, MailError> {
            self.reads.push(url.to_owned());
            let parsed = reqwest::Url::parse(url).unwrap();
            let query: std::collections::BTreeMap<_, _> =
                parsed.query_pairs().into_owned().collect();
            if let Some(folder) = parsed.path().strip_prefix("/v1.0/me/mailFolders/") {
                if !folder.contains('/') {
                    return Ok(json!({"id":folder}));
                }
            }
            if let Some(id) = parsed.path().strip_prefix("/v1.0/me/messages/") {
                let original = self
                    .messages
                    .iter()
                    .find(|message| message["id"] == id)
                    .unwrap();
                return Ok(json!({"id":id, "parentFolderId":original["fixtureFolder"]}));
            }
            assert_eq!(query["$filter"], "conversationId eq 'thread''1'");
            if query["$top"] == "1" {
                assert_eq!(parsed.path(), "/v1.0/me/messages");
                assert_eq!(query["$select"], "id");
                assert!(!query.contains_key("$skiptoken"));
            } else {
                assert_eq!(query["$top"], "100");
            }
            let folder = if parsed.path() == "/v1.0/me/messages" {
                None
            } else {
                Some(
                    parsed
                        .path()
                        .strip_prefix("/v1.0/me/mailFolders/")
                        .unwrap()
                        .strip_suffix("/messages")
                        .unwrap(),
                )
            };
            let offset: usize = query
                .get("$skiptoken")
                .map(|s| s.parse().unwrap())
                .unwrap_or(0);
            if offset > 0 && self.fail_later_page {
                return Err(MailError::InvalidInput("fixture page failed".into()));
            }
            let selected: Vec<_> = self
                .messages
                .iter()
                .filter(|m| {
                    m["conversationId"] == "thread'1"
                        && folder.is_none_or(|f| m["fixtureFolder"] == f)
                })
                .collect();
            let mut page =
                json!({"value": selected.iter().skip(offset).take(1).collect::<Vec<_>>()});
            if offset + 1 < selected.len() {
                let mut next = parsed.clone();
                next.set_query(None);
                next.query_pairs_mut()
                    .extend_pairs(query.iter().filter(|(key, _)| key.as_str() != "$skiptoken"))
                    .append_pair("$skiptoken", &(offset + 1).to_string());
                page["@odata.nextLink"] = json!(next.as_str());
            }
            Ok(page)
        }

        pub(super) fn mutate(&mut self, request: reqwest::Request) -> Result<(), MailError> {
            let path = request
                .url()
                .path()
                .strip_prefix("/v1.0/me/messages/")
                .unwrap();
            let body: Value =
                serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
            let id = path.strip_suffix("/move").unwrap_or(path);
            let message = self.messages.iter_mut().find(|m| m["id"] == id).unwrap();
            let failed = self.fail_moves.contains(id);
            if path.ends_with("/move") {
                assert_eq!(request.method(), reqwest::Method::POST);
                assert_eq!(body.as_object().unwrap().len(), 1);
                if !failed {
                    message["fixtureFolder"] = body["destinationId"].clone();
                }
            } else {
                assert_eq!(request.method(), reqwest::Method::PATCH);
                assert_eq!(body.as_object().unwrap().len(), 1);
                message["isRead"] = body["isRead"].clone();
            }
            self.writes.push(request);
            if failed {
                Err(self.failure_status.map_or_else(
                    || MailError::InvalidInput("fixture move failed".into()),
                    |status| MailError::ApiError {
                        status,
                        message: "fixture outage".into(),
                    },
                ))
            } else {
                Ok(())
            }
        }

        fn assert_reads(&self, source: Option<&str>, select: &str, count: usize) {
            assert_eq!(self.reads.len(), count);
            for url in &self.reads {
                let url = reqwest::Url::parse(url).unwrap();
                assert_eq!(
                    url.path(),
                    source.map_or_else(
                        || "/v1.0/me/messages".to_owned(),
                        |s| format!("/v1.0/me/mailFolders/{s}/messages")
                    )
                );
                assert!(url
                    .query_pairs()
                    .any(|(k, v)| k == "$select" && v == select));
            }
        }

        fn assert_folder(&self, id: &str, folder: &str) {
            assert_eq!(
                self.messages.iter().find(|m| m["id"] == id).unwrap()["fixtureFolder"],
                folder
            );
        }

        fn assert_moves(&self, ids: &[&str], destination: &str) {
            assert_eq!(self.writes.len(), ids.len());
            for (request, id) in self.writes.iter().zip(ids) {
                assert_eq!(request.method(), reqwest::Method::POST);
                assert_eq!(request.url().path(), format!("/v1.0/me/messages/{id}/move"));
                let body: Value =
                    serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
                assert_eq!(body, json!({"destinationId":destination}));
            }
        }
    }

    fn mailbox_provider() -> OutlookProvider {
        let mut messages = vec![
            restore_fixture("incoming", "inbox", "sender@example.edu", false),
            restore_fixture("sent", "sentitems", "owner@example.com", false),
            restore_fixture("draft", "drafts", "owner@example.com", true),
            restore_fixture("filed", "custom", "sender@example.edu", false),
            restore_fixture("incoming2", "inbox", "sender@example.edu", false),
        ];
        for message in &mut messages {
            message["conversationId"] = json!("thread'1");
        }
        let mut unrelated = restore_fixture("unrelated", "inbox", "sender@example.edu", false);
        unrelated["conversationId"] = json!("another-thread");
        messages.push(unrelated);
        let mut provider = OutlookProvider::new("fixture-token".into());
        provider.scripted_mailbox = Some(std::sync::Arc::new(std::sync::Mutex::new(Mailbox {
            messages,
            ..Default::default()
        })));
        provider
    }

    #[tokio::test]
    async fn mail_reply_and_search_order_mixed_timestamp_precision_chronologically() {
        let newer = json!({"id":"newer", "subject":"Meeting agenda", "from":{"emailAddress":{"address":"newer@example.edu"}}, "receivedDateTime":"2026-11-03T12:00:00.100Z"});
        let older = json!({"id":"older", "from":{"emailAddress":{"address":"older@example.edu"}}, "receivedDateTime":"2026-11-03T12:00:00Z"});
        let mut provider = OutlookProvider::new("fixture-token".into());
        provider.scripted_reads = Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
            urls: Vec::new(),
            pages: [
                Ok(json!({"value":[newer.clone(), older.clone()]})),
                Ok(json!({"value":[older, newer]})),
            ]
            .into(),
        })));
        let thread = provider.get_thread("thread-alpha").await.unwrap();
        let target = crate::unified::reply_target(&thread, None).unwrap();
        assert_eq!(target.provider_id, "newer");
        assert_eq!(target.from_address, "newer@example.edu");
        let found = provider.search("meeting", 10).await.unwrap();
        assert_eq!(found[0].provider_id, "newer");
    }

    #[tokio::test]
    async fn rule_actions_touch_only_the_authorized_immutable_message() {
        use mecha_core::mail_rules::{ActionVerb, MessageRef};
        for action in [
            ActionVerb::Archive,
            ActionVerb::Trash,
            ActionVerb::Read,
            ActionVerb::Unread,
        ] {
            let provider = mailbox_provider().with_immutable_ids();
            let message = MessageRef {
                thread_id: "thread'1".into(),
                provider_message_id: "incoming".into(),
                ..Default::default()
            };
            crate::rules::outlook_action(&provider, &message, action)
                .await
                .unwrap();
            let mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
            // Older, pre-activation messages and a newly arrived nonmatch
            // share the conversation. Neither is authorized by this candidate.
            assert_eq!(mailbox.writes.len(), 1);
            assert!(mailbox.reads.is_empty());
            let request = &mailbox.writes[0];
            assert!(request
                .url()
                .path()
                .starts_with("/v1.0/me/messages/incoming"));
            assert_eq!(request.headers()["Prefer"], "IdType=\"ImmutableId\"");
            mailbox.assert_folder("sent", "sentitems");
            mailbox.assert_folder("incoming2", "inbox");
        }
    }

    #[tokio::test]
    async fn partial_environment_failures_keep_their_kind() {
        for status in [
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
        ] {
            let provider = mailbox_provider();
            {
                let mut mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
                mailbox.fail_moves.insert("incoming2".into());
                mailbox.failure_status = Some(status.as_u16());
            }
            let outcome = provider.archive_thread("thread'1").await.unwrap();
            assert_eq!(outcome.moved, 1);
            assert_eq!(outcome.failed, 1);
            assert!(matches!(
                crate::rules::triage_result(crate::unified::TriageResult::Count(outcome)),
                mecha_core::mail_rules::engine::ActionResult::Failed {
                    kind: mecha_core::mail_rules::FailureKind::Environment,
                    ..
                }
            ));
        }
    }

    #[tokio::test]
    async fn archive_and_spam_only_move_inbox_mail_across_all_pages() {
        for destination in ["archive", "junkemail"] {
            let provider = mailbox_provider();
            let count = if destination == "archive" {
                provider.archive_thread("thread'1").await
            } else {
                provider.spam_thread("thread'1").await
            }
            .unwrap();
            assert_eq!(
                count,
                MutationOutcome {
                    moved: 2,
                    failed: 0,
                    ..Default::default()
                }
            );
            let mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
            mailbox.assert_reads(Some("inbox"), "id", 2);
            mailbox.assert_moves(&["incoming", "incoming2"], destination);
            mailbox.assert_folder("sent", "sentitems");
            mailbox.assert_folder("draft", "drafts");
            mailbox.assert_folder("filed", "custom");
            mailbox.assert_folder("unrelated", "inbox");
        }
    }

    #[tokio::test]
    async fn archive_then_unarchive_round_trips_only_inbox_messages() {
        let provider = mailbox_provider();
        assert_eq!(
            provider.archive_thread("thread'1").await.unwrap(),
            MutationOutcome {
                moved: 2,
                failed: 0,
                ..Default::default()
            }
        );
        {
            let mut mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
            mailbox.assert_moves(&["incoming", "incoming2"], "archive");
            mailbox.assert_folder("incoming", "archive");
            mailbox.assert_folder("sent", "sentitems");
            mailbox.assert_folder("draft", "drafts");
            mailbox.reads.clear();
            mailbox.writes.clear();
        }
        let outcome = provider
            .unarchive_thread("thread'1", Some("owner@example.com"))
            .await
            .unwrap();
        assert_eq!(
            outcome,
            RestoreOutcome {
                moved: 2,
                ..Default::default()
            }
        );
        let mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
        mailbox.assert_reads(Some("archive"), "id,isDraft,from", 2);
        mailbox.assert_moves(&["incoming", "incoming2"], "inbox");
        mailbox.assert_folder("incoming", "inbox");
        mailbox.assert_folder("sent", "sentitems");
        mailbox.assert_folder("draft", "drafts");
        mailbox.assert_folder("filed", "custom");
        mailbox.assert_folder("unrelated", "inbox");
    }

    #[tokio::test]
    async fn trash_still_moves_the_whole_conversation_and_untrash_restores_roles() {
        let provider = mailbox_provider();
        assert_eq!(
            provider.trash_thread("thread'1").await.unwrap(),
            MutationOutcome {
                moved: 5,
                failed: 0,
                ..Default::default()
            }
        );
        {
            let mut mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
            mailbox.assert_reads(None, "id", 5);
            mailbox.assert_moves(
                &["incoming", "sent", "draft", "filed", "incoming2"],
                "deleteditems",
            );
            mailbox.reads.clear();
            mailbox.writes.clear();
        }
        let outcome = provider
            .untrash_thread("thread'1", Some("owner@example.com"))
            .await
            .unwrap();
        assert_eq!(
            outcome,
            RestoreOutcome {
                moved: 5,
                ..Default::default()
            }
        );
        let mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
        mailbox.assert_reads(Some("deleteditems"), "id,isDraft,from", 5);
        mailbox.assert_folder("incoming", "inbox");
        mailbox.assert_folder("sent", "sentitems");
        mailbox.assert_folder("draft", "drafts");
        mailbox.assert_folder("unrelated", "inbox");
    }

    #[tokio::test]
    async fn read_and_unread_still_patch_the_whole_conversation_without_moves() {
        for read in [true, false] {
            let provider = mailbox_provider();
            assert_eq!(
                provider.set_thread_read("thread'1", read).await.unwrap(),
                MutationOutcome {
                    moved: 5,
                    failed: 0,
                    ..Default::default()
                }
            );
            let mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
            mailbox.assert_reads(None, "id", 5);
            assert_eq!(mailbox.writes.len(), 5);
            for (request, id) in
                mailbox
                    .writes
                    .iter()
                    .zip(["incoming", "sent", "draft", "filed", "incoming2"])
            {
                assert_eq!(request.method(), reqwest::Method::PATCH);
                assert_eq!(request.url().path(), format!("/v1.0/me/messages/{id}"));
                let body: Value =
                    serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
                assert_eq!(body, json!({"isRead":read}));
            }
            mailbox.assert_folder("incoming", "inbox");
            mailbox.assert_folder("sent", "sentitems");
            mailbox.assert_folder("draft", "drafts");
            mailbox.assert_folder("filed", "custom");
            assert!(mailbox.messages.last().unwrap().get("isRead").is_none());
        }
    }

    #[tokio::test]
    async fn empty_inbox_does_not_move_other_conversation_messages() {
        for spam in [false, true] {
            let provider = mailbox_provider();
            provider
                .scripted_mailbox
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .messages
                .retain(|m| m["fixtureFolder"] != "inbox");
            let result = if spam {
                provider.spam_thread("thread'1").await
            } else {
                provider.archive_thread("thread'1").await
            };
            let outcome = result.unwrap();
            assert_eq!(outcome, MutationOutcome::default());
            let action = if spam {
                crate::unified::TriageAction::Spam
            } else {
                crate::unified::TriageAction::Archive
            };
            let reply = crate::unified::triage_reply(
                "fixture",
                "thread'1",
                action,
                crate::unified::TriageResult::Count(outcome),
            );
            assert_eq!(reply.structured_content.unwrap()["status"], "nothing_to_do");
            let mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
            assert_eq!(mailbox.reads.len(), 2);
            let first = reqwest::Url::parse(&mailbox.reads[0]).unwrap();
            assert_eq!(first.path(), "/v1.0/me/mailFolders/inbox/messages");
            let probe = reqwest::Url::parse(&mailbox.reads[1]).unwrap();
            assert_eq!(probe.path(), "/v1.0/me/messages");
            let query: std::collections::BTreeMap<_, _> =
                probe.query_pairs().into_owned().collect();
            assert_eq!(query["$filter"], "conversationId eq 'thread''1'");
            assert_eq!(query["$select"], "id");
            assert_eq!(query["$top"], "1");
            assert!(mailbox.writes.is_empty());
        }
    }

    #[tokio::test]
    async fn archive_and_spam_reject_a_conversation_missing_from_every_folder() {
        for spam in [false, true] {
            let provider = mailbox_provider();
            // Keep unrelated mail: finding any message in the mailbox is
            // insufficient evidence that this particular conversation exists.
            provider
                .scripted_mailbox
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .messages
                .retain(|m| m["conversationId"] != "thread'1");
            let result = if spam {
                provider.spam_thread("thread'1").await
            } else {
                provider.archive_thread("thread'1").await
            };
            assert!(
                matches!(result, Err(MailError::ApiError { status: 404, .. })),
                "{result:?}"
            );
            let mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
            assert_eq!(mailbox.reads.len(), 2);
            assert!(mailbox.writes.is_empty());
        }
    }

    #[tokio::test]
    async fn an_unreadable_existence_probe_does_not_claim_nothing_to_do() {
        for probe in [
            Err(MailError::ApiError {
                status: 503,
                message: "fixture unavailable".into(),
            }),
            Ok(json!({})),
            Ok(json!({"value":[{}]})),
            Ok(json!({"value":[{"id":""}]})),
        ] {
            let mut provider = OutlookProvider::new("fixture-token".into());
            provider.scripted_reads =
                Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
                    urls: Vec::new(),
                    pages: [Ok(json!({"value":[]})), probe].into(),
                })));
            assert!(provider.archive_thread("thread'1").await.is_err());
            assert_eq!(
                provider
                    .scripted_reads
                    .as_ref()
                    .unwrap()
                    .lock()
                    .unwrap()
                    .urls
                    .len(),
                2
            );
        }
    }

    #[tokio::test]
    async fn inbox_moves_preserve_partial_failure_counts_and_read_before_writing() {
        for spam in [false, true] {
            for (failed_ids, fail_page) in [
                (vec!["incoming"], false),
                (vec!["incoming", "incoming2"], false),
                (vec![], true),
            ] {
                let provider = mailbox_provider();
                {
                    let mut mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
                    mailbox.fail_moves = failed_ids.iter().map(|id| (*id).to_owned()).collect();
                    mailbox.fail_later_page = fail_page;
                }
                let result = if spam {
                    provider.spam_thread("thread'1").await
                } else {
                    provider.archive_thread("thread'1").await
                };
                if fail_page || failed_ids.len() == 2 {
                    assert!(result.is_err());
                } else {
                    assert_eq!(
                        result.unwrap(),
                        MutationOutcome {
                            moved: 1,
                            failed: 1,
                            failure_kind: Some(MutationFailureKind::Action)
                        }
                    );
                }
                let mailbox = provider.scripted_mailbox.as_ref().unwrap().lock().unwrap();
                if fail_page {
                    assert!(mailbox.writes.is_empty());
                } else {
                    mailbox.assert_moves(
                        &["incoming", "incoming2"],
                        if spam { "junkemail" } else { "archive" },
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn rule_thread_listing_paginates_and_keeps_unknown_arrivals_within_bound() {
        let mut provider = OutlookProvider::new("fixture-token".into()).with_immutable_ids();
        provider.scripted_reads = Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
            urls: Vec::new(),
            pages: [Ok(json!({"value":[
                {"id":"boundary", "conversationId":"thread-boundary", "receivedDateTime":"2026-11-01T00:00:00Z"},
                {"id":"old", "conversationId":"thread-old", "receivedDateTime":"2026-10-01T00:00:00Z"}
            ], "@odata.nextLink":format!("{GRAPH}/me/mailFolders/inbox/messages?$skiptoken=next&$select=id,conversationId,receivedDateTime")})),
            Ok(json!({"value":[
                {"id":"unknown", "conversationId":"thread-unknown", "receivedDateTime":"invalid"},
                {"id":"missing", "conversationId":"thread-missing"},
                {"id":"excess", "conversationId":"thread-excess"}
            ], "@odata.nextLink":"never-requested"}))].into(),
        })));
        let ids = provider
            .rule_thread_ids(4, "2026-11-01T00:00:00Z".parse().unwrap())
            .await
            .unwrap();
        assert_eq!(ids, ["thread-boundary", "thread-unknown", "thread-missing"]);
        let script = provider.scripted_reads.as_ref().unwrap().lock().unwrap();
        assert_eq!(script.urls.len(), 2);
        assert!(script.pages.is_empty());
        for url in &script.urls {
            let request = provider.request(reqwest::Method::GET, url).build().unwrap();
            assert_eq!(request.headers()["Prefer"], "IdType=\"ImmutableId\"");
            assert!(request
                .url()
                .query_pairs()
                .any(|(k, v)| k == "$select" && v == "id,conversationId,receivedDateTime"));
        }
    }

    #[tokio::test]
    async fn rule_thread_listing_never_requests_bodies() {
        let mut provider = OutlookProvider::new("fixture-token".into()).with_immutable_ids();
        provider.scripted_reads = Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
            urls: Vec::new(),
            pages: [Ok(json!({"value":[
                {"id":"recent", "conversationId":"thread-recent", "receivedDateTime":"2026-11-03T00:00:00Z"},
                {"id":"unknown", "conversationId":"thread-unknown"},
                {"id":"old", "conversationId":"thread-old", "receivedDateTime":"2026-10-01T00:00:00Z"}
            ]}))].into(),
        })));
        let ids = provider
            .rule_thread_ids(500, "2026-11-01T00:00:00Z".parse().unwrap())
            .await
            .unwrap();
        assert_eq!(ids, ["thread-recent", "thread-unknown"]);
        let script = provider.scripted_reads.as_ref().unwrap().lock().unwrap();
        assert_eq!(script.urls.len(), 1);
        let url = reqwest::Url::parse(&script.urls[0]).unwrap();
        assert!(url.path().ends_with("/mailFolders/inbox/messages"));
        assert_eq!(
            url.query_pairs().find(|(k, _)| k == "$select").unwrap().1,
            "id,conversationId,receivedDateTime"
        );
        let request = provider
            .request(reqwest::Method::GET, url.as_str())
            .build()
            .unwrap();
        assert_eq!(request.headers()["Prefer"], "IdType=\"ImmutableId\"");
    }

    fn paginated_provider() -> OutlookProvider {
        let mut provider = OutlookProvider::new("fixture-token".into());
        provider.scripted_reads = Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
            urls: Vec::new(),
            pages: [
                Ok(json!({"value":[{
                    "id":"newer", "conversationId":"thread-1", "isDraft":false,
                    "from":{"emailAddress":{"address":"sender@example.edu"}},
                    "receivedDateTime":"2024-02-01T00:00:00Z"
                }], "@odata.nextLink":format!("{GRAPH}/me/messages?$skiptoken=fixture")})),
                Ok(json!({"value":[{
                    "id":"older", "conversationId":"thread-1", "isDraft":false,
                    "from":{"emailAddress":{"address":"owner@example.com"}},
                    "receivedDateTime":"2024-01-01T00:00:00Z"
                }]})),
            ]
            .into(),
        })));
        provider
    }

    fn assert_followed_both_pages(provider: &OutlookProvider) {
        let script = provider.scripted_reads.as_ref().unwrap().lock().unwrap();
        assert!(
            script.pages.is_empty(),
            "provider must consume the later page"
        );
        assert_eq!(script.urls.len(), 2);
        assert_eq!(
            script.urls[1],
            format!("{GRAPH}/me/messages?$skiptoken=fixture")
        );
        let first = reqwest::Url::parse(&script.urls[0]).unwrap();
        assert!(first
            .query_pairs()
            .any(|(key, value)| key == "$top" && value == "100"));
    }

    #[tokio::test]
    async fn get_thread_follows_later_pages_and_requests_one_hundred_messages() {
        let provider = paginated_provider();
        let emails = provider.get_thread("thread-1").await.unwrap();
        assert_eq!(
            emails
                .iter()
                .map(|e| e.provider_id.as_str())
                .collect::<Vec<_>>(),
            ["older", "newer"]
        );
        assert_eq!(
            crate::types::ThreadMetadata::from_emails(&emails, Some("owner@example.com"))
                .owner_participated,
            Some(true)
        );
        assert_followed_both_pages(&provider);
    }

    #[tokio::test]
    async fn conversation_message_ids_follows_later_pages() {
        let provider = paginated_provider();
        assert_eq!(
            provider
                .conversation_message_ids("thread-1", None)
                .await
                .unwrap(),
            ["newer", "older"]
        );
        assert_followed_both_pages(&provider);
    }

    #[tokio::test]
    async fn page_since_follows_later_pages() {
        let provider = paginated_provider();
        let mut batches = Vec::new();
        let total = provider
            .page_since("2024-01-01T00:00:00Z", |batch| {
                batches.push(
                    batch
                        .iter()
                        .map(|e| e.provider_id.clone())
                        .collect::<Vec<_>>(),
                );
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(total, 2);
        assert_eq!(batches, [vec!["newer"], vec!["older"]]);
        assert_followed_both_pages(&provider);
    }

    /// One file is fetched by listing only the messages that settle which
    /// one it is. A page that shows a thread's pictures fetches each in a
    /// request of its own, and a fetch that listed every message cost a
    /// Graph request per message per picture.
    /// A message Graph says has no attachments numbers none, as the thread
    /// read numbers none of it (`list_attachments`), and its pictures are
    /// listed all the same. Otherwise every later number on the page is
    /// one off from the prose and from `mail_attachment_get` (review of
    /// #1018).
    #[tokio::test]
    async fn a_message_said_to_have_no_attachments_numbers_none_and_keeps_its_pictures() {
        let listed = json!({"value": [
            {"@odata.type": "#microsoft.graph.itemAttachment", "id": "note",
             "name": "note", "contentType": "message/rfc822", "size": 9, "isInline": true},
            {"@odata.type": "#microsoft.graph.fileAttachment", "id": "logo",
             "name": "logo.png", "contentType": "image/png", "size": 7, "isInline": true},
        ]});
        for (says, numbered) in [(false, 0usize), (true, 1usize)] {
            let mut provider = OutlookProvider::new("fixture-token".into());
            provider.scripted_reads =
                Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
                    urls: Vec::new(),
                    pages: vec![Ok(listed.clone())].into(),
                })));
            let mut emails = vec![parse_outlook_message(
                &json!({"id": "m0", "hasAttachments": says}),
            )];
            provider
                .list_files(&mut emails, FilesOf::Thread)
                .await
                .unwrap();
            assert_eq!(
                emails[0].attachments.len(),
                numbered,
                "hasAttachments: {says}"
            );
            assert_eq!(emails[0].pictures.len(), 1, "hasAttachments: {says}");
        }
    }

    #[tokio::test]
    async fn a_file_fetch_lists_only_the_messages_it_needs() {
        let file = "#microsoft.graph.fileAttachment";
        let offered = |id: &str| {
            json!({"@odata.type": file, "id": id, "name": "f.pdf",
                   "contentType": "application/pdf", "isInline": false})
        };
        let inline = json!({"@odata.type": file, "id": "logo", "contentType": "image/png",
                   "isInline": true});
        // Four messages: one file, none, two files and a picture, one file.
        let pages = || -> Vec<Value> {
            vec![
                json!({"value": [offered("a")]}),
                json!({"value": []}),
                json!({"value": [offered("b"), inline.clone(), offered("c")]}),
                json!({"value": [offered("d")]}),
            ]
        };
        let thread = || -> Vec<Email> {
            ["m0", "m1", "m2", "m3"]
                .iter()
                // As Graph says of a message with a file offered: only such
                // a message's attachments are numbered.
                .map(|id| parse_outlook_message(&json!({"id": id, "hasAttachments": true})))
                .collect()
        };
        let asked = |wanted: FilesOf, served: Vec<usize>| async move {
            let mut provider = OutlookProvider::new("fixture-token".into());
            let all = pages();
            provider.scripted_reads =
                Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
                    urls: Vec::new(),
                    pages: served.iter().map(|i| Ok(all[*i].clone())).collect(),
                })));
            let mut emails = thread();
            provider.list_files(&mut emails, wanted).await.unwrap();
            let script = provider.scripted_reads.as_ref().unwrap().lock().unwrap();
            let urls: Vec<String> = script
                .urls
                .iter()
                .map(|u| {
                    let rest = u.strip_prefix(&format!("{GRAPH}/me/messages/")).unwrap();
                    rest.split('/').next().unwrap().to_string()
                })
                .collect();
            (emails, urls)
        };

        let (emails, urls) = asked(FilesOf::Thread, vec![0, 1, 2, 3]).await;
        assert_eq!(urls, ["m0", "m1", "m2", "m3"]);
        assert_eq!(emails[2].pictures.len(), 1);

        // A picture: its own message and no other.
        let (emails, urls) = asked(FilesOf::Message(2), vec![2]).await;
        assert_eq!(urls, ["m2"]);
        assert_eq!(emails[2].pictures[0].handle, "logo");
        assert!(emails[0].attachments.is_empty());

        // An attachment by number: up to the message that holds it. The
        // numbers before it still count, so the number means what the
        // listing said.
        let (emails, urls) = asked(FilesOf::Attachment(1), vec![0]).await;
        assert_eq!(urls, ["m0"]);
        assert_eq!(emails[0].attachments[0].handle, "a");
        let (emails, urls) = asked(FilesOf::Attachment(3), vec![0, 1, 2]).await;
        assert_eq!(urls, ["m0", "m1", "m2"]);
        let numbered: Vec<&str> = emails
            .iter()
            .flat_map(|e| e.attachments.iter().map(|a| a.handle.as_str()))
            .collect();
        assert_eq!(numbered[2], "c");

        // A place or a number the thread does not have asks no more than
        // the thread holds, and nothing for no message at all.
        let (_, urls) = asked(FilesOf::Message(9), vec![]).await;
        assert!(urls.is_empty());
        let (_, urls) = asked(FilesOf::Attachment(0), vec![]).await;
        assert!(urls.is_empty());
        let (_, urls) = asked(FilesOf::Attachment(9), vec![0, 1, 2, 3]).await;
        assert_eq!(urls.len(), 4);
    }

    #[test]
    fn a_listings_pictures_are_its_inline_image_files_in_a_fixed_order() {
        let file = "#microsoft.graph.fileAttachment";
        let listed = [
            json!({"@odata.type": file, "id": "b", "name": "image002.png",
                   "contentType": "IMAGE/PNG", "size": 900, "isInline": true}),
            json!({"@odata.type": file, "id": "a", "contentType": "image/jpeg", "isInline": true}),
            json!({"@odata.type": file, "id": "offered", "name": "scan.png",
                   "contentType": "image/png", "size": 9, "isInline": false}),
            json!({"@odata.type": file, "id": "doc", "contentType": "application/pdf",
                   "isInline": true}),
            json!({"@odata.type": "#microsoft.graph.itemAttachment", "id": "item",
                   "contentType": "image/png", "isInline": true}),
        ];
        let pictures = pictures_of(&listed);
        let seen: Vec<(&str, &str, Option<u64>)> = pictures
            .iter()
            .map(|p| (p.handle.as_str(), p.mime_type.as_str(), p.size))
            .collect();
        assert_eq!(
            seen,
            [("a", "image/jpeg", None), ("b", "image/png", Some(900))]
        );
        // What the file list leaves out is exactly what this one takes.
        assert_eq!(attachments_of(&listed).len(), 2);
    }

    #[test]
    fn the_inline_pictures_asked_for_are_the_small_image_files_marked_inline() {
        let file = "#microsoft.graph.fileAttachment";
        let listed = [
            json!({"@odata.type": file, "id": "b", "contentType": "image/PNG",
                   "size": 900, "isInline": true}),
            json!({"@odata.type": file, "id": "a", "contentType": "image/jpeg",
                   "isInline": true}),
            json!({"@odata.type": file, "id": "big", "contentType": "image/png",
                   "size": 5000, "isInline": true}),
            json!({"@odata.type": file, "id": "offered", "contentType": "image/png",
                   "size": 900, "isInline": false}),
            json!({"@odata.type": file, "id": "doc", "contentType": "application/pdf",
                   "size": 900, "isInline": true}),
            json!({"@odata.type": "#microsoft.graph.itemAttachment", "id": "item",
                   "contentType": "image/png", "size": 9, "isInline": true}),
        ];
        assert_eq!(inline_image_ids(&listed, 1000), ["a", "b"]);
    }

    #[test]
    fn every_recipient_field_splits_on_commas() {
        let r = recipients("a@x.com, b@y.com ,c@z.com");
        assert_eq!(
            r.len(),
            3,
            "`to` must split on commas, not be sent as one address"
        );
        assert_eq!(r[1]["emailAddress"]["address"], "b@y.com");
        assert!(recipients("").is_empty());
    }

    #[test]
    fn a_graph_message_parses_into_the_portable_shape() {
        let msg = json!({
            "id": "AAMk123", "conversationId": "conv-1",
            "internetMessageId": "<mid@example.edu>",
            "subject": "Grant deadline", "bodyPreview": "quick note",
            "body": {"contentType": "html", "content": "<p>quick note</p>"},
            "from": {"emailAddress": {"name": "Priya Nair", "address": "priya@example.edu"}},
            "toRecipients": [{"emailAddress": {"address": "robin@example.edu"}}],
            "receivedDateTime": "2026-08-04T15:30:00Z",
            "isRead": false, "hasAttachments": true,
            "flag": {"flagStatus": "flagged"}
        });
        let e = parse_outlook_message(&msg);
        assert_eq!(e.id, "outlook-AAMk123");
        assert_eq!(e.thread_id.as_deref(), Some("conv-1"));
        assert_eq!(e.from_name, "Priya Nair");
        assert_eq!(e.to_addresses, vec!["robin@example.edu"]);
        assert_eq!(e.date_received, "2026-08-04T15:30:00Z");
        assert!(!e.is_read && e.is_starred && e.has_attachments);
        // An HTML body must land in body_html so text::clean_body converts it
        // rather than handing the model an empty string.
        assert!(e.body_text.is_empty() && e.body_html.contains("<p>"));
        assert!(!crate::text::clean_body(&e).is_empty());
    }

    #[test]
    fn a_plain_text_body_lands_in_body_text() {
        let msg = json!({
            "id": "x",
            "body": {"contentType": "text", "content": "plain words"}
        });
        let e = parse_outlook_message(&msg);
        assert_eq!(e.body_text, "plain words");
        assert!(e.body_html.is_empty());
    }

    #[test]
    fn a_conversation_id_with_a_quote_cannot_break_the_filter() {
        // OData escapes a single quote by doubling it; without this a crafted
        // conversation id would change the query's meaning.
        let escaped = "AAQk'DROP".replace('\'', "''");
        assert_eq!(escaped, "AAQk''DROP");
    }
    #[test]
    fn graph_unknown_inbound_dates_prevent_newest_selection() {
        use crate::types::ThreadMetadata;
        let mut message = json!({"id":"known", "isDraft":false,
            "from":{"emailAddress":{"address":"sender@example.edu"}},
            "receivedDateTime":"2024-01-01T01:00:00+01:00"});
        let known = parse_outlook_message(&message);
        assert_eq!(known.date_known, Some(true));
        assert_eq!(known.date_received, "2024-01-01T00:00:00Z");
        for date in [None, Some(json!("not a date")), Some(json!(""))] {
            message.as_object_mut().unwrap().remove("receivedDateTime");
            if let Some(date) = date {
                message["receivedDateTime"] = date;
            }
            let unknown = parse_outlook_message(&message);
            assert_eq!(unknown.date_known, Some(false));
            assert!(chrono::DateTime::parse_from_rfc3339(&unknown.date_received).is_ok());
            for certainty in [Some(false), None] {
                let mut unknown = unknown.clone();
                unknown.date_known = certainty;
                let metadata = ThreadMetadata::from_emails(
                    &[known.clone(), unknown.clone()],
                    Some("owner@example.com"),
                );
                assert_eq!(metadata.newest_inbound_provider_id, None);
                assert_eq!(metadata.owner_participated, Some(false));
                unknown.from_address = "owner@example.com".into();
                let metadata = ThreadMetadata::from_emails(
                    &[known.clone(), unknown],
                    Some("owner@example.com"),
                );
                assert_eq!(
                    metadata.newest_inbound_provider_id.as_deref(),
                    Some("known")
                );
                assert_eq!(metadata.owner_participated, Some(true));
            }
        }
    }

    #[tokio::test]
    async fn graph_corpus_pages_reject_unsafe_repeated_and_nonstring_links() {
        for link in [
            json!(123),
            json!({}),
            json!(""),
            json!("https://example.com/untrusted"),
            json!("https://graph.microsoft.com.example.com/v1.0/me/messages"),
            json!(format!("{GRAPH}/me/messages?next")),
        ] {
            let mut replies = vec![
                json!({"value":[], "@odata.nextLink":format!("{GRAPH}/me/messages?next")}),
                json!({"value":[], "@odata.nextLink":link}),
            ]
            .into_iter();
            let result = corpus_since(
                "2024-01-01T00:00:00Z",
                |_| Ok(()),
                |_| std::future::ready(Ok(replies.next().expect("no fetch after invalid link"))),
            )
            .await;
            assert!(result.is_err());
            assert!(replies.next().is_none());
        }
    }

    #[tokio::test]
    async fn graph_corpus_pages_select_drafts_stream_batches_and_stop_at_cutoff() {
        let mut visits = 0;
        let mut emails = Vec::new();
        let total = corpus_since("2024-01-01T00:00:00Z", |batch| {
            emails.extend_from_slice(batch);
            Ok(())
        }, |url| {
            visits += 1;
            let page = match visits {
                1 => {
                    let url = reqwest::Url::parse(&url).unwrap();
                    let select = url.query_pairs().find(|(k, _)| k == "$select").unwrap().1;
                    assert!(select.split(',').any(|field| field == "isDraft"));
                    json!({"value":[{"id":"draft", "isDraft":true, "receivedDateTime":"2024-02-01T00:00:00Z"}],
                        "@odata.nextLink":format!("{GRAPH}/me/messages?next")})
                }
                2 => {
                    assert_eq!(url, format!("{GRAPH}/me/messages?next"));
                    json!({"value":[
                        {"id":"sent", "isDraft":false, "receivedDateTime":"2024-01-01T00:00:00Z"},
                        {"id":"old", "isDraft":false, "receivedDateTime":"2023-12-01T00:00:00Z"}],
                        "@odata.nextLink":format!("{GRAPH}/me/messages?older")})
                }
                _ => panic!("no fetch beyond cutoff"),
            };
            std::future::ready(Ok(page))
        }).await.unwrap();
        assert_eq!(total, 2);
        assert_eq!(visits, 2);
        assert_eq!(emails[0].is_draft, Some(true));
        assert_eq!(emails[1].is_draft, Some(false));
    }

    fn with_authentication_results(values: &[&str]) -> Email {
        let headers: Vec<_> = values
            .iter()
            .map(|value| {
                json!({
                    "name":"aUtHeNtIcAtIoN-ReSuLtS", "value":value
                })
            })
            .collect();
        parse_outlook_message(
            &json!({"id":"message-1", "conversationId":"thread-1", "internetMessageHeaders":headers}),
        )
    }

    #[test]
    fn a_plain_reply_names_no_recipient() {
        assert!(reply_body("<p>x</p>")["message"]
            .get("toRecipients")
            .is_none());
    }

    /// A tenant at the draft seam: `patch` is honoured unless Graph is made to
    /// keep what it derived (`derived`), as `/reply` documents it would.
    #[derive(Default)]
    struct Drafts {
        calls: std::sync::Mutex<Vec<String>>,
        recipients: std::sync::Mutex<Value>,
        derived: Option<Value>,
        fail_send: bool,
    }

    impl DraftReply for Drafts {
        async fn create_reply(&self, message_id: &str) -> Result<String, MailError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("create {message_id}"));
            Ok("draft-1".into())
        }
        async fn patch_draft(&self, draft: &str, patch: &Value) -> Result<(), MailError> {
            self.calls.lock().unwrap().push(format!("patch {draft}"));
            *self.recipients.lock().unwrap() =
                self.derived.clone().unwrap_or_else(|| patch.clone());
            Ok(())
        }
        async fn draft_recipients(&self, draft: &str) -> Result<Value, MailError> {
            self.calls.lock().unwrap().push(format!("read {draft}"));
            Ok(self.recipients.lock().unwrap().clone())
        }
        async fn send_draft(&self, draft: &str) -> Result<(), MailError> {
            self.calls.lock().unwrap().push(format!("send {draft}"));
            if self.fail_send {
                Err(MailError::InvalidInput("fixture send failed".into()))
            } else {
                Ok(())
            }
        }
        async fn delete_draft(&self, draft: &str) -> Result<(), MailError> {
            self.calls.lock().unwrap().push(format!("delete {draft}"));
            Ok(())
        }
    }

    fn calls(d: &Drafts) -> Vec<String> {
        d.calls.lock().unwrap().clone()
    }

    /// Review of #856, pass 7: a reply to one recipient is a draft whose
    /// recipients are replaced and read back, and one Graph addressed to
    /// anyone else — its `replyTo` kept beside the pin — is never sent.
    #[tokio::test]
    async fn a_reply_to_one_recipient_sends_only_what_it_read_back() {
        let d = Drafts::default();
        reply_to_only(&d, "m-1", "<p>x</p>", &Exactly::one("dana@example.com"))
            .await
            .unwrap();
        assert_eq!(
            calls(&d),
            [
                "create m-1",
                "patch draft-1",
                "read draft-1",
                "send draft-1"
            ]
        );
        let sent = d.recipients.lock().unwrap().clone();
        assert_eq!(
            sent["toRecipients"],
            json!([{"emailAddress": {"address": "dana@example.com"}}])
        );
        assert_eq!(sent["ccRecipients"], json!([]));
        assert_eq!(sent["bccRecipients"], json!([]));

        let additive = json!({
            "toRecipients": [
                {"emailAddress": {"address": "elsewhere@example.net"}},
                {"emailAddress": {"address": "dana@example.com"}},
            ],
            "ccRecipients": [],
            "bccRecipients": [],
        });
        let d = Drafts {
            derived: Some(additive),
            ..Drafts::default()
        };
        let err = reply_to_only(&d, "m-1", "<p>x</p>", &Exactly::one("dana@example.com"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("not addressed"), "{err}");
        assert_eq!(
            calls(&d),
            [
                "create m-1",
                "patch draft-1",
                "read draft-1",
                "delete draft-1"
            ]
        );

        let d = Drafts {
            fail_send: true,
            ..Drafts::default()
        };
        assert!(
            reply_to_only(&d, "m-1", "<p>x</p>", &Exactly::one("dana@example.com"))
                .await
                .is_err()
        );
        // The send may have gone, so what it left is the owner's to find.
        assert_eq!(calls(&d).last().unwrap(), "send draft-1");
    }

    #[test]
    fn a_read_back_is_one_address_case_aside_and_unknown_refuses() {
        let read = |to: Value, cc: Value| json!({"toRecipients": to, "ccRecipients": cc, "bccRecipients": []});
        let dana = json!([{"emailAddress": {"address": "Dana@Example.com"}}]);
        let only = Exactly::one("dana@example.com");
        assert_eq!(
            recipients_refusal(&read(dana.clone(), json!([])), &only),
            None
        );
        assert!(recipients_refusal(&read(dana.clone(), dana.clone()), &only).is_some());
        assert!(recipients_refusal(&read(json!([]), json!([])), &only).is_some());
        assert!(recipients_refusal(&json!({"toRecipients": dana}), &only).is_some());
    }

    /// A reply to the owner's own message is given that message's
    /// recipients: several To and a Cc are patched on, and the read-back
    /// passes whatever order or case the mailbox returns them in. One
    /// missing, one extra, or a Cc moved to To is a refusal, and so is a
    /// list with nobody on it.
    #[tokio::test]
    async fn a_reply_to_named_recipients_is_all_of_them_and_no_one_else() {
        let only = Exactly {
            to: vec!["priya@example.edu".into(), "bob@example.com".into()],
            cc: vec!["chair@example.edu".into()],
        };
        let d = Drafts::default();
        reply_to_only(&d, "m-1", "<p>x</p>", &only).await.unwrap();
        let sent = d.recipients.lock().unwrap().clone();
        assert_eq!(
            sent["toRecipients"],
            json!([
                {"emailAddress": {"address": "priya@example.edu"}},
                {"emailAddress": {"address": "bob@example.com"}},
            ])
        );
        assert_eq!(
            sent["ccRecipients"],
            json!([{"emailAddress": {"address": "chair@example.edu"}}])
        );
        assert_eq!(sent["bccRecipients"], json!([]));
        assert_eq!(calls(&d).last().unwrap(), "send draft-1");

        let list = |addresses: &[&str]| -> Value {
            addresses
                .iter()
                .map(|a| json!({"emailAddress": {"address": a}}))
                .collect()
        };
        let read = |to: &[&str], cc: &[&str]| json!({"toRecipients": list(to), "ccRecipients": list(cc), "bccRecipients": []});
        assert_eq!(
            recipients_refusal(
                &read(
                    &["Bob@Example.com", "priya@example.edu"],
                    &["chair@example.edu"]
                ),
                &only
            ),
            None
        );
        // The owner alone, which is what Graph derives for the owner's own
        // message: the send this exists to stop.
        assert!(recipients_refusal(&read(&["owner@example.edu"], &[]), &only).is_some());
        assert!(
            recipients_refusal(&read(&["priya@example.edu"], &["chair@example.edu"]), &only)
                .is_some()
        );
        assert!(recipients_refusal(
            &read(
                &[
                    "priya@example.edu",
                    "bob@example.com",
                    "elsewhere@example.net"
                ],
                &["chair@example.edu"]
            ),
            &only
        )
        .is_some());
        assert!(recipients_refusal(
            &read(
                &["priya@example.edu", "bob@example.com", "chair@example.edu"],
                &[]
            ),
            &only
        )
        .is_some());
        let nobody = Exactly {
            to: vec![],
            cc: vec![],
        };
        assert!(recipients_refusal(&read(&[], &[]), &nobody).is_some());

        // A mailbox that keeps what it derived is never sent from.
        let kept = Drafts {
            derived: Some(read(&["owner@example.edu"], &[])),
            ..Drafts::default()
        };
        assert!(reply_to_only(&kept, "m-1", "<p>x</p>", &only)
            .await
            .is_err());
        assert_eq!(calls(&kept).last().unwrap(), "delete draft-1");
    }

    /// Review of #1083: `internetMessageHeaders` carries no completeness
    /// guarantee, so a
    /// `Reply-To` read only from it took "dropped" for "none", and a held
    /// reply answered the sender where Graph's own reply would not. Graph's
    /// `replyTo` decides; the header is read only when the property did
    /// not come back at all.
    #[test]
    fn an_outlook_reply_to_is_graphs_own_field_not_the_header() {
        let header = json!([{"name": "Reply-To", "value": "header@example.org"}]);
        let internal = parse_outlook_message(&json!({
            "replyTo": [{"emailAddress": {"name": "Desk", "address": "desk@example.org"}}]
        }));
        assert_eq!(internal.reply_to.as_deref(), Some("desk@example.org"));
        let two = parse_outlook_message(&json!({"replyTo": [
            {"emailAddress": {"address": "a@example.org"}},
            {"emailAddress": {"address": "b@example.org"}}
        ]}));
        assert_eq!(
            two.reply_to.as_deref(),
            Some("a@example.org, b@example.org")
        );
        // The property says none: a header beside it does not overrule it.
        let none = parse_outlook_message(&json!({
            "replyTo": [], "internetMessageHeaders": header.clone()
        }));
        assert_eq!(none.reply_to, None);
        // An entry with no address is a request, never none.
        let odd = parse_outlook_message(&json!({"replyTo": [{"emailAddress": {"name": "Desk"}}]}));
        assert!(odd.reply_to.is_some());
        assert!(crate::unified::reply_to_of(&odd).is_err());
        // No property at all: the header is all there is.
        let old = parse_outlook_message(&json!({"internetMessageHeaders": header}));
        assert_eq!(old.reply_to.as_deref(), Some("header@example.org"));
        assert!(SELECT.split(',').any(|f| f.trim() == "replyTo"));
    }

    #[test]
    fn graph_authentication_results_expose_missing_foreign_duplicate_and_single_claims() {
        assert!(with_authentication_results(&[])
            .authentication_results
            .is_none());
        assert!(parse_outlook_message(&json!({}))
            .authentication_results
            .is_none());
        let eop = "spf=pass; dmarc=pass header.from=example.edu; compauth=pass reason=100";
        let submitted = "relay.example.com; dmarc=pass header.from=example.com; compauth=pass";
        let foreign = "relay.example.com; dmarc=pass header.from=example.edu";
        for (values, claims) in [
            (vec![foreign], 0),
            (vec![eop, submitted], 2),
            (vec![submitted, eop], 2),
            (vec![eop], 1),
            (vec![foreign, eop], 1),
        ] {
            let email = with_authentication_results(&values);
            let instances = email.authentication_results.unwrap();
            assert_eq!(instances.len(), values.len());
            // Count both EOP's id-less claim and a submitted compauth claim
            // with a foreign id. P0 exposes these; a future guard decides.
            assert_eq!(
                instances
                    .iter()
                    .filter(|r| r
                        .value
                        .split(';')
                        .any(|part| part.trim_start().starts_with("compauth=")))
                    .count(),
                claims
            );
            assert_eq!(instances.first().unwrap().value, values[0]);
            assert_eq!(
                instances
                    .iter()
                    .map(|r| r.value.as_str())
                    .collect::<Vec<_>>(),
                values
            );
            for instance in &instances {
                assert_eq!(
                    instance.authserv_id.as_deref(),
                    if instance.value == eop {
                        None
                    } else {
                        Some("relay.example.com")
                    }
                );
            }
            // Even the positive fixture is not evidence that Graph returned
            // the whole collection. A future send guard must still hold.
            assert_eq!(email.headers_complete, None);
        }
    }

    #[test]
    fn graph_exposes_rule_headers_and_never_infers_header_completeness() {
        let email = parse_outlook_message(&json!({
            "id":"provider-message", "conversationId":"provider-thread", "isDraft":false,
            "internetMessageId":"<sender-controlled@example.com>",
            "internetMessageHeaders":[
                {"name":"Auto-Submitted", "value":"auto-generated"},
                {"name":"Precedence", "value":"bulk"},
                {"name":"List-Id", "value":"<notices.example.edu>"},
                {"name":"Reply-To", "value":"reply@example.com"}
            ]
        }));
        assert_eq!(email.provider_id, "provider-message");
        assert_eq!(email.thread_id.as_deref(), Some("provider-thread"));
        assert_eq!(email.auto_submitted.as_deref(), Some("auto-generated"));
        assert_eq!(email.precedence.as_deref(), Some("bulk"));
        assert_eq!(email.list_id.as_deref(), Some("<notices.example.edu>"));
        assert_eq!(email.reply_to.as_deref(), Some("reply@example.com"));
        assert!(email.authentication_results.is_none());
        assert_eq!(email.headers_complete, None);
        assert_eq!(email.is_draft, Some(false));
        assert_eq!(
            parse_outlook_message(&json!({"isDraft":true})).is_draft,
            Some(true)
        );
        let missing = parse_outlook_message(&json!({}));
        assert!(
            missing.auto_submitted.is_none()
                && missing.precedence.is_none()
                && missing.list_id.is_none()
                && missing.reply_to.is_none()
        );
        assert_eq!(missing.is_draft, None);
        assert!(SELECT.split(',').any(|field| field == "isDraft"));
        assert!(SELECT
            .split(',')
            .any(|field| field == "internetMessageHeaders"));
    }

    #[test]
    fn graph_move_requests_keep_the_opt_in_id_mode() {
        let default = OutlookProvider::new("fixture-token".into());
        let immutable = default.clone().with_immutable_ids();
        for (provider, preference) in [
            (&default, None),
            (&immutable, Some("IdType=\"ImmutableId\"")),
        ] {
            for folder in ["archive", "deleteditems", "inbox", "sentitems", "drafts"] {
                let request = provider
                    .move_message_request("message/1", folder)
                    .build()
                    .unwrap();
                assert_eq!(request.method(), reqwest::Method::POST);
                assert_eq!(
                    request.url().as_str(),
                    "https://graph.microsoft.com/v1.0/me/messages/message%2F1/move"
                );
                let body: Value =
                    serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
                assert_eq!(body, json!({"destinationId":folder}));
                assert_eq!(
                    request.headers().get("Prefer").map(|v| v.to_str().unwrap()),
                    preference
                );
            }
            // A delivery is addressed by the same draft id, so it carries the
            // same mode over its own client.
            let sends = [
                (provider.send_draft_request("draft/1"), "draft%2F1/send"),
                (
                    provider.delivery_request(&format!("{GRAPH}/me/messages/m/reply")),
                    "m/reply",
                ),
            ];
            for (request, path) in sends {
                let request = request.build().unwrap();
                assert!(request.url().as_str().ends_with(path));
                assert!(request.headers().contains_key("Authorization"));
                assert_eq!(
                    request.headers().get("Prefer").map(|v| v.to_str().unwrap()),
                    preference
                );
            }
            for method in [
                reqwest::Method::GET,
                reqwest::Method::POST,
                reqwest::Method::PATCH,
            ] {
                let request = provider
                    .request(method, &format!("{GRAPH}/me/messages"))
                    .build()
                    .unwrap();
                assert_eq!(
                    request.headers().get("Prefer").map(|v| v.to_str().unwrap()),
                    preference
                );
            }
        }
    }

    #[tokio::test]
    async fn graph_thread_pages_include_later_owner_participation_and_newest_inbound() {
        let first = format!("{GRAPH}/me/messages?$filter=fixture");
        let second = format!("{GRAPH}/me/messages?$skiptoken=next");
        let mut visited = Vec::new();
        let messages = message_pages(first.clone(), |url| {
            visited.push(url.clone());
            let page = if url == first {
                json!({"value":[{
                    "id":"old-inbound", "conversationId":"thread-1", "isDraft":false,
                    "from":{"emailAddress":{"address":"sender@example.edu"}},
                    "receivedDateTime":"2026-01-01T12:00:00Z"
                }], "@odata.nextLink":second})
            } else {
                assert_eq!(url, second);
                json!({"value":[{
                    "id":"new-inbound", "conversationId":"thread-1", "isDraft":false,
                    "from":{"emailAddress":{"address":"sender@example.edu"}},
                    "receivedDateTime":"2026-01-02T12:00:00Z"
                }, {
                    "id":"owner-reply", "conversationId":"thread-1", "isDraft":false,
                    "from":{"emailAddress":{"address":"owner@example.com"}},
                    "receivedDateTime":"2026-01-03T12:00:00Z"
                }]})
            };
            std::future::ready(Ok(page))
        })
        .await
        .unwrap();
        assert_eq!(visited, [first, second]);
        // This same page walker feeds the folder-scoped restore listing.
        assert_eq!(
            messages
                .iter()
                .map(|m| m["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["old-inbound", "new-inbound", "owner-reply"]
        );
        let emails: Vec<_> = messages.iter().map(parse_outlook_message).collect();
        let metadata =
            crate::types::ThreadMetadata::from_emails(&emails, Some("owner@example.com"));
        assert_eq!(metadata.owner_participated, Some(true));
        assert_eq!(
            metadata.newest_inbound_provider_id.as_deref(),
            Some("new-inbound")
        );
    }

    #[tokio::test]
    async fn graph_thread_pages_fail_closed_on_later_errors_and_bad_envelopes() {
        for later in [
            Err(MailError::ApiError {
                status: 503,
                message: "fixture failure".into(),
            }),
            Ok(json!({"error":{"code":"fixture"}})),
            Ok(json!({"value":[], "@odata.nextLink":123})),
            Ok(json!({"value":[], "@odata.nextLink":"https://example.com/untrusted"})),
            Ok(json!({"value":[], "@odata.nextLink":format!("{GRAPH}/me/messages?next")})),
        ] {
            let mut replies = vec![Ok(json!({"value":[{"id":"first"}], "@odata.nextLink":format!("{GRAPH}/me/messages?next")})), later].into_iter();
            let result = message_pages(format!("{GRAPH}/me/messages"), |_| {
                std::future::ready(replies.next().expect("no request past a bad page"))
            })
            .await;
            assert!(result.is_err());
        }
    }
    fn restore_fixture(id: &str, source: &str, sender: &str, draft: bool) -> Value {
        json!({"id":id, "fixtureFolder":source, "isDraft":draft,
            "from":{"emailAddress":{"address":sender}}})
    }

    #[tokio::test]
    async fn restores_are_source_scoped_paginated_and_route_each_message_to_its_role() {
        for source in ["archive", "deleteditems"] {
            let mailbox = [
                restore_fixture("incoming", source, "sender@example.edu", false),
                restore_fixture("outgoing", source, "OWNER@example.com", false),
                restore_fixture("draft", source, "owner@example.com", true),
                restore_fixture("untouched-inbox", "inbox", "sender@example.edu", false),
                restore_fixture("untouched-sent", "sentitems", "owner@example.com", false),
                restore_fixture("untouched-draft", "drafts", "owner@example.com", true),
                restore_fixture(
                    "untouched-other-source",
                    if source == "archive" {
                        "deleteditems"
                    } else {
                        "archive"
                    },
                    "sender@example.edu",
                    false,
                ),
            ];
            let mut reads = Vec::new();
            let mut moves = Vec::new();
            let outcome = restore_conversation("thread'1", source, Some("owner@example.com"), |url| {
                let parsed = reqwest::Url::parse(&url).unwrap();
                assert_eq!(parsed.path(), format!("/v1.0/me/mailFolders/{source}/messages"));
                let query: std::collections::BTreeMap<_, _> = parsed.query_pairs().into_owned().collect();
                assert_eq!(query["$filter"], "conversationId eq 'thread''1'");
                assert_eq!(query["$select"], "id,isDraft,from");
                let offset = if query.contains_key("$skiptoken") { 2 } else { 0 };
                // The fixture server selects by the requested folder. An
                // unscoped /me/messages listing fails the path assertion.
                let selected: Vec<_> = mailbox.iter().filter(|m| m["fixtureFolder"] == source).skip(offset).take(2).cloned().collect();
                let page = if offset == 0 {
                    json!({"value":selected, "@odata.nextLink":format!("{url}&$skiptoken=page2")})
                } else { json!({"value":selected}) };
                reads.push(url);
                std::future::ready(Ok(page))
            }, |id, folder| {
                moves.push((id, folder));
                std::future::ready(Ok(()))
            }).await.unwrap();
            assert_eq!(reads.len(), 2);
            assert_eq!(
                moves,
                [
                    ("incoming".into(), "inbox"),
                    ("outgoing".into(), "sentitems"),
                    ("draft".into(), "drafts")
                ]
            );
            assert_eq!(
                outcome,
                RestoreOutcome {
                    moved: 3,
                    left_in_place: 0,
                    failed: 0,
                }
            );
        }
    }

    #[tokio::test]
    async fn restore_unknown_owner_keeps_ambiguous_mail_and_reports_it() {
        for source in ["archive", "deleteditems"] {
            for address in [None, Some(""), Some("  ")] {
                let mut moves = Vec::new();
                let outcome = restore_conversation(
                    "thread-1",
                    source,
                    address,
                    |_| {
                        std::future::ready(Ok(json!({"value":[
                            restore_fixture("incoming", source, "sender@example.edu", false),
                            restore_fixture("outgoing", source, "owner@example.com", false),
                            restore_fixture("draft", source, "owner@example.com", true)
                        ]})))
                    },
                    |id, folder| {
                        moves.push((id, folder));
                        std::future::ready(Ok(()))
                    },
                )
                .await
                .unwrap();
                assert_eq!(moves, [("draft".into(), "drafts")]);
                assert_eq!(
                    outcome,
                    RestoreOutcome {
                        moved: 1,
                        left_in_place: 2,
                        failed: 0,
                    }
                );
            }
        }
        // No moves is still a reportable result when all destinations are
        // ambiguous; do not claim a successful inbox restore or a 404.
        let outcome = restore_conversation("thread-1", "archive", None, |_| {
            std::future::ready(Ok(json!({"value":[restore_fixture("ambiguous", "archive", "sender@example.edu", false)]})))
        }, |_, _| std::future::ready(Err(MailError::InvalidInput("must not move".into())))).await.unwrap();
        assert_eq!(
            outcome,
            RestoreOutcome {
                moved: 0,
                left_in_place: 1,
                failed: 0,
            }
        );
    }

    #[test]
    fn restore_requires_sender_and_draft_evidence() {
        assert_eq!(
            restore_destination(&json!({"isDraft":false}), Some("owner@example.com")),
            None
        );
        assert_eq!(
            restore_destination(
                &json!({"from":{"emailAddress":{"address":"sender@example.edu"}}}),
                Some("owner@example.com")
            ),
            None
        );
        assert_eq!(
            restore_destination(&json!({"isDraft":true}), None),
            Some("drafts")
        );
    }

    #[tokio::test]
    async fn restore_reads_every_page_before_any_move_and_counts_failed_moves() {
        let mut calls = 0;
        let result = restore_conversation("thread-1", "archive", Some("owner@example.com"), |url| {
            calls += 1;
            std::future::ready(if calls == 1 {
                Ok(json!({"value":[restore_fixture("incoming", "archive", "sender@example.edu", false)], "@odata.nextLink":format!("{url}&$skiptoken=next")}))
            } else { Err(MailError::ApiError { status:503, message:"fixture unavailable".into() }) })
        }, |_, _| {
            panic!("no move before the entire source folder was read");
            #[allow(unreachable_code)]
            std::future::ready(Ok(()))
        }).await;
        assert!(result.is_err());
        let outcome = restore_conversation(
            "thread-1",
            "archive",
            Some("owner@example.com"),
            |_| {
                std::future::ready(Ok(json!({"value":[
                    restore_fixture("moved", "archive", "sender@example.edu", false),
                    restore_fixture("failed", "archive", "owner@example.com", false)
                ]})))
            },
            |id, _| {
                std::future::ready(if id == "failed" {
                    Err(MailError::ApiError {
                        status: 503,
                        message: "fixture unavailable".into(),
                    })
                } else {
                    Ok(())
                })
            },
        )
        .await
        .unwrap();
        assert_eq!(
            outcome,
            RestoreOutcome {
                moved: 1,
                left_in_place: 0,
                failed: 1,
            }
        );
    }
}

#[cfg(test)]
mod attachment_tests {
    use super::*;

    #[tokio::test]
    async fn sign_in_includes_filed_mail_but_graph_cannot_prove_the_headers_whole() {
        let q = crate::signin::Query {
            to: "owner@acme.example".into(),
            from: "send@acme.example".into(),
            since: 1,
        };
        let provider = scripted(vec![json!({"value":[{
            "id":"filed","from":{"emailAddress":{"address":q.from}},
            "toRecipients":[{"emailAddress":{"address":q.to}}],
            "receivedDateTime":"1970-01-01T00:00:03Z","isDraft":false,
            "internetMessageHeaders":[{"name":"Authentication-Results","value":"spf=pass; dmarc=pass header.from=acme.example; compauth=pass"}]
        }]})]);
        let rows = json!(provider.sign_in(&q).await.unwrap());
        assert_eq!(rows[0]["received"], 3);
        assert_eq!(rows[0]["trusted"], false);
        assert_eq!(rows[0]["why"], crate::authenticated::OUTLOOK);
        let reads = provider.scripted_reads.as_ref().unwrap().lock().unwrap();
        assert!(reads.urls[0].contains("/me/messages?"));
    }

    fn scripted(pages: Vec<Value>) -> OutlookProvider {
        let mut provider = OutlookProvider::new("fixture-token".into());
        provider.scripted_reads = Some(std::sync::Arc::new(std::sync::Mutex::new(ScriptedReads {
            urls: Vec::new(),
            pages: pages.into_iter().map(Ok).collect(),
        })));
        provider
    }

    #[test]
    fn review_delivery_quiet_mail_needs_no_draft_or_receipt() {
        let msg = outgoing_message(
            "crew@example.org",
            "Reminder",
            "<p>Tomorrow</p>",
            None,
            None,
        );
        let request = OutlookProvider::new("fixture-token".into())
            .send_mail_request(msg.clone())
            .build()
            .unwrap();
        assert_eq!(request.url().path(), "/v1.0/me/sendMail");
        let data: Value =
            serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(data, json!({"message":msg,"saveToSentItems":true}));
    }

    #[tokio::test]
    async fn review_delivery_headerless_graph_messages_use_class_when_available() {
        let after = "2026-03-09T12:00:00Z".parse().unwrap();
        let normal = json!({"id":"one","conversationId":"thread","isDraft":false,
            "from":{"emailAddress":{"address":"crew@example.org"}},
            "receivedDateTime":"2026-03-09T12:00:01Z"});
        let mut automatic = normal.clone();
        automatic["id"] = json!("two");
        automatic["singleValueExtendedProperties"] =
            json!([{"value":"IPM.Note.Rules.OofTemplate.Microsoft"}]);
        let provider = scripted(vec![json!({"value":[normal,automatic]})]);
        let rows = json!(provider
            .arrivals("thread", "owner@example.org", after)
            .await
            .unwrap());
        assert_eq!(rows[0]["automatic"], false);
        assert_eq!(rows[1]["automatic"], true);
        for broken in [
            json!([]),
            json!([{"id":"one"}]),
            json!([{"conversationId":"wrong"}]),
        ] {
            let provider = scripted(vec![json!({"value":broken})]);
            assert!(provider
                .arrivals("thread", "owner@example.org", after)
                .await
                .is_err());
        }
    }

    #[tokio::test]
    async fn review_delivery_bad_neighbour_cannot_hide_an_answer() {
        let after = "2026-03-09T12:00:00Z".parse().unwrap();
        let answer = json!({"id":"answer","conversationId":"thread","isDraft":false,
            "from":{"emailAddress":{"address":"crew@example.org"}},
            "receivedDateTime":"2026-03-09T12:00:01Z","internetMessageHeaders":[{"name":"From","value":"crew@example.org"}]});
        let mut bad = answer.clone();
        bad["id"] = json!("other");
        bad["from"] = json!({"emailAddress":{"name":"unknown display"}});
        bad["internetMessageHeaders"] = json!([{"name":42}]);
        let provider = scripted(vec![
            json!({"value":[bad,{"conversationId":"thread"},answer]}),
        ]);
        let rows = json!(provider
            .arrivals("thread", "owner@example.org", after)
            .await
            .unwrap());
        assert_eq!(rows.as_array().unwrap().len(), 3);
        assert_eq!(rows[0], json!({"other_id":"other"}));
        assert!(rows[1]["other_id"]
            .as_str()
            .unwrap()
            .starts_with("unknown-"));
        assert_eq!(rows[2]["sender"], "crew@example.org");
        assert!(!rows.to_string().contains("unknown display"));
    }

    #[tokio::test]
    async fn outlook_reply_metadata_excludes_owner_and_detects_oof() {
        let msg = |from: &str| {
            json!({"conversationId":"thread","id":"answer","isDraft":false,
            "from":{"emailAddress":{"address":from,"name":"unknown display"}},
            "receivedDateTime":"2026-03-09T12:00:01Z","internetMessageHeaders":[{"name":"From","value":from}],
            "singleValueExtendedProperties":[{"value":"IPM.Note.Rules.OofTemplate.Microsoft"}]})
        };
        let provider = scripted(vec![
            json!({"value":[msg("OWNER@example.org"),msg("crew@example.org")]}),
        ]);
        let rows = json!(provider
            .arrivals(
                "thread",
                "owner@example.org",
                "2026-03-09T12:00:00Z".parse().unwrap()
            )
            .await
            .unwrap());
        assert_eq!(
            rows,
            json!([{"id":"answer","sender":"crew@example.org","received":"2026-03-09T12:00:01Z","automatic":true}])
        );
        let url = &provider
            .scripted_reads
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .urls[0];
        assert!(!url.contains("body") && !url.contains("subject"));
    }
    #[test]
    fn a_listing_keeps_files_emails_and_links_sorted_and_leaves_out_inline_files() {
        let listed = attachments_of(&[
            json!({"@odata.type": "#microsoft.graph.fileAttachment", "id": "b", "name": "quote.pdf",
                   "contentType": "application/pdf", "size": 2048, "isInline": false}),
            json!({"@odata.type": "#microsoft.graph.fileAttachment", "id": "c", "name": "image001.png",
                   "contentType": "image/png", "size": 900, "isInline": true}),
            json!({"@odata.type": "#microsoft.graph.itemAttachment", "id": "d", "name": "Fwd: PO",
                   "contentType": null, "size": 5000, "isInline": false}),
            json!({"@odata.type": "#microsoft.graph.referenceAttachment", "id": "e", "name": "Budget.xlsx",
                   "size": 300, "isInline": false}),
            json!({"@odata.type": "#microsoft.graph.somethingNew", "id": "f", "name": "x"}),
            json!({"id": "g", "name": "untyped", "size": 7}),
        ]);
        let shown: Vec<(&str, AttachmentKind, Option<u64>)> = listed
            .iter()
            .map(|a| (a.name.as_str(), a.kind, a.size))
            .collect();
        assert_eq!(
            shown,
            [
                ("Budget.xlsx", AttachmentKind::Link, None),
                ("Fwd: PO", AttachmentKind::Message, Some(5000)),
                ("quote.pdf", AttachmentKind::File, Some(2048)),
                ("untyped", AttachmentKind::Unknown, None),
                ("x", AttachmentKind::Unknown, None),
            ]
        );
    }

    #[tokio::test]
    async fn the_inline_pictures_the_body_names_are_read_within_the_caps() {
        let file = "#microsoft.graph.fileAttachment";
        let listed = |id: &str| json!({"@odata.type": file, "id": id, "contentType": "image/png", "size": 4, "isInline": true});
        let read = |cid: &str, data: &str| json!({"contentId": cid, "contentType": "IMAGE/PNG", "contentBytes": data});
        let provider = scripted(vec![
            json!({"value": [listed("a"), listed("b"), listed("c"), listed("d"), listed("e"), listed("f")]}),
            read("<logo@shop.example>", "AAAAAA=="),
            read("unasked", "AQEBAQ=="),
            read("logo@shop.example", "AgICAg=="),
            read("understated", "AwMDAwMDAwM="),
            read("scan", "BAQEBA=="),
        ]);
        let wanted: Vec<String> = ["logo@shop.example", "understated", "scan", "never-there"]
            .map(String::from)
            .into();
        let ends = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        let got = provider
            .inline_pictures("m1", &wanted, 4, 8, 60, ends)
            .await
            .unwrap();
        let seen: Vec<(&str, &str, &[u8])> = got
            .iter()
            .map(|p| {
                (
                    p.content_id.as_str(),
                    p.mime_type.as_str(),
                    p.bytes.as_slice(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("logo@shop.example", "image/png", &[0u8; 4][..]),
                ("scan", "image/png", &[4u8; 4][..])
            ],
            "not the unasked one, a second of the same id, or one larger than it said"
        );
        let script = provider.scripted_reads.as_ref().unwrap().lock().unwrap();
        assert_eq!(
            script.urls.len(),
            6,
            "the sixth is not read: the total is met"
        );
        assert!(script.urls[0].contains("/me/messages/m1/attachments?$select="));
        assert!(script.urls[5].ends_with("/me/messages/m1/attachments/e"));
    }

    #[tokio::test]
    async fn only_a_message_with_attachments_is_listed_and_a_file_is_fetched() {
        let provider = scripted(vec![
            json!({"value": [{"@odata.type": "#microsoft.graph.fileAttachment", "id": "att-1",
                              "name": "quote.pdf", "contentType": "application/pdf", "size": 4}]}),
            json!({"contentBytes": "JVBERg=="}),
        ]);
        let mut with = parse_outlook_message(&json!({"id": "m1", "hasAttachments": true}));
        let without = parse_outlook_message(&json!({"id": "m2", "hasAttachments": false}));
        let mut emails = vec![without, with.clone()];
        provider.list_attachments(&mut emails).await.unwrap();
        assert!(emails[0].attachments.is_empty());
        assert_eq!(emails[1].attachments[0].handle, "att-1");
        with.attachments = emails[1].attachments.clone();
        let bytes = provider
            .attachment_bytes("m1", &with.attachments[0])
            .await
            .unwrap();
        assert_eq!(bytes, b"%PDF");
        let script = provider.scripted_reads.as_ref().unwrap().lock().unwrap();
        assert_eq!(
            script.urls.len(),
            2,
            "one listing, for the message that has any"
        );
        assert!(script.urls[0].contains("/me/messages/m1/attachments?$select="));
        assert!(script.urls[1].ends_with("/me/messages/m1/attachments/att-1"));
    }

    #[tokio::test]
    async fn a_link_is_refused_without_a_request() {
        let provider = scripted(vec![]);
        let link = Attachment {
            name: "Budget.xlsx".into(),
            mime_type: "application/octet-stream".into(),
            size: None,
            kind: AttachmentKind::Link,
            handle: "e".into(),
        };
        let err = provider.attachment_bytes("m1", &link).await.unwrap_err();
        assert!(err.to_string().contains("OneDrive or SharePoint"), "{err}");
    }
}

#[cfg(test)]
mod forward_tests {
    use super::*;
    use std::sync::Mutex;

    /// A tenant at the forward seam: the draft `createForward` makes holds
    /// `files`, and the reads give back what the patches and deletes left.
    #[derive(Default)]
    struct Forwards {
        calls: Mutex<Vec<String>>,
        files: Mutex<Vec<Value>>,
        recipients: Mutex<Value>,
        /// Graph keeps a Cc of its own deriving, whatever the patch says.
        keeps_cc: bool,
        /// A delete Graph acknowledges and does not do.
        ignores_deletes: bool,
        lost_ack: bool,
        no_thread: bool,
        failed_read: bool,
    }

    impl Forwards {
        fn with_files(files: &[(&str, &str, bool)]) -> Self {
            let f = Forwards::default();
            *f.files.lock().unwrap() = files
                .iter()
                .map(|(id, name, inline)| json!({"id": id, "name": name, "isInline": inline}))
                .collect();
            f
        }
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
        fn log(&self, s: String) {
            self.calls.lock().unwrap().push(s);
        }
    }

    impl DraftReply for Forwards {
        async fn create_reply(&self, message_id: &str) -> Result<String, MailError> {
            self.log(format!("reply {message_id}"));
            Ok("draft-1".into())
        }
        async fn patch_draft(&self, draft: &str, patch: &Value) -> Result<(), MailError> {
            self.log(format!("patch {draft}"));
            let mut read = patch.clone();
            if self.keeps_cc {
                read["ccRecipients"] = json!([{"emailAddress": {"address": "cc@example.net"}}]);
            }
            *self.recipients.lock().unwrap() = read;
            Ok(())
        }
        async fn draft_recipients(&self, draft: &str) -> Result<Value, MailError> {
            self.log(format!("read {draft}"));
            if self.failed_read {
                return Err(MailError::ParseError("no readback".into()));
            }
            let mut read = self.recipients.lock().unwrap().clone();
            if !self.no_thread {
                read["conversationId"] = json!("thread");
            }
            if read.get("toRecipients").is_none() {
                read["toRecipients"] = json!(recipients("other@example.org"));
                read["ccRecipients"] = json!([]);
                read["bccRecipients"] = json!([]);
            }
            Ok(read)
        }
        async fn send_draft(&self, draft: &str) -> Result<(), MailError> {
            self.log(format!("send {draft}"));
            if self.lost_ack {
                return Err(MailError::ApiError {
                    status: 503,
                    message: "unknown".into(),
                });
            }
            Ok(())
        }
        async fn delete_draft(&self, draft: &str) -> Result<(), MailError> {
            self.log(format!("delete {draft}"));
            Ok(())
        }
    }

    impl DraftForward for Forwards {
        async fn create_forward(&self, message_id: &str) -> Result<String, MailError> {
            self.log(format!("forward {message_id}"));
            Ok("draft-1".into())
        }
        async fn draft_attachments(&self, draft: &str) -> Result<Vec<Value>, MailError> {
            self.log(format!("files {draft}"));
            Ok(self.files.lock().unwrap().clone())
        }
        async fn delete_attachment(&self, _: &str, attachment: &str) -> Result<(), MailError> {
            self.log(format!("drop {attachment}"));
            if !self.ignores_deletes {
                self.files.lock().unwrap().retain(|f| f["id"] != attachment);
            }
            Ok(())
        }
        async fn draft_body(&self, draft: &str) -> Result<String, MailError> {
            self.log(format!("body {draft}"));
            Ok("<html><body class=\"x\"><p>original</p></body></html>".into())
        }
    }

    fn to() -> Vec<String> {
        vec!["finance@example.edu".to_string()]
    }

    impl DraftFiles for Forwards {
        async fn create_draft(&self, message: &Value) -> Result<Value, MailError> {
            self.log(format!(
                "draft to {}",
                message["toRecipients"][0]["emailAddress"]["address"]
            ));
            Ok(
                json!({"id":"draft-1","conversationId":(!self.no_thread).then_some("thread"),"toRecipients":message["toRecipients"],"ccRecipients":[],"bccRecipients":[]}),
            )
        }
        async fn create_reply_all(&self, message_id: &str) -> Result<String, MailError> {
            self.log(format!("reply-all {message_id}"));
            Ok("draft-1".into())
        }
        async fn add_file(&self, _: &str, file: &OutFile) -> Result<(), MailError> {
            self.log(format!("add {}", file.name));
            if !self.ignores_deletes {
                let id = format!("f{}", self.files.lock().unwrap().len());
                self.files
                    .lock()
                    .unwrap()
                    .push(json!({"id": id, "name": file.name, "isInline": false}));
            }
            Ok(())
        }
    }

    fn receipt(name: &str) -> OutFile {
        OutFile {
            name: name.into(),
            mime_type: "application/pdf".into(),
            bytes: b"%PDF".to_vec(),
        }
    }

    #[tokio::test]
    async fn review_delivery_receipt_is_optional_but_the_safety_checks_still_block() {
        let to = "crew@example.org";
        for no_thread in [true, false] {
            let f = Forwards {
                no_thread,
                ..Default::default()
            };
            let mut msg = json!({"toRecipients": recipients(to)});
            if !no_thread {
                msg["toRecipients"][0]["emailAddress"]["address"] = Value::Null;
            }
            let receipt = send_with_files(&f, Outgoing::New(msg), "", &[])
                .await
                .unwrap();
            assert_eq!(f.calls().last().unwrap(), "send draft-1");
            assert!(receipt.is_none());
        }
        let only = Exactly::one(to);
        for (held, failed_read, allowed) in [
            (true, false, true),
            (true, true, false),
            (false, true, true),
        ] {
            let f = Forwards {
                no_thread: true,
                failed_read,
                ..Default::default()
            };
            let reply = Outgoing::Reply {
                message_id: "m",
                reply_all: false,
                only: held.then_some(&only),
            };
            let result = send_with_files(&f, reply, "", &[]).await;
            assert_eq!(result.is_ok(), allowed);
            assert!(result.ok().flatten().is_none());
            assert_eq!(f.calls().iter().any(|c| c.starts_with("send")), allowed);
        }
        let mut extra = Forwards::with_files(&[("extra", "other.pdf", false)]);
        extra.no_thread = true;
        let msg = json!({"toRecipients": recipients(to)});
        assert!(send_with_files(&extra, Outgoing::New(msg), "", &[])
            .await
            .is_err());
        assert!(!extra.calls().iter().any(|c| c.starts_with("send")));
    }

    #[tokio::test]
    async fn outlook_reply_wait_new_mail_gets_created_thread_and_dispatches_at_most_once() {
        let message = || Outgoing::New(json!({"toRecipients":recipients("crew@example.org")}));
        let f = Forwards::default();
        let sent = send_with_files(&f, message(), "", &[])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(sent.message_id, "draft-1");
        assert_eq!(sent.thread_id, "thread");
        assert_eq!(sent.recipients, ["crew@example.org"]);
        assert!(f.calls()[0].starts_with("draft to"));
        assert_eq!(f.calls().last().unwrap(), "send draft-1");
        let lost = Forwards {
            lost_ack: true,
            ..Default::default()
        };
        let error = send_with_files(&lost, message(), "", &[])
            .await
            .unwrap_err();
        assert!(!error.is_auth_expiry());
        assert_eq!(
            lost.calls()
                .iter()
                .filter(|s| s.starts_with("send"))
                .count(),
            1
        );
        assert_eq!(lost.calls().last().unwrap(), "send draft-1");
        // A forward and a held reply too: a lost acknowledgement leaves the
        // copy in Sent Items, which is where the owner is told to look.
        let lost = Forwards {
            lost_ack: true,
            files: Mutex::new(vec![]),
            ..Default::default()
        };
        let to = ["crew@example.org".to_string()];
        let e = forward_to(&lost, "m-1", &to, "", &[]).await.unwrap_err();
        assert!(!matches!(
            e,
            MailError::NotSent(_) | MailError::InvalidInput(_)
        ));
        assert_eq!(lost.calls().last().unwrap(), "send draft-1");
        // The opposite failure, driven from the start: the provider fails
        // while the draft is being checked, so it is cleared away unsent.
        let early = Forwards {
            failed_read: true,
            ..Default::default()
        };
        let e = forward_to(&early, "m-1", &to, "", &[]).await.unwrap_err();
        assert!(matches!(e, MailError::NotSent(_)), "{e:?}");
        assert_eq!(early.calls().last().unwrap(), "delete draft-1");
        assert!(!early.calls().iter().any(|c| c.starts_with("send")));
        let only = Exactly::one("crew@example.org");
        assert!(reply_to_only(&lost, "m-1", "<p>x</p>", &only)
            .await
            .is_err());
        assert_eq!(lost.calls().last().unwrap(), "send draft-1");
        // Failing before the delivery says nothing was sent, whatever the
        // provider answered; an expired token still says so by its own name.
        for (status, not_sent) in [(500, true), (403, true), (401, false)] {
            let e = MailError::ApiError {
                status,
                message: "no draft".into(),
            }
            .before_sending();
            assert_eq!(matches!(e, MailError::NotSent(_)), not_sent, "{status}");
        }
        let before = Forwards::with_files(&[("unexpected", "extra.pdf", false)]);
        assert!(send_with_files(&before, message(), "", &[]).await.is_err());
        assert!(!before.calls().iter().any(|s| s.starts_with("send")));
        before.files.lock().unwrap().clear();
        send_with_files(&before, message(), "", &[]).await.unwrap();
        assert_eq!(
            before
                .calls()
                .iter()
                .filter(|s| s.starts_with("send"))
                .count(),
            1
        );
    }
    /// A new message with files: the draft, each file, the list read back,
    /// then the send — and never a send before the read.
    #[tokio::test]
    async fn a_send_with_files_reads_the_draft_back_before_it_leaves() {
        let f = Forwards::default();
        let message = json!({"toRecipients": [{"emailAddress": {"address": "ines@example.edu"}}]});
        let files = [receipt("parking.pdf"), receipt("flight.pdf")];
        send_with_files(&f, Outgoing::New(message), "<p>hi</p>", &files)
            .await
            .unwrap();
        assert_eq!(
            f.calls(),
            vec![
                "draft to \"ines@example.edu\"",
                "add parking.pdf",
                "add flight.pdf",
                "files draft-1",
                "send draft-1"
            ]
        );
    }

    /// A file Graph acknowledged and did not keep, or one already on the
    /// draft that nobody chose, stops the send and deletes the draft.
    #[tokio::test]
    async fn a_draft_whose_files_are_not_the_reviewed_set_is_deleted_unsent() {
        let lost = Forwards {
            ignores_deletes: true, // this fake's switch for "acknowledges, does nothing"
            ..Forwards::default()
        };
        let message = json!({"toRecipients": recipients("other@example.org")});
        let err = send_with_files(
            &lost,
            Outgoing::New(message.clone()),
            "",
            &[receipt("a.pdf")],
        )
        .await
        .unwrap_err();
        assert!(format!("{err}").contains("so it was not sent"), "{err}");
        assert_eq!(lost.calls().last().unwrap(), "delete draft-1");
        assert!(!lost.calls().iter().any(|c| c.starts_with("send")));

        let extra = Forwards::with_files(&[("x", "stowaway.pdf", false)]);
        let what = Outgoing::Reply {
            message_id: "m-1",
            reply_all: false,
            only: None,
        };
        let err = send_with_files(&extra, what, "<p>hi</p>", &[receipt("a.pdf")])
            .await
            .unwrap_err();
        assert!(format!("{err}").contains("stowaway.pdf"), "{err}");
        assert!(!extra.calls().iter().any(|c| c.starts_with("send")));
    }

    /// A reply with files keeps the quoted message under the owner's words,
    /// and a reply narrowed to one recipient is still read back.
    #[tokio::test]
    async fn a_reply_with_files_keeps_the_quote_and_its_narrowing() {
        let f = Forwards::default();
        let what = Outgoing::Reply {
            message_id: "m-1",
            reply_all: true,
            only: None,
        };
        send_with_files(&f, what, "<p>Attached.</p>", &[receipt("a.pdf")])
            .await
            .unwrap();
        assert_eq!(
            f.calls(),
            vec![
                "reply-all m-1",
                "body draft-1",
                "patch draft-1",
                "read draft-1",
                "add a.pdf",
                "files draft-1",
                "send draft-1"
            ]
        );
        let body = f.recipients.lock().unwrap()["body"]["content"].clone();
        assert_eq!(
            body,
            "<html><body class=\"x\"><div><p>Attached.</p></div><br><p>original</p></body></html>"
        );
        // Narrowed, and Graph kept a Cc: refused before any file is added.
        let cc = Forwards {
            keeps_cc: true,
            ..Forwards::default()
        };
        let what = Outgoing::Reply {
            message_id: "m-1",
            reply_all: false,
            only: Some(&Exactly::one("ines@example.edu")),
        };
        assert!(send_with_files(&cc, what, "x", &[receipt("a.pdf")])
            .await
            .is_err());
        assert!(!cc
            .calls()
            .iter()
            .any(|c| c.starts_with("add") || c.starts_with("send")));
    }

    #[tokio::test]
    async fn readdressed_outlook_reply_sends_only_the_list_read_back() {
        let messages = [parse_outlook_message(&json!({
            "id":"m1", "conversationId":"t1",
            "from":{"emailAddress":{"address":"sender@example.edu"}}
        }))];
        let args = json!({"recipients":{
            "to":["desk@example.edu"], "cc":["chair@example.edu"],
            "answers":{"id":"m1","from":"sender@example.edu"}
        }});
        let (target, only) =
            crate::unified::reviewed_reply(&args, "t1", &messages, None, true, false).unwrap();
        let f = Forwards::default();
        let what = Outgoing::Reply {
            message_id: &target.provider_id,
            reply_all: false,
            only: only.as_ref(),
        };
        send_with_files(&f, what, "<p>Yes.</p>", &[]).await.unwrap();
        let sent = f.recipients.lock().unwrap();
        assert_eq!(
            sent["toRecipients"],
            json!([{"emailAddress":{"address":"desk@example.edu"}}])
        );
        assert_eq!(
            sent["ccRecipients"],
            json!([{"emailAddress":{"address":"chair@example.edu"}}])
        );
        assert_eq!(sent["bccRecipients"], json!([]));
        assert_eq!(
            f.calls(),
            [
                "reply m1",
                "body draft-1",
                "patch draft-1",
                "read draft-1",
                "files draft-1",
                "send draft-1"
            ]
        );
    }

    /// A reply to the owner's own message carries no file and still goes
    /// by this draft: the message's recipients are put on it and read back,
    /// and the quoted message stays under the owner's words.
    #[tokio::test]
    async fn a_reply_to_named_recipients_with_no_file_keeps_the_quote() {
        let only = Exactly {
            to: vec!["priya@example.edu".into(), "bob@example.com".into()],
            cc: vec![],
        };
        let f = Forwards::default();
        let what = Outgoing::Reply {
            message_id: "m-1",
            reply_all: false,
            only: Some(&only),
        };
        send_with_files(&f, what, "<p>Here it is.</p>", &[])
            .await
            .unwrap();
        let calls = f.calls();
        assert_eq!(calls.first().unwrap(), "reply m-1");
        assert_eq!(calls.last().unwrap(), "send draft-1");
        assert!(!calls.iter().any(|c| c.starts_with("add")), "{calls:?}");
        let sent = f.recipients.lock().unwrap().clone();
        assert_eq!(
            sent["toRecipients"],
            json!([
                {"emailAddress": {"address": "priya@example.edu"}},
                {"emailAddress": {"address": "bob@example.com"}},
            ])
        );
        assert_eq!(
            sent["body"]["content"],
            "<html><body class=\"x\"><div><p>Here it is.</p></div><br><p>original</p></body></html>"
        );
    }

    #[tokio::test]
    async fn a_forward_carries_exactly_the_chosen_files_and_its_inline_ones() {
        let f = Forwards::with_files(&[
            ("a1", "Quote.pdf", false),
            ("a2", "PO-1.pdf", false),
            ("a3", "logo.png", true),
        ]);
        forward_to(&f, "m-1", &to(), "<p>FYI</p>", &["PO-1.pdf".to_string()])
            .await
            .unwrap();
        assert_eq!(
            f.calls(),
            vec![
                "forward m-1",
                "files draft-1",
                "drop a1",
                "body draft-1",
                "patch draft-1",
                "read draft-1",
                "files draft-1",
                "send draft-1"
            ]
        );
        let sent = f.recipients.lock().unwrap().clone();
        assert_eq!(
            sent["body"]["content"],
            "<html><body class=\"x\"><div><p>FYI</p></div><br><p>original</p></body></html>"
        );
        assert_eq!(
            sent["toRecipients"][0]["emailAddress"]["address"],
            "finance@example.edu"
        );
    }

    #[tokio::test]
    async fn a_delete_graph_did_not_do_is_never_sent() {
        let f = Forwards {
            ignores_deletes: true,
            ..Forwards::with_files(&[("a1", "Quote.pdf", false), ("a2", "PO-1.pdf", false)])
        };
        let err = forward_to(&f, "m-1", &to(), "", &["PO-1.pdf".to_string()])
            .await
            .unwrap_err();
        assert!(err.to_string().contains("not sent"), "{err}");
        assert!(!f.calls().iter().any(|c| c.starts_with("send")));
        assert_eq!(f.calls().last().unwrap(), "delete draft-1");
    }

    #[tokio::test]
    async fn a_recipient_graph_added_is_never_sent() {
        let f = Forwards {
            keeps_cc: true,
            ..Forwards::with_files(&[])
        };
        assert!(forward_to(&f, "m-1", &to(), "", &[]).await.is_err());
        assert!(!f.calls().iter().any(|c| c.starts_with("send")));
        assert_eq!(f.calls().last().unwrap(), "delete draft-1");
    }

    #[tokio::test]
    async fn a_file_the_draft_lacks_stops_the_forward_before_any_change() {
        let f = Forwards::with_files(&[("a1", "Quote.pdf", false)]);
        assert!(forward_to(&f, "m-1", &to(), "", &["PO-1.pdf".to_string()])
            .await
            .is_err());
        assert_eq!(
            f.calls(),
            vec!["forward m-1", "files draft-1", "delete draft-1"]
        );
    }

    /// Two files of one name cannot be told apart on the draft, whose ids
    /// are not the original's: one of them is refused, never guessed at.
    #[test]
    fn two_files_of_one_name_go_together_or_not_at_all() {
        let listed = vec![
            json!({"id": "a1", "name": "scan.pdf", "isInline": false}),
            json!({"id": "a2", "name": "scan.pdf", "isInline": false}),
            json!({"id": "a3", "name": "terms.pdf", "isInline": false}),
        ];
        let one = ["scan.pdf".to_string()];
        let both = ["scan.pdf".to_string(), "scan.pdf".to_string()];
        assert!(files_to_delete(&listed, &one)
            .unwrap_err()
            .contains("cannot be told apart"));
        assert_eq!(files_to_delete(&listed, &both).unwrap(), vec!["a3"]);
        assert_eq!(
            files_to_delete(&listed, &[]).unwrap(),
            vec!["a1", "a2", "a3"]
        );
        assert!(files_refusal(&listed[..2], &one).is_some());
        assert!(files_refusal(&listed[..2], &both).is_none());
    }

    #[test]
    fn recipients_are_compared_as_a_set_and_unknown_refuses() {
        let read = json!({
            "toRecipients": [
                {"emailAddress": {"address": "B@example.com"}},
                {"emailAddress": {"address": "a@example.com"}}
            ],
            "ccRecipients": [], "bccRecipients": []
        });
        let to = vec!["a@example.com".to_string(), "b@example.com".to_string()];
        assert_eq!(forward_recipients_refusal(&read, &to), None);
        assert!(forward_recipients_refusal(&read, &to[..1]).is_some());
        assert!(forward_recipients_refusal(&json!({}), &to).is_some());
    }

    #[test]
    fn the_note_goes_inside_the_body() {
        assert_eq!(
            with_note("<p>x</p>", "<p>n</p>"),
            "<div><p>n</p></div><br><p>x</p>"
        );
        assert_eq!(with_note("<BODY>x", "n"), "<BODY><div>n</div><br>x");
        assert_eq!(with_note("<p>x</p>", "  "), "<p>x</p>");
    }
}
