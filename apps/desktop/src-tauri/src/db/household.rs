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

use rusqlite::Connection;

use crate::error::AppError;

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
}
