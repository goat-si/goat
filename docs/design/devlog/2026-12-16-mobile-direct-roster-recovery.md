# Mobile direct Hub roster: first-list recovery after an empty resumed catch-up

## Problem and evidence

Base `475f44f014ec6026e90d9fc9efe34d315eeb5d1c` (`origin/goat2`, #6110). `origin/dev` is an old ancestor of
this base (`bd37d35b333`) and was not used. A Release Hermes iOS Simulator probe from the coordinator, with static
markers only, recorded this order (ms from bundle start): owner Ready 2005, first list 2013, empty `cards_caught_up`
on the resumed shell 2217, list timeout 5022, automatic mobile retry 7039, shared refresh 7039, non-empty catch-up
7070, all five bots shown. Ordinary paired launches catch up with profiles on the first subscription. One simulator
trace does not establish a cause and is not a performance measurement.

Paths below are under `packages/client-runtime/src/goat2/` unless stated.

- Every cards answer, a cursor resume included, sends each current bot before `cards_caught_up`
  (`crates/goat2-host-ws/src/ws/cards_answer.rs:236-266`). A live answer with no profile frame therefore means the
  host had no bots when it answered. A later Ready status replays nothing.
- Before this change the first owner-keyed list (`botMethods.ts` `directHubList`) waited the whole 3 s budget on that
  shell, then armed a retry. Only the next call ran the one cancellable shell refresh from #6086. With the mobile 2 s
  retry gate, that adds up to the 5 s gap in the trace.
- The shell notifies the hub in `CardsBotAnswer.caughtUp` before it records `lastCursor` and `caughtUp`
  (`shellMethod.ts:1037-1062`). It becomes synchronized only after projects and inbox arrive, or after its 3 s side
  timeout (`shellMethod.ts:836,1094-1121`). `resume()` needs that synchronized shell.

## Change

- `wire.ts` `CardsBotAnswer`: `emptyCatchUp` is true only if the catch-up carried no `bot_changed` or `bot_removed`
  frame and none followed. A reset clears it. `cardsResume` is the cards-only cursor. `appliedCatchUp()` notifies the
  hub.
- `shellMethod.ts`: `cardsResume()` returns the cursor only after the applied catch-up of a saved, non-null cursor,
  with no reset, no retirement, current non-partial pages and the shell still open. It does not depend on projects,
  inbox or the shell's synchronized state. The non-live catch-up branch calls `appliedCatchUp()` after recording the
  cursor.
- `botMethods.ts`: one refresh per list call. Either the call starts with a retry armed by an expired read (the
  existing full-shell `resume()` path, unchanged), or it uses the first moment within its own deadline when the single
  live shell has an empty resumed catch-up, no pending frame, no bot write in flight, the exact owner with a non-empty
  mapping and a read grant. That second case arms an `early` retry that resumes from `cardsResume()`. It shares
  `shareRosterRetry` and `refreshShell` with the existing retry: one subscription for all readers, canceled with the
  last reader, published only through `binding.replace` after its own catch-up and full validation, and stopped by
  any invalidation (owner, mapping, reset, removal, profile edit, write revision, refusal, retired cursor, a cursor
  change, page change, deadline). If an early attempt fails, the call keeps waiting on the live shell for the rest of
  its original budget and never fails earlier than before. At expiry, an early retry with no readers left is replaced
  by a full-shell retry, so a later Retry keeps the existing path.
- Status and send code is unchanged. After a replacement `currentRefreshedRoster` (`botMethods.ts:669-677`) gates
  status and sends to the complete replacement roster (`botChannelMethods.ts:375-386`). Before a replacement it returns
  `undefined`, as before. Cached rows from before the replacement never satisfy it.

## Proof

Red commits: `a384c1ff007` (9 failures on the base: one cards subscription, the 3 s wait), `f13f6f29d92` (5 failures:
probes for cold, reset and removal shells, and late side streams never woke the list). The final pre-synchronization
tests also failed 8/8 against the production code of `45ab8370e29`.

`botMethods.refetch.test.ts` uses a real RPC session over a synthetic socket and the Effect TestClock:

- Ready before the list, Ready after it, and Ready plus list before the empty catch-up (the trace order) each resolve
  three profiles after exactly one extra subscription. Clock delta < 5 ms. Status resolves the chat, and one send lands.
- With projects and inbox held, the list recovers before the shell synchronizes (synchronized count 0). The shell then
  synchronizes exactly once at its ordinary gate, either the side streams or the 3 s side timeout.
- No refresh for healthy, partial, preparing, pending edit, other owner, no read grant, refused, retired cursor, cold
  full answer, reset and removal shells. Healthy opens cost one subscription.
- Pre-synchronization cancel, refusal, reset, retirement, removal, pending edit and concurrent cursor stop the probe,
  which is unsubscribed while the live shell stays subscribed. Synchronized and live remove, mapping, edit and refusal
  cases also stop it, and none of them repeats it within the call.
- Two first lists share one probe. The peer survives the first being canceled. Canceling both releases it, and a later
  list still recovers.
- The existing retry suite runs on the new setup: the first list's unanswered early probe ends exactly at its own 3 s
  deadline and is unsubscribed, leaving the same armed retry as the old expiry.

Mutations: removing the zero-row, read-grant, once-per-call, saved-cursor, reset, applied-catch-up notification,
cards-cursor or cursor-identity guard each fails its targeted tests. Removing the `emptyResume` write check alone
survives, because `retryFor` refuses to arm during a write. Removing both fails.

## Verification at `8981198ddb7`

- `pnpm --filter @goat2/client-runtime test --maxWorkers=2 botMethods.refetch`: 73 passed.
- `pnpm --filter @goat2/client-runtime test --maxWorkers=2 botMethods botChannelMethods unifiedBotChannelMethods
  shellMethod wire.test.ts`: 263 passed in 10 files at `102640ff771`.
- `pnpm --filter @goat2/client-runtime test --maxWorkers=2`: 5,015 passed in 417 files at `102640ff771`.
- `pnpm --filter @goat2/client-runtime typecheck`, `pnpm lint:oxlint` on the four changed TypeScript files,
  `node scripts/check-discipline.ts 475f44f014e HEAD` (0 findings) and `git diff --check` exited 0.
- `pnpm check:ratchets` exited 0 without ceiling changes.

## GOAT 1 and residual risk

GOAT 1 at `916b5ccc1b2` reads the roster through a list RPC with a 2 s stale time
(`packages/client-runtime/src/state/channels.ts:174-187`), and its refresh re-issues that RPC. GOAT 2 phones have no
local list RPC and must prove the roster from cards. This change is the closest GOAT 2 equivalent: one fresh,
validated cards read, only when the stream already proves it cannot complete the list by itself.

- Profiles can now come from a validated replacement before the shell synchronizes. Status then resolves from that
  proof, and sends stay gated to it.
- If the host installs the roster after the probe's own catch-up, the probe can still answer empty. The call then
  waits out its budget and the next Retry takes the existing path.
- NOT RUN: device or simulator runs, mobile app suites, host builds, workspace-wide typecheck, hosted CI and any
  performance measurement. The parent owns CI, devices and landing.
