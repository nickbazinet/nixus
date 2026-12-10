//! Story 40.3: what the assistant may read, say and capture when the HOUSEHOLD is the open ledger.
//!
//! Four claims, one per acceptance criterion, and each of them fails both ways:
//!
//! 1. the chat context reads the household ledger PLUS the contribution cache, labelled by display
//!    name, through the open dataset's connection and no path of its own (FR-16, HD-11);
//! 2. the system prompt states which ledger this is and names members by display name only
//!    (FR-43, FR-44);
//! 3. a chat in household view is never captured, so the partner's computer can never receive it —
//!    asserted against the REAL registry and the REAL capture hook, not a fake (FR-16);
//! 4. hosted-vs-BYO routing is scope-blind: `ai/backend.rs` names no household and no dataset, so
//!    a household turn is routed by the caller's own `hosted_ai` capability exactly as a personal
//!    one is (FR-44).

use std::collections::BTreeMap;

use rusqlite::Connection;
use tempfile::TempDir;

use crate::ai::chat::{self, HouseholdPrompt};
use crate::ai::context::{self, ContextProviderId, ProviderClock};
use crate::db::household::{replace_member_contributions, CachedContribution};
use crate::db::household_ai;
use crate::db::{test_dataset, ActiveDataset, ReadOnly};
use crate::sync::capture::Capture;
use crate::sync::scope::ScopedRegistry;

const ME: &str = "66666666-7777-8888-9999-000000000000";
const PARTNER: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const PARTNER_NAME: &str = "Émilie";

/// The bytes a personal dataset file is poisoned with: anything that opens it as a database fails.
const POISON: &[u8] = b"this is not a sqlite file and opening it must never be attempted";

fn clock() -> ProviderClock {
    ProviderClock {
        year: 2026,
        month: 12,
    }
}

/// A household dataset beside a POISONED personal one, which is how "no tool opens another
/// dataset" is asserted: the personal file is unopenable AND is compared byte for byte afterwards,
/// so a provider that reached for it would either fail or leave a trace.
struct Household {
    _dir: TempDir,
    conn: Connection,
    personal_path: std::path::PathBuf,
}

impl Household {
    fn open() -> Self {
        let dir = TempDir::new().expect("temp dir");
        let personal_path = dir.path().join("personal.db");
        std::fs::write(&personal_path, POISON).expect("the poisoned personal file writes");

        let conn = test_dataset::migrated_dataset(&dir.path().join("household.db"));
        conn.execute(
            "INSERT INTO accounts (name, institution, account_type, balance_cents, currency) \
             VALUES ('Joint Chequing', 'Desjardins', 'chequing', 450000, 'CAD')",
            [],
        )
        .expect("the joint account inserts");

        household_ai::record_member_names(
            &conn,
            &BTreeMap::from([
                (ME.to_string(), "Nick".to_string()),
                (PARTNER.to_string(), PARTNER_NAME.to_string()),
            ]),
        )
        .expect("the member names record");

        replace_member_contributions(
            &conn,
            PARTNER,
            &[
                CachedContribution {
                    member_sub: PARTNER.to_string(),
                    source_uuid: "uuid-tfsa".to_string(),
                    kind: "account".to_string(),
                    name: "Self-Managed TFSA".to_string(),
                    item_type: "investment".to_string(),
                    institution: Some("Questrade".to_string()),
                    currency: Some("CAD".to_string()),
                    balance_cents: Some(1_200_000),
                    value_cents: None,
                    as_of: "2026-12-01".to_string(),
                },
                CachedContribution {
                    member_sub: PARTNER.to_string(),
                    source_uuid: "uuid-gli".to_string(),
                    kind: "asset".to_string(),
                    name: "GLI 2019".to_string(),
                    item_type: "vehicle".to_string(),
                    institution: None,
                    currency: Some("CAD".to_string()),
                    balance_cents: None,
                    value_cents: Some(2_500_000),
                    as_of: "2026-11-28".to_string(),
                },
            ],
            "2026-12-02 10:00:00",
        )
        .expect("the contribution cache writes");

        Self {
            _dir: dir,
            conn,
            personal_path,
        }
    }

    fn assert_personal_untouched(&self) {
        assert_eq!(
            std::fs::read(&self.personal_path).expect("the personal file still reads"),
            POISON,
            "a chat tool must never open, read or write another dataset (HD-11)"
        );
    }
}

#[test]
fn the_account_and_net_worth_context_adds_the_contribution_cache_labelled_by_display_name() {
    let household = Household::open();

    let accounts = context::render(ContextProviderId::Accounts, &household.conn, &clock());
    assert!(accounts.contains("Joint Chequing"), "{accounts}");
    assert!(
        accounts.contains(&format!("[{PARTNER_NAME}] Self-Managed TFSA")),
        "a shared account is listed and labelled by its owner's display name: {accounts}"
    );
    assert!(
        accounts.contains("1200000 cents") && accounts.contains("as of 2026-12-01"),
        "the shared row carries its owner's amount and its own honest age: {accounts}"
    );

    let assets = context::render(ContextProviderId::Assets, &household.conn, &clock());
    assert!(
        assets.contains(&format!("[{PARTNER_NAME}] GLI 2019")),
        "{assets}"
    );
    assert!(
        assets.contains(&format!("- {PARTNER_NAME}: 3700000 cents")),
        "net worth adds each member's shared items as one figure, named: {assets}"
    );

    for section in [&accounts, &assets] {
        assert!(
            !section.contains(PARTNER) && !section.contains(ME),
            "a member is named by display name only, never by a subject: {section}"
        );
    }

    household.assert_personal_untouched();
}

/// The other direction, and the one that keeps every personal prompt exactly as it was: the cache
/// is empty in a personal dataset, so the sections are byte-identical to their pre-40.3 shape.
#[test]
fn a_personal_dataset_renders_no_shared_section_at_all() {
    let dir = TempDir::new().expect("temp dir");
    let conn = test_dataset::migrated_dataset(&dir.path().join("nixus.db"));

    let accounts = context::render(ContextProviderId::Accounts, &conn, &clock());
    let assets = context::render(ContextProviderId::Assets, &conn, &clock());

    assert_eq!(accounts, "Accounts:\n\n");
    assert_eq!(assets, "Assets:\n\n");
}

#[test]
fn the_household_system_prompt_states_the_scope_and_names_members_by_display_name_only() {
    let facts = HouseholdPrompt {
        member_names: vec!["Nick".to_string(), PARTNER_NAME.to_string()],
    };

    let parts = chat::build_system_prompt("budget-helper", "2026-12-02", "", Some(&facts))
        .expect("budget-helper is a chat agent");
    let household = parts.joined();
    assert!(
        household.contains("viewing their HOUSEHOLD"),
        "the prompt must say which ledger this is: {household}"
    );
    assert!(household.contains("Nick") && household.contains(PARTNER_NAME));
    assert!(
        !household.contains(PARTNER) && !household.contains(ME),
        "FR-44: display names only, no subject ever reaches the model"
    );
    assert!(
        household.contains("cannot see a member's personal ledger"),
        "{household}"
    );
    assert!(
        parts.volatile.starts_with("SCOPE:"),
        "the scope is the first line of the data section: {}",
        parts.volatile
    );
    let scope_end = parts
        .volatile
        .find("Today's date is")
        .expect("the date follows");
    assert!(
        parts.volatile[..scope_end].contains("viewing their HOUSEHOLD"),
        "the scope comes before the date and the data"
    );

    let personal = chat::build_system_prompt("budget-helper", "2026-12-02", "", None)
        .expect("budget-helper is a chat agent")
        .joined();
    assert!(
        !personal.contains("HOUSEHOLD") && !personal.contains("Nick"),
        "a personal turn is told nothing about a household: {personal}"
    );
}

/// The stable block is shared by every hosted user of an agent, so a household's scope, names and
/// the word itself must never be in it: the scope reaches the model only through the volatile block.
#[test]
fn the_household_scope_never_reaches_the_stable_block() {
    let facts = HouseholdPrompt {
        member_names: vec!["Nick".to_string(), PARTNER_NAME.to_string()],
    };

    for agent in ["budget-helper", "car-maintenance"] {
        let household =
            chat::build_system_prompt(agent, "2026-12-02", "", Some(&facts)).expect("a chat agent");
        let personal =
            chat::build_system_prompt(agent, "2026-12-02", "", None).expect("a chat agent");

        assert_eq!(household.stable, personal.stable, "{agent}");
        assert!(!household.stable.contains("HOUSEHOLD"), "{agent}");
        assert!(!household.stable.contains(PARTNER_NAME), "{agent}");
        assert!(
            household.stable.contains(chat::SCOPE_RULE),
            "{agent}: the stable block must still say what a SCOPE line means"
        );
    }
}

/// A household that has not resolved its roster yet still gets an honest prompt: no name is
/// invented, and no identifier stands in for one.
#[test]
fn an_unnamed_household_is_described_without_inventing_a_name() {
    let prompt = chat::build_system_prompt(
        "budget-helper",
        "2026-12-02",
        "",
        Some(&HouseholdPrompt {
            member_names: Vec::new(),
        }),
    )
    .expect("budget-helper is a chat agent")
    .joined();

    assert!(prompt.contains("the other member"), "{prompt}");
    assert!(prompt.contains("viewing their HOUSEHOLD"));
}

/// One member's computer, classified by a real scope, with the real capture hook installed.
fn dataset_in(registry: ScopedRegistry) -> (TempDir, ActiveDataset) {
    let dir = TempDir::new().expect("temp dir");
    let conn = test_dataset::migrated_dataset(&dir.path().join("nixus.db"));
    let capture = Capture::for_scope_registry(registry, &conn).expect("capture is built");
    capture.attach(&conn).expect("the hook is installed");

    (
        dir,
        ActiveDataset {
            id: Some("dataset".to_string()),
            conn: Some(conn),
            capture: Some(capture),
            read_only: ReadOnly::No,
        },
    )
}

fn send_one_chat_turn(dataset: &ActiveDataset) {
    dataset
        .write(|tx| {
            let conversation =
                crate::db::chat::create_conversation(tx, Some("What do we owe?"), "budget-helper")?;
            crate::db::chat::insert_message(
                tx,
                conversation.id,
                "user",
                "What do we owe on the shared card?",
                "chat",
            )?;
            Ok(())
        })
        .expect("the chat write succeeds");
}

fn sync_log_rows(dataset: &ActiveDataset) -> i64 {
    dataset
        .conn
        .as_ref()
        .expect("a connection")
        .query_row("SELECT COUNT(*) FROM sync_log", [], |row| row.get(0))
        .expect("the count reads")
}

#[test]
fn a_chat_in_household_view_is_never_captured_so_the_partner_can_never_see_it() {
    for table in ["chat_conversations", "chat_messages"] {
        let rule = ScopedRegistry::HOUSEHOLD
            .table(table)
            .unwrap_or_else(|| panic!("{table} is classified in the household overlay"));
        assert!(
            !ScopedRegistry::HOUSEHOLD.travels(table),
            "{table} must be LocalOnly in household scope (FR-16), got {rule:?}"
        );
    }

    let (_dir, household) = dataset_in(ScopedRegistry::HOUSEHOLD);
    send_one_chat_turn(&household);
    assert_eq!(
        sync_log_rows(&household),
        0,
        "a household chat turn must leave nothing for any peer to pull (FR-16)"
    );

    // Fails the other way too: the same write in personal scope IS captured, so the assertion
    // above is about the overlay and not about chat writes being uncaptured everywhere.
    let (_personal_dir, personal) = dataset_in(ScopedRegistry::PERSONAL);
    send_one_chat_turn(&personal);
    assert!(
        sync_log_rows(&personal) > 0,
        "personal chat still syncs between the member's own computers"
    );
}

/// A tool step is a chat row like any other: native tool use added row shapes, not a table, so a
/// household turn that looks things up and proposes a change still leaves nothing for a peer.
#[test]
fn tool_rows_in_household_view_write_no_sync_log_rows() {
    use crate::ai::chat_rows::{encode_call, encode_results, StoredResult, StoredToolUse};

    let tool_turn = |dataset: &ActiveDataset| {
        dataset
            .write(|tx| {
                let conversation =
                    crate::db::chat::create_conversation(tx, Some("Lookups"), "budget-helper")?;
                let id = conversation.id;
                crate::db::chat::insert_message(tx, id, "user", "Compare months", "chat")?;
                crate::db::chat::insert_message(
                    tx,
                    id,
                    "assistant",
                    &encode_call(
                        "Checking.",
                        vec![StoredToolUse {
                            id: "tooluse_a".to_string(),
                            name: "query_expenses".to_string(),
                            input: serde_json::json!({ "limit": 5 }),
                        }],
                    ),
                    "tool_call",
                )?;
                crate::db::chat::insert_message(
                    tx,
                    id,
                    "user",
                    &encode_results(vec![StoredResult {
                        id: "tooluse_a".to_string(),
                        is_error: false,
                        text: "2 expense(s) found".to_string(),
                        summary: None,
                        outcome: None,
                        memory: None,
                    }]),
                    "tool_result",
                )?;
                Ok(())
            })
            .expect("the tool rows write")
    };

    let (_dir, household) = dataset_in(ScopedRegistry::HOUSEHOLD);
    tool_turn(&household);
    assert_eq!(sync_log_rows(&household), 0);

    let (_personal_dir, personal) = dataset_in(ScopedRegistry::PERSONAL);
    tool_turn(&personal);
    assert!(
        sync_log_rows(&personal) > 0,
        "personal tool rows sync like the rest of the chat"
    );
}

/// FR-44: provider routing is the CALLER's own capability question, and nothing about which ledger
/// is open may enter it. Asserted on the source because the claim is an absence: a household turn
/// and a personal turn reach `ai::backend` through the same path with the same inputs.
#[test]
fn the_hosted_versus_byo_routing_never_asks_which_ledger_is_open() {
    let source = std::fs::read_to_string(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/ai/backend.rs"),
    )
    .expect("the backend source reads");

    for needle in [
        "household",
        "Household",
        "ActiveDataset",
        "DatasetKind",
        "ScopedRegistry",
    ] {
        assert!(
            !source.contains(needle),
            "ai/backend.rs names {needle}: hosted-vs-BYO routing must stay scope-blind"
        );
    }
    assert!(
        source.contains("hosted_ai"),
        "the routing is still the caller's own hosted_ai capability"
    );
}
