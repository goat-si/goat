# Memory sweep, wave 4: closed chats stay in the renderer

## Goal
Opening many chats over a day must not make the window keep them all. Wave 3 (`2026-12-27-mem-sweep-w3-web-desktop.md`) was in the
nightly that still reached 2 GB, so this wave looks for what survives a full garbage collection, and checks that wave 3 held.

Out of scope: the cloud thread and model picker files and the tray icon test (other lanes), and Rust.

## Baseline & Audit Evidence
Base `origin/goat2` @ `3c6c14aea3` (2026-12-28).

- Reported, from the desktop log of a running nightly: over 42 minutes the heap left after a full collection went from 615.7 to
  788.0 MiB and Blink from 86.0 to 115.0 MiB. The window's process was at about 2.0 GiB working set and 1.4 GiB private.
- P0, observed: `apps/web/src/dock/useRequestDock.tsx:348` put the chat's `setDraft` into the page-lifetime `keptDocks` map after
  every commit, and `:182` held the previous kept dock in state. Each opened thread stayed alive with its DOM, and each visit held the
  one before it.
- P1, observed: `composerSkillCatalogFeed.ts:253` and `computerUseTargetsFeed.ts:259` kept a full list for every folder and thread.
- Wave 3 held: `react-effect-hooks` and `use-render-phase-calls` are within their ceilings, and all six bundle budgets pass.

## Decisions
1. **A kept dock holds the chat's callback only while a question has a composer without a draft store key.** With a key, the message set
   aside goes back through the draft store. A chat that mounts copies the kept values (`keptDockValues`).
2. **Five idle lists per client.** `lib/keyedStores.ts` keeps every list something shows, and the five idle ones used last. An older one
   is read again when its thread is opened.
3. **Deleted:** the web wrapper `host/remoteStorageCleanup.ts` (`@goat2/client` makes the registry itself) and two onboarding switch
   styles. Neither had a production consumer.
4. **Kept, although nothing shipped reaches them:** `agents/select.ts` (its status and origin filters are not in the shipped panel),
   `providers/providerUpdateNoticeText.ts` (a translated notice that was never wired in), the terminal "attach selection" action and
   `packages/shared/src/usageLimitsBoard.ts`. Each needs a decision to wire it or drop it.
5. **Bundle ceilings stay.** They are already about 2% above the measured sizes, the rule of wave 3.

## Results
Production web build in headless Chrome 1440x900 with the demo host: open 100 threads, then all of them again. Values after a forced
collection. Base is `3c6c14aea3`, after is `db85445734`.

| Point | DOM nodes, base | after | Listeners, base | after | Heap MB, base | after |
|---|---|---|---|---|---|---|
| 20 threads | 16,635 | 3,135 | 3,261 | 1,695 | 72.2 | 61.2 |
| 100 threads | 76,635 | 3,135 | 10,221 | 1,695 | 143.1 | 72.8 |
| all again | 151,635 | 3,135 | 18,921 | 1,695 | 164.6 | 80.3 |

| Gzip bytes | Base | After | Ceiling |
|---|---|---|---|
| entry | 1,193,125 | 1,193,114 | 1,215,000 |
| bots | 2,307,054 | 2,307,178 | 2,342,000 |
| bots with a split thread | 2,441,627 | 2,441,762 | 2,479,000 |
| bots with a worker panel | 2,320,699 | 2,320,828 | 2,356,000 |
| threads | 2,644,820 | 2,644,980 | 2,687,000 |
| threads with a terminal drawer | 2,684,418 | 2,684,589 | 2,727,000 |

| Ratchet | Ceiling before | After |
|---|---|---|
| `ts-unreached-modules` | 494 | 450 (3 deleted here, 41 were already gone) |
| `frontend-layer-allowlist` | 90 | 56 (already the measured value) |

## Active Branches/SHAs
| Branch | Owner | Scope | Tip (2026-12-28) |
|---|---|---|---|
| `goat/1e95e685` | memory sweep wave 4 lane | all of the above | `db85445734` plus this entry, not merged |

## Verification Proofs
Observed on `db85445734` or on the same files just before that commit:

- Regression proof: on the base source 2 tests of `keptDocks.memory.test.tsx` and 6 tests of the composer feed files fail. The dock test of
  repeated visits to one thread passes on the base too. That half of the leak shows only in the browser run above, where the base
  doubles its DOM nodes when every thread is opened again.
- Web unit tests, each run alone with one worker: `src/dock` 130, `src/requests` 103, `src/onboarding` 246, `WorkerAnswerDock` 23, composer
  feeds 20, `remoteStorageCleanup` 5, `keyedStores` 3, `hostRestart` and `signedOutUse` 81. All passed.
- `hostRestart.test.tsx` is slow on the 16 GB Linux VM used: its first test can pass its own 30 s limit, and the next one then fails too.
  Seen on the base source and on the fix.
- Web typecheck, `pnpm check:ratchets` and `node apps/web/scripts/check-entry-bundle.mjs`: pass.
- Independent review (Claude Opus 5.6, high), two passes: no P0 or P1.

NOT RUN: the packaged app and a long session on a real machine, so the share of the reported 2 GB this explains is not known. The full web
unit suite, web browser tests, e2e, desktop and client suites (no file there changed). Lint. Rust (no Rust changed).

## Open Gaps
- P2: the worker panel and the agent detail view, closed while a question is open, still keep one callback per task. It is not worse than
  before and does not chain. Next step: a writer that holds no component.
- P3, also on the base: a message set aside in the agent detail view is lost when the panel is closed and the client is replaced.
- The heap still grows by about 0.15 MB per opened thread in the run above. Not traced.
- The second window process that reached 1,362 MiB in the reported log was not identified.
- The icon table still loads glyphs the first frame does not draw (open since wave 3).
