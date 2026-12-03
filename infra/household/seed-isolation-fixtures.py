#!/usr/bin/env python3
"""The isolation matrix's FIXTURES: six synthetic users and three households.

`infra/household/live-isolation-test.py` is HD-13's release gate, and it skips
with exit 0 until the principals it signs in exist. It must stay that way: the
matrix forms no household, sends no invite, removes nobody and holds no table
access at all, so its own run can never be the thing that created the state it
asserts about. THIS script is the other half - the one-off, idempotent,
operator-run creation of that state (runbook section 4).

Run from a workstation by the owner, never from CI: it writes membership records
directly, which the household table's single-writer rule (profile AD-11) reserves
for the API Lambda, and the deploy role is granted none of these actions.

WHAT IT WRITES, and nothing else
--------------------------------
Cognito (pool us-east-1_7gfGQ0emg), six users, usernames are their emails
because the pool's username attribute IS `email`:

    household-matrix-{a..f}@example.invalid   email_verified, no email ever sent
                                              (MessageAction=SUPPRESS), password
                                              set permanent so there is no
                                              FORCE_CHANGE_PASSWORD challenge.

`example.invalid` is reserved by RFC 2606: the addresses cannot be delivered to,
so no real mailbox can ever receive anything on behalf of a fixture.

The household table (`nixus-household-household`), exactly the records
`apps/api-household/src/lib/membership.ts` would have written, with the key
composition of `src/lib/table.ts`:

    HOUSEHOLD#<H1>/META               active, max_members 2, version 1
    HOUSEHOLD#<H1>/MEMBER#<sub A>     active   + lifecycle_status=active
    HOUSEHOLD#<H1>/MEMBER#<sub B>     active   + lifecycle_status=active
    HOUSEHOLD#<H1>/MEMBER#<sub E>     removed tombstone, removed_at far in the
                                      past, objects_cleaned set and NO
                                      lifecycle_status - a proven cleanup leaves
                                      the discovery index for good, so the sweep
                                      never re-processes it
    HOUSEHOLD#<H2>/META               active, max_members 2, version 1
    HOUSEHOLD#<H2>/MEMBER#<sub C>     active   + lifecycle_status=active
    HOUSEHOLD#<H3>/META               active, max_members 2, version 1
    HOUSEHOLD#<H3>/MEMBER#<sub F>     grace    + lifecycle_status=grace,
                                      grace_ends_at = now + GRACE_YEARS
    USER#<sub A>/MEMBERSHIP           -> H1
    USER#<sub B>/MEMBERSHIP           -> H1
    USER#<sub C>/MEMBERSHIP           -> H2
    USER#<sub F>/MEMBERSHIP           -> H3

D has no record at all: "a non-member is refused credentials" is the claim no
member can prove, so D must really be in no household. E has NO `MEMBERSHIP`
pointer either - that pointer's deletion is what the removal transaction does,
and its absence is what makes `/credentials` answer 403 `not_member` for a
removed member while H1's roster still shows their tombstone.

`lifecycle_status` is the sparse partition key of `member-lifecycle-index`
(`src/lib/table.ts`), so writing it is what puts a row in front of the daily
sweep. The values above are chosen so the sweep changes NOTHING:

    A, B, C   active  + capability present  -> `unchanged`
    F         grace   + capability ABSENT, deadline far in the future
                                            -> `unchanged`
    E         tombstone with objects_cleaned, no index entry -> never seen

F deliberately lacks `household_net_worth`. A grace member who HELD it would be
restored to `active` by the first sweep (lib/lifecycle.ts: "capability back ->
active"), which would break the matrix's `access == read_only` claim a few hours
after seeding and look like an isolation regression. A lapsed member who has not
paid is also simply the realistic state.

The billing table (`nixus-billing-billing`), four `ENTITLEMENT` records, which is
the canonical record `apps/api-household/src/lib/entitlement.ts` reads through
`getBillingEntitlementItem` (billing AD-4). Only `capabilities` is read by that
path, so only `capabilities` is written:

    USER#<sub A>/ENTITLEMENT   capabilities: ["household_net_worth"]
    USER#<sub B>/ENTITLEMENT   capabilities: ["household_net_worth"]
    USER#<sub C>/ENTITLEMENT   capabilities: ["household_net_worth"]
    USER#<sub F>/ENTITLEMENT   capabilities: []   (the lapse that put F in grace)

D and E get no record at all, which is the same answer as an empty one
(`grantsHouseholdCapability` is fail-closed on a missing item) and one fewer item
in somebody else's table.

The sync bucket (`nixus-sync-bucket-arn`'s export), three objects:

    hh/<H1>/owner   body `household:<H1>`   create-only (If-None-Match: *)
    hh/<H2>/owner   body `household:<H2>`
    hh/<H3>/owner   body `household:<H3>`

Byte-identical to what `src/lib/objects.ts` would have written at create time.
The sync engine refuses to run against a prefix whose `owner` does not match its
scope (HD-2), and the matrix's "a member cannot overwrite the household's owner
pin" claim needs an object that is really there - a denial on a key that never
existed would prove nothing.

EVERY item carries `synthetic_for: household-isolation-matrix`, and `--teardown`
refuses to delete anything that does not. Nothing else in either table is read or
written, and neither table is ever scanned: every access is a composed key.

SECRETS
-------
No password, token or secret value is in this file, and none is written to disk.
`--set-github-secrets` generates a fresh password per user from `os.urandom`
(via `secrets`), sets it on the user, hands it to `gh secret set --env production`
on STDIN, and lets it go out of scope. A password is never printed, never logged,
never an argv member and never returned.

USAGE
-----
    export AWS_PROFILE=... AWS_DEFAULT_REGION=us-east-1
    ./infra/household/seed-isolation-fixtures.py                     # idempotent
    ./infra/household/seed-isolation-fixtures.py --set-github-secrets
    ./infra/household/seed-isolation-fixtures.py --teardown

The app client itself is NOT created or deleted here: it is one `aws cognito-idp`
call an operator makes once, its id is the one secret that is not a credential,
and a script that could delete an app client in the production pool is a worse
thing to own than a documented command (runbook section 4).
"""

from __future__ import annotations

import argparse
import secrets
import string
import subprocess
import sys
from datetime import datetime, timedelta, timezone

import boto3
from botocore.exceptions import ClientError

REGION = "us-east-1"
USER_POOL_ID = "us-east-1_7gfGQ0emg"
HOUSEHOLD_TABLE = "nixus-household-household"
BILLING_TABLE = "nixus-billing-billing"
SYNC_BUCKET_EXPORT = "nixus-sync-bucket-arn"
GITHUB_REPO = "nickbazinet/nixus"
GITHUB_ENVIRONMENT = "production"

#: The marker every written item carries, and the only thing `--teardown` trusts.
MARKER_ATTRIBUTE = "synthetic_for"
MARKER = "household-isolation-matrix"

#: The capability HD-4 gates a household on (shared contract, closed union).
HOUSEHOLD_CAPABILITY = "household_net_worth"

#: FIXED, and recorded here rather than generated: the matrix is re-run on every
#: deploy and an operator has to be able to find these three partitions by eye.
#: UUIDv4-shaped, which is what `isUuidShaped` requires of anything that becomes
#: half of a key.
H1 = "11111111-1111-4111-8111-111111111111"
H2 = "22222222-2222-4222-8222-222222222222"
H3 = "33333333-3333-4333-8333-333333333333"

#: How far ahead F's grace deadline sits. Long, on purpose: `/credentials`
#: refuses a `grace` member whose deadline has PASSED with `not_member`
#: (handlers/credentials.ts), so a near deadline would silently turn the
#: read-only claim into a 403 months later, in a release gate nobody would
#: suspect of having expired.
GRACE_YEARS = 10

#: How far in the past E's removal sits. Past MEMBER_OBJECT_RECLEAN_AFTER_SECONDS
#: by a wide margin, so the tombstone is unambiguously settled.
REMOVED_DAYS_AGO = 365

#: label -> (username, display name)
USERS: dict[str, tuple[str, str]] = {
    "A": ("household-matrix-a@example.invalid", "Matrix A"),
    "B": ("household-matrix-b@example.invalid", "Matrix B"),
    "C": ("household-matrix-c@example.invalid", "Matrix C"),
    "D": ("household-matrix-d@example.invalid", "Matrix D"),
    "E": ("household-matrix-e@example.invalid", "Matrix E"),
    "F": ("household-matrix-f@example.invalid", "Matrix F"),
}

#: The password alphabet. The pool's policy requires an upper, a lower, a digit
#: and a symbol; the symbol set is deliberately narrow so a password cannot need
#: shell quoting anywhere it is handled.
SYMBOLS = "!#%*+-:=?@^_"
ALPHABET = string.ascii_letters + string.digits + SYMBOLS
PASSWORD_LENGTH = 40


def now() -> datetime:
    return datetime.now(timezone.utc)


def iso(moment: datetime) -> str:
    """RFC 3339 UTC to the millisecond, the one timestamp shape this table uses."""
    return moment.strftime("%Y-%m-%dT%H:%M:%S.") + f"{moment.microsecond // 1000:03d}Z"


def new_password() -> str:
    """A 40-character password from `os.urandom`, guaranteed to meet the policy.

    Never printed, never logged, never passed as an argv member.
    """
    while True:
        candidate = "".join(secrets.choice(ALPHABET) for _ in range(PASSWORD_LENGTH))
        if (
            any(c.islower() for c in candidate)
            and any(c.isupper() for c in candidate)
            and any(c.isdigit() for c in candidate)
            and any(c in SYMBOLS for c in candidate)
        ):
            return candidate


# --------------------------------------------------------------------------- #
# Cognito
# --------------------------------------------------------------------------- #


def ensure_user(idp, username: str) -> str:
    """Creates the user if absent and returns their `sub`, which Cognito owns.

    `MessageAction=SUPPRESS` so no invitation mail is ever attempted, and
    `email_verified` because the household service resolves an invitee's address
    from VERIFIED claims only (HD-5) - an unverified fixture would be a different
    user from the one the service would accept.
    """
    try:
        idp.admin_create_user(
            UserPoolId=USER_POOL_ID,
            Username=username,
            UserAttributes=[
                {"Name": "email", "Value": username},
                {"Name": "email_verified", "Value": "true"},
            ],
            MessageAction="SUPPRESS",
        )
        print(f"  created {username}")
    except idp.exceptions.UsernameExistsException:
        print(f"  {username} already exists")

    described = idp.admin_get_user(UserPoolId=USER_POOL_ID, Username=username)
    for attribute in described["UserAttributes"]:
        if attribute["Name"] == "sub":
            return attribute["Value"]
    raise SystemExit(f"{username} has no sub attribute")


def set_password(idp, username: str, password: str) -> None:
    """Permanent, so `initiate_auth` and the hosted UI both answer tokens.

    A temporary password would answer `NEW_PASSWORD_REQUIRED` instead, which the
    matrix has no branch for and should not grow one.
    """
    idp.admin_set_user_password(
        UserPoolId=USER_POOL_ID,
        Username=username,
        Password=password,
        Permanent=True,
    )


def set_github_secret(name: str, value: str) -> None:
    """`gh secret set <name> --env production`, the value on STDIN.

    STDIN rather than `--body`: an argv member is readable from the process table
    by anything else on the machine for as long as the call runs.
    """
    result = subprocess.run(
        [
            "gh",
            "secret",
            "set",
            name,
            "--env",
            GITHUB_ENVIRONMENT,
            "--repo",
            GITHUB_REPO,
        ],
        input=value,
        text=True,
        capture_output=True,
    )
    if result.returncode != 0:
        # `gh` echoes the secret NAME on failure, never the value.
        raise SystemExit(f"gh secret set {name} failed: {result.stderr.strip()}")
    print(f"  set secret {name}")


# --------------------------------------------------------------------------- #
# The household table - the records lib/membership.ts would have written
# --------------------------------------------------------------------------- #


def meta_item(household_id: str, name: str, created_at: str) -> dict:
    return {
        "pk": f"HOUSEHOLD#{household_id}",
        "sk": "META",
        "household_id": household_id,
        "name": name,
        "status": "active",
        "max_members": 2,
        "version": 1,
        "created_at": created_at,
        MARKER_ATTRIBUTE: MARKER,
    }


def member_item(
    household_id: str,
    member_sub: str,
    display_name: str,
    status: str,
    joined_at: str,
    grace_ends_at: str | None = None,
    removed_at: str | None = None,
    removal_reason: str | None = None,
    lifecycle_status: str | None = None,
    objects_cleaned: str | None = None,
) -> dict:
    item = {
        "pk": f"HOUSEHOLD#{household_id}",
        "sk": f"MEMBER#{member_sub}",
        "household_id": household_id,
        "member_sub": member_sub,
        "display_name": display_name,
        "status": status,
        "joined_at": joined_at,
        # Explicit nulls, exactly as `newMemberRecord` writes them: the reader
        # treats absent and null alike, and a stored null says "no grace window"
        # out loud in a record an operator reads during a lapse incident.
        "grace_ends_at": grace_ends_at,
        "removed_at": removed_at,
        "removal_reason": removal_reason,
        MARKER_ATTRIBUTE: MARKER,
    }
    # SPARSE: present only when the row still owes the lifecycle work, because
    # that attribute IS the `member-lifecycle-index` partition key.
    if lifecycle_status is not None:
        item["lifecycle_status"] = lifecycle_status
    if objects_cleaned is not None:
        item["objects_cleaned"] = objects_cleaned
    return item


def membership_item(member_sub: str, household_id: str, joined_at: str) -> dict:
    return {
        "pk": f"USER#{member_sub}",
        "sk": "MEMBERSHIP",
        "household_id": household_id,
        "member_sub": member_sub,
        "joined_at": joined_at,
        MARKER_ATTRIBUTE: MARKER,
    }


def entitlement_item(member_sub: str, capabilities: list[str]) -> dict:
    return {
        "pk": f"USER#{member_sub}",
        "sk": "ENTITLEMENT",
        "capabilities": capabilities,
        MARKER_ATTRIBUTE: MARKER,
    }


def household_items(subs: dict[str, str]) -> list[dict]:
    moment = now()
    created = iso(moment - timedelta(days=REMOVED_DAYS_AGO + 30))
    joined = iso(moment - timedelta(days=REMOVED_DAYS_AGO + 29))
    removed = iso(moment - timedelta(days=REMOVED_DAYS_AGO))
    grace_ends = iso(moment + timedelta(days=365 * GRACE_YEARS))

    return [
        meta_item(H1, "Isolation Matrix H1", created),
        member_item(H1, subs["A"], USERS["A"][1], "active", joined,
                    lifecycle_status="active"),
        member_item(H1, subs["B"], USERS["B"][1], "active", joined,
                    lifecycle_status="active"),
        # The tombstone. `removal_reason` is from the contract's closed
        # MEMBER_REMOVAL_REASONS; `grace_ends_at` is cleared, because a removed
        # member has no window left to run (lib/membership.ts).
        member_item(H1, subs["E"], USERS["E"][1], "removed", joined,
                    removed_at=removed, removal_reason="removed_by_member",
                    objects_cleaned=removed),
        meta_item(H2, "Isolation Matrix H2", created),
        member_item(H2, subs["C"], USERS["C"][1], "active", joined,
                    lifecycle_status="active"),
        meta_item(H3, "Isolation Matrix H3", created),
        member_item(H3, subs["F"], USERS["F"][1], "grace", joined,
                    grace_ends_at=grace_ends, lifecycle_status="grace"),
        membership_item(subs["A"], H1, joined),
        membership_item(subs["B"], H1, joined),
        membership_item(subs["C"], H2, joined),
        membership_item(subs["F"], H3, joined),
    ]


def billing_items(subs: dict[str, str]) -> list[dict]:
    return [
        entitlement_item(subs["A"], [HOUSEHOLD_CAPABILITY]),
        entitlement_item(subs["B"], [HOUSEHOLD_CAPABILITY]),
        entitlement_item(subs["C"], [HOUSEHOLD_CAPABILITY]),
        # F's lapse, which is WHY F is in grace. See the module docstring.
        entitlement_item(subs["F"], []),
    ]


# --------------------------------------------------------------------------- #
# S3
# --------------------------------------------------------------------------- #


def sync_bucket(cfn) -> str:
    """The bucket name from `nixus-sync`'s export, never composed by hand.

    Field 5 of the ARN, which is the same value `lib/objects.ts` reads from the
    environment: one source, so a session policy's resource and the pin this
    script writes cannot name two buckets.
    """
    for export in cfn.get_paginator("list_exports").paginate():
        for entry in export["Exports"]:
            if entry["Name"] == SYNC_BUCKET_EXPORT:
                return entry["Value"].split(":")[-1]
    raise SystemExit(f"{SYNC_BUCKET_EXPORT} is not exported")


def put_owner_pin(s3, bucket: str, household_id: str) -> None:
    """`hh/<hid>/owner`, create-only, byte-identical to lib/objects.ts's write."""
    try:
        s3.put_object(
            Bucket=bucket,
            Key=f"hh/{household_id}/owner",
            Body=f"household:{household_id}".encode("utf-8"),
            ContentType="text/plain",
            IfNoneMatch="*",
        )
        print(f"  wrote hh/{household_id}/owner")
    except ClientError as error:
        code = error.response.get("Error", {}).get("Code")
        status = error.response.get("ResponseMetadata", {}).get("HTTPStatusCode")
        if code == "PreconditionFailed" or status == 412:
            # Already there, and the only content this can write is derived from
            # the id itself, so the object already says what this would say.
            print(f"  hh/{household_id}/owner already pinned")
            return
        raise


# --------------------------------------------------------------------------- #
# Seed / teardown
# --------------------------------------------------------------------------- #


def seed(set_github_secrets: bool) -> int:
    idp = boto3.client("cognito-idp", region_name=REGION)
    dynamo = boto3.resource("dynamodb", region_name=REGION)
    cfn = boto3.client("cloudformation", region_name=REGION)
    s3 = boto3.client("s3", region_name=REGION)

    print("Cognito users:")
    subs = {label: ensure_user(idp, username) for label, (username, _) in USERS.items()}
    for label, sub in subs.items():
        print(f"  {label} -> {sub}")

    if set_github_secrets:
        print(f"GitHub {GITHUB_ENVIRONMENT} secrets:")
        for label, (username, _) in USERS.items():
            password = new_password()
            set_password(idp, username, password)
            set_github_secret(f"NIXUS_HOUSEHOLD_TEST_USER_{label}_USERNAME", username)
            set_github_secret(f"NIXUS_HOUSEHOLD_TEST_USER_{label}_PASSWORD", password)
            del password

    print(f"{BILLING_TABLE} ENTITLEMENT records:")
    billing = dynamo.Table(BILLING_TABLE)
    for item in billing_items(subs):
        billing.put_item(Item=item)
        print(f"  put {item['pk']}/{item['sk']}")

    print(f"{HOUSEHOLD_TABLE} records:")
    household = dynamo.Table(HOUSEHOLD_TABLE)
    for item in household_items(subs):
        household.put_item(Item=item)
        print(f"  put {item['pk']}/{item['sk']}")

    bucket = sync_bucket(cfn)
    print(f"owner pins in {bucket}:")
    for household_id in (H1, H2, H3):
        put_owner_pin(s3, bucket, household_id)

    print(f"H1={H1} H2={H2} H3={H3}")
    return 0


def delete_marked(table, key: dict) -> None:
    """Deletes one item, and ONLY if it carries this script's marker.

    Conditional rather than read-then-delete: a guard in the delete itself cannot
    be raced, and these partitions share a table with real members (and, for the
    `ENTITLEMENT` records, with real paying subscribers).
    """
    try:
        table.delete_item(
            Key=key,
            ConditionExpression=f"{MARKER_ATTRIBUTE} = :marker",
            ExpressionAttributeValues={":marker": MARKER},
        )
        print(f"  deleted {key['pk']}/{key['sk']}")
    except ClientError as error:
        if error.response.get("Error", {}).get("Code") == "ConditionalCheckFailedException":
            # Absent, or not ours. Either way this script will not remove it.
            print(f"  skipped {key['pk']}/{key['sk']} (absent or not synthetic)")
            return
        raise


def teardown() -> int:
    idp = boto3.client("cognito-idp", region_name=REGION)
    dynamo = boto3.resource("dynamodb", region_name=REGION)
    cfn = boto3.client("cloudformation", region_name=REGION)
    s3 = boto3.client("s3", region_name=REGION)

    subs: dict[str, str] = {}
    for label, (username, _) in USERS.items():
        try:
            described = idp.admin_get_user(UserPoolId=USER_POOL_ID, Username=username)
        except idp.exceptions.UserNotFoundException:
            continue
        for attribute in described["UserAttributes"]:
            if attribute["Name"] == "sub":
                subs[label] = attribute["Value"]

    household = dynamo.Table(HOUSEHOLD_TABLE)
    billing = dynamo.Table(BILLING_TABLE)

    print(f"{HOUSEHOLD_TABLE}:")
    for household_id in (H1, H2, H3):
        delete_marked(household, {"pk": f"HOUSEHOLD#{household_id}", "sk": "META"})
    for label, sub in subs.items():
        for household_id in (H1, H2, H3):
            delete_marked(
                household, {"pk": f"HOUSEHOLD#{household_id}", "sk": f"MEMBER#{sub}"}
            )
        delete_marked(household, {"pk": f"USER#{sub}", "sk": "MEMBERSHIP"})

    print(f"{BILLING_TABLE}:")
    for sub in subs.values():
        delete_marked(billing, {"pk": f"USER#{sub}", "sk": "ENTITLEMENT"})

    bucket = sync_bucket(cfn)
    print(f"{bucket}:")
    for household_id in (H1, H2, H3):
        # The three fixture prefixes and nothing else. They hold the owner pin
        # plus whatever run-tagged objects the matrix wrote under them, all of
        # which belong to these synthetic households alone.
        prefix = f"hh/{household_id}/"
        token = None
        while True:
            request = {"Bucket": bucket, "Prefix": prefix}
            if token is not None:
                request["ContinuationToken"] = token
            page = s3.list_objects_v2(**request)
            keys = [{"Key": entry["Key"]} for entry in page.get("Contents", [])]
            if keys:
                s3.delete_objects(Bucket=bucket, Delete={"Objects": keys, "Quiet": True})
                print(f"  deleted {len(keys)} object(s) under {prefix}")
            token = page.get("NextContinuationToken") if page.get("IsTruncated") else None
            if token is None:
                break

    print("Cognito users:")
    for label, (username, _) in USERS.items():
        try:
            idp.admin_delete_user(UserPoolId=USER_POOL_ID, Username=username)
            print(f"  deleted {username}")
        except idp.exceptions.UserNotFoundException:
            print(f"  {username} already absent")

    print(
        "The app client and its managed-login branding are NOT deleted here; "
        "see docs/runbooks/household-operations.md section 4. Remove the "
        "production environment secrets with `gh secret delete`."
    )
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--set-github-secrets",
        action="store_true",
        help=(
            "also generate a fresh password per user, set it, and push all twelve "
            "user secrets to the production environment with gh. Omit this to "
            "re-seed the records without rotating a single credential."
        ),
    )
    parser.add_argument(
        "--teardown",
        action="store_true",
        help="delete every item this script wrote, and only those.",
    )
    arguments = parser.parse_args()

    if arguments.teardown:
        if arguments.set_github_secrets:
            raise SystemExit("--teardown and --set-github-secrets are exclusive")
        return teardown()
    return seed(arguments.set_github_secrets)


if __name__ == "__main__":
    sys.exit(main())
