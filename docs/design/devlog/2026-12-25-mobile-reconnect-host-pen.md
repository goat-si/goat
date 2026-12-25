# Mobile reconnect on the host and Pen

## Goal

A phone that opens a thread or comes back after a network change sees that thread without waiting for the card sync. An
older dead socket of the same phone does not take a place the new one needs. An Apple account that shares no email can
join its own fleet.

## Baseline & Audit Evidence

Baseline `ca1f111808` (`origin/goat2`, 2026-12-25). Everything in this section was read from code at the baseline. It
is inferred until a test under Verification Proofs shows it.

### Why a phone shows "slow connection" while the computer does not

- A connection has one first-in, first-out queue (`crates/goat2-host-ws/src/ws/connection.rs`, the `rx.recv()` arm).
  Cards, inbox, thread replays, `page` answers and the heartbeat all use it.
- A phone also has the flow limit of `ws/flow_marks.rs`. At 128 KiB of unconfirmed bytes the writer takes nothing more.
  A phone that reconnects subscribes to cards first, so the thread it opens waits until every queued card was written
  and confirmed. This machine's own window has no such limit, which is why the computer looks fine.
- A thread of another machine waits twice. `remote_thread.rs` `deliver` calls `tx.wait_drained()` before every frame,
  and that waits for the queue shared with the cards.
- `2026-12-23-host-sn-h2h3h4.md` names the missing slice, SN-H2b, "page replies ahead of bulk frames".

### Dead sockets of the same phone

- The host never links two sockets of one phone. A dead one ends at 90 s of silence (`ping_interval` 30 s times 3), or
  when Pen closes its stream. If a write is blocked, the connection task does not look at its timer at all.
  `tcp_drain.rs` (#7346) covers only the UI port, because phones have no TCP socket of their own on the host.
- The host must not close an older socket just because a newer one arrived. A phone may overlap two sockets while it
  races routes, and two sockets that end each other would reconnect forever.
- When the host drops a dead phone's socket, the node keeps the session and its slot. It sends its FIN and waits for the
  phone's, which never comes (`stream.go` `Splice`, `splice.rs`). With a full 512 KiB window it does not even see that
  the program closed. Only the relay's 90 s idle limit ends such a session.
- The relay cannot link them either. The phone's identity is inside the Noise session, which the relay does not read.
- Only a `ping` resets the relay's 90 s idle timer, and a phone sends one every 30 s. A new node uplink replaces the old
  one at once (`relayserver.go` `authenticate`), and the direct listener pings every second. No defect found there.

### Close codes

- 4430 is the relay's monthly metered cap and nothing else (`meter.go` `admit`, `mayForward`). Open sockets do not count
  toward it, and the goat2 service channel is control traffic. A stale socket cannot cause a 4430.
- Stale sockets cause 4429 at the Pen node. A phone key has 4 slots, a path 8 and a node 12. When only the key's own 4
  are full, a confirmed handshake already closes the key's oldest session. When the path or the node is full, the phone
  is refused, even if the slot it needs is held by its own dead session.
- The key's oldest session is also closed first when it is alive and a younger one is dead.

### Apple Sign-In without an email

- A login assertion may carry `"email":""` (`pen/internal/login/login.go` `Verify`, `assertion.rs`).
- The mesh `admit` record made from it must have 1 to 254 bytes of email (`pen/internal/mesh/record.go` `checkVia`,
  `crates/goat2-pen-proto/src/mesh/record/check.rs` `check_via`). The signer leaves an empty one out, so its own check
  refuses the record: "could not sign the admit". The join fails, and so does the approval of a queued request.
- `goat2-pen-rust` is the default node and Go `goat2-pen` its fallback (`scripts/build-goat2-server-archive.sh:56`). Both
  have this defect and the same slot policy.

## Decisions

Work class C4: authentication, a protocol contract and connection handling.

### H1. Thread frames have their own queue on a phone connection

- New module `ws/lanes.rs`. A phone connection gets a second `Tx` with its own channel, byte counts, cap and drain
  signal. It carries `subscribe_thread` (local and remote), `page`, `history_backfill` and the heartbeat. Everything else
  stays on the first queue. Any other connection has one queue and behaves as before.
- The writer takes the thread queue first. When 256 KiB of thread frames went out while other frames waited, the other
  queue gets one byte for every three from then on, until the thread queue is empty. An answer behind the cards then
  waits for a bounded share, and a busy thread cannot hold back the card sync.
- The result of `send_input` uses the thread queue too, so a message sent right after a reconnect is confirmed without
  waiting for the cards. Other command results stay behind the frames queued before them.
- Separate counts keep every existing rule exact, because `burst_end` and `sent` assume first-in, first-out order. They
  also free `wait_drained` of a thread from the cards.
- Order inside one subscription does not change. `page` and thread frames share a queue and keep their order. A
  `providers` list still precedes the answer to `refresh_providers`, because both stay on the first queue.
- The flow limit is unchanged. An opened thread waits for at most what was already written (128 KiB plus one frame).
- Cost: a phone connection has two caps of 8 MiB instead of one. Bursts may pass a cap, as today (`Tx::unbounded`).

### H2. A newer socket makes the older ones prove they are alive

- New module `ws/phone_sockets.rs`, held by the phone router. It lists the open `/ws` sockets by client id and Noise key.
- When a socket has sent its hello, every older socket of the same key is challenged. Its writer sends a `ping` as soon
  as no other frame is being written, outside the queue and the flow limit. Any message from the phone within 10 s of
  that ping keeps the socket. 10 s is the phone's own pong timeout (`KEEPALIVE_PONG_TIMEOUT_MS`).
- While a frame is being written, the connection can neither ping nor read. A slow link may need a while for a large
  page, so a socket whose ping cannot be written gets 30 s from the challenge. So does a phone
  that had bytes left to read when the ping was written.
- One ping can answer several challenges, when more sockets open within the 10 s. An answer settles all of them. Time in
  which the host itself stood still does not count.
- The new socket never waits for this. Sockets that answer all stay.
- Dropping a socket ends its subscriptions, its presence, its live view holds and its thread searches (a drop guard sets
  their cancel flags). The Pen slot returns through the node rule below.

### H3. A dead spare stream does not hold up a thread of another machine

- A hub opens a peer's thread on a spare stream (`ws/warm_thread.rs`). When its path had gone away unnoticed, the open
  waited 5 s for an answer before it dialed. A phone shows a slow connection after 4 s.
- A WebSocket ping now goes out before the request. If nothing at all came back within 750 ms, the pool's next spare
  takes over. Its dial began when the first one was taken, so usually only the rest of that dial is waited for. Without
  one, a stream is dialed.
- An owner that is only slow to read the thread answers the ping, and its stream stays. The 5 s limit is unchanged.
- When the replacement ends unanswered too, one more stream is dialed before the machine is reported unreachable.

### H4. `client-ping/1`

- No change was needed. The host grants it to phones and writes `client_pong` straight to the socket, past both queues and
  the flow limit. It can still follow a frame that is being written, or a few queued ones below the limit, because the
  connection's `select!` has no fixed order.
- It counts as an answer for an older socket that was challenged (H2).

### P1. Phone slots: silent sessions make way first (Go and Rust)

- For each client session the node keeps, on a monotonic clock, when it last received any record (data, credit or FIN),
  since when it has not been reading from the program (it is sending, or the window is full), and whether the program
  closed its side.
- A session is **silent** after 45 s without a record. After 10 s without one it is already silent if the program has
  closed its side, or if the node has not read from the program for those 10 s. A session the host dropped is therefore
  silent at once, also with a full window.
- **Program closed, phone gone.** Once the program has closed its side and the phone sent no record for 30 s after that,
  the session is closed 4408 and its slot returns. The 30 s start at the later of the close and the last record, so an
  answer that took minutes is not cut. A phone that still reads returns credit at least every 64 KiB.
- **Only the key's 4 slots are full.** As today, but the longest silent session goes before the oldest one.
- **The path or the node is full.** The handshake gets one extra slot only if the key itself holds a silent registered
  session whose close frees the full cap (on the same path when the path is full). After the confirmation that session
  is closed 4409. If none is silent any more, the new session is closed 4429.
- **Settlement.** The confirmed handshake claims the session it replaces and is recorded as its heir. When that session's
  slot is released, the heir's extra slot becomes an ordinary one in the same locked step, so no other key can take the
  place in between. Without a claim, an extra slot becomes ordinary only when the ordinary slots leave room under all
  three caps. New handshakes count extra slots too.
- A stream that is quiet for 45 s and alive (a still device preview) can be chosen, but only by a new session of its own
  phone, and only when no slot is left. The contract says so.
- Unchanged: one extra slot per key, nothing closed before the confirmation, never another key's session, never a
  pairing. No frame or code is new, so old and new nodes and phones mix freely.

### P2. An account without an email is admitted as `-` (Go and Rust)

- The signer writes `"email":"-"`. The view and the dashboard's history read `-` back as no email. Existing nodes accept
  the record because it has one byte, and show `-`.
- Allowing an empty email was rejected. Older nodes would refuse the record and lose every record after it.
- The email is display text. The account match uses `accountId`, or provider and `sub`, and does not change.

### Not changed

- The relay's 90 s idle limit and the host's 90 s silence limit. A shorter one would end sockets of phones that come
  back from the background within that time and make them dial again.

## Plan

| Step | Files | Red test first |
|---|---|---|
| H1 | `ws/lanes.rs`, `connection.rs`, `connection/dispatch.rs`, `mod.rs` | a phone at the flow limit with cards queued gets the thread before the remaining cards; writer order and byte share; separate drain; the `send_input` result before the cards |
| H2 | `ws/phone_sockets.rs`, `phone.rs`, `connection.rs`, `mod.rs` | a silent older socket is dropped, an answering one stays, another phone is not touched, a blocked one gets 30 s (paused clock) |
| P1 | `phoneslots.go`, `clients.go`, `daemon.go`, `slots.rs`, `live.rs`, `serve.rs`, `admission.rs`, `CONTRACT.md` | silent before oldest; full path and full node with and without an own silent session; two keys at once; a phone that stops reading loses its slot after the program closed; a half-closed session that still gives credit stays (test clock) |
| P2 | `account.go`, `view.go`, `dashboard.go`, `ls.go`, `view.rs`, `protocol.rs`, `dashboard/state.rs`, `ls.rs`, `CONTRACT.md`, shared vector | an assertion without an email is admitted directly and after an approval, and the view shows no email |

Checks: `cargo fmt --check`; Clippy with `-D warnings` and tests for `goat2-host-ws`, `goat2-pen-proto` and
`goat2-pen-node`; `go vet ./...` and `go test ./...` in `pen/`; `check:ratchets`; `check-discipline`; `check-layers`.

#7365 also edits `connection.rs`, `dispatch.rs` and `mod.rs`. The new logic is in new modules, and no card or rollup
code is touched.

## Plan audit

Independent, Opus 5.6 at high effort.

- Round 1: FAIL with 0 P0, 1 P1, 5 P2 and 5 P3. The P1 was that dropping a dead phone's host socket did not return its
  Pen slot.
- Round 2: PASS with 0 P0, 0 P1, 3 P2 and 5 P3. The P2 findings are in the text above: the heir rule, the start of the
  30 s, and the 45 s gap.

## Code review

Independent, Opus 5.6 at high effort, by reading only.

- Round 1 on `8b3ea688af`: FAIL with 0 P0, 1 P1, 3 P2 and 7 P3. The P1 was that a healthy older socket was dropped when
  two newer ones opened within 10 s. All were fixed except one P3, which is listed under Open Gaps.
- Round 2 on `522881423b`: PASS with 0 P0, 0 P1, 0 P2 and 3 P3. One asked for this devlog update, two are listed under
  Open Gaps.
- H3 and H4, a separate review of `3a1c562bd2`: PASS with 0 P0, 0 P1, 3 P2 and 4 P3. Two P2 and two P3 were fixed in
  `a6ea9c4940`, which was not reviewed again. The others are listed under Open Gaps.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/b23f9182` | host and Pen lane | all of the above | code complete at `832cbd3f96` (2026-12-25) |

## Verification Proofs

Linux, Rust with plain cargo (this machine has no kache), Go 1.26.0. The `goat2-host-ws` and `goat2-host` rows ran on
`832cbd3f96`, as did the formatting, discipline and Clippy checks for `goat2-host-ws`. Ratchets and layers ran one
commit earlier, before a change of comments only. The Pen rows and Clippy for the Pen crates ran on `522881423b`, and
no file under `pen/` or `crates/goat2-pen-*` changed after it.

| Command | Result |
|---|---|
| `cargo test -p goat2-host-ws` | 808 passed, 0 failed, 1 ignored |
| `cargo test -p goat2-host --test remote_thread_view` | 99 passed, 0 failed |
| `cargo test -p goat2-pen-node` | 517 passed, 0 failed |
| `cargo test -p goat2-pen-cli` | 170 passed, 0 failed |
| `cargo test -p goat2-pen-proto` | 127 passed, 0 failed |
| `cargo clippy` on these four crates, `--all-targets -- -D warnings` | exit 0 |
| `cargo fmt --check` | exit 0 |
| `go vet ./...` and `go test ./...` in `pen/` | exit 0, no failure |
| `pnpm check:ratchets` | exit 0 |
| `node scripts/check-discipline.ts <merge base> HEAD` | 0 findings |
| `cargo metadata` into `scripts/check-layers.py` | 0 layer violations |

- Go must be the version `go.mod` names and first on `PATH` for the Rust tests that build Go programs, because they set
  `GOTOOLCHAIN=local`.
- **Red first.** H1 at the baseline: 132 card frames came before the opened thread. Apple at the baseline: the signer
  refused the admit. With the new slot rules switched off: the silent session stayed, a full path answered 4429, and a
  session outlived its program (Go and Rust). With the fix for the P1, the `heard` call or the byte share undone, its
  test fails.
- H3 and H4, each undone once: without the replacement the dead spare test fails, without the ping the slow owner test
  fails, without the second dial the open ends in "unreachable", and with `client_pong` in the queue its test times out.
- With a dial of 1 s on a paused clock, a thread behind a dead spare opens within 1.05 s.
- Here the linker needed `LIBRARY_PATH=/usr/lib/gcc/x86_64-linux-gnu/13` for `goat2-host` (clang looks in 14).
- **Under load.** The socket tests of `goat2-host-ws`, the phone tests of `p2h_admission` and the new Go session tests
  passed 50 of 50 runs each, with a busy loop on each of the 4 cores.
- `git merge-tree` with `origin/goat2` at `b9df27a82f` has no conflict.

NOT RUN: a real phone, Simulator or emulator over a relay, so the effect on the "slow connection" label is not measured.
NOT RUN: tests on the merge result with `b9df27a82f`, or with #7365.
NOT RUN: macOS and Windows, CI, `go test -race` on the last commit (the session tests passed it before the review fixes).
NOT RUN: a visual check of the dashboard's text for an account without an email (`node --check` only).

## Open Gaps

- When every path of a phone is full, a dead session of its own that was idle counts as silent only 45 s after its last
  record. Until then the phone is refused 4429, and the host cannot help because no newer socket connects.
- Results of `start_thread` and `resolve_request` still wait behind the cards queued before them.
- With a full window the node cannot see that the program closed, so only a new session of the same phone, or the relay's
  90 s limit, ends such a session.
- Streams of one machine share its Pen uplink. A card sync between two machines can still slow a thread stream there.
- A program that closes only its writing side and reads the last of an upload for more than 30 s loses the rest, if the
  phone sends nothing in that time. The review found no current program that does this.
- The 30 s for a blocked write in `phone_sockets.rs` do not subtract the time the host stood still. Next step: use
  `awake_for` there too.
- `stalled_ms_since` adds up stalls that overlap, so on an overloaded host a dead older socket can stay longer, as with
  the heartbeat. Next step: cap the extension.
- `warm_thread::take` runs before the 750 ms of H3. It can wait up to 10 s for a dial in flight or for a keeper that is
  blocked in its pong. The lane RECON-A2b takes this up. H3 relies on `take` starting the next dial at once.
- When several threads of one machine are opened at once, the one that got the dead spare may wait for two dials.
- A replacement that is still being dialed when the 5 s of the spare end is dropped, and the dial starts again.
- When the spare answers while its replacement is being fetched, that replacement is dropped.
