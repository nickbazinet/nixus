//! The two household figures a member sees on their PERSONAL Today (FR-37, UX-DR14).
//!
//! One dataset is open at a time (AD-6), so the personal ledger cannot read the household's
//! balances: the numbers have to be taken while the shared ledger is still open and left
//! somewhere the personal view can read them. This is that place.
//!
//! WHY A FILE AT THE GLOBAL ROOT AND NOT A `LocalOnly` PERSONAL TABLE (story 38.5 left the
//! choice open and asked for the cheapest classified-safe one):
//!
//! - A row in the personal dataset would have to be WRITTEN by the swap, which runs while the
//!   HOUSEHOLD dataset is the open one — so it would need a second connection to a dataset that
//!   is not active, against AD-6, or a staging step plus an ingest on the next personal
//!   activation. Both are more moving parts than the question deserves.
//! - A file beside `household-state.json` and `household-sent-invites.json` (36.10's precedent)
//!   is not part of any dataset, so there is no registry classification to get wrong, no
//!   `sync_uuid` row, no migration and no `WIPE_TABLES` entry: it CANNOT travel, which is the
//!   property `LocalOnly` was asked for. It is also answerable with no dataset open at all, which
//!   is exactly the state Today renders in when a member has several profiles.
//!
//! It is a CACHE of a figure, never an authority: nothing branches on it, it is scoped to one
//! `member_sub` + one household, and `load` refuses to serve it unless this computer still knows
//! of that membership — so a member who has left or been removed cannot be shown the household's
//! money from a file the departure did not get to delete.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::AppError;

const FILE_NAME: &str = "household-summary.json";

/// The household's figures as of the last time this computer had the shared ledger open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HouseholdSummary {
    pub household_id: String,
    pub household_name: String,
    /// The user-pool `sub` these figures were read for. A machine may hold several accounts, so a
    /// cache that did not name its subject could be read as another person's household.
    pub member_sub: String,
    pub net_worth_cents: i64,
    /// What is left of the household's budget for the month the cache was taken in.
    pub budget_left_cents: i64,
    /// RFC 3339: the "As of <time>" the card prints.
    pub as_of: String,
    /// The partner's display name at that moment, from the membership cache. The card needs it for
    /// "<Name> made changes since then" and it must be the name from the SAME moment as the
    /// figures, not a newer one.
    #[serde(default)]
    pub partner_name: Option<String>,
    /// What the household's sync had applied when the figures were taken (`sync_state`'s own
    /// marker). Compared against `partner_head` to answer "has anything happened since?".
    #[serde(default)]
    pub head_seen: Option<String>,
    /// The newest household head a poll has seen SINCE then, or `None` if none has been seen.
    #[serde(default)]
    pub partner_head: Option<String>,
}

impl HouseholdSummary {
    /// FR-37's "<Name> made changes since then": a head has been seen that is not the one these
    /// figures were computed from.
    ///
    /// Absence is the answer when nothing has polled — the line is missing, never wrong, which is
    /// the only safe direction for a cue about somebody else's edits.
    pub fn partner_changed(&self) -> bool {
        match (&self.partner_head, &self.head_seen) {
            (Some(seen_now), Some(seen_then)) => seen_now != seen_then,
            (Some(_), None) => true,
            _ => false,
        }
    }
}

fn path(root: &Path) -> PathBuf {
    root.join(FILE_NAME)
}

/// The cached figures for `sub`, or `None`.
///
/// Unreadable, unparsable, another subject's, or about a household this computer no longer knows
/// of all read as `None` and never as an error: this is a glance on a surface that must render,
/// and "nothing cached" is a state the card already has copy for.
pub fn load(root: &Path, sub: &str) -> Option<HouseholdSummary> {
    let raw = std::fs::read_to_string(path(root)).ok()?;
    let summary = serde_json::from_str::<HouseholdSummary>(&raw).ok()?;
    if summary.member_sub != sub {
        return None;
    }

    // The membership cache is the authority on whether this person is still in this household
    // (HD-10 gives a removed member a local COPY, not a view of the shared ledger). Checking it
    // here rather than deleting the file in every departure path means a cache that outlives a
    // membership is inert instead of stale.
    let known = crate::household::state::load(root, sub)?;
    (known.household_id == summary.household_id && known.may_open()).then_some(summary)
}

/// Replaces the cached figures. Errors propagate: the swap wants to know whether the glance it
/// just computed was actually kept.
pub fn save(root: &Path, summary: &HouseholdSummary) -> Result<(), AppError> {
    crate::json_store::write_json_atomic(&path(root), summary)
}

/// Forgets the figures for `sub`. A no-op when the file is somebody else's, so one account's
/// departure cannot erase another's glance from a shared computer.
pub fn clear(root: &Path, sub: &str) -> Result<(), AppError> {
    let belongs = std::fs::read_to_string(path(root))
        .ok()
        .and_then(|raw| serde_json::from_str::<HouseholdSummary>(&raw).ok())
        .is_some_and(|summary| summary.member_sub == sub);
    if !belongs {
        return Ok(());
    }

    match std::fs::remove_file(path(root)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(AppError::File {
            message: format!("Failed to forget the household summary: {error}"),
        }),
    }
}

/// Records the household head a poll has just seen, without touching the figures.
///
/// Separate from `save` on purpose: a head poll learns that something changed and NOT what the
/// new numbers are, so it may never move `as_of` or either figure — the card has to keep saying
/// "as of <the time the figures are from>" while it adds the partner's line.
///
/// A no-op for another subject or another household: an answer about one household says nothing
/// about another's.
pub fn record_head(root: &Path, sub: &str, household_id: &str, head: &str) -> Result<(), AppError> {
    let Some(summary) = load(root, sub) else {
        return Ok(());
    };
    if summary.household_id != household_id || summary.partner_head.as_deref() == Some(head) {
        return Ok(());
    }

    save(
        root,
        &HouseholdSummary {
            partner_head: Some(head.to_string()),
            ..summary
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::household::state::{self as household_state, HouseholdState};
    use tempfile::TempDir;

    const SUB: &str = "66666666-7777-8888-9999-000000000000";
    const OTHER: &str = "11111111-2222-3333-4444-555555555555";
    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";

    fn membership(root: &Path, sub: &str, status: &str) {
        household_state::save(
            root,
            &HouseholdState {
                household_id: HID.to_string(),
                household_name: "Our home".to_string(),
                member_sub: sub.to_string(),
                status: status.to_string(),
                access: None,
                grace_ends_at: None,
                partner: None,
                dataset_id: Some("ds-household".to_string()),
                updated_at: "2026-12-02T09:14:00Z".to_string(),
            },
        )
        .unwrap();
    }

    fn summary() -> HouseholdSummary {
        HouseholdSummary {
            household_id: HID.to_string(),
            household_name: "Our home".to_string(),
            member_sub: SUB.to_string(),
            net_worth_cents: 50_296_277,
            budget_left_cents: 256_564,
            as_of: "2026-12-02T09:14:00Z".to_string(),
            partner_name: Some("Émilie".to_string()),
            head_seen: Some("etag-1".to_string()),
            partner_head: None,
        }
    }

    #[test]
    fn the_cached_figures_survive_a_round_trip_for_their_own_member() {
        let dir = TempDir::new().unwrap();
        membership(dir.path(), SUB, "active");

        save(dir.path(), &summary()).unwrap();

        let loaded = load(dir.path(), SUB).unwrap();
        assert_eq!(loaded, summary());
        assert_eq!(loaded.net_worth_cents, 50_296_277);
        assert_eq!(loaded.budget_left_cents, 256_564);
        assert!(!loaded.partner_changed());
        assert!(load(dir.path(), OTHER).is_none());
    }

    #[test]
    fn a_cache_outliving_its_membership_is_not_served() {
        let dir = TempDir::new().unwrap();
        membership(dir.path(), SUB, "active");
        save(dir.path(), &summary()).unwrap();

        membership(dir.path(), SUB, "removed");

        assert!(load(dir.path(), SUB).is_none());
    }

    #[test]
    fn a_newer_head_adds_the_partners_line_without_moving_the_figures() {
        let dir = TempDir::new().unwrap();
        membership(dir.path(), SUB, "active");
        save(dir.path(), &summary()).unwrap();

        record_head(dir.path(), SUB, HID, "etag-2").unwrap();

        let loaded = load(dir.path(), SUB).unwrap();
        assert!(loaded.partner_changed());
        assert_eq!(loaded.as_of, summary().as_of);
        assert_eq!(loaded.net_worth_cents, summary().net_worth_cents);

        // The same head the figures were taken from is not a change.
        record_head(dir.path(), SUB, HID, "etag-1").unwrap();
        assert!(!load(dir.path(), SUB).unwrap().partner_changed());
    }

    #[test]
    fn clearing_leaves_another_subjects_cache_alone() {
        let dir = TempDir::new().unwrap();
        membership(dir.path(), SUB, "active");
        save(dir.path(), &summary()).unwrap();

        clear(dir.path(), OTHER).unwrap();
        assert!(load(dir.path(), SUB).is_some());

        clear(dir.path(), SUB).unwrap();
        assert!(load(dir.path(), SUB).is_none());
    }
}
