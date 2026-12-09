# Part 3 slice 5A: memory, artifacts and phones feed controllers in @goat2/client

## Goal

Move the platform-neutral feed and command controllers out of `apps/web/src/host/{memory,artifacts,phones}.ts` into
`packages/goat2-client/src/{memoryFeed,artifactsFeed,phonesFeed}.ts` so Web and Mobile share one implementation, with
`@goat2/client` staying pure (only `@goat2/contracts-rs` and its own files).

Base: `goat2` a19890a0fb. Branch `goat2_part3_slice5a_memory_artifacts_phones_client`. Class C3 (shared package
surface; no wire contract change).

## Decisions

- The controllers moved unchanged apart from four platform seams:
  - `MemoryStatusFeedController<Handle>` and `watchMemoryStatus` take a `TimerPort<Handle>` (`ports.ts`) for the
    subscribe reply deadline instead of the `setTimeout` global.
  - Memory commands take a structural `MemoryFrameSource` / `MemoryStatusTransport` instead of the Web `Transport`.
  - `MemoryClientLike<Body>` is generic over the body it forwards: by default the Memory commands
    (`memory_*`, `update_settings`, `update_bot`), so any platform command API fits it. Web declares
    `MemoryClientLike<CommandBody>` because `RemoteMemoryClient` forwards any Web command through the same client.
  - The phones copy that names this machine takes the platform's machine noun (`phonesFullMessage(noun)`,
    `phoneCommandMessage(result, noun)`); Web passes `machineNounEn()`.
  - Artifacts and phones follow a structural `HostStatusFeedSource` (the Web `HostStatusFeed` fits it).
- Package-level names for the generic command helpers: `buildMemoryCommandBody`, `classifyMemoryCommandError`,
  `runMemoryCommand`, `execMemoryCommand`. The Web shim re-exports them under the old names.
- The Web modules are thin shims that keep every previous export and constructor signature, so
  `apps/web/src/host/client/state.ts`, `remoteMemoryClient.ts`, `memoryReview.ts` and the settings pages are
  unchanged. The Web memory shim keeps the contract re-exports and the browser timers.

## Verification Proofs

Red first: the three new test files failed before the modules existed
(`npx vitest run src/{phones,artifacts,memory}Feed.test.ts`: 3 failed, no tests, unresolved import).

After the change, at 41efeadce8:

- `pnpm --filter @goat2/client test`: 39 files, 264 tests passed (20 new in the three `*Feed.test.ts`).
- `pnpm --filter @goat2/client typecheck`, `pnpm --filter @goat2/web typecheck`,
  `pnpm --filter @goat/client-runtime typecheck`: exit 0.
- Web vitest: `src/host/{memory,artifacts,phones,fakeMemory,hostStatus}.test.ts`, `src/settings/memory`,
  `src/artifacts`, `src/onboarding/WelcomePreferences.test.tsx`, `seamContracts.test.ts`: 25 files, 141 tests
  passed; the settings/remote memory callers (`MemoryRemote.test.tsx`, settings nav and route tests): 11 files,
  69 tests passed.
- `pnpm check:ratchets`: exit 0, `goat2-client-impure-imports 0 / 0`, `host-client-lines 5796 / 5796`.
- `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: mobile adoption of the new modules (a later slice); no UI change, so no screenshots.

## Review

One read-only review round (task.create, role review, codex `xai/grok-4.7`): no P0/P1. Fixed forward before the PR:

- P2: `MemoryClientLike.command` was a method, so method bivariance let a memory-only client take any body. It is a
  function property now; a probe calling `runMemoryCommand(memoryOnlyClient, { type: "stop_thread" })` fails tsc.
- P3: the Web phones shim read the machine noun for every result; `phoneCommandMessage` now takes it as a callback
  read only for `phones_full` (the test passes a throwing callback for the other reasons).

Re-run after the fixes: client tests 264 passed, client and web typecheck exit 0, web memory/artifacts/phones/settings
vitest 17 files 105 tests passed, `pnpm check:ratchets` exit 0 (`goat2-client-impure-imports 0 / 0`).
