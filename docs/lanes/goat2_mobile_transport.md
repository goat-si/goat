# Lane goat2_mobile_transport

Rows from `docs/backlog/P1.md` (source checked at `origin/goat2` `18f046018`), in the order the lane takes them.
Class C4 (Pen contract), full independent review. Go changes land through Desk A.

| Row | Item | Verdict | Evidence |
|---|---|---|---|
| P1.md:275 | Pen phone-slot overflow is refused with 4401 | IN PROGRESS: slice 1 (contract v1.6 + node + phone library) built red-first; retention flip is slice 2, gated | below |
| P1.md:278 | Network-profile CI gates for mobile latency | OPEN | planned after :275 slice 1 |
| P1.md:266 | Binary RPC codec and terminal VT deltas | OPEN: contract-first slice waits for a contracts slot (coordinator 2026-12-04) | |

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
**flip after first Nightly containing `<slice 1 landed SHA>`**; ping the coordinator when that Nightly is out.

**penPairing (TS).** `apps/mobile/src/connection/**` is frozen for this lane until `goat2_mobile_1hop_s2d` lands
(coordinator 2026-12-04). The 4429 path already reaches `penPairing` as a non-refusal (`refusedByNode` checks only
`ERR_PEN_REFUSED`, `penPairing.ts:14`); a TS test that pins it follows after that lane lands.
