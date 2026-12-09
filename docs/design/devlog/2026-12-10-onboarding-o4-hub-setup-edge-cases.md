# 2026-12-10 — Lane O4: 'Set as Hub' (허브로 설정하기) & Hub/Spoke Role Onboarding Edge Cases (Host + Web/Desktop + Mobile)

- **Base SHA:** `be05a99539b` (`origin/goat2`)
- **Branch:** `goat/7b9962bd`
- **Work Class:** `C3` (Control-plane HTTP surface + shared Hub eligibility policy + Web/Desktop & Mobile Hub role / failover UX)
- **Owner Directive:** Complete Hub role onboarding & failover journey all the way through live connected state across Host, Web/Desktop, and Mobile (`Set as Hub`, Hub badge & plain-language explanation, laptop sleep warning, handoff confirmation, offline Hub failover/recovery, ineligible-machine guards, Mobile paired to Hub vs non-Hub, Mobile offline Hub recovery banner, all 9 locales).

---

## 1. Zero-Overlap Boundary

| Excluded Surface / Owner | Excluded Files (Do NOT Edit) | Coordination |
|---|---|---|
| PR `#4871` | `apps/web/src/fleet/AddMachineDialog.tsx`, `AddMachineDialog.test.tsx` | Untouched. |
| Auto-pen-join | `pen/internal/daemon/account.go` (and all `pen/` Go files) | Untouched. |
| Lanes O1 / O2 / O3 | `CloudAuthGate*`, `FirstRunIdentityGate*`, `WelcomePopup*`, `CodeJoin*`, `DevicesSection*`, `account_http.rs` | Untouched. |
| Host facade / core monoliths | `crates/goat2-host-core/src/core/{commands,mod}.rs`, `crates/goat2-host/src/*`, `crates/goat2-control/src/{node,state}.rs` | Untouched. `crates/goat2-host-mesh/src/control_plane/handle.rs` gets ONLY `pub(super)` visibility on existing `active_node` / `fleet_home` (0 new logic in `handle.rs`; all new Rust logic lives in new file `crates/goat2-host-mesh/src/control_plane/hub_ops.rs` < 400 lines). `crates/goat2-host-core/src/control/fleet_http.rs` deduplicates repeated HTTP auth/size/JSON boilerplate via a shared `handle_json_post` helper so `host-core-src-lines` is net <= 0. |

---

## 2. A-Gate Round 1 Folded Constraints (Mandatory Invariants for Phase B)

Every P0/P1 finding from A-Gate Round 1 (`thr_cbca852571c20f5d50629ccaa5609606`) is folded into this revised design:

1. **No fake live `Disabled -> Active` bootstrap & honest `controlPlane` vs `home` distinction (P0-1, R2 P1-1):** Because `pen_service.rs` snapshots `control_plane.is_active()` at boot and `crates/goat2-host/src/*` is out of bounds, a disabled control plane CANNOT become a Pen-visible Raft member mid-run. When `ControlPlaneState::Disabled`, `POST /api/fleet/home` honestly refuses with HTTP `409 Conflict` (`code: failed_precondition`, `reason: "control_plane_disabled"`). On Web, key the "control plane disabled" explanation strictly off `controlPlane === null` (NOT `home === null`!). When `controlPlane !== null` (`healthy` or `reconnecting`) and `home === null`, the cluster is active with no Hub assigned yet: render voters from `controlPlane.voterNodeIds` and allow the first legal **"Set as Hub"** (no `confirmSwitch` required when no Home is set yet).
2. **No in-place `start_new_home` hot-swap on `data_dir/control`; honest follower forwarding & quorum check (P0-2, P1-9, R2 P1-2):** Because `start_new_home` refuses an existing lineage folder and `ControlPlaneHandle.shutdown_tx` is one-way, emergency takeover divides cleanly into two honest cases:
   - **Previous Hub offline/unreachable WITH a live leader/quorum** (normal 3/5-voter failover where old Hub died and remaining majority still leads): `POST /api/fleet/home` with `confirmTakeover: true` commits `Command::SetHome { machine }` through `propose_or_forward` (zero lineage fork, zero split-brain). Never treat `has_quorum != Some(true)` as quorum loss (followers report `has_quorum: None`); refuse only on `Disabled`, `Stopped`, `Failed`, `Superseded`, `QuorumLost`, `NoLeader`, or a `NoLeader`/forward error from `propose_or_forward`.
   - **Leadership transfer honesty (3-way result, R3 P1 folded):**
     1. Target IS this node AND this node is already the Raft leader -> do NOT call `transfer_leader`; return `leaderTransferRequested: false, handoverPending: false` (already leading).
     2. This node is leader AND target is a DIFFERENT voter AND caught up (`metrics.replication` matched >= `last_log_index`) -> call `node.raft().trigger().transfer_leader(target_raft_id)` and return `leaderTransferRequested: true, handoverPending: false`.
     3. This node is a follower OR target is a different voter still catching up -> do NOT call `transfer_leader` (avoids election-timeout write stall); return `leaderTransferRequested: false, handoverPending: true` so the UI honestly notes that Home is recorded and leadership hands over automatically via `HomeReclaim` once the new Hub catches up and stays steady (~5 min).
   - **Total quorum loss (`QuorumLost` / `NoLeader`) or `Superseded` lineage**: `POST /api/fleet/home` honestly refuses (`quorum_lost_restart_required` / `control_plane_superseded`) instead of corrupting `data_dir/control` or running overlapping lineage forks. The Web UI renders an explicit recovery banner explaining why writes are paused and how to restore quorum.
3. **Voter-membership enforcement & fleet facts passed from `fleet_http.rs` (P0-3, P1-8, R2/R3 P2):** `Command::SetHome` alone does not verify membership. `fleet_http.rs` reads `WsHost::fleet(&host)` and fails closed (`fleet_unavailable`) if `None` or `Err`; otherwise passes `&FleetSnapshot` into `hub_ops::set_hub_home` / `step_down_hub_home` (preserving clean crate layering). Host `hub_ops.rs` MUST:
   - Reject any target `node_id` that is NOT an active Raft voter in the cluster's current membership (refusing learners/observers, refusing self when local `status().role == Witness`, rejecting offline, switched-off `enabled == Some(false)`, `update_needed`, or critical pressure `sample.disk.level == HostPressureLevel::Critical || sample.pressure.level == HostPressureLevel::Critical`; missing `sample` is unknown, not critical).
   - Require an odd voter count (`voters.len() % 2 == 1`).
   - On `post_decommission`, preserve `redact_host_value` before `surface_to_http`.
4. **Strict HTTP mutation gate (P0-4):** All new routes (`POST /api/fleet/home`, `POST /api/fleet/home/step-down`) AND existing POST mutations in `fleet_http.rs` route through one shared `handle_json_post<T, F>` gate that strictly enforces in order:
   1. `fleet_auth_ok(headers, &state.ui_token)` BEFORE reading or parsing body (`401 Unauthorized`),
   2. `CONTENT_LENGTH > FLEET_MUTATION_MAX_BODY_BYTES` check (`413 Payload Too Large`),
   3. `axum::body::to_bytes(body, FLEET_MUTATION_MAX_BODY_BYTES)` (`413 Payload Too Large`),
   4. `serde_json::from_slice::<T>` where `FleetSetHomeBody` and `FleetStepDownBody` use `#[serde(rename_all = "camelCase", deny_unknown_fields)]` (`400 Bad Request`),
   5. Host-side confirmation enforcement: switching from an existing online Home without `confirmSwitch: true` returns `409 Conflict` (`confirm_switch_required`); taking over from an offline/unreachable Home without `confirmTakeover: true` returns `409 Conflict` (`confirm_takeover_required`),
   6. `attach_origin_cors(&state.http_guard, headers, &mut resp)` on every response.
5. **Step-down leader + voter-set check (P1-5, R2 P2):** `POST /api/fleet/home/step-down` verifies on the host that:
   - This node is currently the Raft leader (`metrics.state == ServerState::Leader`; otherwise refuses `not_current_leader`),
   - The Raft voter set has another voter (`voters.len() >= 3`; refuses 1-voter fleet with `cannot_step_down_solo`),
   - The target voter (explicit `targetNodeId` or first online, enabled, non-outdated, non-disk-critical standby voter from the passed `FleetSnapshot`) is eligible (otherwise refuses `no_online_standby_voter`),
   - Commits `Command::SetHome { machine: target_machine_id }` and triggers `transfer_leader(target_raft_id)` only if caught up (else returns `leaderTransferRequested: false, handoverPending: true`).
6. **Reactive Mobile `setHub` & write-before-atom order (P1-6, R2 P2):**
   - Add a shared reactive atom `storedHubIdAtom` (in `apps/mobile/src/features/connection/hubEnvironment.ts`, seeded lazily from `readStoredHubEnvironmentIdSync()`).
   - `setHubEnvironment(environmentId)` **awaits** `HubEnvironmentStore.setHub(environmentId)` FIRST (completing the synchronous `setStringSync` catalog write), and **only after it succeeds** updates `storedHubIdAtom` in `appAtomRegistry` so `syncHomeEnvironment()` reads the new hub from `readStoredHubEnvironmentIdSync()`.
   - `hotShellPersistenceTriggerAtom` in `apps/mobile/src/state/shell.ts` includes `hub=${storedHub ?? ""}` from `get(storedHubIdAtom)`, so `syncHomeEnvironment()` fires immediately whenever the user switches Hub — while remaining strictly gated by `if (!catalog.isReady) return;`, preserving the P1-10 late-hydration guard.
   - `useStoredHubEnvironment` subscribes to `storedHubIdAtom` (syncing on focus load), so Machines, Machine Detail, Fleet Switcher, Home, and `WorkspaceConnectionTitle` all reflect the new Hub in the same render without removing the previous machine.
7. **Quiet-window gate on Mobile `OfflineHubRecoveryBanner` (P1-7):**
   - Gate `OfflineHubRecoveryBanner` on BOTH `catalogReady === true` AND a `QUIET_RESUME_MS` (5,000 ms) debounce when the Hub drops (matching `WorkspaceConnectionTitle.tsx:86-119`), displaying immediately only once the 5s hold elapses or `hubFailover.failedOver === true` (which is already >= 10s). Zero cold-boot flash, zero brief-reconnect flicker.
8. **Static `gt("...")` literals & existing test locks (P2-10, P2-11):**
   - All new `gt("...")` calls in `apps/mobile/src/**` use static string literals with matching ICU placeholders across all 9 mobile catalogs (`catalogs.test.ts` green).
   - Preserve `MachinesSettingsPage.test.tsx:363-367` (when `onSetHome` is omitted and no live host HTTP config is active, transfer buttons remain honestly disabled) and `MachinesSubpages.solo.test.tsx:47-75` (solo machine hides voter/Hub controls and never fabricates quorum).

---

## 3. 4-Layer Vertical Wiring Table (PABCD Gate)

| Layer | Component / Path | Concrete Change & Proof |
|---|---|---|
| **1. Core / Logic** | `crates/goat2-host-mesh/src/control_plane/hub_ops.rs` (new, < 400 lines), `packages/goat2-client/src/hubPolicy.ts` (new, pure TS, zero DOM/React/RN imports) | Pure eligibility & guard logic in Rust (`evaluate_set_home`, `evaluate_step_down`, `set_hub_home`, `step_down_hub_home`) and pure shared TS policy in `@goat2/client` (`classifyMachineFormFactor`, `isSleepProneMachine`, `evaluateWebHubCandidate`, `evaluateMobileHubState`). |
| **2. Contracts / Host** | `crates/goat2-host-mesh/src/control_plane/{mod.rs,handle.rs,hub_ops.rs}`, `crates/goat2-host-core/src/control/fleet_http.rs` | Reuses existing `FleetSnapshot.home` & `FleetSnapshot.controlPlane`. Adds `POST /api/fleet/home` and `POST /api/fleet/home/step-down` through shared `handle_json_post` gate (auth-before-body, 64 KiB cap, `deny_unknown_fields`, CORS, host-side `confirmSwitch`/`confirmTakeover` checks, immediate `host.notify_host_status()` wake). Refactoring `fleet_http.rs` keeps `host-core-src-lines` net <= 0. |
| **3. Client / Web / Mobile UI** | `apps/web/src/fleet/fleetControlClient.ts`, `apps/web/src/settings/machines/{HubRoleControls.tsx,MachinesSubpages.tsx}`, `apps/web/src/settings/{MachinesSettingsPage.tsx,SettingsRouteContent.tsx}`, `apps/web/src/fleet/FleetMode.tsx`, `apps/web/src/i18n/translations/*/settings.machines.json` (9 locales); `apps/mobile/src/features/connection/{hubEnvironment.ts,useStoredHubEnvironment.ts,ConnectionEnvironmentRow.tsx,OfflineHubRecoveryBanner.tsx}`, `apps/mobile/src/state/shell.ts`, `apps/mobile/src/features/settings/{SettingsEnvironmentsRouteScreen.tsx,SettingsEnvironmentDetailRouteScreen.tsx}`, `apps/mobile/src/features/fleet/FleetSwitcherSheet.tsx`, `apps/mobile/src/features/home/HomeRouteScreen.tsx`, `apps/mobile/src/i18n/translations/*.json` (9 locales) | **Web**: Live `onSetHome` + `onStepDown` wired from `SettingsRouteContent` & `FleetMode` when live host HTTP config is present; monochrome `Hub` badge on list/detail/summary/subpage (suppressed on solo); 1-line plain-language Hub concept explanation; 1-click "Set as Hub" on Machine Detail & Hub subpage with laptop sleep warning, handoff confirmation (active threads + mobile routing), offline-Hub takeover confirmation (when quorum alive) or honest quorum-lost/superseded recovery banner, and inline disabled explanations (offline, switched off, low disk, outdated, non-voter/worker). **Mobile**: Clear `Hub` vs secondary role badge & 1-line Hub explanation (suppressed on solo); 1-tap "Set as Hub" on any paired machine WITHOUT deleting the old machine (updates `HubEnvironmentStore` + `storedHubIdAtom` + `syncHomeEnvironment` safely, with laptop sleep warning & handoff confirmation); `QUIET_RESUME_MS`-gated `OfflineHubRecoveryBanner` on Home, Machines, and Fleet Switcher with 1-tap switch or 1-tap promote to Hub. |
| **4. Defaults / Verification** | Red-first Rust, `@goat2/client`, Web Vitest & Mobile Vitest tests + Playwright Light/Dark Web screenshots (`1280x800`) + Release Hermes `GOAT Dev iPhone` Simulator screenshots paired to isolated scratch host | `cargo test` (`cargo-slot.sh`), `cargo clippy --all-targets -- -D warnings`, `pnpm --filter @goat2/client test`, `pnpm --filter @goat2/web test`, `pnpm --filter @goat/mobile test`, `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `catalogs.test.ts`, `node scripts/check-discipline.ts origin/goat2 HEAD`, `scripts/pr-evidence-upload.sh`. |

---

## 4. Audit & Verification Log

- **A-Gate (`thr_cbca852571c20f5d50629ccaa5609606`, `codex / xai/grok-4.7 xhigh`, Rounds 1–3):**
  - R1: 4 P0s + 5 P1s + 2 P2s folded (no mid-run `Disabled -> Active` bootstrap; no live `start_new_home` hot-swap on `data_dir/control`; voter membership + caught-up leadership transfer; strict HTTP gate auth-before-body / 64 KiB cap / `deny_unknown_fields` / CORS / host confirmation; leader + 3-voter step-down check; reactive Mobile `storedHubIdAtom` + `shell.ts` trigger; `QUIET_RESUME_MS` 5s quiet window on `OfflineHubRecoveryBanner`; voter-based eligibility).
  - R2: 2 P1s + 5 P2s folded (`controlPlane === null` vs `home === null` initial Set as Hub; follower `has_quorum: None` + caught-up check; local `Witness` refusal; `WsHost::fleet` fail-closed; await `setHub` before atom update; preserve decommission redaction).
  - R3: 1 P1 + 4 P2s folded (3-way transfer result when target is self leader -> `(false, false)`; `HostPressureLevel::Critical` check on `sample.disk.level` / `sample.pressure.level`; `metrics.replication` caught-up check).
- **C-Gate (`thr_2db23d628427486e7a2d5fea072926a9`, `codex / xai/grok-4.7 xhigh`, Rounds 1–3):**
  - R1: 0 P0, 2 P1s (`canStepDownWebHub` shared predicate refusing switched-off/offline/unhealthy Hubs + host-side `not_current_home`/`hub_not_online` step-down guards; `controlPlanePresent` strictly keyed off `snapshot.controlPlane`), 3 P2s folded (`check_set_home_response` enforcing `Response::HomeSet` vs `Response::StateFull`; distinct `control_plane_stopped`/`control_plane_failed` reasons; fail-closed empty `voterNodeIds`).
  - R2: 0 P0, 1 P1 (`let (_, resp) = node.propose_or_forward(...)` tuple destructure before `check_set_home_response`).
  - R3: **`VERDICT: PASS`** (0 P0, 0 P1).

### Fresh Verification Results (Exact Head)

- `cargo test -p goat2-host-mesh --lib control_plane::hub_ops`: **PASS** (5 passed, 0 failed)
- `cargo test -p goat2-host-core --lib control::tests::fleet_home_http_routes_enforce_gate_and_wake_fleet_watch`: **PASS** (1 passed, 0 failed)
- `cargo clippy -p goat2-host-mesh -p goat2-host-core --all-targets -- -D warnings`: **PASS** (0 warnings)
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: **0**
- `pnpm --filter @goat2/client test src/hubPolicy.test.ts` + `pnpm --filter @goat2/client typecheck`: **PASS** (7 passed, 0 failed)
- `pnpm --filter @goat2/web typecheck` + `vitest run --project unit src/settings/MachinesSettingsPage.test.tsx src/settings/machines/ src/fleet/fleetControlClient.test.ts src/fleet/fleetControlMeta.test.ts`: **PASS** (7 files, 57 passed, 0 failed)
- `pnpm --filter @goat2/web exec playwright test e2e/hub-role-controls.spec.ts`: **PASS** (2 passed, 0 failed)
- `pnpm --filter @goat/mobile typecheck` + `vp test run --project unit` (`hubEnvironment`, `OfflineHubRecoveryBanner`, `hubFailover`, `one-hop-demand.registry`, `catalogs`, `hermesRuntimeSafety`, `SettingsEnvironmentsRouteScreen`, `FleetSwitcherSheet`): **PASS** (8 files, 67 passed, 0 failed)
- `pnpm check:i18n`: **PASS** (9 locales, 8131 keys, 0 missing, 0 new hard-coded UI text)
- `pnpm check:ratchets`: **PASS** (all ratchets green; `host-core-src-lines` net lower, `file-lines-over-1000: 0/0`, `react-compiler-bailouts: 0/0`, `goat2-client-impure-imports: 0/0`)
- Mobile Release Hermes Simulator build (`node scripts/mobile-testflight.ts --simulator`): **BUILD SUCCEEDED**, booted past splash on iOS Simulator with 0 JS errors; 3 paired multi-machine Hub screens captured via GOAT Phone Use (`device.open` + `device.screenshot`) and uploaded to the PR.
- Web Playwright Light & Dark evidence (`1280x800`): 3 screens captured (`Set as Hub` Light/Dark with laptop warning + active-thread confirmation, and `Machines › Home` Dark offline-Hub recovery + disabled reasons) and uploaded to the PR.
- `NOT RUN:` Full workspace `cargo test --workspace`, Windows/Linux cross-platform CI (runs via GitHub Actions on PR head), and live multi-host Pen 2 physical-network cluster soak.
