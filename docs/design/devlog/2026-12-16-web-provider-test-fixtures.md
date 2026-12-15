# Web provider fallback and webview test failures after #6118

## Reproduction and diagnosis

On `09774ab723e369bf57e317b63cb8df62309fe95f`, the four-file command below failed
in two files. The toolbar received `null` and the webview suite failed during import.

- `apps/web/src/NewThreadToolbar.test.tsx:98-103` cast incomplete entries to the wire type.
  The host requires installation and auth data (`crates/goat2-contracts/src/probe.rs:427-447`).
  The web client rejects entries missing either field (`apps/web/src/providers/sanitize.ts:75-87`).
- #6118 added the import at `apps/web/src/newThreadDraft.ts:19`. The webview test's mock
  at `apps/web/src/browser/HostedBrowserWebview.agentActive.test.tsx:38` hid the
  `englishWebText` export used at `apps/web/src/providers/defaultSelection.ts:36`.

## Fix and verification

`d9dbd753cfc66620a326baa9cf82ca77d88c4256` uses the generated provider example and
places a signed-out entry with ready status before the expected provider. The webview
test now loads real translations. Production selection and auth checks are unchanged.

- `pnpm --filter @goat2/web exec vitest run src/NewThreadToolbar.test.tsx src/browser/HostedBrowserWebview.agentActive.test.tsx src/newThreadDraft.test.ts src/providers/defaultSelection.test.ts` passed all 16 tests after the fix.
- The webview was the sole alias mock. The two relative mocks passed all 12 tests with
  `pnpm --filter @goat2/web exec vitest run src/lib/useProtectedSecret.test.tsx src/terminal/terminalCodeBlockPaste.test.ts`.

NOT RUN: Release CI belongs to the integration tip.
