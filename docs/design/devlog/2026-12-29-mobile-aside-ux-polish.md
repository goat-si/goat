# Mobile Aside UX Polish & `shareActiveThreadMcp` Parity

- Date: 2026-12-29
- Branch: `feat/mobile-aside-ux-polish-and-mcp-bridge`
- Base: `origin/goat2` (`e3c043f6ba`)
- Follow-up to: PR #7715 (`1a9d9d90c7`) and PR #7718 (`7db7f38be8`)

## Summary

Completes the deferred Aside mobile parity item from PR #7715 now that PR #7718 (`shareActiveThreadMcp`) has landed on `goat2`, alongside the three P2 polish items from `thr_f034191f`'s audit of PR #7715 and the pre-PR Opus 5.6 review refinements.

## Decisions & Changes

1. **`shareActiveThreadMcp` mobile parity (read-only / desktop-managed, zero policy weakening):**
   - Verified `crates/goat2-contracts/src/provider.rs:781-784` (`ServerProviderEntry.share_active_thread_mcp`, JSON `shareActiveThreadMcp`, omitted when off / non-Aside / older hosts) and `crates/goat2-host-ws/src/ws/phone_policy.rs:846` (`ClientFrame::SetProviderInstance` is `PhoneFramePolicy::LocalUiOnly`).
   - Added zero new `ClientFrame`/`HostFrame` variants and zero changes to `phone_policy.rs` or `crates/goat2-host-core/src`.
   - Parsed `shareActiveThreadMcp` strictly for `driver == "aside"` (defaulting `false` otherwise) in iOS (`GoatCoreProviderAccountsModels.swift`, `LiveGoatCoreClient+ProviderAccounts.swift`) and Android (`ProviderAuthModels.kt`), and added a `goat2-client-core` hydration test (`crates/goat2-client-core/src/domains/settings_suite/tests.rs`) confirming `SettingsSuiteStore` preserves `shareActiveThreadMcp`.
   - Rendered a Recessed Precision monochrome read-only status row (`SettingsProviderAsideShareThreadRow` on iOS, `AsideShareActiveThreadRow` on Android) showing `Share active GOAT thread` with live `On`/`Off` state, the exact Web security hint from PR #7718, and `Change this in GOAT desktop Settings.` across all 9 locales (`de/en/es/fr/ja/ko/pt-BR/ru/zh`, using `"zh"` in `Localizable.xcstrings`).

2. **Android effort slider alignment (`ModelPickerState.kt`, `ModelPickerControls.kt`, `ThreadComposerSheets.kt`, `AsideUxParityTest.kt`):**
   - Unified `ModelPickerState.displayedEffort(draft, model)` across `effortTitle`, `isDefaultEffort`, and `EffortSliderDeckRow` -> `PickerEffortRail` so empty raw effort with default `High` aligns the slider thumb and semantics (`ProgressBarRangeInfo.current == 2f`, `stateDescription == "High"`) instead of sitting dimmed at the left edge.
   - Added `commitsCurrentStep` on `PickerEffortRail` / `EffortRail` (mirroring iOS `isSliderOnFallback` per pre-PR Opus 5.6 P2 review) so tapping or adjusting TalkBack on a displayed fallback effort still commits that choice.

3. **iOS Model Picker scroll reset on `providerSources` change (`ComposerModelStageView.swift`):**
   - Added `.onChange(of: state.activeProviderSource?.id)` inside the Stage 2 `ScrollViewReader` (guarded on blank search query) using `ComposerModelStageView.sourceChangeScrollTarget(rows:selectedKey:)` to scroll to the selected model when present in the new source list, or to the top row otherwise (matching Android `ModelPickerStageViews.kt`).

4. **Deduplicate Aside setup guidance vs `probe.message` (iOS & Android):**
   - Added `AsideProviderPresentation.distinctProbeMessage(_:comparedTo:)` on iOS (`SettingsProviderAccountAuthView` and `SettingsProviderReadOnlyStatusRow`) and `distinctAsideProbeMessage` on Android (`SettingsProviderAccountsScreen.kt`), omitting duplicate `probe.message` text when it matches either the rendered localized setup guidance or the canonical English setup guidance (case-insensitive, whitespace-collapsed) while keeping distinct diagnostic messages visible.

## Pre-PR Review

- Independent cross-model review via Codex `anthropic/claude-opus-5-6` (`high`): **0 P0, 0 P1**, 1 P2, 7 P3.
- Resolved the P2 (`commitsCurrentStep` fallback commit parity on Android effort slider) and P3 items (#1 iOS scroll target parity + blank-search guard, #3 removed redundant `"Off"` entry in `SettingsSuiteL10nCatalog1.kt`, #4 cleaned unused test binding, #5 single-sourced `AsideProviderPresentation.setupGuidanceSource`, #7 this devlog).

## Verification

- `scripts/disk-preflight.sh`: PASS (131 GB free, kache 2.4.0 healthy)
- `cargo test --locked -p goat2-client-core`: PASS (933 unit tests + integration tests, 0 failures)
- `cargo clippy --locked -p goat2-client-core -- -D warnings`: PASS (0 warnings, `0` `.dSYM` bundles)
- iOS `swift build --build-tests` + `swift test --skip-build --filter 'AsideUxParitySnapshotTests|AsideUxParityTests|Wave8FLocalizationCompletenessTests|Build33LocalizationTests|SettingsProvider'`: PASS (123 Swift tests + 15 XCTests, 0 warnings in changed files; `AsideUxParitySnapshotTests` rendered Light+Dark `@2x` headless PNGs via `NSHostingView`)
- Android `:app:testDevCutoverDebugUnitTest` (`AsideUxParityTest`, `OptionAModelPickerTest`, `ThreadSheetsParityTest`, `Beta23PrPerfSettingsTest`, `Wave8FLocalizationCompletenessTest`): PASS (58 tests, 0 failures; rendered Light+Dark headless Compose PNGs via Robolectric)
- `pnpm check:ratchets`: PASS (0 Swift/Kotlin files >= 800 lines, all ratchets green)
- `node scripts/check-surface-parity.ts`: PASS (0 findings)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (run on final commit)
- `NOT RUN:` Full workspace `cargo test --workspace`, live paired simulator/emulator E2E (`scripts/mobile-paired-e2e.ts`), Android `:app:testPreviewDebugUnitTest` (covered by `:app:testDevCutoverDebugUnitTest` which shares the same Compose/unit test sources), and iOS `-Xswiftc -warnings-as-errors` (blocked by pre-existing untouched `LiveGoatCoreClient+SideChats.swift:160` `#VariableNeverMutated` warning; changed iOS files compiled with 0 warnings).
