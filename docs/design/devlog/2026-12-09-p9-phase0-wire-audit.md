# Part 9 Phase 0: /v2/tunnel reuse, launch fold index and the 100-machine phone fleet (wire audit)

## Goal

Confirm on clean `origin/goat2` what already landed for three Part 9 Phase 0 backend items (the phone's
`/v2/tunnel` connection reuse, the launch-fold compact index for cold starts past 512 KiB, and F4, the
100-machine phone fleet), and fix only the gaps the audit confirms, each with a deterministic red-first test.

## Baseline & Audit Evidence

Baseline `origin/goat2` 425d32ebd2 (2026-12-09). Read: `crates/goat2-host-ws`, `crates/goat2-host-mesh`,
`pen/internal/relayserver`, `pen/internal/relay`, `pen/mobile`, `packages/goat2-client`,
`packages/v1/client-runtime/src/goat2`; `apps/mobile` read only (owned by another lane).

| Item | State on the baseline | Evidence (inferred from reading code unless marked) |
|---|---|---|
| `/v2/tunnel` relay endpoint | LANDED | `pen/internal/relayserver/tunnel.go` (stream caps, open rate, reject decay, CLOSE reservations); production unit runs `--enable-v2-tunnel` (`pen/install/goat2-pen-relay.service:25`) |
| `/v2/tunnel` phone client | LANDED | `pen/internal/relay/tunnel.go` (probe, shared socket per relay/node/channel, idle close, retire, stale and sleep checks); `pen/mobile/mobile.go` `phoneTunnels` + `RetireTunnels`, called from `apps/mobile/modules/goat-pen/go/session_pool.go:72` |
| Phone HTTP tunnel session pool | LANDED | 8d5bdd143e (single-flight dial, <= 2 per node), da30c81140 (one idle session per node) |
| `launch_fold` / `LaunchFold` wire frames | RETIRED | `docs/design/devlog/2026-12-09-unwired-frames-ratchet-lock.md` P2: no client ever opted in; every client folds client-side (`packages/v1/client-runtime/src/state/launchFold.ts`); `packages/goat2-client/src/wire.test.ts:30` pins the absence |
| Cold start past 512 KiB | SAFE, not compact | `apps/mobile/src/connection/runtime.ts:94,416-424` drops baseline and cursor together past 512 KiB, so the next cold start is a full cursorless subscribe (correct, larger); the host already serves `subscribe_cards.options.known` (`crates/goat2-contracts/src/push.rs:94-155`, `crates/goat2-host-ws/src/ws/cards_feed.rs:30`) but no client sends it. A compact persisted card index is phone persistence (`apps/mobile`): out of this lane's scope, see Open Gaps |
| F4 phone holds and counts | LANDED | a431f966dc5 (every busy machine held visible, cap 128; cold start busy first), 77afa5318bd (FleetMachineWork counts); `docs/lanes/goat2_fleet_scale_100.md` |
| F1/F2/F5/F7 host side of the 100-machine fleet | LANDED | same lane doc; its NOT RUN records one fix-forward: "locate reports no count of unasked machines (needs a contract field)" |

Confirmed gaps (both observed by reading code, then pinned by the red tests below):

1. **A shared tunnel dial dies with the first caller's context.** `pen/internal/relay/tunnel.go` `Tunnels.open` starts
   `s.connect(ctx, false)` with the context of whichever dial created the socket. When that dial is cancelled (a
   path race lost to the direct path, a cancelled open, a short deadline) the upgrade aborts, the socket is dropped
   and every other session waiting on it gets `errTunnelUnsupported` and opens a client socket of its own, the reuse
   the tunnel exists for; the next dial then dials a second tunnel.
2. **`locate_thread` at 100 machines hides how many machines did not answer.** `crates/goat2-host-ws/src/ws/locate_thread.rs`
   truncates `unreachable` to the wire cap of 16 and says nothing about the rest, so "not found" with 16 names
   reads the same as "not found, 84 machines never answered"; the web guesses from `unreachable.length >= 16`
   (`apps/web/src/threads/thread-mode/remotePending.tsx:34`).

## Decisions

- Fix 1: the shared upgrade runs under its own deadline (`ProbeTimeout`, else `DialRaceTimeout`) on a context that keeps
  the caller's values (the entitlement) but not its cancellation; each waiter still returns on its own context (and
  re-checks it when the upgrade and its cancel are ready at once). Once up with no session the tunnel starts its idle
  close, or ends at once if `Retire` came during the upgrade (A-gate P1: a detached upgrade every waiter gave up must
  not stay open).
- Fix 2: `ThreadLocation.unreachableOmitted` (absent when 0, null invalid): machines that did not answer beyond the
  16 listed. The web link card says how many more did not answer, and the pending view treats a listed cap or any
  omitted count (or an older host's full list of 16) as "not everyone answered", both for the redirect and for
  "this thread isn't there" (A-gate P1). The host counts after dedup and before truncation, and never caches such an
  answer (A-gate P2).
- Out of scope by the no-overlap rules: `apps/mobile`, `crates/goat2-host-core/src`, `pen/internal/daemon/account*`.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat2_p9_phase0_wire_hardening | P9 Phase 0 wire lane | the two fixes above | c008e2de59 (code), pushed to origin, not merged |

## Verification Proofs

Observed on c008e2de59 (Linux VM):

- Red first: `go test ./internal/relay -run TestASharedTunnelDialOutlivesTheDialThatStartedIt` on the base tunnel.go:
  FAIL "client sockets 1, tunnel upgrades 3"; `TestAnAbandonedSharedTunnelUpgradeDoesNotStayOpen/idle` without the idle
  arm: FAIL "timed out waiting for the abandoned tunnel to close". Web: `RemoteThreadPending.test.tsx` and
  `MarkdownThreadLink.remote.test.tsx` with the base sources: 3 failed. Rust: the new fold test and the
  `unreachableOmitted` assertions do not compile or fail on the base (no field, list cut silently).
- `go test ./internal/relay ./mobile ./internal/relayserver -count=1`: ok; the two new tests `-count=50 -race -p 4 -parallel 4`: ok.
- `RUST_TEST_THREADS=4 cargo test -p goat2-contracts -p goat2-host-ws`: 1055 passed, 0 failed.
- `cargo test -p goat2-host --test remote_thread_view locate_`: 6 passed (100-machine fleet: 16 listed, 83 counted).
- `cargo clippy -p goat2-contracts -p goat2-host-ws --tests -- -D warnings`: exit 0. `cargo fmt --all --check`: exit 0.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: regenerated `ThreadLocation.ts` and the schema.
- `apps/web` vitest (the two files): 23 passed. `apps/web` typecheck: exit 0 (the first run hit a Node heap OOM on this
  15 GB VM; rerun with `NODE_OPTIONS=--max-old-space-size=12288`).
- `pnpm check:ratchets`: pass. `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: `cargo test --workspace`, full `apps/web` unit suite, Playwright, a real phone over a production relay, a real
100-machine fleet, macOS and Windows runs.

Reviews (Codex gpt-6.1-terra, xhigh): A-gate BLOCK on the plan with two P1s and two P2s, all taken in (Decisions).
C-gate on c008e2de59: PASS, no P0/P1. Fixed forward on the branch: (P2) `retire` marks the tunnel retired before it
looks at readiness, so an upgrade finishing in between is ended by retire or by the idle arm (no retired empty tunnel
left until IdleClose); (P2) `unreachableOmitted: 0` is refused like null, matching the schema's minimum 1. After them:
`go test ./internal/relay ./mobile` ok, tunnel and retire tests `-count=20 -race` ok, `cargo test -p goat2-contracts
--test locate_thread --test generated` and `-p goat2-host-ws --lib locate_thread` pass (bindings unchanged), clippy
and fmt clean. Open P3: the first new tunnel test starts its second dial just before the release without proof it
joined the held upgrade; it is red on the base either way (a late dial makes a third upgrade), and the retire
interleaving above has no deterministic test (it needs a hook inside `retire`).

## Open Gaps

1. Compact persisted card index for cold starts past 512 KiB: needs phone persistence (`apps/mobile/src/connection/runtime.ts`
   baseline store) to keep card bodies in a compact form so `subscribe_cards.options.known` can be sent; owner: the
   `apps/mobile` lane. The host half is ready, but a compact index alone is not enough (A-gate P2): the phone must
   keep usable card bodies, negotiate push/1 (`known` is push/1-only, `crates/goat2-host-ws/src/ws/cards_feed.rs:12-30`),
   send epoch and `cardSeq` per card (`packages/v1/client-runtime/src/goat2/shellMethod.ts` sends no `known` today), and
   test removals and remote generations.
2. UI copy for `unreachableOmitted` on the phone (`apps/mobile` lane), if the phone shows locate answers.
