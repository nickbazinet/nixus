//! The Car module wrappers over `capability_gate`: defence in depth behind the destination gate
//! in the webview, so a patched webview cannot read or change vehicles, maintenance or service
//! history.
//!
//! Every Car-only command starts with `require_car_module().await?`, **before** it takes the
//! `DbState` lock, so the `std::sync::Mutex` guard is never held across the `.await`. The answer
//! comes from the signed statement through `entitlements::account_capabilities`, which is empty
//! for a local profile and for an unverifiable statement: this gate fails closed exactly where
//! the frontend's `useCarModuleAccess` does.
//!
//! `get_maintenance_task_baselines` is deliberately not gated: it is static reference data that
//! reads no profile data.

use super::capability_gate;
use crate::entitlements::CAR_MODULE;
use crate::error::AppError;

/// The one refusal every gated command answers, naming the feature and never a plan (billing
/// AD-12). Recoverable because buying or re-verifying a plan repairs it.
pub fn car_module_refusal() -> AppError {
    capability_gate::premium_required(
        "The Car module is included with Nixus Cloud Classic and Advance.",
    )
}

pub async fn require_car_module() -> Result<(), AppError> {
    capability_gate::require(CAR_MODULE, car_module_refusal).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entitlements::{
        StatedEntitlement, HOSTED_AI, HOUSEHOLD_NET_WORTH, INSIGHTS, MULTI_DEVICE_SYNC,
    };

    /// The `#[tauri::command]` functions need a `State<DbState>` that no unit test can build, so
    /// the command-level guarantee is pinned on the source: each gated command is `async` and
    /// its first statement is the capability check, ahead of any lock.
    const GATED: &[&str] = &[
        "create_vehicle",
        "get_vehicles",
        "get_vehicle",
        "update_vehicle",
        "delete_vehicle",
        "update_vehicle_odometer",
        "update_maintenance_task",
        "add_maintenance_task",
        "log_maintenance_service",
        "log_custom_service",
        "get_service_history",
        "update_service_log",
        "delete_service_log",
        "get_maintenance_alert_summary",
        "get_vehicle_catalog_status",
        "get_vehicle_makes",
        "get_vehicle_models",
    ];

    /// The first statement of `name`'s body. Line endings are normalised first: a Windows checkout
    /// has CRLF in `include_str!`, which would otherwise hide every `{\n`.
    fn first_statement(source: &str, name: &str) -> String {
        let source = source.replace("\r\n", "\n");
        let marker = format!("pub async fn {name}(");
        let start = source
            .find(&marker)
            .unwrap_or_else(|| panic!("{name} must be an async command"));
        let after = &source[start..];
        let brace = after.find(") -> ").expect("a command returns a Result");
        let open = after[brace..].find("{\n").expect("a command has a body") + brace + 2;
        after[open..].trim_start().to_string()
    }

    #[test]
    fn every_car_only_command_checks_the_capability_before_anything_else() {
        let source = include_str!("maintenance.rs");
        for name in GATED {
            let body = first_statement(source, name);
            assert!(
                body.starts_with("car_module_gate::require_car_module().await?;"),
                "{name} must start with the Car module check, but starts with: {}",
                body.lines().next().unwrap_or("")
            );
        }
        assert_eq!(GATED.len(), 17);
    }

    #[test]
    fn the_static_baselines_stay_ungated() {
        let source = include_str!("maintenance.rs").replace("\r\n", "\n");
        assert!(
            source.contains("pub fn get_maintenance_task_baselines()"),
            "the baselines read no profile data and stay a plain command"
        );
    }

    #[tokio::test]
    async fn a_statement_without_the_capability_is_refused_naming_the_feature() {
        let _stated = StatedEntitlement::verified(
            &[HOSTED_AI, HOUSEHOLD_NET_WORTH, INSIGHTS, MULTI_DEVICE_SYNC],
            Some("advance"),
        );

        match require_car_module().await {
            Err(AppError::Billing {
                code,
                message,
                recoverable,
            }) => {
                assert_eq!(code, "premium_required");
                assert!(message.contains("Car module"));
                assert!(recoverable);
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_statement_with_the_capability_passes() {
        let _stated = StatedEntitlement::verified(&[CAR_MODULE], Some("classic"));

        assert!(require_car_module().await.is_ok());
    }
}
