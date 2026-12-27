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
    /// The sites `browse_site` knows, which a task may name instead of the
    /// open web.
    sites: Vec<String>,
    /// Whether the open web can be browsed here too, or only [`Self::sites`].
    web: bool,
}

impl ProposeBrowse {
    pub fn new(store: Arc<BrowseProposalStore>, clock: Arc<dyn Clock>, sites: Vec<String>) -> Self {
        ProposeBrowse {
            store,
            clock,
            sites,
            web: true,
        }
    }

    /// Where `browse` is not there to run a task that names no site.
    pub fn only_sites(self) -> Self {
        ProposeBrowse { web: false, ..self }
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
        let mut schema = json!({
            "type": "object",
            "properties": {
                "task": {
                    "type": "string",
                    "description": "The complete browsing task. The user reads exactly this, \
                                    and exactly this runs."
                }
            },
            "required": ["task"]
        });
        if !self.sites.is_empty() {
            schema["properties"]["site"] = json!({
                "type": "string",
                "enum": self.sites,
                "description": "To look something up in one of the user's own accounts: the site, \
                                opened signed in as them, for reading and not for changing anything. \
                                Leave it out for the open web.",
            });
        }
        if !self.web {
            schema["properties"]["site"]["description"] = json!(
                "The user's own account to look in, opened signed in as them, for reading and not for \
                 changing anything. The open web cannot be browsed here."
            );
            schema["required"] = json!(["task", "site"]);
        }
        schema
    }

    fn owner_released_route(&self) -> Option<&'static str> {
        if !self.web {
            return Some(
                "To look something up in one of the user's own accounts from here, call \
                 `propose_browse` with its `site`: the user reads the task and releases it, and \
                 the answer comes back to this conversation.",
            );
        }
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
        let site = input.get("site").and_then(Value::as_str);
        if let Some(site) = site.filter(|site| !self.sites.iter().any(|s| s == site)) {
            return Ok(ToolOutput::err(match self.sites.is_empty() {
                true => "no site is set up to be read; leave out `site` for the open web".into(),
                false => format!(
                    "no site is called {site:?}. There is: {}",
                    self.sites.join(", ")
                ),
            }));
        }
        if site.is_none() && !self.web {
            return Ok(ToolOutput::err(format!(
                "The open web cannot be browsed here. Name a `site`: {}",
                self.sites.join(", ")
            )));
        }
        if !taint.private {
            let tool = site.map_or("browse", |_| "browse_site");
            return Ok(ToolOutput::err(format!(
                "Nothing private has been read in this conversation, so no release is needed: \
                 call `{tool}` with this task."
            )));
        }
        let task =
            match browse_proposal::admit(input.get("task").and_then(Value::as_str).unwrap_or("")) {
                Ok(task) => task,
                Err(e) => return Ok(ToolOutput::err(e)),
            };
        match self.store.propose(
            task,
            site.map(String::from),
            session,
            call,
            taint,
            self.clock.now(),
        ) {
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
        let t = ProposeBrowse::new(
            Arc::clone(&store),
            Arc::new(crate::clock::SystemClock),
            vec!["acme".into()],
        );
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

    /// With no `browse` to run it, a task for the open web is not offered to
    /// the owner to release.
    #[tokio::test]
    async fn only_a_site_is_proposed_where_the_web_cannot_be_browsed() {
        let (_d, store, t) = tool();
        let t = t.only_sites();
        assert_eq!(t.input_schema()["required"], json!(["task", "site"]));
        assert!(t.owner_released_route().unwrap().contains("own accounts"));
        let ctx = ctx(Some("chat-1"), PRIVATE);
        let web = t.call(json!({ "task": "x" }), &ctx).await.unwrap();
        assert!(web.is_error && web.content.contains("acme"));
        assert!(store.items_counting().unwrap().0.is_empty());
        let site = json!({ "task": "x", "site": "acme" });
        assert!(!t.call(site, &ctx).await.unwrap().is_error);
    }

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

    /// A site is proposed by the name it has, or not at all: one that is not
    /// there never becomes a task for the open web.
    #[tokio::test]
    async fn a_site_is_kept_with_the_task_and_an_unknown_one_is_refused() {
        let (_d, store, t) = tool();
        assert_eq!(
            t.input_schema()["properties"]["site"]["enum"],
            json!(["acme"])
        );
        let call = |site: &str| json!({ "task": "read the orders", "site": site });
        let private = ctx(Some("chat"), PRIVATE);
        let out = t.call(call("nowhere"), &private).await.unwrap();
        assert!(out.is_error && out.content.contains("acme"));
        assert!(store.items_counting().unwrap().0.is_empty());
        let clean = ctx(Some("chat"), Some(Taint::default()));
        let out = t.call(call("acme"), &clean).await.unwrap();
        assert!(out.is_error && out.content.contains("`browse_site`"));
        assert!(!t.call(call("acme"), &private).await.unwrap().is_error);
        let kept = store.items_counting().unwrap().0.remove(0);
        assert_eq!(kept.site.as_deref(), Some("acme"));
        // The same words for the open web are another browse; for the same
        // site they are the one already waiting.
        assert!(t.call(call("acme"), &private).await.unwrap().is_error);
        let open = json!({ "task": "read the orders" });
        assert!(!t.call(open, &private).await.unwrap().is_error);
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
