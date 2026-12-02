#!/usr/bin/env python3
"""Stage story 38.1's hunks ALONE in three files another builder also holds uncommitted.

The working tree keeps BOTH sets of changes (so the compiler, vitest and the locale parity test
see the real files). The INDEX gets only 38.1's: each of 38.1's exact string replacements is
re-applied to `git show HEAD:<file>`, `diff -u` against the same HEAD content yields a patch whose
context is HEAD's, and `git apply --cached` stages it. The anchors below are identical in HEAD and
in the dirty tree and sit outside the other builder's hunks, which is the whole trick.

Reused from the recipe story 36.10 recorded in the ledger.
"""

from __future__ import annotations

import difflib
import json
import subprocess
import sys

SHARING_EN = {
    "household.shareWithHousehold": "Share with household",
    "household.shareHelper": "{{partner}} sees the name and balance",
    "household.shareHelperGeneric": "Your partner sees the name and balance",
    "household.sharedChip": "Shared with household",
    "household.whatYouShareTitle": "What you share",
    "household.whatYouShareHelp": "The personal accounts, debts and assets you've turned on. Your partner sees these, view-only.",
    "household.whatYouShareEmpty": "Nothing yet. Turn on \u201cShare with household\u201d on any account, debt or asset.",
}

SHARING_FR = {
    "household.shareWithHousehold": "Partager avec le m\u00e9nage",
    "household.shareHelper": "{{partner}} voit le nom et le solde",
    "household.shareHelperGeneric": "Votre partenaire voit le nom et le solde",
    "household.sharedChip": "Partag\u00e9 avec le m\u00e9nage",
    "household.whatYouShareTitle": "Ce que vous partagez",
    "household.whatYouShareHelp": "Les comptes, dettes et actifs personnels que vous avez activ\u00e9s. Votre partenaire les voit en lecture seule.",
    "household.whatYouShareEmpty": "Rien pour l\u2019instant. Activez \u00ab\u00a0Partager avec le m\u00e9nage\u00a0\u00bb sur un compte, une dette ou un actif.",
}

TEST_FILE = "apps/desktop/src/locales/__tests__/household-i18n.test.ts"

TEST_EDITS = [
    (
        "const ALL_KEYS = [...REQUIRED_KEYS, ...SETTINGS_KEYS] as const;",
        """/**
 * Story 38.1's copy: the per-item share control, the list chip, and the Settings card that says
 * what is currently shared (FR-17, UX-DR5, UX-DR7).
 */
const SHARING_KEYS = [
  "household.shareHelper",
  "household.shareHelperGeneric",
  "household.shareWithHousehold",
  "household.sharedChip",
  "household.whatYouShareEmpty",
  "household.whatYouShareHelp",
  "household.whatYouShareTitle",
] as const;

const ALL_KEYS = [...REQUIRED_KEYS, ...SETTINGS_KEYS, ...SHARING_KEYS] as const;""",
    ),
    (
        """    expect(en["settings.aboutLimitSingleUser"]).toMatch(/household/i);
    expect(fr["settings.aboutLimitSingleUser"]).toMatch(/ménage/i);
  });
});""",
        """    expect(en["settings.aboutLimitSingleUser"]).toMatch(/household/i);
    expect(fr["settings.aboutLimitSingleUser"]).toMatch(/ménage/i);
  });

  it("says exactly what a shared item discloses, in both locales", () => {
    // UX-DR7: the helper under the toggle is the whole informed-consent claim of FR-17. "The name
    // and the balance" is what the projection carries (HD-8), so the copy may not promise less.
    expect(en["household.shareHelper"]).toMatch(/name and balance/i);
    expect(en["household.shareHelperGeneric"]).toMatch(/name and balance/i);
    expect(fr["household.shareHelper"]).toMatch(/nom et le solde/i);
    expect(fr["household.shareHelperGeneric"]).toMatch(/nom et le solde/i);

    // The named form interpolates the partner; the fallback names nobody and must not leave the
    // placeholder on screen.
    for (const locale of [en, fr]) {
      expect(locale["household.shareHelper"]).toContain("{{partner}}");
      expect(locale["household.shareHelperGeneric"]).not.toContain("{{");
    }
  });

  it("labels the chip and the control as sharing, never as a status", () => {
    // The chip is a fact about visibility, so it reads "Shared with household" rather than a bare
    // adjective, and it is not the same string as the control that sets it.
    expect(en["household.sharedChip"]).toBe("Shared with household");
    expect(fr["household.sharedChip"]).toContain("ménage");
    for (const locale of [en, fr]) {
      expect(locale["household.sharedChip"]).not.toBe(
        locale["household.shareWithHousehold"],
      );
    }
  });

  it("tells a member the shared list is view-only for the partner", () => {
    // FR-18: the partner never edits what you share, and the Settings card is where that is said.
    expect(en["household.whatYouShareHelp"]).toMatch(/view-only/i);
    expect(fr["household.whatYouShareHelp"]).toMatch(/lecture seule/i);
    expect(en["household.whatYouShareEmpty"]).toMatch(/Share with household/);
    expect(fr["household.whatYouShareEmpty"]).toMatch(/Partager avec le ménage/);
  });
});""",
    ),
]


def head_text(path: str) -> str:
    return subprocess.run(
        ["git", "show", f"HEAD:{path}"], capture_output=True, text=True, check=True
    ).stdout


def with_sharing_keys(original: str, additions: dict[str, str]) -> str:
    lines = original.splitlines(keepends=True)
    last = max(i for i, line in enumerate(lines) if line.lstrip().startswith('"household.'))
    tail = lines[last].rstrip("\n")
    assert not tail.endswith(","), "the last household key is expected to end the object"
    lines[last] = tail + ",\n"
    block = "".join(
        "  %s: %s,\n" % (json.dumps(key, ensure_ascii=False), json.dumps(value, ensure_ascii=False))
        for key, value in additions.items()
    )
    lines.insert(last + 1, block.rstrip(",\n") + "\n")

    return "".join(lines)


def with_edits(original: str, edits: list[tuple[str, str]]) -> str:
    text = original
    for old, new in edits:
        assert text.count(old) == 1, f"anchor not unique or missing: {old[:60]!r}"
        text = text.replace(old, new)

    return text


def patch_for(path: str, before: str, after: str) -> str:
    return "".join(
        difflib.unified_diff(
            before.splitlines(keepends=True),
            after.splitlines(keepends=True),
            fromfile=f"a/{path}",
            tofile=f"b/{path}",
        )
    )


def main() -> int:
    targets = [
        ("apps/desktop/src/locales/en.json", lambda text: with_sharing_keys(text, SHARING_EN)),
        ("apps/desktop/src/locales/fr.json", lambda text: with_sharing_keys(text, SHARING_FR)),
        (TEST_FILE, lambda text: with_edits(text, TEST_EDITS)),
    ]

    patch = ""
    for path, transform in targets:
        before = head_text(path)
        after = transform(before)
        assert after != before, path
        patch += patch_for(path, before, after)

    subprocess.run(["git", "apply", "--cached", "-"], input=patch, text=True, check=True)
    print(f"staged 38.1's hunks alone in {len(targets)} files")

    return 0


if __name__ == "__main__":
    sys.exit(main())
