mod account_contract;
mod ai;
mod app_migration;
mod avatar_store;
mod billing_client;
mod budget;
mod cloud_profile;
mod commands;
mod credentials;
mod datasets;
mod db;
mod entitlements;
mod error;
mod financial_health;
mod home_surface;
mod household;
mod json_store;
mod maintenance;
mod models;
mod profile_client;
mod profile_store;
mod projects;
mod statement_cache;
mod stock;
mod sync;
mod tfsa;

use db::{ActiveDataset, DbState};
use std::sync::Mutex;
use tauri::Manager;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut builder = tauri::Builder::default();

    // Single-instance must precede deep-link so a Windows nixus:// launch is
    // forwarded into the running process instead of spawning a second window.
    #[cfg(desktop)]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            // Log the argv count only: argv carries the callback URL, which contains
            // the single-use authorization code and the CSRF state.
            info!(
                "Second instance intercepted ({} argv entries); focusing main window",
                argv.len()
            );
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }));
    }

    builder
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            let app_handle = app.handle().clone();

            let app_data_dir =
                datasets::global_root(&app_handle).expect("failed to resolve app data dir");

            // Strictly first: the whole app-data root is relocated from the
            // pre-Nixus bundle identifier by an atomic rename, which is only
            // possible while the new root does not exist yet. Creating the
            // directory, opening a log file in it, or touching a database under it
            // would each permanently strand the user's existing installation.
            let migration = app_migration::migrate_from_legacy_identity(
                &app_data_dir,
                datasets::legacy_global_root(&app_handle)
                    .expect("failed to resolve the legacy app data dir")
                    .as_deref(),
            )
            .expect("failed to migrate existing application data");

            // Ensure data directory exists before tracing tries to write logs
            std::fs::create_dir_all(&app_data_dir)
                .expect("failed to create app data dir");

            // Set up tracing with file output
            let file_appender = tracing_appender::rolling::daily(&app_data_dir, "nixus.log");
            tracing_subscriber::fmt()
                .with_writer(file_appender)
                .with_env_filter(EnvFilter::new("info"))
                .with_ansi(false)
                .init();

            // The migration must precede this subscriber, so its outcome travels
            // back here to be reported rather than logged where it happened.
            if migration.is_noop() {
                info!("No legacy application data to migrate");
            } else {
                if let Some(moved_from) = &migration.root_moved_from {
                    info!(
                        "Moved existing application data from {:?} to {:?}",
                        moved_from, app_data_dir
                    );
                }
                if !migration.databases_renamed.is_empty() {
                    info!(
                        "Renamed {} legacy dataset database(s) to {}",
                        migration.databases_renamed.len(),
                        datasets::DB_FILE_NAME
                    );
                }
                if let Some(legacy_root) = &migration.root_collision {
                    tracing::warn!(
                        "An entire pre-Nixus installation is still at {:?} because {:?} already exists; both were left untouched and the existing one is in use. Merging them needs a human decision",
                        legacy_root,
                        app_data_dir
                    );
                }
                for dir in &migration.database_collisions {
                    tracing::warn!(
                        "{:?} holds both a legacy and a Nixus database; the Nixus one is in use and the legacy file was left untouched for review",
                        dir
                    );
                }
            }

            // AD-4: the registry must exist, or hard-fail visibly, before any UI
            // renders. A corrupt file crashes here rather than being recreated,
            // which would orphan every non-default dataset it recorded.
            // Placed after the tracing subscriber is initialized above, so a
            // warning about a skipped registry entry actually reaches the log file.
            let registered_datasets = datasets::bootstrap_registry(&app_handle)
                .expect("dataset registry is corrupt or unreadable");

            // AD-6's orphan sweep, and the reason it sits here: it needs the registry that was
            // just bootstrapped, and the ids it compares against are the only record of which
            // local documents still have a dataset. Non-fatal and logged once — a demographic
            // document outliving its profile is a privacy defect, not a reason to refuse launch,
            // and the next launch retries.
            match profile_store::sweep_local_orphans(
                &profile_store::profiles_dir(&app_data_dir),
                &registered_datasets
                    .iter()
                    .map(|dataset| dataset.id.clone())
                    .collect::<Vec<_>>(),
            ) {
                Ok(removed) if !removed.is_empty() => info!(
                    "Removed {} orphaned local profile document(s)",
                    removed.len()
                ),
                Ok(_) => {}
                Err(e) => tracing::warn!(
                    "Orphaned local profile documents could not be swept and will be retried on the next launch ({})",
                    e
                ),
            }

            // Must happen before any credential access. Debug builds get a file store
            // so `tauri dev` rebuilds do not re-trigger macOS Keychain prompts.
            credentials::install_store(&app_data_dir)
                .expect("failed to initialize the credential store");

            // Where the entitlement statement cache lives, recorded before the first capability
            // check. `entitlements::account_capabilities` has no `AppHandle` to resolve it from —
            // `sync/gate.rs`'s `CapabilitySource` gives it no arguments — so an uninstalled root
            // is a gate that grants nothing, which is the correct fail-closed answer but a
            // permanent one. Non-fatal and infallible: the directory is created on first write.
            statement_cache::install_root(&app_data_dir);

            // After the keychain store above and before `init_ai_client` below, which
            // is the first reader: a credential still under the legacy service would
            // otherwise present as "AI not configured" for this whole run.
            let credentials = credentials::migrate_legacy_ai_credentials(
                &registered_datasets
                    .iter()
                    .map(|dataset| dataset.id.clone())
                    .collect::<Vec<_>>(),
            );
            if !credentials.is_noop() {
                info!(
                    "Migrated AI credentials: {} moved, {} already present under the Nixus service",
                    credentials.moved, credentials.superseded
                );
                for failure in &credentials.failures {
                    tracing::warn!(
                        "An AI credential could not be migrated and will be retried on the next launch ({})",
                        failure
                    );
                }
            }

            // Managed empty, then filled by the very same locked hot-swap the
            // picker will use later: startup gets no privileged path of its own.
            app.manage(DbState(Mutex::new(ActiveDataset {
            read_only: crate::db::ReadOnly::No,
                id: None,
                conn: None,
                capture: None,
            })));

            // Managed before the first selection, not after: `select_dataset_now` stops
            // and starts the sync actor through this state, and reading an unmanaged Tauri
            // state panics. It also means the default dataset's actor is started by the
            // same path every later switch uses, with no startup-only variant.
            app.manage(commands::sync::SyncSupervisor::default());
            // One claim ledger for the whole process, so the two commands that schedule household
            // transfers and the sign-in discovery cannot duplicate one (FR-3, FR-5, FR-10).
            app.manage(household::lifecycle::shared_ledger());

            // Depends on bootstrap_registry above: select_dataset_now reads the
            // registry via load_registry, which never creates datasets.json.
            commands::datasets::select_dataset_now(&app_handle, datasets::DEFAULT_DATASET_ID)
                .expect("failed to select the default dataset");

            info!("Nixus started, database initialized");

            // HD-10, after the first selection and never awaited: a departure interrupted by a
            // crash is finished from its own durable marker, with no service call and no
            // membership left to consult. Launch must not wait for it (NFR-8) and must not be
            // failed by it — the marker is what the next launch retries from.
            commands::household::spawn_departure_recovery(&app_handle);

            // FR-19, and never awaited by launch either (NFR-8): the shared-item projection is
            // published from the app's own lifecycle rather than from any screen, so a member's
            // partner sees their balances whichever view is open. It makes no request at all
            // until there is a household, an `active` membership and an actual change.
            household::publisher::spawn(&app_handle);

            // Initialize AI client synchronously using the active dataset's config.
            // The snapshot is taken in its own scope so the database lock is
            // released before the client's async setup runs below.
            let ai_config = {
                let state = app_handle.state::<DbState>();
                let active = state.0.lock().expect("database lock poisoned");
                let conn = active
                    .conn
                    .as_ref()
                    .expect("the default dataset was just selected");
                ai::read_ai_config(conn)
            };
            let ai_state = tauri::async_runtime::block_on(ai::init_ai_client(
                &ai_config,
                datasets::DEFAULT_DATASET_ID,
            ));
            info!("AI client initialized");

            app.manage(Mutex::new(ai_state));
            app.manage(ai::chat_stream::ChatRuns::default());
            app.manage(commands::auth::PendingLogin::default());
            app.manage(commands::auth_listener::LoopbackListener::default());

            let catalog_data_dir = app_data_dir.clone();
            maintenance::catalog::spawn_background_catalog_refresh(catalog_data_dir);

            commands::stock::spawn_startup_refresh(app_handle);

            // Placed after the tracing subscriber is initialized above, so deep-link
            // log lines actually reach the log file.
            {
                use tauri_plugin_deep_link::DeepLinkExt;

                #[cfg(any(target_os = "linux", all(debug_assertions, windows)))]
                if let Err(e) = app.deep_link().register_all() {
                    tracing::warn!("Runtime deep link scheme registration failed: {}", e);
                }

                let deep_link_handle = app.handle().clone();
                app.deep_link().on_open_url(move |event| {
                    for url in event.urls() {
                        commands::auth::dispatch_deep_link_url(
                            &deep_link_handle,
                            url.as_str(),
                            commands::auth::CallbackChannel::DeepLinkOpenUrl,
                        );
                    }
                });

                if let Ok(Some(urls)) = app.deep_link().get_current() {
                    let cold_start_handle = app.handle().clone();
                    for url in urls {
                        commands::auth::dispatch_deep_link_url(
                            &cold_start_handle,
                            url.as_str(),
                            commands::auth::CallbackChannel::DeepLinkColdStart,
                        );
                    }
                }
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_db_status,
            commands::datasets::select_dataset,
            commands::datasets::list_datasets,
            commands::datasets::create_dataset,
            commands::datasets::rename_dataset,
            commands::datasets::delete_dataset,
            commands::datasets::check_picker_gate,
            commands::datasets::mark_picker_passed,
            commands::datasets::get_active_profile,
            commands::datasets::get_active_dataset_id,
            commands::budget::create_budget_group,
            commands::budget::get_budget_groups,
            commands::budget::get_budget_groups_for_month,
            commands::budget::create_budget_category,
            commands::budget::create_budget_category_quick,
            commands::budget::get_budget_categories,
            commands::budget::reorder_budget_categories,
            commands::budget::move_budget_category,
            commands::budget::update_budget_group,
            commands::budget::update_budget_category,
            commands::budget::delete_budget_category,
            commands::budget::delete_budget_group,
            commands::budget::get_budget_status,
            commands::budget::get_all_budget_categories,
            commands::budget_template::import_budget_template,
            commands::budget_template::export_budget_template,
            commands::budget_template::list_system_templates,
            commands::budget_template::get_system_template_detail,
            commands::budget_template::apply_system_template,
            commands::expense::create_expense,
            commands::expense::get_expenses,
            commands::expense::get_latest_expense,
            commands::expense::update_expense,
            commands::expense::delete_expense,
            commands::account::create_account,
            commands::account::get_accounts,
            commands::account::update_account_balance,
            commands::account::update_account,
            commands::account::set_account_share_with_household,
            commands::account::delete_account,
            commands::asset::create_asset,
            commands::asset::get_assets,
            commands::asset::update_asset_value,
            commands::asset::update_asset,
            commands::asset::set_asset_share_with_household,
            commands::asset::delete_asset,
            commands::stock::search_stocks,
            commands::stock::get_stock_quote,
            commands::stock::create_stock_asset,
            commands::stock::update_stock_quantity,
            commands::stock::update_stock_account,
            commands::stock::refresh_stock_prices,
            commands::dashboard::get_budget_summary,
            commands::dashboard::get_top_budget_categories,
            commands::dashboard::get_spending_breakdown,
            commands::net_worth::get_current_net_worth,
            commands::net_worth::get_recent_net_worth_snapshots,
            commands::net_worth::record_net_worth_snapshot,
            commands::net_worth::get_net_worth_history,
            commands::net_worth::get_net_worth_change,
            commands::import::validate_cc_file,
            commands::import::save_import_clipboard_image,
            commands::import::import_cc_statement,
            commands::import::confirm_import,
            commands::ai_memory::get_ai_memory_status,
            commands::ai_memory::set_ai_memory_enabled,
            commands::ai_memory::forget_all_ai_memories,
            commands::ai_memory::undo_ai_memory_change,
            commands::chat::send_chat_message,
            commands::chat::retry_chat_turn,
            commands::chat::regenerate_chat_turn,
            commands::chat::cancel_chat_turn,
            commands::chat::validate_chat_attachment,
            commands::chat::get_chat_messages,
            commands::chat::get_chat_transcript,
            commands::chat::execute_chat_action,
            commands::chat::record_chat_action_cancelled,
            commands::chat::list_conversations,
            commands::chat::list_agents,
            commands::home::get_home_surface,
            commands::home::get_home_composer_access,
            commands::home::send_home_composer_message,
            commands::home::route_home_message,
            commands::home::reorder_home_widgets,
            commands::home::delete_home_widget,
            commands::home::rename_home_widget,
            commands::home::set_home_widget_span,
            commands::home::set_home_widget_accent,
            commands::onboarding::check_onboarding_status,
            commands::onboarding::complete_onboarding,
            commands::income::create_income_source,
            commands::income::get_income_sources,
            commands::income::update_income_source,
            commands::income::delete_income_source,
            commands::income::create_income_entry,
            commands::income::update_income_entry,
            commands::income::delete_income_entry,
            commands::income::get_income_entries,
            commands::income::get_income_entries_by_month,
            commands::income::get_income_total,
            commands::income::get_income_source_year_totals,
            commands::recurring::create_recurring_template,
            commands::recurring::get_recurring_templates,
            commands::recurring::update_recurring_template,
            commands::recurring::delete_recurring_template,
            commands::recurring::apply_recurring_expenses,
            commands::recurring_income::create_recurring_income_template,
            commands::recurring_income::get_recurring_income_templates,
            commands::recurring_income::update_recurring_income_template,
            commands::recurring_income::delete_recurring_income_template,
            commands::recurring_transfer::create_recurring_transfer_template,
            commands::recurring_transfer::get_recurring_transfer_templates,
            commands::recurring_transfer::update_recurring_transfer_template,
            commands::recurring_transfer::delete_recurring_transfer_template,
            commands::backup::export_backup,
            commands::backup::import_backup,
            commands::danger_zone::delete_all_data,
            commands::household::household_status,
            commands::household::household_recheck_access,
            commands::household::household_create,
            commands::household::household_invite,
            commands::household::household_revoke_invite,
            commands::household::household_accept,
            commands::household::household_decline,
            commands::household_admin::household_me,
            commands::household_admin::household_rename,
            commands::household_admin::household_remember_invite,
            commands::household_admin::household_forget_invite,
            commands::household_admin::household_sent_invites,
            commands::household_summary::household_cache_summary,
            commands::household_summary::household_summary,
            commands::household_duplicates::household_cache_personal_accounts,
            commands::household_duplicates::household_duplicate_prompts,
            commands::household_duplicates::household_resolve_duplicate,
            commands::household_ledger::household_row_attribution,
            commands::household_ledger::household_today_feed,
            commands::household_ledger::household_contributions,
            commands::household_ledger::household_contributions_refresh,
            commands::household_ledger::household_member_added_expenses,
            commands::household_budget::household_budget_categories,
            commands::household_budget::household_assigned_expenses,
            commands::household_budget::household_assign_expenses,
            commands::household_budget::household_remove_from_budget,
            commands::household_budget::household_delete_assigned_expense,
            commands::household_move::household_move_review,
            commands::household_move::household_move_item,
            commands::household_move::household_moving_items,
            commands::household_move::household_completed_moves,
            commands::household::household_leave,
            commands::household::household_remove_member,
            commands::household::household_dismiss_departure,
            commands::spending_trends::get_spending_trends,
            commands::spending_trends::generate_trends_insight,
            commands::yearly_summary::get_yearly_summary,
            commands::projection::get_projection_input,
            commands::settings::get_ai_config,
            commands::settings::save_aws_credentials,
            commands::settings::save_openai_credentials,
            commands::settings::clear_ai_credentials,
            commands::settings::test_ai_connection,
            commands::maintenance::get_maintenance_task_baselines,
            commands::maintenance::create_vehicle,
            commands::maintenance::get_vehicles,
            commands::maintenance::get_vehicle,
            commands::maintenance::update_vehicle,
            commands::maintenance::delete_vehicle,
            commands::maintenance::update_maintenance_task,
            commands::maintenance::add_maintenance_task,
            commands::maintenance::update_vehicle_odometer,
            commands::maintenance::log_maintenance_service,
            commands::maintenance::log_custom_service,
            commands::maintenance::get_service_history,
            commands::maintenance::update_service_log,
            commands::maintenance::delete_service_log,
            commands::maintenance::get_maintenance_alert_summary,
            commands::maintenance::get_vehicle_catalog_status,
            commands::maintenance::get_vehicle_makes,
            commands::maintenance::get_vehicle_models,
            commands::financial_health::get_financial_health_summary,
            commands::financial_health::get_financial_health_detail,
            commands::financial_health::set_emergency_fund_target,
            commands::retirement::get_retirement_pension_cents,
            commands::retirement::set_retirement_pension_cents,
            commands::retirement::get_retirement_employer_pension_cents,
            commands::retirement::set_retirement_employer_pension_cents,
            commands::retirement::get_retirement_employer_pension_start_age,
            commands::retirement::set_retirement_employer_pension_start_age,
            commands::retirement::get_retirement_pension_tax_rate_percent,
            commands::retirement::set_retirement_pension_tax_rate_percent,
            commands::retirement::clear_retirement_pension_tax_rate_percent,
            commands::retirement::get_retirement_age_override,
            commands::retirement::set_retirement_age_override,
            commands::retirement::get_retirement_input,
            commands::auth::start_login,
            commands::auth::handle_auth_callback,
            commands::auth::get_auth_session,
            commands::auth::continue_cloud_session,
            commands::auth::sign_out,
            commands::cloud_ai::get_cloud_ai_premium,
            commands::billing::open_billing_checkout,
            commands::billing::open_billing_portal,
            commands::billing::get_billing_entitlement,
            commands::profile::get_profile_source,
            commands::profile::get_cloud_profile_status,
            commands::profile::refresh_cloud_profile_now,
            commands::profile::answer_profile_upload,
            commands::profile::get_user_profile,
            commands::profile::save_user_profile,
            commands::profile::get_user_avatar,
            commands::profile::set_user_avatar,
            commands::profile::get_countries,
            commands::profile::get_subdivisions,
            commands::profile::get_tfsa_accumulated_limit,
            commands::projects::create_project,
            commands::projects::update_project,
            commands::projects::reorder_projects,
            commands::projects::archive_project,
            commands::projects::add_project_to_budget,
            commands::projects::remove_project_from_budget,
            commands::projects::get_project_budget_links,
            commands::projects::get_projects,
            commands::projects::create_project_contribution,
            commands::projects::confirm_project_allocations,
            commands::projects::delete_project_contribution,
            commands::projects::get_project_contributions,
            commands::projects::get_project_saved_totals,
            commands::projects::get_account_earmark_breakdown,
            commands::projects::get_savings_projects_summary,
            commands::projects::get_suggested_allocation,
            commands::projects::get_project_pace,
            commands::projects::generate_project_advice,
            commands::projects::skip_suggested_allocation_for_month,
            commands::projects::clear_suggested_allocation_skip,
            commands::projects::validate_project_image,
            commands::projects::get_project_image,
            commands::projects::get_project_thumbnails,
            commands::projects::set_project_image,
            commands::projects::remove_project_image,
            commands::sync::sync_enable,
            commands::sync::sync_disable,
            commands::sync::sync_status,
            commands::sync::sync_now,
            commands::sync::sync_resolve_remote_changed,
            commands::sync::sync_diagnostics,
            commands::sync::sync_export_diagnostics,
            commands::sync::sync_fetch_project_image,
            commands::sync::list_recently_deleted,
            commands::sync::restore_deleted,
            commands::sync::sync_duplicates,
            commands::sync::sync_remove_duplicates,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
