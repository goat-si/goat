# Native Mobile UCP Agent Approvals & `human_approval/1` Card Parity

## Goal
Bring Track B UCP Agent Approvals and structured `human_approval/1` approval card display to 1:1 native parity across `crates/goat2-client-core`, `crates/goat2-client-ffi`, `apps/mobile-ios`, and `apps/mobile-android`, mirroring `apps/web/src/providers/AgentApprovalsSection.tsx` in GOAT 2 Recessed Precision (`PHIL-01..07`, `INV-01..10`) without touching `crates/goat2-host-core/src`, adding any `ClientFrame`/`HostFrame` wire variants, or crossing sibling mobile lane boundaries.

## Baseline & Audit Evidence
- Stacked base branch: `feat/ucp-p3-fleet-preflight-approvals-ui` (PR #7694), baseline commit `dfb0f53f07`.
- Target branch: `feat/mobile-ucp-approvals-ui`.
- Audited web reference (`apps/web/src/providers/AgentApprovalsSection.tsx`, `apps/web/src/i18n/translations/{en,ko}/settings.json`, `docs/design/devlog/2026-12-29-ucp-p3-preflight-approvals-ui.md`) and existing native mobile connectors/inbox/bot approval architectures:
  - Connectors snapshot, standing grant revoke (`/api/connectors/standing-grants/revoke`), and bot read-only allow revoke (`/api/connectors/bot-readonly-allows/revoke`) all ride over existing host HTTP routes — zero new WebSocket `ClientFrame`/`HostFrame` variants needed (Android `Beta20FfiWire3HostFramesTest` remains at exact count `92`).
  - `crates/goat2-client-core` already depends on `goat2-secret-redaction` and `url`, making it the canonical shared projection and redaction home for both iOS and Android via thin UniFFI JSON exports (`project_agent_approvals_json`, `project_human_approval_card_json`).

## Decisions
- **Biometrics permanently retired (owner decision, 2026-12-29):** Face ID / Touch ID biometric gates for mobile approvals are permanently retired. Explicit 1-click confirmation in-app on the paired phone is the final UX; zero biometric prompts are added to iOS or Android `human_approval/1` cards.
- **Strict `human_approval/1` trust boundary:** Signed fields (`actionSummary`, `targetHost`, `scope`, `riskClass`, `leaseTtlSeconds`, `safeOrigin`, `signedDisplayFields`) are read strictly from objects declaring `schema: "human_approval/1"` and never fall back to unsigned root request fields (`summary`, `targetHost`, `origin`). When a `human_approval/1` card omits `actionSummary`, raw request `detail` is redacted and rendered inside the dashed `UnverifiedAgentReasonBox` (`"Written by the agent, not verified"`).
- **Origin & URL credential hygiene:** `safeOrigin` accepts only `http://` or `https://` `scheme://host[:port]`. Inline URLs with userinfo or secret-named query parameters are scrubbed to origin-only BEFORE `goat2_secret_redaction::redact_text`, preserving `,`/`;`/`)` inside passwords while trimming trailing wrapper punctuation and splitting comma-joined URLs.
- **Honest load & revoke state:** Both iOS and Android fail closed on Rust projection errors, report `ERROR` (never false `"No active approvals"`) when connectors are unreachable, failed, offline, or unpaired, and keep standing/lease/receipt row actions `PENDING` until host confirmation (or `FAILED` on refusal/unknown key).
- **Disjoint lane boundaries preserved:** `crates/goat2-host-core/src`, `crates/goat2-contracts/src`, `ProviderAccounts/`, Model Picker `providerSources`, and thread `acceptAlways`/`autoReview`/`todo_list` views are untouched.

## Active Branches / SHAs
| Branch | Scope | Status |
|---|---|---|
| `feat/ucp-p3-fleet-preflight-approvals-ui` | Base PR #7694 (`dfb0f53f07`) | Stacked base |
| `feat/mobile-ucp-approvals-ui` | Shared Rust projection/FFI + Native iOS SwiftUI + Native Android Jetpack Compose | Ready for review (Linux Android+Rust + macOS iOS Swift verification and headless Light/Dark/Korean proofs complete) |

## Cross-Model Pre-PR Review (Claude Opus 5.6, xhigh)
- **Round 1:** 0 P0, 6 P1 — resolved Android suspending revoke result, Android `CONNECTORS` loading & `connectorsLoadFailed`, iOS root `botReadOnlyAllows` preservation for unlisted connectors, strict `human_approval/1` trust boundary, routing both platforms through Rust UniFFI projection, updating hub tests, restoring `Localizable.xcstrings` key order, exact web Korean copy (`철회`, `대기함 열기`, `자세히`, etc.), 48dp/44pt `Details` hit targets, and lifecycle-scoped 1s countdown clock (`repeatOnLifecycle(STARTED)`).
- **Round 2:** 0 P0, 3 P1 — aligned Android bot-allow row IDs to Rust's `["bot",...]` format with `localGrantKey` derived from `revokeBotAllow` and unknown-key rejection, fixed `connectorsLoadFailed` for offline/unpaired hosts (`targetEnvId == null || cachedConnectorsLoadFailedByEnv[targetEnvId] != false`), fixed iOS `try await computerService.connectorComputers()` and pinned computer ID only after load success, removed dead test-only JSON projection code, and added live `Beta24SettingsConnectorsTest` coverage.
- **Final P0/P1 Check:** Confirmed both Android P1s resolved and caught 2 remaining iOS compile fixes (`if snapshot != .noComputer` in `apps/mobile-ios/Sources/Features/Settings/Bot/SettingsBotSettingsBuilders.swift` and `#if os(iOS)` around `.navigationBarTitleDisplayMode(.inline)` in `apps/mobile-ios/Sources/Features/Settings/AgentApprovals/SettingsAgentApprovalsPage.swift`) plus comma-joined URL credential splitting — all three applied and verified below. Reviewer confirmed 0 P0 / 0 P1 remaining once macOS Swift builds pass on the final head.

## Verification Proofs (observed on Linux build host)
- `cargo test --locked -p goat2-client-core`: **PASS** (913 unit tests + all integration tests including `agent_approvals_golden`, 0 failed).
- `cargo clippy --locked -p goat2-client-core -- -D warnings`: **PASS** (0 warnings).
- `cargo test --locked -p goat2-client-ffi agent_approvals`: **PASS**.
- `cargo test --locked -p goat2-client-ffi --test bindgen`: **PASS** (Swift & Kotlin bindings deterministic).
- `pnpm check:ratchets`: **PASS** (`ios-swift-file-lines-over-800`: 0/0, `android-kotlin-file-lines-over-800`: 0/0, `android-prod-java-util-base64`: 0/0, `android-prod-reflection`: 0/0).
- `node scripts/check-surface-parity.ts`: **PASS** (`surface parity: 0 finding(s)`, `client parity pairs: 80 pairs, 65 with shared golden vectors; 0 finding(s)`).
- Android JVM unit + headless Compose/Robolectric Light/Dark/Korean render suite (`./gradlew :app:testPreviewDebugUnitTest --build-cache ...` across 9 test classes): **PASS** (`72/72` passed, `0` failed, `0` skipped — including `Beta24SettingsConnectorsTest` 24/24, `AgentApprovalsTest` 8/8, `AgentApprovalsHeadlessRenderTest` 2/2, `Wave12FSettingsSuiteTest` 5/5, `Wave12F2SettingsNavigationTest` 9/9, `Beta20FfiWire3HostFramesTest` 7/7 [92 host frames], `Beta24IntegrationWiringTest` 5/5, `GoatRouteTableTest` 5/5, `LiveTF2AndroidUnwiredSweepTest` 7/7). Visually inspected freshly rendered Light, Dark, and Korean PNG captures.
- Disjoint boundary check: `git diff --stat -- crates/goat2-host-core/src crates/goat2-contracts/src` empty (`0` lines).
- `NOT RUN:` iOS `swift build --build-tests -Xswiftc -warnings-as-errors`, `swift test --skip-build`, iOS Simulator `xcodebuild` and paired iOS Simulator screenshots (Linux host; required on a macOS build host before un-drafting/merging).
- `NOT RUN:` Android emulator (`goat-dev`) paired E2E screenshots (headless Robolectric Light & Dark PNGs uploaded as labelled headless evidence on the draft PR).

## Verification Proofs (macOS iOS pass)
- Caught and fixed `Build33LocalizationTests.testNoTextIsChosenBetweenKoreanAndEnglishOnly` on `apps/mobile-ios/Sources/Features/Settings/AgentApprovals/AgentApprovalsText.swift`: replaced EN/KO ternaries with `GoatL10n.sourceText` backed by 18 new 9-locale (`de`, `en`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`) entries in `apps/mobile-ios/Resources/Localizable.xcstrings`, added 9-locale assertions in `AgentApprovalsTests.swift`, extracted scroll-free `SettingsAgentApprovalsContent` in `SettingsAgentApprovalsPage.swift`, and added `AgentApprovalsHeadlessRenderTests.swift`.
- `swift build --build-tests -Xswiftc -warnings-as-errors` (`apps/mobile-ios`): **PASS** (`0` warnings, `0` errors).
- `swift test --skip-build` targeted suite covering `AgentApprovals*`, `Build33LocalizationTests`, `Wave8FLocalizationCompletenessTests`, `WaveParityXcstringsLocalizationTests`, `Build29InboxRulesTests`, `Build21FfiWire3HostFramesDeliveryTests`, `GoatNavigationTests`, `LiveTF2UnwiredSweepTests`, `SettingsHubModelTests`, `SettingsBot*`, `SettingsConnector*`, `Inbox*`, and `GoatBot*`: **PASS** (`251` XCTest passed with `5` unrelated opt-in snapshot tests skipped + `109` Swift Testing passed = `360` executed, `0` failures).
- Headless SwiftUI `ImageRenderer` Light, Dark, and Korean Dark renders of `SettingsAgentApprovalsContent` (populated) and `GoatBotApprovalCard` (`human_approval/1`) visually verified and uploaded via `scripts/pr-evidence-upload.sh`.
- `pnpm check:ratchets`: **PASS** (`ios-swift-file-lines-over-800`: `0/0`, all mobile ratchets `0/0`).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: **PASS** (`0` findings).
- `node scripts/check-surface-parity.ts`: **PASS** (`0` findings; client parity `80` pairs, `0` findings).
- `NOT RUN:` Full unfiltered `swift test --skip-build` (unrelated macOS AddressBook CoreData XPC test hangs in headless terminal session; targeted 360-test suite covering all touched domains + localization completeness + inbox + wire passed 100%).
- `NOT RUN:` Paired iOS Simulator (`GOAT Dev iPhone`) `xcodebuild` / `screen.phone()` E2E and paired Android emulator (`goat-dev`) E2E (labelled headless SwiftUI `ImageRenderer` and Jetpack Compose/Robolectric Light/Dark/Korean renders uploaded on PR #7723).

## Native UI Audit Fixes (2026-12-29, post-`5aae6240c2` + `origin/goat2` merge `f2a3182f15`)
- **P1-1 (Android biometric gate decoupled from latest-request re-check):** Updated `apps/mobile-android/app/src/main/java/si/goat/mobile/features/bots/LiveGoatBotFullSupport.kt` (`requiresBiometric = humanApproval == null`) and `apps/mobile-android/app/src/main/java/si/goat/mobile/features/bots/chat/GoatBotApprovalChecks.kt` so `human_approval/1` executes on 1 tap without invoking `BiometricApprovalAuthorizer` (even when unenrolled/fail-closed) while still running `service.readApproval(request.requestId)` and refusing to submit if the pending request changed or closed. Verified iOS has no biometric path on bot/inbox `human_approval/1` cards.
- **P1-2 (Structured card title isolation on both iOS & Android):** Updated `apps/mobile-ios/Sources/Features/Bots/Chat/GoatBotPageProjection+Helpers.swift`, `apps/mobile-ios/Sources/Features/Bots/Chat/GoatBotApprovalModels.swift`, `apps/mobile-android/app/src/main/java/si/goat/mobile/features/bots/LiveGoatBotFullSupport.kt`, and `apps/mobile-android/app/src/main/java/si/goat/mobile/features/bots/chat/GoatBotFullApprovals.kt` so structured `human_approval/1` cards NEVER put untrusted root `summary`/`detail`/`reason`/`appName` into the bold bot card title (using only fixed localized titles or verified thread titles).
- **P1-3 (Android pinned machine revoke):** Added `connectorsEnvironmentId` to `SettingsSuiteSnapshot` (`LiveSettingsSuiteSnapshot.kt`, `SettingsSuitePrefs.kt`), carried `environmentId` on `StandingPermissionView`, and added `SettingsSuiteService.revokeConnectorGrant(environmentId, grantKey)` (`LiveSettingsSuiteService.kt`, `CutoverGatedGoatCoreClientDelegates.kt`, `SettingsSuiteViewModel.kt`, `AgentApprovalsScreen.kt`) so revokes refuse and trigger a refresh if the displayed machine went offline or changed, never touching another machine's matching grant.
- **Bonus & 9-locale parity:** Preserved root `humanApproval` in `ApprovalText.kt` (`openedApproval` with `item` and `withItem` in both merge orders); extracted 9-locale `res/values*/strings_agent_approvals.xml` for Android; added 4 `#ctx:agentApprovals` contextual keys in iOS `Localizable.xcstrings` unifying Korean `"철회"`, `"철회 중…"`, `"항상 허용됨"`, `"자세히"`; updated `AgentApprovalsHeadlessRenderTest.kt` to render the full `GoatBotApprovalCard` (badge + fixed title + body + action buttons) in Light & Dark.
- **Fresh verification (Linux build host):**
  - Android `./gradlew :app:testPreviewDebugUnitTest` across 10 suites (`Beta24SettingsConnectorsTest` 25/25, `Wave12FGoatBotFullTest` 12/12, `AgentApprovalsTest` 11/11, `AgentApprovalsHeadlessRenderTest` 2/2, `Wave12FSettingsSuiteTest` 5/5, `Wave12F2SettingsNavigationTest` 9/9, `Beta20FfiWire3HostFramesTest` 7/7, `Beta24IntegrationWiringTest` 5/5, `GoatRouteTableTest` 5/5, `LiveTF2AndroidUnwiredSweepTest` 7/7): **PASS** (`88/88`, `0` failed, `0` skipped); visually verified Light/Dark full-card `human_approval/1` and Korean Dark renders.
  - `pnpm check:ratchets`: **PASS** (`0/0` on all native mobile ratchets).
  - `node scripts/check-surface-parity.ts`: **PASS** (`0` findings; client parity `80` pairs, `0` findings).
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: **PASS** (`0` findings).
  - `NOT RUN:` Re-running macOS `swift build` / `swift test` and refreshed iOS exact-head renders after this commit (Linux host — coordinator will run on macOS host right after push).

## Open Gaps
1. **macOS exact-head iOS refresh (before merge):** Re-run `swift build --build-tests -Xswiftc -warnings-as-errors`, `swift test --skip-build`, and exact-head iOS headless renders on a macOS host for this updated HEAD.
2. **Host live wire-up (separate PR):** Active leases and recent approval receipts remain empty/silent on both web and mobile until the host live wire-up PR connects them (matching Web PR #7694).
3. **Non-blocking P2/P3 follow-ups:** Displaying the active machine name and wiring remote read-only mode once mobile exposes multi-machine selection on Agent approvals.
