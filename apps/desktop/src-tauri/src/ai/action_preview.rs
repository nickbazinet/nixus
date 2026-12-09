//! What a proposed action looks like to the user, as values.
//!
//! Built in Rust from validated parameters and database lookups, so a card shows the names of the
//! things it will touch (never an id) and never a label the model wrote. The webview words each
//! field with an i18n key and formats `Cents` with the user's currency, which is why nothing here
//! is prose.

use serde::{Deserialize, Serialize};

/// The fields a card can show. Closed, so a new one is a deliberate change on both sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewField {
    Merchant,
    Amount,
    Category,
    Date,
    Group,
    Target,
    /// A category created without a target gets this placeholder, and the card says so.
    TargetPlaceholder,
    Account,
    Balance,
    Asset,
    Value,
    Name,
    Institution,
    AccountType,
    Currency,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum PreviewValue {
    /// The user's own text or a stored name, shown as it is.
    Text(String),
    Cents(i64),
    Date(String),
    /// A budget category's stored name.
    Category(String),
    /// An account's stored name.
    Account(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewRow {
    pub field: PreviewField,
    pub value: PreviewValue,
}

impl PreviewRow {
    pub fn new(field: PreviewField, value: PreviewValue) -> Self {
        Self { field, value }
    }

    pub fn text(field: PreviewField, value: impl Into<String>) -> Self {
        Self::new(field, PreviewValue::Text(value.into()))
    }

    pub fn cents(field: PreviewField, value: i64) -> Self {
        Self::new(field, PreviewValue::Cents(value))
    }
}

/// One item of a batch card: its own action type and the rows that describe it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewItem {
    pub action_type: String,
    pub rows: Vec<PreviewRow>,
}

/// A single action fills `rows`; a batch fills `items` and leaves `rows` empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionPreview {
    pub rows: Vec<PreviewRow>,
    pub items: Vec<PreviewItem>,
}

impl ActionPreview {
    pub fn single(rows: Vec<PreviewRow>) -> Self {
        Self {
            rows,
            items: Vec::new(),
        }
    }

    pub fn batch(items: Vec<PreviewItem>) -> Self {
        Self {
            rows: Vec::new(),
            items,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_row_serializes_with_a_snake_case_field_and_a_tagged_value() {
        let preview = ActionPreview::single(vec![
            PreviewRow::text(PreviewField::Merchant, "Costco"),
            PreviewRow::cents(PreviewField::Amount, 4500),
            PreviewRow::new(
                PreviewField::Category,
                PreviewValue::Category("Groceries".to_string()),
            ),
        ]);

        assert_eq!(
            serde_json::to_value(&preview).unwrap(),
            json!({
                "rows": [
                    { "field": "merchant", "value": { "type": "text", "value": "Costco" } },
                    { "field": "amount", "value": { "type": "cents", "value": 4500 } },
                    { "field": "category", "value": { "type": "category", "value": "Groceries" } },
                ],
                "items": [],
            })
        );
    }
}
