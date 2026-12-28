# Pen relay Worker: standby gate and outage budget

## Goal

The Cloudflare Worker relay can stand by for a primary relay. It calls no Durable Object while the primary works,
takes over by itself when the primary is down, and stops before a long outage uses up the month's Durable Object
allowance. This is the Worker's side of [the standby role in the nodes](./2026-12-28-pen-relay-standby-core.md).

## Baseline & Audit Evidence

Baseline `e6ee0462fe0b5d30cb42c20ec727e1a06b6f32e2`. `infra/pen-relay` was copied from `dev` at `bd37d35b333`.

- Observed: the copied tests passed unchanged on this branch (37 of 37) before any behavior changed.
- Read in the code: `src/room.ts` refused a client of an offline node with `server.accept()` followed by close 4404. A
  Durable Object cannot hibernate while it holds a socket taken that way, so a peer that never finished the close
  handshake kept it in memory.
- Read in the code: a `Room` handles any path that is not `/v1/node` as a `/v1/client` session and answers `ping` by
  itself. `crates/goat2-pen-net/src/tunnels.rs` takes a pong on `/v2/tunnel` as proof of tunnel support.
- From Cloudflare's documentation: a month includes 400,000 GB-s and 1,000,000 requests for Durable Objects, and
  10,000,000 reads and 1,000,000 writes for KV. Duration counts at 128 MB per object whatever it uses. Connections and
  alarms count as requests, incoming WebSocket messages at 20 to 1. The shortest KV `cacheTtl` is 30 s.

## Decisions

- **Closed unless proven open** (`src/standbyGate.ts`). The relay routes answer 503 before the Worker touches the `ROOM`
  binding. Only a well-formed state under three minutes old, with the primary down twice in a row and budget left,
  opens them. Missing, malformed, stale or unreadable state refuses.
- **`PRIMARY_HEALTHZ_URL` or the `STANDBY_STATE` binding alone means standby unless `STANDBY_GATE_ENABLED` is `false`**, so a
  typo or a forgotten binding refuses connections and does not open the relay. With neither and no flag the Worker is
  the direct relay it was.
- **`/v2/*` answers 503 with the gate closed and 404 with it open**, and never reaches a `Room`. Forwarding it would make
  nodes believe in a tunnel and lose their sessions. The 404 makes them use `/v1`.
- **4404 goes through `ctx.acceptWebSocket`** like every other socket of a `Room`.
- **The budget is charged by the clock.** A cron run adds the minutes since the state it read while the gate was open. In
  steady operation that is one minute a run. From a closed state it also adds the minutes, three at most, in which a
  later run may have opened the gate, so an older read does not lose them. Runs missed between two healthy probes add
  nothing.
- **The budget stays in KV, which is eventually consistent.** A strongly consistent count would need a Durable Object call
  or after the trip, which this design rules out. KV gives no upper bound for a stale read. The cron reads with the
  shortest cache time, half its own interval, so it normally sees its last write. If it ever read a state from before
  most of the month's outage minutes, or a missing key, it would write that lower count back, and a tripped budget could
  open again in the same month. The cap holds in practice and is not guaranteed (Open Gaps below).
- **A malformed state counts as a used-up month.** What it had counted is unknown. Deleting the key resets it.
- **Rooms close sockets that outlive the gate.** A closed gate refuses new connections only, and rooms already open
  would go on using duration that nothing counts. On its next alarm a `Room` closes its sockets with 1013 when the budget
  is used up. It does the same once the primary has been healthy for five minutes: nodes leave a standby relay by
  themselves after one minute, but a node that takes this relay for a primary would stay, and its alarms alone would wake
  the object about once a minute for good. When the state is missing, stale or unreadable nothing counts the duration any
  more, so the sockets get 10 to 15 minutes from the last good state. A short KV failure ends no session.
- **A drain writes the traffic totals at once.** They otherwise wait on a socket's attachment for the next allowed write,
  and after a drain there is no socket.
- **One KV read per isolate in 30 s.** See the request capacity below.
- **Its own pnpm workspace.** The root `package.json` and `pnpm-lock.yaml` are unchanged. Versions are pinned exactly
  without a nested lockfile, so indirect development dependencies can move. The Worker bundles no npm package.
- **`wrangler.jsonc` holds no real name or id.** Deploying reads a gitignored copy.

## Capacity for 500 nodes

Duration, with every room counted as active for the whole minute:

| Situation | GB-s |
|---|---|
| Primary healthy | 0 |
| One minute of outage, 500 × 0.128 GB × 60 s | 3,840 |
| One hour of outage | 230,400 |
| 78 minutes, the last full minute under the cap | 299,520 |
| 79th minute, where the budget trips | 303,360 |
| Cap / monthly allowance | 300,000 / 400,000 |

Hibernating rooms use less than this estimate. After the trip the last sockets normally stay for the cache times and one
alarm: about 60 s until a location sees the state and about 90 s until the alarm. Three more minutes at the full rate are
11,520 GB-s, so a trip ends near 315,000. If the state becomes unreadable the sockets can stay for 15 minutes and one
alarm, about 63,000 GB-s, which still fits the reserve of 100,000.

Requests:

- **Cron**: 44,640 runs in a 31-day month, each with one KV read and one KV write. That needs a plan with more than 1,000
  KV writes a day.
- **Outage of 79 minutes**: about 500 connects, 500 alarms a minute (39,500) and 1,000 pings a minute at 20 to 1 (3,950),
  so about 44,000 Durable Object requests plus the clients' own connects and messages.
- **Nodes that dial a closed gate**: a node that does not know the relay stands by dials again at most every 30 s. 500 of
  them make about 43,200,000 upgrades in 30 days. They call no Durable Object, but one KV read each would be over four times
  the KV allowance. With the isolate cache an isolate reads about 86,400 times in 30 days, whatever arrives, so the
  allowance holds for about 115 isolates that are busy all month. Requests that arrive during an isolate's very first
  read add their own, because Workers cannot share a pending read between requests. The Worker requests themselves remain.

## Limits

- The estimate is a configured number of rooms, not a count. More active rooms than `STANDBY_ESTIMATED_ROOMS` use more than
  is charged.
- The minutes between a recovery and the last socket's close are not charged: at most about seven for each outage.
- Deleting the state key resets the month's count, and so would KV reporting the key as missing by mistake.
- The probe sees the primary from Cloudflare's network. A primary that only Cloudflare cannot reach opens the gate, and
  nodes that reach the primary still prefer it.
- `scripts/check-public.ts` still expects the archives `pen-<os>-<arch>.gz` (six) and the variables `PEN_RELAY`,
  `PEN_RELAYS` and `PEN_VERSION`. `pen/scripts/build.sh` makes `goat2-pen-rust-<os>-<arch>.gz` (five) and
  `GOAT2_PEN_*`. The check therefore refuses a `goat2` build until one side is changed. Not part of this work.
- No CI job runs the tests of this folder yet.

## Verification Proofs

Observed on `eee38c12af42a8653f0516d5550ec4a33e48e0d1` with Node 26.12.1. The commit after it changes this file only.

- `pnpm test` in `infra/pen-relay`: 89 passed in 7 files, the 37 copied tests among them. The relay, traffic and standby
  suites run in `wrangler dev` with a real KV binding, cron handler, static assets and sockets.
- `pnpm run typecheck` in `infra/pen-relay`: exit 0.
- `pnpm check:ratchets`: exit 0.
- Failing before the change that fixed them: both 4404 tests, the gate, cron and budget tests, and a test for each
  review finding that changed behavior.

NOT RUN: a deployed Worker, KV propagation between locations, real hibernation, a real primary outage, and CI. The tests
use a KV that is consistent at once.

## Review

Independent and read-only, two rounds, no P0.

Round 1, on `5df0fc48b14b`, had three P1 findings. Two are fixed: a half-configured Worker relayed, and sockets stayed
without limit while the gate state was unreadable. The third, the budget count in KV, is reduced: a closed state read
late now charges the minutes it may hide. Its P2 findings on traffic totals, reads during a refresh and this text are
fixed. The one on `scripts/check-public.ts` is under Limits.

Round 2, on `877a8fca3a87`, kept the P1 on the budget count, listed below. Its three P2 findings are fixed with tests
or in this text. Two rounds are the limit, so these last fixes had no third independent review.

## Open Gaps

- **P1, accepted or changed before standby mode is deployed**: the budget count lives in eventually consistent KV, so
  the trip is not guaranteed to hold for the whole month. A guarantee needs a serialized count, for example one Durable Object
  that the cron calls only while the primary is down. Normal operation would still call none.
- Run the tests of this folder in CI.
- Align `scripts/check-public.ts` with `pen/scripts/build.sh` before the first deployment from this branch.
