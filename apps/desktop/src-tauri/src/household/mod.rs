//! Household (Epics 36–40): the desktop half of the household feature.
//!
//! `client` is the Rust mirror of the household wire contract
//! (`packages/shared/src/types/household.ts`, HD-12) and, from Story 36.6, the only file that
//! names the household API. `credentials` holds the brokered 900-second session that call
//! returns, in memory only (HD-3). The remaining scope-aware sync pieces (`projection`,
//! `ingest`, `publisher`, `lifecycle`) join them in later stories.

// Story 36.2 lands the contract alone, so nothing constructs these types in a non-test build yet:
// the HTTP client that will is Story 36.6's, the service that answers it is 36.3's, and the
// commands that surface it are 36.8's. H1 gates all three, which is why the contract ships first
// and why this allow is scoped to this module rather than to individual items — the parity tests
// below are its only caller until then. Story 36.6 added the client and the credential holder;
// `sync/scope.rs` is their first caller, and 36.8 is the first command one.
#![allow(dead_code)]

pub mod assign;
pub mod categories;
pub mod client;
pub mod contributions;
pub mod credentials;
pub mod duplicates;
pub mod inbox;
pub mod ingest;
pub mod lifecycle;
pub mod move_item;
pub mod outbox;
pub mod projection;
pub mod publisher;
pub mod sent_invites;
pub mod state;
pub mod summary;
