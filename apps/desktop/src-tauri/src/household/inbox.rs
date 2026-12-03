//! The delivered message's bytes: `hh/<hid>/inbox/<sub>/<seq>` and `hh/<hid>/acks/<sub>/<seq>`,
//! format v1 (HD-8, FR-27, FR-32).
//!
//! Framed like every other object in this feature — `sync::object`'s header around a
//! zstd-compressed JSON payload — so a message read by a later build, restored from a backup or
//! handed over by a future transport still says what format it is and whether it is encrypted,
//! without trusting the transport (AD-8).
//!
//! The ENVELOPE is frozen here and the BODY is not, deliberately. `packages/shared` freezes only
//! the kind vocabulary (`client::INBOX_MESSAGE_KINDS`) because only it is settled: Story 39.2 owns
//! what an `assign_upsert` body says and Story 39.4 owns `move_bundle`. What every reader needs
//! before it can route a message at all — the format version, the kind, who sent it, which
//! household, which `seq`, and which personal row it is about — is in the envelope, and the golden
//! tests below pin those bytes field by field.
//!
//! IMMUTABILITY. Both keys are written with `If-None-Match: *` and never rewritten. That is what
//! makes a re-upload after a crash between the PUT and the local "sent" mark free: the object is
//! already there with the same bytes, which the store reports as `AlreadyStored` and not as a
//! conflict. An edit of an assigned expense is a NEW message with a new `seq`, never a rewrite.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::AppError;
use crate::household::client::{INBOX_FORMAT_VERSION, INBOX_MESSAGE_KINDS};
use crate::sync::object::{ObjectHeader, ObjectHeaderError};
use crate::sync::store::StoreError;

/// The three kinds, named rather than re-spelled, so a renamed kind is a compile error here
/// instead of a string two readers disagree about.
pub const KIND_ASSIGN_UPSERT: &str = INBOX_MESSAGE_KINDS[0];
pub const KIND_ASSIGN_REMOVE: &str = INBOX_MESSAGE_KINDS[1];
pub const KIND_MOVE_BUNDLE: &str = INBOX_MESSAGE_KINDS[2];

/// What the header's `schema_version` carries for a delivered message: the INBOX format version,
/// not the dataset's schema version. A message is routed by this build before anything it contains
/// reaches a schema, so the only version a reader can act on is the one describing these bytes.
pub const INBOX_SCHEMA_VERSION: u32 = INBOX_FORMAT_VERSION as u32;

/// zstd level 3 — zstd's default, and the level the rest of this feature is calibrated on.
const COMPRESSION_LEVEL: i32 = 3;

/// How long an uploaded message and its ack are kept after the ack is seen (HD-8).
pub const RETENTION_DAYS: i64 = 30;

/// One delivered message, format v1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxMessageV1 {
    pub format_version: u16,
    /// One of [`INBOX_MESSAGE_KINDS`]. A `String` and not an enum: a message from a later build
    /// carrying a kind this one has never heard of must be readable enough to be left alone,
    /// rather than failing the whole decode.
    pub kind: String,
    pub household_id: String,
    /// The sender. Compared against the inbox prefix it was found under, which is what makes a
    /// forged `member_sub` a refusal rather than an attribution (HD-3's single-writer rule).
    pub member_sub: String,
    pub seq: String,
    /// RFC 3339 UTC: when the user action happened, on the sender's clock.
    pub created_at: String,
    /// The personal row this message is about, hyphenated, or `None` for one that is about no
    /// single row. Part of the household row's derived identity (AD-2).
    pub source_uuid: Option<String>,
    /// The kind's own payload. Opaque here on purpose — see the module header.
    pub body: serde_json::Value,
}

/// The acknowledgement the ingesting computer writes back (HD-8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxAckV1 {
    pub format_version: u16,
    /// The SENDER's sub, because the ack lives under the sender's prefix so the sender can list it.
    pub member_sub: String,
    pub seq: String,
    /// RFC 3339 UTC, on the ingesting computer's clock. Informational: the sender measures the
    /// 30-day retention from when IT saw the ack (AD-4).
    pub ingested_at: String,
}

/// Why a stored message could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboxError {
    Header(ObjectHeaderError),
    /// The payload does not hash to what its own header claims.
    ContentHashMismatch,
    /// Not decompressible, or not an inbox payload.
    Corrupt,
    /// A format version this build does not know. Refused rather than partly read.
    UnknownFormatVersion {
        found: u16,
    },
}

impl std::fmt::Display for InboxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InboxError::Header(error) => write!(f, "inbox header: {error}"),
            InboxError::ContentHashMismatch => {
                f.write_str("inbox payload does not match its own content hash")
            }
            InboxError::Corrupt => f.write_str("inbox payload is unreadable"),
            InboxError::UnknownFormatVersion { found } => {
                write!(f, "unknown inbox format version {found}")
            }
        }
    }
}

/// Where every member's inbox lives, relative to the household prefix root (`hh/<hid>/`).
///
/// The store owns the prefix and joins it, so no caller can address another household.
pub const INBOX_PREFIX: &str = "inbox/";
pub const ACKS_PREFIX: &str = "acks/";

pub fn member_inbox_prefix(member_sub: &str) -> String {
    format!("{INBOX_PREFIX}{member_sub}/")
}

pub fn member_acks_prefix(member_sub: &str) -> String {
    format!("{ACKS_PREFIX}{member_sub}/")
}

/// `inbox/<sub>/<seq>` — writable by `<sub>` alone (HD-3's session policy).
pub fn inbox_key(member_sub: &str, seq: &str) -> String {
    format!("{INBOX_PREFIX}{member_sub}/{seq}")
}

/// `acks/<sub>/<seq>` — under the SENDER's sub, written by whichever member ingested the message,
/// which is why `acks/*` is granted to every member of the household and not per sub.
pub fn ack_key(member_sub: &str, seq: &str) -> String {
    format!("{ACKS_PREFIX}{member_sub}/{seq}")
}

/// The `(member_sub, seq)` a listed inbox or ack key names, or `None` for anything else under the
/// prefix. Nothing is inferred: a key with an extra segment, an empty segment or a missing one is
/// not a message.
pub fn parse_key(prefix: &str, key: &str) -> Option<(String, String)> {
    let rest = key.strip_prefix(prefix)?;
    let (member_sub, seq) = rest.split_once('/')?;
    if member_sub.is_empty() || seq.is_empty() || seq.contains('/') {
        return None;
    }

    Some((member_sub.to_string(), seq.to_string()))
}

/// How wide the millisecond field of a `seq` is. 13 digits covers every instant until the year
/// 2286, and a FIXED width is what makes lexicographic order time order.
const MILLIS_WIDTH: usize = 13;

/// How many characters of the install id go into a `seq`.
const INSTALL_TAG_LENGTH: usize = 8;

/// One message's position in its sender's stream: `{unix_millis:013}-{install8}-{ordinal:04}`.
///
/// Three segments, one for each way two messages could otherwise collide:
///
/// - the millisecond makes the stream TIME-ORDERED, and because every segment is fixed width, byte
///   order is time order — which is what lets the ingest sort a listing without parsing it and the
///   tombstone rule compare two messages with `>`;
/// - the install tag makes a member's TWO COMPUTERS unable to produce the same `seq`, even in the
///   same millisecond (HD-8: one member, one inbox, two writers);
/// - the ordinal makes two messages from ONE computer in one millisecond unable to collide — a bulk
///   "add to household budget" over a multi-selection is exactly that.
///
/// Accepted bound, and it is the one AD-4 already lives with: ordering ACROSS the member's own two
/// computers is their clocks'. A remove and an upsert for one expense are enqueued where the user
/// is acting, and the user is in one place at a time, so the case that would matter — a remove
/// produced after an upsert but stamped before it — needs the two computers to be minutes apart.
pub fn seq(unix_millis: i64, install: &str, ordinal: u32) -> String {
    let millis = unix_millis.max(0);
    let tag: String = install
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .take(INSTALL_TAG_LENGTH)
        .flat_map(char::to_lowercase)
        .collect();

    format!(
        "{millis:0width$}-{tag:0>tag_width$}-{ordinal:04}",
        width = MILLIS_WIDTH,
        tag_width = INSTALL_TAG_LENGTH
    )
}

/// Just the millisecond field, which is what `db::household_delivery::ordinal_in_millisecond`
/// counts against.
pub fn millis_prefix(unix_millis: i64) -> String {
    format!("{:0width$}", unix_millis.max(0), width = MILLIS_WIDTH)
}

/// Frames a message into the bytes that go on the wire.
pub fn encode(message: &InboxMessageV1) -> Result<Vec<u8>, AppError> {
    frame(message, "message")
}

pub fn encode_ack(ack: &InboxAckV1) -> Result<Vec<u8>, AppError> {
    frame(ack, "acknowledgement")
}

fn frame<T: Serialize>(value: &T, what: &str) -> Result<Vec<u8>, AppError> {
    let json = serde_json::to_vec(value).map_err(|error| AppError::File {
        message: format!("the household {what} could not be serialized: {error}"),
    })?;
    let payload =
        zstd::encode_all(json.as_slice(), COMPRESSION_LEVEL).map_err(|error| AppError::File {
            message: format!("the household {what} could not be compressed: {error}"),
        })?;
    let digest: [u8; 32] = Sha256::digest(&payload).into();

    Ok(ObjectHeader::new(INBOX_SCHEMA_VERSION, digest).frame(&payload))
}

/// Reads a stored message, refusing anything that does not describe itself correctly.
pub fn decode(object: &[u8]) -> Result<InboxMessageV1, InboxError> {
    let message: InboxMessageV1 = unframe(object)?;
    if message.format_version != INBOX_FORMAT_VERSION {
        return Err(InboxError::UnknownFormatVersion {
            found: message.format_version,
        });
    }

    Ok(message)
}

pub fn decode_ack(object: &[u8]) -> Result<InboxAckV1, InboxError> {
    let ack: InboxAckV1 = unframe(object)?;
    if ack.format_version != INBOX_FORMAT_VERSION {
        return Err(InboxError::UnknownFormatVersion {
            found: ack.format_version,
        });
    }

    Ok(ack)
}

fn unframe<T: serde::de::DeserializeOwned>(object: &[u8]) -> Result<T, InboxError> {
    let (header, payload) = ObjectHeader::parse(object).map_err(InboxError::Header)?;

    let digest: [u8; 32] = Sha256::digest(payload).into();
    if digest != header.content_sha256 {
        return Err(InboxError::ContentHashMismatch);
    }

    let json = zstd::decode_all(payload).map_err(|_| InboxError::Corrupt)?;

    serde_json::from_slice(&json).map_err(|_| InboxError::Corrupt)
}

/// The four operations delivery needs of the transport, and not one more.
///
/// A port of its own rather than the sync transport itself, because AD-14 keeps that transport
/// nameable only from inside `sync/`: the one implementation lives in `sync::household_host`
/// beside the brokered session it is built from, and neither the outbox nor the ingest can reach a
/// bucket by any other route. It also means their tests need no object store at all.
pub trait DeliveryStore {
    /// Every key under `prefix`, relative to the household root.
    async fn list(&self, prefix: &str) -> Result<Vec<ListedKey>, StoreError>;

    async fn get(&self, key: &str) -> Result<Vec<u8>, StoreError>;

    /// `If-None-Match: *`. An existing key holding the same bytes is SUCCESS, which is what makes
    /// a retried upload idempotent.
    async fn put_immutable(&self, key: &str, body: Vec<u8>) -> Result<(), StoreError>;

    /// Idempotent: an absent key is success, as S3's delete is.
    async fn delete(&self, key: &str) -> Result<(), StoreError>;
}

/// One entry of a listing. Only the key is needed — a message's own age is in its `created_at` and
/// the retention clock is the sender's local one — so nothing else is carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedKey {
    pub key: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::object::{OBJECT_HEADER_LEN, OBJECT_MAGIC};

    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
    const SUB: &str = "66666666-7777-8888-9999-000000000000";

    fn message() -> InboxMessageV1 {
        InboxMessageV1 {
            format_version: INBOX_FORMAT_VERSION,
            kind: KIND_ASSIGN_UPSERT.to_string(),
            household_id: HID.to_string(),
            member_sub: SUB.to_string(),
            seq: "1764633600000-ab12cd34-0000".to_string(),
            created_at: "2026-12-02T12:00:00Z".to_string(),
            source_uuid: Some("11111111-1111-1111-1111-111111111111".to_string()),
            body: serde_json::json!({ "amount_cents": 12884, "merchant": "Costco" }),
        }
    }

    /// GOLDEN: the envelope JSON, byte for byte. Every member of format v1 in its agreed order,
    /// `source_uuid` present as `null` when there is none, and the body nested rather than
    /// flattened. A member renamed, reordered or dropped fails here.
    #[test]
    fn the_envelope_json_is_frozen_byte_for_byte() {
        let json = serde_json::to_string(&message()).expect("it serializes");

        assert_eq!(
            json,
            concat!(
                r#"{"format_version":1,"kind":"assign_upsert","#,
                r#""household_id":"7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60","#,
                r#""member_sub":"66666666-7777-8888-9999-000000000000","#,
                r#""seq":"1764633600000-ab12cd34-0000","#,
                r#""created_at":"2026-12-02T12:00:00Z","#,
                r#""source_uuid":"11111111-1111-1111-1111-111111111111","#,
                r#""body":{"amount_cents":12884,"merchant":"Costco"}}"#,
            )
        );

        let mut without = message();
        without.source_uuid = None;
        let json = serde_json::to_string(&without).expect("it serializes");
        assert!(
            json.contains(r#""source_uuid":null"#),
            "a message about no single row says so, rather than omitting the member"
        );
    }

    /// GOLDEN: the 46-byte header in front of every delivered message, field by field.
    #[test]
    fn the_object_header_byte_layout_is_frozen() {
        let bytes = encode(&message()).expect("it encodes");

        assert_eq!(OBJECT_HEADER_LEN, 46);
        assert_eq!(&bytes[..8], OBJECT_MAGIC);
        assert_eq!(bytes[8], 1, "object format version 1");
        assert_eq!(bytes[9], 0, "no client-side encryption (v1)");
        assert_eq!(
            &bytes[10..14],
            &[0, 0, 0, 1],
            "the inbox format version, big endian"
        );

        let payload = &bytes[OBJECT_HEADER_LEN..];
        assert_eq!(
            &bytes[14..OBJECT_HEADER_LEN],
            Sha256::digest(payload).as_slice(),
            "the header's content hash is the payload's own"
        );
        assert_eq!(
            &payload[..4],
            &[0x28, 0xb5, 0x2f, 0xfd],
            "the payload is a zstd frame"
        );
    }

    /// GOLDEN: the ack's payload, byte for byte. It is the object a sender's 30-day deletion is
    /// decided on, so its shape is pinned like the message's.
    #[test]
    fn the_ack_json_is_frozen_byte_for_byte() {
        let ack = InboxAckV1 {
            format_version: INBOX_FORMAT_VERSION,
            member_sub: SUB.to_string(),
            seq: "1764633600000-ab12cd34-0000".to_string(),
            ingested_at: "2026-12-02T12:00:05Z".to_string(),
        };

        assert_eq!(
            serde_json::to_string(&ack).expect("it serializes"),
            concat!(
                r#"{"format_version":1,"#,
                r#""member_sub":"66666666-7777-8888-9999-000000000000","#,
                r#""seq":"1764633600000-ab12cd34-0000","#,
                r#""ingested_at":"2026-12-02T12:00:05Z"}"#,
            )
        );

        let bytes = encode_ack(&ack).expect("it encodes");
        assert_eq!(decode_ack(&bytes).expect("it decodes"), ack);
    }

    #[test]
    fn a_framed_message_round_trips() {
        let bytes = encode(&message()).expect("it encodes");

        assert_eq!(decode(&bytes).expect("it decodes"), message());
    }

    #[test]
    fn a_message_that_does_not_describe_itself_is_refused() {
        let bytes = encode(&message()).expect("it encodes");

        let mut corrupt = bytes.clone();
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0xff;
        assert_eq!(
            decode(&corrupt).err(),
            Some(InboxError::ContentHashMismatch),
            "the header's hash is checked before the payload is trusted"
        );

        assert_eq!(
            decode(&bytes[..OBJECT_HEADER_LEN - 1]).err(),
            Some(InboxError::Header(ObjectHeaderError::Truncated))
        );
        assert_eq!(
            decode(b"not a sync object at all, by any stretch of the imagination").err(),
            Some(InboxError::Header(ObjectHeaderError::NotAnObject))
        );
    }

    #[test]
    fn a_message_from_a_later_format_version_is_refused() {
        let mut later = message();
        later.format_version = 2;
        let bytes = encode(&later).expect("it encodes");

        assert_eq!(
            decode(&bytes).err(),
            Some(InboxError::UnknownFormatVersion { found: 2 })
        );
    }

    /// A kind this build has never heard of still DECODES: the router leaves it alone, and a
    /// decode failure would instead make it an unreadable object the ingest retries for ever.
    #[test]
    fn an_unknown_kind_is_readable() {
        let mut exotic = message();
        exotic.kind = "settle_up".to_string();
        let bytes = encode(&exotic).expect("it encodes");

        assert_eq!(decode(&bytes).expect("it decodes").kind, "settle_up");
    }

    #[test]
    fn the_keys_are_the_single_writer_slots() {
        assert_eq!(inbox_key(SUB, "s"), format!("inbox/{SUB}/s"));
        assert_eq!(ack_key(SUB, "s"), format!("acks/{SUB}/s"));
        assert_eq!(member_inbox_prefix(SUB), format!("inbox/{SUB}/"));
        assert_eq!(member_acks_prefix(SUB), format!("acks/{SUB}/"));
    }

    #[test]
    fn only_a_two_segment_key_is_a_message() {
        assert_eq!(
            parse_key(INBOX_PREFIX, &inbox_key(SUB, "seq-1")),
            Some((SUB.to_string(), "seq-1".to_string()))
        );
        assert_eq!(parse_key(INBOX_PREFIX, "inbox/"), None);
        assert_eq!(parse_key(INBOX_PREFIX, "inbox/only-a-sub"), None);
        assert_eq!(parse_key(INBOX_PREFIX, "inbox//seq"), None);
        assert_eq!(parse_key(INBOX_PREFIX, "inbox/sub/"), None);
        assert_eq!(parse_key(INBOX_PREFIX, "inbox/sub/a/b"), None);
        assert_eq!(
            parse_key(INBOX_PREFIX, &ack_key(SUB, "seq-1")),
            None,
            "an ack is not a message"
        );
    }

    /// The `seq` rule's three claims: byte order is time order, two computers cannot collide, and
    /// two messages from one computer in one millisecond cannot either.
    #[test]
    fn a_seq_is_time_ordered_and_collision_safe() {
        let one = seq(1_764_633_600_000, "install-one", 0);
        let later = seq(1_764_633_600_001, "install-one", 0);
        let other_computer = seq(1_764_633_600_000, "install-two", 0);
        let same_millisecond = seq(1_764_633_600_000, "install-one", 1);

        assert!(one < later, "byte order is time order");
        assert_ne!(one, other_computer);
        assert_ne!(one, same_millisecond);
        assert!(one < same_millisecond);
        assert_eq!(one.len(), later.len(), "every seq is the same width");
        assert_eq!(one, "1764633600000-installo-0000");

        assert!(
            seq(999, "i", 0) < seq(1_000, "i", 0),
            "a short millisecond is padded, so it does not sort after a long one"
        );
        assert_eq!(
            seq(999, "i", 0),
            "0000000000999-0000000i-0000",
            "a short install id is padded too, so the field stays fixed width"
        );
        assert_eq!(millis_prefix(999), "0000000000999");
    }

    #[test]
    fn the_kinds_are_the_contracts_own() {
        assert_eq!(
            INBOX_MESSAGE_KINDS,
            [KIND_ASSIGN_UPSERT, KIND_ASSIGN_REMOVE, KIND_MOVE_BUNDLE]
        );
        assert_eq!(INBOX_SCHEMA_VERSION, 1);
        assert_eq!(RETENTION_DAYS, 30);
    }
}
