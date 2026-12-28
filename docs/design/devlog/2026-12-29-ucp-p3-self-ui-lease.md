# UCP P3: a default-off lease boundary for GOAT's own window (PR-13)

## Goal

Computer use never touches GOAT's own windows. PR-13 adds the boundary that has to exist before that could ever change:
a lease a person accepts, for one thread and one separate window, for at most ten minutes, with nine zones that stay
refused whatever the lease says. The boundary is off. This PR gives no agent access to a GOAT window.

## Baseline & Audit Evidence

Baseline `5fdcd83582` (`origin/goat2`), 2026-12-28. Paths are under `crates/goat2-host-cua/src/cua/`. Read in the code:

- `engine/approve_list.rs:21`: `approved()` refuses an excluded app with `app_excluded` before any approval is asked for.
- `engine/session.rs:127`: `driver_for_thread()` puts an approved app into the driver's manifest, for the whole app, and keeps it there.
- `private_mode.rs:98`: the driver environment and the capture mask exclude GOAT by bundle. Nothing below the host works per window.
- `engine/bind.rs:256`: a GOAT window is refused while it is being bound, so in practice `bind_app` is where an agent meets the refusal.

## Decisions

1. **The lease never lifts `app_excluded`** (lane, reported to the coordinator before the build). The driver admits whole apps. An
   approval that let GOAT in for one isolated window would open the person's own window as well. The lease is judged after the
   call was refused, and it can only replace the refusal with a more precise one (`engine/self_ui.rs`, an error in and an error out).
2. **Nine zones with the coordinator's names**: ApprovalsAndLeases, SecretsAndVault, AuthAndCredentials, TrustRootsAndPairing,
   PermissionEscalation, CodeExecutionAndTerminals, DestructiveAndAudit, ExternalAndPayments, OsEscapeAndShortcuts. The brief said
   nine and listed five groups, so the coordinator sent the list. Each is matched on the route, on every mounted frame and on the call itself.
3. **Settings pages are closed until cleared.** Only `settings/appearance` can be offered. Names are not enough: `integrations` opens the
   MCP page, and `general` shows the voice page with its key field in a tab.
4. **The host says what a window is and shows** (`SelfUiSurfaceSource`), never the call's arguments. A window it cannot fully describe refuses.
5. **One answer, one offer.** The person accepts a hash over every field and a random value. An offer can be used once, and a wrong answer spends it.
6. **Two clocks.** A lease or offer ends by the wall clock or the steady clock, whichever is first. A wall clock set back ends it.
7. **What ends a lease:** computer use off, emergency stop, screen lock (also when the driver reports either), driver drop, the desk
   revoking everything, turn end, a cleared thread. Not a subagent's end, ordinary mouse use, live view changes or `end_foreground`.
   Offers still waiting are dropped by the same events.
8. **Telemetry** (`self_ui_missing_control_frame`, host log): one event per judged call with thread, lease, window, method, outcome and zone. The route
   appears only when a person accepted it by name.
9. **New refusal codes** `self_ui_hard_excluded` (detail: the zone) and `self_ui_lease_refused` (detail: the reason), both hard stops, both audited as excluded.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ucp-p3-self-ui-lease` | UCP P3 SelfUiLease lane | `crates/goat2-host-cua/**`, this file | `05b005bc9b` (+ devlog commit) (2026-12-28) |

## Verification Proofs

On `05b005bc9b`, Linux x86_64, observed:

- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-cua`: exit 0, 1319 passed, 0 failed, 10 ignored (baseline: 1289 passed, 10 ignored).
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-host-cua -- -D warnings`: exit 0. An earlier run was killed (SIGKILL) while it
  compiled `goat2-contracts` with little memory free on the worker; the same command passed when repeated.
- `cargo fmt --all -- --check`: exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `.dSYM` in `target/`: 0.
- `scripts/check-layers.py`: 0 violations. `crates/goat2-host-core`: no change.
- Guards broken on purpose, one at a time, each caught by a failing test: zone check, call check, steady clock, primary window, screen lock, turn end, app
  identity (bound and in `bind_app`), remote caller, offer random value, revocation during an offer, driver-reported stop and lock, desk revoke-all, effect check.
  These ran before the last review fixes, which changed id matching and offer pruning and have their own tests.
- Plan audit by an independent read-only agent, two rounds: two P1 in the plan, both fixed before any code. Code review by another, two rounds: no P0
  or P1; every P2 and P3 fixed. The fixes for round two were not reviewed again.
- `scripts/disk-preflight.sh`: 177 GB free; it reports that this worker has no `kache` and no OpenSSL headers.

NOT RUN: tests on macOS and Windows; `pnpm check:ratchets` (`node_modules` is not installed on this worker); builds of the crates that depend on
`goat2-host-cua`; a packaged app. No UI changed.

### Follow-up on PR #7702 (2026-12-28)

The coordinator's cross-model review of `e06481a7d3` reported one P1 and one P2, both confirmed in the code and fixed in `423a04427b`:

- **P1:** the zone check read only `modifiers`, while `desktop/guards/keys.rs:215` and `input_log.rs:145` also read `modifier`. A shortcut under
  that name was judged as in scope. No call got through, because `app_excluded` still refused it. Both names are checked now.
- Same cause, found while fixing it: `dispatch: "foreground"`, `deliveryMode` and nested foreground flags were missed. The check now shares
  `leases::foreground`.
- **P2:** a refused bind with an empty `bundle_id` beside `bundleId`, or with an app mention, could be taken for GOAT's.

The tests for the P1 and the P2 failed before their fixes. The foreground cases sit in the P1 test, which stopped at its first
case, so they were not seen failing on their own. On `423a04427b`: crate tests 1321 passed, 0 failed, 10 ignored; Clippy with `-D warnings` exit 0.

## Open Gaps

1. **Nothing turns this on.** No issuer, no window source and no switch exist, so the lease API has no caller outside tests and an agent still hears
   `app_excluded`. The PR that adds them must check that computer use is on, not stopped and the screen unlocked, both when it offers and when it grants.
2. **Opening a leased window needs a driver limit per window** and the judgement repeated right before each input is sent.
3. **P2, older than this PR:** `input()` checks the app's identity and not whether the process is GOAT's (observe and find text do both). A driver
   row without a bundle id binds as `pid N` (`engine/bind.rs:631`). Not seen in practice. A fix also affects apps an agent starts itself.
4. **The zone table needs upkeep.** A new sensitive panel with an unknown name refuses unless a person accepts that name.
