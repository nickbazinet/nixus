# Story 36.4 — Create a household and manage invitations (service)

Cites HD-3 (owner pin, one S3 write), HD-4 (server-side gate on `household_net_worth`,
canonical billing read = billing AD-4), HD-5 (one table, one writer, one
`TransactWriteItems` per membership change, HMAC invitee lookup, UUIDv4 hid),
HD-12 (closed error union, two refusal shapes, allow-list logs), FR-2, FR-5–FR-9,
FR-40, NFR-5.

## Plan

1. `lib/table.ts` stays the SOLE key composer: gains `RATE#INVITE#<day>` (daily
   invite counter under `USER#<sub>`), the invitee-partition query, the
   `TransactWriteItems` boundary with positional cancellation reasons, and the
   READ-ONLY billing boundary (`USER#<sub>/ENTITLEMENT` + `billingTableName()`,
   api-bedrock's `lib/table.ts` precedent).
2. `lib/entitlement.ts` — the capability decision only, never cached, fail-closed.
3. `lib/invite-email.ts` — SSM `SecureString` read once per container (memoised
   PROMISE, rejection not cached), `HMAC-SHA256(key, lower(trim(email)))` hex.
4. `lib/cognito.ts` — `AdminGetUser(sub)`, VERIFIED email only.
5. `lib/objects.ts` — the one S3 write: `hh/<hid>/owner`, `If-None-Match: *`,
   body `household:<hid>`.
6. `lib/membership.ts` — record builders + the shared membership read; counts.
7. `handlers/household.ts` (create, rename), `handlers/invites.ts` (create,
   accept, decline, revoke), `lib/pending-invites.ts` (`/me` resolution).
8. Template: `POST /`, `PATCH /`, `POST /invites`, `DELETE /invites/{invite_id}`,
   `POST /invites/{invite_id}/accept|decline`; write actions + `INVITEE#*` on the
   table, `ssm:GetParameter` + conditioned `kms:Decrypt`, `AdminGetUser` on the
   pool, `s3:PutObject` on `<syncBucket>/hh/*/owner`, read-only GetItem on the
   billing table. Workflow passes the four new parameters.

## Auto-decisions (no human asked)

- **`Invite.email` is ALWAYS `null` on the wire.** NFR-5 says the server stores
  "invite email as a keyed hash"; HD-5 says "stored and looked up only as HMAC".
  So no plaintext address is stored at all, and the contract's nullable `email`
  is never populated. 36.10 shows the address the inviter just typed from local
  state. Recorded in the ledger for 36.10.
- **`expires_at` is epoch SECONDS (number)** — the template's TTL attribute, and
  DynamoDB ignores a non-numeric TTL. The wire's RFC 3339 `expires_at` is derived
  at read time, so the two can never disagree.
- **`pending_invites` is resolved only when `membership === null`.** A member
  cannot accept an invite, and this keeps AdminGetUser + SSM off every member's
  load. Resolution is BEST-EFFORT (`invite_resolution_unavailable` anomaly, 200
  with `[]`): NFR-8 — a Cognito outage must not hide "am I in a household".
- **Every membership route answers `HouseholdMe`**, except `POST /invites` which
  answers `Invite`. One response parser for the desktop; status is always 200.
- **A `META.version` cancellation is RECLASSIFIED by one re-read** rather than
  guessed: full now → `household_full`, caller now a member →
  `already_in_household`, otherwise `rate_limited` (the contract's only
  recoverable code). No retry loop, so no write amplification.
- **`pending >= HOUSEHOLD_MAX_PENDING_INVITES` is `household_full`** — the only
  code in the closed union that states a capacity refusal (`rate_limited` is the
  per-user daily cap).
- **Accept cannot distinguish "no such invite" from "someone else's invite"**
  without a GSI (none, by HD-5): the lookup IS `INVITEE#<hmac(verified email)>`.
  A caller with no verified email gets `invite_email_mismatch`; an id that is not
  under their own hmac gets `invite_not_found`.
- **`grace` refuses invite creation and rename (`household_read_only`, HD-9) but
  NOT revoke/decline**: cancelling an invitation is privacy-protective and must
  not need a live plan.
- **Rename and revoke/decline take no entitlement check** (FR-2 names create,
  invite, accept and data access only).
- The owner pin is written BEFORE the transaction: a failed pin then leaves
  nothing in the table, and an orphan pin for a fresh UUIDv4 nobody holds is
  inert.
- `iam-isolation.test.ts`'s literal scans gained a NARROW allow-map
  (`hh/` → `lib/objects.ts`, `ENTITLEMENT` → `lib/table.ts`) instead of being
  weakened; every other forbidden literal still has zero permitted files.
