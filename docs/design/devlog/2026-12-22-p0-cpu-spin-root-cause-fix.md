# P0: goat2-host and goat2-pen background CPU

## Goal

goat2-host and goat2-pen use close to no CPU when nobody is working, including while some machines of the mesh are
offline for days. No repeated full copy of the card set, no unbounded redial of an offline machine, no repeated git
process for an unchanged repository, no long synchronous read on an async worker.

Work class: C4 (Raft transport pacing, Pen relay dialing, memory sync policy).

## Baseline & Audit Evidence

Code baseline: `origin/goat2` at `0d6a765007`. Live host: the macOS nightly built from `16bcaf1156`, which has the
fixes of 2026-12-21-host-cpu-autohub-livelock but none of #7033 to #7041. Store: 3,234 threads.

Method: read-only `sample` of both live processes (5 s and 10 s), symbolicated with the release symbol archive of the
exact build (same LC_UUID) and with the Go function table; the host's own `host.jsonl` and `stalls.ndjson`; then the
code at the baseline. Four independent read-only investigations, checked against the code.

Measured before:

- goat2-host: 99 min CPU in 5 h 29 min (30% average), 2.0 GiB RSS.
- goat2-pen: 37 min CPU in 5 h 29 min (11% average), about 1,070 threads, 290 MiB footprint.
- `host.jsonl` since 08:29Z: median 187 failed Raft heartbeats and 137 failed replication calls per 10 minutes;
  771 logged memory sync failures, 401 of them the "first" failure of a row.
- `event_loop` stalls up to 2,207 ms.

After an update the same Mac ran the nightly built from `d5373ad510` (has #7033 to #7037). Over 30 minutes from just after
its start the host used 60% of a core and Pen 2.5%, at a mean load of 87, with the build lanes of this work running. The
causes A1, A2 and A4 were in its samples again, and E1 and E2 were new.

The renderer used 16% of a core in one minute with a visible window and running agents. Its busy threads were mostly V8
background work (1,508 samples, against 416 on the main thread), which fits garbage collection and compiling, not a render
loop. NOT RUN: a renderer profile with script names.

The machine was busy during the samples, so sample counts are shares of the sampled threads, not CPU percentages.

### Root causes

All still present at the baseline unless noted. M = measured, C = read in code.

| # | Root cause | Where | Evidence |
|---|---|---|---|
| A1 | Every host status subscriber clones and sorts every thread card on every wake, only to learn whether the host has a used thread | `goat2-host-core/src/core/host_maintenance.rs:10`, `goat2-thread-store/src/store/read.rs:200` | M: 1,430 of 1,570 status samples; about 2,600 more waiting for the card lock |
| A2 | `thread.send` reads and decodes the sender's whole log on an async worker to check who started the run | `goat2-host-mcp-dispatch/src/core/mcp_ops/thread_send.rs:161`, same check in `goat2-host-core/src/bot/capabilities.rs:112` | M: 2,356 of 2,478 samples of one thread |
| A3 | Reading a whole log pages backward by 512 lines and decompresses the same segment from its start for every page | `goat2-host-store/src/store/lane_a.rs:187`, `goat2-thread-store/src/store/read.rs:578` | M: 2,117 samples |
| A4 | `host_status` and `fleet` clone the provider snapshots twice to read one boolean | `goat2-host-ports/src/core/git_text_context.rs:28,38` | M: 668 samples |
| A5 | More full card copies for one predicate: bot expiry (two per 5 s pass), the decision inbox, and `local_open_asks_count`, which the search wrapper does not forward | `goat2-host-core/src/bot/expiry.rs:18,65`, `bot/decisions.rs:313`, `goat2-host-search/src/search/wrapper.rs:484` | M: 84 samples; C |
| B1 | The turn diff list recomputes everything for every request, and identical requests from several viewers run side by side | `goat2-host-checkpoint/src/checkpoint/lists.rs:119,379` | M: 32 of 95 spawn samples; C: about 23 git processes per list |
| B2 | A list of one finished turn also computes restore safety, which it does not show | `checkpoint/lists.rs:270` | C: about 13 git processes |
| B3 | Files status and cold directory listings have no single flight | `goat2-host-assets/src/files/git_status.rs:122`, `files/ignore_rules.rs:205,277` | M: 55 spawn samples; C: 4 cold listings start up to 16 processes |
| B4 (not fixed here) | A peer's repository boundary check starts git for every request | `goat2-host-ports/src/ws/remote_panel/validate.rs:167` | M: 8 spawn samples |
| B5 | New-thread options start one git process per project; the workspace status asks git for the common directory | `goat2-host-ws` `peer_dispatch.rs:66`, `restore_core/marker.rs:81` | M: 58 of 137 spawn samples in the second sample |
| C1 | A peer whose Raft line is down is dialed again by every heartbeat and every replication attempt | `goat2-control/src/wire.rs:184` | M: rates above |
| C2 | The deadline of one append (2.25 s, or 225 ms on direct timings) cancels the dial it started, so a slower dial never completes | `goat2-control/src/transport/network.rs:112`, `wire.rs:196` | M: at least 1,991 heartbeat timeouts |
| C3 | The Hub leader confirms its leadership with a heartbeat to every peer on every 2 s pass, with no voter change pending | `goat2-host-bot/src/bot/auto_hub.rs:688`, `goat2-control/src/node/membership/auto.rs:35` | C: up to 0.5 heartbeats/s more per peer |
| C4 | Memory sync retries a machine that answered "Memory Sync disabled", and every reconnect counts as a person pressing Sync now, which clears the wait | `goat2-host-mesh/src/memory/sync.rs:28`, `pen_links/usage.rs:622` | M: 401 of 771 failures were a restarted row |
| C5 | A machine that is online in Pen but runs no GOAT is probed with a new stream every 15 s | `goat2-host-mesh/src/pen_links/tasks.rs:335` | C |
| C6 | openraft warns on every failed heartbeat and replication attempt; 95% of the log | `goat2-host/src/logging.rs:12` | M |
| D1 | Pen has no memory of an offline peer: each dial opens a new DNS lookup, TCP, TLS and WebSocket connection to every relay | `pen/internal/daemon/servicedial.go:176`, `pen/internal/relay/socket.go:326` | M: TLS, certificate and DNS frames; C: up to 3 full dials per request |
| D2 | Every relay dial runs the system certificate check on its own thread, with no limit on how many run at once | `pen/internal/relay/socket.go:60` | M: `SecTrustEvaluateWithError`, about 1,070 threads |
| D3 | Each token renewal replaces the uplinks, and each replaced uplink pushes the member list to every member | `pen/internal/daemon/uplink_renew.go:156`, `daemon.go:1107` | M: 14 renewals in the window; C |
| E1 | A worktree cleanup pass and the inventory resolve the folder of every thread on disk again for every worktree, on an async worker | `goat2-host-worktree/src/worktree/inventory_core.rs:208,294`, `cleanup_core.rs:380`, `goat2-host-worktree-runtime/src/worktree/cleanup_run/plan.rs:34,45,71` | M: 1,254 of 1,296 samples of one thread, on the newer nightly built from `d5373ad510` |
| E2 | Every cleanup pass measures each worktree again that it only plans to remove | `cleanup_run/mod.rs:604` | M: one thread walked folders for two whole samples (10 s and 5 s); C: the caller |

Already fixed on `goat2`: the Hub archive copy loop behind "Hub timer claim failed: Hub copy in progress" (#7033 to
#7041). It was 236 samples of the 10 s sample. The next nightly has to confirm it.

Renderer: no idle animation or render loop found in the code.

## Plan (after the audit)

| Slice | Change | Regression test (must fail at the baseline) |
|---|---|---|
| A1, A5 | `ThreadStore::any_card` and `cards_where` run a predicate on card fields under the card lock and clone only matches, in `card_seq` order. The predicate may not call the store. The search wrapper forwards both and `local_open_asks_count`. Used by `dev_import_status`, expiry and the decision inbox. | A counting store sees no full `cards()` for status, expiry and the inbox |
| A2 | `thread.send` and the remote cross-thread check read the run's facts through the existing incremental log view instead of a whole read. **Each caller keeps its own policy**: they differ today, and this change alters no verdict. Read errors refuse. | The second check of an unchanged log reads no page; a verdict table (duplicate start, duplicate input, steered input, absent run, corrupt segment, thread made again) equals the baseline |
| A3 | One store method reads a whole log forward once: snapshot of head, hot file and segments under the slot lock, then each segment decoded once | Segment opens equal the number of segments |
| A4 | Copy the instance ids out of the provider watch, drop the borrow, compute startability, borrow again to resolve. **Never resolve while borrowed**: publish takes the same locks in the other order. | No provider snapshot clone per status |
| B1 | Coalesce identical turn lists: at most one running and one queued computation per key (thread, folder, scope, run, whitespace, base, active run, latest run). **A caller joins only work that has not started reading.** Work runs detached, so a caller that leaves cancels nothing. Lists that carry undo state are never shared. No commit-keyed cache. The turn start is resolved once. | Eight identical requests run at most twice; a request after a change sees the change |
| B2 | Compute restore safety only when the request is not for one run | The safety counter stays 0 |
| B3 | The same coalescing per root for Files status and cold ignore settings | Eight concurrent calls run at most two reads |
| B5 | New-thread options and the workspace status marker stop starting git per project for facts that are in `.git` and `commondir` files, or share one read | The second request starts nothing |
| C1 | After a failed dial, append and snapshot calls to that peer answer `Unreachable` without dialing until a wait ends | 60 s of appends to a dead peer: bounded dials |
| C2 | Detached dials shared by a peer's callers, bounded at `election_min_ms` for voters and unknown peers and 8 s for learners. An append starts a second dial when the newest one is older than an append's deadline, for voters until they are silent for `leaderless_ms()` and for learners during their first 20 s. Votes and other urgent calls have a dial of their own. | A dial of 3 s with a 2.25 s deadline comes up on relay timings |
| C3 | Look at the local view for a pending or stale voter change first. An error of that look still takes the old path. | An idle leader sends no extra heartbeats in 10 passes |
| C4 | (as built: an accepted or inbound session ends the park; our own next dial then waits for the next round, at most 5 minutes, while the peer's session already syncs) A sync round says who asked, through the debounce. Only a person clears a wait, also for "sync all"; a reconnect and an inbound session may each cut an ordinary wait short once per 5 minutes. A machine that answered "disabled" is parked by `member_gen`, apart from the per-connection backoff, and tried once per hour. It leaves the park when it connects to us for memory, joins again, our setting changes, or a person asks. | 10 reconnects of a disabled machine: 1 dial |
| C5 | Backoff to 60 s for the unlinked probe, reset by an offline-to-online change, an inbound stream or a new observer | 10 minutes against a refusing machine: bounded probes |
| C6 | The transport reports each peer once as unreachable, every 5 minutes with duration and count, and once as recovered. The openraft heartbeat and replication warnings for the same failures go to debug. Errors stay. | A dead peer for 60 s gives one line |
| D1 | `service.dial` from the host remembers 4404 per relay and node after two in a row, 5 s doubling to 30 s, at most 1 s for `goat2-raft`: the two waits add up, and a larger temporary restart sweep elected in 18 of 960 runs at 2 s and in none at 1 s. A remembered relay counts as failed at once. Direct addresses are always tried. When every relay said 4404 twice in a row, the member is shown offline and counts as behind, as after a failed push; a stream that opens or its next session shows it online. | 10 dials in 3 s cause at most two upgrades per relay |
| D2 | At most 16 relay handshakes at once **per relay**, so a dead relay delays only itself. Uplinks are exempt. | A burst of 100 dials never exceeds the limit; a dead relay does not delay a healthy one |
| D3 | A renewed uplink pushes only to members whose last push failed or is older than the current record set | Renewing with everyone up to date pushes nothing; a member that missed a revoke still gets it |
| E1 | `ThreadPaths` resolves each thread folder once per pass, off the async workers. The check right before a removal still builds a fresh context and resolves again. | A scan with last-used times resolves each folder at most twice, with the same holders |
| E2 | A planned removal shows the size measured in the last ten minutes; a real removal measures again | Two reports walk a planned worktree once |

### Safety rules

Raft (C1, C2):

- Votes, PreVotes, leadership transfer and proposals always dial and never wait.
- Silence is counted from the first failure of the current streak. An answered request ends the streak, a completed dial
  does not. A new leader term starts a new streak.
- Voters, and peers whose role is unknown: no wait until the streak is longer than `leaderless_ms()`, then at most
  `election_min_ms`. The election a silent peer can cause is then already due. During a joint change both voter sets count.
- Learners never campaign: at most `election_min_ms` during the first 20 s, so adding a machine again stays inside its
  20 s limit, then at most 15 s.
- The wait ends at once on an inbound Raft stream, a Pen offline-to-online change, a membership or route change. Each
  reset has an epoch, so an older dial that fails late sets no new wait. An online change must not close open lines.
- Local refusals (not attached, no route, not authorized) set no wait.
- A refused call returns `Unreachable`. It reports no progress, so it can never extend the leader's quorum lease.

Pen (D1 to D3):

- The memory grants nothing. Membership is checked first and the Noise handshake runs on every session.
- Only a 4404 before the second handshake message counts. Joins, invites, account sessions, rendezvous and member
  pushes neither read nor write the memory.
- Cleared by an inbound session, an uplink that comes up, a wake or network change, and changes of relay list, token or
  member view. A dial that started before a reset cannot write. Expiry uses wall-clock time, because the monotonic
  clock can stop during sleep.
- The system resolver stays, because split DNS (VPN, MagicDNS) needs it.

## Decisions

- One pull request with separate commits for store, git, mesh and Pen, so the release gate has one head to test.
- The peer repository boundary check (B4) keeps starting git each time. The audit found three ways a cache could let a
  peer pass the boundary, for 8 of 95 spawn samples.
- No TLS session cache. Since Go 1.25.7 a resumed session on macOS verifies the certificate chain again, so it would not
  remove the cost.
- openraft stays at 0.10.1 before the freeze. 0.10.2 logs one warning per failure streak but also changes how a
  heartbeat that hangs is handled. Its maintainers leave heartbeats unpaced on purpose and put the dial limit in the
  application's network layer (openraft #2539, #2549), which is C1.

## Audit

External research (public sources): openraft 0.10.2, etcd 3.7.5, TiKV 8.5.8, hashicorp/raft 1.8.0, Go 1.26/1.27, tokio 1.55.
etcd, TiKV and hashicorp/raft all bound reconnects and rely on PreVote; hashicorp/raft caps the heartbeat wait at half the
heartbeat timeout.

Two independent plan audits (claude-opus-5-6, high, read-only), both GO-WITH-FIXES:

- Store and git: 3 P0 (a provider lock order inversion, two escalation checks that were taken for one, the boundary
  cache), 6 P1 (stale answers and cancellation in shared work, a cache key that never repeats). All are in the plan above.
- Raft, memory sync and Pen: 0 P0, 12 P1 (the 8 s dial for voters, what counts as silence, the 60 s learner wait, the
  missing online signal, one-sided parking, the meanings of 4404, the member push that repairs missed revokes). All are in
  the plan above.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/p0-cpu-spin-raft-pen-memory-sync` | A to D | see the pull request |

## Verification Proofs

Each regression test failed first, on the baseline or with the fixed code removed. Counts come from test seams, mock
networks and virtual time.

Raft, a machine that is off (relay timings):

| Measure | Before | After |
|---|---|---|
| Dials per minute, voter refuses / hangs | 35 / 29 | 15 / 7 |
| Dials per minute, learner refuses / hangs | 34 / 30 | 4 / 2 |
| 10 minutes with one voter and two learners off, dials to each | 298, 347, 297 | 74, 47, 31 |
| Heartbeats of an idle leader in 20 s with 10 Hub passes | 51 | 21 |
| Log lines per minute for a dead machine | 57 | 1 |

- In that 10 minute run (3 voters, 3 learners) the term does not change, the leader keeps its lease and writes commit.
- Relay restart sweep, 12 heartbeat phases with writes active: no election up to 6.5 s (relay) and 2.2 s (direct), with
  the gate off and on. Past that both elect about equally often (relay 7 s: 5 against 6 of 144; direct 2.8 s: 43 against 39).
- With a stand-in for Pen's offline memory in front of the dialer, a larger temporary sweep (four restarts, 240 runs each)
  gave 18 elections in 960 runs with a 2 s hold and 0 in 960 with the 1 s hold that ships, gate off and on. The committed
  test runs a smaller sweep with the gate on and the 1 s hold. A machine that returns unannounced is reached after 2 s (voter) or 12 to 15 s (learner); an announced one after
  0.2 s. A learner that is back 8.5 to 12 s into its 20 s admission is admitted after 10.6 to 14.6 s.

Memory sync and probe:

| Dials | Before | After |
|---|---|---|
| Sync off on the other machine, 10 reconnects and 50 writes | 41 | 1 |
| A failing machine that flaps 60 times in 10 minutes | 120 | 8 |
| 30 minutes with a healthy, a sync-off, an offline and a flapping machine | 125, 121, 0, 120 | 125, 1, 0, 16 |
| Online without GOAT, 10 minutes observed | 40 | 12 |

All 60 writes of the 30 minute run reach the healthy machine.

Pen:

| Measure | Before | After |
|---|---|---|
| 10 dials in 3 s to an offline member, upgrades per relay | 10 | 2 |
| Relay handshakes at once in a burst of 100 dials | 100 | 16 |
| Pushes when two uplinks are renewed and 3 members are current | 6 | 0 |

git processes:

| Case | Before | After |
|---|---|---|
| Turn list of a finished run | 17 | 3 |
| Eight identical turn lists at once | 136 | 3 |
| Eight Files status calls at once | 24 | 6 |
| Four cold listings at once | 16 | 4 |
| Second new-thread options request, two projects | 2 | 0 |

Store and status:

| Measure | Before | After |
|---|---|---|
| CPU per host status, a real host process with 3,201 threads | 6.62 ms | 0.19 ms |
| Idle CPU of that host with five windows open | 0.37% | 0.13% |
| Who started the run, log of 30,303 lines | 403 to 587 ms | first call 150 to 191 ms, then under 0.1 ms |
| Lines read on an async worker by one `thread.send` | 3,003 | 0 |
| Segment opens for one whole read of 6 segments | 16 | 6 |
| Reads of one thread folder in a cleanup scan of 6 worktrees | 12 | at most 2 |

The two host rows compare the shipped nightly built from `d5373ad510` with a release build of this branch, on copies of the
same seeded store in a scratch data home, without a mesh.

Not a fair claim: a CPU figure for the whole host in daily use. That needs the next nightly on the same Mac.

### Reviews

One red team per lane (claude-opus-5-6, high, read-only), a second round for every lane but store, then one new reviewer
for the whole branch. Blocking findings, all fixed with a failing test first:

- Pen: a renewal over a silently dead uplink could miss a revoke.
- git: a viewer's queued read could cost a turn its checkpoint.
- Memory sync: a machine that had turned sync on again could stay parked when one round failed.

The review of the whole branch passed with 0 P0 and 0 P1. Its four small findings in the code were fixed before the merge.

The flaky test `a_run_stopped_after_editing_files_keeps_its_turn_diff` (failed about half of its runs on the baseline) is
fixed too: its fake engine ended the turn by itself.

### Test runs

- Every changed crate except `goat2-host`, on the merged branch before the last small fixes, macOS: 7,013 passed, 29
  failed. The same 29 fail on the baseline on this Mac: 26 need a screen helper that does not start here, and three are
  `a_run_stopped_after_editing_files_keeps_its_turn_diff`, `force_stop_answers_when_the_engine_never_stops` and
  `scheduled_cleanup_snapshots_removes_restores_and_expires_managed_bare_repo_worktree`.
- Pen: `go test ./...` has one failure, `TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure`, also on the baseline.
- The results of CI on Linux are in the pull request.

NOT RUN: a live mesh, real sleep and wake, a real older version on the other side, Windows, a renderer profile with script
names, the full `goat2-host` integration suite on macOS.

## Open Gaps

1. (P2) Relay race losers finish their handshake. Cancelling after the upgrade would reach the node as an aborted handshake.
2. (P2) Host status is computed once per subscriber. It is cheap now, but one shared task would be cheaper.
3. (P2) On macOS a change of the watched folder set makes every Files subscriber read all its open folders again.
4. (P2) The peer boundary check starts one git process per request.
5. (P2) The Hub's board wake pass reads a card and a board summary per remote child every 5 s.
6. (P2) The Rust Pen (`GOAT_PEN_IMPL=rust`, opt-in) has the same missing offline memory.
7. (P2) `thread.send` still reads the sender's whole log once per call for `scheduled_ancestry`, now off the async workers and
   in one pass.
8. (P2) A run facts view that was read before a log line was damaged keeps its answer. This also holds for the approval
   gates, which already worked this way for sealed segments. New lines are always read.
9. (P2) A failed push is repeated at the next renewal of a node that holds the record. If no such node ever renews, the
   next sync delivers it. A retry a few minutes after the failure would close this.
10. (P2) The Raft gate and Pen's memory are tested together only through a stand-in for Pen's memory.
11. (P3) A member whose uplink drops for a second or two can be shown offline until its uplink is back. Raft keeps dialing and
   card links stay; it costs one extra memory sync round.
12. (P3) Go never ends idle threads, so a running Pen keeps its thread count until it restarts.
