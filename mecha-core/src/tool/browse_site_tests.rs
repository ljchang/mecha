use super::*;
use std::path::Path;

/// A relay for one site, which has to be signed in to first. It writes down
/// everything it is asked.
const RELAY: &str = r#"#!/usr/bin/env python3
import json, os, sys, time
here = os.path.dirname(os.path.abspath(__file__))
def page(title, held=[], first=""):
    return {"at": "page", "turn": "t1", "refused": held,
            "page": first + 'address: "https://acme.example/"\ntitle: "%s"\n\nbutton "Save" [e1]' % title}
for line in sys.stdin:
    msg = json.loads(line)
    if "id" not in msg:
        continue
    method, p = msg.get("method"), msg.get("params")
    reply = {"jsonrpc": "2.0", "id": msg["id"]}
    if method == "initialize":
        reply["result"] = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                           "serverInfo": {"name": "mecha-vault-relay", "version": "0"}}
    else:
        with open(os.path.join(here, "asked.jsonl"), "a") as f:
            f.write(json.dumps([method, p]) + "\n")
        signed = os.path.join(here, "signed")
        if method == "mecha/vault/sites":
            reply["result"] = {"sites": ["zeta", "acme"]}
        elif method == "mecha/vault/sign-in":
            open(signed, "w").close()
            reply["result"] = {"at": "signed_in"}
        elif method == "mecha/vault/read":
            if os.path.exists(os.path.join(here, "slow")):
                time.sleep(1)
            reply["result"] = page("Acme") if os.path.exists(signed) else {"at": "signed_out"}
        elif method == "mecha/vault/read/end":
            reply["result"] = {"at": "over", "why": "it was closed"}
        elif p["step"]["do"] == "ask":
            reply["result"] = {"at":"waiting"}
        elif p["step"]["do"] == "wait":
            with open(os.path.join(here, "decision")) as f:
                decision = f.read()
            if decision == "slow":
                time.sleep(2)
            reply["result"] = {"at":"decided","message":decision}
        elif p["step"]["do"] == "click":
            held = [{"method": "POST", "host": "acme.example", "path": "/save"}]
            reply["result"] = page("Saved?", held, "(not done: it did not move)\n")
        else:
            reply["result"] = {"at": "over", "why": "the owner opened this site, and has it now"}
    sys.stdout.write(json.dumps(reply) + "\n")
    sys.stdout.flush()
"#;

/// An opener whose vault is the script, in `dir`.
pub(crate) fn scripted(dir: &Path) -> Opener {
    use std::os::unix::fs::PermissionsExt;
    let relay = dir.join("mecha-vault-relay");
    std::fs::write(&relay, RELAY).unwrap();
    std::fs::set_permissions(&relay, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = Config::default();
    config.mcp.push(crate::config::McpServerConfig {
        name: "vault".into(),
        command: relay.display().to_string(),
        from_operator: true,
        ..Default::default()
    });
    Opener {
        config: Arc::new(config),
        provider: ProviderConfig {
            kind: "local".into(),
            base_url: Some("http://127.0.0.1:1".into()),
            ..Default::default()
        },
        model: Some("none".into()),
    }
}

/// The methods the vault was asked, in order.
pub(crate) fn asked_of(dir: &Path) -> Vec<String> {
    let log = std::fs::read_to_string(dir.join("asked.jsonl")).unwrap_or_default();
    log.lines()
        .map(|line| {
            let line: Value = serde_json::from_str(line).unwrap();
            let method = line[0].as_str().unwrap();
            method.trim_start_matches("mecha/vault/").to_string()
        })
        .collect()
}

#[tokio::test]
async fn a_reading_says_what_was_stopped_once_and_ends_when_the_vault_does() {
    let tmp = crate::testdir::TestDir::new("site");
    let opener = scripted(&tmp);
    assert_eq!(
        Opener::sites(&opener.config).await.unwrap(),
        ["acme", "zeta"]
    );
    assert!(Opener::sites(&Config::default()).await.unwrap().is_empty());

    let open = opener.open("acme").await.unwrap();
    let browser = SiteBrowser {
        session: Arc::new(Mutex::new(Some(open))),
    };
    let ctx = ToolCtx::default();
    let act = |input: Value| browser.call(input, &ctx);
    let missing = act(json!({ "action": "click" })).await.unwrap();
    assert!(missing.is_error && !missing.external, "nothing was asked");
    // The page it opened at is not read twice.
    let first = act(json!({ "action": "read" })).await.unwrap();
    assert!(first.external && first.content.contains("\"Acme\""));
    let before = ["sites", "read", "sign-in", "read"];
    assert_eq!(asked_of(&tmp), before);

    let click = json!({ "action": "click", "ref": "e1" });
    let clicked = act(click.clone()).await.unwrap();
    assert!(clicked.is_error && clicked.external);
    assert!(clicked.content.contains("POST acme.example/save"));
    assert!(clicked.content.contains("title: \"Saved?\""));
    let again = act(click.clone()).await.unwrap();
    assert!(!again.content.contains("POST"), "said once");

    let ended = act(json!({ "action": "read" })).await.unwrap();
    assert!(ended.is_error && ended.content.contains("the owner opened this site"));
    let asked = asked_of(&tmp).len();
    assert!(act(click).await.unwrap().is_error);
    // It is closed at the vault too, whoever ended it.
    for _ in 0..100 {
        if asked_of(&tmp).last().unwrap() == "read/end" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let all = asked_of(&tmp);
    assert_eq!(all.last().unwrap(), "read/end");
    assert!(all.len() <= asked + 1, "nothing was asked once it was over");
}

/// Given up on while the vault opens it, a site is not left open.
#[tokio::test]
async fn a_site_nobody_waited_for_is_closed() {
    let tmp = crate::testdir::TestDir::new("site");
    let opener = slow(&tmp);
    let soon = std::time::Duration::from_millis(500);
    let open = tokio::time::timeout(soon, opener.open("acme")).await;
    assert!(open.is_err());
    closed(&tmp).await;
}

/// [`scripted`], with a site that is signed in to and takes a second to open.
pub(crate) fn slow(dir: &Path) -> Opener {
    std::fs::write(dir.join("signed"), "").unwrap();
    std::fs::write(dir.join("slow"), "").unwrap();
    scripted(dir)
}

/// The site was opened once and then closed.
pub(crate) async fn closed(dir: &Path) {
    for _ in 0..200 {
        if asked_of(dir).last().is_some_and(|m| m == "read/end") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(asked_of(dir), ["read", "read/end"]);
}

#[test]
fn an_act_is_the_vaults_step_or_says_what_is_missing() {
    // The vault's test (`mecha-vault/src/reading.rs`) takes the same words.
    for (call, step) in [
        (
            json!({"action":"ask","request":"w1"}),
            json!({"do":"ask","request":"w1"}),
        ),
        (json!({ "action": "read" }), json!({ "do": "read" })),
        (json!({ "action": "back" }), json!({ "do": "back" })),
        (
            json!({ "action": "open", "address": "https://acme.example/" }),
            json!({ "do": "open", "address": "https://acme.example/" }),
        ),
        (
            json!({ "action": "click", "ref": "e1" }),
            json!({ "do": "click", "reference": "e1" }),
        ),
        (
            json!({ "action": "type", "ref": "e2", "text": "shoes" }),
            json!({ "do": "type", "reference": "e2", "text": "shoes", "submit": false }),
        ),
        (
            json!({ "action": "choose", "ref": "e3", "option": "Two" }),
            json!({ "do": "choose", "reference": "e3", "option": "Two" }),
        ),
    ] {
        assert_eq!(asked(&call).unwrap(), step);
    }
    for not in [
        json!({}),
        json!({ "action": "delete" }),
        json!({"action":"ask"}),
        json!({ "action": "open" }),
        json!({ "action": "type", "ref": "e2" }),
        json!({ "action": "choose", "option": "Two" }),
    ] {
        assert!(asked(&not).is_err(), "{not}");
    }
}

/// The vault stops a method, not an act, so a driver told that its clicks
/// change nothing would have no reason to leave an unsubscribe link alone.
#[test]
fn the_driver_is_told_that_a_link_can_act() {
    let prompt = driver_profile().system_prompt.unwrap();
    assert!(
        prompt.contains("may not be stopped, so never open or click a link that would unsubscribe"),
        "{prompt}"
    );
}

#[test]
fn the_vaults_rows_are_data_and_only_a_site_can_ask() {
    let page = json!({"at":"page","turn":"t1","page":"p","refused":[{"method":"POST","host":"acme.example","path":"/save"}],"held":[{"id":"w1","method":"POST","host":"acme.example","path":"/save","size":4}],"failed":[],"incomplete":false});
    let Read::Page { mut requests, .. } = read_of(page).unwrap() else {
        panic!()
    };
    requests.failed.push(Row {
        id: "r1".into(),
        method: "POST".into(),
        host: "acme.example".into(),
        path: "/query\nask".into(),
        size: 6,
    });
    requests.incomplete = true;
    let text = held_back(requests, &mut BTreeSet::new());
    for part in [
        "w1",
        "POST acme.example/save",
        "4 bytes",
        "r1",
        "6 bytes",
        "could not be shown whole",
    ] {
        assert!(text.contains(part), "{text}");
    }
    assert!(!text.contains("\nask"));
    let schema = SiteBrowser::default().input_schema();
    assert!(schema["properties"]["request"].is_object());
    assert!(schema["properties"]["action"]["enum"]
        .as_array()
        .unwrap()
        .contains(&json!("ask")));
    assert!(!action_schema().to_string().contains("ask"));
    assert_eq!(driver_profile().tools, ["site_browser"]);
    assert!(matches!(
        read_of(json!({"at":"waiting"})),
        Ok(Read::Waiting)
    ));
    assert!(matches!(
        read_of(json!({"at":"decided","message":"sent once"})),
        Ok(Read::Decided { .. })
    ));
    for method in [
        "mecha/vault/held",
        "mecha/vault/held/answer",
        "mecha/vault/held/refuse",
    ] {
        use crate::tool::effect::{harness_methods, FirstParty};
        assert!(harness_methods(FirstParty::Vault).contains(&method));
    }
}

#[tokio::test]
async fn only_an_attended_chat_asks_and_stop_ends_a_wait() {
    use crate::browser::record::{list, Recorder};
    let dir = crate::testdir::TestDir::new("asking");
    let opener = scripted(&dir);
    std::fs::write(dir.join("signed"), "").unwrap();
    let session = opener.open("acme").await.unwrap();
    let browser = SiteBrowser {
        session: Arc::new(Mutex::new(Some(session))),
    };
    let root = dir.join("runs");
    let record =
        Recorder::start_on(&root, "s", None, Some("acme"), "t", chrono::Utc::now()).unwrap();
    let mut ctx = ToolCtx {
        browse_record: Some(Arc::new(record)),
        ..Default::default()
    };
    let ask = json!({"action":"ask","request":"w1"});
    let off = browser.call(ask.clone(), &ctx).await.unwrap();
    assert!(
        off.is_error
            && !off.external
            && off.content.contains("Nobody")
            && off.content.contains("w1")
    );
    assert_eq!(asked_of(&dir), ["read"]);
    ctx.site_questions = true;
    let waiting = || list(&root).unwrap().0[0].run.waiting;
    for decision in ["sent once", "the owner said no", "the time ran out"] {
        std::fs::write(dir.join("decision"), decision).unwrap();
        let out = browser.call(ask.clone(), &ctx).await.unwrap();
        assert!(out.external && out.content.contains(decision), "{out:?}");
        assert!(!waiting());
    }
    std::fs::write(dir.join("decision"), "slow").unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    ctx.cancel = Some(cancel.clone());
    let stop = async {
        while !waiting() || asked_of(&dir).len() < 9 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        cancel.cancel();
    };
    let (out, ()) = tokio::time::timeout(std::time::Duration::from_secs(1), async {
        tokio::join!(browser.call(ask, &ctx), stop)
    })
    .await
    .unwrap();
    assert!(out.unwrap().content.contains(STOPPED));
    assert!(!waiting());
}

#[tokio::test]
async fn the_driver_ends_its_own_wait_at_fifteen_minutes() {
    use crate::browser::record::Recorder;
    let dir = crate::testdir::TestDir::new("asking");
    let opener = scripted(&dir);
    std::fs::write(dir.join("signed"), "").unwrap();
    std::fs::write(dir.join("decision"), "slow").unwrap();
    let browser = SiteBrowser {
        session: Arc::new(Mutex::new(Some(opener.open("acme").await.unwrap()))),
    };
    let record = Recorder::start_on(
        &dir.join("runs"),
        "s",
        None,
        Some("acme"),
        "t",
        chrono::Utc::now(),
    )
    .unwrap();
    let ctx = ToolCtx {
        browse_record: Some(Arc::new(record)),
        site_questions: true,
        ..Default::default()
    };
    let expire = async {
        while asked_of(&dir).len() < 3 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(901)).await;
    };
    let (out, ()) = tokio::join!(
        browser.call(json!({"action":"ask","request":"w1"}), &ctx),
        expire
    );
    let out = out.unwrap();
    assert!(
        out.is_error && out.content.contains("the time ran out"),
        "{out:?}"
    );
}
