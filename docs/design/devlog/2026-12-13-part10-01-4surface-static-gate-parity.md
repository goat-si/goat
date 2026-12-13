# PRD Part 10-01: Mandatory GOAT AST Parser & 4-Surface Static Architecture Gate Parity

## Goal

Audit `scripts/`, `tools/oxlint-plugin-goat2/`, and `.github/workflows/ci.yml` against PRD Part 10-01's 4-surface
static architecture gate matrix (`Web | Desktop | Mobile | Server-CLI`) and close every concrete missing static, AST,
and binary-integrity gate without duplicating existing checks, slowing Fast CI, or touching `crates/goat2-host-core/src/`,
`apps/mobile/`, or `.github/workflows/goat2-release*.yml`.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `6deac2c68d` (initial audit) -> rebased pre-push onto `2f90cb0744` (2026-12-13, after `#5920` fixed `GoatThreadFeedView.kt`).

### Already Enforced (Not Duplicated)
- **AST Lint (Web/Desktop/Mobile):** `tools/oxlint-plugin-goat2` (7 rules in `.oxlintrc.json`: `store-selector-hygiene`,
  `ime-enter-guard`, `no-quadratic-buffer-concat`, `no-inline-schema-compile`, `no-raw-host-wire-bypass`,
  `no-unregistered-mcp-tool`, `no-hermes-unsupported-apis`) + `scripts/lib/ratchets.ts` / `ratchet-perf-safety.ts` TS AST scanners.
- **Layer Boundaries:** `scripts/check-layers.py` (65 Rust crates DAG), `scripts/check-frontend-layers.py` (L0..L4 frontend DAG),
  `scripts/lib/ratchet-client-core.ts` (`@goat2/client` Zone A/B purity), `scripts/lib/ratchet-features.ts` (P15-10 feature slots).
- **Cross-Surface Contract / Parity Drift:** `scripts/check-surface-parity.ts` (shared-core, 399 `ClientFrame`/`HostFrame`
  operations x 4 surfaces, paired diff, golden vector registry, exhaustive switches), `scripts/audit-unwired-seams.ts`,
  `scripts/mcp-catalog-codegen.ts --check`, `scripts/generate-feature-index.ts --check`.
- **Entry Bundle / Wire Budget:** `apps/web/scripts/check-entry-bundle.mjs`, `apps/web/scripts/check-web-flat.mjs`, `.github/workflows/wire-budget.yml`.
- **Web & Desktop i18n:** `scripts/lib/web-i18n.ts`, `web-i18n-hardcoded.ts`, `web-i18n-layout.ts`, `desktop-i18n-hardcoded.ts` (all run via `pnpm check:ratchets`).
- **Web React Compiler:** `scripts/lib/react-compiler-bailouts.ts` (`react-compiler-bailouts`, `react-compiler-unlisted-bailouts`).

### Concrete Gaps Found & Closed
1. **REJ-06 Private SPI Zero-Tolerance (Server-CLI Rust + Desktop Native Swift/ObjC/C + Helper Build Scripts):**
   - Previously checked only in macOS-only manual `scripts/test-computer-use-helper.sh` (Swift only, never in Fast CI, zero Rust/ObjC coverage).
   - Added `scripts/lib/ratchet-private-spi.ts` + `scripts/lib/ratchet-private-spi.test.ts`, wired as ratchet `macos-private-spi-symbols` (`max: 0`).
   - Scans production Rust (`crates/`), Swift (`apps/desktop/native/`), ObjC/C (`crates/`, `apps/desktop/native/`), and helper build scripts (`scripts/build-computer-use-helper.sh`, `scripts/build-dev-app.sh`, `apps/desktop/scripts/`) for `SkyLight`, `_AXUIElementGetWindow`, `_?SLPS*`, `_?SLS[A-Z]*` (exact `SLSA` exempt), `_?CGS[A-Z]*` (exact public `CGSSessionScreenIsLocked` exempt), and `PrivateFrameworks/<Name>.framework`, with comments/`#[cfg(test)]` masked and strings preserved.
2. **Android `ExpoView` Layout Integrity (Mobile Native Kotlin):**
   - Previously zero static enforcement for Android `ExpoView` subclasses embedding `RecyclerView`/`WebView`/`ViewPager2`/`NestedScrollView` without `override val shouldUseAndroidLayout = true` (or manual `onMeasure` + `onLayout`).
   - Added `scripts/lib/ratchet-android-expoview.ts` + `scripts/lib/ratchet-android-expoview.test.ts` + shrink-only baseline `scripts/android-expoview-layout-allowlist.json`, wired as ratchet `android-expoview-missing-layout` (`max: 0`).
   - **Audit Validation:** During the initial audit at `6deac2c68d`, this scanner immediately caught `apps/mobile/modules/goat-thread-feed/android/src/main/java/expo/modules/goatthreadfeed/GoatThreadFeedView.kt` (`GoatThreadFeedView`, missing `shouldUseAndroidLayout = true`) — the exact live Android bug fixed in `#5920` (`fea601f50c`, `#5914`). After rebasing pre-push onto `2f90cb0744`, `scripts/android-expoview-layout-allowlist.json` starts empty (`[]`, `0 / 0`), guarded shrink-only in `scripts/check-frontend-layers.py --changed`.
3. **Mobile i18n & React Compiler Parity in Fast CI (Without Duplicating Existing Mobile Gates):**
   - Dual A-Gate reviews caught that `apps/mobile/src/reactCompilerCoverage.test.ts` already tests all 1,971 mobile files using Mobile's real Metro Babel compiler (`KNOWN_BAILOUTS = {}`, whereas web's Oxc compiler falsely flagged `MobileMediaViewer.tsx#ViewerMedia`), and `apps/mobile/src/i18n/catalogs.test.ts` + `localeCatalogs.test.ts` already cover AST `gt()` hashes and recursive ICU placeholders in 1.3 s — the real gap was that neither ran in Fast CI.
   - Wired `src/i18n/catalogs.test.ts` and `src/i18n/localeCatalogs.test.ts` unconditionally into `fast-typescript` (~1.3 s).
   - Wired `src/reactCompilerCoverage.test.ts` into `fast-typescript` gated on `needs.changes.outputs.mobile_changed == 'true'` (`apps/mobile/` or `pnpm-lock.yaml`), giving 0 s overhead on non-mobile PRs while running Mobile's exact Babel compiler in Fast CI on every mobile change.
   - Added `scripts/lib/mobile-i18n.ts` + `scripts/lib/mobile-i18n.test.ts` (runs in `pnpm check:ratchets`, ~55 ms) covering the three uncovered pieces: Web vs Mobile 9-locale parity, `localeCatalogs.ts` 1:1 `require("./translations/<locale>.json")` binding validation, and zero empty/non-string catalog values.
4. **Desktop Binary Integrity & Diff Discipline in Fast CI:**
   - Wired `node --test scripts/verify-electron-fuses.test.ts` and `node scripts/verify-electron-fuses.ts` into `fast-typescript` (~0.3 s, enforces 4-plist minimal macOS entitlements 0% `disable-library-validation` + 6 `@electron/fuses` locks + Decision B1 `RunAsNode` + ASAR integrity verifier).
   - Wired `node --test scripts/check-discipline.test.ts` and `node scripts/check-discipline.ts` into `hygiene` (~0.2 s, Node built-ins only; verified 0 findings across the last 50 commits on `origin/goat2`).
5. **Shrink-Only Guard & Rust Layer Unit Tests:**
   - Added `--root <dir>` to `scripts/check-layers.py` and RED -> GREEN unit tests in `scripts/lib/check-layers.test.ts`.
   - Extended `scripts/check-frontend-layers.py` `grown_lists()` to guard `scripts/android-expoview-layout-allowlist.json` and `scripts/react-compiler-bailouts.json` (including bootstrap verification when absent at base and rejecting reason-note mutation on existing keys), with tests in `scripts/lib/frontend-layers.test.ts`.

## Dual A-Gate Plan Review Notes

- Reviewer A1 (`antigravity / gemini-4-neon`): flagged REJ-06 left-boundary/exact-`SLSA`/ObjC/Swift-multiline-string details, recursive ICU placeholders in `ru.json`, `--changed` bootstrap & note-mutation bypass, and Kotlin property/masker edge cases — all fixed in Phase B.
- Reviewer A2 (`codex / anthropic/claude-opus-5-5`): caught that `reactCompilerCoverage.test.ts` already enforces Mobile React Compiler via Babel (`KNOWN_BAILOUTS = {}`), that `catalogs.test.ts` already covers Mobile i18n, and that `check-discipline.ts` itself was missing from `hygiene` — all adopted in Phase B.

## Dual C-Gate Code Review Notes

- Reviewer C1 (`antigravity / gemini-4-neon`) on `bdbefe14c38b`: **PASS** (0 P0, 0 P1; 2 P2 polish items applied: empty `src/lib.rs` in `check-layers.test.ts` fixtures for Python 3.9 fallback, and comment masking before `CATALOGS` regex in `mobile-i18n.ts`).
- Reviewer C2 (`codex / anthropic/claude-opus-5-5`) on `bdbefe14c38b`: **PASS** (0 P0, 0 P1; 1 P2 polish item applied: fail closed on non-forced push when `PUSH_BEFORE` is not an ancestor in `hygiene` discipline step, matching `check-frontend-layers.py`).

## Verification Proofs

Observed on 2026-12-13 against base `origin/goat2` (`2f90cb0744`):

- `node --test scripts/lib/ratchet-private-spi.test.ts scripts/lib/ratchet-android-expoview.test.ts scripts/lib/mobile-i18n.test.ts scripts/lib/check-layers.test.ts scripts/lib/frontend-layers.test.ts` -> 45 passed, 0 failed.
- `node --test scripts/verify-electron-fuses.test.ts scripts/check-discipline.test.ts` -> 34 passed, 0 failed; `node scripts/verify-electron-fuses.ts` -> PASS (0% disable-library-validation across 4 plists).
- `pnpm run check:ratchets` -> PASS (11,383 source files scanned; `macos-private-spi-symbols: 0 / 0`, `android-expoview-missing-layout: 0 / 0`, `file-lines-over-1000: 0 / 0`, all `scripts/lib/**/*.test.ts`, `mcp-catalog-codegen`, `generate-feature-index`, `audit-unwired-seams` green).
- `python3 scripts/check-layers.py --manifests` -> ok, 65 crates, 0 without a layer, 0 layer violations.
- `python3 scripts/check-frontend-layers.py --changed origin/goat2` -> ok, 0 new, 0 stale, 0 added, 0 loosened, 0 exemption list additions.
- `node scripts/check-surface-parity.ts --no-diff` -> 0 findings; `node --test scripts/check-surface-parity.test.ts` -> 26 passed.
- `pnpm -r --workspace-concurrency 4 typecheck` -> PASS across all workspace packages and apps.
- `pnpm --filter @goat2/oxlint-plugin test` (232 passed) + `typecheck` + `pnpm lint:oxlint` -> 0 warnings, 0 errors across 12,142 files.
- `pnpm --filter @goat2/web exec vitest run --project unit src/lib/ratchets.test.ts` -> 9 passed.
- `pnpm --filter @goat/mobile exec vp test run --project unit src/lib/coreParity.test.ts src/lib/highlights.parity.test.ts src/i18n/catalogs.test.ts src/i18n/localeCatalogs.test.ts` -> 22 passed; `src/reactCompilerCoverage.test.ts` -> 1,971 passed.
- `actionlint .github/workflows/ci.yml` + `python3 scripts/check-workflow-pins.py` -> PASS (11 files, every `uses:` ref pinned).
- Strict invariants verified: 0 lines touched under `crates/goat2-host-core/src/`, `apps/mobile/`, or `.github/workflows/goat2-release*.yml`.

NOT RUN: `ci.yml` `lane=full` / `ci:*` opt-in jobs (Merge Freeze policy: Fast CI only, 0 `ci:*` labels, `merge=false`); Linux `verify-electron-fuses.ts` execution is verified by GitHub Actions Fast CI on the PR head.
