//! The Rust half of the Insights gate (Insights IG-8): defence in depth behind the destination
//! gate in the webview, so a patched webview cannot read Insights data.
//!
//! Every Insights-only command starts with `require_insights().await?`, **before** it takes the
//! `DbState` lock, so the `std::sync::Mutex` guard is never held across the `.await`. The answer
//! comes from the signed statement through `entitlements::account_capabilities`, which is empty
//! for a local profile and for an unverifiable statement: this gate fails closed exactly where
//! the frontend's `insights_access` does.
//!
//! `get_yearly_summary` is deliberately not gated: Today, Home and Net worth share it and stay
//! free. Only the Year summary *page* is gated, at the destination.

use crate::entitlements::{self, INSIGHTS};
use crate::error::AppError;

/// The one refusal every gated command answers, naming the capability and never a plan (billing
/// AD-12). Recoverable because buying or re-verifying a plan repairs it.
pub fn insights_refusal() -> AppError {
    AppError::Billing {
        code: "premium_required".to_string(),
        message: "Insights is included with Nixus Cloud Classic and Advance.".to_string(),
        recoverable: true,
    }
}

pub async fn require_insights() -> Result<(), AppError> {
    if entitlements::account_capabilities().await.grants(INSIGHTS) {
        Ok(())
    } else {
        Err(insights_refusal())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entitlements::{
        EntitlementAnswer, StatedEntitlement, HOSTED_AI, HOUSEHOLD_NET_WORTH, MULTI_DEVICE_SYNC,
    };

    /// The `#[tauri::command]` functions need a `State<DbState>` that no unit test can build, so
    /// the command-level guarantee is pinned on the source: each gated command is `async` and
    /// its first statement is the capability check, ahead of any lock.
    const GATED: &[(&str, &[&str])] = &[
        (
            include_str!("spending_trends.rs"),
            &["get_spending_trends", "generate_trends_insight"],
        ),
        (include_str!("projection.rs"), &["get_projection_input"]),
        (
            include_str!("retirement.rs"),
            &[
                "get_retirement_input",
                "get_retirement_pension_cents",
                "set_retirement_pension_cents",
                "get_retirement_employer_pension_cents",
                "set_retirement_employer_pension_cents",
                "get_retirement_employer_pension_start_age",
                "set_retirement_employer_pension_start_age",
                "get_retirement_pension_tax_rate_percent",
                "set_retirement_pension_tax_rate_percent",
                "clear_retirement_pension_tax_rate_percent",
                "get_retirement_age_override",
                "set_retirement_age_override",
            ],
        ),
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
    fn every_insights_only_command_checks_the_capability_before_anything_else() {
        let mut checked = 0;
        for (source, names) in GATED {
            for name in *names {
                assert!(
                    first_statement(source, name)
                        .starts_with("insights_gate::require_insights().await?;"),
                    "{name} must open with the Insights capability check"
                );
                checked += 1;
            }
        }
        assert_eq!(checked, 15);
    }

    #[test]
    fn the_yearly_summary_stays_ungated() {
        let source = include_str!("yearly_summary.rs");
        assert!(!source.contains("require_insights"));
        assert!(!source.contains("insights_gate"));
    }

    #[test]
    fn the_refusal_is_a_recoverable_premium_required_naming_insights() {
        match insights_refusal() {
            AppError::Billing {
                code,
                message,
                recoverable,
            } => {
                assert_eq!(code, "premium_required");
                assert!(message.contains("Insights"));
                assert!(recoverable);
            }
            other => panic!("expected a billing refusal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_statement_without_insights_is_refused() {
        let _stated = StatedEntitlement::verified(
            &[HOSTED_AI, HOUSEHOLD_NET_WORTH, MULTI_DEVICE_SYNC],
            Some("advance"),
        );

        assert!(matches!(
            require_insights().await,
            Err(AppError::Billing { code, .. }) if code == "premium_required"
        ));
    }

    #[tokio::test]
    async fn an_unestablished_entitlement_is_refused() {
        let stated = StatedEntitlement::verified(&[INSIGHTS], None);
        stated.restate(EntitlementAnswer::Unestablished, None);

        assert!(require_insights().await.is_err());
    }

    #[tokio::test]
    async fn a_statement_with_insights_passes() {
        let _stated = StatedEntitlement::verified(&[INSIGHTS], Some("classic"));

        assert!(require_insights().await.is_ok());
    }
}
