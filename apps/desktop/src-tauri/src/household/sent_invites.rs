//! The invitations THIS computer sent, remembered locally (FR-6, mockup `12-set-invite`).
//!
//! Why a local file and not a service read: `Invite.email` is ALWAYS `null` on the wire (36.4's
//! decision, NFR-5 — the service stores the address only as a keyed HMAC), and the service has no
//! route listing the INVITING household's invites at all. So the only compliant source for "you
//! invited partner@example.com, it expires on the 9th" is the computer the member typed it on.
//!
//! It is a REMINDER and never an authority. The service decides whether an invitation exists; this
//! file only says what this member asked for and when it runs out, which is exactly what the
//! pending row renders. Consequences, all deliberate:
//!
//! - an expired record is dropped on read, so a stale row cannot outlive the invitation;
//! - a record for another signed-in person reads as nothing, like `household::state`;
//! - a corrupt or unreadable file reads as nothing rather than failing the surface (AD-16);
//! - inviting from a second computer leaves no row on this one, which is honest: this computer
//!   does not know the address, and inventing a row from an id would show an invitation with no
//!   recipient.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::AppError;

/// Beside `household-state.json` at the GLOBAL root, for the same reason: the question "who have I
/// invited" has to be answerable before, and independently of, any household dataset.
const FILE_NAME: &str = "household-sent-invites.json";

/// One invitation this computer sent. No household name and no inviter name: both are read from
/// the household this member is in, so a renamed household cannot leave a stale copy here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentInvite {
    pub invite_id: String,
    pub household_id: String,
    /// The address the member typed, normalised the way the service normalises it for its HMAC
    /// (`lower(trim(email))`) so the row reads as what was actually invited.
    pub email: String,
    /// RFC 3339 UTC, the service's own `expires_at`.
    pub expires_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SentInvitesFile {
    member_sub: String,
    invites: Vec<SentInvite>,
}

fn path(root: &Path) -> PathBuf {
    root.join(FILE_NAME)
}

/// Whether an invitation is still live at `now`. An unparseable expiry counts as EXPIRED: a row
/// whose deadline cannot be read cannot be rendered as "expires on …" either.
fn live(invite: &SentInvite, now: DateTime<Utc>) -> bool {
    DateTime::parse_from_rfc3339(&invite.expires_at)
        .map(|expires| expires.with_timezone(&Utc) > now)
        .unwrap_or(false)
}

fn read(root: &Path, sub: &str) -> SentInvitesFile {
    let Ok(raw) = std::fs::read_to_string(path(root)) else {
        return SentInvitesFile::default();
    };
    let parsed: SentInvitesFile = match serde_json::from_str(&raw) {
        Ok(parsed) => parsed,
        Err(_) => return SentInvitesFile::default(),
    };

    if parsed.member_sub != sub {
        return SentInvitesFile::default();
    }

    parsed
}

fn write(root: &Path, file: &SentInvitesFile) -> Result<(), AppError> {
    let body = serde_json::to_string_pretty(file).map_err(|e| AppError::File {
        message: e.to_string(),
    })?;

    std::fs::write(path(root), body).map_err(|e| AppError::File {
        message: e.to_string(),
    })
}

/// Every invitation this member sent from this computer that has not expired yet.
pub fn load(root: &Path, sub: &str, now: DateTime<Utc>) -> Vec<SentInvite> {
    let mut live_invites: Vec<SentInvite> = read(root, sub)
        .invites
        .into_iter()
        .filter(|invite| live(invite, now))
        .collect();

    // Soonest expiry first: the row the member has to act on is the one about to run out.
    live_invites.sort_by(|a, b| a.expires_at.cmp(&b.expires_at));

    live_invites
}

/// Remembers one invitation the service has just created, replacing any record with the same id.
///
/// Replacement rather than append, because the id is the service's own: re-sending to the same
/// address mints a NEW invitation with a new id, so two rows for one id could only be this file
/// disagreeing with itself.
pub fn remember(
    root: &Path,
    sub: &str,
    invite: SentInvite,
    now: DateTime<Utc>,
) -> Result<Vec<SentInvite>, AppError> {
    let mut file = read(root, sub);
    file.member_sub = sub.to_string();
    file.invites
        .retain(|existing| existing.invite_id != invite.invite_id && live(existing, now));
    file.invites.push(invite);

    write(root, &file)?;

    Ok(load(root, sub, now))
}

/// Forgets one invitation, which is what a revoke and a decline both leave behind.
pub fn forget(
    root: &Path,
    sub: &str,
    invite_id: &str,
    now: DateTime<Utc>,
) -> Result<Vec<SentInvite>, AppError> {
    let mut file = read(root, sub);
    file.member_sub = sub.to_string();
    file.invites
        .retain(|existing| existing.invite_id != invite_id && live(existing, now));

    write(root, &file)?;

    Ok(load(root, sub, now))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-02T18:00:00Z")
            .expect("fixed instant")
            .with_timezone(&Utc)
    }

    fn invite(id: &str, expires_at: &str) -> SentInvite {
        SentInvite {
            invite_id: id.to_string(),
            household_id: "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60".to_string(),
            email: "partner@example.com".to_string(),
            expires_at: expires_at.to_string(),
        }
    }

    fn root() -> tempfile::TempDir {
        tempfile::tempdir().expect("temp dir")
    }

    #[test]
    fn a_computer_that_has_invited_nobody_has_no_rows() {
        let dir = root();

        assert!(load(dir.path(), "sub-a", now()).is_empty());
    }

    #[test]
    fn an_invitation_is_remembered_with_the_address_the_member_typed() {
        let dir = root();

        let rows = remember(
            dir.path(),
            "sub-a",
            invite("inv-1", "2026-12-09T18:00:00Z"),
            now(),
        )
        .expect("remembered");

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].email, "partner@example.com");
        assert_eq!(load(dir.path(), "sub-a", now()), rows);
    }

    #[test]
    fn an_expired_invitation_is_dropped_on_read_rather_than_rendered() {
        let dir = root();
        remember(
            dir.path(),
            "sub-a",
            invite("inv-old", "2026-11-01T18:00:00Z"),
            DateTime::parse_from_rfc3339("2026-10-25T18:00:00Z")
                .expect("instant")
                .with_timezone(&Utc),
        )
        .expect("remembered");

        assert!(load(dir.path(), "sub-a", now()).is_empty());
    }

    #[test]
    fn an_unreadable_expiry_counts_as_expired() {
        let dir = root();
        let file = SentInvitesFile {
            member_sub: "sub-a".to_string(),
            invites: vec![invite("inv-1", "whenever")],
        };
        write(dir.path(), &file).expect("written");

        assert!(load(dir.path(), "sub-a", now()).is_empty());
    }

    #[test]
    fn re_sending_to_the_same_address_leaves_one_row_per_invitation_id() {
        let dir = root();
        remember(
            dir.path(),
            "sub-a",
            invite("inv-1", "2026-12-09T18:00:00Z"),
            now(),
        )
        .expect("remembered");
        let rows = remember(
            dir.path(),
            "sub-a",
            invite("inv-1", "2026-12-10T18:00:00Z"),
            now(),
        )
        .expect("remembered");

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].expires_at, "2026-12-10T18:00:00Z");
    }

    #[test]
    fn revoking_forgets_only_that_invitation() {
        let dir = root();
        remember(
            dir.path(),
            "sub-a",
            invite("inv-1", "2026-12-09T18:00:00Z"),
            now(),
        )
        .expect("remembered");
        remember(
            dir.path(),
            "sub-a",
            invite("inv-2", "2026-12-08T18:00:00Z"),
            now(),
        )
        .expect("remembered");

        let rows = forget(dir.path(), "sub-a", "inv-1", now()).expect("forgotten");

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].invite_id, "inv-2");
    }

    /// Soonest expiry first, so the row the member has to act on is the first one they read.
    #[test]
    fn rows_are_ordered_by_how_soon_they_run_out() {
        let dir = root();
        remember(
            dir.path(),
            "sub-a",
            invite("inv-late", "2026-12-09T18:00:00Z"),
            now(),
        )
        .expect("remembered");
        remember(
            dir.path(),
            "sub-a",
            invite("inv-soon", "2026-12-03T18:00:00Z"),
            now(),
        )
        .expect("remembered");

        let rows = load(dir.path(), "sub-a", now());

        assert_eq!(rows[0].invite_id, "inv-soon");
        assert_eq!(rows[1].invite_id, "inv-late");
    }

    /// The same guard `household::state` applies: a file naming another signed-in person is not
    /// this person's, so it reads as nothing instead of leaking their partner's address.
    #[test]
    fn another_persons_file_reads_as_nothing() {
        let dir = root();
        remember(
            dir.path(),
            "sub-a",
            invite("inv-1", "2026-12-09T18:00:00Z"),
            now(),
        )
        .expect("remembered");

        assert!(load(dir.path(), "sub-b", now()).is_empty());
    }

    #[test]
    fn a_corrupt_file_reads_as_nothing_rather_than_failing_the_surface() {
        let dir = root();
        std::fs::write(path(dir.path()), "{not json").expect("written");

        assert!(load(dir.path(), "sub-a", now()).is_empty());
    }
}
