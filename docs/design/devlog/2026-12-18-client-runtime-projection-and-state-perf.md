# Client-runtime projection decoder hoisting, byte-bounded snapshot retention, O(1) streaming lookup, and batch delta coalescing

## Goal

Eliminate hot-path Effect Schema decoder recompilation and redundant double-validation passes during shell and thread projection, enforce a byte-bounded LRU cap with explicit idle reclamation for inactive thread resume snapshots, eliminate O(N) reverse scans per streaming token in thread detail text atoms, and coalesce redundant streaming deltas within a single thread stream batch.

## Baseline & Audit Evidence

Baseline commit: `534cb24f3c` (2026-12-18, `origin/goat2`).

Code audit findings (inferred from reading baseline sources and reproduced via fail-first unit tests):

1. `packages/client-runtime/src/goat2/shellProjection.ts:356,414-438,455,492-502`:
   - `Schema.decodeUnknownSync(OrchestrationV2ThreadShell)`, `Schema.decodeUnknownSync(OrchestrationV2ShellStreamItem)`, and `Schema.decodeUnknownSync(OrchestrationProjectShell)` were constructed on every invocation instead of hoisted to module scope.
   - `projectShellSnapshot` projected and decoded every valid local card twice (first to filter invalid cards, discarding the decoded shells, and again to build the final snapshot), scanned `inbox` linearly per card, and called `Date.parse` inside a `.sort()` comparator in `folderProjectShell`.
2. `packages/client-runtime/src/goat2/threadStreamCache.ts:127,300,307`:
   - Unhoisted `Schema.decodeUnknownOption(OrchestrationV2ConversationMessage)` and `Schema.decodeUnknownOption(OrchestrationV2TurnItem)` ran on hot streaming paths, re-validating assistant messages whose backing `OrchestrationV2TurnItem` had already been decoded.
3. `packages/client-runtime/src/goat2/threadProjection.ts:375-380,1359-1365,1518-1901`:
   - Synthetic and pure-streaming turn items (`session_cleared`, `interrupt_result`, `user_notified`, `user_message` from `input.accepted` with already-sanitized attachments, live `streaming` text, live `toolOutput`, and `run_interrupt_request`) ran redundant `decodeTurnItemOption` passes.
   - `sanitizeModel` ran `decodeModel` even when `options` was absent, and `requestForItem` allocated `[...requests.values()]` per `user_input_request` item.
4. `packages/client-runtime/src/state/threadRetention.ts:4-60`:
   - Retained up to 10 inactive thread resume snapshots for 5 minutes with no byte budget and no `idleReclaim` hook.
5. `packages/client-runtime/src/state/threadDetail.ts:468-498`:
   - `assistantMessageTextAtomFamily` and `reasoningTextAtomFamily` ran O(N) `.findLast(...)` over `visibleTurnItems` on every streaming token for every mounted row.
6. `packages/client-runtime/src/state/threadStreamBatch.ts:96-147`:
   - `prepareThreadStreamBatch` forwarded every redundant streaming `message.updated` and `turn-item.updated` event in a batch without coalescing, causing repeated projection array clones and breaking single-replacement WeakMap hints across multi-token batches.

## Decisions

- **Single-pass hoisted shell projection (`shellProjection.ts`)**: Hoist all remaining `Schema.decodeUnknownSync` decoders to module scope, compute `realProjectShells` and an open-inbox map once, project candidates in a single pass using `[...candidates, ...remoteCards]` child ordering, and selectively re-project only cards whose lineage or active children were affected when invalid cards are skipped. Replace `Date.parse` sorting in `folderProjectShell` with an O(N) min/max timestamp scan.
- **Validated structural builders on streaming/synthetic paths (`threadStreamCache.ts`, `threadProjection.ts`)**: Construct already-typed synthetic and pure-streaming `OrchestrationV2TurnItem` and `OrchestrationV2ConversationMessage` objects directly with explicit string, non-blank ID, and safe-integer ordinal guards matching schema rejection behavior, while keeping `decodeTurnItemOption` for untrusted wire request fallbacks and `decodeProjectionEnvelope` for envelope fields.
- **Byte-bounded LRU + `idleReclaim` (`threadRetention.ts`)**: Add configurable `maxBytes` (default `48 MiB` desktop / `16 MiB` React Native), a structural UTF-16 byte estimator (covering `messages`, `turnItems`, distinct inherited `visibleTurnItems`, `file_change` `oldStr`/`newStr`/`changes`, `subagents`, and bounded `for..in` JSON traversal), immediate eviction for single snapshots exceeding `maxBytes`, per-key activation tokens guarding against stale `deactivate()` calls, `idleReclaim(targetBytes)`, and `stats()`.
- **Weak per-array indexed lookup (`threadDetail.ts`)**: Maintain a `WeakMap<visibleTurnItems, Map<string, number>>` carried forward in O(1) inside `visibleTurnItemsAtomFamily` whenever `getProjectionArrayReplacementIndex` proves a single same-key slot update, with an O(1) tail probe before lazy map construction. Zero per-item strong array references are held after unmount and independent registries remain isolated.
- **Single-entity segment delta coalescing (`threadStreamBatch.ts`)**: Coalesce redundant `message.updated` and streaming text/output `turn-item.updated` deltas within contiguous segments containing at most one `(threadId, messageId)` and one `(threadId, itemId)`, preserving first-insert ordering across distinct items, partial-timeline watermarks, first-seen `deferredWork` metadata, `textOmitted` message restoration pins, trailing `sequence`/`occurredAt`, and single-replacement hints.

## Active Branches / SHAs

| Branch | Scope | Tip |
|---|---|---|
| `goat/f34051a0` | `packages/client-runtime` projection + state optimizations | Recorded in PR head commit |

## Verification Proofs

- Red-first fail proof: 6 new/updated Vitest suites failed 10 new assertions on baseline `534cb24f3c` while all 89 pre-existing assertions passed.
- Independent review: 2 rounds via `gpt-6.3-astra` (`reasoningEffort: high`), Round 1 surfaced 2 P1 / 4 P2 / 3 P3 findings (all fixed with regression tests); Round 2 reported `0 P0 / 0 P1` plus 2 P2 / 2 P3 follow-ups (all fixed with regression tests).
- Final verification commands run on the final tree (recorded in PR body):
  - `pnpm --filter @goat2/client-runtime typecheck`
  - `pnpm --filter @goat2/client-runtime exec vp test run ...` (22 related test suites)
  - `pnpm lint:oxlint`
  - `pnpm check:ratchets`
  - `node scripts/check-discipline.ts origin/goat2 HEAD`
  - `git diff --check`
- `NOT RUN:` Rust `cargo` builds/tests (TypeScript-only change in `packages/client-runtime`), full `apps/web` stock `tsc` (stopped after stalling on `apps/web` while `@goat2/client-runtime`, `apps/mobile`, `apps/desktop`, and all other workspace packages passed typecheck).

## Open Gaps

None.
