# Issue #6233: a multi-machine fleet cannot be bound when the account holds an older fleet; dead `/reset` link

Status: B/C (built, checking) · base `goat2` @ `a59ce1f4d4c711c0b71adca072d9286b55023298` · class C4 (sign-in and account boundary, CLI and daemon error text)

## Problem

A person signed in once with one MacBook, which registered that one-machine fleet (mesh) with the Google account. Later
three Macs, the MacBook among them, joined a fleet that a Mac mini founded, through invites. Signing in on any of the
three now stops at "Kept the existing fleet: this machine is already part of a multi-machine fleet; leave it first"
(`pen/internal/daemon/account_join.go` `soloMeshBlocker` -> `multi_member_mesh`; the CLI says
`... goat2-pen leave first`, `pen/internal/cli/login.go:190`). That protection is right. What is wrong is that
nothing tells the person how to keep the current fleet and bind it to the account, and the two hints that do exist
point at pages that do not exist:

- `pen/internal/daemon/dashboard/app.js:883` and `pen/internal/cli/ls.go:180` link `<login URL>/reset`:
  `https://auth.trygoat.ai/reset` answers 404 (checked 2026-12-17: `/reset`, `/account`, `/account/reset`,
  `/device/reset` are 404, `/device` is the device-code page).
- `pen/internal/cli/login.go:616` (`noMembers`), `pen/internal/daemon/shared.go:94` (`CompromisedNextSteps`),
  `pen/internal/daemon/account.go:454` and `:644` tell the person to "reset the account's machine list" at `/device`
  or "on the sign-in page". That page has no reset.

## Where the reset would live (research)

The login service is not in this repository. `pen/protocol/CONTRACT.md` "Login service" names it "the goat-cloud
login service"; its source is `goat-si/goat-cloud` `apps/goat-cloud/src/worker.ts` (read-only, HEAD 2026-12-13):

- `accounts.mesh_id` is set once, on the first `POST /v1/mesh/register` (`worker.ts:1480`, `... WHERE mesh_id IS NULL`),
  and a register for another mesh answers 409 `mesh_mismatch` (`worker.ts:1376`).
- `POST /v1/device/token` offers `account.mesh_id` as `mesh` whenever it is set, even with zero live nodes
  (`store.ts:197` `buildOfferedMesh`).
- Nothing clears `accounts.mesh_id`: there is no `/reset` page, no reset API, no admin route
  (`/v1/admin/accounts/:id/revoke|limits` only). `POST /v1/mesh/forget` deletes node rows only. The only way out today
  is `DELETE /v1/account`, which also deletes early access.

So a working self-service reset needs a goat-cloud change; this repository cannot add one. The fix here is the client
side: correct, actionable guidance on every surface, and proof that once the account's registration is cleared the
existing sign-in paths bind the current multi-machine fleet without touching it.

## Decisions

1. Keep the fail-closed rule: `soloMeshBlocker`, the CLI `len(cur.View().Members) > 1` refusal and every other T2
   check stay; nothing new can replace or merge a fleet. One order change after the audit: a multi-machine fleet that
   is already bound to an account reports the new blocker `multi_member_mesh_bound` (still a blocker), whose advice is only to
   leave it: no reset advice (it would lead to replacing the binding) and no unbind advice (it changes the whole fleet
   without ending the conflict). Older clients show their generic conflict copy for the unknown value.
2. One wording for the way out, defined once per language. It points at private support, the "Operator and contact"
   section of the privacy policy, which takes support and account requests, and asks the person to write from the
   account's own address and to ask for the fleet registration to be reset instead of the account deleted. It promises
   nothing about what the operator keeps: no reset procedure is confirmed yet.
   - Go: `login.FleetResetHelpURL = "https://trygoat.ai/privacy-policy/#operator"` and `login.FleetResetHelp(meshID)`.
   - Web: `FLEET_RESET_HELP_URL` (same URL) in `cloudAccountCodec.ts` and new `authGate.*` keys in all 9 locales.
3. Surfaces (every one that shows this conflict or a dead reset hint):
   - `pen/internal/cli/login.go` `multiMemberRefusal`: names both ways (leave to join the account's mesh, or keep this
     mesh: ask support, then `goat2-pen login` again, which runs `foundAndBind`); no reset advice for a mesh bound to
     another Google account. `noMembers` uses the same help instead of `/device`.
   - `pen/internal/daemon/account_join.go`: `soloMeshBlockerMessage(blocker, targetMesh)` for `multi_member_mesh` and
     the empty registered fleet's waiting reason name the fleet and both ways, within the host's 240 characters.
     `state`, `blocker` values and every field stay as they were (no wire change).
   - `pen/internal/cli/ls.go` and `dashboard/app.js` (`unforgotten`): the dead `/reset` link is gone; the working way
     is `goat2-pen login` here, which registers this machine so its daemon can forget the removed one.
   - `pen/internal/daemon/shared.go` `CompromisedNextSteps`, `account.go` (`AccountJoin`, `FinishJoin`): the dead
     "machine list" reset is replaced by what works (a revoke makes the registered machines forget it; `goat2-pen ls`
     shows a machine the service still offers).
   - `apps/web/src/auth/AccountMeshJoinPanel.tsx` (sign-in gate and Settings > Account): for `multi_member_mesh` with a
     `targetMeshId`, under the alert, a "Keep this fleet" well: the registered fleet ID with Copy, "Contact GOAT
     support" (desktop bridge when present, else a `_blank` link) and "Sign in again" beside "Back". The alert itself
     says how to join the account's fleet instead. Other blockers render as before; styles from `authGateStyles.ts`.
   - Verification scene `?fake=auth-gate-mesh-conflict-fleet` (`cloudAccountCodec.ts`, `scenes.ts`, `Workspace.tsx`) in
     `e2e/account-auto-join.spec.ts`.
   - `apps/mobile`: no change. Phones never bind a fleet; `QrApprovalSheet` `conflict_non_solo` is about approving
     another computer and its text is accurate. So the PR is not a draft and needs no simulator proof.
   - `crates/goat2-host-*`: no change; `goat2-host-ws` keeps 240 characters of `reason` and drops `bound`, and the new
     reasons fit and the web retry needs no `bound`.
   - `pen/protocol/CONTRACT.md` "Login service": "One mesh per account" says the service has no reset and clients link
     to none; `logintest.Server.Reset` stands for the operator reset.

## Tests (failed on the base, pass now)

| Proof | Where |
|---|---|
| CLI: a 2-member mesh signing in to an account registered with another mesh fails with the same member set, registry and no binding; the error names the registered mesh, `goat2-pen leave`, `FleetResetHelpURL`; after the reset the same login binds the 2-member mesh, the registry lists it and both members keep the same set. A mesh bound to another account gets no reset advice | `pen/internal/cli/login_fleet_reset_test.go` |
| CLI `noMembers` names `FleetResetHelpURL` and no `/device` | `TestLoginWhenEveryMachineOfTheAccountLoggedOutSaysHowToGoOn` (tightened) |
| Daemon: `multi_member_mesh` conflict reason names the fleet and the reset in at most 240 characters, nothing changes; after the reset `AccountLoginComplete` binds the same members (`bound`) and the other member converges. A bound multi-machine fleet reports `multi_member_mesh_bound` with leave advice only (no reset, no unbind). An empty registered fleet's waiting reason names the fleet and the reset | `pen/internal/daemon/account_fleet_reset_test.go` |
| No pen source or dashboard asset says `/reset`, "machine list at", "machine list on the sign-in page" or "/device (after" | `pen/internal/login/deadreset_test.go` |
| Web: the keep-fleet well, fleet ID, support link (desktop bridge too) and "Sign in again"; none of it for `paired_devices` or without `targetMeshId` | `apps/web/src/auth/AccountMeshJoinPanel.fleetReset.test.tsx` |

Fail first on `a59ce1f4d4`: the CLI test stopped at "the refusal does not say" (base text `... goat2-pen leave first`), the
daemon test at the reason ("Leave that mesh first ..."), the dead-link test listed 7 hits in 6 files, and the web
test failed 2 of 4 (no keep-fleet well, no desktop bridge).

## Verification

- `go vet ./...` (pen): clean. `go test ./... -count=1` (pen): every package ok except
  `internal/daemon` `TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure` ("the writer never got going"), which fails
  the same way on the untouched base on this machine (2 of 2 with this change stashed): pre-existing, unrelated.
  The new and existing sign-in tests (`TestDaemonSignIn*`, `TestDaemonAccountLoginFailClosedOnNonSoloMesh`, the CLI
  login tests) pass.
- Web: `vitest` `src/auth/` and the Account settings tests 97/97; `pnpm --filter @goat2/web typecheck` exit 0;
  `pnpm check:i18n` 0 missing / 0 problems; `pnpm check:ratchets` pass; Playwright `e2e/account-auto-join.spec.ts` 2/2.
- Before/After captures of `?fake=auth-gate-mesh-conflict-fleet` (light and dark) are in the PR.

## Audit

Plan review, Astra 6.3 (high, default tier), round 1: FAIL, 1 P1, 4 P2, 1 P3.

- P1: the first plan sent people to post their fleet ID on public GitHub and promised that a reset keeps early
  access, with no confirmed operator procedure. Fixed: private support link (`#operator` section of the privacy
  policy), write from the account's address, no promise about what is kept. The PR body says the operator procedure
  and the goat-cloud reset are still to come.
- P2, bound fleets: `multi_member_mesh` came before `already_account_bound`, so a fleet bound to another account
  would get the reset advice and a later sign-in could replace that binding. Fixed: `soloMeshBlocker` reports a bound
  multi-machine fleet with its own blocker (round 1 code review below), the CLI refusal gives no reset advice for a
  mesh bound to another account; tests for both.
- P2, host: `goat2-host-ws` `sanitize_pen_error` keeps 240 characters of `reason` and does not pass `bound`.
  Fixed: the daemon tests assert every new reason fits in 240 characters (the first draft was 262); the web retry
  path needs no `bound` state (it follows account status).
- P2, proofs: tests compare exact member node-id sets before, after the refusal and after the reset, assert the
  registry and binding are unchanged on refusal, check the other member converges, cover an empty registered fleet and
  a web conflict without `targetMeshId`; the fake reset uses the canonical account id.
- P2, server follow-up: spec extended (below) from GOAT 1 `916b5ccc1b2` `infra/pen-login/src/store.ts:386-413`.
- P3: the empty registered fleet's waiting reason now names the fleet and the reset; the stale
  `stuckforget_test.go` comment is fixed. The web waiting card still shows its generic copy for that case (fix
  forward).

Code review, same reviewer, round 1 on `2170d3a2db`: FAIL, 1 P1, 3 P2, 2 P3; no T2 bypass found.

- P1: reporting a bound multi-machine fleet as `already_account_bound` showed "Unbind or leave", and unbinding changes
  the whole fleet without ending the conflict. Fixed: blocker `multi_member_mesh_bound` with leave-only copy in Go and
  9 locales; daemon and web tests assert no unbind and no reset advice.
- P2: the CLI refusal printed the other account's provider sub. Fixed: "bound to another account", test asserts the sub
  is absent.
- P2: `CompromisedNextSteps` implied `goat2-pen ls` confirms removal. Fixed: "warns when <service> refused to forget it".
- P2 (fix forward): the `FinishJoin` refusal is longer than the 240 characters the host keeps, so its new tail (like
  its old one) only reaches the CLI; reordering that pre-existing message is left for a follow-up.
- P3 (fix forward): a refused desktop opener gives no feedback on the support link; the new well reuses the literal
  paddings of the pending code plate in the same file instead of shared style constants.

## Server-side follow-up (goat-cloud, not this PR)

An authenticated reset of the account's fleet registration, reachable from the verification site after a fresh
provider sign-in, so it works with no registered host left: explicit confirmation, CSRF protection and a single-use
authorization; atomically clear `accounts.mesh_id` (only if it still holds the expected mesh), invalidate earlier
assertions and pending approvals, and fence concurrent register, vouch and token issue with a reset generation;
remove the old mesh's direct and vouched host rows with persisted revocations and retried relay fan-out; keep
identities, early access, limits and phones (and define which fleet a kept phone row belongs to, since
`buildOfferedMesh` lists active nodes by account); answer a stale reset with its own error (clients read
`assertion_used` as already registered). GOAT 1 had this at `916b5ccc1b2` `infra/pen-login/src/web.ts:294-298,351-356`,
`store.ts:386-413`, `api.ts:132-152`. Until it ships, an operator clears the registration by hand.
