import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { CHAT_ACTION_TYPES } from "@/lib/chatActions";
import enLocale from "../en.json";
import frLocale from "../fr.json";

const en = enLocale as Record<string, string>;
const fr = frLocale as Record<string, string>;

/** The fields a card can show, read from the Rust enum that defines them, so a new one cannot ship unworded. */
function previewFields(): string[] {
  const source = readFileSync(
    resolve(__dirname, "../../../src-tauri/src/ai/action_preview.rs"),
    "utf8"
  );
  const body = source.match(/pub enum PreviewField \{([\s\S]*?)\n\}/)?.[1] ?? "";
  return body
    .split("\n")
    .map((line) => line.trim().replace(/,$/, ""))
    .filter((line) => /^[A-Z][A-Za-z]+$/.test(line))
    .map((name) => name.replace(/([a-z])([A-Z])/g, "$1_$2").toLowerCase());
}

const REQUIRED = [
  "chat.action.confirm",
  "chat.action.stale",
  "chat.action.batchTitle_one",
  "chat.action.batchTitle_other",
  "chat.actionOutcome.failed",
  "chat.tool.error",
  "chat.lookupLimitReached",
  ...CHAT_ACTION_TYPES.filter((type) => type !== "propose_home_surface_change").map(
    (type) => `chat.action.type.${type}`
  ),
  ...previewFields().map((field) => `chat.action.field.${field}`),
];

describe("proposal card copy", () => {
  it("reads the preview fields from the Rust enum", () => {
    expect(previewFields()).toContain("merchant");
    expect(previewFields()).toContain("target_placeholder");
  });

  it.each(REQUIRED)("words %s in English and French", (key) => {
    expect(en[key], `en ${key}`).toBeTruthy();
    expect(fr[key], `fr ${key}`).toBeTruthy();
    expect(fr[key]).not.toBe(key);
  });
});
