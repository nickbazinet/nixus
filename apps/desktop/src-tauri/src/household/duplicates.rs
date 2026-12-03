//! FR-33 / UX-DR22: "Is this the same account you track personally?" (mockup `16-duplicate`).
//!
//! The question needs BOTH ledgers at once and one dataset is open at a time (AD-6), so the
//! personal side has to be taken while the personal ledger is still open and left somewhere the
//! household view can read it. This is that place, and it is 38.5's file trick in the other
//! direction:
//!
//! - A global file beside `household-state.json` belongs to no dataset, so there is no registry
//!   classification to get wrong, no `sync_uuid` row, no migration and no `WIPE_TABLES` entry: it
//!   CANNOT travel, which is the `LocalOnly` the story asks for, by construction.
//! - It is readable with the HOUSEHOLD dataset open, which is exactly when the prompt is drawn.
//!
//! Three concerns live here on purpose, because they are one fact with three faces: what was
//! cached, which pairs the member has already answered about, and the MATCHER that decides whether
//! a household account and a personal one are plausibly the same thing. The matcher is pure and is
//! the unit-tested part; nothing else in the app may grow a second opinion about it.
//!
//! It is a SUGGESTION and never an authority: nothing is ever removed without the member choosing
//! "Yes", the delete that follows is an ordinary captured delete (restorable 30 days), and `load`
//! refuses to serve a cache whose household this computer no longer knows of (a removed member is
//! not prompted about a ledger they have left).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::error::AppError;

const FILE_NAME: &str = "household-duplicate-candidates.json";

/// How many callouts one render may show. A cache with ten lookalikes must not become ten
/// callouts — the member answers the newest few and the rest come back next time.
pub const MAX_PROMPTS: usize = 3;

/// The three answers the callout offers.
pub const VERDICT_YES: &str = "yes";
pub const VERDICT_NO: &str = "no";
pub const VERDICT_LATER: &str = "later";

/// Levenshtein budget for "a similar name". Two edits catches a rename, a plural and a typo and
/// stops well short of calling two different accounts at one bank the same one.
const NAME_EDIT_BUDGET: usize = 2;

/// This launch's identity, so a "Decide later" can be suppressed for the session and come back on
/// the next one. A restart is the only thing "next session" can mean for a prompt that is drawn
/// from a file: nothing else in the process outlives a navigation.
pub fn session_id() -> &'static str {
    static SESSION: OnceLock<String> = OnceLock::new();
    SESSION.get_or_init(|| uuid::Uuid::new_v4().to_string())
}

/// One personal account, as the swap wrote it down.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalAccount {
    /// The row's sync identity (AD-2). The rowid would be this computer's alone, and the decision
    /// has to name the same account on the member's other computer.
    pub uuid: String,
    pub name: String,
    pub institution: String,
    pub account_type: String,
    pub balance_cents: i64,
    pub currency: String,
}

/// What the member answered about one (household account, personal account) pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    /// The household account's sync identity.
    pub household_identity: String,
    /// The personal account's sync identity.
    pub personal_identity: String,
    /// `yes`, `no` or `later`.
    pub verdict: String,
    /// The launch a `later` belongs to. `None` for the two permanent answers.
    #[serde(default)]
    pub session: Option<String>,
    /// The personal account's name at decision time, for the message a later surface prints after
    /// the row it names is gone.
    #[serde(default)]
    pub personal_name: String,
    /// Whether the personal side has carried the decision out (the delete, and the synced marker).
    #[serde(default)]
    pub applied: bool,
    /// 31-5's project-funding block, when it refused the delete. The decision stays PENDING with
    /// it set, so removing the contributions makes the next cycle succeed with no second answer
    /// from the member.
    #[serde(default)]
    pub blocked_reason: Option<String>,
}

impl Decision {
    /// Whether this answer still hides the pair from the member.
    pub fn suppresses(&self) -> bool {
        match self.verdict.as_str() {
            VERDICT_LATER => self.session.as_deref() == Some(session_id()),
            _ => true,
        }
    }
}

/// The cached personal side plus every answer given so far.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateCache {
    pub household_id: String,
    /// The user-pool `sub` this was taken for. A machine may hold several accounts, so a cache
    /// that did not name its subject could be read as another person's ledger.
    pub member_sub: String,
    /// RFC 3339, diagnostics only: an old candidate list costs a prompt that resolves to nothing,
    /// never a wrong delete, because the apply re-reads the row by identity.
    pub taken_at: String,
    #[serde(default)]
    pub accounts: Vec<PersonalAccount>,
    #[serde(default)]
    pub decisions: Vec<Decision>,
}

impl DuplicateCache {
    /// The answer about one pair, if there is one.
    pub fn decision_for(
        &self,
        household_identity: &str,
        personal_identity: &str,
    ) -> Option<&Decision> {
        self.decisions.iter().find(|decision| {
            decision.household_identity == household_identity
                && decision.personal_identity == personal_identity
        })
    }

    /// Whether the member has already been answered about this household account at all.
    ///
    /// Per HOUSEHOLD account and not per pair: once they have said "they're different" about the
    /// personal account this build matched, offering them the next-best lookalike for the same
    /// moved-in account would be the same question again.
    fn answered_about(&self, household_identity: &str) -> bool {
        self.decisions.iter().any(|decision| {
            decision.household_identity == household_identity && decision.suppresses()
        })
    }
}

/// One household account, as the prompt's matcher sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HouseholdAccount {
    pub id: i64,
    pub identity: String,
    pub name: String,
    pub institution: String,
    pub account_type: String,
    pub balance_cents: i64,
}

/// One callout: a moved-in household account and the personal account it looks like.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DuplicatePrompt {
    pub household_account_id: i64,
    pub household_identity: String,
    pub household_name: String,
    pub institution: String,
    pub account_type: String,
    pub personal_identity: String,
    pub personal_name: String,
    pub personal_institution: String,
    pub personal_balance_cents: i64,
    pub personal_currency: String,
    /// The member who moved the account in, from the roster attribution. The surface names them.
    pub moved_by_sub: String,
}

/// Normalizes a name for comparison: case, accents and punctuation all differ between the two
/// ledgers for what a person considers one account ("Desjardins joint" / "desjardins-joint").
fn normalize(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_was_space = true;
    for character in raw.trim().to_lowercase().chars() {
        let folded = match character {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            other => other,
        };
        if folded.is_alphanumeric() {
            out.push(folded);
            last_was_space = false;
        } else if !last_was_space {
            out.push(' ');
            last_was_space = true;
        }
    }

    out.trim_end().to_string()
}

fn edit_distance(left: &str, right: &str) -> usize {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0usize; right.len() + 1];

    for (i, l) in left.iter().enumerate() {
        current[0] = i + 1;
        for (j, r) in right.iter().enumerate() {
            let substitution = previous[j] + usize::from(l != r);
            current[j + 1] = substitution.min(previous[j + 1] + 1).min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }

    previous[right.len()]
}

/// FR-33's "similar name": one name contains the other (a rename that adds or drops a word) or
/// they are within [`NAME_EDIT_BUDGET`] edits of each other.
///
/// Containment is checked on names of at least three characters, so an account called "TD" does
/// not match every name with a "td" in it.
pub fn similar_name(left: &str, right: &str) -> bool {
    let left = normalize(left);
    let right = normalize(right);
    if left.is_empty() || right.is_empty() {
        return false;
    }
    if left == right {
        return true;
    }
    if left.len() >= 3 && right.len() >= 3 && (left.contains(&right) || right.contains(&left)) {
        return true;
    }

    edit_distance(&left, &right) <= NAME_EDIT_BUDGET
}

/// FR-33's whole rule: the same institution and the same type, and then either a similar name or
/// the very same balance.
///
/// The institution and the type are REQUIRED and never substitutable, because they are the two
/// facts a person cannot be mistaken about: a chequing account at one bank and a savings account
/// at another are not the same account however similar their names or balances are. A balance
/// match stands in for the name because the mockup's own case is exactly that — "Joint Chequing"
/// moved in against a personal "Desjardins joint" holding the same $6,842.17.
pub fn is_candidate(household: &HouseholdAccount, personal: &PersonalAccount) -> bool {
    if normalize(&household.institution) != normalize(&personal.institution)
        || normalize(&household.account_type) != normalize(&personal.account_type)
    {
        return false;
    }

    similar_name(&household.name, &personal.name)
        || household.balance_cents == personal.balance_cents
}

/// The callouts to draw: one per moved-in household account that matches a cached personal
/// account the member has not already answered about.
///
/// `moved_by` is the roster attribution (36.11) narrowed to the OTHER member: an account this
/// member moved in themselves is not a duplicate of their own ledger, it IS their ledger's row,
/// and the delete that followed the move already removed it.
///
/// One personal account is claimed by at most one household account, so two moved-in lookalikes
/// cannot both offer to remove the same personal copy.
pub fn prompts(
    cache: &DuplicateCache,
    household_accounts: &[HouseholdAccount],
    moved_by: &dyn Fn(i64) -> Option<String>,
) -> Vec<DuplicatePrompt> {
    let mut claimed: Vec<&str> = Vec::new();
    let mut prompts = Vec::new();

    for account in household_accounts {
        if prompts.len() >= MAX_PROMPTS {
            break;
        }
        let Some(moved_by_sub) = moved_by(account.id) else {
            continue;
        };
        if cache.answered_about(&account.identity) {
            continue;
        }

        let matched = cache.accounts.iter().find(|personal| {
            !claimed.contains(&personal.uuid.as_str())
                && personal.uuid != account.identity
                && is_candidate(account, personal)
                && cache
                    .decision_for(&account.identity, &personal.uuid)
                    // A decision that no longer suppresses (a "Decide later" from an earlier
                    // launch) is not an answer: the pair comes back exactly as the AC asks.
                    .is_none_or(|decision| !decision.suppresses())
        });
        let Some(personal) = matched else { continue };

        claimed.push(personal.uuid.as_str());
        prompts.push(DuplicatePrompt {
            household_account_id: account.id,
            household_identity: account.identity.clone(),
            household_name: account.name.clone(),
            institution: account.institution.clone(),
            account_type: account.account_type.clone(),
            personal_identity: personal.uuid.clone(),
            personal_name: personal.name.clone(),
            personal_institution: personal.institution.clone(),
            personal_balance_cents: personal.balance_cents,
            personal_currency: personal.currency.clone(),
            moved_by_sub,
        });
    }

    prompts
}

fn path(root: &Path) -> PathBuf {
    root.join(FILE_NAME)
}

/// The cache for `sub`, or `None`.
///
/// Unreadable, unparsable, another subject's, or about a household this computer no longer knows
/// of all read as `None` and never as an error, exactly like 38.5's glance: a prompt that cannot
/// be computed must be absent, never a failure on a surface that has to render.
pub fn load(root: &Path, sub: &str) -> Option<DuplicateCache> {
    let raw = std::fs::read_to_string(path(root)).ok()?;
    let cache = serde_json::from_str::<DuplicateCache>(&raw).ok()?;
    if cache.member_sub != sub {
        return None;
    }

    let known = crate::household::state::load(root, sub)?;
    (known.household_id == cache.household_id && known.may_open()).then_some(cache)
}

fn save(root: &Path, cache: &DuplicateCache) -> Result<(), AppError> {
    crate::json_store::write_json_atomic(&path(root), cache)
}

/// Replaces the candidate list, KEEPING every decision.
///
/// The accounts are a snapshot and the decisions are the member's answers: a swap that re-reads
/// the ledger must not reopen a question that has been settled.
pub fn record_candidates(
    root: &Path,
    sub: &str,
    household_id: &str,
    taken_at: &str,
    accounts: Vec<PersonalAccount>,
) -> Result<(), AppError> {
    let existing = load(root, sub);
    // A cache about ANOTHER household is replaced rather than merged: its decisions name accounts
    // in a ledger this member is no longer looking at.
    let decisions = existing
        .filter(|cache| cache.household_id == household_id)
        .map(|cache| cache.decisions)
        .unwrap_or_default();

    save(
        root,
        &DuplicateCache {
            household_id: household_id.to_string(),
            member_sub: sub.to_string(),
            taken_at: taken_at.to_string(),
            accounts,
            decisions,
        },
    )
}

/// Writes down one answer, replacing any earlier answer about the same pair.
pub fn record_decision(root: &Path, sub: &str, decision: Decision) -> Result<(), AppError> {
    let Some(mut cache) = load(root, sub) else {
        return Ok(());
    };

    cache.decisions.retain(|held| {
        held.household_identity != decision.household_identity
            || held.personal_identity != decision.personal_identity
    });
    cache.decisions.push(decision);

    save(root, &cache)
}

/// The decisions the personal side still has work for: a delete to do, a synced marker to write,
/// or both.
pub fn pending(cache: &DuplicateCache) -> Vec<Decision> {
    cache
        .decisions
        .iter()
        .filter(|decision| !decision.applied && decision.verdict != VERDICT_LATER)
        .cloned()
        .collect()
}

/// Records what the personal side did with one decision.
pub fn settle(
    root: &Path,
    sub: &str,
    household_identity: &str,
    personal_identity: &str,
    applied: bool,
    blocked_reason: Option<String>,
) -> Result<(), AppError> {
    let Some(mut cache) = load(root, sub) else {
        return Ok(());
    };

    for decision in &mut cache.decisions {
        if decision.household_identity == household_identity
            && decision.personal_identity == personal_identity
        {
            decision.applied = applied;
            decision.blocked_reason = blocked_reason.clone();
        }
    }

    save(root, &cache)
}

/// Adopts a decision this computer did not take (it arrived as a synced `household_links` row from
/// the member's other computer), as already applied: whatever it implied has happened there and
/// replicated, so there is nothing to do but stop asking.
pub fn adopt(
    root: &Path,
    sub: &str,
    household_identity: &str,
    personal_identity: &str,
    verdict: &str,
) -> Result<(), AppError> {
    let Some(cache) = load(root, sub) else {
        return Ok(());
    };
    if cache
        .decision_for(household_identity, personal_identity)
        .is_some()
    {
        return Ok(());
    }

    record_decision(
        root,
        sub,
        Decision {
            household_identity: household_identity.to_string(),
            personal_identity: personal_identity.to_string(),
            verdict: verdict.to_string(),
            session: None,
            personal_name: String::new(),
            applied: true,
            blocked_reason: None,
        },
    )
}

/// Forgets everything cached for `sub`. A no-op on another subject's file, so one account's
/// departure cannot erase another's cache from a shared computer.
pub fn clear(root: &Path, sub: &str) -> Result<(), AppError> {
    let belongs = std::fs::read_to_string(path(root))
        .ok()
        .and_then(|raw| serde_json::from_str::<DuplicateCache>(&raw).ok())
        .is_some_and(|cache| cache.member_sub == sub);
    if !belongs {
        return Ok(());
    }

    match std::fs::remove_file(path(root)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(AppError::File {
            message: format!("Failed to forget the duplicate candidates: {error}"),
        }),
    }
}

/// `household_links.source_kind` for a settled duplicate decision (39.2's table).
///
/// WHY THAT TABLE AND NOT A NEW ONE, which the story left to this build to choose: a decision has
/// to reach the member's OTHER COMPUTER, and `household_links` is already `Synced` + `Natural` in
/// the personal dataset and `LocalOnly` in the household overlay — so the row travels between the
/// member's own machines and the household never sees it, which is exactly the visibility a
/// private "that one was mine" answer needs. A new table would have cost a migration, a registry
/// classification, a `WIPE_TABLES` entry and a second vocabulary for one row per decision.
/// `household_identity` names the moved-in household account and `source_identity` the personal
/// one, so the pair is the natural key the suppression is keyed by, and `category_name` carries
/// the VERDICT.
pub const SOURCE_DECISION: &str = "duplicate_decision";

/// Carries out every decision the member took in household view, now that their own ledger is the
/// open one, and adopts every decision their other computer took.
///
/// It is the personal half of the story and it runs on the publisher loop's `MyLedger` arm (39.4's
/// phase 2 precedent), under the same `still_the_same_dataset` guard: a delete of a PERSONAL
/// account must never be run against the household file.
///
/// Order, and it is the safety argument: the synced marker and the delete go in ONE transaction,
/// so a decision can never be remembered as done without the row being gone, nor the row be gone
/// with the other computer never learning why. 31-5's project-funding guard is re-checked here and
/// not merely at decision time, because contributions can be added in between — when it fires,
/// nothing is deleted, the decision stays PENDING and its message is carried back to the surface.
pub fn apply_pending(
    root: &Path,
    dataset: &crate::db::ActiveDataset,
    household_id: &str,
    member_sub: &str,
) -> Result<Vec<String>, AppError> {
    let conn = dataset.conn.as_ref().ok_or(AppError::NotConfigured)?;

    // What the other computer has already settled, before deciding what is left to do: adopting it
    // first means a pair decided there is not deleted twice (harmless) or asked about again (not).
    for link in crate::db::household_links::links_of_kinds(conn, &[SOURCE_DECISION])? {
        if link.household_id != household_id || link.member_sub != member_sub {
            continue;
        }
        adopt(
            root,
            member_sub,
            &link.household_identity,
            &link.source_identity,
            &link.category_name,
        )?;
    }

    let Some(cache) = load(root, member_sub) else {
        return Ok(Vec::new());
    };

    let mut removed = Vec::new();
    for decision in pending(&cache) {
        let row_id = match uuid::Uuid::parse_str(&decision.personal_identity) {
            Ok(parsed) => {
                crate::db::sync_identity::row_id_for(conn, "accounts", parsed.as_bytes())?
            }
            // An unreadable identity can never name a row: settling it stops an endless retry.
            Err(_) => None,
        };

        if decision.verdict == VERDICT_YES {
            if let Some(row_id) = row_id {
                let funded =
                    crate::db::projects::get_project_names_funded_by_account(conn, row_id)?;
                if !funded.is_empty() {
                    settle(
                        root,
                        member_sub,
                        &decision.household_identity,
                        &decision.personal_identity,
                        false,
                        Some(format!(
                            "This account still holds money set aside for: {}. Delete those contributions first.",
                            funded.join(", ")
                        )),
                    )?;
                    continue;
                }
            }
        }

        let now = chrono::Utc::now().to_rfc3339();
        dataset.write(|tx| {
            if decision.verdict == VERDICT_YES {
                if let Some(row_id) = row_id {
                    crate::db::account::delete_account(tx, row_id)?;
                }
            }

            crate::db::household_links::record(
                tx,
                &crate::db::household_links::NewLink {
                    household_id,
                    member_sub,
                    source_identity: &decision.personal_identity,
                    source_kind: SOURCE_DECISION,
                    household_identity: &decision.household_identity,
                    category_name: &decision.verdict,
                    category_identity: None,
                },
                &now,
            )?;

            Ok(())
        })?;

        settle(
            root,
            member_sub,
            &decision.household_identity,
            &decision.personal_identity,
            true,
            None,
        )?;

        if decision.verdict == VERDICT_YES && row_id.is_some() {
            removed.push(decision.personal_name.clone());
        }
    }

    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::household::state::{self as household_state, HouseholdState};
    use tempfile::TempDir;

    const SUB: &str = "66666666-7777-8888-9999-000000000000";
    const OTHER: &str = "11111111-2222-3333-4444-555555555555";
    const HID: &str = "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60";
    const PERSONAL_UUID: &str = "aaaaaaaa-1111-4111-8111-aaaaaaaaaaaa";
    const HOUSEHOLD_UUID: &str = "bbbbbbbb-2222-4222-8222-bbbbbbbbbbbb";
    const PARTNER: &str = "member-partner";

    fn membership(root: &Path, status: &str) {
        household_state::save(
            root,
            &HouseholdState {
                household_id: HID.to_string(),
                household_name: "Our home".to_string(),
                member_sub: SUB.to_string(),
                status: status.to_string(),
                access: None,
                grace_ends_at: None,
                partner: None,
                dataset_id: Some("ds-household".to_string()),
                updated_at: "2026-12-02T09:14:00Z".to_string(),
            },
        )
        .unwrap();
    }

    fn personal(name: &str, cents: i64) -> PersonalAccount {
        PersonalAccount {
            uuid: PERSONAL_UUID.to_string(),
            name: name.to_string(),
            institution: "Desjardins".to_string(),
            account_type: "chequing".to_string(),
            balance_cents: cents,
            currency: "CAD".to_string(),
        }
    }

    fn moved_in(name: &str, cents: i64) -> HouseholdAccount {
        HouseholdAccount {
            id: 7,
            identity: HOUSEHOLD_UUID.to_string(),
            name: name.to_string(),
            institution: "Desjardins".to_string(),
            account_type: "chequing".to_string(),
            balance_cents: cents,
        }
    }

    fn cache(accounts: Vec<PersonalAccount>) -> DuplicateCache {
        DuplicateCache {
            household_id: HID.to_string(),
            member_sub: SUB.to_string(),
            taken_at: "2026-12-02T09:14:00Z".to_string(),
            accounts,
            decisions: Vec::new(),
        }
    }

    fn partner(_id: i64) -> Option<String> {
        Some(PARTNER.to_string())
    }

    #[test]
    fn the_institution_and_the_type_are_never_substitutable() {
        // The mockup's own case: different names, identical balance.
        assert!(is_candidate(
            &moved_in("Joint Chequing", 684_217),
            &personal("Desjardins joint", 684_217)
        ));
        // A similar name is enough on its own.
        assert!(is_candidate(
            &moved_in("Compte conjoint", 1),
            &personal("Compte Conjoint", 999_999)
        ));

        let mut other_bank = personal("Desjardins joint", 684_217);
        other_bank.institution = "EQ Bank".to_string();
        assert!(!is_candidate(
            &moved_in("Joint Chequing", 684_217),
            &other_bank
        ));

        let mut other_type = personal("Desjardins joint", 684_217);
        other_type.account_type = "savings".to_string();
        assert!(!is_candidate(
            &moved_in("Joint Chequing", 684_217),
            &other_type
        ));

        // Same bank, same type, different name AND different balance: not a candidate.
        assert!(!is_candidate(
            &moved_in("Joint Chequing", 684_217),
            &personal("Mortgage float", 15_000)
        ));
    }

    #[test]
    fn a_similar_name_survives_case_accents_punctuation_a_typo_and_an_extra_word() {
        assert!(similar_name("Compte conjoint", "compte  CONJOINT"));
        assert!(similar_name("Épargne", "epargne"));
        assert!(similar_name("Desjardins-Joint", "desjardins joint"));
        assert!(similar_name("Joint Chequing", "Joint Chequing Account"));
        assert!(similar_name("Chequing", "Chequeing"));

        assert!(!similar_name("Chequing", "Savings"));
        assert!(!similar_name("TD", "Mortgage at TD"));
        assert!(!similar_name("", "anything"));
    }

    #[test]
    fn only_the_partners_rows_are_prompted_and_only_once_per_match() {
        let cache = cache(vec![personal("Desjardins joint", 684_217)]);
        let accounts = vec![moved_in("Joint Chequing", 684_217)];

        let drawn = prompts(&cache, &accounts, &partner);
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0].personal_identity, PERSONAL_UUID);
        assert_eq!(drawn[0].moved_by_sub, PARTNER);

        // A row the roster attributes to nobody (or to this member) is not a duplicate question.
        assert!(prompts(&cache, &accounts, &|_| None).is_empty());

        // Two lookalikes cannot both claim the one personal copy.
        let two = vec![
            moved_in("Joint Chequing", 684_217),
            HouseholdAccount {
                id: 8,
                identity: "cccccccc-3333-4333-8333-cccccccccccc".to_string(),
                ..moved_in("Joint Chequing", 684_217)
            },
        ];
        assert_eq!(prompts(&cache, &two, &partner).len(), 1);
    }

    #[test]
    fn a_decision_persists_and_suppresses_by_its_own_rule() {
        let dir = TempDir::new().unwrap();
        membership(dir.path(), "active");
        record_candidates(
            dir.path(),
            SUB,
            HID,
            "2026-12-02T09:14:00Z",
            vec![personal("Desjardins joint", 684_217)],
        )
        .unwrap();

        let accounts = vec![moved_in("Joint Chequing", 684_217)];
        assert_eq!(
            prompts(&load(dir.path(), SUB).unwrap(), &accounts, &partner).len(),
            1
        );

        // "No, they're different" is permanent.
        record_decision(
            dir.path(),
            SUB,
            Decision {
                household_identity: HOUSEHOLD_UUID.to_string(),
                personal_identity: PERSONAL_UUID.to_string(),
                verdict: VERDICT_NO.to_string(),
                session: None,
                personal_name: "Desjardins joint".to_string(),
                applied: false,
                blocked_reason: None,
            },
        )
        .unwrap();
        assert!(prompts(&load(dir.path(), SUB).unwrap(), &accounts, &partner).is_empty());

        // And it survives a fresh candidate list from the next swap.
        record_candidates(
            dir.path(),
            SUB,
            HID,
            "2026-12-03T09:14:00Z",
            vec![personal("Desjardins joint", 684_217)],
        )
        .unwrap();
        let reloaded = load(dir.path(), SUB).unwrap();
        assert_eq!(reloaded.decisions.len(), 1);
        assert!(prompts(&reloaded, &accounts, &partner).is_empty());

        // A "Decide later" from ANOTHER launch does not suppress.
        let stale_later = Decision {
            household_identity: HOUSEHOLD_UUID.to_string(),
            personal_identity: PERSONAL_UUID.to_string(),
            verdict: VERDICT_LATER.to_string(),
            session: Some("a-previous-launch".to_string()),
            personal_name: "Desjardins joint".to_string(),
            applied: false,
            blocked_reason: None,
        };
        assert!(!stale_later.suppresses());
        record_decision(dir.path(), SUB, stale_later).unwrap();
        assert_eq!(
            prompts(&load(dir.path(), SUB).unwrap(), &accounts, &partner).len(),
            1
        );

        // This launch's "later" does.
        record_decision(
            dir.path(),
            SUB,
            Decision {
                household_identity: HOUSEHOLD_UUID.to_string(),
                personal_identity: PERSONAL_UUID.to_string(),
                verdict: VERDICT_LATER.to_string(),
                session: Some(session_id().to_string()),
                personal_name: "Desjardins joint".to_string(),
                applied: false,
                blocked_reason: None,
            },
        )
        .unwrap();
        assert!(prompts(&load(dir.path(), SUB).unwrap(), &accounts, &partner).is_empty());
    }

    #[test]
    fn a_yes_is_pending_until_the_personal_side_settles_it_and_a_block_keeps_it_pending() {
        let dir = TempDir::new().unwrap();
        membership(dir.path(), "active");
        record_candidates(dir.path(), SUB, HID, "2026-12-02T09:14:00Z", Vec::new()).unwrap();

        record_decision(
            dir.path(),
            SUB,
            Decision {
                household_identity: HOUSEHOLD_UUID.to_string(),
                personal_identity: PERSONAL_UUID.to_string(),
                verdict: VERDICT_YES.to_string(),
                session: None,
                personal_name: "Desjardins joint".to_string(),
                applied: false,
                blocked_reason: None,
            },
        )
        .unwrap();
        assert_eq!(pending(&load(dir.path(), SUB).unwrap()).len(), 1);

        settle(
            dir.path(),
            SUB,
            HOUSEHOLD_UUID,
            PERSONAL_UUID,
            false,
            Some("still holds money set aside for: Roof".to_string()),
        )
        .unwrap();
        let blocked = load(dir.path(), SUB).unwrap();
        assert_eq!(pending(&blocked).len(), 1, "a blocked delete retries");
        assert_eq!(
            blocked.decisions[0].blocked_reason.as_deref(),
            Some("still holds money set aside for: Roof")
        );

        settle(dir.path(), SUB, HOUSEHOLD_UUID, PERSONAL_UUID, true, None).unwrap();
        assert!(pending(&load(dir.path(), SUB).unwrap()).is_empty());
    }

    #[test]
    fn a_cache_is_inert_for_another_subject_or_an_ended_membership() {
        let dir = TempDir::new().unwrap();
        membership(dir.path(), "active");
        record_candidates(
            dir.path(),
            SUB,
            HID,
            "2026-12-02T09:14:00Z",
            vec![personal("Desjardins joint", 1)],
        )
        .unwrap();

        assert!(load(dir.path(), OTHER).is_none());

        membership(dir.path(), "removed");
        assert!(load(dir.path(), SUB).is_none());

        membership(dir.path(), "active");
        clear(dir.path(), OTHER).unwrap();
        assert!(load(dir.path(), SUB).is_some());
        clear(dir.path(), SUB).unwrap();
        assert!(load(dir.path(), SUB).is_none());
    }

    #[test]
    fn a_decision_from_the_other_computer_is_adopted_as_already_done() {
        let dir = TempDir::new().unwrap();
        membership(dir.path(), "active");
        record_candidates(dir.path(), SUB, HID, "2026-12-02T09:14:00Z", Vec::new()).unwrap();

        adopt(dir.path(), SUB, HOUSEHOLD_UUID, PERSONAL_UUID, VERDICT_YES).unwrap();
        let cache = load(dir.path(), SUB).unwrap();
        assert!(pending(&cache).is_empty());
        assert!(cache
            .decision_for(HOUSEHOLD_UUID, PERSONAL_UUID)
            .is_some_and(|decision| decision.applied));

        // It never overwrites an answer this computer is still working on.
        record_decision(
            dir.path(),
            SUB,
            Decision {
                household_identity: HOUSEHOLD_UUID.to_string(),
                personal_identity: PERSONAL_UUID.to_string(),
                verdict: VERDICT_YES.to_string(),
                session: None,
                personal_name: "Desjardins joint".to_string(),
                applied: false,
                blocked_reason: None,
            },
        )
        .unwrap();
        adopt(dir.path(), SUB, HOUSEHOLD_UUID, PERSONAL_UUID, VERDICT_YES).unwrap();
        assert_eq!(pending(&load(dir.path(), SUB).unwrap()).len(), 1);
    }

    /// The personal half: a `Yes` deletes the account AND leaves the synced marker that tells the
    /// member's other computer why, a `No` leaves the row alone and still syncs, and 31-5's
    /// project-funding block stops the delete with its own message and keeps the decision pending.
    #[test]
    fn the_personal_side_deletes_only_for_a_yes_syncs_both_and_honours_the_project_block() {
        use crate::db::{account as account_db, ActiveDataset};
        use crate::models::CreateAccountInput;

        let dir = TempDir::new().unwrap();
        membership(dir.path(), "active");
        let dataset = ActiveDataset {
            read_only: crate::db::ReadOnly::No,
            id: Some("ds-personal".to_string()),
            conn: Some(crate::db::test_dataset::migrated_dataset(
                &dir.path().join("nixus.db"),
            )),
            capture: None,
        };

        let seed = |name: &str, uuid: &str| -> i64 {
            let input = CreateAccountInput {
                name: name.to_string(),
                institution: "Desjardins".to_string(),
                account_type: "chequing".to_string(),
                currency: "CAD".to_string(),
            };
            let account = dataset
                .write(|tx| account_db::insert_account(tx, &input))
                .expect("the account seeds");
            let parsed = uuid::Uuid::parse_str(uuid).expect("a uuid");
            dataset
                .write(|tx| {
                    crate::db::sync_identity::ensure(tx, "accounts", account.id, parsed.as_bytes())
                })
                .expect("the identity seeds");
            account.id
        };

        let doomed = seed("Desjardins joint", PERSONAL_UUID);
        const KEPT_UUID: &str = "dddddddd-4444-4444-8444-dddddddddddd";
        let kept = seed("Desjardins personal", KEPT_UUID);

        record_candidates(dir.path(), SUB, HID, "2026-12-02T09:14:00Z", Vec::new()).unwrap();
        let decide = |household: &str, personal: &str, verdict: &str| {
            record_decision(
                dir.path(),
                SUB,
                Decision {
                    household_identity: household.to_string(),
                    personal_identity: personal.to_string(),
                    verdict: verdict.to_string(),
                    session: None,
                    personal_name: "Desjardins joint".to_string(),
                    applied: false,
                    blocked_reason: None,
                },
            )
            .unwrap();
        };
        decide(HOUSEHOLD_UUID, PERSONAL_UUID, VERDICT_YES);
        const OTHER_HOUSEHOLD_UUID: &str = "eeeeeeee-5555-4555-8555-eeeeeeeeeeee";
        decide(OTHER_HOUSEHOLD_UUID, KEPT_UUID, VERDICT_NO);

        let removed = apply_pending(dir.path(), &dataset, HID, SUB).expect("it applies");
        assert_eq!(removed, vec!["Desjardins joint".to_string()]);

        let conn = dataset.conn.as_ref().unwrap();
        assert!(
            account_db::get_account_by_id(conn, doomed).is_err(),
            "the Yes is gone"
        );
        assert!(
            account_db::get_account_by_id(conn, kept).is_ok(),
            "the No is untouched"
        );

        // Both decisions left a SYNCED marker, so the member's other computer stops asking.
        let links = crate::db::household_links::links_of_kinds(conn, &[SOURCE_DECISION]).unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(
            links
                .iter()
                .find(|link| link.source_identity == PERSONAL_UUID)
                .map(|link| link.category_name.as_str()),
            Some(VERDICT_YES)
        );
        assert!(pending(&load(dir.path(), SUB).unwrap()).is_empty());

        // 31-5's block: a funded account is NOT deleted and the decision stays pending with the
        // message the surface shows.
        let funded = seed("Desjardins savings", "ffffffff-6666-4666-8666-ffffffffffff");
        dataset
            .write(|tx| {
                tx.execute(
                    "INSERT INTO projects (name, target_cents, created_at, updated_at) \
                     VALUES ('Roof', 100000, '2026-12-02', '2026-12-02')",
                    [],
                )?;
                let project = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO project_contributions \
                     (project_id, account_id, amount_cents, source, date) \
                     VALUES (?1, ?2, 1000, 'manual', '2026-12-02')",
                    rusqlite::params![project, funded],
                )?;

                Ok(())
            })
            .expect("the funded project seeds");

        decide(
            "99999999-7777-4777-8777-999999999999",
            "ffffffff-6666-4666-8666-ffffffffffff",
            VERDICT_YES,
        );
        let removed = apply_pending(dir.path(), &dataset, HID, SUB).expect("it applies");
        assert!(removed.is_empty());
        assert!(account_db::get_account_by_id(dataset.conn.as_ref().unwrap(), funded).is_ok());
        let blocked = load(dir.path(), SUB).unwrap();
        assert_eq!(pending(&blocked).len(), 1);
        assert!(blocked.decisions.iter().any(|decision| decision
            .blocked_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("Roof"))));
    }
}
