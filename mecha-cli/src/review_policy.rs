//! One release policy, one encoding.
//!
//! Both review surfaces — the TUI's `/review now|later|auto` and the Slack
//! connector's `review` command word — decide the same question: what happens
//! to the drafts a finishing run staged. For a while each surface carried its
//! own copy of the mode enum and its own copy of the release rule, which is
//! exactly how the two drift: the TUI knew that an errored or early-stopped
//! run releases nothing, and the Slack copy did not.
//!
//! So the policy lives here, once, as a sibling of both front-ends — `slack/`
//! must not import `tui/` and vice versa — and the whole decision is
//! [`auto_releases`], a pure function. Two exclusions live *in* the function
//! rather than at call sites, so no surface can forget either:
//!
//! - **Tainted drafts never auto-release.** The approval a mode represents
//!   was given before the run read whatever armed the taint, so it covers
//!   nothing drafted after.
//! - **An errored or early-stopped run releases nothing.** A cancelled run's
//!   drafts are half a thought; its untainted drafts still surface for
//!   review — they just never release themselves.
//!
//! The follow-up and job proposals a run makes are decided beside the
//! drafts, by [`auto_accepts`] and [`auto_accepts_job`]: the same standing
//! word (`/review auto`, or a web chat's **auto** button) and the same
//! early-stop exclusion. **The taint exclusion is the drafts' alone**
//! (owner's ruling, 2026-12-07; `ASSISTANT-FOLLOW-THROUGH-DESIGN.md` F7 and
//! J2): a proposal from a conversation that read outside content is
//! accepted too, because what it becomes keeps that taint — a follow-up
//! wakes its own conversation, and a job carries its proposal's taint into
//! every run (`Trigger::prompt_taint`). A draft is different in kind: its
//! release is the send itself, with nothing after it to carry anything.
//!
//! What deliberately does *not* live here: how a mode is uttered (a slash
//! command, a command word) and where held drafts are shown (a modal, a
//! card). Those are each surface's own.

/// What happens when a run this session started finishes having staged
/// outbox items.
///
/// Set by an explicit gesture only, never inferred from prompt or message
/// text: release policy must not be decidable by anything sharing a context
/// window with third-party text. Only the items the finishing run itself
/// staged are in scope — the rest of the queue is untouched by every mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReviewMode {
    /// The finishing run's drafts are put in front of the person at once.
    /// The default: a draft you just asked for is a draft you are about to
    /// read.
    #[default]
    Now,
    /// Drafts wait in the outbox; the surface says how many.
    Later,
    /// Untainted drafts release when the run finishes cleanly; everything
    /// else stops for review.
    Auto,
}

impl ReviewMode {
    pub fn name(self) -> &'static str {
        match self {
            ReviewMode::Now => "now",
            ReviewMode::Later => "later",
            ReviewMode::Auto => "auto",
        }
    }

    /// The mode word, parsed exactly: `now`, `later` or `auto`, any case,
    /// nothing else. Both surfaces refuse to guess at a typo, because
    /// silently keeping the old mode leaves someone believing their drafts
    /// now release themselves when they do not — or worse, vice versa.
    pub fn parse(s: &str) -> Option<ReviewMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "now" => Some(ReviewMode::Now),
            "later" => Some(ReviewMode::Later),
            "auto" => Some(ReviewMode::Auto),
            _ => None,
        }
    }

    /// One line on what the mode does, shown when it is set or asked about —
    /// the same line on every surface, because two descriptions of one policy
    /// would each be read as the whole truth.
    pub fn describe(self) -> &'static str {
        match self {
            ReviewMode::Now => "drafts a run stages are offered for review when it finishes",
            ReviewMode::Later => "drafts wait in the outbox until you get to them",
            ReviewMode::Auto => {
                "untainted drafts a run stages release when it finishes cleanly, \
                 and its follow-up and job proposals are accepted — tainted \
                 drafts still stop for review, a job proposed after reading \
                 outside content runs as having read it, and an errored or \
                 early-stopped run releases and accepts nothing"
            }
        }
    }
}

/// Whether one staged item releases without review under a mode. The whole
/// policy, in one testable place:
///
/// - Task runs stage into the same outbox. A chat's standing approval
///   never covers a task, even if it staged mail during that chat.
/// - `tainted` — drafted while the trifecta was armed. Never released by any
///   mode: the approval predates whatever armed the taint.
/// - `finished_clean` — the run said everything it meant to
///   (`!stop_cause.is_early()`, and an errored run is never clean). An
///   interrupted run's drafts are half a thought; they surface for review
///   instead.
///
/// The early-stop rule is *in* the signature on purpose: a surface that
/// consumes this function cannot forget to ask how the run ended, which is
/// precisely the bug the Slack connector shipped when the rule lived only in
/// the TUI's call site.
pub fn auto_releases(
    mode: ReviewMode,
    item: &mecha_core::outbox::OutboxItem,
    finished_clean: bool,
) -> bool {
    item.task_mail.is_none()
        && auto_releases_in_mode(mode, item.taint.trifecta_armed(), finished_clean)
}

fn auto_releases_in_mode(mode: ReviewMode, tainted: bool, finished_clean: bool) -> bool {
    mode == ReviewMode::Auto && !tainted && finished_clean
}

/// Whether one proposed follow-up is accepted without the owner's click
/// (`ASSISTANT-FOLLOW-THROUGH-DESIGN.md` F7, and F2 for the TUI). The whole
/// rule:
///
/// - `auto` — the owner's standing word for this conversation: the web
///   chat's **auto** button, or the TUI's `/review auto`. Set by an explicit
///   gesture only, as a [`ReviewMode`] is; nothing a model or a message says
///   reaches it.
/// - `finished_clean` — the drafts rule's early-stop exclusion, which F2
///   named: a run the owner stopped, or one that errored, proposed half a
///   thought, and its follow-up waits for a decision.
///
/// **The proposal's taint is not a term** (owner's ruling, 2026-12-07,
/// replacing F7's "when the conversation read no outside content": work
/// that starts from an email has read outside content by definition, and
/// auto was useless for it). What makes that safe is not this function but
/// where an accepted follow-up goes: it wakes *its own conversation*, which
/// keeps everything it had read, in a turn that holds no sending tool the
/// outbox does not route (the unattended branch of the web chat's
/// `begin_turn` withholds every tool whose declared egress is not `None`
/// and that the route does not name; pinned by
/// `a_woken_turn_cannot_reach_an_unrouted_chosen_destination`). Auto hands
/// an injection one more unattended turn
/// that can read and stage, and nothing else; and a woken turn's own
/// proposals are never auto-accepted, so it cannot hand itself another.
///
/// Only a proposal still `proposed` qualifies; a decision is made once.
/// Drafts are not this function's: [`auto_releases`] keeps its taint term.
pub fn auto_accepts(
    auto: bool,
    proposal: &mecha_core::followup::FollowUp,
    finished_clean: bool,
) -> bool {
    auto && proposal.is_proposed() && finished_clean
}

/// How many jobs a chat's auto setting accepts from one conversation's
/// proposals made after it read outside content. The next one waits for the
/// owner. A brake, not a judgement of any one proposal: nobody reads these
/// prompts before they become jobs, so an outsider's text that got one job
/// accepted must not be able to get an unbounded number.
pub const AUTO_JOBS_AFTER_OUTSIDE: usize = 3;

/// Whether one proposed job is accepted without the owner's click (ruling
/// J2). [`auto_accepts`]' rule — auto on, the run finished cleanly, the
/// proposal still undecided — plus two more conditions.
/// A web address must have been tried, with known authorship that
/// did not include both private data and outside content.
///
/// - `accepted_after_outside` — how many jobs have already been accepted
///   without the owner's read (by auto, or by an acceptance the caller's
///   build cannot name) from this conversation's proposals that had read
///   outside content (unknown taint counts as having read it). At
///   [`AUTO_JOBS_AFTER_OUTSIDE`], another such proposal waits. A proposal
///   that read no outside content is never held by the count.
///
/// Outside content alone does not hold a proposal. Its taint is carried
/// into the job. `job_proposal::trigger_for` writes it on the
/// job, and every run of that job starts with it, so the prompt nobody read
/// is treated as the outside content it may be for as long as the job
/// exists. A job is the heavier grant — its prompt is asked on every run it
/// ever makes — which is why the carrying is in the type and not here.
///
/// A function of its own rather than a second caller of [`auto_accepts`],
/// so the two records cannot be confused at a call site and either rule can
/// tighten without the other.
pub fn auto_accepts_job(
    auto: bool,
    proposal: &mecha_core::job_proposal::JobProposal,
    finished_clean: bool,
    accepted_after_outside: usize,
) -> bool {
    auto && proposal.is_proposed()
        && proposal.page_hold().is_none()
        && finished_clean
        && (!proposal.armed() || accepted_after_outside < AUTO_JOBS_AFTER_OUTSIDE)
}

/// The drafts one run staged: pending items that were not pending when it
/// started.
///
/// **Scope is an id-diff, not a timestamp and not the session id.** A
/// timestamp cannot tell a draft this run made from one a trigger made in the
/// same second, and the session id is right only for the front-ends that
/// stamp one — while the property every surface actually needs is "the
/// overnight backlog is none of this run's business". The diff says that
/// exactly, and says it the same way on every surface, which is why it lives
/// here rather than being written out at each call site.
///
/// No baseline means no diff, and no diff means nothing is offered: a surface
/// that could not read the store before the run must not guess afterwards
/// that everything pending is new.
///
/// **And an item the harness staged is never a run's draft**, whatever the
/// baseline says. A meeting poll's pick card is staged by `mecha polls
/// sweep` on a timer, clean-tainted, into the same store; one that landed
/// while a run was in flight would otherwise pass this diff and, under
/// `/review auto`, be released with `--yes` — the booking made and every
/// participant mailed with no card ever drawn. Releasing that card *is* the
/// owner's decision (MEETING-POLL-UX-DESIGN.md ruling 4), so it leaves only
/// through a review surface. The author is the field for this, not the
/// session id: a person's `mecha mail compose` has no session either. We
/// list the owner's mail alongside the model's drafts on purpose. It is
/// still theirs to release from here, and under `/review auto` mail they
/// composed during the run still goes with it.
pub fn staged_since(
    items: Vec<mecha_core::outbox::OutboxItem>,
    baseline: &std::collections::HashSet<String>,
) -> Vec<mecha_core::outbox::OutboxItem> {
    use mecha_core::outbox::Author;
    items
        .into_iter()
        .filter(|i| {
            i.status == "pending"
                && !baseline.contains(&i.id)
                && matches!(i.author(), Author::Model | Author::Owner)
        })
        .collect()
}

// ---------------------------------------------------------------- by voice
//
// `ReviewMode::Now` puts a finished run's drafts in front of you. On a screen
// that is a card with buttons; in a call it has to be a question asked out
// loud and answered out loud, and that is a different security problem,
// because the answer arrives as *text in the model's medium*.
//
// **The harness asks the question and the harness hears the answer.** The
// offer is composed from the store — the real staged arguments, through
// `DraftView::spoken`, which drops nothing — and the reply is matched here,
// before a model sees it. Nothing about release passes through the context
// window at any point.
//
// That is `mecha review`'s oldest rule wearing a different coat: the graph's
// tool surface deliberately has no `kg_accept`, because a model that can
// accept candidates can accept the ones its own extractor proposed. A model
// that could release drafts could release the ones an injection drafted.
//
// The remaining exposure is that a person hears rather than reads, which is
// answered by uttering the whole draft and by [`SPOKEN_UNPROMPTED_CHARS`]
// below — never by summarising it.

/// What the owner said when asked whether to send a draft.
///
/// A **closed enum**, on `SLACK-ACTIONS-DESIGN.md` §1's reasoning: the
/// alternative is a free-form label, and a free-form label is how `spam`
/// ends up inside a verb that reads as harmless. Here the harmless-looking
/// verb would be "send".
///
/// There is deliberately **no reject**. Rejecting an outbox item takes a
/// reason — the record of the refusal, which the learning miner reads — and
/// a reason nobody typed is worse than none. "No" therefore parks the draft
/// in the outbox, which is where it already was; nothing spoken can throw a
/// draft away, and the safe answer to every ambiguity is the same one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpokenAnswer {
    /// Release it now.
    Send,
    /// Leave it in the outbox — "later", "not now", "no".
    Later,
    /// Read the whole draft out before deciding.
    ReadItOut,
    /// Not an answer to the question that was asked. Nothing is released,
    /// the offer is dropped, and the words go to the model as an ordinary
    /// turn — which is what "actually, make it four o'clock" has to do.
    NotAnAnswer,
}

/// Fillers stripped before matching. A deliberately tiny closed set: every
/// word here widens what counts as an answer, and the cost of *not*
/// stripping one is being asked again, which is nothing.
const LEADING_FILLER: [&str; 4] = ["um", "uh", "well", "so"];
const TRAILING_FILLER: [&str; 4] = ["please", "thanks", "thank you", "then"];

const SEND_PHRASES: [&str; 28] = [
    "yes",
    "yeah",
    "yep",
    "yup",
    "yes do it",
    "yes send it",
    "do it",
    "do that",
    "send it",
    "send that",
    "send",
    "go ahead",
    "ok",
    "okay",
    "sure",
    "confirm",
    "confirmed",
    "approve",
    "add it",
    "book it",
    // Multi-word affirmations, added 2026-09-13 after the first real answer
    // to a spoken offer fell through. Multi-word entries are cheap: the span
    // gate in `confirm::react` re-asks any accept that is a piece of what the
    // speaker *recently* played. "Recently" is two window slots that slide
    // on every harness utterance — the offer, whole, and before it the tail
    // of the model's reply that `voice::pump` keeps (`SPOKEN_UNPROMPTED_CHARS`
    // of it) — so a phrase from a reply is gated for one exchange and a
    // phrase from early in a long narration is not gated at all. Residual
    // echo lasts seconds, so that is accepted. A *one-word* entry is the kind
    // that needs care, because one word is immune to that gate by design —
    // none is added here without the owner's ruling
    // (`VOICE-APPROVAL-RESEARCH.md` §8).
    "go for it",
    "thats fine",
    "thats right",
    "sounds good",
    "looks good",
    "i agree",
    "approve it",
    "release it",
];

const LATER_PHRASES: [&str; 23] = [
    "later",
    "do it later",
    "not now",
    "not yet",
    "outbox",
    "the outbox",
    "put it in the outbox",
    "leave it in the outbox",
    "leave it",
    "leave it for later",
    "save it",
    "save it for later",
    "hold it",
    "hold on",
    "wait",
    "skip",
    "skip it",
    "no",
    "ignore it",
    "not right now",
    "hold off",
    "maybe later",
    "leave it for now",
];

const READ_PHRASES: [&str; 9] = [
    "read it",
    "read it out",
    "read it back",
    "read it to me",
    "read it out loud",
    "read the whole thing",
    "read",
    "read that",
    "what does it say",
];

/// Words that may join answer phrases without changing what was answered.
///
/// A deliberately tiny closed set, on the same reasoning as the fillers: an
/// answer is *composed* of answer phrases and these, and nothing else. "go
/// ahead and do it" is `go ahead` · `and` · `do it`. "yes but change the
/// time first" is `yes` · residue, and residue means the words go to the
/// model. `but` is the word that must never be here.
const CONNECTIVES: [&str; 5] = ["and", "then", "now", "please", "just"];

/// The connectives that may not *end* an answer. A dangling "and" is the
/// strongest available sign that the utterance was cut short — a VAD
/// endpoint on the pause in *"Yes, and—"* — and an unfinished sentence is
/// not consent; under the old equality rule every such fragment was a
/// non-answer, and a tiling that ended on one made it a release. Found on
/// review. `then`, `now` and `please` end sentences in ordinary speech
/// ("send it now"), so they may terminate.
const JOINERS: [&str; 2] = ["and", "just"];

/// One spoken answer, matched against the whole utterance.
///
/// **Whole-utterance, never substring, and that is the whole safety
/// argument.** A substring rule would read "yes" out of "yes, but change the
/// time first" and send the draft the speaker was about to correct — and out
/// of any sentence containing the word at all. So the normalised utterance
/// must be **entirely made of** answer phrases and [`CONNECTIVES`], all of
/// one kind; anything with a word left over is
/// [`SpokenAnswer::NotAnAnswer`] and reaches the model as ordinary words.
///
/// Composed rather than looked up, since 2026-09-13. The first real answer
/// to a spoken offer was two entries of the list joined by "and", and
/// equality against the list dropped it. Of
/// twenty natural spoken accepts tried that day, one matched. The safety
/// argument never rested on the list being short, only on the utterance
/// being consumed whole, and that is what [`segment`] still requires.
///
/// Failing that way round is the cheap direction: an unrecognised yes costs
/// one more question, an unrecognised anything-else costs a send nobody
/// authorised.
pub fn parse_answer(utterance: &str) -> SpokenAnswer {
    let normalised = normalise(utterance);
    if normalised.is_empty() {
        return SpokenAnswer::NotAnAnswer;
    }
    segment(&normalised)
}

/// Which lexicon a phrase belongs to, as a bit. Kept apart from
/// [`SpokenAnswer`] so a segmentation can carry "several kinds seen" — the
/// mixed case, which is not an answer.
const SEND: u8 = 1;
const LATER: u8 = 2;
const READ: u8 = 4;
/// A tiling state whose last tile was a joiner; cleared by the next phrase.
const DANGLING: u8 = 8;

fn lexicon() -> impl Iterator<Item = (&'static str, u8)> {
    SEND_PHRASES
        .iter()
        .map(|p| (*p, SEND))
        .chain(LATER_PHRASES.iter().map(|p| (*p, LATER)))
        .chain(READ_PHRASES.iter().map(|p| (*p, READ)))
}

/// Can the whole phrase be tiled with lexicon entries and connectives?
///
/// Every tiling is tried, not the first found, and the answer is read off
/// the **pure** tilings — those whose phrases are all of one kind. If the
/// pure tilings agree on a kind, that is the answer; if there are none, or
/// they disagree, it is no answer. A mixed tiling is simply not evidence:
/// "do it later" tiles as the `LATER` entry it is *and* as `do it` · `later`,
/// and the first cut unioned the two into a kind that matched nothing, so
/// a listed deferral was unreachable — found on review. "yes later" has
/// only the mixed tiling and stays a non-answer. At least one lexicon
/// phrase must have been used: connectives alone ("and then now") answer
/// nothing. And a tiling that ends on a [`JOINERS`] word is discarded:
/// "yes and" is a sentence cut short, not a yes.
fn segment(phrase: &str) -> SpokenAnswer {
    let words: Vec<&str> = phrase.split(' ').collect();
    let n = words.len();
    // `reach[i]` is every state some tiling of `words[..i]` produced — the
    // kinds seen, plus `DANGLING` when the last tile was a joiner. Empty
    // means no tiling reaches `i` at all.
    let mut reach: Vec<Vec<u8>> = vec![Vec::new(); n + 1];
    reach[0].push(0);
    for i in 0..n {
        if reach[i].is_empty() {
            continue;
        }
        let from = reach[i].clone();
        if CONNECTIVES.contains(&words[i]) {
            let dangling = if JOINERS.contains(&words[i]) {
                DANGLING
            } else {
                0
            };
            for state in &from {
                push_unique(&mut reach[i + 1], (state & !DANGLING) | dangling);
            }
        }
        for (entry, kind) in lexicon() {
            let len = entry.split(' ').count();
            if i + len <= n && words[i..i + len].join(" ") == entry {
                for state in &from {
                    push_unique(&mut reach[i + len], (state & !DANGLING) | kind);
                }
            }
        }
    }
    let pure: Vec<u8> = reach[n]
        .iter()
        .copied()
        .filter(|k| matches!(k, &SEND | &LATER | &READ))
        .collect();
    match pure.as_slice() {
        [SEND] => SpokenAnswer::Send,
        [LATER] => SpokenAnswer::Later,
        [READ] => SpokenAnswer::ReadItOut,
        _ => SpokenAnswer::NotAnAnswer,
    }
}

fn push_unique(set: &mut Vec<u8>, kinds: u8) {
    if !set.contains(&kinds) {
        set.push(kinds);
    }
}

/// Lowercase, letters and spaces only, filler trimmed off both ends.
///
/// Punctuation goes because it is the transcriber's guess, not the speaker's
/// — Parakeet writes "Yes." or "Yes!" from identical audio, and an answer
/// that depended on which would be a coin flip.
pub(crate) fn normalise(utterance: &str) -> String {
    let mut words: Vec<String> = utterance
        .chars()
        // An apostrophe joins rather than splits: "that's" is one spoken
        // word, and splitting it left `that s` for a lexicon nobody would
        // write. Both the straight and the typographic mark, because a
        // transcriber picks either.
        .filter(|c| !matches!(c, '\'' | '\u{2019}'))
        .map(|c| {
            if c.is_alphabetic() || c.is_whitespace() {
                c.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    while words
        .first()
        .is_some_and(|w| LEADING_FILLER.contains(&w.as_str()))
    {
        words.remove(0);
    }
    // "thank you" is two words, so trailing filler is matched against the
    // tail of the phrase rather than the last word alone.
    let mut joined = words.join(" ");
    loop {
        let trimmed = TRAILING_FILLER
            .iter()
            .find_map(|f| joined.strip_suffix(&format!(" {f}")).map(str::to_string))
            .or_else(|| TRAILING_FILLER.contains(&joined.as_str()).then(String::new));
        match trimmed {
            Some(shorter) => joined = shorter,
            None => break,
        }
    }
    joined
}

/// How much of a draft is read out without being asked for.
///
/// 400 characters is roughly sixty-five words, or about twenty-five seconds
/// at an ordinary speaking rate. A calendar event is a fraction of it; a
/// letter is several times it. Past this the offer stops being a question and
/// becomes a monologue — and a listener cannot skim a monologue, which is the
/// property the whole spoken review depends on.
///
/// A longer draft is not refused: it is named, and the choice of hearing it
/// in full or leaving it for the screen is the owner's, spoken.
pub const SPOKEN_UNPROMPTED_CHARS: usize = 400;

/// Whether a staged item can be reviewed by ear at all.
///
/// A publish cannot: its reviewable object is a *rendered page*, which is why
/// `outbox show` leads with the bundle directory and the file to open rather
/// than with the arguments. Reading a path aloud is not reviewing a website.
/// That is a fact about the object, not a policy — so it is a `match` on the
/// kind with no configuration behind it.
pub fn speakable(kind: mecha_core::outbox::OutboxKind) -> bool {
    match kind {
        mecha_core::outbox::OutboxKind::Message => true,
        mecha_core::outbox::OutboxKind::Publish => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card the harness staged is never a run's draft: with an empty
    /// baseline — everything pending would otherwise count as new — it is
    /// still not offered, so `/review auto` can never release it unseen.
    #[test]
    fn review_offers_the_owners_mail_and_the_models_draft_but_no_harness_card() {
        use mecha_core::outbox::{OutboxKind, OutboxStore, Provenance};
        let root = mecha_core::testdir::TestDir::new("staged-since");
        let store = OutboxStore::open(root.as_path()).unwrap();
        let model = store
            .stage(
                "mail__mail_send",
                OutboxKind::Message,
                serde_json::json!({"to": "desk@example.edu"}),
                mecha_core::agent::Taint::default(),
                Provenance::default(),
            )
            .unwrap();
        let owner = store
            .stage_by_owner(
                "mail__mail_send",
                serde_json::json!({"to": "desk@example.edu", "body_markdown": "Friday works."}),
            )
            .unwrap();
        let harness = store
            .stage_by_harness(
                "mail__calendar_create_event",
                serde_json::json!({"title": "Lab meeting"}),
            )
            .unwrap();
        assert!(auto_releases(ReviewMode::Auto, &owner, true));
        assert!(auto_releases(ReviewMode::Auto, &model, true));
        let mut task = model.clone();
        task.task_mail = Some(mecha_core::outbox::TaskMail {
            work: None,
            task: "task".into(),
            server: "mail".into(),
        });
        assert!(
            !auto_releases(ReviewMode::Auto, &task, true),
            "a concurrent task needs its own release even when this chat finishes cleanly"
        );
        let mut items = store.items().unwrap();
        let mut future = owner.clone();
        future.id = "future".into();
        future.author = "future-author".into();
        items.push(future);
        let offered = staged_since(items, &std::collections::HashSet::new());
        let ids: Vec<&str> = offered.iter().map(|i| i.id.as_str()).collect();
        assert!(ids.contains(&owner.id.as_str()), "the owner's own mail");
        assert!(
            ids.contains(&model.id.as_str()),
            "the model's draft is the run's"
        );
        assert!(
            !ids.contains(&harness.id.as_str()),
            "the harness's card is nobody's run's"
        );
        assert!(!ids.contains(&"future"), "unknown authors stay out");
    }

    const MODES: [ReviewMode; 3] = [ReviewMode::Now, ReviewMode::Later, ReviewMode::Auto];

    /// The property the whole spoken review rests on: a sentence that
    /// *contains* an answer is not an answer. Every line here is a real thing
    /// a person says while a draft is on offer, and every one of them must
    /// reach the model as ordinary words rather than releasing anything.
    #[test]
    fn a_sentence_containing_yes_is_not_a_yes() {
        for said in [
            "yes but change the time first",
            "yes and also add one on Friday",
            "actually make it four o'clock",
            "who else is invited",
            "did you say yes",
            "send it to Thea instead",
            "no wait what did you put in the subject line",
            "ok so what about Thursday",
            // `but` must never become a connective: these two have no
            // residue beyond it, so they are the only lines here that would
            // release if it did (review of #228).
            "yes but send it",
            "go ahead but wait",
        ] {
            assert_eq!(
                parse_answer(said),
                SpokenAnswer::NotAnAnswer,
                "{said:?} must not be read as an answer"
            );
        }
    }

    /// The first real answer to a spoken offer (2026-09-13) was two list
    /// entries joined by "and". Equality against the list dropped it, the
    /// words went to the model, and the model told the owner to use the
    /// CLI. Every line here is a composition of things the list already
    /// accepts — natural accepts, not anyone's recorded words — and each
    /// must release.
    #[test]
    fn an_answer_composed_of_answers_is_an_answer() {
        for said in [
            "Go ahead and approve it.",
            "Yes, go ahead.",
            "Sure, send it.",
            "Yep, do it.",
            "Okay, go ahead and approve it.",
            "Yes please send it.",
            "Send it now.",
            "Approve it.",
            "Yeah send it",
            "Looks good, send it",
            "That's fine, send it",
            "That\u{2019}s right.",
            "I agree.",
            "Go for it.",
            "yes and then send it please",
        ] {
            assert_eq!(parse_answer(said), SpokenAnswer::Send, "{said:?}");
        }
        for said in [
            "No, leave it for now.",
            "Not right now, thanks.",
            "hold off then",
        ] {
            assert_eq!(parse_answer(said), SpokenAnswer::Later, "{said:?}");
        }
    }

    /// Two kinds in one breath is not an answer to either question. And
    /// connectives on their own answer nothing.
    #[test]
    fn a_mixed_answer_is_no_answer() {
        for said in [
            "yes later",
            "no send it",
            "yes no",
            "read it and send it",
            "and then",
            "now",
        ] {
            assert_eq!(parse_answer(said), SpokenAnswer::NotAnAnswer, "{said:?}");
        }
    }

    /// Every listed phrase must still mean what the list says. "do it
    /// later" was on `LATER_PHRASES` and parsed as nothing, because its
    /// second tiling (`do it` · `later`) was allowed to outvote it; nothing
    /// measured that until review. Composition too: an entry followed by a
    /// connective is still that entry.
    #[test]
    fn every_lexicon_entry_parses_as_its_own_kind() {
        for (entries, kind) in [
            (&SEND_PHRASES[..], SpokenAnswer::Send),
            (&LATER_PHRASES[..], SpokenAnswer::Later),
            (&READ_PHRASES[..], SpokenAnswer::ReadItOut),
        ] {
            for entry in entries {
                assert_eq!(parse_answer(entry), kind, "{entry:?}");
                // A *leading* connective: a trailing `then` is filler and
                // is stripped before `segment` sees it, which measured
                // nothing (found on review).
                assert_eq!(
                    parse_answer(&format!("just {entry}")),
                    kind,
                    "just {entry:?}"
                );
            }
        }
    }

    /// A sentence cut short at a joiner is not consent: the VAD endpoints on
    /// the pause in "Yes, and—" and the fragment is a span of nothing, so
    /// only the parser can refuse it. Found on review. Terminal connectives
    /// still end an answer, because they end sentences in speech.
    #[test]
    fn an_answer_cut_short_at_a_joiner_is_no_answer() {
        for said in [
            "yes and",
            "Okay, and then",
            "sure and",
            "yeah just",
            "no and",
            "later and",
        ] {
            assert_eq!(parse_answer(said), SpokenAnswer::NotAnAnswer, "{said:?}");
        }
        for said in [
            "send it now",
            "yes then",
            "yes please",
            "and yes",
            "just send it",
        ] {
            assert_eq!(parse_answer(said), SpokenAnswer::Send, "{said:?}");
        }
    }

    /// `normalise` and `voice::spoken_words` must split words identically,
    /// or the echo gate's normalised check — the one that closes the filler
    /// hole — compares words that cannot match. They drifted on the
    /// apostrophe once (this branch's first cut deleted it here and split
    /// on it there), and `"So, that's right."` off the speaker became a
    /// release. Checked on every entry and on its apostrophied spelling,
    /// because the contractions are exactly where the two can disagree.
    #[test]
    fn words_split_the_same_way_in_both_normalisations() {
        let all = SEND_PHRASES
            .iter()
            .chain(&LATER_PHRASES)
            .chain(&READ_PHRASES);
        for entry in all {
            for spelling in [
                entry.to_string(),
                entry.replace("thats", "that's"),
                entry.replace("thats", "that\u{2019}s"),
            ] {
                assert_eq!(
                    crate::voice::spoken_words(&normalise(&spelling)),
                    crate::voice::spoken_words(&spelling),
                    "{spelling:?}"
                );
            }
        }
    }

    /// The tiling argument needs the three lexicons disjoint and free of
    /// connectives — otherwise one word could tile as two kinds at once.
    #[test]
    fn the_lexicons_are_disjoint_and_no_connective_is_an_answer() {
        let all: Vec<&str> = SEND_PHRASES
            .iter()
            .chain(LATER_PHRASES.iter())
            .chain(READ_PHRASES.iter())
            .copied()
            .collect();
        for (i, a) in all.iter().enumerate() {
            assert!(!all[i + 1..].contains(a), "{a:?} appears in two lexicons");
            assert!(
                !CONNECTIVES.contains(a),
                "{a:?} is both an answer and a connective"
            );
            assert_eq!(*a, normalise(a), "{a:?} is not in normalised form");
        }
    }

    #[test]
    fn the_three_answers_parse_and_punctuation_is_the_transcribers_guess() {
        // Parakeet writes "Yes." or "Yes!" from identical audio.
        for yes in [
            "yes",
            "Yes.",
            "YES!",
            "  yeah  ",
            "yes please",
            "um do it",
            "Send it.",
        ] {
            assert_eq!(parse_answer(yes), SpokenAnswer::Send, "{yes:?}");
        }
        for later in [
            "later",
            "not now",
            "No.",
            "put it in the outbox",
            "skip it thanks",
        ] {
            assert_eq!(parse_answer(later), SpokenAnswer::Later, "{later:?}");
        }
        for read in ["read it", "Read it back.", "what does it say"] {
            assert_eq!(parse_answer(read), SpokenAnswer::ReadItOut, "{read:?}");
        }
        assert_eq!(parse_answer(""), SpokenAnswer::NotAnAnswer);
        assert_eq!(parse_answer("   "), SpokenAnswer::NotAnAnswer);
    }

    /// "No" parks the draft; it never throws one away. A spoken reject would
    /// need a reason — the record of the refusal, which the learning miner
    /// reads — and there is no way to speak one that is worth having.
    #[test]
    fn nothing_spoken_can_discard_a_draft() {
        for refusal in ["no", "not now", "later", "skip", "ignore it"] {
            assert_eq!(parse_answer(refusal), SpokenAnswer::Later, "{refusal:?}");
        }
    }

    /// A publish cannot be reviewed by ear at all: its reviewable object is a
    /// rendered page, and reading a path aloud is not reviewing a website.
    #[test]
    fn a_publish_is_never_speakable() {
        use mecha_core::outbox::OutboxKind;
        assert!(speakable(OutboxKind::Message));
        assert!(!speakable(OutboxKind::Publish));
    }

    /// The unprompted ceiling has to sit between the two cases it separates,
    /// or it is not separating them. A calendar event is well under; a letter
    /// is well over.
    #[test]
    fn the_spoken_ceiling_sits_between_an_event_and_a_letter() {
        use mecha_core::outbox::DraftView;
        use serde_json::json;
        let event = DraftView::of(&json!({
            "title": "Coffee with Thea",
            "when": "Thursday August 27, 3:00pm to 3:30pm",
            "account": "campus",
        }))
        .spoken(&[]);
        assert!(
            event.chars() < SPOKEN_UNPROMPTED_CHARS,
            "an event is read out without asking: {} chars",
            event.chars()
        );
        let letter = DraftView::of(&json!({
            "to": "dirk@example.org",
            "subject": "Re: R01 resubmission",
            "body_markdown": "Dear Dirk,\n\n".to_string() + &"word ".repeat(120),
        }))
        .spoken(&[]);
        assert!(
            letter.chars() > SPOKEN_UNPROMPTED_CHARS,
            "a letter is offered, not recited: {} chars",
            letter.chars()
        );
    }

    #[test]
    fn tainted_drafts_never_auto_release_whatever_the_mode() {
        for mode in MODES {
            assert!(
                !auto_releases_in_mode(mode, true, true),
                "{mode:?} must not release a tainted draft"
            );
        }
        assert!(auto_releases_in_mode(ReviewMode::Auto, false, true));
        assert!(!auto_releases_in_mode(ReviewMode::Now, false, true));
        assert!(!auto_releases_in_mode(ReviewMode::Later, false, true));
    }

    /// The rule the policy signature exists to carry (F1): an errored or
    /// early-stopped run releases nothing, in any mode, tainted or not. The
    /// old Slack encoding had no way to ask how the run ended, which is how
    /// `review auto` released an interrupted run's drafts.
    #[test]
    fn an_early_stopped_run_releases_nothing_in_any_mode() {
        for mode in MODES {
            for tainted in [true, false] {
                assert!(
                    !auto_releases_in_mode(mode, tainted, false),
                    "{mode:?}/tainted={tainted} must hold an early-stopped run's drafts"
                );
            }
        }
    }

    fn follow_up(taint: Option<mecha_core::agent::Taint>) -> mecha_core::followup::FollowUp {
        let now = chrono::Utc::now();
        mecha_core::followup::FollowUp {
            id: "20261122T090000-rule1234".into(),
            status: mecha_core::followup::PROPOSED.into(),
            what: "check whether the parcel arrived".into(),
            due_at: now + chrono::Duration::hours(3),
            session_id: "sess-a".into(),
            workspace: Some("/tmp/w".into()),
            taint,
            proposed_at: now,
            decided_at: None,
            workflow_id: None,
            reason: None,
            accepted_by: None,
        }
    }

    /// The job rule: auto on, a run that finished, a proposal still
    /// undecided. Outside content does not hold a proposal (the taint is
    /// carried onto the job instead), until auto has accepted its ceiling of
    /// such jobs from the conversation; a clean proposal is never held by
    /// that count.
    #[test]
    fn a_job_proposal_under_auto_is_accepted_whatever_it_read_up_to_the_ceiling() {
        use mecha_core::agent::Taint;
        use mecha_core::job_proposal::{self, JobProposal};
        let now = chrono::Utc::now();
        let job = |taint: Option<Taint>| JobProposal {
            id: "20261207T090000-rule5678".into(),
            status: job_proposal::PROPOSED.into(),
            check: None,
            name: "weekday-summary".into(),
            description: "A weekday summary".into(),
            prompt: "Summarise the board.".into(),
            schedule: "0 7 * * 1-5".parse().unwrap(),
            timezone: "UTC".into(),
            session_id: "sess-a".into(),
            taint,
            proposed_at: now,
            decided_at: None,
            job: None,
            reason: None,
            accepted_by: None,
        };
        let clean = job(Some(Taint::default()));
        assert!(auto_accepts_job(true, &clean, true, 0));
        assert!(!auto_accepts_job(false, &clean, true, 0), "auto off waits");
        assert!(
            !auto_accepts_job(true, &clean, false, 0),
            "an early stop waits"
        );
        let outside = job(Some(Taint {
            private: false,
            untrusted: true,
        }));
        let unknown = job(None);
        for read_outside in [&outside, &unknown] {
            assert!(auto_accepts_job(true, read_outside, true, 0));
            assert!(auto_accepts_job(
                true,
                read_outside,
                true,
                AUTO_JOBS_AFTER_OUTSIDE - 1
            ));
            assert!(
                !auto_accepts_job(true, read_outside, true, AUTO_JOBS_AFTER_OUTSIDE),
                "at the ceiling the next one waits"
            );
            assert!(!auto_accepts_job(false, read_outside, true, 0));
            assert!(!auto_accepts_job(true, read_outside, false, 0));
        }
        // The ceiling counts outside-content jobs and holds only those.
        assert!(auto_accepts_job(
            true,
            &clean,
            true,
            AUTO_JOBS_AFTER_OUTSIDE + 5
        ));
        let private = Taint {
            private: true,
            untrusted: false,
        };
        assert!(auto_accepts_job(
            true,
            &job(Some(private)),
            true,
            AUTO_JOBS_AFTER_OUTSIDE
        ));
        let mut decided = clean.clone();
        decided.status = job_proposal::REJECTED.into();
        assert!(!auto_accepts_job(true, &decided, true, 0));
    }

    /// F7's rule since 2026-12-07: auto on, from a run that finished, a
    /// proposal still undecided. What the conversation had read does not
    /// hold it: the follow-up wakes that same conversation.
    #[test]
    fn a_proposal_under_auto_is_accepted_whatever_its_conversation_read() {
        use mecha_core::agent::Taint;
        let clean = follow_up(Some(Taint::default()));
        assert!(auto_accepts(true, &clean, true));
        assert!(!auto_accepts(false, &clean, true), "auto off waits");
        assert!(!auto_accepts(true, &clean, false), "an early stop waits");
        let read_outside = follow_up(Some(Taint {
            private: true,
            untrusted: true,
        }));
        let unknown = follow_up(None);
        for f in [&read_outside, &unknown] {
            assert!(auto_accepts(true, f, true));
            assert!(!auto_accepts(false, f, true), "auto off waits");
            assert!(!auto_accepts(true, f, false), "an early stop waits");
        }
        let mut decided = follow_up(Some(Taint::default()));
        decided.status = mecha_core::followup::REJECTED.into();
        assert!(!auto_accepts(true, &decided, true), "decided once");
    }

    /// The drafts rule did not move with the proposals': a tainted draft
    /// never releases itself, under any mode.
    #[test]
    fn a_tainted_draft_still_never_releases_itself() {
        for mode in MODES {
            assert!(!auto_releases_in_mode(mode, true, true), "{mode:?}");
        }
        assert!(auto_releases_in_mode(ReviewMode::Auto, false, true));
    }

    #[test]
    fn the_mode_words_parse_exactly_and_typos_are_refused() {
        assert_eq!(ReviewMode::parse("now"), Some(ReviewMode::Now));
        assert_eq!(ReviewMode::parse("  LATER "), Some(ReviewMode::Later));
        assert_eq!(ReviewMode::parse("Auto"), Some(ReviewMode::Auto));
        for typo in ["always", "sometimes", "on", "", "auto now"] {
            assert_eq!(ReviewMode::parse(typo), None, "{typo:?}");
        }
        assert_eq!(ReviewMode::default(), ReviewMode::Now, "the safe direction");
    }

    #[test]
    fn every_mode_names_itself_and_what_it_does() {
        for mode in MODES {
            assert_eq!(ReviewMode::parse(mode.name()), Some(mode));
            assert!(!mode.describe().is_empty());
        }
        // The auto description carries both exclusions — it is the one line
        // a person reads before trusting the mode.
        let auto = ReviewMode::Auto.describe();
        assert!(auto.contains("tainted"), "{auto}");
        assert!(
            auto.contains("early-stopped") || auto.contains("errored"),
            "{auto}"
        );
    }
}
