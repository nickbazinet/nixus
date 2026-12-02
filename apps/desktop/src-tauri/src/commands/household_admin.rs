//! Settings › Household: the roster, renaming, and the pending invitations this computer sent
//! (FR-6, FR-7, FR-15, UX-DR15–19, UX-DR25; mockups `12-set-invite`, `14-set-member`).
//!
//! A separate module from `commands::household` on purpose: that one owns the LIFECYCLE (forming,
//! joining, discovering, leaving), which is a sequence of local and remote steps whose order is a
//! safety argument. Everything here is a plain read or a one-call write on an EXISTING household,
//! and none of it creates, seeds or removes a dataset.
//!
//! Two of the commands here write nothing to the service at all. `household_remember_invite` and
//! `household_forget_invite` maintain `household::sent_invites`, the local reminder the pending
//! list is rendered from, because the service cannot answer the question: `Invite.email` is always
//! `null` on the wire (NFR-5) and there is no route listing the INVITING household's invitations.

use tauri::AppHandle;

use crate::datasets;
use crate::error::AppError;
use crate::household::client::{self, HouseholdMeWire, RenameHouseholdRequestWire};
use crate::household::sent_invites::{self, SentInvite};
use crate::household::state as household_state;

use super::household::{
    household_status, refusal_to_error, signed_in_subject, HouseholdStatus, STATUS_EVENT,
};

/// `GET /v1/household/me`, surfaced for the two screens that need people rather than status.
///
/// Mockup `14-set-member`'s member rows and mockup `13-invite-received`'s callout are the two
/// callers, and they are one command because they are one question: the service answers the
/// roster and the caller's own pending invitations in a single response, so asking twice would
/// spend two round trips to learn one `GET /me`.
///
/// Deliberately NOT folded into `household_status`: that one is a disk read that must stay instant
/// and offline (NFR-8), and this one is a network call that can refuse. A surface renders the
/// status first and the people when they arrive.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_me(_app: AppHandle) -> Result<HouseholdMeWire, AppError> {
    let subject = signed_in_subject().await?;

    client::get_me(&subject).await.map_err(refusal_to_error)
}

/// Renames the household through `PATCH /v1/household` (FR-15, member-only).
///
/// The service is the authority on the name, so the local cache is refreshed from ITS answer
/// rather than from what was typed: a rename refused for a `grace` membership
/// (`household_read_only`, HD-9) must leave the cached name exactly as it was, and a rename the
/// service normalised differently must not disagree with the household the partner sees.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_rename(app: AppHandle, name: String) -> Result<HouseholdStatus, AppError> {
    let request = RenameHouseholdRequestWire {
        name: household_name(&name)?,
    };

    let subject = signed_in_subject().await?;
    let me = client::patch_household(&subject, &request)
        .await
        .map_err(refusal_to_error)?;

    if let Some(membership) = me.membership.as_ref() {
        let root = datasets::global_root(&app)?;
        let previous = household_state::load(&root, &membership.member_sub);
        household_state::save(
            &root,
            &household_state::from_membership(membership, previous.as_ref()),
        )?;
    }

    emit_status(&app);

    household_status(app).await
}

/// Remembers an invitation `household_invite` has just created, so the pending row survives a
/// relaunch (mockup `12-set-invite`).
///
/// A second call rather than a step inside `household_invite` because the two do different kinds
/// of work: the invitation is the service's, and this row is this computer's note of an address
/// the service is not allowed to keep. The cost is a window — a process that dies between the two
/// loses the row while the invitation lives on — and the consequence is bounded: the invitee still
/// sees it, and the inviter can revoke it from the partner's side of the story or let it expire.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_remember_invite(
    app: AppHandle,
    invite_id: String,
    email: String,
    expires_at: String,
) -> Result<Vec<SentInvite>, AppError> {
    let subject = signed_in_subject().await?;
    let root = datasets::global_root(&app)?;
    let household_id = known_household_id(&root, &subject)?;

    sent_invites::remember(
        &root,
        &subject,
        SentInvite {
            invite_id: path_safe_id(&invite_id)?,
            household_id,
            // The same normalisation the service applies before hashing (`lower(trim)`), so the
            // row reads as the address that was actually invited.
            email: trimmed_email(&email)?,
            expires_at,
        },
        chrono::Utc::now(),
    )
}

/// Forgets a remembered invitation, after a revoke or once the member dismisses it.
#[tauri::command(rename_all = "snake_case")]
pub async fn household_forget_invite(
    app: AppHandle,
    invite_id: String,
) -> Result<Vec<SentInvite>, AppError> {
    let subject = signed_in_subject().await?;
    let root = datasets::global_root(&app)?;

    sent_invites::forget(&root, &subject, &invite_id, chrono::Utc::now())
}

/// The still-live invitations this computer sent. Expired ones are not returned (FR-7).
#[tauri::command(rename_all = "snake_case")]
pub async fn household_sent_invites(app: AppHandle) -> Result<Vec<SentInvite>, AppError> {
    let subject = signed_in_subject().await?;
    let root = datasets::global_root(&app)?;

    Ok(sent_invites::load(&root, &subject, chrono::Utc::now()))
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// A household name, trimmed and bounded in CHARACTERS rather than bytes, so a name in a
/// non-Latin script is not shorter than the same name in English.
fn household_name(value: &str) -> Result<String, AppError> {
    let trimmed = value.trim();

    if trimmed.is_empty() || trimmed.chars().count() > client::HOUSEHOLD_NAME_MAX_LENGTH {
        return Err(AppError::Validation {
            message: format!(
                "Enter a name of up to {} characters.",
                client::HOUSEHOLD_NAME_MAX_LENGTH
            ),
            field: Some("name".to_string()),
        });
    }

    Ok(trimmed.to_string())
}

/// The address is only ever stored and rendered here, never sent anywhere from this row — but it
/// is still validated, because a row with no `@` is a typo the member needs to see refused rather
/// than a pending invitation nobody will ever receive.
fn trimmed_email(value: &str) -> Result<String, AppError> {
    let normalised = value.trim().to_lowercase();
    let shaped = normalised
        .split_once('@')
        .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.'));

    if !shaped || normalised.chars().count() > 254 {
        return Err(AppError::Validation {
            message: "Enter the email address your partner uses for Nixus Cloud.".to_string(),
            field: Some("email".to_string()),
        });
    }

    Ok(normalised)
}

/// An invitation id this build will store. The same shape `client::invite_path_segment` accepts,
/// asserted here too: a stored id is handed back to `household_revoke_invite`, so a value that
/// could not be a path segment is a value that could never be revoked.
fn path_safe_id(invite_id: &str) -> Result<String, AppError> {
    let usable = !invite_id.is_empty()
        && invite_id.len() <= 64
        && invite_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));

    if !usable {
        return Err(AppError::Validation {
            message: "That invitation could not be recorded.".to_string(),
            field: Some("invite_id".to_string()),
        });
    }

    Ok(invite_id.to_string())
}

/// The household this computer knows it is in. A remembered invitation belongs to a household, so
/// a computer that knows of none has nothing to remember it against.
fn known_household_id(root: &std::path::Path, subject: &str) -> Result<String, AppError> {
    household_state::load(root, subject)
        .map(|state| state.household_id)
        .ok_or_else(|| AppError::Household {
            code: "not_member".to_string(),
            message: "This computer knows of no household to invite into.".to_string(),
            recoverable: client::is_recoverable("not_member"),
        })
}

/// Best-effort, matching every other household emit: the change has already happened.
fn emit_status(app: &AppHandle) {
    use tauri::Emitter;

    let _ = app.emit(STATUS_EVENT, ());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_household_name_is_trimmed_and_bounded_in_characters() {
        assert_eq!(
            household_name("  Our home  ").expect("accepted"),
            "Our home"
        );
        assert!(household_name("   ").is_err());
        assert!(household_name(&"é".repeat(client::HOUSEHOLD_NAME_MAX_LENGTH)).is_ok());
        assert!(household_name(&"a".repeat(client::HOUSEHOLD_NAME_MAX_LENGTH + 1)).is_err());
    }

    #[test]
    fn a_renamed_household_names_the_field_it_refused() {
        let error = household_name("").expect_err("refused");

        assert!(
            matches!(error, AppError::Validation { field: Some(field), .. } if field == "name"),
            "a refused rename names `name` so the dialog can mark the field"
        );
    }

    /// The address is normalised exactly the way the service normalises it before hashing: lower,
    /// trimmed, and nothing else — dot-folding or plus-tag stripping would show a row for an
    /// address the invitation was NOT sent to.
    #[test]
    fn an_address_is_lowercased_and_trimmed_and_otherwise_untouched() {
        assert_eq!(
            trimmed_email("  Emilie.Tremblay+nixus@Gmail.com ").expect("accepted"),
            "emilie.tremblay+nixus@gmail.com"
        );
    }

    #[test]
    fn an_address_that_cannot_receive_an_invitation_is_refused_by_field() {
        for value in ["", "emilie", "emilie@", "@gmail.com", "emilie@gmail"] {
            let error = trimmed_email(value).expect_err("refused");
            assert!(
                matches!(&error, AppError::Validation { field: Some(field), .. } if field == "email"),
                "{value:?} must be refused naming `email`, got {error:?}"
            );
        }
    }

    /// A stored id is what `household_revoke_invite` is called with, so anything that could not be
    /// a path segment is refused before it is written rather than when it is used.
    #[test]
    fn only_an_id_that_could_be_revoked_is_remembered() {
        assert!(path_safe_id("inv_01JF-2Z").is_ok());
        for value in ["", "../me", "inv/1", "inv%2F1", &"a".repeat(65)] {
            assert!(path_safe_id(value).is_err(), "{value:?} must be refused");
        }
    }

    #[test]
    fn a_computer_in_no_household_cannot_remember_an_invitation() {
        let dir = tempfile::tempdir().expect("temp dir");

        let error = known_household_id(dir.path(), "sub-a").expect_err("refused");

        assert!(
            matches!(&error, AppError::Household { code, .. } if code == "not_member"),
            "{error:?}"
        );
    }
}
