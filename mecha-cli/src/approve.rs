//! Terminal approval gate.
//!
//! Anything that isn't read-only stops here and asks. "Always" is remembered
//! per tool for the life of the process — never persisted, because a decision
//! made in one session shouldn't silently apply to the next.

use async_trait::async_trait;
use mecha_core::tool::{Approver, Decision, Tool};
use serde_json::Value;
use std::collections::HashSet;
use std::io::Write;
use std::sync::Mutex;

#[derive(Default)]
pub struct TerminalApprover {
    always: Mutex<HashSet<String>>,
}

#[async_trait]
impl Approver for TerminalApprover {
    async fn approve(&self, tool: &dyn Tool, input: &Value) -> Decision {
        if self.always.lock().unwrap().contains(tool.name()) {
            return Decision::Allow;
        }
        self.ask(tool, input, None).await
    }

    /// Past the `always` list on purpose: an escalation is the interlock
    /// asking a person about *this* call, and a standing yes for the tool is
    /// not that.
    async fn escalate(&self, tool: &dyn Tool, input: &Value, why: &str) -> Decision {
        self.ask(tool, input, Some(why)).await
    }

    /// Past the `always` list for the same reason: a `prompt` rule is the
    /// operator asking that a person see *this* call, and one `[a]lways` to
    /// `shell: ls` covering a later `shell: cargo publish` is the
    /// tool-granularity problem the rules exist to end.
    async fn consult(&self, tool: &dyn Tool, input: &Value, why: &str) -> Decision {
        self.ask(tool, input, Some(why)).await
    }

    /// A rule's `allow` is a yes written down in advance; this approver has
    /// no mode of its own to consult.
    async fn permit(&self, _tool: &dyn Tool, _input: &Value) -> Decision {
        Decision::Allow
    }
}

impl TerminalApprover {
    /// `why` is `Some` for a forced prompt — an escalation, or a `prompt`
    /// rule — and two answers change meaning there. A bare Enter is consent
    /// for an ordinary approval and is *not* for the prompt whose whole
    /// purpose is that a person decides about this call — a reflexive Enter
    /// is exactly the input it must not read as yes. And `[a]lways` there
    /// would install a standing yes on the ordinary path that `escalate` and
    /// `consult` deliberately bypass, so it is not offered and, if typed,
    /// allows this call only.
    async fn ask(&self, tool: &dyn Tool, input: &Value, why: Option<&str>) -> Decision {
        let input = &tool.review_input(input);
        let name = tool.name().to_string();
        let forced = why.is_some();
        let summary = if forced {
            summarize_forced(&name, input)
        } else {
            summarize(&name, input)
        };
        let preface = why.map(|w| format!("  {w}\n")).unwrap_or_default();
        let choices = if forced {
            "[y]es / [n]o / [q]uit"
        } else {
            "[y]es / [a]lways / [n]o / [q]uit"
        };
        let prompt = format!("\n{preface}  {name}  {summary}\n  allow? {choices} > ");

        // Reading stdin blocks; keep it off the async runtime's worker threads.
        let answer = tokio::task::spawn_blocking(move || {
            print!("{prompt}");
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            match std::io::stdin().read_line(&mut line) {
                // EOF (piped stdin, closed terminal) is not consent.
                Ok(0) | Err(_) => "n".to_string(),
                Ok(_) => line.trim().to_lowercase(),
            }
        })
        .await
        .unwrap_or_else(|_| "n".to_string());

        match answer.chars().next() {
            Some('y') => Decision::Allow,
            None if forced => Decision::Blocked(
                "a call a person was asked to see needs an explicit yes, and an empty line is \
                 not one"
                    .into(),
            ),
            None => Decision::Allow,
            Some('a') if forced => Decision::Allow,
            Some('a') => {
                self.always.lock().unwrap().insert(tool.name().to_string());
                Decision::Allow
            }
            Some('q') => Decision::Deny("the user stopped the run".into()),
            _ => Decision::Deny("the user declined this call".into()),
        }
    }
}

/// A one-line gist of what the call will do. The full arguments are available
/// with `--verbose`; this is what someone reads before deciding.
pub fn summarize(tool: &str, input: &Value) -> String {
    summarize_to(tool, input, GIST)
}

/// The same summary, sized for a prompt a person is being asked to *inspect*.
///
/// An escalation or a `prompt` rule is not "do you recognise this call"; it is
/// the interlock or the operator asking someone to look at what would happen.
/// For a send, what they are looking for is a payload — and a payload is
/// exactly the thing that does not fit in a gist. `web_search`'s query had no
/// arm below at all until 2026-09-17, so an escalated search rendered as
/// compact JSON cut at 100 characters: everything an exfiltration attempt
/// would put past that was invisible to the only party who could have caught
/// it. A prompt that hides the evidence is a consent ritual, not a check.
pub fn summarize_forced(tool: &str, input: &Value) -> String {
    summarize_to(tool, input, INSPECT)
}

/// What fits on the line beside a tool name.
const GIST: usize = 100;
/// What a person needs to judge a payload. Long enough to read a query or a
/// command in full; still bounded, because an unbounded paste scrolls the
/// question itself off the screen.
const INSPECT: usize = 400;

fn summarize_to(tool: &str, input: &Value, max: usize) -> String {
    let field = |key: &str| input.get(key).and_then(Value::as_str);

    let text = match tool {
        "shell" => field("command").map(str::to_string),
        "fs_write" | "fs_edit" | "fs_read" | "fs_list" => field("path").map(str::to_string),
        "http_fetch" => field("url").map(str::to_string),
        // The payload is the query, and the query is the whole channel: see
        // `Egress::Blind`. Rendering it as `{"query":"…","limit":8}` buried
        // the one field that matters behind the two that do not.
        "web_search" => field("query").map(str::to_string),
        // The handle is the whole argument, and a handle is unreviewable, so
        // the card shows where it leads: `Tool::review_input` put the URL
        // beside it.
        "web_open" => field("url").map(|url| match field("result") {
            Some(h) => format!("{h} → {url}"),
            None => url.to_string(),
        }),
        _ => None,
    }
    .unwrap_or_else(|| {
        // Unknown tool (usually MCP): fall back to compact JSON.
        serde_json::to_string(input).unwrap_or_default()
    });

    let flat = mecha_core::session::redact_edit_keys(&text).replace('\n', " ");
    if flat.chars().count() > max {
        format!("{}…", flat.chars().take(max).collect::<String>())
    } else {
        flat
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The card for `web_open` names the page, not only the handle —
    /// `review_input` put the URL beside it before this ever ran.
    #[test]
    fn a_web_open_summary_shows_where_the_handle_leads() {
        let input = serde_json::json!({"result": "a3f-9c01de.2", "url": "https://example.org/x"});
        assert_eq!(
            summarize_forced("web_open", &input),
            "a3f-9c01de.2 → https://example.org/x"
        );
    }

    /// The hole this closes: `web_search` had no arm, so an escalated search
    /// rendered as `{"query":"…","limit":8}` and was then cut at 100
    /// characters. An escalation exists so a person can spot an exfiltration
    /// payload; everything past that cut was invisible to the only party who
    /// could have caught it. Fails on the old behaviour twice — on the field
    /// picked, and on the length.
    #[test]
    fn an_escalated_search_shows_the_whole_query() {
        let payload = "x".repeat(300);
        let input = json!({"query": payload, "limit": 8});

        let gist = summarize("web_search", &input);
        assert!(gist.starts_with("xxx"), "the query, not the JSON: {gist}");
        assert!(gist.chars().count() <= 101, "a gist stays a gist");

        let forced = summarize_forced("web_search", &input);
        assert!(
            forced.chars().filter(|c| *c == 'x').count() > 100,
            "a person asked to inspect a payload must be shown the payload"
        );
    }

    /// And the bound is still a bound: an unbounded paste scrolls the
    /// question itself off the screen.
    #[test]
    fn the_inspecting_summary_is_still_capped() {
        let input = json!({"command": "y".repeat(5_000)});
        assert!(summarize_forced("shell", &input).chars().count() <= INSPECT + 1);
    }
}
