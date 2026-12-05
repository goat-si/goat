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


## Slice 3: join with a six-digit code on both screens, without a relay (#2b)

**PRD** (relayed verbatim by the coordinator from goat2-design `304191c`): identity.md J-flow "같은 tailnet에 다른 GOAT가
있나? 있음 -> J2 · 코드로 들어가기", identity.md:145 "같은 tailnet 기기 찾기 + 6자리 코드", identity.md:208 lock on by default
(the existing machine allows in its dock, J4), index.md done condition 2. Design owner's choices for what the PRD does
not spell out: both screens show the same code; the Home accepts in its dock and the new machine confirms the match;
mismatch or either side cancelling ends both with no join; 10 minutes, single use; no relay, no login service.

**Pen v1.10 "Code join"** (CONTRACT.md section of that name). The joiner reads the member's nodeId and `noisePub` from
its direct listener (`GET /v1/node`, a hint like an advertised address), opens a kind `0x01` session with stream
`join-code` on the direct path only, and both ends compute the code from the handshake hash exactly as a pairing code
(`goat-pair/1 sas`). A man in the middle (who could have substituted the key on the plain HTTP read) ends up with two
different handshake hashes, so the two screens show different codes. The member keeps the request pending (at most 4,
10 minutes) until a person accepts (`join.code.answer`) and the joiner sends `confirm`; then it makes a one-minute bound
invite for exactly the joiner's keys and name and serves the ordinary invite join on the same session, so the record
exchange is byte-identical to joining by invite. Choice: no new Noise pattern and no token transfer; the plain HTTP read
is covered by the code. The admission accepts `join-code` only on a direct-listener socket, which by default admits
private peers only (loopback, RFC 1918, link-local, `100.64.0.0/10`, `fc00::/7`). Implemented by a
gpt-6.1-terra implementation task from the written spec (commits `fd97eedc6c`, `79cb5df204`; `go test ./...`, and the
code-join tests 20x with `-race`).

**Host.** `code_join_start {address, name?}` (Pen `join.code` toward `<address>:<channel direct port>`) answers the
code and keeps the Pen connection; `code_join_finish {joinId, confirm}` sends `confirm` or `cancel` and answers
`joined` (with the machine count), `declined`, `expired`, `cancelled` or `failed`. The member side follows
`join.code.watch` (started on the first host_status read, reconnecting every 5 s) into `host_status.codeJoins` and
wakes the status feed on change; `code_join_answer {id, accept}` is `join.code.answer`. All three run outside the
command lock, are never replayed (start/finish), and are refused to phones. Capability `host_status.codeJoin`.

**Web.** `CodeJoinGate`: on a machine alone in its fleet (identity `machines <= 1`, first run done) whose host serves
`codeJoin` and `tailnetPeers`, when `tailnet_peers_list` finds GOAT machines, J2 lists them under "On your tailnet";
Connect shows J3 with the code; "Codes match" waits for the Home ("Waiting for studio to allow this Mac…") and closes
once joined; a decline or the deadline brings J2 back with why; "Codes do not match" cancels; "Use this Mac on its own"
puts the offer away on this computer (`localStorage`). `CodeJoinDock`: each waiting machine as the J4 card at the
bottom of the window with its code; Allow / Deny answer it. Both mount next to `FirstRunIdentityGate`.


**Review round 1** (codex gpt-6.1-terra xhigh, REQUEST CHANGES @ `066f84e4bc`): P1 the joiner checked "alone in my mesh"
only when the ten-minute join started, so an admission meanwhile could be orphaned by `replaceMesh`: now an outgoing
code join blocks every admission path on that node (invite and account joins, approvals, incoming code joins; one
outgoing join at a time), and the joiner checks again before its card goes out (the card is what lets the other machine
sign the admit) and before adopting (red-first `TestCodeJoinBlocksAdmissionsWhileWaiting`: a third machine was admitted
before). P2s: the new Mac can cancel while it waits on the other machine (J3 Cancel; host `code_join_finish` without
confirm ends a waiting confirm); discovery reads the tailnet again every 30 s while no GOAT machine answered; abandoned
starts expire on their own timer. Left as fix forward: withdrawing an Allow on the Home before the joiner confirms
(Pen keeps the first answer).


**Review round 2** (REQUEST CHANGES @ `38733581d5`, the last round): P1 an admission that was already under way when the
outgoing join started (an incoming code join reserved earlier, or an invite session) could still commit across the
joiner's checks. Fixed red-first, not re-reviewed (max two rounds; the same path goat2_ssh_connect_host took): one
`admitMu` serializes every invite/code admission (`serveJoin`) with the joiner, which holds it from its last solo
check through adoption; an admission refuses once `joiningOut` is set; the invite `join` op takes the same lock. Account
joins and approvals happen only into an account-bound mesh, so a code join now refuses to start on one ("sign in on the
other machine instead") instead of holding the lock across long account sessions (that broke Pen's four-session account
limit test). Red-first `TestCodeJoinRefusesAnEarlierRequestOnceTheNodeJoinsOut`: c waits at a, a starts joining b, a
accepts c and c confirms: c was admitted before the fix; now c is refused and a's own join completes.


**Coordinator's narrow recheck** (fresh gpt-6.1-terra xhigh, REQUEST CHANGES @ `62def9e4a0`, 3 P1s), fixed red-first:
(1) `login-bind` could bind the solo mesh after the start check (letting account joins in): a binding is now refused
while a code join runs and is signed under `admitMu`; account sessions and `approve` refuse while it runs; the joiner's
solo checks also require no binding (red: the bind succeeded mid-join). (2) The invite `join` op held `admitMu` across
the network join, so two solo nodes joining each other deadlocked: it now holds the lock only around its local adoption,
after checking its mesh is still the one it started from; `serveJoin` reads the flag before waiting on the lock (red:
`TestMutualInviteJoinsDoNotDeadlock` hit its 45 s bound). (3) `adopt` refuses while a code join runs and adopts under the
lock (`TestCodeJoinRefusesBindAndAdoptWhileWaiting`).


**Narrow recheck 2** (fresh gpt-6.1-terra xhigh, REQUEST CHANGES @ `f1e46bba30`, 1 P1), fixed red-first: an invite join
already in flight could have its card admitted by the remote mesh before its post-network check saw another local
admission, so the remote mesh kept a member that never adopted it. Now both outgoing joins start with
`beginOutgoingJoin` (`pen/internal/daemon/outgoing.go`): claim `joiningOut` (one outgoing join at a time), take and
release `admitMu` once so invite/code admissions under way finish, wait (bounded by the request) for counted account
sessions and approvals to drain, then read the mesh. Nothing commits into the mesh afterwards (every admission, binding
and adoption reads the flag; account paths count themselves before their second read), and no lock is held while waiting
on a peer; adoption alone runs under `admitMu`. Red-first `TestInviteJoinRefusesAnEarlierCodeJoinRequest`: c waits at b,
b starts an invite join to a, b accepts c and c confirms; before the fix c was admitted and a admitted b while b kept
its own mesh (5/5 runs); `TestMutualInviteJoinsDoNotDeadlock` now also asserts both views agree on membership.

