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

**W1. One rule set.**
- Scoring: both apps call `composer_score_trigger_fields`. The three app copies leave the production code.
- Approval QR: both apps call `classify_approval_qr_payload`. The apps keep their own types, wording and routing. One export is added for the origin
  check that `LiveQrApprovalClient.swift` needs on its own. The security rules must not loosen: a code that either app refuses today stays refused.
- A build without the library (`swift test` on a Mac, the `uniffiStub` variant) uses a stand-in, as in `TerminalErgonomicsStandIn.swift`. One JSON file
  of vectors runs in Rust, Swift and Kotlin and holds the stand-ins to the core. Where the copies disagree today, the vectors record it and the
  decision is written below before the code changes.

**W2. Kotlin fallbacks leave the release.** The copies in point 3 move to `src/uniffiStub`. `src/uniffiDirect` gets the matching half. The open question
for the audit: what a release does when the library cannot be loaded. Today some of these paths carry on with the Kotlin copy.

**W3. Smaller library.**
- Exports that nothing calls lose `#[uniffi::export]`. The Rust functions and their Rust tests stay. An export stays when `native/`, a smoke test or an
  open branch uses it. The list goes in this entry with the check for each group.
- Linker settings are changed only with a measured gain on the same commit. Candidates: Android packed relocations (documented for API 23, the
  app's minimum is 24), safe identical code folding, fat LTO. RELR needs API 28 or 30 and is out.
- The desktop and host profiles do not change.

**W4. Smaller files.** The files that W1 and W2 touch end at 600 lines or fewer. Then as many of the largest files as fit, outside the areas
other lanes hold: `ThreadRequestWireParser.kt`, `FilesBrowserViewModel.kt`, `PullRequestListStateHolder.kt`, `LiveThreadRuntimeStore.swift`,
`PullRequestDetailViewModel.swift`, `PullRequestCandidatePickersView.swift`. These are moves without logic changes. 296 production files are over
600 lines, so most of them stay for later work.

**W5. Shared test helpers.** Repeated helpers move to one support file per app: the in-memory secret store, window capture, Compose roots, source readers,
snapshot writers. No test function and no assertion is removed. The number of tests before and after must match, apart from added tests.

### Not touched

Push notifications, `GoatBotPageProjection*.swift`, `GoatBotReplyText.kt`, `apps/android-bridge`, the phone-use files, and the Korean string files.

### Checks

`cargo test` and Clippy for both crates, `cargo fmt --check`, Android unit tests with stubs and with the real library, focused iOS tests with
`-collect-test-diagnostics never`, `check:ratchets`, `check:parity`, `check:layers`, `check-discipline.ts`. Size: stripped arm64-v8a bytes before and after
from the same machine and command. Both apps change at run time, so the pull request needs Light and Dark screenshots from its final head.

## Decisions

- 2026-12-25: remove exports, keep functions. Deleting them would also delete Rust tests, which the task forbids.

## Verification Proofs

None yet.

## Open Gaps

None recorded yet.
