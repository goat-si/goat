# Lane goat2_perf_mobile_shell

Row PERF-P0-08 (`docs/backlog/P0.md`, "Performance (PRD Part 11, owner 2026-12-05)"). TS only, class C2, light check.

| Row | Claim | Verdict | Evidence |
|---|---|---|---|
| PERF-P0-08 | phone resets all cards when the shell baseline passes 512 KiB, on every reconnect | DEFECT CONFIRMED (full replay of every card; no `cards_reset` frame), FIXED for reconnects | see below |

## What happens (goat2 `eae221da8`)

- The phone persists its shell baseline (cursor + every card + inbox) and drops both the baseline and the cursor once
  the encoded JSON passes `MAX_SHELL_BASELINE_BYTES = 512 * 1024` (`apps/mobile/src/connection/runtime.ts:94`,
  `:416-419`).
- `subscribeGoat2Shell` resumed from the cards it holds in memory only after an exact `afterSequence` match or a
  close with a code other than 1000 (`packages/v1/client-runtime/src/goat2/shellMethod.ts:370-379` and `:961-964`
  before the fix). Every other subscribe read the persisted baseline.
- On GOAT 2 the phone's shell state never passes `afterSequence` on a new socket: its resume needs a shell identity
  with `instanceId` (`packages/v1/client-runtime/src/state/shell.ts:109-129`, `:548-561`), and the GOAT 2 session's
  environment descriptor has none (`packages/v1/client-runtime/src/goat2/session.ts:907-913`).
- The phone's socket governor closes sockets with code 1000 (`apps/mobile/src/connection/penSocket.ts:139`
  "governor-evicted") on background, idle, switch grace and replacement
  (`apps/mobile/src/connection/mobile-socket-governor.ts` `closeSlot`).
- So past 512 KiB every governor reconnect subscribed with `after: null`, and the host answered with every card
  (`crates/goat2-host-ws/src/ws/mod.rs` `cards_answer`, `:3413-3445`). A cursorless subscribe never gets a
  `cards_reset` frame, so the backlog's "resets all cards" is a full replay of every card, not a reset frame.

GOAT 1 (`916b5ccc1b2`) has no such cap: it keeps the whole shell snapshot in its SQLite `client_cache` (only
pull-request entries are capped, at 4 MiB: `apps/mobile/src/persistence/mobile-database.ts:386-391`), and its server
descriptor carries `instanceId` (`packages/contracts/src/environment.ts:368`), so a reconnect within 12 hours resumes
with `afterSequence` (`packages/client-runtime/src/state/shell.ts:95`).

## Fix

`subscribeGoat2Shell` now resumes every subscribe that is not an exact `afterSequence` resume from the cards and
cursor this process already holds for the environment, however the last socket closed. The consumer still gets a
full `snapshot`, built from those cards plus the host's changes after the cursor; only the wire payload shrinks.
The persisted baseline is used on a cold start only. The `disconnectedUnexpectedly` flag, which this replaces, is
removed.

## Test and numbers

`apps/mobile/src/connection/shell-reconnect.test.ts` drives `subscribeGoat2Shell` with the phone's real persistence
(`createMobileGoat2CursorPersistence` over an in-memory KV), 900 cards of about 1.1 KB each (encoded baseline over
512 KiB), a host double that answers `subscribe_cards` by the host's cursor contract, a code 1000 close after each
session, and three reconnects with one card changed before each.

| Reconnect (900 cards) | `after` sent | `cards_reset` frames | card frames | card payload bytes |
|---|---|---|---|---|
| before the fix | `null` | 0 | 900 | 1,005,918 |
| after the fix | last cursor | 0 | 1 | 1,114 |

Control before the fix: the same test with 300 cards (encoded baseline 326,079 bytes, under the cap) already
resumed with its cursor and one card, so the 512 KiB drop is the cause. These are test-double byte counts of
`card_changed` frames, not a device measurement.

Checks: `shell-reconnect.test.ts` red before (above), green after; `shellMethod.test.ts` 20/20 (the module-level
cursor store is now cleared before each test, and the cold-start fallback steps clear it as a restart would).
The test also asserts that the phone's persistence dropped the baseline and cursor before the first reconnect.
Full suites on the fix: `apps/mobile` 712 files / 7,083 tests passed; `packages/v1/client-runtime` 4,844 passed and
2 failed in `subagentTasks.test.ts` (cards carried over between tests through the module-level store, same
environment id; the file now clears it per test, 11/11). `pnpm -r typecheck` (mobile, web and forge-helper rerun
one at a time after an out-of-memory kill) and `pnpm check:ratchets` pass.

Light check: gpt-6.1-terra APPROVE @ `a952d8139c7`, no P0/P1. P2 (the test did not assert the dropped baseline)
fixed in the next commit. Not covered by an executable test: two concurrent shell subscriptions for one environment
(the last one to save wins the shared entry) and a different host behind the same environment id (relies on the
host refusing a cursor of another epoch with `cards_reset`, as the persisted-baseline path already did).

## Not fixed here

- **Cold start past 512 KiB.** After the app process is killed, the persisted baseline is gone and the first
  subscribe is still a full replay (one per launch, no longer one per reconnect). Options for a later slice: raise
  the cap toward GOAT 1's uncapped cache (cost: a synchronous parse of the baseline at launch; not measured on a
  device), or the host-side summary below.
- **Serialising an over-cap baseline.** `persistCursorIfChanged` still stringifies the whole card set on every cursor
  advance, and the phone then discards it when over the cap (`runtime.ts:410-419`). Not measured.

## Proposal: host-side push batching and fold summary (later contract-first slice)

Not built; contracts first, host and client after.

1. `subscribe_cards` gains an optional `known` digest from the client (card count and a hash over `(id, cardSeq)`,
   or a compact `(id, cardSeq)` list): a client with no stored cursor but a compact local index gets only cards whose
   `cardSeq` differs, so a cold start past the cap stays bounded without persisting full cards.
2. A card summary form for the shell (id, title, status, needsYou, updatedAt, projectId, machine, cardSeq) sent on
   cursorless subscribes; the phone fetches full cards for rows it shows. The persisted phone baseline then holds
   summaries, well under the cap.
3. Live `card_changed` frames for one subscription coalesced into one `cards_changed` batch per flush, with the
   same per-card ordering and cursor rules.
