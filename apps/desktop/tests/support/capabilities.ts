import type { Page } from "@playwright/test";

/**
 * Makes a capability-gated surface render its content in a spec whose own `__TAURI_INTERNALS__`
 * mock knows nothing about plans: a cloud-linked, signed-in profile holding a verified,
 * established entitlement of `tier` that carries `capabilities`.
 *
 * The surface is gated on that capability, and the entitlement is only read for a
 * signed-in cloud profile, so all three answers have to change together. Everything else falls
 * through to the spec's own mock, which is why this wraps `invoke` instead of replacing it. It
 * installs a setter on `__TAURI_INTERNALS__`, so the order relative to the spec's own init script
 * does not matter. Call it for every spec that opens a gated surface.
 */
export async function grantCapabilities(
  page: Page,
  options: { capabilities: readonly string[]; tier: string; standalone?: boolean },
): Promise<void> {
  const { capabilities, tier, standalone = false } = options;

  await page.addInitScript(({ capabilities, tier, standalone: bare }: { capabilities: string[]; tier: string; standalone: boolean }) => {
    type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    type Internals = { invoke: Invoke } & Record<string, unknown>;
    const w = window as unknown as { __TAURI_INTERNALS__?: Internals };

    const wrap = (internals: Internals): Internals => {
      const original = internals.invoke.bind(internals);
      return {
        ...internals,
        invoke: async (cmd, args) => {
          if (cmd === "get_billing_entitlement") {
            return { established: true, tier, capabilities };
          }
          if (cmd === "get_auth_session") {
            return { status: "LoggedIn", email: "insights@example.com", name: null };
          }
          if (cmd === "get_active_profile") {
            const own = (await original(cmd, args).catch(() => null)) as {
              dataset_id?: string;
              kind?: unknown;
              label?: string;
            } | null;
            return {
              dataset_id: own?.dataset_id ?? "insights-cloud",
              kind: own === null || own.kind === "local" || own.kind === undefined ? "cloud-linked" : own.kind,
              label: own?.label ?? "insights@example.com",
              is_signed_in: true,
            };
          }
          return original(cmd, args);
        },
      };
    };

    // A spec with no IPC mock at all (the navigation spec) gets the smallest one that lets the
    // shell load: plugin calls answer null and every other command is refused, as it is today.
    if (bare && w.__TAURI_INTERNALS__ === undefined) {
      (window as unknown as Record<string, unknown>).__TAURI_EVENT_PLUGIN_INTERNALS__ = {
        unregisterListener: () => {},
      };
      w.__TAURI_INTERNALS__ = {
        transformCallback: () => 1,
        invoke: (cmd: string) =>
          cmd.startsWith("plugin:") ? Promise.resolve(null) : Promise.reject(`Unknown command: ${cmd}`),
      };
    }

    const existing = w.__TAURI_INTERNALS__;
    let current: Internals | undefined;
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      configurable: true,
      get: () => current,
      set: (value: Internals) => {
        current = wrap(value);
      },
    });
    if (existing !== undefined) current = wrap(existing);
  }, { capabilities: [...capabilities], tier, standalone });
}
