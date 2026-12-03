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

/// A stock holding's `asset_type`, the one item type the net-worth fold skips.
const STOCK_ITEM_TYPE: &str = "stock";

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

/// Each member's shared items as ONE net figure, which is what the household's net worth adds
/// (FR-21, FR-22).
///
/// Three rules, all of them here so no surface can apply a fourth:
/// - a LIABILITY account SUBTRACTS, whatever sign its owner's ledger happens to store (a card
///   balance may be either), so a member who shares a line of credit lowers the household's net
///   worth by it;
/// - a STOCK asset is SKIPPED: the holding sits inside an account whose balance is what its owner
///   actually shares, so counting it would count the same money twice (the same rule 38.3 applies
///   to the shared groups on screen);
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
            _ if item.item_type == STOCK_ITEM_TYPE => continue,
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

    /// UX-DR9's rule, in the arithmetic rather than only on screen: the holding lives inside an
    /// account whose balance is what its owner shares, so counting it would count it twice.
    #[test]
    fn a_stock_holding_inside_a_shared_account_is_not_counted_again() {
        let items = [
            cached("alice", "account", "non_registered", 9_000_000),
            cached("alice", "passive_asset", "stock", 9_000_000),
        ];

        assert_eq!(net_contributions(&items)[0].net_cents, 9_000_000);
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
}
