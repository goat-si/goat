# Lane goat2_ts_p4_fleet_surface (Part 4 R-E and R-G, TS side)

GOAT-managed worktree on the cloud Linux lane VM `cursor` (4 cores). TS only: Rust and contracts pieces go to Desk A
as READY work orders. GOAT 1 reference: `~/Developer/goat` at `916b5ccc1b2`.

## Q17 delivery

The four Q3 work orders were implemented on the host and checked against GOAT 1 at `916b5ccc1b2`.

| Work order | Delivered behavior | Verification |
|---|---|---|
| 1. Mesh-30 WebSocket tickets | The fake host uses the production ticket store and mint route. The browser exchanges its bearer credential for a one-use ticket at boot, after a dropped connection and after an epoch change. | The pre-fix preflight returned 404. On `185ebebbdc3e` the Chromium spec exited 0, opened three ticketed sockets, resumed the dropped connection by cursor and restored all 10,000 cards. The aggregate performance result was 30/35. GOAT 1's ticket exchange and upgrade checks are in `apps/server/src/auth/EnvironmentAuth.ts:866-881,900-943`. |
| 2. Per-machine switch | `set_machine_enabled` persists the host's outbound connection setting for a bound device before publishing `MachineStatus.enabled`. Switching off cancels queued and live outbound links. The binding, inbound authorization and work already running remotely survive. | The missing field failed round-trip before the fix. Tests cover restart, failed persistence, idempotence, queued and active dials, and local/unknown/phone denial. Linux and macOS passed the live two-host switch test. Browser switching off/on sent real commands. Off survived refresh. GOAT 1 uses a per-environment lock and persists before connecting/disconnecting in `packages/client-runtime/src/connection/registry.ts:1055-1105`. |
| 3. Rolling relay traffic | `FleetSnapshot.relay` reports locally counted DATA in both directions with current bound peers. It excludes direct traffic and exposes decimal warning thresholds of 5 GB per device and 30 GB combined. Fleet and Machines warn at equality. Work and links continue. | A real host subscription received 42 bytes for a bound peer. Separate Pen tests sent DATA through direct and relay paths, checked both directions and expiry. Chromium showed the 5 GB and 30 GB warnings for an away peer and the combined total. GOAT 1 sums both directions and compares at equality in `apps/server/src/hub/HubLinkTraffic.ts:78-79,99-103,124-129`. Its defaults are in `packages/contracts/src/hubSettings.ts:58-78`. |
| 4. Link phase and Retry now | Supported remote rows expose `status.link` with the actual phase, a safe reason and the chosen retry deadline in Unix milliseconds. `retry_machine` wakes the current backoff or enqueues a bounded probe for an idle peer. | A real host and Chromium observed a refused connection, displayed its scheduled retry time, and redialed **2,985 ms before** that deadline after a click. The link recovered. The peer was a private Pen fixture. GOAT 1 schedules the deadline and signals retry in `packages/client-runtime/src/connection/supervisor.ts:1337-1342,1386-1389`; its UI renders the time and action in `apps/web/src/components/settings/ConnectionEnvironmentsSection.tsx:290-293,440-480`. |

**Measurement limits.** Pen keeps 96 in-memory 15-minute buckets and at most 512 member/path pairs. Pipe reports are best effort and arrive about every two minutes or when the pipe closes. Older Pen daemons and failed reads produce no reading. The total covers this host's bound peers. Traffic solely between two other hosts is outside that total. GOAT 1 has configurable warning settings. Q17 exposes the default thresholds. The mesh-30 renderer still exceeded five budgets in the last single-machine run, including 1,899.7 ms to render the epoch reset and 8.94% hidden CPU. The cross-machine tests used isolated fixtures.

### Delivery record

| Work order | Host | Web |
|---|---|---|
| 1. Mesh-30 tickets | LANDED `2000569d50d`. The macOS post-merge ticket handshake and replay test passed | Playwright ticket assertions travel with the fixture |
| 2. Machine switch | LANDED `360bd7fc294`, Linux gate passed. Both persistence and the two-host command passed on macOS after landing | Controls LANDED `ed69cd567aa` |
| 3. Relay usage | LANDED `34252d8ac43`, including the normal Fleet subscription, accepted service accounting and old-Pen handling. The Fleet subscription and failed-read tests passed on macOS after landing | Warnings LANDED `08d07f533b3` |
| 4. Retry | LANDED `704bfa0c405`, including the explicit retry-ladder reset and probe cleanup on identity cancellation or worker replacement | Controls LANDED `ed69cd567aa`. The macOS host tests verified retry recovery and stale sweep cleanup after landing |

The retry fix-forward passed 162 mesh and 129 host-mesh tests, 28 two-host, 5 Rust seam and 20 paired-phone tests, plus Clippy with warnings denied. Its final web seam run had one unrelated failure from the shared Slack runtime constructing a desktop-only frame. The base fix landed as `f28b4e846c`, where all four web seam tests passed. Fleet and Machines controls passed a 30-peer Chromium layout test covering horizontal scrolling, header alignment and access to the full reconnect details by keyboard. The last UI test fix also checks that commands remain available to the legitimate holder of a disputed device identity.

## R-E: Fleet screen against GOAT 1's Fleet view

Audit of GOAT 1 `apps/web/src/components/fleet/*`, `state/fleet*` and the Connections section the Fleet page embeds
(`FleetPage.tsx:242-263`, `ConnectionEnvironmentsSection.tsx`) against `apps/web/src/v1/seam/goat2/fleet/*` and what
goat2-host sends in `FleetSnapshot`.

| Item | GOAT 1 @ 916b5ccc1b2 | GOAT 2 before | Verdict |
|---|---|---|---|
| Relay / direct path | "via Pen" under a machine reached through Pen (`fleet.ts:572-573`, `fleetMachineDescription.ts:63`); route words "direct" / "relay" (`HubLinkLines.tsx:14-26`) | host sends `MachineStatus.path` for every connected remote (`goat2-host-mesh/src/pen_links.rs` fleet machines), the screen dropped it (`fleetAdapter.ts` subtitle null, table Relay column bytes only) | FIXED, LANDED `a21087e203d`: Machines table column **Connection** shows Direct / Relay for an answering machine; relay bytes, when the host reports them, show beside the path, and also for a machine that is away (the day's count is still true); the graph shows "via relay" under a relayed machine |
| Sort | busy machines first, idle after (`FleetPage.tsx:87-95`, `fleetLayout.ts:120-124`); no sort chooser | host order (this machine, then remotes by node id) | FIXED, LANDED `a21087e203d`: busy first, then idle; inside each group this machine, then by name. Choice recorded: GOAT 1 keeps the order machines were added, which GOAT 2 has no record of, so name order stands in |
| Filters | select a machine to show only its threads (`FleetPage.tsx:82-87`); no search or status filter | machine selection, plus search and All / Online / Offline / Attention above 12 machines | MATCHES (selection); GOAT 2's search and status filter are extra for large fleets, kept |
| Per-machine switch on / off | `Switch` per saved machine, "Switch off {environment}" / "Switch on {environment}", errors "Could not switch backend on/off" (`ConnectionEnvironmentsSection.tsx:538-552, 1217-1232`) | no switch; `goat_off` is an observed state ("Switched off"), cordon / drain are admission controls | Q17 work order 2 delivered the persisted switch (see the delivery record above) |
| Relay usage | per-machine relay warning "over {threshold} through the relay in 24 h" and "Children sent {sent} through the Pen relay in 24 h (warning at {threshold}). Nothing is stopped." (`HubLinkLines.tsx:38-43`, `FleetHubSummary.tsx:161-174`) | table and strip read optional `relayBytesToday` / `relay` (`fleetControlMeta.ts:172-198`), never sent: always "—" | Q17 work order 3 delivered counted 24 h traffic and both warnings (see the delivery record above) |
| Attach / reattach state | per-machine connecting / reconnecting / degraded / unreachable / offline / stopped / attention (`fleetConnection.ts:36-101`), "Reconnecting: <reason>" (`ConnectionEnvironmentsSection.tsx:227-231`), backoff `retryAt` and Retry now (`:290-293, 440-480`) | per-machine online / goat_off / offline / update_needed / blocked; "Reconnecting…" only for this client's own feed | Q17 work order 4 delivered link phase, deadline, reason and Retry now (see the delivery record above) |

## R-G: mesh-30 on this host

`scripts/mesh-30.sh --work ~/.cache/goat2/scratch/goat2_ts_p4_fleet_surface/mesh30` (fake host, phase 1), goat2
`cf70b53da8` + this lane's spec fixes, Linux VM `cursor`, 4 cores, headless Chromium, no GPU.

1. **As found, the harness measured nothing.** Run 1: 0 of 6 phases, the app never connected (0 connections). Since
   `8568d0312f` the web client asks `/auth/ws-ticket` before opening the socket (`apps/web/src/host/transport.ts`);
   the fake host serves only `/ws` with no CORS on that port (`crates/goat2-parity/src/mesh30/server.rs:263-265`), the
   browser fails the preflight, and the client retries the ticket forever. Run 2 (with the TS fallback below): the app
   connected and got all 10,000 cards, then waited 120 s for `cards_committed`: the spec clicks `[title="Threads"]`,
   and the rail's Threads button is now named by `aria-label`, so the thread list never rendered (the app opens on
   Bot home).
2. **TS fixes (LANDED `a686a2f7728`, `apps/web/e2e/mesh-30.spec.ts`):** a ticket request that cannot reach the host is answered 404
   in the page, which is how the client treats an older host without tickets (it then connects with `?token=`); a
   host that answers is left alone, so the shim does nothing once the fake host serves the route. The Threads click
   takes `button[aria-label="Threads"]` or the old title.
3. **Result after the fixes: FAIL, 25 of 35 gates.** Every host-side and wire gate passes (no re-subscription in
   hidden / return / focus / overflow; drop resumes by cursor with no `cards_reset`; overflow caught up in place from
   the delivered cursor, 2,641 cards in one push; epoch reset with all 10,000 cards; workload 500 cards/s in 16 ms
   batches). The renderer fails its budgets:

   | gate | budget | run A (goat2 `cf70b53da8` + fixes) | run B (goat2 `a686a2f7728` + `wsTicketFallbacks`) |
   |---|---|---|---|
   | hidden streaming CPU (renderer + browser) | <= 5% | 9.90% (renderer 8.35%, browser 1.55%; fake host 2.91%) | 5.12% (renderer 3.89%, browser 1.23%; fake host 2.87%) |
   | long tasks >= 50 ms, return / focus / drop / overflow / epoch | 0 | 31 / 48 / 51 / 40 / 59 (longest 146-184 ms) | 32 / 52 / 52 / 40 / 59 (longest 120-194 ms) |
   | first interaction, return / focus | <= 16 ms | 78.8 / 100.3 ms | 75.4 / 90.5 ms |
   | first task, return / focus | <= 16 ms | 0.5 / 224.5 ms | pass / 209.7 ms |
   | 10,000-card reset render (epoch) | <= 50 ms | 3,548.9 ms | 3,928.8 ms |
   | notification re-evaluation (drop) | <= 16 ms | 8.7 ms (pass) | pass |

   Both runs: 25 of 35 gates. The hidden CPU gate is noisy on this VM (the same build gave 9.90% and 5.12%); run B
   used the ticket fallback 3 times (boot, drop, epoch connects).

4. **Original Rust finding (subsequently implemented in Q17 work order 1):** the fake host should answer `POST /auth/ws-ticket` (with CORS for
   `Authorization`) and accept `/ws?ticket=` as goat2-host does, so the gate measures the client's real connect path;
   the spec's fallback can go then.

5. **Where the renderer time goes** (CPU profile of the `return` window, `MESH30_PROFILE_RETURN`, production build): React
   rendering is 80% of the window. About half of it is the thread sidebar rebuilding from every card on each visible
   tick: `sidebarPartitionCache.ts:54` walks all 10,000 cards into `cardShell` and the partition is recomputed (around
   `:143-315`); the notification `notify` path is about 10%. The hidden window is 89% idle; its work is the card watchers
   that run while hidden by design (dock badge and notifications, `HostClient.watchCards`, about 3%), React (about 2%)
   and GC (about 3%). Not fixed in this lane: making the sidebar take only the changed cards per tick is a renderer perf
   change of its own (the sidebar's 100 ms coalescing is lane F's design, PROVENANCE `ThreadSidebarList.tsx`), and this
   4-core VM without a GPU is the slowest machine the gate has run on (no earlier full run is recorded in `docs/`).

## Choices made without an owner decision

- The Rust and contracts pieces went to Desk A as READY work orders without a branch, because this lane stays out of
  `crates/`; the coordinator queued them as one Rust lane (Q17, 2026-12-05).
- Machine order inside the busy and idle groups: this machine, then by name (GOAT 1 keeps the order machines were
  added, `FleetPage.tsx:87-95`; GOAT 2 has no record of it).
- Relay bytes stay visible for a machine that is away (light check P2 on `cbd27d454de` asked for a dash): they are the
  day's count the host reported, still true while the link is down; only the path needs a live link.
- At the end of Q3 the mesh-30 ticket fallback stayed in the spec until the fake host could answer `/auth/ws-ticket` (work order 1); the spec
  writes how often it was used as `wsTicketFallbacks` in its JSON and says so in the Playwright log (light check P2 on
  `d8e35f8382e`).
