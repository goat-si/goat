# P3 client convergence + bundle hotspot Cut 1 (2026-12-10)

Lane P3-Client-Cut1, branch `goat2_p3-mobile-client-convergence-cut1`, base `ae4ef4568cd` (decision D-2026-12-10-B, Cut 1).

## Audit

- Web entry chunk measured with a real `vite build` and a stats plugin that dumps each chunk's modules (scratch config,
  not committed). The largest third-party package the web entry chunk got through `packages/v1/client-runtime` was
  `unbash` (158,535 B rendered), reached through `work-log/embeddedScripts.ts`. `ShellCommandBlock` already imported
  that module lazily, but lifted `HighlightedTokens.tsx` imported it statically for the token merge alone, so Vite
  reported `INEFFECTIVE_DYNAMIC_IMPORT` and kept the parser in the entry chunk.
- `packages/v1/client-runtime/src/goat2/` held six phone modules that depend only on `@goat2/client` and
  `@goat2/contracts-rs`: fleet interest sessions, thread confirmation, git pull and git text generation capability flags,
  the bot model policy entry and the plan mode switch. The phone imported them from `@goat/client-runtime` in 41 files.
- `@clerk/expo` and `goat-websocket`: no runtime references left in `apps/mobile` (only a config test asserting the
  plugin is absent and one comment), so nothing to remove.

## Change

- `withEmbeddedScripts`, `EmbeddedScript`, `SyntaxToken` move to `packages/goat2-client/src/embeddedScriptTokens.ts`. The
  v1 parser module re-exports them (adapted v1-lift record); `HighlightedTokens` imports them through
  `apps/web/src/v1/seam/goat2/timeline/embeddedScriptTokens.ts` (adapted record); the phone imports them from
  `@goat2/client`.
- The six modules move (`git mv`) to `packages/goat2-client/src/appState/` behind subpath exports
  (`@goat2/client/fleet-interest`, `/thread-confirmation`, `/git-pull-capability`, `/git-text-generation`,
  `/bot-model-policy`, `/plan-mode-switch`), one subpath each so phone tests keep mocking one module.
  `packages/v1/client-runtime/src/goat2/fleetInterest.ts` stays as an `export *` of the new subpath for
  `apps/mobile/src/connection/platform.ts` (held by PR #5052); delete it once that file is repointed.
- Test-only exports surfaced by the unwired-seam audit once the code left the lifted package:
  `gitTextGenerationEnabled` is gone (tests read `gitTextGenerationStatus`), and tests reset the exported
  `goat2ThreadConfirmations` tracker instead of `clearGoat2ConfirmedClientRequestIdsForTests`.
- Parity: one scenario (`@goat2/client/testing/embeddedScriptTokens`) runs in `@goat2/client`, the web seam test and
  `apps/mobile/src/lib/highlights.parity.test.ts`; the web and phone tests also check the real parser finds the
  scenario's script spans. `appState/fleetInterest.test.ts` covers the session store without a socket.

## Numbers

| Measure | Before | After |
|---|---|---|
| Web entry chunk, minified | 10,585,083 B | 10,489,776 B (-95,307) |
| Web entry chunk, gzip (vite report) | 3,289.50 kB | 3,265.07 kB |
| `unbash` rendered in the web entry chunk | 158,535 B | 0 (own lazy 94 KB chunk) |
| iOS Hermes bundle (`expo export --platform ios`) | 35,553,308 B | 35,552,695 B |
| `@goat/client-runtime/goat2/*` references in apps/mobile/src | 84 | 41 |
| `@goat/client-runtime` specifier references, apps/mobile/src + apps/web/src | 2,432 | 2,390 |
| `packages/v1` lines | | +26 / -494 |

The phone still parses shell commands synchronously in `lib/highlights.ts`, so its bundle keeps `unbash`.

## Verification (HEAD of this branch)

- `packages/goat2-client`: `npx vitest run`: 92 files, 794 tests passed.
- `packages/v1/client-runtime`: `vp test run src/goat2 src/work-log`: 84 files, 863 tests passed.
- `apps/mobile`: `vp test run --project unit --project react`: 890 files, 8,423 passed, 1 skipped.
- `apps/web`: seam test `embeddedScriptTokens.test.ts` 6 passed.
- `pnpm -r typecheck` (serial) exit 0; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings; `pnpm check:ratchets` passed.
- `expo export --platform ios` resolves every new subpath through Metro and Hermes.
- Review: Codex gpt-6.1-terra xhigh, read-only, no P0/P1. P2: the web bundle guard checks the HighlightedTokens source,
  and the chunk numbers above come from the stats build.

NOT RUN: GOAT Dev iPhone simulator boot and paired screenshot evidence; full apps/web unit suite; Playwright e2e.
