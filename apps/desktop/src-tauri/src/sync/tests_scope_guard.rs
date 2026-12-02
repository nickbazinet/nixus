//! Architecture-fitness guard for HD-2: the scope variants are matched on in `sync/scope.rs`
//! and nowhere else under `sync/**`.
//!
//! The "one engine, two kinds of mailbox" claim only holds if the engine genuinely does not know
//! which mailbox it is serving. That is the kind of invariant no type signature expresses — a
//! `match` on the household arm added to `apply.rs`, `registry.rs` or `snapshot.rs` compiles
//! perfectly and is invisible in review, and the household behaviour it introduces would
//! immediately start drifting from the personal behaviour the convergence simulator covers.
//!
//! The rule for later stories is therefore: resolve the scope difference in `scope.rs` into a
//! value (a prefix root, a credential source, a pin claim, Story 36.7's registry overlay) and
//! let the rest of the engine consume it without asking.

use super::tests_port_boundary::all_rust_sources;

/// The sole file allowed to name a scope variant, and the directory the rule covers.
const SCOPE_OWNER: &str = "sync/scope.rs";

/// This file. Exempt because it is the ENFORCEMENT and not the engine: its needles, its failure
/// message and the bypass literals `the_needles_catch_an_alias_and_whitespace` drives all spell
/// the variants out, and a guard that fails on its own test data is a guard nobody can strengthen.
/// Nothing here compiles into a scope decision.
const GUARD_ITSELF: &str = "sync/tests_scope_guard.rs";

/// Assembled from parts so this guard does not match itself, and so a search for the variant
/// still lands on the implementation rather than on its enforcement.
///
/// The last three entries close the obvious ways around the first two: importing the variants by
/// name (a braced or glob import of the enum's own path) and then matching on the bare names, and
/// ALIASING the enum (`use ...::SyncScope as S;` then `S::Household`) — neither of which a needle
/// on the qualified path would see.
///
/// Every line is matched with its whitespace REMOVED, so `SyncScope :: Household` and a variant
/// split across two lines by rustfmt are the same needle as the plain form.
const VARIANT_PARTS: [[&str; 2]; 5] = [
    ["Sync", "Scope::Account"],
    ["Sync", "Scope::Household"],
    ["Sync", "Scope::{"],
    ["Sync", "Scope::*"],
    ["Sync", "Scopeas"],
];

/// What `scope.rs` must still contain for the needles above to be worth scanning for.
const DECLARATION_PARTS: [[&str; 2]; 1] = [["enum Sync", "Scope {"]];

#[test]
fn no_file_under_sync_except_scope_rs_matches_on_the_scope_variant() {
    let sources = all_rust_sources();
    let needles: Vec<String> = VARIANT_PARTS.iter().map(|parts| parts.concat()).collect();

    let mut offenders = Vec::new();
    let mut owner_declares_them = false;

    for (relative, path) in &sources {
        if !relative.starts_with("sync/") || relative == SCOPE_OWNER || relative == GUARD_ITSELF {
            continue;
        }

        let contents = std::fs::read_to_string(path).expect("source readable");
        // Whitespace-stripped, and the file is also scanned as ONE stripped string: a variant
        // rustfmt wrapped onto the next line is still a match on the scope variant.
        let whole: String = contents.chars().filter(|c| !c.is_whitespace()).collect();
        let wrapped: Vec<&String> = needles
            .iter()
            .filter(|needle| whole.contains(needle.as_str()))
            .collect();

        offenders.extend(
            contents
                .lines()
                .enumerate()
                .filter(|(_, line)| {
                    let stripped: String = line.chars().filter(|c| !c.is_whitespace()).collect();
                    needles.iter().any(|needle| stripped.contains(needle))
                })
                .map(|(index, line)| format!("{relative}:{}: {}", index + 1, line.trim())),
        );

        if !wrapped.is_empty() && offenders.iter().all(|found| !found.starts_with(relative)) {
            offenders.push(format!(
                "{relative}: a scope variant split across lines ({wrapped:?})"
            ));
        }
    }

    let declaration: Vec<String> = DECLARATION_PARTS
        .iter()
        .map(|parts| parts.concat())
        .collect();
    for (relative, path) in &sources {
        if relative != SCOPE_OWNER {
            continue;
        }
        let contents = std::fs::read_to_string(path).expect("source readable");
        owner_declares_them = declaration.iter().all(|needle| contents.contains(needle))
            && contents.contains("    Account {")
            && contents.contains("    Household {");
    }

    assert!(
        offenders.is_empty(),
        "HD-2: only {SCOPE_OWNER} may match on a scope variant, because every other part of the \
         engine has to stay scope-agnostic. Resolve the difference in {SCOPE_OWNER} into a value \
         these files consume instead:\n{}",
        offenders.join("\n")
    );

    assert!(
        owner_declares_them,
        "{SCOPE_OWNER} no longer declares the two scope variants, so this guard is scanning for \
         something that does not exist"
    );
}

/// The needles themselves, against the bypasses the 36.6 review found: an alias, inner
/// whitespace, and a line break. A guard is only worth what its needle catches.
#[test]
fn the_needles_catch_an_alias_and_whitespace() {
    let needles: Vec<String> = VARIANT_PARTS.iter().map(|parts| parts.concat()).collect();
    let matches = |source: &str| -> bool {
        let stripped: String = source.chars().filter(|c| !c.is_whitespace()).collect();
        needles.iter().any(|needle| stripped.contains(needle))
    };

    for bypass in [
        "use crate::sync::scope::SyncScope as S;",
        "            SyncScope :: Household { household_id } => 1,",
        "match scope { SyncScope::\n    Account { .. } => 1 }",
        "use super::scope::SyncScope::{Account, Household};",
        "use super::scope::SyncScope::*;",
    ] {
        assert!(matches(bypass), "the guard would not catch: {bypass}");
    }

    for innocent in [
        "let scope = SyncScope::household(id);",
        "fn registry(&self) -> ScopedRegistry",
        "use super::scope::{ScopedRegistry, SyncScope};",
    ] {
        assert!(
            !matches(innocent),
            "the guard must not fire on ordinary use: {innocent}"
        );
    }
}

/// Guards the walk itself: a guard that scans nothing passes forever.
#[test]
fn the_sync_module_is_actually_scanned() {
    let scanned = all_rust_sources()
        .into_iter()
        .filter(|(relative, _)| relative.starts_with("sync/"))
        .count();

    assert!(
        scanned > 30,
        "only {scanned} files were scanned under sync/; the walk is not finding the module"
    );
}
