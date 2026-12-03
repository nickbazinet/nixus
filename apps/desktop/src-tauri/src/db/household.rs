//! Every statement behind the household projection (HD-8, Story 38.2).
//!
//! It lives in `db/` because that is where this project keeps SQL; `household::projection` decides
//! what the published bytes look like and `household::publisher` decides when they are written.
//!
//! The identity a shared item travels under is its `sync_uuid`, never its local integer id: the
//! member's own two computers hold the same row under different rowids, and a projection keyed on
//! the rowid would make the two publishers disagree about which items they are describing. A row
//! that has no identity yet is therefore left out rather than published under a made-up one — the
//! capture hook mints it on the next write and the next publish carries the item.

use std::collections::BTreeMap;

use rusqlite::Connection;

use crate::error::AppError;
use crate::models::MemberContribution;

/// One shared account or asset, exactly as the local tables hold it.
///
/// Flat, with both money members optional, because the two kinds are read by one query each and
/// summed by one reader: `household::projection` is the only place the kind-to-money rule lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedItemRow {
    /// The row's `sync_uuid`, raw, as the side table stores it.
    pub uuid: [u8; 16],
    /// `account` or `passive_asset` (`client::PROJECTION_ITEM_KINDS`).
    pub kind: &'static str,
    pub name: String,
    /// The local `account_type` or `asset_type`, verbatim.
    pub item_type: String,
    pub institution: Option<String>,
    pub currency: Option<String>,
    pub balance_cents: Option<i64>,
    pub value_cents: Option<i64>,
    /// The row's `updated_at`: the moment this value was last believed, which is what the
    /// partner's "as of" age is measured from. Turning the share flag on does not move it
    /// (Story 38.1), so sharing an item does not claim its balance was just read.
    pub updated_at: String,
}

/// Every account and passive asset the owner has chosen to share, in one deterministic order.
///
/// Ordered by kind and then by identity, and that ordering is load-bearing: the published bytes are
/// compared by hash across the member's own computers, so two publishers reading converged data
/// must produce the same sequence. Accounts come first for readability only.
pub fn shared_items(conn: &Connection) -> Result<Vec<SharedItemRow>, AppError> {
    let mut items = Vec::new();

    let mut accounts = conn.prepare(
        "SELECT u.uuid, a.name, a.account_type, a.institution, a.currency, a.balance_cents, \
         a.updated_at \
         FROM accounts a \
         JOIN sync_uuid u ON u.table_name = 'accounts' AND u.row_id = a.id \
         WHERE a.share_with_household = 1 \
         ORDER BY u.uuid",
    )?;
    let rows = accounts.query_map([], |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, String>(6)?,
        ))
    })?;
    for row in rows {
        let (uuid, name, item_type, institution, currency, balance_cents, updated_at) = row?;
        items.push(SharedItemRow {
            uuid: uuid_bytes(uuid)?,
            kind: crate::household::projection::KIND_ACCOUNT,
            name,
            item_type,
            institution: Some(institution),
            currency: Some(currency),
            balance_cents: Some(balance_cents),
            value_cents: None,
            updated_at,
        });
    }

    let mut assets = conn.prepare(
        "SELECT u.uuid, p.name, p.asset_type, p.value_cents, p.updated_at \
         FROM passive_assets p \
         JOIN sync_uuid u ON u.table_name = 'passive_assets' AND u.row_id = p.id \
         WHERE p.share_with_household = 1 \
         ORDER BY u.uuid",
    )?;
    let rows = assets.query_map([], |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, String>(4)?,
        ))
    })?;
    for row in rows {
        let (uuid, name, item_type, value_cents, updated_at) = row?;
        items.push(SharedItemRow {
            uuid: uuid_bytes(uuid)?,
            kind: crate::household::projection::KIND_PASSIVE_ASSET,
            name,
            item_type,
            // A passive asset has neither, and the projection says so rather than inventing an
            // empty institution the partner would render as a blank line.
            institution: None,
            currency: None,
            balance_cents: None,
            value_cents: Some(value_cents),
            updated_at,
        });
    }

    Ok(items)
}

fn uuid_bytes(stored: Vec<u8>) -> Result<[u8; 16], AppError> {
    stored.try_into().map_err(|_| AppError::Database {
        message: "a shared item's sync identity is not 16 bytes".to_string(),
    })
}

// ---------------------------------------------------------------------------
// The other side: the contribution cache (Story 38.3, FR-18)
// ---------------------------------------------------------------------------

/// One cached item of one member's published projection, labelled with the member it belongs to.
///
/// The item members are the projection contract's, verbatim and in its spelling, because this row
/// IS a cached projection item: the command hands the contract's shape to the surface, so the
/// kind-to-money rule lives in exactly one reader on each side (`amount_cents` /
/// `householdProjectionItemAmountCents`) and no new vocabulary is invented in between.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CachedContribution {
    /// Whose item this is — including this member's own sub, which is what "Shared by you" reads
    /// from: the household dataset cannot open the personal one, so a member's own contribution is
    /// their own published projection fetched back.
    pub member_sub: String,
    pub source_uuid: String,
    pub kind: String,
    pub name: String,
    pub item_type: String,
    pub institution: Option<String>,
    pub currency: Option<String>,
    pub balance_cents: Option<i64>,
    pub value_cents: Option<i64>,
    /// The item's own stamp as its owner published it, which is the only honest age to show.
    pub as_of: String,
}

/// Replaces everything cached for ONE member with what their projection now says.
///
/// Delete-then-insert rather than an upsert per item, and that is FR-20: an item the owner stopped
/// sharing is simply absent from the new projection, so a merge would keep showing it forever. The
/// caller owns the transaction, which is what makes the replacement atomic — a reader never sees a
/// member with half a projection.
///
/// CAPTURE-SANCTIONED (AD-3): `household_contribution_cache` is `LocalOnly` in BOTH scopes, so
/// capture resolves no shape for it and could not build a message about any row of it even in
/// principle (HD-7). Its caller is `ActiveDataset::write_uncaptured`, deliberately and not
/// `write`: a `grace` member's household dataset is read-only (HD-9) and must still be able to
/// cache what it reads, because reading is exactly what grace preserves.
pub fn replace_member_contributions(
    conn: &Connection,
    member_sub: &str,
    items: &[CachedContribution],
    fetched_at: &str,
) -> Result<(), AppError> {
    conn.execute(
        "DELETE FROM household_contribution_cache WHERE member_sub = ?1",
        [member_sub],
    )?;

    let mut insert = conn.prepare(
        "INSERT INTO household_contribution_cache \
         (member_sub, source_uuid, kind, name, item_type, institution, currency, balance_cents, \
          value_cents, as_of, fetched_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )?;

    for item in items {
        insert.execute(rusqlite::params![
            member_sub,
            item.source_uuid,
            item.kind,
            item.name,
            item.item_type,
            item.institution,
            item.currency,
            item.balance_cents,
            item.value_cents,
            item.as_of,
            fetched_at,
        ])?;
    }

    Ok(())
}

/// Drops every cached row belonging to a member who is no longer in the household (HD-8).
///
/// The member list is passed in by the caller because the SERVICE is the authority on who is a
/// member (HD-4) and `db/` knows nothing about households. An EMPTY list purges nothing rather
/// than everything: an empty answer is what a failed read looks like, and a membership glitch must
/// not blank the household view.
///
/// CAPTURE-SANCTIONED (AD-3): same `LocalOnly` cache, same `write_uncaptured` caller as
/// [`replace_member_contributions`].
pub fn purge_members_not_in(conn: &Connection, member_subs: &[String]) -> Result<usize, AppError> {
    if member_subs.is_empty() {
        return Ok(0);
    }

    let placeholders = vec!["?"; member_subs.len()].join(", ");
    let sql = format!(
        "DELETE FROM household_contribution_cache WHERE member_sub NOT IN ({placeholders})"
    );

    Ok(conn.execute(
        &sql,
        rusqlite::params_from_iter(member_subs.iter().map(String::as_str)),
    )?)
}

/// Everything this computer has cached, ordered so the surface renders the same list twice.
///
/// Ordered by member and then by kind and name: the groups on screen are per member, and a group
/// whose rows moved between two renders of the same data would read as a change the partner never
/// made.
pub fn cached_contributions(conn: &Connection) -> Result<Vec<CachedContribution>, AppError> {
    let mut statement = conn.prepare(
        "SELECT member_sub, source_uuid, kind, name, item_type, institution, currency, \
         balance_cents, value_cents, as_of \
         FROM household_contribution_cache \
         ORDER BY member_sub, kind, name, source_uuid",
    )?;

    let rows = statement.query_map([], |row| {
        Ok(CachedContribution {
            member_sub: row.get(0)?,
            source_uuid: row.get(1)?,
            kind: row.get(2)?,
            name: row.get(3)?,
            item_type: row.get(4)?,
            institution: row.get(5)?,
            currency: row.get(6)?,
            balance_cents: row.get(7)?,
            value_cents: row.get(8)?,
            as_of: row.get(9)?,
        })
    })?;

    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }

    Ok(items)
}

/// Whether this computer knows what EVERY current member shares (Story 38.4's review finding).
///
/// `net_worth_snapshots.total_cents` and `breakdown_json` are `Lww` on an identity BOTH members
/// derive from the date (HD-7), so the last computer to record a day's snapshot overwrites the
/// other's — and a computer whose contribution cache is missing a member would overwrite a
/// complete row with an incomplete figure. The cache is `LocalOnly`, so nothing about it
/// replicates to correct that.
///
/// The marker is therefore the refresh's own verdict: it is written only when every member of the
/// household's current member list was AUTHORITATIVELY resolved (a projection read, or an absent
/// object — both say what that member shares) and deleted whenever one was not. It is a key in
/// `config` rather than a new table because it is one value, replaced whole, and
/// `LOCAL_ONLY_KEYS` already excludes it from travelling in either scope.
pub(crate) const CONTRIBUTIONS_COMPLETE_KEY: &str = "household_contributions_complete";

/// Records that the last refresh resolved every one of `member_subs`.
pub fn mark_contributions_complete(
    conn: &Connection,
    member_subs: &[String],
) -> Result<(), AppError> {
    crate::db::config::set(conn, CONTRIBUTIONS_COMPLETE_KEY, &member_subs.join(","))
}

/// Records that it did not: what this computer holds is some members' shares, not the household's.
pub fn clear_contributions_completeness(conn: &Connection) -> Result<(), AppError> {
    crate::db::config::delete(conn, CONTRIBUTIONS_COMPLETE_KEY).map_err(AppError::from)
}

/// Whether the cached contributions cover every member this computer knows of.
///
/// Two conditions, and the second is what makes a stale marker harmless: the last refresh must
/// have been complete, AND the members it covered must include every member named by the roster
/// this computer last saw (HD-6's map, Story 36.11). A household whose membership changed since
/// that refresh therefore records nothing until the next one.
pub fn contributions_cover_every_member(conn: &Connection) -> bool {
    let Some(covered) = crate::db::config::get(conn, CONTRIBUTIONS_COMPLETE_KEY) else {
        return false;
    };
    let covered: Vec<&str> = covered.split(',').filter(|sub| !sub.is_empty()).collect();
    if covered.is_empty() {
        return false;
    }

    crate::db::sync_roster::roster_members(conn)
        .values()
        .all(|member_sub| covered.contains(&member_sub.as_str()))
}

/// Each member's shared items as ONE net figure, which is what the household's net worth adds
/// (FR-21, FR-22).
///
/// Three rules, all of them here so no surface can apply a fourth:
/// - a LIABILITY account SUBTRACTS, whatever sign its owner's ledger happens to store (a card
///   balance may be either), so a member who shares a line of credit lowers the household's net
///   worth by it;
/// - a passive asset counts its `value_cents`, INCLUDING a `stock` one: a holding's value is not
///   part of any account's `balance_cents` (the account and the holding are separate rows and the
///   balance never absorbs the holding), so skipping it would silently drop that money from the
///   household's net worth. 38.3's UI rule is a different one and stays where it is — the shared
///   GROUPS do not itemize a holding, because listing it would expose its owner's book line by
///   line next to the account it belongs to;
/// - an item that contradicts its own kind (an account with no balance) contributes nothing rather
///   than a guessed zero-for-something.
///
/// Ordered by `member_sub` so two computers recording the same day's snapshot serialize the same
/// breakdown JSON.
pub fn member_contributions(conn: &Connection) -> Result<Vec<MemberContribution>, AppError> {
    Ok(net_contributions(&cached_contributions(conn)?))
}

/// The fold itself, over rows rather than over the database, so the arithmetic is testable without
/// one.
fn net_contributions(items: &[CachedContribution]) -> Vec<MemberContribution> {
    let mut totals: BTreeMap<&str, i64> = BTreeMap::new();

    for item in items {
        let net_cents = match item.kind.as_str() {
            "account" => match item.balance_cents {
                Some(cents) if crate::db::account::is_liability_account_type(&item.item_type) => {
                    -cents.abs()
                }
                Some(cents) => cents,
                None => continue,
            },
            _ => match item.value_cents {
                Some(cents) => cents,
                None => continue,
            },
        };

        *totals.entry(item.member_sub.as_str()).or_default() += net_cents;
    }

    totals
        .into_iter()
        .map(|(member_sub, net_cents)| MemberContribution {
            member_sub: member_sub.to_string(),
            net_cents,
        })
        .collect()
}

/// Where the household dataset remembers the moment this computer last LEFT household view
/// (Story 40.1, FR-14).
///
/// A `config` key of the HOUSEHOLD dataset rather than a field of 38.5's summary file, for two
/// reasons: the feed is read while that dataset is the open one (so the mark and the field states
/// it is compared against live in the same file and can never describe two different households),
/// and `datetime('now')` is the exact spelling `sync_field_state.updated_at` carries, so the
/// comparison is a string comparison and not a parse. It is in `config::LOCAL_ONLY_KEYS` and
/// outside HD-7's allow-list, so it travels in neither scope — "when did THIS computer last look"
/// is a fact about this computer, and a replicated copy would make one member's glance move the
/// other's.
pub const LAST_VIEWED_KEY: &str = "household_last_viewed_at";

/// How many lines "What changed since you last looked" may hold (FR-14).
pub const FEED_LIMIT: usize = 10;

/// One line of the household Today feed: who, what they did, to what, for how much, and when.
///
/// Carries SUBS and never display names: the roster is a network read and the names are resolved
/// on the surface (36.11's rule), so this answer is right offline and names nobody.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HouseholdFeedEntry {
    /// Which sentence the surface renders: `expense`, `account`, `asset`, `project_contribution`.
    pub kind: &'static str,
    pub row_id: i64,
    /// The member the change is attributed to. Never this computer's own member (see the query).
    pub member_sub: String,
    /// `added` or `updated`.
    pub action: &'static str,
    /// The merchant, account, asset or project the sentence is about.
    pub entity: String,
    /// The budget category of an expense; `None` for everything else.
    pub detail: Option<String>,
    pub amount_cents: Option<i64>,
    /// Story 39.1/39.2: the member whose personal card paid an assigned expense, which is what
    /// renders the `From <Name>` chip. `None` on a joint row.
    pub from_member_sub: Option<String>,
    /// The attributed field state's `updated_at`, i.e. when this computer applied the change.
    pub changed_at: String,
}

/// One table the feed can speak about, with the statement that turns a row id into a sentence.
struct FeedSource {
    /// The `sync_uuid` / `sync_field_state` table name the attribution is read under.
    table: &'static str,
    kind: &'static str,
    /// `(entity, detail, amount_cents, from_member_sub, created_at)` for `?1 = row id`.
    details: &'static str,
}

/// The four tables a member's household change is worth a sentence about.
///
/// An ALLOW-LIST, like 36.11's `ATTRIBUTED_TABLES`, and for the same reason: the feed is prose
/// about money, and a table whose sentence nobody has written would either be unreadable or a
/// guess. Everything else (the ingest log, the budget's own targets, sync bookkeeping) changes
/// without a member having done anything a partner would recognise.
const FEED_SOURCES: &[FeedSource] = &[
    FeedSource {
        table: "expenses",
        kind: "expense",
        details: "SELECT e.merchant, c.name, e.amount_cents, e.from_member_sub, e.created_at \
                  FROM expenses e \
                  LEFT JOIN budget_categories c ON c.id = e.budget_category_id \
                  WHERE e.id = ?1",
    },
    FeedSource {
        table: "accounts",
        kind: "account",
        details: "SELECT name, NULL, balance_cents, NULL, created_at FROM accounts WHERE id = ?1",
    },
    FeedSource {
        table: "passive_assets",
        kind: "asset",
        details: "SELECT name, NULL, value_cents, NULL, created_at FROM passive_assets \
                  WHERE id = ?1",
    },
    FeedSource {
        table: "project_contributions",
        kind: "project_contribution",
        details: "SELECT p.name, NULL, pc.amount_cents, NULL, pc.created_at \
                  FROM project_contributions pc \
                  JOIN projects p ON p.id = pc.project_id \
                  WHERE pc.id = ?1",
    },
];

/// The mark this computer last left household view at, or `None` on a first visit.
pub fn last_viewed_at(conn: &Connection) -> Option<String> {
    conn.query_row(
        "SELECT value FROM config WHERE key = ?1",
        rusqlite::params![LAST_VIEWED_KEY],
        |row| row.get(0),
    )
    .ok()
}

// CAPTURE-SANCTIONED (AD-3): the key is in `config::LOCAL_ONLY_KEYS` and outside HD-7's household
// allow-list, so it may not travel in either scope — capturing it would emit a message about a row
// that is excluded from the log. Reached through `ActiveDataset::write_uncaptured`, like 38.3's
// contribution cache, for exactly that reason.
//
// The value is SQLite's own `datetime('now')` and never a stamp this process formats, so it is in
// the same spelling and the same clock as the `sync_field_state.updated_at` the feed compares it
// against.
pub fn mark_household_view_left(conn: &Connection) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO config (key, value) VALUES (?1, datetime('now')) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        rusqlite::params![LAST_VIEWED_KEY],
    )?;
    Ok(())
}

/// "What changed since you last looked" (FR-14): the newest `FEED_LIMIT` changes another member's
/// computer made to the shared ledger since `since`, newest first.
///
/// THE SOURCE IS THE SYNC BOOKKEEPING, NOT A LEDGER OF ITS OWN. Each line is a row of the
/// HOUSEHOLD dataset whose most recent field state is attributed, through 36.11's roster map, to a
/// member that is not `my_sub` — which is exactly "a remote change this computer applied". Nothing
/// here can reach the partner's personal dataset: one dataset is open at a time (AD-6), and the
/// only rows that exist here are rows of the shared ledger.
///
/// `since = None` is a FIRST VISIT and means "no floor": the member sees the ten most recent
/// changes rather than nothing at all, which is the honest answer to "catch me up" when this
/// computer has never recorded a departure.
pub fn household_feed(
    conn: &Connection,
    since: Option<&str>,
    my_sub: &str,
    limit: usize,
) -> Result<Vec<HouseholdFeedEntry>, AppError> {
    let mut candidates: Vec<(&FeedSource, crate::db::sync_roster::RowAttribution)> = Vec::new();

    for source in FEED_SOURCES {
        for attribution in crate::db::sync_roster::row_attribution(conn, source.table)? {
            // An install the roster cannot name is left out rather than attributed to nobody: the
            // whole line is "<Name> did X", so there is no sentence without the name.
            let Some(member_sub) = attribution.member_sub.as_deref() else {
                continue;
            };
            if member_sub == my_sub {
                continue;
            }
            if since.is_some_and(|floor| attribution.changed_at.as_str() <= floor) {
                continue;
            }
            candidates.push((source, attribution));
        }
    }

    // Newest first, by the time this computer applied the change. The table name breaks a tie so
    // two members' feeds order one second identically.
    candidates.sort_by(|left, right| {
        right
            .1
            .changed_at
            .cmp(&left.1.changed_at)
            .then_with(|| left.0.table.cmp(right.0.table))
            .then_with(|| right.1.row_id.cmp(&left.1.row_id))
    });

    let mut entries = Vec::new();
    for (source, attribution) in candidates {
        if entries.len() >= limit {
            break;
        }

        let detail = conn
            .query_row(
                source.details,
                rusqlite::params![attribution.row_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                },
            )
            .ok();

        // A row the attribution knows and the table no longer holds was deleted: there is nothing
        // to say about it, so it is skipped rather than rendered as a blank sentence.
        let Some((entity, category, amount_cents, from_member_sub, created_at)) = detail else {
            continue;
        };

        // Nothing created before the member last looked can have been ADDED since. With no mark,
        // a row whose creation is its own newest change is an addition.
        let floor = since.unwrap_or(attribution.changed_at.as_str());
        let action = if created_at.as_str() >= floor {
            "added"
        } else {
            "updated"
        };

        entries.push(HouseholdFeedEntry {
            kind: source.kind,
            row_id: attribution.row_id,
            member_sub: attribution.member_sub.clone().unwrap_or_default(),
            action,
            entity,
            detail: category,
            amount_cents,
            from_member_sub,
            changed_at: attribution.changed_at,
        });
    }

    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_dataset::migrated_dataset;
    use tempfile::TempDir;

    struct Dataset {
        #[allow(dead_code)] // Dropping it is what deletes the dataset.
        dir: TempDir,
        conn: Connection,
    }

    fn test_db() -> Dataset {
        let dir = TempDir::new().expect("temp dir");
        let conn = migrated_dataset(&dir.path().join("nixus.db"));
        Dataset { dir, conn }
    }

    impl Dataset {
        fn conn(&self) -> &Connection {
            &self.conn
        }
    }

    fn account(conn: &Connection, name: &str, balance_cents: i64, shared: bool) -> i64 {
        conn.execute(
            "INSERT INTO accounts (name, institution, account_type, currency, balance_cents, \
             created_at, updated_at, share_with_household) \
             VALUES (?1, 'Tangerine', 'checking', 'CAD', ?2, '2026-12-01T00:00:00Z', \
             '2026-12-02T10:00:00Z', ?3)",
            rusqlite::params![name, balance_cents, shared as i64],
        )
        .expect("the account inserts");
        conn.last_insert_rowid()
    }

    fn asset(conn: &Connection, name: &str, value_cents: i64, shared: bool) -> i64 {
        conn.execute(
            "INSERT INTO passive_assets (name, asset_type, value_cents, created_at, updated_at, \
             share_with_household) \
             VALUES (?1, 'real_estate', ?2, '2026-12-01T00:00:00Z', '2026-12-02T11:00:00Z', ?3)",
            rusqlite::params![name, value_cents, shared as i64],
        )
        .expect("the asset inserts");
        conn.last_insert_rowid()
    }

    fn identify(conn: &Connection, table: &str, row_id: i64, seed: u8) -> [u8; 16] {
        let uuid = [seed; 16];
        crate::db::sync_identity::ensure(conn, table, row_id, &uuid).expect("the identity binds");
        uuid
    }

    #[test]
    fn only_shared_items_with_an_identity_are_projected() {
        let db = test_db();
        let conn = db.conn();

        let shared_account = account(conn, "Joint chequing", 125_000, true);
        let private_account = account(conn, "Secret savings", 900_000, false);
        let shared_asset = asset(conn, "The condo", 42_000_000, true);
        let unidentified = account(conn, "Brand new", 1_000, true);
        identify(conn, "accounts", shared_account, 0x11);
        identify(conn, "accounts", private_account, 0x22);
        identify(conn, "passive_assets", shared_asset, 0x33);
        let _ = unidentified;

        let items = shared_items(conn).expect("the shared items read");

        assert_eq!(items.len(), 2, "the unshared and the unidentified are out");
        assert_eq!(items[0].name, "Joint chequing");
        assert_eq!(items[0].kind, "account");
        assert_eq!(items[0].balance_cents, Some(125_000));
        assert_eq!(items[0].value_cents, None);
        assert_eq!(items[0].institution.as_deref(), Some("Tangerine"));
        assert_eq!(items[0].currency.as_deref(), Some("CAD"));
        assert_eq!(items[0].updated_at, "2026-12-02T10:00:00Z");
        assert_eq!(items[1].name, "The condo");
        assert_eq!(items[1].kind, "passive_asset");
        assert_eq!(items[1].value_cents, Some(42_000_000));
        assert_eq!(items[1].balance_cents, None);
        assert_eq!(items[1].institution, None);
    }

    /// FR-20: unsharing takes the item out of the very next read, with nothing left behind.
    #[test]
    fn unsharing_an_item_removes_it_from_the_next_read() {
        let db = test_db();
        let conn = db.conn();

        let id = account(conn, "Joint chequing", 125_000, true);
        identify(conn, "accounts", id, 0x11);
        assert_eq!(shared_items(conn).expect("read").len(), 1);

        conn.execute(
            "UPDATE accounts SET share_with_household = 0 WHERE id = ?1",
            [id],
        )
        .expect("the flag clears");

        assert!(shared_items(conn).expect("read").is_empty());
    }

    /// Two computers hold one row under different rowids, so the order has to come from the
    /// identity. Inserting the same two items in the opposite order must read back identically.
    #[test]
    fn the_order_follows_the_identity_and_not_the_local_rowid() {
        let first = {
            let db = test_db();
            let conn = db.conn();
            let a = account(conn, "Alpha", 1, true);
            let b = account(conn, "Beta", 2, true);
            identify(conn, "accounts", a, 0xaa);
            identify(conn, "accounts", b, 0xbb);
            shared_items(conn).expect("read")
        };
        let second = {
            let db = test_db();
            let conn = db.conn();
            let b = account(conn, "Beta", 2, true);
            let a = account(conn, "Alpha", 1, true);
            identify(conn, "accounts", b, 0xbb);
            identify(conn, "accounts", a, 0xaa);
            shared_items(conn).expect("read")
        };

        assert_eq!(
            first.iter().map(|item| item.uuid).collect::<Vec<_>>(),
            second.iter().map(|item| item.uuid).collect::<Vec<_>>()
        );
        assert_eq!(first[0].name, "Alpha");
    }

    fn cached(member_sub: &str, kind: &str, item_type: &str, cents: i64) -> CachedContribution {
        CachedContribution {
            member_sub: member_sub.to_string(),
            source_uuid: format!("{member_sub}-{item_type}-{cents}"),
            kind: kind.to_string(),
            name: format!("{item_type} of {member_sub}"),
            item_type: item_type.to_string(),
            institution: None,
            currency: Some("CAD".to_string()),
            balance_cents: (kind == "account").then_some(cents),
            value_cents: (kind != "account").then_some(cents),
            as_of: "2026-12-02 10:00:00".to_string(),
        }
    }

    /// FR-21/FR-22's arithmetic: one net figure per member, debts subtracting.
    #[test]
    fn a_members_net_share_is_their_assets_minus_their_shared_debts() {
        let items = [
            cached("alice", "account", "tfsa", 11_744_593),
            cached("alice", "passive_asset", "vehicle", 2_100_000),
            cached("alice", "account", "credit_card", 121_488),
            cached("emilie", "account", "tfsa", 4_892_010),
        ];

        assert_eq!(
            net_contributions(&items),
            vec![
                MemberContribution {
                    member_sub: "alice".to_string(),
                    net_cents: 11_744_593 + 2_100_000 - 121_488,
                },
                MemberContribution {
                    member_sub: "emilie".to_string(),
                    net_cents: 4_892_010,
                },
            ],
            "a shared card SUBTRACTS whichever sign its owner's ledger stores it with"
        );
    }

    /// A liability stored NEGATIVE must not be added back: the sign is normalised, not trusted.
    #[test]
    fn a_shared_debt_subtracts_whichever_sign_it_arrives_with() {
        let positive = net_contributions(&[cached("alice", "account", "mortgage", 41_238_055)]);
        let negative = net_contributions(&[cached("alice", "account", "mortgage", -41_238_055)]);

        assert_eq!(positive, negative);
        assert_eq!(positive[0].net_cents, -41_238_055);
    }

    /// Story 38.4's review finding: an incomplete cache may not be allowed to produce a snapshot.
    #[test]
    fn the_cache_covers_every_member_only_after_a_complete_refresh() {
        let db = test_db();
        let conn = db.conn();

        assert!(
            !contributions_cover_every_member(conn),
            "a computer that has never refreshed knows nobody's shares"
        );

        mark_contributions_complete(conn, &["alice".to_string(), "emilie".to_string()])
            .expect("the marker writes");
        assert!(contributions_cover_every_member(conn));

        // A member the roster names but the last complete refresh did not cover: the household
        // changed since, and this computer's figure would be missing somebody.
        mark_contributions_complete(conn, &["alice".to_string()]).expect("the marker writes");
        crate::db::sync_roster::record_roster_members(
            conn,
            &std::collections::BTreeMap::from([
                ("install-a".to_string(), "alice".to_string()),
                ("install-e".to_string(), "emilie".to_string()),
            ]),
        )
        .expect("the roster map writes");
        assert!(!contributions_cover_every_member(conn));

        clear_contributions_completeness(conn).expect("the marker clears");
        assert!(!contributions_cover_every_member(conn));
    }

    /// A shared stock asset COUNTS, and that is the half a reading of UX-DR9 gets wrong.
    ///
    /// The holding and the account it belongs to are two rows, and `accounts.balance_cents` never
    /// absorbs the holding's value — so the two figures are different money and skipping the
    /// holding loses it. What UX-DR9 asks for is that the shared GROUPS do not ITEMIZE a holding
    /// (`groupContributions` drops it from `assets`), which is a display rule about exposing
    /// somebody's book, not an arithmetic one.
    #[test]
    fn a_shared_stock_asset_counts_its_value_because_no_account_balance_holds_it() {
        let items = [
            cached("alice", "account", "non_registered", 9_000_000),
            cached("alice", "passive_asset", "stock", 1_250_000),
        ];

        assert_eq!(
            net_contributions(&items)[0].net_cents,
            9_000_000 + 1_250_000,
            "the account's balance does not include the holding, so both are counted once"
        );
    }

    /// An item that contradicts its own kind contributes nothing rather than a guessed zero.
    #[test]
    fn an_item_with_no_amount_for_its_kind_is_skipped() {
        let mut broken = cached("alice", "account", "tfsa", 100);
        broken.balance_cents = None;

        assert!(net_contributions(&[broken]).is_empty());
    }

    /// The command's own path: the fold reads the cache through the same ordered query the surface
    /// does, so the breakdown JSON two computers serialize for one day is the same JSON.
    #[test]
    fn the_cache_folds_into_one_ordered_figure_per_member() {
        let db = test_db();
        let conn = db.conn();
        for (member, kind, item_type, cents) in [
            ("emilie", "account", "tfsa", 4_892_010_i64),
            ("alice", "account", "chequing", 1_000_000),
        ] {
            let item = cached(member, kind, item_type, cents);
            replace_member_contributions(conn, member, &[item], "2026-12-02 10:05:00")
                .expect("the cache writes");
        }

        let folded = member_contributions(conn).expect("the fold reads");
        assert_eq!(
            folded
                .iter()
                .map(|m| m.member_sub.as_str())
                .collect::<Vec<_>>(),
            vec!["alice", "emilie"]
        );
        assert_eq!(folded[1].net_cents, 4_892_010);
    }

    /// Writes the two bookkeeping rows a captured write leaves, so the attribution can resolve the
    /// row to the computer that stamped it.
    fn attribute(conn: &Connection, table: &str, row_id: i64, install: &str, changed_at: &str) {
        let uuid = vec![row_id as u8; 16];
        conn.execute(
            "INSERT INTO sync_uuid (table_name, row_id, uuid) VALUES (?1, ?2, ?3)",
            rusqlite::params![table, row_id, uuid],
        )
        .expect("the mapping inserts");
        crate::db::sync_capture::upsert_field_states(
            conn,
            table,
            &uuid,
            &[(
                "merchant".to_string(),
                crate::db::sync_capture::ColumnState {
                    hlc: format!("0000000000000001-{install}"),
                    content_hash: [0u8; 32],
                },
            )],
        )
        .expect("the field state records");
        conn.execute(
            "UPDATE sync_field_state SET updated_at = ?1 WHERE table_name = ?2 AND row_uuid = ?3",
            rusqlite::params![changed_at, table, uuid],
        )
        .expect("the field state is dated");
    }

    fn expense(conn: &Connection, merchant: &str, cents: i64, from: Option<&str>) -> i64 {
        conn.execute(
            "INSERT INTO budget_groups (id, name, sort_order) VALUES (1, 'Essentials', 0) \
             ON CONFLICT(id) DO NOTHING",
            [],
        )
        .expect("the group inserts");
        conn.execute(
            "INSERT INTO budget_categories (id, group_id, name, target_cents) \
             VALUES (1, 1, 'Groceries', 50000) ON CONFLICT(id) DO NOTHING",
            [],
        )
        .expect("the category inserts");
        conn.execute(
            "INSERT INTO expenses (merchant, amount_cents, budget_category_id, date, created_at, \
             from_member_sub) VALUES (?1, ?2, 1, '2026-12-02', '2026-12-02 09:00:00', ?3)",
            rusqlite::params![merchant, cents, from],
        )
        .expect("the expense inserts");
        conn.last_insert_rowid()
    }

    /// FR-14: the feed is my PARTNER's changes since the mark, as sentences, and never my own.
    #[test]
    fn the_feed_carries_the_partners_changes_since_the_mark_and_never_my_own() {
        let db = test_db();
        let conn = db.conn();

        crate::db::sync_roster::record_roster_members(
            conn,
            &[
                ("1111111111111111".to_string(), "me".to_string()),
                ("2222222222222222".to_string(), "emilie".to_string()),
            ]
            .into_iter()
            .collect(),
        )
        .expect("the roster records");

        let mine = expense(conn, "IGA", 9_712, None);
        let theirs = expense(conn, "Costco", 12_884, Some("emilie"));
        let stale = expense(conn, "Metro", 2_000, None);
        attribute(
            conn,
            "expenses",
            mine,
            "1111111111111111",
            "2026-12-02 12:00:00",
        );
        attribute(
            conn,
            "expenses",
            theirs,
            "2222222222222222",
            "2026-12-02 11:00:00",
        );
        attribute(
            conn,
            "expenses",
            stale,
            "2222222222222222",
            "2026-11-30 08:00:00",
        );

        mark_household_view_left(conn).expect("the mark writes");
        assert!(last_viewed_at(conn).is_some());

        let feed = household_feed(conn, Some("2026-12-01 00:00:00"), "me", FEED_LIMIT)
            .expect("the feed reads");

        assert_eq!(
            feed.len(),
            1,
            "my own change and the pre-mark one are left out"
        );
        assert_eq!(feed[0].member_sub, "emilie");
        assert_eq!(feed[0].kind, "expense");
        assert_eq!(feed[0].entity, "Costco");
        assert_eq!(feed[0].detail.as_deref(), Some("Groceries"));
        assert_eq!(feed[0].amount_cents, Some(12_884));
        // 39.1/39.2: an assigned expense says whose personal card paid.
        assert_eq!(feed[0].from_member_sub.as_deref(), Some("emilie"));

        // A first visit has no floor, so the same ledger answers with every partner change.
        let first_visit = household_feed(conn, None, "me", FEED_LIMIT).expect("the feed reads");
        assert_eq!(first_visit.len(), 2);
        assert_eq!(first_visit[0].entity, "Costco");
    }
}
