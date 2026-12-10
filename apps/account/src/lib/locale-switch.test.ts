import { describe, expect, it } from "vitest";

import { switchLocalePath } from "./locale-switch";

describe("switchLocalePath", () => {
  it.each([
    ["/profile", "fr", "/fr/profile"],
    ["/billing", "fr", "/fr/billing"],
    ["/checkout/complete", "fr", "/fr/checkout/complete"],
    ["/", "fr", "/fr"],
    ["/fr/profile", "en", "/profile"],
    ["/fr/checkout/complete", "en", "/checkout/complete"],
    ["/fr", "en", "/"],
    ["/fr/", "en", "/"],
  ] as const)("%s -> %s is %s", (pathname, target, expected) => {
    expect(switchLocalePath(pathname, target)).toBe(expected);
  });

  it("leaves a path already in the target language alone", () => {
    expect(switchLocalePath("/fr/profile", "fr")).toBe("/fr/profile");
    expect(switchLocalePath("/profile", "en")).toBe("/profile");
  });

  it("does not treat a path that merely starts with fr as French", () => {
    expect(switchLocalePath("/frontier", "fr")).toBe("/fr/frontier");
  });
});
