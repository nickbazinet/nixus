import { test, expect, type Page } from "@playwright/test";

async function setupTauriMock(page: Page) {
  await page.addInitScript(() => {
    type EventCallback = (event: { event: string; payload: unknown; id: number }) => void;
    const eventListeners: Record<string, EventCallback[]> = {};
    const callbacks: Record<number, EventCallback> = {};
    let nextCallbackId = 1;

    function emitEvent(event: string, payload: unknown) {
      const cbs = eventListeners[event] ?? [];
      for (const cb of cbs) cb({ event, payload, id: Math.random() });
    }

    // Control mock response type
    let nextResponseType:
      | "query"
      | "action"
      | "tool_call"
      | "tool_call_category_name"
      | "tool_call_vacation_after_stale_id"
      | "tool_call_no_results" = "query";
    (window as unknown as Record<string, unknown>).__MOCK_SET_RESPONSE__ = (type: string) => {
      nextResponseType = type as typeof nextResponseType;
    };

    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {
      invoke: (cmd: string, args: Record<string, unknown>) => {
        if (cmd === "plugin:event|listen") {
          const event = args.event as string;
          const handlerId = args.handler as number;
          if (!eventListeners[event]) eventListeners[event] = [];
          const cb = callbacks[handlerId];
          if (cb) eventListeners[event].push(cb);
          return Promise.resolve(handlerId);
        }
        // Every other plugin command resolves null on purpose: a truthy updater check makes
        // UpdateChecker render an always-open dialog that aria-hides the entire app.
        if (cmd.startsWith("plugin:")) return Promise.resolve(null);

        switch (cmd) {
          // Always mounted: the account menu reads the capability answer on load, so a spec
          // whose mock omits this falls through to the Unknown-command rejection and renders
          // the shell in its error state (D11). The default makes no claim at all.
          case "get_billing_entitlement":
            return Promise.resolve({ established: false, tier: null, capabilities: [] });

          case "check_picker_gate":
            return Promise.resolve({ needs_picker: false });
          // Story 36.9: the household switcher is mounted on every screen and asks on load.
          case "household_status":
            return Promise.resolve({ household_id: null, household_name: null, member_status: null, dataset_id: null, read_only: false, eligible: false, sync_ready: false });

          case "send_chat_message": {
            if (nextResponseType === "tool_call") {
              // Simulate tool call flow:
              // 1. Stream tool_call block
              const toolCallJson = '```tool_call\n' + JSON.stringify({
                tool: "query_expenses",
                params: { limit: 1, sort: "date_desc" },
              }) + '\n```';

              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: toolCallJson, done: false });
              }, 50);
              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: "", done: true });
              }, 100);

              // 2. Emit tool-executing event
              setTimeout(() => {
                emitEvent("chat:tool-executing", "query_expenses");
              }, 200);

              // 3. Stream final answer with table
              const finalResponse =
                'Your most recent expense was $45.00 at Costco on 2026-03-20 in the Groceries category.\n\n' +
                '| Date | Merchant | Amount | Category |\n' +
                '|------|----------|--------|----------|\n' +
                '| 2026-03-20 | Costco | $45.00 | Groceries |\n';

              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: finalResponse, done: false });
              }, 800);
              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: "", done: true });
              }, 850);
            } else if (nextResponseType === "tool_call_category_name") {
              const toolCallJson = '```tool_call\n' + JSON.stringify({
                tool: "query_expenses",
                params: {
                  category_name: "Groceries",
                  date_from: "2025-12-24",
                  date_to: "2026-03-24",
                  sort: "date_desc",
                },
              }) + '\n```';

              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: toolCallJson, done: false });
              }, 50);
              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: "", done: true });
              }, 100);

              setTimeout(() => {
                emitEvent("chat:tool-executing", "query_expenses");
              }, 200);

              const finalResponse =
                'You spent $70.00 in Groceries over the past three months.\n\n' +
                '| Date | Merchant | Amount | Category |\n' +
                '|------|----------|--------|----------|\n' +
                '| 2026-03-20 | Costco | $45.00 | Groceries |\n' +
                '| 2026-01-08 | Loblaws | $25.00 | Groceries |\n';

              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: finalResponse, done: false });
              }, 800);
              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: "", done: true });
              }, 850);
            } else if (nextResponseType === "tool_call_vacation_after_stale_id") {
              const toolCallJson = '```tool_call\n' + JSON.stringify({
                tool: "query_expenses",
                params: {
                  category_name: "Vacation",
                  date_from: "2026-04-25",
                  date_to: "2026-08-25",
                  sort: "date_desc",
                },
              }) + '\n```';

              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: toolCallJson, done: false });
              }, 50);
              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: "", done: true });
              }, 100);

              setTimeout(() => {
                emitEvent("chat:tool-executing", "query_expenses");
              }, 200);

              const finalResponse =
                'You spent $770.00 in Vacation over the past four months.\n\n' +
                '| Date | Merchant | Amount | Category |\n' +
                '|------|----------|--------|----------|\n' +
                '| 2026-06-02 | Air Canada | $450.00 | Vacation |\n' +
                '| 2026-05-18 | Airbnb | $320.00 | Vacation |\n';

              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: finalResponse, done: false });
              }, 800);
              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: "", done: true });
              }, 850);
            } else if (nextResponseType === "tool_call_no_results") {
              const toolCallJson = '```tool_call\n' + JSON.stringify({
                tool: "query_expenses",
                params: { merchant: "Target" },
              }) + '\n```';

              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: toolCallJson, done: false });
              }, 30);
              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: "", done: true });
              }, 60);
              setTimeout(() => {
                emitEvent("chat:tool-executing", "query_expenses");
              }, 90);

              const finalResponse = "No expenses found matching your query for Target.";
              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: finalResponse, done: false });
              }, 120);
              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: "", done: true });
              }, 150);
            } else if (nextResponseType === "action") {
              const response = '```action\n' + JSON.stringify({
                action: true,
                action_type: "create_expense",
                display: {
                  label: "Add Expense",
                  details: [
                    { field: "Merchant", value: "Costco" },
                    { field: "Amount", value: "$45.00" },
                    { field: "Category", value: "Groceries" },
                  ],
                },
                params: { merchant: "Costco", amount_cents: 4500, category_name: "Groceries", date: "2026-03-15" },
              }) + '\n```';

              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: response, done: false });
              }, 50);
              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: "", done: true });
              }, 100);
            } else {
              // Money is plain text, never backticked: a figure must not land in a <code> run.
              const response = "You spent $125.50 on dining out this month across 5 transactions.";
              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: response, done: false });
              }, 50);
              setTimeout(() => {
                emitEvent("chat:response-chunk", { chunk: "", done: true });
              }, 100);
            }

            // Echo the conversation the turn belongs to; a hardcoded id silently reassigns
            // an existing conversation to a different one mid-test.
            return Promise.resolve({
              conversation_id: (args.conversation_id as number | null) ?? 1,
              user_message_id: 1,
            });
          }

          case "execute_chat_action":
            return Promise.resolve({ success: true, message: "Done. $45.00 expense added for Costco." });

          case "list_conversations":
            return Promise.resolve([]);

          case "get_chat_messages":
            // Conversation 7 replays a prior turn that leaked Cloud's numeric category id,
            // so a later named query must not be able to source rows from it.
            if (args.conversation_id === 7) {
              return Promise.resolve([
                { role: "user", content: "How much did I spend on Cloud last month?" },
                {
                  role: "assistant",
                  content:
                    "You spent $12.00 in Cloud (category 12) last month.\n\n" +
                    "| Date | Merchant | Amount | Category |\n" +
                    "|------|----------|--------|----------|\n" +
                    "| 2026-07-11 | AWS | $12.00 | Cloud |\n",
                },
              ]);
            }
            return Promise.resolve([]);

          case "get_db_status":
            return Promise.resolve({ db_path: "mock.db", wal_mode: true, schema_version: 9, migrations_applied: 9 });

          // The sync status indicator is mounted in the app shell on every screen, so this read
          // must be answered even where the surface under test has nothing to do with sync (see
          // project-context.md, Testing). `unlinked` renders no indicator, so no surface changes.
          case "sync_status":
            return Promise.resolve({
              state: "unlinked",
              dataset_id: "default",
              enabled: false,
              paused: false,
              last_sync_ms: null,
              error_code: null,
              recoverable: true,
              prompt: null,
            });
          // The account trigger is mounted on every screen, so this read must be answered even where
          // the surface under test has nothing to do with an account (see project-context.md, Testing).
          case "get_user_avatar":
            return Promise.resolve(null);
          default:
            return Promise.resolve(null);
        }
      },
      transformCallback: (callback: EventCallback) => {
        const id = nextCallbackId++;
        callbacks[id] = callback;
        return id;
      },
      unregisterCallback: () => {},
      convertFileSrc: (path: string) => path,
    };

    (window as unknown as Record<string, unknown>).__TAURI_EVENT_PLUGIN_INTERNALS__ = {
      unregisterListener: () => {},
    };
  });
}

test.describe("AI Chat Expense Query Tool", () => {
  test.beforeEach(async ({ page }) => {
    await setupTauriMock(page);
    await page.goto("/chat");
  });

  test("tool_call block shows searching indicator then final answer", async ({ page }) => {
    await page.evaluate(() => {
      ((window as unknown as Record<string, unknown>).__MOCK_SET_RESPONSE__ as (t: string) => void)("tool_call");
    });

    await page.getByTestId("chat-input").fill("When was my last expense?");
    await page.getByTestId("chat-input").press("Enter");

    // Should show the searching indicator
    await expect(page.getByTestId("tool-searching-indicator")).toBeVisible({ timeout: 5000 });
    await expect(page.getByTestId("tool-searching-indicator")).toContainText("Searching your expenses");

    // Should eventually show the final answer with expense data
    const aiMsg = page.getByTestId("chat-message-assistant");
    await expect(aiMsg).toContainText("$45.00", { timeout: 5000 });
    await expect(aiMsg).toContainText("Costco", { timeout: 5000 });
    await expect(aiMsg).toContainText("2026-03-20", { timeout: 5000 });
  });

  test("tool results render as a table", async ({ page }) => {
    await page.evaluate(() => {
      ((window as unknown as Record<string, unknown>).__MOCK_SET_RESPONSE__ as (t: string) => void)("tool_call");
    });

    await page.getByTestId("chat-input").fill("Show me my last expense");
    await page.getByTestId("chat-input").press("Enter");

    // Wait for final answer — use first() since trailing newlines may produce empty table matches
    await expect(page.getByTestId("chat-table").first()).toBeVisible({ timeout: 5000 });
    await expect(page.getByTestId("chat-table").first()).toContainText("Costco");
    await expect(page.getByTestId("chat-table").first()).toContainText("$45.00");
  });

  test("category-name plus date-range tool call shows searching indicator then table", async ({ page }) => {
    await page.evaluate(() => {
      ((window as unknown as Record<string, unknown>).__MOCK_SET_RESPONSE__ as (t: string) => void)("tool_call_category_name");
    });

    await page.getByTestId("chat-input").fill("Give me all expenses for Groceries for the past 3 months");
    await page.getByTestId("chat-input").press("Enter");

    await expect(page.getByTestId("tool-searching-indicator")).toBeVisible({ timeout: 5000 });
    await expect(page.getByTestId("tool-searching-indicator")).toContainText("Searching your expenses");

    const table = page.getByTestId("chat-table").first();
    await expect(table).toBeVisible({ timeout: 5000 });
    await expect(table).toContainText("Costco");
    await expect(table).toContainText("Loblaws");
    await expect(table).toContainText("$45.00");
    await expect(page.getByTestId("chat-message-assistant")).toContainText("Groceries");
    await expect(page.getByTestId("tool-searching-indicator")).not.toBeVisible();
  });

  test("named Vacation query after a turn that leaked a numeric category id renders only Vacation rows", async ({
    page,
  }) => {
    await page.goto("/chat?conversation=7");

    const staleAnswer = page.getByTestId("chat-message-assistant").first();
    await expect(staleAnswer).toContainText("category 12", { timeout: 5000 });

    await page.evaluate(() => {
      ((window as unknown as Record<string, unknown>).__MOCK_SET_RESPONSE__ as (t: string) => void)(
        "tool_call_vacation_after_stale_id"
      );
    });

    await page.getByTestId("chat-input").fill("Give me all Vacation expenses for the past 4 months");
    await page.getByTestId("chat-input").press("Enter");

    await expect(page.getByTestId("tool-searching-indicator")).toBeVisible({ timeout: 5000 });

    const answerTable = page.getByTestId("chat-table").last();
    await expect(answerTable).toContainText("Air Canada", { timeout: 5000 });
    await expect(answerTable).toContainText("Airbnb");
    await expect(answerTable).toContainText("Vacation");
    await expect(answerTable).not.toContainText("Cloud");
    await expect(answerTable).not.toContainText("AWS");

    // Persisted history is untouched: the earlier leaked id is still displayed.
    await expect(staleAnswer).toContainText("category 12");
  });

  test("no results query shows appropriate message", async ({ page }) => {
    await page.evaluate(() => {
      ((window as unknown as Record<string, unknown>).__MOCK_SET_RESPONSE__ as (t: string) => void)("tool_call_no_results");
    });

    await page.getByTestId("chat-input").fill("Show me expenses at Target");
    await page.getByTestId("chat-input").press("Enter");

    const aiMsg = page.getByTestId("chat-message-assistant");
    await expect(aiMsg).toContainText("No expenses found", { timeout: 5000 });
  });

  test("non-tool-call messages still work normally", async ({ page }) => {
    // Default mock returns a plain query response
    await page.getByTestId("chat-input").fill("What's my budget status?");
    await page.getByTestId("chat-input").press("Enter");

    const aiMsg = page.getByTestId("chat-message-assistant");
    await expect(aiMsg).toContainText("$125.50", { timeout: 5000 });
    // Should not show searching indicator
    await expect(page.getByTestId("tool-searching-indicator")).not.toBeVisible();
  });

  test("action blocks still work with tool call support", async ({ page }) => {
    await page.evaluate(() => {
      ((window as unknown as Record<string, unknown>).__MOCK_SET_RESPONSE__ as (t: string) => void)("action");
    });

    await page.getByTestId("chat-input").fill("Add $45 expense at Costco");
    await page.getByTestId("chat-input").press("Enter");

    await expect(page.getByTestId("action-confirmation-card")).toBeVisible({ timeout: 5000 });
    await expect(page.getByTestId("action-confirmation-card")).toContainText("Add Expense");
  });
});
