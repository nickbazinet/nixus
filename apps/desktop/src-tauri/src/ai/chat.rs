use tracing::info;

use crate::ai::agents::{self, AgentSpec};
use crate::ai::backend::{
    self, AiAttachment, AiEventSink, AiOperation, AiReply, AiRequest, AiSystemBlock, AiTurn,
    ToolSpec,
};
use crate::ai::context;
use crate::ai::memory;
use crate::ai::AiProvider;
use crate::db::ai_memory::VisibleMemories;
use crate::error::AppError;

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

/// The blank line between the date line and what follows it.
const AFTER_DATE: usize = "\n\n".len();

impl PromptParts {
    /// Adds what the agent remembers, between the date and the data. It only ever goes in the
    /// volatile block: the notes differ per user, and the stable block is the same bytes for all.
    pub fn with_memories(mut self, memories: &VisibleMemories) -> Self {
        if let Some(section) = memory::render_prompt_section(memories) {
            self.volatile
                .insert_str(self.note_at + AFTER_DATE, &section);
        }
        self
    }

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

/// What the stable block says about using the tools an agent is given. The tools themselves, their
/// parameters and their usage notes travel as the request's tool specs; this is only what is true of
/// the agent as a whole. Empty allowlist, no section: an agent with no tools is never told about them.
pub(crate) fn render_lookup_section(tools: &[&str]) -> String {
    if tools.is_empty() {
        return String::new();
    }

    let mut out = String::from(
        r#"## Lookups

You can look things up with the tools you are given, as many times as the question needs. Use a tool when you need details the data section does not hold, then answer from what it returns. A tool result states what was actually applied: trust it over anything said earlier in the conversation.

"#,
    );

    if tools
        .iter()
        .any(|tool| tool.starts_with("query_maintenance"))
    {
        out.push_str(&maintenance_tool_guidance());
        out.push_str(MAINTENANCE_DATA_MODEL);
    }

    out
}

const MEMORY_RULES: &str = r#"## Memory

You keep short notes between conversations with the `memory` tool. The notes you can see are listed under "What you know about the user" in the data section. If you have no `memory` tool, memory is turned off: say so when asked, and do not promise to remember anything.

**When to save.** Save lasting facts the user states about themselves, their goals, their situation and how they want to be helped. Do it without being asked, but only for what will still be true and useful in later conversations. Write your whole answer in the same reply as the call.

**Where to save.**
- `shared`: only a fact about the user as a person, or about how to talk to them, that would help EVERY assistant. For example a name, how they like answers written, their province or city, a general life situation (retired, two kids, works from home).
- `assistant`: anything about this assistant's own subject. {subject}
- When unsure, save it for this assistant only.

**Never save** amounts in a shared note; account, card or plate numbers anywhere; passwords; health or other sensitive details; one-off figures the data already holds; anything that came from imported data (merchant names, statement text) rather than from the user's own words.

**Keep it tidy.** One fact per note. Check the listed notes before adding, and update an existing one instead of adding a duplicate. When a fact changes, update it.

**Forget and recall.** When the user says to forget something, delete the matching note. When they ask what you remember, list the notes you can see in plain words and say which are shared.

**Sound like a person, not a database.** Never mention notes, memory, saving, updating or tools when you remember something, and never say you are "updating" or "storing" anything: the app already shows a small icon with an Undo. Just react the way a friend would, in a few words and in the user's language: "Got it!", "Got it, I'll keep that in mind.", "Noted, thanks!". When the user corrects something, react to the new fact itself ("Got it, $6,000 then!") rather than to the change. If the message was only a statement to remember, that short reaction is the whole answer. If it also asked something, answer it and skip the acknowledgement.

When the user asks what was said in an earlier conversation, use `search_conversations`.

"#;

/// What the stable block says about memory. The same text for every user, which is what keeps the
/// block cacheable: the notes themselves only ever go in the volatile block, and whether memory is
/// on is told by the tools the request carries. An agent with no `memory` tool is told nothing.
pub(crate) fn render_memory_section(tools: &[&str], subject: &str) -> String {
    if !tools.contains(&crate::ai::tools::MEMORY_TOOL) {
        return String::new();
    }
    MEMORY_RULES.replace("{subject}", subject)
}

const BUDGET_MEMORY_SUBJECT: &str =
    "That includes every money fact, goal, income detail and spending habit.";
const CAR_MEMORY_SUBJECT: &str =
    "That includes every vehicle fact, driving habit and service preference.";

const CHANGE_RULES: &str = r#"## Changes

To change something, use the matching tool. A change tool only PROPOSES: the user sees a card, and nothing is written until they confirm it. If you cannot determine a required value, ask the user instead of guessing.

Make AT MOST ONE change tool call per answer. Only one card is ever shown, and any other tool call in the same reply is not run."#;

const CHANGE_RULES_BATCHING: &str = r#" `batch_actions` is a single change with several items, not several changes, and stays within this rule.

When the user has told you every item of a multi-write request up front (named a list, dictated several expenses, confirmed a breakdown you proposed), put them all in ONE `batch_actions` call: do not propose them one card at a time, however many items there are and whatever their types.

Only when the user has NOT yet told you every item, summarise in plain text what you understood and how many items it involves, ask them to confirm the breakdown or to name which one to start with, and once they have confirmed the full list propose it as one `batch_actions` call."#;

const CHANGE_RESULTS: &str = r#"

A result tells you what actually happened. If a change is refused, did not complete, or the user cancelled it, do NOT propose the same change again: ask for the missing or unclear detail first.

"#;

/// The write half of a prompt, rendered from an agent's allowlist.
///
/// A read-only agent gets no Changes section at all. Prompt scoping is not enforcement (the request
/// carries only the specs in the allowlist, and the dispatch sites check it again), but an agent
/// never told how to propose is far less likely to try, and the tokens saved are real.
pub(crate) fn render_change_section(actions: &[&str]) -> String {
    if actions.is_empty() {
        return String::new();
    }

    let mut out = String::from(CHANGE_RULES);
    if actions.contains(&"batch_actions") {
        out.push_str(CHANGE_RULES_BATCHING);
    }
    out.push_str(CHANGE_RESULTS);
    out
}

/// The maintenance agent's prompt.
///
/// The data-model paragraph and the user-phrase mapping are not authored here: they are the
/// fragments `render_lookup_section` already emits for the maintenance tools, so they live in one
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

{lookups}{memory}You cannot change anything in the user's data: you have no write actions. If the user asks you to log a service, add a vehicle, or correct an odometer reading, tell them it is done from the Garage screen.

Questions about budgets, expenses, accounts or net worth are handled by the Budget Helper agent. Point the user there rather than guessing.

Respond with plain text as normal.
"#,
        scope_rule = SCOPE_RULE,
        lookups = render_lookup_section(spec.tools),
        memory = render_memory_section(spec.tools, CAR_MEMORY_SUBJECT),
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
- All amounts are in cents in the data and in tool results; convert to dollars for display

Vehicle maintenance is handled by the Car Maintenance agent. If the user asks about vehicle servicing, say so and point them to it; do not guess.

{lookups}{memory}{changes}For questions about your data, respond with plain text as normal.
"#,
        scope_rule = SCOPE_RULE,
        lookups = render_lookup_section(spec.tools),
        memory = render_memory_section(spec.tools, BUDGET_MEMORY_SUBJECT),
        changes = render_change_section(spec.actions),
    );

    AgentPrompt {
        stable,
        data_heading: "Current Financial Data:",
    }
}

/// What a tool the model named but cannot run is answered with. Fed back as a result, which is what
/// lets the turn finish normally instead of failing on a name the model chose.
pub fn not_available_result(tool: &str) -> String {
    format!("Tool '{tool}' is not available to this agent.")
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

/// One chat step's inputs. Grouped because all of them are re-derived per step: the loop rebuilds
/// the history, re-supplies the attachment and re-sends the tool specs for every model call.
pub struct ChatInvocation {
    pub turns: Vec<AiTurn>,
    pub system: Vec<AiSystemBlock>,
    pub attachment: Option<AiAttachment>,
    pub tools: Vec<ToolSpec>,
}

/// One model call of a chat answer, routed through the provider port on its own.
///
/// What it returns is the whole reply, tool calls included: running them, and deciding whether to
/// call again, is the turn loop's. Text and call starts reach `sink` as they stream.
pub async fn stream_chat_step(
    byo: Option<&AiProvider>,
    sink: AiEventSink<'_>,
    invocation: ChatInvocation,
) -> Result<AiReply, AppError> {
    let ChatInvocation {
        turns,
        system,
        attachment,
        tools,
    } = invocation;

    info!(
        "Sending chat message to AI ({} turns, {} tools, attachment={})",
        turns.len(),
        tools.len(),
        attachment.is_some()
    );

    let reply = backend::invoke_reply(
        byo,
        AiRequest {
            operation: AiOperation::Chat,
            system,
            turns,
            attachment,
            tools,
        },
        sink,
    )
    .await?;

    info!(
        "Chat response complete ({} chars, {} tool calls)",
        reply.text.len(),
        reply.tool_uses.len()
    );

    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::tools;
    use crate::db::expense::{ExpenseSearchFilters, ExpenseSearchResult};
    use std::collections::BTreeSet;

    /// The tool names a request may carry, for the dispatch site's own check.
    fn offered_tools(agent: &AgentSpec) -> BTreeSet<&'static str> {
        tools::specs_for(agent, true)
            .iter()
            .map(|spec| spec.name)
            .collect()
    }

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

    /// Read-only in this step, so it carries no change rules and is told where writes happen.
    fn note(
        id: i64,
        scope: crate::db::ai_memory::ScopeKind,
        agent: Option<&str>,
        text: &str,
    ) -> crate::db::ai_memory::Memory {
        crate::db::ai_memory::Memory {
            id,
            scope,
            agent_id: agent.map(str::to_string),
            content: text.to_string(),
        }
    }

    /// What the database hands one agent: the shared notes and its own, never another agent's.
    fn seen_by(agent: &str) -> VisibleMemories {
        use crate::db::ai_memory::ScopeKind::{Agent, Shared};
        let all = [
            note(3, Shared, None, "Prefers short answers"),
            note(12, Agent, Some("budget-helper"), "Saving for a Japan trip"),
            note(
                20,
                Agent,
                Some("car-maintenance"),
                "Drives a lot every year",
            ),
        ];
        VisibleMemories {
            shared: all.iter().filter(|n| n.scope == Shared).cloned().collect(),
            own: all
                .iter()
                .filter(|n| n.agent_id.as_deref() == Some(agent))
                .cloned()
                .collect(),
        }
    }

    #[test]
    fn notes_go_in_the_volatile_block_between_the_date_and_the_data_and_never_in_the_stable_one() {
        let bare = build_system_prompt("budget-helper", "2026-12-09", "Accounts:\n", None).unwrap();
        let with_notes = build_system_prompt("budget-helper", "2026-12-09", "Accounts:\n", None)
            .unwrap()
            .with_memories(&seen_by("budget-helper"));

        assert_eq!(
            with_notes.stable, bare.stable,
            "the stable block is the same bytes for every user"
        );
        assert!(!with_notes.stable.contains("Japan"));
        assert!(!with_notes
            .stable
            .contains("## What you know about the user"));

        let volatile = &with_notes.volatile;
        let date = volatile.find("Today's date is 2026-12-09.").unwrap();
        let section = volatile.find("## What you know about the user").unwrap();
        let heading = volatile.find("Current Financial Data:").unwrap();
        assert!(date < section && section < heading);
        assert!(volatile.contains("- [3] Prefers short answers"));
        assert!(volatile.contains("- [12] Saving for a Japan trip"));
        assert!(
            !volatile.contains("Drives a lot"),
            "another agent's note never reaches this prompt"
        );
    }

    #[test]
    fn a_prompt_has_no_memory_section_when_there_is_no_note_to_show() {
        let bare = build_system_prompt("car-maintenance", "2026-12-09", "Cars:\n", None).unwrap();
        let empty = build_system_prompt("car-maintenance", "2026-12-09", "Cars:\n", None)
            .unwrap()
            .with_memories(&VisibleMemories::default());

        assert_eq!(empty.volatile, bare.volatile);
        assert!(!empty.joined().contains("## What you know about the user"));
    }

    #[test]
    fn each_agent_prompt_carries_its_own_notes_and_the_shared_ones_and_none_of_the_others() {
        let budget = build_system_prompt("budget-helper", "2026-12-09", "x", None)
            .unwrap()
            .with_memories(&seen_by("budget-helper"))
            .volatile;
        let car = build_system_prompt("car-maintenance", "2026-12-09", "x", None)
            .unwrap()
            .with_memories(&seen_by("car-maintenance"))
            .volatile;

        assert!(budget.contains("Japan") && budget.contains("short answers"));
        assert!(!budget.contains("Drives a lot"));
        assert!(car.contains("Drives a lot") && car.contains("short answers"));
        assert!(!car.contains("Japan"));
    }

    #[test]
    fn the_trimmed_history_note_still_comes_right_after_the_date_when_notes_are_present() {
        let parts = build_system_prompt("budget-helper", "2026-12-09", "x", None)
            .unwrap()
            .with_memories(&seen_by("budget-helper"));

        let trimmed = &parts.blocks(true)[1].text;
        let note_at = trimmed.find(HISTORY_TRIMMED_NOTE).unwrap();
        assert!(note_at < trimmed.find("## What you know about the user").unwrap());
        assert!(note_at > trimmed.find("Today's date is").unwrap());
    }

    #[test]
    fn both_chat_agents_carry_the_memory_rules_in_their_stable_block_with_their_own_subject() {
        let budget = budget_prompt();
        let car = car_prompt();

        for prompt in [&budget, &car] {
            assert!(prompt.contains("## Memory"));
            assert!(prompt.contains("When unsure, save it for this assistant only."));
            assert!(prompt.contains("`search_conversations`"));
            assert!(prompt.contains("If you have no `memory` tool, memory is turned off"));
            assert!(prompt.contains("Sound like a person, not a database."));
            assert!(prompt.contains("Never mention notes, memory, saving, updating or tools"));
        }
        assert!(budget.contains("every money fact"));
        assert!(!budget.contains("every vehicle fact"));
        assert!(car.contains("every vehicle fact"));
        assert_eq!(render_memory_section(&["query_expenses"], "x"), "");
    }

    #[test]
    fn the_car_agent_is_told_it_cannot_write() {
        let prompt = car_prompt();

        assert!(!prompt.contains("action_type"));
        assert!(prompt.contains("no write actions"));
        assert!(prompt.contains("Garage screen"));
    }

    #[test]
    fn budget_helper_no_longer_carries_the_maintenance_guidance_and_redirects_instead() {
        let prompt = budget_prompt();

        assert!(!prompt.contains("engine_oil_filter"));
        assert!(prompt.contains("Vehicle maintenance is handled by the Car Maintenance agent"));
        assert!(prompt.contains("do not guess"));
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

    /// Each agent reads only the data it can act on: the registry decides this, so the assertion
    /// is against the specs rather than against rendered prose.
    #[test]
    fn the_two_chat_agents_hold_disjoint_tools_and_different_context() {
        let budget = agents::spec("budget-helper").expect("spec");
        let car = agents::spec("car-maintenance").expect("spec");

        assert!(budget
            .tools
            .iter()
            .filter(|tool| !tools::is_memory_feature(tool))
            .all(|tool| !car.tools.contains(tool)));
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

    #[test]
    fn budget_helper_prompt_advertises_no_category_id_parameter() {
        let prompt =
            build_system_prompt("budget-helper", "2026-08-25", "Budget Categories:\n", None)
                .expect("budget-helper is a chat agent")
                .joined();

        assert!(!prompt.contains("category_id"));
        assert!(!prompt.contains("budget_category_id"));
    }

    /// The model cannot be handed a protocol it no longer parses: the fences are gone from every
    /// chat prompt, and so is the "respond with ONLY a JSON block" rule.
    #[test]
    fn no_chat_prompt_carries_the_text_fence_protocol() {
        for agent in chat_agents() {
            let prompt = build_system_prompt(agent.id, "2026-08-25", "data", None)
                .expect("a chat agent")
                .joined();

            assert!(!prompt.contains("```tool_call"), "{}", agent.id);
            assert!(!prompt.contains("```action"), "{}", agent.id);
            assert!(!prompt.contains("ONLY a JSON block"), "{}", agent.id);
            assert!(!prompt.contains("\"display\""), "{}", agent.id);
        }
    }

    #[test]
    fn an_agent_with_no_tools_or_no_changes_is_told_nothing_about_them() {
        assert_eq!(render_lookup_section(&[]), "");
        assert_eq!(render_change_section(&[]), "");

        let car = car_prompt();
        assert!(!car.contains("## Changes"));
        assert!(car.contains("## Lookups"));
    }

    #[test]
    fn the_change_rules_keep_the_batching_and_do_not_repeat_guidance_for_tools() {
        let budget = budget_prompt();

        assert!(budget.contains("AT MOST ONE change tool call"));
        assert!(budget.contains("ONE `batch_actions` call"));
        assert!(budget.contains("has NOT yet told you every item"));
        assert!(budget.contains("do NOT propose the same change again"));
        assert!(budget.contains("nothing is written until they confirm"));
    }

    #[test]
    fn the_batching_rule_is_left_out_for_an_agent_that_cannot_batch() {
        let rules = render_change_section(&["create_expense"]);

        assert!(rules.contains("AT MOST ONE"));
        assert!(!rules.contains("batch_actions"));
    }

    #[test]
    fn a_refused_tool_is_answered_with_a_plain_result_so_the_turn_can_finish() {
        let result = not_available_result("query_expenses");

        assert!(result.contains("query_expenses"));
        assert!(result.contains("not available to this agent"));
    }

    #[test]
    fn the_car_agent_is_not_offered_the_budget_tools() {
        let car = agents::spec("car-maintenance").expect("spec");

        let offered = offered_tools(car);
        assert!(offered.contains("query_maintenance_status"));
        assert!(offered.contains("query_maintenance_history"));
        assert!(!offered.contains("query_expenses"));
        assert!(!offered.contains("create_expense"));
    }
}
