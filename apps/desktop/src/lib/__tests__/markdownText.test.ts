import { describe, expect, it } from "vitest";
import { markdownToPlainText } from "@/lib/markdownText";

describe("markdownToPlainText", () => {
  it("drops emphasis and code markers but keeps the figures and the approximate sign", () => {
    expect(markdownToPlainText("You spent **$125.50** on `dining`, about ~$430 in all.")).toBe(
      "You spent $125.50 on dining, about ~$430 in all."
    );
  });

  it("keeps a link's text and a list item's words", () => {
    expect(markdownToPlainText("- see [the budget](https://x.test)\n2. next")).toBe(
      "see the budget\nnext"
    );
  });

  it("reads a table as its cells, without the pipes or the divider row", () => {
    const text = markdownToPlainText("| Date | Amount |\n|---|---|\n| Nov 1 | $5.00 |");
    expect(text).not.toContain("|");
    expect(text).not.toContain("---");
    expect(text).toContain("Nov 1");
    expect(text).toContain("$5.00");
  });
});
