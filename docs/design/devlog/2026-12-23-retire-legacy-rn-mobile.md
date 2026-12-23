# Retire the React Native app from goat2

## Goal

Remove `apps/mobile/` and everything in CI, the ratchets and the package manifests that existed only for it. The native
apps (`apps/mobile-ios`, `apps/mobile-android`), the Rust client core and the web keep working. The source stays on branch
`archive/rn-mobile-legacy`, tag `archive-rn-mobile-legacy-20261223`, which is the base of this work (bc1351a3202).

`packages/client-runtime` stays. It goes once the web no longer imports it.

## What the native apps still read from `apps/mobile/`

| Moved to | What | Read by |
|---|---|---|
| `native/goat-pen-rs/` | FFI build, binding and link checks, Swift and Kotlin smoke sources | both native apps, `crates/goat2-client-ffi` tests |
| `native/goat-highlights/` | wasm2c highlighter, its vendored sources and generator | GoatMobileKit (symlinks), `goat-highlights-core` |
| `native/libghostty-ios/` | GhosttyKit.xcframework, notices, build script | `apps/mobile-ios/Package.swift`, GoatMobileKit |
| `native/libghostty-vt/scripts/` | Android libghostty build and patches | `goat-terminal-core` |
| `native/ios/tests/{terminal-input,pen-shell,thread-feed}/` | tests of the shared Swift sources that ran from RN modules | run by hand |
| `crates/goat2-client-core/tests/fixtures/row-batches.json` | feed reducer fixture | client core and FFI tests |
| `apps/mobile-ios/Tests/Fixtures/rn-archive/` | frozen copies of the RN sources three iOS tests compare against | iOS tests |
| `native/android/libs/goat-thread-feed-core` test `FeedCoreFixtureTest` | Kotlin half of the shared feed fixtures (URL allow rules, links, markdown, WebView limits, tail anchor) | Android unit tests with `-PgoatIncludeSharedNativeLibs=true` |
| `native/licenses/` | Expo text editor MIT notice | license page |

The crate `goat2-pen-rs` had no dependents and is gone. Its two tests without a twin moved: the secret bypass of Z1
compression to `crates/goat2-client-ffi/tests/zstd_secret_bypass.rs`, the acknowledgement window to
`crates/goat2-mobile-transport/src/pen/client/recovery_tests.rs`.

## CI, release and ratchets

- `ci.yml`: jobs `Mobile` and `PR Mobile (opt-in)`, lane `mobile` and the RN path filters are removed. The label
  `ci:mobile` stays: `native-ios.yml` and `native-android.yml` read it themselves and are unchanged.
- The release gate asked for a green `Mobile` job in three places (`goat2-release.ts`, `promotion-verify.ts`,
  `goat2-release.yml`). All three drop it together.
- PR Evidence: the RN rule is gone, the native rule is unchanged. GitHub lists at most 3000 changed files, so the check now reads
  the waiver label before it judges a cut-off list. A head that moved during the check still fails first.
- Ratchets removed: `mobile-file-lines-over-1000`, `mobile-unsafe-dynamic-imports`, `android-expoview-missing-layout`, and the
  two RN perf guards. Lowered: `frontend-layer-allowlist` 1866 to 90, `unwired-stub-placeholders` 16 to 11,
  `deep-relative-package` 9 to 0, surface parity baseline 21 to 6.
- The UniFFI listener guard read only the RN module. It now reads `GoatPenCore` and `goat-pen-core` under `native/`.
- `check-frontend-layers.py` lets an app leave the lattice only with its last file.

## Shared TypeScript only the phone used

With the app gone, `audit-unwired-seams.ts` reported 193 exports with no consumer left, and the baseline may only go down. They
and what only they used are removed from `packages/goat2-client`, `packages/client-runtime`, `apps/web` and `apps/desktop`,
with their tests. None was called by shipped web or desktop code. No open pull request into `goat2` adds a use of a removed
name (observed 2026-12-23, by comparing each diff).

#7106 then moved bot and project code of `client-runtime` into `@goat2/client`, where the audit reads it. That showed 29 more
exports only the phone used, the bot timeline builder among them. They are removed the same way. Tests of code the web still
uses were kept or rewritten without the removed parts.

Left for the client-runtime removal: session code that still writes state only the phone read (pool brain, git pull and
text generation capability, the viewed environment and the foreground resume stagger that reads it).

## Not carried over

- The Expo TestFlight and Android APK scripts and their runbook. The native apps have no upload script yet.
- Hand-run Swift view and layout tests of `goat-composer-editor`, `goat-review-diff`, `goat-bot-roster` and
  `goat-thread-feed`, and the Kotlin geometry tests of `goat-review-diff`. Their sources stay in `GoatMobileKit` and
  `native/android/libs`; the tests are in the archive tag. `apps/mobile-ios` does not link that package today.
- The generator of `agent_activity_mark.xml`. The vector stays and is edited by hand.
- `devCutoverDebug` no longer finds the RN debug keystore by itself. Set `GOAT_ANDROID_DEV_CUTOVER_KEYSTORE_FILE` to upgrade
  over an installed RN Dev app.

## Verification

Recorded in the pull request with its head SHA.
