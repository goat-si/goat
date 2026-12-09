# Part 3 Wave 6A: frame, command and state core into @goat2/client

Branch `goat2_part3_wave6a_frames_state_commands_client`, base `origin/goat2` d57f890b24.

## Plan (P)

Goal: move the platform-neutral core of `apps/web/src/host/client/{frames,state,commands,shared}.ts` into
`packages/goat2-client/src/`, with thin delegation left in web. This is a Web extraction: the phone keeps its own GOAT 2
wire in `packages/v1/client-runtime/src/goat2/wire.ts` (owned by another lane, out of scope here); wiring it to these
modules and a Web/phone parity test is a separate follow-up, so this lane does not claim a shared runtime yet.
Baseline: `host-client-lines` 4185 / 5535, `goat2-client-impure-imports` 0 / 0. Target: at least 600 lines out
of the four files (1686 lines today), impure stays 0 / 0.

Scope: only new modules + tests in `packages/goat2-client/src/`, alphabetical exports in its `index.ts`, and the four
web files. Not touched: `apps/web/src/host/client/{feeds,settings,watches}.ts`, `hostStatus`, `pullRequestRefreshes`,
`threadCwd`, `agentCursor`, `packages/client-runtime/**`, `scripts/ratchets.json`.

New modules:

| Module | Takes from | Content |
|---|---|---|
| `clientSharedTypes.ts` | `shared.ts` | feed/answer/watch types, card and inbox constants, `HostSnapshot`, `CacheSnapshot`, `CacheStorage`, `newId`, `capWatch` (timer-typed `CardWatcher` stays in web: the package has no timer types) |
| `remoteCommandGates.ts` | `state.ts` statics, `commands.ts` capability blocks | the six remote command-type sets and `remoteCommandCapabilityBlock(body, flags, errors)`; i18n error builders are injected |
| `commandDispatch.ts` | `commands.ts` | `resolveThreadTarget`, optional/panel/terminal/workspace scope, `planCommand` (merge_back / memory receipt guards, remote thread op refusal, delete/archive scoping, owner scoping, retain/readOnly/timeout), outbox `outboxSendTarget`, `unfencedWatched`, `threadSubscribePlan` |
| `frameRouter.ts` | `frames.ts` | browser-owner fold, cleanup run-end ring, card frame step, frame thread scoping, terminal error notice parse, agent cursor fold, keyed watch error take, vcs status/branch events, preview-unsupported detection |

Behavior is unchanged: every moved function keeps the branch order and return values of the web code it replaces.
Side effects (send, timers, `window` events, `recordSendTrace`, perf hooks, i18n) stay in web.

## Audit (A)

Codex gpt-6.1-terra xhigh, read-only on d57f890b24: REVISE.

- P1 (Mobile does not use these modules yet): resolved by narrowing the claim above; phone wiring is a follow-up.
- P2 duplicate exports: `AttachmentUploadUrlAnswer`, `BrowserOwnerEvent`, `HostState`, `ThreadView`, `OutboxEntry` are
  reused from the package; web `shared.ts` re-exports them for unchanged consumers. `HostSnapshot`/`CacheStorage` use the
  package's `HostConnectionState`/`HostAccessRefusal`, the same literal unions as web `transport.ts`.
- P2 `newId`: moved unchanged (one module counter, same clock/random calls); platform-neutral, not claimed pure.
- P2 i18n: `remoteSettingsOutdatedError`, `remoteProviderFlowsOutdatedError` (webT) and `remoteStorageOutdatedError`
  are injected into the gate.
- Behavior checks: the command preflight order, one `target_fence` trace per send attempt, onFrame early exits and the
  text_append hot path stay in web order; web-boundary tests cover the command order and the frame paths.

## Build (B)

- `clientSharedTypes.ts`: `shared.ts` shrinks to one re-export block plus `CardWatcher` (its timer type is web's).
- `remoteCommandGates.ts`: the six remote command sets leave `state.ts`; `remoteCommandCapabilityBlock` replaces the two web
  gate methods (panels first, then Settings), with web's translated refusals injected.
- `commandDispatch.ts`: `planCommand` (merge-back/memory receipt guards, remote thread op refusal, delete/archive scoping,
  owner scoping, retain/readOnly/timeout), `outboxSendTarget`, `planThreadSubscribe`, `replayRuleRetryView` and the thread,
  panel, terminal and workspace scope resolvers. Web keeps sending, timers, `recordSendTrace` (one `target_fence` per
  attempt) and card-draft publishing.
- `frameRouter.ts`: browser owner fold, cleanup run ends, card frame step, frame thread scoping, terminal notice, agent
  cursor event and per-thread fold (overlay listeners still hear the event before the thread map changes), keyed watch
  refusal, vcs events, preview refusal (a new `unavailable` event per call, as before).
- A planned `clientStateCore.ts` was dropped: what is left in `state.ts` is the client's own fields, which other layers read.

Lines in the four files: frames 551 -> 455, state 409 -> 312, commands 453 -> 230, shared 273 -> 25 (1686 -> 1022).

## Check (C)

- `pnpm --filter @goat2/client test`: 59 files, 464 tests pass; `pnpm --filter @goat2/client typecheck` clean.
- `pnpm --filter @goat2/web typecheck` (tsc + tsc-v1) and `pnpm --filter @goat/client-runtime typecheck` clean.
- `vitest run --project unit src/host` in apps/web: 86 files, 551 tests pass; 11 seam/screen files that read these frames
  (preview, browser owners, forge port, terminal, remote notices, dock, usage sources): 108 tests pass.
- `pnpm check:ratchets` exit 0: `host-client-lines` 4185 -> 3521, `goat2-client-impure-imports` 0 / 0.
- `python3 scripts/v1-lift.py --check`: 0 problems. The barrel bundles with rolldown (439 exports, no warnings) and
  imports in Node.
- NOT RUN: the phone runtime does not use these modules yet (follow-up); no app-level e2e (no UI change).

