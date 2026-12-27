//! `propose_browse`: the way to the web from a conversation that holds
//! private data (`docs/BROWSER-DESIGN.md` §8 item 3, BR4).
//!
//! The interlock refuses `browse` there, and goes on refusing it. This tool
//! sends nothing: it writes the task to the owner's store
//! (`crate::browse_proposal`) and returns. The owner reads the whole task and
//! releases it or not, and the answer comes back to this call's own result.

use super::{Capabilities, Tool, ToolCtx, ToolOutput};
use crate::agent::Taint;
use crate::browse_proposal::{self, BrowseProposalStore};
use crate::clock::Clock;
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;

pub const NAME: &str = "propose_browse";

pub struct ProposeBrowse {
    store: Arc<BrowseProposalStore>,
    clock: Arc<dyn Clock>,
}

impl ProposeBrowse {
    pub fn new(store: Arc<BrowseProposalStore>, clock: Arc<dyn Clock>) -> Self {
        ProposeBrowse { store, clock }
    }
}

#[async_trait]
impl Tool for ProposeBrowse {
    fn name(&self) -> &str {
        "propose_browse"
    }

    fn description(&self) -> &str {
        "Ask the user to release a web browsing task, when this conversation has read their \
         private data (mail, calendar, files, notes) and `browse` is therefore refused. The \
         user reads the whole task and releases or declines it; nothing is browsed until they \
         release it. The answer then arrives in this call's result, later, so say what you \
         proposed and end your turn instead of waiting.\n\
         \n\
         The browser has read none of this conversation, so `task` must stand alone: the goal, \
         any address to start from, and what to report. Everything in `task` leaves this \
         machine. Put in only what the browsing needs, and leave out names, addresses, message \
         text and other personal details unless the task cannot be done without them. Where \
         nothing private has been read, use `browse` instead."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "task": {
                    "type": "string",
                    "description": "The complete browsing task. The user reads exactly this, \
                                    and exactly this runs."
                }
            },
            "required": ["task"]
        })
    }

    fn owner_released_route(&self) -> Option<&'static str> {
        Some(
            "To look something up on the web from here, call `propose_browse` now: the user \
             reads the task and releases it, and the answer comes back to this conversation.",
        )
    }

    /// A proposal reaches nobody and changes nothing the owner has not
    /// decided (`propose_job`).
    fn read_only(&self) -> bool {
        true
    }

    /// Nothing: it returns only its own confirmation. What a released browse
    /// brings back is armed where it lands (`serve::late::land_browse`).
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn effect(&self) -> Option<crate::tool::effect::Effect> {
        Some(crate::tool::effect::Effect::StoreWrite)
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> Result<ToolOutput> {
        let (Some(session), Some(call)) = (
            ctx.recorded_session.as_deref().filter(|s| !s.is_empty()),
            ctx.call_id.as_deref().filter(|s| !s.is_empty()),
        ) else {
            return Ok(ToolOutput::err(
                "This conversation is not recorded, so a browse cannot be proposed from it: its \
                 answer would have nowhere to return to. Tell the user what you would have \
                 looked up.",
            ));
        };
        // Unknown is fully tainted, as every proposing tool reads it.
        let taint = ctx.recorded_taint.unwrap_or(Taint {
            private: true,
            untrusted: true,
        });
        if !taint.private {
            return Ok(ToolOutput::err(
                "Nothing private has been read in this conversation, so no release is needed: \
                 call `browse` with this task.",
            ));
        }
        let task =
            match browse_proposal::admit(input.get("task").and_then(Value::as_str).unwrap_or("")) {
                Ok(task) => task,
                Err(e) => return Ok(ToolOutput::err(e)),
            };
        match self
            .store
            .propose(task, session, call, taint, self.clock.now())
        {
            Ok(p) => Ok(ToolOutput::ok(format!(
                "Proposed browse {}. Nothing has been browsed yet: the user reads the task on \
                 the card under this call and releases or declines it there. The answer will \
                 replace this text.",
                browse_proposal::short(&p.id)
            ))),
            Err(e) => Ok(ToolOutput::err(format!(
                "The browse could not be proposed ({e:#})."
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use crate::tool::Egress;

    fn tool() -> (TestDir, Arc<BrowseProposalStore>, ProposeBrowse) {
        let dir = TestDir::new("propose-browse");
        let store = Arc::new(BrowseProposalStore::open(dir.join("store")).unwrap());
        let t = ProposeBrowse::new(Arc::clone(&store), Arc::new(crate::clock::SystemClock));
        (dir, store, t)
    }

    fn ctx(session: Option<&str>, taint: Option<Taint>) -> ToolCtx {
        ToolCtx {
            recorded_session: session.map(String::from),
            recorded_taint: taint,
            call_id: Some("call-7".into()),
            ..ToolCtx::default()
        }
    }

    const PRIVATE: Option<Taint> = Some(Taint {
        private: true,
        untrusted: false,
    });

    #[tokio::test]
    async fn the_whole_task_waits_with_the_call_it_answers() {
        let (_d, store, t) = tool();
        assert_eq!(t.name(), NAME);
        assert_eq!(t.capabilities().egress, Egress::None);
        let task = "Open example.com.\nReport the title.";
        let out = t
            .call(json!({ "task": task }), &ctx(Some("chat"), PRIVATE))
            .await
            .unwrap();
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("Nothing has been browsed yet"));
        let p = store.items_counting().unwrap().0.remove(0);
        assert!(p.is_proposed());
        assert_eq!(
            (p.task.as_str(), p.session_id.as_str(), p.call_id.as_str()),
            (task, "chat", "call-7")
        );
    }

    #[tokio::test]
    async fn it_is_refused_unrecorded_or_where_browse_would_do() {
        let (_d, store, t) = tool();
        let input = json!({"task": "read a page"});
        for session in [None, Some("")] {
            let out = t.call(input.clone(), &ctx(session, PRIVATE)).await.unwrap();
            assert!(out.is_error && out.content.contains("not recorded"));
        }
        let clean = ctx(Some("chat"), Some(Taint::default()));
        let out = t.call(input.clone(), &clean).await.unwrap();
        assert!(out.is_error && out.content.contains("call `browse`"));
        assert!(store.items_counting().unwrap().0.is_empty());
        // Nobody stamped it: unknown is private and from outside.
        t.call(input, &ctx(Some("chat"), None)).await.unwrap();
        assert!(store.items_counting().unwrap().0[0].read_outside());
    }
}
