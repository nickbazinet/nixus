//! The generic Rust half of a capability gate: defence in depth behind the destination gate in
//! the webview, so a patched webview cannot read a gated feature's data.
//!
//! A gated command starts with its feature's check (for Insights, `require_insights().await?`),
//! **before** it takes the `DbState` lock, so the `std::sync::Mutex` guard is never held across
//! the `.await`. The answer comes from the signed statement through
//! `entitlements::account_capabilities`, which is empty for a local profile and for an
//! unverifiable statement: the gate fails closed exactly where the frontend's
//! `capabilityAccessOf` does.

use crate::entitlements::{self, Capability};
use crate::error::AppError;

/// A recoverable `premium_required` refusal whose message names the feature and never a plan
/// (billing AD-12). Recoverable because buying or re-verifying a plan repairs it.
pub fn premium_required(message: &str) -> AppError {
    AppError::Billing {
        code: "premium_required".to_string(),
        message: message.to_string(),
        recoverable: true,
    }
}

/// Passes when the verified statement grants `capability`; otherwise answers `refusal()`.
pub async fn require(capability: Capability, refusal: fn() -> AppError) -> Result<(), AppError> {
    if entitlements::account_capabilities()
        .await
        .grants(capability)
    {
        Ok(())
    } else {
        Err(refusal())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entitlements::{
        EntitlementAnswer, StatedEntitlement, HOSTED_AI, HOUSEHOLD_NET_WORTH, INSIGHTS,
        MULTI_DEVICE_SYNC,
    };

    fn hosted_ai_refusal() -> AppError {
        premium_required("Hosted AI is included with Nixus Cloud Advance.")
    }

    #[test]
    fn the_refusal_is_a_recoverable_premium_required_naming_the_feature() {
        match premium_required("Widgets are included with Nixus Cloud.") {
            AppError::Billing {
                code,
                message,
                recoverable,
            } => {
                assert_eq!(code, "premium_required");
                assert!(message.contains("Widgets"));
                assert!(recoverable);
            }
            other => panic!("expected a billing refusal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_statement_without_the_capability_is_refused_with_the_given_refusal() {
        let _stated = StatedEntitlement::verified(
            &[HOUSEHOLD_NET_WORTH, INSIGHTS, MULTI_DEVICE_SYNC],
            Some("classic"),
        );

        match require(HOSTED_AI, hosted_ai_refusal).await {
            Err(AppError::Billing { code, message, .. }) => {
                assert_eq!(code, "premium_required");
                assert!(message.contains("Hosted AI"));
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn an_unestablished_entitlement_is_refused() {
        let stated = StatedEntitlement::verified(&[HOSTED_AI], None);
        stated.restate(EntitlementAnswer::Unestablished, None);

        assert!(require(HOSTED_AI, hosted_ai_refusal).await.is_err());
    }

    #[tokio::test]
    async fn a_statement_with_the_capability_passes() {
        let _stated = StatedEntitlement::verified(&[HOSTED_AI], Some("advance"));

        assert!(require(HOSTED_AI, hosted_ai_refusal).await.is_ok());
    }
}
