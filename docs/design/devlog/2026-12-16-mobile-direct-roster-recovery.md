# Recover an empty resumed Bot Home before the first list expires

The paired simulator showed five profiles on an ordinary launch 156 ms after the Rust socket opened.
Another launch of the same app bundle needed 5,277 ms after that event. The following diagnostic run
on the `bc43f650592` code used extra fixed event markers in a disposable app copy.

| Event | Milliseconds since JS began |
| --- | ---: |
| Owner ready | 2,005 |
| First direct list | 2,013 |
| Empty cards catch-up | 2,217 |
| First request expires | 5,022 |
| Automatic retry starts a shared refresh | 7,039 |
| Nonempty catch-up | 7,070 |

The original request waited for profiles even after the stream had caught up empty. Only the next
request could use a refresh. This accounts for the three-second deadline and two-second retry in this
trace. Other delays can have different causes. A direct Hub can send its status and cards in either
order. GOAT 1 `bd37d35b333` fetched a list on demand at
`apps/server/src/channels/ChannelBotMembers.ts:761–762`. GOAT 2 needs one complete, valid answer
from the cards subscription.

## Eligibility and handover

In `d0b96834be3` through `5e4329243f5`, the client can share one refresh inside the first list's
existing deadline. Only a resumed subscription with a saved cursor is eligible. Its applied catch-up
must have no profile, and the ready owner must map at least one profile. No refusal, outgoing write,
pending initial frame, ambiguous stream, retired cursor, partial page, reset or removal may authorize
this path. Full answers and healthy launches still need only the original subscription.

- `packages/client-runtime/src/goat2/wire.ts` records pending frames only while this recovery is
  possible. A profile, removal, reset or replacement retires the early checkpoint.
- `shellMethod.ts` publishes the applied cards cursor independently of projects and inbox. The shell
  still announces synchronization once at the original barrier.
- `botMethods.ts` validates the same owner and mapping, read permission, live shell, active readers,
  cursor, write revision and complete answer. The original subscriber applies the replacement.
  No partial results are combined. The last departing reader cancels the request. A failed probe
  leaves the ordinary live wait and subsequent manual retry available.

Two queue regressions were reproduced. A starting probe used cursor 37 while cursor 38 was queued.
A second probe could take over while a later cursor awaited processing. The integrated code checks
the queue before asking and again immediately before switching subscriptions. Ordinary frames after
a profile no longer incur this bookkeeping.

## Verification

The real subscription tests in `botMethods.refetch.test.ts` cover both orderings, version drift,
profile removal, cancellation, denial, edits, delayed side streams, concurrent readers, handover,
a subsequent member open and a single send. Under the Effect clock, the first list can complete in
the first few milliseconds with an immediate full replacement, even if the optional streams take
three seconds. If the host answers empty again, the caller can still reach the first deadline.

The integrated queue tests passed 75/75 and the targeted runtime run passed 283/283. An independent
source review confirmed the queue and ownership guards on `5e4329243f5`.

NOT RUN: a physical phone or a claim about how often this path occurs in production.
