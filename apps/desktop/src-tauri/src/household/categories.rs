//! The member's LAST-KNOWN household budget categories, cached on this computer (Story 39.2).
//!
//! The dialog that adds a personal expense to the household budget needs a picker over the
//! HOUSEHOLD's categories — and it opens in the PERSONAL view, where this process holds the
//! personal dataset open and nothing else. One connection, one dataset (HD-8: never a second
//! connection to the household file while personal is active), so the list has to have been
//! written down earlier.
//!
//! It is a FILE at the global root, beside `household-state.json`, and that is a deliberate choice
//! over a `config` key in either dataset: a key in the HOUSEHOLD dataset is unreadable exactly
//! when it is needed, and a `LocalOnly` key in the PERSONAL dataset would have to be written while
//! the household view is open — which is the one moment that dataset is closed. The refresh
//! therefore runs where the household IS open (`household::publisher`'s cycle) and writes a file
//! any context can read.
//!
//! It is a CACHE and never an authority. The names in it are only ever used to pre-select a
//! picker and to fill the `category_name` of a delivered message; the household side resolves that
//! name against its own budget and DEFERS when it cannot (39.1), so a stale entry costs a
//! deferral and never a wrong category.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::AppError;

const FILE_NAME: &str = "household-categories.json";

/// One household budget category, as the picker shows it: `Food → Groceries`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HouseholdCategory {
    pub name: String,
    pub group_name: String,
    /// The category's sync identity, hyphenated, when it has one. Carried so the delivered message
    /// can name the category by uuid — which resolves across computers, unlike a rowid — and the
    /// name is the fallback (39.1's resolution order).
    pub identity: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Cached {
    household_id: String,
    categories: Vec<HouseholdCategory>,
    /// RFC 3339, diagnostics only: an old list is still the best answer available.
    cached_at: String,
}

fn path(root: &Path) -> PathBuf {
    root.join(FILE_NAME)
}

/// What this computer last saw of `household_id`'s categories, or an empty list.
///
/// An unreadable, unparsable or other household's file is EMPTY and not an error: the caller's
/// surface is a picker, and "I have not opened the shared ledger here yet" is a state the dialog
/// has copy for.
pub fn load(root: &Path, household_id: &str) -> Vec<HouseholdCategory> {
    let Ok(raw) = std::fs::read_to_string(path(root)) else {
        return Vec::new();
    };
    let Ok(cached) = serde_json::from_str::<Cached>(&raw) else {
        return Vec::new();
    };
    if cached.household_id != household_id {
        return Vec::new();
    }

    cached.categories
}

/// Replaces the cache. Called only from the household context, where the real list is readable.
pub fn save(
    root: &Path,
    household_id: &str,
    categories: Vec<HouseholdCategory>,
) -> Result<(), AppError> {
    let cached = Cached {
        household_id: household_id.to_string(),
        categories,
        cached_at: chrono::Utc::now().to_rfc3339(),
    };
    let json = serde_json::to_string_pretty(&cached).map_err(|error| AppError::File {
        message: format!("the household categories could not be serialized: {error}"),
    })?;

    std::fs::write(path(root), json).map_err(|error| AppError::File {
        message: format!("the household categories could not be written: {error}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";

    fn category(name: &str) -> HouseholdCategory {
        HouseholdCategory {
            name: name.to_string(),
            group_name: "Food".to_string(),
            identity: None,
        }
    }

    #[test]
    fn what_was_cached_is_what_is_read_back_and_only_for_its_own_household() {
        let dir = tempfile::TempDir::new().expect("temp dir");

        assert!(
            load(dir.path(), HID).is_empty(),
            "a computer that has never opened the household knows no categories"
        );

        save(dir.path(), HID, vec![category("Groceries")]).expect("it saves");
        assert_eq!(load(dir.path(), HID), vec![category("Groceries")]);
        assert!(
            load(dir.path(), "00000000-0000-0000-0000-000000000000").is_empty(),
            "another household's categories are never answered as this one's"
        );

        std::fs::write(path(dir.path()), "not json at all").expect("it writes");
        assert!(
            load(dir.path(), HID).is_empty(),
            "a corrupt cache degrades to nothing known"
        );
    }
}
