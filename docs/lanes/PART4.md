# GOAT 2 Part 4 lanes (device mesh and remote)

Design source of truth (read first): https://goat2.lidgeai.com/prd/part4/plan (private, Cloudflare Access), plus
https://goat2.lidgeai.com/prd/lifecycle, `/home`, `/mesh`, `/mesh-design`. Every machine has the private clone:
`~/Developer/goat2-design/prd-src/part4/plan.md`, `lifecycle.md`, `home.md`, `mesh.md`, `mesh-design.md`; run
`git -C ~/Developer/goat2-design pull -q` first. Order and machines:
https://goat2.lidgeai.com/prd/roadmap#병렬-실행-순서. Screens: Paper file `01M8J7ND26Y5SZHT62RK4X71JG`
("GOAT 2 · Part 4 기기 그물·원격": Machines M1-M7, Home / join J1-J6).

**Every rule in `docs/lanes/PART1.md` and `docs/lanes/PART2.md` applies unchanged** (lift from v1 first + PROVENANCE,
`structure/` SSOT via the owner, PRD edits after OK, fixed decisions, kache, cxc-loop, parallel subagents allowed,
merge lock script, fresh independent review PASS on the exact head, P0/P1 only block, plain `git push origin goat2`,
lane G rebuilds Dev, never touch `dev`). Ask the owner: `aside session queue <ownerSessionId> "[goat2_<lane> thread
<id>] ..."` (owner id in `structure/50_lanes.md`).


> **Worktree paths (owner rule 2026-11-29):** the `~/Developer/goat2_<name>` paths below are the lanes' branch names only. New lanes get a **GOAT-managed worktree** created at launch (`workspaceStrategy worktree`, base `goat2`, GOAT's worktrees folder on that machine); work in the folder GOAT gives you. See AGENTS.md section 2.

## Part 4 additions
- **v1 pin `916b5ccc1b2`.** On `juns-macbook-pro`: `~/Developer/goat_v1_ref`. On `mac-studio` / `macbookpro2`:
  `~/Developer/goat` at that sha. Read with codemode, cite `file:line @ 916b5ccc1b2`.
- Fixed (owner 2026-11-29, `docs/DECISIONS.md`): one GOAT server per machine (the app attaches to a live, answering
  `host.json` server and starts one only when none is there); stopping a machine's server ends that machine's work
  only; LAN direct from the first remote stage (mDNS → roster LAN address → Tailscale → relay); model traffic is not
  carried over the mesh by default; no all-device check at start; the mesh has no single point (Home is a preferred
  leader that hands over); **Pen 2** = GOAT 2's own copy of Pen under `pen/` on `goat2` (Go as is, no v1 compat or
  migration, own identity folder `~/.goat2/pen`, service name, relay address, protocol name); account / billing /
  VM live in a private service repo, never in `goat2`; without an account only Tailscale.
- Crates: `goat2-mesh`, `goat2-control`, `goat2-fleet` know only `goat2-contracts`; `goat2-host` wires them
  (`control` takes its transport as a trait, the host passes `mesh`).
- Not in Part 4: the hub, hub proxy and v1 connection runtime are not ported (ideas only, see PRD §1); scheduled
  tasks are Part 7; accounts and payment are Part 10 (stage E).
- Only **R-L** (one server per machine) is a gate for the owner's standalone use
  (https://goat2.lidgeai.com/prd/standalone row S1); stages B-D run in parallel but do not block Part 5.
- **Verification in GOAT 2 (Dev):** single-device checks run in the Dev app on `juns-macbook-pro`; two-device checks
  use Dev builds on `juns-macbook-pro` + `mac-studio` (lane G builds both); report `PASS @ <goat2 sha>`.

## Order (gates)
1. Stage A now: **R-L** (host + desktop) and **R-0** (measure). **R-C** (lane C) after C5.
2. R-E after R-C. R-D after R-C + R-L; R-D's first merge imports `pen/`.
3. R-A and R-B after R-D imports `pen/` (R-B also uses the R-0 numbers). R-I after R-D. R-H after R-I's first merge.
4. R-G (lane D) throughout. R-F is an OpenCodex repo change, not a `goat2` lane (owner schedules it). Stage E waits for Part 10.

## Lanes

### R-0 relay measure (light)
- Branch `goat2_relay_measure`, worktree `~/Developer/goat2_relay_measure`, machine **juns-macbook-pro**.
- Scope: record today's GOAT v1 Pen relay bytes per kind for several days (`ocx link status ?traffic=1`, Pen
  `traffic.report`), write the method to `docs/measure/pen-relay.md` and the numbers to the private PRD page
  https://goat2.lidgeai.com/prd/part4/relay-measure (owner 2026-11-29). No build.
- PRD: https://goat2.lidgeai.com/prd/mesh-design (`prd-src/mesh-design.md` 채널과 요금).
- Done: a dated table the owner can price stage C free limits from.

### R-L one server per machine (stage A)
- Branch `goat2_lifecycle`, worktree `~/Developer/goat2_lifecycle`, machine **macbookpro2**. Host parts under lane E
  review, desktop parts under lane G review.
- Scope: app start attaches to a live, answering `host.json` server and spawns only when none / dead / version
  mismatch (app-owned); `goat2-host serve / service install|status|uninstall / update` (alias `goat2`); quit asks
  when this machine still runs work; headless install scripts `scripts/install-goat2-server.sh` + `.ps1` (service
  via launchd / systemd / Task Scheduler, same OS user as Pen); regression tests for v1's "two servers" problems
  (thread store split, port takeover 401, Windows app-server lookup skipped).
- PRD: https://goat2.lidgeai.com/prd/lifecycle (`prd-src/lifecycle.md`), `part4/plan.md` §2-3 stage A.
- v1: `apps/desktop/src/backend/DesktopHeadlessServer.ts`, `scripts/install-goat-server.sh`, `scripts/install.sh`,
  CLI `service` / `pair` / `connect` commands, `appServer.ts` (what not to repeat).
- Done: a headless Linux box installs with one line and runs as a service; Dev S1 on juns-macbook-pro (quit during a
  run, reopen, one `goat2-host`, run shown `interrupted`).
- Slice 1 (owner 2026-11-29): attach to a host of another version and show "host update needed"; "Restart GOAT Host…"
  replaces it only when proven started by this app install (v1 owner log + runtime record, matched by `/health`) and
  idle, else offers "after the current runs finish" or says why not (structure/10_processes.md decision table).
- Slice 2 (planned): on app start, replace a host of another version automatically when it is proven ours and idle
  (v1 behaviour, PRD /lifecycle "앱 소유면 바꿔 띄우기"), with the same proof; busy: attach and replace once idle.
- Gate: starts now.

### R-C contracts (Part 4) = lane C continues
- Branch `goat2_contracts_p4`, worktree `~/Developer/goat2_contracts_p4`, machine **juns-macbook-pro** (lane C's thread).
- Scope: `MachineRef`, `MachineStatus` (five states + path), `FleetSnapshot`, `HostSample`, `FleetAlert`, remote
  commands (`machine.open`, `machine.interest`, `thread.start {machine}`), `host.json` `owner`, member roles
  (`machine`, `vm`, `phone`, `web`, `witness`), version fields for N-1 compatibility.
- PRD: https://goat2.lidgeai.com/prd/part4/plan (`prd-src/part4/plan.md` §2 table, §4.5).
- Done: additive types + TS + schema + fixtures; announced to R lanes.
- Gate: C5 merge.

### R-E Fleet and Machines screens (this device first)
- Branch `goat2_fleet_ui`, worktree `~/Developer/goat2_fleet_ui`, machine **mac-studio**.
- Scope: lift v1 Fleet (`FleetGraph`, `FleetConsole`, `FleetThreadList`, `fleetTelemetry`, `fleet-heat`,
  `fleet-layout`) onto contracts-rs machine state, Table | Analysis tabs (Paper M7 / M7a / M7a-W); Settings >
  Machines / Home / Relay (settings configure, the rail operates); `goat2-fleet` this-device sample (CPU, memory,
  load, disk, 256 B summary).
- PRD: https://goat2.lidgeai.com/prd/part4/plan (`prd-src/part4/plan.md` §1 Fleet row), `mesh.md`.
- v1: `apps/web/src/components/fleet/*`, `state/fleet*` (3 files), `apps/server/src/fleet/pressure/pressureModel.ts`.
- Done: Fleet tabs match the Paper boards with this device's live data in Dev.
- Gate: R-C.

### R-D mesh (stage B)
- Branch `goat2_mesh`, worktree `~/Developer/goat2_mesh`, machine **macbookpro2**.
- Scope: first merge imports v1 Pen into `pen/` and changes only identity folder, service name, relay address and
  protocol name; `crates/goat2-mesh`: Pen control-socket client (`service.register`, `watch.snapshot`,
  `traffic.report`), `goat2` service stream speaking the same 30_wire frames, connection manager (interest levels
  focus / visible / summary, cap 16→8, close when idle, dial budget, v1 retry jitter max 5 min and "4 dials at a
  time"); host: remote commands, subscriptions, result mailbox, bot remote work.
- PRD: https://goat2.lidgeai.com/prd/part4/plan (`prd-src/part4/plan.md` §2-3 stage B), `mesh-design.md`.
- v1: `apps/pen/**` (Go), `packages/pen-protocol` (contract + vectors), `client-runtime/connection/loopbackHost.ts:18`,
  `establishmentGate.ts:105-116`, `remoteReports/*`, `ChannelRemoteWorkers*`.
- Done: from juns-macbook-pro Dev, open a mac-studio thread, send, approve, stop; close the laptop and the mac-studio
  work finishes and its result arrives on return.
- Gate: R-C + R-L.

### R-A Pen 2 direct paths (stage C)
- Branch `goat2_pen2`, worktree `~/Developer/goat2_pen2`, machine **macbookpro2** (Go).
- Scope: in `pen/`: `addrs` record, direct listener, mDNS, path racing and switching, drop the 10-minute push and
  "is it on" probing, per-kind byte counters, line management.
- PRD: https://goat2.lidgeai.com/prd/mesh-design (`prd-src/mesh-design.md`), `part4/plan.md` stage C.
- Done: same Wi-Fi → direct, relay bytes 0; 200 fake devices start in 2-3 round trips (relay test mode).
- **Must fix (owner, 2026-11-29, found by R-0):** an outbound `pen pipe` must count the bytes of a session that ssh
  ends. OpenSSH ends its still-running ProxyCommand with SIGHUP (openssh-portable `sshconnect.c:304-312` @ V_10_5_P1), but v1 `pen pipe` stops
  only on SIGINT/SIGTERM (`apps/pen/internal/cli/pipe.go:161 @ 916b5ccc1b2`), so its deferred final report
  (`pipe.go:210-212`, `internal/cli/traffic.go:131-146`) never goes out: ssh sessions shorter than the 2 min report
  interval (`traffic.go:21`) count nothing on the dialing machine and longer ones lose their last stretch of under
  2 min. (The receiving daemon meters the sessions it accepts on its own and is not affected.) Handle SIGHUP like
  SIGTERM in Pen 2 and test it: a pipe ended by SIGHUP reports its bytes. Evidence: `docs/measure/pen-relay.md` (Limits).
- Gate: R-D `pen/` import.

### R-B relay (stage C)
- Branch `goat2_relay`, worktree `~/Developer/goat2_relay`, machine **mac-studio**.
- Scope: relay account room keyed by meshId with roster-derived room key (rotated on revoke), restart notice,
  metering of terminal / file / `tcp` channels only (control is rate-limited, never metered), caps, entitlement
  check (`entitlement.set` on the node); service-side billing stays in the private service repo.
- PRD: https://goat2.lidgeai.com/prd/mesh-design (`prd-src/mesh-design.md` Pen v1.4에 더할 것), `part4/plan.md` §4, §4.5.
- v1: Pen relay (`pen relay serve`) + `infra/pen-relay` Worker.
- Done: over the cap only metered channels close; control keeps working.
- Gate: R-D `pen/` import + R-0 numbers.

### R-I Home and control record (stage D)
- Branch `goat2_control`, worktree `~/Developer/goat2_control`, machine **mac-studio**.
- Scope: `crates/goat2-control`: openraft 0.10 state machine (bot owner leases, placement and desired state, schedule
  fire receipts, inbox index, voters, `home_node_id`), `RaftNetworkV2` over the Pen stream (`goat2.raft`),
  `~/.goat2/control/`, fencing sequence, PreVote + CheckQuorum, relay-aware election timeout, "new Home".
- PRD: https://goat2.lidgeai.com/prd/home (`prd-src/home.md`), `part4/plan.md` §4.5.
- Done: 3 voters, Home off → leader changes within 5 s, Home back → takes over after 5 min stable (turmoil tests).
- Gate: R-D.

### R-H resilience and placement (stage D)
- Branch `goat2_fleet_place`, worktree `~/Developer/goat2_fleet_place`, machine **macbookpro2**.
- Scope: in `goat2-fleet`: placement attempts with fixed key and target, `unknown` pinned to its target, per-machine
  `maxThreads` refusal, pressure advice; `lost`, drain and block; then reschedule and bot hand-over.
- PRD: https://goat2.lidgeai.com/prd/part4/plan (`prd-src/part4/plan.md` §1 fleet row, stage D).
- v1: `apps/server/src/fleet/PlacementAttempts.ts:11-48,117`, `PlacementAdmission.ts:137-138,252`, `fleet/pressure/*`.
- Done: a machine going away moves its desired work per the PRD rules, never re-running an `unknown` start silently.
- Gate: R-I first merge.

### R-G parity (lane D continues, `goat2_parity`)
- v1 remote-worker scenarios; 20 and 200 fake machines: round trips and open lines at start.
