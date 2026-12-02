# Household — progress ledger (cross-story contract)

Orchestrator: lead engineer. Builders append ONLY to "Decisions & conflicts" (`printf -- '- [story N] text\n' >> <this file>`) and KNOWN ISSUES. The orchestrator edits the table.

## OWNER ACTIONS

1. Pre-flight (assumed done, NOT verifiable offline): Cognito scope `nixus-api/household` on the `nixus-api` resource server; SSM SecureString for the invite-email HMAC key; apply `infra/bootstrap/household-oidc-deploy.yaml` (written in 36.1); Stripe Classic + Advance metadata include `household_net_worth`.

## Story table

| id | title | status | commit |
|---|---|---|---|
| 36.1 | Record the household scope change and provision prerequisites | todo | |
| 36.2 | Household wire contract and error envelope | todo | |
| 36.3 | Household service stack and "who am I in a household" | todo | |
| 36.4 | Create a household and manage invitations (service) | todo | |
| 36.5 | Brokered household storage credentials and isolation gate | todo | |
| 36.6 | Sync scope — one engine, two kinds of mailbox | todo | |
| 36.7 | Household-scope merge rules, attribution and read-only guard | todo | |
| 36.8 | Create, join and discover a household on the desktop | todo | |
| 36.9 | Switch between Me and the household | todo | |
| 36.10 | Household settings — eligibility, create, invite, join | todo | |
| 36.11 | Existing money pages work as the joint ledger | todo | |
| 37.1 | Leave or remove a member (service) | todo | |
| 37.2 | Keep a private copy when I leave or am removed | todo | |
| 37.3 | Leave and remove from Settings | todo | |
| 37.4 | Billing announces entitlement changes | todo | |
| 37.5 | Grace and removal lifecycle (service) | todo | |
| 37.6 | Read-only grace experience on the desktop | todo | |
| 37.7 | Keep sync on while in a household | todo | |
| 38.1 | Choose which personal accounts and assets to share | todo | |
| 38.2 | Publish my shared items to the household | todo | |
| 38.3 | See what my partner shares, view-only | todo | |
| 38.4 | Household net worth and history | todo | |
| 38.5 | Household summary on my personal Today | todo | |
| 39.1 | Deliver personal items into the household reliably | todo | |
| 39.2 | Add a personal expense to the household budget | todo | |
| 39.3 | See member-added spending in the household budget | todo | |
| 39.4 | Move an account or asset into the household with its history | todo | |
| 39.5 | "Is this the same account?" for the partner | todo | |
| 40.1 | Household Today | todo | |
| 40.2 | Shared savings projects | todo | |
| 40.3 | AI that understands the household | todo | |
| 40.4 | Disclosure, documentation and copy | todo | |
| 40.5 | Release gates and beta rollout | todo | |

## KNOWN ISSUES

## Decisions & conflicts
- [orchestrator] sprint planning done unattended by direct append of epic-36..40 + 33 story keys to sprint-status.yaml (existing slug convention, truncated); no other epic entries touched.
