//! Whether an earlier record bears on what is asked, for a hand-over nobody
//! asked for.
//!
//! Web chats and board runs search earlier work through `tool::spans`.
//! A model that searches picks its words and can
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
//! The index compares words as written. A store with a handful of
//! conversations has no common words (`FEW`). Work notes also have a
//! topic and board identity, whose rules live in `tool::spans`.
//!
//! The cost is a question with one telling word in it, which is handed
//! nothing.

use std::collections::{BTreeMap, BTreeSet};

/// A word is uncommon when at most one conversation in this many holds it.
const ONE_IN: usize = 20;
/// The same for an attempt the owner judged. There are few of them, each
/// matched by whole asks that must also be near in meaning, so a word may be
/// a little more common. Over 236 earlier web messages and 11 attempts, one
/// in 20 matched nothing; one in 10 matched three pairs, all of them related;
/// at one in 6 the unrelated began (2026-12-28).
const ONE_IN_FOR_ATTEMPTS: usize = 10;
/// And in a store too small for that share to mean anything, when at most
/// this many do.
const FEW: usize = 3;
/// How many uncommon words must be shared.
pub const SHARED: usize = 2;

/// Whether a word held in `holding` of `conversations` is uncommon.
pub fn uncommon(holding: usize, conversations: usize) -> bool {
    at_most(ONE_IN, holding, conversations)
}

fn at_most(one_in: usize, holding: usize, conversations: usize) -> bool {
    holding <= FEW.max(conversations.div_ceil(one_in))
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
    words_under(ONE_IN, asked, records)
}

/// [`uncommon_words`], for matching an attempt the owner judged.
pub fn uncommon_for_attempts<'a>(
    asked: &BTreeSet<String>,
    records: impl Iterator<Item = (&'a str, &'a BTreeSet<String>)>,
) -> BTreeSet<String> {
    words_under(ONE_IN_FOR_ATTEMPTS, asked, records)
}

fn words_under<'a>(
    one_in: usize,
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
            at_most(one_in, holding, conversations.len())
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
    fn an_attempts_words_may_be_a_little_more_common() {
        let mut records: Vec<_> = (0..92)
            .map(|n| (format!("c{n}"), set("please check")))
            .collect();
        records.extend((0..8).map(|n| (format!("r{n}"), set("receipt dinner"))));
        assert!(words("receipt dinner", &records).is_empty());
        let asked = set("check receipt dinner");
        let of = records.iter().map(|(c, w)| (c.as_str(), w));
        assert_eq!(uncommon_for_attempts(&asked, of), set("receipt dinner"));
    }

    #[test]
    fn a_small_store_still_has_uncommon_words() {
        assert!(uncommon(3, 5));
        assert!(!uncommon(4, 5));
        assert!(uncommon(20, 400));
        assert!(!uncommon(21, 400));
    }
}
