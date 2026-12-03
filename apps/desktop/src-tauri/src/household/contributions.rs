//! The household side of HD-8: reading the OTHER members' published projections (Story 38.3).
//!
//! The partner's shared accounts and assets are not replicated into the shared ledger — they stay
//! theirs. What crosses is one object per member, `hh/<hid>/members/<sub>/shared`, written by that
//! member's own computer (Story 38.2) and read here. This module is the reader:
//!
//! 1. fetch every member's object, including THIS member's own — the household dataset cannot
//!    open the personal one, so "Shared by you" is the member's own projection fetched back rather
//!    than a second connection to a ledger that is not the open one (HD-8, AD-6);
//! 2. decode it through `projection::decode`, which verifies the object's own content hash and
//!    refuses a format version this build does not know;
//! 3. cache it in `household_contribution_cache`, replacing that member's rows whole, so the
//!    household view renders offline with each item's honest `as_of` age (FR-18);
//! 4. purge every member the household no longer has.
//!
//! THREE ANSWERS, not two, and the distinction is the whole honesty of the surface:
//!
//! - a DECODED projection (even an empty one) replaces that member's cache — which is FR-20: an
//!   item its owner stopped sharing is absent from the new object and must leave the view;
//! - a MISSING object is no contribution, not an error (Story 38.2 publishes nothing at all until
//!   there is something to say), so it replaces the cache with nothing;
//! - an UNREADABLE or unreachable object leaves the previous cache exactly as it was. One corrupt
//!   object or one dropped connection must not blank out a member's half of the household.

use crate::db::household::CachedContribution;
use crate::error::AppError;
use crate::household::client::{HouseholdProjectionItem, HouseholdProjectionV1};
use crate::household::projection;
use crate::sync::store::StoreError;
use rusqlite::Connection;

/// Reading one member's projection object, and nothing more.
///
/// A port of its own rather than the sync transport, for the reason AD-14 states: the transport is
/// nameable only inside `sync/`, so the one implementation lives beside the brokered session
/// (`sync::household_host`) and these tests need no object store at all. Read-only by shape: this
/// side of the feature has nothing to write to another member's prefix, and IAM refuses it anyway
/// (HD-3's single-writer condition).
pub trait ProjectionSource {
    /// The stored object, or `None` when the key does not exist.
    async fn read(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError>;
}

/// What one member's object amounted to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// A projection this build could read. An empty `Vec` is a member who shares nothing.
    Items(Vec<CachedContribution>),
    /// No object: the member has never published, or their projection was removed with their
    /// membership (FR-20, HD-9's removal cleanup).
    Missing,
    /// The object could not be read, or could not be reached. The cache is left alone.
    Unreadable { reason: &'static str },
}

/// One member's fetch result, labelled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberProjection {
    pub member_sub: String,
    pub fetched: Fetched,
}

/// What a refresh did, in counts and states only (AD-16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stored {
    pub members: usize,
    pub items: usize,
    pub purged: usize,
    pub unreadable: usize,
}

/// Reads every member's projection, in the order the member list gives.
///
/// Sequential rather than concurrent: a household is two people today (`max_members`), so a join
/// would buy one round trip and cost the error handling that makes each member's answer
/// independent of the others'.
pub async fn fetch<S: ProjectionSource>(
    source: &S,
    member_subs: &[String],
) -> Vec<MemberProjection> {
    let mut answers = Vec::with_capacity(member_subs.len());

    for member_sub in member_subs {
        let fetched = fetch_one(source, member_sub).await;
        answers.push(MemberProjection {
            member_sub: member_sub.clone(),
            fetched,
        });
    }

    answers
}

async fn fetch_one<S: ProjectionSource>(source: &S, member_sub: &str) -> Fetched {
    match source.read(&projection::key_for(member_sub)).await {
        Ok(None) => Fetched::Missing,
        Ok(Some(bytes)) => match projection::decode(&bytes) {
            Ok(decoded) => items_of(member_sub, &decoded),
            Err(_) => Fetched::Unreadable {
                reason: "undecodable",
            },
        },
        Err(StoreError::NotFound) => Fetched::Missing,
        Err(_) => Fetched::Unreadable {
            reason: "transport",
        },
    }
}

/// The decoded projection as cache rows, refusing one that claims to be somebody else's.
///
/// `members/<sub>/` has exactly one writer (HD-3), so a projection whose `member_sub` is not the
/// one whose key it was read from cannot happen without a defect — and labelling a member's items
/// with another member's name is the one mistake this surface must never make, because the whole
/// promise is "these are THEIRS and you cannot touch them".
fn items_of(member_sub: &str, decoded: &HouseholdProjectionV1) -> Fetched {
    if decoded.member_sub != member_sub {
        return Fetched::Unreadable {
            reason: "member_mismatch",
        };
    }

    Fetched::Items(
        decoded
            .items
            .iter()
            .map(|item| row_of(member_sub, item))
            .collect(),
    )
}

fn row_of(member_sub: &str, item: &HouseholdProjectionItem) -> CachedContribution {
    CachedContribution {
        member_sub: member_sub.to_string(),
        source_uuid: item.source_uuid.clone(),
        kind: item.kind.clone(),
        name: item.name.clone(),
        item_type: item.item_type.clone(),
        institution: item.institution.clone(),
        currency: item.currency.clone(),
        balance_cents: item.balance_cents,
        value_cents: item.value_cents,
        as_of: item.as_of.clone(),
    }
}

/// Writes a fetch into the cache and purges the members the household no longer has.
///
/// The caller owns the transaction (`ActiveDataset::write_uncaptured`), so one refresh is one
/// atomic replacement: the surface never reads a household with one member's new projection and
/// another member's half-deleted one.
pub fn store(
    conn: &Connection,
    answers: &[MemberProjection],
    member_subs: &[String],
    fetched_at: &str,
) -> Result<Stored, AppError> {
    let mut stored = Stored::default();

    for answer in answers {
        match &answer.fetched {
            Fetched::Items(items) => {
                crate::db::household::replace_member_contributions(
                    conn,
                    &answer.member_sub,
                    items,
                    fetched_at,
                )?;
                stored.members += 1;
                stored.items += items.len();
            }
            // Absence is an answer: nothing is shared, so nothing stays cached.
            Fetched::Missing => {
                crate::db::household::replace_member_contributions(
                    conn,
                    &answer.member_sub,
                    &[],
                    fetched_at,
                )?;
                stored.members += 1;
            }
            Fetched::Unreadable { .. } => stored.unreadable += 1,
        }
    }

    stored.purged = crate::db::household::purge_members_not_in(conn, member_subs)?;

    // The refresh's own verdict on whether this computer now knows what the WHOLE household
    // shares (38.4's review finding): a snapshot's `total_cents` is last-write-wins on an identity
    // both members derive from the date, so a computer that is missing one member's projection
    // must not record a figure that would overwrite a complete one. `Unreadable` is the only
    // answer that leaves a member unresolved — an absent object is an answer.
    if stored.unreadable == 0 && !member_subs.is_empty() {
        crate::db::household::mark_contributions_complete(conn, member_subs)?;
    } else {
        crate::db::household::clear_contributions_completeness(conn)?;
    }

    Ok(stored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::household::cached_contributions;
    use crate::db::test_dataset::migrated_dataset;
    use crate::household::client::PROJECTION_FORMAT_VERSION;
    use std::collections::HashMap;
    use tempfile::TempDir;

    const ME: &str = "66666666-7777-8888-9999-000000000000";
    const PARTNER: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";

    /// One bucket of projection objects, which is the whole of what this port is.
    #[derive(Default)]
    struct FakeSource {
        objects: HashMap<String, Vec<u8>>,
        fault: Option<StoreError>,
    }

    impl ProjectionSource for FakeSource {
        async fn read(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
            if let Some(error) = &self.fault {
                return Err(clone_error(error));
            }

            Ok(self.objects.get(key).cloned())
        }
    }

    /// A store that cannot be reached: the one failure every offline test is about.
    fn unreachable_transport() -> StoreError {
        StoreError::Transport {
            operation: crate::sync::store::StoreOp::Get,
            status: None,
            code: None,
            retryable: true,
        }
    }

    fn clone_error(error: &StoreError) -> StoreError {
        match error {
            StoreError::NotFound => StoreError::NotFound,
            _ => unreachable_transport(),
        }
    }

    fn item(name: &str, kind: &str, cents: i64, as_of: &str) -> HouseholdProjectionItem {
        let is_account = kind == projection::KIND_ACCOUNT;

        HouseholdProjectionItem {
            source_uuid: format!("00000000-0000-0000-0000-0000000000{:02x}", name.len()),
            kind: kind.to_string(),
            name: name.to_string(),
            item_type: if is_account { "tfsa" } else { "vehicle" }.to_string(),
            institution: is_account.then(|| "Wealthsimple".to_string()),
            currency: is_account.then(|| "CAD".to_string()),
            balance_cents: is_account.then_some(cents),
            value_cents: (!is_account).then_some(cents),
            as_of: as_of.to_string(),
        }
    }

    fn published(member_sub: &str, items: Vec<HouseholdProjectionItem>) -> Vec<u8> {
        let projection = HouseholdProjectionV1 {
            format_version: PROJECTION_FORMAT_VERSION,
            member_sub: member_sub.to_string(),
            household_id: HID.to_string(),
            generated_at: "2026-12-02T12:00:00Z".to_string(),
            items,
        };

        projection::encode(&projection)
            .expect("the projection encodes")
            .bytes
    }

    fn dataset() -> (TempDir, Connection) {
        let dir = TempDir::new().expect("temp dir");
        let conn = migrated_dataset(&dir.path().join("nixus.db"));
        (dir, conn)
    }

    fn members() -> Vec<String> {
        vec![ME.to_string(), PARTNER.to_string()]
    }

    /// The first acceptance criterion: opening the household caches every member's projection,
    /// including the member's own, with each item's own `as_of`.
    #[tokio::test]
    async fn a_refresh_caches_every_members_projection_including_my_own() {
        let (_dir, conn) = dataset();
        let mut source = FakeSource::default();
        source.objects.insert(
            projection::key_for(PARTNER),
            published(
                PARTNER,
                vec![
                    item(
                        "Émilie TFSA",
                        projection::KIND_ACCOUNT,
                        4_892_010,
                        "2026-12-02 11:48:00",
                    ),
                    item(
                        "RAV4 2022",
                        projection::KIND_PASSIVE_ASSET,
                        2_850_000,
                        "2026-12-02 11:48:00",
                    ),
                ],
            ),
        );
        source.objects.insert(
            projection::key_for(ME),
            published(
                ME,
                vec![item(
                    "Self-Managed TFSA",
                    projection::KIND_ACCOUNT,
                    11_744_593,
                    "2026-12-02 09:00:00",
                )],
            ),
        );

        let answers = fetch(&source, &members()).await;
        let stored = store(&conn, &answers, &members(), "2026-12-02 12:00:00").expect("stored");

        assert_eq!(stored.members, 2);
        assert_eq!(stored.items, 3);
        assert_eq!(stored.unreadable, 0);

        let cached = cached_contributions(&conn).expect("the cache reads");
        assert_eq!(cached.len(), 3);
        assert_eq!(
            cached
                .iter()
                .filter(|row| row.member_sub == ME)
                .map(|row| row.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Self-Managed TFSA"],
            "my own contribution comes from my own published projection, not from the personal DB"
        );
        let partner_asset = cached
            .iter()
            .find(|row| row.name == "RAV4 2022")
            .expect("the asset is cached");
        assert_eq!(partner_asset.value_cents, Some(2_850_000));
        assert_eq!(partner_asset.balance_cents, None);
        assert_eq!(
            partner_asset.as_of, "2026-12-02 11:48:00",
            "the item's own stamp is cached, never the fetch time"
        );
    }

    /// A member with no object contributes nothing, and that is not an error (Story 38.2).
    #[tokio::test]
    async fn a_missing_projection_is_no_contribution_and_clears_what_was_cached() {
        let (_dir, conn) = dataset();
        let mut source = FakeSource::default();
        source.objects.insert(
            projection::key_for(PARTNER),
            published(
                PARTNER,
                vec![item(
                    "Émilie TFSA",
                    projection::KIND_ACCOUNT,
                    1,
                    "2026-12-02 11:48:00",
                )],
            ),
        );

        let answers = fetch(&source, &members()).await;
        store(&conn, &answers, &members(), "2026-12-02 12:00:00").expect("stored");
        assert_eq!(cached_contributions(&conn).expect("read").len(), 1);

        // FR-20: the owner unshares their last item, so the next object is gone (or empty).
        let empty = FakeSource::default();
        let answers = fetch(&empty, &members()).await;
        let stored = store(&conn, &answers, &members(), "2026-12-02 12:05:00").expect("stored");

        assert_eq!(stored.members, 2);
        assert_eq!(stored.items, 0);
        assert!(cached_contributions(&conn).expect("read").is_empty());
    }

    /// An unreachable store leaves yesterday's cache readable: offline is a state, not a failure.
    #[tokio::test]
    async fn an_unreachable_store_leaves_the_cache_exactly_as_it_was() {
        let (_dir, conn) = dataset();
        let mut source = FakeSource::default();
        source.objects.insert(
            projection::key_for(PARTNER),
            published(
                PARTNER,
                vec![item(
                    "Émilie TFSA",
                    projection::KIND_ACCOUNT,
                    4_892_010,
                    "2026-12-02 11:48:00",
                )],
            ),
        );
        let answers = fetch(&source, &members()).await;
        store(&conn, &answers, &members(), "2026-12-02 12:00:00").expect("stored");

        let offline = FakeSource {
            objects: HashMap::new(),
            fault: Some(unreachable_transport()),
        };
        let answers = fetch(&offline, &members()).await;
        let stored = store(&conn, &answers, &members(), "2026-12-02 12:05:00").expect("stored");

        assert_eq!(stored.unreadable, 2);
        assert_eq!(stored.members, 0);
        let cached = cached_contributions(&conn).expect("read");
        assert_eq!(cached.len(), 1, "the partner's balance is still readable");
        assert_eq!(cached[0].as_of, "2026-12-02 11:48:00");
    }

    /// A corrupt object is refused by `projection::decode`, and refusing it must not blank the view.
    #[tokio::test]
    async fn a_corrupt_object_is_refused_without_touching_the_cache() {
        let (_dir, conn) = dataset();
        let mut source = FakeSource::default();
        source.objects.insert(
            projection::key_for(PARTNER),
            published(
                PARTNER,
                vec![item(
                    "Émilie TFSA",
                    projection::KIND_ACCOUNT,
                    4_892_010,
                    "2026-12-02 11:48:00",
                )],
            ),
        );
        let answers = fetch(&source, &members()).await;
        store(&conn, &answers, &members(), "2026-12-02 12:00:00").expect("stored");

        let mut corrupt = source
            .objects
            .remove(&projection::key_for(PARTNER))
            .expect("bytes");
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0xff;
        source.objects.insert(projection::key_for(PARTNER), corrupt);

        let answers = fetch(&source, &members()).await;
        assert!(matches!(
            answers
                .iter()
                .find(|answer| answer.member_sub == PARTNER)
                .map(|answer| &answer.fetched),
            Some(Fetched::Unreadable { .. })
        ));

        store(&conn, &answers, &members(), "2026-12-02 12:05:00").expect("stored");
        assert_eq!(cached_contributions(&conn).expect("read").len(), 1);
    }

    /// An object labelled with another member is never shown under this one's name.
    #[tokio::test]
    async fn a_projection_claiming_another_member_is_refused() {
        let source = FakeSource {
            objects: HashMap::from([(
                projection::key_for(PARTNER),
                published(
                    ME,
                    vec![item(
                        "Mine",
                        projection::KIND_ACCOUNT,
                        1,
                        "2026-12-02 11:00:00",
                    )],
                ),
            )]),
            fault: None,
        };

        let answers = fetch(&source, &[PARTNER.to_string()]).await;

        assert_eq!(
            answers[0].fetched,
            Fetched::Unreadable {
                reason: "member_mismatch"
            }
        );
    }

    /// The first acceptance criterion's second half: a member who left takes their rows with them.
    #[tokio::test]
    async fn rows_of_a_member_who_is_no_longer_in_the_household_are_purged() {
        let (_dir, conn) = dataset();
        let mut source = FakeSource::default();
        for (member, name) in [(ME, "Mine"), (PARTNER, "Theirs")] {
            source.objects.insert(
                projection::key_for(member),
                published(
                    member,
                    vec![item(
                        name,
                        projection::KIND_ACCOUNT,
                        10,
                        "2026-12-02 11:00:00",
                    )],
                ),
            );
        }
        let answers = fetch(&source, &members()).await;
        store(&conn, &answers, &members(), "2026-12-02 12:00:00").expect("stored");
        assert_eq!(cached_contributions(&conn).expect("read").len(), 2);

        // The partner has left: the roster now names only me.
        let remaining = vec![ME.to_string()];
        let answers = fetch(&source, &remaining).await;
        let stored = store(&conn, &answers, &remaining, "2026-12-02 12:05:00").expect("stored");

        assert_eq!(stored.purged, 1);
        let cached = cached_contributions(&conn).expect("read");
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].member_sub, ME);
    }

    /// An empty member list is a failed read, not a household with nobody in it.
    #[tokio::test]
    async fn an_empty_member_list_purges_nothing() {
        let (_dir, conn) = dataset();
        let mut source = FakeSource::default();
        source.objects.insert(
            projection::key_for(PARTNER),
            published(
                PARTNER,
                vec![item(
                    "Theirs",
                    projection::KIND_ACCOUNT,
                    10,
                    "2026-12-02 11:00:00",
                )],
            ),
        );
        let answers = fetch(&source, &members()).await;
        store(&conn, &answers, &members(), "2026-12-02 12:00:00").expect("stored");

        let stored = store(&conn, &[], &[], "2026-12-02 12:05:00").expect("stored");

        assert_eq!(stored.purged, 0);
        assert_eq!(cached_contributions(&conn).expect("read").len(), 1);
    }
}
