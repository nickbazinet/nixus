---
title: Household — UX mockups (visual contract)
created: 2026-12-02
status: approved by owner 2026-12-02
prd: ../../prds/prd-household-2026-12-02/prd.md
spine: ../../architecture/architecture-household-2026-12-02/ARCHITECTURE-SPINE.md
epics: ../../epics-household.md
---

# Household — UX mockups

These mockups are the **visual contract** for Epics 36–40. Stories reference screens by file name. When a story and a mockup disagree, the story's acceptance criteria win; raise the mismatch in the story's dev notes.

## How to open

- **Interactive:** `mockups/household.html`. It is self-contained and works offline (icons are bundled in `mockups/vendor/lucide.min.js`; fonts fall back to system fonts when offline). Deep-link to a screen with `household.html#<screen-id>`. The "Hide annotations" button removes the orange callouts. Each screen has notes underneath that link back to the FRs.
- **Static:** `mockups/screens/NN-<screen-id>.jpg`. These are full-page captures with annotations visible.
- Tokens come from `packages/shared/src/styles/tokens.css`. The mock inlines the light-mode values. Implement with the real tokens and shared UI components, never with values copied from the mock.

## Screen index

| # | Screen id | Screen | View | Stories | UX-DR |
|---|---|---|---|---|---|
| 01 | `hh-today` | Household Today | Household | 36.9, 40.1 | 1, 2, 3, 13 |
| 02 | `hh-accounts` | Accounts | Household | 36.11, 38.3 | 4, 6, 8 |
| 03 | `hh-assets` | What you own | Household | 36.11, 38.3 | 6, 9 |
| 04 | `hh-networth` | Net worth | Household | 38.4 | 10 |
| 05 | `hh-projects` | Projects | Household | 40.2 | 4, 11 |
| 06 | `hh-budget` | Budget | Household | 36.11, 39.3 | 4, 12 |
| 07 | `p-today` | Today + household card | Personal | 36.9, 38.5 | 1, 14 |
| 08 | `p-accounts` | Accounts: share badge + row menu | Personal | 38.1, 39.4 | 5, 7 |
| 09 | `p-transactions` | Add to household budget dialog | Personal | 39.2 | 20 |
| 10 | `set-ineligible` | Settings › Household, not eligible | Settings | 36.10 | 15 |
| 11 | `set-create` | Create household dialog | Settings | 36.10 | 16 |
| 12 | `set-invite` | Invite your partner | Settings | 36.10 | 17 |
| 13 | `invite-received` | Invite card + Join dialog (invitee) | Personal | 36.10 | 18 |
| 14 | `set-member` | Household settings, 2 members | Settings | 36.10, 37.3, 38.1 | 19 |
| 15 | `move-review` | Move to household review | Personal | 39.4 | 21 |
| 16 | `duplicate` | "Same account?" prompt (partner) | Household | 39.5 | 22 |
| 17 | `grace-lapsed` | Plan ended, lapsed member (read-only) | Household | 37.6 | 23 |
| 18 | `grace-partner` | Plan ended, partner's view | Household | 37.6 | 23 |
| 19 | `leave` | Leave household dialog | Settings | 37.3 | 24 |

UX-DR25 (accessibility and i18n) applies to every screen.

## Demo data used

The demo household is "Our home". Its members are Nicolas (signed in) and Émilie. Figures are illustrative but internally consistent: section subtotals sum to the household net worth of $502,962.77. Use real data in implementation. Never ship the mock figures as fixtures for user-visible copy.
