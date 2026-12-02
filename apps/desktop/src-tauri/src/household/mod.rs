//! Household (Epics 36–40): the desktop half of the household feature.
//!
//! `client` is the Rust mirror of the household wire contract
//! (`packages/shared/src/types/household.ts`, HD-12) and, from Story 36.6, the only file that
//! names the household API. The scope-aware sync pieces (`credentials`, `projection`, `ingest`,
//! `publisher`, `lifecycle`) join it in later stories.

// Story 36.2 lands the contract alone, so nothing constructs these types in a non-test build yet:
// the HTTP client that will is Story 36.6's, the service that answers it is 36.3's, and the
// commands that surface it are 36.8's. H1 gates all three, which is why the contract ships first
// and why this allow is scoped to this module rather than to individual items — the parity tests
// below are its only caller until then.
#![allow(dead_code)]

pub mod client;
