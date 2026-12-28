//! Shared setup for automatic recall in web chats and board runs.
use mecha_core::tool::spans;
#[cfg(feature = "memory-prototype")]
use std::sync::Arc;

/// The owner message is already on disk. Record any extension before
/// the run, and keep the same search policy for subsequent calls. `within`
/// bounds each search.
pub(super) async fn at_door(
    agent: &mecha_core::agent::Agent,
    cx: &mut mecha_core::agent::RunContext,
    conversation: &mut mecha_core::agent::Conversation,
    kept: &mecha_core::session::Session,
    asked: &str,
    within: std::time::Duration,
) -> bool {
    use mecha_core::{message::Block, session::Record};
    let chat = &kept.meta.id;
    let found = spans::opening_search(
        agent,
        cx,
        conversation,
        chat,
        asked,
        tokio::time::Instant::now() + within,
    )
    .await;
    cx.recall_on_result = Some(mecha_core::agent::ResultRecall {
        deadline: Some(within),
        ..spans::after_calls(chat.clone())
    });
    let Some(text) = found else { return false };
    let index = conversation.messages.len() - 1;
    if let Err(e) = kept.append(&Record::Extend {
        index,
        blocks: vec![Block::text(text.clone())],
    }) {
        tracing::warn!("a recall hand-over was not recorded: {e:#}");
    }
    if let Err(e) = kept.append(&Record::Taint(conversation.taint)) {
        tracing::warn!("a recall hand-over's taint was not recorded: {e:#}");
    }
    mecha_core::agent::append_user_text(&mut conversation.messages, text);
    true
}

/// Board runs need at least one enabled source beside passages. Only work
/// notes need the encrypted store. A web chat can search passages alone.
pub(crate) fn configure_sources(index: &spans::Spans, config: &mecha_core::config::Config) -> bool {
    configure_sources_in(index, config, mecha_core::work::mecha_home().ok())
}

pub(super) fn configure_sources_in(
    index: &spans::Spans,
    config: &mecha_core::config::Config,
    home: Option<std::path::PathBuf>,
) -> bool {
    use mecha_core::feature::{switched_on, Feature};
    let recall = switched_on(config, Feature::Recall);
    let attempts = home
        .as_deref()
        .filter(|home| {
            recall
                && switched_on(config, Feature::Corrections)
                && mecha_core::session::SessionKind::test_override().is_none()
                && !mecha_core::experiment::is_experiment_home(home)
        })
        .map(|home| spans::AttemptSource {
            store: mecha_core::attempts::Store::in_home(home),
            outbox: config
                .outbox
                .dir
                .clone()
                .or_else(|| mecha_core::outbox::OutboxStore::default_root().ok())
                .unwrap_or_else(|| home.join("outbox")),
        });
    #[cfg(feature = "memory-prototype")]
    let notes: Option<spans::NoteSource> = home
        .filter(|home| {
            recall
                && switched_on(config, Feature::WorkNotes)
                && mecha_core::memory_home::initialized(home)
        })
        .map(|home| Arc::new(mecha_core::memory_session::current_notes(home)) as spans::NoteSource);
    #[cfg(not(feature = "memory-prototype"))]
    let notes: Option<spans::NoteSource> = None;
    let enabled = notes.is_some() || attempts.is_some();
    index.set_zone(config.agent.timezone());
    index.set_notes(notes);
    index.set_attempts(attempts);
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

/// A run that receives earlier records starts private. A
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
        "\nRecords from earlier sessions come with this task, so this run cannot fetch a web page, search the web or send anything itself. Plan around that.\n"
    } else if security.trifecta != TrifectaPolicy::Allow {
        "\nRecords from earlier sessions come with this task, so this run cannot fetch a web page by its address. Web search still works. Plan around that.\n"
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
        if !configure_sources(&index, &prepared.config) {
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
            cx.cue_on_success.push(host.retraced());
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
    fn board_recall_accepts_corrections_without_an_encrypted_store() {
        use mecha_core::{
            config::Config,
            feature::{set_switch, Feature},
            tool::spans,
        };
        mecha_core::session::ignore_kind_env_for_tests();
        let home = crate::testenv::HomeGuard::new("board-recall-switches");
        let index = spans::Spans::shared(
            spans::dir_in(&home.dir),
            home.dir.join("sessions"),
            mecha_core::embed::Embedder::new("http://127.0.0.1:1").unwrap(),
        );
        let mut cfg = Config::default();
        set_switch(&mut cfg, Feature::WorkNotes, false);
        for (corrections, recall) in [(false, true), (true, false), (true, true)] {
            set_switch(&mut cfg, Feature::Corrections, corrections);
            set_switch(&mut cfg, Feature::Recall, recall);
            assert_eq!(
                super::configure_sources(&index, &cfg),
                corrections && recall
            );
        }
        std::fs::write(home.dir.join(mecha_core::experiment::HOME_MARKER), "").unwrap();
        assert!(!super::configure_sources(&index, &cfg));
    }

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
