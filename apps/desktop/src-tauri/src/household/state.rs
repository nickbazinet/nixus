//! What this computer last knew about its household, on disk beside the dataset registry.
//!
//! It exists for one reason, and it is NFR-8: a household-service outage must leave launch and the
//! personal ledger untouched. Every question the app asks before it can draw a frame — is there a
//! household, may this dataset be opened, is it read-only — therefore has to be answerable with no
//! network call, and `GET /me` is a network call.
//!
//! It is a CACHE and never an authority:
//!
//! - It never grants access to anything. The brokered session is the only thing that can
//!   (HD-3/HD-13: the service decides, enforced by the session policy), so the worst a stale or
//!   hand-edited file can do is let a member open a dataset whose sync then refuses every request.
//! - It is written only from an answer the service just gave, so it cannot invent a membership.
//! - A `removed` membership is the one state it is trusted to REFUSE on, which is the safe
//!   direction: the real refusal still comes from `/credentials` (36.5's order puts membership
//!   first), and refusing locally only means the member sees their local copy sooner (HD-10).
//!
//! It lives at the GLOBAL root rather than inside the household dataset, because the second
//! computer's discovery (FR-10) has to answer "do I have this household?" before any dataset for
//! it exists.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::AppError;

const FILE_NAME: &str = "household-state.json";

/// The access level the brokered session last granted (HD-9). Mirrors the contract's
/// `ACCESS_LEVELS` rather than restating a boolean, so `read_only` has one spelling.
pub const ACCESS_READ_WRITE: &str = "read_write";
pub const ACCESS_READ_ONLY: &str = "read_only";

/// The OTHER member's standing, as the last `GET /me` stated it (FR-41, HD-9).
///
/// It carries a status and a date and NOTHING ELSE on purpose: the partner's banner (mockup
/// `18-grace-partner`) must say that the plan ended without saying WHY, because a cancellation and
/// a failed card are that member's billing information and not this computer's to publish. There
/// is therefore no `removal_reason` and no entitlement member here — not even a private one — so a
/// later surface cannot read a reason that was never carried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartnerStanding {
    pub display_name: String,
    /// `active`, `grace` or `removed` (`client::MEMBER_STATUSES`).
    pub status: String,
    /// RFC 3339, set only for a `grace` member: the day their read-only week ends.
    pub grace_ends_at: Option<String>,
}

/// One member's last known standing in one household.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HouseholdState {
    pub household_id: String,
    pub household_name: String,
    /// The user-pool `sub` this is about. A machine may hold several accounts' sessions, so a state
    /// that did not name its own subject could be read as another person's membership.
    pub member_sub: String,
    /// `active`, `grace` or `removed` (`client::MEMBER_STATUSES`).
    pub status: String,
    /// `read_write` or `read_only`, from the last brokered session (HD-9). `None` before one has
    /// ever been brokered on this computer.
    pub access: Option<String>,
    /// FR-41: the day this member's read-only week ends, from `GET /me`'s own member row. `None`
    /// unless the service has put them in `grace`.
    ///
    /// `serde(default)` on this and on `partner`, like every field added to a file an earlier build
    /// already wrote: a state written before 37.6 carries neither, and a missing field must read as
    /// "nothing known" rather than make the whole cache unparsable (AD-16's direction).
    #[serde(default)]
    pub grace_ends_at: Option<String>,
    /// The other member's standing, for the partner's banner (mockup `18-grace-partner`).
    #[serde(default)]
    pub partner: Option<PartnerStanding>,
    /// The local dataset holding this household's ledger, once one exists.
    pub dataset_id: Option<String>,
    /// RFC 3339, for diagnostics only: nothing branches on how old this is, because an old cache
    /// is still the best answer available offline.
    pub updated_at: String,
}

impl HouseholdState {
    /// Whether this member may still open the household at all.
    ///
    /// `grace` CAN: FR-41 keeps a lapsed member reading, and HD-9 makes the dataset read-only
    /// instead of unreachable.
    pub fn may_open(&self) -> bool {
        self.status != "removed"
    }

    /// HD-9's dataset mode, derived from the session's access level and nothing else.
    ///
    /// `ReadOnly::No` when no session has been brokered yet: the flag's job is to stop writes that
    /// could never publish, and before the first broker there is nothing to know — the refusal
    /// then comes from the broker itself, which is the authority.
    pub fn read_only(&self) -> crate::db::ReadOnly {
        match self.access.as_deref() {
            Some(ACCESS_READ_ONLY) => crate::db::ReadOnly::Household,
            _ => crate::db::ReadOnly::No,
        }
    }
}

fn path(root: &Path) -> PathBuf {
    root.join(FILE_NAME)
}

/// What this computer knows for `sub`, or `None`.
///
/// An unreadable or unparsable file is `None` and NOT an error: this is consulted on the launch
/// path, and a corrupt cache must degrade to "nothing known" rather than refuse to start the app
/// (AD-16). A state belonging to another subject is also `None`.
pub fn load(root: &Path, sub: &str) -> Option<HouseholdState> {
    let raw = std::fs::read_to_string(path(root)).ok()?;
    let state = serde_json::from_str::<HouseholdState>(&raw).ok()?;

    (state.member_sub == sub).then_some(state)
}

/// Replaces what this computer knows. Errors propagate: a caller that has just been told by the
/// service which household it is in needs to know whether that was recorded.
pub fn save(root: &Path, state: &HouseholdState) -> Result<(), AppError> {
    crate::json_store::write_json_atomic(&path(root), state)
}

/// Forgets the household for `sub` (left, removed, or signed out of).
///
/// A no-op when the file describes somebody else, so signing out of one account cannot erase
/// another's membership from a shared computer.
pub fn clear(root: &Path, sub: &str) -> Result<(), AppError> {
    if load(root, sub).is_none() {
        return Ok(());
    }

    match std::fs::remove_file(path(root)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(AppError::File {
            message: format!("Failed to forget the household state: {error}"),
        }),
    }
}

/// Records the access level a brokered session just granted (HD-9).
///
/// Written from `/credentials`' answer and nowhere else, because that answer IS the authority: the
/// session policy is what actually permits or refuses a write (HD-13), and this only makes the
/// local dataset agree with it instead of buffering changes that could never publish.
///
/// A no-op when this computer knows of a DIFFERENT household: an answer about one household says
/// nothing about another's access level.
pub fn record_access(
    root: &Path,
    sub: &str,
    household_id: &str,
    access: &str,
) -> Result<(), AppError> {
    let Some(known) = load(root, sub) else {
        return Ok(());
    };
    if known.household_id != household_id || known.access.as_deref() == Some(access) {
        return Ok(());
    }

    save(
        root,
        &HouseholdState {
            access: Some(access.to_string()),
            updated_at: chrono::Utc::now().to_rfc3339(),
            ..known
        },
    )
}

/// Marks this member `removed` without waiting for the conversion that follows (HD-10).
///
/// Written the moment the service says the membership has ended, and BEFORE the household dataset
/// is copied or deleted: the status is what `authorize_selection` refuses on, so a relaunch in the
/// middle of a conversion cannot reopen the shared ledger and capture an edit into a log that can
/// never publish. The household name is kept, because the notice is named after it.
///
/// A no-op when this computer knows of a different household, for the same reason
/// `record_access` is: an answer about one household says nothing about another.
pub fn record_removed(root: &Path, sub: &str, household_id: &str) -> Result<(), AppError> {
    let Some(known) = load(root, sub) else {
        return Ok(());
    };
    if known.household_id != household_id || known.status == "removed" {
        return Ok(());
    }

    save(
        root,
        &HouseholdState {
            status: "removed".to_string(),
            updated_at: chrono::Utc::now().to_rfc3339(),
            ..known
        },
    )
}

/// The state an answer from `GET /me`, `POST /`, or an accept implies.
///
/// Built here rather than at each call site so three commands cannot record three different shapes
/// of the same fact. `access` and `dataset_id` are carried over from what this computer already
/// knew: neither is something `/me` reports.
pub fn from_membership(
    membership: &crate::household::client::HouseholdMembershipWire,
    previous: Option<&HouseholdState>,
) -> HouseholdState {
    let caller = membership.member_for_caller();
    let status = caller
        .map(|member| member.status.clone())
        // A membership whose roster does not contain the caller is a partially applied change
        // (36.3's 403 case). Recorded as `removed`, which refuses locally and lets the broker —
        // the authority — say what is actually true on the next call.
        .unwrap_or_else(|| "removed".to_string());

    HouseholdState {
        household_id: membership.household.household_id.clone(),
        household_name: membership.household.name.clone(),
        member_sub: membership.member_sub.clone(),
        status,
        access: previous
            .filter(|state| state.household_id == membership.household.household_id)
            .and_then(|state| state.access.clone()),
        // FR-41's date is `/me`'s to state, so it is replaced by every answer and never carried
        // over: a member restored to `active` must not keep yesterday's deadline.
        grace_ends_at: caller.and_then(|member| member.grace_ends_at.clone()),
        partner: membership
            .members
            .iter()
            .find(|member| member.member_sub != membership.member_sub)
            .map(|member| PartnerStanding {
                display_name: member.display_name.clone(),
                status: member.status.clone(),
                grace_ends_at: member.grace_ends_at.clone(),
            }),
        dataset_id: previous
            .filter(|state| state.household_id == membership.household.household_id)
            .and_then(|state| state.dataset_id.clone()),
        updated_at: chrono::Utc::now().to_rfc3339(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::household::client::{HouseholdMembershipWire, HouseholdWire, MemberWire};
    use tempfile::TempDir;

    const SUB: &str = "66666666-7777-8888-9999-000000000000";
    const OTHER: &str = "11111111-2222-3333-4444-555555555555";
    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";

    fn state(status: &str, access: Option<&str>) -> HouseholdState {
        HouseholdState {
            household_id: HID.to_string(),
            household_name: "Our place".to_string(),
            member_sub: SUB.to_string(),
            status: status.to_string(),
            access: access.map(str::to_string),
            grace_ends_at: None,
            partner: None,
            dataset_id: Some("dataset-1".to_string()),
            updated_at: "2026-12-02T00:00:00Z".to_string(),
        }
    }

    fn membership(status: &str) -> HouseholdMembershipWire {
        HouseholdMembershipWire {
            household: HouseholdWire {
                household_id: HID.to_string(),
                name: "Our place".to_string(),
                status: "active".to_string(),
                max_members: 2,
                version: 3,
                created_at: "2026-12-01T00:00:00Z".to_string(),
            },
            member_sub: SUB.to_string(),
            members: vec![MemberWire {
                member_sub: SUB.to_string(),
                display_name: "Nick".to_string(),
                status: status.to_string(),
                joined_at: "2026-12-01T00:00:00Z".to_string(),
                grace_ends_at: None,
                removed_at: None,
                removal_reason: None,
            }],
        }
    }

    #[test]
    fn what_was_saved_is_what_is_read_back() {
        let dir = TempDir::new().expect("temp dir");
        save(dir.path(), &state("active", Some(ACCESS_READ_WRITE))).expect("the state saves");

        assert_eq!(
            load(dir.path(), SUB),
            Some(state("active", Some(ACCESS_READ_WRITE)))
        );
    }

    /// A machine holds ONE session store but may have held several accounts' sessions. A state
    /// belonging to someone else must read as "nothing known", never as this person's membership.
    #[test]
    fn another_accounts_state_is_never_read_as_this_ones() {
        let dir = TempDir::new().expect("temp dir");
        save(dir.path(), &state("active", None)).expect("the state saves");

        assert_eq!(load(dir.path(), OTHER), None);
    }

    /// NFR-8 + AD-16: this is read on the launch path, so a corrupt cache degrades to "nothing
    /// known" instead of failing the start.
    #[test]
    fn a_corrupt_state_file_reads_as_nothing_known_rather_than_failing() {
        let dir = TempDir::new().expect("temp dir");
        std::fs::write(dir.path().join(FILE_NAME), "{ not json").expect("the file writes");

        assert_eq!(load(dir.path(), SUB), None);
        assert_eq!(load(dir.path(), OTHER), None);
    }

    #[test]
    fn clearing_forgets_this_subject_and_leaves_another_subjects_state_alone() {
        let dir = TempDir::new().expect("temp dir");
        save(dir.path(), &state("active", None)).expect("the state saves");

        clear(dir.path(), OTHER).expect("clearing another subject is a no-op");
        assert!(
            load(dir.path(), SUB).is_some(),
            "it was not this one's to clear"
        );

        clear(dir.path(), SUB).expect("clearing this subject works");
        assert_eq!(load(dir.path(), SUB), None);
        clear(dir.path(), SUB).expect("clearing twice is not an error");
    }

    /// HD-9: `grace` still opens the household — FR-41 keeps a lapsed member reading — and only
    /// `removed` refuses.
    #[test]
    fn only_a_removed_membership_refuses_to_open_the_household() {
        assert!(state("active", None).may_open());
        assert!(state("grace", None).may_open());
        assert!(!state("removed", None).may_open());
    }

    /// The dataset's write mode comes from the brokered session's access level and nothing else.
    #[test]
    fn the_datasets_write_mode_is_the_brokered_sessions_access_level() {
        assert_eq!(
            state("grace", Some(ACCESS_READ_ONLY)).read_only(),
            crate::db::ReadOnly::Household
        );
        assert_eq!(
            state("active", Some(ACCESS_READ_WRITE)).read_only(),
            crate::db::ReadOnly::No
        );
        assert_eq!(
            state("active", None).read_only(),
            crate::db::ReadOnly::No,
            "before the first broker there is nothing to know; the broker is the authority"
        );
    }

    #[test]
    fn a_membership_answer_records_the_callers_own_status_and_keeps_what_me_does_not_report() {
        let previous = state("active", Some(ACCESS_READ_ONLY));
        let recorded = from_membership(&membership("grace"), Some(&previous));

        assert_eq!(recorded.status, "grace");
        assert_eq!(recorded.household_id, HID);
        assert_eq!(
            recorded.access.as_deref(),
            Some(ACCESS_READ_ONLY),
            "`/me` does not report an access level, so the known one survives"
        );
        assert_eq!(recorded.dataset_id.as_deref(), Some("dataset-1"));
    }

    /// A different household means the previous household's access level and dataset say nothing
    /// about this one — carrying them over would make a second household inherit the first's mode.
    #[test]
    fn joining_another_household_carries_nothing_over_from_the_previous_one() {
        let previous = HouseholdState {
            household_id: "0000aaaa-bbbb-cccc-dddd-eeeeffff1111".to_string(),
            ..state("active", Some(ACCESS_READ_ONLY))
        };

        let recorded = from_membership(&membership("active"), Some(&previous));

        assert_eq!(recorded.access, None);
        assert_eq!(recorded.dataset_id, None);
    }

    /// HD-9: the brokered session's access level is what the dataset's write mode follows, and a
    /// session for another household says nothing about this one.
    #[test]
    fn a_brokered_access_level_is_recorded_for_its_own_household_only() {
        let dir = TempDir::new().expect("temp dir");
        save(dir.path(), &state("grace", None)).expect("the state saves");

        record_access(dir.path(), SUB, HID, ACCESS_READ_ONLY).expect("the access records");
        assert_eq!(
            load(dir.path(), SUB).map(|state| state.read_only()),
            Some(crate::db::ReadOnly::Household)
        );

        record_access(
            dir.path(),
            SUB,
            "0000aaaa-bbbb-cccc-dddd-eeeeffff1111",
            ACCESS_READ_WRITE,
        )
        .expect("another household's answer is a no-op");
        assert_eq!(
            load(dir.path(), SUB).and_then(|state| state.access),
            Some(ACCESS_READ_ONLY.to_string()),
            "an answer about another household must not lift this one's read-only mode"
        );

        record_access(dir.path(), SUB, HID, ACCESS_READ_WRITE).expect("the access records");
        assert_eq!(
            load(dir.path(), SUB).map(|state| state.read_only()),
            Some(crate::db::ReadOnly::No),
            "a member who paid again writes again, with no reopen"
        );
    }

    /// FR-41: the lapsed member's own deadline and the PARTNER's standing both come from `/me`,
    /// and the partner's carries no reason — the banner mockup `18-grace-partner` draws must say
    /// the plan ended without saying why.
    #[test]
    fn a_membership_answer_records_the_grace_deadline_and_the_partners_standing() {
        let mut answer = membership("active");
        answer.members.push(MemberWire {
            member_sub: OTHER.to_string(),
            display_name: "Émilie".to_string(),
            status: "grace".to_string(),
            joined_at: "2026-12-01T00:00:00Z".to_string(),
            grace_ends_at: Some("2026-12-08T00:00:00Z".to_string()),
            removed_at: None,
            removal_reason: Some("lapsed".to_string()),
        });

        let recorded = from_membership(&answer, None);
        let partner = recorded.partner.expect("the other member is the partner");

        assert_eq!(recorded.grace_ends_at, None, "the caller is still active");
        assert_eq!(partner.display_name, "Émilie");
        assert_eq!(partner.status, "grace");
        assert_eq!(
            partner.grace_ends_at.as_deref(),
            Some("2026-12-08T00:00:00Z")
        );
        assert!(
            !serde_json::to_string(&partner)
                .expect("the partner serializes")
                .contains("lapsed"),
            "the reason the plan ended is the partner's billing information, never carried here"
        );
    }

    /// The caller's own deadline is replaced by every answer and never carried over: a member
    /// restored to `active` must not keep last week's date and keep reading "until Dec 8".
    #[test]
    fn a_deadline_does_not_survive_an_answer_that_no_longer_states_one() {
        let mut lapsed = membership("grace");
        lapsed.members[0].grace_ends_at = Some("2026-12-08T00:00:00Z".to_string());

        let in_grace = from_membership(&lapsed, None);
        assert_eq!(
            in_grace.grace_ends_at.as_deref(),
            Some("2026-12-08T00:00:00Z")
        );

        let restored = from_membership(&membership("active"), Some(&in_grace));
        assert_eq!(restored.grace_ends_at, None);
        assert_eq!(restored.status, "active");
    }

    /// A state file written before 37.6 carries neither new field. It must still read as this
    /// person's membership: a cache that fails to parse is a member with no household at all.
    #[test]
    fn a_state_written_before_the_grace_fields_existed_still_reads() {
        let dir = TempDir::new().expect("temp dir");
        std::fs::write(
            dir.path().join(FILE_NAME),
            format!(
                r#"{{"household_id":"{HID}","household_name":"Our place","member_sub":"{SUB}",
                   "status":"grace","access":"read_only","dataset_id":"dataset-1",
                   "updated_at":"2026-12-02T00:00:00Z"}}"#
            ),
        )
        .expect("the file writes");

        let read = load(dir.path(), SUB).expect("an older state is still this person's membership");
        assert_eq!(read.grace_ends_at, None);
        assert_eq!(read.partner, None);
        assert_eq!(read.read_only(), crate::db::ReadOnly::Household);
    }

    /// 36.3's partially-applied-removal case: a roster that does not name the caller is recorded as
    /// `removed`, which refuses locally and leaves the broker to state what is true.
    #[test]
    fn a_roster_that_does_not_name_the_caller_is_recorded_as_removed() {
        let mut answer = membership("active");
        answer.members.clear();

        assert_eq!(from_membership(&answer, None).status, "removed");
        assert!(!from_membership(&answer, None).may_open());
    }

    /// HD-10: the moment the service says the membership has ended, the cache says `removed` —
    /// which is what `authorize_selection` refuses on while the conversion is still owed. The
    /// household NAME survives, because the copy and the notice are named after it.
    #[test]
    fn a_membership_that_has_ended_is_recorded_removed_before_anything_is_copied() {
        let dir = TempDir::new().expect("temp dir");
        save(dir.path(), &state("active", Some(ACCESS_READ_WRITE))).expect("the state saves");

        record_removed(dir.path(), SUB, HID).expect("the status records");

        let after = load(dir.path(), SUB).expect("still known");
        assert_eq!(after.status, "removed");
        assert!(!after.may_open(), "the shared ledger stops opening");
        assert_eq!(
            after.household_name, "Our place",
            "the copy is named for it"
        );
        assert_eq!(after.dataset_id.as_deref(), Some("dataset-1"));

        record_removed(dir.path(), SUB, "0000aaaa-bbbb-cccc-dddd-eeeeffff1111")
            .expect("another household's departure is a no-op");
        record_removed(dir.path(), OTHER, HID).expect("another subject is a no-op");
        assert_eq!(
            load(dir.path(), SUB).map(|state| state.status),
            Some("removed".to_string())
        );
    }
}
