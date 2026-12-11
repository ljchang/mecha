//! The `full suite` check in `ci.yml` is what keeps a pull request whose
//! slow jobs were skipped from showing green, and it can only do that for
//! the jobs it waits on. So the jobs gated on `scope`'s `full` output and
//! the jobs `full-suite` needs are held to the same set: a slow job added
//! with the gate and left out of the list would be skipped, report as
//! success, and be read by nothing.

use std::collections::BTreeSet;
use std::path::Path;

/// Each job of the workflow as (id, its text), split on the two-space keys
/// under `jobs:`.
fn jobs(workflow: &str) -> Vec<(String, String)> {
    let body = workflow
        .split_once("\njobs:\n")
        .expect("ci.yml has a jobs: table")
        .1;
    let mut out: Vec<(String, String)> = Vec::new();
    for line in body.lines() {
        let key = line
            .strip_prefix("  ")
            .filter(|rest| !rest.starts_with([' ', '#']))
            .and_then(|rest| rest.strip_suffix(':'));
        match (key, out.last_mut()) {
            (Some(id), _) => out.push((id.to_string(), String::new())),
            (None, Some((_, text))) => {
                text.push_str(line);
                text.push('\n');
            }
            (None, None) => {}
        }
    }
    out
}

#[test]
fn the_full_suite_check_waits_on_every_job_the_label_gates() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.github/workflows/ci.yml");
    let ci = std::fs::read_to_string(&path).expect("reading ci.yml");
    let jobs = jobs(&ci);

    // A job is gated when its own `if:` line asks `full`.
    let gated: BTreeSet<&str> = jobs
        .iter()
        .filter(|(_, text)| {
            text.lines()
                .any(|l| l.starts_with("    if:") && l.contains("needs.scope.outputs.full"))
        })
        .map(|(id, _)| id.as_str())
        .collect();
    assert!(
        gated.contains("test") && gated.len() >= 5,
        "the gated jobs were not found, so the comparison below would be vacuous: {gated:?}"
    );

    let (_, suite) = jobs
        .iter()
        .find(|(id, _)| id == "full-suite")
        .expect("ci.yml has a full-suite job");
    let needs = suite
        .lines()
        .find_map(|l| l.trim().strip_prefix("needs: ["))
        .and_then(|l| l.strip_suffix(']'))
        .expect("full-suite lists its needs on one line");
    let needed: BTreeSet<&str> = needs
        .split(',')
        .map(str::trim)
        .filter(|id| *id != "scope")
        .collect();

    assert_eq!(
        gated, needed,
        "the jobs gated on `full` and the jobs `full-suite` waits on have drifted apart"
    );
}
