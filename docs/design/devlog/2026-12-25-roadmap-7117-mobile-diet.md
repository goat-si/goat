# Mobile diet: one Rust rule set, smaller files, smaller library (#7117, #6844)

## Goal

The native apps keep one implementation of each non-UI rule, in `goat2-client-core`. The Rust library carries only what an app calls.
Nothing a person sees or does changes.

## Baseline & Audit Evidence

Baseline: `goat2` at 35f7f0c3a7 (2026-12-25). Observed on that commit unless a line says otherwise.

| Measure | iOS | Android |
|---|---:|---:|
| Production lines (`Sources`; `src/main` + `src/uniffiDirect`) | 491,787 | 469,526 |
| Test lines | 268,330 | 274,580 |
| Production files over 600 lines | 147 | 149 |
| Test files over 600 lines | 116 | 142 |
| Exactly repeated test declarations, lines that one shared copy would remove | 851 | 2,257 |

The repeats were counted by a scratch script that compares whole declarations of five or more lines after removing whitespace, comments and
access modifiers.

### Rules that exist more than once

1. **Search scoring of the composer menus.** Rust: `crates/goat2-client-core/src/composer_subagent/composer_scoring.rs`, exported as
   `composer_score_trigger_fields` and called by neither app. Copies: `ComposerTriggerRanking.swift:49-173`, a second Swift copy in
   `ComposerSlashCommandCatalog.swift:207-290`, and all of `ComposerTriggerScoring.kt`.
2. **Approval QR codes.** Rust: `crates/goat2-client-core/src/links/approval_qr.rs`, exported as `classify_approval_qr_payload` and called by
   neither app. Copies: `QrApprovalScanClassifier.swift` and `ApproveQrParser.kt`.
3. **Kotlin copies kept for test runs without the library.** They sit in `src/main`, so every release ships them, although their own comments say
   they run only when the library is absent: `SupervisorFallbackEngine.kt` (689 lines in the file), `PairingLinkParser.kt` (from line 166),
   `RustCloudAuthBindings.kt` (from line 240), `RustWave2SettingsAdapter.kt` (from lines 71 and 286), `RustWave2DiagnosticsRedactor.kt`,
   and parts of `ThreadBoardWireProjector.kt` and `ThreadInternalDeliveryParser.kt`.

### Library size

- Reported in `2026-12-24-android-beta27-ship.md`: 35,301,352 bytes for arm64-v8a.
- Profile `release-mobile`: `opt-level = "s"`, thin LTO, one codegen unit, `panic = "unwind"`. UniFFI needs unwinding, so `abort` is out.
- Every UniFFI export is a root that the linker keeps. A name search over both apps finds 368 of 1,414 exported functions and methods that
  neither app names. Some of those are named by `native/ios`, `native/android` or the smoke tests. The search cannot see a method that shares its
  name with another one, so 368 is a lower bound.
- The dependency tree holds `schemars`, `ts-rs`, `regex`, `toml` and two versions each of `hmac`, `digest` and `webpki-roots`. How much of them is
  in the linked library is not measured yet.

NOT RUN yet: a baseline build of the Android library on this commit, and any size experiment.

## Plan

Second version, after audit round 1. What changed and why is under Decisions.

**W1. One rule set.**
- Scoring: `rankComposerTriggerRows` and its neighbours in `ComposerTriggerRanking.swift`, and `ComposerTriggerScoring.kt`, call
  `composer_score_trigger_fields`. First the Rust fold changes to what both apps and the web do: decompose, drop U+0300 to U+036F, compose, lower case.
  It uses `icu_normalizer`, which is already in the lock file through `url`. Without this step "viet" would stop finding "Việt".
- `ComposerSlashCommandCatalog.swift` keeps its own scoring. Its numbers differ on purpose or by accident, and a test pins them (0.369 where Rust
  gives 0.279), so changing it needs a ruling. It is listed under Open Gaps.
- Approval QR: both apps call `classify_approval_qr_payload`. Two more functions get an export because callers need them alone: the external approval
  link check (`GoatDeepLink.swift:167` and `:325`) and the web origin check with its loopback option for tests. The adapters refuse a code that contains
  U+FEFF and a negative time before they call Rust, because the apps refuse those today and Rust would accept the first.
- One vector file runs in Rust, Swift and Kotlin. It holds every input class from the audit, and each one was first run against the old app code.

**W2. Kotlin fallbacks leave the release.** Only these six: supervisor, pairing link, cloud auth, preferences store, settings store, redactor.
- They move to a new folder, `src/coreStandIn/java`. The `uniffiStub` build compiles it into the app. A build with the library compiles it into the unit
  tests only, so tests such as `Beta19FfiWire1RuntimeShellHubTest` still compile in both.
- Code that releases run stays in `src/main`: `previewMergedNotificationsJson` with the merge below it, and all of `ThreadBoardWireProjector.kt` and
  `ThreadInternalDeliveryParser.kt`.
- A release whose library does not load gets, for each seam:

| Seam | Today | After |
|---|---|---|
| Supervisor | Kotlin engine dials | a binding that never dials, every computer reads as disconnected |
| Pairing link | Kotlin parser | the existing "Invalid or unsupported pairing link." |
| Cloud auth | Kotlin session manager | the existing `FfiCloudAuthException.SecretStoreFailed`, which callers already handle |
| Preferences, settings store | Kotlin store | default values in memory, and a write reports failure |
| Redactor | Kotlin rules | a fixed placeholder, never the original text |

  Each row gets a test that makes the native call fail.

**W3. Smaller library.**
- An export is removed only when neither app, `native/`, a smoke test, `crates/goat2-client-ffi/tests/bindgen.rs`, the Gradle gate
  (`app/build.gradle.kts:142-387`) nor a planned lane names it. The audit counts 235 such names. The `thread_window` exports stay for SN-I3 and SN-A3.
- Functions that become dead code under Clippy are removed only if no test calls them. Otherwise they stay exported. No `allow(dead_code)`.
- Linker settings: safe identical code folding and fat LTO land only with a measured gain. Android packed relocations are measured but do not land here: they need
  a start on API 24, and no machine this work may use has that system image.

**W4. Smaller files.** The files that W1 and W2 touch end at 600 lines or fewer. Two more per platform, picked from the largest that no test reads
as source text and no other lane holds. Moves only, checked by comparing the moved text.

**W5. Shared test helpers.** Android: the in-memory secret store, window capture and Compose roots. iOS: the snapshot writers. The number of tests and the number of
assertion calls are compared before and after. The rest of the repeats stay for later work.

### Not touched

Push notifications, `GoatBotPageProjection*.swift`, `GoatBotReplyText.kt`, `apps/android-bridge`, the phone-use files, and the Korean string files.

### Checks

- `cargo test` and Clippy for both crates, `cargo fmt --check`, `check:ratchets`, `check:parity`, `check:layers`, `check-discipline.ts`.
- Android unit tests with stubs, and with the real library, each against its own baseline on 35f7f0c3a7.
- Focused iOS tests with `-collect-test-diagnostics never`.
- The library as shipped: a minified release APK with the new arm64-v8a or x86_64 `.so` starts on the shared emulator, opens a thread and makes a Rust call.
- Size: stripped arm64-v8a bytes before and after, from the same machine and command.
- Light and Dark screenshots of the changed screens from the final head, because both apps change at run time.

## Decisions

- 2026-12-25: remove exports, keep functions. Deleting them would also delete Rust tests, which the task forbids.
- 2026-12-25, audit round 1 (independent, claude-opus-5-6 high, reading only) on 8114098b96: FAIL with 0 P0, 7 P1 and 7 P2. All seven P1 were checked in
  the code and accepted: the Latin-only fold, the slash catalogue's own numbers, the unexported link check, release code in the W2 list, the
  undefined behaviour without a library, 43 names in the Gradle gate, and no check that loads the shipped library.
- 2026-12-25: the audit advised leaving all further file splits and most helper sharing to a later pull request. The assignment asks for both, so a small,
  mechanical part stays in.

## Verification Proofs

- 2026-12-25, audit round 2 on 4d128836e0: PASS, 0 P0 and 0 P1. Its P2 notes are taken into the work: names pinned by any test of the FFI crate keep their export,
  a leading U+FEFF answers "not an approval code", a preference patch succeeds in memory without the library, a default settings snapshot is never
  sent to a computer, and shared types stay in `src/main`.
- iOS scoring, old Swift code against the new stand-in, 180,000 random cases in a scratch program: ASCII 60,000 and international text 60,000 with 0 differences.
  With emoji 2,974 of 60,000 scores differ, because iOS counted Unicode scalars where Android and Rust count UTF-16 units. Six of them went from no match
  to a match: the old code missed a Korean initial next to a joined emoji. This is a small change a person could see on iOS.

## Open Gaps

- `ComposerSlashCommandCatalog.swift` scores slash commands with its own numbers. Someone has to decide whether iOS keeps them or takes the shared ones.
- Android packed relocations wait for a start on API 24.
