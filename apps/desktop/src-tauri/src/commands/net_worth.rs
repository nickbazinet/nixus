use tauri::State;

use crate::db::net_worth as net_worth_db;
use crate::db::{ActiveDataset, DbState};
use crate::error::AppError;
use crate::models::{
    MemberContribution, NetWorthChange, NetWorthCurrent, NetWorthSnapshot, NetWorthSnapshotSummary,
};

/// The members' shared items when the OPEN ledger is a shared one, and `None` when it is a
/// person's own (FR-21, HD-7's trap for this story).
///
/// This is the whole of "`db/` stays dataset-unaware": the contributions are read here, from the
/// household's own cache (Story 38.3), and handed to `db::net_worth` as an argument. The scope is
/// asked of the classification the running capture was built with rather than of the dataset
/// registry file, because that is the same value the identity binding at the snapshot's insert
/// site reads — so "this net worth includes the members' shares" and "this date is one row for the
/// whole household" can never disagree.
pub(crate) fn contributions(
    active: &ActiveDataset,
) -> Result<Option<Vec<MemberContribution>>, AppError> {
    if !active
        .scoped_registry()
        .is_some_and(|registry| registry.is_shared_ledger())
    {
        return Ok(None);
    }

    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    Ok(Some(crate::db::household::member_contributions(conn)?))
}

/// The snapshot write EVERY surface goes through (FR-23).
///
/// One helper rather than seven call sites deciding for themselves: in a shared ledger the
/// snapshot carries the members' shares and is keyed by its date, in a personal one it is byte for
/// byte what shipped. A call site that read the scope itself could get one of the two wrong, and a
/// snapshot missing a member's share would be a figure in the history that never existed.
///
/// `Ok(None)` means NO ROW WAS WRITTEN, and in a shared ledger that is the safe answer rather
/// than a failure. The snapshot's `total_cents` and `breakdown_json` are `Lww` on an identity both
/// members derive from the date (HD-7), while the contributions they are computed from live in a
/// `LocalOnly` cache — so a computer that is missing a member's projection would overwrite the
/// household's complete figure with its own incomplete one, and nothing would ever correct it.
/// A skipped day costs one point of history; a wrong one is a number the household never had.
pub(crate) fn record_snapshot(
    active: &ActiveDataset,
) -> Result<Option<NetWorthSnapshot>, AppError> {
    let shares = contributions(active)?;

    if shares.is_some() {
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
        if !crate::db::household::contributions_cover_every_member(conn) {
            // Nothing identifying, and nothing a surface acts on: the member sees the history they
            // have, and the next complete refresh records the day.
            tracing::debug!(
                "no household net worth snapshot: this computer's contribution cache does not \
                 cover every member yet"
            );
            return Ok(None);
        }
    }

    active
        .write(|tx| net_worth_db::record_net_worth_snapshot(tx, shares.as_deref()))
        .map(Some)
}

#[tauri::command(rename_all = "snake_case")]
pub fn get_current_net_worth(state: State<DbState>) -> Result<NetWorthCurrent, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let shares = contributions(&active)?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    net_worth_db::get_current_net_worth(conn, shares.as_deref())
}

#[tauri::command(rename_all = "snake_case")]
pub fn get_recent_net_worth_snapshots(
    state: State<DbState>,
    limit: i32,
) -> Result<Vec<NetWorthSnapshotSummary>, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    net_worth_db::get_recent_net_worth_snapshots(conn, limit)
}

/// `None` when a shared ledger's cache does not yet cover every member (see [`record_snapshot`]).
#[tauri::command(rename_all = "snake_case")]
pub fn record_net_worth_snapshot(
    state: State<DbState>,
) -> Result<Option<NetWorthSnapshot>, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;

    record_snapshot(&active)
}

#[tauri::command(rename_all = "snake_case")]
pub fn get_net_worth_history(
    state: State<DbState>,
    period: String,
) -> Result<Vec<NetWorthSnapshot>, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    net_worth_db::get_net_worth_history(conn, &period)
}

#[tauri::command(rename_all = "snake_case")]
pub fn get_net_worth_change(
    state: State<DbState>,
    period: String,
) -> Result<NetWorthChange, AppError> {
    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;
    let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;

    net_worth_db::get_net_worth_change(conn, &period)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    /// The two files allowed to name the snapshot writer: its own module, and this one — which is
    /// the single place that resolves the scope into an argument.
    const SANCTIONED: [&str; 2] = ["db/net_worth.rs", "commands/net_worth.rs"];

    fn sources(dir: &Path, found: &mut Vec<(String, PathBuf)>, root: &Path) {
        for entry in std::fs::read_dir(dir).expect("src is readable").flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, found, root);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let relative = path
                    .strip_prefix(root)
                    .expect("a path under src")
                    .to_string_lossy()
                    .replace('\\', "/");
                found.push((relative, path));
            }
        }
    }

    /// The ratchet that keeps FR-23 from being broken one call site at a time.
    ///
    /// Six surfaces record a snapshot as a side effect of a money change (accounts, assets,
    /// stocks, expenses, income). Each of them used to call `db::net_worth` directly, and each
    /// would now have to decide whether the open ledger is shared — a decision that is wrong half
    /// the time by default, and whose wrong answer is a snapshot that silently omits a member's
    /// share. They all go through `record_snapshot` instead, and this test fails on a seventh
    /// caller that does not.
    #[test]
    fn only_the_scope_resolving_helper_calls_the_snapshot_writer() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        sources(&root, &mut found, &root);

        let offenders: Vec<String> = found
            .iter()
            .filter(|(relative, _)| {
                !SANCTIONED.contains(&relative.as_str())
                    && !relative
                        .rsplit('/')
                        .next()
                        .is_some_and(|name| name.starts_with("tests_"))
            })
            .filter(|(_, path)| {
                let source = std::fs::read_to_string(path).expect("source readable");
                // Only the shipping half of a file: a `mod tests` may legitimately drive the
                // writer directly to assert what it does (`sync/registry.rs` pins the
                // one-row-per-day upsert that way), and a test is not a surface.
                let shipping = source
                    .split_once("\n#[cfg(test)]")
                    .map(|(before, _)| before.to_string())
                    .unwrap_or(source);

                shipping.contains("record_net_worth_snapshot(")
            })
            .map(|(relative, _)| relative.clone())
            .collect();

        assert!(
            offenders.is_empty(),
            "these files call the snapshot writer directly instead of \
             commands::net_worth::record_snapshot, so their snapshots can miss the household's \
             shares (FR-23): {offenders:?}"
        );
    }
}
