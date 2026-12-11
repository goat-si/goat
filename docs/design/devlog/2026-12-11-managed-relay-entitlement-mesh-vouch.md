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
  A new vouch clears a prior `mesh_forget` revocation of that node (as register does).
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

- (in progress) slices dispatched.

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

