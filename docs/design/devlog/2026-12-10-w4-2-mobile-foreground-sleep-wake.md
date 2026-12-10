# W4-2 follow-up: a wake from foreground sleep re-reads connectivity and the direct path

Lane: P-3 `W4-2` (Mobile 150 ms speculative socket swap + connected-lease zombie). Branch
`goat2_w4-2-mobile-150ms-socket-zombie-fix` from `origin/goat2` `5dbfa52bfff`. Class C2 (`apps/mobile/src/connection` only).
Builds on [2026-12-09-w4-2-mobile-lease-race.md](./2026-12-09-w4-2-mobile-lease-race.md).

## Audit: already on origin/goat2

- Offline zombie: `packages/v1/client-runtime/src/connection/connectedLease.ts` (#4827, `551538beeed`) arms a 3 s offline
  probe on `NetworkChanged offline` (and when a lease starts while offline); a silent socket ends the lease without
  `resetRetry`, so the supervisor parks offline instead of showing connected until the 90 s Pen / 300 s rpc silence
  watchdog. Primary targets are excluded; mobile uses `Goat2PenConnectionTarget`.
- 150 ms speculative swap: `connectedLease.ts` `resumeRace` (`RESUME_PROBE_GRACE_MS = 150`, from `3ebed252483`) probes the
  old socket and dials one replacement after 150 ms, on wakeups, `NetworkChanged online` and (#4827) stale requests on Pen;
  the governor racer slot allows cap + 1. Direct vs relay is raced inside each Pen dial (`pen/mobile/mobile.go`,
  `pen/internal/pathrace`, relay head start 100 ms); TS-4 `directReRace.ts` forgets relay winners on path changes (#5029
  bounds its waits). Direct stays off by default on the host (`pen/internal/daemon/direct.go`).
- Parked offline: any `application-active-long` wakeup sets `replacing` in `supervisor.ts`, so the supervisor dials even
  while connectivity still says offline.

## Gap fixed here

`apps/mobile/src/connection/platform.ts`: the 2 s foreground wake-watch (phone slept with GOAT in the foreground, no
app-state event) sent `application-active-long` but ran neither the direct re-race path read nor a connectivity re-read.
A Tailscale/VPN change during that sleep kept the old relay winner; an `online` event missed during sleep left
`Connectivity` (and the supervisor's intent and badges) at offline. Now one sleep wake notifies the re-race (resume
listeners, also run on every return to the foreground) and connectivity (sleep-wake listeners; connectivity keeps its own
app-state listener). Notifications coalesce across the wakeups stream's subscribers (each watches app state and the clock
itself): one wake, one read per listener.

## Check

- Red first: `8cb71c1810a` two tests in `apps/mobile/src/connection/platform.test.ts` failed on base (no `online` after the
  wake; `forgetRelayWinners` called 0 times); green at `106248a2443`.
- Review (codex `gpt-6.1-terra` xhigh, read-only): APPROVE, two P2s: connectivity alone lost its foreground refresh, and
  each wakeups subscriber notified the shared listeners again. Both fixed in `9f788ee1a00` with tests that fail on
  `106248a2443` (0 app-state listeners; 4 path reads instead of 2).
- `apps/mobile`: full `vp test run --project unit --project react` 889 files, 8419 passed, 1 skipped (at `106248a2443`);
  `src/connection` 30 files, 264 passed, 1 skipped at `9f788ee1a00`; `tsc --noEmit` exit 0.
- `packages/v1/client-runtime` `leaseRecovery`, `resumeRace`, `connectedLease` tests 35 passed; `packages/goat2-client`
  `directMode`, `directReRace` 12 passed.
- `pnpm -r typecheck` exit 0, `pnpm check:ratchets` exit 0, `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: simulator or device run with real network loss or Tailscale toggled during sleep; Go tests (`pen/` untouched).

