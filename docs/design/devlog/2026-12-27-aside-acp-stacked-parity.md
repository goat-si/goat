# Aside ACP × GOAT 2 Stacked Full-Scope Parity

## Goal
Integrate the official `aside` CLI and official Aside Remote Control API (`ASIDE_API_TOKEN`) into GOAT 2 as a first-class ACP driver (`EngineDriver::Aside`, `aside-acp` sidecar binary) across Contracts, Host/Engine, Release Packaging & Signing, Web/Desktop 3-Column Model Picker & Settings (9 locales), `goat2-client-core`, and Native iOS/Android parity—with zero composer folder chip, dynamic 1:1 connected provider/model synchronization, official Aside orbital brand mark (`viewBox="0 0 138 138"`), and `Ultrabrowse` + `Standard`/`Fast`/`Ultrafast` controls.

## Baseline & Audit Evidence
- **Stack merge-base (`git merge-base origin/goat2 HEAD`):** `7444d9056c4e4374c9d045399d173c4189f8e4c0` (2026-12-27)
- **Reference `origin/goat2` observed at review close:** `7dde74393a98` (earlier base reference `3a8c9298418b` preceded fast-forward merges on `origin/goat2`)
- **Architectural wiring audited (inferred from code + observed via tests):**

| Layer | Boundary / Owner | Key Paths (relative to repo root) |
|---|---|---|
| L1 Protocol / Sidecar | `goat2-aside-acp` (`aside-acp` binary) | `crates/goat2-aside-acp/src/{main,protocol,catalog,remote,cli,journal,lock,config}.rs` |
| L2 Contracts & Engine | `goat2-contracts`, `goat2-engine-acp`, `goat2-host-engines`, `goat2-host-gateway`, `goat2-host-ports`, `goat2-client-core` | `crates/goat2-contracts/src/{driver,probe}.rs`, `crates/goat2-engine-acp/src/{agents/aside,probe_aside,probe_models_meta,probe,factory_start}.rs`, `crates/goat2-host-engines/src/providers/{settings,launch}.rs`, `crates/goat2-client-core/src/thread_control/model_descriptors.rs` |
| L2b Release & Signing | Cross-platform server archive, macOS/Linux/Windows packaging, SignPath signing & artifact verifiers | `scripts/release/{server-archive-layout,release-types,package-platform-release,package-mac-release,verify-server-archive,verify-release-artifacts,verify-release-artifacts-common,verify-binary-format,windows-signing}.ts`, `scripts/{build-dev-app.sh,build-goat2-server-archive.sh,install-goat2-server.sh,install-goat2-server.ps1}`, `.github/workflows/{ci,goat2-release,goat2-windows-release}.yml` |
| L3 Web / Desktop UI | `@goat2/provider-icons`, `@goat2/contracts`, `@goat2/client`, `@goat2/web` | `packages/provider-icons/src/{providerIconDefs.ts,ProviderGlyph.tsx}`, `packages/goat2-client/src/providerSanitize.ts`, `apps/web/src/providers/{ProviderSourceSwitcher.tsx,ModelPickerPanel.tsx,AsideDetailsFields.tsx,ProviderDetailsSection.tsx,AccountSection.tsx,ProviderSetupCards.tsx,ModelPickerSetup.tsx,sanitize.ts,catalogMeta.ts,view.ts,lock.ts,composerChoices.tsx,ModelCatalogBadges.tsx,EffortSliders.tsx,composerControls.css}`, `apps/web/src/browser/BrowserEnginePill.tsx`, `apps/web/src/i18n/translations/*/{providers,modelChip}.json` |
| L4 Native Mobile | iOS (`apps/mobile-ios`) & Android (`apps/mobile-android`) 1:1 parity | `apps/mobile-ios/Sources/{DesignSystem/GoatProviderGlyph.swift,DesignSystem/GoatBrowserAppGlyph.swift,Core/Models/ProviderAccountIdentity.swift,Features/Settings/ProviderAccounts/SettingsProviderAccountsSelection.swift,Features/Settings/ProviderAccounts/SettingsProviderAccountInclusion.swift,Features/Threads/Detail/ComposerPickerState.swift,Features/Threads/Detail/ThreadDetailViewModel+TurnControl.swift,Features/Threads/LiveGoatCoreClientComposerConfig.swift}`, `apps/mobile-android/app/src/main/java/si/goat/mobile/{designsystem/components/GoatProviderGlyph.kt,features/threads/ProviderAccountIdentity.kt,features/usage/ModelSwitchOptionsSanitizer.kt,features/usage/LiveGoatCoreClientUsageAndCatalog.kt,core/rpc/LiveGoatCoreClientProjections.kt}` |

## Decisions
1. **Four-stack PR split (`core` → `engine` → `ui` → `mobile`):** Keeps each review boundary cohesive and isolates production native mobile edits into Stack 4 so Stacks 1–3 do not trip the native-screenshot CI gate while Stack 4 remains ready for Simulator/Emulator screenshot capture on PR open.
2. **Official dual-transport security boundary:** `aside-acp` uses only the official Remote Control API (`ASIDE_API_TOKEN` + `ASIDE_API_URL`) when configured and falls back cleanly to the official `aside` CLI (`exec`, `session resume/stop/delete`, `usage --json`). No internal daemon authentication bypass or keychain probing is performed.
3. **Zero composer folder chip:** Thread `cwd` passed via ACP `session/new(cwd)` binds automatically to Aside `workingDirs` / `projectId`, matching Codex, Claude, Antigravity, and worktree dispatch.
4. **Fail-closed readiness & bounded teardown (Stack 2 hardening):** Remote model/source IDs are strictly validated (rejecting empty/malformed IDs); `probe_aside.rs` requires `catalogVerified == Some(true)`, at least one normalized live model, and at least one available `providerSource` before reporting `Ready`/`Authenticated`; `AcpProbeSession::close` bounds both `delete_session` and shutdown futures; `settings.rs` enforces `apiToken.len() >= 6` with exact-value redaction in both probe and runtime diagnostics.
5. **First-class release sidecar compatibility:** `GOAT2_ASIDE_ACP_BINARY` / `serverAsideAcpRelPath` is included in `releaseServerArchiveEntries`, `package-platform-release.ts`, `package-mac-release.ts`, `windows-signing.ts`, and release artifact verifiers, while `requiredServerArchiveEntries` remains unchanged so older archives and updaters remain backward-compatible.
6. **Sanitizer preservation of `providerSources` (Stack 3 live QA catch):** Live browser verification caught that `apps/web/src/providers/sanitize.ts` whitelists `ProviderProbeResult` fields and dropped `providerSources`. Added `sanitizeProviderModelSource` in `packages/goat2-client/src/providerSanitize.ts` and preserved `providerSources` end-to-end.
7. **Official Aside `138x138` orbital mark verbatim parity:** Applied the exact single-path `viewBox="0 0 138 138"` Aside mark across `@goat2/provider-icons`, Web (`BrowserEnginePill`, `ProviderInstanceIcon`, `ModelPicker`, `Settings`), iOS (`GoatProviderGlyph`, `GoatBrowserAppGlyph`), and Android (`GoatProviderGlyph`), and mapped known connected `subProvider` sources to their official GOAT 2 glyphs.

## Active Branches / SHAs
| Stack | Branch | Scope | Tip SHA (2026-12-27) | Independent Review (`gpt-6.1-terra` xhigh) |
|---|---|---|---|---|
| Base | merge-base (`origin/goat2`) | Stack branch base | `7444d9056c4e` | — |
| Stack 1 | `feat/aside-acp-stack-1-core` | Standalone `crates/goat2-aside-acp` sidecar (dual-transport, cwd binding, catalog, approvals, cancel/delete, orphan journal, profile lock) | `67758ac42eb3` | APPROVED (0 P0 / 0 P1) |
| Stack 2 | `feat/aside-acp-stack-2-engine` | `EngineDriver::Aside`, `ProviderModelSource` contracts, ACP flavor/probe/redaction, host settings/launch, release/signing/CI packaging | `9bdfaf309426` | APPROVED (0 P0 / 0 P1) |
| Stack 3 | `feat/aside-acp-stack-3-ui` | Official `138x138` Aside mark, 3-column `ModelPicker` dynamic `ProviderSourceSwitcher`, `Ultrabrowse`, Settings > Providers > Aside, 9-locale i18n, `goat2-client-core` | `2450e6b09309` | APPROVED (0 P0 / 0 P1; all 4 P2s fixed) |
| Stack 4 | `feat/aside-acp-stack-4-mobile` | Native iOS & Android 1:1 Aside identity, `Ultrabrowse` effort parity, verbatim `138x138` vector mark + parity tests + devlog | `3e5c890dc16e` (+ this devlog fix-up) | APPROVED (0 P0 / 0 P1; 2 P2s noted) |

## Verification Proofs
All results below were **observed directly** in this worktree unless marked `NOT RUN:`:

### Stack 1 (`67758ac42eb3`) & Stack 2 (`9bdfaf309426`)
- `CARGO_BUILD_JOBS=4 cargo test --locked -p goat2-aside-acp`: **PASS** (12 unit + 4 integration tests, 0 failures).
- `CARGO_BUILD_JOBS=4 cargo test --locked -p goat2-engine-acp --lib agents::aside` & `probe::aside` & `probe::models`: **PASS** (4 `agents::aside`, 3 `probe::aside`, all `probe::models`, 0 failures).
- `CARGO_BUILD_JOBS=4 cargo test --locked -p goat2-host-engines --lib providers::settings` & `providers::fence_choices`: **PASS** (10 + 15 passed, 0 failures).
- `CARGO_BUILD_JOBS=4 cargo test --locked -p goat2-host-gateway --lib mcp_servers` & `-p goat2-host-ports --lib code_mode`: **PASS** (0 failures).
- `CARGO_BUILD_JOBS=4 cargo clippy --locked -p goat2-contracts -p goat2-engine-acp -p goat2-host-engines -p goat2-client-core --lib -- -D warnings`: **PASS** (0 warnings).
- `node --test scripts/release/*.test.ts`: **PASS** (414/414 passed).
- `python3 scripts/check-layers.py --manifests`: **PASS** (79 crates, 0 without a layer, 0 layer violations).
- Live E2E smoke test of compiled `target/debug/aside-acp` against local `aside` CLI (`2.26.1224.1830`) (`initialize` → `session/new(cwd)` → `session/prompt` → `session/delete`): **PASS** (`cli_fallback` mode dynamically read `aside usage --json` → `Aside Free 96%`, advertised `aside/normal` + `aside/instant` + `thought_level` incl. `ultrabrowse`, streamed `'PONG\n'` with `stopReason: "end_turn"`, deleted session cleanly; verified 0 leftover sessions in `aside session list`).

### Stack 3 (`2450e6b09309`)
- `pnpm --filter @goat2/contracts-rs typecheck`, `@goat2/contracts`, `@goat2/provider-icons`, `@goat2/client`, `@goat2/web`: **PASS** (0 errors).
- `pnpm check:i18n`: **PASS** (9 languages, 16,892 keys, 0 missing keys, 0 problems, 0 hard-coded UI text).
- Vitest Web provider suite + `providerSanitize.test.ts`: **PASS** (124/124 + 4/4 passed).
- Browser visual QA (`?fake=aside-picker` rendered in Light & Dark at `1440x900` and `390x844`): **PASS** (verified official `138x138` Aside orbital mark, `subProvider` official glyphs, `Opencodex` / `Aside Free 100%` / disabled `ChatGPT` expired source menu, `Ultrabrowse` fader stop, `Standard`/`Fast`/`Ultrafast` footer speed control, Settings > Providers > Aside masked `apiToken` & URL validation, 0 horizontal overflow, 0 console/page errors).

### Stack 4 (`feat/aside-acp-stack-4-mobile` @ `3e5c890dc16e`)
- `swift test --package-path apps/mobile-ios -j 4 --filter Wave11DVerbatimSVGParityTests` (followed by `rm -rf apps/mobile-ios/.build`): **PASS** (9/9 passed in 0.045s, including `testAsideProviderAndBrowserGlyphMatchOfficialAsideIconVerbatim` and `testAll146VectorGlyphsParseCleanlyProduceBoundedPathsAndSurviveZeroRect`).
- `cd apps/mobile-android && ./gradlew :app:testPreviewDebugUnitTest --tests "si.goat.mobile.Wave7IProviderGlyphTest" --no-daemon --max-workers=4` (with OpenJDK 21 + Android SDK, followed by `./gradlew --stop`): **PASS** (11/11 passed in 0.081s, `BUILD SUCCESSFUL`).

### Hygiene & Ratchets
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: **0**.
- `crates/goat2-host-core/src` net line growth: **0**.
- New external Cargo or npm dependencies added: **0**.

### NOT RUN
- `NOT RUN:` Live Remote Control (`remote_control` transport with real `ASIDE_API_TOKEN` against live Aside cloud/remote endpoint) — verified via mock tRPC/WS integration tests in `goat2-aside-acp`; live run requires user-configured `ASIDE_API_TOKEN`.
- `NOT RUN:` Full `cargo test --workspace` (scoped crate tests + clippy run per worktree discipline; full workspace runs on CI `ci:rust-test`/`ci:rust-full`).
- `NOT RUN:` Native iOS Simulator and Android Emulator paired screenshots for Stack 4 PR evidence (`scripts/mobile-paired-e2e.ts` + `scripts/pr-evidence-upload.sh`) — required before marking Stack 4 PR Ready.
- `NOT RUN:` `git push` and PR creation (`authority.merge = false`; awaiting owner confirmation after `origin.report`).

## Open Gaps
1. **Stack 4 native PR screenshots (medium):** Before marking the Stack 4 mobile PR Ready, capture Light/Dark screenshots of the Aside provider icon/row on the shared iOS Simulator and Android emulator paired to a scratch GOAT Dev host via `scripts/mobile-paired-e2e.ts` and upload via `scripts/pr-evidence-upload.sh`.
2. **iOS Settings > Provider Accounts status/setup copy for `canAuthenticate=false` Aside row (P2 fix-forward):** On iOS hosts with management permissions, `SettingsProviderAccountInclusion.swift` includes installed/enabled Aside rows, while `canAuthenticate == false` hides the auth detail view (unlike Android, which renders status/external-setup text, and also lists disabled/uninstalled Aside). Fix forward during the Stack 4 Simulator QA pass alongside native PR screenshots.
3. **Mobile `providerSources` sub-provider switcher (low / follow-up):** Native iOS/Android already surface `subProvider` subtitles, search, `Ultrabrowse`, and `serviceTier` (`Fast`/`Ultrafast`) automatically from descriptors, plus Aside identity and the official `138x138` mark; a dedicated native mobile `providerSources` pill dropdown can follow once Stack 3/4 land and mobile design review signs off on the sheet layout.
4. **Live Remote Control token smoke (low):** Once `ASIDE_API_TOKEN` is entered in Settings > Providers > Aside, verify live `remote_control` multi-provider sync (`Opencodex` / `Aside Free` / `ChatGPT`) and suspension approvals end-to-end.
