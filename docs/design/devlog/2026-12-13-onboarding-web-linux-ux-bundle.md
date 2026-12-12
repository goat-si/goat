# Onboarding and Web/Linux UX bundle: #5563 favicon, #5564 physical iOS 503 recovery, #5566 IME Escape

## Goal

Three Devin E2E findings on `goat2`, fixed in one PR (`Closes #5563, Closes #5564, Closes #5566`):

- #5563: local Web (`pnpm --filter @goat2/web dev:host`) shows the GOAT 2 tab icon and `GET /favicon.ico` answers 200 with ICO bytes, so a fresh Chrome profile logs no 404.
- #5564: when physical iPhone/iPad discovery answers 503, Settings > Phone & Devices says what to do next in all 9 locales: a Linux machine that cannot reach usbmuxd gets a specific step, every other failure gets a generic retry and diagnostics step. Works for this machine and for another machine in the mesh.
- #5566: Escape pressed to cancel a CJK IME composition (`isComposing` or `keyCode === 229`) no longer dismisses the first-run and machine onboarding dialogs; a plain Escape still closes them.

## Baseline & Audit Evidence

Baseline `origin/goat2` `a99696f0cce6` (2026-12-13, includes #5582 sharded opt-in CI). Issues read in full with `gh issue view <n> -R goat-si/goat`.

- Observed (read now): `apps/web/index.html:3-16` has no icon link; `apps/web/public` holds `_headers`, `artifact-shell.html`, `live-visual-shell.html`, `theme-boot.js` and no favicon. `apps/web/public/_headers:1-8` sets `Cache-Control: no-store` for `/*`; `/assets/*` detaches it for an immutable rule.
- Observed: `scripts/lib/brand-assets.ts:103-139` (verbatim GOAT 1 file) targets `apps/web/public/favicon.ico`, but only `apps/mobile/app.config.ts:5` imports the file (`rg brand-assets`), so no GOAT 2 web script writes that path.
- Observed: `crates/goat2-host-device/src/physical_ios/native_backend.rs:252-267` turns an unreachable usbmuxd probe (`crate::device::usbmuxd_attached_ios_devices() == None`, `device/mod.rs:647-681`: connect, 300 ms timeout or protocol error) into `SidecarUnavailable(String)`; `physical_ios/mod.rs:137-206` maps it to `sidecar_unavailable`, 503, "Device service unavailable"; `physical_ios/stream_proxy.rs:232-251` adds `hint` only from `device::physical_ios_recovery_hint(code)` (`device/agent.rs:78-104`), which has no entry for `sidecar_unavailable`.
- Observed: web `apps/web/src/state/device.ts:130-177` reduces the error body to `Error(message)`; `apps/web/src/state/query.ts:23-28` reduces the Cause to a string; `apps/web/src/device/DeviceSettingsScreen.tsx:569-577` renders only `settings.deviceSettings.physicalScanUnavailable` and Refresh.
- Observed: remote path `DeviceSettingsScreen.tsx:242-300` -> `device_settings` `physicalIosList` -> `crates/goat2-host-core/src/core/commands/device_settings.rs:86-89` -> `crates/goat2-host-device/src/device/settings_remote.rs:13-21` (`Result<Value, String>`); `CommandError.details` (`crates/goat2-contracts/src/subscribe/command_types.rs:166-176`) already crosses Pen 2 and `crates/goat2-host-core/src/ws/remote_settings.rs:456-462` keeps it (redacted).
- Observed: `isImeComposingEvent` (`apps/web/src/ui-state/ime.ts:19-25`) is missing from the Escape branches of `apps/web/src/onboarding/CodeJoinGate.tsx:217`, `OnboardingIdentity.tsx:126`, `WelcomeShell.tsx:26`, `MenuBarResidencyPrompts.tsx:141`, `apps/web/src/fleet/AddMachineDialog.tsx:217`, `apps/web/src/settings/setup/SetupChecklistDialog.tsx:86`, `apps/web/src/settings/onboarding/OnboardingDiagnosticsBanner.tsx:176`, `apps/web/src/fleet/FleetMachineSshRecovery.tsx:21`.
- GOAT 1 (`916b5ccc1b2`, via the architect): `apps/web/index.html:10` declares a 32 px PNG favicon; `apps/web/src/components/CommandPalette.escape.ts:9-13` checks `isComposing` and 229 before Escape.

## Plan (P, 2026-12-13)

Class **C3**: #5564 crosses goat2-host-device -> HTTP error body -> host-core remote command -> web state -> UI; it adds an additive wire field (`recovery` in the 503 body, `details.recovery` on the remote error) without changing any existing field, code or status. #5563 and #5566 alone are C1/C2. One work phase (WP1), one PR.

Loop-spec: archetype satisfy-spec (verifier-defined). Trigger: coordinator dispatch of the three Devin E2E issues. Goal: the three user-visible fixes above. Non-goals: an IME sweep of Escape handlers outside first-run and machine onboarding (settings and fleet management dialogs stay for a follow-up), macOS/Windows-specific recovery ids, `apps/mobile`, the release brand icon overrides, merging (the coordinator merges). Verifier: the commands in Verification below. Stop: Ready PR whose opt-in CI (`ci:rust-test`, `ci:rust-full`, `ci:web`) and PR Evidence are green on the exact head, then `origin.report` completed. Memory: this entry. Outcomes: DONE, BLOCKED (CI or infra red for an unrelated reason, reported with the run), NEEDS_HUMAN. Escalation: a P0/P1 left after two review rounds, disk preflight refusal, or a CI failure outside this diff.

### Decisions (architect proposal D1-D5, main dispositions)

- D1 favicon, accepted: `apps/web/public/favicon.ico` packs `assets/goat2/goat2-16.png` and `goat2-32.png` byte for byte as two PNG ICO entries (2.0 KB; `goat2-windows.ico` is 27 KB with 256 px entries). `apps/web/index.html` links `/favicon.ico` (absolute so deep SPA routes resolve; Vite rewrites it for `build:prototype` `--base=./`, checked on the emitted HTML). Amended: the 1-day cache rule is kept because the issue asks for caching; it detaches the global `no-store` with `! Cache-Control` like `/assets/*`. The ICO is checked by its bytes, never by MIME alone.
- D2 host error, accepted Linux-only: `PhysicalIosRecovery::UsbmuxdUnreachable` (id `usbmuxd_unreachable`) carried by a new `PhysicalIosError::NeedsSetup(PhysicalIosRecovery)` with the unchanged code `sidecar_unavailable`, 503 and public message. `None` from the probe can be a refused connect, a timeout or a protocol error, so the hint says to install usbmuxd, check that it runs and that GOAT can open it, then retry; it never names the socket path. macOS (system usbmuxd) and Windows (Apple Mobile Device Service on TCP) keep `SidecarUnavailable(String)` and the generic web step.
- D3 delivery, accepted: `settings_physical_ios_devices` keeps the recovery as a typed error; `device_settings` `physicalIosList` sets `CommandError.details = {"recovery": id}` only for a known id, other commands unchanged. Web parses the body once into `DeviceRequestError {status, code, recovery}` in a new module (D5), allowlists ids, sets and clears the recovery under the existing request sequence guard on first load, Refresh, success, idle and environment change. Remote text names the remote machine.
- D4 IME, accepted: the guard goes inside each Escape branch and returns without consuming the event; `WelcomeShell.tsx:26` keeps its Tab focus trap; `defaultPrevented`, busy and nested dialog conditions stay. Tests use `keyCode: 229`, `isComposing: true` and a plain Escape control.
- Reflection (same architect, 2026-12-13): MISALIGNED on three verification gaps, all folded. G1: the remote recovery is proven across the real Pen 2 hop by a two-host test (`crates/goat2-host/tests/remote_devices.rs`) with a new `DeviceService::set_physical_ios_factory_for_test` hook; reading the path shows the executing side serializes the whole `Result<Value, CommandError>` (`crates/goat2-host-core/src/mcp/remote_dispatch/peer_entry.rs:61-75`) and the asking side deserializes it (`ui_panel.rs:880-887`). G2: IME tests cover overlapping layers (nested WelcomeShell dialogs; AddMachineDialog over an open WelcomeShell). G3: a stale older 503 resolving after a newer success shows no guidance.
- D5 size, accepted: `apps/web/src/state/device.ts` is 982 lines (TS cap 1000), so the error parsing lives in `apps/web/src/state/deviceRequestError.ts`. The Rust files touched are already over 1000 lines; the ratchet counts files, and no new file crosses 1000.

### File change map

#5563:
- NEW `apps/web/public/favicon.ico`: ICONDIR (reserved 0, type 1, count 2), entries 16x16 and 32x32 (planes 1, 32 bpp, size and offset of the PNG), payloads = the two asset PNGs.
- MODIFY `apps/web/index.html`: `<link rel="icon" href="/favicon.ico" sizes="16x16 32x32" />` after `<title>`.
- MODIFY `apps/web/public/_headers`: `/favicon.ico` block, `! Cache-Control`, `Cache-Control: public, max-age=86400`.
- MODIFY `assets/goat2/README.md`: the favicon row names `apps/web/public/favicon.ico`.
- NEW `apps/web/src/app/favicon.test.ts`, NEW `apps/web/e2e/favicon.spec.ts`.

#5564 host (field chain for `recovery`: created in `physical_ios/mod.rs` `usbmuxd_unreachable_error` from `native_backend.rs` `should_list_from_daemon`; serialized in `stream_proxy.rs` `error_response` and `device_settings.rs` `physicalIosList`; deserialized in web `deviceRequestError.ts` (allowlist, unknown -> null) and `DeviceSettingsScreen.tsx` remote `send`; consumed by `DeviceSettingsControls` render, `service_physical_ios.rs` `map_physical_ios_error` (diagnostics text). `native_daemon.rs:309` N/A: its wildcard arm already covers the new variant, which daemon start never produces):
- MODIFY `crates/goat2-host-device/src/physical_ios/mod.rs`: enum `PhysicalIosRecovery` (`id()`, `hint()`), variant `NeedsSetup`, `recovery()`, `usbmuxd_unreachable_error(os)`.
- MODIFY `physical_ios/native_backend.rs`: `usbmuxd_probe` fn pointer (real probe by default, `#[cfg(test)] with_usbmuxd_probe`); `should_list_from_daemon` maps `None` through `usbmuxd_unreachable_error(std::env::consts::OS)`.
- MODIFY `physical_ios/stream_proxy.rs` `error_response`: additive `recovery` and `hint`.
- MODIFY `device/service_physical_ios.rs`: `NeedsSetup` -> `host_unavailable` with message plus hint.
- MODIFY `device/settings_remote.rs`: `PhysicalIosListError {message, recovery}`.
- MODIFY `crates/goat2-host-core/src/core/commands/device_settings.rs`: `physical_ios_list_error` sets `details`.
- MODIFY `crates/goat2-host-device/src/device/{mod.rs,service_build.rs,service_physical_ios.rs}`: `physical_ios_factory` behind a lock plus `set_physical_ios_factory_for_test`; NEW test in `crates/goat2-host/tests/remote_devices.rs`.

#5564 web:
- NEW `apps/web/src/state/deviceRequestError.ts` (+ test); MODIFY `apps/web/src/state/device.ts` (throws it; `readErrorMessage` moves); MODIFY `apps/web/src/device/DeviceSettingsScreen.tsx` (+ test); MODIFY 9 x `apps/web/src/i18n/translations/<locale>/settings.deviceSettings.json`: `physicalRecoveryUsbmuxd`, `physicalRecoveryUsbmuxdRemote` (`{machine}`), `physicalRecoveryRetry`; NEW `apps/web/e2e/device-settings-physical-recovery.spec.ts` (Light/Dark evidence).

#5566: MODIFY the 8 handlers listed above (guard inside the Escape branch) and add per-surface tests beside their existing test files.

### Acceptance criteria (activation -> observable proof)

1. #5563 dev: fresh Chromium on the Vite dev server -> `link[rel=icon]` resolves same-origin, `GET /favicon.ico` 200 with ICO magic `00 00 01 00` and the public file's bytes, the image decodes, and no 404 response is seen (`e2e/favicon.spec.ts`; RED on the baseline).
2. #5563 asset and builds: ICO entries equal the asset PNGs (unit); `build:prototype` and `build:hosted` emit `favicon.ico` and the emitted link resolves inside the output folder; `_headers` gives it a 1-day cache.
3. #5564 HTTP: `list_devices_error = NeedsSetup(UsbmuxdUnreachable)` in the wiring fixture -> 503, `code: sidecar_unavailable`, message unchanged, `recovery: usbmuxd_unreachable`, fixed hint, `no-store`, no socket path; a generic `SidecarUnavailable` -> no `recovery`, no `hint`, internal detail not in the body.
4. #5564 probe: injected probe `None` -> `usbmuxd_unreachable_error(OS)` and no daemon start; `Some(false)` -> empty list, no start; `usbmuxd_unreachable_error("linux")` is `NeedsSetup`, macOS/Windows stay generic.
5. #5564 remote: `settings_physical_ios_devices` error keeps the id; `physical_ios_list_error` sets `details.recovery` only when present; a two-host mesh test shows the asking window's `command_result` carries `details.recovery` (and none for a generic failure).
6. #5564 web local: a 503 with the id -> usbmuxd step and Refresh; Refresh answering 200 -> step gone, empty list shown; a legacy 503, an unknown id or a plain-text 503 -> generic step only; an older 503 resolving after a newer success shows nothing.
7. #5564 web remote: a `device_settings` error with `details.recovery` -> remote step naming the machine.
8. i18n: `pnpm check:i18n` green with the 3 keys in all 9 locales.
9. #5566: for each of the 8 surfaces, Escape with `keyCode: 229` and with `isComposing: true` leaves the dialog open (no close callback); plain Escape closes it (RED on the baseline); with overlapping layers (nested WelcomeShell dialogs, AddMachineDialog over WelcomeShell) an IME Escape closes none.
10. Gates on the final head: Rust fmt, Clippy and tests for the two crates; `pnpm -r typecheck`; `pnpm check:ratchets`; `pnpm check:i18n`; `pnpm check:frontend`; `node scripts/check-discipline.ts origin/goat2 HEAD`; `pnpm check:parity`; Chromium e2e with Light and Dark screenshots in the PR; opt-in CI green on the exact head.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/420fe182` | bundle lane | #5563 #5564 #5566 | base `a99696f0cce6`, reviewed `ecc9ac35a6`, folds through the PR head (2026-12-13) |

## Verification Proofs

Local, on `ecc9ac35a6` (macOS arm64 build Mac), 2026-12-13:

- `cargo fmt --all --check` -> exit 0.
- `cargo clippy -p goat2-host-device -p goat2-host-core --all-targets -- -D warnings` -> exit 0.
- `cargo test -p goat2-host-device` -> 331 passed, 0 failed, 1 ignored (baseline `physical_ios` filter: 141 passed; now 144 with the 3 new tests).
- `cargo test -p goat2-host --test remote_devices` -> 16 passed, 0 failed (incl. `physical_ios_list_recovery_crosses_pen2`).
- `vitest run --project unit` over `apps/web/src/{device,onboarding,fleet,settings,state,app,ui-state}` -> 203 files, 1451 tests passed.
- `pnpm exec playwright test e2e/favicon.spec.ts e2e/device-settings-physical-recovery.spec.ts` (Chromium, Vite dev) -> 3 passed; Light and Dark captures of the usbmuxd step.
- `pnpm check:i18n` -> 9 languages, 10262 keys, 0 missing, 0 problems. `pnpm check:ratchets` -> exit 0. `pnpm check:frontend --changed origin/goat2` -> 0 new. `pnpm check:parity` -> 0 findings. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `apps/web` `pnpm run typecheck` and workspace `pnpm -r typecheck` -> exit 0.
- `cargo test -p goat2-host-core` -> 812 passed, 0 failed, 2 ignored.

- `pnpm --filter @goat2/web build:prototype` -> emits `dist/favicon.ico` (byte-identical to `public/favicon.ico`) and `<link rel="icon" href="./favicon.ico" sizes="16x16 32x32" />` (relative base). `build:hosted` -> `dist-hosted/favicon.ico` identical, link `/favicon.ico`, SRI and CSP checks OK, `_headers` carries the `/favicon.ico` 1-day rule. Both output folders removed after the check.

RED proofs (each new test against the old behavior, then restored):

- Web: baseline production files from `a99696f0cce6` with the new tests -> 17 failed / 126 (every new favicon, recovery and IME test; two PR-059 failures were a cascade from the new modal test not unmounting, fixed with try/finally).
- e2e: favicon spec `Expected: 200, Received: 404` (the issue's symptom); recovery spec fails in both themes (no step rendered).
- Rust: with the 503 `recovery` lines, the remote `details` mapping and the Linux branch removed -> `physical_ios_discovery_503_names_the_usbmuxd_step_only_when_known` and `unreachable_usbmuxd_names_the_linux_step_and_keeps_the_503_contract` fail; `physical_ios_list_recovery_crosses_pen2` fails with `left: Null, right: "usbmuxd_unreachable"`.
- Stale-response guard: with the newer reply a generic 503, moving `setPhysicalRecovery` before the sequence check makes the stale test fail (`expected 'usbmuxd_unreachable' to be 'retry'`). Removing the clearing line in `DeviceAuthModal`'s background scan makes its fake-timer test fail.

NOT RUN: real CJK IME on hardware, a real Linux host without usbmuxd (covered by the injected probe and the CI Linux runners), Windows.

## C-gate (2026-12-13)

- xai/grok-4.7 xhigh on `ecc9ac35a6`: PASS, 0 P0/P1. P2 `DeviceAuthModal` background scan never cleared its own error after a later success -> fixed (`scanErrorRef`, clears only the scan's own message; mutation-checked test). P3 ko "이 기기" -> "이 컴퓨터". P3 "test hook ships in the host binary" -> rebutted: `test-support` is enabled only under `[dev-dependencies]` and the workspace uses `resolver = "3"`, so normal builds never unify it.
- anthropic/claude-opus-5-5 xhigh on `ecc9ac35a6`: PASS, 0 P0/P1. P2 the UI step omitted "connect the iPhone or iPad by USB" (udev starts usbmuxd on Debian/Ubuntu only when an Apple device is attached) -> added in all 9 locales. P3 zh "先进的诊断" -> "高级诊断" (title and step), de Sie form, pt-BR run-on, doc comment order in `native_backend.rs` and a test-only doc link in `device/mod.rs` -> fixed. P3 the stale test could not catch a recovery set outside the sequence guard -> reworked (newer reply is a generic 503; mutation moving the setter before the guard now fails). P3 devlog proofs -> recorded above.
- Round 2 (both reviewers, `continueFrom`, on `3148259213`): claude-opus-5-5 PASS, 0 P0/P1; its two P3s (reset `scanErrorRef` on manual Refresh and on close; devlog head and proofs) folded. Re-run after the folds: vitest `src/device` + `deviceRequestError` 122 passed, Playwright favicon + recovery 3 passed with recaptured Light/Dark, `check:i18n` and discipline clean, `cargo fmt --check` and `cargo check -p goat2-host-device --all-targets` clean.

## CI (PR #5646)

- Fast TypeScript checks on the merge ref failed `host-core-src-lines` 119814 / 119810: `goat2` had grown host-core by 14 net lines since the base, and the `physical_ios_list_error` helper added about 10. The details mapping moved into `goat2-host-device` (`PhysicalIosListError::details`, pinned in the wiring test); host-core keeps a one-expression `map_err`. Merged-state check (`git merge --no-commit origin/goat2`, `node scripts/check-ratchets.ts`, aborted): 119807 / 119810, exit 0. `cargo test -p goat2-host-device physical_ios` 144 passed, `remote_devices` 16 passed, clippy clean.

## Open Gaps

- IME guard on Escape handlers outside first-run and machine onboarding: `apps/web/src/fleet/FleetDecommissionDialog.tsx:88`, `apps/web/src/fleet/FleetHostMenu.tsx:94`, `apps/web/src/fleet/FleetGraphCard.tsx:212`, the runtime takeover dialog in `apps/web/src/device/DeviceAuthModal.tsx`, settings dialogs and routines search; a ratchet like `ime-enter-guard-missing` for Escape would keep them from coming back. Follow-up.
- Specific recovery steps for macOS and Windows usbmuxd failures: follow-up once each platform's step is verified.
