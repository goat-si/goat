# Part 3: host client core (the web HostClient layer chain in @goat2/client)

Branch `goat2_part3_host_client_core`, base `origin/goat2` 4dec1ea490. Class C3 (shared client core, web host client
boundary). Follows [Wave 7](./2026-12-09-part3-wave7-unified-client-core.md), which left the web side as "the
`HostClient` layer chain owning the maps, timers, listeners, `window` events, perf hooks, send traces and webT i18n".

## Plan (P)

Baseline: `host-client-lines` 2502 / 2502, `goat2-client-impure-imports` 0 / 0. Target: below 1,500.

After Wave 7 every decision of the chain already lived in `@goat2/client`; what kept the eleven layer files
(`state`, `snapshot`, `commands`, `threads`, `workspace`, `feeds`, `watches`, `settings`, `forge`,
`connection`, `frames`) in web was a short list of browser and web dependencies. Each becomes one member of a
`HostClientPlatform` port, and the chain moves (`git mv`, so history follows) to
`packages/goat2-client/src/hostClient/`:

| Old web dependency | Platform member |
|---|---|
| `setTimeout` / `clearTimeout` | `timers` |
| `queueMicrotask` | `queueMicrotask` |
| `typeof requestAnimationFrame`, `requestAnimationFrame`, `cancelAnimationFrame` | `hasAnimationFrames`, `requestAnimationFrame`, `cancelAnimationFrame` |
| `document.visibilityState === "hidden"` | `documentHidden` |
| `goat2PerfHook`, `performance.now` | `perfHook`, `monotonicNow` |
| `recordSendTrace`, `sendTraceDigest`, `recordCardsReset` | same names |
| `hostHttpBase()` | `hostHttpBase` |
| `sanitizeProviderEntries` (web providers) | `sanitizeProviders` |
| `remoteThreadContextUnsupportedError(..., getWebLocale())` | `remoteThreadContextError` |
| `remoteProviderFlowsOutdatedError` (webT copy) | `remoteProviderFlowsOutdatedError` |
| `botRows(state)` fallback for a bot without a profile | `botSessionThreadId` |
| `window.dispatchEvent("goat2:cua-emergency-stop")` | `computerUseStopped` |
| `console.warn` / `console.error` | `warn` / `error` |

Every web member looks its global or module up when called, so fake timers and stubs installed after construction are
still seen. The web wrapper classes the chain constructed (web `Outbox` with `recordSendTrace`,
`RemoteSettingsFeedRegistry` with the web sanitizer and `console.error`, `RemoteStorageCleanupRegistry` and
`MemoryStatusFeedController` with browser timers) are replaced by the package classes given the same callbacks
through the platform.

Kept as a platform member on purpose: `botSessionThreadId`. The web bot index (`cardSelectors.ts`, outside this lane)
updates incrementally, so with two cards sharing a `botId` it can pick a different card than a fresh scan would; a
rewritten core helper could change which thread a message to a profile-less bot goes to.

Shared types: `CommandFrame` / `CommandType` / `CommandBody` move to `packages/goat2-client/src/wire.ts` (web
`host/wire.ts` re-exports them), `hasRemoteThreadContextRecord` to `composerContext.ts` (web re-exports it).
`ProviderCommandBody` is restated in `hostClient/forge.ts` (structurally the web one; a missing provider type
fails web typecheck). `clientSettingsCommand` takes `ClientSettingsPatch` (an index type web's
`WelcomeSettingsPatch` satisfies), and `searchThreads` takes `{ readonly aborted: boolean }` for the ignored signal
(ESNext has no `AbortSignal`).

Field order: `useDefineForClassFields` runs field initializers before the constructor body, so `platform` is
assigned in the body and nothing reads it during initialization: `timers`, the card watch clock and the remote gate
errors are closures that read `this.platform` when called, and `machineInterest` (which reads `documentHidden` at
construction) is built in the constructor body.

## Build (B)

A-Gate (Codex xai/grok-4.7 xhigh, read-only on 8c42c599d9): PASS, no P0/P1, no other findings. It confirmed each
replaced global is a call-time platform lookup with the same arguments, no field initializer reads `platform` before
the constructor sets it, the four web wrapper classes are rebuilt on the package classes with the same callbacks, no
import cycle goes through `src/index.ts`, and the web `HostClient` API stays source compatible. GOAT 1: not
applicable (a move inside GOAT 2).

- `packages/goat2-client/src/hostClient/`: the eleven moved layers, `core.ts` (`HostClientCore`, the old web
  constructor), `platform.ts` (`HostClientPlatform`, `HostClientTransport`, `HostClientOptions`), `index.ts`
  sub-barrel; `src/index.ts` gains one `export *` line (974 lines). Imports point at the defining module, never the
  barrel (no cycles).
- `apps/web/src/host/client/`: `platform.ts` (`browserHostClientPlatform`), `hostClient.ts` (`HostClient extends
  HostClientCore`), `shared.ts` without the old `CardWatcher`; `cache.ts` and the feed shims unchanged.
- `scripts/lib/ratchet-client-core.test.ts`: its repo check named `client/feeds.ts`, which moved; it now names
  `client/hostClient.ts`. `scripts/ratchets.json`: `host-client-lines` 2502 -> 178.
- New `packages/goat2-client/src/hostClient/core.test.ts`: the core in plain Node on a fake transport and platform
  (subscribe on open, a command answered and timed out on the platform timers, card publish at the visible and hidden
  cadence, the CUA stop told once, the bot fallback and outbox traces through the platform, a throwing providers watcher
  warned through the platform). Checked against two mutants (CUA stop call removed; hidden cadence forced off): both
  fail their tests.

## Check (C)

On head 8c42c599d9 (rebased onto 4dec1ea490; the rebase brought no TypeScript changes):

- `pnpm --filter @goat2/client test`: 77 files, 610 tests pass; `tsc -p tsconfig.json` exit 0.
- `apps/web`: `pnpm typecheck` (tsc + tsc-v1) exit 0; `vitest run --project unit src/host`: 88 files, 559 tests pass.
- `pnpm check:ratchets` exit 0: `host-client-lines` 178 / 178 (2502 before), `goat2-client-impure-imports` 0 / 0,
  `file-lines-over-1000` 4 / 4.
- `python3 scripts/v1-lift.py --check`: 0 problems (the lane brief's `node scripts/v1-lift.ts` does not exist in this
  checkout). `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `apps/web` `vitest run --project unit` (whole unit project): 844 files, 5903 tests pass, 1 skipped (existing).
- `packages/v1/client-runtime` and `apps/mobile` `pnpm typecheck` exit 0 (both import `@goat2/client`).
- NOT RUN: Playwright/e2e and a simulator boot (no UI change and no `apps/mobile` change); cross-platform full CI.

C-Gate (Codex xai/grok-4.7 xhigh, read-only on d67a6b032c): PASS, no P0/P1; it reran the package suite and typecheck,
web `src/host`, `check:ratchets`, v1-lift and discipline with the numbers above. Its P3 (`ClientSettingsPatch` was an
open index type, so a misspelled welcome field would typecheck at the `HostClient` boundary) is fixed forward:
`ClientSettingsPatch` restates the three welcome fields (`hostClient/settings.ts`); a literal with a misspelled field
now fails `tsc` (TS2561, checked with a throwaway probe file), `apps/web` `pnpm typecheck` exit 0, web
`vitest run --project unit src/host src/onboarding` 103 files, 668 tests pass.

