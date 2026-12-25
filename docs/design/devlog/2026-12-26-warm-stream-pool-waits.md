# The warm stream pool could hold an open for ten seconds

## Goal
Opening a thread of another machine never waits long on the pool of warm streams itself. A hub whose spare or whose
dial is stuck gets to a fresh stream before a phone shows its "slow connection" banner at 4 s.

## Baseline & Audit Evidence
Baseline `5b323e7997ef5aeffb29a7ec7e34b8864646c6bf` (`goat2`, #7387). #7387 replaces a spare that stays silent for 750 ms
(`docs/design/devlog/2026-12-25-mobile-reconnect-host-pen.md`, H3). That clock starts only after `warm_thread::take`
returned, and its open gaps name the waits inside `take`. Read in `crates/goat2-host-ws/src/ws/warm_thread.rs` at the
baseline:

- `keep` (line 299) answers the owner's ping with a write limited to 10 s and does not look for a taker meanwhile. When
  the path is gone and the stream takes no more bytes, a click waits for the rest of that write.
- `take` (lines 145-149 and 161) waits for a dial in flight without a limit of its own. The dial gives up after 10 s
  (line 229). One that began on a path that is gone holds the open that long, and only then does the open dial for
  itself.
- Any number of takers queue on one dial, which serves only the first (lines 256-257). The others begin their own dial
  after it ended, about 1.1 s later over a relay.

## Decisions
1. While the keeper writes its pong it also listens for a taker and hands the stream over at once. The pong is either
   not on the socket yet or queued on it whole, so the owner never sees half a frame. A stream that is dead is then
   replaced by #7387 within 750 ms.
2. A dial in flight that is not ready 2 s after it began gets a second one beside it, inside `take`, and the first
   stream there is used. #7387 takes a second time 750 ms after the click, on the dial that began at the click, so
   counting from the dial keeps the two waits from adding up. The slower pool dial goes on and becomes the spare. The
   second dial ends when the first one would, 10 s after that began, so a machine that is gone is reported no later
   than before.
   The first version gave the pool's dial up at 2 s. The code review showed that this made healthy machines slower: a
   cold relay dial takes 3 s and more (`crates/goat2-host-mesh/src/pen_links.rs:95`), and its progress was lost.
3. One dial has one waiter. Another taker gets None at once and dials for itself, as it did before after the wait. A
   waiter whose open ended does not count.
4. Taking a spare still starts the next dial inside the same lock. The replacement in #7387 relies on it, and a test
   holds it now.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/b14704a6` | Reconnect-R1 lane | `warm_thread.rs`, `warm_thread_tests.rs`, this entry | see the pull request |

## Verification Proofs
PENDING

## Open Gaps
- When the second dial hangs too, the open waits for the end of both, and then dials once more, as before.
- A machine whose dials take more than 2 s gets one more dial for an open that waits on the pool.
- A replacement still being dialed when the 5 s of a silent spare end is dropped (#7387). A dial slower than about 5 s
  starts again there.
