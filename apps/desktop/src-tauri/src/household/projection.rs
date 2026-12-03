//! The published projection's bytes: `hh/<hid>/members/<sub>/shared`, format v1 (HD-8).
//!
//! The object is a sync object like every other one in this feature — `sync::object`'s header
//! around a zstd-compressed payload — and that is deliberate rather than convenient: a projection
//! restored from a backup, read by a later build or handed over by a future transport still says
//! what format it is, whether it is encrypted and what produced it, without trusting the transport
//! (AD-8). The payload is the shared contract's `HouseholdProjectionV1` as JSON, so the one place
//! the shape is agreed is `packages/shared` (Story 36.2) and this file only frames it.
//!
//! TWO HASHES, on purpose:
//!
//! - the HEADER's `content_sha256` is the sha256 of the payload bytes, exactly as every other sync
//!   object carries it, so a corrupt or truncated projection is detected by the reader;
//! - the IDENTITY hash is taken over the projection WITHOUT `generated_at`, and it is what the
//!   publisher compares. It has to exclude the timestamp: otherwise every recompute would look
//!   like a change and the member's two computers — which derive identical content from converged
//!   data — would never agree that there is nothing to publish (HD-8's "the content is derived
//!   from converged data").
//!
//! Money is integer cents end to end: the payload members are `i64`, and nothing here divides.

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::db::household::SharedItemRow;
use crate::error::AppError;
use crate::household::client::{HouseholdProjectionItem, HouseholdProjectionV1};
use crate::sync::object::{ObjectHeader, ObjectHeaderError};

/// The contract's own kind vocabulary, named rather than re-spelled so a renamed kind is a compile
/// error here instead of a string two readers disagree about.
pub const KIND_ACCOUNT: &str = crate::household::client::PROJECTION_ITEM_KINDS[0];
pub const KIND_PASSIVE_ASSET: &str = crate::household::client::PROJECTION_ITEM_KINDS[1];

/// zstd level 3 — zstd's default, and the level the rest of this feature is calibrated on
/// (`sync::segment`, `sync::snapshot`). A projection is a few hundred bytes of repetitive JSON.
const COMPRESSION_LEVEL: i32 = 3;

/// What the header's `schema_version` carries for a projection: the PROJECTION format version, not
/// the dataset's schema version.
///
/// A projection is never applied to a schema — the partner caches it (Story 38.3) and sums it — so
/// the only version a reader can act on is the one that describes these bytes. `format_version` in
/// the payload says the same thing, which is what lets a reader refuse before decompressing.
pub const PROJECTION_SCHEMA_VERSION: u32 =
    crate::household::client::PROJECTION_FORMAT_VERSION as u32;

/// Where one member's projection lives, relative to the household prefix root (`hh/<hid>/`).
///
/// The store owns the prefix and joins it, so no caller can address another household; the member
/// segment is what the session policy conditions the write on (HD-3: `members/<sub>/` is writable
/// only by `<sub>`).
pub fn key_for(member_sub: &str) -> String {
    format!("members/{member_sub}/shared")
}

/// A framed projection and the hash the publisher decides on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedProjection {
    /// The whole object body: header + zstd(JSON).
    pub bytes: Vec<u8>,
    /// Lowercase hex sha256 of the projection WITHOUT `generated_at` — the content's identity.
    pub identity_hash: String,
}

/// Why a stored projection could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectionError {
    Header(ObjectHeaderError),
    /// The payload does not hash to what its own header claims, so the bytes are not the bytes
    /// that were published.
    ContentHashMismatch,
    /// Not decompressible, or not a projection payload.
    Corrupt,
    /// A format version this build does not know. Refused rather than partly read: a later version
    /// may mean something different by a member that happens to parse.
    UnknownFormatVersion {
        found: u16,
    },
}

impl std::fmt::Display for ProjectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProjectionError::Header(error) => write!(f, "projection header: {error}"),
            ProjectionError::ContentHashMismatch => {
                f.write_str("projection payload does not match its own content hash")
            }
            ProjectionError::Corrupt => f.write_str("projection payload is unreadable"),
            ProjectionError::UnknownFormatVersion { found } => {
                write!(f, "unknown projection format version {found}")
            }
        }
    }
}

/// The projection a member's shared rows amount to.
///
/// `generated_at` is an argument rather than read from the clock here, so the bytes a test asserts
/// on are the bytes the caller asked for.
pub fn build(
    household_id: &str,
    member_sub: &str,
    generated_at: &str,
    rows: &[SharedItemRow],
) -> HouseholdProjectionV1 {
    HouseholdProjectionV1 {
        format_version: crate::household::client::PROJECTION_FORMAT_VERSION,
        member_sub: member_sub.to_string(),
        household_id: household_id.to_string(),
        generated_at: generated_at.to_string(),
        items: rows.iter().map(item_of).collect(),
    }
}

fn item_of(row: &SharedItemRow) -> HouseholdProjectionItem {
    HouseholdProjectionItem {
        source_uuid: uuid::Uuid::from_bytes(row.uuid).to_string(),
        kind: row.kind.to_string(),
        name: row.name.clone(),
        item_type: row.item_type.clone(),
        institution: row.institution.clone(),
        currency: row.currency.clone(),
        balance_cents: row.balance_cents,
        value_cents: row.value_cents,
        as_of: row.updated_at.clone(),
    }
}

/// The content's identity: everything a reader acts on, and not when it was written.
///
/// Serialized from a dedicated struct rather than by deleting a member from the payload, so a
/// member added to the contract later is hashed unless someone deliberately leaves it out.
pub fn identity_hash(projection: &HouseholdProjectionV1) -> String {
    #[derive(Serialize)]
    struct Identity<'a> {
        format_version: u16,
        member_sub: &'a str,
        household_id: &'a str,
        items: &'a [HouseholdProjectionItem],
    }

    let canonical = serde_json::to_vec(&Identity {
        format_version: projection.format_version,
        member_sub: &projection.member_sub,
        household_id: &projection.household_id,
        items: &projection.items,
    })
    .unwrap_or_default();

    hex_lower(&Sha256::digest(&canonical))
}

/// Frames a projection into the bytes that go on the wire.
pub fn encode(projection: &HouseholdProjectionV1) -> Result<EncodedProjection, AppError> {
    let json = serde_json::to_vec(projection).map_err(|error| AppError::File {
        message: format!("the household projection could not be serialized: {error}"),
    })?;
    let payload =
        zstd::encode_all(json.as_slice(), COMPRESSION_LEVEL).map_err(|error| AppError::File {
            message: format!("the household projection could not be compressed: {error}"),
        })?;

    let digest: [u8; 32] = Sha256::digest(&payload).into();

    Ok(EncodedProjection {
        bytes: ObjectHeader::new(PROJECTION_SCHEMA_VERSION, digest).frame(&payload),
        identity_hash: identity_hash(projection),
    })
}

/// Reads a stored projection, refusing anything that does not describe itself correctly.
pub fn decode(object: &[u8]) -> Result<HouseholdProjectionV1, ProjectionError> {
    let (header, payload) = ObjectHeader::parse(object).map_err(ProjectionError::Header)?;

    let digest: [u8; 32] = Sha256::digest(payload).into();
    if digest != header.content_sha256 {
        return Err(ProjectionError::ContentHashMismatch);
    }

    let json = zstd::decode_all(payload).map_err(|_| ProjectionError::Corrupt)?;
    let projection: HouseholdProjectionV1 =
        serde_json::from_slice(&json).map_err(|_| ProjectionError::Corrupt)?;

    if projection.format_version != crate::household::client::PROJECTION_FORMAT_VERSION {
        return Err(ProjectionError::UnknownFormatVersion {
            found: projection.format_version,
        });
    }

    Ok(projection)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push(char::from_digit((byte >> 4) as u32, 16).expect("a nibble is a hex digit"));
        hex.push(char::from_digit((byte & 0x0f) as u32, 16).expect("a nibble is a hex digit"));
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::object::{OBJECT_HEADER_LEN, OBJECT_MAGIC};

    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
    const SUB: &str = "66666666-7777-8888-9999-000000000000";
    const AT: &str = "2026-12-02T12:00:00Z";

    fn account_row() -> SharedItemRow {
        SharedItemRow {
            uuid: [0x11; 16],
            kind: KIND_ACCOUNT,
            name: "Joint chequing".to_string(),
            item_type: "checking".to_string(),
            institution: Some("Tangerine".to_string()),
            currency: Some("CAD".to_string()),
            balance_cents: Some(125_000),
            value_cents: None,
            updated_at: "2026-12-02T10:00:00Z".to_string(),
        }
    }

    fn asset_row() -> SharedItemRow {
        SharedItemRow {
            uuid: [0x22; 16],
            kind: KIND_PASSIVE_ASSET,
            name: "The condo".to_string(),
            item_type: "real_estate".to_string(),
            institution: None,
            currency: None,
            balance_cents: None,
            value_cents: Some(42_000_000),
            updated_at: "2026-12-02T11:00:00Z".to_string(),
        }
    }

    /// GOLDEN: the payload JSON, byte for byte. Every member of format v1 in its agreed order,
    /// every money member an integer number of cents, and `as_of` the moment the value was
    /// believed. A member renamed, reordered, added or turned into a float fails here.
    #[test]
    fn the_payload_json_is_frozen_byte_for_byte() {
        let projection = build(HID, SUB, AT, &[account_row(), asset_row()]);
        let json = serde_json::to_string(&projection).expect("the projection serializes");

        assert_eq!(
            json,
            concat!(
                r#"{"format_version":1,"#,
                r#""member_sub":"66666666-7777-8888-9999-000000000000","#,
                r#""household_id":"7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60","#,
                r#""generated_at":"2026-12-02T12:00:00Z","#,
                r#""items":["#,
                r#"{"source_uuid":"11111111-1111-1111-1111-111111111111","kind":"account","#,
                r#""name":"Joint chequing","item_type":"checking","institution":"Tangerine","#,
                r#""currency":"CAD","balance_cents":125000,"value_cents":null,"#,
                r#""as_of":"2026-12-02T10:00:00Z"},"#,
                r#"{"source_uuid":"22222222-2222-2222-2222-222222222222","kind":"passive_asset","#,
                r#""name":"The condo","item_type":"real_estate","institution":null,"#,
                r#""currency":null,"balance_cents":null,"value_cents":42000000,"#,
                r#""as_of":"2026-12-02T11:00:00Z"}]}"#,
            )
        );
    }

    /// GOLDEN: the 46-byte header in front of every projection, field by field. The magic, the
    /// object format version, the "no client-side encryption" byte, the projection format version
    /// as a big-endian u32 and the payload's own sha256 — all at fixed offsets.
    #[test]
    fn the_object_header_byte_layout_is_frozen() {
        let projection = build(HID, SUB, AT, &[account_row(), asset_row()]);
        let encoded = encode(&projection).expect("the projection encodes");

        assert_eq!(OBJECT_HEADER_LEN, 46);
        assert_eq!(&encoded.bytes[..8], OBJECT_MAGIC);
        assert_eq!(encoded.bytes[8], 1, "object format version 1");
        assert_eq!(encoded.bytes[9], 0, "no client-side encryption (v1)");
        assert_eq!(
            &encoded.bytes[10..14],
            &[0, 0, 0, 1],
            "the projection format version, big endian"
        );

        let payload = &encoded.bytes[OBJECT_HEADER_LEN..];
        assert_eq!(
            &encoded.bytes[14..OBJECT_HEADER_LEN],
            Sha256::digest(payload).as_slice(),
            "the header's content hash is the payload's own"
        );
        assert_eq!(
            &payload[..4],
            &[0x28, 0xb5, 0x2f, 0xfd],
            "the payload is a zstd frame"
        );
    }

    /// GOLDEN: the identity hash of a known projection. It is the publisher's whole change
    /// decision, so it is pinned rather than only round-tripped.
    #[test]
    fn the_identity_hash_of_a_known_projection_is_frozen() {
        let projection = build(HID, SUB, AT, &[account_row(), asset_row()]);

        assert_eq!(
            identity_hash(&projection),
            "f5b4cc51c9f21da06cf75cf6837f5d7f2445137ab926eebd082829442034ed90"
        );
    }

    #[test]
    fn a_framed_projection_round_trips() {
        let projection = build(HID, SUB, AT, &[account_row(), asset_row()]);
        let encoded = encode(&projection).expect("the projection encodes");
        let read = decode(&encoded.bytes).expect("the projection decodes");

        assert_eq!(read.items.len(), 2);
        assert_eq!(read.generated_at, AT);
        assert_eq!(read.items[0].amount_cents(), Some(125_000));
        assert_eq!(read.items[1].amount_cents(), Some(42_000_000));
        assert_eq!(identity_hash(&read), encoded.identity_hash);
    }

    /// An empty projection is a legitimate statement ("I share nothing now"), not an absence, and
    /// it must frame and read back like any other.
    #[test]
    fn an_empty_projection_is_a_projection() {
        let encoded = encode(&build(HID, SUB, AT, &[])).expect("the empty projection encodes");
        let read = decode(&encoded.bytes).expect("it decodes");

        assert!(read.items.is_empty());
        assert_ne!(
            encoded.identity_hash,
            identity_hash(&build(HID, SUB, AT, &[account_row()])),
            "sharing nothing and sharing something are different content"
        );
    }

    /// WHY the identity hash excludes `generated_at`: two of the member's own computers compute
    /// the projection at different instants from converged data, and they have to agree that there
    /// is nothing to publish.
    #[test]
    fn the_identity_hash_ignores_when_the_projection_was_generated() {
        let one = build(HID, SUB, "2026-12-02T12:00:00Z", &[account_row()]);
        let other = build(HID, SUB, "2026-12-03T23:59:59Z", &[account_row()]);

        assert_eq!(identity_hash(&one), identity_hash(&other));
        assert_ne!(
            encode(&one).expect("encodes").bytes,
            encode(&other).expect("encodes").bytes,
            "the published bytes still carry the honest time the partner shows as 'as of'"
        );
    }

    /// Any change the member can make to a shared item changes the content, which is what the
    /// publisher's "only upload when the hash changed" rests on.
    #[test]
    fn a_value_or_name_change_changes_the_identity_hash() {
        let before = identity_hash(&build(HID, SUB, AT, &[account_row()]));

        let mut revalued = account_row();
        revalued.balance_cents = Some(125_001);
        assert_ne!(before, identity_hash(&build(HID, SUB, AT, &[revalued])));

        let mut renamed = account_row();
        renamed.name = "Joint chequing (old)".to_string();
        assert_ne!(before, identity_hash(&build(HID, SUB, AT, &[renamed])));

        let mut restamped = account_row();
        restamped.updated_at = "2026-12-02T10:00:01Z".to_string();
        assert_ne!(
            before,
            identity_hash(&build(HID, SUB, AT, &[restamped])),
            "a fresh reading of the same balance is still news to the partner"
        );
    }

    #[test]
    fn a_projection_that_does_not_describe_itself_is_refused() {
        let encoded = encode(&build(HID, SUB, AT, &[account_row()])).expect("encodes");

        let mut corrupt = encoded.bytes.clone();
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0xff;
        assert_eq!(
            decode(&corrupt).err(),
            Some(ProjectionError::ContentHashMismatch),
            "the header's hash is checked before the payload is trusted"
        );

        assert_eq!(
            decode(&encoded.bytes[..OBJECT_HEADER_LEN - 1]).err(),
            Some(ProjectionError::Header(ObjectHeaderError::Truncated))
        );
        assert_eq!(
            decode(b"not a sync object at all, by any stretch of the imagination").err(),
            Some(ProjectionError::Header(ObjectHeaderError::NotAnObject))
        );
    }

    /// A later format version is refused rather than partly read: the members that happen to parse
    /// may not mean what this build thinks they mean.
    #[test]
    fn a_projection_from_a_later_format_version_is_refused() {
        let mut projection = build(HID, SUB, AT, &[account_row()]);
        projection.format_version = 2;
        let encoded = encode(&projection).expect("encodes");

        assert_eq!(
            decode(&encoded.bytes).err(),
            Some(ProjectionError::UnknownFormatVersion { found: 2 })
        );
    }

    #[test]
    fn the_key_is_the_members_own_single_writer_slot() {
        assert_eq!(key_for(SUB), format!("members/{SUB}/shared"));
    }

    #[test]
    fn the_kinds_are_the_contracts_own() {
        assert_eq!(KIND_ACCOUNT, "account");
        assert_eq!(KIND_PASSIVE_ASSET, "passive_asset");
        assert_eq!(
            crate::household::client::PROJECTION_ITEM_KINDS,
            [KIND_ACCOUNT, KIND_PASSIVE_ASSET]
        );
    }
}
