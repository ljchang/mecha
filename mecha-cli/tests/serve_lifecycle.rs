//! Drive the real daemon: dropping a library future cannot test SIGTERM.
use std::time::Duration;

// A deliberately failed shutdown regression must not leave its blocking MCP
// fixture alive when kill_on_drop terminates the parent without destructors.
struct FixtureCleanup(std::path::PathBuf);
impl Drop for FixtureCleanup {
    fn drop(&mut self) {
        if let Ok(pid) = std::fs::read_to_string(self.0.join("mcp.pid")) {
            let _ = std::process::Command::new("kill")
                .args(["-KILL", pid.trim()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

/// Two free ports below every system's ephemeral range (Linux's starts at
/// 32768, macOS's at 49152). A port the kernel handed out and took back is
/// one it hands out again — on macOS, in sequence — so a port read from
/// `bind(":0")` and dropped before serve binds it could go to the next
/// outgoing connection first: `Address already in use` on 49532, on macOS
/// CI (#683), after holding both ports until both were read had fixed only
/// the two being equal.
fn two_free_ports() -> (u16, u16) {
    let seed = (std::process::id() as u16)
        ^ (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u16)
            .unwrap_or(0));
    two_free_ports_from_seed(seed)
}

fn two_free_ports_from_seed(seed: u16) -> (u16, u16) {
    // Probing drops the listener before the child binds. Keep process-wide
    // claims so parallel fixtures cannot select the same still-unbound port.
    static CLAIMED: std::sync::Mutex<std::collections::BTreeSet<u16>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut claimed = CLAIMED.lock().unwrap();
    let (a, b) = {
        let mut free = (0..4000u16)
            .map(|i| 20_000 + (seed.wrapping_add(i.wrapping_mul(7)) % 10_000))
            .filter(|p| {
                !claimed.contains(p) && std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok()
            });
        let a = free.next().expect("a free port in 20000..30000");
        let b = free
            .find(|p| *p != a)
            .expect("a second free port in 20000..30000");
        (a, b)
    };
    claimed.extend([a, b]);
    (a, b)
}

/// Wait for a serve just started to be `ready`: false if it lost one of its
/// ports, and is then ended. A port found free is let go before serve binds
/// it, and something else on the machine can take it in between. No way of
/// choosing one closes that, so whoever started it starts another on other
/// ports. Without its web port serve ends; without its voice port it says so
/// and goes on. Whatever else it dies of is the test's to report.
async fn came_up(
    child: &mut tokio::process::Child,
    log: &std::path::Path,
    ready: impl AsyncFn() -> bool,
) -> bool {
    let lost = || {
        let said = std::fs::read_to_string(log).unwrap();
        (said.contains("Address already in use"), said)
    };
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            // Asked before the log is read, so that a serve that has ended
            // has said all it will. And before `ready`: whatever took the
            // port may answer.
            let ended = child.try_wait().unwrap().is_some();
            let (lost_one, said) = lost();
            if lost_one {
                let _ = child.kill().await;
                return false;
            }
            assert!(!ended, "{said}");
            // Bounded, since whatever took the port may also take the
            // question and never answer.
            if let Ok(true) = tokio::time::timeout(Duration::from_secs(1), ready()).await {
                // Serve says a port is lost before it answers on the other,
                // so what took it cannot have answered for it unseen.
                if !lost().0 {
                    return true;
                }
                continue;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("serve came up")
}

/// How many times a serve is started for one test.
const STARTS: usize = 5;

/// Held by this test, as by anything else on the machine.
#[tokio::test]
async fn a_serve_that_loses_its_web_port_is_started_on_another() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken = (taken.local_addr().unwrap().port(), taken);
    let first = (taken.0, two_free_ports().0);
    check_shutdown_from(Case::Partial, Some(first)).await;
}

#[tokio::test]
async fn a_serve_that_loses_its_voice_port_is_started_on_another() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken = (taken.local_addr().unwrap().port(), taken);
    let first = (two_free_ports().0, taken.0);
    check_shutdown_from(Case::Partial, Some(first)).await;
}

#[test]
fn port_selection_does_not_reissue_unbound_ports_to_another_fixture() {
    // Equal seeds reproduce overlapping choices without scheduling or starting
    // a daemon: the first fixture has selected its pair but has not bound it.
    let first = two_free_ports_from_seed(0x5a5a);
    let second = two_free_ports_from_seed(0x5a5a);
    let selected = [first.0, first.1, second.0, second.1];
    assert_eq!(
        selected
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        4,
        "parallel fixtures must not receive a port already selected for startup"
    );
    assert!(selected
        .into_iter()
        .all(|port| (20_000..30_000).contains(&port)));
}

#[tokio::test]
async fn sigterm_closes_sse_and_records_the_partial_turn() {
    check_shutdown(Case::Partial).await;
}

#[tokio::test]
async fn sigterm_resolves_a_pending_question() {
    check_shutdown(Case::Question).await;
}

#[tokio::test]
async fn a_second_ctrl_c_forces_shutdown_during_a_blocked_mcp_call() {
    check_shutdown(Case::Force).await;
}

#[tokio::test]
async fn steering_that_arrives_in_the_final_answer_gets_its_own_turn_on_every_device() {
    check_shutdown(Case::OwnTurn).await;
}

#[tokio::test]
async fn folded_steering_is_acknowledged_once_and_recorded() {
    check_shutdown(Case::Delivered).await;
}

#[derive(Clone, Copy, Debug)]
enum Case {
    Partial,
    Question,
    Force,
    /// The steer arrives in the final answer, which reads none: it waits
    /// for a turn of its own (owner, 2026-10-21 — it used to be retracted
    /// as "too late", and a second picture asked for mid-reply was lost).
    OwnTurn,
    Delivered,
}

async fn check_shutdown(case: Case) {
    check_shutdown_from(case, None).await;
}

/// `first` is the web and voice ports tried first, for a test of losing one.
async fn check_shutdown_from(case: Case, first: Option<(u16, u16)>) {
    let available = tokio::process::Command::new("python3")
        .arg("--version")
        .output()
        .await
        .is_ok_and(|out| out.status.success());
    if !available {
        assert!(
            std::env::var_os("MECHA_TEST_REQUIRE_BACKENDS").is_none(),
            "python3 is required for the serve lifecycle fixture"
        );
        eprintln!("skipping: python3 unavailable for the serve lifecycle fixture");
        return;
    }
    let question = matches!(case, Case::Question);
    let force = matches!(case, Case::Force);
    let delivered = matches!(case, Case::Delivered);
    let finish_normally = matches!(case, Case::Delivered | Case::OwnTurn);
    let root = std::env::temp_dir().join(format!(
        "mecha-serve-exit-{}-{case:?}-{first:?}",
        std::process::id()
    ));
    let _cleanup = FixtureCleanup(root.clone());
    let home = root.join("home");
    let work = root.join("work");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let provider = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider_addr = provider.local_addr().unwrap();
    let finish = tokio_util::sync::CancellationToken::new();
    let finish_provider = finish.clone();
    let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let app = axum::Router::new().route("/v1/chat/completions", axum::routing::post(move || {
        let finish = finish_provider.clone();
        let first_call = requests.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0;
        async move {
            use futures::StreamExt;
            let chunk = if force {
                serde_json::json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"hang-1","type":"function","function":{"name":"fixture__hang","arguments":"{}"}}]},"finish_reason":"tool_calls"}]})
            } else if question {
                serde_json::json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"ask-1","type":"function","function":{"name":"ask_user","arguments":"{\"question\":\"Continue?\"}"}}]},"finish_reason":"tool_calls"}]})
            } else if delivered && first_call {
                serde_json::json!({"choices":[{"index":0,"delta":{"content":"Saved partial answer","tool_calls":[{"index":0,"id":"read-1","type":"function","function":{"name":"fs_read","arguments":"{\"path\":\"missing.txt\"}"}}]},"finish_reason":null}]})
            } else {
                // A finished sentence, then more to come: a call speaks a
                // sentence once it ends (`voice::speech`), so a phrase still
                // open would never reach the voice stream this test reads
                // before it signals.
                serde_json::json!({"choices":[{"index":0,"delta":{"content":"Saved partial answer. "},"finish_reason":if delivered {Some("stop")} else {None}}]})
            };
            let first = futures::stream::once(async move {
                Ok::<_, std::convert::Infallible>(axum::response::sse::Event::default().data(chunk.to_string()))
            });
            let rest = if question || force || (delivered && !first_call) {
                futures::stream::empty().boxed()
            } else {
                futures::stream::once(async move {
                    finish.cancelled().await;
                    let reason = if delivered { "tool_calls" } else { "stop" };
                    Ok(axum::response::sse::Event::default().data(serde_json::json!({"choices":[{"index":0,"delta":{},"finish_reason":reason}]}).to_string()))
                }).boxed()
            };
            axum::response::Sse::new(first.chain(rest))
        }
    }));
    let provider_task = tokio::spawn(async move { axum::serve(provider, app).await.unwrap() });
    let mcp_script = root.join("mcp.py");
    let mcp_pid = root.join("mcp.pid");
    std::fs::write(
        &mcp_script,
        r#"import json, os, sys, time
from pathlib import Path
Path(sys.argv[1]).write_text(str(os.getpid()))
for line in sys.stdin:
    req = json.loads(line)
    if 'id' in req:
        if req.get('method') == 'tools/call':
            Path(sys.argv[1] + '.called').touch()
            while True:
                time.sleep(0.05)
        result = {'tools': [{'name': 'hang', 'description': 'wait', 'inputSchema': {'type': 'object'}, 'annotations': {'readOnlyHint': True}}]} if req.get('method') == 'tools/list' else {}
        print(json.dumps({'jsonrpc':'2.0', 'id':req['id'], 'result':result}), flush=True)
while True:
    time.sleep(0.05)
"#,
    )
    .unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!(
            r#"
default_provider = "fixture"
[providers.fixture]
kind = "openai-compatible"
base_url = "http://{provider_addr}"
model = "fixture"
max_retries = 0
[tools]
enabled = ["fs_read"]
[sandbox]
kind = "none"
[features]
web = true
# The voice facade these drive is voice calls' (`serve` mounts it only with
# calls on, since step 3b).
voice = true
[[mcp]]
name = "fixture"
command = "python3"
args = [{mcp_script:?}, {mcp_pid:?}]
sandbox = false
"#
        ),
    )
    .unwrap();
    let client = reqwest::Client::builder()
        .default_headers(
            [
                (
                    "Tailscale-User-Login".parse().unwrap(),
                    "test@example.com".parse().unwrap(),
                ),
                ("X-Mecha-Request".parse().unwrap(), "1".parse().unwrap()),
            ]
            .into_iter()
            .collect(),
        )
        .build()
        .unwrap();
    let log_path = root.join("serve.log");
    let mut first = first;
    let mut starts = 0;
    let (mut child, port, voice_port) = loop {
        starts += 1;
        assert!(starts <= STARTS, "no two ports stayed free");
        let (port, voice_port) = first.take().unwrap_or_else(two_free_ports);
        let log = std::fs::File::create(&log_path).unwrap();
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_mecha"))
            .args([
                "serve",
                "--port",
                &port.to_string(),
                "--voice-port",
                &voice_port.to_string(),
                "--owner-login",
                "test@example.com",
            ])
            .env("MECHA_HOME", &home)
            .env("MECHA_SESSION_KIND", "test")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .current_dir(&work)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        // Both listeners: serve binds the voice facade after the web port, and
        // a test that reached for it on `/api/ping` alone was refused (CI's
        // 1.89 arm on #683).
        let ready = async || {
            let ping = format!("http://127.0.0.1:{port}/api/ping");
            client.get(ping).send().await.is_ok()
                && tokio::net::TcpStream::connect(("127.0.0.1", voice_port))
                    .await
                    .is_ok()
        };
        if came_up(&mut child, &log_path, ready).await {
            break (child, port, voice_port);
        }
        // What it had started, before the next one's takes its pid file.
        drop(FixtureCleanup(root.clone()));
    };
    let base = format!("http://127.0.0.1:{port}");
    let opened = client
        .post(format!("{base}/api/chat/shutdown"))
        .send()
        .await
        .unwrap();
    assert!(
        opened.status().is_success(),
        "{}",
        opened.text().await.unwrap()
    );
    let mut events = client
        .get(format!("{base}/api/chat/shutdown/events"))
        .send()
        .await
        .unwrap();
    assert!(events.status().is_success());
    let mut observer = client
        .get(format!("{base}/api/chat/shutdown/events"))
        .send()
        .await
        .unwrap();
    let sent = client
        .post(format!("{base}/api/chat/shutdown/send"))
        .json(&serde_json::json!({"text":"hello", "request_id":"request-1"}))
        .send()
        .await
        .unwrap();
    assert!(sent.status().is_success());
    let until = if force {
        "fixture__hang"
    } else if question {
        "Continue?"
    } else {
        "Saved partial answer"
    };
    for response in [&mut events, &mut observer] {
        let seen = read_until(response, until).await;
        let input = seen
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|ev| ev["type"] == "user")
            .expect("a watching device missed the typed input");
        assert_eq!(input["request_id"], "request-1");
        assert_eq!(input["spoken"], false);
    }
    let steered = client
        .post(format!("{base}/api/chat/shutdown/send"))
        .json(&serde_json::json!({"text":"same words", "request_id":"request-2"}))
        .send()
        .await
        .unwrap();
    assert!(steered.status().is_success());
    for response in [&mut events, &mut observer] {
        let seen = read_until(response, "request-2").await;
        assert!(
            seen.contains("\"type\":\"queued\""),
            "steering was not broadcast: {seen}"
        );
        assert_eq!(seen.matches("request-2").count(), 1);
    }
    if finish_normally {
        finish.cancel();
        for response in [&mut events, &mut observer] {
            // A steer the run read is receipted; one it never read starts
            // its own turn as the run ends, and that turn ends too.
            let dones = if delivered { 1 } else { 2 };
            let seen = read_until_n(response, "\"type\":\"done\"", dones).await;
            if delivered {
                assert!(seen.contains("queued_delivered"), "missing receipt: {seen}");
            } else {
                assert!(
                    !seen.contains("queued_discarded"),
                    "a steer the run never read was dropped: {seen}"
                );
                let own = seen
                    .lines()
                    .filter_map(|line| line.strip_prefix("data: "))
                    .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                    .any(|ev| ev["type"] == "user" && ev["request_id"] == "request-2");
                assert!(own, "the unread steer never got its own turn: {seen}");
            }
            assert_eq!(
                seen.matches("request-2").count(),
                1,
                "receipt must update one existing input"
            );
        }
    }
    // A connection still reading its request must also leave on shutdown.
    let _idle_voice = tokio::net::TcpStream::connect(("127.0.0.1", voice_port))
        .await
        .unwrap();
    let mut voice = if !question && !force && !finish_normally {
        let mut response = client.post(format!("http://127.0.0.1:{voice_port}/v1/chat/completions"))
            .json(&serde_json::json!({"model":"fixture", "stream":true, "messages":[{"role":"user", "content":"speak"}]}))
            .send().await.unwrap();
        assert!(response.status().is_success());
        read_until(&mut response, "Saved partial answer").await;
        Some(response)
    } else {
        None
    };
    if force {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !root.join("mcp.pid.called").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the run never entered its blocking tool");
    }
    let signal = if force { "-INT" } else { "-TERM" };
    assert!(tokio::process::Command::new("kill")
        .args([signal, &child.id().unwrap().to_string()])
        .status()
        .await
        .unwrap()
        .success());
    if force {
        // Closing SSE proves the first signal reached the drain. Wait for
        // that observation rather than guessing how fast a loaded CI host is.
        tokio::time::timeout(Duration::from_secs(5), async {
            while events.chunk().await.unwrap().is_some() {}
        })
        .await
        .expect("first signal never closed SSE");
        assert!(
            child.try_wait().unwrap().is_none(),
            "first Ctrl-C should drain cooperatively"
        );
        assert!(tokio::process::Command::new("kill")
            .args([signal, &child.id().unwrap().to_string()])
            .status()
            .await
            .unwrap()
            .success());
    }
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("shutdown hung with SSE open")
        .unwrap();
    provider_task.abort();
    // Keep all response bodies alive until exit; idle/open sockets cannot
    // accidentally make this pass by causing client-side cancellation.
    if !force {
        while events.chunk().await.unwrap().is_some() {}
    }
    if let Some(response) = voice.as_mut() {
        while response.chunk().await.unwrap().is_some() {}
    }
    assert!(
        status.success(),
        "serve exited without graceful shutdown: {status}"
    );
    let transcripts = std::fs::read_dir(home.join("sessions"))
        .unwrap()
        .map(|p| std::fs::read_to_string(p.unwrap().path()).unwrap())
        .collect::<String>();
    if !question && !force {
        assert!(
            transcripts.contains("Saved partial answer"),
            "partial answer was lost: {transcripts}"
        );
    }
    if !force {
        assert!(
            transcripts.contains(if finish_normally {
                "\"stop_cause\":\"completed\""
            } else {
                "\"stop_cause\":\"shutdown\""
            }),
            "shutdown outcome was not recorded: {transcripts}"
        );
        assert!(transcripts.contains("\"taint\""), "taint was not recorded");
        if !question && !finish_normally {
            assert_eq!(
                transcripts.matches("\"stop_cause\":\"shutdown\"").count(),
                2,
                "both typed and unhosted voice runs must finish recording"
            );
        }
    }
    if finish_normally {
        assert!(
            transcripts.contains("same words"),
            "steering belongs in the transcript, folded in or as its own turn"
        );
    }
    let pid = std::fs::read_to_string(mcp_pid).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while tokio::process::Command::new("kill")
            .args(["-0", &pid])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await
            .unwrap()
            .success()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("shutdown left its stdio MCP process alive");
    std::fs::remove_dir_all(root).unwrap();
}

async fn read_until(response: &mut reqwest::Response, needle: &str) -> String {
    read_until_n(response, needle, 1).await
}

/// Read until `needle` has been seen `n` times.
async fn read_until_n(response: &mut reqwest::Response, needle: &str, n: usize) -> String {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut seen = String::new();
        while let Some(chunk) = response.chunk().await.unwrap() {
            seen.push_str(&String::from_utf8_lossy(&chunk));
            if seen.matches(needle).count() >= n {
                return seen;
            }
        }
        panic!("stream ended before {needle}: {seen}");
    })
    .await
    .unwrap()
}

// A real daemon and its CLI children, with no model requests.
async fn serve_without_voice(
    root: &std::path::Path,
) -> (tokio::process::Child, std::net::TcpListener, u16, u16) {
    let home = root.join("home");
    let work = root.join("work");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    // A provider that is never asked: the chat only has to build.
    let provider = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let provider_addr = provider.local_addr().unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "default_provider = \"fixture\"\n[providers.fixture]\nkind = \"openai-compatible\"\n\
             base_url = \"http://{provider_addr}\"\nmodel = \"fixture\"\nmax_retries = 0\n\
             [tools]\nenabled = [\"fs_read\"]\n[sandbox]\nkind = \"none\"\n\
             [features]\nweb = true\nvoice = false\n"
        ),
    )
    .unwrap();
    let log_path = root.join("serve.log");
    let client = reqwest::Client::new();
    for _ in 0..STARTS {
        let (port, voice_port) = two_free_ports();
        let log = std::fs::File::create(&log_path).unwrap();
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_mecha"))
            .args([
                "serve",
                "--port",
                &port.to_string(),
                "--voice-port",
                &voice_port.to_string(),
                "--owner-login",
                "test@example.com",
            ])
            .env("MECHA_HOME", &home)
            .env("HOME", &home)
            .env_remove("MECHA_QUESTIONS_DIR")
            .env_remove(mecha_core::closure::POSTURE_ENV)
            .env("MECHA_SESSION_KIND", "test")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .current_dir(&work)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let ready = async || {
            client
                .get(format!("http://127.0.0.1:{port}/api/ping"))
                .header("Tailscale-User-Login", "test@example.com")
                .send()
                .await
                .is_ok()
        };
        if came_up(&mut child, &log_path, ready).await {
            return (child, provider, port, voice_port);
        }
    }
    panic!("no two ports stayed free");
}

// The unit-test router runs inside a test binary. Only the real daemon
// can show that the owner route spawns a CLI child that passes the gate.
#[tokio::test]
async fn a_dismissed_question_leaves_needs_you_and_refuses_a_stale_answer() {
    let root = std::env::temp_dir().join(format!("mecha-dismiss-{}", uuid::Uuid::new_v4()));
    let (mut child, _provider, port, _) = serve_without_voice(&root).await;
    let store = mecha_core::questions::QuestionStore::open(root.join("home/questions")).unwrap();
    let q = store
        .park(
            "Which file?",
            vec![],
            "s",
            None,
            None,
            Default::default(),
            None,
        )
        .unwrap();
    let url = format!("http://127.0.0.1:{port}/api/questions");
    let client = reqwest::Client::new();
    let listing = || async {
        client
            .get(&url)
            .header("Tailscale-User-Login", "test@example.com")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap()
    };
    let post = |verb: &str, body: serde_json::Value| {
        client
            .post(format!("{url}/{verb}"))
            .header("Tailscale-User-Login", "test@example.com")
            .header("X-Mecha-Request", "1")
            .json(&body)
            .send()
    };
    assert_eq!(listing().await["items"][0]["id"], q.id);
    let response = post("dismiss", serde_json::json!({"question": q.id}))
        .await
        .unwrap();
    assert!(
        response.status().is_success(),
        "{}",
        response.text().await.unwrap()
    );
    assert!(store.get(&q.id).unwrap().is_dismissed());
    assert_eq!(listing().await["items"], serde_json::json!([]));
    let response = post(
        "answer",
        serde_json::json!({"question": q.id, "answer":"small"}),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::CONFLICT);
    assert!(response.text().await.unwrap().contains("dismissed"));
    let _ = child.kill().await;
    let _ = std::fs::remove_dir_all(&root);
}

/// Step 3b: `serve` mounts its voice facade only with voice calls on at
/// start. The facade is a second listener that cannot refuse per request, so
/// with `voice = false` and a `--voice-port` nothing may listen there, and
/// the note says why (review of #452: the positive case alone left the guard
/// unmeasured — deleting it kept every other test green).
#[tokio::test]
async fn serve_does_not_mount_the_voice_facade_with_calls_off() {
    let root = std::env::temp_dir().join(format!("mecha-serve-nofacade-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (mut child, provider, _, voice_port) = serve_without_voice(&root).await;
    let log_path = root.join("serve.log");
    let facade = tokio::net::TcpStream::connect(("127.0.0.1", voice_port)).await;
    let log = std::fs::read_to_string(&log_path).unwrap();
    let _ = child.kill().await;
    drop(provider);
    let _ = std::fs::remove_dir_all(&root);
    assert!(facade.is_err(), "the facade listened with calls off\n{log}");
    assert!(log.contains("the voice facade is not mounted"), "{log}");
}
