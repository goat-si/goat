# Bot redesign lane ledger

Every landing below is a squash on `origin/goat2`, checked with
`git merge-base --is-ancestor <sha> origin/goat2` on 2026-12-05 (tip `33a79e23426`).

## Landed on `origin/goat2`

### Waves 1-4 (21 slices)

| Lane | Slice | Landing |
| --- | --- | --- |
| W1-Web | S2a | `a9f8fda6dcb` |
| W1-Mobile | S2b | `5c9ef430bcd` |
| W1-Core | S1a | `6dffd59b94c` |
| W1-Contracts | S1b | `71f195dccdf`, with Slack caller follow-up `dc6512d4f57` |
| W2-Settings-Mobile | S2f | `ab50b64a3e8` |
| W2-Settings-Web | S2e | `3ddbe45c8cb` |
| W2-Mobile-1Hop | S2d | `56330825851` |
| W2-UI-Web | S2c (web) | `a976d25cc44` |
| W2-UI-Mobile | S2c (mobile) | `0650c927b03` |
| W2-Pool-1 + W2-Pool-2 | S1c-1 + S1c-2 | `cc7cb84d1a1` (one squash, behind `GOAT2_POOL=1`) |
| W3-Chat | S2g | `f145c5d2890`, with P2 fix-forward `bc757aeeec5` |
| W3-Chat-Mobile | S2h | `c9a26f3f7d9` |
| W3-Routines | S3a | `c6627f2ea24` |
| W3-Channels | S4a | `d9ae9e905a2` (Slack three-layer E2E) |
| W3-Watchdog-Work | S3b | `357d3c2ee71` (behind `GOAT2_BOT_WATCHDOG=1`) |
| W4-Mobile-Settings-Polish | S2j | `73d05d53533` |
| W4-Home-Panel | S2i | `9e02a33ad54` |
| Remote TurnThreadCards | — | `d22aaf04cd9` (a turn's card for a thread on another machine shows that machine's live card) |
| P0 fleet flake | — | `78c412598e2` (`Host::shutdown` joins aborted Slack runtime tasks, no `Err(Locked)` on reopen) |

### Watchdog blockers

| Lane | Landing | Notes |
| --- | --- | --- |
| W3b-Watchdog-Blockers | `81c7169a358` | All 3 pre-activation blockers resolved (see Feature switches). `GOAT2_BOT_WATCHDOG=1` stays default off until the post-merge macOS and Linux runs confirm them. Remote `task.create` is not admitted yet. |

### Wave 5 (4 slices)

| Lane | Slice | Landing |
| --- | --- | --- |
| W5-Web-Sidebar-Inspector | S5a | `b6c0e721123` |
| W5-Mobile-Parity-Connect | S5b | `0a4fb9a94ce` |
| W5-Offline-Model-Safety | S5c-C1a | `4ab0e0e870d` (no silent downgrade in `bot/models.rs`) |
| W5-Offline-Model-Safety | S5c-C2 | `b0ab225c817` (web and mobile offline/model-safety UI, capability-gated on `host_status.botModelPolicy`) |

### P0 and mobile/web polish landed alongside Wave 5 (7 slices)

| Change | Landing |
| --- | --- |
| P0 mobile `BotsTabScreen` D3: Now strip, Bot activity list and duplicate Needs you removed | `a1836ee6cf1` |
| P0 mobile and web dispatched threads stay visible (TS-only) | `d819cf4999e` |
| P0 web remote subagent inline row shows the provider SVG instead of `"UN"` | `6a4b745eebd` |
| P0 base-red fix: `LiveVisualWebView.tsx` compiles under React Compiler again | `4a10edf6a6e` |
| Mobile GOAT Bot composer matches the coding-thread composer; header `"goat"` avatar no longer clipped | `caa5d4e6963` |
| P0 mobile GOAT Bot `channel.ingest`, `channel.listTasks` and Home ready state on a GOAT 2 host | `68fbd252306` |
| P0 web per-bot routine ownership and `boundThreadId` scoping | `9645478616e` |

### Neon, Grok UX, fast reply and iOS fixes after Wave 5 (9 slices)

| Change | Landing |
| --- | --- |
| P0 mobile GOAT Bot on GOAT 2: each sent message shows once, the provider/model chip is back on a connected host, composer with +, model chip, mic and neutral Send | `74d3902b961` |
| Neon web bot chrome: monochrome SVG icons and neutral chips for Sidebar, Connect Hub and Inspector (Home, Library) | `f7d20d33f61` |
| Neon web bot chat: monochrome SVG chips, Dot-style empty state, execution micro-chips | `1c96ae9a9a4` |
| Neon mobile: SVG chips, Dot-style seeded empty state, Home, Library and Bots tab polish, `74d3902b961` P2 fixes | `ae4e47a06b5` |
| Grok UX mobile: one-row pill composer, bare bouncing-dot live status footer, Read receipt, deduped `user.notified` multi-bubble, collapsible long bubbles | `d4d4df7fb45` |
| Mobile `goat-thread://v1/<id>` links to a thread on another machine open it there | `0ceb61cc7fb` |
| Grok UX web: `user.notified` multi-bubble projection and dedup, bare live status footer, long-bubble fold, Read receipt (9 locales) | `aa84793a675` |
| Rust fast reply (redesign 4.1): fast-tier quick-reply hint on live unbriefed sessions (model untouched), mailbox order interrupt > person > `child.reported` > routines, one ack plus up to 3 result bubbles per message | `68a31b1f786` |
| P0 iOS: the bot pill composer uses the coding composer's native `GoatComposerEditor`, so the placeholder and caret no longer bounce; dictation keeps the keyboard; Return follows Settings > Keyboard | `ed48093548c` |

## Queued at Desk A (1 slice)

| Lane | Slice | Branch and head | Desk | Landing notes |
| --- | --- | --- | --- | --- |
| W5-Offline-Model-Safety | S5c-C1b | `goat2_w5_offline_model_safety_c1b @ ea47ed2b0fc` | A (`READY`) | Behind `GOAT2_BOT_OFFLINE_MODEL_POLICY=1`, default off. Cross-provider one-reply overrides fail closed, drivers do not report `actualExecution.model` (it stays `unknown`), and `worker_only_model` needs Pool worker catalogs. See Feature switches. |

## Next (P1)

### Front-end and worker model split (deferred to P1)

A bot would answer the person on a fast front-end model and run its work on a worker model
(proposed setting `worker_default_model_selection`), with the fast tier at low reasoning effort
(proposed `fast_tier_low_reasoning`). This is deferred to P1 on purpose: the model choice in the
bot UX is being simplified first, and a second model picker would undo that. Until then each bot
runs one model; the 4.1 fast-tier quick-reply hint (`68a31b1f786`) changes how the bot answers
first, never which model answers.

## Feature switches — fix before default on

All blockers below must be resolved before enabling the corresponding switch by default.

### `GOAT2_BOT_WATCHDOG` (default on since Wave 6)

W6-Watchdog-Default-On (`goat2_w6_watchdog_default_on`) turns the switch on by
default. `HostOptions::bot_watchdog` (`crates/goat2-host-core/src/core/mod.rs`)
reads `GOAT2_BOT_WATCHDOG` once when the host starts. The watchdog is on when the
variable is unset or has any other value; only `0`, `false`, `off` or `no` (any
case) turns it off. That is the kill switch: with it off, a bot's delegation skips
the work ledger and no supervisor runs (`watchdog::switch_on`, `watchdog::start`).

The line references in blockers 1-3 describe the S3b slice as it was queued
(landed as `357d3c2ee71`). W3b-Watchdog-Blockers (`81c7169a358`) resolved all
three for local children, and Wave 6 closes the remote gap (item 4). Post-merge
watch: one macOS and one Linux run of `goat2-host-core` and `goat2-host` with the
variable unset.

Default on also turns on the P7 stall notice to the person (`64f9025ecf`,
`host_status.botStallAlerts`, now read from `HostOptions::bot_watchdog`). Its
open P2s from that lane (Slack-origin stalls, a stale-notice race) are live
from now on.

1. Resolved. In `crates/goat2-host-core/src/bot/watchdog.rs:438-443`, `report_seen`
   checks only `!f.running_child_ids.contains(&card.id)` for registered
   `task.create` children (`card.parent.is_some()`). Match
   `ChildReported.child_run_id` for each pending run.
   Now `report_seen` searches the parent's log for the `child.reported` line of
   exactly that run (`watchdog::is_child_report_of`).
2. Resolved. In `crates/goat2-host-core/src/bot/watchdog.rs:821-830`, `catch_up`
   judges only `fresh.last()` when `card.active_run_id.is_none()`. Judge
   each earlier unreported run in a card-stream gap, including runs that
   ended before a now-active run. Bound each judgment by the next run's start.
   Now every run of the gap that the person did not stop is judged, and each
   unreported one gets its own ended entry.
3. Resolved for local children. Wire `work_ledger::admit` into the production `task.create` path in
   `crates/goat2-host-core/src/core/mcp_ops.rs`. Use durable request IDs and
   hold capacity when the outcome is unknown, as in GOAT 1's `ChannelChildWork.ts`.
   Now a bot's local `task.create` / `thread.start` goes through
   `work_ledger::admit_child_start` (keyed by `clientRequestId`). Still open: a
   `task.create` on another machine is not admitted, because its worker has no
   local card for the supervisor to free its lane. Admitting remote work needs
   end tracking from the remote report first.
4. Resolved (Wave 6). A bot's `task.create` on another machine goes through
   `work_ledger::admit_remote_start`, with the same answers as local work
   (JOINED_NOTE, STOPPED_AGAIN, fan-out pause). Joined answers name the host.
   The first version also limited a bot to 4 lanes and queued the rest. That limit
   is gone since 2026-12-28 (`docs/design/devlog/2026-12-28-bot-lane-limit-removed.md`):
   a lane only tracks work. The entry is marked remote (`WorkEntry.remote`) and
   records the correlation id of each launch frame before the frame leaves. If
   that write fails, the frame does not leave. No recorded correlation is ever
   dropped: once 8 frames of one piece of work are unanswered, further frames
   are refused until a report settles it. Admission, the count of calls under
   way and the write all happen under one lock of the ledger. Its lane is
   settled this way:
   - Nothing sent (refused before dialing, handshake failed, call cancelled): the
     lane is freed at once. Calls of one request that run at the same time are
     counted, and only the last one frees the lane.
   - The peer refused the frame: the lane is freed at once, unless an earlier frame
     of the same request may still have started the work.
   - The frame was sent and the answer was lost: the lane stays held (outcome
     unknown). A later call for the same work joins it. It never takes the lane
     over, so the 15-minute "lost start" reclaim applies only when nothing was
     sent and no call still holds the start.
   - A keyed retry of a request whose result already reached this host (a
     durable receipt, `WorkLedger::remote_settled`) takes no lane: the peer
     answers it from its record. Any other replay holds its lane until a report
     or the silence bound, because an answer alone never proves the work ended.
   - A report from the peer, checked against the correlation and the peer
     (`remote_dispatch::handle_deliver_origin_report` →
     `work_ledger::remote_reported`): `completed` or `failed` frees the lane.
     This covers the worker's own `origin.report` and the
     report the peer sends at each run end. `progress` and `needs_input` restart
     the silence clock.
   - No report for `remote_silence_ms` (default 4 h, `DEFAULT_REMOTE_SILENCE_MS`,
     kept in the stored `WorkConfig`): `watchdog::scan` frees the lane and
     wakes the bot once with `REMOTE_SILENT`. The alert tells the
     bot to check the worker with `thread.status` and the host. A released remote
     piece the bot never started is freed after the same bound.

   A remote worker has no card on this machine. So it never gets a STALLED alert,
   reconcile never treats it as a deleted thread, and a local worker with the same
   title never takes its lane. Known limits:
   - A run the bot starts later on the same remote worker (`thread.send` with
     `host`) is not admitted.
   - A peer that stays offline holds one lane for at most the silence bound. A
     worker whose peer reported `needs_input` waits on a person: its lane is held
     for `remote_wait_ms` (default 72 h, `DEFAULT_REMOTE_WAIT_MS`) instead, until
     the work's result (`RemoteWatch.waiting_on_person`, Wave 6 review R1 P1). A
     later progress report does not end the wait, because the peer sends no
     "answered" report and progress may come while the question is still open
     (review R2). After the waiting bound the lane is freed as the dead-peer
     valve, and the REMOTE_SILENT notice says the worker may still be waiting
     and to check it before starting the same work again. Follow-up: a peer
     "request resolved" report would let the host end the wait exactly.
   - `thread.launch` on another machine is not admitted (the same as local
     `thread.launch`).

   Tests: `work_ledger_tests.rs` (remote_work_holds_its_lane_until_its_peers_result,
   a_remote_launch_that_never_started_frees_its_lane_at_once,
   silent_remote_work_gives_its_lane_back_after_the_silence_bound,
   the_watchdog_is_on_unless_explicitly_turned_off,
   a_remote_lane_is_settled_by_the_launch_and_then_by_the_peers_reports) and the
   two-host loopback `crates/goat2-host/tests/remote_dispatch_pen2/bot_remote_lanes.rs`.
5. Resolved (Wave 6). A worker waiting on a person is never reported stalled
   (Akeru's `SilenceWatchdog` pattern). While the worker has an open approval,
   question, decision, secret, sign-in or handoff request, `watchdog::scan`
   holds its 20-minute stall clock. The answer restarts the clock at the moment
   it is given (`WorkLedger::sync_asks`). Before this, an answer that came after
   more than 20 minutes raised a false `no_progress` stall on the next tick,
   unless a new card version happened to arrive first. An ask still unanswered
   after 30 minutes is escalated as before (`OrphanedAsk`). Test:
   `a_worker_waiting_on_a_person_past_20_minutes_is_not_stalled_but_a_silent_one_is`.
   A worker whose card shows open asks but whose fold cannot be read is marked
   `asks_unread` and is not reported stalled until a read settles its asks; a read
   failure is never taken as the answer. Remote workers: see item 4 (`needs_input`
   holds the lane on the waiting bound).

### `GOAT2_BOT_PROPOSALS` (default on since Wave 6)

`HostOptions::bot_proposals_enabled` reads `GOAT2_BOT_PROPOSALS` once when the
host starts (`bot::proposals::switch_on`). Unset or any other value means on;
`0`, `false`, `off` or `no` is the kill switch, the same reading as
`GOAT2_BOT_WATCHDOG`.

Before default on, the accept could strand a proposal. `resolve` saves the
proposal as accepted before it creates the bot, so a crash or a failed write
between the two left the proposal accepted with no bot. A retry then answered
"accepted bot not found", dismiss was refused and the list hid the proposal.
Now the accepting write also sets a durable `creating` mark on the entry, and
the mark is cleared once the bot is saved. Either of two paths finishes a
marked entry: the next accept, or any sweep (the expiry tick, list or
propose). Both create the bot under its fixed id, which reuses an existing bot
or thread card, so a retry never makes a duplicate. A bot deleted after a
finished accept stays deleted. Tests (`crates/goat2-host/tests/bot_runtime.rs`):
`stranded_accepted_proposal_is_finished_by_a_fresh_accept`,
`stranded_accepted_proposal_is_finished_after_restart_without_a_retry`,
`deleted_accepted_proposal_bot_is_not_recreated`.

If the write that clears the mark fails after the bot was made, the mark stays
set. Deleting the bot first clears the mark under the proposals lock
(`proposals::forget_creation`, called by `delete_bot`), and the delete is
refused if that write fails, so a later sweep never makes a deleted bot again
(`a_deleted_proposal_bot_is_not_recreated_from_a_mark_left_set`).

Known limit: a store written before the mark existed can hold an accept stranded
by an earlier crash. On disk it looks the same as an accepted proposal whose bot
the person deleted (deletion keeps the thread card), so it is left as it is.
Only hosts that ran with `GOAT2_BOT_PROPOSALS=1` before Wave 6 can have one.

### `GOAT2_POOL` (default on since 2026-12-12; `GOAT2_POOL=0` turns it off)

Real desktop and service hosts start an automatic one-voter record by default.
The first contact with a linked desktop needs the verified Pen founder. It
selects the most recently used main or member conversation across the
eligible computers. A late upgrade can contribute newer history. The
original conversations stay on disk. A manual record retains its configured
membership. Fake and injected engine hosts stay isolated. Set
`GOAT2_CONTROL_PLANE` to `0`, `false` or `off` to disable the record.
`GOAT2_POOL` still independently controls the Pool.

`host_status.poolOwner` names the applied roster, generation and readiness.
`poolMain` is present only for a remote owner. Automatic Hub changes wait
for a verified complete replica, committed ownership and a fresh lease.
A two-computer learner cannot take over while its sole voter is offline.
The historical bounded stand-in protocol below applies to manual records.
See [the design](../design/2026-12-14-fleet-control-plane-auto-hub.md)
and [verification log](../design/devlog/2026-12-14-fleet-control-plane-auto-hub.md).

S1c-1 and S1c-2 landed as `cc7cb84d1a1`. Of its two blockers, the first is
done and the second remains:

1. Done (W6 C4, `goat2_w6_pool_c4_brain_fence`). Every MCP tool whose registry
   `effect` is not `read` (86 tools today, `code.run` and `surface.call`
   excepted because each inner call comes back through the router) passes one
   chokepoint in the MCP router, `McpHost::brain_fence`, before any
   authorization, key reservation or effect. A new write tool is fenced
   without its own call; `every_non_read_tool_of_a_bot_asks_the_brain_fence_before_it_runs`
   (`crates/goat2-host-mcp/src/mcp/tests.rs`) walks the whole registry with
   each tool's example. The gate covers the main bot's session thread and its
   channel conversations (`pool_brain::main_bot_of`). A permit that is still
   good under the held fence is reused, so the router's gate and
   `Host::fence` of one call cost one quorum check. `remote_dispatch` agent
   writes (launch, send, stop, interrupt, organize, cancel, resend, decision answer,
   report; a reply wait is a read) carry
   `PeerRpcRequest.brainFence` `{botId, machine, fence}`. They are sent
   only to peers advertising `remote_dispatch.brain_fence/1`; an older peer
   gets `brain_fence_unsupported` and nothing is sent. An agent write on a
   stream that skipped the stamp is refused unsent (`unfenced_dispatch`).
   The receiver re-checks a presented fence with `check_brain_fence` before
   anything runs. The fence must name the Pen-proved sender
   (`brain_fence_mismatch`) and be its live lease with the margin to spare
   (`brain_fenced`). A receiver with the Pool off cannot check it, so it
   refuses (`brain_unverified`). A request without a fence, from any thread
   other than the Pool's main bot, runs as before. Consequence: with the Pool
   on, the main bot dispatches only to machines of its own Pool.
   The router asks at a call's entry and again right before its handler
   (after authorization and key reservation; the refusal releases the key),
   then runs the handler inside the absolute end of the confirmed permit
   (both clocks; `goat2_engine_api::brain_deadline`). The effect sites check
   it right before they act, inside the services that wait: the terminal
   service (input, clear, close, start), worktree removal (session stop,
   prune, the folder move; each item of a cleanup sweep) and
   `workspace.write`; `Host::fence` takers check again at their fence; a
   main-bot `screen.run` cell refuses every input after it, however late the
   cell started. Thread writes carry it into the thread's actor
   (`Msg::Fenced`): a write taken after it is refused `brain_fenced`, and input,
   stop and interrupt check it again right before they commit. Terminal frames
   carry it to the socket writer, which never starts one after it (the send
   reports the refusal; a frame whose own write began before it and ended after
   it is reported as an unknown outcome). Stop and interrupt check it again
   after their fence wait. The receiver runs a fenced request inside the deadline of its
   own confirmation (carried into a keyed launch's spawned task) and checks it
   before the thread is created, the input queued, the stop, interrupt,
   decision answer or report wake. A quorum answer that arrives after its
   permit ended confirms nothing. Still open: an effect that keeps running on
   its own after it started under a valid permit (a clone, an SSH host prep, a
   terminal frame already being written) is not called back when the permit
   ends; the record grants no other machine the brain until the lease lapses
   and the taker has waited one more ttl. Threads the main bot launched are
   separate workers and are not gated.
2. Replicate the main bot's conversation and memory for live stand-in
   replies (Step 4): host side in review (Lane B2,
   `goat2_pool-standin-replication`). The brain holder pushes a bounded, fenced
   replica (`pool_replica_push`, `pool.replica/1`) to every desktop; the desktop
   that takes the brain answers with the `pool-standin` bot seeded from it
   (`bot/pool_sync.rs`). See
   `docs/design/devlog/2026-12-10-pool-standin-replication.md`. Still open: the
   UI callers for `PoolPrimarySet` and `failover_notice` (Lane B3).
3. Done (Lane B, `goat2_multidesktop-bot-pool-sync`). A desktop that lost the
   main claim is told where the main bot lives (`host_status.poolMain`,
   `bot/pool_view.rs`), and its Bot home opens that machine's main bot
   conversation as its main row (`apps/web/src/bot-home/poolMainBot.ts`). See
   `docs/design/devlog/2026-12-10-multidesktop-bot-pool-sync.md`.

### `GOAT2_BOT_OFFLINE_MODEL_POLICY=1` (default off)

S5c-C1b (`crates/goat2-host-core/src/bot/model_policy.rs`; contracts in
`crates/goat2-contracts/src/model_policy.rs`), queued at Desk A as
`goat2_w5_offline_model_safety_c1b @ ea47ed2b0fc`. On, the host checks a reply's model
before the send, runs `BotProfile.approvedFallbacks` and `send_input.modelOverride`
for one reply, refuses unsupported options on explicit picks, records
`run.accepted.actualExecution` and advertises `host_status.botModelPolicy` and
`bot_model_policy/1`. Off, a `modelOverride` is refused (never ignored). The C1a
no-silent-downgrade rules (`4ab0e0e870d`) hold either way.

1. Done. S5c-C2 (web and mobile) landed as `b0ab225c817`: the override picker
   with consent, approved fallbacks with consent, the single-cause refusal CTA
   from `ModelUnavailable` (`CommandError.details`, `run.finished.modelUnavailable`)
   and `actualExecution`, all shown only when the host advertises
   `host_status.botModelPolicy`.
2. A reply on another provider (consented fallback or one-reply override) is
   refused as `cross_provider_unsupported`: the actor runs one engine session
   per thread. Running one turn on another provider's session needs its own
   actor slice; it must pass the same memory send gate and Pool brain fence.
3. No driver reports the model or options it ran, so `actualExecution.model`
   and `options` are `unknown`. Add a driver confirmation (Codex, Claude, ACP)
   before the UI presents them as facts.
4. `worker_only_model` needs per-worker provider catalogs in the Pool record;
   without them the host reports `model_unavailable`.
5. Provider checks run at start, on a settings change, a sign-in and a refresh;
   there is no periodic re-check, so "stale" means an unreadable `checkedAt`.
   A bot turn before the first provider list (right after start) is refused as
   `unknown`.
