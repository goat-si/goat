# Lane goat2_mobile_transport

Rows from `docs/backlog/P1.md` (source checked at `origin/goat2` `18f046018`), in the order the lane takes them.
Class C4 (Pen contract), full independent review. Go changes land through Desk A.

| Row | Item | Verdict | Evidence |
|---|---|---|---|
| P1.md:275 | Pen phone-slot overflow is refused with 4401 | LANDED slice 1 (contract v1.6, node, phone library; red first, full review APPROVE) in train 22 as `4d44f3cefb4`; TS penPairing N/A for code, pinned by a test (landed with 278); slice 2 (`tunnelPoolMaxIdle` 0 -> 1) built red-first on `goat2_mobile_transport_retention`, gate met: Nightly `0.1.0-nightly.20261204.8` (from `8112ebb6711c`, contains `4d44f3cefb4`) published 2026-12-04; READY at Desk B | below |
| P1.md:278 | Network-profile CI gates for mobile latency | LANDED 278a + 278b as `56a3214f87f` (Desk B train B4; light check APPROVE x2, 50x under load; Go tests also green on macOS at the desk); 278c DEFERRED to a Mac lane (coordinator 2026-12-04) | below |
| P1.md:266 | Binary RPC codec and terminal VT deltas | READY 266a contract-first, capability off, `goat2_mobile_transport_codec@85855507e` at Desk A (full review APPROVE + light check APPROVE x2; rebased on `2acf2f42f`, generated files regenerated), queued after the contract slices ahead of it; 266b-266d (host, Go bridge, mobile view) are follow-up work, capability stays off until all land | below |

## P1.md:275 · phone-slot overflow

**Defect, proved red first.** A handshake that found no free phone slot was refused with 4401
(`pen/internal/daemon/clients.go:129-131`, `:155-157`, `pen/internal/daemon/directaddrs.go:38-40`), the code for "not
listed". On a relay, pathrace takes 4401 as the node's verdict and ends the whole race
(`pen/internal/pathrace/pathrace.go:257`, `NodeRefused` at `:357`), the phone records the machine as refused
(`apps/mobile/src/connection/penPairing.ts:280-281`) and the direct-address cache forgets the node
(`pen/mobile/direct_addrs.go:282`).

Red runs before the fix (`go test ./internal/daemon/`):

- `TestPhoneSlotCapsAnswerTheNinthOnARelayTheThirteenthOnTheNodeAndTheFifthPerKeyWith4429BeforeMessage2`: "a fifth slot
  for k1 (on the other relay): got closed 4401, want 4429".
- `TestAPairingHandshakeWithNoFreePhoneSlotGets4429AndKeepsTheInviteBudget`: "a pairing on a relay with 8 slots held:
  closed 4401, want 4429".
- `pen/mobile` `TestExplainPreservesCloseCodesAndHandlesOverCap4430/busy_4429...` and the bridge's
  `TestABusyOpenIsNotARefusal`: build failure (no busy code or sentinel).

**Slice 1 (contract v1.6, this branch).**

- `pen/protocol/CONTRACT.md`: "Phone slots" answers a full cap with 4429 after every other admission check (an
  unlisted key still gets 4401); 4429 takes nothing of an invite's budget and a race goes on on its other paths.
  "Service clients", "Service invites", the addrs admission row, "Direct addresses", the close-code table and a new
  Versions row v1.6 say the same.
- `pen/internal/daemon`: `errNoPhoneSlot` (4429) in `admitClient`, `admitPairing`, `admitAddrs`.
- `pen/mobile`: `CloseCodeBusy`, `ErrNodeBusy`, `explain` words 4429 and keeps its code.
- Bridge (`apps/mobile/modules/goat-pen/go`): no behaviour change; a 4429 stays `ERR_PEN_OPEN` (never
  `ERR_PEN_REFUSED`), so `penPairing` keeps the machine pending and retries. Test `TestABusyOpenIsNotARefusal`.
- Old phones: `TestA4429OnOneRelayLeavesTheRaceToTheOtherRelays` (pathrace unchanged: a relay's 4429 fails that path
  alone and the race wins on the next relay, which answers only after the race traced the 4429) and its contrast
  `TestA4401OnOneRelayEndsTheRace`. No capability gate is needed (coordinator 2026-12-04).

**Slice 2 (gated): `tunnelPoolMaxIdle` 0 -> 1.** Coordinator decision 2026-12-04: flip after the first published Nightly
containing the landed SHA of slice 1 (a phone cannot tell a pre-v1.6 node, which still answers 4401). Gate:
**flip after first Nightly containing `4d44f3cefb4`** (slice 1 landed in train 22). Met: `0.1.0-nightly.20261204.8` from
`8112ebb6711c`, the first published Nightly containing it (coordinator 2026-12-04).
Built: `TestTheDefaultPoolKeepsOneIdleSessionPerNode` failed first (default maxIdle 0, three dials for three requests one
after another), then `tunnelPoolMaxIdle` 1; `useTestPool` pins maxIdle 0 for the cases written for retention off and
`useRetainingTestPool` takes the default; the goat-pen README says the same.

**Pathrace leak flake (coordinator 2026-12-04, branch `goat2_mobile_transport_deflake`).**
`TestOpenPathsCancelsBlackholedDirectDialImmediatelyOnRelayWin` failed about 1 run in 50 under load ("got 12,
baseline 9"). The test now waits for the race's own trace (winner, then the direct dial's end) and requires the
direct dial cancelled within 5 s of the winner before it arms the goroutine check (10 s, below the 15 s regression).
A goroutine dump of the remaining 1/200 showed the real cause: the direct listener's HTTP client finished a TCP
connect whose dial had been cancelled and kept it in its idle pool, an orphan socket to the LAN address for up to
90 s. The direct client now runs without keep-alives (red first: `TestADirectDialCancelledWhileConnectingLeavesNoConnectionOpen`).
Proof: pathrace 200/200 under 4 and 8 busy loops.

**penPairing (TS): N/A for code, pinned by a test.** The row asks penPairing to treat 4429 as retry. It already does:
`refusedByNode` (`apps/mobile/src/connection/penPairing.ts:14-15`) marks a machine refused (`:280-281`) only for
`ERR_PEN_REFUSED`, and the bridge passes a 4429 on as `ERR_PEN_OPEN` (slice 1, `TestABusyOpenIsNotARefusal`), so the
identity read stays pending and is retried. `penPairing.test.ts` "keeps a machine pending when its node is busy
(4429), and completes it once a slot is free" pins it (added after `goat2_mobile_1hop_s2d` landed and released
`connection/`).

## P1.md:278 · network-profile latency gates (roadmap, docs-first)

The row has three parts with different reach. Slices, in order:

1. **278a, shaper and simulation (Go, this lane).** `pen/internal/netsim`: an in-process shaped link that every
   relay and direct connection of one phone goes through (shared bandwidth per direction, RTT, order-preserving jitter,
   loss as retransmission stalls with head-of-line blocking, blackhole, cut), with the five profiles LAN, good 5G,
   lossy 4G, blackhole handoff and CGNAT relay-only. A seeded simulation in `pen/mobile` against a real node and
   program: random path drops, foreground switches (tunnel retire, streams closed mid-request, dials abandoned) and
   revoked access, then zero orphan sockets (relay sockets, proxied connections and node sessions back to zero) and
   zero duplicate runs (the program sees each request id at most once, and every answered request exactly once).
   Needs no root, so it runs in the Pen (Go) CI job, which the full lane and so every release requires.
2. **278b, latency budgets per profile (Go, this lane).** Cold dial to a confirmed session, re-dial after a blackhole
   handoff, and control round trips while a bulk transfer fills the same link, each with a budget derived from the
   profile (RTT multiples plus fixed slack), in the same Pen job.
3. **278c, release-build gates on devices: DEFERRED** (coordinator 2026-12-04) to its own lane on a Mac, which the
   coordinator dispatches once a Mac is free. Cold launch and warm resume of a release build under dnctl (macOS, iOS
   simulator) or netem (Android emulator) need root and a release app build. That lane reuses the 278a profile table
   (`netsim.Profiles()`: RTT, jitter, bandwidth, buffer, loss) so the device gates and the Go gates name the same
   networks.

### 278a and 278b, built (branch head after slice 1)

- `pen/internal/netsim` (new, test support): `Link` with shared per-direction bandwidth, FIFO admission to a
  bounded bottleneck buffer (TCP flow control; a busy sender never starves a quiet one), RTT, order-keeping jitter,
  loss as retransmission stalls with head-of-line blocking, `Blackhole`, `Cut`, `ProxyDirect` (silent behind CGNAT),
  `Live`/`Accepted`. Profiles: lan, good-5g, lossy-4g, blackhole-handoff, cgnat-relay-only. Its own tests check
  lower bounds only where timing is involved (the shaper can never deliver early), byte order under 30 % loss and
  heavy jitter, blackhole, cut, silent direct path, bounded control wait behind bulk, and no goroutine left after
  `Close`.
- `pen/mobile/netsim_sim_test.go`: the seeded simulation (40 steps, `PEN_NETSIM_SEED` replays another) against a
  real node and a recording program. Invariants: no request runs twice, every answered request ran once, no failed or
  abandoned dial ran, a revoked phone's dial is refused 4401, and afterwards 0 phone sockets on the link, 0 streams
  at the program, 0 phone slots at the node. Mutation check: dropping the phone's stream close makes it fail with
  "4 phone sockets on the link, 4 streams at the program, 4 phone slots at the node".
- `pen/mobile/netsim_latency_test.go`: per profile, cold dial to the first answered request, warm request on an open
  session, control round trips (p95) while a two-second bulk download fills the link, and the re-dial after a 3 s
  blackhole handoff, each against a budget derived from the profile plus fixed slack (cold 1 s, warm 300 ms, control
  500 ms; the relay-only budget uses the PRD's 100 ms head start as a constant). One run on this Linux lane machine:

  | Profile | Cold (budget) | Warm max | Control p95 under bulk | Re-dial after handoff |
  |---|---|---|---|---|
  | lan | 31 ms (1.04 s) | 9 ms | n/a (no bandwidth bound) | |
  | good-5g | 208 ms (1.3 s) | 55 ms | 63 ms (668 ms) | |
  | lossy-4g | 677 ms (2.44 s) | 389 ms | 255 ms (1.53 s) | |
  | blackhole-handoff | 62 ms (1.08 s) | 19 ms | 48 ms (632 ms) | 75 ms (1.08 s) |
  | cgnat-relay-only | 482 ms (1.7 s) | 121 ms | 142 ms (764 ms) | |

- Light check of 3e29df67e (gpt-6.1-terra xhigh): APPROVE, no P0/P1, four P2s, fixed in the next commit:
  bytes in flight when the link goes silent are now lost (red first: `TestABlackholeAlsoDropsBytesAlreadyInFlight`
  got 9 bytes through a blackholed link); no `t.Fatal` from worker goroutines in the netsim tests; the simulation's
  settle needs zero for 250 ms in a row and its doc says what it cannot see (relay internals, the phone's
  goroutines); the slack budgets cannot see one extra round trip, so `TestAColdDialAndItsFirstAnswerCostFourRoundTrips`
  counts round trips on a steady 300 ms link (4 within half a round trip: TCP open, WebSocket upgrade, Noise
  message 1/2, request and answer; traced with the race's events). Mutation check: a 300 ms delay in the phone's
  `open` fails it at 5.08 and 5.43 round trips. The head start's value is pinned by pathrace
  `TestDirectHeadStartIs100ms`.
- Load proof at 0a2ab4723 (4 busy loops on 4 cores, 1-minute load 9-14): every netsim test, the seeded simulation,
  both four-round-trip cases and all five latency profiles passed 50 of 50.
- Light check round 2 of 0a2ab4723: APPROVE, no P0/P1; one P2 fixed forward next: the in-flight blackhole test
  waits with fixed sleeps instead of syncing on the far side's accept.
- CI: these are plain `go test` tests in the Pen (Go) job (`.github/workflows/ci.yml` "Run Go tests"), which runs in
  the full lane, and a release needs a green full lane on its exact SHA (`ci.yml` header). No workflow change needed.

## P1.md:266 · binary codec and terminal VT deltas (roadmap, docs-first)

Today the phone refuses any binary WebSocket message (`apps/mobile/modules/goat-pen/go/socket.go:384-389`) and the
host sends terminal output as JSON text (`HostFrame::TerminalOutput`, `crates/goat2-contracts/src/subscribe.rs:7313`,
sent at `crates/goat2-host-ports/src/terminal/ws.rs:679`). The phone stream already negotiates through
`phone_hello.hello.capabilities`, an open set where a missing flag means unsupported
(`crates/goat2-contracts/src/subscribe.rs:6905-6916`, `MeshHello` at `crates/goat2-contracts/src/machine.rs:828`).
The feature spans contracts, host, Go bridge and mobile UI, so it ships behind that capability, off until the last
piece lands (PART1 "Split features ship behind a switch").

1. **266a, contract-first (contracts queue; coordinator 2026-12-04: a later train).** In `goat2-contracts`: the
   capability name `phone_codec/1` (defined, not advertised); a phone-to-host `select_codec` command naming the codec
   and the zstd dictionary id the phone holds; the host's `codec_selected` answer, after which, and only after which,
   host frames may be binary; the binary envelope (kind byte: zstd-compressed JSON `HostFrame` with the negotiated
   dictionary, or a terminal patch); `TerminalPatch` (dirty rows with cell runs and the cursor it applies after,
   resumed from `TerminalCursor`, a gap answered by a full `reset` as today). Round-trip, schema and size-bound
   tests; no behaviour change.
2. **266b, host.** Per-subscription VT screen state for phone terminal subscriptions, patches from it, zstd with the
   dictionary; advertised only when 266c and 266d are in.
3. **266c, phone bridge (Go).** Decode the envelope; lift the binary refusal only on a stream whose `codec_selected`
   arrived (a binary frame before it still closes 1003 as today); compressed JSON frames reach JS as text, so JS
   changes only for patches.
4. **266d, mobile terminal view.** Apply patches in the terminal screen; resume from the cursor after a reconnect.

**266a status.** Built on branch `goat2_mobile_transport_codec` (lidge worker): 2bc3d8e62, full independent review
APPROVE (no P0/P1); P2 fixes 800dada15 (correlated `not_available` on all six peer streams, one shared flattened
`TerminalPatch`, control characters refused, a named 2 x cols character bound, row and cell semantics documented),
light check APPROVE; the last P2 (one `ClientFrame` parse per peer text frame) fixed in 832726a5f. Rebased for Desk A as
a22902b60, then 85855507e on `2acf2f42f` (its only conflict, generated `ClientFrame.ts`, regenerated, not hand-merged). Before the capability turns on (266b):
VT-consistent cell width and grapheme validation in `TerminalPatch::check` (today two wide glyphs pass in two
columns). Contract-wide follow-up, not this row: schema `maxLength` counts code points while serde counts UTF-16
units for every `ClientFrame` id.

## Coordinator slices outside the three rows (2026-12-04)

Pen work the coordinator assigned to this lane as the Pen owner. Each is red first; Desk B lands Pen-only slices.

| Slice | Verdict | Evidence |
|---|---|---|
| Pathrace leak flake + direct dial idle pool (`goat2_mobile_transport_deflake`) | LANDED `ea6e6be6d8f` | above, under P1.md:275; full review APPROVE |
| Relay dial idle pool (`goat2_mobile_transport_relaydial`) | LANDED `ca5d6fd1c24` | relay WebSocket dials use a cloned no-keep-alive transport; red first, full review APPROVE |
| Account room dial idle pool (`goat2_mobile_transport_roomdial`) | LANDED `ee3faba2d9d` | the phone's account room dials without an idle pool; full review APPROVE |
| P0: anonymous mesh machines unreachable (`goat2_mobile_transport_anonrelay`) | LANDED `89a5105ab4d` (Desk B train B10) | below |
| P0 follow-up P2: a replicated binding is no sign-in (`goat2_mobile_transport_anonrelay_p2`) | LANDED `f281b958f0c` (Desk B) | test only, mutation-checked, 100/100 and 50/50 under load |
| `TestFinishJoin...RevokedRefusesThisOne` flake (`goat2_mobile_transport_cutset`) | LANDED `6e3abec0952` (Desk B train B10) | below |

**P0, anonymous relay uplinks.** Machines the host's Pen supervisor starts with `--zero-relay-anonymous` held no relay
uplink while signed out, so every peer dial got 4404. Rule (coordinator): a gated, signed-out node opens relay uplinks
when it is a current member of a mesh with another member, holds a live join invite, or has a paired phone or a live
pairing code; a solo node with none of these stays at zero. Account deletion sets a persisted hold
(`account-deleted.hold`), written before anything is deleted (no hold, no deletion), applied whenever set, and lifted
only by a sign-in on this node (`SetLocalAccountState`, a non-empty `SetEntitlementToken`, this node's own bind);
startup and reach rechecks never lift it, and the lift re-decides under `relaysMu` against a running deletion. Review:
full round 1 (2 P1) and round 2 (1 P1, 1 P2) fixed; fresh delta check (2 P1) fixed in `900e021da`; final delta P1
(a crash after the remote delete reloaded the account at restart) fixed in `5fd32b943e`, diff verified by the
coordinator. `TestReplicatedUnbindClearsTokenBeforeRestart` changes meaning (a signed-out member of a two-member mesh
keeps relay access; its token-clearing checks stay). Proof: 12 hold/reach tests 600/600 under 4 busy loops.

**Cut-copy flake.** `TestFinishJoinFailsWhenAListedMachineTheServedViewCallsRevokedRefusesThisOne` failed 10/100 under
load at "the cut join itself": the joiner's uplink-up push to the founder was still running when the founder revoked
it, and that sync handed x the revoke the test assumes it never hears. Both cut-copy tests now gate the two nodes'
pushes (`pushFunc`, installed before `Run`) and wait for running pushes to end before the revokes. 400/400 under load.

