//! The outbox: how a personal action becomes a delivered message (HD-8, FR-27, FR-32).
//!
//! Two halves, and they are deliberately in two different places in time:
//!
//! - [`enqueue`] runs INSIDE the caller's transaction. The row describing "add this expense to the
//!   household budget" commits with the user's own action or not at all (AD-3's rule, applied to a
//!   message that leaves the computer instead of one that replicates), which is what makes the
//!   promise survive a quit, a crash or being offline: there is nothing in memory to lose.
//! - [`drain`] runs from the app's own loop, uploads each pending row as an immutable object and
//!   marks it sent ONLY after the store says the object is there. The reverse order would lose a
//!   message to a crash between the two; this order can only ever re-upload one, and a re-upload
//!   of identical bytes to an immutable key is a success (`household::inbox`'s module header).
//!
//! RETENTION. The publisher that wrote a message is also the one that cleans up after it: it
//! lists its own `acks/<sub>/`, records the acknowledgement locally, and 30 days later deletes the
//! inbox object, the ack object and the row. 30 days measured from when THIS computer saw the ack,
//! never from a stamp the other computer wrote (AD-4).
//!
//! Nothing here returns `Err` to the loop (NFR-3/NFR-8): an unreachable bucket is an `Outcome` the
//! next pass retries from, and the queue is durable, so being late costs nothing.

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::Connection;

use crate::db::household_delivery as delivery_db;
use crate::error::AppError;
use crate::household::inbox::{self, DeliveryStore, InboxMessageV1};
use crate::sync::store::StoreError;

/// What one user action asks to deliver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message<'a> {
    pub household_id: &'a str,
    pub member_sub: &'a str,
    /// This computer's install id — the middle field of the `seq`, and what keeps the member's two
    /// computers from minting the same one.
    pub install: &'a str,
    /// One of `client::INBOX_MESSAGE_KINDS`.
    pub kind: &'a str,
    /// The personal row this message is about, hyphenated.
    pub source_uuid: Option<&'a str>,
    /// The kind's own payload (Stories 39.2 and 39.4).
    pub body: serde_json::Value,
}

/// Queues one message in the CALLER's transaction.
///
/// `conn` is the caller's `WriteTx` (it derefs to `Connection`), so this is one statement of the
/// user's own write and needs no transaction of its own. `household_outbox` is `LocalOnly`, so the
/// row emits no sync message: what travels is the OBJECT, not the queue.
///
/// Returns the `seq` the message was queued under, which is the name every later step uses.
pub fn enqueue(
    conn: &Connection,
    now: DateTime<Utc>,
    message: &Message<'_>,
) -> Result<String, AppError> {
    let millis = now.timestamp_millis();
    let prefix = inbox::millis_prefix(millis);
    let ordinal = delivery_db::ordinal_in_millisecond(
        conn,
        message.household_id,
        message.member_sub,
        &prefix,
    )?;
    let seq = inbox::seq(millis, message.install, ordinal);

    let framed = inbox::encode(&InboxMessageV1 {
        format_version: crate::household::client::INBOX_FORMAT_VERSION,
        kind: message.kind.to_string(),
        household_id: message.household_id.to_string(),
        member_sub: message.member_sub.to_string(),
        seq: seq.clone(),
        created_at: now.to_rfc3339(),
        source_uuid: message.source_uuid.map(str::to_string),
        body: message.body.clone(),
    })?;

    delivery_db::enqueue(
        conn,
        &delivery_db::QueuedMessage {
            household_id: message.household_id,
            member_sub: message.member_sub,
            seq: &seq,
            kind: message.kind,
            source_uuid: message.source_uuid,
            object: &framed,
            created_at: &now.to_rfc3339(),
        },
    )?;

    Ok(seq)
}

/// The queue, as the drain needs it. A port so the drain's whole decision table is testable with
/// no database, and so the production reader is the only thing that knows about `DbState`.
pub trait OutboxQueue {
    fn unsent(&self) -> Result<Vec<delivery_db::OutboxRow>, AppError>;
    fn awaiting_ack(&self) -> Result<Vec<delivery_db::SentRow>, AppError>;
    fn acked_before(&self, cutoff: &str) -> Result<Vec<delivery_db::SentRow>, AppError>;
    fn mark_sent(&self, id: i64, at: &str) -> Result<(), AppError>;
    fn mark_acked(&self, id: i64, at: &str) -> Result<(), AppError>;
    fn forget(&self, id: i64) -> Result<(), AppError>;
}

/// What one drain did. Reported rather than returned as an error, for the reason the module header
/// gives (AD-16: counts and fixed labels, never prose and never a value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing to send, nothing to acknowledge, nothing to purge.
    Idle,
    Drained {
        sent: usize,
        acked: usize,
        purged: usize,
    },
    /// The store or the local queue failed. The queue is durable, so the next pass retries.
    Deferred { reason: String },
}

/// One pass: upload, collect acks, purge what the household acknowledged 30 days ago.
pub async fn drain<S: DeliveryStore, Q: OutboxQueue>(
    store: &S,
    queue: &Q,
    member_sub: &str,
    now: DateTime<Utc>,
) -> Outcome {
    let stamp = now.to_rfc3339();

    let pending = match queue.unsent() {
        Ok(rows) => rows,
        Err(error) => return deferred_local(&error),
    };

    let mut sent = 0;
    for row in pending {
        let key = inbox::inbox_key(member_sub, &row.seq);
        match store.put_immutable(&key, row.object.clone()).await {
            Ok(()) => {
                if let Err(error) = queue.mark_sent(row.id, &stamp) {
                    return deferred_local(&error);
                }
                sent += 1;
            }
            // Stop at the first refusal rather than skipping ahead: one member's stream is applied
            // in `seq` order, and an edit that arrived before the assignment it edits would be
            // applied against a row that is not there yet.
            Err(error) => return deferred_store(&error),
        }
    }

    let acked = match collect_acks(store, queue, member_sub, &stamp).await {
        Ok(count) => count,
        Err(outcome) => return outcome,
    };

    let purged = match purge(store, queue, member_sub, now).await {
        Ok(count) => count,
        Err(outcome) => return outcome,
    };

    if sent == 0 && acked == 0 && purged == 0 {
        return Outcome::Idle;
    }

    Outcome::Drained {
        sent,
        acked,
        purged,
    }
}

/// Matches `acks/<sub>/` against what is still awaiting one. The listing is the authority: an ack
/// object is immutable, so its presence is the whole fact, and nothing has to be downloaded.
async fn collect_acks<S: DeliveryStore, Q: OutboxQueue>(
    store: &S,
    queue: &Q,
    member_sub: &str,
    stamp: &str,
) -> Result<usize, Outcome> {
    let waiting = queue
        .awaiting_ack()
        .map_err(|error| deferred_local(&error))?;
    if waiting.is_empty() {
        return Ok(0);
    }

    let listed = store
        .list(&inbox::member_acks_prefix(member_sub))
        .await
        .map_err(|error| deferred_store(&error))?;
    let acknowledged: std::collections::HashSet<String> = listed
        .into_iter()
        .filter_map(|entry| inbox::parse_key(inbox::ACKS_PREFIX, &entry.key).map(|(_, seq)| seq))
        .collect();

    let mut acked = 0;
    for row in waiting {
        if acknowledged.contains(&row.seq) {
            queue
                .mark_acked(row.id, stamp)
                .map_err(|error| deferred_local(&error))?;
            acked += 1;
        }
    }

    Ok(acked)
}

/// HD-8's last line: 30 days after the ack, the sender deletes its inbox and ack objects.
///
/// The ORDER is the guarantee: both objects go first and the row only afterwards, so a crash in
/// between leaves a row that tries again rather than two objects nothing remembers. Deleting the
/// ack before the inbox object would be the one order that could lose track of an unsent message's
/// acknowledgement.
async fn purge<S: DeliveryStore, Q: OutboxQueue>(
    store: &S,
    queue: &Q,
    member_sub: &str,
    now: DateTime<Utc>,
) -> Result<usize, Outcome> {
    let retention = TimeDelta::try_days(inbox::RETENTION_DAYS).unwrap_or_else(TimeDelta::zero);
    let cutoff = (now - retention).to_rfc3339();

    let stale = queue
        .acked_before(&cutoff)
        .map_err(|error| deferred_local(&error))?;

    let mut purged = 0;
    for row in stale {
        store
            .delete(&inbox::inbox_key(member_sub, &row.seq))
            .await
            .map_err(|error| deferred_store(&error))?;
        store
            .delete(&inbox::ack_key(member_sub, &row.seq))
            .await
            .map_err(|error| deferred_store(&error))?;
        queue
            .forget(row.id)
            .map_err(|error| deferred_local(&error))?;
        purged += 1;
    }

    Ok(purged)
}

fn deferred_local(_error: &AppError) -> Outcome {
    // A fixed label, never the error's message: AD-16 keeps diagnostics to counts, states and
    // codes, and a database or serialization message can carry a value.
    Outcome::Deferred {
        reason: "local_queue".to_string(),
    }
}

fn deferred_store(error: &StoreError) -> Outcome {
    Outcome::Deferred {
        reason: match error {
            StoreError::NotFound => "not_found",
            StoreError::PreconditionFailed | StoreError::ConditionalConflict => "conflict",
            StoreError::ContentHashMismatch => "content_mismatch",
            StoreError::Forbidden => "forbidden",
            StoreError::CredentialsExpired => "credentials_expired",
            StoreError::MalformedObject { .. } => "malformed_object",
            StoreError::InvalidKey { .. } => "invalid_key",
            StoreError::Transport { .. } => "transport",
        }
        .to_string(),
    }
}

/// The queue of whichever dataset the caller hands over. Production's reader; the drain itself
/// never sees a connection.
pub struct DatasetQueue<'a> {
    pub dataset: &'a crate::db::ActiveDataset,
    pub household_id: String,
    pub member_sub: String,
}

impl OutboxQueue for DatasetQueue<'_> {
    fn unsent(&self) -> Result<Vec<delivery_db::OutboxRow>, AppError> {
        self.read(|conn| delivery_db::unsent(conn, &self.household_id, &self.member_sub))
    }

    fn awaiting_ack(&self) -> Result<Vec<delivery_db::SentRow>, AppError> {
        self.read(|conn| delivery_db::awaiting_ack(conn, &self.household_id, &self.member_sub))
    }

    fn acked_before(&self, cutoff: &str) -> Result<Vec<delivery_db::SentRow>, AppError> {
        self.read(|conn| {
            delivery_db::acked_before(conn, &self.household_id, &self.member_sub, cutoff)
        })
    }

    fn mark_sent(&self, id: i64, at: &str) -> Result<(), AppError> {
        self.dataset.write(|tx| delivery_db::mark_sent(tx, id, at))
    }

    fn mark_acked(&self, id: i64, at: &str) -> Result<(), AppError> {
        self.dataset.write(|tx| delivery_db::mark_acked(tx, id, at))
    }

    fn forget(&self, id: i64) -> Result<(), AppError> {
        self.dataset.write(|tx| delivery_db::forget(tx, id))
    }
}

impl DatasetQueue<'_> {
    fn read<T>(
        &self,
        operation: impl FnOnce(&Connection) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let conn = self.dataset.conn.as_ref().ok_or(AppError::NotConfigured)?;

        operation(conn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::household::inbox::ListedKey;
    use std::collections::HashMap;
    use std::sync::Mutex;

    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
    const SUB: &str = "66666666-7777-8888-9999-000000000000";

    #[derive(Default)]
    struct FakeStore {
        objects: Mutex<HashMap<String, Vec<u8>>>,
        fault: Mutex<Option<StoreError>>,
        puts: Mutex<usize>,
    }

    impl FakeStore {
        fn with_ack(seq: &str) -> Self {
            let store = Self::default();
            store
                .objects
                .lock()
                .expect("not poisoned")
                .insert(inbox::ack_key(SUB, seq), b"ack".to_vec());
            store
        }

        fn fail_next(&self, error: StoreError) {
            *self.fault.lock().expect("not poisoned") = Some(error);
        }

        fn keys(&self) -> Vec<String> {
            let mut keys: Vec<String> = self
                .objects
                .lock()
                .expect("not poisoned")
                .keys()
                .cloned()
                .collect();
            keys.sort();
            keys
        }

        fn enter(&self) -> Result<(), StoreError> {
            match self.fault.lock().expect("not poisoned").take() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }
    }

    impl DeliveryStore for FakeStore {
        async fn list(&self, prefix: &str) -> Result<Vec<ListedKey>, StoreError> {
            self.enter()?;
            Ok(self
                .objects
                .lock()
                .expect("not poisoned")
                .keys()
                .filter(|key| key.starts_with(prefix))
                .map(|key| ListedKey { key: key.clone() })
                .collect())
        }

        async fn get(&self, key: &str) -> Result<Vec<u8>, StoreError> {
            self.enter()?;
            self.objects
                .lock()
                .expect("not poisoned")
                .get(key)
                .cloned()
                .ok_or(StoreError::NotFound)
        }

        async fn put_immutable(&self, key: &str, body: Vec<u8>) -> Result<(), StoreError> {
            self.enter()?;
            *self.puts.lock().expect("not poisoned") += 1;
            let mut objects = self.objects.lock().expect("not poisoned");
            match objects.get(key) {
                // An immutable key already holding these bytes is success, never a conflict.
                Some(stored) if *stored == body => Ok(()),
                Some(_) => Err(StoreError::ContentHashMismatch),
                None => {
                    objects.insert(key.to_string(), body);
                    Ok(())
                }
            }
        }

        async fn delete(&self, key: &str) -> Result<(), StoreError> {
            self.enter()?;
            self.objects.lock().expect("not poisoned").remove(key);
            Ok(())
        }
    }

    /// The queue as rows, so the drain's decisions are read directly.
    /// One queued row with the two stamps the drain moves it through.
    struct Queued {
        row: delivery_db::OutboxRow,
        sent_at: Option<String>,
        acked_at: Option<String>,
    }

    #[derive(Default)]
    struct FakeQueue {
        rows: Mutex<Vec<Queued>>,
    }

    impl FakeQueue {
        fn of(seqs: &[&str]) -> Self {
            let queue = Self::default();
            for (index, seq) in seqs.iter().enumerate() {
                queue.rows.lock().expect("not poisoned").push(Queued {
                    row: delivery_db::OutboxRow {
                        id: index as i64 + 1,
                        seq: (*seq).to_string(),
                        kind: inbox::KIND_ASSIGN_UPSERT.to_string(),
                        object: format!("object for {seq}").into_bytes(),
                    },
                    sent_at: None,
                    acked_at: None,
                });
            }
            queue
        }

        fn acked_at(&self, seq: &str) -> Option<String> {
            self.rows
                .lock()
                .expect("not poisoned")
                .iter()
                .find(|queued| queued.row.seq == seq)
                .and_then(|queued| queued.acked_at.clone())
        }

        fn len(&self) -> usize {
            self.rows.lock().expect("not poisoned").len()
        }
    }

    impl OutboxQueue for FakeQueue {
        fn unsent(&self) -> Result<Vec<delivery_db::OutboxRow>, AppError> {
            Ok(self
                .rows
                .lock()
                .expect("not poisoned")
                .iter()
                .filter(|queued| queued.sent_at.is_none())
                .map(|queued| queued.row.clone())
                .collect())
        }

        fn awaiting_ack(&self) -> Result<Vec<delivery_db::SentRow>, AppError> {
            Ok(self
                .rows
                .lock()
                .expect("not poisoned")
                .iter()
                .filter(|queued| queued.sent_at.is_some() && queued.acked_at.is_none())
                .map(|queued| delivery_db::SentRow {
                    id: queued.row.id,
                    seq: queued.row.seq.clone(),
                })
                .collect())
        }

        fn acked_before(&self, cutoff: &str) -> Result<Vec<delivery_db::SentRow>, AppError> {
            Ok(self
                .rows
                .lock()
                .expect("not poisoned")
                .iter()
                .filter(|queued| queued.acked_at.as_deref().is_some_and(|at| at <= cutoff))
                .map(|queued| delivery_db::SentRow {
                    id: queued.row.id,
                    seq: queued.row.seq.clone(),
                })
                .collect())
        }

        fn mark_sent(&self, id: i64, at: &str) -> Result<(), AppError> {
            for queued in self.rows.lock().expect("not poisoned").iter_mut() {
                if queued.row.id == id {
                    queued.sent_at = Some(at.to_string());
                }
            }
            Ok(())
        }

        fn mark_acked(&self, id: i64, at: &str) -> Result<(), AppError> {
            for queued in self.rows.lock().expect("not poisoned").iter_mut() {
                if queued.row.id == id {
                    queued.acked_at = Some(at.to_string());
                }
            }
            Ok(())
        }

        fn forget(&self, id: i64) -> Result<(), AppError> {
            self.rows
                .lock()
                .expect("not poisoned")
                .retain(|queued| queued.row.id != id);
            Ok(())
        }
    }

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(seconds, 0).expect("a valid instant")
    }

    /// AC 2: every pending row is uploaded to the member's own single-writer key, and nothing is
    /// marked sent that the store did not accept.
    #[tokio::test]
    async fn every_pending_message_is_uploaded_to_the_members_own_inbox() {
        let store = FakeStore::default();
        let queue = FakeQueue::of(&["0000000001000-aaaaaaaa-0000", "0000000001000-aaaaaaaa-0001"]);

        assert_eq!(
            drain(&store, &queue, SUB, at(1_000)).await,
            Outcome::Drained {
                sent: 2,
                acked: 0,
                purged: 0
            }
        );
        assert_eq!(
            store.keys(),
            vec![
                format!("inbox/{SUB}/0000000001000-aaaaaaaa-0000"),
                format!("inbox/{SUB}/0000000001000-aaaaaaaa-0001"),
            ]
        );

        assert_eq!(
            drain(&store, &queue, SUB, at(1_001)).await,
            Outcome::Idle,
            "a drained queue makes no request"
        );
    }

    /// AC 2's offline half: an unreachable store defers, nothing is marked sent, and the next pass
    /// delivers the same bytes.
    #[tokio::test]
    async fn an_unreachable_store_defers_and_the_next_pass_delivers() {
        let store = FakeStore::default();
        let queue = FakeQueue::of(&["0000000001000-aaaaaaaa-0000"]);

        store.fail_next(StoreError::Transport {
            operation: crate::sync::store::StoreOp::PutImmutable,
            status: None,
            code: None,
            retryable: true,
        });
        assert_eq!(
            drain(&store, &queue, SUB, at(1_000)).await,
            Outcome::Deferred {
                reason: "transport".to_string()
            }
        );
        assert!(store.keys().is_empty());
        assert_eq!(queue.unsent().expect("reads").len(), 1, "still owed");

        assert!(matches!(
            drain(&store, &queue, SUB, at(1_010)).await,
            Outcome::Drained { sent: 1, .. }
        ));
    }

    /// A crash between the PUT and the local mark: the object is already there with these bytes,
    /// which is a success and not a conflict, so the message is never stuck.
    #[tokio::test]
    async fn a_message_already_in_the_bucket_is_marked_sent_rather_than_refused() {
        let store = FakeStore::default();
        let queue = FakeQueue::of(&["0000000001000-aaaaaaaa-0000"]);
        store.objects.lock().expect("not poisoned").insert(
            inbox::inbox_key(SUB, "0000000001000-aaaaaaaa-0000"),
            b"object for 0000000001000-aaaaaaaa-0000".to_vec(),
        );

        assert!(matches!(
            drain(&store, &queue, SUB, at(1_000)).await,
            Outcome::Drained { sent: 1, .. }
        ));
    }

    /// One message stuck behind another must not let the second one past: a member's stream is
    /// applied in `seq` order.
    #[tokio::test]
    async fn a_refused_upload_holds_the_rest_of_the_stream() {
        let store = FakeStore::default();
        let queue = FakeQueue::of(&["0000000001000-aaaaaaaa-0000", "0000000001000-aaaaaaaa-0001"]);

        store.fail_next(StoreError::Forbidden);
        assert_eq!(
            drain(&store, &queue, SUB, at(1_000)).await,
            Outcome::Deferred {
                reason: "forbidden".to_string()
            }
        );
        assert!(store.keys().is_empty(), "the second was not sent ahead");
    }

    /// AC 5: the ack is seen, and 30 days later the sender deletes both objects and the row.
    #[tokio::test]
    async fn thirty_days_after_the_ack_the_sender_deletes_its_inbox_and_ack_objects() {
        let seq = "0000000001000-aaaaaaaa-0000";
        let store = FakeStore::with_ack(seq);
        let queue = FakeQueue::of(&[seq]);

        let acked_at = at(1_000);
        assert!(matches!(
            drain(&store, &queue, SUB, acked_at).await,
            Outcome::Drained {
                sent: 1,
                acked: 1,
                purged: 0
            }
        ));
        assert_eq!(
            queue.acked_at(seq).as_deref(),
            Some(acked_at.to_rfc3339()).as_deref()
        );

        let a_day_short = acked_at + TimeDelta::try_days(29).expect("a delta");
        assert_eq!(
            drain(&store, &queue, SUB, a_day_short).await,
            Outcome::Idle,
            "29 days is not 30"
        );
        assert_eq!(store.keys().len(), 2);

        let thirty_days = acked_at + TimeDelta::try_days(30).expect("a delta");
        assert!(matches!(
            drain(&store, &queue, SUB, thirty_days).await,
            Outcome::Drained { purged: 1, .. }
        ));
        assert!(
            store.keys().is_empty(),
            "the inbox object and the ack both go"
        );
        assert_eq!(queue.len(), 0, "and the row with them");
    }

    /// An unacknowledged message is NEVER purged, however old it is: nothing has told the sender
    /// the household has it.
    #[tokio::test]
    async fn an_unacknowledged_message_is_never_purged() {
        let store = FakeStore::default();
        let queue = FakeQueue::of(&["0000000001000-aaaaaaaa-0000"]);

        drain(&store, &queue, SUB, at(1_000)).await;
        let a_year_later = at(1_000) + TimeDelta::try_days(365).expect("a delta");
        assert_eq!(
            drain(&store, &queue, SUB, a_year_later).await,
            Outcome::Idle
        );
        assert_eq!(store.keys().len(), 1);
        assert_eq!(queue.len(), 1);
    }

    /// AC 1 end to end at the queue level: enqueue inside one transaction, read it back after the
    /// connection is reopened. "Survives restart" is exactly that.
    #[test]
    fn a_queued_message_survives_the_connection_being_closed() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let path = dir.path().join("nixus.db");
        let seq = {
            let conn = crate::db::test_dataset::migrated_dataset(&path);
            enqueue(
                &conn,
                at(1_764_633_600),
                &Message {
                    household_id: HID,
                    member_sub: SUB,
                    install: "install-one",
                    kind: inbox::KIND_ASSIGN_UPSERT,
                    source_uuid: Some("11111111-1111-1111-1111-111111111111"),
                    body: serde_json::json!({ "amount_cents": 12_884 }),
                },
            )
            .expect("it queues")
        };

        let conn = crate::db::open_configured(&path).expect("it reopens");
        let pending = delivery_db::unsent(&conn, HID, SUB).expect("the queue reads");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].seq, seq);

        let message = inbox::decode(&pending[0].object).expect("the queued bytes are a message");
        assert_eq!(message.kind, inbox::KIND_ASSIGN_UPSERT);
        assert_eq!(message.household_id, HID);
        assert_eq!(message.member_sub, SUB);
        assert_eq!(message.seq, seq);
        assert_eq!(message.body["amount_cents"], 12_884);
    }

    /// Two messages in one millisecond get two `seq`s, which is what a bulk assignment needs.
    #[test]
    fn two_messages_in_one_millisecond_get_distinct_seqs() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let conn = crate::db::test_dataset::migrated_dataset(&dir.path().join("nixus.db"));
        let message = Message {
            household_id: HID,
            member_sub: SUB,
            install: "install-one",
            kind: inbox::KIND_ASSIGN_UPSERT,
            source_uuid: None,
            body: serde_json::Value::Null,
        };

        let first = enqueue(&conn, at(1_764_633_600), &message).expect("queues");
        let second = enqueue(&conn, at(1_764_633_600), &message).expect("queues");

        assert_ne!(first, second);
        assert!(first < second, "and the later one sorts later");
    }
}
