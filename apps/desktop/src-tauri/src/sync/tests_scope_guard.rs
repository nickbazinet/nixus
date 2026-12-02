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

/// Assembled from parts so this guard does not match itself, and so a search for the variant
/// still lands on the implementation rather than on its enforcement.
///
/// The last two entries close the obvious way around the first two: importing the variants by
/// name (a braced or glob import of the enum's own path) and then matching on the bare names,
/// which no needle on the qualified path would see.
const VARIANT_PARTS: [[&str; 2]; 4] = [
    ["Sync", "Scope::Account"],
    ["Sync", "Scope::Household"],
    ["Sync", "Scope::{"],
    ["Sync", "Scope::*"],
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
        if !relative.starts_with("sync/") || relative == SCOPE_OWNER {
            continue;
        }

        let contents = std::fs::read_to_string(path).expect("source readable");
        offenders.extend(
            contents
                .lines()
                .enumerate()
                .filter(|(_, line)| needles.iter().any(|needle| line.contains(needle)))
                .map(|(index, line)| format!("{relative}:{}: {}", index + 1, line.trim())),
        );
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
