# Mobile Keychain `-34018` Fallback & Remote `/side` Gates

## Goal

1. Prevent unsigned iOS 26/27 Simulator boots from triggering `"Memory restore notice unavailable"` alerts when Security framework phrases `-34018` as `"A required entitlement isn't present"` instead of `"is not present"`.
2. Wire mobile `/side` and remote thread composer/header gates end-to-end across `packages/v1/client-runtime` and `apps/mobile` behind `host_status.remoteSideChatFork`, with machine-scoped `sideChatOf` projection, safe delayed remote card reconciliation, and authoritative `thread_not_found` pending cleanup.

## Baseline & Audit Evidence

- Baseline commit: `50b1d8176d4679af52d4e19a398735057e8682c7` (`origin/goat2`, 2026-12-09).
- Observed in code:
  - `apps/mobile/src/persistence/simulator-keychain-fallback.ts:7-8` and `apps/mobile/index.ts:22` matched only `required entitlement is not present`, missing iOS 26/27 `"isn't present"`.
  - `packages/v1/client-runtime/src/goat2/commandMethod.ts:1138-1147` unconditionally refused remote `sideChatOf`.
  - `packages/v1/client-runtime/src/goat2/shellMethod.ts:261-280` left remote `sideChatOf` and `forkedFrom.threadId` unscoped on projected remote shells (unlike `packages/v1/client-runtime/src/goat2/threadProjection.ts:1851`).
  - `crates/goat2-host-peer/src/rpc.rs:884-891` allowlists only `type`, `reqId`, `clientRequestId`, `kind`, `title`, `sideChatOf` for forwarded `start_thread` (`ui_thread_control.side_chat_fork/1`) after `machine` is stripped.
  - `apps/mobile/src/features/threads/useSideChatCommand.ts:105-111,85-91` compared `commandMethod.ts` `++localSequence` against `environmentShell` `snapshotSequence`/`removedAt`.
- Phase A Pre-Build Audit (`codex` / `xai/grok-4.7`, 2 rounds): caught squashing `AtomCommandResult` before inspecting `OrchestrationV2DispatchCommandError.detail === "thread_not_found"`, skipping `pending.remote` inside `reconcileEnvironment` even when a local sibling subscribes `environmentWatchers`, mandatory node check in `findSideChat`, fail-closed null `target.machine`, raw `card.sideChatOf` override in `projectCard`, and `scopedSideChatParentId` guard before `useQuietThreadShell`.
- Phase C Independent C-Gate Review (`codex` / `xai/grok-4.7`, continued): `APPROVED` (0 P0/P1/P2).

## Decisions

- **Fail-closed Keychain matching**: match `required entitlement (?:is not|isn['’]t) present` so generic `"item isn't present"` keychain errors and physical hardware continue to fail closed.
- **Remote `start_thread` allowlist**: forward only `{ type: "start_thread", kind: "user", title?, sideChatOf, machine }` when `wire.remoteSideChatFork() === true`, refusing `initialMessage` and non-default `interactionMode`, and returning machine-scoped `encodeRemoteMachineThreadId(nodeId, value.threadId)`.
- **Remote pending side-chat lifecycle**: never compare `++localSequence` against `snapshotSequence`/`removedAt`; clear remote pending entries only on scoped card arrival (`reconcilePendingSideChats`) or authoritative `OrchestrationV2DispatchCommandError` with `detail === "thread_not_found"` (and `cause.code === "not_found"` when `cause.code` is present) for that exact `targetId`.
- **Archive gate separation**: keep `"Archive side chat"` local-only in `useSideChatHeader` because remote archive is gated separately by `host_status.remoteDeleteArchive`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_mobile_keychain_remote_side` | Local Neon P1 lane | Keychain `-34018` iOS 26/27 fallback + mobile remote `/side` & composer gates | Pending PR (2026-12-09) |

## Verification Proofs

- Red-first -> green targeted tests:
  - `pnpm --filter @goat/client-runtime exec vp test run src/goat2/commandMethod.test.ts src/goat2/shellMethod.test.ts` -> 2 failed before fix -> 77/77 passed after fix.
  - `pnpm --filter @goat/mobile exec vp test run --project unit --project react src/persistence/simulator-keychain-fallback.test.ts src/features/threads/sideChatMarker.test.ts src/features/threads/sideChatCommand.test.ts src/features/threads/useSideChatCommand.test.tsx src/features/threads/useSideChatHeader.test.tsx src/features/threads/thread-settings-sheet-state.test.ts` -> 11 failed before fix -> 49/49 passed after fix.
- Typecheck:
  - `pnpm --filter @goat/client-runtime typecheck` -> exit 0.
  - `pnpm --filter @goat/mobile typecheck` -> exit 0.
- Full suites:
  - `pnpm --filter @goat/client-runtime test` -> 462/462 files passed.
  - `pnpm --filter @goat/mobile test` -> 834/836 files passed, 8020 passed, 1 skipped, 3 pre-existing failures on base in unrelated `GoatBotScreen.tsx` and `MobileBotChatSwitcher.tsx`.
- Ratchets:
  - `pnpm check:ratchets` -> exit 0.
- Discipline check & exact-head iOS Simulator Release Hermes boot screenshot: run on committed PR head before upload.
- `NOT RUN:` Rust `cargo test` (no Rust source files modified).

## Open Gaps

- Pre-existing `GoatBotScreen.tsx` / `MobileBotChatSwitcher.tsx` React Compiler & i18n catalog failures on base `50b1d8176d4679af52d4e19a398735057e8682c7` (out of scope).
- Remote `"Archive side chat"` in `useSideChatHeader` remains local-only until `host_status.remoteDeleteArchive` is exposed as a mobile capability flag.
