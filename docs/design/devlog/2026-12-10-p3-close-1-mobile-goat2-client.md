# P3 Close 1: phone imports of @goat/client-runtime/goat2 converge into @goat2/client (2026-12-10)

Lane P3-Close-1, branch `goat2_p3-close-1-mobile-goat2-client-converge`, base `a063a02e24f` (after #5058 and #5052).

## Audit

- `apps/mobile/src` imported `@goat/client-runtime/goat2/*` in 38 files through nine subpaths: machine-identity (11),
  memory (7), slack-channel (6), browser-owners (5), history-search (4), notifications (3), remote-live-access (2),
  phone-hello (2), fleet-interest (1, the re-export #5058 left for `connection/platform.ts`).
- Another 42 phone files reached `packages/v1/client-runtime/src/goat2/` by relative path; 17 production files among
  them only for `encodeRemoteMachineThreadId` / `decodeRemoteMachineThreadId` (already in `@goat2/client`) and one
  for `GOAT2_NO_PROJECT_ROOT` (contracts-rs).
- Each of the eight modules mixes pure code (method names, result types, folds, request builders, capability flags)
  with Effect wire calls. `@goat2/client` may import only `@goat2/contracts-rs` and its own files
  (`goat2-client-impure-imports`), so the modules split instead of moving whole.

## Change

- New `@goat2/client` subpaths (`packages/goat2-client/src/appState/`): `/remote-capabilities` (moved whole from
  `remotePanelCapability.ts`), `/remote-live-access`, `/memory`, `/slack-channel`, `/history-search`,
  `/notifications` (adds the pure `mobilePresenceFrame` builder), `/browser-owners`, `/phone-hello` (moved;
  takes a structural `PhoneHelloSocket` that Effect's `WebSocketLike` and `PenSocket` satisfy, and declares the global
  timers the way `safeHttpUrl.ts` declares `URL`). The root also re-exports `GOAT2_NO_PROJECT_ROOT`.
- The client-runtime modules keep only the Effect wire calls (subscribe, command, method tables) and import the rest
  from those subpaths. Bodies and message strings are unchanged.
- The phone imports the pure parts from `@goat2/client`. `apps/mobile/src/connection/goat2RuntimeBridge.ts` is the one
  file left on `@goat/client-runtime/goat2/*`: it re-exports `Goat2MachineIdentity` (the Effect service the phone
  provides to the session layer) and the Effect-typed `Goat2MemoryClient` / `Goat2HistorySearchClient` (the screens
  read typed wire errors such as `Goat2CommandError.reason`), plus `searchGoat2Memory` for the Memory screen test.
- Removed: `client-runtime/src/goat2/fleetInterest.ts` and the client-runtime exports `./goat2/fleet-interest`,
  `/phone-hello`, `/slack-channel`, `/browser-owners`, `/notifications`, `/remote-live-access` (no consumer left).

## Numbers

| Measure | Before | After |
|---|---|---|
| apps/mobile/src files importing `@goat/client-runtime/goat2/*` | 38 | 1 (the bridge) |
| apps/mobile/src files with a relative path into `client-runtime/src/goat2/` | 42 | 18 (17 tests + 1 comment) |
| `v1-seam-pkg-v1-imports` | 201 | 201 |
| `goat2-client-impure-imports` | 0 | 0 |

## Verification (commit 96b2fcc71db)

- `packages/goat2-client`: `npx vitest run`: 92 files, 799 tests passed.
- `packages/v1/client-runtime`: `vp test run`: 470 files, 5,228 tests passed.
- `apps/mobile`: `vp test run --project unit --project react`: 890 files, 8,428 passed, 1 skipped.
- `pnpm -r typecheck` (serial) exit 0; `pnpm check:ratchets` passed; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- `expo export --platform ios` exit 0 (Hermes bundle 36 MB).
- Review: Codex gpt-6.1-terra xhigh, read-only, no P0/P1/P2/P3.

NOT RUN: GOAT Dev iPhone simulator boot and screenshot (pure module moves, no UI or startup change beyond import
paths; the Hermes export resolves every new subpath); apps/web unit suite (no web file changed); Playwright e2e.

## Left

- The bridge stays until the phone's session client stops being Effect-typed (Goat2MachineIdentity is a v1 runtime
  service; the memory and history clients return Effect values with the wire's typed errors).
- 17 phone tests still import client-runtime goat2 harnesses by path (`makeGoat2Wire`, `hostDouble`, `shellMethod`,
  `threadProjection`, `shellProjection`): the runtime itself, which they exercise.
