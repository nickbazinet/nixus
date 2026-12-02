use rusqlite::params;
use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::ai::AiProvider;
use crate::db::test_dataset::migrated_dataset;

fn dataset() -> (TempDir, ActiveDataset) {
    let dir = TempDir::new().expect("temp dir");
    let conn = migrated_dataset(&dir.path().join("nixus.db"));
    (
        dir,
        ActiveDataset {
            read_only: crate::db::ReadOnly::No,
            id: Some("home-test".to_string()),
            conn: Some(conn),
            capture: None,
        },
    )
}

fn conversation(active: &ActiveDataset, agent: &str) -> i64 {
    active
        .write(|tx| chat_db::create_conversation(tx, Some("t"), agent))
        .expect("conversation")
        .id
}

fn net_worth_widget(component: &str) -> Value {
    json!({
        "component": component,
        "title": "Net Worth",
        "dataBinding": { "source": "net_worth_history", "params": { "months": 6 } }
    })
}

/// `(entity_type, entity_id, action, old_value, new_value)`.
type AuditRow = (String, i64, String, Option<String>, Option<String>);

fn audit_rows(active: &ActiveDataset) -> Vec<AuditRow> {
    let conn = active.conn.as_ref().unwrap();
    let mut stmt = conn
        .prepare("SELECT entity_type, entity_id, action, old_value, new_value FROM audit_log ORDER BY id")
        .unwrap();
    stmt.query_map([], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
    })
    .unwrap()
    .collect::<Result<Vec<_>, _>>()
    .unwrap()
}

fn widgets(active: &ActiveDataset) -> Vec<crate::models::StoredHomeWidget> {
    home_db::list_widgets(active.conn.as_ref().unwrap()).unwrap()
}

fn seed_widgets(active: &ActiveDataset, count: usize) -> Vec<String> {
    for _ in 0..count {
        active
            .write(|tx| {
                home_db::apply_change(
                    tx,
                    &SurfaceChange::Add {
                        widget: validate::validate_widget(&net_worth_widget("LineChart")).unwrap(),
                    },
                )
            })
            .expect("the widget seeds");
    }

    widgets(active)
        .into_iter()
        .map(|widget| widget.widget_key)
        .collect()
}

/// FR-4/FR-6/FR-9 end to end on the confirm side: each confirmed change persists, writes exactly
/// one `home_widget` audit row with its prior and new state, and tells the conversation.
#[test]
fn confirmed_add_modify_and_remove_each_persist_and_audit_once() {
    let (_dir, active) = dataset();
    let conv = conversation(&active, HOME_AGENT_ID);

    confirm_change(
        &active,
        &json!({ "op": "add", "widget": net_worth_widget("LineChart") }),
        conv,
    )
    .expect("add confirms");
    let added = widgets(&active);
    assert_eq!(added.len(), 1);

    confirm_change(
        &active,
        &json!({ "op": "modify", "widget_id": added[0].widget_key, "widget": net_worth_widget("BarChart") }),
        conv,
    )
    .expect("modify confirms");
    let modified = widgets(&active);
    assert_eq!(modified[0].widget_key, added[0].widget_key);
    assert_eq!(modified[0].position, added[0].position);
    assert!(modified[0].spec_json.contains("BarChart"));

    confirm_change(
        &active,
        &json!({ "op": "remove", "widget_id": added[0].widget_key, "title": "Net Worth" }),
        conv,
    )
    .expect("remove confirms");
    assert!(widgets(&active).is_empty());

    let audit = audit_rows(&active);
    assert_eq!(audit.len(), 3, "exactly one audit row per change");
    let entity = added[0].id;
    assert_eq!(
        (audit[0].0.as_str(), audit[0].1, audit[0].2.as_str()),
        ("home_widget", entity, "create")
    );
    assert!(audit[0].3.is_none() && audit[0].4.as_deref().unwrap().contains("LineChart"));
    assert_eq!(audit[1].2, "update");
    assert!(audit[1].3.as_deref().unwrap().contains("LineChart"));
    assert!(audit[1].4.as_deref().unwrap().contains("BarChart"));
    assert_eq!(audit[2].2, "delete");
    assert!(audit[2].3.as_deref().unwrap().contains("BarChart") && audit[2].4.is_none());

    let replies =
        chat_db::get_conversation_messages_for_ai(active.conn.as_ref().unwrap(), conv).unwrap();
    assert_eq!(replies.len(), 3);
    assert!(replies[0].content.contains("Net Worth"));
}

/// A card's params crossed IPC: an edited card is refused exactly like an invalid model turn.
#[test]
fn a_tampered_or_stale_card_is_refused_and_nothing_changes() {
    let (_dir, active) = dataset();
    let conv = conversation(&active, HOME_AGENT_ID);

    let literal = json!({ "op": "add", "widget": {
        "component": "Metric", "title": "Net worth", "value": 4210000,
        "dataBinding": { "source": "net_worth_history" }
    }});
    assert!(confirm_change(&active, &literal, conv).is_err());

    let stale = json!({ "op": "remove", "widget_id": "w_deadbeef0000", "title": "Gone" });
    assert!(confirm_change(&active, &stale, conv).is_err());

    assert!(widgets(&active).is_empty());
    assert!(audit_rows(&active).is_empty());
}

#[test]
fn a_card_from_outside_the_home_composer_is_refused() {
    let (_dir, active) = dataset();
    let chat = conversation(&active, "budget-helper");

    let error = confirm_change(
        &active,
        &json!({ "op": "add", "widget": net_worth_widget("LineChart") }),
        chat,
    )
    .expect_err("only Home conversations confirm Home changes");
    assert!(matches!(error, AppError::Validation { .. }));
    assert!(confirm_change(
        &active,
        &json!({ "op": "add", "widget": net_worth_widget("LineChart") }),
        9_999
    )
    .is_err());
    assert!(widgets(&active).is_empty());
}

/// FR-2 NFR at confirm time: a card drawn under the cap cannot push the surface past it.
#[test]
fn confirming_past_the_cap_is_refused() {
    let (_dir, active) = dataset();
    let conv = conversation(&active, HOME_AGENT_ID);
    let conn = active.conn.as_ref().unwrap();
    for i in 0..validate::MAX_WIDGETS {
        conn.execute(
            "INSERT INTO home_widgets (widget_key, position, spec_json) VALUES (?1, ?2, ?3)",
            params![
                format!("w_{i}"),
                i as i64,
                net_worth_widget("LineChart").to_string()
            ],
        )
        .unwrap();
    }

    let error = confirm_change(
        &active,
        &json!({ "op": "add", "widget": net_worth_widget("LineChart") }),
        conv,
    )
    .expect_err("capped");
    match error {
        AppError::Validation { message, .. } => assert!(message.contains("too many widgets")),
        other => panic!("expected validation, got {other:?}"),
    }
    assert_eq!(widgets(&active).len(), validate::MAX_WIDGETS);
}

/// FR-4: the proposal reaches the user as the existing ```action``` fence, whose params are exactly
/// what the confirm path re-validates.
#[test]
fn a_proposal_is_written_as_an_action_fence_the_confirm_path_accepts() {
    let change = SurfaceChange::Add {
        widget: validate::validate_widget(&net_worth_widget("LineChart")).unwrap(),
    };
    let (outcome, content, _) = reply_for(GenerationOutcome::Proposal(change));
    assert_eq!(outcome, "proposal");

    let body = content
        .strip_prefix("```action\n")
        .and_then(|rest| rest.strip_suffix("\n```"))
        .expect("fenced");
    let payload: Value = serde_json::from_str(body).expect("JSON");
    assert_eq!(payload["action"], true);
    assert_eq!(payload["action_type"], HOME_SURFACE_ACTION);
    assert_eq!(payload["display"]["label"], "Add widget: Net Worth");
    assert!(validate::validate_change(&payload["params"], &[]).is_ok());
}

#[test]
fn non_proposals_never_carry_an_action_fence() {
    for outcome in [
        GenerationOutcome::Failed,
        GenerationOutcome::Message("Car data isn't available here.".to_string()),
        GenerationOutcome::Ambiguous(vec!["A".to_string(), "B".to_string()]),
        GenerationOutcome::NoMatch(vec![]),
    ] {
        let (_, content, _) = reply_for(outcome);
        assert!(!content.contains("```action"), "{content}");
    }
    assert_eq!(reply_for(GenerationOutcome::Failed).1, FAILED_TEXT);
}

#[test]
fn each_eligibility_maps_to_its_own_composer_state() {
    let hosted = |e| access_state(ComposerAccess::Hosted(e));
    assert_eq!(hosted(HostedEligibility::Eligible), "available");
    assert_eq!(hosted(HostedEligibility::SignedOut), "signed_out");
    assert_eq!(hosted(HostedEligibility::NotPremium), "not_premium");
    assert_eq!(hosted(HostedEligibility::QuotaExhausted), "quota_exhausted");
    assert_eq!(
        hosted(HostedEligibility::ReauthenticationRequired),
        "reauthentication_required"
    );
    assert_eq!(hosted(HostedEligibility::Unavailable), "unavailable");
    assert_eq!(access_state(ComposerAccess::LocalProfile), "local_profile");
}

/// The hosted session is account-wide and survives a switch to a local profile, so the profile is
/// checked first: a local profile is locked even beside a premium session, and only a cloud profile
/// signed in as its own account goes on to the hosted check at all.
#[test]
fn a_local_profile_is_locked_whatever_the_account_session_says() {
    assert_eq!(
        profile_access(DatasetKind::Local, false),
        Some(ComposerAccess::LocalProfile)
    );
    assert_eq!(
        profile_access(DatasetKind::Local, true),
        Some(ComposerAccess::LocalProfile)
    );
    assert_eq!(
        profile_access(DatasetKind::CloudLinked, false),
        Some(ComposerAccess::Hosted(HostedEligibility::SignedOut))
    );
    assert_eq!(profile_access(DatasetKind::CloudLinked, true), None);
}

/// A send from a local profile is refused before any write or AI call, as a lock, not an outage.
///
/// Billing AD-12 applies to this message too: the code stays `premium_required`, and the sentence
/// may not say the word — a user reading it may well be a paying subscriber who simply opened a
/// local profile.
#[test]
fn a_send_from_a_local_profile_is_refused_as_premium_required() {
    match authorize_access(ComposerAccess::LocalProfile) {
        Err(AppError::HostedAi { code, message, .. }) => {
            assert_eq!(code, "premium_required");
            assert!(
                !message.to_lowercase().contains("premium"),
                "a plan lock must not be worded as a premium lock: {message}"
            );
            assert!(message.contains("Nixus Cloud AI"), "{message}");
        }
        other => panic!("expected a plan lock, got {other:?}"),
    }
    assert!(authorize_access(ComposerAccess::Hosted(HostedEligibility::Eligible)).is_ok());
}

/// The closed wire union the frontend switches on, asserted as closed: billing E2 adds no member,
/// so `src/lib/types.ts`'s `HomeComposerAccess`, `homeSurface.ts`'s `CONFIRMED_NOT_PREMIUM` and
/// `useHome.ts`'s `LOCKING_CODES` need no change. A new member here without updating those four
/// files would render a raw key or silently unlock a locked composer.
#[test]
fn the_composer_access_union_is_closed_at_the_members_the_frontend_knows() {
    let mut states: Vec<&str> = [
        HostedEligibility::Eligible,
        HostedEligibility::SignedOut,
        HostedEligibility::NotPremium,
        HostedEligibility::QuotaExhausted,
        HostedEligibility::ReauthenticationRequired,
        HostedEligibility::Unavailable,
    ]
    .into_iter()
    .map(|eligibility| access_state(ComposerAccess::Hosted(eligibility)))
    .collect();
    states.push(access_state(ComposerAccess::LocalProfile));
    states.sort_unstable();

    assert_eq!(
        states,
        [
            "available",
            "local_profile",
            "not_premium",
            "quota_exhausted",
            "reauthentication_required",
            "signed_out",
            "unavailable",
        ],
        "the wire union the frontend switches on changed"
    );
}

fn byo_client() -> AiProvider {
    AiProvider::OpenAI(async_openai::Client::with_config(
        async_openai::config::OpenAIConfig::new().with_api_key("sk-valid-looking-key"),
    ))
}

/// The revised FR-11: a configured BYO provider reads as `true` regardless of what else is in
/// `AiState`, and as `false` once cleared — the exact signal `get_ai_config` reports to the
/// frontend, read here so a local or non-premium profile can unlock the composer through it.
#[test]
fn byo_configured_reads_the_provider_slot_directly() {
    let configured = Mutex::new(AiState {
        provider: Some(byo_client()),
    });
    assert!(byo_configured(&configured).unwrap());

    let cleared = Mutex::new(AiState { provider: None });
    assert!(!byo_configured(&cleared).unwrap());
}

/// A presentation edit is a plain local write — no AI, no eligibility gate, no Home conversation —
/// so the only thing that can refuse it is a value outside its own range, named by field.
#[test]
fn presentation_edits_refuse_out_of_range_values_and_write_nothing() {
    let (_dir, active) = dataset();
    let key = seed_widgets(&active, 1).remove(0);

    for span in [0_i64, 3, -1] {
        match span_presentation(&active, &key, span) {
            Err(AppError::Validation { field, .. }) => assert_eq!(field.as_deref(), Some("span")),
            other => panic!("expected a span refusal for {span}, got {other:?}"),
        }
    }
    for accent in [-1_i64, 8] {
        match accent_presentation(&active, &key, Some(accent)) {
            Err(AppError::Validation { field, .. }) => assert_eq!(field.as_deref(), Some("accent")),
            other => panic!("expected an accent refusal for {accent}, got {other:?}"),
        }
    }
    let too_long = "x".repeat(validate::MAX_TITLE_CHARS + 1);
    match rename_presentation(&active, &key, Some(&too_long)) {
        Err(AppError::Validation { field, .. }) => assert_eq!(field.as_deref(), Some("title")),
        other => panic!("expected a title refusal, got {other:?}"),
    }

    let stored = widgets(&active).remove(0);
    assert_eq!(stored.span, 1);
    assert!(stored.accent.is_none() && stored.title_override.is_none());
    assert!(audit_rows(&active).is_empty(), "a refusal is never audited");
}

/// The accepted edges, plus the blank rename that hands the title back to the AI rather than
/// storing an empty string.
#[test]
fn presentation_edits_persist_and_a_blank_rename_clears_the_override() {
    let (_dir, active) = dataset();
    let key = seed_widgets(&active, 1).remove(0);

    span_presentation(&active, &key, 2).expect("full width");
    accent_presentation(&active, &key, Some(0)).expect("the first palette offset");
    accent_presentation(&active, &key, Some(7)).expect("the last palette offset");
    rename_presentation(&active, &key, Some("  Spending  ")).expect("a rename");

    let stored = widgets(&active).remove(0);
    assert_eq!(stored.span, 2);
    assert_eq!(stored.accent, Some(7));
    assert_eq!(stored.title_override.as_deref(), Some("Spending"));

    let longest = "x".repeat(validate::MAX_TITLE_CHARS);
    rename_presentation(&active, &key, Some(&longest)).expect("the title ceiling itself fits");
    accent_presentation(&active, &key, None).expect("back to the default palette");
    rename_presentation(&active, &key, Some("  ")).expect("blank clears rather than refuses");

    let cleared = widgets(&active).remove(0);
    assert!(cleared.accent.is_none() && cleared.title_override.is_none());

    rename_presentation(&active, &key, None).expect("None clears too");
    assert!(widgets(&active)[0].title_override.is_none());

    let audit = audit_rows(&active);
    assert_eq!(audit.len(), 8, "one audit row per accepted edit");
    assert!(audit
        .iter()
        .all(|row| row.0 == "home_widget" && row.2 == "update"));
}

#[test]
fn a_manual_reorder_persists_and_audits_only_the_widgets_that_moved() {
    let (_dir, active) = dataset();
    let keys = seed_widgets(&active, 3);

    reorder_presentation(&active, &keys).expect("the current order normalises the positions");
    let normalised = audit_rows(&active).len();

    let swapped = vec![keys[2].clone(), keys[1].clone(), keys[0].clone()];
    reorder_presentation(&active, &swapped).expect("a permutation applies");

    assert_eq!(
        widgets(&active)
            .into_iter()
            .map(|widget| widget.widget_key)
            .collect::<Vec<_>>(),
        swapped
    );
    assert_eq!(audit_rows(&active).len() - normalised, 2);
    assert!(reorder_presentation(&active, &keys[..1]).is_err());
}

/// A manual delete needs no conversation, no card and no AI gate — and it leaves the OTHER widgets
/// and their presentation choices alone, which is the part a shared `DELETE` could get wrong.
#[test]
fn a_manual_delete_removes_only_its_own_widget() {
    let (_dir, active) = dataset();
    let keys = seed_widgets(&active, 3);
    accent_presentation(&active, &keys[2], Some(4)).expect("a presentation choice to preserve");
    let before = audit_rows(&active).len();

    remove_widget(&active, &keys[1]).expect("the user's own widget is theirs to remove");

    let remaining = widgets(&active);
    assert_eq!(
        remaining
            .iter()
            .map(|widget| widget.widget_key.clone())
            .collect::<Vec<_>>(),
        vec![keys[0].clone(), keys[2].clone()]
    );
    assert_eq!(remaining[1].accent, Some(4));

    let audit = audit_rows(&active);
    assert_eq!(audit.len() - before, 1);
    assert_eq!(audit.last().expect("the delete row").2, "delete");
}

/// A widget a second computer already removed is refused rather than silently succeeding, so the
/// dialog cannot report a delete that never happened.
#[test]
fn deleting_an_absent_widget_is_refused() {
    let (_dir, active) = dataset();
    let keys = seed_widgets(&active, 1);

    assert!(remove_widget(&active, "w_gone").is_err());
    assert_eq!(widgets(&active).len(), 1);

    remove_widget(&active, &keys[0]).expect("the real one still removes");
    assert!(remove_widget(&active, &keys[0]).is_err(), "and only once");
}

/// The decision the Home bar acts on. Both ids must agree with the registry, because the frontend
/// switches on `kind` to pick which send command to call — a mismatch would send a dashboard ask
/// down the chat path.
#[test]
fn every_route_decision_names_an_agent_whose_registry_kind_matches() {
    for message in [
        "add a net worth widget",
        "what's my net worth",
        "",
        "Un tableau de mes 10 dernières dépenses",
    ] {
        let decision = crate::commands::home::route_home_message(message.to_string());
        let spec = crate::ai::agents::spec(&decision.agent_id).expect("a routed agent exists");

        assert_eq!(decision.kind, spec.kind.wire_name(), "message: {message}");
    }
}

#[test]
fn a_dashboard_ask_routes_to_the_surface_and_a_question_to_a_chat_agent() {
    let dashboard = crate::commands::home::route_home_message("add a spending chart".to_string());
    assert_eq!(dashboard.agent_id, crate::commands::home::HOME_AGENT_ID);
    assert_eq!(dashboard.kind, "surface");

    let question = crate::commands::home::route_home_message("what is my net worth".to_string());
    assert_eq!(question.agent_id, crate::ai::agents::DEFAULT_CHAT_AGENT_ID);
    assert_eq!(question.kind, "chat");
}

/// Rollback lever: neutralizing Step 4 means making every message route to the surface, which
/// restores today's behaviour without touching either send command. This pins that the surface
/// branch is reachable and names the composer, so that lever stays a one-line change.
#[test]
fn the_surface_branch_names_the_composer_conversation_owner() {
    let decision = crate::commands::home::route_home_message("add a widget".to_string());

    assert_eq!(decision.agent_id, "home-composer");
}
