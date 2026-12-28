//! Shared setup for automatic recall in web chats and board runs.
use mecha_core::tool::spans;
#[cfg(feature = "memory-prototype")]
use std::sync::Arc;

#[cfg(feature = "memory-prototype")]
pub(crate) fn configure_notes(
    index: &mecha_core::tool::spans::Spans,
    config: &mecha_core::config::Config,
) -> bool {
    use mecha_core::{
        feature::{switched_on, Feature},
        memory_home,
        tool::spans::NoteSource,
    };
    let source = || -> Option<NoteSource> {
        if !switched_on(config, Feature::Recall) || !switched_on(config, Feature::WorkNotes) {
            return None;
        }
        let home = mecha_core::work::mecha_home().ok()?;
        if !memory_home::initialized(&home) {
            return None;
        }
        Some(Arc::new(mecha_core::memory_session::current_notes(home)))
    };
    index.set_zone(config.agent.timezone());
    let notes = source();
    let enabled = notes.is_some();
    index.set_notes(notes);
    enabled
}

pub(super) fn open(sessions: &std::path::Path) -> Option<spans::Spans> {
    let home = mecha_core::work::mecha_home().ok()?;
    // The one embeddings server, at the address the owner's config gives
    // every client in this process (`[documents] embed_url`, as
    // `setup::file_embedder` reads it), and its default where there is
    // no such table. Not the graph server's environment variable, which
    // mecha writes for that server and never has itself (review of
    // #890).
    let url = mecha_core::config::Config::load_global()
        .ok()
        .and_then(|cfg| cfg.documents.map(|d| d.embed_url))
        .unwrap_or_else(|| "http://127.0.0.1:8081".to_string());
    let embedder = match mecha_core::embed::Embedder::new(&url) {
        Ok(embedder) => embedder,
        Err(e) => {
            tracing::warn!("recall has no embeddings server to ask ({url}): {e:#}");
            return None;
        }
    };

    Some(spans::Spans::shared(
        spans::dir_in(&home),
        sessions.to_path_buf(),
        embedder,
    ))
}

#[cfg(feature = "memory-prototype")]
use mecha_core::{
    agent::{Conversation, RunContext},
    session::{Session, SessionKind},
    tool::spans::task::TaskRecall,
};

/// What a run is told when it starts with notes: they make it private, and a
/// page fetch both reads outside content and sends an address the model
/// chose, so the interlock refuses it. `block_sends_after_private` refuses
/// every send, web search included, and does so under any policy. Said only
/// when a block was handed over and something is refused or asked about. An
/// unattended run otherwise plans around a tool it finds refused half way.
#[cfg(feature = "memory-prototype")]
fn fetch_notice(handed: bool, security: &mecha_core::config::SecurityConfig) -> &'static str {
    use mecha_core::config::TrifectaPolicy;
    if !handed {
        ""
    } else if security.block_sends_after_private {
        "\nNotes from earlier sessions come with this task, so this run cannot fetch a web page, search the web or send anything itself. Plan around that.\n"
    } else if security.trifecta != TrifectaPolicy::Allow {
        "\nNotes from earlier sessions come with this task, so this run cannot fetch a web page by its address. Web search still works. Plan around that.\n"
    } else {
        ""
    }
}

#[cfg(feature = "memory-prototype")]
#[derive(Default)]
pub(super) struct BoardRecall {
    host: Option<Arc<TaskRecall>>,
    pub blocks: Vec<String>,
}

#[cfg(feature = "memory-prototype")]
impl BoardRecall {
    pub async fn prepare(
        prepared: &crate::setup::Prepared,
        session: &Session,
        convo: &mut Conversation,
        board: &str,
        name: Option<&str>,
    ) -> Self {
        if session.meta.kind != Some(SessionKind::Task) || SessionKind::test_override().is_some() {
            return Self::default();
        }
        let cx = prepared.agent.context();
        if cx.outbox.as_ref().is_some_and(|r| r.routes(spans::NAME)) {
            return Self::default();
        }
        let Some(index) = session.path.parent().and_then(open) else {
            return Self::default();
        };
        if !configure_notes(&index, &prepared.config) {
            return Self::default();
        }
        // History, own notes and the name search share one deadline.
        let until = tokio::time::Instant::now() + spans::RECALL_DEADLINE;
        let host = match tokio::time::timeout_at(until, TaskRecall::new(index, session, board, cx))
            .await
        {
            Ok(Ok(host)) => Arc::new(host),
            Ok(Err(e)) => {
                tracing::warn!("could not start task recall: {e:#}");
                return Self::default();
            }
            Err(_) => {
                tracing::warn!("task recall history was not read in time");
                return Self::default();
            }
        };
        host.refresh();
        let blocks = host.opening(cx, convo, name, until).await;
        Self {
            host: Some(host),
            blocks,
        }
    }

    /// For the message the blocks ride with, whichever door it comes through.
    pub fn notice(&self, prepared: &crate::setup::Prepared) -> &'static str {
        fetch_notice(
            !self.blocks.is_empty(),
            &prepared.agent.context().tools.security,
        )
    }

    pub fn attach(&self, cx: &mut RunContext, session: &Session) {
        if let Some(host) = &self.host {
            cx.recall_on_result = Some(spans::after_calls(session.meta.id.clone()));
            cx.recall_host = Some(host.clone());
        }
    }

    pub fn record(&self, convo: &Conversation) -> anyhow::Result<()> {
        if let Some(host) = &self.host {
            host.record(convo.taint, &self.blocks)?;
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "memory-prototype"))]
mod tests {
    use super::fetch_notice;
    use mecha_core::config::{SecurityConfig, TrifectaPolicy};

    #[test]
    fn a_run_is_told_what_its_notes_cost_it_and_nothing_more() {
        let every = [
            TrifectaPolicy::Block,
            TrifectaPolicy::Ask,
            TrifectaPolicy::Allow,
        ];
        for (trifecta, block_sends_after_private) in
            every.into_iter().flat_map(|p| [(p, false), (p, true)])
        {
            let security = SecurityConfig {
                trifecta,
                block_sends_after_private,
                ..Default::default()
            };
            assert_eq!(fetch_notice(false, &security), "");
            let said = fetch_notice(true, &security);
            // The leak guard is its own opt-in: `allow` does not lift it.
            let refused = block_sends_after_private || trifecta != TrifectaPolicy::Allow;
            assert_eq!(said.contains("cannot fetch a web page"), refused);
            assert_eq!(
                said.contains("Web search still works"),
                refused && !block_sends_after_private
            );
            assert_eq!(
                said.contains("search the web or send"),
                block_sends_after_private
            );
        }
    }
}
