# Host CPU and memory, wave 4

## Goal
Find out whether the CPU and memory fixes of December 25-27 still hold, and give a fixed bound to what can still grow or
repeat without a limit in the host crates of this lane. Class C3 (delivery of wakes, connection lifetime).

## Baseline & Audit Evidence
Baseline `goat2` 3c6c14aea3 (2026-12-28).

Reported by the lane brief: the host of a busy mesh hub (macOS) at 105-121% CPU and 2.50 GB after 3 h 15 min.

Observed on that host, read only:
- 15.6% CPU while it was sampled. No sample of a burst exists.
- 6.34 million live small allocations and about 1.0 GB in the default malloc zone.
- 1,012 local launches and 192 launches from other machines in the dispatch ledger.
- 4,135 card files (12.7 MB), 9,896 remote cards (23.5 MB), no thread that waits for an answer.
- The thread search index holds 97,083 messages with 62.7 MB of text in 586 MB. The usage ledger holds 378,574 events in 187 MB.

Three read-only source audits (Claude Opus 5.6, high) covered `goat2-host-ws`, `-peer`, `-mesh`, `-mcp`, `-gateway`, `-core`
and `-engines`. The lane read `goat2-host-search` and measured it. Every fix of the December entries that lies in these
crates is still in place. The parts of those fixes in other crates were not checked.

Defects found, read in the code at the baseline:
1. **P1, launch watchers.** `crates/goat2-host-core/src/mcp/remote_dispatch/completion.rs:14` and `:446` keep a receiver on the
   live channel of every launched thread until the thread is deleted or detached, also after a restart. One channel
   has 1,024 slots (about 96 KiB), and the idle budget never evicts a channel with a receiver. The launches above hold
   up to 113 MiB.
2. **P1, inbox.** `crates/goat2-host-core/src/bot/decisions.rs:81` reads the whole log of a thread with an open question of a
   run, on every status change of any thread. The code called these requests old ones, but every question of a run is
   written that way (`crates/goat2-host-core/src/core/actor/engine_events.rs:367`).
3. **P1, stalled clients.** `crates/goat2-host-ws/src/ws/tcp_drain.rs:70` ends the connection of a client that stopped
   reading, on Linux only. On macOS and Windows its queue grows for as long as the socket is open.

## Decisions
1. **Watchers get the log lines alone.** `goat2-host-mcp` `launch_lines` has a channel of 32 lines for each watched thread. The
   host sends every appended line to it, also for a thread without a live channel. A watcher that fell behind reads
   the log from its position, as before.
   Found with it and fixed: when that read failed, the watcher went on without the lines and could lose a run end. It
   now tries again with the backoff of refused wakes. A log that is damaged, removed or deleted with its thread does not
   come back, so there the watcher goes on with the lines still in its channel, as before (found by the reviews).
   A launched thread that nobody views no longer counts as viewed, so its idle engine stops after the normal time and
   does not take the warm slot.
2. **The inbox reads each line once for an open request.** `goat2-host-mcp` `asked_items` keeps the item, the opening time and
   the last line read for each open request, and drops them when the thread waits for nothing or its log is rewritten.
   A new request reads the log once from the start. The last line is always read again, so a log that was replaced or
   cannot be opened is still reported (the first version did not, and two tests of the inbox feed failed). The answer
   is that of a read of the whole log, with one difference: damage inside lines that were read before is noticed by
   the next full read, not by the inbox.
3. **One guard on the connection.** The host counts the bytes the kernel takes from it. Once the buffers of the kernel are
   full, that number moves only when the client reads. Off Linux the guard of the connection now uses this number, with
   the limit Linux has (three heartbeats). Linux still asks the kernel what the client confirmed, and uses the count
   when the kernel does not say. A wait for room in each feed was rejected: it leaves out feeds of other crates and would
   delay the reply to a provider refresh.
4. **Not changed.** The outbound webhook worker retries a failed claim without a wait
   (`crates/goat2-host-gateway/src/gateway/outbound_webhooks/dispatcher.rs:619`). It needs a delivery that cannot be claimed.
   P2, see Open.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat/cab91544` | host CPU and memory lane, wave 4 | code of this entry | 62e37f7963 (2026-12-28), handed over as a git bundle, not pushed |

The reviewed code is ec8ef9edc8. 62e37f7963 merges `goat2` 0b50a9fcb8 into it, with one conflict: two imports at the same
place in `completion.rs`, both kept.

## Verification Proofs
Before and after, on Linux:

| Fix | Before | After |
|---|---|---|
| Live channels kept by 40 idle launches nobody views | 40 | 0 |
| Slots for each launch | 1,024 (about 96 KiB) | 32 (1-2 KiB, estimated from the slot layout) |
| Lines read when the inbox is computed again, one waiting question in a log of 2,003 lines | 2,003 | 1 |
| A write to a client that stopped reading, without the word of the kernel, limit 2 s | still waits after 20 s | ends with an error |

The three regression tests failed on the old production code and pass now:
`an_unviewed_launch_holds_no_live_ring_and_still_wakes_its_launcher`, `a_waiting_question_is_read_from_the_log_once`,
`a_client_that_stops_reading_ends_the_write_without_the_kernels_word`.

On 62e37f7963, with `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4` (all of it also passed on ec8ef9edc8):
- `cargo test -p goat2-host-mcp`: 622 passed. `-p goat2-host-core`: 863 passed. `-p goat2-host-ws`: 858 passed.
  `-p goat2-host-mcp-dispatch`: 947 passed.
- `cargo test -p goat2-host --test inbox_feed --test board_actor_wake --test remote_dispatch_pen2 --test
  pending_request_mcp --test inbox_approval_options --test inbox_frames --test ws_host`: 236 passed.
- `cargo clippy -p goat2-host-mcp -p goat2-host-core -p goat2-host-ws --all-targets -- -D warnings`, `cargo fmt --all --check`
  and `python3 scripts/check-layers.py --manifests`: ok.
- `node scripts/check-ratchets.ts`: ok. Production lines of `goat2-host-core` fell from 81,182 to 81,161 on the reviewed code.
  The packages it imports were linked from another checkout for the run, because this one has no `node_modules`.
- The guard tests of `tcp_drain.rs` also pass with the code for other systems, by switching its platform condition for one
  run on 2a75f3cf82. That file has not changed since.
- Independent reviews (Claude Opus 5.6, high): 0 P0 and 0 P1 in three fresh reviews and a last round on ec8ef9edc8.
  The merge commit itself was not reviewed.

NOT RUN:
- Any build or test on macOS or Windows.
- A CPU or memory measurement of a host with these changes, on the affected machine or elsewhere.
- `cargo test --workspace`, workspace Clippy, the other `goat2-host` integration tests, web, desktop and mobile suites.
- The ignored tests of the suites above.
- The comparison with GOAT 1 that the review rules ask for.
- `scripts/disk-preflight.sh` did not pass: the disk had room, but the machine has no `kache` and no OpenSSL development files.

## Open
- The guard off Linux was built and tested on Linux with the platform condition switched. Not seen on macOS or Windows:
  a real client that stops reading, a Windows computer that sleeps while a write waits, and a slow client on Windows with
  a very large frame, which Winsock may take in one piece. The harm of a wrong decision is a reconnect.
  `a_client_that_never_reads_again_loses_its_connection` (`crates/goat2-host-ws/src/ws/tests.rs`) still runs on Linux only.
- The three fixes do not explain most of the 6.34 million small allocations or the reported CPU. That needs a CPU sample
  of a burst and a heap profile from the affected host.
- P2: the webhook worker above. A run with such a delivery used about 19% of a core (debug build, Linux).
- P2: a full compaction of a 601 MB search index took 5.2 s and has a limit of 5 s, so it can fail and start again each hour.
  Merging in idle time used 0.3-0.4% of a core on the same file.
- P2: each accepted incoming webhook counts up to 50,000 remembered rows
  (`crates/goat2-host-gateway/src/gateway/store/relay_seen.rs:264`).
- P2: the dispatch ledger is rewritten as a whole on each change and never drops finished launches.
- P2, older than this change: a remote watcher that takes a question of a deleted thread first tries for 24 h to read whether
  it was answered, and sends the run end only then
  (`crates/goat2-host-core/src/mcp/remote_dispatch/completion.rs`, `deliver_remote_wake`).
- P3, older than this change: a wake the launcher refused for a passing reason is lost when the log is then found damaged.
