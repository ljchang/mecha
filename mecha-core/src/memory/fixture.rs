//! Shared test identities for synthetic evidence.
use super::*;
use std::collections::BTreeSet;

pub fn access() -> Access {
    Access {
        domain: "synthetic-demo".into(),
        scopes: demo_scopes(),
    }
}

fn demo_scopes() -> BTreeSet<String> {
    ["fixture-mail".into()].into_iter().collect()
}
pub fn source_key(id: &str) -> SourceKey {
    SourceKey {
        connector: "fixture".into(),
        account: "synthetic".into(),
        id: id.into(),
    }
}
