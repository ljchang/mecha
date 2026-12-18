//! A run that comes back as an error leaves a record that says so. The
//! actual binary against a local server that refuses every request.

use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;

/// Answers every request with 401 and the given body: a terminal class, so
/// nothing is retried.
fn refusing_server(body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            // The whole request before the answer, or the client may see a
            // reset in place of the status.
            let mut seen = Vec::new();
            let mut chunk = [0u8; 4096];
            while let Ok(n) = stream.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                seen.extend_from_slice(&chunk[..n]);
                let Some(head) = seen.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let length = String::from_utf8_lossy(&seen[..head])
                    .lines()
                    .find_map(|l| {
                        let (name, value) = l.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                if seen.len() >= head + 4 + length {
                    break;
                }
            }
            let _ = write!(
                stream,
                "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://{address}/v1")
}

#[test]
fn an_errored_run_writes_its_class_before_the_taint_and_the_report_counts_it() {
    let root = std::env::temp_dir().join(format!("mecha-run-error-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("home");
    let work = root.join("work");
    for dir in [&home, &work] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let base_url = refusing_server(r#"{"error":{"message":"the harbour key was refused"}}"#);
    std::fs::write(
        home.join("config.toml"),
        format!(
            "default_provider = \"fixture\"\n[providers.fixture]\nkind = \"openai-compatible\"\n\
             base_url = \"{base_url}\"\nmodel = \"fixture\"\nmax_retries = 0\n\
             [sandbox]\nkind = \"none\"\n"
        ),
    )
    .unwrap();
    let mecha = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_mecha"))
            .args(args)
            .current_dir(&work)
            .env_clear()
            .env("HOME", root.join("user"))
            .env("MECHA_HOME", &home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap()
    };

    let run = mecha(&["run", "--no-mcp", "--no-code-tool", "Say hello."]);
    assert!(!run.status.success(), "the provider refused every request");

    let path = std::fs::read_dir(home.join("sessions"))
        .unwrap()
        .next()
        .expect("the run kept a session")
        .unwrap()
        .path();
    let transcript = std::fs::read_to_string(&path).unwrap();
    let rows: Vec<Value> = transcript
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let at = |kind: &str| rows.iter().rposition(|r| r["record"] == kind);
    let error = &rows[at("run_error").unwrap_or_else(|| panic!("no error record: {transcript}"))];
    assert_eq!(error["class"], "auth");
    // `mecha run` records the turn as the run left it.
    assert_eq!(error["rolled_back"], false);
    assert!(error["ended_at"].is_string());
    // The taint stays the run's last record, and no outcome is made up.
    assert!(at("run_error") < at("taint"), "{transcript}");
    assert_eq!(at("taint"), Some(rows.len() - 1));
    assert_eq!(at("outcome"), None);
    // One closed word of the failure, never the server's.
    assert!(!transcript.contains("harbour key"), "{transcript}");

    let report = mecha(&["sessions", "calls", "--json"]);
    assert!(
        report.status.success(),
        "{}",
        String::from_utf8_lossy(&report.stderr)
    );
    let report: Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(
        report["run_errors"],
        serde_json::json!({"recorded": 1, "rolled_back": 0, "by_class": {"auth": 1}})
    );
    // It made no call, so the run table has no row for it.
    assert_eq!(report["runs"]["all"]["runs"], 0);

    let _ = std::fs::remove_dir_all(&root);
}
