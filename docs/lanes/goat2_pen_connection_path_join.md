# Lane goat2_pen_connection_path_join (Part 10 #4b, #2a, #2b: host and Pen gaps from the onboarding lane)

GOAT-managed worktree on the cloud Linux lane VM `cursor` (4 cores), base `goat2` `6f818aa5b2`. Gaps found by lane
`goat2_ts_p10_onboarding_flows` (`docs/lanes/goat2_ts_p10_onboarding_flows.md` on its branch @ `6506c4b08c`). Each
gap is its own slice, sent READY to Desk B. GOAT 1 reference: `~/Developer/goat` at `916b5ccc1b2`.

## Slice 1: live connection path per linked machine (#4b)

**Before.** The host never learned how its link to a machine ran. `on_link_connected` recorded "direct unless a relay
was recorded" and `fleet_machines` filled `MachineStatus.path` with `Direct` when nothing was known, so Fleet's
Connection column read Direct for every connected machine; `direct_route` was always empty; status frames called
`record_relay_traffic(.., None)`; `record_connection_path` ran only in tests.

**Where the path lives.** The host's card link to a machine is one `goat2-pen pipe --node --noise @goat2` process,
and a pipe is one Noise session on one WebSocket: its path is fixed when the race picks a winner
(`pen/internal/pathrace`), and Pen has no mid-session migration. A link that moves (a Wi-Fi change ends the socket)
reconnects as a new pipe that races again. So the honest per-link path is the pipe's own winner, and "changes to it"
are the reconnects.

Choice: the pipe reports it (rather than a daemon-wide per-member field in `watch.snapshot` / `ls`). A member can have
several sessions at once on different paths (the host's card link, its mux RPC stream, an ssh pipe), and Pen's `ls`
`relay` keeps only the last session's path (`daemon.go` `markSeen`, "" keeps the last), so a daemon-level field
would have to guess which session is "the link". The pipe the card link runs on knows exactly.

**Pen (v1.9, additive; v1.8 went to goat2_pen_device_refused).** The exact pipe writes, in the same write as its ready line, one path line:
`pen-path v1 direct <lan|tailscale|other>` or `pen-path v1 relay <url>` (CONTRACT "Exact dial and the ready line",
Versions v1.9). `pathrace.OpenPathsWinner` returns the winning URL next to the label; `daemon.DirectClass` maps a
direct URL to its class (Tailscale's `100.64.0.0/10` and `fd7a:115c:a1e0::/48` first, then private, link-local and
loopback as `lan`). The class only, not the peer's address, goes on the line: the UI needs the route word.

**Host.** `goat2_mesh::pen::ServiceStream::path()` is a watch fed by the stderr drain (the first line after the ready
line, capped at 600 bytes); the ready-line reader is unchanged, so an older host ignores the line (it lands in the
stderr tail) and an older Pen leaves the path unknown. `PeerTransport::open_with_path` carries it (default: unknown);
`PenCardSource` waits for it after the link connects and calls `on_link_path`, which records it only while that
`(link_gen, conn_gen)` is current. A new connection starts with no path; a disconnect clears it. `fleet_machines`
publishes `path` and `direct_route` (`lan` / `tailscale`; `other` leaves the route empty) only when Pen named
them, so the relay counters (`relayedConnections` / `directConnections` / `activeRelayUrl`) and placement's
"relayed" flag follow the real path too.

**Unknown is not direct.** Older Pen: no path, the Connection column shows the relay bytes or "—". GOAT 1 did the
same: an unconfirmed route read "route not confirmed" (`apps/web/src/components/settings/HubLinkLines.tsx:20-27` @
`916b5ccc1b2`), never "direct". Two web readers took "no path" to mean "this machine": `hostLoad.ts`
(`machineSample`, `strainedMachines`) now uses `findLocalFleetMachine` (no path and no `lastSeenAt`, as
`goat2_fleet::this_device` writes), and the machines page's remote subtitle counts runs from a live sample whatever
the path.

**Tests (red first).** Go: `pathrace` `TestOpenPathsWinnerNamesTheURLThatWon`, `daemon`
`TestDirectClassNamesTailscaleLanAndOtherAddresses`, `cli` `TestPathLineNamesTheDirectClassOrTheRelay` (all three
failed to build before), and `TestPipeServiceWritesTheReadyLineBeforeItReadsStdin` now wants the ready and path lines
before stdin is read. Rust: `goat2-mesh` `the_path_line_after_the_ready_line_names_the_sessions_path` (also past the
128-byte ready read), `a_pipe_without_a_path_line_leaves_the_path_unknown`, `path_lines_parse_exactly`;
`goat2-host-mesh` `the_fleet_path_is_what_the_links_pipe_named_and_unknown_without_a_path_line` (stale connection's
line ignored, reconnect moves relay -> direct tailscale, disconnect clears); `goat2-host` two-host loopback tests: a transport that names a path (`with_path`, direct lan) is waited for through the real card link and its watcher (`reconcile_links_clears_connection_path_...`), and one that names none leaves the connected machine's path empty (`open_machine_connects_...`); both failed once the default Direct was removed and before the path was carried. Web: `hostLoad.test.ts` "does not take a remote machine with an unnamed route
for this one" failed before.


**Review round 1** (codex gpt-6.1-terra xhigh, REQUEST CHANGES @ `7d0b142d6e`): P1 a relay URL with userinfo, a query or a
fragment would have gone verbatim into `activeRelayUrl` and telemetry: the pipe now writes scheme, host, port and path
only (`relayLabel`), and the host's parser drops the same parts from any line it reads (`relay_label`). P2 the machine
details and the relay page's per-machine rows said Direct for a connected machine with no path: they now say "Route not
confirmed" (GOAT 1's words, `HubLinkLines.tsx:26`). P2 placement took a connected machine with no path and no cached
status for unreachable: it now asks whether the link is connected (`is_member_connected`).


## Slice 2: tailnet discovery for Add a machine (#2a)

**Before.** Nothing listed tailnet peers: the host read only this machine's Tailscale state (`naming.rs`
`parse_tailscale_status`, peers' host names only for the duplicate-name check), and first run J2 had no host behind it.
GOAT 1 had none either (`packages/tailscale/src/tailscale.ts:210-235` @ `916b5ccc1b2` reads only `Self`), so the
shape follows the PRD and the brief, kept minimal.

**Contract (additive).** `tailnet_peers_list` (local UI socket only, refused to phones, never replayed) answers
`TailnetPeerList { tailscale, peers: [{ name, address, goat }] }`: the online tailnet devices that are not members of
this fleet, GOAT machines first, then by name; at most 64. `address` is the device's tailnet IP (IPv4 when it has
one), which `ssh_connect.target` takes as is, so a picked device goes straight into the existing Add a machine flow.
`host_status.tailnetPeers` advertises it. Web: `HostClient.tailnetPeersList()` and
`watchTailnetPeersCapability()`; the onboarding lane mounts the UI (Add a machine list, first run J2).

**Choices.**

- *GOAT present* = the device's Pen node answers `GET /healthz` on its direct listener at this channel's port
  (`{"ok":true,"direct":true}`, release 47021 / Dev 47022, CONTRACT "Direct listener"): every GOAT 2 machine runs
  the listener by default and admits tailnet addresses, so no new Pen op is needed. Each probe is bounded by 1.5 s and
  all run at once. A GOAT machine whose listener is off reads as `goat: false` (it can still be added over SSH).
- *In this fleet* = the device holds an address some member published in its `addrs` record (Pen `ls`; the record
  carries each member's Tailscale addresses since Pen v1.4). Pen not running here: no member is known and every online
  peer is offered. Matching by node id would need Pen's health answer to carry it; not done, recorded here.
- Offline devices are left out (Tailscale's `Online`); phones are not filtered by OS: they show with `goat: false`.
- Tailscale is read through the same probes as `identity_read` (`IdentityProbes::tailscale`), so tests and the
  Tailscale CLI lookup are shared; the GOAT probe is injectable the same way (`Host::set_goat_probe`).

**Tests.** `goat2-fleet` `tailscale_status_gives_each_peers_addresses_and_online_state`; `goat2-contracts`
`tailnet_contract.rs` (closed frame, result round trip, serde and schema refuse bad peers, capability in the schema)
and the `client_frame/tailnet_peers_list.json` fixture; `goat2-host-core` `tailnet_tests.rs` (candidate selection,
health answer parsing, member addresses, the whole list against a scripted Pen `ls`, Tailscale off probes nothing,
the real probe against a loopback listener); `goat2-host` `tailnet_peers_ws.rs` (capability flag, the command on the
host path read again each time, phone refusal).

