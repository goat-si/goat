# Lane goat2_ts_p4_fleet_surface (Part 4 R-E and R-G, TS side)

GOAT-managed worktree on the cloud Linux lane VM `cursor` (4 cores). TS only: Rust and contracts pieces go to Desk A
as READY work orders. GOAT 1 reference: `~/Developer/goat` at `916b5ccc1b2`.

## R-E: Fleet screen against GOAT 1's Fleet view

Audit of GOAT 1 `apps/web/src/components/fleet/*`, `state/fleet*` and the Connections section the Fleet page embeds
(`FleetPage.tsx:242-263`, `ConnectionEnvironmentsSection.tsx`) against `apps/web/src/v1/seam/goat2/fleet/*` and what
goat2-host sends in `FleetSnapshot`.

| Item | GOAT 1 @ 916b5ccc1b2 | GOAT 2 before | Verdict |
|---|---|---|---|
| Relay / direct path | "via Pen" under a machine reached through Pen (`fleet.ts:572-573`, `fleetMachineDescription.ts:63`); route words "direct" / "relay" (`HubLinkLines.tsx:14-26`) | host sends `MachineStatus.path` for every connected remote (`goat2-host-mesh/src/pen_links.rs` fleet machines), the screen dropped it (`fleetAdapter.ts` subtitle null, table Relay column bytes only) | FIXED (TS slice 1): Machines table column **Connection** shows Direct / Relay (+ relay bytes when reported), the graph shows "via relay" under a relayed machine |
| Sort | busy machines first, idle after (`FleetPage.tsx:87-95`, `fleetLayout.ts:120-124`); no sort chooser | host order (this machine, then remotes by node id) | FIXED (TS slice 1): busy first, then idle; inside each group this machine, then by name. Choice recorded: GOAT 1 keeps the order machines were added, which GOAT 2 has no record of, so name order stands in |
| Filters | select a machine to show only its threads (`FleetPage.tsx:82-87`); no search or status filter | machine selection, plus search and All / Online / Offline / Attention above 12 machines | MATCHES (selection); GOAT 2's search and status filter are extra for large fleets, kept |
| Per-machine switch on / off | `Switch` per saved machine, "Switch off {environment}" / "Switch on {environment}", errors "Could not switch backend on/off" (`ConnectionEnvironmentsSection.tsx:538-552, 1217-1232`) | no switch; `goat_off` is an observed state ("Switched off"), cordon / drain are admission controls | NEEDS RUST: READY work order to Desk A (no command or persisted per-machine enable in contracts or host) |
| Relay usage | per-machine relay warning "over {threshold} through the relay in 24 h" and "Children sent {sent} through the Pen relay in 24 h (warning at {threshold}). Nothing is stopped." (`HubLinkLines.tsx:38-43`, `FleetHubSummary.tsx:161-174`) | table and strip read optional `relayBytesToday` / `relay` (`fleetControlMeta.ts:172-198`), never sent: always "—" | NEEDS RUST: READY work order to Desk A (per-machine relay bytes over 24 h and a warning threshold in `FleetSnapshot`) |
| Attach / reattach state | per-machine connecting / reconnecting / degraded / unreachable / offline / stopped / attention (`fleetConnection.ts:36-101`), "Reconnecting: <reason>" (`ConnectionEnvironmentsSection.tsx:227-231`), backoff `retryAt` and Retry now (`:290-293, 440-480`) | per-machine online / goat_off / offline / update_needed / blocked; "Reconnecting…" only for this client's own feed | NEEDS RUST: READY work order to Desk A (per-machine link phase, retry time, reason, retry-now command) |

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
2. **TS fixes (slice 2, `apps/web/e2e/mesh-30.spec.ts`):** a ticket request that cannot reach the host is answered 404
   in the page, which is how the client treats an older host without tickets (it then connects with `?token=`); a
   host that answers is left alone, so the shim does nothing once the fake host serves the route. The Threads click
   takes `button[aria-label="Threads"]` or the old title.
3. **Result after the fixes: FAIL, 25 of 35 gates.** Every host-side and wire gate passes (no re-subscription in
   hidden / return / focus / overflow; drop resumes by cursor with no `cards_reset`; overflow caught up in place from
   the delivered cursor, 2,641 cards in one push; epoch reset with all 10,000 cards; workload 500 cards/s in 16 ms
   batches). The renderer fails its budgets:

   | gate | budget | measured |
   |---|---|---|
   | hidden streaming CPU (renderer + browser) | <= 5% | 9.90% (renderer 8.35%, browser 1.55%; fake host 2.91%, not gated) |
   | long tasks >= 50 ms, return / focus / drop / overflow / epoch | 0 | 31 / 48 / 51 / 40 / 59 (longest 146-184 ms) |
   | first interaction, return / focus | <= 16 ms | 78.8 / 100.3 ms |
   | first task, return / focus | <= 16 ms | 0.5 / 224.5 ms |
   | 10,000-card reset render (epoch) | <= 50 ms | 3,548.9 ms |
   | notification re-evaluation (drop) | <= 16 ms | 8.7 ms (pass) |

4. **Rust finding (READY work order to Desk A):** the fake host should answer `POST /auth/ws-ticket` (with CORS for
   `Authorization`) and accept `/ws?ticket=` as goat2-host does, so the gate measures the client's real connect path;
   the spec's fallback can go then.
