# goat2_fleet_scale_100: every working machine visible at 100 machines

Owner request 2026-12-05: "if 100 machines are working at once, all 100 must be visible; audit every such rule and fix".
Lane thread thr_67ad00ee14b343a7a6e01aa0f8a4c6ee (cc-15). Base: origin/goat2 6fb7f175bb. GOAT 1 reference: v1 origin/dev 905c3e48af9.

**Target.** A person on desktop (apps/web in apps/desktop) or phone (apps/mobile) sees every thread that is running or waiting
on any machine of a 100-machine fleet, and every thread a visible thread launched on another machine, with no silent drop.
Idle history may be paged or lazy, but it must say so and stay reachable.

**Design rule for fixes.** Caps exist for resource safety. Replace "drop beyond N" with priority (machines with running or
waiting threads, or holding children of visible threads, first; then recently active; then idle) plus a visible way to
reach the rest. Budgets scale with fleet size inside a stated memory/socket bound.

## How a remote running thread reaches a screen today

1. Each host keeps one Pen 2 card link per remote machine it *wants*. Wanted = a UI connection holds Focus/Visible interest
   (web: an open turn card `apps/web/src/v1/seam/state/turnThreadCardPlace.ts:93`, Machines settings
   `apps/web/src/settings/MachinesSettingsPage.tsx:165,717`; the coordinator keeps every other machine at Summary,
   `apps/web/src/host/machineInterest.ts:30-35,52`), the two most recently opened machines per connection, or a host hold
   (`crates/goat2-host-core/src/mcp/remote_dispatch.rs:388,448` holds a machine a thread here dispatched to). `reconcile_links_locked` admits at most
   `max_active_links` = 8 of them, Focus first, then most recent activity (`crates/goat2-host-mesh/src/pen_links.rs:3100-3130`).
2. A linked machine's cards enter `RemoteCards` (`crates/goat2-mesh/src/remote.rs`), which feeds `subscribe_cards
   {includeRemote:true}` (`apps/web/src/host/client.ts:840`) and the phone's entry-host shell. An unlinked machine is
   detached: its cards are reset out of every subscription (`remote.rs:258-277`, `RemoteEvent::Left`).
3. Unlinked machines are still probed every 15 s (`pen_links.rs:72`, 4 at a time `:3998`) for `host_status`, so the
   Fleet snapshot keeps per-machine counts (`FleetMachineWork { running, attention }`, `pen_links.rs:2898-2965`).

So today a running or waiting thread on a machine nobody holds is a number on the Fleet screen, never a row: at 23 or at
100 machines, every machine outside the ≤ 8 linked ones shows no thread rows in the sidebar, the inbox or the phone list.
GOAT 1 had no such gate: its web shell subscribes every enabled environment (v1 `apps/web/src/state/shell.ts:58,82`),
its inbox reads every connected environment (v1 `packages/client-runtime/src/state/decisionInbox.ts:384,439`) and its phone
shell walks every enabled environment (v1 `apps/mobile/src/state/shell.ts:41-49`). The design PRD (goat2-design
`prd-src/mesh.md` R5, 40b90f7) caps lines at 8 on desktop but also says lines "where my work runs are never cut"; the
admission code has no work input at all.

## Cap table

Loss columns assume each machine has at least one running or waiting thread. "Hides" = hides running/waiting work.

### Host (Rust)

| id | file:line | value | what it bounds | loses at 23 | loses at 100 | GOAT 1 | verdict | hides |
|---|---|---|---|---|---|---|---|---|
| H1 | crates/goat2-host-mesh/src/pen_links.rs:78, :3100-3130 | 8 active links, ranked Focus > Visible > recent activity; candidates only with UI/host interest | which remote machines' cards reach any client | rows of every unheld machine (≥ 15) | rows of every unheld machine (≥ 92) | none: every enabled environment subscribed (v1 apps/web/src/state/shell.ts:58) | **replace with priority**: machines with running/attention > 0 (probe counts) or holding children of visible threads are wanted automatically and admitted first; budget max(8, working machines), hard bound 128 links | **yes** |
| H2 | pen_links.rs:81, :3203-3300 | 120 s idle: detaches card links no client wants; closes pooled mux streams of non-Focus machines | link and stream lifetime | nothing for wanted (Focus/Visible) card links, which are exempt (:3222-3246); a Visible machine's mux stream reopens on next use (latency only) | same | none | OK once F1 makes working machines wanted (then they are exempt like Visible ones) | no |
| H3 | crates/goat2-host-mesh/src/pen_links.rs:72, :4303 (for_each_concurrent(4)); crates/goat2-host-mesh/src/remote_links.rs:56 (DialGate::default, 4 slots) | unlinked probe every 15 s, 4 at a time through the 4-slot dial gate, 3 s timeout | how soon a machine that starts work gets its link (F1 reads these statuses) | about 15 s plus a sweep of 23 x RTT / 4 | measured (virtual time, 300 ms dials): linked 8.4-13.8 s after work starts, bound one interval plus one sweep = 22.6 s; each hung peer (Pen up, GOAT down) costs up to 3 s of one slot per sweep | v1 per-environment sockets, no probe | OK at 100 healthy machines (test at_100_machines_a_machine_that_starts_work_is_linked_within_one_interval_plus_one_sweep); raising it needs the 4-slot gate raised, an owner decision (PRD perf.md #14 invariant 3, "at most 4 remotes at once") | delays, never hides |
| H4 | pen_links.rs:75 | 2 most recently opened machines per UI connection | opened pins | nothing (a Focus hold still applies) | same | n/a | OK | no |
| H5 | crates/goat2-mesh/src/cards.rs:27; crates/goat2-host-mesh/src/remote_links.rs:30 | 2,000 (mesh default) / 5,000 (host) hot cards per machine, kept by latest activity (cards.rs:140-149) | cards kept per linked machine | nothing below 5,000 cards on one machine | same | none | **replace with priority**: running/needs-you cards never evicted before idle ones (LANDED 2eadb4d0d7) | only past 5,000 cards on one machine |
| H6 | cards.rs:30 | 64 pinned cards per machine | explicitly opened remote threads | nothing | nothing | n/a | OK | no |
| H7 | crates/goat2-mesh/src/remote.rs:28; crates/goat2-contracts/src/subscribe.rs:202 | 256 machines per hub / cursor (1,024 opt-in remote.rs:32) | machines a subscription can carry | nothing | nothing | n/a | OK at 100 | no |
| H8 | crates/goat2-contracts/src/push.rs:42, :44 | 256 known remotes, 256 open cards per push sub | push folding | nothing | nothing | n/a | OK | no |
| H9 | crates/goat2-host-ws/src/ws/locate_thread.rs:20, :195-215, :224-251 | after local cards, cached results and known owners are taken out, at most 16 remaining machines are probed, 4 at a time, 3 s each, 8 s total; > 32 remaining candidates refused `too_many_machines` | opening a thread link whose card is not relayed (launched child on an unlinked machine, pasted link) | 7+ machines never asked and reported "unreachable"; with slow dials fewer than 16 answer in 8 s | a remote thread that is neither local, cached nor held fails with `too_many_machines` | v1 resolves the environment from the link itself (unverified) | **replace with priority**: ask machines with work first, with concurrency that scales, inside the deadline; report the unasked count, never refuse | **yes** (a launched child on an unlinked machine cannot be opened) |
| H10 | crates/goat2-host-core/src/mcp/host_status.rs:29, :202-206; duplicate crates/goat2-host-core/src/core/mcp_ops.rs:8335-8338 | 32 remote hosts per `host.status` fan-out, `omittedHosts` counted | agents' view of the fleet (placement, "which host is free") | nothing | 68 hosts invisible to agents, chosen by node-id order | v1 compacts entries by byte budget instead of dropping hosts (v1 apps/server/src/mcp/hostStatusBudget.ts:16-44) | **replace with priority**: working/attention and placement candidates first, compact summary entries for the rest | agents only |
| H11 | crates/goat2-contracts/src/thread_search.rs:26; crates/goat2-host-search/src/search/federated.rs:498, :811; apps/web/src/v1/seam/goat2/palette/search.ts:431 | 32 hosts per targeted Retry and in the unavailable list; the default search asks every bound peer (crates/goat2-host-mesh/src/search/pen_peer.rs:81-99) | Retry of failed hosts | nothing | a Retry names at most 32 failed hosts at a time | v1 searched per connected environment (unverified) | OK (default search reaches all 100; Retry pages by 32) | no |
| H12 | crates/goat2-fleet/src/work.rs:12, :141; crates/goat2-contracts/src/machine.rs:478 | 32 agents per machine in the breakdown; totals kept | per-agent split in Fleet | nothing | nothing (totals stay) | n/a | OK | no |
| H13 | crates/goat2-host-peer/src/peer.rs:110 | 4 subscriptions per peer stream | per-link subscriptions | nothing | nothing | n/a | OK (per link, not per fleet) | no |
| H14 | crates/goat2-host-ws/src/ws/remote_settings.rs:36 | 16 remote settings panels per UI connection | open remote settings | nothing | nothing in normal use | n/a | OK | no |
| H15 | crates/goat2-host-ws/src/ws/warm_thread.rs:24 | 8 warm remote thread slots | pre-dialed remote thread opens | slower first open past 8 | same | n/a | OK (latency only) | no |
| H16 | crates/goat2-mesh/src/connect.rs:49-59, :91; crates/goat2-host-mesh/src/remote_links.rs:56 | 4 dial slots, fixed: `slots_for_mesh_size` / `DialGate::for_mesh_size` (4..32) exist but nothing calls them; RemoteLinks uses DialGate::default | concurrent link dials and probes | nothing | 96 work links at 100 machines open 4 at a time (seconds, not hidden); probe sweeps as H3 | v1 establishment gate, 4 at a time (establishmentGate.ts) | OK (v1 parity, PRD invariant 3); scaling it is an owner decision, see H3 | no |
| H17 | crates/goat2-contracts/src/phone.rs:13 | 8 paired phones per host | phones, not machines | nothing | nothing | n/a | OK (the "phone keeps 8 machines" note is H1, not this) | no |

### Desktop (apps/web)

| id | file:line | value | what it bounds | loses at 23 | loses at 100 | GOAT 1 | verdict | hides |
|---|---|---|---|---|---|---|---|---|
| W1 | apps/web/src/host/machineInterest.ts:30-35, :52 | only explicit UI holds raise interest; hidden window drops all to Summary | input to H1 | see H1 | see H1 | v1 subscribed every environment | **replace with priority** on the host (H1); the web keeps holds for focus only | **yes** (through H1) |
| W2 | apps/web/src/inbox/InboxBridge.tsx:22-26, :47-59, :16, :63-64; apps/web/src/v1/seam/goat2/inbox/feed.ts:93-110 | remote waiting cards excluded; local waiting cards watched oldest first up to 200, and the feed lists only watched threads | Inbox rows and their requests | every remote waiting thread missing from the Inbox (the sidebar shows it while its machine is linked) | same, and the 201st+ local waiting thread vanishes from the Inbox with no row or count | v1 inbox reads every connected environment and counts shell-only threads when a feed is missing (v1 packages/client-runtime/src/state/decisionInbox.ts:384-407) and unlisted approvals (:463-466) | **replace with priority**: every waiting card, local or remote, gets a card-level row and counts; details load for the watched ones (local first, bounded), the rest open the thread | **yes** |
| W3 | apps/web/src/v1/seam/goat2/sidebar/ThreadSidebarVirtualList.tsx:18, :22-23, :209-211; ThreadSidebarList.tsx:450, :956 | below 200 sidebar rows (plain DOM): Priority shows 50, "Show N more" adds 50, the header shows the full count; at 200+ rows the virtual list renders every Priority row | Priority rows | nothing | with 51-199 rows: rows past 50 behind a counted "Show N more" (needs-you rank 0 sorts first); with 200+ rows: nothing | v1 lists all priority rows | OK (visible more with count in plain mode; all rows when virtualized) | no (visible) |
| W4 | apps/web/src/v1/packages/client-runtime/src/state/launchFold.ts:59 | 5 children per expanded launch group, needs-you and routed child exempt; group line counts all | children under a launcher | children 6+ behind "+N more", counted in the group line | same | same (v1 packages/client-runtime/src/state/launchFold.ts:59) | OK (v1 parity, counted) | no (visible) |
| W5 | apps/web/src/host/client.ts:201, :1451-1469 | 200 cards in the startup cache; bot/pinned/needs-you first, running not preferred | first paint before the host answers | running cards past 200 missing until the live answer | same | n/a | **replace with priority** (low): running cards join the preferred set | only before connect |
| W6 | apps/web/src/host/client.ts:203 | 8 cached thread logs | reopen speed | nothing | nothing | n/a | OK | no |
| W7 | apps/web/src/v1/packages/client-runtime/src/state/fleetLayout.ts:7 | 40 machines in the Fleet graph, rest in a "+N" node | Fleet graph only | nothing | 60 machines folded into "+60" | same (v1 packages/client-runtime/src/state/fleetLayout.ts:7, :220) | OK (v1 parity; Machines list shows all) | no |
| W8 | apps/web/src/threads/remoteReadSync.ts:12 | 4 remote read marks in flight | read state sync | slower | slower | n/a | OK | no |
| W9 | apps/web/src/desktop/trayMenuFeed.ts:218 | 20 recent threads in the tray | tray menu | nothing | nothing | n/a | OK | no |
| W10 | apps/web/src/notifications/coordinator.ts:323 | 3 titles then "and N more" | grouped banner | nothing | nothing | n/a | OK | no |
| W11 | apps/web/src/v1/seam/goat2/updates/UpdateEverythingDialog.tsx:230, :718 | no count cap; out-of-reach machines listed | update dialog | nothing | nothing | n/a | OK | no |

### Phone (apps/mobile, client runtime)

| id | file:line | value | what it bounds | loses at 23 | loses at 100 | GOAT 1 | verdict | hides |
|---|---|---|---|---|---|---|---|---|
| M1 | apps/mobile/src/state/steadyShells.ts:29, :235-266; apps/mobile/src/state/shell.ts:615; apps/mobile/src/features/fleet/useFleetMachines.ts:298-315, :349-372 | 3 live machine shells (focused, pinned, recent, first enabled); fleet entries keep identity and connectivity only (status.work dropped) and counts come from the 3 live indexes plus the cache | live thread lists and per-machine counts | 20 machines show cached (stale or empty) lists and stale counts | 97 machines | none: v1 loads every enabled environment's shell cache (v1 apps/mobile/src/state/shell.ts:41-49; live subscriptions per environment unverified) | **replace with priority**: running/waiting rows of every machine come through the entry host's relayed cards (one-hop; bounded by F1, not by phone sockets); counts come from FleetMachineWork with a cached/age mark; the 3 live slots stay for full thread views, filled by work after the focused one | **yes** |
| M2 | apps/mobile/src/state/shell.ts:397; apps/mobile/src/persistence/hot-shell-store.ts:5 | first 30 enabled machines in the startup snapshot | cold-start rows and counts | nothing | 70 machines absent at cold start, by catalog order | v1 cache loop covers all (v1 shell.ts:41-49) | **replace with priority**: focused, live and busy machines first (LANDED a431f966dc5); idle ones past 30 return with the first live answer (cold-start exception) | **yes** (cold start) |
| M3 | apps/mobile/src/persistence/hot-shell-store.ts:6, :247-254 | 50 cards, status priority then recency | cold-start cards (frame 0 until the entry host answers, apps/mobile/src/state/threads.ts:255) | waiting/running past 50 | at least 50 active cards absent at cold start | n/a | OK as a cold-start exception: waiting and running cards sort first and every row comes back with the first live answer | cold start only |
| M4 | hot-shell-store.ts:4 | 256 KiB snapshot, halves cards then machines | cold-start size | rarely | possible | n/a | OK as a cold-start exception (same as M3; machines are kept busy-first since a431f966dc5) | cold start only |
| M5 | apps/mobile/src/connection/mobile-socket-governor.ts:19 | 2 sockets (one-hop on) | phone sockets; remote machines come through the entry host (H1) | see H1 | see H1 | v1 one socket per environment | OK (H1 carries the fleet) | through H1 |
| M6 | apps/mobile/src/features/fleet/fleetModel.ts:20-21 | 5 pinned, 5 recent | switcher shortcuts | nothing | nothing (full list stays) | n/a | OK | no |
| M7 | packages/v1/client-runtime/src/goat2/fleetInterest.ts:137 (before a431f966dc5) | the phone held "visible" only the first 8 remote fleet members by node id | which machines the entry host links for the phone (H1) | busy machines past the 8th: no rows on the phone | 92 machines | v1 subscribed every environment | **replace with priority**: every busy machine held visible (cap 128), idle fill to 8 | **yes** |

## Fix order (what hides active work first)

| slice | rows | owner | kind | state |
|---|---|---|---|---|
| F1 work-driven link admission and no idle eviction of working machines | H1, H2, W1, M1 (rows via the entry host, apps/mobile shell includeRemote, packages/v1/client-runtime/src/goat2/shellMethod.ts:954) | this lane, stacked on goat2_p0_remote_dispatch_visible (it owns the child pool; agreed in its thread) | Rust mesh, full review APPROVE | LANDED 155b03d55ef (train 31a, with the P0 dispatch slices and the starts-later e2e tests) |
| F2 locate at 100 machines | H9 | this lane | Rust host-ws, review APPROVE | LANDED 69adfcd9e7 |
| F3 every waiting thread in the desktop Inbox | W2 | this lane | TS, light check APPROVE | LANDED 1924bfed795 (test follow-up 0f195bbe8c8) |
| F4 phone: visible holds and cold start by work, counts from FleetMachineWork | M1, M2, M7 | this lane (handed over by goat2_mobile_dispatched_threads_vis) | TS, light checks APPROVE | LANDED a431f966dc5, 77afa5318bd |
| F5 host.status fan-out by priority, every host listed, byte budget at the MCP edge | H10 | this lane | Rust host-core/ports/mcp, review 2 rounds, both P1 rounds fixed | LANDED 371096d004 |
| F6 desktop cache prefers running (W5, LANDED 77afa5318bd); card eviction by work (H5, only past 5,000 cards on one machine), usage.status fleet rollup (crates/goat2-host-core/src/core/mcp_ops.rs:8307, 32 hosts, omittedHosts reported) | W5, H5 | this lane | mixed, low | W5 LANDED 77afa5318bd; H5 LANDED 2eadb4d0d7 (running/waiting cards never give way to newer idle ones); usage.status rollup later |
| F7 probe latency at 100 machines (test only, 4-slot gate kept by owner decision) and the two-host pen_links tests moved out of the goat2-host facade (crates/goat2-host/tests/pen_links_two_hosts.rs, goat2-host-src-lines ratchet 17529 -> 14730) | H3, H16 | this lane | test-only, light check APPROVE | LANDED 0e791dcf8ae (probes), 1f83df65ffa (test move), train 35 |

Each slice: a red-first test with 100 synthetic machines (fake mesh / fake hosts) and a before/after number, recorded
below.

## Measured at 100 synthetic machines

| slice | test | before | after |
|---|---|---|---|
| F1 links | pen_links_tests.rs every_working_machine_of_a_100_machine_fleet_is_linked_and_idle_ones_are_not | 60 working machines, 0 linked (only the 8 shown) | 68 links (8 shown + 60 working), reconcile 1.3 ms; all 100 working: 100 links within 8 + 96; at most 112 card links + 112 mux streams; a machine that starts work later is linked within the next probes and its running card reaches the desktop (two-host pen_links integration tests, red with the pool off) |
| F2 locate | remote_thread_view.rs locate_in_a_slow_fleet_of_100_still_reaches_the_last_ranked_owner | refused (too_many_machines) | owner found in 3.9 s at 300 ms per dial (7 ms loopback) |
| F3 inbox | InboxBridge.test.tsx 205 local + 100 remote waiting | 200 listed, 105 missing | 305 counted / listed; first render 13.8 ms (before 14.9 ms) |
| F4 phone | fleetInterest.test.ts 12 busy machines past the 8th | 8 idle machines held | the 12 busy ones held; counts 0 -> host counts |
| F5 host.status | host_status/outbound tests | 32 queried, 68 dropped | 32 queried + 68 listed; 97,397 B -> 30,941 B at 32 KiB, 7,979 B at 8 KiB |
| F5b host.status tiers (R4-FLEET-H10) | host_status_budget_tests.rs, host_status_tests.rs | 8 KiB: 0 of 100 hosts with name/free disk/load; 300 hosts overflow to generic truncation | answer ranked (local, placement pick or work first); 8 KiB: top 24 with name, work, free disk, load, all 100 listed; 32 KiB: top 4 detail, all with free disk and load; 300 hosts: 157 kept + omittedHosts 143 |
| F7 probes | pen_links_tests.rs at_100_machines_a_machine_that_starts_work_is_linked_within_one_interval_plus_one_sweep (virtual time, 300 ms dials, 15 s probe, 4 slots) | not measured | linked 8.4-13.8 s after its work starts; bound one interval plus one sweep = 22.6 s |

## NOT RUN

No run on a real 100-machine fleet: every number above is from synthetic fleets in unit and loopback integration tests (fake mesh, fake hosts, an in-process two-host Pen transport). No real-Pen load test of 112 links. GOAT 1 rows marked (unverified) were not traced to a line. Covered since 155b03d55ef: the probe and the work wake link a working machine without a direct reconcile call and its running card reaches a desktop subscriber. Fix-forward: locate reports no count of unasked machines (needs a contract field).

