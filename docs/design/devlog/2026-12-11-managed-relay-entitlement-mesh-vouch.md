# 2026-12-11 Managed E2EE relay entitlement, activeHosts display, mesh-vouched members, fail-closed relay

Owner-approved 4-step rollout (Jun, 2026-12-11): mesh members that joined by SSH or invite are vouched for by the
signed-in account so every server reaches the managed E2EE relay without its own sign-in, while each one still takes
a `maxHosts` slot. Base: `goat2` @ `adc8c9e2f4`; paired repo `goat-si/goat-cloud` `main` @ `d6e20a4`.

## Audit findings (before)

- `Hosts: 0/100`: goat-cloud `POST /v1/entitlement/refresh` returns no `activeHosts`; pen's `AccountEarlyAccess.HostsUsed`
  is `int,omitempty` read from JWT claims that never carry it; `crates/goat2-host-ws/src/account_status_http.rs` turns a
  missing `hostsUsed` into `0` (`EarlyAccessPayload.hosts_used: u32`), so the web card renders the usage form with 0.
- SSH/invite mesh members have no `mesh_nodes` row, so their PoP refresh answers 403 `node_not_registered`; they reach
  the managed relay only anonymously (`meantToBeReached`, `pen/internal/daemon/reach.go`).
- `pen/internal/relayserver/relayserver.go`: `AllowAnonymousUplink` is dead since `d401049539`
  (`entitlementRequired()` returns only `RequireEntitlement`), and a relay with keys but no `--require-entitlement`
  silently admits token-less uplinks and clients.
- `pen/internal/daemon/daemon.go` uplink `Entitlement` callback strips a `relayAllowed:false` (waitlist) token and
  dials anonymously, so a waitlist node rides the managed relay as if signed out.

## Wire contract: `POST /v1/mesh/vouch` (new)

The signed-in host (the voucher) registers a mesh member's node under its account. Body (JSON):

| field | type | meaning |
|---|---|---|
| `accountId` | string | voucher's canonical account id |
| `meshId` | string | the account's mesh id (must equal `accounts.mesh_id` and the voucher row's `mesh_id`) |
| `memberSignPub` | b64url(32) | member Ed25519 sign key; member nodeId is derived from it |
| `memberNoisePub` | b64url(32) | member Noise static key |
| `name` | string, optional | member name (`isValidName`), default `host-<nodeId[:6]>` |
| `by` | b64url(32) | voucher sign key |
| `ts` | number (ms) | freshness (`withinWindow`) |
| `proof` | b64url(64) | voucher Ed25519 signature over `VouchMessage` |

`VouchMessage = "pen-login/1 mesh-vouch" || accountId || 0x00 || meshId || 0x00 || memberSignPub(32 raw) ||
memberNoisePub(32 raw) || uint64BE(ts)` (Go `login.VouchMessage`, TS `vouchMessage`, shared test vector).

Rules (fail closed):

- Voucher row: `deriveNodeId(by)` is active (`revoked_at IS NULL`) under `accountId`, `device_kind = 'host'`,
  `vouched_by IS NULL` (registered by its own sign-in; a vouched node can never vouch), account `active`, no hard
  revocation for the voucher. Else 403 `voucher_not_eligible` / `account_inactive` / `entitlement_revoked`.
- `meshId` mismatch: 409 `mesh_mismatch`. Member == voucher: 400 `bad_request`.
- Member already active under the same account: 200 idempotent, no slot change, kind and `vouched_by` unchanged.
- Member under another account: 403 `node_owned_by_other_account`; revoked row: 403 `node_revoked`; hard revocation
  on the member: 403 `entitlement_revoked`.
- New member: atomic insert as `device_kind = 'host'` with `vouched_by = <voucher nodeId>`, capped by `maxHosts`
  (same `atomicRegisterMeshNode` limit path). Full: 409 `DEVICE_LIMIT_REACHED` `{deviceKind:"host", limit, activeHosts}`.
  A member with a live `mesh_forget` revocation (removed from the mesh, about 40 min by server clock) is refused 409
  `member_forgotten` `{retryAfterSec}`, in the pre-check and inside the atomic insert; a vouch never clears that
  revocation (round 2: no comparison of the voucher's clock with the server's). Its own sign-in can register it.
- 200 `{ok:true, nodeId, meshId, deviceKind:"host", vouched:true, alreadyRegistered, activeHosts, maxHosts}`. No token
  is returned: the member mints its own nodeId-bound host entitlement with its PoP on `POST /v1/entitlement/refresh`
  (it already knows the account from the mesh binding) and renews it in band (`cap:1:auth-refresh`, #5180).
- Supersede: a member's own sign-in (`/v1/mesh/register` with its assertion) of a row vouched by another account takes
  the row over (old row deleted, `mesh_vouch_superseded` node revocation fanned out). Registering under the same account
  clears `vouched_by`.
- Reverse: unlinking a member is the existing mesh revoke -> `forgetRevoked` -> `POST /v1/mesh/forget` (signed by any
  active node under the account), which deletes the row so `activeHosts` drops and fans out a `mesh_forget` revocation.

`POST /v1/entitlement/refresh` 200 additionally returns `activeHosts` and `activePhones` (counts at mint time). The
JWT stays unchanged (no counts in claims).

## Plan (slices)

| slice | owner | files |
|---|---|---|
| A cloud | terra high | goat-cloud `apps/goat-cloud/src/{worker,store,crypto,types}.ts`, `migrations/0005_mesh_vouch.sql`, tests |
| B host/UI | terra high | `crates/goat2-host-ws/src/account_*`, `apps/web/src/settings/EarlyAccessRedeemCard*`, mobile account settings |
| C relay | terra high | `pen/internal/relayserver`, `pen/internal/cli/relaycmd*`, `pen/install/goat2-pen-relay.service` |
| D node | terra high | `pen/internal/login`, `pen/internal/daemon`, `pen/internal/logintest`, `pen/internal/cli/common.go`, `pen/protocol/CONTRACT.md` |
| review | terra high | independent C4 review of A-D |

## Progress

- Slices A-D landed in `6ca3469b53` (goat) and `8a42ecf` (goat-cloud). Go and TS build the same vouch transcript:
  the Go vector (seed 0x01..0x20, `acct_vector`, member keys 0x11/0x22, ts 1765400000000) is pinned in both
  `pen/internal/login/vouch_test.go` and goat-cloud `test/goat_cloud.test.ts`.
- Coordinator fix: sign-in, register and account-join answers carry no host counts, so the refresh loop refreshes once
  per account to learn them (`entitlementCountsWanted`, RED `TestSignedInNodeFetchesSlotCountsOnce`), then only
  before expiry.
- Review round 1 (terra high) BLOCKED with four P1s and one P2, all fixed in `faf15bc6f8` (goat) and `20df29a`
  (goat-cloud), each with a test that failed first:
  - vouch racing a member's removal: first fenced by signed time (`stale_vouch`), replaced in round 2 (below);
  - a new signed-in machine joining its account's mesh under `--require-entitlement`: its pre-register token
    (relayAllowed:false) is now admitted for client and tunnel sockets to a same-account entitled
    uplink only (no control, never an uplink, ws-ticket or account room), and join/login dials send it instead of
    dialing token-less, which also ends the observe-mode waitlist path on those sockets;
  - forget racing the member's own sign-in: the forget's revocation and delete are bound to the checked owner and
    fan out only when a row went;
  - vouch clearing a newer forget: replaced in round 2, a vouch no longer clears any forget;
  - P2: vouched members are re-vouched (idempotent) every 6 h.

- Review round 2 (final) BLOCKED with three P1s, fixed in `5dc0fe3411` (goat) and `dd71440` (goat-cloud), each
  with a failing-first test:
  - clock-ordered fence: a member with a live `mesh_forget` cannot be vouched at all (409 `member_forgotten`), the
    vouch path clears nothing, and the leader backs off 10 min;
  - lost replies and early returns: the leader journals each vouch as `sending` in `vouches.json` before the call
    and every pass queues a forget for any journaled node that is no longer a member (survives logout);
  - onboarding was any relay-refusing `account` token: goat-cloud now grants the literal `onboarding` scope only at
    sign-in, to a node not registered yet, of an account that may relay and has a free slot of its kind, bound to the
    node, for 10 min; the relay requires that scope (no wildcard), a node id and at most 15 min from `iat` to `exp`.
    Waitlist, relay-disabled and over-quota tokens (`account` alone) grant nothing.
- Known limit: if a different account becomes eligible on the leader before an older account's in-flight journal
  entry reconciles, that entry is dropped. The cloud fence still refuses any vouch landing after the forget, so the
  only effect is a lost duplicate forget for a vouch that committed before the removal, which the removal's own forget
  (`forgetRevoked` on every bound node) already covers.
- No third review round (two-round rule, `AGENTS.md`); each round-2 P1 is closed by a test that failed on
  `faf15bc6f8` / `20df29a`.

## Staged rollout runbook (nothing here was run against production)

1. goat-cloud: `wrangler d1 migrations apply` for `0005_mesh_vouch.sql` (adds a nullable column; old workers
   ignore it), then deploy the worker. Old clients keep working: refresh only gains `activeHosts`/`activePhones`.
2. Ship goat2 clients (pen in the app): Settings shows `Hosts: N/M` once a refresh reports counts, else `Up to M
   hosts`; signed-in hosts start vouching their SSH/invite mesh members, which then mint their own host entitlement.
3. Relays: before installing this binary, every relay with entitlement keys must choose a mode, or it refuses to start.
   Set `GOAT2_PEN_RELAY_ENTITLEMENT_MODE=--allow-anonymous-uplink` in `/etc/goat2-pen-relay.env` (observe) and make
   sure `GOAT2_PEN_RELAY_EXTRA_ARGS` carries the keys and no `--require-entitlement` of its own; then deploy.
4. Observe: `curl -H "Authorization: Bearer <admin token>" http://127.0.0.1:9090/entitlement/observe` on the relay
   host, and the `entitlementObserve` field of the 10-minute `relay` traffic line. Wait until `admittedUplinks`,
   `admittedClients` and `admittedTunnels` stop growing for legitimate nodes (old clients updated, members vouched).
5. Flip Oracle Seoul: remove the override (unit default `--require-entitlement`) and `systemctl restart
   goat2-pen-relay`; watch the `refused*` counters and support reports; roll back by restoring the observe override.
6. Retire or upgrade the auth-less Workers relays so no managed relay admits token-less sockets.
7. Optional per node after the flip: `GOAT2_PEN_STRICT_RELAY_ENTITLEMENT=1` stops signed-out nodes from dialing
   managed relays they would be refused by (LAN/direct unaffected).

### C4 node follow-up (base `6ca3469b53`)

- A successful vouch that races member removal queues a second forget; an old successful vouch is reconciled after
  six hours. The fake registry tracks forget timestamps and rejects stale proofs; the client already preserves
  `stale_vouch` as a `VouchError` and the vouch loop retries it with bounded backoff.
- The first scoped suite exposed a second queue race: deduplicating a forget still in flight let its completion erase
  a later forget. The queue now persists both requests and completes one at a time; a deterministic regression was red
  before the change and it and the removal-race test passed 20 consecutive runs. Focused daemon race detection passed.
- Join dials prefer relay-allowed credentials and otherwise send the account-scoped onboarding token. Finalizing a
  join retains the token until registration or refresh replaces it, allowing the uplink gate to hold the node.
- RED: targeted tests exposed the late-vouch leak, missing six-hour reconciliation, stale proofs accepted by the fake,
  stripped onboarding token and missing onboarding dial credentials. GREEN: the targeted regression tests pass.
- `gofmt -l ./internal`, `go vet ./internal/daemon/... ./internal/login/... ./internal/logintest/... ./internal/cli/...`,
  and `go test ./internal/daemon/... ./internal/login/... ./internal/cli/... -count=1` passed in `pen/`.
- NOT RUN: independent C4 review, cross-platform host checks, full `go test ./...` and final integration CI.


### Review round 2 node fixes

- Persist vouch attempts before registry writes, reconcile removed members into the durable forget queue, and back off `member_forgotten` for ten minutes. The fake registry models the forty-minute server-side revocation fence.
- RED: interrupted committed vouches and forgotten-member retry tests failed against `faf15bc6f8`; GREEN and full verification are reported by the implementation lane.
- Verification: targeted vouch tests, `gofmt -l ./internal`, and `go vet` passed. The join test that used an
  `account`-only waitlist token (it relied on the token being stripped and the join riding the relay anonymously)
  now uses the sign-in's onboarding token and is renamed `TestDaemonAccountLoginPreRegisterOnboardingJWTJoinsSameAccount`.
