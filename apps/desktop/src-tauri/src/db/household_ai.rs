//! What the assistant may read about the household, and the names it may use (Story 40.3).
//!
//! Two reads, both against the OPEN dataset's connection and nothing else (HD-11, AD-6): a chat
//! turn in household view answers from the household file plus the contribution cache that file
//! holds, and never opens the member's personal ledger — one open dataset is the rule the whole
//! household feature rests on, and an assistant that could reach a second one would make the
//! "nothing private crosses" promise unverifiable.
//!
//! WHY the display names live in `config` and not in the cache table. `household_contribution_cache`
//! is a copy of OBJECTS (38.3) keyed by `member_sub`; a name is a fact the SERVICE owns (HD-4) and
//! it changes without any projection changing. Keeping it beside the cache rather than in it means
//! a renamed member re-labels every row at once, and `config` is already replaced whole and already
//! wiped with the dataset (the same reasoning `db::sync_roster` records for its own map).
//!
//! WHY it is not in `db::config::LOCAL_ONLY_KEYS`. The key is written only by the household view's
//! refresh, so it exists only in a household dataset, and HD-7's household `config` allow-list is
//! `["onboarding_completed"]` — default deny. It therefore cannot travel and is emptied from a
//! household snapshot by `db::snapshot_strip`, with no deny-list entry to keep in step.

use std::collections::BTreeMap;

use rusqlite::{params, Connection};

use crate::db::household::{cached_contributions, CachedContribution};
use crate::error::AppError;

/// Where this dataset remembers `member_sub -> display name`. Spelled once.
pub const MEMBER_NAMES_KEY: &str = "household_member_names";

/// What an item whose owner this computer cannot name yet is labelled with.
///
/// FR-44: a member is named by DISPLAY NAME or not at all. The subject is an identifier, never a
/// label, so an unnamed member's items are still shown (they are part of the household's money)
/// under a heading that claims nothing.
pub const UNNAMED_MEMBER_LABEL: &str = "a household member";

/// One cached contribution, with the name the assistant is allowed to use for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelledContribution {
    /// A display name, or [`UNNAMED_MEMBER_LABEL`]. Never a `member_sub`.
    pub label: String,
    pub item: CachedContribution,
}

/// The stored map, or empty when nothing has been recorded (which is every personal dataset).
///
/// A malformed value reads as empty for the same reason `db::sync_roster::roster_members` does: the
/// only consequence is an unnamed heading, and failing a chat turn over a display hint would be the
/// worse answer.
pub fn member_names(conn: &Connection) -> BTreeMap<String, String> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT value FROM config WHERE key = ?1",
            params![MEMBER_NAMES_KEY],
            |row| row.get(0),
        )
        .ok();

    stored
        .and_then(|value| serde_json::from_str::<BTreeMap<String, String>>(&value).ok())
        .unwrap_or_default()
}

/// Records the display names the service just stated, and reports whether anything changed.
///
/// An EMPTY map records nothing: an empty answer is what a failed membership read looks like
/// (38.3's purge rule), and it must not un-name a household the view can still show.
///
/// CAPTURE-SANCTIONED (AD-3): the key is never allowed to travel — HD-7's household `config`
/// allow-list is `["onboarding_completed"]`, so capture resolves no identity for this row and
/// could not build a message about it even in principle. Its caller is the contribution refresh's
/// `ActiveDataset::write_uncaptured`, deliberately and for the same reason the cache itself is
/// written there: a `grace` member's household dataset refuses `write` (HD-9) and must still be
/// able to cache what it is still allowed to read.
pub fn record_member_names(
    conn: &Connection,
    names: &BTreeMap<String, String>,
) -> Result<bool, AppError> {
    if names.is_empty() || &member_names(conn) == names {
        return Ok(false);
    }

    let encoded = serde_json::to_string(names).map_err(|error| AppError::Database {
        message: format!("the household member names could not be encoded: {error}"),
    })?;

    conn.execute(
        "INSERT INTO config (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![MEMBER_NAMES_KEY, encoded],
    )?;

    Ok(true)
}

/// Every display name this dataset knows, in a stable order, for the prompt's member list.
pub fn member_labels(conn: &Connection) -> Vec<String> {
    let mut names: Vec<String> = member_names(conn)
        .into_values()
        .filter(|name| !name.trim().is_empty())
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The contribution cache, each row labelled with its owner's display name (FR-18, FR-44).
///
/// Order is `cached_contributions`' own (member, kind, name), so two renders of the same data read
/// the same way.
pub fn labelled_contributions(conn: &Connection) -> Result<Vec<LabelledContribution>, AppError> {
    let names = member_names(conn);

    Ok(cached_contributions(conn)?
        .into_iter()
        .map(|item| LabelledContribution {
            label: names
                .get(&item.member_sub)
                .filter(|name| !name.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| UNNAMED_MEMBER_LABEL.to_string()),
            item,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::household::replace_member_contributions;
    use crate::db::test_dataset::migrated_dataset;
    use tempfile::TempDir;

    const ME: &str = "member-me";
    const PARTNER: &str = "member-partner";

    fn dataset() -> (TempDir, Connection) {
        let dir = TempDir::new().expect("temp dir");
        let conn = migrated_dataset(&dir.path().join("nixus.db"));
        (dir, conn)
    }

    fn names(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(sub, name)| ((*sub).to_string(), (*name).to_string()))
            .collect()
    }

    fn account(member_sub: &str, name: &str) -> CachedContribution {
        CachedContribution {
            member_sub: member_sub.to_string(),
            source_uuid: format!("{member_sub}-{name}"),
            kind: "account".to_string(),
            name: name.to_string(),
            item_type: "chequing".to_string(),
            institution: Some("Desjardins".to_string()),
            currency: Some("CAD".to_string()),
            balance_cents: Some(125_000),
            value_cents: None,
            as_of: "2026-12-01".to_string(),
        }
    }

    #[test]
    fn a_cached_item_is_labelled_by_display_name_and_never_by_its_subject() {
        let (_dir, conn) = dataset();
        record_member_names(&conn, &names(&[(ME, "Nick"), (PARTNER, "Émilie")]))
            .expect("the names record");
        replace_member_contributions(&conn, PARTNER, &[account(PARTNER, "TFSA")], "2026-12-02")
            .expect("the cache writes");

        let labelled = labelled_contributions(&conn).expect("the read runs");
        assert_eq!(labelled.len(), 1);
        assert_eq!(labelled[0].label, "Émilie");
        assert_eq!(member_labels(&conn), vec!["Nick", "Émilie"]);
    }

    #[test]
    fn a_member_this_computer_cannot_name_is_labelled_without_claiming_a_name() {
        let (_dir, conn) = dataset();
        replace_member_contributions(&conn, PARTNER, &[account(PARTNER, "GLI")], "2026-12-02")
            .expect("the cache writes");

        let labelled = labelled_contributions(&conn).expect("the read runs");
        assert_eq!(labelled[0].label, UNNAMED_MEMBER_LABEL);
        assert!(
            !labelled[0].label.contains(PARTNER),
            "a subject is an identifier, never a label"
        );
        assert!(member_labels(&conn).is_empty());
    }

    #[test]
    fn an_empty_or_corrupt_map_never_un_names_what_is_already_known() {
        let (_dir, conn) = dataset();
        record_member_names(&conn, &names(&[(ME, "Nick")])).expect("the names record");

        assert!(!record_member_names(&conn, &BTreeMap::new()).expect("the empty write runs"));
        assert_eq!(member_names(&conn), names(&[(ME, "Nick")]));
        assert!(
            !record_member_names(&conn, &names(&[(ME, "Nick")])).expect("the re-write runs"),
            "an unchanged map must not touch the file"
        );

        conn.execute(
            "INSERT INTO config (key, value) VALUES (?1, 'not json') \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![MEMBER_NAMES_KEY],
        )
        .expect("the row writes");
        assert!(member_names(&conn).is_empty());
    }
}
