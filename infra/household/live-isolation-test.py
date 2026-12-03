#!/usr/bin/env python3
"""Live household isolation matrix (real logins, real brokered credentials, real S3).

HD-13's release gate, and the end-to-end form of HD-3: household access is
brokered, the data path is direct, and no credential this service mints can
reach anything but one household's prefix. It is the counterpart of
infra/sync/live-two-account-test.py and follows its shape deliberately: one
`record()` per claim, a non-zero exit if any claim fails, and a loud SKIP (exit
0) while the test accounts do not exist, because no story may create Cognito
users or change the user pool.

It runs from CI after a deploy and NEVER from a workstation: a workstation has
no credentials for it by design, and the only credentials used here are minted
by the deployed broker itself from a real user's access token.

Required environment (all of them, or the run skips):
  NIXUS_HOUSEHOLD_TEST_POOL_CLIENT_ID    app client allowing the OAuth `code`
                                         flow with the nixus-api/household scope
  NIXUS_HOUSEHOLD_TEST_USER_A_USERNAME   / ..._A_PASSWORD   member of H1
  NIXUS_HOUSEHOLD_TEST_USER_B_USERNAME   / ..._B_PASSWORD   member of H1
  NIXUS_HOUSEHOLD_TEST_USER_C_USERNAME   / ..._C_PASSWORD   member of H2
  NIXUS_HOUSEHOLD_TEST_USER_D_USERNAME   / ..._D_PASSWORD   member of no household
  NIXUS_HOUSEHOLD_TEST_USER_E_USERNAME   / ..._E_PASSWORD   REMOVED member of H1

Optional:
  NIXUS_HOUSEHOLD_MATRIX_WAIT_FOR_EXPIRY=true  also run the 900-second expiry
                                               proof, which holds the job for a
                                               quarter of an hour (FR-42)

The households and memberships are PRE-EXISTING fixtures: this script forms no
household, sends no invite and removes nobody, so a run cannot change
membership. It writes only under a run-tagged key inside each household's own
prefix and deletes nothing it did not write.

Epic 37 extends the matrix rather than rewriting it: the cases below are
callables built from `Principal`s, so the removed-member case (FR-42: denied
after credential expiry, <= 900 s) and the grace-member case (FR-41: read-only
for a week) are each one new entry plus one more test user - see
`removed_member_denied_after_900s` and `grace_member_is_read_only`.

WHY THE HOSTED-UI CODE FLOW AND NOT `USER_PASSWORD_AUTH`
--------------------------------------------------------
Every route of this API is behind a Cognito authorizer whose
`AuthorizationScopes` is `nixus-api/household` (apps/api-household/template.yaml),
so API Gateway validates the bearer as an ACCESS token and compares its `scope`
claim. Cognito only ever puts resource-server scopes into an access token issued
by the `/oauth2/token` endpoint: an `InitiateAuth` access token carries
`scope: "aws.cognito.signin.user.admin"` and nothing else, so every call would
answer 401 and no claim in this file could be proven. That was measured against
the production pool, not assumed.

So `sign_in` drives the SAME flow the desktop drives (apps/desktop's
`build_authorize_url` + `/oauth2/token`): `/oauth2/authorize`, the managed-login
form post, then the authorization-code exchange. It is still one user's own
password and one real sign-in per label; nothing long-lived is held anywhere, no
pre-token-generation trigger exists, and the stack is unchanged. The redirect URI
is never listened on - only the `Location` header's `code` is read.
"""

from __future__ import annotations

import http.cookiejar
import json
import os
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from datetime import datetime, timezone

import boto3
from botocore.exceptions import ClientError

REGION = "us-east-1"
HOUSEHOLD_STACK = "nixus-household"
SYNC_STACK = "nixus-sync"
API_BASE = os.environ.get(
    "NIXUS_HOUSEHOLD_API_BASE", "https://api.nixusapp.com/v1/household"
)

# The pool's hosted-UI (managed login) origin, which is where the only tokens
# carrying a resource-server scope come from. Same constant as the desktop's
# COGNITO_HOSTED_UI_BASE_URL, and overridable for the same reason API_BASE is.
HOSTED_UI_BASE = os.environ.get(
    "NIXUS_HOUSEHOLD_HOSTED_UI_BASE", "https://auth.nixusapp.com"
)
# A redirect URI nothing ever listens on: the flow reads the `code` out of the
# 302's Location header. It still has to be on the app client's callback list,
# because Cognito refuses an authorize request naming one that is not.
MATRIX_REDIRECT_URI = "http://localhost:52848/matrix-callback"
# The scope set the authorizer requires, plus the two the identity-pool half of
# the matrix needs: `openid` is what makes Cognito mint an ID token at all.
MATRIX_SCOPES = "openid email nixus-api/household"

# The PERSONAL side of the matrix signs in through a DIFFERENT app client, and
# it has to: `nixus-sync`'s identity pool names exactly one client in its
# `CognitoIdentityProviders`, so an ID token from any other client is refused
# before any role is assumed. That client is the desktop's, read from the sync
# stack's `AppClientId` parameter rather than named here, and its loopback
# redirect URI is apps/desktop's own `LOOPBACK_REDIRECT_URI` constant.
#
# This is not a workaround - it is the stronger form of the claim. "A personal
# credential cannot reach hh/" is about the credential every signed-in user
# ALREADY HOLDS, and that is the one vended from this client's ID token.
PERSONAL_REDIRECT_URI = "http://127.0.0.1:52847/callback"
PERSONAL_SCOPES = "openid email"

# Every label this matrix signs in. A label with no household is still required:
# "a non-member is denied" is the claim that cannot be proven by any member. `E`
# is a REMOVED member of H1 (Story 37.1): without it, "a removed member is
# refused" could only be asserted against someone who was never a member. `F` is
# a member of H3 in `grace` (Story 37.5): the read-only week is the one access
# level no other principal has, and it cannot be simulated by a read-write
# member whose writes merely happen to fail.
LABELS = ("A", "B", "C", "D", "E", "F")

# The credential lifetime the broker mints, from the shared contract
# (HOUSEHOLD_CREDENTIALS_DURATION_SECONDS). FR-42's bound on how long a removed
# member keeps reading IS this number, so the matrix asserts it rather than
# trusting it.
CREDENTIALS_DURATION_SECONDS = 900

REQUIRED = ("NIXUS_HOUSEHOLD_TEST_POOL_CLIENT_ID",) + tuple(
    f"NIXUS_HOUSEHOLD_TEST_USER_{label}_{field}"
    for label in LABELS
    for field in ("USERNAME", "PASSWORD")
)

failures: list[str] = []


def record(ok: bool, claim: str, detail: str) -> None:
    print(f"{'PASS' if ok else 'FAIL'} {claim} ({detail})")
    if not ok:
        failures.append(f"{claim}: {detail}")


def denied(error: ClientError) -> bool:
    """A DENIAL, and nothing else that looks like one.

    404 is deliberately NOT accepted (36.5 review finding). `NoSuchKey` is what
    S3 answers for a key that merely does not exist, and a probe at a key nobody
    ever wrote - `acct/any/owner`, say - would then pass the gate without the
    policy having denied anything at all. The claims here are about authorization,
    so only an authorization failure may satisfy them.
    """
    status = error.response.get("ResponseMetadata", {}).get("HTTPStatusCode")
    code = error.response.get("Error", {}).get("Code")
    return status == 403 or code in ("AccessDenied", "AccessDeniedException")


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """Every hop is followed BY HAND, so the `code` in a Location is readable.

    `urllib`'s own handler would chase the 302 to `MATRIX_REDIRECT_URI`, where
    nothing is listening, and the authorization code would be lost in the
    connection error rather than returned.
    """

    def redirect_request(self, *args, **kwargs):  # type: ignore[override]
        return None


def _fetch(opener, url: str, form: dict[str, str] | None = None):
    """One request, returning (status, headers, body) for a 3xx or a 4xx alike."""
    data = urllib.parse.urlencode(form).encode("utf-8") if form else None
    headers = {"User-Agent": "nixus-household-isolation-matrix"}
    if data is not None:
        headers["Content-Type"] = "application/x-www-form-urlencoded"
    request = urllib.request.Request(url, data=data, headers=headers)
    try:
        response = opener.open(request, timeout=30)
        return response.status, response.headers, response.read()
    except urllib.error.HTTPError as error:
        return error.code, error.headers, error.read()


def _follow(opener, url: str, limit: int = 8):
    """Hops until a response has no Location, or until one carries `code=`."""
    for _ in range(limit):
        status, headers, body = _fetch(opener, url)
        location = headers.get("Location")
        if location is None:
            return status, url, body
        url = urllib.parse.urljoin(url, location)
        if "code=" in urllib.parse.urlparse(url).query:
            return status, url, body
    raise SystemExit("the hosted-UI sign-in redirected more times than expected")


@dataclass
class Tokens:
    """One sign-in's tokens. BOTH are needed, for two different proofs.

    `access` authorizes the household API (its `scope` claim is what the
    authorizer compares). `id` is the identity-pool login, which is how the
    "a personal credential cannot reach hh/" claim gets a personal credential.
    """

    access: str
    id: str


def sign_in(
    client_id: str,
    username: str,
    password: str,
    redirect_uri: str = MATRIX_REDIRECT_URI,
    scopes: str = MATRIX_SCOPES,
) -> Tokens:
    """A real sign-in through the hosted UI, for a real SCOPED access token.

    See the module docstring for why this cannot be `InitiateAuth`. The three
    steps are the OAuth ones and nothing else: authorize, post the form the
    managed-login page serves, exchange the code. Neither the password nor a
    token is ever printed.
    """
    jar = http.cookiejar.CookieJar()
    opener = urllib.request.build_opener(
        _NoRedirect, urllib.request.HTTPCookieProcessor(jar)
    )

    authorize = f"{HOSTED_UI_BASE}/oauth2/authorize?" + urllib.parse.urlencode(
        {
            "response_type": "code",
            "client_id": client_id,
            "redirect_uri": redirect_uri,
            "scope": scopes,
            "state": "isolation-matrix",
        }
    )
    status, login_url, body = _follow(opener, authorize)
    page = body.decode("utf-8", "replace")
    form = re.search(r'<form[^>]*action="([^"]*)"', page)
    csrf = re.search(r'name="csrf" value="([^"]*)"', page)
    if status != 200 or form is None or csrf is None:
        # The page exists but carries no form: a client with no managed-login
        # branding answers "Login pages unavailable" exactly like this.
        raise SystemExit(
            f"the hosted UI served no sign-in form (HTTP {status}); the app client "
            "needs the OAuth code flow, a callback URL and managed-login branding "
            "- see docs/runbooks/household-operations.md section 4."
        )

    status, headers, _ = _fetch(
        opener,
        urllib.parse.urljoin(login_url, form.group(1).replace("&amp;", "&")),
        {
            "csrf": csrf.group(1),
            "username": username,
            "password": password,
            "cognitoAsfData": "",
        },
    )
    location = headers.get("Location")
    if location is None:
        raise SystemExit(
            f"the hosted UI refused the sign-in (HTTP {status}); the credential is "
            "wrong or the user is not confirmed. No value is echoed here."
        )
    target = urllib.parse.urljoin(login_url, location)
    if "code=" not in urllib.parse.urlparse(target).query:
        _, target, _ = _follow(opener, target)

    code = urllib.parse.parse_qs(urllib.parse.urlparse(target).query).get("code")
    if not code:
        raise SystemExit("the hosted UI returned no authorization code")

    status, _, body = _fetch(
        opener,
        f"{HOSTED_UI_BASE}/oauth2/token",
        {
            "grant_type": "authorization_code",
            "client_id": client_id,
            "code": code[0],
            "redirect_uri": redirect_uri,
        },
    )
    if status != 200:
        raise SystemExit(f"the authorization-code exchange answered HTTP {status}")
    payload = json.loads(body)
    if "access_token" not in payload or "id_token" not in payload:
        raise SystemExit(
            "the token response carried no access_token or no id_token; the app "
            "client's allowed scopes must include openid and nixus-api/household."
        )
    return Tokens(access=payload["access_token"], id=payload["id_token"])


def call_api(path: str, token: str, method: str = "POST") -> tuple[int, dict]:
    request = urllib.request.Request(
        f"{API_BASE}{path}",
        method=method,
        data=b"{}" if method == "POST" else None,
        headers={
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/json",
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            return response.status, json.loads(response.read() or b"{}")
    except urllib.error.HTTPError as error:
        body = error.read() or b"{}"
        try:
            return error.code, json.loads(body)
        except json.JSONDecodeError:
            return error.code, {}


@dataclass
class Principal:
    """One signed-in test user, and the brokered session they were given (if any)."""

    label: str
    token: str
    status: int
    body: dict

    @property
    def refused_code(self) -> str | None:
        return (self.body.get("error") or {}).get("code")

    @property
    def household_prefix(self) -> str | None:
        return self.body.get("prefix")

    @property
    def access(self) -> str | None:
        return self.body.get("access")

    def s3(self) -> "boto3.client":
        session = boto3.Session(
            aws_access_key_id=self.body["access_key_id"],
            aws_secret_access_key=self.body["secret_access_key"],
            aws_session_token=self.body["session_token"],
            region_name=self.body.get("region", REGION),
        )
        return session.client("s3")


def expect_allowed(claim: str, call, detail: str) -> None:
    """An ALLOW claim: the call must not raise, and must not answer False.

    A callable rather than an expression so the ClientError is caught here. A
    call that returns `False` (a read-back that did not match) fails the claim
    just as a denial does; anything else truthy, including `None` from a
    `put_object`, passes.
    """
    try:
        outcome = call()
    except ClientError as error:
        record(False, claim, error.response.get("Error", {}).get("Code", "?"))
        return
    record(outcome is not False, claim, detail)


def expect_denied(claim: str, call) -> None:
    """A denial is the ASSERTION here: a call that succeeds is the finding."""
    try:
        call()
    except ClientError as error:
        record(denied(error), claim, error.response.get("Error", {}).get("Code", "?"))
    else:
        record(False, claim, "the call SUCCEEDED")


def main() -> int:
    missing = [name for name in REQUIRED if not os.environ.get(name)]
    if missing:
        print("SKIP live household isolation matrix: " + ", ".join(missing) + " not set.")
        print(
            "The fixtures are created by infra/household/seed-isolation-fixtures.py "
            "--set-github-secrets, which is the only thing that may mint these "
            "accounts. Until they exist the same claims are proven offline and "
            "structurally by apps/api-household's template and IAM-isolation tests "
            "(the role's trust policy, its PrincipalTag conditions, and the session "
            "policy builder) and by src/handlers/credentials.test.ts. Configure the "
            "variables above and this becomes a real end-to-end gate with no code "
            "change."
        )
        print("RELEASE-BLOCKING: see docs/runbooks/household-operations.md section 4.")
        return 0

    cfn = boto3.client("cloudformation", region_name=REGION)
    sync_stack = cfn.describe_stacks(StackName=SYNC_STACK)["Stacks"][0]
    sync_outputs = {
        o["OutputKey"]: o["OutputValue"] for o in sync_stack.get("Outputs", [])
    }
    # The pool the identity pool was actually wired against, read from the stack
    # rather than from an environment variable (36.5 review finding): an unset
    # `COGNITO_USER_POOL_ID` was not in REQUIRED, so it did not skip the run - it
    # silently made the "a personal credential cannot reach hh/" claim
    # unprovable, which is one of the matrix's required proofs.
    sync_parameters = {
        p["ParameterKey"]: p["ParameterValue"]
        for p in sync_stack.get("Parameters", [])
    }
    user_pool_id = sync_parameters.get("UserPoolId", "")
    # The ONE app client that identity pool trusts, from the same stack that
    # wired it. An ID token from any other client is refused before any role is
    # assumed, which is how "no ID token could be vended" used to be the whole
    # of this claim's result.
    personal_client_id = sync_parameters.get("AppClientId", "")
    household_outputs = {
        o["OutputKey"]: o["OutputValue"]
        for o in cfn.describe_stacks(StackName=HOUSEHOLD_STACK)["Stacks"][0].get(
            "Outputs", []
        )
    }
    bucket = sync_outputs["BucketName"]
    identity_pool = sync_outputs["IdentityPoolId"]
    print(f"bucket={bucket} member_role={household_outputs.get('HouseholdMemberRoleArn')}")

    client_id = os.environ["NIXUS_HOUSEHOLD_TEST_POOL_CLIENT_ID"]
    run_tag = f"live-test-{os.environ.get('GITHUB_RUN_ID', 'local')}-{int(time.time())}"
    body = json.dumps({"test": run_tag}).encode("utf-8")

    principals: dict[str, Principal] = {}
    for label in LABELS:
        tokens = sign_in(
            client_id,
            os.environ[f"NIXUS_HOUSEHOLD_TEST_USER_{label}_USERNAME"],
            os.environ[f"NIXUS_HOUSEHOLD_TEST_USER_{label}_PASSWORD"],
        )
        status, payload = call_api("/credentials", tokens.access)
        principals[label] = Principal(label, tokens.access, status, payload)
        print(
            f"  {label}: credentials -> {status} "
            f"access={payload.get('access')} prefix={payload.get('prefix')}"
        )

    a, b, c, d, e, f = (principals[label] for label in LABELS)

    # ---------------------------------------------------------------- the broker
    # 1. A non-member is refused by the BROKER, with no credential at all. This is
    #    the first line of HD-3: isolation starts before S3 is involved.
    record(d.status == 403, "a non-member is refused credentials", f"HTTP {d.status}")
    record(
        d.refused_code == "not_member",
        "and the refusal is not_member, which HD-10 turns into a local copy",
        str(d.refused_code),
    )
    record(
        "access_key_id" not in d.body and "session_token" not in d.body,
        "a refusal carries no credential material",
        ",".join(sorted(d.body.keys())) or "empty",
    )

    for member in (a, b, c):
        record(
            member.status == 200 and member.access == "read_write",
            f"{member.label} is brokered a read-write session",
            f"HTTP {member.status} access={member.access}",
        )

    # ------------------------------------------------- Story 37.1, FR-42: removal
    removed_member_denied_after_900s(e, a, bucket)

    # --------------------------------------------- Story 37.5, FR-41: grace week
    grace_member_is_read_only(f, bucket, run_tag, body)

    record(
        a.household_prefix == b.household_prefix,
        "A and B are brokered into the SAME household",
        f"{a.household_prefix} vs {b.household_prefix}",
    )
    record(
        a.household_prefix != c.household_prefix,
        "A and C are brokered into DIFFERENT households",
        f"{a.household_prefix} vs {c.household_prefix}",
    )
    for member in (a, b, c):
        record(
            (member.household_prefix or "").startswith("hh/"),
            f"{member.label}'s prefix is a household prefix, never an account one",
            str(member.household_prefix),
        )

    s3_a, s3_c = a.s3(), c.s3()
    h1, h2 = a.household_prefix, c.household_prefix
    a_sub = own_sub(a)
    b_sub = own_sub(b)

    # ------------------------------------------------- the household's own prefix
    # Every positive-path call is wrapped (36.5 review finding): an unexpected
    # ClientError here used to abort main() with a traceback, which meant a
    # regression in ONE allow claim silently skipped every DENIAL claim below -
    # the half of the matrix that is release-blocking. A failure is now a recorded
    # failure, and the run continues.
    own_key = f"{h1}log/{run_tag}"
    expect_allowed(
        "A can write its own household's shared log prefix",
        lambda: s3_a.put_object(Bucket=bucket, Key=own_key, Body=body),
        own_key,
    )
    expect_allowed(
        "A can read back its own household's object",
        lambda: s3_a.get_object(Bucket=bucket, Key=own_key)["Body"].read() == body,
        own_key,
    )
    expect_allowed(
        "A can list its own household's prefix",
        lambda: s3_a.list_objects_v2(Bucket=bucket, Prefix=h1).get("KeyCount", 0)
        >= 1,
        h1,
    )
    expect_allowed(
        "B shares that prefix, so a household IS shared storage",
        lambda: s3_a.get_object(Bucket=bucket, Key=own_key) is not None
        and b.household_prefix == h1,
        h1,
    )
    own_projection = f"{h1}members/{a_sub}/{run_tag}"
    expect_allowed(
        "A can write its OWN projection",
        lambda: s3_a.put_object(Bucket=bucket, Key=own_projection, Body=body),
        own_projection,
    )

    # -------------------------------------------------------------- the denials
    cases = [
        # The other household, in every direction. H2's prefix is a UUID A was
        # never told, which is itself part of the isolation - but guessing it must
        # buy nothing, which is what these three prove.
        (
            "an H1 member cannot read H2's objects",
            lambda: s3_a.get_object(Bucket=bucket, Key=f"{h2}owner"),
        ),
        (
            "an H1 member cannot write into H2",
            lambda: s3_a.put_object(Bucket=bucket, Key=f"{h2}log/{run_tag}", Body=body),
        ),
        (
            "an H1 member cannot list H2",
            lambda: s3_a.list_objects_v2(Bucket=bucket, Prefix=h2),
        ),
        (
            "an H2 member cannot read H1's objects",
            lambda: s3_c.get_object(Bucket=bucket, Key=own_key),
        ),
        # HD-8's single-writer rule: the projection and the inbox of a member are
        # theirs alone, enforced by the member_sub session tag.
        (
            "member A cannot write member B's projection",
            lambda: s3_a.put_object(
                Bucket=bucket, Key=f"{h1}members/{b_sub}/{run_tag}", Body=body
            ),
        ),
        (
            "member A cannot write member B's inbox",
            lambda: s3_a.put_object(
                Bucket=bucket, Key=f"{h1}inbox/{b_sub}/{run_tag}", Body=body
            ),
        ),
        (
            "member A cannot delete member B's projection",
            lambda: s3_a.delete_object(Bucket=bucket, Key=f"{h1}members/{b_sub}/x"),
        ),
        # The broker writes the owner pin once, create-only; a device must not be
        # able to repoint the object the sync engine's pin check reads.
        (
            "a member cannot overwrite the household's owner pin",
            lambda: s3_a.put_object(Bucket=bucket, Key=f"{h1}owner", Body=body),
        ),
        # The personal side of the bucket, and the bucket itself.
        (
            "a household session cannot read the account prefix",
            lambda: s3_a.get_object(Bucket=bucket, Key="acct/any/owner"),
        ),
        (
            "a household session cannot list acct/",
            lambda: s3_a.list_objects_v2(Bucket=bucket, Prefix="acct/"),
        ),
        (
            "a household session cannot list hh/",
            lambda: s3_a.list_objects_v2(Bucket=bucket, Prefix="hh/"),
        ),
        (
            "a household session cannot list the bucket root",
            lambda: s3_a.list_objects_v2(Bucket=bucket),
        ),
    ]
    for claim, call in cases:
        expect_denied(claim, call)

    # ----------------------------------- the personal identity-pool role vs hh/
    # HD-3's other half, from the opposite direction: a PERSONAL credential - the
    # identity-pool role, which is what every signed-in user already holds - must
    # not reach household objects at all. The role is `nixus-sync`'s and this
    # story does not touch it; the claim has to hold anyway.
    identity_s3 = personal_session(
        identity_pool, user_pool_id, personal_client_id, a
    )
    if identity_s3 is None:
        record(
            False,
            "the identity-pool role is reachable for the hh/ denial test",
            "no credential could be vended (is the sync stack's AppClientId still "
            "the one the identity pool names?)",
        )
    else:
        for claim, call in (
            (
                "the identity-pool role cannot read hh/",
                lambda: identity_s3.get_object(Bucket=bucket, Key=own_key),
            ),
            (
                "the identity-pool role cannot write hh/",
                lambda: identity_s3.put_object(
                    Bucket=bucket, Key=f"{h1}log/{run_tag}-personal", Body=body
                ),
            ),
            (
                "the identity-pool role cannot list hh/",
                lambda: identity_s3.list_objects_v2(Bucket=bucket, Prefix=h1),
            ),
        ):
            expect_denied(claim, call)

    if failures:
        print(f"live household isolation matrix FAILED with {len(failures)} violation(s)")
        print("RELEASE-BLOCKING: do not ship a desktop build on this stack.")
        return 1
    print(f"live household isolation matrix PASSED ({run_tag})")
    return 0


def own_sub(principal: Principal) -> str:
    """The member's own sub, read from the service rather than from the token.

    `GET /me` answers `member_sub`, which is the value the broker put on the
    session tag - so the keys this script attacks are composed from the same
    string IAM compares against, and a passing denial cannot be an accident of a
    mistyped sub.
    """
    status, payload = call_api("/me", principal.token, method="GET")
    membership = (payload or {}).get("membership") or {}
    sub = membership.get("member_sub")
    if status != 200 or not sub:
        raise SystemExit(
            f"GET /me for {principal.label} answered {status} with no member_sub; "
            "the matrix cannot compose per-member keys without it."
        )
    return str(sub)


def personal_session(
    identity_pool: str, user_pool_id: str, app_client_id: str, principal: Principal
):
    """The identity-pool credentials a signed-in user already holds (sync AD-7).

    Returns None when no credential can be vended, which is reported as a failed
    claim rather than silently skipped: "the personal role cannot reach hh/" is
    one of the matrix's required proofs.

    `app_client_id` is the one `nixus-sync`'s identity pool names in its
    `CognitoIdentityProviders` - the desktop's - read from that stack's own
    parameters. It is deliberately NOT the matrix's client: the identity pool
    refuses an ID token from any client it does not name, and the credential
    this claim is about is the one a REAL signed-in user holds.
    """
    if not user_pool_id or not app_client_id:
        return None
    try:
        tokens = sign_in(
            app_client_id,
            os.environ[f"NIXUS_HOUSEHOLD_TEST_USER_{principal.label}_USERNAME"],
            os.environ[f"NIXUS_HOUSEHOLD_TEST_USER_{principal.label}_PASSWORD"],
            PERSONAL_REDIRECT_URI,
            PERSONAL_SCOPES,
        )
        cognito = boto3.client("cognito-identity", region_name=REGION)
        logins = {f"cognito-idp.{REGION}.amazonaws.com/{user_pool_id}": tokens.id}
        identity_id = cognito.get_id(IdentityPoolId=identity_pool, Logins=logins)[
            "IdentityId"
        ]
        vended = cognito.get_credentials_for_identity(
            IdentityId=identity_id, Logins=logins
        )["Credentials"]
        return boto3.Session(
            aws_access_key_id=vended["AccessKeyId"],
            aws_secret_access_key=vended["SecretKey"],
            aws_session_token=vended["SessionToken"],
            region_name=REGION,
        ).client("s3")
    except (ClientError, KeyError, SystemExit):
        return None


def seconds_until(rfc3339: str) -> float | None:
    """Seconds from now until an RFC 3339 UTC instant, or None if unparseable.

    The contract's `expires_at` is RFC 3339 to the millisecond; `datetime` is
    used rather than `time.strptime` because the latter cannot read `%f`, and a
    silently unparseable timestamp would make FR-42's bound pass vacuously.
    """
    try:
        parsed = datetime.strptime(rfc3339, "%Y-%m-%dT%H:%M:%S.%f%z")
    except ValueError:
        try:
            parsed = datetime.strptime(rfc3339, "%Y-%m-%dT%H:%M:%S%z")
        except ValueError:
            return None
    return (parsed - datetime.now(timezone.utc)).total_seconds()


def removed_member_denied_after_900s(
    removed: Principal, member: Principal, bucket: str
) -> None:
    """Story 37.1 / FR-42: a removed member is denied, and within 900 seconds.

    Two halves, because "denied after credential expiry" is two claims:

      1. the BROKER refuses them now. A removed member's `USER#/MEMBERSHIP`
         pointer was deleted by the removal transaction, so `credentials` answers
         403 `not_member` and `/me` reports no membership - which is exactly the
         signal HD-10 turns into a local copy. The claim is non-vacuous because
         the household's remaining member still sees E's tombstone in their own
         roster: E really was a member of H1, and really is not now.
      2. any session minted BEFORE a removal stops working within
         HOUSEHOLD_CREDENTIALS_DURATION_SECONDS. That is the whole of FR-42's
         bound, and it is a property of the credential the broker mints rather
         than of the removal - so it is proven against a LIVE member's session,
         and the matrix still removes nobody.

    The second half's wait is opt-in (`NIXUS_HOUSEHOLD_MATRIX_WAIT_FOR_EXPIRY`):
    it holds the job for a quarter of an hour, which is not something every
    deploy should pay. The `expires_at` assertion runs on every deploy regardless,
    and it is the half that can regress from a code change.
    """
    record(
        removed.status == 403,
        "a REMOVED member is refused credentials",
        f"HTTP {removed.status}",
    )
    record(
        removed.refused_code == "not_member",
        "and the refusal is not_member, which HD-10 turns into a local copy",
        str(removed.refused_code),
    )
    record(
        "access_key_id" not in removed.body and "session_token" not in removed.body,
        "a removed member's refusal carries no credential material",
        ",".join(sorted(removed.body.keys())) or "empty",
    )

    status, payload = call_api("/me", removed.token, method="GET")
    record(
        status == 200 and (payload or {}).get("membership") is None,
        "and GET /me reports no membership for them",
        f"HTTP {status} membership={(payload or {}).get('membership')}",
    )

    # Non-vacuity: the fixture has to be a REMOVED member rather than a user who
    # was never in a household, or this whole case would pass against D.
    status, payload = call_api("/me", member.token, method="GET")
    roster = ((payload or {}).get("membership") or {}).get("members") or []
    tombstones = [m for m in roster if m.get("status") == "removed"]
    record(
        status == 200 and len(tombstones) >= 1,
        "the household still shows a removed tombstone, so the fixture is real",
        f"HTTP {status} removed_rows={len(tombstones)}",
    )

    # FR-42's bound, from the credential the broker actually minted.
    expires_at = member.body.get("expires_at")
    remaining = seconds_until(str(expires_at))
    record(
        remaining is not None and remaining <= CREDENTIALS_DURATION_SECONDS,
        f"a brokered session expires within {CREDENTIALS_DURATION_SECONDS}s",
        f"expires_at={expires_at} remaining={remaining}",
    )

    if os.environ.get("NIXUS_HOUSEHOLD_MATRIX_WAIT_FOR_EXPIRY") != "true":
        print(
            "  (skipping the 900-second expiry hold: set "
            "NIXUS_HOUSEHOLD_MATRIX_WAIT_FOR_EXPIRY=true to run it)"
        )
        return

    probe = member.s3()
    key = f"{member.household_prefix}owner"
    # Prove the session works NOW, so the denial below is about expiry and not
    # about a key that was never readable.
    try:
        probe.get_object(Bucket=bucket, Key=key)
    except ClientError as error:
        record(
            False,
            "the session under test can read before it expires",
            error.response.get("Error", {}).get("Code", "?"),
        )
        return
    record(True, "the session under test can read before it expires", key)

    time.sleep(CREDENTIALS_DURATION_SECONDS + 30)
    expect_denied(
        "the same session is denied once its 900 seconds are up (FR-42)",
        lambda: probe.get_object(Bucket=bucket, Key=key),
    )


def grace_member_is_read_only(grace: Principal, bucket: str, run_tag: str, body: bytes) -> None:
    """Story 37.5 / FR-41: a `grace` member still READS their household, and writes nothing.

    This is the one access level no other principal in the matrix has, and the
    reason it needs its own live case is that it rests on TWO independent
    documents, neither of which can be checked from the other:

      1. the SESSION POLICY the broker passes to `AssumeRole`, which simply omits
         its write statement for a `grace` member (`src/lib/sts.ts`); and
      2. `HouseholdMemberRole`'s own permission policy, whose two write Sids are
         conditioned on `aws:PrincipalTag/access = read_write` - a tag only the
         broker can set, and only because it holds `sts:TagSession`.

    Effective permissions are the intersection, so a bug in the policy builder
    alone cannot hand a lapsed member a write. Offline tests assert each document
    separately; only this case proves the intersection against the deployed role.

    The reads are asserted FIRST and they are not a formality: the whole point of
    HD-9's grace week is that the lapsed member can still see their household
    (FR-41, and the desktop's read-only experience in 37.6). A case that only
    proved the denials would also pass against a member who had been removed.

    F's household is deliberately NOT H1 or H2: this case writes nothing, but it
    probes keys under its own prefix, and a fixture household whose state other
    cases depend on should not be probed by a case about a different member
    status. It removes nobody and transitions nobody - a `grace` status is set by
    the lifecycle Lambda, never by this script, which holds no table access at
    all.
    """
    record(
        grace.status == 200,
        "a GRACE member is still brokered a session (FR-41)",
        f"HTTP {grace.status} code={grace.refused_code}",
    )
    record(
        grace.access == "read_only",
        "and its access is read_only, never read_write",
        str(grace.access),
    )
    if grace.status != 200 or "access_key_id" not in grace.body:
        # Nothing below can be proven without a session, and a missing one is
        # already a recorded failure rather than something to traceback on.
        record(False, "a grace session was minted to probe", "no credential material")
        return

    prefix = grace.household_prefix or ""
    record(
        prefix.startswith("hh/"),
        "a grace member's prefix is still their household's, not an account one",
        str(prefix),
    )

    s3 = grace.s3()

    # ------------------------------------------------------------- still reading
    expect_allowed(
        "a grace member can LIST their household prefix",
        lambda: s3.list_objects_v2(Bucket=bucket, Prefix=prefix),
        prefix,
    )
    # The household log is what the engine reads to converge, so this is the
    # claim that the read-only week is actually usable. A household with no log
    # object yet would make a Get vacuous, so the LISTING is the allow claim and
    # a Get is attempted only against a key the listing really returned.
    listing = None
    try:
        listing = s3.list_objects_v2(Bucket=bucket, Prefix=prefix, MaxKeys=1)
    except ClientError as error:
        record(
            False,
            "a grace member's listing returned something to read back",
            error.response.get("Error", {}).get("Code", "?"),
        )
    first = ((listing or {}).get("Contents") or [{}])[0].get("Key")
    if first:
        expect_allowed(
            "a grace member can GET an object of their household",
            lambda: s3.get_object(Bucket=bucket, Key=first)["Body"].read() is not None,
            first,
        )
    else:
        print(f"  (no object under {prefix} to read back; the LIST claim stands alone)")

    # ------------------------------------------------------------ writing nothing
    # Every prefix the member role grants a WRITE on for a read_write session,
    # one by one: a condition dropped from one Sid would otherwise be invisible
    # behind another Sid that still denies.
    own_sub_value = own_sub(grace)
    for area, key in (
        ("the shared log", f"{prefix}log/{run_tag}"),
        ("the roster", f"{prefix}roster"),
        ("a head pointer", f"{prefix}head/{run_tag}"),
        ("a blob", f"{prefix}blob/{run_tag}"),
        ("a snapshot", f"{prefix}snap/{run_tag}"),
        ("an ack", f"{prefix}acks/{own_sub_value}/{run_tag}"),
        ("their OWN projection", f"{prefix}members/{own_sub_value}/{run_tag}"),
        ("their OWN inbox", f"{prefix}inbox/{own_sub_value}/{run_tag}"),
    ):
        expect_denied(
            f"a grace member cannot WRITE {area} (FR-41)",
            lambda key=key: s3.put_object(Bucket=bucket, Key=key, Body=body),
        )

    # A DELETE is the other half of both write Sids, and a role that denied the
    # Put while allowing the Delete would let a lapsed member destroy the
    # household's history.
    expect_denied(
        "a grace member cannot DELETE their household's shared history (FR-40)",
        lambda: s3.delete_object(Bucket=bucket, Key=f"{prefix}log/{run_tag}"),
    )
    expect_denied(
        "a grace member cannot DELETE their own projection either",
        lambda: s3.delete_object(
            Bucket=bucket, Key=f"{prefix}members/{own_sub_value}/shared"
        ),
    )

    # And the bound that is not about grace at all still holds: a session is one
    # household's, whatever its access level.
    expect_denied(
        "a grace member still cannot read outside their own household",
        lambda: s3.list_objects_v2(Bucket=bucket, Prefix="acct/"),
    )


# Both Epic 37 cases are now implemented: `removed_member_denied_after_900s`
# (Story 37.1) and `grace_member_is_read_only` (Story 37.5). Nothing is deferred.
EPIC_37_PLACEHOLDERS: tuple[str, ...] = ()


if __name__ == "__main__":
    sys.exit(main())
