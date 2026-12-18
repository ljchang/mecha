//! The browser's jail with the real `mecha` as the relay inside it, and the
//! real policy: no test seam anywhere in the path.
//!
//! `mecha-core`'s own test of the jail admits a loopback fixture through a
//! constructor only its tests have, with the test binary as the helper. This
//! one is what a run will get: `mecha browser-inside` inside `bwrap`, and
//! `Policy::new`. With the real policy nothing on this machine is reachable,
//! so what is measured is exactly that.
//!
//! Skipped where there is no browser or no working `bwrap`, unless
//! `MECHA_TEST_REQUIRE_BACKENDS=1`.
#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use mecha_core::browser::chrome::{Chrome, Launcher, INSIDE_COMMAND};
use mecha_core::browser::proxy::{Policy, Reason};
use serde_json::json;
use tokio_util::sync::CancellationToken;

fn launcher() -> Option<Launcher> {
    let require = std::env::var("MECHA_TEST_REQUIRE_BACKENDS").as_deref() == Ok("1");
    match Launcher::find().and_then(|l| l.preflight().map(|()| l)) {
        Ok(found) => Some(Launcher {
            helper: PathBuf::from(env!("CARGO_BIN_EXE_mecha")),
            helper_args: vec![INSIDE_COMMAND.to_string()],
            ..found
        }),
        Err(why) => {
            assert!(!require, "this machine cannot start a browser: {why}");
            eprintln!("skipped: {why}");
            None
        }
    }
}

#[test]
fn the_relay_does_nothing_outside_the_jail() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_mecha"))
        .arg(INSIDE_COMMAND)
        .env_remove(mecha_core::browser::chrome::INSIDE_ENV)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("only inside the jail"), "{said}");
}

/// No browser or network namespace needed. The real command must put
/// exactly the v1 HELLO on stdout, refuse a bad peer and never try to
/// launch the named program.
#[test]
fn the_inside_command_speaks_only_relay_on_stdio() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_mecha"))
        .arg(INSIDE_COMMAND)
        .env_clear()
        .env(
            mecha_core::browser::chrome::INSIDE_ENV,
            json!({"browser": "/nonexistent", "args": [], "probe": false}).to_string(),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    use std::io::Read;
    let mut hello = [0; 22];
    output.read_exact(&mut hello).unwrap();
    assert_eq!(&hello, b"\0\0\0\0\0\0\0\0\x0dMECHA-RELAY\0\x01");
    hello[21] = 2;
    input.write_all(&hello).unwrap();
    drop(input);
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    let why = String::from_utf8_lossy(&out.stderr);
    assert!(why.contains("HELLO version mismatch"), "{why}");
    assert_eq!(output.read(&mut hello).unwrap(), 0);
}

#[tokio::test]
async fn a_jailed_browser_cannot_reach_this_machine() {
    let Some(launcher) = launcher() else { return };

    // A service on this machine, standing for the model server.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    tokio::spawn({
        let hits = Arc::clone(&hits);
        async move {
            while listener.accept().await.is_ok() {
                hits.fetch_add(1, Ordering::SeqCst);
            }
        }
    });

    let chrome = Chrome::launch(&launcher, Policy::new(&[], &[]), CancellationToken::new())
        .await
        .unwrap();
    let cdp = chrome.cdp();
    let target = cdp
        .call(None, "Target.createTarget", json!({"url": "about:blank"}))
        .await
        .unwrap();
    let attached = cdp
        .call(
            None,
            "Target.attachToTarget",
            json!({"targetId": target["targetId"], "flatten": true}),
        )
        .await
        .unwrap();
    let session = attached["sessionId"].as_str().unwrap();

    for host in ["127.0.0.1", "localhost"] {
        cdp.call(
            Some(session),
            "Runtime.evaluate",
            json!({
                "expression": format!(
                    "fetch('http://{host}:{port}/', {{mode: 'no-cors'}}).then(() => 1).catch(() => 0)"
                ),
                "awaitPromise": true,
            }),
        )
        .await
        .unwrap();
    }

    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "a page reached a service on this machine"
    );
    let refused = chrome.refusals();
    for host in ["127.0.0.1", "localhost"] {
        assert!(
            refused
                .iter()
                .any(|r| r.host == host && r.port == port && r.reason == Reason::Internal),
            "{host} not refused as internal: {refused:?}"
        );
    }
}
