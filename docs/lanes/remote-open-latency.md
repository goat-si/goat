# Remote thread open latency (lane goat2_remote_open_latency)

Owner P0 (screen recording 2026-12-04 21:02 KST, desktop Nightly .1 on juns-MacBook-Pro): opening a thread that
lives on another machine showed a blank timeline with only "Thinking" for about 5-8 s, the Agents panel showed
skeleton rows plus "Native history is incomplete. Agent information may be out of date.", and the timeline then
arrived in pieces that jumped and re-laid out. GOAT 1 opened remote threads with no such wait.

## How it was measured

`scripts/remote-open-probe.py` (no host credential is printed):

- `pen <member> <thread>` dials the member the way the host does: `goat2-pen pipe --node --noise @goat2`, WebSocket
  upgrade, `mesh_hello`, first for `/mesh/cards` then for `/mesh/thread`, then `subscribe_thread` and the replay.
- `host <member> <thread>` is the UI path: the local host's `/ws` (Bearer from host.json), `subscribe_thread` with
  the remote `machine`, timed to the first thread frame and to `thread_caught_up`.

All members reach this Mac through the Pen relay (`goat2-pen ls --json`: relay pen-relay.pos090001.workers.dev, no
direct path), including mac-studio. Load average on this Mac during the runs: 16-33.

## Stage table, before (goat2 @ 3e3f34a2e10, Nightly 20261204.1), milliseconds from the start

| Stage | cc-06 | cc-10 | mac-studio | macbookpro2 |
|---|---|---|---|---|
| dial 1: `/mesh/cards` pipe ready (relay session + Noise) | 793-807 | 808 | 825 | 878 |
| dial 1: WebSocket upgrade answered | 1021-1039 | 1021 | 1111 | 1165 |
| dial 1: mesh_hello (capability check only, stream then dropped) | 1064-1077 | 1064 | 1111 | 1165 |
| dial 2: `/mesh/thread` pipe ready | 1824-1877 | 1848 | 1914 | 1967 |
| dial 2: WebSocket upgrade answered | 2048-2118 | 2096 | 2239 | 2253 |
| dial 2: mesh_hello | 2092-2162 | 2111 | 2239 | 2253 |
| first thread frame (subscribe round trip + owner store read) | 2343-2442 | 2451 | 2531 | 2554 |
| thread_caught_up (replay over the relay) | 2743-2841 | 2893 | 3163 | 3289 |
| replay size | 415 frames, 517 KB | 410, 481 KB | 645, 777 KB | 657, 860 KB |
| **UI path (local /ws): first frame** | **2332-2415** | **2311-2365** | **2401-2408** | **2497-2533** |
| **UI path (local /ws): caught up** | **2746-2817** | **2727-2768** | **3052-3078** | **3166-3203** |

A local thread with a long history caught up in 7 ms in the same kind of probe (225 frames, 242 KB).

What the numbers say:

1. Every Pen stream costs about 0.8 s before its ready line: `goat2-pen pipe` starts in under 10 ms, so this is the
   daemon opening a fresh relay session and Noise handshake per stream (pen/internal/daemon/push.go:236
   `OpenService` -> race.go `openMemberVia`). The WebSocket upgrade over it adds one relay round trip (about 0.23 s).
2. A remote thread open made two such dials in a row. The first (`/mesh/cards`) only read the capability list
   and was dropped (`remote_thread.rs` "Query the established cards endpoint first"). The same pattern was in
   remote panel streams (Files, terminal, Git: `remote_panel/stream.rs`). Each `read_page` (scroll-back, inherited
   history) paid both dials as well.
3. The subscribe itself costs one round trip plus the owner's store read (about 0.25-0.3 s), then the replay of
   400-650 single `thread_event` frames (0.5-0.9 MB) takes another 0.4-0.7 s over the relay.
4. Stages that took no measurable time: `open_machine` / `set_machine_interest` are fire-and-forget frames, and the
   forwarded subscribe does not wait for them (`ws/mod.rs` SubscribeThread spawns `remote_thread::forward` at once).
   The Agents panel is derived from the same thread view (`apps/web/src/agents/project.ts`: `loading`/`stale` until the
   view is valid), so its skeleton lasts exactly as long as the timeline's wait.

The 5-8 s in the recording is these ~2.4-3.2 s plus the extra dials the same click starts at the same moment
(remote panel streams and page reads each paid two dials) on a Mac at load 16-33.

GOAT 1 had no dial on open: each environment kept one connected lease (a long-lived WebSocket with a 5 s ping,
v1 `packages/client-runtime/src/connection/connectedLease.ts:20-34` @ origin/dev 44c43caeaa1), and every thread
subscription rode on it, so opening a remote thread cost one round trip.

## Slices

| Slice | Change | Status |
|---|---|---|
| S1 (Rust) | One dial per remote thread view, page read and panel stream: the stream's own hello carries the capability; the `/mesh/cards` probe runs only when the upgrade is refused, to keep "update that machine". `ws/peer_open.rs`. | READY dcaa086efb7 |
| S2 (Rust) | Keep a warm, hello-checked `/mesh/thread` stream per remote machine with focus/visible interest or opened in the last 10 min (cap 8), so an open costs one round trip like GOAT 1. `ws/warm_thread.rs`. terra xhigh: round 1 static no P0/P1, round 2 APPROVE; P2s fixed (timers, cap rebalance, dialer drop, resync kept for fallback, silent spare retired, early hold kept). | READY |
| S3 (TS) | Paint once at the bottom: kept lines or a skeleton until thread_caught_up, then one paint at the end. `apps/web/src/threads/settledLines.tsx`. (Closed threads already keep their lines in the client: `watchThread` resumes from the kept cursor.) | READY dcaa086efb7 |
| S4 (TS) | Ask for replay batches (`acceptBatches`, up to 128 lines a frame) and apply a batch as one store update: one re-render per batch instead of one per line (450-765 per remote open). | READY |

## After S1 (same probe, same machines, same threads)

`remote-open-probe.py pen-one` makes exactly the S1 host sequence (one `/mesh/thread` dial, its hello, subscribe),
two runs per machine:

| Stage | cc-06 | cc-10 | mac-studio | macbookpro2 |
|---|---|---|---|---|
| pipe ready | 804-820 | 826-837 | 793-837 | 823-898 |
| mesh_hello | 1085-1132 | 1101-1106 | 1074-1181 | 1131-1208 |
| **first thread frame** (before: UI path) | **1331-1411** (2332-2415) | **1335-1440** (2311-2365) | **1364-1465** (2401-2408) | **1423-1493** (2497-2533) |
| **caught up** (before: UI path) | **1770-1850** (2746-2817) | **1749-1814** (2727-2768) | **2021-2113** (3052-3078) | **2106-2186** (3166-3203) |

NOT RUN: the same numbers through a host built from this branch on this Mac (the running host is the owner's Nightly;
a second host cannot share its Pen node). The two-host test `opening_a_remote_thread_dials_its_owner_once`
(crates/goat2-host/tests/remote_thread_view.rs) holds the dial count: 2 before (red), 1 after.

## After S2 (warm stream; same probe, same threads)

`remote-open-probe.py pen-warm` dials and hello-checks the thread stream first (as the warm pool does while the
machine is shown), then times only the open:

| Stage | cc-06 | cc-10 | mac-studio | macbookpro2 |
|---|---|---|---|---|
| **first thread frame** (S1 / before) | **239-273** (1331-1411 / 2332-2415) | **242-316** (1335-1440 / 2311-2365) | **297-373** (1364-1465 / 2401-2408) | **354-358** (1423-1493 / 2497-2533) |
| **caught up** (S1 / before) | **683-702** (1770-1850 / 2746-2817) | **699-754** (1749-1814 / 2727-2768) | **1007-1084** (2021-2113 / 3052-3078) | **1036-1046** (2106-2186 / 3166-3203) |

What is left is one round trip to the owner and the replay itself (450-765 single frames, 0.56-0.91 MB over the
relay). Three two-host tests hold the warm path: an open on a shown machine works with the owner no longer dialable
(`a_machine_the_ui_shows_opens_its_threads_on_a_warm_stream`, red before S2), a spare the owner closed falls back to
a fresh stream, and a spare is not used once the device's binding changed.
