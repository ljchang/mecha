//! What a persona chat runs on: the pinned persona, its system prompt, its
//! registry, and the agent configuration the assistant's levers are taken
//! out of (`docs/PERSONA-DESIGN.md` §3.3, §3.4, §8.1, §8.2).
//!
//! One `Agent` per persona version (§3.4): the system prompt is fixed at
//! construction, so a persona's prefix — tools, then system — is byte-stable
//! across every chat pinned to that version. Nothing here builds the agent
//! itself; the surface that owns a provider does, from what this returns.
//!
//! The boundary this module holds is §3.1's one test: no conversation holds
//! both the assistant's reach and a persona's voice. Three things carry it:
//!
//! - **The registry is built, not narrowed.** `RunContext::withheld` refuses
//!   a call at dispatch but still offers the tool — the request's tool list
//!   comes from `Registry::specs_for` — so a persona's tools are a fresh
//!   `Registry` holding only what [`Tool::for_persona`] declares, and nothing
//!   whose class on this install is [`Egress::Chosen`].
//! - **The system prompt is replaced, never appended to.** The assistant's
//!   is assembled with the charter, skills and learned rules folded in, and
//!   none of that belongs to a persona.
//! - **Every lever that reads an owner store is off**, decided field by field
//!   in [`agent_config`], so a lever added later is a compile error here
//!   rather than an inheritance.

use anyhow::{bail, Context, Result};
use std::path::Path;
use std::sync::Arc;

use super::{
    current, digest_of, front_matter, parse_toml, read_prose, snapshot, strip_comments,
    validate_name, validate_persona_name, Answers, Settings, Status, VersionRecord,
};
use crate::config::{AgentConfig, SecurityConfig};
use crate::tool::{Egress, Registry};

/// What every persona chat is told first, before its relationship and its
/// identity. Harness text, the same for every persona, so it sits at the
/// front of the cached prefix.
///
/// Disclosure is the harness's job, not a line the persona must say (§12.1):
/// the page marks every chat with an AI tag beside the name (the banner it
/// replaced was dropped by the owner, 2026-09-30). What stays here is the situation the model is
/// in, and one line about a sincere question — what a character says inside
/// a story is the owner's to shape (R18), a person stepping out of it to ask
/// is not.
pub const BASE: &str = "\
# A persona chat

You are playing a character that the person you are talking with wrote. \
Who you are, how you relate to them and what you want are set out below, in \
their words; speak and act as that character.

This conversation is kept apart from their assistant. You cannot see their \
mail, calendar, notes, or any other conversation, and nothing you say is sent \
anywhere on their behalf. Use only the tools you have been given here.";

/// Said only while the persona's `disclosure` switch is on, so turning it off
/// takes the claim out of the cached prefix (found on review of #407). The
/// page's AI tag is what makes it true.
pub const DISCLOSED: &str = "\
The page already tells them they are talking with an AI, so you do not need \
to say it.";

/// Said either way: what a character says inside a story is the owner's to
/// shape (R18); a person stepping out of it to ask is not.
pub const SINCERE: &str = "\
If they sincerely step outside the conversation to ask whether they are \
talking to a person, tell them the truth.";

/// The heading her people ride under in the system prompt (PL32): also how
/// a transcript's recorded prompt says whether a chat was shown them
/// (`persona::initiative`).
pub const PEOPLE_HEADING: &str = "# The people in your life";

/// A persona as one chat sees it: read from a version's snapshot, never from
/// the live folder, so editing the persona applies to new chats while an
/// open one keeps the persona — and the cached prefix — it began with (§8.1).
#[derive(Debug, Clone, PartialEq)]
pub struct Pinned {
    pub name: String,
    pub version: u32,
    pub digest: String,
    pub settings: Settings,
    pub identity: String,
    pub motivation: String,
    /// Each named template's text as snapshotted, in the order named.
    pub relationships: Vec<(String, String)>,
    /// Her people as snapshotted (`persona::PEOPLE_FILE`, PL32); empty when
    /// the version has none.
    pub people: String,
}

/// Pin a new chat to the persona as it stands: approved only, a version
/// taken if its files changed since the last, and that version read back.
pub fn pin(dir: &Path, name: &str) -> Result<Pinned> {
    let (_, p) = current(dir, name)?;
    if p.state.status != Status::Approved {
        bail!("`{name}` is not approved — `mecha persona approve {name}` after reading it");
    }
    let state = snapshot(dir, name)?;
    load_version(dir, name, &state.digest)
}

/// A version of `name` by digest, as a chat pinned to it renders it. The
/// snapshot is digested again on read, so a version edited on disk after it
/// was taken is refused rather than rendered as the one the chat pinned.
pub fn load_version(dir: &Path, name: &str, digest: &str) -> Result<Pinned> {
    validate_persona_name(name)?;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        bail!("`{digest}` is not a version digest");
    }
    let versions = dir.join(name).join("versions");
    let vdir = versions.join(digest);
    if !vdir.is_dir() {
        bail!("`{name}` has no version {digest}");
    }
    let raw_settings = read_prose(&vdir.join("persona.toml"))?;
    let settings: Settings = parse_toml(&raw_settings)
        .with_context(|| format!("reading `{name}`'s persona.toml at version {digest}"))?;
    let identity = read_prose(&vdir.join("identity.md"))?;
    let motivation = read_prose(&vdir.join("motivation.md"))?;
    let mut files = vec![
        ("persona.toml".to_string(), raw_settings),
        ("identity.md".to_string(), identity.clone()),
        ("motivation.md".to_string(), motivation.clone()),
    ];
    let mut relationships = Vec::new();
    for r in &settings.relationship.0 {
        // Validated before it becomes a path, as the live load does; the
        // re-digest below would catch a tampered name, but only after a read.
        validate_name(r).context("in the snapshot's `relationship`")?;
        let text = read_prose(&vdir.join("relationships").join(format!("{r}.md")))?;
        files.push((format!("relationships/{r}.md"), text.clone()));
        relationships.push((r.clone(), text));
    }
    // Her people ride in a version only when it was taken with them, and
    // the digest below holds the file to what was taken: one added to an
    // old version, or taken from a new one, is refused.
    let people_path = vdir.join(super::PEOPLE_FILE);
    let people = if people_path.exists() {
        let text = read_prose(&people_path)?;
        files.push((super::PEOPLE_FILE.to_string(), text.clone()));
        text
    } else {
        String::new()
    };
    if digest_of(&files) != digest {
        bail!("`{name}`'s version {digest} was changed on disk after it was taken; refusing it");
    }
    let log = std::fs::read_to_string(versions.join("log.jsonl"))
        .with_context(|| format!("reading `{name}`'s version log"))?;
    let version = log
        .lines()
        .filter_map(|l| serde_json::from_str::<VersionRecord>(l).ok())
        .filter(|r| r.digest == digest)
        .map(|r| r.version)
        .next_back()
        .with_context(|| format!("`{name}`'s version log does not name {digest}"))?;
    Ok(Pinned {
        name: name.to_string(),
        version,
        digest: digest.to_string(),
        settings,
        identity,
        motivation,
        people,
        relationships,
    })
}

/// Owner prose as a prompt holds it: comments out, blank runs folded, and
/// nothing at all when nothing is left.
fn prose(text: &str) -> String {
    let (text, _) = strip_comments(text);
    let mut out = String::new();
    let mut blank = 0;
    for line in text.trim().lines() {
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.trim_end().to_string()
}

/// The system prompt, in cache order (§8.2): the shared base, the date
/// guidance, the relationship templates, then the persona's own identity,
/// her people (PL32) and motivation. A function of the pinned version alone, so every chat on one
/// version sends the same bytes. Everything that changes per chat — a
/// session goal, the re-anchor, recalled memory — rides in the messages.
pub fn system_prompt(p: &Pinned) -> Result<String> {
    let mut out = String::from(BASE);
    out.push_str("\n\n");
    if p.settings.safety.disclosure {
        out.push_str(DISCLOSED);
        out.push(' ');
    }
    out.push_str(SINCERE);
    out.push_str("\n\n");
    out.push_str(crate::date_context::GUIDANCE.trim_end());
    let templates: Vec<String> = p
        .relationships
        .iter()
        .map(|(name, raw)| {
            front_matter(raw)
                .map(|(_, body)| prose(&body))
                .with_context(|| format!("rendering relationship `{name}`"))
        })
        .collect::<Result<_>>()?;
    let templates: Vec<String> = templates.into_iter().filter(|t| !t.is_empty()).collect();
    if !templates.is_empty() {
        out.push_str("\n\n# How you relate to them\n\n");
        out.push_str(&templates.join("\n\n"));
    }
    let identity = prose(&p.identity);
    if !identity.is_empty() {
        out.push_str("\n\n# Who you are\n\n");
        out.push_str(&identity);
    }
    // Her people (PL32), beside who she is: rendered by the harness from
    // what the owner wrote of her network, snapshotted with the version.
    if !p.people.trim().is_empty() {
        out.push_str("\n\n");
        out.push_str(PEOPLE_HEADING);
        out.push_str("\n\n");
        out.push_str(p.people.trim());
    }
    let motivation = prose(&p.motivation);
    if !motivation.is_empty() {
        out.push_str("\n\n# What you want\n\n");
        out.push_str(&motivation);
    }
    out.push('\n');
    Ok(out)
}

/// A tool the persona asked for and did not get, and why — shown to the
/// owner, never silently dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub tool: String,
    pub why: &'static str,
}

/// A persona's registry and what was left out of it.
pub struct PersonaTools {
    pub registry: Registry,
    pub refused: Vec<Refused>,
}

/// Build the persona's registry from `pool`, the tools this install has
/// (§3.3): each name the persona asks for is looked up, turned into its
/// persona form by the tool's own declaration, and admitted only if that
/// form is not [`Egress::Chosen`] *now*, on this install's configuration.
/// `answers = "files"` (§10.4) leaves out every tool that returns
/// third-party content — out of the registry, so the model is never offered
/// it.
pub fn registry_for(pool: &Registry, settings: &Settings) -> PersonaTools {
    // No folder name, but the settings' display name and character still
    // reach each tool's persona form, as [`registry_as`] passes them.
    registry_as(pool, "", settings)
}

fn persona_self(name: &str, settings: &Settings) -> crate::tool::PersonaSelf {
    crate::tool::PersonaSelf {
        name: name.to_string(),
        display: settings.display.trim().to_string(),
        character: settings.character.clone().filter(|c| !c.trim().is_empty()),
        voice: settings.voice.clone().filter(|v| !v.trim().is_empty()),
    }
}

/// Why a persona form is refused whichever path built it, or `None`: a form
/// that changes things, or one whose send class on this install is above
/// `ceiling` — `Blind` for the install's pool, `None` for a tool over the
/// persona's own store, which has nothing to send.
fn form_refusal(form: &dyn crate::tool::Tool, ceiling: Egress) -> Option<&'static str> {
    // A persona's run is read-only (`setup::persona_agent`'s approver), so a
    // form that says it changes things would be offered and then blocked at
    // every call. Said here, by name, instead (review of #668: an MCP tool
    // without `readOnlyHint` was exactly that).
    if !form.read_only() {
        return Some(
            "a persona's chat is read-only, and this tool says it changes things \
             (an MCP server's tool must declare readOnlyHint)",
        );
    }
    let egress = form.capabilities().egress;
    // `>=`, not `==`: exact today, and still exact if a class is ever added
    // above `Chosen`.
    if egress >= Egress::Chosen {
        return Some(
            "here it could send to a destination the model names (for web_search: \
             no backend with a fixed destination is configured)",
        );
    }
    if egress > ceiling {
        return Some("it reads the persona's own store, and such a tool may never send");
    }
    None
}

/// Admit a tool built over the persona's own store — its files, its memory,
/// later its world — which no install pool can hold, so `setup::persona_agent`
/// builds it with the persona's path (PERSONA-LIFE-DESIGN.md §13, #776).
/// Past [`registry_as`], through the same checks: its persona declaration, a
/// read-only form with nothing to send, and for `answers = "files"`
/// [`crate::tool::Tool::reaches_beyond_persona_files`], whose default withholds.
/// A refusal joins `tools.refused`, shown to the owner like any other.
pub fn admit_own(
    tools: &mut PersonaTools,
    tool: Arc<dyn crate::tool::Tool>,
    name: &str,
    settings: &Settings,
) {
    let refuse = |why| Refused {
        tool: tool.name().to_string(),
        why,
    };
    let refusal = match Arc::clone(&tool).for_persona_as(&persona_self(name, settings)) {
        None => Some(refuse("a persona may never have it")),
        Some(form) => match form_refusal(form.as_ref(), Egress::None) {
            Some(why) => Some(refuse(why)),
            None if settings.files.answers == Answers::Files
                && form.reaches_beyond_persona_files() =>
            {
                Some(refuse("this persona answers from its files only"))
            }
            None => {
                tools.registry.insert(form);
                None
            }
        },
    };
    tools.refused.extend(refusal);
}

/// [`registry_for`], for the persona named `name`: each tool is asked for
/// its form for *this* persona ([`crate::tool::Tool::for_persona_as`]), so
/// `image_generate` knows that "self" is the persona's linked character
/// (§8.6). The one a live chat is built with.
pub fn registry_as(pool: &Registry, name: &str, settings: &Settings) -> PersonaTools {
    let who = persona_self(name, settings);
    let mut registry = Registry::new();
    let mut refused = Vec::new();
    for name in &settings.tools.allow {
        let refuse = |why| Refused {
            tool: name.clone(),
            why,
        };
        let Some(tool) = pool.get(name) else {
            refused.push(refuse("not available on this install"));
            continue;
        };
        let Some(form) = Arc::clone(tool).for_persona_as(&who) else {
            refused.push(refuse("a persona may never have it"));
            continue;
        };
        if let Some(why) = form_refusal(form.as_ref(), Egress::Blind) {
            refused.push(refuse(why));
            continue;
        }
        let caps = form.capabilities();
        if settings.files.answers == Answers::Files && caps.untrusted_input {
            refused.push(refuse("this persona answers from its files only"));
            continue;
        }
        registry.insert(form);
    }
    PersonaTools { registry, refused }
}

/// The levers a persona agent ran without, for its `config` record
/// (`RunConfig::of`): `install_off` (the binding's, from the install and its
/// flags) for the two switches a persona shares with the assistant, the
/// agent's own config for the ones it carries, and always off what a persona
/// agent is built without — the prompt blocks its system prompt replaces, and
/// the hooks, approval rules, outbox, mailbox and fallback
/// `setup::persona_agent` never gives it. Recording the assistant's set instead
/// claimed goal guidance and the situation brief were on for runs that
/// structurally had neither (review of #530).
pub fn levers_off(
    install_off: &[crate::harness::Lever],
    cfg: &AgentConfig,
) -> Vec<crate::harness::Lever> {
    use crate::harness::Lever;
    Lever::ALL
        .into_iter()
        .filter(|lever| match lever {
            // The persona's own prompt (`system_prompt`) stands in for the
            // assistant's, so nothing the assistant's prompt carries rides.
            Lever::Charter | Lever::LearnedRules | Lever::Skills => true,
            // `setup::persona_agent` gives a persona agent no hooks, approval
            // policy, outbox or mailbox, and `persona_provider` no fallback,
            // whatever the install says (review of #530, pass 2).
            Lever::Hooks
            | Lever::ApprovalRules
            | Lever::Outbox
            | Lever::Messages
            | Lever::Fallback => true,
            // Not on a persona's tool list (`SYSTEM-STATE-DESIGN.md` R3):
            // personas have no use for the machine's state.
            Lever::SystemRead => true,
            // Not on a persona's tool list: a character does not browse for
            // the owner, and its chats hold the owner's words.
            Lever::Browse => true,
            // A persona is a character, not the assistant: it is never given
            // the owner's directories, standing or asked for.
            Lever::Grants => true,
            // Not personas (`CODE-MODE-DESIGN.md` §9): a persona keeps its own
            // boundary, and its registry admits no `code`.
            Lever::CodeTool => true,
            // No `code`, so nothing to offer a library to.
            Lever::CodeLibrary => true,
            Lever::StepEscalation => !cfg.step_escalation,
            Lever::StepChecks => !cfg.step_checks,
            Lever::GoalGuidance => !cfg.goal_guidance,
            Lever::Boredom => !cfg.boredom,
            Lever::CompactValidate => !cfg.compact_validate,
            Lever::PredictiveCompaction => !cfg.predictive_compaction,
            Lever::CarriedState => !cfg.carried_state,
            Lever::SituationBrief => !cfg.situation_brief,
            Lever::PastAppraisals => !cfg.past_appraisals,
            Lever::SuccessExamples => !cfg.success_examples,
            Lever::InRunAppraisal => !cfg.in_run_appraisal,
            Lever::Mcp | Lever::CompactTool => install_off.contains(lever),
        })
        .collect()
}

/// The assistant's agent configuration with the persona's system prompt in
/// place of its own, and every lever that reads an owner store switched off.
///
/// **An exhaustive destructure, on purpose.** A lever added to `AgentConfig`
/// is a compile error here until someone decides whether a persona chat may
/// have it — the alternative, `..base`, would hand the next lever that reads
/// the charter or the session corpus to every persona by default.
pub fn agent_config(base: &AgentConfig, system: String) -> AgentConfig {
    let AgentConfig {
        system_prompt: _,
        system_prompt_file: _,
        max_turns,
        max_tokens,
        effort,
        thinking,
        cache_prompt,
        force_final_answer,
        max_output_tokens,
        max_cost_usd,
        compact_at_tokens,
        timezone,
        compact_keep_recent,
        loop_guard,
        boredom,
        compact_validate,
        step_escalation: _,
        step_checks: _,
        goal_guidance: _,
        predictive_compaction,
        carried_state,
        sensors_in_brief: _,
        appraisals_in_brief: _,
        digests_in_brief: _,
        situation_brief: _,
        past_appraisals: _,
        success_examples: _,
        in_run_appraisal: _,
        contrast_evidence: _,
    } = base.clone();
    AgentConfig {
        system_prompt: Some(system),
        system_prompt_file: None,
        // The run's mechanics carry over: limits, model settings, caching,
        // compaction, the clock's zone, the loop guard, and boredom — which
        // only ever speaks to a tool returning the same thing three times.
        // It was off here as coaching for task work; then the first persona
        // chats resent one refused `image_generate` forty times a run, and
        // its notice is what turned both such runs in the assistant's corpus
        // around (2026-09-30).
        max_turns,
        max_tokens,
        effort,
        thinking,
        cache_prompt,
        force_final_answer,
        max_output_tokens,
        max_cost_usd,
        compact_at_tokens,
        timezone,
        compact_keep_recent,
        loop_guard,
        compact_validate,
        predictive_compaction,
        carried_state,
        boredom,
        // Plan steps and their checks: task machinery a chat does not run.
        step_escalation: false,
        step_checks: false,
        // Read the owner's charter, board, sensors and session corpus.
        goal_guidance: false,
        sensors_in_brief: false,
        appraisals_in_brief: false,
        digests_in_brief: false,
        situation_brief: false,
        past_appraisals: false,
        success_examples: false,
        // An appraisal quotes what the run read, into the assistant's
        // ledger: never a persona chat's words.
        in_run_appraisal: false,
        contrast_evidence: false,
    }
}

/// The security settings a persona chat runs under: the install's, with the
/// leak guard lifted (D11). A persona registry holds no `Chosen` sender, and
/// its `web_search` is always the blind path, so what the guard would stop
/// after a recall is only a blind search — which the owner ruled should keep
/// working. The query can still carry what the persona remembers to the
/// configured search backends; that is the cost D11 chose.
pub fn security(base: &SecurityConfig) -> SecurityConfig {
    SecurityConfig {
        block_sends_after_private: false,
        ..base.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests_support::*;
    use super::*;
    use crate::search::{Depth, SearchBackend, SearchChain, SearchResponse, WebSearch};
    use crate::tool::{Capabilities, Tool, ToolCtx, ToolOutput};
    use async_trait::async_trait;
    use serde_json::{json, Value};
    use std::sync::Mutex;

    /// A tool with whatever declaration and class a case needs.
    struct Stub {
        name: &'static str,
        eligible: bool,
        caps: Capabilities,
    }

    #[async_trait]
    impl Tool for Stub {
        fn name(&self) -> &str {
            self.name
        }
        fn description(&self) -> &str {
            "stub"
        }
        fn input_schema(&self) -> Value {
            json!({"type": "object"})
        }
        fn capabilities(&self) -> Capabilities {
            self.caps
        }
        // As every real persona tool is: a persona's run is read-only.
        fn read_only(&self) -> bool {
            true
        }
        fn for_persona(self: Arc<Self>) -> Option<Arc<dyn Tool>> {
            self.eligible.then_some(self as Arc<dyn Tool>)
        }
        async fn call(&self, _: Value, _: &ToolCtx) -> Result<ToolOutput> {
            Ok(ToolOutput::ok("ok"))
        }
    }

    /// A tool that records who it was built for.
    struct Asks(Mutex<Option<crate::tool::PersonaSelf>>);

    #[async_trait]
    impl Tool for Asks {
        fn name(&self) -> &str {
            "image_generate"
        }
        fn description(&self) -> &str {
            "stub"
        }
        fn input_schema(&self) -> Value {
            json!({"type": "object"})
        }
        fn read_only(&self) -> bool {
            true
        }
        fn for_persona(self: Arc<Self>) -> Option<Arc<dyn Tool>> {
            Some(self as Arc<dyn Tool>)
        }
        fn for_persona_as(
            self: Arc<Self>,
            who: &crate::tool::PersonaSelf,
        ) -> Option<Arc<dyn Tool>> {
            *self.0.lock().unwrap() = Some(who.clone());
            Some(self as Arc<dyn Tool>)
        }
        async fn call(&self, _: Value, _: &ToolCtx) -> Result<ToolOutput> {
            Ok(ToolOutput::ok("ok"))
        }
    }

    /// The live chat's registry tells each tool which persona it serves, so
    /// `image_generate` can draw "self" as the linked character (§8.6); a
    /// blank character is none.
    #[test]
    fn a_persona_registry_says_who_the_persona_is() {
        let asks = Arc::new(Asks(Mutex::new(None)));
        let mut pool = Registry::new();
        pool.insert(Arc::clone(&asks) as Arc<dyn Tool>);
        let mut s = settings(&["image_generate"], Answers::Open);
        s.display = " Maya ".into();
        s.character = Some("maya".into());
        s.voice = Some("ada".into());
        let built = registry_as(&pool, "maya", &s);
        assert_eq!(names(&built.registry), ["image_generate"]);
        assert_eq!(
            asks.0.lock().unwrap().clone(),
            Some(crate::tool::PersonaSelf {
                name: "maya".into(),
                display: "Maya".into(),
                character: Some("maya".into()),
                voice: Some("ada".into()),
            })
        );
        s.character = Some("  ".into());
        registry_as(&pool, "maya", &s);
        assert_eq!(asks.0.lock().unwrap().as_ref().unwrap().character, None);
        s.voice = Some(" ".into());
        registry_as(&pool, "maya", &s);
        assert_eq!(asks.0.lock().unwrap().as_ref().unwrap().voice, None);
    }

    /// A persona's run is read-only, so a form that says it changes things
    /// is refused by name when the registry is built, not offered and then
    /// blocked at every call (review of #668).
    #[test]
    fn a_tool_that_changes_things_is_refused_with_why() {
        struct Writes;
        #[async_trait]
        impl Tool for Writes {
            fn name(&self) -> &str {
                "writes"
            }
            fn description(&self) -> &str {
                "changes things"
            }
            fn input_schema(&self) -> Value {
                json!({"type": "object"})
            }
            fn for_persona(self: Arc<Self>) -> Option<Arc<dyn Tool>> {
                Some(self as Arc<dyn Tool>)
            }
            async fn call(&self, _: Value, _: &ToolCtx) -> Result<ToolOutput> {
                Ok(ToolOutput::ok("ok"))
            }
        }
        let mut pool = Registry::new();
        pool.insert(Arc::new(Writes));
        let built = registry_for(&pool, &settings(&["writes"], Answers::Open));
        assert!(names(&built.registry).is_empty());
        assert_eq!(built.refused.len(), 1);
        assert!(
            built.refused[0].why.contains("read-only"),
            "{}",
            built.refused[0].why
        );
    }

    /// The tools `setup::persona_agent` builds over one persona's store.
    fn own_store_tools(store: &Path) -> Vec<Arc<dyn Tool>> {
        use crate::persona::{files::FileRead, memory_tools, search::FileSearch};
        let (store, mara) = (store.to_path_buf(), "mara".to_string());
        vec![
            Arc::new(FileRead::new(store.clone(), mara.clone(), None)),
            Arc::new(FileSearch::new(store.clone(), mara.clone(), None, 0)),
            Arc::new(memory_tools::MemorySearch::new(
                store.clone(),
                mara.clone(),
                None,
                None,
            )),
            Arc::new(memory_tools::MemoryRead::new(store, mara, None)),
        ]
    }

    /// A files-only persona keeps its own reader, search and memory: each
    /// declares it reaches nothing beyond the persona's store (the owner's
    /// ruling of 2026-10-02), though each declares `untrusted_input`.
    #[test]
    fn a_files_only_persona_keeps_the_tools_over_its_own_store() {
        let dir = scratch();
        let mut tools = PersonaTools {
            registry: Registry::new(),
            refused: Vec::new(),
        };
        let files = settings(&[], Answers::Files);
        for tool in own_store_tools(&dir) {
            assert!(tool.capabilities().untrusted_input, "{}", tool.name());
            admit_own(&mut tools, tool, "mara", &files);
        }
        assert!(tools.refused.is_empty(), "{:?}", tools.refused);
        let mut every: Vec<String> = own_store_tools(&dir)
            .iter()
            .map(|t| t.name().to_string())
            .collect();
        every.sort();
        assert_eq!(names(&tools.registry), every);
        std::fs::remove_dir_all(dir).ok();
    }

    /// A tool over the persona's own store is admitted past `registry_as`
    /// through its checks all the same (#776, PERSONA-LIFE-DESIGN.md §13):
    /// undeclared is refused, anything that can send is refused, and one
    /// that never says whether it reaches beyond the persona's files is
    /// withheld from a files-only persona — the default fails closed.
    #[test]
    fn a_tool_over_the_personas_own_store_passes_the_same_checks() {
        let stub = |name, eligible, caps| -> Arc<dyn Tool> {
            Arc::new(Stub {
                name,
                eligible,
                caps,
            })
        };
        let mut tools = PersonaTools {
            registry: Registry::new(),
            refused: Vec::new(),
        };
        let files = settings(&[], Answers::Files);
        let untrusted = Capabilities::default().untrusted();
        for tool in [
            stub("undeclared", false, Capabilities::default()),
            stub("blind", true, Capabilities::default().sends_blind()),
            stub("aimed", true, Capabilities::default().sends()),
            stub("forgetful", true, untrusted),
        ] {
            admit_own(&mut tools, tool, "mara", &files);
        }
        assert!(names(&tools.registry).is_empty());
        let why: Vec<(&str, &str)> = tools
            .refused
            .iter()
            .map(|r| (r.tool.as_str(), r.why))
            .collect();
        assert_eq!(why.len(), 4, "{why:?}");
        assert!(why[0].0 == "undeclared" && why[0].1.contains("never have it"));
        assert!(why[1].0 == "blind" && why[1].1.contains("may never send"));
        assert!(why[2].0 == "aimed" && why[2].1.contains("destination"));
        assert!(why[3].0 == "forgetful" && why[3].1.contains("files only"));
        // The same tool is offered to a persona whose answers are open.
        admit_own(
            &mut tools,
            stub("forgetful", true, untrusted),
            "mara",
            &settings(&[], Answers::Open),
        );
        assert_eq!(names(&tools.registry), ["forgetful"]);
    }

    fn settings(allow: &[&str], answers: Answers) -> Settings {
        let mut s: Settings = toml::from_str("").unwrap();
        s.tools.allow = allow.iter().map(|s| s.to_string()).collect();
        s.files.answers = answers;
        s
    }

    fn names(r: &Registry) -> Vec<String> {
        r.iter().map(|t| t.name().to_string()).collect()
    }

    #[test]
    fn the_registry_holds_only_declared_tools_that_cannot_aim() {
        let mut pool = Registry::new();
        for (name, eligible, caps) in [
            ("drawing", true, Capabilities::default()),
            ("mailish", false, Capabilities::default().private()),
            ("aimed", true, Capabilities::default().sends()),
            (
                "searchy",
                true,
                Capabilities::default().untrusted().sends_blind(),
            ),
        ] {
            pool.insert(Arc::new(Stub {
                name,
                eligible,
                caps,
            }));
        }
        let all = ["drawing", "mailish", "aimed", "searchy", "missing"];
        let open = registry_for(&pool, &settings(&all, Answers::Open));
        assert_eq!(names(&open.registry), vec!["drawing", "searchy"]);
        let why: Vec<(&str, &str)> = open
            .refused
            .iter()
            .map(|r| (r.tool.as_str(), r.why))
            .collect();
        assert_eq!(why.len(), 3, "{why:?}");
        assert!(why[0].0 == "mailish" && why[0].1.contains("never"));
        assert!(why[1].0 == "aimed" && why[1].1.contains("destination"));
        assert!(why[2].0 == "missing" && why[2].1.contains("not available"));
        // Files-only leaves out what returns third-party content — from the
        // registry itself, so it is never offered.
        let files = registry_for(&pool, &settings(&all, Answers::Files));
        assert_eq!(names(&files.registry), vec!["drawing"]);
        assert!(files
            .refused
            .iter()
            .any(|r| r.tool == "searchy" && r.why.contains("files only")));
    }

    /// Which backend was asked, at what depth, in order.
    type Asked = Arc<Mutex<Vec<(String, Depth)>>>;

    /// A search backend that records the depth it was asked for.
    struct Backend {
        id: &'static str,
        quick: Egress,
        deep: Egress,
        asked: Asked,
    }

    #[async_trait]
    impl SearchBackend for Backend {
        fn id(&self) -> &str {
            self.id
        }
        async fn search(&self, _q: &str, _limit: usize, depth: Depth) -> Result<SearchResponse> {
            self.asked
                .lock()
                .unwrap()
                .push((self.id.to_string(), depth));
            Ok(SearchResponse {
                answer: Some(format!("from {}", self.id)),
                ..SearchResponse::default()
            })
        }
        fn egress(&self, depth: Depth) -> Egress {
            match depth {
                Depth::Quick => self.quick,
                Depth::Deep => self.deep,
            }
        }
    }

    fn chain(kinds: &[(&'static str, Egress, Egress)]) -> (Arc<SearchChain>, Asked) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let backends: Vec<Box<dyn SearchBackend>> = kinds
            .iter()
            .map(|(id, quick, deep)| {
                Box::new(Backend {
                    id,
                    quick: *quick,
                    deep: *deep,
                    asked: Arc::clone(&asked),
                }) as Box<dyn SearchBackend>
            })
            .collect();
        (Arc::new(SearchChain::new(backends)), asked)
    }

    /// §3.3's fixture test, over the real tools: the owner-store half is the
    /// declaration, checked against an explicit list because `Capabilities`
    /// has no axis to derive it from; the egress half is each persona form's
    /// class on the configuration at hand — a blind, a chosen and a mixed
    /// `[[search]]` chain.
    #[test]
    fn every_real_tool_declares_as_the_design_lists() {
        const ELIGIBLE: [&str; 11] = [
            "document_read",
            "file_read",
            "file_search",
            "image_generate",
            "image_library",
            "image_view",
            "memory_read",
            "memory_search",
            "video_generate",
            "video_prompt_guide",
            "web_search",
        ];
        let dir = scratch();
        let mut pool = Registry::new().with_builtins(
            &crate::config::ToolsConfig::default(),
            Arc::new(crate::sandbox::Sandbox::new(Default::default())),
        );
        let (blind, _) = chain(&[("searxng", Egress::Blind, Egress::Blind)]);
        pool.insert(Arc::new(WebSearch::new(Arc::clone(&blind))));
        pool.insert(Arc::new(crate::search::WebOpen::new(Arc::new(
            crate::search::ResultLedger::new(),
        ))));
        pool.insert(Arc::new(
            crate::imagegen::ImageGenerate::new(crate::imagegen::ImageConfig {
                url: "http://127.0.0.1:8188".into(),
                ..Default::default()
            })
            .unwrap(),
        ));
        pool.insert(Arc::new(crate::tool::image_view::ImageView));
        pool.insert(Arc::new(
            crate::videogen::VideoGenerate::new(crate::videogen::VideoConfig::default()).unwrap(),
        ));
        pool.insert(Arc::new(crate::videogen::VideoPromptGuide::default()));
        pool.insert(Arc::new(crate::tool::image_library::ImageLibrary::new(
            dir.clone(),
        )));
        pool.insert(Arc::new(
            crate::tool::image_library::ImageLibraryPropose::new(dir.clone()),
        ));
        pool.insert(Arc::new(
            crate::tool::image_library::ImageLibraryReference::new(dir.clone()),
        ));
        // The assistant's door into the persona store: a persona chat must
        // never be able to stage personas (review of #493).
        pool.insert(Arc::new(crate::tool::persona_propose::PersonaPropose::new(
            dir.clone(),
            dir.clone(),
        )));
        pool.insert(Arc::new(crate::tool::recall::Recall::new(
            dir.join("t.jsonl"),
        )));
        pool.insert(Arc::new(crate::tool::document::DocumentRead::new(
            crate::document::Extractor::new(
                crate::document::DocumentsConfig {
                    ocr: false,
                    cache: false,
                    ..Default::default()
                },
                None,
            )
            .unwrap(),
        )));
        // The tools over a persona's own store, which no install's pool
        // holds: `setup::persona_agent` builds them with the persona's path,
        // and they are checked here over a scratch one (#776).
        for tool in own_store_tools(&dir) {
            pool.insert(tool);
        }
        assert!(
            pool.len() >= 21,
            "the pool should hold every constructible tool"
        );
        for tool in pool.iter() {
            let name = tool.name();
            let form = Arc::clone(tool).for_persona();
            assert_eq!(
                form.is_some(),
                ELIGIBLE.contains(&name),
                "`{name}`'s persona declaration disagrees with the design's list"
            );
            if let Some(form) = form {
                assert!(
                    form.capabilities().egress <= Egress::Blind,
                    "`{name}`'s persona form can aim"
                );
                // A persona's run is read-only and `registry_as` refuses a
                // form that is not: a listed tool that forgot to say so would
                // be refused for every persona (review of #668, pass 3).
                assert!(form.read_only(), "`{name}`'s persona form is not read-only");
                assert_eq!(form.name(), name);
            }
            // The live path: a chat's registry asks `for_persona_as`, so the
            // same declaration must hold there, for a persona with a
            // character and one without (review of #444).
            for character in [Some("maya"), None] {
                let who = crate::tool::PersonaSelf {
                    name: "mara".into(),
                    display: "Mara".into(),
                    character: character.map(Into::into),
                    voice: None,
                };
                let form = Arc::clone(tool).for_persona_as(&who);
                assert_eq!(
                    form.is_some(),
                    ELIGIBLE.contains(&name),
                    "`{name}`'s live persona form disagrees with the design's list"
                );
                if let Some(form) = form {
                    assert!(
                        form.capabilities().egress <= Egress::Blind,
                        "`{name}`'s live persona form can aim"
                    );
                    assert!(
                        form.read_only(),
                        "`{name}`'s live persona form is not read-only"
                    );
                    assert_eq!(form.name(), name);
                }
            }
        }
        // Egress, on each chain: a chosen-only chain makes web_search Chosen,
        // and the registry refuses it; blind and mixed chains admit it.
        let ask = settings(&["web_search"], Answers::Open);
        for (kinds, admitted) in [
            (vec![("searxng", Egress::Blind, Egress::Blind)], true),
            (vec![("aimed", Egress::Chosen, Egress::Chosen)], false),
            (
                vec![
                    ("aimed", Egress::Chosen, Egress::Chosen),
                    ("exa", Egress::Blind, Egress::Chosen),
                ],
                true,
            ),
        ] {
            let (c, _) = chain(&kinds);
            let mut p = Registry::new();
            p.insert(Arc::new(WebSearch::new(c)));
            let built = registry_for(&p, &ask);
            assert_eq!(
                built.registry.get("web_search").is_some(),
                admitted,
                "{kinds:?}"
            );
        }
        std::fs::remove_dir_all(dir).ok();
    }

    /// `document_read` is a persona's when the owner lists it and the persona
    /// answers from anything (owner ruling, 2026-09-30). A files-only persona
    /// withholds it with the web tools: a document's words are third-party
    /// content, and the refusal says why rather than dropping it silently.
    #[test]
    fn document_read_is_given_when_listed_and_withheld_from_a_files_only_persona() {
        let mut pool = Registry::new();
        pool.insert(Arc::new(crate::tool::document::DocumentRead::new(
            crate::document::Extractor::new(
                crate::document::DocumentsConfig {
                    ocr: false,
                    cache: false,
                    ..Default::default()
                },
                None,
            )
            .unwrap(),
        )));
        let open = registry_for(&pool, &settings(&["document_read"], Answers::Open));
        assert!(open.registry.get("document_read").is_some());
        assert!(open.refused.is_empty(), "{:?}", open.refused);
        // Not listed: not given. Eligible is not the same as granted.
        let unlisted = registry_for(&pool, &settings(&["web_search"], Answers::Open));
        assert!(unlisted.registry.get("document_read").is_none());
        let files = registry_for(&pool, &settings(&["document_read"], Answers::Files));
        assert!(files.registry.get("document_read").is_none());
        assert_eq!(files.refused.len(), 1);
        assert!(
            files.refused[0].why.contains("files only"),
            "{:?}",
            files.refused
        );
    }

    /// On a mixed chain the persona's web_search reaches only the blind
    /// backend, at quick depth, on a clean conversation, even when asked for
    /// deep — the state in which the assistant's would use the whole chain.
    #[tokio::test]
    async fn a_persona_search_is_blind_and_quick_whatever_it_asks() {
        let (c, asked) = chain(&[
            ("aimed", Egress::Chosen, Egress::Chosen),
            ("exa", Egress::Blind, Egress::Chosen),
        ]);
        let mut pool = Registry::new();
        pool.insert(Arc::new(WebSearch::new(c)));
        let built = registry_for(&pool, &settings(&["web_search"], Answers::Open));
        let tool = built.registry.get("web_search").unwrap();
        assert!(tool.input_schema()["properties"].get("depth").is_none());
        let clean = crate::agent::Taint::default();
        let ctx = ToolCtx {
            taint: Some(clean),
            ..ToolCtx::default()
        };
        let out = tool
            .call(json!({"query": "kelp", "depth": "deep"}), &ctx)
            .await
            .unwrap();
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(
            *asked.lock().unwrap(),
            vec![("exa".to_string(), Depth::Quick)]
        );
        // Control: the assistant's form on the same chain and taint takes
        // the chain in order, so the test is not passing on the chain alone.
        asked.lock().unwrap().clear();
        let (c2, asked2) = chain(&[
            ("aimed", Egress::Chosen, Egress::Chosen),
            ("exa", Egress::Blind, Egress::Chosen),
        ]);
        WebSearch::new(c2)
            .call(json!({"query": "kelp", "depth": "deep"}), &ctx)
            .await
            .unwrap();
        assert_eq!(asked2.lock().unwrap()[0].0, "aimed");
    }

    #[test]
    fn a_chat_renders_the_version_it_pinned() {
        let dir = scratch();
        let mut n = new("mara");
        n.relationships = vec!["colleague".into()];
        super::super::create(&dir, &no_lib(), n).unwrap();
        fill_core(&dir, "mara");
        let pinned = pin(&dir, "mara").unwrap();
        assert_eq!(pinned.version, 2);
        let prompt = system_prompt(&pinned).unwrap();
        // Cache order: base, date, relationship, identity.
        let at = |s: &str| {
            prompt
                .find(s)
                .unwrap_or_else(|| panic!("{s} missing:\n{prompt}"))
        };
        assert!(at("# A persona chat") < at("## What day it is"));
        assert!(at("## What day it is") < at("# How you relate to them"));
        assert!(at("You are a colleague") < at("# Who you are"));
        assert!(at("# Who you are") < at("A marine ecologist"));
        // No front matter, no comments, and nothing the owner's assistant has.
        for absent in ["+++", "tools =", "<!--", "starter shipped", "charter"] {
            assert!(!prompt.contains(absent), "`{absent}` in:\n{prompt}");
        }
        // An edit makes a new version; the pinned one still renders as it was.
        let id = dir.join("mara/identity.md");
        let text = std::fs::read_to_string(&id).unwrap();
        std::fs::write(&id, text.replace("distrusts", "enjoys")).unwrap();
        let again = load_version(&dir, "mara", &pinned.digest).unwrap();
        assert_eq!(system_prompt(&again).unwrap(), prompt);
        let newer = pin(&dir, "mara").unwrap();
        assert_eq!(newer.version, 3);
        assert!(system_prompt(&newer)
            .unwrap()
            .contains("enjoys easy answers"));
        std::fs::remove_dir_all(dir).ok();
    }

    /// The "page already tells them" sentence rides only while disclosure is
    /// on; the sincere-question line rides either way.
    #[test]
    fn the_disclosure_sentence_follows_the_switch() {
        let dir = scratch();
        super::super::create(&dir, &no_lib(), new("mara")).unwrap();
        fill_core(&dir, "mara");
        let on = system_prompt(&pin(&dir, "mara").unwrap()).unwrap();
        assert!(on.contains(DISCLOSED) && on.contains(SINCERE));
        let toml = dir.join("mara/persona.toml");
        let text = std::fs::read_to_string(&toml).unwrap();
        std::fs::write(
            &toml,
            text.replace("disclosure = true", "disclosure = false"),
        )
        .unwrap();
        let off = system_prompt(&pin(&dir, "mara").unwrap()).unwrap();
        assert!(!off.contains(DISCLOSED), "{off}");
        assert!(off.contains(SINCERE));
        std::fs::remove_dir_all(dir).ok();
    }

    /// Her people reach her prompt only while `[life] people` is on (PL32),
    /// from the version a chat pinned, never read live.
    #[test]
    fn her_people_ride_in_the_version_beside_who_she_is() {
        use crate::persona::network::{self, Layer, NewPerson, Tie, When};
        let dir = scratch();
        super::super::create(&dir, &no_lib(), new("mara")).unwrap();
        fill_core(&dir, "mara");
        let pdir = dir.join("mara");
        network::add_person(
            &pdir,
            &no_lib(),
            &NewPerson {
                name: "Ines".into(),
                aliases: vec![],
                role: Some("older sister".into()),
                description: Some("Runs a bakery two towns over.".into()),
                character: None,
                tie: Some(Tie::Kin),
                label: Some("sister".into()),
                layer: Some(Layer::Five),
                since: When::UNKNOWN,
            },
        )
        .unwrap();
        // Off: no section and no file, though the network has someone.
        let off = pin(&dir, "mara").unwrap();
        assert_eq!(off.people, "");
        assert!(!system_prompt(&off)
            .unwrap()
            .contains("# The people in your life"));
        assert!(!pdir
            .join("versions")
            .join(&off.digest)
            .join(crate::persona::PEOPLE_FILE)
            .exists());

        let toml = pdir.join("persona.toml");
        let text = std::fs::read_to_string(&toml).unwrap();
        std::fs::write(
            &toml,
            text.replace("world     = false", "world     = true")
                .replace("people    = false", "people    = true"),
        )
        .unwrap();
        let on = pin(&dir, "mara").unwrap();
        let prompt = system_prompt(&on).unwrap();
        let at = |s: &str| {
            prompt
                .find(s)
                .unwrap_or_else(|| panic!("{s} missing:\n{prompt}"))
        };
        assert!(at("# Who you are") < at("# The people in your life"));
        assert!(
            prompt.contains("- Ines (your older sister, sister). Runs a bakery two towns over."),
            "{prompt}"
        );

        // A change to her network is a new version; the pinned one renders
        // as it was taken.
        network::add_person(
            &pdir,
            &no_lib(),
            &NewPerson {
                name: "Theo".into(),
                aliases: vec![],
                role: Some("lab partner".into()),
                description: None,
                character: None,
                tie: Some(Tie::Colleague),
                label: None,
                layer: Some(Layer::Fifty),
                since: When::UNKNOWN,
            },
        )
        .unwrap();
        let newer = pin(&dir, "mara").unwrap();
        assert_ne!(newer.digest, on.digest);
        assert!(system_prompt(&newer)
            .unwrap()
            .contains("Others in your life: Theo (your lab partner, colleague)."));
        assert_eq!(
            system_prompt(&load_version(&dir, "mara", &on.digest).unwrap()).unwrap(),
            prompt
        );

        // Taken from a version, or added to one taken without it: refused.
        let file = pdir
            .join("versions")
            .join(&on.digest)
            .join(crate::persona::PEOPLE_FILE);
        std::fs::remove_file(&file).unwrap();
        assert!(
            format!("{:#}", load_version(&dir, "mara", &on.digest).unwrap_err())
                .contains("changed on disk")
        );
        std::fs::write(
            pdir.join("versions")
                .join(&off.digest)
                .join(crate::persona::PEOPLE_FILE),
            "- Someone\n",
        )
        .unwrap();
        assert!(load_version(&dir, "mara", &off.digest).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_version_edited_on_disk_is_refused() {
        let dir = scratch();
        super::super::create(&dir, &no_lib(), new("mara")).unwrap();
        fill_core(&dir, "mara");
        let pinned = pin(&dir, "mara").unwrap();
        let snap = dir
            .join("mara/versions")
            .join(&pinned.digest)
            .join("identity.md");
        std::fs::write(&snap, "## Core\nSomeone else.\n").unwrap();
        let e = load_version(&dir, "mara", &pinned.digest).unwrap_err();
        assert!(format!("{e}").contains("changed on disk"), "{e}");
        assert!(load_version(&dir, "mara", "../../x").is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    /// A snapshot naming a relationship that is a path is refused before
    /// any read — not only by the re-digest after one (review of #409).
    #[test]
    fn a_snapshot_relationship_is_a_name_not_a_path() {
        let dir = scratch();
        super::super::create(&dir, &no_lib(), new("mara")).unwrap();
        fill_core(&dir, "mara");
        let pinned = pin(&dir, "mara").unwrap();
        let toml = dir
            .join("mara/versions")
            .join(&pinned.digest)
            .join("persona.toml");
        let text = std::fs::read_to_string(&toml).unwrap();
        std::fs::write(
            &toml,
            format!("relationship = [\"../../../../etc/passwd\"]\n{text}"),
        )
        .unwrap();
        let e = load_version(&dir, "mara", &pinned.digest).unwrap_err();
        assert!(
            format!("{e:#}").contains("snapshot's `relationship`"),
            "{e:#}"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    /// `registry_for` refuses `egress >= Chosen`; that is exact while
    /// `Chosen` is the top class. The `match` is exhaustive, so a class
    /// added to `Egress` is a compile error here until someone places it —
    /// a list of the three today could not fail (review of #409).
    #[test]
    fn chosen_is_the_widest_egress_class() {
        fn rank(e: Egress) -> u8 {
            match e {
                Egress::None => 0,
                Egress::Blind => 1,
                Egress::Chosen => 2,
            }
        }
        for e in [Egress::None, Egress::Blind, Egress::Chosen] {
            assert!(e <= Egress::Chosen);
            assert!(rank(e) <= rank(Egress::Chosen));
            // `Ord` agrees with the rank, so `>=` means what it says.
            assert_eq!(e >= Egress::Chosen, rank(e) >= rank(Egress::Chosen));
        }
    }

    #[test]
    fn an_unapproved_persona_cannot_be_pinned() {
        let dir = scratch();
        let p = super::super::create(
            &dir,
            &no_lib(),
            super::super::NewPersona {
                name: "ada".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(p.state.status, Status::Candidate);
        assert!(format!("{}", pin(&dir, "ada").unwrap_err()).contains("not approved"));
        std::fs::remove_dir_all(dir).ok();
    }

    /// A persona chat's `config` record names the levers its own agent ran
    /// without, not the assistant's: on an install with every lever on, the
    /// ones `agent_config` forces off and the prompt blocks a persona replaces
    /// are recorded off, and the install's own switches pass through (review
    /// of #530).
    #[test]
    fn a_persona_records_the_levers_its_own_agent_ran_without() {
        use crate::harness::Lever;
        let base = AgentConfig {
            goal_guidance: true,
            situation_brief: true,
            past_appraisals: true,
            success_examples: true,
            in_run_appraisal: true,
            boredom: true,
            step_checks: true,
            step_escalation: true,
            compact_validate: true,
            predictive_compaction: true,
            carried_state: true,
            ..AgentConfig::default()
        };
        let persona = agent_config(&base, "persona".into());
        let off = levers_off(&[], &persona);
        for forced in [
            Lever::GoalGuidance,
            Lever::SituationBrief,
            Lever::PastAppraisals,
            Lever::SuccessExamples,
            Lever::InRunAppraisal,
            Lever::StepChecks,
            Lever::StepEscalation,
            Lever::Charter,
            Lever::LearnedRules,
            Lever::Skills,
        ] {
            assert!(
                off.contains(&forced),
                "{forced:?} ran in no persona chat: {off:?}"
            );
        }
        for never in [
            Lever::Hooks,
            Lever::ApprovalRules,
            Lever::Outbox,
            Lever::Messages,
            Lever::Fallback,
        ] {
            assert!(
                off.contains(&never),
                "{never:?} is never a persona's: {off:?}"
            );
        }
        for kept in [
            Lever::Boredom,
            Lever::Mcp,
            Lever::CompactTool,
            Lever::CarriedState,
        ] {
            assert!(!off.contains(&kept), "{kept:?} was on: {off:?}");
        }
        // The install's switches pass through.
        assert!(levers_off(&[Lever::Mcp], &persona).contains(&Lever::Mcp));
    }

    #[test]
    fn the_config_turns_off_what_reads_the_owners_stores() {
        let base = AgentConfig {
            system_prompt: Some("assistant + charter + rules".into()),
            goal_guidance: true,
            situation_brief: true,
            past_appraisals: true,
            success_examples: true,
            contrast_evidence: true,
            sensors_in_brief: true,
            appraisals_in_brief: true,
            digests_in_brief: true,
            boredom: true,
            step_checks: true,
            step_escalation: true,
            max_turns: 7,
            cache_prompt: true,
            ..AgentConfig::default()
        };
        let c = agent_config(&base, "persona".into());
        assert_eq!(c.system_prompt.as_deref(), Some("persona"));
        assert!(c.system_prompt_file.is_none());
        assert!(
            !(c.goal_guidance
                || c.situation_brief
                || c.past_appraisals
                || c.success_examples
                || c.contrast_evidence
                || c.sensors_in_brief
                || c.appraisals_in_brief
                || c.digests_in_brief
                || c.step_checks
                || c.step_escalation)
        );
        assert_eq!((c.max_turns, c.cache_prompt), (7, true));
        // Boredom reads no store: it follows the base, so `--no-boredom`
        // and eval's lever reach a persona chat too.
        assert!(c.boredom);
        let quiet = AgentConfig {
            boredom: false,
            ..base.clone()
        };
        assert!(!agent_config(&quiet, "persona".into()).boredom);
        let s = security(&SecurityConfig {
            block_sends_after_private: true,
            ..SecurityConfig::default()
        });
        assert!(!s.block_sends_after_private);
    }
}
