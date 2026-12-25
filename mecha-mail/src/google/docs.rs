//! Google Docs, Sheets and Slides — create, edit and trash, under the one
//! scope in the family that costs nothing.
//!
//! **`drive.file` is the whole design.** It is Google's only *non-sensitive*
//! scope here: no verification, no annual CASA assessment, and — once the
//! Cloud project is published — no seven-day refresh-token expiry. What it
//! buys structurally is better than what it saves: the grant covers only
//! files this app *created* or that the user *handed it*, so mecha cannot
//! reach a document nobody gave it. That is a path jail for Drive, provable
//! by reading a scope string rather than by reviewing every future diff.
//! `docs/DOCS-RESEARCH.md` has the measurements behind each claim.
//!
//! **One flow, and it was designed as two.** The header used to describe a
//! device-code path beside the picker, linking `device_code_flow` and
//! `pick_flow` — neither of which exists, and one of which *cannot*: the
//! measured block below ("Why there is no device-code flow here") records the
//! `401 invalid_client` that killed it on 2026-08-18. The design outlived the
//! measurement by seventy lines, and rustdoc did not complain because a
//! dangling intra-doc link is a warning nobody reads. A sibling module's
//! identical dangling link put a false capability claim into the published
//! privacy policy, which is what sent somebody looking here.
//!
//! What actually exists:
//!
//! - **The browser leg is unavoidable**, because one Desktop-app client has to
//!   serve both `auth` and `pick` — see the measured block below for why two
//!   client ids do not resolve it. `build_auth_url` mints the URL.
//! - **The loopback need not be reachable**, which is the part that keeps a
//!   headless box usable: `parse_redirect_url` takes the redirect the browser
//!   already shows in its address bar, so an `ssh -L` tunnel is optional
//!   rather than required. `wait_for_picker_redirect` is the listener for when
//!   it *is* reachable.
//!
//! The credential is a [`crate::token::StoredCredentials`] like any other,
//! but under **its own root** (`~/.mecha/docs/<account>/oauth.json`) rather
//! than beside the mail grant. That is deliberate: `mecha doctor` globs
//! `~/.mecha/mail/*/` and reads the `oauth.json` in each account directory
//! *as the mail grant*, asserting it covers that provider's triage scope. A
//! `drive.file` grant sitting there would fail that assertion and be reported
//! as a broken mail account — a finding naming the wrong subsystem, which is
//! worse than no finding. Share the type, never the namespace.

use serde::{Deserialize, Serialize};

use crate::types::MailError;

/// The only scope this surface ever requests. Non-sensitive, and the
/// negative half is load-bearing: `drive` and `drive.readonly` are
/// *restricted* (annual paid assessment), and `documents`/`spreadsheets`/
/// `presentations` are *sensitive* (review, and no publishing until it
/// passes). Widening this is not a config change; it is a different project
/// with a different verification story.
pub const SCOPE: &str = "https://www.googleapis.com/auth/drive.file";

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const DRIVE_API: &str = "https://www.googleapis.com/drive/v3";
const DOCS_API: &str = "https://docs.googleapis.com/v1";
const SHEETS_API: &str = "https://sheets.googleapis.com/v4";
const SLIDES_API: &str = "https://slides.googleapis.com/v1";

/// Loopback port for the picker redirect. Desktop-app clients accept any
/// loopback port without registering it, which is what lets this be a
/// default rather than a console setting.
pub const DEFAULT_PICK_PORT: u16 = 8765;

/// `~/.mecha/docs/`, the root this surface owns.
pub fn docs_home() -> anyhow::Result<std::path::PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home directory"))?;
    Ok(home.join(".mecha").join("docs"))
}

/// Where one account's grant lives.
pub fn store_path(account: &str) -> anyhow::Result<std::path::PathBuf> {
    Ok(docs_home()?.join(account).join("oauth.json"))
}

/// Every account with a stored grant, sorted. The directory listing *is* the
/// account list — there is no registry file, because a registry that can
/// disagree with the filesystem is a second source of truth.
pub fn accounts() -> anyhow::Result<Vec<String>> {
    let home = docs_home()?;
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&home) else {
        return Ok(out);
    };
    for entry in entries.flatten() {
        if entry.path().join("oauth.json").is_file() {
            if let Some(name) = entry.file_name().to_str() {
                out.push(name.to_string());
            }
        }
    }
    out.sort();
    Ok(out)
}

// ---------------------------------------------------------------------------
// Why there is no device-code flow here
// ---------------------------------------------------------------------------
//
// `drive.file` *is* one of the six scopes Google's limited-input device flow
// permits, so this looked available and was designed for. It is not, and the
// reason is worth keeping because it is not discoverable from the docs:
//
//   1. `trigger_onepick` is accepted only for a **Desktop-app** client.
//   2. The device flow **refuses** a Desktop-app client outright —
//      `401 invalid_client: "Invalid client type."` (measured 2026-08-18).
//   3. Two client ids do not resolve it. A `drive.file` grant is per
//      *(user, client)*, so files picked under the Desktop client are
//      invisible to a TV client's token. The two would hold disjoint scopes
//      and `pick` would extend a grant that `auth` could never read.
//
// One client must therefore do both, and that client must be Desktop-app, so
// the browser leg is unavoidable. What *is* avoidable is needing the loopback
// to be reachable: see `parse_redirect_url`, which takes the redirect the
// browser already displays in its address bar.

// ---------------------------------------------------------------------------
// ---------------------------------------------------------------------------
// Picker: adopting a document that predates mecha
// ---------------------------------------------------------------------------

/// A token endpoint response.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_in: Option<i64>,
    #[serde(default)]
    pub scope: Option<String>,
}

/// Build the authorization URL that opens Google's real file chooser.
///
/// `trigger_onepick=true` is the whole trick, and it **cannot be combined
/// with any other scope** — Google rejects the request. That is why this is
/// its own flow rather than an argument to the ordinary one, and part of why
/// the documents grant wants its own Cloud project.
///
/// `code_challenge` is PKCE's S256 challenge: the client is public, so the
/// verifier the attempt keeps is what makes an intercepted code worthless.
pub fn build_auth_url(
    client_id: &str,
    port: u16,
    state: &str,
    picker: bool,
    code_challenge: &str,
) -> String {
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let mut params = vec![
        ("client_id", client_id),
        ("response_type", "code"),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("redirect_uri", &redirect),
        ("scope", SCOPE),
        ("state", state),
        ("code_challenge", code_challenge),
        ("code_challenge_method", "S256"),
    ];
    if picker {
        params.extend([
            ("trigger_onepick", "true"),
            ("allow_multiple", "true"),
            ("allow_folder_selection", "true"),
        ]);
    }
    let query = params
        .iter()
        .map(|(k, v)| format!("{}={}", k, urlencode(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{AUTH_URL}?{query}")
}

/// A browser leg that has been started and not yet finished.
///
/// `--paste` is one command that prints a URL and then blocks on stdin. That
/// is fine at a shell prompt and unusable to anything else: a full-screen
/// front-end cannot hand its keyboard to a child mid-frame, and a script
/// cannot drive a prompt. Recording the attempt splits the leg into two
/// ordinary commands that may run minutes apart, in different processes,
/// driven by a person or by a modal — which is the whole reason `/docs` can
/// pick a document on a machine with no browser and no forwarded port.
///
/// **The record holds the CSRF state, so the second command still does the
/// pairing check itself.** The caller is never asked which attempt this is,
/// for the same reason `frontdoor::Record::for_privileged_run` takes no
/// argument that would let a caller widen it: a check a caller can answer is
/// not a check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingConsent {
    pub state: String,
    /// Whether the chooser was opened. Decides what the finish step reports,
    /// and it comes from here rather than from a flag so the two halves
    /// cannot disagree about which flow they are.
    pub picker: bool,
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    pub port: u16,
    /// RFC3339, for a staleness message and nothing else. Google's own code
    /// expiry is the real clock; this never refuses anything, because a
    /// clock-based refusal on top of one that already exists is a second way
    /// to fail that has to be kept in step with the first.
    #[serde(default)]
    pub started_at: String,
    /// PKCE's verifier for this attempt. Empty in a record written before
    /// PKCE, which then exchanges without one, as it began.
    #[serde(default)]
    pub code_verifier: String,
}

/// Where a half-finished attempt is recorded. Beside the grant it will become,
/// in the same private directory.
pub fn pending_path(account: &str) -> anyhow::Result<std::path::PathBuf> {
    Ok(docs_home()?.join(account).join("pending-consent.json"))
}

/// Record an attempt. 0600 because it carries the client secret — a Desktop
/// client's is a pseudo-secret by Google's own definition, but the file lives
/// beside one that is not, and two permission stories in one directory is one
/// too many.
pub fn save_pending(account: &str, pending: &PendingConsent) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = pending_path(account)?;
    if let Some(dir) = path.parent() {
        crate::token::create_private_dir(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(serde_json::to_string_pretty(pending)?.as_bytes())?;
    }
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Read back an attempt, or say what to run first.
pub fn load_pending(account: &str) -> anyhow::Result<PendingConsent> {
    let path = pending_path(account)?;
    let raw = std::fs::read_to_string(&path).map_err(|_| {
        anyhow::anyhow!(
            "no consent attempt in progress for account {account:?} —              run `mecha-docs pick --url` first"
        )
    })?;
    Ok(serde_json::from_str(&raw)?)
}

/// Forget an attempt. Best-effort: a leftover record is only ever *replaced*
/// by the next `--url`, and a failure to remove it must not turn a completed
/// sign-in into an error — the rule the Microsoft flow already learned about
/// cosmetic failures after a grant lands.
pub fn clear_pending(account: &str) {
    if let Ok(path) = pending_path(account) {
        let _ = std::fs::remove_file(path);
    }
}

/// Read the redirect out of a URL the user pasted back.
///
/// **This is the whole no-tunnel story.** A headless box cannot receive the
/// redirect, and device code — which would need none — is unavailable here:
/// Google refuses `trigger_onepick` for any client type but Desktop-app, and
/// refuses Desktop-app clients for the device flow (`invalid_client: Invalid
/// client type`). Two client ids would not fix it either, because a
/// `drive.file` grant is per *(user, client)*: files picked under one client
/// are invisible to the other, so the two would hold disjoint scopes. One
/// client must do both, so the browser leg is unavoidable — but *receiving*
/// it is not. The browser shows the whole redirect in its address bar even
/// when nothing is listening, which is exactly how this was measured.
pub fn parse_redirect_url(url: &str) -> Result<PickerRedirect, MailError> {
    let query = url.split_once('?').map(|(_, q)| q).ok_or_else(|| {
        MailError::AuthError(
            "that does not look like a redirect URL — paste the whole \
             127.0.0.1:… address, including everything after the `?`"
                .into(),
        )
    })?;
    parse_picker_redirect(query.trim())
}

/// What the picker's redirect carries back.
#[derive(Debug, Default, PartialEq)]
pub struct PickerRedirect {
    pub code: String,
    pub state: String,
    /// Ids of everything the user chose. Empty is a legitimate answer — the
    /// user opened the chooser and picked nothing.
    pub picked: Vec<String>,
}

/// Parse the picker's callback query. Pure, because every interesting case
/// here is a string case: a cancel, an empty pick, a multi-pick.
pub fn parse_picker_redirect(query: &str) -> Result<PickerRedirect, MailError> {
    let mut out = PickerRedirect::default();
    let mut error = None;
    let mut description = None;

    for param in query.split('&') {
        let mut parts = param.splitn(2, '=');
        let key = parts.next().unwrap_or_default();
        let value = percent_decode(parts.next().unwrap_or_default());
        match key {
            "code" => out.code = value,
            "state" => out.state = value,
            "picked_file_ids" => {
                out.picked = value
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            }
            "error" => error = Some(value),
            "error_description" => description = Some(value),
            _ => {}
        }
    }

    if let Some(err) = error {
        // `access_denied` here is usually not a cancel: it is the Testing
        // publishing status refusing an account that is not a test user.
        // Saying so beats making someone find that out twice.
        let hint = if err == "access_denied" {
            " — if the Cloud project is in Testing, add this account under \
             Audience -> Test users, or publish the app"
        } else {
            ""
        };
        let desc = description.unwrap_or_else(|| err.clone());
        return Err(MailError::AuthError(format!(
            "picker refused: {desc}{hint}"
        )));
    }
    if out.code.is_empty() {
        return Err(MailError::AuthError(
            "no authorization code in the picker redirect".into(),
        ));
    }
    Ok(out)
}

/// Serve one loopback request and read the picker's answer off it.
///
/// Deliberately *not* sharing `auth::wait_for_oauth_redirect`: that one
/// returns `(code, state)` and knows nothing of `picked_file_ids`, and the
/// picker's failure modes want their own wording. Consolidating the two is a
/// reasonable later cleanup; forking the mail flow's listener to do it now
/// is not.
pub async fn wait_for_picker_redirect(
    port: u16,
    timeout_secs: u64,
) -> Result<PickerRedirect, MailError> {
    let addr = format!("127.0.0.1:{port}");
    let server = tiny_http::Server::http(&addr).map_err(|e| {
        MailError::AuthError(format!(
            "cannot listen on {addr}: {e}. Another process may hold the port."
        ))
    })?;

    let request = server
        .recv_timeout(std::time::Duration::from_secs(timeout_secs))
        .map_err(|e| MailError::AuthError(format!("failed to receive redirect: {e}")))?
        .ok_or_else(|| {
            MailError::AuthError(format!(
                "no redirect within {timeout_secs}s. If you are over SSH, the tunnel \
                 must forward {port}: ssh -L {port}:127.0.0.1:{port} <host>"
            ))
        })?;

    let url = request.url().to_string();
    let query = url.split('?').nth(1).unwrap_or_default().to_string();
    let parsed = parse_picker_redirect(&query);

    let html = match &parsed {
        Ok(p) => format!(
            "<html><body><h1>Picked {} file(s)</h1><p>You can close this window \
             and return to the terminal.</p></body></html>",
            p.picked.len()
        ),
        Err(_) => "<html><body><h1>Nothing was picked</h1><p>Return to the terminal \
                   for the reason.</p></body></html>"
            .to_string(),
    };
    let response = tiny_http::Response::from_string(html).with_header(
        tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"text/html"[..]).unwrap(),
    );
    let _ = request.respond(response);

    parsed
}

/// Exchange an authorization code for a token.
pub async fn exchange_code(
    client_id: &str,
    client_secret: &str,
    code: &str,
    code_verifier: &str,
    port: u16,
    client: &reqwest::Client,
) -> Result<TokenResponse, MailError> {
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let mut form = vec![
        ("code", code),
        ("client_id", client_id),
        ("client_secret", client_secret),
        ("redirect_uri", redirect.as_str()),
        ("grant_type", "authorization_code"),
    ];
    if !code_verifier.is_empty() {
        form.push(("code_verifier", code_verifier));
    }
    let resp = client.post(TOKEN_URL).form(&form).send().await?;
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    if status >= 400 {
        return Err(MailError::AuthError(format!(
            "code exchange failed ({status}): {body}"
        )));
    }
    serde_json::from_str(&body).map_err(|e| MailError::ParseError(e.to_string()))
}

/// Build the credential to store from a token response.
///
/// `granted_at` is stamped here and never on a refresh, matching the mail
/// grant's rule. `grant_lifetime_days` has no analogue to set: a published
/// `drive.file` project's grant does not expire, and that must record as
/// *absence* rather than as some large number, or "does not expire" stops
/// being distinguishable from "nobody measured".
pub fn credentials_from(
    client_id: String,
    client_secret: String,
    tokens: TokenResponse,
    account: Option<String>,
) -> anyhow::Result<crate::token::StoredCredentials> {
    let refresh_token = tokens.refresh_token.ok_or_else(|| {
        anyhow::anyhow!(
            "Google returned no refresh token; remove this app's access at \
             myaccount.google.com/permissions and run `auth` again"
        )
    })?;
    let expires_at = chrono::Utc::now().timestamp() + tokens.expires_in.unwrap_or(3600);
    Ok(crate::token::StoredCredentials {
        client_id,
        client_secret,
        tenant: None,
        access_token: tokens.access_token,
        refresh_token,
        expires_at,
        account,
        granted_scopes: tokens.scope,
        granted_at: Some(chrono::Utc::now().to_rfc3339()),
    })
}

// ---------------------------------------------------------------------------
// The Drive/Docs client
// ---------------------------------------------------------------------------

/// One file in scope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriveFile {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "mimeType", default)]
    pub mime_type: String,
    #[serde(rename = "modifiedTime", default)]
    pub modified_time: Option<String>,
}

/// The document kinds this surface understands, and their Drive MIME types.
pub const MIME_DOC: &str = "application/vnd.google-apps.document";
pub const MIME_SHEET: &str = "application/vnd.google-apps.spreadsheet";
pub const MIME_SLIDES: &str = "application/vnd.google-apps.presentation";
pub const MIME_FOLDER: &str = "application/vnd.google-apps.folder";

/// A short human label for a Drive MIME type.
pub fn kind_of(mime: &str) -> &'static str {
    match mime {
        MIME_DOC => "doc",
        MIME_SHEET => "sheet",
        MIME_SLIDES => "slides",
        MIME_FOLDER => "folder",
        _ => "file",
    }
}

// A bearer key is returned once, to the creating conversation. Never put
// it in a path, a diagnostic, or the account store. Eviction costs a review.
#[derive(Serialize, Deserialize)]
struct EditGrant {
    hash: String,
    file_id: String,
    created_at: i64,
}

fn digest(key: &str) -> String {
    mecha_core::document::sha256_hex(key.as_bytes())
}

fn grants(path: &std::path::Path) -> anyhow::Result<Vec<EditGrant>> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    anyhow::ensure!(file.metadata()?.len() <= 512 * 1024);
    Ok(serde_json::from_reader(file.take(512 * 1024))?)
}

impl DocsClient {
    fn edit_store(&self) -> std::path::PathBuf {
        self.manager.path().with_file_name("edit-keys.json")
    }

    pub(super) fn issue_key(&self, id: &str) -> anyhow::Result<String> {
        use rand::TryRng;
        use std::fs::{self, OpenOptions};
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        anyhow::ensure!(valid_id(id));
        let mut bytes = [0; 16];
        rand::rngs::SysRng.try_fill_bytes(&mut bytes)?;
        let key = format!("mecha_edit_{:032x}", u128::from_be_bytes(bytes));
        let path = self.edit_store();
        crate::token::create_private_dir(path.parent().unwrap())?;
        // Lock a stable sibling across read-modify-rename. Readers see
        // either complete generation, including after a server restart.
        let lock = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path.with_extension("lock"))?;
        lock.lock()?;
        let mut rows = if path.try_exists()? {
            grants(&path)?
        } else {
            vec![]
        };
        rows.push(EditGrant {
            hash: digest(&key),
            file_id: id.to_owned(),
            created_at: chrono::Utc::now().timestamp(),
        });
        rows.drain(..rows.len().saturating_sub(512));
        let tmp = path.with_extension("tmp");
        if tmp.try_exists()? {
            fs::remove_file(&tmp)?;
        }
        let mut out = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        out.write_all(&serde_json::to_vec(&rows)?)?;
        out.sync_all()?;
        fs::rename(tmp, path)?;
        Ok(key)
    }

    pub(super) fn edit_target(&self, key: &str) -> Option<String> {
        let hash = digest(key);
        let mut matches = grants(&self.edit_store())
            .ok()?
            .into_iter()
            .filter(|g| g.hash == hash);
        let id = matches.next()?.file_id;
        (matches.next().is_none() && valid_id(&id)).then_some(id)
    }

    // drive.file permits files.get, permissions.list and revisions.list.
    // Request the published view too. Refuse any continuation: a partial
    // page cannot establish that nobody else can see the file.
    pub(super) async fn check_private(&self, id: &str) -> Result<(), &'static str> {
        let base = format!("{DRIVE_API}/files/{id}");
        let file = self
            .check_json(&format!(
                "{base}?fields=id,ownedByMe,owners(me,permissionId),shared,trashed"
            ))
            .await
            .map_err(|_| "Drive could not verify the file")?;
        let owners = file["owners"].as_array().map(Vec::as_slice);
        let Some([owner]) = owners else {
            return Err("Drive did not confirm a single owner");
        };
        let owner_id = owner["permissionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Drive did not identify the owner")?;
        if file["id"] != id || file["ownedByMe"] != true || owner["me"] != true {
            return Err("Drive did not confirm you own this document");
        }
        if file["shared"] != false {
            return Err("The document is shared or sharing is unknown");
        }
        if file["trashed"] != false {
            return Err("The document is in the trash or its status is unknown");
        }
        let permissions = format!(
            "{base}/permissions?includePermissionsForView=published&fields=nextPageToken,permissions(id,type,role)"
        );
        let access = self
            .check_json(&permissions)
            .await
            .map_err(|_| "Drive could not verify permissions")?;
        if access.get("nextPageToken").is_some()
            || !matches!(access["permissions"].as_array().map(Vec::as_slice),
            Some([p]) if p["type"] == "user" && p["role"] == "owner" && p["id"] == owner_id)
        {
            return Err("Drive did not confirm only you have access");
        }
        let history = self
            .check_json(&format!(
                "{base}/revisions?pageSize=1000&fields=nextPageToken,revisions(published)"
            ))
            .await
            .map_err(|_| "Drive could not verify publication")?;
        if history.get("nextPageToken").is_some()
            || !history["revisions"]
                .as_array()
                .is_some_and(|rs| !rs.is_empty() && rs.iter().all(|r| r["published"] == false))
        {
            return Err("The document is published or publication is unknown");
        }
        Ok(())
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 512
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub struct DocsClient {
    #[cfg(test)]
    pub(super) fake: Option<std::sync::Mutex<FakeDrive>>,
    manager: crate::token::TokenManager,
}

impl DocsClient {
    pub fn new(manager: crate::token::TokenManager) -> Self {
        Self {
            manager,
            #[cfg(test)]
            fake: None,
        }
    }

    async fn get_json(&self, url: &str) -> Result<serde_json::Value, MailError> {
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            return fake.lock().unwrap().get(url);
        }
        let token = self
            .manager
            .access_token()
            .await
            .map_err(|e| MailError::AuthError(e.to_string()))?;
        let resp = crate::http::send_with_retry(crate::http::client().get(url).bearer_auth(&token))
            .await?;
        let status = resp.status().as_u16();
        let body = resp.text().await.unwrap_or_default();
        if status >= 400 {
            return Err(MailError::ApiError {
                status,
                message: body,
            });
        }
        serde_json::from_str(&body).map_err(|e| MailError::ParseError(e.to_string()))
    }

    /// Everything the grant currently reaches.
    ///
    /// Under `drive.file` a listing returns *only in-scope files*, so this is
    /// the honest answer to "what can mecha touch" with no local index to
    /// drift out of date. That is why no `picked.json` exists: the grant is
    /// the record, and a second copy could disagree with it.
    pub async fn list_scope(&self) -> Result<Vec<DriveFile>, MailError> {
        // `trashed=false` is load-bearing, not tidiness: Drive lists trashed
        // items by default, so without it a file `docs_trash` just removed
        // still reads as live — and the model either concludes the trash
        // failed or goes on editing a document in the bin. Found by running
        // the surface end to end; every unit test passed without it.
        let url = format!(
            "{DRIVE_API}/files?pageSize=200&orderBy=modifiedTime desc&q=trashed=false\
             &fields=files(id,name,mimeType,modifiedTime)\
             &supportsAllDrives=true&includeItemsFromAllDrives=true"
        );
        let json = self.get_json(&url.replace(' ', "%20")).await?;
        let files = json["files"].clone();
        serde_json::from_value(files).map_err(|e| MailError::ParseError(e.to_string()))
    }

    /// Whose Drive this grant belongs to.
    ///
    /// The mail flow answers this from a profile read, which needs a scope
    /// this surface deliberately does not hold. Drive's own `about` reports
    /// the signed-in user under `drive.file`, so the account can be recorded
    /// without widening anything — and it must be recorded, because an
    /// account label is how a human tells two grants apart and how any
    /// future doctor check names the one that broke.
    pub async fn account_email(&self) -> Result<String, MailError> {
        let json = self
            .get_json(&format!("{DRIVE_API}/about?fields=user(emailAddress)"))
            .await?;
        json["user"]["emailAddress"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| MailError::ParseError("no user in drive about response".into()))
    }

    /// One file's metadata, which is also the cheapest proof that an id is in
    /// scope at all.
    pub async fn file(&self, id: &str) -> Result<DriveFile, MailError> {
        let url = format!(
            "{DRIVE_API}/files/{id}?fields=id,name,mimeType,modifiedTime&supportsAllDrives=true"
        );
        let json = self.get_json(&url).await?;
        serde_json::from_value(json).map_err(|e| MailError::ParseError(e.to_string()))
    }

    async fn check_json(&self, url: &str) -> Result<serde_json::Value, MailError> {
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            return fake.lock().unwrap().get(url);
        }
        let token = self
            .manager
            .access_token()
            .await
            .map_err(|e| MailError::AuthError(e.to_string()))?;
        let response = crate::http::delivery()
            .get(url)
            .bearer_auth(token)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(MailError::NotSent("Drive check failed".into()));
        }
        Ok(response.json().await?)
    }

    async fn send_json(
        &self,
        method: reqwest::Method,
        url: &str,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, MailError> {
        self.write_json(method, url, body, false).await
    }

    async fn write_json(
        &self,
        method: reqwest::Method,
        url: &str,
        body: serde_json::Value,
        private: bool,
    ) -> Result<serde_json::Value, MailError> {
        let token = self
            .manager
            .access_token()
            .await
            .map_err(|e| MailError::AuthError(e.to_string()))?;
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            return fake.lock().unwrap().post(url, body, private);
        }
        let resp = if private {
            // Never repeat a write under a stale privacy check.
            crate::http::delivery()
                .request(method, url)
                .bearer_auth(token)
                .json(&body)
                .send()
                .await?
        } else {
            crate::http::send_with_retry(
                crate::http::client()
                    .request(method, url)
                    .bearer_auth(token)
                    .json(&body),
            )
            .await?
        };
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        if status >= 400 || (private && !(200..300).contains(&status)) {
            // The scope's own narrowness shows up here as a 404, not a 403:
            // a file outside the grant does not exist as far as this token is
            // concerned. Saying so beats leaving the model to conclude the
            // document was deleted.
            let hint = if status == 404 {
                " (either the file is not in scope — it must have been created by \
                  mecha or added with `mecha-docs pick` — or the id names a \
                  different kind of file than this verb edits)"
            } else {
                ""
            };
            return Err(MailError::ApiError {
                status,
                message: format!("{text}{hint}"),
            });
        }
        if text.is_empty() {
            return Ok(serde_json::Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| MailError::ParseError(e.to_string()))
    }

    /// A document's text, flattened.
    ///
    /// Structure is dropped on purpose: the model edits by anchor text
    /// (`replace_text`), never by index, so paragraph offsets it cannot act
    /// on are tokens spent for nothing.
    pub async fn read_document(&self, id: &str) -> Result<(String, String), MailError> {
        let json = self.get_json(&format!("{DOCS_API}/documents/{id}")).await?;
        let title = json["title"].as_str().unwrap_or_default().to_string();
        let mut out = String::new();
        if let Some(content) = json["body"]["content"].as_array() {
            for element in content {
                if let Some(runs) = element["paragraph"]["elements"].as_array() {
                    for run in runs {
                        if let Some(text) = run["textRun"]["content"].as_str() {
                            out.push_str(text);
                        }
                    }
                }
                // Tables flatten cell-by-cell rather than vanishing: a table
                // that reads as absent is worse than one that reads as prose.
                if let Some(rows) = element["table"]["tableRows"].as_array() {
                    for row in rows {
                        let cells: Vec<String> = row["tableCells"]
                            .as_array()
                            .map(|cs| {
                                cs.iter()
                                    .map(|c| collect_text(&c["content"]).trim().to_string())
                                    .collect()
                            })
                            .unwrap_or_default();
                        out.push_str(&cells.join(" | "));
                        out.push('\n');
                    }
                }
            }
        }
        Ok((title, out))
    }

    /// Create a document. It is in scope permanently the moment it exists —
    /// no picking, because the app created it.
    pub async fn create_document(&self, title: &str) -> Result<String, MailError> {
        let json = self
            .send_json(
                reqwest::Method::POST,
                &format!("{DOCS_API}/documents"),
                serde_json::json!({"title": title}),
            )
            .await?;
        json["documentId"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| MailError::ParseError("no documentId in response".into()))
    }

    /// Append text at the end of a document.
    pub async fn append_text(&self, id: &str, text: &str) -> Result<(), MailError> {
        self.append(id, text, false).await
    }

    pub(super) async fn append(
        &self,
        id: &str,
        text: &str,
        private: bool,
    ) -> Result<(), MailError> {
        // `endOfSegmentLocation` with an empty segment id means "end of body",
        // which avoids reading the document just to learn its length — and
        // avoids the race where it changed between the read and the write.
        let body = serde_json::json!({
            "requests": [{
                "insertText": {"endOfSegmentLocation": {}, "text": text}
            }]
        });
        self.write_json(
            reqwest::Method::POST,
            &format!("{DOCS_API}/documents/{id}:batchUpdate"),
            body,
            private,
        )
        .await?;
        Ok(())
    }

    /// Replace every occurrence of `find` with `replace`. Returns how many
    /// were changed, which is the only honest confirmation: zero means the
    /// anchor was wrong, and reporting success there is how a model concludes
    /// it edited a document it did not touch.
    pub async fn replace_text(
        &self,
        id: &str,
        find: &str,
        replace: &str,
        match_case: bool,
    ) -> Result<i64, MailError> {
        self.replace(id, find, replace, match_case, false).await
    }

    pub(super) async fn replace(
        &self,
        id: &str,
        find: &str,
        replace: &str,
        match_case: bool,
        private: bool,
    ) -> Result<i64, MailError> {
        let body = serde_json::json!({
            "requests": [{
                "replaceAllText": {
                    "containsText": {"text": find, "matchCase": match_case},
                    "replaceText": replace
                }
            }]
        });
        let json = self
            .write_json(
                reqwest::Method::POST,
                &format!("{DOCS_API}/documents/{id}:batchUpdate"),
                body,
                private,
            )
            .await?;
        Ok(json["replies"][0]["replaceAllText"]["occurrencesChanged"]
            .as_i64()
            .unwrap_or(0))
    }

    /// Read a range of a spreadsheet as rows of strings.
    pub async fn read_sheet(&self, id: &str, range: &str) -> Result<Vec<Vec<String>>, MailError> {
        let encoded = urlencode(range);
        let json = self
            .get_json(&format!("{SHEETS_API}/spreadsheets/{id}/values/{encoded}"))
            .await?;
        let rows = json["values"].as_array().cloned().unwrap_or_default();
        Ok(rows
            .iter()
            .map(|row| {
                row.as_array()
                    .map(|cells| {
                        cells
                            .iter()
                            .map(|c| {
                                c.as_str()
                                    .map(str::to_string)
                                    .unwrap_or_else(|| c.to_string())
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .collect())
    }

    /// Write rows into a spreadsheet range.
    ///
    /// Returns the cells written and the range they were written to, which
    /// is not always the range asked for — see [`fit_range`].
    pub async fn write_sheet(
        &self,
        id: &str,
        range: &str,
        values: serde_json::Value,
    ) -> Result<(i64, String), MailError> {
        // Widened here rather than at the call site so no future caller can
        // reach the API around it. See `fit_range` for why the declared end
        // of a range earns nothing but a refusal.
        let range = fit_range(range, &values);
        let encoded = urlencode(&range);
        // USER_ENTERED so "=SUM(A1:A9)" becomes a formula and "5" a number,
        // which is what someone dictating a spreadsheet edit means.
        let url = format!(
            "{SHEETS_API}/spreadsheets/{id}/values/{encoded}?valueInputOption=USER_ENTERED"
        );
        let json = self
            .send_json(
                reqwest::Method::PUT,
                &url,
                serde_json::json!({"values": values}),
            )
            .await?;
        Ok((json["updatedCells"].as_i64().unwrap_or(0), range))
    }

    /// Create a spreadsheet.
    pub async fn create_sheet(&self, title: &str) -> Result<String, MailError> {
        let json = self
            .send_json(
                reqwest::Method::POST,
                &format!("{SHEETS_API}/spreadsheets"),
                serde_json::json!({"properties": {"title": title}}),
            )
            .await?;
        json["spreadsheetId"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| MailError::ParseError("no spreadsheetId in response".into()))
    }

    /// A presentation's text, slide by slide.
    pub async fn read_presentation(&self, id: &str) -> Result<(String, String), MailError> {
        let json = self
            .get_json(&format!("{SLIDES_API}/presentations/{id}"))
            .await?;
        let title = json["title"].as_str().unwrap_or_default().to_string();
        let mut out = String::new();
        for (i, slide) in json["slides"]
            .as_array()
            .unwrap_or(&vec![])
            .iter()
            .enumerate()
        {
            out.push_str(&format!("--- slide {} ---\n", i + 1));
            for element in slide["pageElements"].as_array().unwrap_or(&vec![]) {
                if let Some(runs) = element["shape"]["text"]["textElements"].as_array() {
                    for run in runs {
                        if let Some(text) = run["textRun"]["content"].as_str() {
                            out.push_str(text);
                        }
                    }
                }
            }
            out.push('\n');
        }
        Ok((title, out))
    }

    /// Create a presentation.
    pub async fn create_presentation(&self, title: &str) -> Result<String, MailError> {
        let json = self
            .send_json(
                reqwest::Method::POST,
                &format!("{SLIDES_API}/presentations"),
                serde_json::json!({"title": title}),
            )
            .await?;
        json["presentationId"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| MailError::ParseError("no presentationId in response".into()))
    }

    /// Move a file to the trash.
    ///
    /// **Trash, never `files.delete`.** The difference is exactly one
    /// capability — permanent, irreversible destruction — and a verb with no
    /// undo is not one a model should hold. Same reasoning as `gmail.modify`
    /// stopping short of `https://mail.google.com/`.
    pub async fn trash(&self, id: &str) -> Result<(), MailError> {
        self.send_json(
            reqwest::Method::PATCH,
            &format!("{DRIVE_API}/files/{id}?supportsAllDrives=true"),
            serde_json::json!({"trashed": true}),
        )
        .await?;
        Ok(())
    }
}

/// Flatten a Docs `content` array to plain text. Used for table cells, which
/// nest the same structure as the body.
fn collect_text(content: &serde_json::Value) -> String {
    let mut out = String::new();
    for element in content.as_array().unwrap_or(&vec![]) {
        if let Some(runs) = element["paragraph"]["elements"].as_array() {
            for run in runs {
                if let Some(text) = run["textRun"]["content"].as_str() {
                    out.push_str(text);
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------

/// Widen a declared A1 range so the grid actually being written fits inside
/// it. Returns the range unchanged whenever it already does.
///
/// Google's `values.update` refuses a write that reaches past the range it
/// was handed — *"Requested writing within range \[Schedule!A1:H50\], but
/// tried writing to column \[I\]"* — and refuses **the whole write**, so one
/// header row a single cell too wide costs the other forty-three rows too.
/// Counting columns into letters over a grid the model has just composed is
/// exactly the arithmetic a model gets wrong, and it got it wrong twice on
/// the same spreadsheet.
///
/// **The outbox is what makes getting it wrong expensive.** A routed call is
/// staged, never dispatched, so this function's own caller never runs at
/// draft time: the refusal surfaces hours later, in another process, to a
/// reviewer whose only repair is hand-editing forty-four rows of JSON in
/// `$EDITOR`. Staging defers execution and therefore defers every check the
/// tool would have made, which means an argument a tool can repair itself
/// must be repaired rather than reported.
///
/// **And the declared end earns nothing.** `values.update` writes the cells
/// it is given and clears nothing, so a range wider than the grid and a
/// range exactly its size do the same thing to the document. The end only
/// ever decides whether the call is refused. So it is widened, never
/// narrowed — narrowing would be the one change that alters what a reviewer
/// approved — and a range the grid already fits is returned **byte for
/// byte**, on `image.rs`'s rule for an image already under the cap:
/// normalising what does not need it is how a passthrough grows a bug.
///
/// Deliberately conservative about what it will rewrite: both ends must be
/// plain cell references (`A1`, `Schedule!B7`). A whole-column (`A:H`),
/// whole-row (`1:50`), open (`A1`) or named range is returned untouched,
/// because none of those has a rewriting that is obviously still the same
/// range, and guessing wrong writes the user's data into the wrong cells —
/// which is worse than the 400 this exists to prevent.
pub fn fit_range(range: &str, values: &serde_json::Value) -> String {
    let Some(rows) = values.as_array() else {
        return range.to_string();
    };
    let height = rows.len();
    let width = rows
        .iter()
        .map(|r| r.as_array().map_or(0, |cells| cells.len()))
        .max()
        .unwrap_or(0);
    if height == 0 || width == 0 {
        return range.to_string();
    }

    // Split the optional sheet name off the front. The *last* `!` is the
    // separator: a quoted sheet name may contain one ('a!b'!A1:B2).
    let (sheet, cells) = match range.rsplit_once('!') {
        Some((s, c)) => (Some(s), c),
        None => (None, range),
    };
    let Some((start, end)) = cells.split_once(':') else {
        return range.to_string();
    };
    let (Some((start_col, start_row)), Some((end_col, end_row))) = (parse_a1(start), parse_a1(end))
    else {
        return range.to_string();
    };

    let needed_col = start_col + width - 1;
    let needed_row = start_row + height - 1;
    if end_col >= needed_col && end_row >= needed_row {
        return range.to_string();
    }
    let fitted = format!(
        "{}{}:{}{}",
        column_letters(start_col),
        start_row,
        column_letters(end_col.max(needed_col)),
        end_row.max(needed_row)
    );
    match sheet {
        Some(s) => format!("{s}!{fitted}"),
        None => fitted,
    }
}

/// A plain A1 cell reference to (1-based column, 1-based row). `None` for
/// anything that is not letters followed by digits — including the `$`
/// absolute forms, which are legal A1 and which this deliberately declines
/// to rewrite rather than silently dropping the anchoring from.
fn parse_a1(cell: &str) -> Option<(usize, usize)> {
    let split = cell.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = cell.split_at(split);
    if letters.is_empty() || !letters.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let col = letters.chars().fold(0usize, |acc, c| {
        acc * 26 + (c.to_ascii_uppercase() as usize - 'A' as usize + 1)
    });
    let row: usize = digits.parse().ok()?;
    if row == 0 {
        None
    } else {
        Some((col, row))
    }
}

/// The inverse: 1 → `A`, 26 → `Z`, 27 → `AA`. Bijective base-26, which is
/// the one thing about spreadsheet columns that is not ordinary base-26.
fn column_letters(mut col: usize) -> String {
    let mut out = Vec::new();
    while col > 0 {
        let rem = (col - 1) % 26;
        out.push((b'A' + rem as u8) as char);
        col = (col - 1) / 26;
    }
    out.iter().rev().collect()
}

fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for byte in s.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => match u8::from_str_radix(&s[i + 1..i + 3], 16) {
                Ok(b) => {
                    out.push(b);
                    i += 3;
                }
                Err(_) => {
                    out.push(b'%');
                    i += 1;
                }
            },
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The positive half is that the picker is switched on; the **negative
    /// half is load-bearing** and is why this asserts an absence. Google
    /// rejects `trigger_onepick` combined with any other scope, so a second
    /// scope creeping in here would not degrade the feature — it would break
    /// the flow outright, at the one moment a human is watching a browser.
    #[test]
    fn picker_url_requests_the_picker_and_exactly_one_scope() {
        let url = build_auth_url(
            "cid.apps.googleusercontent.com",
            8765,
            "st4te",
            true,
            "ch4l",
        );
        // PKCE rides on the chooser leg too (review of #663).
        assert!(url.contains("code_challenge=ch4l"), "{url}");
        assert!(url.contains("code_challenge_method=S256"), "{url}");
        assert!(url.contains("trigger_onepick=true"));
        assert!(url.contains("allow_folder_selection=true"));
        assert!(url.contains("drive.file"));
        assert!(url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A8765%2Fcallback"));
        // No sensitive or restricted scope, ever.
        for forbidden in [
            "auth/drive%20",
            "documents",
            "spreadsheets",
            "presentations",
            "gmail",
        ] {
            assert!(
                !url.contains(forbidden),
                "picker url must not carry {forbidden}"
            );
        }
    }

    /// Consent without picking is the same flow minus the chooser, and it
    /// must stay on the same client id — a `drive.file` grant is per
    /// (user, client), so a second client would hold a disjoint set of files
    /// and `pick` would be extending a scope this token cannot see.
    #[test]
    fn consent_without_the_picker_omits_the_trigger() {
        let url = build_auth_url("cid", 8765, "st", false, "c");
        assert!(url.contains("code_challenge=c&"), "{url}");
        assert!(!url.contains("trigger_onepick"));
        assert!(!url.contains("allow_folder_selection"));
        assert!(url.contains("drive.file"));
        assert!(url.contains("access_type=offline"));
    }

    /// The no-tunnel path: the browser shows the full redirect even when
    /// nothing is listening, so a pasted address carries everything.
    #[test]
    fn a_pasted_redirect_url_carries_the_same_answer() {
        let pasted = "http://127.0.0.1:8765/callback?state=st&code=4%2Fabc\
                      &picked_file_ids=aaa%2Cbbb";
        let r = parse_redirect_url(pasted).expect("parses");
        assert_eq!(r.code, "4/abc");
        assert_eq!(r.picked, vec!["aaa", "bbb"]);
        // Trailing whitespace from a terminal paste must not corrupt the id.
        let r2 =
            parse_redirect_url("http://127.0.0.1:8765/callback?code=xyz&picked_file_ids=one  \n")
                .expect("parses");
        assert_eq!(r2.picked, vec!["one"]);
    }

    #[test]
    fn something_that_is_not_a_redirect_url_says_so() {
        let err = parse_redirect_url("I pressed cancel").unwrap_err();
        assert!(err.to_string().contains("redirect URL"), "got: {err}");
    }

    #[test]
    fn picked_ids_are_comma_separated_and_percent_encoded() {
        let r = parse_picker_redirect("state=abc&code=4%2Fxyz&picked_file_ids=one%2Ctwo%2Cthree")
            .expect("valid redirect");
        assert_eq!(r.state, "abc");
        assert_eq!(r.code, "4/xyz");
        assert_eq!(r.picked, vec!["one", "two", "three"]);
    }

    /// Opening the chooser and picking nothing is a legitimate outcome, not
    /// an error: the grant still mints. Treating it as failure would make a
    /// change of mind look like a broken flow.
    #[test]
    fn an_empty_pick_is_not_an_error() {
        let r = parse_picker_redirect("code=abc&picked_file_ids=").expect("valid");
        assert!(r.picked.is_empty());
        assert_eq!(r.code, "abc");
    }

    /// The measured failure mode: `access_denied` is usually the Testing
    /// publishing status refusing a non-test-user, not a cancel. The remedy
    /// belongs in the message because otherwise it is discovered twice.
    #[test]
    fn access_denied_names_the_test_user_remedy() {
        let err = parse_picker_redirect("error=access_denied&state=x").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Test users"), "got: {msg}");
        assert!(msg.contains("publish"), "got: {msg}");
    }

    #[test]
    fn a_redirect_without_a_code_is_refused() {
        assert!(parse_picker_redirect("state=only").is_err());
    }

    /// A published `drive.file` project's grant does not expire, and the
    /// credential must say so by *omission* — `granted_at` is stamped, and
    /// nothing invents a lifetime. Unknown must never masquerade as measured.
    #[test]
    fn credentials_stamp_consent_and_claim_no_lifetime() {
        let creds = credentials_from(
            "cid".into(),
            "secret".into(),
            TokenResponse {
                access_token: "at".into(),
                refresh_token: Some("rt".into()),
                expires_in: Some(3600),
                scope: Some(SCOPE.into()),
            },
            Some("someone@example.com".into()),
        )
        .expect("complete response");
        assert!(creds.granted_at.is_some());
        assert_eq!(creds.granted_scopes.as_deref(), Some(SCOPE));
        assert!(creds.expires_at > chrono::Utc::now().timestamp());
        assert!(creds.tenant.is_none());
    }

    /// A response with no refresh token is a dead end that must fail loudly
    /// at consent, not silently store a credential that cannot be renewed.
    #[test]
    fn a_response_without_a_refresh_token_is_refused() {
        let err = credentials_from(
            "cid".into(),
            String::new(),
            TokenResponse {
                access_token: "at".into(),
                refresh_token: None,
                expires_in: None,
                scope: None,
            },
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains("permissions"), "got: {err}");
    }

    /// The store must never land under `~/.mecha/mail/`: doctor's mail checks
    /// glob that directory and read each `oauth.json` as a mail grant, so a
    /// `drive.file` credential there is reported as a broken mail account.
    #[test]
    fn the_store_has_its_own_root() {
        let path = store_path("personal").expect("home dir");
        let s = path.to_string_lossy();
        assert!(s.ends_with(".mecha/docs/personal/oauth.json"), "got: {s}");
        assert!(
            !s.contains(".mecha/mail/"),
            "must not share the mail root: {s}"
        );
    }

    /// The bug this was written for, byte for byte off the outbox item that
    /// could not be approved: nine header cells against a range eight
    /// columns wide, which Google refuses outright — taking the other
    /// thirty-six rows with it.
    #[test]
    fn a_grid_wider_than_its_range_widens_the_range() {
        let values = serde_json::json!([
            ["#", "Day", "Date", "Topic", "Agenda", "Flash", "Readings", "Due", "Scanning"],
            ["1", "Tuesday", "9/15", "Overview", "", "NA", "", ""],
        ]);
        assert_eq!(fit_range("A1:H50", &values), "A1:I50");
        assert_eq!(fit_range("Schedule!A1:H50", &values), "Schedule!A1:I50");
    }

    /// Height too, and both at once — a range is refused for either.
    #[test]
    fn a_grid_taller_than_its_range_widens_the_range() {
        let three = serde_json::json!([["a"], ["b"], ["c"]]);
        assert_eq!(fit_range("A1:A2", &three), "A1:A3");
        let wide_and_tall = serde_json::json!([["a", "b", "c"], ["d", "e", "f"]]);
        assert_eq!(fit_range("B2:B2", &wide_and_tall), "B2:D3");
    }

    /// The passthrough half, and the one that keeps this from becoming a
    /// normalizer: a range the grid already fits comes back the same bytes,
    /// including a range deliberately wider than its data.
    #[test]
    fn a_range_the_grid_already_fits_is_returned_unchanged() {
        let values = serde_json::json!([["a", "b"], ["c", "d"]]);
        for range in ["A1:B2", "A1:Z100", "Schedule!A1:H50", "'My!Sheet'!A1:D9"] {
            assert_eq!(fit_range(range, &values), range, "{range} was rewritten");
        }
    }

    /// Never narrowed. A range wider than the grid does the same thing to
    /// the document as an exact one — `values.update` clears nothing — so
    /// shrinking it could only change what the reviewer approved.
    #[test]
    fn a_range_is_never_narrowed() {
        let one = serde_json::json!([["a"]]);
        assert_eq!(fit_range("A1:Z99", &one), "A1:Z99");
    }

    /// Everything without an obviously-equivalent rewriting is left exactly
    /// as it came. Guessing wrong here writes real data into the wrong
    /// cells, which is worse than the refusal this exists to prevent.
    #[test]
    fn ranges_that_cannot_be_rewritten_safely_are_left_alone() {
        let values = serde_json::json!([["a", "b", "c"], ["d", "e", "f"]]);
        for range in [
            "A:H",          // whole columns
            "1:50",         // whole rows
            "A1",           // open — Google anchors it and never refuses
            "Schedule",     // a whole sheet
            "MyNamedRange", // a named range
            "$A$1:$H$50",   // absolute form; legal A1, not parsed here
        ] {
            assert_eq!(fit_range(range, &values), range, "{range} was rewritten");
        }
    }

    /// A grid with nothing in it names no extent, so there is nothing to
    /// fit — and a `values` that is not a grid at all is the handler's
    /// error to report, not this function's to guess at.
    #[test]
    fn an_empty_or_malformed_grid_changes_nothing() {
        assert_eq!(fit_range("A1:H50", &serde_json::json!([])), "A1:H50");
        assert_eq!(fit_range("A1:H50", &serde_json::json!([[], []])), "A1:H50");
        assert_eq!(fit_range("A1:H50", &serde_json::json!("nope")), "A1:H50");
    }

    /// Bijective base-26, which is the one thing about spreadsheet columns
    /// that is not ordinary base-26: there is no zero digit, so 26 is `Z`
    /// and 27 is `AA` rather than `BA`.
    #[test]
    fn column_letters_round_trip() {
        for (col, letters) in [
            (1, "A"),
            (8, "H"),
            (9, "I"),
            (26, "Z"),
            (27, "AA"),
            (52, "AZ"),
            (53, "BA"),
            (702, "ZZ"),
            (703, "AAA"),
        ] {
            assert_eq!(column_letters(col), letters);
            assert_eq!(parse_a1(&format!("{letters}7")), Some((col, 7)));
        }
        assert_eq!(parse_a1("h7"), Some((8, 7)));
        assert_eq!(parse_a1("A0"), None);
        assert_eq!(parse_a1("7"), None);
        assert_eq!(parse_a1("A7B"), None);
        assert_eq!(parse_a1(""), None);
    }

    #[test]
    fn mime_types_map_to_labels() {
        assert_eq!(kind_of(MIME_DOC), "doc");
        assert_eq!(kind_of(MIME_SHEET), "sheet");
        assert_eq!(kind_of(MIME_SLIDES), "slides");
        assert_eq!(kind_of(MIME_FOLDER), "folder");
        assert_eq!(kind_of("application/pdf"), "file");
    }
}

// Script only the HTTP boundary, as in graph_mail. An unexpected read
// cannot reach Google and every attempted write remains observable.
#[cfg(test)]
#[derive(Default)]
pub(super) struct FakeDrive {
    pub reads: std::collections::VecDeque<(&'static str, serde_json::Value)>,
    pub writes: Vec<(String, serde_json::Value)>,
    /// Per write: sent once, with no retry under an old privacy check.
    pub sent_once: Vec<bool>,
}

#[cfg(test)]
impl FakeDrive {
    fn get(&mut self, url: &str) -> Result<serde_json::Value, MailError> {
        let (part, response) = self.reads.pop_front().expect("unexpected Drive read");
        assert!(url.contains(part), "{url}");
        if response.is_null() {
            return Err(MailError::ApiError {
                status: 403,
                message: "forbidden\nprivate details".into(),
            });
        }
        Ok(response)
    }

    fn post(
        &mut self,
        url: &str,
        body: serde_json::Value,
        private: bool,
    ) -> Result<serde_json::Value, MailError> {
        self.sent_once.push(private);
        self.writes.push((url.into(), body));
        Ok(if url.ends_with("/documents") {
            serde_json::json!({"documentId":"doc-fixture-1234567890"})
        } else {
            serde_json::json!({"replies":[{"replaceAllText":{"occurrencesChanged":1}}]})
        })
    }
}
