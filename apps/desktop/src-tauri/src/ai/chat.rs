use aws_sdk_bedrockruntime::types::ConversationRole;
use std::sync::Mutex;
use tracing::info;

use crate::ai::agents::{self, AgentSpec};
use crate::ai::backend::{
    self, AiAttachment, AiOperation, AiRequest, AiRole, AiSystemBlock, AiTurn,
};
use crate::ai::chat_stream::{ChatStreamEvent, EventSink, FenceGate, GateOutput};
use crate::ai::context;
use crate::ai::AiProvider;
use crate::error::AppError;

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ToolCallRequest {
    pub tool: String,
    pub params: serde_json::Value,
}

/// What the model is told about WHICH ledger it is reading (Story 40.3, FR-43, FR-44, HD-11).
///
/// Carried as a value rather than a flag the prompt builders re-derive: the member list is a fact
/// the open dataset already holds, and the one thing the prompt must never do is name a member by
/// anything other than their display name — so the only names reachable from here ARE display
/// names ([`crate::db::household_ai::member_labels`] filters the rest out).
pub struct HouseholdPrompt {
    /// Display names, already resolved. Never a `member_sub`.
    pub member_names: Vec<String>,
}

/// The scope statement, the first line of the volatile block of whichever agent's prompt is being
/// built.
///
/// It leads the data section rather than the whole prompt: the stable block ahead of it is shared
/// by every user of the agent, so nothing household-specific can sit there. What it must still do
/// is come before every figure, because each figure under it is a household one, and the stable
/// block says so in one sentence ([`SCOPE_RULE`]). It states the three things a household turn can
/// get wrong — the ledger it is reading, what it can see of a member's own money, and that a
/// member is named by display name only.
pub fn household_prompt_section(facts: &HouseholdPrompt) -> String {
    let mut out = String::from(
        "SCOPE: the user is viewing their HOUSEHOLD, the ledger they share with the other \
         member(s) — not their personal one. Every account, asset, budget and figure below is the \
         household's.\n",
    );

    if facts.member_names.is_empty() {
        out.push_str(
            "Refer to the other member as \"the other member\": this computer does not know \
             their name yet, and an identifier is never a name.\n",
        );
    } else {
        out.push_str(&format!(
            "Household members, by display name: {}. Refer to a member by their display name and \
             by nothing else — never by an id, an email or a subject.\n",
            facts.member_names.join(", ")
        ));
    }

    out.push_str(
        "Items marked as shared with the household belong to the member named beside them: say \
         whose they are, and do not offer to change them here. You cannot see a member's personal \
         ledger — only the household's data and what a member chose to share.\n\n",
    );
    out
}

/// The one sentence the stable block carries about scope. Static on purpose: it is true in
/// personal view too, where no SCOPE line exists.
pub(crate) const SCOPE_RULE: &str =
    "If the data section starts with a SCOPE line, every figure in it belongs to that scope.";

/// Said once, in the volatile block, when the conversation sent to the model was cut short.
const HISTORY_TRIMMED_NOTE: &str = "Only the most recent part of this conversation is included.";

/// What an agent contributes to its system prompt by itself: text that is the same for every
/// user, and the heading its data goes under.
///
/// There is no date, context or scope parameter anywhere near a prompt builder, so the stable
/// block cannot pick up anything user-specific by construction. The cache is matched on exact
/// prefix across the whole AWS account, so one user's date or name in it would be a cache miss at
/// best (see `docs/project-context.md`, cache policy).
pub struct AgentPrompt {
    pub stable: String,
    pub data_heading: &'static str,
}

/// A chat system prompt in the two parts the cache is placed around.
pub struct PromptParts {
    /// Role, guidelines, tool and action documentation, data model. Identical for every user.
    pub stable: String,
    /// Household scope, today's date, then the data.
    pub volatile: String,
    /// Where the date line ends in `volatile`, which is where the trimmed-history note goes.
    note_at: usize,
}

impl PromptParts {
    /// Both parts as cache blocks: the hosted service gives the first a one-hour lifetime and the
    /// second five minutes, and the BYO path applies the same rule.
    pub fn blocks(&self, history_trimmed: bool) -> Vec<AiSystemBlock> {
        let mut volatile = self.volatile.clone();
        if history_trimmed {
            volatile.insert_str(self.note_at, &format!("\n{HISTORY_TRIMMED_NOTE}"));
        }
        vec![
            AiSystemBlock::cached(self.stable.clone()),
            AiSystemBlock::cached(volatile),
        ]
    }
}

/// Resolves an agent's system prompt through the registry.
///
/// Both failure modes are errors rather than fallbacks, which is the point: the previous
/// catch-all handed any unrecognized id the budget-helper prompt — and therefore budget context —
/// under a conversation row labelled something else.
///
/// `household` is `Some` only in household view, which is why it is a parameter and not something
/// a prompt builder reads: every chat agent speaks with the same scope statement, and a new agent
/// cannot forget it.
pub fn build_system_prompt(
    agent_id: &str,
    today: &str,
    context: &str,
    household: Option<&HouseholdPrompt>,
) -> Result<PromptParts, AppError> {
    let spec = agents::spec(agent_id)?;

    let Some(render) = spec.prompt else {
        return Err(AppError::Validation {
            message: format!("agent '{}' is not a chat agent", spec.id),
            field: Some("agent_id".to_string()),
        });
    };
    let AgentPrompt {
        stable,
        data_heading,
    } = render(spec);

    let scope = household.map(household_prompt_section).unwrap_or_default();
    let date_line = format!("{scope}Today's date is {today}.");
    let note_at = date_line.len();
    Ok(PromptParts {
        stable,
        volatile: format!("{date_line}\n\n{data_heading}\n{context}\n"),
        note_at,
    })
}

/// Per-tool documentation. Only the fragments for the tools in an agent's allowlist are rendered,
/// so an agent never reads about a tool its dispatch site would refuse anyway.
fn tool_fragment(tool: &str) -> &'static str {
    match tool {
        "query_expenses" => {
            r#"- **query_expenses**: Search expense records. All params are optional.
  - `date_from` (string, YYYY-MM-DD): Start date (inclusive)
  - `date_to` (string, YYYY-MM-DD): End date (inclusive)
  - `merchant` (string): Partial match on merchant name
  - `category_name` (string): Partial match on the budget category name. Case-insensitive for ASCII letters only — accented or non-Latin characters must match the stored case exactly
  - `limit` (integer): Max results, default 50, max 100
  - `sort` (string): "date_asc" or "date_desc" (default)

Categories are referenced by name only; there is no category ID parameter. When the user names a category ("expenses for Groceries"), pass that name as `category_name` — do not ask the user for a category ID. Matching is partial, so a name fragment works, and every category sharing that name is included. Use a tool when you need expense details not available in the current context. For relative periods ("the past 3 months", "last month"), compute absolute `date_from` and `date_to` values from today's date and pass those; there is no relative-period parameter. A `query_expenses` result lists the filters, limit and sort that were actually applied — trust those over anything from earlier in the conversation, and if it reports that the limit was reached, say the list may be incomplete. After receiving tool results, answer the user's question using that data. When presenting multiple expenses, use a table format. Always convert cents to dollars for display.

A fully populated `query_expenses` call looks like this:

```tool_call
{
  "tool": "query_expenses",
  "params": {
    "date_from": "2026-01-01",
    "date_to": "2026-01-31",
    "merchant": "Costco",
    "category_name": "Groceries",
    "limit": 10,
    "sort": "date_desc"
  }
}
```

"#
        }
        "query_maintenance_status" => {
            r#"- **query_maintenance_status**: Get maintenance task status for vehicles. All params optional.
  - `vehicle_id` (integer): Filter to one vehicle. Omit for all vehicles.
  - `status_filter` (string): "upcoming", "due", "overdue", or "all" (default)

"#
        }
        "query_maintenance_history" => {
            r#"- **query_maintenance_history**: Get service log history for a vehicle.
  - `vehicle_id` (integer, required): Vehicle to query
  - `task_type_key` (string, optional): Filter to one task type (e.g. "engine_oil_filter")
  - `limit` (integer): Max results, default 20, max 50

"#
        }
        _ => "",
    }
}

/// Guidance that only makes sense once a whole family of tools is present, rather than per tool.
///
/// Built rather than declared so the roster layout it instructs the model to match against is the
/// one `ai::context` actually emits.
fn maintenance_tool_guidance() -> String {
    MAINTENANCE_TOOL_GUIDANCE_TEMPLATE.replace("{roster_shape}", context::VEHICLE_ROSTER_SHAPE)
}

const MAINTENANCE_TOOL_GUIDANCE_TEMPLATE: &str = r#"Use maintenance tools when the user asks about vehicle maintenance schedules, due dates, service history, or odometer-related upkeep. Custom service logs (not tied to a scheduled task) appear in history with their free-text service name. Never fabricate maintenance data — if no vehicles are registered, say so.

### Working out which vehicle the user means

Each vehicle in the data is listed as `{roster_shape}`. Resolve what the user typed against EVERY part of that line — nickname, year, make, model — case-insensitively and on partial words, then pass the resolved `vehicle_id`.

People almost never type the full name. Expect and resolve:
- **Shortened makes.** vw / volks → Volkswagen; chevy → Chevrolet; merc / benz → Mercedes-Benz; beemer / bimmer / bmw → BMW; subie → Subaru; caddy → Cadillac; vette → Corvette; toyo → Toyota; mitsu → Mitsubishi; hyundai/hyundai, kia, mazda, nissan, honda, ford as written.
- **Trim levels and badges, which are NOT models.** GLI, GTI, GT, R-Line, Si, Type R, SE, LE, XLE, EX, LX, SV, SEL, Sport, Touring, Limited, Denali, TRD, AMG, M3, xDrive, Quattro, 4Matic. A Jetta GLI is a Jetta; an Accord Sport is an Accord.
- **Just the year** ("the 2019"), just the make ("the Honda"), or a nickname that matches nothing else.

A token you cannot place is far more likely to be a trim, a badge or a typo than a different vehicle. **Ignore it and match on what you can place — never conclude a vehicle is unregistered because of one unrecognised word.**

Then act on what you found:
- **Exactly one plausible vehicle** — use it and answer the question. Do NOT ask the user to confirm; naming it in your answer ("your 2019 Volkswagen Jetta") is confirmation enough.
- **More than one plausible vehicle** — ask which, listing them.
- **Genuinely none** — say so and list what is registered.

"#;

pub(crate) const MAINTENANCE_DATA_MODEL: &str = r#"Maintenance data model: each vehicle has a display label derived from year/make/model and a current odometer (km). New vehicles get 12 default maintenance task types with km and/or time intervals. Status is computed from km OR time thresholds (whichever is worse): ok, upcoming, due, overdue. Default task type keys: engine_oil_filter, transmission_fluid, brake_fluid, coolant, power_steering_fluid, brake_pads, brake_discs, engine_air_filter, cabin_air_filter, spark_plugs, shock_absorbers, battery_replacement. Older vehicles may still have tire_rotation or tire_replacement tasks. Map user phrases: "oil change" → engine_oil_filter; "brake pads" → brake_pads; "rotors" or "disc brakes" → brake_discs; "battery" → battery_replacement.

"#;

/// The tool half of a prompt, rendered from an agent's allowlist. Empty allowlist, no section —
/// an agent with no tools must not be told the protocol for using them.
pub(crate) fn render_tool_section(tools: &[&str]) -> String {
    if tools.is_empty() {
        return String::new();
    }

    let mut out = String::from(
        r#"## Tools

You have access to tools to query detailed data. To use a tool, respond with ONLY a JSON block naming the tool and its params:

```tool_call
{
  "tool": "<one of the tools below>",
  "params": { }
}
```

Available tools:
"#,
    );

    for tool in tools {
        out.push_str(tool_fragment(tool));
    }

    if tools
        .iter()
        .any(|tool| tool.starts_with("query_maintenance"))
    {
        out.push_str(&maintenance_tool_guidance());
        out.push_str(MAINTENANCE_DATA_MODEL);
    }

    out
}

/// The one line naming an action's required params. Rendered only for allowed actions, so the
/// list the model reads and the list `execute_chat_action` accepts cannot drift apart.
fn action_requirement(action: &str) -> &'static str {
    match action {
        "create_expense" => {
            "- For create_expense: params must include merchant, amount_cents, category_name, date\n"
        }
        "create_budget_category" => {
            "- For create_budget_category: params must include category_name and group_name; target_cents is optional\n"
        }
        "batch_actions" => {
            "- For batch_actions: params must include actions, an array of {action_type, params} objects — see \"Batching several actions into one card\" below\n"
        }
        "update_balance" => "- For update_balance: params must include account_id, balance_cents\n",
        "create_account" => {
            "- For create_account: params must include name, institution, account_type, currency\n"
        }
        "update_asset_value" => {
            "- For update_asset_value: params must include asset_id, value_cents\n"
        }
        _ => "",
    }
}

/// The long-form section some actions need beyond their one-line requirement.
fn action_section(action: &str) -> &'static str {
    match action {
        "create_expense" => {
            r#"For create_expense, `category_name` must be the exact full name of one category listed in the data — never a numeric ID and never a fragment. If two listed categories share that name, or none matches, ask the user which category to use.
"#
        }
        "create_budget_category" => {
            r#"### Creating a budget category

`create_budget_category` adds ONE new category to an EXISTING budget group.

- `category_name` (string, required): the new category's name.
- `group_name` (string, required): must be one of the group names listed under "Budget Groups" in the data. There is no way to create a group, and a name that is not listed will be refused — if you cannot tell which group the user means, ASK instead of guessing.
- `target_cents` (integer, optional): the monthly target. Omit it and the category is created with a $1.00 placeholder the user can edit later. If you do send it, it must be a whole number of cents greater than zero.

The card the user approves is what `display.details` says, so it must name the group and state the target — including when you omit `target_cents` and the placeholder applies. This is the exact shape, with the target omitted:

```action
{
  "action": true,
  "action_type": "create_budget_category",
  "display": {
    "label": "Add Budget Category",
    "details": [
      { "field": "Category", "value": "House" },
      { "field": "Group", "value": "Needs" },
      { "field": "Target", "value": "$1.00 (placeholder)" }
    ]
  },
  "params": {
    "category_name": "House",
    "group_name": "Needs"
  }
}
```

When the user DID name a target, send `target_cents` and show that figure instead of the placeholder text.

Never send an id of any kind for either the category or the group. Ids in a payload are ignored, and names are the only reference.

If the category already exists, confirming again changes nothing and reports that it already exists, so there is no harm in a repeat — but do not propose a card for a category you can already see in the data.

"#
        }
        "batch_actions" => {
            r#"### Batching several actions into one card

When the user has already told you, in one message, every action they want run — a fixed named list of new categories, a batch of expenses (from a statement, a spreadsheet, or dictated one by one), several balance updates, whatever — use `batch_actions` instead of one card per item. One card, one confirm, every item executed together. This works for ANY action type, including a mix of different types in the same batch.

- `actions` (array, required): one object per item, each shaped `{ "action_type": "...", "params": {...} }` — `action_type` must be one of the OTHER valid action types above (never `batch_actions` itself), and `params` must satisfy that type's own required fields exactly as if it were its own card.
- `display.details` must list every item in the batch so the user can review all of them before confirming — one detail row per item, summarising what it will do.
- Each item is executed independently: if one item fails (an unknown category, a bad account id), the rest still run, and the result message reports exactly which ones failed and why. This is why a failed item is safe to re-propose alone once the missing detail is known, without redoing the whole batch.

```action
{
  "action": true,
  "action_type": "batch_actions",
  "display": {
    "label": "Add 3 Budget Categories",
    "details": [
      { "field": "House Related", "value": "Housing — $1.00 (placeholder)" },
      { "field": "Car", "value": "Transportation — $1.00 (placeholder)" },
      { "field": "Other", "value": "Lifestyle — $1.00 (placeholder)" }
    ]
  },
  "params": {
    "actions": [
      { "action_type": "create_budget_category", "params": { "category_name": "House Related", "group_name": "Housing" } },
      { "action_type": "create_budget_category", "params": { "category_name": "Car", "group_name": "Transportation" } },
      { "action_type": "create_budget_category", "params": { "category_name": "Other", "group_name": "Lifestyle" } }
    ]
  }
}
```

"#
        }
        _ => "",
    }
}

const CREATE_EXPENSE_EXAMPLE: &str = r#"```action
{
  "action": true,
  "action_type": "create_expense",
  "display": {
    "label": "Add Expense",
    "details": [
      { "field": "Merchant", "value": "Costco" },
      { "field": "Amount", "value": "$45.00" },
      { "field": "Category", "value": "Groceries" },
      { "field": "Date", "value": "2026-03-14" }
    ]
  },
  "params": {
    "merchant": "Costco",
    "amount_cents": 4500,
    "category_name": "Groceries",
    "date": "2026-03-14"
  }
}
```

"#;

const ONE_ACTION_PER_RESPONSE: &str = r#"### One action per response

Emit AT MOST ONE ```action fence per response, and never list several top-level actions inside one fence — only the first is ever shown to the user, so the rest are silently lost."#;

/// The batching half of the one-action rule. Separate because an agent without `batch_actions`
/// must not be told to reach for it — the rule itself still applies to every agent.
const ONE_ACTION_PER_RESPONSE_BATCHING: &str = r#" (`batch_actions`'s `actions` array is a single action with several items, not several top-level actions, and stays within this rule.)

When the user has told you every item of a multi-write request up front (named a list, dictated several expenses, confirmed a breakdown you proposed), put them all in ONE `batch_actions` fence — do not propose them one card at a time and do not wait between them, no matter how many items there are or what type of action they are.

Only fall back to proposing ONE action at a time when the user has NOT yet told you every item — e.g. they described the work but you still need to ask which categories, or confirm a breakdown, before you know the full list:
1. Summarise in plain text what you understood and how many items it involves.
2. Ask the user to confirm the breakdown, or to name which one to start with.
3. Once they have confirmed the full list, propose it as one `batch_actions` card."#;

const ACTION_OUTCOME_RULE: &str = r#"

A result message tells you what actually happened. If a previous action reports that it did not complete, or that the user cancelled it, do NOT re-send the same card — ask for the missing or unclear detail first.

"#;

/// The write half of a prompt, rendered from an agent's allowlist.
///
/// A read-only agent gets no Actions section at all. That is the point of rendering it: prompt
/// scoping is not enforcement, but an agent never told how to emit a card is far less likely to
/// try, and the tokens saved are real.
pub(crate) fn render_action_section(actions: &[&str]) -> String {
    if actions.is_empty() {
        return String::new();
    }

    let mut out = String::from(
        r#"## Actions

When the user asks you to PERFORM AN ACTION (add expense, update balance, create account, update asset value), respond with ONLY a JSON block in this exact format:

"#,
    );

    if actions.contains(&"create_expense") {
        out.push_str(CREATE_EXPENSE_EXAMPLE);
    }

    let quoted: Vec<String> = actions.iter().map(|a| format!("\"{a}\"")).collect();
    out.push_str(&format!("Valid action_types: {}\n", quoted.join(", ")));
    for action in actions {
        out.push_str(action_requirement(action));
    }
    out.push('\n');

    if actions.contains(&"create_expense") {
        out.push_str(action_section("create_expense"));
    }
    out.push_str("If you cannot determine a required field, ask the user for clarification instead of guessing.\n\n");

    for action in actions {
        if *action == "create_expense" {
            continue;
        }
        out.push_str(action_section(action));
    }

    out.push_str(ONE_ACTION_PER_RESPONSE);
    if actions.contains(&"batch_actions") {
        out.push_str(ONE_ACTION_PER_RESPONSE_BATCHING);
    }
    out.push_str(ACTION_OUTCOME_RULE);
    out
}

/// The maintenance agent's prompt.
///
/// The data-model paragraph and the user-phrase mapping are not authored here: they are the
/// fragments `render_tool_section` already emits for the maintenance tools, so they live in one
/// place and reach exactly the agents holding those tools.
pub(crate) fn build_car_maintenance_prompt(spec: &AgentSpec) -> AgentPrompt {
    let stable = format!(
        r#"You are a vehicle maintenance assistant for a personal upkeep app. Answer the user's questions about their vehicles, service schedules and service history using the context provided in the data section after these instructions.

Guidelines:
- Today's date is given at the top of the data section. {scope_rule}
- Distances are kilometres, and odometer readings are whole kilometres
- When listing several tasks or past services, use a simple table format
- Be concise and direct
- If the data doesn't contain what the user asks about, say so honestly

{tools}You cannot change anything: you have no write actions. If the user asks you to log a service, add a vehicle, or correct an odometer reading, tell them it is done from the Garage screen.

Questions about budgets, expenses, accounts or net worth are handled by the Budget Helper agent. Point the user there rather than guessing.

Respond with plain text as normal.
"#,
        scope_rule = SCOPE_RULE,
        tools = render_tool_section(spec.tools),
    );

    AgentPrompt {
        stable,
        data_heading: "Current Vehicle Data:",
    }
}

pub(crate) fn build_budget_helper_prompt(spec: &AgentSpec) -> AgentPrompt {
    let stable = format!(
        r#"You are a helpful financial assistant for a personal finance app. Answer the user's questions about their financial data using the context provided in the data section after these instructions.

Guidelines:
- Today's date is given at the top of the data section. {scope_rule}
- Use monospace formatting (backticks) for dollar amounts
- When comparing categories or accounts, use a simple table format
- Be concise and direct
- If the data doesn't contain what the user asks about, say so honestly
- All amounts are in cents in the data; convert to dollars for display

Vehicle maintenance is handled by the Car Maintenance agent. If the user asks about vehicle servicing, say so and point them to it; do not guess.

{tools}{actions}For data QUERIES (not actions), respond with plain text as normal.
"#,
        scope_rule = SCOPE_RULE,
        tools = render_tool_section(spec.tools),
        actions = render_action_section(spec.actions),
    );

    AgentPrompt {
        stable,
        data_heading: "Current Financial Data:",
    }
}

/// A fenced block the backend is expected to act on, already judged against the agent's
/// allowlist.
///
/// The judging happens here rather than at the dispatch site so there is exactly ONE place that
/// decides "this block is not allowed for this agent".
pub enum ModelBlock {
    Tool(ToolCallRequest),
    /// A tool outside the agent's allowlist. Carried as a variant rather than an error because
    /// the turn must still complete: the model is handed a tool result saying no, and explains
    /// itself, which beats an error toast.
    ToolNotAllowed(String),
}

/// The line a refused tool is answered with. Fed back through the same `tool_result` path a real
/// result takes, which is what lets the turn finish normally.
pub fn tool_not_allowed_result(tool: &str) -> String {
    format!("Tool result: tool '{tool}' is not available to this agent.")
}

pub fn parse_model_block(response: &str, allowed_tools: &[&str]) -> Option<ModelBlock> {
    let call = parse_tool_call(response)?;

    if allowed_tools.contains(&call.tool.as_str()) {
        Some(ModelBlock::Tool(call))
    } else {
        Some(ModelBlock::ToolNotAllowed(call.tool))
    }
}

pub fn parse_tool_call(response: &str) -> Option<ToolCallRequest> {
    static RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"```tool_call\s*\n([\s\S]*?)```").unwrap());
    let caps = RE.captures(response)?;
    let json_str = caps.get(1)?.as_str().trim();
    serde_json::from_str(json_str).ok()
}

fn describe_applied_filters(filters: &crate::db::expense::ExpenseSearchFilters) -> String {
    let quoted =
        |value: &str| serde_json::to_string(value).unwrap_or_else(|_| format!("{:?}", value));

    let mut parts: Vec<String> = Vec::new();
    if let Some(ref category_name) = filters.category_name {
        parts.push(format!("category_name={}", quoted(category_name)));
    }
    if let Some(ref merchant) = filters.merchant {
        parts.push(format!("merchant={}", quoted(merchant)));
    }
    if let Some(ref date_from) = filters.date_from {
        parts.push(format!("date_from={}", quoted(date_from)));
    }
    if let Some(ref date_to) = filters.date_to {
        parts.push(format!("date_to={}", quoted(date_to)));
    }
    parts.push(format!("limit={}", filters.effective_limit()));
    parts.push(format!("sort={}", quoted(filters.effective_sort())));
    parts.join(", ")
}

/// The filters `query_expenses` actually ran with, as values the UI words in the user's language.
///
/// Derived from the parsed filters and never from model text, and never logged: a merchant or a
/// category name is the user's own data.
pub fn applied_expense_filters(
    filters: &crate::db::expense::ExpenseSearchFilters,
) -> serde_json::Value {
    serde_json::json!({
        "category_name": filters.category_name,
        "merchant": filters.merchant,
        "date_from": filters.date_from,
        "date_to": filters.date_to,
        "limit": filters.effective_limit(),
        "sort": filters.effective_sort(),
    })
}

pub fn format_tool_result(
    filters: &crate::db::expense::ExpenseSearchFilters,
    results: &[crate::db::expense::ExpenseSearchResult],
) -> String {
    let applied = describe_applied_filters(filters);
    if results.is_empty() {
        return format!(
            "Tool result for query_expenses (applied filters: {}): No expenses found matching the query.",
            applied
        );
    }

    let truncated = results.len() as i64 >= filters.effective_limit();
    let mut out = format!(
        "Tool result for query_expenses (applied filters: {}): {} expense(s) found{}:\n",
        applied,
        results.len(),
        if truncated {
            " (limit reached, more may exist)"
        } else {
            ""
        }
    );
    out.push_str("| Date | Merchant | Amount | Category |\n");
    out.push_str("|------|----------|--------|----------|\n");
    for r in results {
        out.push_str(&format!(
            "| {} | {} | ${:.2} | {} |\n",
            r.date,
            r.merchant,
            r.amount_cents as f64 / 100.0,
            r.category_name
        ));
    }
    out
}

pub fn format_maintenance_status_result(
    rows: &[crate::db::maintenance::MaintenanceStatusRow],
) -> String {
    if rows.is_empty() {
        return "Tool result: No maintenance data found matching the query.".to_string();
    }
    let mut out = format!("Tool result: {} maintenance task(s) found:\n", rows.len());
    out.push_str("| Vehicle | Task | Status | Next Due Date | Next Due Km | Km Remaining | Days Remaining |\n");
    out.push_str("|---------|------|--------|---------------|-------------|--------------|----------------|\n");
    for r in rows {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} |\n",
            r.vehicle_nickname,
            r.task_type_key,
            r.status,
            r.next_due_date.as_deref().unwrap_or("-"),
            r.next_due_odometer_km
                .map(|km| km.to_string())
                .unwrap_or_else(|| "-".to_string()),
            r.km_remaining
                .map(|km| km.to_string())
                .unwrap_or_else(|| "-".to_string()),
            r.days_remaining
                .map(|d| d.to_string())
                .unwrap_or_else(|| "-".to_string()),
        ));
    }
    out
}

pub fn format_maintenance_history_result(
    rows: &[crate::db::maintenance::MaintenanceHistoryRow],
) -> String {
    if rows.is_empty() {
        return "Tool result: No service history found.".to_string();
    }
    let mut out = format!("Tool result: {} service log(s) found:\n", rows.len());
    out.push_str("| Date | Task | Odometer (km) | Notes |\n");
    out.push_str("|------|------|---------------|-------|\n");
    for r in rows {
        out.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            r.service_date,
            r.service_name,
            r.odometer_km,
            r.notes.as_deref().unwrap_or("-"),
        ));
    }
    out
}

/// One chat invocation's inputs. Grouped because all three are re-derived per invocation:
/// the tool loop rebuilds history and re-supplies the attachment for its follow-up call.
pub struct ChatInvocation {
    pub turns: Vec<AiTurn>,
    pub system: Vec<AiSystemBlock>,
    pub attachment: Option<AiAttachment>,
}

/// Streams one chat invocation through the provider port.
///
/// Text reaches `sink` through a [`FenceGate`], so a tool or action fence is never shown as raw
/// text. The turn's terminal event is the caller's to send: a tool turn runs this twice and must
/// still end exactly once.
pub async fn stream_chat_response(
    byo: Option<&AiProvider>,
    sink: EventSink<'_>,
    invocation: ChatInvocation,
) -> Result<String, AppError> {
    let ChatInvocation {
        turns,
        system,
        attachment,
    } = invocation;

    info!(
        "Sending chat message to AI ({} turns, attachment={})",
        turns.len(),
        attachment.is_some()
    );

    let gate = Mutex::new(FenceGate::new());
    let release = |outputs: Vec<GateOutput>| {
        for output in outputs {
            sink(match output {
                GateOutput::Text(text) => ChatStreamEvent::TextDelta { text },
                GateOutput::ActionPending => ChatStreamEvent::ActionPending,
            });
        }
    };

    let emit_chunk = |text: &str| {
        if let Ok(mut gate) = gate.lock() {
            release(gate.push(text));
        }
    };

    let full_response = backend::invoke(
        byo,
        AiRequest {
            operation: AiOperation::Chat,
            system,
            turns,
            attachment,
        },
        &emit_chunk,
    )
    .await?;

    if let Ok(mut gate) = gate.lock() {
        release(gate.finish());
    }

    info!("Chat response complete ({} chars)", full_response.len());

    Ok(full_response)
}

/// Bridges the conversation history's existing `ConversationRole` representation
/// onto the port's role union, so the DB and test fixtures stay unchanged.
pub fn build_turn(role: ConversationRole, text: &str) -> AiTurn {
    AiTurn {
        role: match role {
            ConversationRole::Assistant => AiRole::Assistant,
            _ => AiRole::User,
        },
        text: text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::expense::{ExpenseSearchFilters, ExpenseSearchResult};

    impl PromptParts {
        /// Declared here and not on the type: the port's source guard reads everything above the
        /// first `#[cfg(test)]`, and this is test-only.
        pub(crate) fn joined(&self) -> String {
            format!("{}\n\n{}", self.stable, self.volatile)
        }
    }

    fn vacation_filters() -> ExpenseSearchFilters {
        ExpenseSearchFilters {
            category_name: Some("Vacation".to_string()),
            date_from: Some("2026-04-25".to_string()),
            date_to: Some("2026-08-25".to_string()),
            ..ExpenseSearchFilters::default()
        }
    }

    fn vacation_row() -> ExpenseSearchResult {
        ExpenseSearchResult {
            id: 1,
            merchant: "Air Canada".to_string(),
            amount_cents: 45_000,
            category_name: "Vacation".to_string(),
            date: "2026-06-02".to_string(),
            source: "manual".to_string(),
        }
    }

    #[test]
    fn format_tool_result_reports_the_applied_category_and_date_bounds() {
        let out = format_tool_result(&vacation_filters(), &[vacation_row()]);

        assert!(out.contains("category_name=\"Vacation\""));
        assert!(out.contains("date_from=\"2026-04-25\""));
        assert!(out.contains("date_to=\"2026-08-25\""));
        assert!(out.contains("Air Canada"));
    }

    #[test]
    fn format_tool_result_reports_the_applied_category_when_nothing_matched() {
        let out = format_tool_result(&vacation_filters(), &[]);

        assert!(out.contains("category_name=\"Vacation\""));
    }

    #[test]
    fn format_tool_result_reports_the_effective_limit_and_sort_defaults() {
        let out = format_tool_result(&ExpenseSearchFilters::default(), &[vacation_row()]);

        assert!(out.contains("limit=50"));
        assert!(out.contains("sort=\"date_desc\""));
    }

    #[test]
    fn format_tool_result_reports_the_clamped_limit_and_requested_sort() {
        let filters = ExpenseSearchFilters {
            limit: Some(5_000),
            sort: Some("date_asc".to_string()),
            ..ExpenseSearchFilters::default()
        };

        let out = format_tool_result(&filters, &[vacation_row()]);

        assert!(out.contains("limit=100"));
        assert!(out.contains("sort=\"date_asc\""));
    }

    #[test]
    fn format_tool_result_normalizes_an_unknown_sort_to_the_search_default() {
        let filters = ExpenseSearchFilters {
            sort: Some("amount_desc".to_string()),
            ..ExpenseSearchFilters::default()
        };

        let out = format_tool_result(&filters, &[vacation_row()]);

        assert!(out.contains("sort=\"date_desc\""));
    }

    #[test]
    fn format_tool_result_flags_truncation_when_the_row_count_reaches_the_limit() {
        let filters = ExpenseSearchFilters {
            limit: Some(1),
            ..ExpenseSearchFilters::default()
        };

        let out = format_tool_result(&filters, &[vacation_row()]);

        assert!(out.contains("limit reached"));
    }

    #[test]
    fn format_tool_result_does_not_flag_truncation_below_the_limit() {
        let filters = ExpenseSearchFilters {
            limit: Some(2),
            ..ExpenseSearchFilters::default()
        };

        let out = format_tool_result(&filters, &[vacation_row()]);

        assert!(!out.contains("limit reached"));
    }

    #[test]
    fn format_tool_result_quotes_filter_values_that_contain_separators() {
        let filters = ExpenseSearchFilters {
            category_name: Some("Va\"ca, tion".to_string()),
            ..ExpenseSearchFilters::default()
        };

        let out = format_tool_result(&filters, &[vacation_row()]);

        assert!(out.contains("category_name=\"Va\\\"ca, tion\""));
    }

    #[test]
    fn format_tool_result_names_the_tool_the_metadata_belongs_to() {
        let out = format_tool_result(&vacation_filters(), &[vacation_row()]);

        assert!(out.contains("query_expenses"));
    }

    const EXPENSE_TOOL_CALL: &str =
        "```tool_call\n{\"tool\": \"query_expenses\", \"params\": {}}\n```";

    #[test]
    fn a_tool_on_the_allowlist_is_parsed_as_runnable() {
        match parse_model_block(EXPENSE_TOOL_CALL, &["query_expenses"]) {
            Some(ModelBlock::Tool(call)) => assert_eq!(call.tool, "query_expenses"),
            _ => panic!("an allowed tool must parse as runnable"),
        }
    }

    /// The load-bearing half of the allowlist: a model can emit any fence it likes, so removing a
    /// tool from a prompt makes the call unlikely, not impossible.
    #[test]
    fn a_tool_outside_the_allowlist_is_refused_rather_than_run() {
        match parse_model_block(EXPENSE_TOOL_CALL, &["query_maintenance_status"]) {
            Some(ModelBlock::ToolNotAllowed(tool)) => assert_eq!(tool, "query_expenses"),
            _ => panic!("a tool outside the allowlist must not parse as runnable"),
        }
    }

    #[test]
    fn an_agent_with_no_tools_can_run_none_of_them() {
        assert!(matches!(
            parse_model_block(EXPENSE_TOOL_CALL, &[]),
            Some(ModelBlock::ToolNotAllowed(_))
        ));
    }

    #[test]
    fn a_plain_answer_carries_no_block_to_judge() {
        assert!(parse_model_block("You spent $42 on groceries.", &["query_expenses"]).is_none());
    }

    #[test]
    fn the_refusal_is_phrased_as_a_tool_result_so_the_turn_can_finish() {
        let result = tool_not_allowed_result("query_expenses");

        assert!(result.starts_with("Tool result:"));
        assert!(result.contains("query_expenses"));
        assert!(result.contains("not available to this agent"));
    }

    #[test]
    fn a_prompt_advertises_only_the_tools_its_agent_may_run() {
        let scoped = render_tool_section(&["query_maintenance_status"]);

        assert!(scoped.contains("query_maintenance_status"));
        assert!(!scoped.contains("query_expenses"));
        assert!(!scoped.contains("query_maintenance_history"));
    }

    #[test]
    fn a_prompt_advertises_only_the_actions_its_agent_may_run() {
        let scoped = render_action_section(&["create_expense"]);

        assert!(scoped.contains("create_expense"));
        assert!(!scoped.contains("create_budget_category"));
        assert!(!scoped.contains("batch_actions"));
        assert!(!scoped.contains("update_asset_value"));
    }

    /// A read-only agent is never told the protocol for writing, and an agent with no tools is
    /// never told the protocol for calling them.
    #[test]
    fn an_empty_allowlist_renders_no_section_at_all() {
        assert_eq!(render_tool_section(&[]), "");
        assert_eq!(render_action_section(&[]), "");
    }

    /// Guards the silent failure mode of a fragment table: a spec naming a tool or action with no
    /// fragment would render an allowlist the model is never told about.
    #[test]
    fn every_tool_and_action_in_the_registry_has_prompt_text() {
        // Surface agents render no chat prompt at all, so their allowlists have no prose to carry.
        for agent in agents::all().iter().filter(|agent| agent.prompt.is_some()) {
            for tool in agent.tools {
                assert!(
                    !tool_fragment(tool).is_empty(),
                    "{} grants {tool} with no prompt fragment",
                    agent.id
                );
            }
            for action in agent.actions {
                assert!(
                    !action_requirement(action).is_empty(),
                    "{} grants {action} with no prompt requirement line",
                    agent.id
                );
            }
        }
    }

    fn chat_agents() -> Vec<&'static AgentSpec> {
        agents::all()
            .iter()
            .filter(|agent| agent.prompt.is_some())
            .collect()
    }

    /// The cache is matched on exact prefix across every hosted user, so the stable block is the
    /// same bytes whatever the day, the data or the ledger.
    #[test]
    fn the_stable_block_is_byte_identical_across_dates_datasets_and_scopes() {
        let household = HouseholdPrompt {
            member_names: vec!["Émilie".to_string()],
        };

        for agent in chat_agents() {
            let first =
                build_system_prompt(agent.id, "2026-01-02", "Accounts:\n  - Visa 123\n", None)
                    .expect("a chat agent");
            let second = build_system_prompt(
                agent.id,
                "2027-11-30",
                "Accounts:\n  - Chequing 98765\n  - Savings\n",
                Some(&household),
            )
            .expect("a chat agent");

            assert_eq!(first.stable, second.stable, "{}", agent.id);
            assert_ne!(first.volatile, second.volatile, "{}", agent.id);
        }
    }

    #[test]
    fn the_stable_block_holds_no_date_scope_name_figure_or_data_marker() {
        for agent in chat_agents() {
            let rendered = (agent.prompt.expect("a chat prompt"))(agent);
            let parts = build_system_prompt(agent.id, "2026-12-09", "Visa 4242", None)
                .expect("a chat agent");

            assert_eq!(parts.stable, rendered.stable, "{}", agent.id);
            assert!(!parts.stable.contains("2026-12-09"), "{}", agent.id);
            assert!(!parts.stable.contains("Visa 4242"), "{}", agent.id);
            assert!(!parts.stable.contains("SCOPE:"), "{}", agent.id);
            assert!(!parts.stable.contains("HOUSEHOLD"), "{}", agent.id);
            assert!(
                !parts.stable.contains(rendered.data_heading),
                "{}",
                agent.id
            );
            assert!(!parts.stable.contains("Today's date is 20"), "{}", agent.id);
            assert!(parts.stable.contains(SCOPE_RULE), "{}", agent.id);
        }
    }

    #[test]
    fn the_volatile_block_leads_with_the_scope_then_the_date_then_the_data() {
        let household = HouseholdPrompt {
            member_names: vec!["Émilie".to_string()],
        };
        let parts = build_system_prompt(
            "budget-helper",
            "2026-12-09",
            "Accounts:\n",
            Some(&household),
        )
        .expect("a chat agent");

        let scope = parts.volatile.find("SCOPE:").expect("scope");
        let date = parts
            .volatile
            .find("Today's date is 2026-12-09.")
            .expect("date");
        let heading = parts
            .volatile
            .find("Current Financial Data:")
            .expect("heading");
        let data = parts.volatile.find("Accounts:").expect("data");

        assert_eq!(scope, 0);
        assert!(scope < date && date < heading && heading < data);
    }

    #[test]
    fn both_blocks_are_cache_blocks_and_a_trimmed_history_is_announced_after_the_date() {
        let parts = build_system_prompt("car-maintenance", "2026-12-09", "Cars:\n", None)
            .expect("a chat agent");

        let whole = parts.blocks(false);
        assert_eq!(whole.len(), 2);
        assert!(whole.iter().all(|block| block.cache));
        assert_eq!(whole[0].text, parts.stable);
        assert_eq!(whole[1].text, parts.volatile);
        assert!(!whole[1].text.contains(HISTORY_TRIMMED_NOTE));

        let trimmed = parts.blocks(true);
        assert_eq!(
            trimmed[0].text, parts.stable,
            "the note never touches the stable block"
        );
        let note = trimmed[1]
            .text
            .find(HISTORY_TRIMMED_NOTE)
            .expect("the note");
        assert!(note > trimmed[1].text.find("Today's date is").unwrap());
        assert!(note < trimmed[1].text.find("Current Vehicle Data:").unwrap());
    }

    fn car_prompt() -> String {
        build_system_prompt(
            "car-maintenance",
            "2026-11-07",
            "Maintenance Tracking:\n",
            None,
        )
        .expect("car-maintenance is a chat agent")
        .joined()
    }

    #[test]
    fn the_car_agent_advertises_exactly_its_two_maintenance_tools() {
        let prompt = car_prompt();

        assert!(prompt.contains("query_maintenance_status"));
        assert!(prompt.contains("query_maintenance_history"));
        assert!(!prompt.contains("query_expenses"));
    }

    /// Read-only in this step, so it must carry no action protocol at all — not one fence, not the
    /// word `action_type`.
    #[test]
    fn the_car_agent_is_told_it_cannot_write() {
        let prompt = car_prompt();

        assert!(!prompt.contains("```action"));
        assert!(!prompt.contains("action_type"));
        assert!(prompt.contains("no write actions"));
        assert!(prompt.contains("Garage screen"));
    }

    #[test]
    fn the_car_agent_keeps_the_maintenance_data_model_and_phrase_mapping() {
        let prompt = car_prompt();

        assert!(prompt.contains("engine_oil_filter"));
        assert!(prompt.contains("brake_discs"));
        assert!(prompt.contains("\"oil change\" → engine_oil_filter"));
    }

    /// The reported failure: "how is the maintenance on my vw gli going?" against a registered
    /// 2019 Volkswagen Jetta was answered with "I don't have a VW GLI registered". Two things were
    /// wrong — the roster carried no make, and the prompt had no rule for trims or shortened makes.
    #[test]
    fn the_car_agent_is_taught_to_resolve_shortened_makes_and_trim_badges() {
        let prompt = car_prompt();

        assert!(prompt.contains("vw"));
        assert!(prompt.contains("Volkswagen"));
        assert!(prompt.contains("chevy"));
        assert!(prompt.contains("GLI"));
        assert!(prompt.contains("GTI"));
        assert!(prompt.contains("A Jetta GLI is a Jetta"));
    }

    /// The behavioural half of the same bug: with one plausible vehicle the agent asked for
    /// confirmation instead of answering.
    #[test]
    fn the_car_agent_answers_rather_than_confirming_when_one_vehicle_matches() {
        let prompt = car_prompt();

        assert!(prompt.contains("Exactly one plausible vehicle"));
        assert!(prompt.contains("Do NOT ask the user to confirm"));
        assert!(prompt.contains("never conclude a vehicle is unregistered"));
    }

    /// The resolution rules have to describe the roster line the context provider actually emits,
    /// or the model is told to match against parts that are not there.
    #[test]
    fn the_resolution_rules_describe_the_roster_shape_the_context_really_renders() {
        assert!(car_prompt().contains(context::VEHICLE_ROSTER_SHAPE));
    }

    /// R1: a deliberate, user-visible narrowing. Budget Helper losing the maintenance tools only
    /// reads as routing rather than regression because it now says where to go instead.
    #[test]
    fn budget_helper_no_longer_carries_the_maintenance_tools_and_redirects_instead() {
        let prompt = budget_prompt();

        assert!(!prompt.contains("query_maintenance_status"));
        assert!(!prompt.contains("query_maintenance_history"));
        assert!(!prompt.contains("engine_oil_filter"));
        assert!(prompt.contains("Vehicle maintenance is handled by the Car Maintenance agent"));
        assert!(prompt.contains("do not guess"));
    }

    /// Each agent reads only the data it can act on: the registry decides this, so the assertion
    /// is against the specs rather than against rendered prose.
    #[test]
    fn the_two_chat_agents_hold_disjoint_tools_and_different_context() {
        let budget = agents::spec("budget-helper").expect("spec");
        let car = agents::spec("car-maintenance").expect("spec");

        assert!(budget.tools.iter().all(|tool| !car.tools.contains(tool)));
        assert!(!car
            .context
            .contains(&crate::ai::context::ContextProviderId::BudgetCategories));
        assert!(!budget
            .context
            .contains(&crate::ai::context::ContextProviderId::VehicleRoster));
        assert!(car
            .context
            .contains(&crate::ai::context::ContextProviderId::VehicleRoster));
        assert!(car.actions.is_empty());
    }

    #[test]
    fn the_car_agent_refuses_an_expense_query_it_was_never_granted() {
        let car = agents::spec("car-maintenance").expect("spec");

        assert!(matches!(
            parse_model_block(EXPENSE_TOOL_CALL, car.tools),
            Some(ModelBlock::ToolNotAllowed(_))
        ));
    }

    fn budget_prompt() -> String {
        build_system_prompt(
            "budget-helper",
            "2026-08-25",
            "Budget Groups:\n  - Needs\n",
            None,
        )
        .expect("budget-helper is a chat agent")
        .joined()
    }

    /* The prompt contract for the category card. The model was already emitting
     * `create_budget_category` before the prompt named it, so these pin the shape the backend
     * now accepts rather than the shape it guessed. */

    #[test]
    fn budget_helper_prompt_advertises_the_category_action() {
        let prompt = budget_prompt();

        assert!(prompt.contains("create_budget_category"));
    }

    /// Both names are required server-side, so the prompt has to ask for both or every card is
    /// a validation failure the user sees as a dead button.
    #[test]
    fn budget_helper_prompt_requires_both_names_for_a_category_card() {
        let prompt = budget_prompt();

        assert!(prompt.contains("category_name"));
        assert!(prompt.contains("group_name"));
    }

    /// The optional target and its placeholder: without this the model either omits a required
    /// field or invents a figure the user never approved.
    #[test]
    fn budget_helper_prompt_states_the_target_is_optional_with_a_one_dollar_default() {
        let prompt = budget_prompt();

        assert!(prompt.contains("target_cents"));
        assert!(prompt.contains("optional"));
        assert!(prompt.contains("$1.00"));
    }

    /// A group is never auto-created, so an undeterminable group must become a question rather
    /// than a guessed name the resolver will refuse.
    #[test]
    fn budget_helper_prompt_tells_the_model_to_ask_when_the_group_is_unclear() {
        let prompt = budget_prompt();

        assert!(prompt.contains("ASK instead of guessing"));
        assert!(prompt.contains("no way to create a group"));
    }

    /// Only the first fence is ever rendered, so a multi-fence response silently drops writes
    /// the user believes they approved.
    #[test]
    fn budget_helper_prompt_permits_at_most_one_action_fence() {
        let prompt = budget_prompt();

        assert!(prompt.contains("AT MOST ONE"));
        assert!(prompt.contains("never list several top-level actions inside one fence"));
    }

    /// Now that `batch_actions` covers every action type, narrowing to one-at-a-time only
    /// applies before the user has named the full list — this pins that fallback still exists.
    #[test]
    fn budget_helper_prompt_still_narrows_to_one_action_before_the_full_list_is_known() {
        let prompt = budget_prompt();

        assert!(prompt.contains("has NOT yet told you every item"));
        assert!(prompt.contains("propose it as one `batch_actions` card"));
    }

    /// The recorded failure and cancellation lines are only useful if the prompt says to read
    /// them instead of resending.
    #[test]
    fn budget_helper_prompt_tells_the_model_not_to_resend_a_failed_or_cancelled_card() {
        let prompt = budget_prompt();

        assert!(prompt.contains("did not complete"));
        assert!(prompt.contains("cancelled"));
        assert!(prompt.contains("do NOT re-send the same card"));
    }

    /// The ```action fence for one action_type, so an assertion about what a card omits cannot be
    /// satisfied by the same token appearing in the surrounding prose or in another example.
    fn action_example(prompt: &str, action_type: &str) -> String {
        let needle = format!("\"action_type\": \"{}\"", action_type);
        prompt
            .split("```action")
            .find(|block| block.contains(&needle))
            .map(|block| {
                block
                    .split_once("```")
                    .map(|(fence, _)| fence.to_string())
                    .unwrap_or_else(|| block.to_string())
            })
            .unwrap_or_else(|| panic!("no action example for {action_type}"))
    }

    #[test]
    fn the_prompt_carries_an_action_example_for_creating_a_category() {
        let example = action_example(&budget_prompt(), "create_budget_category");

        assert!(example.contains("\"action\": true"));
        assert!(example.contains("\"label\": \"Add Budget Category\""));
    }

    /// The three details the user reads before approving. Without the group on the card they are
    /// confirming a write whose destination they cannot see.
    #[test]
    fn the_category_example_shows_category_group_and_target_details() {
        let example = action_example(&budget_prompt(), "create_budget_category");

        assert!(example.contains("{ \"field\": \"Category\", \"value\": \"House\" }"));
        assert!(example.contains("{ \"field\": \"Group\", \"value\": \"Needs\" }"));
        assert!(example.contains("{ \"field\": \"Target\", \"value\": \"$1.00 (placeholder)\" }"));
    }

    /// The visible placeholder wording, pinned separately: a card that shows a bare "$1.00" reads
    /// as a figure the user chose rather than one the backend supplied.
    #[test]
    fn the_category_example_labels_the_default_target_as_a_placeholder() {
        let example = action_example(&budget_prompt(), "create_budget_category");

        assert!(example.contains("$1.00 (placeholder)"));
    }

    #[test]
    fn the_category_example_params_carry_both_required_names() {
        let example = action_example(&budget_prompt(), "create_budget_category");
        let (_, params) = example
            .split_once("\"params\"")
            .expect("the example has a params object");

        assert!(params.contains("\"category_name\": \"House\""));
        assert!(params.contains("\"group_name\": \"Needs\""));
    }

    /// The example must actually exercise the documented default: a `target_cents` here would
    /// demonstrate the opposite of the omission the surrounding text describes.
    #[test]
    fn the_category_example_omits_the_optional_target() {
        let example = action_example(&budget_prompt(), "create_budget_category");

        assert!(!example.contains("target_cents"), "{example}");
    }

    /// The example is one fence among the prompt's examples, and adding it must not have loosened
    /// the one-action rule or displaced the expense example the other actions are modelled on.
    #[test]
    fn adding_the_category_example_leaves_the_expense_example_and_one_action_rule_intact() {
        let prompt = budget_prompt();
        let expense = action_example(&prompt, "create_expense");

        assert!(expense.contains("\"merchant\": \"Costco\""));
        assert!(expense.contains("\"amount_cents\": 4500"));
        assert!(expense.contains("\"category_name\": \"Groceries\""));
        assert!(expense.contains("\"date\": \"2026-03-14\""));

        assert!(prompt.contains("AT MOST ONE"));
        assert!(prompt.contains("never list several top-level actions inside one fence"));
    }

    /// Exactly three worked examples (expense, single category, batch actions). Counted as
    /// fence OPENINGS — the one-action rule mentions ```action inline as prose, and counting
    /// that too would make this assert the wrong number.
    #[test]
    fn the_prompt_carries_exactly_three_action_examples() {
        assert_eq!(budget_prompt().matches("```action\n").count(), 3);
    }

    /// The generic batch action the fix adds: without it, a confirmed multi-item request (of
    /// any action type, not just categories) still goes through one card at a time.
    #[test]
    fn budget_helper_prompt_advertises_the_generic_batch_action() {
        let prompt = budget_prompt();

        assert!(prompt.contains("batch_actions"));
        assert!(prompt.contains("\"actions\""));
        assert!(prompt.contains("ANY action type"));
    }

    #[test]
    fn the_batch_example_carries_an_array_of_action_items() {
        let example = action_example(&budget_prompt(), "batch_actions");
        let (_, params) = example
            .split_once("\"params\"")
            .expect("the example has a params object");

        assert!(params.contains("\"category_name\": \"House Related\""));
        assert!(params.contains("\"category_name\": \"Car\""));
        assert!(params.contains("\"category_name\": \"Other\""));
        assert!(params.contains("\"action_type\": \"create_budget_category\""));
    }

    /// The prompt must tell the model to prefer the batch action over one-at-a-time cards once
    /// the user has already named every item — this is the behaviour the fix targets, and it
    /// must apply regardless of which action type(s) are involved.
    #[test]
    fn budget_helper_prompt_tells_the_model_to_batch_a_confirmed_multi_item_request() {
        let prompt = budget_prompt();

        assert!(prompt.contains("do not propose them one card at a time"));
        assert!(
            prompt.contains("no matter how many items there are or what type of action they are")
        );
    }

    /// Ids are guessable and stale; the backend ignores them, and the prompt must not invite one.
    ///
    /// Phrased without naming any id field on purpose — the sibling test below asserts no id
    /// token appears anywhere in the prompt, and spelling one out here would both break that
    /// guard and hand the model the very field name to try.
    #[test]
    fn budget_helper_prompt_forbids_sending_any_id_for_a_category_card() {
        let prompt = budget_prompt();

        assert!(prompt.contains("Never send an id of any kind"));
        assert!(prompt.contains("names are the only reference"));
    }

    #[test]
    fn budget_helper_prompt_advertises_no_category_id_parameter() {
        let prompt =
            build_system_prompt("budget-helper", "2026-08-25", "Budget Categories:\n", None)
                .expect("budget-helper is a chat agent")
                .joined();

        assert!(!prompt.contains("category_id"));
        assert!(!prompt.contains("budget_category_id"));
    }

    /// `build_turn` is the bridge between the conversation history's stored
    /// `ConversationRole` and the port's role union. A mis-mapped assistant turn
    /// would silently attribute the model's own words to the user.
    #[test]
    fn build_turn_maps_the_user_role() {
        let turn = build_turn(ConversationRole::User, "how is my budget?");

        assert_eq!(turn.role, AiRole::User);
        assert_eq!(turn.text, "how is my budget?");
    }

    #[test]
    fn build_turn_maps_the_assistant_role() {
        let turn = build_turn(ConversationRole::Assistant, "it looks fine");

        assert_eq!(turn.role, AiRole::Assistant);
        assert_eq!(turn.text, "it looks fine");
    }

    #[test]
    fn build_turn_preserves_text_exactly_including_empty_and_multiline() {
        assert_eq!(build_turn(ConversationRole::User, "").text, "");
        assert_eq!(
            build_turn(ConversationRole::Assistant, "line one\n\nline two").text,
            "line one\n\nline two"
        );
        // Tool-call and action payloads travel as ordinary turn text.
        let fenced = "```tool_call\n{\"tool\":\"query_expenses\"}\n```";
        assert_eq!(build_turn(ConversationRole::User, fenced).text, fenced);
    }

    /// Round-trips the full history shape `commands/chat.rs` builds, so an inverted
    /// mapping cannot pass by being symmetric.
    #[test]
    fn build_turn_round_trips_an_alternating_history_in_order() {
        let history = [
            (ConversationRole::User, "first"),
            (ConversationRole::Assistant, "second"),
            (ConversationRole::User, "third"),
        ];

        let turns: Vec<AiTurn> = history
            .into_iter()
            .map(|(role, text)| build_turn(role, text))
            .collect();

        assert_eq!(
            turns.iter().map(|turn| turn.role).collect::<Vec<_>>(),
            vec![AiRole::User, AiRole::Assistant, AiRole::User]
        );
        assert_eq!(
            turns
                .iter()
                .map(|turn| turn.text.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "second", "third"]
        );
    }

    #[test]
    fn parse_tool_call_reads_a_name_only_query_payload() {
        let response = "```tool_call\n{\"tool\":\"query_expenses\",\"params\":{\"category_name\":\"Vacation\"}}\n```";

        let call = parse_tool_call(response).expect("tool call should parse");

        assert_eq!(call.tool, "query_expenses");
        assert_eq!(call.params["category_name"], "Vacation");
    }
}
