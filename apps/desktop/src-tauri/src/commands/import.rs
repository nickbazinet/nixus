use chrono::{Datelike, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tracing::{error, info};

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use base64::Engine;

use crate::ai::cc_parser::{self, TransactionKind};
use crate::ai::{clone_provider, AiState};
use crate::datasets;
use crate::db::audit as audit_db;
use crate::db::budget as budget_db;
use crate::db::expense as expense_db;
use crate::db::income as income_db;
use crate::db::DbState;
use crate::error::AppError;
use crate::models::CreateIncomeEntryInput;

/// What a household import is refused as, in the one spelling both halves use
/// (`household_unsupported_operation`, `commands::household::unsupported_operation`).
const STATEMENT_IMPORT: &str = "Importing a statement";

const MAX_FILE_SIZE: u64 = 20 * 1024 * 1024; // 20MB

const ALLOWED_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "pdf", "csv", "tsv", "txt", "xls", "xlsx", "ofx", "qfx", "qbo",
];

const CLIPBOARD_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];

static PASTE_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize)]
pub struct FileValidationResult {
    pub file_name: String,
    pub file_path: String,
    pub file_size: u64,
}

#[derive(Serialize)]
pub struct ClipboardImageSaveResult {
    pub file_path: String,
}

fn resolve_import_staging_dir(app: &AppHandle) -> Result<PathBuf, AppError> {
    datasets::active_dataset_dir(app)
}

fn imports_dir(dataset_dir: &Path) -> PathBuf {
    dataset_dir.join("imports")
}

/// Whether a file may be handed to the AI parser while `active_imports_dir` is
/// the active dataset's staging directory.
///
/// Staged pastes live under `<dataset>/imports/`, so a candidate resolving
/// inside the app data root but outside the *active* dataset's staging directory
/// is another dataset's file — a Profile A draft path replayed after a switch to
/// Profile B. Candidates outside the root entirely are user-picked statements
/// (Downloads, Desktop, ...) and stay allowed. All three paths must be
/// canonicalized against the same root for the prefix test to hold.
fn is_import_source_in_active_dataset(
    candidate: &Path,
    global_root: &Path,
    active_imports_dir: &Path,
) -> bool {
    !candidate.starts_with(global_root) || candidate.starts_with(active_imports_dir)
}

// The root is canonicalized once and the dataset directory derived from *that*
// canonical root, rather than canonicalizing the dataset directory too: only the
// candidate file is guaranteed to exist, and `/var` vs `/private/var`-style
// symlinks would otherwise make the prefix comparison meaningless.
fn reject_import_source_outside_active_dataset(
    global_root: &Path,
    active_id: &str,
    file_path: &str,
) -> Result<(), AppError> {
    let root = global_root
        .canonicalize()
        .unwrap_or_else(|_| global_root.to_path_buf());
    let active_imports_dir = imports_dir(&datasets::dataset_dir_from_root(&root, active_id));

    let candidate = Path::new(file_path)
        .canonicalize()
        .map_err(|e| AppError::File {
            message: format!("Cannot read file: {}", e),
        })?;

    if is_import_source_in_active_dataset(&candidate, &root, &active_imports_dir) {
        Ok(())
    } else {
        Err(AppError::File {
            message: "Import file does not belong to the active profile".to_string(),
        })
    }
}

fn normalize_clipboard_extension(extension: &str) -> Result<String, AppError> {
    let ext = extension.trim().trim_start_matches('.').to_lowercase();
    if !CLIPBOARD_IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        return Err(AppError::File {
            message: "Only PNG and JPEG screenshots can be pasted".to_string(),
        });
    }
    Ok(ext)
}

fn validate_clipboard_bytes(bytes: &[u8]) -> Result<(), AppError> {
    if bytes.is_empty() {
        return Err(AppError::File {
            message: "Clipboard image is empty".to_string(),
        });
    }
    if bytes.len() as u64 > MAX_FILE_SIZE {
        return Err(AppError::File {
            message: "File exceeds 20MB size limit".to_string(),
        });
    }
    Ok(())
}

fn cleanup_old_paste_files(imports_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(imports_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("paste-") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn decode_clipboard_base64(bytes_base64: &str) -> Result<Vec<u8>, AppError> {
    base64::engine::general_purpose::STANDARD
        .decode(bytes_base64.trim())
        .map_err(|_| AppError::File {
            message: "Invalid clipboard image data".to_string(),
        })
}

#[derive(Clone, Serialize)]
struct ImportProgress {
    stage: String,
    message: Option<String>,
}

#[derive(Clone, Serialize)]
struct ImportComplete {
    transactions: Vec<cc_parser::ParsedTransaction>,
    flagged_count: usize,
    auto_count: usize,
    unreadable: Vec<String>,
    duplicate_indices: Vec<usize>,
}

#[derive(Clone, Serialize)]
struct ImportError {
    message: String,
    recoverable: bool,
}

#[tauri::command(rename_all = "snake_case")]
pub fn validate_cc_file(file_path: String) -> Result<FileValidationResult, AppError> {
    let path = std::path::Path::new(&file_path);

    if !path.exists() {
        return Err(AppError::File {
            message: "File not found".to_string(),
        });
    }

    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();

    if !ALLOWED_EXTENSIONS.contains(&extension.as_str()) {
        return Err(AppError::File {
            message: "Only images, PDFs, spreadsheets (CSV, TSV, Excel), text, and OFX/QFX/QBO files supported".to_string(),
        });
    }

    let metadata = std::fs::metadata(&file_path).map_err(|e| AppError::File {
        message: format!("Cannot read file: {}", e),
    })?;

    if metadata.len() > MAX_FILE_SIZE {
        return Err(AppError::File {
            message: "File exceeds 20MB size limit".to_string(),
        });
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();

    Ok(FileValidationResult {
        file_name,
        file_path,
        file_size: metadata.len(),
    })
}

#[tauri::command(rename_all = "snake_case")]
pub fn save_import_clipboard_image(
    app: AppHandle,
    bytes_base64: String,
    extension: String,
) -> Result<ClipboardImageSaveResult, AppError> {
    let ext = normalize_clipboard_extension(&extension)?;
    let bytes = decode_clipboard_base64(&bytes_base64)?;
    validate_clipboard_bytes(&bytes)?;

    let app_data_dir = resolve_import_staging_dir(&app)?;
    let imports_dir = imports_dir(&app_data_dir);
    std::fs::create_dir_all(&imports_dir).map_err(|e| AppError::File {
        message: format!("Failed to create imports directory: {}", e),
    })?;

    cleanup_old_paste_files(&imports_dir);

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = PASTE_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_path = imports_dir.join(format!("paste-{stamp}-{seq}.{ext}"));

    std::fs::write(&file_path, &bytes).map_err(|e| AppError::File {
        message: format!("Failed to write clipboard image: {}", e),
    })?;

    let file_path = file_path
        .to_str()
        .ok_or_else(|| AppError::File {
            message: "Invalid clipboard image path".to_string(),
        })?
        .to_string();

    // Path deliberately omitted: it names a user statement file (AD-11).
    info!("Saved clipboard import image to the staging directory");

    Ok(ClipboardImageSaveResult { file_path })
}

#[tauri::command(rename_all = "snake_case")]
pub async fn import_cc_statement(
    app: AppHandle,
    db_state: State<'_, DbState>,
    ai_state: State<'_, Mutex<AiState>>,
    file_paths: Vec<String>,
) -> Result<(), AppError> {
    if file_paths.is_empty() {
        return Err(AppError::File {
            message: "No statement files selected".to_string(),
        });
    }

    // FR-16 / Story 40.3: a statement is one member's own bank document and the shared ledger is
    // not where it belongs. The route is hidden and guarded in household view (36.9/36.11), but a
    // hidden control is not a guarantee — this is the refusal that makes it one, and it is taken
    // BEFORE the file is read or the provider is called so a household import spends no quota.
    crate::commands::household::refuse_on_active_household(&app, STATEMENT_IMPORT)?;

    // Emit uploading stage
    let _ = app.emit(
        "import:progress",
        ImportProgress {
            stage: "uploading".to_string(),
            message: Some("Preparing file...".to_string()),
        },
    );

    // Fetch budget categories, groups, and merchant hints for AI context. The
    // active id is read off the same guard as the connection so the staging check
    // below cannot be validated against a dataset that has since been switched.
    let (categories, groups, hints, income_sources, active_id) = {
        let active = db_state.0.lock().map_err(|e| AppError::Database {
            message: e.to_string(),
        })?;
        let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
        let active_id = active.id.clone().ok_or(AppError::NotConfigured)?;
        let mut cats = budget_db::get_all_budget_categories(conn)?;
        cats.retain(|category| category.project_id.is_none());
        let groups = budget_db::get_budget_groups(conn)?;
        let hints = expense_db::get_merchant_category_hints(conn)?;
        let income_sources = income_db::get_all_income_sources(conn)?;
        (cats, groups, hints, income_sources, active_id)
    };

    let global_root = datasets::global_root(&app)?;
    for file_path in &file_paths {
        reject_import_source_outside_active_dataset(&global_root, &active_id, file_path)?;
    }

    // Snapshot the BYO provider before any await point. Statement import is
    // multimodal and therefore Bedrock-only, but that rule is enforced once in the
    // backend port's support matrix rather than re-derived here — and `None` is no
    // longer terminal, since hosted Bedrock may serve a premium user with no BYO
    // credentials at all.
    let byo = {
        let ai = ai_state.lock().map_err(|_| AppError::Database {
            message: "AI state lock poisoned".to_string(),
        })?;
        clone_provider(&ai.provider)
    };

    // The statement paths are deliberately not logged (AD-11).
    let total = file_paths.len();
    info!("Starting AI extraction for {} statement(s)", total);

    // Parse files sequentially and merge; the first failure fails the whole import.
    let mut merged = cc_parser::ParseResult {
        transactions: Vec::new(),
        flagged_count: 0,
        auto_count: 0,
        unreadable: Vec::new(),
    };
    let mut result: Result<cc_parser::ParseResult, AppError> = Ok(merged.clone());
    for (i, file_path) in file_paths.iter().enumerate() {
        let message = if total == 1 {
            "AI is reading your statement...".to_string()
        } else {
            format!("AI is reading statement {} of {}...", i + 1, total)
        };
        let _ = app.emit(
            "import:progress",
            ImportProgress {
                stage: "extracting".to_string(),
                message: Some(message),
            },
        );
        match cc_parser::parse_cc_statement(
            byo.as_ref(),
            file_path,
            &categories,
            &groups,
            &hints,
            &income_sources,
        )
        .await
        {
            Ok(r) => {
                merged.transactions.extend(r.transactions);
                merged.flagged_count += r.flagged_count;
                merged.auto_count += r.auto_count;
                merged.unreadable.extend(r.unreadable);
            }
            Err(e) => {
                result = Err(e);
                break;
            }
        }
    }
    if result.is_ok() {
        result = Ok(merged);
    }

    match result {
        Ok(parse_result) => {
            // Emit categorizing stage
            let _ = app.emit(
                "import:progress",
                ImportProgress {
                    stage: "categorizing".to_string(),
                    message: Some(format!(
                        "Categorized {} transactions...",
                        parse_result.transactions.len()
                    )),
                },
            );

            // Check for duplicates (non-blocking: degrade gracefully on error)
            let duplicate_indices = (|| -> Result<Vec<usize>, AppError> {
                let active = db_state.0.lock().map_err(|e| AppError::Database {
                    message: e.to_string(),
                })?;
                let conn = active.conn.as_ref().ok_or(AppError::NotConfigured)?;
                let (incomes, expenses): (Vec<_>, Vec<_>) = parse_result
                    .transactions
                    .iter()
                    .enumerate()
                    .partition(|(_, t)| t.kind == TransactionKind::Income);

                let expense_tuples: Vec<(String, String, i64)> = expenses
                    .iter()
                    .map(|(_, t)| (t.merchant.clone(), t.date.clone(), t.amount_cents))
                    .collect();
                let income_tuples: Vec<(String, i64)> = incomes
                    .iter()
                    .map(|(_, t)| (t.date.clone(), t.amount_cents))
                    .collect();

                let mut indices: Vec<usize> =
                    expense_db::find_duplicate_indices(conn, &expense_tuples)?
                        .into_iter()
                        .map(|local| expenses[local].0)
                        .chain(
                            income_db::find_duplicate_income_indices(conn, &income_tuples)?
                                .into_iter()
                                .map(|local| incomes[local].0),
                        )
                        .collect();
                indices.sort_unstable();
                Ok(indices)
            })()
            .unwrap_or_else(|e| {
                error!("Duplicate check failed (non-blocking): {}", e);
                Vec::new()
            });

            if !duplicate_indices.is_empty() {
                info!("{} potential duplicate(s) found", duplicate_indices.len());
            }

            // Emit done stage
            let _ = app.emit(
                "import:progress",
                ImportProgress {
                    stage: "done".to_string(),
                    message: None,
                },
            );

            // Emit complete with results
            let _ = app.emit(
                "import:complete",
                ImportComplete {
                    transactions: parse_result.transactions,
                    flagged_count: parse_result.flagged_count,
                    auto_count: parse_result.auto_count,
                    unreadable: parse_result.unreadable,
                    duplicate_indices,
                },
            );

            info!("Import complete");
            Ok(())
        }
        Err(e) => {
            error!("Import failed: {}", e);
            let _ = app.emit(
                "import:error",
                ImportError {
                    message: format!("{}", e),
                    recoverable: true,
                },
            );
            Err(e)
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ConfirmTransaction {
    pub merchant: String,
    pub amount_cents: i64,
    #[serde(default)]
    pub budget_category_id: i64,
    pub date: String,
    pub original_suggested_category_id: Option<i64>,
    #[serde(default)]
    pub kind: TransactionKind,
    #[serde(default)]
    pub income_source_id: Option<i64>,
    #[serde(default)]
    pub income_source_name: Option<String>,
}

#[derive(Debug, PartialEq)]
enum ImportIncomeSource {
    Existing(i64),
    Named(String),
}

fn income_source_for(row: usize, t: &ConfirmTransaction) -> Result<ImportIncomeSource, AppError> {
    if let Some(id) = t.income_source_id.filter(|id| *id > 0) {
        return Ok(ImportIncomeSource::Existing(id));
    }
    let name = t
        .income_source_name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| t.merchant.trim());
    if name.is_empty() {
        return Err(AppError::Validation {
            message: format!("Row {}: income source is required", row + 1),
            field: Some("income_source_id".to_string()),
        });
    }
    Ok(ImportIncomeSource::Named(name.to_string()))
}

#[derive(Serialize)]
pub struct ConfirmResult {
    pub imported_count: usize,
}

fn normalize_date(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();

    // Try YYYY-MM-DD first (already valid)
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        return Ok(d.format("%Y-%m-%d").to_string());
    }

    // Title-case each segment (split on whitespace and hyphens) for chrono's %b
    // which expects "Mar" not "MAR" or "mar". Preserves delimiters.
    let title_cased: String = trimmed
        .split_inclusive(|c: char| c.is_whitespace() || c == '-')
        .map(|segment| {
            let mut chars = segment.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().to_string() + &chars.as_str().to_lowercase(),
                None => String::new(),
            }
        })
        .collect();

    // Formats with year.
    // Slash formats: US (%m/%d/%Y) is tried before international (%d/%m/%Y).
    // Ambiguous dates like "03/04/2026" will be interpreted as US (March 4th).
    let formats_with_year = [
        "%d %b %Y",
        "%b %d, %Y",
        "%d-%b-%Y",
        "%b-%d-%Y",
        "%m/%d/%Y",
        "%d/%m/%Y",
        "%Y/%m/%d",
    ];
    for fmt in &formats_with_year {
        if let Ok(d) = NaiveDate::parse_from_str(&title_cased, fmt) {
            return Ok(d.format("%Y-%m-%d").to_string());
        }
    }

    // Yearless formats — use current year
    let current_year = Local::now().year();
    let formats_no_year = ["%d %b", "%b %d", "%d-%b", "%b-%d"];
    for fmt in &formats_no_year {
        if let Ok(d) = NaiveDate::parse_from_str(
            &format!("{} {}", title_cased, current_year),
            &format!("{} %Y", fmt),
        ) {
            return Ok(d.format("%Y-%m-%d").to_string());
        }
    }

    Err(AppError::Validation {
        message: format!("Cannot parse date: '{}'", raw),
        field: Some("date".to_string()),
    })
}

#[tauri::command(rename_all = "snake_case")]
pub fn confirm_import(
    app: AppHandle,
    state: State<DbState>,
    transactions: Vec<ConfirmTransaction>,
) -> Result<ConfirmResult, AppError> {
    // The write half of the same refusal: a parse confirmed from a stale surface must not land in
    // a household ledger either. `AppHandle` is injected by Tauri, so this costs the caller nothing.
    crate::commands::household::refuse_on_active_household(&app, STATEMENT_IMPORT)?;

    let active = state.0.lock().map_err(|e| AppError::Database {
        message: e.to_string(),
    })?;

    let (incomes, expenses): (Vec<&ConfirmTransaction>, Vec<&ConfirmTransaction>) = transactions
        .iter()
        .partition(|t| t.kind == TransactionKind::Income);

    let tuples: Vec<(String, i64, i64, String)> = expenses
        .iter()
        .map(|t| {
            let normalized_date = normalize_date(&t.date)?;
            Ok((
                t.merchant.clone(),
                t.amount_cents,
                t.budget_category_id,
                normalized_date,
            ))
        })
        .collect::<Result<Vec<_>, AppError>>()?;

    let income_rows: Vec<(ImportIncomeSource, i64, String)> = incomes
        .iter()
        .enumerate()
        .map(|(row, t)| {
            Ok((
                income_source_for(row, t)?,
                t.amount_cents,
                normalize_date(&t.date)?,
            ))
        })
        .collect::<Result<Vec<_>, AppError>>()?;

    let (count, created_sources) = active.write(|tx| {
        let count = expense_db::bulk_insert_imported_expenses(tx, &tuples)?;
        let mut created_sources = Vec::new();
        for (source, amount_cents, date) in &income_rows {
            let source_id = match source {
                ImportIncomeSource::Existing(id) => *id,
                ImportIncomeSource::Named(name) => {
                    let (source, created) =
                        income_db::find_or_create_income_source_by_name(tx, name)?;
                    if created {
                        created_sources.push(source.clone());
                    }
                    source.id
                }
            };
            income_db::insert_income_entry(
                tx,
                &CreateIncomeEntryInput {
                    source_id,
                    amount_cents: *amount_cents,
                    date: date.clone(),
                    account_id: None,
                },
            )?;
        }
        Ok((count, created_sources))
    })?;

    for source in &created_sources {
        let details = serde_json::to_string(source).unwrap_or_default();
        audit_db::record(
            &active,
            "income_source",
            source.id,
            "create",
            None,
            Some(&details),
        );
    }

    // Record merchant-category hints for future imports
    //
    // One captured transaction for the whole batch with a savepoint per hint, so a hint that
    // cannot be recorded is still skipped with a warning instead of discarding the ones before it.
    let recorded = active.write(|write| {
        for imported in &expenses {
            if imported.merchant.trim().len() <= 2 {
                continue;
            }

            let user_corrected = imported
                .original_suggested_category_id
                .map(|orig| orig != imported.budget_category_id)
                .unwrap_or(false);
            if let Err(e) = write.savepoint(|conn| {
                expense_db::record_merchant_category_hint(
                    conn,
                    &imported.merchant,
                    imported.budget_category_id,
                    user_corrected,
                )
            }) {
                tracing::warn!("Failed to record merchant hint: {}", e);
            }
        }

        Ok(())
    });
    if let Err(e) = recorded {
        tracing::warn!("Failed to record merchant hints: {}", e);
    }

    // Audit log
    let details = format!(
        "{{\"transaction_count\":{},\"income_count\":{},\"source\":\"cc_import\"}}",
        count,
        income_rows.len()
    );
    active
        .write(|tx| audit_db::insert_audit_log(tx, "import", 0, "create", None, Some(&details)))?;

    info!(
        "Confirmed import: {} expenses and {} income entries saved",
        count,
        income_rows.len()
    );

    Ok(ConfirmResult {
        imported_count: count + income_rows.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Story 40.3 / FR-16: a statement cannot be imported into a shared ledger. Both commands take
    /// the refusal from `refuse_on_active_household`, so this pins the VALUE that guard answers
    /// with for this operation plus the fact that both halves ask it.
    #[test]
    fn importing_a_statement_is_refused_on_a_household_dataset() {
        let household = crate::models::DatasetKind::Household {
            household_id: "7f3c2b10-5d6e-4a21-9c84-1b2d3e4f5a60".to_string(),
        };

        let error = crate::commands::household::refuse_on_household(&household, STATEMENT_IMPORT)
            .expect_err("a household refuses a statement import");
        assert!(
            matches!(&error, AppError::Household { code, recoverable, .. }
                if code == crate::commands::household::UNSUPPORTED_OPERATION_CODE && !*recoverable),
            "got {error:?}"
        );

        for kind in [
            crate::models::DatasetKind::Local,
            crate::models::DatasetKind::CloudLinked,
        ] {
            assert!(
                crate::commands::household::refuse_on_household(&kind, STATEMENT_IMPORT).is_ok(),
                "a personal profile still imports statements"
            );
        }

        let source = std::fs::read_to_string(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/commands/import.rs"),
        )
        .expect("this module's source reads");
        // Built rather than written out, so this assertion does not match its own needle.
        let needle = format!("refuse_on_active_household(&app, {})", "STATEMENT_IMPORT");
        assert_eq!(
            source.matches(&needle).count(),
            2,
            "both the parse and the confirm halves of the import take the guard"
        );
    }

    fn active_imports(root: &Path, id: &str) -> PathBuf {
        imports_dir(&datasets::dataset_dir_from_root(root, id))
    }

    // The pure predicate above compares prefixes; this one proves the
    // canonicalizing wrapper feeds it paths that actually line up on a real
    // filesystem, symlinked temp roots included.
    #[test]
    fn a_file_staged_under_one_dataset_is_rejected_once_another_is_active() {
        let root = TempDir::new().unwrap();
        let staged_dir = active_imports(root.path(), "profile-a");
        std::fs::create_dir_all(&staged_dir).unwrap();

        let staged = staged_dir.join("paste-1.png");
        std::fs::write(&staged, b"not really a png").unwrap();
        let staged = staged.to_str().unwrap();

        assert!(
            reject_import_source_outside_active_dataset(root.path(), "profile-a", staged).is_ok()
        );
        assert!(
            reject_import_source_outside_active_dataset(root.path(), "profile-b", staged).is_err()
        );
        assert!(
            reject_import_source_outside_active_dataset(root.path(), "default", staged).is_err()
        );
    }

    #[test]
    fn a_staged_file_from_another_dataset_is_rejected() {
        let root = Path::new("/app-data");
        let staged_by_default = root.join("imports").join("paste-1.png");
        let staged_by_a = active_imports(root, "profile-a").join("paste-1.png");

        assert!(!is_import_source_in_active_dataset(
            &staged_by_default,
            root,
            &active_imports(root, "profile-b")
        ));
        assert!(!is_import_source_in_active_dataset(
            &staged_by_a,
            root,
            &active_imports(root, "profile-b")
        ));
        assert!(!is_import_source_in_active_dataset(
            &staged_by_a,
            root,
            &active_imports(root, "default")
        ));
    }

    #[test]
    fn the_active_datasets_own_staged_file_is_accepted() {
        let root = Path::new("/app-data");

        assert!(is_import_source_in_active_dataset(
            &active_imports(root, "profile-b").join("paste-1.png"),
            root,
            &active_imports(root, "profile-b")
        ));
        assert!(is_import_source_in_active_dataset(
            &root.join("imports").join("paste-1.png"),
            root,
            &active_imports(root, "default")
        ));
    }

    #[test]
    fn a_user_picked_file_outside_the_app_data_root_is_accepted() {
        let root = Path::new("/app-data");

        assert!(is_import_source_in_active_dataset(
            Path::new("/Users/someone/Downloads/statement.pdf"),
            root,
            &active_imports(root, "profile-b")
        ));
    }

    // Default's dataset dir *is* the root, so without the `imports/` suffix the
    // whole app data tree — every sibling dataset included — would qualify.
    #[test]
    fn dataset_files_outside_the_staging_directory_are_rejected() {
        let root = Path::new("/app-data");

        assert!(!is_import_source_in_active_dataset(
            &root.join(crate::datasets::DB_FILE_NAME),
            root,
            &active_imports(root, "default")
        ));
        assert!(!is_import_source_in_active_dataset(
            &root.join("profiles").join("someone.json"),
            root,
            &active_imports(root, "default")
        ));
    }

    #[test]
    fn normalize_clipboard_extension_allows_png_jpg_jpeg() {
        assert_eq!(normalize_clipboard_extension("PNG").unwrap(), "png");
        assert_eq!(normalize_clipboard_extension(".jpg").unwrap(), "jpg");
        assert_eq!(normalize_clipboard_extension("jpeg").unwrap(), "jpeg");
    }

    #[test]
    fn normalize_clipboard_extension_rejects_pdf_and_unknown() {
        assert!(normalize_clipboard_extension("pdf").is_err());
        assert!(normalize_clipboard_extension("gif").is_err());
    }

    #[test]
    fn validate_clipboard_bytes_rejects_empty_and_oversized() {
        assert!(validate_clipboard_bytes(&[]).is_err());
        let oversized = vec![0u8; (MAX_FILE_SIZE as usize) + 1];
        assert!(validate_clipboard_bytes(&oversized).is_err());
        assert!(validate_clipboard_bytes(&[1, 2, 3]).is_ok());
    }

    #[test]
    fn decode_clipboard_base64_roundtrip() {
        let encoded = base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3, 4]);
        assert_eq!(decode_clipboard_base64(&encoded).unwrap(), vec![1, 2, 3, 4]);
        assert!(decode_clipboard_base64("%%%").is_err());
    }

    fn income_row(json: serde_json::Value) -> ConfirmTransaction {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn a_confirm_row_without_kind_is_an_expense() {
        let row = income_row(serde_json::json!({
            "merchant": "Grocer", "amount_cents": 100, "budget_category_id": 1, "date": "2026-03-01"
        }));
        assert_eq!(row.kind, TransactionKind::Expense);
    }

    #[test]
    fn income_source_for_prefers_the_chosen_source_then_the_name_then_the_merchant() {
        let chosen = income_row(serde_json::json!({
            "kind": "income", "merchant": "ACME", "amount_cents": 100, "date": "2026-03-01",
            "income_source_id": 4, "income_source_name": "Ignored"
        }));
        assert_eq!(
            income_source_for(0, &chosen).unwrap(),
            ImportIncomeSource::Existing(4)
        );

        let named = income_row(serde_json::json!({
            "kind": "income", "merchant": "ACME", "amount_cents": 100, "date": "2026-03-01",
            "income_source_id": 0, "income_source_name": " Salary "
        }));
        assert_eq!(
            income_source_for(0, &named).unwrap(),
            ImportIncomeSource::Named("Salary".to_string())
        );

        let fallback = income_row(serde_json::json!({
            "kind": "income", "merchant": " ACME Payroll ", "amount_cents": 100, "date": "2026-03-01"
        }));
        assert_eq!(
            income_source_for(0, &fallback).unwrap(),
            ImportIncomeSource::Named("ACME Payroll".to_string())
        );

        let empty = income_row(serde_json::json!({
            "kind": "income", "merchant": "  ", "amount_cents": 100, "date": "2026-03-01",
            "income_source_name": ""
        }));
        assert!(income_source_for(0, &empty).is_err());
    }

    #[test]
    fn normalize_date_yyyy_mm_dd_passthrough() {
        assert_eq!(normalize_date("2026-03-14").unwrap(), "2026-03-14");
    }

    #[test]
    fn normalize_date_with_whitespace() {
        assert_eq!(normalize_date("  2026-03-14  ").unwrap(), "2026-03-14");
    }

    #[test]
    fn normalize_date_dd_mmm_yearless() {
        let year = Local::now().year();
        assert_eq!(normalize_date("14 MAR").unwrap(), format!("{}-03-14", year));
    }

    #[test]
    fn normalize_date_dd_mmm_lowercase() {
        let year = Local::now().year();
        assert_eq!(normalize_date("14 mar").unwrap(), format!("{}-03-14", year));
    }

    #[test]
    fn normalize_date_mmm_dd_yearless() {
        let year = Local::now().year();
        assert_eq!(normalize_date("Mar 14").unwrap(), format!("{}-03-14", year));
    }

    #[test]
    fn normalize_date_dd_mmm_yyyy() {
        assert_eq!(normalize_date("14 Mar 2026").unwrap(), "2026-03-14");
    }

    #[test]
    fn normalize_date_mmm_dd_comma_yyyy() {
        assert_eq!(normalize_date("Mar 14, 2026").unwrap(), "2026-03-14");
    }

    #[test]
    fn normalize_date_mm_slash_dd_slash_yyyy() {
        assert_eq!(normalize_date("03/14/2026").unwrap(), "2026-03-14");
    }

    #[test]
    fn normalize_date_yyyy_slash_mm_slash_dd() {
        assert_eq!(normalize_date("2026/03/14").unwrap(), "2026-03-14");
    }

    #[test]
    fn normalize_date_dd_hyphen_mmm_yyyy() {
        assert_eq!(normalize_date("14-Mar-2026").unwrap(), "2026-03-14");
    }

    #[test]
    fn normalize_date_dd_hyphen_mmm_uppercase() {
        assert_eq!(normalize_date("14-MAR-2026").unwrap(), "2026-03-14");
    }

    #[test]
    fn normalize_date_dd_hyphen_mmm_yearless() {
        let year = Local::now().year();
        assert_eq!(normalize_date("14-Mar").unwrap(), format!("{}-03-14", year));
    }

    #[test]
    fn normalize_date_unparseable_returns_error() {
        let result = normalize_date("tomorrow");
        assert!(result.is_err());
        let err = result.unwrap_err();
        match err {
            AppError::Validation { message, field } => {
                assert!(message.contains("tomorrow"));
                assert_eq!(field, Some("date".to_string()));
            }
            _ => panic!("Expected Validation error"),
        }
    }
}
