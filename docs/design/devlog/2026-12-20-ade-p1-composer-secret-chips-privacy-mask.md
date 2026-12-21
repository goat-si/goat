# Devlog: Composer Memory-Only Secret Isolation Chips & CSS.highlights Privacy Mask

- **Date**: 2026-12-20
- **Branch**: `feat/ade-composer-secret-chips-and-privacy-mask`
- **Base**: `origin/goat2` (`a83b2e181`)
- **Work Class**: C4 (Security & Privacy, Web UI + shared `@goat2/secret-redaction` subpath)

## Summary

Implemented two P1 web UX and privacy features strictly following Recessed Precision web invariants (`0/0`), zero new `useEffect` hooks, zero React Compiler bailouts, linear-time regex discipline (`check:regex-linear` 0 regressions), and full 9-locale web i18n coverage:

1. **Composer Pasted API-Key Memory-Only Isolation Chips & 1-Click Batch Vaulting (`apps/web`, `packages/secret-redaction`)**
   - Added lightweight `@goat2/secret-redaction/text` subpath (`packages/secret-redaction/src/textSpans.ts`, `"sideEffects": false`) exposing `findSecretSpans(text, { ruleIds })` backed directly by GOAT 2's canonical `rules.json` engine (no ad-hoc regexes, zero changes to `rules.json` or Rust parity, and excludes browser `evaluateGuard*`/`pageWitness` from web first-frame budgets).
   - Extracted `handleComposerEditorPaste` (`apps/web/src/composer/composerPasteDispatch.ts`), shrinking `ComposerPromptEditor.tsx` below `1000` lines while enforcing hidden-character sanitization (`evaluateLargePaste`) before high-confidence secret extraction (`extractIsolatedSecrets`).
   - Raw secret strings live exclusively in a private non-exported `Map<string, string>` inside `apps/web/src/composer/composerSecretStore.ts`, completely decoupled from React snapshots, DOM attributes, `localStorage` drafts, and IndexedDB `LargePasteChip` blobs.
   - Added `ComposerSecretChipStrip.tsx` above the composer editor with calm monochrome Recessed Precision chips (`sk-••••1234`, `PEM •••• KEY`), 1-click **Save to Vault** and **Save all to Vault (N)** batch vaulting wired into `ManagedSecretsVault` (`createHostSecretsStore`), intentional **Insert raw** unmasking, and **Dismiss** cleanup (rewriting placeholders in both TipTap and `LargePasteChip` attachments and scrubbing RAM on send, stash, history recall, edit exit, and unmount).

2. **Non-Destructive `CSS.highlights` Screen-Share Privacy Mask (`apps/web`)**
   - Added linear-time sensitive-span scanner `apps/web/src/privacy/privacyMaskPatterns.ts` covering emails, POSIX/Windows/tilde home directory paths, API tokens/keys (via `@goat2/secret-redaction/text`), IPv4 addresses, private/internal hostnames, and SSH targets.
   - Added persisted preference store `apps/web/src/privacy/privacyMaskStore.ts` (`goat2:privacy-mask-enabled` with cross-tab `storage` sync and `useSyncExternalStore`) and non-React DOM controller `apps/web/src/privacy/privacyMaskController.ts` mounted from `AppRoot.tsx`'s existing `WithProviders` lifecycle (0 new `useEffect`).
   - Uses `CSS.highlights` (`::highlight(goat-privacy-mask)` in `apps/web/src/app.css` gated by `html[data-privacy-mask="true"]` with opaque paint-only tokens), `StaticRange`, `WeakMap<Text>` scan cache, `requestAnimationFrame` mutation coalescing, lazy dynamic import of `privacyMaskPatterns.ts` (0 bytes in entry bundle while OFF), open `ShadowRoot` traversal with clean style teardown, and graceful no-op when `CSS.highlights` is absent.
   - Wired three entry points: **Settings > General > Reading & accessibility** (`GeneralDisplayReadingSection.tsx` + settings search), **Command Palette** (`privacyMaskPaletteItem.tsx`), and the **Workspace rail quick toggle** (`PrivacyMaskQuickToggle.tsx`).

## Review Gates

- **A-Gate (`antigravity/gemini-4-neon`, high, `thr_696c2be67d033ef80ab9066daa376b9d`)**: `REVISE` -> `APPROVE` after addressing 4 P0s (`rules.json` structural-vs-token rule priority & `bearer-auth` leading-whitespace trimming, canonical `draftIdentity` <-> `draftKey` scope normalization, hidden-char pre-sanitization & `LargePasteChip` placeholder rewriting, vault race/suffix dedupe) and 6 P1s (`./text` bundle subpath, opaque `::highlight` + `StaticRange` + `WeakMap`, open `ShadowRoot` styling, `V1Boundary` + `railFooterButton`, core i18n keys + `CATALOG_TITLE_KEYS`, zero orphan exports).
- **C-Gate (`antigravity/gemini-4-neon`, high, `thr_e1c9a09221ddc2c14d9234bcca32913c`)**: R1 flagged 1 P1 (stale `largePastes` closure across sequential batch-vault steps on a multi-secret `LargePasteChip`) + 3 P2s; resolved in commit `960ba79ed` with an end-to-end multi-secret `LargePasteChip` batch-vault regression test; R2 returned **`APPROVE`**.

## Verification Evidence

- `pnpm --filter @goat2/secret-redaction typecheck` — exit 0
- `pnpm --filter @goat2/secret-redaction test` — 8 test files, 593/593 passed
- `pnpm --filter @goat2/web typecheck` — exit 0
- `pnpm --filter @goat2/web exec vitest run --project unit src/composer/composerSecretIsolation.test.ts src/composer/ComposerSecretChipStrip.test.tsx src/privacy/privacyMask.test.ts src/settings/general/GeneralSections.i18n.test.tsx src/settings/GeneralSettingsPage.test.tsx src/composer/ComposerPromptEditor.test.tsx src/composer/largePasteWorkflow.test.tsx` — 7 test files, 43/43 passed (incl. multi-secret `LargePasteChip` batch-vault regression test)
- `pnpm --filter @goat2/web exec vitest run --project browser src/privacy/PrivacyMask.browser.test.tsx` — 1/1 passed in Chromium (`CSS.highlights` light + open shadow DOM, `textContent` immutable, `window.getSelection().toString()` intact)
- `node scripts/react-compiler-bailouts.ts` on touched components — 0 bailouts
- `pnpm check:regex-linear` — 0 regressions, 0 new allow comments
- `pnpm check:i18n` — 9 locales, 12,241 keys, 0 missing, 0 hard-coded UI text
- `pnpm --filter @goat2/web check:entry-bundle` — PASS (entry 4,698,476 B raw / 1,402,241 B gzip; `threads with a terminal drawer` 2,953,806 B gzip vs 2,960,000 B budget, 6,194 B headroom after lazy-loading `composerSecretIsolation.ts` behind a synchronous literal-prefix fast-path prefilter and `settings/secrets/hostAdapter.ts` on vault click; 0 lazy English keys in entry; all feature budgets green)
- `pnpm check:ratchets` — exit 0 (`recessed-precision-web-invariants` 0/0, `react-compiler-bailouts` 0/0, `react-effect-hooks` 139/139, `file-lines-over-1000` 0/0, `frontend-layer-violations` 0/0, `ts-orphan-exports-and-stubs` PASS)
- `node scripts/check-discipline.ts origin/goat2 HEAD` — 0 findings

## NOT RUN

- Full-workspace Rust `cargo test` / whole-package Vitest sweep (no Rust files modified; deferred to remote PR CI per owner directive).
