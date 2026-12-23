//! Settings → Vault: whether this machine has the vault, and where its own
//! page is (`docs/VAULT-DESIGN.md` §3, V9).
//!
//! A way in and nothing more. The vault's page is on an origin of its own
//! so that this app can neither read what is typed there nor stand in for
//! it, so nothing it holds is asked for or shown here: not an entry, not an
//! account, not a site.

use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

/// Where both installers put it, writable by root alone. Named whole and
/// not looked for on `PATH`: the answer is a link the owner will type a
/// password behind.
const VAULT: &str = "/usr/local/bin/mecha-vault";
const LIMIT: Duration = Duration::from_secs(5);
/// How many may be asking at once. Each starts a program that holds one of
/// the vault's connections, and any page the owner has open can send a read.
static ASKING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// GET /api/settings/vault
pub(super) async fn show() -> Response {
    Json(in_turn(&ASKING, LIMIT, Path::new(VAULT)).await).into_response()
}

async fn in_turn(turns: &tokio::sync::Semaphore, wait: Duration, vault: &Path) -> Value {
    match tokio::time::timeout(wait, turns.acquire()).await {
        Ok(Ok(_turn)) => asked(vault).await,
        _ => json!({ "installed": vault.exists(), "error": "too many are asking it at once" }),
    }
}

/// `installed`, and one of `page` (null for a vault with none) or `error`.
async fn asked(vault: &Path) -> Value {
    if !vault.exists() {
        return json!({ "installed": false });
    }
    let ran = tokio::process::Command::new(vault)
        .args(["page", "--json"])
        .env_clear()
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let trouble = |why: &str| json!({ "installed": true, "error": why });
    let out = match tokio::time::timeout(LIMIT, ran).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => return trouble(&format!("it could not be asked: {e}")),
        Err(_) => return trouble("it did not answer in time"),
    };
    if !out.status.success() {
        // clap's own exit code: a vault from before it could be asked this.
        if out.status.code() == Some(2) {
            return trouble("it is an older version that cannot say where its page is");
        }
        let said = String::from_utf8_lossy(&out.stderr);
        let said: String = said.trim().chars().take(300).collect();
        return trouble(if said.is_empty() {
            "it did not say why"
        } else {
            &said
        });
    }
    let said: Option<Value> = serde_json::from_slice(&out.stdout).ok();
    match said.as_ref().and_then(|s| s.get("page")) {
        Some(Value::Null) => json!({ "installed": true, "page": null }),
        Some(Value::String(page)) if is_a_page(page) => json!({ "installed": true, "page": page }),
        _ => trouble("what it said about its page could not be read"),
    }
}

/// An https address with a port and nothing after it, which is all the
/// vault's page ever has.
fn is_a_page(address: &str) -> bool {
    let Some((host, port)) = address
        .strip_prefix("https://")
        .and_then(|rest| rest.split_once(':'))
    else {
        return false;
    };
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        && !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    async fn saying(script: &str) -> Value {
        let dir = mecha_core::testdir::TestDir::new("vault-page");
        let at = dir.join("mecha-vault");
        std::fs::write(&at, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
        asked(&at).await
    }

    #[tokio::test]
    async fn a_vault_is_absent_or_has_a_page_or_has_none_or_is_in_trouble() {
        let absent = asked(Path::new("/nowhere/mecha-vault")).await;
        assert_eq!(absent, json!({ "installed": false }));
        let page = "https://host.example.ts.net:8445";
        assert_eq!(
            saying(&format!(
                r#"[ "$*" = "page --json" ] && echo '{{"page":"{page}"}}'"#
            ))
            .await,
            json!({ "installed": true, "page": page })
        );
        assert_eq!(
            saying(r#"echo '{"page":null}'"#).await,
            json!({ "installed": true, "page": null })
        );
        for (script, why) in [
            ("exit 2", "older version"),
            (
                "echo 'nobody is answering' >&2; exit 1",
                "nobody is answering",
            ),
            ("echo nonsense", "could not be read"),
            (
                r#"echo '{"page":"javascript:alert(1)"}'"#,
                "could not be read",
            ),
        ] {
            let said = saying(script).await;
            assert_eq!(said["installed"], true);
            assert!(said.get("page").is_none(), "{said}");
            assert!(said["error"].as_str().unwrap().contains(why), "{said}");
        }
    }

    #[tokio::test]
    async fn it_is_asked_a_few_times_at_once_and_no_more() {
        let turns = tokio::sync::Semaphore::new(1);
        let held = turns.acquire().await.unwrap();
        let (here, soon) = (Path::new("/bin/sh"), Duration::from_millis(20));
        let said = in_turn(&turns, soon, here).await;
        assert_eq!(said["error"], "too many are asking it at once");
        drop(held);
        let gone = in_turn(&turns, soon, Path::new("/nowhere/mecha-vault")).await;
        assert_eq!(gone, json!({ "installed": false }));
    }

    #[test]
    fn only_the_shape_a_vaults_page_has_is_a_link() {
        assert!(is_a_page("https://host.example.ts.net:8445"));
        for not in [
            "http://host.example.ts.net:8445",
            "https://host.example.ts.net",
            "https://host.example.ts.net:8445/x",
            "https://me@host.example.ts.net:8445",
            "https://host.example.ts.net:99999",
            "https://:8445",
            "javascript:alert(1)",
            "",
        ] {
            assert!(!is_a_page(not), "{not}");
        }
    }
}
