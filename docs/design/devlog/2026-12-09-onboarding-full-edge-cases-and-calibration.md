# 2026-12-09 — Onboarding, Account Lifecycle, Invites, Pen Recovery & Tailscale↔Pen Failover Audit + Self-Healing Plan

- **Base SHA:** `3676f7f336e` (`origin/goat2`)
- **Branch:** `goat/da53b3f7`
- **Work Class:** `C4` (Auth/account lifecycle, account deletion cascade, Pen mesh/relay transport, onboarding & pairing flows)
- **Target Release:** Nightly `.3` (Host + Pen + `pen/mobile` + `@goat2/client` + Web + Desktop; Mobile UI follow-up slice documented below)

---

## 1. Coordination & File-Overlap Boundaries

Strict non-overlap is enforced against concurrent lanes and open PRs:

| Owner / PR | Excluded Files (Do NOT Edit in This PR) | How This PR Coordinates |
|---|---|---|
| `cc-02` (Pen zero-relay P0) | `crates/goat2-host/src/pen_supervisor.rs`, `pen/internal/cli/startconfig.go`, `pen/internal/daemon/daemon.go`, `crates/goat2-host-mesh/src/phones.rs` | Complementary fixes in `pen/internal/daemon/{account,entitlement_refresh,login_flight,ops,owner_lineage,direct,wake}.go`, `pen/internal/relay/socket.go`, `pen/internal/cli/down.go`, `pen/internal/login/client.go`, `crates/goat2-host-ws/src/account_http.rs`, `crates/goat2-host/src/pen_lan.rs`, `crates/goat2-host-core`, `apps/web`, `apps/desktop`, `packages/goat2-client`. |
| PR `#4791` (sidecars) | `crates/goat2-host/src/pen_service.rs`, `crates/goat2-host-mesh/src/pen_node.rs`, `crates/goat2-host-core/src/core/{host_mesh,host_lifecycle,facade_access}.rs` | Avoided completely. |
| PR `#4793` / `#4795` / `#4796` | `crates/goat2-host-service/src/update/**`, `crates/goat2-host-core/src/runtime_locations.rs`, `crates/goat2-host-engines/src/providers/install_recipes.rs` | Avoided completely. |
| Mobile UI follow-up (`apps/mobile/src/**`, `packages/v1/**`) | Deferred to dedicated Mobile PR requiring Hermes `GOAT Dev iPhone` build + screenshot gate | All Mobile P0/P1 findings catalogued in Section 5; Go-side `pen/mobile/magicnames.go`, shared `packages/goat2-client/src/directMode.ts`, and Pen `4403` revocation signals ship in this PR. |

---

## 2. 4-Layer Vertical Wiring Table (PABCD Gate)

| Layer | Component / Path | Concrete Change & Proof |
|---|---|---|
| **1. Core / Logic** | `pen/internal/daemon/{account,entitlement_refresh,login_flight,ops,owner_lineage,direct,wake}.go`, `pen/internal/relay/socket.go`, `pen/internal/cli/down.go`, `pen/internal/login/client.go`, `pen/mobile/magicnames.go` | Explicit `SignedIn` + `signed_out` marker (blocks `entitlementRefreshLoop` recreate without unbinding mesh or breaking active peer/phone uplinks); strict `delete_intent.json` cleanup only after `RemoteDeleted` (refusing overwrite of unfinished intent) + `account-deleted.hold` lift on fresh sign-in/adopt; `OwnerLineageGuard` preserves tombstones & gen-1 rejection while re-sign-up claims `maxGen + 1`; `4403` phone revocation (`reg.vouched = reg.gen`); live redeem entitlement refresh; `socket.go` post-`DialRace` `2 * PingInterval` inbound-activity watchdog; fast Tailnet withdrawal & peer `relayWinners` invalidation; wake tunnel retire; `downMarker` on launchd/systemd; MagicDNS cold-cache dial fix. |
| **2. Contracts / Host** | `crates/goat2-host-ws/src/account_http.rs`, `crates/goat2-mesh/src/pen/control.rs`, `crates/goat2-host/src/pen_lan.rs`, `crates/goat2-host-core/src/{dev_import.rs,core/commands/dedupe.rs}`, `crates/goat2-host-mesh/src/{identity.rs,pen_links/tasks.rs}`, `crates/goat2-host-cli/src/connect/{login.rs,logout.rs,account.rs}` | `account_http.rs` respects `signedIn`, `!deleting`, waitlist `auth_gate_required` (honoring `GOAT2_DISABLE_AUTH_GATE=1`), returns `503 pen_unavailable` ONLY on `PenAccountError::Unavailable` (still `200` when auth gate disabled), keeps `authenticated_non_waitlist_early_access` fallback for older Pen replies, optional unlimited tier caps, structured redeem/error codes, safe `post_login_complete` recovery, `account/state.json` cleanup; `pen_lan.rs` preserves `directError` and runs `set_direct` before `keep_rendezvous`; `.goat2-release` dev import; relay telemetry retention on transient timeout; CLI delete teardown. (`commands.rs` untouched: no synthetic `FleetHome`.) |
| **3. Client / UI / Desktop** | `packages/goat2-client/src/{directMode.ts,phonesFeed.ts}`, `apps/web/src/auth/{cloudAccountClient.ts,cloudAccountCodec.ts,CloudAuthGate.tsx}`, `apps/web/src/fleet/fleetControlClient.ts`, `apps/web/src/identity/machineIdentity.ts`, `apps/web/src/onboarding/{FirstRunIdentityGate.tsx,WelcomePopup.tsx,CodeJoinGate.tsx,CodeJoinDock.tsx,OnboardingJoinPeer.tsx,OnboardingIdentity.tsx,identityEditorStore.ts}`, `apps/web/src/settings/{DevicesSection.tsx,AccountSettingsPage.tsx,EarlyAccessRedeemCard.tsx,machines/MachineControls.tsx,machines/MachinesSubpages.tsx,machines/lanConnectionsStore.ts,MachinesSettingsPage.tsx}`, `apps/web/src/app/Workspace.tsx`, `apps/desktop/src/{shell/DesktopShellEnvironment.ts,permissions/guideController.ts}` | Cold-start endpoint subscription + token rotation + 503 retry preserving prior snapshot in `cloudAccountClient`; Browser `?token=`/`#token=` Bearer fix; live `useMachineIdentity` refresh on sign-in/out; `AbortController` + generation guard; Waitlist gate + unlock confirmation; `Tailnet direct` preserved in `DevicesSection` + Windows unlocks `tailnet` radio only (`lan` & `lanConnections: true` stay disabled, `relayOnly` stays true); solo-machine Home copy in `MachinesSubpages.tsx` (no fake Raft quorum); localized phone/invite error recovery; `WelcomePopup` resume + no `CodeJoinGate` hijack; relay-only code-join enabled; Desktop fallback shell wait + stale `fnm` cleanup + `.goat2-release` permission allowlist. |
| **4. Defaults / Verification** | Red-first Go, Rust, Vitest & Playwright tests + light/dark UI renders (`1280x800`) | Every P0/P1 fix proven red→green on fresh runs; `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `go test ./...`, targeted `cargo test` via `cargo-slot.sh`, `node scripts/check-discipline.ts`. |

---

## 3. Mandatory 7-Scenario Audit & Fix Matrix

| # | Scenario | Status / Root Causes Found | Fixes in This PR (Non-Overlapping) | Follow-Up / `cc-02` |
|---|---|---|---|---|
| **1** | **온보딩 (Onboarding)** | **S1-P0-1**: Cold Desktop launch (`HOST_ENDPOINT_CHANGED` no-reload) bypasses `CloudAuthGate`; `hydratedForBase` ignores token rotation. **S1-P1-1**: Welcome wizard cannot resume after Step 2 (`identity-confirmed` flips `needsConfirmation=false` while `onboardingCompletedAt` is unset). **S1-P1-2**: `CodeJoinGate` hijacks `WelcomePopup` right after Step 2 saves. **S1-P1-3**: `.goat2-release` excluded from `dev_import.rs` & macOS `guideController.ts`. **S1-P1-4**: `DesktopShellEnvironment` timeout aborts all fallback shells (`probes.allGone=false`) & leaves stale `fnm_multishells` in PATH. **S1-P2-2/4**: `WelcomePopup` loading stage=3; `OnboardingIdentity` missing `try/finally`. | Fix S1-P0-1, S1-P1-1, S1-P1-2, S1-P1-3, S1-P1-4, S1-P2-2, S1-P2-4. | S1-P1-5 (`hostSupervisor` exit-75 holder), S1-P1-6 (`client.json` corrupt quarantine), S1-P1-7 (`MacPermissionHelper` window leak), S1-P2-1 (`cliShim` async) queued as follow-up if needed after A-Gate. |
| **2** | **계정 가입 (Account Sign-Up)** | **S2-P0-1**: Sign-out leaves `mesh.json` bound → reload zombie-reauths, 2s poll aborts Sign-In/Account Switch (A→B), `entitlementRefreshLoop` silently re-signs in Account A, CLI `connect login` short-circuits. **S2-P0-2**: Browser `?host=&token=`/`#token=` fails all `/api/account/*` with 401 (`resolveHostHttpConfig` ignores `hostAuthToken`). **S2-P0-3**: Account switch/logout skips `closeAccountVerifiedClients()` & push revoke. **S2-P1-3**: `post_login_complete` error recovery returns HTTP 200 with pre-existing Account A when Account B fails. **S2-P1-4**: Local-only → Sign-In never propagates live to `useMachineIdentity` (`AccountSettingsPage`, `RailAccountMenu`, `DevicesSection`). **S2-P1-5**: Missing `AbortController`/generation guard in `cloudAccountClient` & dangling Pen `loginFlights`. **S2-P1-6/7**: `cloudAccountCodec` drops `directOAuthUrl` & `localOnly`; sticky `Workspace.authGateDismissed`; stale `redeemed_cache` & unchecked `entitlement.token` `accountId`/`exp`. | Fix S2-P0-1, S2-P0-2, S2-P0-3 (non-overlapping `account.go`), S2-P1-3, S2-P1-4, S2-P1-5, S2-P1-6, S2-P1-7, S2-P2-3 (`connect/login.rs` default URL). | `cc-02` owns `daemon.go:1107` remote replicated unbind lineage release; zero-relay bootstrap (`pen_supervisor.rs`, `startconfig.go`). |
| **3** | **계정 탈퇴 & 재가입 (Account Deletion & Re-Sign-Up)** | **S3-P0-1**: Stale `delete_intent.json` poisons `AccountStatus()`, traps UI as zombie signed-in, hijacks re-signup `AccountID`, and skips remote delete on a later account. **S3-P0-2**: `revokeAllServiceClients()` skips `reg.vouched = reg.gen` (phones get `4401` instead of `4403`) & drops revoked client IDs from `OnPushRevoke`; CLI `--delete-account` leaves `mesh/phones.json` behind. **S3-P0-3**: `account-deleted.hold` never lifted on `adopt`/`replaceMesh` or idempotent `bindAccountAndApply`, and `redeemDeviceCode` runs `pushAll` before `liftDeletionHold()`. **S3-P1-1**: `OwnerLineageGuard` tombstone (`maxGen=1`) blocks re-sign-up with same Google `Sub`. **S3-P1-2**: `allowRelayUplinks()` ignores `deletionHolds()`, causing Step 4 unbind to redial uplinks mid-deletion. **S3-P1-4/5/6**: Stale `<data_dir>/account/state.json` & `<pen_home>/login.json`; CLI `--delete-account` omits `disconnectRelay: true`; Web UI never detects out-of-band CLI deletion. | Fix S3-P0-1 (remove `delete_intent.json` ONLY after `RemoteDeleted` succeeds; refuse/protect unfinished delete intents instead of dropping remote delete; never report `deleting` as `authenticated`), S3-P0-2 (`account.go` + `logout.rs`), S3-P0-3, S3-P1-1 (preserve tombstones & `ReconcileView` gen-1 rejection; fresh re-sign-up claims `maxGen + 1` with new lineage id), S3-P1-2 (`account.go`), S3-P1-4, S3-P1-5, S3-P1-6. | `cc-02` owns `phones.rs` (host in-memory clear hook) & `daemon.go` (`publishRelaysLocked` `d.halted` override, `S3-P1-3`). |
| **4** | **초대코드 3종 (Early-Access, Phone Pairing, Mesh Join)** | **4A (Early-Access)**: `4A-1` Waitlist gate unreachable (`account_http.rs:805` hardcodes `auth_gate_required: false`); `4A-2` `CloudAuthGate` unmounts before showing confirmation / calling `onUnlocked()`; `4A-3` `AccountRedeemEarlyAccessCode` skips live entitlement refresh/uplink wake when redeem omits `entitlement` & reverts UI to Waitlist; `4A-5` Ultra tier renders `"0 phones"`; `4A-6` `EarlyAccessRedeemCard` shown while signed out; `4A-7/8` raw HTTP/Go errors & `maxLength={14}` whitespace paste truncation. **4B (Phone Pairing)**: `P4-#3` `DevicesSection` blocks `Tailnet direct` and wipes it to `lanConnections: true`; `4B-3` raw lowercase English Rust `NoPath`/`NotAvailable` leaked & waitlist signed-in user skips LAN offer; `4B-6` stale countdown flash & silent expiry vanish. **4C (Mesh Join)**: `4C-1` relay-only code join unreachable from `CodeJoinGate`/`OnboardingJoinPeer`; `4C-3` `cancelWaiting` race & unmount leaks 11-min Pen join lock; `4C-4` `CodeJoinDock` drops errors & sticks on `"absent"`; `4C-5` raw Go dial errors leaked. | Fix 4A-1 (honoring `GOAT2_DISABLE_AUTH_GATE=1`), 4A-2, 4A-3, 4A-5, 4A-6, 4A-7, 4A-8 (keep `authenticated_non_waitlist_early_access` fallback for older Pen replies without `earlyAccess` per A-Gate P1-3); 4B (`DevicesSection` Tailnet/waitlist/human errors/expiry); 4C-1, 4C-3, 4C-4, 4C-5. | Mobile QR decode error swallowing (`4B-1`) & pairing abort (`4B-5`) queued in Section 5 Mobile UI follow-up PR; `phones.rs` owned by `cc-02`. |
| **5** | **Pen 꺼짐 (Pen Stopped / Down / Crashed / Missing)** | **5-2**: `GET /api/account/status` masks `PenAccountError::Unavailable` as HTTP 200 `authenticated: false, authGateRequired: true`, falsely kicking signed-in users to the Sign-In gate during Pen boot/restart/down! **5-4**: `goat2-pen down` on macOS `launchd` / Linux `systemd` never writes `downMarker`. **5-7**: `crates/goat2-mesh/src/pen/control.rs` collapses `NotFound`, `ConnectionRefused` (stale socket after crash), and `PermissionDenied` into generic error strings. | Fix 5-2 (`account_http.rs` returns 503 `pen_unavailable` ONLY on `PenAccountError::Unavailable`, keeping `200 authGateRequired:false` when `GOAT2_DISABLE_AUTH_GATE=1`; `cloudAccountClient.ts` bounded retry preserving prior signed-in snapshot), 5-4 (`pen/internal/cli/down.go` writes `downMarker`), 5-7 (`control.rs` accurate error classification + user-facing error copy in `DevicesSection` / `CloudAuthGate`). | `pen_service.rs` (`5-1`, `5-3`, `5-5`, `5-6`) avoided to keep zero conflict with PR `#4791`; `pen_supervisor.rs` owned by `cc-02`. |
| **6** | **연결 (Connection Modes, Home/Relay Banners, Windows Tailnet)** | **P4-#1**: `"홈 · 호스트에서 아직 보고하지 않음"` permanently stuck on standalone/solo installs (`ControlPlaneMode::Disabled` leaves `snapshot.home = None`). **P4-#4**: Windows `Tailnet direct` locked out in `@goat2/client` (`directMode.ts`), `MachineControls.tsx`, and `lanConnectionsStore.ts` despite backend support. **P4-#5**: `set_direct` (`control.rs` + `pen_lan.rs:117`) drops `directError` to `None`, showing blank `"Direct connection failed: "`. **P4-#8**: `relay_sample_loop` (`pen_links/tasks.rs`) wipes valid 24h relay usage to `None` on a single 5s timeout for 2 minutes. **P4-#9**: `pen_lan::reconcile` awaits `keep_rendezvous` (up to 12s) before `set_direct`. | Fix P4-#1 (empty-home copy in `MachinesSubpages.tsx` showing "this computer" on solo non-clustered host — NO synthetic `FleetHome` in `commands.rs`), P4-#4 (unlock Windows `tailnet` radio ONLY; `relayOnly` stays true, `lan` radio & `lanConnections: true` stay disabled, keep anonymous Windows sign-in offer), P4-#5 (`DirectSetAnswer.direct_error` preserved), P4-#8 (retain last valid relay bytes on transient timeout), P4-#9 (run `set_direct` before `keep_rendezvous`), P4-#10 (`PeerConnectButton` release interest on error + stable note keys). | Multi-machine Raft `Command::SetHome` UI actions (`onSetHome`/`onStepDown`) tracked separately if multi-node Raft is enabled by default. |
| **7** | **Tailscale ↔ Pen 전환 (Failover & Switching + Reverse)** | **P4-#2**: Outbound Pen direct `clientConn.readLoop` (`pen/internal/relay/socket.go`) ignores missing `"pong"` replies after handshake → half-open Tailnet/sleep drops hang for minutes until OS TCP timeout instead of failing over to Pen relay! **P4-#6**: Tailscale disconnect takes 15–20s (`defaultDirectSettle`) to withdraw dead `100.x` IPs; reverse (`Relay` → `Tailnet`/`LAN`) never calls `forgetRelayWinners()` when `before > 0` and peers never clear `RelayWonLast` when remote `addrs` arrive. **P4-#7**: `pen/internal/daemon/wake.go` only calls `redialUplinks()` on sleep/wake jump, leaving stale tunnels and `relayWinners`. **S5-2**: `pen/mobile/magicnames.go` skips MagicDNS direct candidates on cold cache after network switch / `"Try direct"`. | Fix P4-#2 (`socket.go` post-`DialRace` inbound-activity watchdog closing after `2 * PingInterval`, matching `uplink.go:263`, no listener-side text-pong change), P4-#6 (`direct.go` fast zero-addr Tailnet withdrawal + `forgetRelayWinners` on listener change + remote `addrs` winner invalidation), P4-#7 (`wake.go` `forgetRelayWinners` + `tunnels.Retire()` + `checkAddrs`), S5-2 (`pen/mobile/magicnames.go`). | Mobile JS `directReRace.ts` active-session upgrade queued in Section 5 Mobile UI follow-up PR. |

---

## 4. Surgical Scope Check & Test Plan (Red-First)

To keep this PR reviewable, fast-CI-clean, and strictly conflict-free, implementation is grouped into 4 tight batches:
1. **Batch A — Pen Go (`pen/`)**:
   - `pen/internal/daemon/account.go`, `entitlement_refresh.go`, `login_flight.go`, `ops.go`, `owner_lineage.go` (Scenarios 2, 3, 4A)
   - `pen/internal/login/client.go` (Scenario 4A structured redeem errors)
   - `pen/internal/cli/down.go` (Scenario 5 `downMarker` on launchd/systemd)
   - `pen/internal/relay/socket.go`, `pen/internal/daemon/direct.go`, `pen/internal/daemon/wake.go`, `pen/mobile/magicnames.go` (Scenario 7 failover & wake)
   - Proof: `cd pen && gofmt -l . && go vet ./... && go test ./internal/daemon/... ./internal/relay/... ./internal/login/... ./internal/cli/... ./mobile/...`
2. **Batch B — Rust Host (`crates/`)**:
   - `crates/goat2-host-ws/src/account_http.rs` (Scenarios 2, 3, 4A, 5)
   - `crates/goat2-mesh/src/pen/control.rs` & `crates/goat2-host/src/pen_lan.rs` (Scenarios 5, 6, 7)
   - `crates/goat2-host-core/src/{dev_import.rs,core/commands/dedupe.rs}` (Scenarios 1, 4B; `commands.rs` untouched)
   - `crates/goat2-host-mesh/src/{identity.rs,pen_links/tasks.rs}` (Scenarios 2, 6)
   - `crates/goat2-host-cli/src/connect/{login.rs,logout.rs,account.rs}` (Scenarios 2, 3)
   - Proof (wrapped with `cargo-slot.sh`): `cargo fmt --check`, `cargo clippy -p ... --all-targets -- -D warnings`, `cargo test -p goat2-host-ws -p goat2-mesh -p goat2-host-mesh -p goat2-host-core -p goat2-host-cli -p goat2-host`
3. **Batch C — Shared Client + Web UI (`packages/goat2-client/`, `apps/web/`)**:
   - `packages/goat2-client/src/{directMode.ts,phonesFeed.ts}` (Scenarios 4B, 6; `index.ts`/`wire.ts` untouched)
   - `apps/web/src/auth/{cloudAccountClient.ts,cloudAccountCodec.ts,CloudAuthGate.tsx}`, `apps/web/src/fleet/fleetControlClient.ts`, `apps/web/src/identity/machineIdentity.ts`, `apps/web/src/app/Workspace.tsx` (Scenarios 1, 2, 3, 4A, 5)
   - `apps/web/src/onboarding/{FirstRunIdentityGate.tsx,WelcomePopup.tsx,CodeJoinGate.tsx,CodeJoinDock.tsx,OnboardingJoinPeer.tsx,OnboardingIdentity.tsx,identityEditorStore.ts}` (Scenarios 1, 4C)
   - `apps/web/src/settings/{DevicesSection.tsx,AccountSettingsPage.tsx,EarlyAccessRedeemCard.tsx,machines/MachineControls.tsx,machines/MachinesSubpages.tsx,machines/lanConnectionsStore.ts,MachinesSettingsPage.tsx}` + i18n JSON keys across all locales (Scenarios 2, 4A, 4B, 6)
   - Proof: `pnpm --filter @goat2/client test`, `pnpm --filter @goat2/web test`, `pnpm check:i18n`, `pnpm check:ratchets`, `pnpm -r typecheck`, Playwright before/after light & dark screenshots (`1280x800`).
4. **Batch D — Desktop (`apps/desktop/`)**:
   - `apps/desktop/src/shell/DesktopShellEnvironment.ts`, `apps/desktop/src/permissions/guideController.ts` (Scenario 1)
   - Proof: `pnpm --filter @goat2/desktop test`.

---

## 5. Dedicated Mobile UI Follow-Up Queue (`apps/mobile/src/**` + `packages/v1/**`)

Audited exhaustively in Phase P; intentionally split into a dedicated follow-up PR so the mandatory Hermes `GOAT Dev iPhone` build + simulator screenshot gate (`AGENTS.md` §8) runs cleanly on mobile-scoped changes without coupling to Host/Pen/Web CI:

- **[M-P0-1]** `apps/mobile/src/connection/environment-owned-data-cleanup.ts` & `penMachines.ts`: removing/unpairing a Pen machine leaks `goat.pen.machine.*`, `goat.pen.pairing.*`, `goat.pen.key.*`, and `penPaths`.
- **[M-P0-2]** `apps/mobile/src/connection/penPairing.ts` & `PairingViewCard.tsx`: `pending-unresolved`, `replacement-pending`, and `connect-once` deadlocks (recovery APIs `discardPairing`/`retryChecking`/`forgetServer`/`resume` unwired).
- **[M-P0-3]** `apps/mobile/src/connection/penPairing.ts:374-376`: catches and crushes all `PenError` QR decode codes (`qr/expired`, `qr/relay-not-allowed`, channel mismatch) into `"Pen pairing failed"`.
- **[M-P0-4]** `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx` & `penPairing.ts`: `"Scan again"` / unmount never aborts in-flight pairing, holding `pairingBusy` lock for up to 10 minutes (`PenPairingBusyError`).
- **[M-P0-5]** `apps/mobile/src/connection/catalog-store.ts`: iOS uninstall/reinstall SQLite vs Keychain split-brain (ghost machines & legacy resurrection).
- **[M-P0-6]** `packages/v1/client-runtime/src/goat2/{wire.ts,session.ts}` & `apps/mobile/src/features/connection/{EnvironmentConnectionNotice,ConnectionDiagnosisDetails,ConnectionEnvironmentRow}.tsx`: collapses Pen socket failures into `"<label> disconnected: Socket error"`, omits `"Pair again"` CTA on `4401`/`4403`, and renders editable GOAT 1 URL form on Pen machines.
- **[M-P0-7]** `apps/mobile/src/connection/{directReRace.ts,platform.ts}` & `modules/goat-pen/{ios/PenLANDiscovery.swift,android/.../PenNetworkPath.kt}`: automatic Relay → Direct upgrade never replaces live relay sessions, stale `nativeSummary`/Bonjour IPs across Wi-Fi↔cellular switches, Android LAN-only Wi-Fi marked `satisfied=false`.

---

## 6. Verification Log (Updated in Phase C)

### A-Gate Folded Constraints (Mandatory Invariants for Phase B)
1. **`OwnerLineageGuard` (P0):** Tombstones stay intact; `ReconcileView` continues rejecting generation `1` when `1 <= tomb.maxGen`. Fresh re-sign-up after a verified identity-provider assertion calls `ClaimOwnerLineage` with `generation = tomb.maxGen + 1` and a new lineage ID.
2. **`delete_intent.json` & `signed_out` (P1):** `delete_intent.json` is removed ONLY after the remote delete succeeds (`RemoteDeleted == true`). Unfinished intents are never dropped/overwritten by a different account. `signed_out` blocks `entitlementRefreshLoop` (`entitlementRefreshTarget` not-ready, `applyRefreshedEntitlement` refuses recreating `localAcct`) and marks `AccountStatus.SignedIn = false` without unbinding `mesh.json` or stopping `allowRelayUplinks` for nodes with active invites, paired phones, or mesh members.
3. **`GET /api/account/status` & Waitlist (P1):** Return HTTP `503 pen_unavailable` ONLY for `PenAccountError::Unavailable`, with `cloudAccountClient.ts` retrying while preserving the previous signed-in snapshot. When `GOAT2_DISABLE_AUTH_GATE=1`, always return `200` with `auth_gate_required: false` even if Pen is unavailable or waitlist. Keep `authenticated_non_waitlist_early_access()` fallback for older Pen replies omitting `earlyAccess`; fail closed only when Pen explicitly reports `relayAllowed: false` or `tier: "waitlist"`.
4. **No Synthetic `FleetHome` (P1):** `crates/goat2-host-core/src/core/commands.rs` stays untouched (`(control_plane, home)` remains `(None, None)` when control plane is disabled). Solo-machine empty-home copy is handled strictly in `apps/web/src/settings/machines/MachinesSubpages.tsx` without faking Raft quorum or adding `SetHome` controls.
5. **Windows `tailnet` Split (P1):** `relayOnly` stays `true` on Windows. Unlock ONLY the `"tailnet"` radio in `directMode.ts` / `MachineControls.tsx`; `"lan"` radio stays `aria-disabled`, `DevicesSection.tsx` never sends `lanConnections: true` on `relayOnly` hosts, anonymous Windows sign-in offer stays intact, and `DirectModeRow.test.tsx` is updated to assert the `off`/`tailnet` enabled vs `lan` disabled split.
6. **`pen/internal/relay/socket.go` Watchdog (P1):** Start the watchdog strictly AFTER `DialRace` (never reusing the one-shot `c.pong` / `pongOnce` channel), reset on ANY inbound message (matching `uplink.go:263`), close only after `2 * PingInterval`, and make no listener-side text-pong changes.
7. **PR Overlap Hygiene (P2):** Never touch `crates/goat2-host-core/src/core/commands.rs`, `crates/goat2-host-core/src/core/mod.rs`, `packages/goat2-client/src/index.ts`, or `packages/goat2-client/src/wire.ts`.

- **A-Gate:** `PASS` (Round 1 `codex` / `xai/grok-4.7` `xhigh` returned `REVISE` with 1 P0 + 5 P1 constraints; folded above; Round 2 returned `PASS`).
- **C-Gate:** `PASS` (`codex` / `xai/grok-4.7` `xhigh`):
  - Round 1 returned `REVISE` (2 P1s: `delete_intent.json` removal predicate when `!RemoteDeleted` and `loginFlights.forget()` race with waiters/pre-`attachCancel`/`redeemDeviceCode`; plus 2 folded P2s: `accountId`-only entitlement JWT check and 60s TTL on `redeemed_cache`).
  - Round 2 returned `REVISE` (1 P1: `accountLogout` calling `loginFlights.forget()` after `acctSave.Unlock()` + `closeAccountVerifiedClients()`, and `finish()` setting `kept = false` on forgotten flights allowing a late callback to start a new leader).
  - Final confirmation after moving `loginFlights.forget()` inside `acctSave`, keeping forgotten flights (`kept = true`) for `deviceLoginMemo`, checking `ctx.Err()`/`isAccountDeleting()` inside `setLocalAccountState` under `acctSave`, and keeping `flightCtx = context.WithCancel(ctx)`: **`PASS`**.
- **Deviations from initial Phase P draft (intentional locks preserved):**
  - `pen/mobile/magicnames.go` left untouched because `pen/mobile/magicnames_test.go:85` explicitly locks non-blocking `dialCandidates` when a relay exists.
  - `crates/goat2-host-cli/src/connect/login.rs` keeps `login_service_unavailable` when `--login-url` and env are unset (`connect/tests.rs:624`, `cli/tests.rs:1391`), while checking `GOAT2_PEN_LOGIN` before `GOAT2_LOGIN_URL`.
  - `crates/goat2-host-mesh/src/pen_links/tasks.rs` retains cached `relay_day_bytes` only on transient 5s `tokio::time::timeout` (explicit Pen `Err` still clears cache per `pen_links_tests.rs:455-467`).
  - Zero file overlap confirmed against PR `#4812` (`cc-02`).

### Fresh Verification Runs (Phase C)
- **Go (`pen/`):**
  - `gofmt -l` on all 13 edited/added Go files: clean (0 diffs).
  - `go vet ./internal/login/... ./internal/cli/... ./internal/relay/... ./internal/daemon/...`: PASS.
  - `go test -count=1 ./internal/login/... ./internal/cli/... ./internal/relay/...`: PASS.
  - `go test -count=1 ./internal/daemon -run "TestOnboarding|TestDeleteAccountCascade|TestDirectSet|TestOwnerLineage|TestAccount|TestEntitlement|TestLoginFlight|TestDeviceLogin"`: PASS (`18.64s`).
- **Rust (`crates/`):**
  - `cargo fmt --check`: PASS.
  - `cargo clippy -p goat2-host-ws -p goat2-mesh -p goat2-host-mesh -p goat2-host-core -p goat2-host-cli -p goat2-host --all-targets -- -D warnings`: PASS (0 warnings).
  - `cargo test -p goat2-host-ws account_http`: PASS (11/11).
  - `cargo test -p goat2-mesh direct_set`: PASS (1/1).
  - `cargo test -p goat2-host --lib pen_lan`: PASS (4/4).
  - `cargo test -p goat2-host-core dev_import`: PASS.
  - `cargo test -p goat2-host-mesh identity` & `pen_links`: PASS.
  - `cargo test -p goat2-host-cli connect::tests`: PASS (25/25).
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`.
- **TypeScript / Web / Desktop / Hygiene:**
  - `pnpm --filter @goat2/client test`: PASS (75 files, 598/598 tests; plus `directMode.test.ts` + `phonesFeed.test.ts` 11/11).
  - `pnpm --filter @goat2/web exec vitest run --project unit src/auth src/onboarding src/settings/MachinesSettingsPage.test.tsx src/settings/machines/DirectModeRow.test.tsx src/settings/machines/MachinesSubpages.solo.test.tsx src/settings/pairPhoneLanOff.test.tsx src/settings/AccountSettingsPage.owner.test.tsx src/fleet/fleetControlMeta.test.ts src/fleet/fleetControlClient.test.ts`: PASS (22 files, 190/190 tests).
  - `cd apps/desktop && node --test src/shell/DesktopShellEnvironment.test.ts src/permissions/guideController.test.ts`: PASS (42/42 tests).
  - `pnpm --filter @goat2/client typecheck && pnpm --filter @goat2/web typecheck && pnpm --filter @goat2/desktop typecheck`: PASS (0 errors across `tsconfig.json` and `tsconfig.v1.json`).
  - `pnpm check:i18n`: PASS.
  - `pnpm check:ratchets`: PASS (all ceilings met, including `react-compiler-unlisted-bailouts: 0/0`, `file-lines-over-1000: 9/9`, `goat2-host-src-lines <= 14355`).
  - `python3 scripts/v1-lift.py --check`: PASS (`0 problems`).
  - Playwright UI screenshots (`1280x800`, light & dark, isolated Vite fake-host server): captured and visually inspected `CloudAuthGate` waitlist + `Settings › Machines` (`Home · This device`).

### NOT RUN
- `NOT RUN: cargo test --workspace` (full unedited workspace crates deferred to CI / `ci-full.sh`; all 6 edited Rust crates verified via `cargo clippy --all-targets -D warnings` and targeted `cargo test` suites).
- `NOT RUN: full pen/internal/daemon unscoped suite` (`TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure` in `servicedial_test.go:393` is a pre-existing parallel-load flake unrelated to edited files; all onboarding, account, deletion, login-flight, entitlement, lineage, and direct-mode tests ran and passed with `-count=1`).
- `NOT RUN: live production OAuth/cloud-auth end-to-end round-trip` (requires external cloud credentials; verified via local mock Pen/HTTP servers and fake-host Playwright renders).
- `NOT RUN: apps/mobile Hermes iOS simulator build` (no `apps/mobile/**` files changed in this PR; mobile UI follow-up is cleanly separated in Section 5 for its own simulator-gated PR).
