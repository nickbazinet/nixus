use serde::Serialize;
use std::fmt;

#[derive(Debug, Clone)]
pub enum AppError {
    Validation {
        message: String,
        field: Option<String>,
    },
    Database {
        message: String,
    },
    AiService {
        message: String,
        recoverable: bool,
    },
    Auth {
        message: String,
        recoverable: bool,
    },
    /// A hosted-AI (Nixus Cloud Bedrock) failure. `code` is a `CloudAiErrorCode`
    /// from the shared wire contract, kept as the discriminator the frontend
    /// switches on; the raw upstream Bedrock error string is never carried here.
    HostedAi {
        code: String,
        message: String,
        recoverable: bool,
    },
    /// A Nixus Cloud **billing** refusal (billing AD-12). `code` is a `BillingErrorCode` from
    /// `packages/shared/src/types/billing.ts`, kept as the discriminator the frontend switches
    /// on; `message` is a fixed English sentence per code and never carries a submitted value,
    /// a URL, a customer id or a subscription id.
    ///
    /// Its own variant rather than a reuse of `HostedAi`: a refused Checkout is not a hosted-AI
    /// failure, and borrowing that discriminator would make the webview render hosted-AI copy
    /// ("Nixus Cloud AI is unavailable") for an upgrade click that never involved a model. The
    /// two unions also differ — `client_too_old`, `version_conflict`, `promotion_invalid` and
    /// `checkout_in_progress` have no `CloudAiErrorCode` counterpart at all.
    Billing {
        code: String,
        message: String,
        recoverable: bool,
    },
    /// A multi-device sync failure (AD-16). `code` is the stable discriminator the
    /// frontend switches on and support reads in diagnostics; `message` is a fixed
    /// sentence per code and never carries a row value, a key, an account identifier
    /// or service prose.
    Sync {
        code: String,
        message: String,
        recoverable: bool,
    },
    /// A household refusal (household HD-12). `code` is a `HouseholdErrorCode` from
    /// `packages/shared/src/types/household.ts`, mirrored by `household::client::ERROR_CODES`,
    /// and `recoverable` is derived from `household::client::is_recoverable` rather than decided
    /// per call site. `message` is a fixed English sentence per code and never carries a household
    /// name, a display name, an email or an object key (NFR-5).
    ///
    /// Its own variant rather than a reuse of `Sync`: two of its codes
    /// (`household_requires_sync`, `household_unsupported_operation`) are refusals the desktop
    /// makes about a household before any network call, and the rest are a partner's plan, an
    /// invitation or a membership — none of which is a sync fault. Borrowing that discriminator
    /// would make the webview render "Sync could not reach the cloud" for an expired invitation.
    #[allow(dead_code)] // Constructed by the household client and commands (Epics 36-40).
    Household {
        code: String,
        message: String,
        recoverable: bool,
    },
    /// A Nixus Cloud profile or local-profile demographics failure (AD-13), for BOTH homes.
    /// `code` is an `AccountErrorCode` from `packages/shared/src/types/account.ts`; `field` and
    /// `reason` come from the same contract. `message` is a fixed sentence and never carries a
    /// submitted value, a token or an identifier (AD-12). `reauthentication_required` means the
    /// same fact here as in `HostedAi` and `Sync`.
    #[allow(dead_code)] // Constructed by the profile client and the resolver (Epics C/D).
    CloudProfile {
        code: String,
        message: String,
        field: Option<String>,
        reason: Option<String>,
        recoverable: bool,
    },
    File {
        message: String,
    },
    /// A market-data provider failure. Distinct from `Unavailable`, whose serialized message is
    /// worded for the AI surfaces ("AI service unreachable") and would be a lie on a price refresh.
    MarketData {
        message: String,
    },
    NotConfigured,
    InvalidCredentials,
    Unavailable,
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::Validation { message, .. } => write!(f, "Validation error: {}", message),
            AppError::Database { message } => write!(f, "Database error: {}", message),
            AppError::AiService { message, .. } => write!(f, "AI service error: {}", message),
            AppError::Auth { message, .. } => write!(f, "Authentication error: {}", message),
            AppError::HostedAi { code, message, .. } => {
                write!(f, "Hosted AI error ({}): {}", code, message)
            }
            AppError::Billing { code, message, .. } => {
                write!(f, "Billing error ({}): {}", code, message)
            }
            AppError::Sync { code, message, .. } => {
                write!(f, "Sync error ({}): {}", code, message)
            }
            AppError::Household { code, message, .. } => {
                write!(f, "Household error ({}): {}", code, message)
            }
            AppError::CloudProfile { code, message, .. } => {
                write!(f, "Cloud profile error ({}): {}", code, message)
            }
            AppError::File { message } => write!(f, "File error: {}", message),
            AppError::MarketData { message } => write!(f, "Market data error: {}", message),
            AppError::NotConfigured => write!(f, "AI provider not configured"),
            AppError::InvalidCredentials => write!(f, "AI credentials are invalid"),
            AppError::Unavailable => write!(f, "AI service unreachable"),
        }
    }
}

impl std::error::Error for AppError {}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeMap;

        match self {
            AppError::Validation { message, field } => {
                let len = if field.is_some() { 3 } else { 2 };
                let mut map = serializer.serialize_map(Some(len))?;
                map.serialize_entry("type", "validation")?;
                map.serialize_entry("message", message)?;
                if let Some(f) = field {
                    map.serialize_entry("field", f)?;
                }
                map.end()
            }
            AppError::Database { message } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("type", "database")?;
                map.serialize_entry("message", message)?;
                map.end()
            }
            AppError::AiService {
                message,
                recoverable,
            } => {
                let mut map = serializer.serialize_map(Some(3))?;
                map.serialize_entry("type", "ai_service")?;
                map.serialize_entry("message", message)?;
                map.serialize_entry("recoverable", recoverable)?;
                map.end()
            }
            AppError::Auth {
                message,
                recoverable,
            } => {
                let mut map = serializer.serialize_map(Some(3))?;
                map.serialize_entry("type", "auth")?;
                map.serialize_entry("message", message)?;
                map.serialize_entry("recoverable", recoverable)?;
                map.end()
            }
            AppError::File { message } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("type", "file")?;
                map.serialize_entry("message", message)?;
                map.end()
            }
            AppError::MarketData { message } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("type", "market_data")?;
                map.serialize_entry("message", message)?;
                map.end()
            }
            AppError::HostedAi {
                code,
                message,
                recoverable,
            } => {
                let mut map = serializer.serialize_map(Some(4))?;
                map.serialize_entry("type", "hosted_ai")?;
                map.serialize_entry("code", code)?;
                map.serialize_entry("message", message)?;
                map.serialize_entry("recoverable", recoverable)?;
                map.end()
            }
            AppError::Sync {
                code,
                message,
                recoverable,
            } => {
                let mut map = serializer.serialize_map(Some(4))?;
                map.serialize_entry("type", "sync")?;
                map.serialize_entry("code", code)?;
                map.serialize_entry("message", message)?;
                map.serialize_entry("recoverable", recoverable)?;
                map.end()
            }
            AppError::Billing {
                code,
                message,
                recoverable,
            } => {
                let mut map = serializer.serialize_map(Some(4))?;
                map.serialize_entry("type", "billing")?;
                map.serialize_entry("code", code)?;
                map.serialize_entry("message", message)?;
                map.serialize_entry("recoverable", recoverable)?;
                map.end()
            }
            AppError::Household {
                code,
                message,
                recoverable,
            } => {
                let mut map = serializer.serialize_map(Some(4))?;
                map.serialize_entry("type", "household")?;
                map.serialize_entry("code", code)?;
                map.serialize_entry("message", message)?;
                map.serialize_entry("recoverable", recoverable)?;
                map.end()
            }
            AppError::CloudProfile {
                code,
                message,
                field,
                reason,
                recoverable,
            } => {
                let len = 4 + usize::from(field.is_some()) + usize::from(reason.is_some());
                let mut map = serializer.serialize_map(Some(len))?;
                map.serialize_entry("type", "cloud_profile")?;
                map.serialize_entry("code", code)?;
                map.serialize_entry("message", message)?;
                if let Some(field) = field {
                    map.serialize_entry("field", field)?;
                }
                if let Some(reason) = reason {
                    map.serialize_entry("reason", reason)?;
                }
                map.serialize_entry("recoverable", recoverable)?;
                map.end()
            }
            AppError::NotConfigured => {
                let mut map = serializer.serialize_map(Some(3))?;
                map.serialize_entry("type", "not_configured")?;
                map.serialize_entry("message", "AI provider not configured")?;
                map.serialize_entry("setup_url", "/settings")?;
                map.end()
            }
            AppError::InvalidCredentials => {
                let mut map = serializer.serialize_map(Some(3))?;
                map.serialize_entry("type", "invalid_credentials")?;
                map.serialize_entry("message", "AI credentials are invalid")?;
                map.serialize_entry("setup_url", "/settings")?;
                map.end()
            }
            AppError::Unavailable => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("type", "unavailable")?;
                map.serialize_entry("message", "AI service unreachable")?;
                map.end()
            }
        }
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(err: rusqlite::Error) -> Self {
        AppError::Database {
            message: err.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_profile_error_serializes_field_and_reason_when_present() {
        let json = serde_json::to_string(&AppError::CloudProfile {
            code: "validation".to_string(),
            message: "A profile field was refused.".to_string(),
            field: Some("birth_date".to_string()),
            reason: Some("too_young".to_string()),
            recoverable: true,
        })
        .unwrap();
        assert_eq!(
            json,
            r#"{"type":"cloud_profile","code":"validation","message":"A profile field was refused.","field":"birth_date","reason":"too_young","recoverable":true}"#
        );
    }

    #[test]
    fn cloud_profile_error_omits_absent_field_and_reason() {
        let json = serde_json::to_string(&AppError::CloudProfile {
            code: "reauthentication_required".to_string(),
            message: "Sign in again to continue.".to_string(),
            field: None,
            reason: None,
            recoverable: true,
        })
        .unwrap();
        assert_eq!(
            json,
            r#"{"type":"cloud_profile","code":"reauthentication_required","message":"Sign in again to continue.","recoverable":true}"#
        );
    }

    #[test]
    fn auth_error_serializes_with_type_message_and_recoverable() {
        let json = serde_json::to_string(&AppError::Auth {
            message: "x".to_string(),
            recoverable: true,
        })
        .unwrap();
        assert_eq!(json, r#"{"type":"auth","message":"x","recoverable":true}"#);
    }

    #[test]
    fn auth_error_serializes_unrecoverable_flag() {
        let json = serde_json::to_string(&AppError::Auth {
            message: "x".to_string(),
            recoverable: false,
        })
        .unwrap();
        assert_eq!(json, r#"{"type":"auth","message":"x","recoverable":false}"#);
    }

    #[test]
    fn auth_error_displays_with_authentication_prefix() {
        let error = AppError::Auth {
            message: "session missing".to_string(),
            recoverable: true,
        };
        assert_eq!(error.to_string(), "Authentication error: session missing");
    }

    #[test]
    fn hosted_ai_error_serializes_with_the_canonical_discriminated_union_shape() {
        let json = serde_json::to_string(&AppError::HostedAi {
            code: "quota_exhausted".to_string(),
            message: "Monthly hosted AI request limit reached.".to_string(),
            recoverable: true,
        })
        .unwrap();

        assert_eq!(
            json,
            r#"{"type":"hosted_ai","code":"quota_exhausted","message":"Monthly hosted AI request limit reached.","recoverable":true}"#
        );
    }

    #[test]
    fn hosted_ai_error_preserves_a_non_recoverable_code() {
        let json = serde_json::to_string(&AppError::HostedAi {
            code: "validation".to_string(),
            message: "Request rejected.".to_string(),
            recoverable: false,
        })
        .unwrap();

        assert!(json.contains(r#""type":"hosted_ai""#));
        assert!(json.contains(r#""code":"validation""#));
        assert!(json.contains(r#""recoverable":false"#));
    }

    #[test]
    fn hosted_ai_display_names_the_code_without_leaking_model_output() {
        let error = AppError::HostedAi {
            code: "hosted_unavailable".to_string(),
            message: "Hosted AI is unavailable.".to_string(),
            recoverable: true,
        };
        assert_eq!(
            error.to_string(),
            "Hosted AI error (hosted_unavailable): Hosted AI is unavailable."
        );
    }

    #[test]
    fn sync_error_serializes_with_the_same_discriminated_union_shape_as_hosted_ai() {
        let json = serde_json::to_string(&AppError::Sync {
            code: "offline".to_string(),
            message: "Sync could not reach the cloud.".to_string(),
            recoverable: true,
        })
        .unwrap();

        assert_eq!(
            json,
            r#"{"type":"sync","code":"offline","message":"Sync could not reach the cloud.","recoverable":true}"#
        );
    }

    #[test]
    fn sync_error_preserves_a_non_recoverable_code() {
        let json = serde_json::to_string(&AppError::Sync {
            code: "account_mismatch".to_string(),
            message: "This profile belongs to a different account.".to_string(),
            recoverable: false,
        })
        .unwrap();

        assert!(json.contains(r#""type":"sync""#));
        assert!(json.contains(r#""code":"account_mismatch""#));
        assert!(json.contains(r#""recoverable":false"#));
    }

    #[test]
    fn market_data_error_serializes_with_its_own_type_rather_than_the_ai_worded_unavailable() {
        let json = serde_json::to_string(&AppError::MarketData {
            message: "Price provider unreachable".to_string(),
        })
        .unwrap();

        assert_eq!(
            json,
            r#"{"type":"market_data","message":"Price provider unreachable"}"#
        );
        assert_eq!(
            serde_json::to_string(&AppError::Unavailable).unwrap(),
            r#"{"type":"unavailable","message":"AI service unreachable"}"#,
            "the AI wording is why market_data had to be its own variant"
        );
    }

    #[test]
    fn market_data_displays_with_a_market_data_prefix() {
        let error = AppError::MarketData {
            message: "HTTP 429".to_string(),
        };

        assert_eq!(error.to_string(), "Market data error: HTTP 429");
    }

    #[test]
    fn sync_display_names_the_code() {
        let error = AppError::Sync {
            code: "frozen".to_string(),
            message: "Sync is paused.".to_string(),
            recoverable: true,
        };
        assert_eq!(error.to_string(), "Sync error (frozen): Sync is paused.");
    }

    #[test]
    fn billing_error_serializes_with_its_own_type_rather_than_borrowing_hosted_ai() {
        let json = serde_json::to_string(&AppError::Billing {
            code: "premium_required".to_string(),
            message: "This plan does not include that capability.".to_string(),
            recoverable: true,
        })
        .unwrap();

        assert_eq!(
            json,
            r#"{"type":"billing","code":"premium_required","message":"This plan does not include that capability.","recoverable":true}"#
        );
        assert!(
            !json.contains("hosted_ai"),
            "an upgrade click that never involved a model must not arrive as a hosted-AI failure"
        );
    }

    #[test]
    fn billing_error_preserves_a_non_recoverable_code() {
        let json = serde_json::to_string(&AppError::Billing {
            code: "client_too_old".to_string(),
            message: "This version of Nixus is too old to manage a plan.".to_string(),
            recoverable: false,
        })
        .unwrap();

        assert!(json.contains(r#""type":"billing""#));
        assert!(json.contains(r#""code":"client_too_old""#));
        assert!(json.contains(r#""recoverable":false"#));
    }

    #[test]
    fn billing_display_names_the_code() {
        let error = AppError::Billing {
            code: "unavailable".to_string(),
            message: "Nixus Cloud could not be reached.".to_string(),
            recoverable: true,
        };

        assert_eq!(
            error.to_string(),
            "Billing error (unavailable): Nixus Cloud could not be reached."
        );
    }

    #[test]
    fn household_error_serializes_as_the_household_type_with_the_shared_shape() {
        let json = serde_json::to_string(&AppError::Household {
            code: "invite_expired".to_string(),
            message: "The invitation expired.".to_string(),
            recoverable: false,
        })
        .unwrap();

        assert_eq!(
            json,
            r#"{"type":"household","code":"invite_expired","message":"The invitation expired.","recoverable":false}"#
        );
        assert!(
            !json.contains("sync"),
            "an expired invitation must not arrive at the webview as a sync fault"
        );
    }

    #[test]
    fn household_error_carries_the_recoverable_flag_of_its_code() {
        // `rate_limited` is the one household refusal a plain retry clears, which is why the
        // contract derives the flag rather than letting each call site decide (HD-12).
        let json = serde_json::to_string(&AppError::Household {
            code: "rate_limited".to_string(),
            message: "Too many requests.".to_string(),
            recoverable: crate::household::client::is_recoverable("rate_limited"),
        })
        .unwrap();

        assert!(json.contains(r#""code":"rate_limited""#));
        assert!(json.contains(r#""recoverable":true"#));
    }

    #[test]
    fn every_household_code_is_serializable_as_itself() {
        for code in crate::household::client::ERROR_CODES {
            let json = serde_json::to_string(&AppError::Household {
                code: code.to_string(),
                message: "A household request was refused.".to_string(),
                recoverable: crate::household::client::is_recoverable(code),
            })
            .unwrap();
            assert!(json.contains(&format!(r#""code":"{code}""#)));
            assert!(json.starts_with(r#"{"type":"household","#));
        }
    }

    #[test]
    fn household_display_names_the_code() {
        let error = AppError::Household {
            code: "household_read_only".to_string(),
            message: "Household access is read-only.".to_string(),
            recoverable: false,
        };

        assert_eq!(
            error.to_string(),
            "Household error (household_read_only): Household access is read-only."
        );
    }
}
