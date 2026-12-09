//! Story 36.7: HD-7's registry overlay, HD-6's roster attribution and HD-9's read-only guard.
//!
//! The classification tests here are the per-SCOPE half of `registry.rs`'s own: that file proves
//! the base table of facts covers the live schema, and this one proves that every scope's view of
//! that schema is complete too. Both fail BOTH ways — on a table or an edge no scope classifies,
//! and on an override that names something the schema does not have.
//!
//! Nothing in this file names a scope VARIANT (HD-2's source guard): a scope is built through
//! `SyncScope::household` / `::account` and asked for values.

use rusqlite::Connection;
use std::collections::{BTreeSet, HashMap};
use tempfile::TempDir;

use crate::db::capture_fixtures as fixtures;
use crate::db::{test_dataset, ActiveDataset, ReadOnly, HOUSEHOLD_READ_ONLY_CODE};
use crate::error::AppError;
use crate::sync::capture::Capture;
use crate::sync::identity;
use crate::sync::registry::{self, RowIdentity, TableClass};
use crate::sync::scope::{
    ConfigKeyPolicy, ScopedRegistry, SyncScope, HOUSEHOLD_SYNCED_CONFIG_KEYS,
    HOUSEHOLD_TABLE_OVERRIDES,
};
use crate::sync::segment::Roster;

const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
const IDENTITY: &str = "us-east-1:11111111-2222-3333-4444-555555555555";
const ME: &str = "66666666-7777-8888-9999-000000000000";
const PARTNER: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const MY_INSTALL: &str = "0123456789abcdef";
const MY_LAPTOP: &str = "fedcba9876543210";
const PARTNER_INSTALL: &str = "abcdefabcdef0123";

/// The tables whose override is not matched by the live schema yet. Story 38.3 emptied this set by
/// creating `household_contribution_cache` and classifying it in `registry::TABLES`.
const PENDING_TABLES: [&str; 0] = [];

fn household() -> SyncScope {
    SyncScope::household(HID)
}

fn personal() -> SyncScope {
    SyncScope::account(IDENTITY)
}

fn dataset() -> (TempDir, Connection) {
    let dir = TempDir::new().expect("temp dir");
    let conn = test_dataset::migrated_dataset(&dir.path().join("nixus.db"));

    (dir, conn)
}

fn live_tables(conn: &Connection) -> BTreeSet<String> {
    let mut statement = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .expect("the table list prepares");
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .expect("the table list reads")
        .collect::<Result<_, _>>()
        .expect("the table list collects")
}

/// `(child table, child column) -> parent table` for the whole live schema.
fn live_edges(conn: &Connection) -> HashMap<(String, String), String> {
    let mut found = HashMap::new();
    for table in live_tables(conn) {
        let mut statement = conn
            .prepare("SELECT \"from\", \"table\" FROM pragma_foreign_key_list(?1)")
            .expect("the edge list prepares");
        let edges: Vec<(String, String)> = statement
            .query_map([&table], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("the edge list reads")
            .collect::<Result<_, _>>()
            .expect("the edge list collects");

        for (from, parent) in edges {
            found.insert((table.clone(), from), parent);
        }
    }

    found
}

// --------------------------------------------------------------------------------------------
// AC 1: the overlay, and classification per scope
// --------------------------------------------------------------------------------------------

/// AC: `chat_conversations` and `chat_messages` are `LocalOnly` in a household and still synced
/// on your own computers; `home_widgets` stays synced; `net_worth_snapshots` takes the derived
/// identity.
#[test]
fn the_household_overlay_classifies_exactly_what_hd7_names() {
    let hh = household().registry();
    let me = personal().registry();

    for private in ["chat_conversations", "chat_messages"] {
        assert_eq!(
            hh.table(private).expect("classified").class,
            TableClass::LocalOnly,
            "{private} must never leave the computer in a household (FR-16)"
        );
        assert!(!hh.travels(private));
        assert_eq!(
            me.table(private).expect("classified").class,
            TableClass::Synced,
            "{private} still syncs across YOUR OWN computers — personal sync does not change"
        );
    }

    // The shared home is shared: the overlay is a short list of exceptions, not a new default.
    assert!(hh.travels("home_widgets"));
    assert_eq!(
        hh.table("home_widgets").expect("classified").identity,
        Some(RowIdentity::Surrogate)
    );
    assert!(hh.travels("accounts") && hh.travels("expenses") && hh.travels("audit_log"));

    assert_eq!(
        hh.table("net_worth_snapshots").expect("classified"),
        crate::sync::scope::ScopedTableRule {
            table: "net_worth_snapshots",
            class: TableClass::Synced,
            identity: Some(RowIdentity::Natural),
        },
        "FR-23: two members' computers must derive ONE row per date"
    );
    assert_eq!(
        me.table("net_worth_snapshots")
            .expect("classified")
            .identity,
        Some(RowIdentity::Surrogate),
        "account scope keeps the identity every existing dataset already minted"
    );
}

/// AC: `config` is synced only for an explicit allow-list, default deny — and the deny is the
/// DEFAULT, so a key nobody thought about does not travel.
#[test]
fn config_travels_in_a_household_only_for_the_allow_list() {
    let hh = household().registry().config_keys();
    let me = personal().registry().config_keys();

    assert_eq!(
        hh,
        ConfigKeyPolicy::OnlyAllowed(HOUSEHOLD_SYNCED_CONFIG_KEYS)
    );
    assert_eq!(me, ConfigKeyPolicy::AllButDenied);
    assert_eq!(
        HOUSEHOLD_SYNCED_CONFIG_KEYS,
        ["onboarding_completed"],
        "a key is added to this list deliberately, with a reason, or not at all"
    );

    for allowed in HOUSEHOLD_SYNCED_CONFIG_KEYS {
        assert!(hh.travels(allowed), "{allowed} is allow-listed");
    }
    for denied in ["theme", "retirement_pension_cents", "anything_at_all"] {
        assert!(
            !hh.travels(denied),
            "{denied} is not allow-listed, so a household must not ship it"
        );
        assert!(
            me.travels(denied),
            "{denied} still travels on an account — the inverse policy is the household's only"
        );
    }

    // The allow-list is INTERSECTED with AD-5's deny-list, not a replacement for it: a
    // credential-state key must not travel in any scope, even if it were allow-listed.
    for credential_state in ["ai_provider", "aws_region"] {
        assert!(!hh.travels(credential_state));
        assert!(!me.travels(credential_state));
    }
}

/// AC: classification tests run PER SCOPE and fail on any unclassified table in either scope.
#[test]
fn every_table_of_the_live_schema_is_classified_in_both_scopes() {
    let (_dir, conn) = dataset();
    // `sqlite_sequence` only materializes once an AUTOINCREMENT row exists.
    fixtures::insert_chat_conversation(&conn, "Groceries")
        .expect("one conversation, so sqlite_sequence exists");

    let live = live_tables(&conn);
    assert!(live.len() > 25, "the live schema must be there");

    for scope in [personal(), household()] {
        let scoped = scope.registry();
        let unclassified: Vec<&String> = live
            .iter()
            .filter(|table| scoped.table(table).is_none())
            .collect();

        assert!(
            unclassified.is_empty(),
            "unclassified tables in {scope:?}: {unclassified:?}. Add them to registry::TABLES, \
             and to scope::HOUSEHOLD_TABLE_OVERRIDES if a household must treat them differently."
        );

        for table in &live {
            let rule = scoped.table(table).expect("classified above");
            assert_eq!(
                rule.identity.is_none(),
                matches!(rule.class, TableClass::LocalOnly),
                "{table} declares an identity exactly when it travels ({scope:?})"
            );
        }
    }
}

/// AC: and on any unclassified FK EDGE in either scope.
///
/// Two things are checked per edge, and the second is the one only a per-scope test can see: an
/// edge whose CHILD travels while its PARENT does not would carry a parent uuid the other
/// computer can never resolve, so the child's messages would park forever.
#[test]
fn every_foreign_key_edge_is_classified_and_consistent_in_both_scopes() {
    let (_dir, conn) = dataset();
    let live = live_edges(&conn);
    assert_eq!(live.len(), 25, "the live schema's edge count changed");

    for scope in [personal(), household()] {
        let scoped = scope.registry();

        for ((child_table, child_column), parent_table) in &live {
            assert!(
                registry::fk_policy(child_table, child_column).is_some(),
                "unclassified edge {child_table}.{child_column} in {scope:?}. \
                 Add it to registry::EDGES."
            );

            let child = scoped.table(child_table).expect("the child is classified");
            let parent = scoped
                .table(parent_table)
                .expect("the parent is classified");

            if !matches!(child.class, TableClass::LocalOnly) {
                assert!(
                    !matches!(parent.class, TableClass::LocalOnly),
                    "{child_table}.{child_column} travels in {scope:?} but its parent \
                     {parent_table} does not, so the parent uuid it carries could never be \
                     resolved on another computer"
                );
            }
        }
    }
}

/// Non-vacuity, the way `registry.rs` proves its own: a hole in the overlay must be CAUGHT.
#[test]
fn a_hole_in_the_overlay_is_actually_detected() {
    let (_dir, conn) = dataset();
    let live = live_tables(&conn);

    // The household overlay is the only reason `chat_messages` is LocalOnly in a household, so a
    // dropped override shows up as the table travelling again.
    assert!(!household().registry().travels("chat_messages"));
    assert!(personal().registry().travels("chat_messages"));

    // An override naming a table the schema does not have is reported rather than silently
    // classifying nothing — and nothing is pending any more: Story 38.3 landed the last one.
    assert_eq!(household().registry().pending_overrides(), PENDING_TABLES);
    for pending in PENDING_TABLES {
        assert!(
            !live.contains(pending),
            "{pending} now exists: move its override into the classified set (registry::TABLES \
             must declare it, Story 38.3) and drop it from PENDING_TABLES"
        );
    }
    assert!(
        HOUSEHOLD_TABLE_OVERRIDES
            .iter()
            .any(|rule| rule.table == "household_contribution_cache"
                && matches!(rule.class, TableClass::LocalOnly)),
        "HD-8's projection cache is LocalOnly the moment the table lands"
    );
    // And the table IS the one the live schema holds now, LocalOnly in both scopes: a cache of the
    // other members' published objects must never travel (Story 38.3).
    assert!(live.contains("household_contribution_cache"));
    assert!(!household()
        .registry()
        .travels("household_contribution_cache"));
    assert!(!personal()
        .registry()
        .travels("household_contribution_cache"));

    assert_eq!(personal().registry(), ScopedRegistry::PERSONAL);
    assert!(
        personal().registry().pending_overrides().is_empty(),
        "personal sync has no overrides at all, which is how it provably did not change"
    );
}

/// FR-23: the household identity of a net-worth snapshot is UUIDv5 over `(snapshot_date)` — the
/// same value on both members' computers, a different one per date.
#[test]
fn a_net_worth_snapshot_is_identified_by_its_date_in_a_household() {
    let mine = identity::net_worth_snapshot("2026-12-02");
    let theirs = identity::net_worth_snapshot("2026-12-02");

    assert_eq!(mine, theirs, "both members derive the same row for one day");
    assert_ne!(mine, identity::net_worth_snapshot("2026-12-03"));
    assert_ne!(
        mine,
        identity::net_worth_snapshot(""),
        "an empty date is not the same row as a real one"
    );

    // UUIDv5, not a hash of the caller's choosing: the version nibble is part of the frozen
    // construction every computer has to reproduce.
    assert_eq!(uuid::Uuid::from_bytes(mine).get_version_num(), 5);
    assert_eq!(
        mine,
        [
            0x0e, 0x3a, 0xda, 0x47, 0x67, 0xb7, 0x51, 0x18, 0xa1, 0xa5, 0x30, 0xb5, 0x31, 0xdf,
            0xd6, 0xc5
        ],
        "the derivation is frozen: this value is in every household dataset that ever syncs"
    );
}

/// FR-17 / HD-7: the share flag is classified in BOTH scopes, and as the same thing — an ordinary
/// Lww field. It is a preference about one person's own item, so there is nothing for a household
/// to treat differently, and a scope that classified it differently would make two of the member's
/// own computers disagree about which decision is the latest one.
#[test]
fn the_share_flag_is_a_classified_lww_field_in_both_scopes() {
    for scope in [personal(), household()] {
        let scoped = scope.registry();

        for table in ["accounts", "passive_assets"] {
            assert!(
                scoped.travels(table),
                "{table} must travel for its share flag to mean anything ({scope:?})"
            );
            assert_eq!(
                scoped.merge_kind(table, "share_with_household"),
                Some(crate::sync::registry::MergeKind::Lww),
                "{table}.share_with_household must merge as Lww in {scope:?}"
            );
        }
    }

    // Non-vacuity: the base table of facts is what both scopes read here, and `registry.rs`'s own
    // coverage test is what fails if the live column were ever unclassified.
    assert!(
        registry::COLUMNS
            .iter()
            .any(|column| column.table == "accounts" && column.column == "share_with_household"),
        "the flag is declared once, in the base registry"
    );
}

// --------------------------------------------------------------------------------------------
// AC 1 (behaviour): the overlay governs what capture emits
// --------------------------------------------------------------------------------------------

struct Harness {
    _dir: TempDir,
    dataset: ActiveDataset,
}

impl Harness {
    fn in_scope(scope: &SyncScope) -> Self {
        let dir = TempDir::new().expect("temp dir");
        let conn = test_dataset::migrated_dataset(&dir.path().join("nixus.db"));
        let capture = Capture::for_scope_registry(scope.registry(), &conn).expect("capture builds");
        capture.attach(&conn).expect("the hook is installed");

        Self {
            _dir: dir,
            dataset: ActiveDataset {
                read_only: ReadOnly::No,
                id: Some("household-scope-test".to_string()),
                conn: Some(conn),
                capture: Some(capture),
            },
        }
    }

    fn conn(&self) -> &Connection {
        self.dataset.conn.as_ref().expect("a connection")
    }

    fn tables_in_the_log(&self) -> BTreeSet<String> {
        crate::db::sync_capture::all_messages(self.conn())
            .expect("the log reads")
            .into_iter()
            .map(|message| message.table_name)
            .collect()
    }
}

/// AC: in household scope a chat conversation and its messages produce NO message at all, while
/// the shared home does (FR-16, HD-7) — proven through the real hook, not through the table.
#[test]
fn a_household_captures_the_shared_home_and_never_the_private_chat() {
    let harness = Harness::in_scope(&household());

    harness
        .dataset
        .write(|tx| {
            let conversation = fixtures::insert_chat_conversation(tx, "Groceries")?;
            fixtures::insert_chat_message(tx, conversation, "what did we spend on groceries?")?;
            fixtures::insert_home_widget(tx, "w_000000000001", 1)?;

            Ok(())
        })
        .expect("the write commits");

    let tables = harness.tables_in_the_log();
    assert!(
        tables.contains("home_widgets"),
        "the household's Home Surface is shared: {tables:?}"
    );
    assert!(
        !tables.contains("chat_conversations") && !tables.contains("chat_messages"),
        "a member's AI conversation must not reach the other member: {tables:?}"
    );

    // And nothing was bound in uuid space either: an identity for a row that can never travel is
    // exactly what the AD-5 row-level check exists to prevent.
    let mapped: i64 = harness
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM sync_uuid WHERE table_name IN ('chat_conversations', \
             'chat_messages')",
            [],
            |row| row.get(0),
        )
        .expect("the mapping count reads");
    assert_eq!(mapped, 0);
}

/// The other half, and the one that matters most: PERSONAL sync is unchanged — the same write on
/// an account dataset still captures the chat.
#[test]
fn an_account_still_captures_the_chat_exactly_as_before() {
    let harness = Harness::in_scope(&personal());

    harness
        .dataset
        .write(|tx| {
            let conversation = fixtures::insert_chat_conversation(tx, "Groceries")?;
            fixtures::insert_chat_message(tx, conversation, "how much is left this month?")?;

            Ok(())
        })
        .expect("the write commits");

    let tables = harness.tables_in_the_log();
    assert!(
        tables.contains("chat_conversations") && tables.contains("chat_messages"),
        "your own computers keep sharing your chat history: {tables:?}"
    );
}

/// What the assistants remember stays on the computer in a household, audit row included: the audit
/// log is shared there, and a row holding a note's text would publish it. A personal dataset still
/// syncs both.
#[test]
fn a_household_memory_writes_no_sync_log_row_and_a_personal_one_does() {
    use crate::db::ai_memory::{self, MemoryScope};

    let write = |harness: &Harness| {
        let note = harness
            .dataset
            .write(|tx| ai_memory::create(tx, &MemoryScope::Shared, "prefers short answers"))
            .expect("the note is stored");
        ai_memory::record_audit(&harness.dataset, "create", note.id, None, Some(&note));
        harness
            .dataset
            .write(|tx| ai_memory::delete(tx, "budget-helper", note.id))
            .expect("the note is deleted");
        ai_memory::record_audit(&harness.dataset, "delete", note.id, Some(&note), None);
    };

    let shared_home = Harness::in_scope(&household());
    write(&shared_home);
    let count: i64 = shared_home
        .conn()
        .query_row("SELECT COUNT(*) FROM sync_log", [], |row| row.get(0))
        .expect("the log counts");
    assert_eq!(count, 0, "nothing about a household note may be logged");
    let audited: i64 = shared_home
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM audit_log WHERE entity_type = 'ai_memory'",
            [],
            |row| row.get(0),
        )
        .expect("the audit rows count");
    assert_eq!(
        audited, 0,
        "the shared audit log never holds a household note"
    );

    let mine = Harness::in_scope(&personal());
    write(&mine);
    let tables = mine.tables_in_the_log();
    assert!(tables.contains("ai_memories"), "{tables:?}");
    assert!(tables.contains("audit_log"), "{tables:?}");
}

/// AC (the `config` half, through the write path): an allow-listed key travels in a household and
/// a key outside the list does not — and the one outside gains no derived identity either.
#[test]
fn only_an_allow_listed_config_key_travels_in_a_household() {
    let harness = Harness::in_scope(&household());

    harness
        .dataset
        .write(|tx| {
            crate::db::config::set(tx, "onboarding_completed", "true")?;
            crate::db::config::set(tx, "theme", "dark")?;

            Ok(())
        })
        .expect("the write commits");

    let keys: Vec<String> = crate::db::sync_capture::all_messages(harness.conn())
        .expect("the log reads")
        .into_iter()
        .filter(|message| message.table_name == "config")
        .map(|message| message.hlc)
        .collect();
    assert_eq!(
        keys.len(),
        1,
        "exactly the allow-listed key produced a message"
    );

    let mapped: Vec<Vec<u8>> = {
        let mut statement = harness
            .conn()
            .prepare("SELECT uuid FROM sync_uuid WHERE table_name = 'config'")
            .expect("the mapping list prepares");
        statement
            .query_map([], |row| row.get::<_, Vec<u8>>(0))
            .expect("the mapping list reads")
            .collect::<Result<_, _>>()
            .expect("the mapping list collects")
    };
    assert_eq!(
        mapped,
        vec![identity::config_key("onboarding_completed").to_vec()],
        "a denied key must not even be bound in uuid space"
    );
}

/// The consequence of that identity, through the real hook: in household scope a net-worth
/// snapshot must have its derived identity bound AT THE INSERT SITE (AD-2's natural-key rule), and
/// a write that forgets fails loudly instead of minting a surrogate that would double the
/// household's net worth. Story 38.4 owns that call site; this is the test that will hold it.
#[test]
fn a_household_net_worth_snapshot_must_carry_its_derived_identity() {
    let harness = Harness::in_scope(&household());

    let forgotten = harness
        .dataset
        .write(|tx| fixtures::insert_net_worth_snapshot(tx, "2026-12-02", 1_234_500))
        .expect_err("a Natural row with no bound identity fails the whole write");
    assert!(
        matches!(forgotten, AppError::Database { .. }),
        "the refusal is the capture failure, not a silent surrogate: {forgotten:?}"
    );

    let bound = harness
        .dataset
        .write(|tx| {
            let id = fixtures::insert_net_worth_snapshot(tx, "2026-12-02", 1_234_500)?;
            identity::ensure_derived(
                tx,
                "net_worth_snapshots",
                id,
                &identity::net_worth_snapshot("2026-12-02"),
            )?;

            Ok(id)
        })
        .expect("the write commits once the identity is bound");

    let stored: Vec<u8> = harness
        .conn()
        .query_row(
            "SELECT uuid FROM sync_uuid WHERE table_name = 'net_worth_snapshots' AND row_id = ?1",
            [bound],
            |row| row.get(0),
        )
        .expect("the mapping reads");
    assert_eq!(
        stored,
        identity::net_worth_snapshot("2026-12-02").to_vec(),
        "the row both members compute for that day is one row"
    );
    assert!(harness.tables_in_the_log().contains("net_worth_snapshots"));
}

// --------------------------------------------------------------------------------------------
// AC 2: the roster entry and attribution (HD-6)
// --------------------------------------------------------------------------------------------

/// The roster object as two members' four computers would have written it.
fn household_roster() -> Roster {
    let body = format!(
        "{{\"installs\":[\"{MY_INSTALL}\",\"{MY_LAPTOP}\",\"{PARTNER_INSTALL}\"],\
          \"members\":{{\"{MY_INSTALL}\":\"{ME}\",\"{MY_LAPTOP}\":\"{ME}\",\
          \"{PARTNER_INSTALL}\":\"{PARTNER}\"}},\"v\":1}}"
    );

    Roster::parse(body.as_bytes()).expect("the roster parses")
}

/// AC: an install's household roster entry is `{ install, member_sub }`, and an account's is not.
#[test]
fn a_household_roster_entry_names_the_member_and_an_account_entry_does_not() {
    let in_household = household().roster_entry(MY_INSTALL, ME);
    assert_eq!(in_household.install, MY_INSTALL);
    assert_eq!(in_household.member_sub.as_deref(), Some(ME));

    let on_my_account = personal().roster_entry(MY_INSTALL, ME);
    assert_eq!(on_my_account.install, MY_INSTALL);
    assert_eq!(
        on_my_account.member_sub, None,
        "every install on an account is the same person, so an attribution would say nothing"
    );

    // The bytes of an account roster are unchanged, which is why a household needed no new object.
    assert_eq!(
        Roster::of([MY_INSTALL.to_string()]).body(),
        format!("{{\"installs\":[\"{MY_INSTALL}\"],\"v\":1}}").into_bytes()
    );
}

/// AC: a function resolves `sync_field_state.install -> member_sub` for display.
#[test]
fn an_installs_stamp_resolves_to_the_member_who_made_the_change() {
    let roster = household_roster();
    let scope = household();

    assert_eq!(scope.attributed_member(&roster, MY_INSTALL), Some(ME));
    assert_eq!(scope.attributed_member(&roster, MY_LAPTOP), Some(ME));
    assert_eq!(
        scope.attributed_member(&roster, PARTNER_INSTALL),
        Some(PARTNER)
    );

    // An install the roster does not name resolves to nothing: the cue falls back to "changed on
    // another device" rather than guessing a member.
    assert_eq!(scope.attributed_member(&roster, "ffffffffffffffff"), None);

    // And in account scope there is nobody to attribute to, whatever the object says.
    assert_eq!(personal().attributed_member(&roster, MY_INSTALL), None);
}

/// The roster round-trips, merges by union, and refuses to carry an attribution it cannot vouch
/// for — an entry for an install the roster does not name, or a value that would break the
/// document for every other computer.
#[test]
fn the_roster_keeps_attribution_through_a_round_trip_and_drops_what_it_cannot_vouch_for() {
    let roster = household_roster();
    assert_eq!(
        Roster::parse(&roster.body()).expect("it re-parses"),
        roster,
        "the object a household writes is the object it reads"
    );

    let stray = format!(
        "{{\"installs\":[\"{MY_INSTALL}\"],\"members\":{{\"{PARTNER_INSTALL}\":\"{PARTNER}\",\
          \"{MY_INSTALL}\":\"a\\\"b\"}},\"v\":1}}"
    );
    let parsed = Roster::parse(stray.as_bytes()).expect("a stray entry is dropped, not refused");
    assert_eq!(parsed.installs, vec![MY_INSTALL.to_string()]);
    assert_eq!(
        household().attributed_member(&parsed, MY_INSTALL),
        None,
        "a subject that could break the JSON this file formats is dropped"
    );

    // AD-13's prune keeps the attribution of the installs it keeps.
    let pruned = household_roster().retaining([MY_INSTALL.to_string()]);
    assert_eq!(pruned.installs, vec![MY_INSTALL.to_string()]);
    assert_eq!(household().attributed_member(&pruned, MY_INSTALL), Some(ME));
    assert_eq!(household().attributed_member(&pruned, MY_LAPTOP), None);
}

// --------------------------------------------------------------------------------------------
// AC 3: the read-only guard (HD-9)
// --------------------------------------------------------------------------------------------

/// AC: every write on a read-only household dataset returns
/// `AppError::Household { code: "household_read_only" }` and captures NOTHING into `sync_log`.
#[test]
fn a_read_only_household_refuses_every_write_and_logs_nothing() {
    let mut harness = Harness::in_scope(&household());
    harness
        .dataset
        .write(|tx| fixtures::insert_home_widget(tx, "w_000000000001", 1))
        .expect("a writable household commits");
    let before = crate::db::sync_capture::all_messages(harness.conn())
        .expect("the log reads")
        .len();
    assert!(before > 0, "the baseline write really was captured");

    harness.dataset.read_only = ReadOnly::Household;

    let refused = harness
        .dataset
        .write(|tx| fixtures::insert_home_widget(tx, "w_000000000002", 2))
        .expect_err("a read-only household refuses");

    match &refused {
        AppError::Household {
            code,
            message,
            recoverable,
        } => {
            assert_eq!(code, HOUSEHOLD_READ_ONLY_CODE);
            assert!(!recoverable, "retrying does not restore a lapsed plan");
            assert!(
                !message.contains(HID),
                "a refusal never carries the household id (NFR-5)"
            );
        }
        other => panic!("a read-only household must refuse as a household error: {other:?}"),
    }

    // Nothing ran: no row, and above all no message in a log that could never be published.
    let widgets: i64 = harness
        .conn()
        .query_row("SELECT COUNT(*) FROM home_widgets", [], |row| row.get(0))
        .expect("the widget count reads");
    assert_eq!(widgets, 1, "the closure must not have run at all");
    assert_eq!(
        crate::db::sync_capture::all_messages(harness.conn())
            .expect("the log reads")
            .len(),
        before,
        "HD-9: no capture into a log that can never publish"
    );

    // And it is the DATASET's mode, not a per-call argument: clearing it makes writes work again,
    // which is what the grace -> active transition has to do without reopening anything.
    harness.dataset.read_only = ReadOnly::No;
    harness
        .dataset
        .write(|tx| fixtures::insert_home_widget(tx, "w_000000000003", 3))
        .expect("a household that is active again commits");
}

/// A personal dataset is never read-only, and the default is writable: a field that defaulted the
/// other way would make every existing dataset refuse its own writes.
#[test]
fn a_dataset_is_writable_unless_something_says_otherwise() {
    assert_eq!(ReadOnly::default(), ReadOnly::No);

    let harness = Harness::in_scope(&personal());
    harness
        .dataset
        .write(|tx| fixtures::insert_home_widget(tx, "w_000000000001", 1))
        .expect("an account dataset writes");
}
