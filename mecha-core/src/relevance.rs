//! Whether an earlier record bears on what is asked, for a hand-over nobody
//! asked for.
//!
//! The harness searches earlier work by itself in two places: before a web
//! chat's turn and after its calls (`tool::spans`), and before a fresh board
//! task (`memory_session`). A model that searches picks its words and can
//! set a poor result aside. A hand-over it did not ask for is read as bearing
//! on the work, and marks the conversation private, so a poor one costs more
//! than none.
//!
//! **A record bears on a question when it shares at least two uncommon words
//! with it.** Nearness by meaning cannot carry this alone: two requests of one
//! form are near whatever each is about. Neither can one word: a
//! single shared one is as often chance.
//!
//! **Uncommon is counted over conversations, not over records.** A long
//! conversation says its own subject's words in every record, so counted by
//! the record they read as common, and the one earlier conversation about the
//! subject was the one that could not be found (2026-12-24).
//!
//! Each store compares words as it holds them: the task store by their stems,
//! the chat index by the forms written. A store with a handful of
//! conversations has no common words (`FEW`), and next to nothing to hand
//! over.
//!
//! **In the task store a record that holds every word asked bears on it too**,
//! however common the words. A task done again names itself in each earlier
//! run, so by the fifth its own words were common and its own history was
//! what it was refused (2026-12-25). Chat has no such rule: a greeting holds
//! every word of a greeting.
//!
//! The cost is a question with one telling word in it, which is handed
//! nothing.

use std::collections::{BTreeMap, BTreeSet};

/// A word is uncommon when at most one conversation in this many holds it.
const ONE_IN: usize = 20;
/// And in a store too small for that share to mean anything, when at most
/// this many do.
const FEW: usize = 3;
/// How many uncommon words must be shared.
pub const SHARED: usize = 2;

/// Whether a word held in `holding` of `conversations` is uncommon.
pub fn uncommon(holding: usize, conversations: usize) -> bool {
    holding <= FEW.max(conversations.div_ceil(ONE_IN))
}

/// Whether a word can tell one subject from another at all: not a number,
/// which a date or a file name shares with anything, and not a word of one
/// or two letters.
pub fn telling(word: &str) -> bool {
    word.chars().count() > 2 && !word.chars().all(|c| c.is_ascii_digit())
}

/// The words of `asked` that are uncommon among `records`, each given as the
/// conversation it is from and the words it holds.
pub fn uncommon_words<'a>(
    asked: &BTreeSet<String>,
    records: impl Iterator<Item = (&'a str, &'a BTreeSet<String>)>,
) -> BTreeSet<String> {
    let asked: Vec<&String> = asked.iter().filter(|w| telling(w)).collect();
    let mut conversations: BTreeMap<&str, BTreeSet<&String>> = BTreeMap::new();
    for (conversation, held) in records {
        let said = conversations.entry(conversation).or_default();
        said.extend(asked.iter().filter(|w| held.contains(**w)));
    }
    asked
        .into_iter()
        .filter(|w| {
            let holding = conversations.values().filter(|s| s.contains(w)).count();
            uncommon(holding, conversations.len())
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(text: &str) -> BTreeSet<String> {
        text.split(' ').map(str::to_string).collect()
    }

    fn words(asked: &str, records: &[(String, BTreeSet<String>)]) -> BTreeSet<String> {
        uncommon_words(&set(asked), records.iter().map(|(c, w)| (c.as_str(), w)))
    }

    #[test]
    fn a_word_most_conversations_hold_tells_nothing() {
        let mut records: Vec<_> = (0..100)
            .map(|n| (format!("c{n}"), set("please check harbour")))
            .collect();
        records.push(("last".into(), set("check harbour crane permit")));
        assert_eq!(
            words("check harbour crane permit 2026 of", &records),
            set("crane permit")
        );
    }

    /// One conversation that says a word in every record is one that holds it.
    #[test]
    fn a_long_conversation_does_not_make_its_own_subject_common() {
        let mut records: Vec<_> = (0..100)
            .map(|n| (format!("c{n}"), set("please check harbour")))
            .collect();
        records.extend((0..400).map(|_| ("long".to_string(), set("crane permit"))));
        assert_eq!(words("crane permit harbour", &records), set("crane permit"));
    }

    #[test]
    fn a_small_store_still_has_uncommon_words() {
        assert!(uncommon(3, 5));
        assert!(!uncommon(4, 5));
        assert!(uncommon(20, 400));
        assert!(!uncommon(21, 400));
    }
}
