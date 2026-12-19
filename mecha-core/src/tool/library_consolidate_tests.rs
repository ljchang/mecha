use super::super::{fold, Kept};
use super::*;
use std::sync::Mutex;

const SPANS: &str = "def spans(text, mark):\n    \"\"\"Where mark occurs in text.\"\"\"\n    found = []\n    at = text.find(mark)\n    while at >= 0:\n        found.append(at)\n        at = text.find(mark, at + 1)\n    return found";
const PAIR: &str = "def pair(text, a, b):\n    '''Both marks' places.'''\n    first = spans(text, a)\n    second = spans(text, b)\n    return first, second";

fn reply(helpers: &[&str]) -> String {
    format!(
        "Here they are.\n\n```python\n{}\n```\n",
        helpers.join("\n\n")
    )
}

/// Answers a proposal with a fixed reply, and a rewrite by what the
/// program says of itself: `# spans` is rewritten to call `spans`, `# pair`
/// to call `pair`, `# shadow` to redefine `spans`, and anything else comes
/// back as it was.
struct Scripted {
    proposal: String,
    second: Option<String>,
    asked: Mutex<Vec<String>>,
}

impl Scripted {
    fn proposing(helpers: &[&str]) -> Self {
        Scripted {
            proposal: reply(helpers),
            second: None,
            asked: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl Model for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }
    async fn ask(&self, system: &str, user: &str) -> Result<String> {
        if system == PROPOSE_SYSTEM {
            let mut asked = self.asked.lock().unwrap();
            asked.push(user.to_string());
            if asked.len() == 2 {
                if let Some(second) = &self.second {
                    return Ok(second.clone());
                }
            }
            return Ok(self.proposal.clone());
        }
        let program = fenced(user).unwrap();
        Ok(if program.contains("# spans") {
            format!("```python\n{program}\nprint(spans(text, 'x'))\n```")
        } else if program.contains("# pair") {
            format!("```python\n{program}\nprint(pair(text, 'x', 'y'))\n```")
        } else if program.contains("# shadow") {
            format!(
                "```python\ndef spans(a, b):\n    return []\n{program}\nprint(spans(1, 2))\n```"
            )
        } else if program.contains("# silent") {
            "I would leave it.".to_string()
        } else {
            format!("```python\n{program}\n```")
        })
    }
}

/// A rewrite reproduces unless its program says it will not, and only with
/// the helpers defined before it.
struct Replayed;

#[async_trait]
impl Check for Replayed {
    async fn reproduces(&self, program: &Program, source: &str) -> bool {
        assert!(source.contains("def spans(") && source.contains(&program.source));
        !program.source.contains("# changes")
    }
    async fn starts(&self, _: &Program, definitions: &str) -> bool {
        !definitions.contains("def totals(")
    }
}

fn program(session: &str, call: &str, origin: Origin, says: &str) -> Program {
    Program {
        session: session.into(),
        call: call.into(),
        origin,
        source: format!("text = 'x y'\n{says}"),
    }
}

/// Three tools offered, two of them reads.
fn host() -> Host {
    let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
    Host {
        offered: names(&["fs_read", "mail_search", "mail_send"]),
        reads: names(&["fs_read", "mail_search"]),
    }
}

#[test]
fn helpers_are_read_out_of_the_last_fenced_block() {
    let text = format!(
        "```python\ndef old(): pass\n```\nBetter:\n```py\nimport re\nLIMIT = 3\n@cache\n{SPANS}\n\n\n{PAIR}\n```\ndone"
    );
    let found = helpers(fenced(&text).unwrap());
    assert_eq!(
        found,
        vec![
            Helper {
                name: "spans".into(),
                source: SPANS.into()
            },
            Helper {
                name: "pair".into(),
                source: PAIR.into()
            }
        ]
    );
    assert_eq!(body(SPANS), (6, "Where mark occurs in text.".into()));
    assert_eq!(body(PAIR), (3, "Both marks' places.".into()));
    assert_eq!(fenced("no block here"), None);
    assert!(helpers("x = 1\nprint(x)").is_empty());
}

#[test]
fn a_helper_that_is_small_reaches_out_or_takes_a_name_is_not_tried() {
    let helper = |source: &str| helpers(source).remove(0);
    let none = BTreeSet::new();
    let refused = |source: &str| refuse(&helper(source), &host(), &none);
    assert_eq!(refused(SPANS), None);
    assert_eq!(
        refused("def total(d):\n    \"\"\"Sum.\"\"\"\n    # the whole of it\n    return sum(d.values())"),
        Some(Refused::Small)
    );
    // A helper may read as a program reads, and through nothing else.
    let read = "def read(path):\n    with open(path) as f:\n        return f.read()";
    assert_eq!(refused(read), None);
    assert_eq!(
        refused("def mailed(q):\n    hits = mail_search(query=q)\n    return hits"),
        None
    );
    assert_eq!(
        refused("def tell(to, q):\n    hits = mail_search(query=q)\n    return mail_send(to=to, body=hits)"),
        Some(Refused::Reaches("mail_send".into()))
    );
    assert_eq!(
        refused(
            "def judge(text):\n    said = llm_query('Is it kind?', text, 'bool')\n    return said"
        ),
        Some(Refused::Reaches("llm_query".into()))
    );
    // No library function lists the outside functions: its use would arm
    // the conversation from a program that names none of them.
    assert_eq!(
        refused("def named(prefix):\n    found = [h for h in helpers() if h.startswith(prefix)]\n    return found"),
        Some(Refused::Reaches("helpers".into()))
    );
    // Where no session had the file read, `open` has nothing to answer it.
    let mut mail_only = host();
    mail_only.reads.remove("fs_read");
    mail_only.offered.remove("fs_read");
    assert_eq!(
        refuse(&helper(read), &mail_only, &none),
        Some(Refused::Reaches("fs_read".into()))
    );
    assert_eq!(
        refused("def bump(n):\n    global count\n    count += n\n    return count"),
        Some(Refused::Reaches("global".into()))
    );
    // A name that only contains one of those words is its own name.
    assert_eq!(
        refused("def reopen(blueprint):\n    opened = blueprint.strip()\n    return opened"),
        None
    );
    assert_eq!(
        refuse(&helper(SPANS), &host(), &["spans".to_string()].into()),
        Some(Refused::NameTaken)
    );
    // A name every program already has, from Python or from the host,
    // would be rebound under code that did not know it was taken.
    for name in ["sum", "open", "len", "grep", "RuntimeError"] {
        assert_eq!(
            refused(&format!(
                "def {name}(rows, key):\n    total = rows.count(key)\n    return total"
            )),
            Some(Refused::NameTaken),
            "{name}"
        );
    }
}

#[test]
fn what_a_helper_reads_through_is_read_from_its_text() {
    let tools = |source: &str| reads(source, &host()).into_iter().collect::<Vec<_>>();
    assert!(tools(SPANS).is_empty());
    assert_eq!(tools("def a(p):\n    return fs_read(path=p)"), ["fs_read"]);
    assert_eq!(tools("def a(p):\n    return open(p).read()"), ["fs_read"]);
    assert_eq!(
        tools("def a(root):\n    import os\n    return [open(n).read() for n in os.listdir(root)]"),
        ["fs_list", "fs_read"]
    );
    assert_eq!(
        tools("def a(q):\n    return mail_search(query=q).count('x')"),
        ["mail_search"]
    );
    // Its own words are not a tool's: `reopen` and `fs_reader` name nothing.
    assert!(tools("def a(t):\n    fs_reader = reopen(t)\n    return fs_reader").is_empty());
}

/// A helper that reads is admitted as any other is, and says what it reads
/// through; so does a helper that only calls it.
#[tokio::test]
async fn a_helper_that_reads_is_admitted_with_the_tools_it_needs() {
    const READS: &str = "def spans(path, mark):\n    \"\"\"Where mark occurs in a file.\"\"\"\n    text = fs_read(path=path)\n    found = [at for at in range(len(text)) if text.startswith(mark, at)]\n    return found";
    let corpus = vec![
        program("s1", "c1", Origin::Clean, "# pair"),
        program("s2", "c1", Origin::Clean, "# pair"),
    ];
    let model = Scripted::proposing(&[READS, PAIR]);
    let round = round_again(&corpus, &Library::default(), &model).await;
    assert_eq!(round.report.admitted, ["spans", "pair"]);
    assert_eq!(round.report.outside, None);
    assert_eq!(model.asked.lock().unwrap().len(), 1);
    let read: BTreeSet<String> = ["fs_read".to_string()].into();
    assert_eq!(round.functions[0].tools, read);
    assert_eq!(round.functions[1].tools, read);
    // And a pure one carries none, so its record is as it was.
    let kept = serde_json::to_string(&Function::new(
        SPANS,
        BTreeSet::new(),
        &round.supports[0],
        "m",
    ))
    .unwrap();
    assert!(!kept.contains("tools"));
}

#[test]
fn a_call_and_a_definition_are_told_apart() {
    assert!(calls("x = spans (t, 'a')", "spans"));
    assert!(!calls("x = lifespans(t)\ny = spans", "spans"));
    for text in [
        "def spans(a):\n    pass",
        "    spans = 3",
        "import spans",
        "from lib import other, spans",
        "import re as spans",
    ] {
        assert!(defines(text, "spans"), "{text}");
    }
    assert!(!defines("if spans == 3:\n    y = spans(t, 'a')", "spans"));
}

/// The whole round: a helper is admitted on rewrites that reproduced for
/// programs in two sessions, takes its text from the first clean one, and
/// stands on every program the proposer read. What reproduced nothing, was
/// used once, or was never tried is not admitted.
/// A helper whose text cannot be defined is refused by name before the
/// rewrites, which then stand or fall on the helpers that can be.
#[tokio::test]
async fn a_helper_that_cannot_be_defined_is_refused_and_fails_no_rewrite() {
    let corpus = vec![
        program("s1", "c1", Origin::Clean, "# spans"),
        program("s2", "c1", Origin::Clean, "# spans"),
        program("s2", "c2", Origin::Clean, "# spans"),
    ];
    // Read as text, the `def` ends at the bracket in the first column.
    let cut = "def totals(rows):\n    width = len(rows[0])\n    return [\n        sum(r[i] for r in rows) for i in range(width)\n]";
    let model = Scripted::proposing(&[SPANS, cut]);
    let round = round(
        &corpus,
        &Library::default(),
        &model,
        &Replayed,
        &host(),
        &Limits::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        round.report.refused,
        vec![("totals".to_string(), Refused::DoesNotStart)]
    );
    let r = &round.report;
    assert_eq!((r.stood, r.changed), (3, 0));
    assert_eq!(round.report.admitted, ["spans"]);
}

#[tokio::test]
async fn a_round_admits_what_replay_and_two_sessions_bear_out() {
    let corpus = vec![
        program("s0", "c1", Origin::Untrusted, "# spans"),
        program("s1", "c1", Origin::Clean, "# spans"),
        program("s2", "c1", Origin::Clean, "# pair"),
        program("s1", "c2", Origin::Clean, "# spans # changes"),
        program("s2", "c2", Origin::Clean, "print(text)"),
        program("s2", "c3", Origin::Clean, "# shadow"),
        program("s2", "c4", Origin::Clean, "# silent"),
    ];
    let model = Scripted::proposing(&[
        SPANS,
        PAIR,
        "def tiny(x):\n    return x + 1",
        "def show(x):\n    print(x)\n    return x",
    ]);
    let library = Library::default();
    let round = round(
        &corpus,
        &library,
        &model,
        &Replayed,
        &host(),
        &Limits::default(),
    )
    .await
    .unwrap();
    // The clean prompt is unchanged. Only the second pass sees all seven.
    let asked = model.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].matches("# --- program").count(), 7);
    assert_eq!(asked[0].matches("# --- program").count(), 6);
    assert_eq!(round.report.shown, 13);
    assert_eq!(
        round.report.refused,
        vec![
            ("tiny".to_string(), Refused::Small),
            ("show".to_string(), Refused::Reaches("print".into())),
            ("spans".to_string(), Refused::NameTaken),
            ("pair".to_string(), Refused::NameTaken),
            ("tiny".to_string(), Refused::Small),
            ("show".to_string(), Refused::Reaches("print".into()))
        ]
    );
    let r = &round.report;
    assert_eq!((r.proposed, r.rewrites, r.stood, r.changed), (8, 7, 3, 1));
    assert_eq!((r.no_program, r.no_call, r.redefined), (1, 1, 1));
    assert_eq!(r.tried.len(), 2);
    // `pair` reproduced for one program: not enough. `spans` is reached by
    // three, `pair`'s among them.
    assert_eq!(r.admitted, ["spans"]);
    assert_eq!(r.unsupported, ["pair"]);
    assert_eq!(round.functions.len(), 1);
    let spans = &round.functions[0];
    assert_eq!(spans.source, SPANS);
    assert_eq!(spans.id, function_id(SPANS, &BTreeSet::new()));
    // The untrusted session came first and supplies nothing.
    assert_eq!((spans.session.as_str(), spans.call.as_str()), ("s1", "c1"));
    assert_eq!(spans.proposer, "scripted");
    assert_eq!(spans.shown.len(), 6);
    assert!(!spans.shown.contains("s0:c1"));
    assert_eq!(round.shown.len(), 7);
    let supported: Vec<(&str, Origin)> = round
        .supports
        .iter()
        .map(|s| (s.session.as_str(), s.origin))
        .collect();
    assert_eq!(
        supported,
        [
            ("s0", Origin::Untrusted),
            ("s1", Origin::Clean),
            ("s2", Origin::Clean)
        ]
    );
    assert!(round.supports.iter().all(|s| s.function == spans.id));
    assert_eq!(
        round.names,
        vec![Name {
            function: spans.id.clone(),
            name: "spans".into(),
            gloss: "Where mark occurs in text.".into()
        }]
    );
    let snapshot = round.snapshot.clone().unwrap();
    assert_eq!((snapshot.n, snapshot.previous), (1, None));
    assert_eq!(snapshot.functions, [spans.id.clone()].into());

    // What the round leaves folds to a library that offers it.
    let kept = Kept {
        supports: round.supports.clone(),
        shown: round.shown.clone(),
        functions: round.functions.clone(),
        names: round.names.clone(),
        snapshots: vec![snapshot],
        ..Kept::default()
    };
    let library = fold(kept.clone());
    assert_eq!((library.refused, library.on_offer().len()), (0, 1));
    assert_eq!(library.entries[0].sessions(), 3);

    // The next round: the name is taken, `pair` now stands on a function
    // on offer and still has one program, and the function on offer gains
    // the supports of the rewrites that stood. Nothing admitted, so no
    // snapshot.
    let again = Scripted::proposing(&[SPANS, PAIR]);
    let next = round_again(&corpus, &library, &again).await;
    assert_eq!(
        next.report.refused,
        vec![
            ("spans".to_string(), Refused::NameTaken),
            ("spans".to_string(), Refused::NameTaken),
            ("pair".to_string(), Refused::NameTaken)
        ]
    );
    assert_eq!(next.report.unsupported, ["pair"]);
    assert!(next.functions.is_empty() && next.snapshot.is_none());
    assert_eq!(next.supports.len(), 3);
    assert!(again.asked.lock().unwrap()[0].contains("These helpers already exist"));

    // With a second program that calls `pair` in another session, `pair`
    // is admitted as a function that calls `spans`, and the snapshot holds
    // both.
    let mut more = corpus.clone();
    more.push(program("s1", "c9", Origin::Clean, "# pair"));
    let both = round_again(&more, &library, &Scripted::proposing(&[PAIR])).await;
    assert_eq!(both.report.admitted, ["pair"]);
    let pair = &both.functions[0];
    assert_eq!(pair.calls, [spans.id.clone()].into());
    assert_eq!(pair.id, function_id(PAIR, &pair.calls));
    let snapshot = both.snapshot.unwrap();
    assert_eq!((snapshot.n, snapshot.previous), (2, Some(1)));
    assert_eq!(snapshot.functions.len(), 2);
}

async fn round_again(corpus: &[Program], library: &Library, model: &Scripted) -> Round {
    round(
        corpus,
        library,
        model,
        &Replayed,
        &host(),
        &Limits::default(),
    )
    .await
    .unwrap()
}

/// Only a clean supplier can support a proposal from the clean pass.
#[tokio::test]
async fn the_clean_pass_still_needs_two_sessions_and_a_clean_supplier() {
    let model = Scripted::proposing(&[SPANS]);
    let one_session = vec![
        program("s1", "c1", Origin::Clean, "# spans"),
        program("s1", "c2", Origin::Clean, "# spans"),
    ];
    let round = round_again(&one_session, &Library::default(), &model).await;
    assert_eq!(round.report.unsupported, ["spans"]);
    assert!(round.functions.is_empty() && round.supports.is_empty() && round.snapshot.is_none());

    // The proposer read two clean programs that do not use the helper; the
    // programs that do are from sessions that held outside content.
    let unclean = vec![
        program("s1", "c1", Origin::Clean, "print(1)"),
        program("s2", "c1", Origin::Clean, "print(2)"),
        program("s3", "c1", Origin::Untrusted, "# spans"),
        program("s4", "c1", Origin::Untrusted, "# spans"),
    ];
    let round = round_again(&unclean, &Library::default(), &model).await;
    assert_eq!((round.report.stood, round.report.admitted.len()), (2, 0));
    assert!(round.functions.is_empty() && round.snapshot.is_none());

    let before = model.asked.lock().unwrap().len();
    let lone = vec![
        program("s1", "c1", Origin::Clean, "# spans"),
        program("s3", "c1", Origin::Untrusted, "# spans"),
    ];
    let round = round_again(&lone, &Library::default(), &model).await;
    assert_eq!((round.report.shown, round.report.rewrites), (2, 2));
    assert!(round.report.clean.is_none() && round.functions.is_empty());
    assert_eq!(model.asked.lock().unwrap().len(), before + 1);
}

/// Two helpers that call each other have no id and are not tried.
#[tokio::test]
async fn helpers_in_a_circle_are_refused() {
    let ping = "def ping(n):\n    if n <= 0:\n        return 0\n    return pong(n - 1)";
    let pong = "def pong(n):\n    if n <= 0:\n        return 1\n    return ping(n - 1)";
    let corpus = vec![
        program("s1", "c1", Origin::Clean, "print(1)"),
        program("s2", "c1", Origin::Clean, "print(2)"),
    ];
    let round = round_again(
        &corpus,
        &Library::default(),
        &Scripted::proposing(&[ping, pong]),
    )
    .await;
    assert_eq!(
        round.report.refused,
        vec![
            ("ping".to_string(), Refused::Circular),
            ("pong".to_string(), Refused::Circular)
        ]
    );
    assert_eq!(round.report.rewrites, 0);
}

#[test]
fn a_sample_takes_a_session_at_a_time_and_moves_with_the_turn() {
    let corpus: Vec<Program> = [("a", 5), ("b", 1), ("c", 2)]
        .into_iter()
        .flat_map(|(session, n)| {
            (0..n).map(move |i| program(session, &format!("c{i}"), Origin::Clean, ""))
        })
        .chain([program("z", "c0", Origin::Untrusted, "")])
        .collect();
    let keys = |limit, turn| -> Vec<String> {
        sample(&corpus, limit, turn, true)
            .iter()
            .map(|p| p.key())
            .collect()
    };
    assert_eq!(keys(4, 0), ["a:c0", "b:c0", "c:c0", "a:c1"]);
    assert_eq!(keys(4, 1), ["b:c0", "c:c0", "a:c0", "c:c1"]);
    assert_eq!(keys(3, 3), ["a:c1", "b:c0", "c:c1"]);
    assert_eq!(keys(99, 0).len(), 8);
    assert!(keys(99, 3).iter().all(|k| !k.starts_with("z:")));
    assert_eq!(sample(&corpus, 99, 0, false).len(), 9);
}

#[tokio::test]
async fn tier_outside_needs_three_sessions_and_uses_corpus_order() {
    let mut corpus = vec![
        program("z", "c1", Origin::Untrusted, "# spans"),
        program("a", "c1", Origin::Untrusted, "# spans"),
        program("a", "c2", Origin::Untrusted, "# spans"),
        program("b", "c1", Origin::Untrusted, "# spans # changes"),
    ];
    let model = Scripted::proposing(&[SPANS]);
    let two = round_again(&corpus, &Library::default(), &model).await;
    assert_eq!(model.asked.lock().unwrap().len(), 1);
    assert!(two.functions.is_empty());
    assert_eq!(two.report.clean, None);
    assert_eq!(
        two.report.outside,
        Some(Counts {
            proposed: 1,
            tried: 1,
            admitted: 0
        })
    );
    corpus.push(program("b", "c2", Origin::Untrusted, "# spans"));
    let three = round_again(&corpus, &Library::default(), &model).await;
    assert_eq!(three.report.admitted, ["spans"]);
    assert_eq!(three.functions[0].session, "z");
    assert_eq!(three.functions[0].shown.len(), corpus.len());
    assert!(three.shown.iter().all(|s| s.origin == Origin::Untrusted));
    let limits = Limits {
        programs: 5,
        ..Default::default()
    };
    let short = round(
        &corpus,
        &Library::default(),
        &model,
        &Replayed,
        &host(),
        &limits,
    )
    .await
    .unwrap();
    assert_eq!((short.report.stood, short.report.changed), (4, 1));
    assert!(short.functions.is_empty());
}

#[tokio::test]
async fn tier_passes_share_names_and_replay_but_keep_their_own_evidence() {
    let corpus = [
        program("a", "c1", Origin::Clean, "# pair"),
        program("b", "c1", Origin::Clean, "# pair"),
        program("c", "c1", Origin::Untrusted, "# pair"),
    ];
    let mut model = Scripted::proposing(&[SPANS]);
    model.second = Some(reply(&[SPANS, PAIR]));
    let limits = Limits {
        shown: 2,
        ..Default::default()
    };
    let result = round(
        &corpus,
        &Library::default(),
        &model,
        &Replayed,
        &host(),
        &limits,
    )
    .await
    .unwrap();
    let report = result.report;
    assert_eq!(
        report.clean,
        Some(Counts {
            proposed: 1,
            tried: 1,
            admitted: 1
        })
    );
    assert_eq!(
        report.outside,
        Some(Counts {
            proposed: 2,
            tried: 1,
            admitted: 1
        })
    );
    assert_eq!(report.refused, [("spans".to_string(), Refused::NameTaken)]);
    assert_eq!(report.rewrites, 3);
    assert_eq!(result.shown.len(), 3);
    let library = fold(Kept {
        shown: result.shown,
        supports: result.supports,
        functions: result.functions,
        snapshots: vec![result.snapshot.unwrap()],
        ..Default::default()
    });
    assert_eq!(library.on_offer().len(), 2);
    let clean = &library.entries[0];
    let outside = &library.entries[1];
    assert_eq!(clean.tier, Tier::Clean);
    assert_eq!(outside.tier, Tier::Outside);
    assert_eq!(outside.function.session, "a");
    assert!(!clean.function.shown.contains("c:c1"));
    assert!(outside.function.shown.contains("c:c1"));
    assert!(outside.function.calls.contains(&clean.function.id));
    let again = Scripted::proposing(&[]);
    round_again(&corpus, &library, &again).await;
    let asked = again.asked.lock().unwrap();
    assert!(asked[0].contains(SPANS) && !asked[0].contains(PAIR));
    assert!(asked[1].contains(PAIR));
}

#[tokio::test]
async fn tier_empty_passes_have_no_counts_or_model_calls() {
    let model = Scripted::proposing(&[SPANS]);
    let result = round_again(&[], &Library::default(), &model).await;
    assert_eq!((result.report.clean, result.report.outside), (None, None));
    assert!(model.asked.lock().unwrap().is_empty());
}
