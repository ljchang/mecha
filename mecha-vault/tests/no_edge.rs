//! No edge between the vault's crate and the agent's, in either direction
//! (docs/VAULT-DESIGN.md §3). The rule is checkable in `Cargo.toml`, and
//! this is the check: a convenient import in either direction fails here
//! and not in a review.

use std::path::Path;

/// The names a manifest depends on: the key of every line in a
/// dependency table, of any flavour and for any target.
fn dependencies(manifest: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(manifest)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", manifest.display()));
    let mut names = Vec::new();
    let mut in_deps = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(table) = line.strip_prefix('[') {
            let table = table.trim_end_matches(']');
            // `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]`,
            // `[target.….dependencies]`, and `[dependencies.<name>]`.
            let mut parts = table.rsplitn(2, "dependencies");
            let after = parts.next().unwrap_or_default();
            in_deps = table.contains("dependencies") && after.is_empty();
            if table.contains("dependencies.") {
                names.push(after.trim_start_matches('.').to_string());
            }
            continue;
        }
        if in_deps && !line.starts_with('#') {
            if let Some((key, _)) = line.split_once('=') {
                // `name.workspace = true` is a dependency on `name`.
                let name = key.trim().split('.').next().unwrap_or_default();
                names.push(name.trim_matches('"').to_string());
            }
        }
    }
    names
}

fn workspace() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crate sits in the workspace")
}

#[test]
fn the_vault_depends_on_nothing_of_the_agents() {
    let deps = dependencies(&workspace().join("mecha-vault/Cargo.toml"));
    assert!(
        deps.contains(&"ring".to_string()),
        "the parser read nothing: {deps:?}"
    );
    for agent in ["mecha-core", "mecha-cli", "mecha-mail", "mecha-slack"] {
        assert!(
            !deps.iter().any(|d| d == agent),
            "mecha-vault depends on {agent}; it must not (docs/VAULT-DESIGN.md §3)"
        );
    }
}

#[test]
fn the_agent_does_not_depend_on_the_vault() {
    for agent in ["mecha-core", "mecha-cli", "mecha-mail", "mecha-slack"] {
        let deps = dependencies(&workspace().join(agent).join("Cargo.toml"));
        assert!(
            deps.iter().any(|d| d == "serde" || d == "anyhow"),
            "the parser read nothing from {agent}: {deps:?}"
        );
        assert!(
            !deps.iter().any(|d| d == "mecha-vault"),
            "{agent} depends on mecha-vault, which would put the code that opens a secret \
             in the agent's address space (docs/VAULT-DESIGN.md §3)"
        );
    }
}

/// The parser above is the whole of the check, so it is shown reading
/// each shape of table that could hold the edge.
#[test]
fn the_parser_sees_every_kind_of_dependency_table() {
    let dir = std::env::temp_dir().join(format!("mecha-vault-no-edge-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = dir.join("Cargo.toml");
    std::fs::write(
        &manifest,
        r#"
[package]
name = "x"
version = "1"

[dependencies]
plain = "1"
dotted.workspace = true
# commented = "1"
"quoted" = { version = "1" }

[dev-dependencies]
dev = "1"

[build-dependencies]
build = "1"

[target.'cfg(unix)'.dependencies]
targeted = "1"

[dependencies.tabled]
version = "1"

[features]
not-a-dep = []
"#,
    )
    .unwrap();
    let deps = dependencies(&manifest);
    std::fs::remove_dir_all(&dir).unwrap();
    for want in [
        "plain", "dotted", "quoted", "dev", "build", "targeted", "tabled",
    ] {
        assert!(deps.iter().any(|d| d == want), "missed {want}: {deps:?}");
    }
    for not in ["commented", "not-a-dep", "name", "version"] {
        assert!(!deps.iter().any(|d| d == not), "took {not}: {deps:?}");
    }
}
